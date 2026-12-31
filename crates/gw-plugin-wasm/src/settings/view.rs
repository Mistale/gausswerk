//! How the viewport shows the scene, by name (`app-control.view-setting` and
//! `set-view-setting`): the app's view settings and the camera's projection.
//! They're the user's rather than the document's, so setting one isn't an
//! edit, and undo leaves it.

use gw_plugin_api::{CameraMove, EditorContext, ViewSettings};

use super::{Changed, Field, no_setting};
use crate::bindings::gausswerk::plugin::host::SettingValue;

/// The view's settings, as plugins read them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct View {
    sh_degree: f32,
    mip_filter: bool,
    rings: bool,
    tint_locked: bool,
    ghost_cut: bool,
    grid: bool,
    origin_axes: bool,
    view_cube: bool,
    orthographic: bool,
}

impl Default for View {
    fn default() -> Self {
        Self::new(&ViewSettings::default(), false)
    }
}

impl View {
    fn new(settings: &ViewSettings, orthographic: bool) -> Self {
        // Without `..`, so that a field added to them doesn't compile until
        // it's here.
        let ViewSettings {
            max_sh_degree,
            mip_filter,
            rings,
            tint_locked,
            ghost_cut,
            grid,
            origin_axes,
            view_cube,
        } = *settings;
        Self {
            sh_degree: max_sh_degree as f32,
            mip_filter,
            rings,
            tint_locked,
            ghost_cut,
            grid,
            origin_axes,
            view_cube,
            orthographic,
        }
    }

    pub(crate) fn of(ctx: &EditorContext<'_>) -> Self {
        Self::new(ctx.view_settings(), ctx.camera().orthographic)
    }

    /// Setting `name`, if the app has it and it's a flag.
    pub(crate) fn flag(&self, name: &str) -> Option<bool> {
        match get(self, name)? {
            SettingValue::Flag(on) => Some(on),
            _ => None,
        }
    }
}

/// Setting `name`, if the app has it.
fn field(name: &str) -> Option<Field<View>> {
    use Field::{Flag, Number};
    Some(match name.strip_prefix("view.")? {
        "mip-filter" => Flag(|v| &mut v.mip_filter),
        "rings" => Flag(|v| &mut v.rings),
        "tint-locked" => Flag(|v| &mut v.tint_locked),
        "ghost-cut" => Flag(|v| &mut v.ghost_cut),
        "grid" => Flag(|v| &mut v.grid),
        "origin-axes" => Flag(|v| &mut v.origin_axes),
        "view-cube" => Flag(|v| &mut v.view_cube),
        "orthographic" => Flag(|v| &mut v.orthographic),
        "sh-degree" => Number(
            |v| &mut v.sh_degree,
            |v| [0.0, 1.0, 2.0, 3.0].contains(&v),
            "a whole number from 0 to 3",
        ),
        _ => return None,
    })
}

/// Setting `name` of `view`, if the app has it.
pub(crate) fn get(view: &View, name: &str) -> Option<SettingValue> {
    Some(field(name)?.read(view))
}

/// Sets setting `name` of `view` to `value`, or says why it can't.
pub(crate) fn set(view: &mut View, name: &str, value: SettingValue) -> Result<(), String> {
    let field = field(name).ok_or_else(|| no_setting(name))?;
    field.write(view, name, value)
}

/// Shows the scene with the settings `changed` names as it has them, and the
/// others as they are: the user may have changed those since the call was made.
pub(crate) fn show(ctx: &mut EditorContext<'_>, changed: &Changed<View>) {
    let before = View::of(ctx);
    let mut view = before;
    changed.onto(&mut view, get, set);
    if view.orthographic != before.orthographic {
        ctx.move_camera(CameraMove::ToggleProjection);
    }
    *ctx.view_settings_mut() = ViewSettings {
        max_sh_degree: view.sh_degree as u32,
        mip_filter: view.mip_filter,
        rings: view.rings,
        tint_locked: view.tint_locked,
        ghost_cut: view.ghost_cut,
        grid: view.grid,
        origin_axes: view.origin_axes,
        view_cube: view.view_cube,
    };
}

#[cfg(test)]
mod tests {
    use super::super::{kind, listed};
    use super::*;

    #[test]
    fn the_wit_file_lists_each_view_setting_with_its_kind() {
        let listed = listed(("interface app-control", "view-setting"));
        // As many as `View` has fields.
        assert_eq!(listed.len(), 9);
        for (name, listed) in &listed {
            let value = get(&View::default(), name).unwrap_or_else(|| panic!("no {name}"));
            assert_eq!(kind(&value), listed, "{name}");
        }
    }

    #[test]
    fn each_view_setting_is_set_to_what_it_reads() {
        let mut view = View::default();
        for (name, _) in listed(("interface app-control", "view-setting")) {
            let value = match get(&View::default(), &name).unwrap() {
                SettingValue::Flag(v) => SettingValue::Flag(!v),
                _ => SettingValue::Number(1.0),
            };
            let before = view;
            set(&mut view, &name, value.clone()).unwrap();
            assert_ne!(view, before, "{name}");
            // The WIT's types have no `PartialEq`.
            let read = format!("{:?}", get(&view, &name));
            assert_eq!(read, format!("{:?}", Some(value)), "{name}");
        }
    }

    #[test]
    fn a_view_setting_that_cant_be_is_refused() {
        let mut view = View::default();
        for (name, value, why) in [
            (
                "view.sh-degree",
                SettingValue::Number(1.5),
                "view.sh-degree takes a whole number from 0 to 3",
            ),
            (
                "view.grid",
                SettingValue::Number(1.0),
                "view.grid takes a flag",
            ),
            ("view.fog", SettingValue::Flag(true), "no setting view.fog"),
        ] {
            assert_eq!(set(&mut view, name, value).unwrap_err(), why);
        }
        assert_eq!(view, View::default());
        assert_eq!(view.flag("view.grid"), Some(true));
        assert_eq!(view.flag("view.sh-degree"), None);
        assert_eq!(view.flag("lighting.sun"), None);
    }
}
