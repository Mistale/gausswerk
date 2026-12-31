//! The instance handle: a started component's store on its thread, the
//! UI's side of it that menu items, panels and tools call through, and the
//! template a fresh instance is started from for formats and jobs.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::sync::{Arc, mpsc};
#[cfg(not(wcmp))]
use std::time::Duration;

#[cfg(wcmp)]
use gw_plugin_api::gw_core::progress::Progress;
use gw_plugin_api::gw_core::{Base, Document, Named, SelectionShape, ShaderColors, ShaderFilter};
use gw_plugin_api::{EditorContext, JobHandle, RunState, SelectionStep, StepKey};
#[cfg(not(wcmp))]
use wasmtime::StoreLimitsBuilder;
#[cfg(not(wcmp))]
use wasmtime::component::InstancePre;

use crate::answer::{Answer, Asking, Caller, Pending, Reply};
#[cfg(not(wcmp))]
use crate::bindings::exports::gausswerk::plugin::formats;
use crate::bindings::exports::gausswerk::plugin::{
    actions, answering, events, menus, panels, sections, tools,
};
#[cfg(not(wcmp))]
use crate::bindings::exports::gausswerk::plugin::{commands, jobs};
use crate::calls::Calls;
use crate::cause::Cause;
#[cfg(not(wcmp))]
use crate::deadline;
use crate::edit::Labeled;
use crate::engine::{HostResult, Resource, ResourceTable, Store};
use crate::host::{Lent, LentDocument, State};
use crate::registry::{Change, Looks, MenuLook, ToolLook};
use crate::seen::Seen;
#[cfg(not(wcmp))]
use crate::ticks;
use crate::viewport::{Camera, Mark};
use crate::widget::{Event, Widget};
use crate::{Action, Limits, allowing, shader_colors, shader_parts};

pub(crate) mod event_calls;
mod menu_calls;
mod panel_calls;
mod tool_calls;

/// What starting an instance of a plugin takes. Unlike an [`Instance`], it
/// can be shared with worker threads (`Send + Sync`, in an `Arc`), so
/// formats and jobs keep one and start a fresh instance from it for each
/// file or job.
pub(crate) struct Template {
    /// The plugin's file name, to tag its log lines.
    pub(crate) name: String,
    /// The plugin's id ([`crate::Manifest::id`]).
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) id: String,
    /// The component, compiled and linked.
    #[cfg(not(wcmp))]
    pub(crate) pre: InstancePre<State>,
    pub(crate) limits: Limits,
    /// Where its `formats` exports are, if it has them.
    #[cfg(not(wcmp))]
    pub(crate) formats: Option<formats::GuestIndices>,
    #[cfg(not(wcmp))]
    pub(crate) jobs: Option<jobs::GuestIndices>,
    #[cfg(not(wcmp))]
    pub(crate) commands: Option<commands::GuestIndices>,
    /// Whether it exports `jobs`, so it may ask for one.
    #[cfg(wcmp)]
    pub(crate) jobs: bool,
    /// Its formats' and jobs' instance, on wcmp natively (see `side.rs`).
    #[cfg(all(wcmp, not(target_arch = "wasm32")))]
    pub(crate) side: crate::side::Key,
    /// Its formats' and jobs' worker, on the web, if it has either
    /// (`lane.rs`).
    #[cfg(target_arch = "wasm32")]
    pub(crate) lane: Option<crate::lane::Lane>,
}

/// The data of a store for one instance of the plugin `id` in the file
/// `name`, which exports `jobs` if `jobs`.
pub(crate) fn new_state(name: &str, id: &str, limits: Limits, jobs: bool) -> State {
    State {
        name: name.to_owned(),
        id: id.to_owned(),
        // Its stderr goes to the log, so a guest's panic message shows
        // tagged with its name.
        stderr: crate::stderr::StderrLines::new(name),
        table: ResourceTable::new(),
        #[cfg(not(wcmp))]
        limits: StoreLimitsBuilder::new().memory_size(limits.memory).build(),
        file: Default::default(),
        builders: crate::room::Room::new(limits.host_memory),
        files: Default::default(),
        job: crate::job::JobState::new(jobs),
        edit: crate::edit::EditState::new(limits.host_memory),
        tool: Default::default(),
        app: Default::default(),
        requests: Default::default(),
        registry: Default::default(),
        ui: Default::default(),
        view: Default::default(),
        open_files: 0,
        event: None,
        seen: Seen::default(),
    }
}

impl Template {
    /// The data of a store for one instance.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn state(&self) -> State {
        #[cfg(not(wcmp))]
        let jobs = self.jobs.is_some();
        #[cfg(wcmp)]
        let jobs = self.jobs;
        new_state(&self.name, &self.id, self.limits, jobs)
    }

    /// A store for one instance, with the plugin's limits.
    #[cfg(not(wcmp))]
    pub(crate) fn store(&self) -> Store<State> {
        let mut store = Store::new(self.pre.engine(), self.state());
        store.limiter(|state| &mut state.limits);
        store
    }

    /// Makes `call` on the plugin's worker for formats and jobs (`lane.rs`),
    /// or natively on its side instance (`side.rs`), with its time limit
    /// and a job's `progress`. A trap ends only the side instance: the
    /// plugin's menus, panels and tools carry on.
    #[cfg(wcmp)]
    pub(crate) fn call(
        &self,
        call: crate::call::Call,
        progress: Option<&Progress>,
    ) -> Result<crate::call::Return, String> {
        let limit = call.limit(&self.limits);
        #[cfg(target_arch = "wasm32")]
        {
            let lane = (self.lane.as_ref()).ok_or("the plugin has no formats or jobs")?;
            lane.call(&self.name, call, limit, progress)
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let (room, progress) = (self.limits.host_memory, progress.cloned());
            crate::side::call(&self.side, &self.name, limit, move |side| {
                call.run(side, room, progress)
            })
        }
    }

    /// Calls `f` with a fresh instance's `formats` exports, for up to
    /// `limit`, and returns what it does. A trap ends only this instance:
    /// the plugin's others carry on.
    #[cfg(not(wcmp))]
    pub(crate) fn formats_call<R>(
        &self,
        limit: Duration,
        f: impl FnOnce(&formats::Guest, &mut Store<State>) -> HostResult<R>,
    ) -> Result<R, String> {
        let indices = self.formats.as_ref().ok_or("the plugin has no formats")?;
        // A closure, so `?` can be used on wasmtime's errors inside it, and
        // they be turned into messages in one place below.
        let run = || -> HostResult<R> {
            let mut store = self.store();
            deadline(&mut store, ticks(limit));
            let instance = self.pre.instantiate(&mut store)?;
            let guest = indices.load(&mut store, &instance)?;
            f(&guest, &mut store)
        };
        run().unwrap_or_else(|trap| {
            let why = format!("{trap:#}");
            log::error!("{}: {why}", self.name);
            Err(format!("the plugin stopped: {why}"))
        })
    }
}

/// A loaded component, shared by its menu items, panels and tools. Its
/// store is on a thread of its own (see `calls.rs`): this is the UI's side.
pub(crate) struct Instance {
    /// Sends its calls to its thread.
    pub(crate) calls: Calls,
    /// The calls asked for since the last were sent: sent at the end of
    /// the frame ([`Instance::send`]), after its edits, each with a
    /// snapshot of the document as they left it. (Sent earlier, a call
    /// still running when the edits are made would make them copy what
    /// they change, as its snapshot still holds it.)
    pub(crate) outbox: RefCell<Vec<Outgoing>>,
    /// What the app says about the scene, as the frame hook last saw it,
    /// lent with the document.
    pub(crate) seen: Cell<Seen>,
    /// For the formats and jobs, which run in instances of their own.
    pub(crate) template: Arc<Template>,
    /// Each call's time limit, in clock ticks.
    pub(crate) ticks: u64,
    /// Counts the calls that may change what the plugin shows (menu
    /// items, events, loaded settings), so views, overlays and tool
    /// options kept from before can tell they're out of date.
    pub(crate) changes: Cell<u64>,
    /// The answers to its menu items, panels' events and tools' hits, for
    /// its frame hook to do.
    pub(crate) answers: crate::answer::Answers,
    /// Its view-only menu items' answers, done also while edits can't be made.
    pub(crate) shows: crate::answer::Answers,
    /// The answers still to come to a tool's calls when it was
    /// deactivated, and which: the frame hook makes their edits.
    pub(crate) left: RefCell<Vec<(Caller, Pending<crate::tool::ToolAnswer>)>>,
    /// Its panels and tools, whose settings are kept.
    pub(crate) owners: Vec<Owner>,
    /// Their settings, asked for again after each change.
    pub(crate) settings: RefCell<Asking<u64, SettingsAnswer>>,
    /// It exports `events`, so it's told what happens.
    pub(crate) hears_events: bool,
    /// The GPU work its finished jobs handed back, for its frame hook.
    pub(crate) after_jobs: crate::job::AfterJobs,
    /// It exports `answering`, so its requests are made.
    pub(crate) takes_answers: bool,
    /// The looks of its menu items and tools as its calls changed them
    /// ([`Self::take_changes`]).
    pub(crate) looks: RefCell<Looks>,
    /// Where its calls send the changes they made through kept handles,
    /// and where they come in.
    pub(crate) change_sender: mpsc::Sender<Vec<Change>>,
    pub(crate) change_receiver: mpsc::Receiver<Vec<Change>>,
    /// How many times changes came in: an item that saw this many since
    /// its last look has the latest.
    pub(crate) looks_changed: Cell<u64>,
    /// The requests its calls made (menu items', panels', tools' and
    /// `answered`), for the frame hook to ask the app for, with whose they
    /// are (to tag a failure) and the ids the plugin was given. Through the
    /// hook, whose frame comes whether or not a panel is shown or a tool
    /// active (see `requests.rs`).
    pub(crate) hook_asks: RefCell<Vec<(Caller, u64, crate::requests::Ask)>>,
    /// One of its calls started a job since the frame hook last asked.
    pub(crate) started_job: Cell<bool>,
    /// The jobs whose ends the plugin asked to hear, for the frame hook to
    /// ask the app for: the id the plugin was given, whose call started it
    /// and its handle.
    pub(crate) watching: RefCell<Vec<(u64, Caller, JobHandle)>>,
    /// Their settings as last answered, for the app to save.
    pub(crate) saved: RefCell<BTreeMap<Owner, String>>,
    /// Where the last run of each command, a panel or a tool, is: none
    /// before its first.
    pub(crate) runs: RefCell<BTreeMap<Owner, RunState>>,
    /// The colors (`set-splat-colors`) its panels' calls set (an event's,
    /// an answer's to what one asked), by the
    /// panel's id, for the panel to set with its own context: the app
    /// keeps a panel's colors only while it's open, and tells them by the
    /// context they're set with. Set by the frame hook, the hook's would
    /// stay.
    pub(crate) panel_colors: RefCell<BTreeMap<String, Option<ShaderColors>>>,
    /// The key of the last `replace-step` made: the plugin's, and the app's
    /// for it ([`Self::step_key`]).
    pub(crate) step_key: Cell<Option<(u64, StepKey)>>,
    pub(crate) previews: crate::preview::Previews,
    pub(crate) tints: crate::tint::Tints,
}

/// A started component's store and the exports called on it, on its
/// thread.
pub(crate) struct Running {
    pub(crate) store: Store<State>,
    pub(crate) menus: Option<menus::Guest>,
    pub(crate) panels: Option<panels::Guest>,
    pub(crate) sections: Option<sections::Guest>,
    pub(crate) actions: Option<actions::Guest>,
    pub(crate) tools: Option<tools::Guest>,
    pub(crate) events: Option<events::Guest>,
    pub(crate) answering: Option<answering::Guest>,
}

/// A panel or tool, by id, whose settings are kept.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Owner {
    Panel(String),
    Tool(String),
}

/// Each panel's and tool's answer to `save-settings`.
pub(crate) type SettingsAnswer = Vec<(Owner, Result<Option<String>, CallError>)>;

/// Why a call failed.
#[derive(Debug)]
pub enum CallError {
    /// The plugin returned an error.
    Plugin(String),
    /// The plugin trapped (and is now switched off), or was already.
    Trapped(String),
}

impl std::fmt::Display for CallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Plugin(message) => f.write_str(message),
            Self::Trapped(message) => write!(f, "the plugin stopped: {message}"),
        }
    }
}

/// A call asked for, to send with the document as the frame left it (if
/// one is open). On the UI's side, so not `Send` itself.
pub(crate) type Outgoing = Box<dyn FnOnce(&Calls, Option<&Lent>)>;

/// Whether a call takes the document.
#[derive(Clone, Copy, Debug)]
pub(crate) enum On {
    /// It does, and isn't made with none open.
    Document,
    /// It does if one is open.
    DocumentIfOpen,
    Nothing,
}

/// What a call into a tool does on the plugin's thread: `input`,
/// `picked`, `gizmo-moved`, `command` or `set-option`, with its
/// arguments moved in.
pub(crate) type ToolCall =
    dyn FnOnce(&mut Store<State>, &tools::Guest, Resource<LentDocument>) -> HostResult + Send;

impl Instance {
    /// Why the plugin was switched off, if it was.
    pub(crate) fn broken(&self) -> Option<&str> {
        self.calls.broken()
    }

    pub(crate) fn changed(&self) {
        self.changes.set(self.changes.get() + 1);
    }

    /// Asks for `outgoing` to be sent at the end of the frame.
    fn post(&self, outgoing: impl FnOnce(&Calls, Option<&Lent>) + 'static) {
        self.outbox.borrow_mut().push(Box::new(outgoing));
    }

    /// Sends the calls asked for since the last time, in order, those that
    /// take the document with `doc` (as the frame's edits left it). Called
    /// by the frame hook at the end of each frame, and by [`crate::WasmPlugin`]'s
    /// own calls.
    pub(crate) fn send(&self, doc: Option<&Document>) {
        let outgoing = std::mem::take(&mut *self.outbox.borrow_mut());
        if outgoing.is_empty() {
            return;
        }
        let lent = doc.map(|doc| Lent {
            doc: doc.snapshot(),
            seen: self.seen.get(),
        });
        for outgoing in outgoing {
            outgoing(&self.calls, lent.as_ref());
        }
    }

    /// Makes a call (`f`), `on` the document or not, once sent; `deliver`
    /// gets its answer, or an error if it needs the document and none is
    /// open by then. The changes the call made through the plugin's kept
    /// handles go to the UI's side before its answer does.
    fn call<R: Send + 'static>(
        &self,
        on: On,
        f: impl FnOnce(&mut Running, Resource<LentDocument>) -> crate::engine::Result<R>
        + Send
        + 'static,
        deliver: impl FnOnce(Result<R, CallError>) + Send + 'static,
    ) {
        let ticks = self.ticks;
        let changes = self.change_sender.clone();
        let f = move |running: &mut Running, doc| {
            let result = f(running, doc);
            let made = running.store.data_mut().registry.take_changes();
            if !made.is_empty() {
                // Dropped with the UI's side, which no longer needs them.
                let _ = changes.send(made);
            }
            result
        };
        self.post(move |calls, doc| match (on, doc) {
            (On::Document, None) => {
                deliver(Err(CallError::Plugin("no document is open".into())));
            }
            (On::Document | On::DocumentIfOpen, doc) => {
                calls.call(ticks, doc.cloned(), f, deliver);
            }
            (On::Nothing, _) => calls.call(ticks, None, f, deliver),
        });
    }

    /// Makes a call (`f`), `on` the document or not, whose answer
    /// (or why it failed) is to come.
    fn ask_flat<R: Send + 'static>(
        &self,
        on: On,
        f: impl FnOnce(&mut Running, Resource<LentDocument>) -> HostResult<R, CallError>
        + Send
        + 'static,
    ) -> Pending<Result<R, CallError>> {
        let (deliver, pending) = crate::answer::pending();
        let deliver =
            move |answer: Result<Result<R, CallError>, CallError>| deliver(answer.and_then(|r| r));
        self.call(on, f, deliver);
        pending
    }

    /// Makes a call (`f`) that answers nothing. A trap is logged, and
    /// switches the plugin off.
    fn tell(
        &self,
        f: impl FnOnce(&mut Running, Resource<LentDocument>) -> crate::engine::Result<()>
        + Send
        + 'static,
    ) {
        self.call(On::Nothing, f, |_| {});
    }

    /// The changes the plugin's calls made to its menu items and tools,
    /// applied to their looks.
    fn take_changes(&self) {
        let mut looks = self.looks.borrow_mut();
        for changes in self.change_receiver.try_iter() {
            for change in changes {
                looks.apply(change);
            }
            self.looks_changed.set(self.looks_changed.get() + 1);
        }
    }

    /// Menu item `index`'s look as the plugin's calls left it, if changes
    /// came in since `seen` said, which is brought up to date: an item
    /// asks every frame, and its look almost never changes.
    pub(crate) fn menu_look(&self, index: usize, seen: &mut u64) -> Option<MenuLook> {
        self.take_changes();
        let changed = self.looks_changed.get();
        if changed == *seen {
            return None;
        }
        *seen = changed;
        self.looks.borrow().menu_items.get(index).cloned()
    }

    /// `f` of tool `index`'s look as the plugin's calls left it.
    pub(crate) fn with_tool_look<R>(&self, index: usize, f: impl FnOnce(&ToolLook) -> R) -> R {
        self.take_changes();
        let looks = self.looks.borrow();
        match looks.tools.get(index) {
            Some(look) => f(look),
            None => f(&ToolLook::default()),
        }
    }

    /// Makes a call that may edit (`f`, a menu item, a panel's event, an
    /// answer, a tool's `deactivate`) on `doc`, and hands `deliver` what
    /// it asked for.
    fn call_editing(
        &self,
        f: impl FnOnce(&mut Running, Resource<LentDocument>) -> HostResult + Send + 'static,
        deliver: impl FnOnce(Result<Reply, CallError>) + Send + 'static,
    ) {
        self.changed();
        let call = move |running: &mut Running, doc| {
            let returned = f(running, doc)?;
            let base = crate::host::base()?;
            // Taken now, with the answer they belong to: the store's next
            // call starts with none. (A failed call leaves none: see
            // `edit::allowing`.)
            let asked = Reply::take(base, &mut running.store);
            Ok(returned.map(|()| asked))
        };
        let deliver = move |reply: Result<Result<Reply, String>, CallError>| {
            deliver(reply.and_then(|r| r.map_err(CallError::Plugin)))
        };
        self.call(On::Document, call, deliver);
    }

    /// Tells panel `panel` what the user did; `deliver` gets its reply.
    pub(crate) fn update(
        &self,
        panel: &str,
        event: &Event,
        deliver: impl FnOnce(Result<Reply, CallError>) + Send + 'static,
    ) {
        let (panel, event) = (panel.to_owned(), event.clone());
        let call = move |Running { store, panels, .. }: &mut Running, doc| {
            let panels = panels.as_ref().expect(NO_PANELS);
            lending(
                store,
                |state| {
                    state.ui.lend(Some(event));
                    state.edit.may_preview = true;
                },
                |store| {
                    allowing(store, |store| {
                        let event = Resource::new_borrow(0);
                        crate::requests::by_the_user(store, |store| {
                            crate::engine::now(panels.call_update(store, &panel, event, doc))
                        })
                    })
                },
            )
        };
        self.call_editing(call, deliver);
    }

    /// Tells the plugin the answer to its request `id`, which `from`'s
    /// call made, and sends what it asks for to the frame hook. It may open a
    /// preview if `from` is a tool or a panel, whose it is then.
    pub(crate) fn ask_answered(&self, from: &Caller, id: u64, answer: crate::requests::Answered) {
        let (may_preview, cause) = (from.owner.is_some(), from.cause);
        let call = move |running: &mut Running, doc| {
            let Running {
                store, answering, ..
            } = running;
            let answering = answering
                .as_ref()
                .expect("only plugins that take answers ask");
            let lend = |state: &mut State| {
                state.edit.may_preview = may_preview;
                state.seen.cause = cause;
            };
            lending(store, lend, |store| {
                crate::requests::answering(store, id, answer, |store| {
                    allowing(store, |store| {
                        crate::engine::now(answering.call_answered(store, id, doc))
                    })
                })
            })
        };
        self.call_editing(call, self.answers.deliver(from, false));
    }

    /// Takes the colors `reply` sets out of it if `from` is one of the
    /// plugin's panels, for that panel to set (`panel_colors`); says
    /// whether it took any.
    pub(crate) fn keep_panel_colors(&self, from: &Caller, reply: &mut Reply) -> bool {
        let Some(panel) = from.panel_id() else {
            return false;
        };
        let (colors, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut reply.actions)
            .into_iter()
            .partition(|action| matches!(action, Action::SetSplatColors(_)));
        reply.actions = rest;
        let mut kept = self.panel_colors.borrow_mut();
        let took = !colors.is_empty();
        for action in colors {
            if let Action::SetSplatColors(shader) = action {
                kept.insert(panel.to_owned(), shader.map(shader_colors));
            }
        }
        took
    }

    /// Keeps the requests `reply` made, for the frame hook to ask for,
    /// `from`'s; dropped if the plugin doesn't take answers.
    pub(crate) fn keep_asks(&self, from: &Caller, reply: &mut Reply) {
        let asks = std::mem::take(&mut reply.asks);
        if self.takes_answers {
            let asks = asks.into_iter().map(|(id, r)| (from.clone(), id, r));
            self.hook_asks.borrow_mut().extend(asks);
        }
    }

    /// Takes what `reply`, to a call of `from`'s, says of its preview
    /// ([`crate::preview::Previews::hear`]).
    pub(crate) fn hear_preview(&self, from: &Caller, reply: &mut Reply) {
        self.previews.hear(from, reply, |key| self.step_key(key));
    }

    /// Asks for `edit`, made on `base`, as its step says.
    pub(crate) fn make(&self, edit: Labeled, base: Base, ctx: &mut EditorContext<'_>) {
        let Labeled {
            label: name,
            edit,
            replaces,
            joins,
        } = edit;
        let named = Named {
            name,
            edit,
            base,
            joins,
        };
        match replaces {
            Some(key) => ctx.replace_edit(self.step_key(key), named),
            None => ctx.edit_named(named),
        }
    }

    /// The app's key for the plugin's `key`. Only the last is kept: a step is
    /// replaced only while it's the last thing that changed the document.
    fn step_key(&self, key: u64) -> StepKey {
        let kept = self.step_key.get().filter(|(of, _)| *of == key);
        let (_, step) = kept.unwrap_or_else(|| (key, StepKey::new()));
        self.step_key.set(Some((key, step)));
        step
    }

    /// Does what a GPU action (`select-by-filter`, `set-splat-colors`) asks.
    /// Also for those a job or a tool's hits asked for, done once their edit
    /// is made (see `edit::Outcome`). Other actions are left to the caller.
    pub(crate) fn apply_gpu(&self, action: Action, ctx: &mut EditorContext<'_>) {
        match action {
            Action::SelectByFilter {
                shader,
                mode,
                label,
                replaces,
                joins,
            } => {
                let (source, params) = shader_parts(shader);
                let filter = ShaderFilter { source, params };
                self.previews.note_selection();
                ctx.select(SelectionStep {
                    mode,
                    label: Some(label),
                    amend: replaces.map(|key| self.step_key(key)),
                    joins,
                    ..SelectionStep::new(SelectionShape::Shader(Arc::new(filter)))
                });
            }
            Action::SetSplatColors(shader) => ctx.set_splat_colors(shader.map(shader_colors)),
            Action::SetFaceTint(_)
            | Action::SetSplatTint(..)
            | Action::Status(_)
            | Action::Warn(_) => {}
        }
    }

    /// Does what a call of `from`'s asked for: its edits, each an undo step of its own,
    /// then its GPU work and status, then what it asked of the app, then
    /// the job it started, if any; and says whether it started one. Its
    /// edits are made after those asked for earlier in the frame.
    pub(crate) fn finish(&self, from: &Caller, reply: Reply, ctx: &mut EditorContext<'_>) -> bool {
        let Reply {
            actions,
            edits,
            job,
            requests,
            base,
            ..
        } = reply;
        for edit in edits {
            self.make(edit, base, ctx);
        }
        for action in actions {
            match action {
                Action::Status(message) => ctx.say(message),
                gpu => self.apply_gpu(gpu, ctx),
            }
        }
        for request in requests {
            crate::app_control::apply(request, ctx);
        }
        let started = job.is_some();
        self.started_job.set(self.started_job.get() || started);
        if let Some(request) = job {
            let ended = request.ended;
            let handle = crate::job::start(ctx, &self.template, request, &self.after_jobs);
            // Asked for by the frame hook, which hears it whoever started
            // the job.
            if let Some(id) = ended {
                self.watching.borrow_mut().push((id, from.clone(), handle));
            }
        }
        started
    }

    /// Tells tool `tool`, `from`, it was deactivated: what it holds lands
    /// then, as one undo step named after it, made by the frame hook.
    pub(crate) fn deactivate(&self, from: &Caller, tool: &str) {
        let tool = tool.to_owned();
        let call = move |Running { store, tools, .. }: &mut Running, doc| {
            let tools = tools.as_ref().expect(NO_TOOLS);
            allowing(store, |store| {
                crate::engine::now(tools.call_deactivate(store, &tool, doc))
            })
        };
        self.call_editing(call, self.answers.deliver(from, true));
    }

    /// Asks for tool `tool`'s options, or why they can't be shown.
    pub(crate) fn ask_options(&self, tool: &str) -> Pending<Result<Vec<Widget>, CallError>> {
        let tool = tool.to_owned();
        self.ask_flat(On::Document, move |Running { store, tools, .. }, doc| {
            let tools = tools.as_ref().expect(NO_TOOLS);
            store.data_mut().ui.begin();
            let viewed = crate::engine::now(tools.call_options(
                &mut *store,
                &tool,
                Resource::new_borrow(0),
                doc,
            ));
            let widgets = store.data_mut().ui.end();
            Ok(viewed?.and(widgets).map_err(CallError::Plugin))
        })
    }

    pub(crate) fn load_settings(&self, panel: &str, saved: &str) {
        self.changed();
        let (panel, saved) = (panel.to_owned(), saved.to_owned());
        self.tell(move |Running { store, panels, .. }, _| {
            let panels = panels.as_ref().expect(NO_PANELS);
            crate::engine::now(panels.call_load_settings(store, &panel, &saved))
        });
    }

    /// Hands tool `tool` its saved settings. A change: its options are
    /// asked for again.
    pub(crate) fn load_tool_settings(&self, tool: &str, saved: &str) {
        self.changed();
        let (tool, saved) = (tool.to_owned(), saved.to_owned());
        self.tell(move |Running { store, tools, .. }, _| {
            let tools = tools.as_ref().expect(NO_TOOLS);
            crate::engine::now(tools.call_load_tool_settings(store, &tool, &saved))
        });
    }

    /// Leaves the answers still to come of the tool `from`, deactivated, to
    /// the frame hook.
    pub(crate) fn leave_answers(
        &self,
        from: &Caller,
        answers: impl IntoIterator<Item = Pending<crate::tool::ToolAnswer>>,
    ) {
        let left = answers.into_iter().map(|a| (from.clone(), a));
        self.left.borrow_mut().extend(left);
    }

    /// Hands those left answers that have come to the frame hook, for their
    /// edits: the rest of what they say (marks, a stroke, picks, a gizmo, a
    /// preview) is for a tool no longer active, and dropped.
    pub(crate) fn adopt_left_answers(&self) {
        self.left.borrow_mut().retain(|(from, pending)| {
            let Some(answer) = pending.try_take() else {
                return true;
            };
            // What it asked the GPU for too: the frame hook asks for it.
            let reply = answer.map(|r| Reply {
                preview: None,
                ..r.reply
            });
            self.answers.send(Answer {
                from: from.clone(),
                reply: reply.map_err(CallError::Plugin),
                one_step: false,
                run: false,
                undone: None,
            });
            false
        });
    }

    /// Asks for its panels' and tools' settings again if it changed since
    /// they were last asked for, and keeps those that have come.
    #[expect(
        clippy::excessive_nesting,
        reason = "calls on the plugin's thread, each a closure in the one that makes it"
    )]
    pub(crate) fn refresh_settings(&self) {
        let mut settings = self.settings.borrow_mut();
        settings.ask_for(self.changes.get(), || {
            let (deliver, pending) = crate::answer::pending();
            let (owners, ticks) = (self.owners.clone(), self.ticks);
            // All in one go on the plugin's thread, each a call of its own.
            self.post(move |calls, _| {
                calls.submit(move |running, shared| {
                    let save = |running: &mut Running, owner: &Owner| {
                        running.call(shared, ticks, None, |running, _| {
                            let Running {
                                store,
                                panels,
                                tools,
                                ..
                            } = running;
                            match owner {
                                Owner::Panel(id) => {
                                    let panels = panels.as_ref().expect(NO_PANELS);
                                    crate::engine::now(panels.call_save_settings(store, id))
                                }
                                Owner::Tool(id) => {
                                    let tools = tools.as_ref().expect(NO_TOOLS);
                                    crate::engine::now(tools.call_save_tool_settings(store, id))
                                }
                            }
                        })
                    };
                    let answers = owners
                        .into_iter()
                        .map(|owner| {
                            let answer = save(running, &owner);
                            (owner, answer)
                        })
                        .collect();
                    deliver(answers);
                })
            });
            pending
        });
        let Some(answers) = settings.answer() else {
            return;
        };
        let mut saved = self.saved.borrow_mut();
        for (owner, answer) in answers {
            match answer {
                Ok(Some(settings)) => {
                    saved.insert(owner, settings);
                }
                // Nothing to keep: the app keeps what it saved before.
                Ok(None) => {
                    saved.remove(&owner);
                }
                // A trap has been logged, and has switched the plugin off
                // (see `saved_settings`).
                Err(_) => {}
            }
        }
    }

    /// `owner`'s settings to save, as last answered (asked for again first
    /// if out of date: the answer is used once it has come). None once the
    /// plugin has stopped, whose state may be half updated: the app keeps
    /// what it saved before.
    pub(crate) fn saved_settings(&self, owner: &Owner) -> Option<String> {
        self.refresh_settings();
        if self.broken().is_some() {
            return None;
        }
        self.saved.borrow().get(owner).cloned()
    }
}

/// Calls `f` with what `lend` puts in the store lent to it, and takes
/// everything lent back once it returns.
fn lending<R>(
    store: &mut Store<State>,
    lend: impl FnOnce(&mut State),
    f: impl FnOnce(&mut Store<State>) -> R,
) -> R {
    lend(store.data_mut());
    let result = f(store);
    let state = store.data_mut();
    state.view.input = None;
    state.view.camera = None;
    state.tool.pick = None;
    state.tool.hits = None;
    state.tool.drag = None;
    state.view.handle_drag = None;
    state.ui.lend(None);
    state.edit.may_preview = false;
    state.event = None;
    state.seen.cause = Cause::User;
    result
}

/// Tool `tool`'s marks, as `camera` sees the scene (`tools.marks`):
/// none to keep those drawn. Outside [`allowing`]: nothing can be asked
/// of the app.
fn marks_of(
    store: &mut Store<State>,
    tools: &tools::Guest,
    tool: &str,
    camera: Camera,
    doc: Resource<LentDocument>,
) -> HostResult<Option<Vec<crate::viewport::Mark>>> {
    lending(
        store,
        |state| state.view.camera = Some(camera),
        |store| {
            painting(store, |store| {
                let (camera, painter) = (Resource::new_borrow(0), Resource::new_borrow(0));
                crate::engine::now(tools.call_marks(store, tool, camera, painter, doc))
            })
        },
    )
}

/// Calls `f` with a painter lent, and takes the marks it drew (none: keep
/// those drawn), or why they can't be drawn.
fn painting(
    store: &mut Store<State>,
    f: impl FnOnce(&mut Store<State>) -> HostResult,
) -> HostResult<Option<Vec<Mark>>> {
    store.data_mut().view.painting.begin();
    let drawn = f(store);
    let marks = store.data_mut().view.painting.end();
    Ok(drawn?.and(marks))
}

/// Drops the edits, job, pick and preview the last call asked for,
/// unmade.
pub(crate) fn discard(store: &mut Store<State>) {
    crate::edit::take(store);
    crate::edit::take_preview(store);
    crate::job::take(store);
    crate::tool::take(store);
    crate::app_control::take(store);
    crate::requests::take(store);
}

/// The answer of one of [`crate::WasmPlugin`]'s own calls, waited for.
pub(crate) fn wait<T>(pending: Pending<Result<T, CallError>>) -> Result<T, CallError> {
    let stopped = || Err(CallError::Trapped("the thread it runs on stopped".into()));
    pending.wait().unwrap_or_else(stopped)
}

pub(crate) const NO_PANELS: &str = "only panels' plugins have panels";
pub(crate) const NO_TOOLS: &str = "only tools' plugins have tools";
