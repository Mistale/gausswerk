//! Crop, on the rail (Clean up) and in Edit: adds a crop volume to the
//! active splat layer and selects it (makes it the active object). Fitted
//! to the selection, it clears that first, in the same undo step: a part is
//! selected instead of splats, and a cutting volume would otherwise hide
//! selected splats, to show up selected again once it changes.

use gw_core::crop::{Crop, CropShape, CropVolume, fit_box};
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
            description: "Adds a crop volume, which hides the splats outside it until the cut is \
                          applied.",
            help: "Adds a crop volume, a box or a sphere, to the active layer. The first \
                  goes around the selection or the layer and keeps what's inside it; more \
                  of them cut away what's inside. What's cut shows as a \
                  faint gray ghost while a volume is active, and is only deleted once you \
                  apply the cut: until then a volume can be moved, resized or removed.",
            keywords: &["trim", "cut", "clip", "bounds", "box", "crop volume"],
            why_disabled: "Make a splat layer active to crop it.",
            order: 500,
            ..MenuAbout::new("crop", "Crop", Menu::Edit)
        }
    }

    fn enabled(&self, ctx: &EditorContext<'_>) -> bool {
        let doc = ctx.document();
        ctx.can_edit() && !doc.layers()[doc.active_layer()].is_mesh()
    }

    fn run(&mut self, ctx: &mut EditorContext<'_>) {
        let doc = ctx.document();
        let layer = doc.active_layer();
        let selected = fit_box(doc, layer, true);
        let crop = doc.layers()[layer]
            .crop
            .clone()
            .filter(|c| !c.volumes.is_empty());
        let (crop, volume) = match crop {
            None => {
                let Some((lo, hi)) = selected.or_else(|| fit_box(doc, layer, false)) else {
                    ctx.say("The layer has no splats to crop");
                    return;
                };
                (Crop::around(CropShape::Box, lo, hi), 0)
            }
            Some(mut crop) => {
                // Around the selection, or half the size of the active
                // volume (or the last); cutting, as further volumes mostly
                // take away.
                let mut v = match selected {
                    Some((lo, hi)) => CropVolume::around(CropShape::Box, lo, hi),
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
