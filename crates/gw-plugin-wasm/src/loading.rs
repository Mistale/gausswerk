//! Loading plugins: compiling components, reading their rights and
//! manifests, checking the contract version they were built for, and
//! starting them ([`PluginHost`], [`Prepared`]).

use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

#[cfg(not(wcmp))]
use wasmtime::component::types::ComponentItem;
#[cfg(not(wcmp))]
use wasmtime::{Config, Engine};

#[cfg(not(wcmp))]
use crate::TICK;
#[cfg(not(target_arch = "wasm32"))]
use crate::bindings::exports::gausswerk::plugin::formats;
#[cfg(not(wcmp))]
use crate::bindings::exports::gausswerk::plugin::jobs;
use crate::bindings::exports::gausswerk::plugin::{
    about, actions, answering, commands, events, menus, panels, sections, tools,
};
use crate::calls::Calls;
#[cfg(target_arch = "wasm32")]
use crate::calls::worker::Seed;
use crate::engine::{HasSelf, Linker, Store};
use crate::host::State;
#[cfg(all(wcmp, not(target_arch = "wasm32")))]
use crate::instance::new_state;
use crate::manifest::Manifest;
use crate::registry::Registered;
use crate::rights::Right;
use crate::{Instance, Owner, Running, Template, WIT_VERSION, WasmPlugin, deadline, ticks};

/// What each plugin gets.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// How long one call may run before it's stopped and the plugin switched
    /// off, a panel's `view` as any other: a slow one holds up the plugin's
    /// own calls, never a frame. Generous, as it's counted by the clock: a
    /// quick call takes long too when the computer is busy.
    pub time: Duration,
    /// How long reading or writing a file may take.
    pub file_time: Duration,
    /// How much memory the plugin may grow to, in bytes.
    pub memory: usize,
    /// How much the host holds for the plugin, in bytes: a cloud its format
    /// reads, a file it writes.
    pub host_memory: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            time: Duration::from_secs(5),
            file_time: Duration::from_secs(60),
            memory: 1 << 30,
            // On the web the app's whole memory is 4 GB (a 32-bit
            // `usize`, where 4 << 30 would be 0): half of it.
            #[cfg(not(target_arch = "wasm32"))]
            host_memory: 4 << 30,
            #[cfg(target_arch = "wasm32")]
            host_memory: 2 << 30,
        }
    }
}

/// Compiles and runs plugins. One per app: plugins loaded with it share its
/// compiler and clock.
pub struct PluginHost {
    #[cfg(not(wcmp))]
    engine: Engine,
    #[cfg(wcmp)]
    engine: wcmp::Engine,
    #[cfg(not(wcmp))]
    linker: Linker<State>,
    /// Shared with the plugins prepared, which link to it when started:
    /// wcmp has no `InstancePre`.
    #[cfg(all(wcmp, not(target_arch = "wasm32")))]
    linker: Rc<Linker<State>>,
    limits: Limits,
    /// Where compiled plugins are kept between runs, if anywhere. Not on
    /// wcmp, where the browser compiles them.
    #[cfg_attr(
        wcmp,
        allow(
            dead_code,
            reason = "the browser compiles plugins on wcmp, so none are cached"
        )
    )]
    cache: Option<PathBuf>,
}

impl PluginHost {
    #[cfg(not(wcmp))]
    pub fn new(limits: Limits) -> crate::engine::Result<Self> {
        let mut config = Config::new();
        // Calls check the engine's epoch (a counter) at loop heads and
        // function entries, and trap once it passes the store's deadline.
        // This is cheaper than counting instructions ("fuel").
        config.epoch_interruption(true);
        let engine = Engine::new(&config)?;
        // The clock: ticks until the engine (shared by every store) is gone.
        let weak = engine.weak();
        std::thread::Builder::new()
            .name("plugin clock".into())
            .spawn(move || {
                while let Some(engine) = weak.upgrade() {
                    engine.increment_epoch();
                    drop(engine);
                    std::thread::sleep(TICK);
                }
            })?;
        let mut linker = Linker::new(&engine);
        // Every interface the world imports, linked for every plugin: one
        // that doesn't call them just doesn't import them. `HasSelf<State>`:
        // the host functions are implemented on the store data itself
        // (`|state| state`), rather than on part of it.
        crate::bindings::FullPlugin::add_to_linker::<_, HasSelf<State>>(&mut linker, |state| {
            state
        })?;
        crate::wasi::add_to_linker(&mut linker)?;
        Ok(Self {
            engine,
            linker,
            limits,
            cache: None,
        })
    }

    /// On wcmp: no clock. On the web a call is stopped with its worker
    /// (`calls/worker.rs`).
    #[cfg(wcmp)]
    pub fn new(limits: Limits) -> crate::engine::Result<Self> {
        let engine = crate::engine::engine()?;
        Ok(Self {
            #[cfg(not(target_arch = "wasm32"))]
            linker: Rc::new(linker(&engine)?),
            engine,
            limits,
            cache: None,
        })
    }

    /// Keeps compiled plugins in `dir` (made when first needed), so a plugin
    /// is compiled only once, not at every start. See `cache.rs`.
    pub fn with_cache(self, dir: impl Into<PathBuf>) -> Self {
        Self {
            cache: Some(dir.into()),
            ..self
        }
    }

    /// Forgets the plugin at `path`, which was removed: its compiled code
    /// is taken out of the cache, if there's one (none on wcmp).
    pub fn forget(&self, path: &Path) {
        #[cfg(not(wcmp))]
        if let Some(dir) = &self.cache {
            crate::cache::forget(dir, path);
        }
        #[cfg(wcmp)]
        let _ = path;
    }

    /// Compiles (or takes from the cache) and starts the component at
    /// `path`, and asks it what it adds: [`Self::prepare`], then
    /// [`Prepared::start`], whatever its rights.
    pub fn load(&self, path: &Path) -> crate::engine::Result<WasmPlugin> {
        self.prepare(path)?.start()
    }

    /// Compiles (or takes from the cache) and links the component at `path`,
    /// and reads its rights from its imports, without starting it: none of
    /// its code has run yet.
    pub fn prepare(&self, path: &Path) -> crate::engine::Result<Prepared> {
        let bytes = std::fs::read(path).map_err(|e| crate::engine::format_err!("{e}"))?;
        self.prepare_bytes(path, &bytes)
    }

    /// [`Self::prepare`] for a component's `bytes`, as if read from `path`
    /// (which needn't exist yet): to check a plugin before it's installed
    /// there.
    pub fn prepare_bytes(&self, path: &Path, bytes: &[u8]) -> crate::engine::Result<Prepared> {
        #[cfg(not(wcmp))]
        let (component, cached) =
            crate::cache::compile(&self.engine, self.cache.as_deref(), path, bytes)?;
        // On the web the browser compiles in the background: there
        // [`Self::prepare_bytes_async`] waits for it, and this fails.
        #[cfg(wcmp)]
        let (component, cached) = (
            crate::engine::now(wcmp::Component::new(&self.engine, &self.limited(bytes)?))?,
            false,
        );
        self.prepared(path, bytes, component, cached)
    }

    /// [`Self::prepare_bytes`], waiting for the browser to compile the
    /// component.
    #[cfg(wcmp)]
    pub async fn prepare_bytes_async(
        &self,
        path: &Path,
        bytes: &[u8],
    ) -> crate::engine::Result<Prepared> {
        let component = wcmp::Component::new(&self.engine, &self.limited(bytes)?).await?;
        self.prepared(path, bytes, component, false)
    }

    /// The component in `bytes` with its memories limited (see
    /// `memory.rs`): wcmp has no limits of its own.
    #[cfg(wcmp)]
    fn limited(&self, bytes: &[u8]) -> crate::engine::Result<Vec<u8>> {
        crate::memory::limit_memories(bytes, self.limits.memory as u64)
            .map_err(|why| crate::engine::format_err!("{why}"))
    }

    /// The names of what `component` imports, each with the functions it
    /// calls in it (an interface is imported as an instance; its types are
    /// listed too), and of what it exports.
    #[cfg(not(wcmp))]
    fn interfaces(
        &self,
        component: &wasmtime::component::Component,
    ) -> (Vec<(String, Vec<String>)>, Vec<String>) {
        // A compiled component from the cache has them as well as one
        // compiled now.
        let ty = component.component_type();
        let imports = ty.imports(&self.engine).map(|(name, import)| {
            let functions = match import.ty {
                ComponentItem::ComponentInstance(instance) => instance
                    .exports(&self.engine)
                    .filter(|(_, e)| matches!(e.ty, ComponentItem::ComponentFunc(_)))
                    .map(|(function, _)| function.to_owned())
                    .collect(),
                _ => Vec::new(),
            };
            (name.to_owned(), functions)
        });
        let exports = ty.exports(&self.engine).map(|(name, _)| name.to_owned());
        (imports.collect(), exports.collect())
    }

    /// The names of what `component` imports, each with the functions it
    /// calls in it, and of what it exports.
    #[cfg(wcmp)]
    fn interfaces(&self, component: &wcmp::Component) -> (Vec<(String, Vec<String>)>, Vec<String>) {
        let imports = component.imports.iter().map(|import| {
            let functions = match &import.ty {
                wcmp::ExternType::Instance(instance) => instance
                    .items
                    .iter()
                    .filter(|item| matches!(item.ty, wcmp::ExternType::Function(_)))
                    .map(|item| item.name.clone())
                    .collect(),
                _ => Vec::new(),
            };
            (import.name.to_string(), functions)
        });
        let exports = component
            .exports
            .iter()
            .map(|export| export.name.to_string());
        (imports.collect(), exports.collect())
    }

    /// A compiled component, checked and linked.
    fn prepared(
        &self,
        path: &Path,
        bytes: &[u8],
        #[cfg(not(wcmp))] component: wasmtime::component::Component,
        #[cfg(wcmp)] component: wcmp::Component,
        cached: bool,
    ) -> crate::engine::Result<Prepared> {
        let file_name = path.file_name().unwrap_or_default().to_string_lossy();
        let (imports, exports) = self.interfaces(&component);
        // Said before linking, which would fail with the first import it
        // can't find.
        let names = imports.iter().map(|(name, _)| name).chain(&exports);
        let mut versions = names.filter_map(|name| contract_version(name));
        if let Some(version) = versions.find(|v| !compatible(v)) {
            crate::engine::bail!(
                "built for version {version} of the plugin contract, but this app runs \
                 plugins built for 0.3 (up to {WIT_VERSION})"
            );
        }
        // After the version, as an older contract's plugins may have none.
        let section = crate::manifest::SECTION;
        let manifest = crate::manifest::read(bytes)
            .map_err(|why| {
                crate::engine::format_err!("its manifest (`{section}`) isn't right: {why}")
            })?
            .ok_or_else(|| {
                crate::engine::format_err!("it has no manifest (`{section}`), which says who it is")
            })?;
        let rights = crate::rights::rights_of(imports, &exports);
        // Linked first, then started: the linked component also says which
        // exports it has, so the optional ones can be looked for.
        #[cfg(not(wcmp))]
        let template = {
            let pre = self.linker.instantiate_pre(&component)?;
            Template {
                name: file_name.into_owned(),
                id: manifest.id.clone(),
                formats: formats::GuestIndices::new(&pre).ok(),
                jobs: jobs::GuestIndices::new(&pre).ok(),
                commands: commands::GuestIndices::new(&pre).ok(),
                pre,
                limits: self.limits,
            }
        };
        // wcmp links when it instantiates (in `start`).
        #[cfg(wcmp)]
        let template = Template {
            name: file_name.into_owned(),
            #[cfg(not(target_arch = "wasm32"))]
            id: manifest.id.clone(),
            limits: self.limits,
            jobs: exports
                .iter()
                .any(|name| name.starts_with("gausswerk:plugin/jobs@")),
            #[cfg(not(target_arch = "wasm32"))]
            side: crate::side::Key::new(),
            #[cfg(target_arch = "wasm32")]
            lane: None,
        };
        Ok(Prepared {
            template,
            #[cfg(wcmp)]
            linked: Linked {
                #[cfg(not(target_arch = "wasm32"))]
                engine: self.engine.clone(),
                #[cfg(not(target_arch = "wasm32"))]
                linker: Rc::clone(&self.linker),
                #[cfg(not(target_arch = "wasm32"))]
                component,
                #[cfg(target_arch = "wasm32")]
                bytes: Arc::new(self.limited(bytes)?),
                #[cfg(target_arch = "wasm32")]
                works: exports.iter().any(|name| {
                    name.starts_with("gausswerk:plugin/formats@")
                        || name.starts_with("gausswerk:plugin/commands@")
                }),
            },
            path: path.to_owned(),
            cached,
            rights,
            manifest,
            sha256: crate::cache::sha256(bytes),
        })
    }

    /// Every `.wasm` file in `dir`, prepared ([`Self::prepare`]), in file
    /// name order (a missing folder has none).
    pub fn prepare_dir(&self, dir: &Path) -> Vec<(PathBuf, crate::engine::Result<Prepared>)> {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return Vec::new();
        };
        let mut paths: Vec<PathBuf> = entries
            .filter_map(|e| Some(e.ok()?.path()))
            .filter(|p| p.extension().is_some_and(|e| e == "wasm"))
            .collect();
        paths.sort();
        paths
            .into_iter()
            .map(|path| {
                let plugin = self.prepare(&path);
                (path, plugin)
            })
            .collect()
    }
}

/// The host's functions, for wcmp to link a plugin to when it starts.
#[cfg(wcmp)]
pub(crate) fn linker(engine: &wcmp::Engine) -> crate::engine::Result<Linker<State>> {
    let mut linker = Linker::new(engine);
    crate::bindings::FullPlugin::add_to_linker::<_, HasSelf<State>>(&mut linker, |state| state)?;
    crate::wasi::add_to_linker(&mut linker)?;
    Ok(linker)
}

/// A plugin compiled and linked but not started ([`PluginHost::prepare`]):
/// its rights can be shown to the user before any of its code runs.
pub struct Prepared {
    template: Template,
    #[cfg(wcmp)]
    linked: Linked,
    path: PathBuf,
    cached: bool,
    rights: BTreeSet<Right>,
    manifest: Manifest,
    sha256: String,
}

/// What starting a plugin takes on wcmp natively, besides its [`Template`]:
/// the engine, the linker and the compiled component.
#[cfg(all(wcmp, not(target_arch = "wasm32")))]
pub(crate) struct Linked {
    engine: wcmp::Engine,
    linker: Rc<Linker<State>>,
    component: wcmp::Component,
}

/// What starting a plugin takes on the web, besides its [`Template`]: its
/// workers compile it themselves, as what the page
/// compiled stays there.
#[cfg(target_arch = "wasm32")]
pub(crate) struct Linked {
    /// The component, its memories limited.
    bytes: Arc<Vec<u8>>,
    /// Whether it exports `formats` or `commands`, which run on its worker
    /// for them, as jobs do.
    works: bool,
}

impl Prepared {
    /// What the plugin can do, from what it imports.
    pub fn rights(&self) -> &BTreeSet<Right> {
        &self.rights
    }

    /// The file it was loaded from.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// What it says about itself.
    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    /// The file's name, without its folder.
    pub fn file_name(&self) -> &str {
        &self.template.name
    }

    /// What the plugin is known by: its manifest's id.
    pub fn id(&self) -> &str {
        &self.manifest.id
    }

    /// The same plugin, as if read from `path`: an update installed into
    /// the file of the version it replaces. Natively, its compiled code is
    /// kept in the cache under the name it was prepared with.
    pub fn renamed(mut self, path: &Path) -> Self {
        self.template.name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        self.path = path.to_owned();
        self
    }

    /// The file's SHA-256, in lowercase hex: what tells this file from
    /// another that says it's the same plugin (its manifest's id is only
    /// its word), or from an update of it.
    pub fn sha256(&self) -> &str {
        &self.sha256
    }

    /// Starts the plugin and asks it what it adds, for registering.
    #[cfg(not(wcmp))]
    pub fn start(self) -> crate::engine::Result<WasmPlugin> {
        let mut store = self.template.store();
        deadline(&mut store, ticks(self.template.limits.time));
        let instance = self.template.pre.instantiate(&mut store)?;
        self.started(store, instance)
    }

    /// Starts the plugin and asks it what it adds, for registering. On the
    /// web, instantiating may wait for the browser, and this fails then:
    /// [`Self::start_async`] waits for it.
    #[cfg(wcmp)]
    pub fn start(self) -> crate::engine::Result<WasmPlugin> {
        crate::engine::now(self.start_async())
    }

    /// [`Self::start`], waiting for the browser to instantiate the plugin.
    /// Its calls (asking what it adds, and all later ones) don't wait.
    #[cfg(all(wcmp, not(target_arch = "wasm32")))]
    pub async fn start_async(self) -> crate::engine::Result<WasmPlugin> {
        let mut store = Store::new(&self.linked.engine, self.template.state())?;
        let linked = &self.linked;
        let instance = linked
            .linker
            .instantiate(&mut store, &linked.component)
            .await?;
        // Its formats, jobs and commands get an instance of their own
        // (`side.rs`).
        if self.template.jobs
            || formats::Guest::new(&instance).is_ok()
            || commands::Guest::new(&instance).is_ok()
        {
            let template = &self.template;
            let (name, id) = (template.name.clone(), template.id.clone());
            let (limits, jobs) = (template.limits, template.jobs);
            let source = crate::side::Source {
                engine: linked.engine.clone(),
                linker: Rc::clone(&linked.linker),
                component: linked.component.clone(),
                state: Box::new(move || new_state(&name, &id, limits, jobs)),
            };
            crate::side::start(&self.template.side, source).await;
        }
        self.started(store, instance)
    }

    /// Starts the plugin on a worker of its own (`calls/worker.rs`), and
    /// waits for what it adds. Its formats, jobs and commands get another
    /// (`lane.rs`).
    #[cfg(target_arch = "wasm32")]
    pub async fn start_async(mut self) -> crate::engine::Result<WasmPlugin> {
        let seed = Seed {
            bytes: Arc::clone(&self.linked.bytes),
            name: self.template.name.clone(),
            id: self.id().to_owned(),
            limits: self.template.limits,
            jobs: self.template.jobs,
        };
        let (calls, began) = Calls::start(seed.clone()).await?;
        if self.template.jobs || self.linked.works {
            self.template.lane = Some(crate::lane::Lane::new(seed));
        }
        Ok(self.assembled(calls, began))
    }

    /// The rest of starting, once instantiated: asks the plugin what it
    /// adds, and hands its store to its thread.
    #[cfg(not(target_arch = "wasm32"))]
    fn started(
        self,
        store: Store<State>,
        instance: crate::engine::ComponentInstance,
    ) -> crate::engine::Result<WasmPlugin> {
        let limits = self.template.limits;
        let (running, began) = begin(
            store,
            &instance,
            limits,
            #[cfg(not(wcmp))]
            &self.template,
        )?;
        // From here on, its calls are made on its own thread.
        let calls = Calls::start(running, self.template.name.clone())
            .map_err(|e| crate::engine::format_err!("can't start its thread: {e}"))?;
        Ok(self.assembled(calls, began))
    }

    /// The plugin, started, its calls made through `calls`.
    fn assembled(self, calls: Calls, began: Began) -> WasmPlugin {
        let Self {
            template,
            path,
            cached,
            rights,
            manifest,
            ..
        } = self;
        let Began {
            registered,
            hears_events,
            takes_answers,
        } = began;
        let limits = template.limits;
        let owners = registered
            .panels
            .iter()
            .map(|p| Owner::Panel(p.id.clone()))
            .chain(registered.tools.iter().map(|t| Owner::Tool(t.id.clone())))
            .collect();
        let (change_sender, change_receiver) = std::sync::mpsc::channel();
        WasmPlugin {
            path,
            cached,
            rights,
            manifest,
            instance: Rc::new(Instance {
                looks: RefCell::new(crate::registry::Looks::of(&registered)),
                change_sender,
                change_receiver,
                looks_changed: Cell::new(0),
                seen: Cell::new(crate::seen::Seen::default()),
                calls,
                outbox: RefCell::default(),
                template: Arc::new(template),
                ticks: ticks(limits.time),
                changes: Cell::new(0),
                answers: crate::answer::Answers::new(),
                shows: crate::answer::Answers::new(),
                left: RefCell::new(Vec::new()),
                owners,
                settings: RefCell::default(),
                saved: RefCell::default(),
                hears_events,
                takes_answers,
                hook_asks: RefCell::default(),
                started_job: Cell::default(),
                watching: RefCell::default(),
                after_jobs: crate::job::AfterJobs::new(),
                runs: RefCell::default(),
                panel_colors: RefCell::default(),
                step_key: Cell::default(),
                previews: crate::preview::Previews::default(),
                tints: crate::tint::Tints::default(),
            }),
            registered,
        }
    }
}

/// What a started plugin said it adds, and which optional calls it hears.
pub(crate) struct Began {
    registered: Registered,
    /// It exports `events`.
    hears_events: bool,
    /// It exports `answering`.
    takes_answers: bool,
}

/// Finds the exports of the plugin instantiated in `store` and asks it what
/// it adds, on this thread.
pub(crate) fn begin(
    mut store: Store<State>,
    instance: &crate::engine::ComponentInstance,
    limits: Limits,
    #[cfg(not(wcmp))] template: &Template,
) -> crate::engine::Result<(Running, Began)> {
    // Each export is looked up on its own: a component built for the
    // `plugin` world has only menus. (A macro, since each interface's
    // `Guest` is a different type.)
    #[cfg(not(wcmp))]
    macro_rules! export {
        ($interface:ident) => {
            match $interface::GuestIndices::new(&template.pre) {
                Ok(indices) => Some(indices.load(&mut store, instance)?),
                Err(_) => None,
            }
        };
    }
    #[cfg(wcmp)]
    macro_rules! export {
        ($interface:ident) => {
            $interface::Guest::new(instance).ok()
        };
    }
    let about = export!(about)
        .ok_or_else(|| crate::engine::format_err!("the plugin doesn't export `about`"))?;
    let menus = export!(menus);
    let panels = export!(panels);
    let sections = export!(sections);
    let actions = export!(actions);
    let tools = export!(tools);
    let events = export!(events);
    let hears_events = events.is_some();
    let answering = export!(answering);
    let takes_answers = answering.is_some();
    store.data_mut().requests.answering = takes_answers;
    deadline(&mut store, ticks(limits.time));
    store.data_mut().registry.runs_commands = export!(commands).is_some();
    // What it adds, through the registrar lent to `register`.
    store.data_mut().registry.begin();
    let registering =
        crate::engine::now(about.call_register(&mut store, crate::engine::Resource::new_borrow(0)));
    let registered = store.data_mut().registry.end();
    if let Err(why) = registering? {
        crate::engine::bail!("its `register` failed: {why}");
    }
    let running = Running {
        store,
        menus,
        panels,
        sections,
        actions,
        tools,
        events,
        answering,
    };
    let began = Began {
        registered,
        hears_events,
        takes_answers,
    };
    Ok((running, began))
}

/// The contract version in an import's or export's name, as
/// `gausswerk:plugin/host@0.3.0` has it; `None` for other packages' (WASI).
pub(crate) fn contract_version(name: &str) -> Option<&str> {
    let (_, version) = name.strip_prefix(crate::rights::PACKAGE)?.split_once('@')?;
    Some(version)
}

/// Whether a guest built for contract `version` can run in this host: the
/// same minor version (0.3), and a patch version no later than the host's.
/// (A later 0.3 guest may use what this host doesn't have yet, which
/// linking would refuse, with a less clear message.)
pub(crate) fn compatible(version: &str) -> bool {
    let parts = |v: &str| -> Option<(u32, u32, u32)> {
        let mut numbers = v.split('.').map(|n| n.parse().ok());
        Some((numbers.next()??, numbers.next()??, numbers.next()??))
    };
    match (parts(version), parts(WIT_VERSION)) {
        (Some((a, b, c)), Some((x, y, z))) => (a, b) == (x, y) && c <= z,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guests_of_this_minor_version_and_no_later_patch_are_run() {
        assert_eq!(WIT_VERSION, "0.3.1", "update these cases with the version");
        assert!(compatible("0.3.0"));
        assert!(compatible("0.3.1"));
        // A guest built for a later host may use what this one lacks.
        assert!(!compatible("0.3.2"));
        assert!(!compatible("0.2.3"));
        assert!(!compatible("0.4.0"));
        assert!(!compatible("1.3.0"));
        assert!(!compatible("0.3"));
        assert!(!compatible("0.3.0-rc1"));
        assert_eq!(
            contract_version("gausswerk:plugin/host@0.3.0"),
            Some("0.3.0")
        );
        assert_eq!(contract_version("wasi:cli/stderr@0.2.6"), None);
        assert_eq!(contract_version("gausswerk:plugin/host"), None);
    }
}
