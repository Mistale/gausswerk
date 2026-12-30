//! The names of the sets the contract names by strings (menus, roles,
//! icons, keys, commands, ...): `wit/names.txt`, made here from the
//! host's tables (`cargo xtask sync` writes it), and the checks that a set
//! only grows within a minor version. The built-in tools' ids aren't in it:
//! they're the app's, not the contract's, so that adding a tool neither bumps
//! the contract's version nor rebuilds the sandboxed plugins. The app keeps
//! them in `crates/gausswerk/built_in_ids.txt`, which the SDK reads too.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::WIT_VERSION;

const NAMES: &str = include_str!("../wit/names.txt");

/// A names file's sets: each one's names in order, with the identifier
/// given after a name that isn't one.
type Sets<'a> = BTreeMap<&'a str, Vec<(&'a str, Option<&'a str>)>>;

/// The sets in `text`, a names file.
fn sets(text: &str) -> Sets<'_> {
    let mut sets = Sets::new();
    let mut current = None;
    for line in text.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        // A heading's name is a word, which tells it from key `[`.
        let heading = line
            .strip_prefix('[')
            .and_then(|rest| rest.split_once(']'))
            .map(|(set, _)| set)
            .filter(|set| {
                !set.is_empty() && set.chars().all(|c| c.is_ascii_lowercase() || c == '-')
            });
        if let Some(set) = heading {
            assert!(sets.insert(set, Vec::new()).is_none(), "set {set} twice");
            current = Some(set);
            continue;
        }
        let set = current.unwrap_or_else(|| panic!("{line:?} before a set"));
        let (name, alias) = line
            .split_once(' ')
            .map_or((line, None), |(name, alias)| (name, Some(alias.trim())));
        sets.get_mut(set).unwrap().push((name, alias));
    }
    sets
}

/// A version as numbers, for comparing.
fn parse(version: &str) -> (u32, u32, u32) {
    let numbers: Vec<u32> = version
        .split('.')
        .map(|n| n.parse().expect("a version's parts are numbers"))
        .collect();
    let [major, minor, patch] = numbers[..] else {
        panic!("not a version: {version}");
    };
    (major, minor, patch)
}

/// The released copies of the names file in the current minor version,
/// oldest first, with their versions and texts.
fn released() -> Vec<((u32, u32, u32), String)> {
    let (major, minor, _) = parse(WIT_VERSION);
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("wit-released");
    let mut found: Vec<_> = std::fs::read_dir(dir)
        .expect("wit-released/ is there")
        .map(|e| e.unwrap().path())
        .filter_map(|path| {
            let name = path.file_name()?.to_str()?;
            let version = parse(name.strip_prefix("names-")?.strip_suffix(".txt")?);
            Some((version, std::fs::read_to_string(&path).unwrap()))
        })
        .filter(|((a, b, _), _)| (*a, *b) == (major, minor))
        .collect();
    found.sort();
    found
}

/// The identifier bindings make of a name: upper case, `_` for what
/// isn't a letter or digit. None for a name that doesn't start with a
/// letter or has more than letters, digits, `-`, `.` and `/` (a key such
/// as `[` or `0`): the file gives those one.
fn identifier(name: &str) -> Option<String> {
    let starts = name.starts_with(|c: char| c.is_ascii_lowercase());
    let fits = name
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '.' | '/'));
    (starts && fits).then(|| {
        name.chars()
            .map(|c| match c.is_ascii_alphanumeric() {
                true => c.to_ascii_uppercase(),
                false => '_',
            })
            .collect()
    })
}

/// What `wit/names.txt` says before its sets.
const PREAMBLE: &str = "\
# The names of the sets that the contract (gausswerk.wit) names by
# strings: a section per set, `[set]` and where the contract takes or gives
# its names, then a name per line. A name that isn't an identifier is
# followed by one, in kebab case, for bindings' constants (the Rust SDK's
# `names` module).
#
# Made from the host's tables by `cargo xtask sync` (gw-plugin-wasm's
# src/names.rs says where each set comes from): change those, not this.
#
# Within a minor version a set only grows: a name stays once released
# (each release's copy is kept as wit-released/names-<version>.txt), and a
# change here bumps the contract's patch version as one to the WIT file
# does. The host's tests (src/names.rs) check both.
";

/// A set as `wit/names.txt` has it: its name, what it is and where the
/// contract takes or gives its names, and its names, each with the
/// identifier given for one that makes none.
type Set = (&'static str, &'static str, Vec<(String, Option<String>)>);

/// The first column of a table of names.
fn names_of<T>(table: &[(&str, T)]) -> Vec<String> {
    table.iter().map(|(name, _)| name.to_string()).collect()
}

/// Kebab case of `camel`, a word starting at each capital or run of
/// digits: `OpenBracket` is `open-bracket`, `Num0` `num-0`.
fn kebab(camel: &str) -> String {
    let mut out = String::new();
    let mut before: Option<char> = None;
    for c in camel.chars() {
        let digits = c.is_ascii_digit() && !before.is_some_and(|b| b.is_ascii_digit());
        if before.is_some() && (c.is_ascii_uppercase() || digits) {
            out.push('-');
        }
        out.push(c.to_ascii_lowercase());
        before = Some(c);
    }
    out
}

/// The menus, then their submenus after their menu's name.
fn menu_names() -> Vec<String> {
    use crate::registry::{SUBMENUS, menus};
    let submenus = SUBMENUS
        .iter()
        .map(|(menu, name, _)| format!("{menu}/{name}"));
    names_of(&menus()).into_iter().chain(submenus).collect()
}

/// The keys; one named by a symbol or digit takes egui's name for it as its
/// identifier.
fn key_names() -> Vec<(String, Option<String>)> {
    gw_plugin_api::names::KEYS
        .iter()
        .map(|&(name, key)| {
            let alias = identifier(name)
                .is_none()
                .then(|| kebab(&format!("{key:?}")));
            (name.to_string(), alias)
        })
        .collect()
}

/// The sets in the file's order, each from the table or function the host
/// takes or gives its names by (the settings from the WIT file, whose
/// comments list them with their kinds).
#[expect(
    clippy::too_many_lines,
    reason = "a table, an entry of a few lines per set"
)]
fn made_sets() -> Vec<Set> {
    use crate::registry::{
        APPLIES_TO, CLIPBOARD, Command, NEEDS, SHARED_OPTIONS, roles, section_groups,
    };
    let plain = |names: Vec<String>| names.into_iter().map(|name| (name, None)).collect();
    let settings = |block, function| {
        let listed = crate::settings::listed((block, function)).into_iter();
        listed.map(|(name, _)| name).collect()
    };
    let layer_kinds = [false, true].map(crate::host::layer_kind_name);
    let icons = gw_plugin_api::icons::ICONS
        .iter()
        .map(|(name, _)| name.to_lowercase().replace('_', "-"))
        .collect();
    let strs = |names: &[&str]| names.iter().map(|n| n.to_string()).collect();
    vec![
        (
            "menu",
            "A menu or submenu a menu item goes in: `registrar.add-menu-item`, and, of the menus alone, `command.set-menu`.",
            plain(menu_names()),
        ),
        (
            "section-group",
            "The group a section is in: `panel.set-section`.",
            plain(names_of(&section_groups())),
        ),
        (
            "applies-to",
            "The objects a section is shown for: `panel.set-section`.",
            plain(names_of(&APPLIES_TO)),
        ),
        (
            "role",
            "The group a tool, command or menu item is in on its rail: `tool.set-role`, `panel.set-command`, `menu-item.set-role`, `command.set-role`.",
            plain(names_of(&roles())),
        ),
        (
            "key",
            "A key a tool hears, or a shortcut's: `tool.add-key`, `input-event.key`, `menu-item.add-shortcut`, `command.add-shortcut`.",
            key_names(),
        ),
        (
            "modifier",
            "A key held with a shortcut's, before it with a `+` after: `menu-item.add-shortcut`, `command.add-shortcut`.",
            plain(names_of(&gw_plugin_api::names::MODIFIERS)),
        ),
        (
            "clipboard",
            "A command of the platform's clipboard: `menu-item.set-clipboard`.",
            plain(names_of(&CLIPBOARD)),
        ),
        (
            "command",
            "A command a tool takes in place of the app: `tool.set-takes`, `tools.command`.",
            plain(strs(&Command::ALL.map(Command::name))),
        ),
        (
            "need",
            "What has to be there for a command to run: `command.add-need`.",
            plain(names_of(&NEEDS)),
        ),
        (
            "shared-option",
            "An option tools share: `tool.set-shared-options`.",
            plain(names_of(&SHARED_OPTIONS)),
        ),
        (
            "shared-setting",
            "An option the app's tools share, to read and set (each one's kind is in the WIT file): `app-control.shared-setting`, `app-control.set-shared-setting`.",
            plain(settings("interface app-control", "shared-setting")),
        ),
        (
            "selection-mode",
            "A choice of shared setting selection-mode: `setting-value.choice`.",
            plain(strs(&crate::settings::shared::SELECTION_MODES)),
        ),
        (
            "depth-limit",
            "A choice of shared setting depth-limit: `setting-value.choice`.",
            plain(strs(&crate::settings::shared::DEPTH_LIMITS)),
        ),
        (
            "orientation",
            "A choice of shared setting orientation, and the axes a gizmo follows: `setting-value.choice`, `tool-control.gizmo.set-orientation`.",
            plain(strs(&crate::settings::shared::ORIENTATIONS)),
        ),
        (
            "paint-mode",
            "How painted colors move: `editing.paint.set-mode`, `tool-control.hit-preview.set-mode`.",
            plain(names_of(&crate::edit::paint::paint_modes())),
        ),
        (
            "tint-pattern",
            "Patterns over marked splats: `types.tint-look.set-pattern`.",
            plain(names_of(&crate::tint::patterns())),
        ),
        (
            "view-output",
            "What views are drawn as: `requests.ask-views`.",
            plain(names_of(&crate::views::OUTPUTS)),
        ),
        (
            "interpolation",
            "How a lattice bends: `editing.deform`.",
            plain(names_of(&crate::edit::interpolations())),
        ),
        (
            "crop-shape",
            "What a crop's volume is before it's placed: `crop-volume.shape`, `editing.make-crop-volume`.",
            plain(names_of(&crate::edit::crop::shapes())),
        ),
        (
            "material-texture",
            "What a material uses a texture for: `material.texture`, `material.set-texture`, `material.clear-texture`.",
            plain(names_of(&crate::mesh::material::SLOTS)),
        ),
        (
            "notice",
            "How a notice looks: `app-control.notify`.",
            plain(names_of(&crate::app_control::notices())),
        ),
        (
            "camera-move",
            "A move of the camera: `app-control.move-camera`.",
            plain(names_of(&crate::app_control::camera_moves())),
        ),
        (
            "gizmo-handle",
            "A gizmo's handles: `tool-control.gizmo.set-handles`, `tool-control.gizmo.set-snap`, `tool-control.gizmo-drag.handles`.",
            plain(names_of(&crate::gizmo::HANDLES)),
        ),
        (
            "setting",
            "A scene setting (each one's kind and range are in the WIT file): `document.setting`, `editing.set-setting`.",
            plain(settings("resource document", "setting")),
        ),
        (
            "view-setting",
            "A setting of how the viewport shows the scene (each one's kind is in the WIT file): `app-control.view-setting`, `app-control.set-view-setting`, `menu-item.set-checked-by`.",
            plain(settings("interface app-control", "view-setting")),
        ),
        (
            "layer-setting",
            "A layer's setting (each one's kind and range are in the WIT file): `layer.setting`, `editing.set-layer-setting`.",
            plain(settings("resource layer", "setting")),
        ),
        (
            "tone-mapping",
            "A choice of setting lighting.tone-mapping: `setting-value.choice`.",
            plain(strs(&crate::settings::TONE_MAPPINGS)),
        ),
        (
            "measurement",
            "What a measurement measures: `measurement.kind`, `measurement.set-points`, `editing.make-measurement`.",
            plain(crate::measure::kind_names()),
        ),
        (
            "object",
            "A kind of object of the scene: `object-ref.kind`.",
            plain(crate::object::kinds()),
        ),
        (
            "event",
            "What happened in the app: `app-event.kind`.",
            plain(crate::instance::event_calls::event_kinds()),
        ),
        (
            "job-end",
            "How a job ended: `requests.job-end.kind`.",
            plain(crate::requests::job_end_kinds()),
        ),
        (
            "input",
            "What a tool hears: `input-event.kind-name`.",
            plain(strs(&crate::viewport::input_kind_names())),
        ),
        (
            "layer-kind",
            "What a layer holds: `layer.kind-name`.",
            plain(strs(&layer_kinds)),
        ),
        (
            "right",
            "A right a plugin's manifest gives its reason for (`rights`; docs/plugins/sharing.md, \"Rights\").",
            plain(strs(
                &crate::rights::Right::ALL.map(crate::rights::Right::key),
            )),
        ),
        (
            "icon",
            "A Phosphor icon (phosphoricons.com): `tool.set-icon`, `panel.set-icon`, `menu-item.set-icon`, `widget.set-icon`, `widget.set-icons`.",
            plain(icons),
        ),
    ]
}

/// `wit/names.txt` as the host's tables make it.
fn made() -> String {
    let mut text = PREAMBLE.to_string();
    for (set, about, names) in made_sets() {
        text.push_str(&format!("\n[{set}] {about}\n"));
        for (name, alias) in names {
            match alias {
                Some(alias) => text.push_str(&format!("{name} {alias}\n")),
                None => text.push_str(&format!("{name}\n")),
            }
        }
    }
    text
}

/// A stale file is remade, and fails this once, so it doesn't get past CI;
/// `cargo xtask sync` runs this with `GW_SYNC=1`, which writes without failing.
#[test]
fn names_txt_is_made_from_the_hosts_tables() {
    let made = made();
    if NAMES.replace('\r', "") == made {
        return;
    }
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("wit/names.txt");
    std::fs::write(&path, &made).unwrap_or_else(|e| panic!("writing {}: {e}", path.display()));
    assert!(
        std::env::var_os("GW_SYNC").is_some(),
        "wit/names.txt was out of date and has been remade: run `cargo xtask sync`, which rebuilds \
         the built-in sandboxed plugins it's a source of, and commit both"
    );
}

#[test]
fn every_name_makes_an_identifier_of_its_own() {
    for (set, names) in sets(NAMES) {
        assert!(!names.is_empty(), "set {set} is empty");
        let mut made = BTreeSet::new();
        for (name, alias) in names {
            let id = match alias {
                // Given only where the name makes none, in kebab case.
                Some(alias) => {
                    assert_eq!(identifier(name), None, "{set}: {name} needs no {alias}");
                    identifier(alias).filter(|_| !alias.contains(['.', '/']))
                }
                None => identifier(name),
            };
            let id = id.unwrap_or_else(|| panic!("{set}: {name} makes no identifier"));
            assert!(made.insert(id.clone()), "{set}: {id} twice");
        }
    }
}

#[test]
fn every_released_name_is_still_there() {
    let current = sets(NAMES);
    let released = released();
    assert!(
        !released.is_empty(),
        "no names file released for {WIT_VERSION}"
    );
    for ((a, b, c), text) in &released {
        for (set, names) in sets(text) {
            let now = current
                .get(set)
                .unwrap_or_else(|| panic!("set {set} of {a}.{b}.{c} is gone"));
            for (name, alias) in names {
                assert!(
                    now.contains(&(name, alias)),
                    "{set} {name:?} of {a}.{b}.{c} is gone: within a minor version a set \
                     only grows"
                );
            }
        }
    }
}

#[test]
fn the_version_goes_up_whenever_a_name_comes() {
    let released = released();
    let (latest, text) = released.last().expect("a released names file");
    if parse(WIT_VERSION) == *latest {
        let (now, then) = (sets(NAMES), sets(text));
        let changed: BTreeSet<&str> = now
            .keys()
            .chain(then.keys())
            .filter(|set| now.get(*set) != then.get(*set))
            .copied()
            .collect();
        assert!(
            changed.is_empty(),
            "wit/names.txt changed since {WIT_VERSION} (sets {changed:?}): bump the contract's \
             patch version"
        );
    }
}
