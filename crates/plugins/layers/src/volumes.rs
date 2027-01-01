//! Crop volumes in the panel: their headers with what they cut, their
//! menus, and their actions (turning them on and off, fitting, applying and
//! removing them).

use gw_core::crop::Crop;
use gw_core::{Edit, LayerChange};
use gw_plugin_api::{EditorContext, glam, gw_core};
use gw_plugin_kit::form::Form;
use gw_plugin_kit::widgets;

use crate::tree::{volume_icon, volume_name};
use crate::{LayersPanel, title_line};

/// The edit that applies crop volume `volume` of layer `layer` alone:
/// `None` if it's off or gone. `Edit::ApplyCrop` applies the volumes that
/// are on, so the others are turned off for it and back on after it, in
/// one undo step.
fn apply_volume(doc: &gw_core::Document, layer: usize, volume: usize) -> Option<Edit> {
    let crop = doc.layers()[layer].crop.clone()?;
    if !crop.volumes.get(volume)?.enabled {
        return None;
    }
    let others_on = crop
        .volumes
        .iter()
        .enumerate()
        .any(|(k, v)| k != volume && v.enabled);
    if !others_on {
        return Some(Edit::ApplyCrop { layer });
    }
    let mut alone = crop.clone();
    for (k, v) in alone.volumes.iter_mut().enumerate() {
        v.enabled = k == volume;
    }
    let mut rest = crop;
    rest.volumes.remove(volume);
    let crop = |crop| Edit::ChangeLayer {
        layer,
        change: LayerChange::Crop(Some(crop)),
    };
    Some(Edit::Batch(vec![
        crop(alone),
        Edit::ApplyCrop { layer },
        crop(rest),
    ]))
}

/// How many of layer `layer`'s splats `crop` cuts, or of its faces, partly
/// or whole.
fn cut_by(doc: &gw_core::Document, layer: usize, crop: &Crop) -> usize {
    if doc.layers()[layer].is_mesh() {
        return doc.faces_cut(layer, crop);
    }
    let positions = &doc.splats().positions;
    doc.layer_indices(layer)
        .into_iter()
        .filter(|&i| !crop.keeps(glam::Vec3::from(positions[i as usize])))
        .count()
}

/// What layer `layer` is made of.
fn elements(doc: &gw_core::Document, layer: usize) -> &'static str {
    match doc.layers()[layer].is_mesh() {
        true => "faces",
        false => "splats",
    }
}

/// Volume `volume` of `crop` without the others, and on.
fn alone(crop: &Crop, volume: usize) -> Option<Crop> {
    let mut v = *crop.volumes.get(volume)?;
    v.enabled = true;
    Some(Crop::new(v))
}

impl LayersPanel {
    /// Turns crop volume `volume` of layer `layer` on or off.
    pub(crate) fn set_volume_enabled(
        ctx: &mut EditorContext<'_>,
        layer: usize,
        volume: usize,
        enabled: bool,
    ) {
        let mut crop = ctx.document().layers()[layer].crop.clone();
        let Some(v) = crop.as_mut().and_then(|c| c.volumes.get_mut(volume)) else {
            return;
        };
        v.enabled = enabled;
        let name = if enabled {
            "Crop Volume On"
        } else {
            "Crop Volume Off"
        };
        Self::change_layer(ctx, layer, name, LayerChange::Crop(crop));
    }

    /// Sizes and places crop volume `volume` of layer `layer` around its
    /// selected splats or faces.
    fn fit_volume(ctx: &mut EditorContext<'_>, layer: usize, volume: usize) {
        let doc = ctx.document();
        let Some(mut crop) = doc.layers()[layer].crop.clone() else {
            return;
        };
        let (Some(v), Some((lo, hi))) = (
            crop.volumes.get_mut(volume),
            gw_core::crop::fit_box(doc, layer, true),
        ) else {
            return;
        };
        v.volume = gw_core::crop::CropVolume::around(v.shape, lo, hi).volume;
        let change = LayerChange::Crop(Some(crop));
        Self::change_layer(ctx, layer, "Fit Crop Volume", change);
    }

    /// Removes crop volume `volume` of layer `layer`, deleting nothing.
    fn remove_volume(ctx: &mut EditorContext<'_>, layer: usize, volume: usize) {
        let Some(mut crop) = ctx.document().layers()[layer].crop.clone() else {
            return;
        };
        if volume >= crop.volumes.len() {
            return;
        }
        crop.volumes.remove(volume);
        // Without volumes, no crop.
        let crop = (!crop.volumes.is_empty()).then_some(crop);
        Self::change_layer(ctx, layer, "Remove Crop Volume", LayerChange::Crop(crop));
        ctx.set_active_layer(layer);
    }

    /// Crop volume `volume` of layer `layer`'s header: its name, with its
    /// commands in ⋯ at the right, and a line with its layer and what the
    /// volume cuts by itself (what applying it deletes).
    pub(super) fn volume_header(
        &mut self,
        form: &mut Form,
        ctx: &mut EditorContext<'_>,
        layer: usize,
        volume: usize,
    ) {
        let doc = ctx.document();
        let Some(crop) = doc.layers()[layer].crop.as_ref() else {
            return;
        };
        let icon = volume_icon(crop.volumes[volume].cut);
        let name = format!("{icon}  {}", volume_name(crop, volume));
        title_line(form, &name, false, "Apply or remove the volume.", |form| {
            Self::volume_menu(form, ctx, crop, (layer, volume));
        });
        // Whatever the other volumes cut and whether it's on.
        let cut = *self.cuts.get(doc, (layer, volume), || {
            alone(crop, volume).map_or(0, |crop| cut_by(doc, layer, &crop))
        });
        form.reading(format!(
            "{} · {} {} cut",
            doc.layers()[layer].name,
            widgets::format_count(cut),
            elements(doc, layer)
        ));
    }

    /// Makes `edit`, which deletes the splats of layer `layer` that `cuts`
    /// cuts, or cuts its faces, and removes its volumes, makes the layer the
    /// active object, and says how many it was.
    fn apply_crop(
        ctx: &mut EditorContext<'_>,
        layer: usize,
        (name, edit): (&str, Edit),
        cuts: &Crop,
    ) {
        let doc = ctx.document();
        let done = if doc.layers()[layer].is_mesh() {
            "Cut"
        } else {
            "Deleted"
        };
        let (count, what) = (cut_by(doc, layer, cuts), elements(doc, layer));
        ctx.edit(name, edit);
        ctx.set_active_layer(layer);
        ctx.say(format!("{done} {} {what}", widgets::format_count(count)));
    }

    /// "Apply all volumes", for layer `layer`'s `crop`.
    pub(super) fn apply_all_button(
        form: &mut Form,
        ctx: &mut EditorContext<'_>,
        crop: &Crop,
        layer: usize,
    ) {
        let hint = match crop.is_on() {
            true => {
                "Delete what the layer's crop volumes cut away, and remove the volumes \
                 (those turned off stay)"
            }
            false => "Every volume is off: turn one on first.",
        };
        let apply = form.button("Apply all volumes").enabled(crop.is_on());
        if apply.hint(hint).clicked() {
            Self::apply_crop(ctx, layer, ("Apply Crop", Edit::ApplyCrop { layer }), crop);
        }
    }

    /// The commands for crop volume `volume` of layer `layer` (with
    /// `crop`): in its row's context menu and in its header's ⋯. They act
    /// on the volume without selecting it, so Fit to selection (offered while
    /// splats or faces of the layer are selected) can use the selection.
    pub(super) fn volume_menu(
        form: &mut Form,
        ctx: &mut EditorContext<'_>,
        crop: &Crop,
        (layer, volume): (usize, usize),
    ) {
        let doc = ctx.document();
        let mesh = doc.layers()[layer].is_mesh();
        let selected = match mesh {
            true => ctx.face_counts().selected,
            false => ctx.counts().selected,
        };
        let fits = selected > 0 && doc.active_layer() == layer;
        let fit = form.button("Fit to selection").enabled(fits);
        let fit = fit.hint(match (fits, mesh) {
            (true, _) => "Size and place the volume around the selection.",
            (false, true) => "Select faces of the layer first.",
            (false, false) => "Select splats of the layer first.",
        });
        if fit.clicked() {
            Self::fit_volume(ctx, layer, volume);
        }
        let on = crop.volumes.get(volume).is_some_and(|v| v.enabled);
        let apply = form.button("Apply this volume").enabled(on);
        let apply = apply.hint(match on {
            true => {
                "Delete what this volume cuts away, and remove it; the layer's other \
                 volumes stay."
            }
            false => "The volume is off: turn it on first.",
        });
        if apply.clicked()
            && let Some(edit) = apply_volume(doc, layer, volume)
            && let Some(alone) = alone(crop, volume)
        {
            Self::apply_crop(ctx, layer, ("Apply Crop Volume", edit), &alone);
        }
        if crop.volumes.len() > 1 {
            Self::apply_all_button(form, ctx, crop, layer);
        }
        form.separator();
        let remove = form.button("Remove");
        if (remove.hint("Remove the volume; nothing is deleted.")).clicked() {
            Self::remove_volume(ctx, layer, volume);
        }
    }
}
