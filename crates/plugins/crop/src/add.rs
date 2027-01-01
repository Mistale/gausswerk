//! Crop, on the rail (Clean up) and in Edit: adds a crop volume to the
//! active layer and selects it (makes it the active object). Fitted to the
//! selection, it clears that first, in the same undo step: a part is
//! selected instead of splats or faces, and a cutting volume would otherwise
//! hide selected splats, to show up selected again once it changes.

use gw_core::crop::{Crop, CropShape, fit_volume};
use gw_core::{Edit, LayerChange};
use gw_plugin_api::{
    ActiveObject, EditorContext, Menu, MenuAbout, MenuItem, Role, egui, gw_core, icons,
};

pub(crate) struct AddCrop;

impl MenuItem for AddCrop {
    fn about(&self) -> MenuAbout<'_> {
        MenuAbout {
            group: "crop",
            shortcut: Some(egui::KeyboardShortcut::new(
                egui::Modifiers::NONE,
                egui::Key::C,
            )),
            role: Some(Role::CleanUp),
            icon: icons::CROP,
            description: "Adds a crop volume, which hides what's outside it until the cut is \
                          applied.",
            help: "Adds a crop volume, a box or a sphere, to the active layer. The first \
                  goes around the selection or the layer, square to the scene's axes, and \
                  keeps what's inside it; more of them cut away what's inside. Meshes are \
                  cut right at its surface, splats are kept or cut whole. What's cut is only \
                  deleted once you apply the cut: until then a volume can be moved, resized \
                  or removed, and cut splats show as faint gray ghosts while one is active.",
            keywords: &["trim", "cut", "clip", "bounds", "box", "crop volume"],
            why_disabled: "Make a layer active to crop it.",
            order: 500,
            ..MenuAbout::new("crop", "Crop", Menu::Edit)
        }
    }

    fn enabled(&self, ctx: &EditorContext<'_>) -> bool {
        let doc = ctx.document();
        ctx.can_edit() && !doc.layers()[doc.active_layer()].removed
    }

    fn run(&mut self, ctx: &mut EditorContext<'_>) {
        let doc = ctx.document();
        let layer = doc.active_layer();
        let fitted = |selected_only| fit_volume(doc, layer, CropShape::Box, selected_only);
        let selected = fitted(true);
        let crop = doc.layers()[layer]
            .crop
            .clone()
            .filter(|c| !c.volumes.is_empty());
        let (crop, volume) = match crop {
            None => {
                let Some(v) = selected.or_else(|| fitted(false)) else {
                    ctx.say("The layer shows nothing to crop");
                    return;
                };
                (Crop::new(v), 0)
            }
            Some(mut crop) => {
                // Around the selection, or half the size of the active
                // volume (or the last); cutting, as further volumes mostly
                // take away.
                let mut v = match selected {
                    Some(v) => v,
                    None => {
                        let base = match ctx.active_object() {
                            ActiveObject::CropVolume { volume, .. } => volume,
                            _ => crop.volumes.len() - 1,
                        };
                        let mut v = crop.volumes[base];
                        v.volume.scale *= 0.5;
                        v.enabled = true;
                        v
                    }
                };
                v.cut = true;
                crop.volumes.push(v);
                let volume = crop.volumes.len() - 1;
                (crop, volume)
            }
        };
        let mut edits = Vec::new();
        if selected.is_some() {
            edits.push(Edit::deselect_all());
        }
        let change = LayerChange::Crop(Some(crop));
        edits.push(Edit::ChangeLayer { layer, change });
        ctx.edit("Add Crop Volume", Edit::Batch(edits));
        ctx.set_active_object(ActiveObject::CropVolume { layer, volume });
    }
}
