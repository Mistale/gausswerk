//! Checking what a plugin hands over for an edit: numbers finite, lists as
//! long as they should be, indices within the document's splats.

use gw_plugin_api::glam::{Quat, Vec3};
use gw_plugin_api::gw_core::{Rows, SplatCloud, SplatValues, StateChange as Change, Trs};

use crate::bindings::gausswerk::plugin::editing::StateChange;
use crate::bindings::gausswerk::plugin::splat_io::Splats;
use crate::bindings::gausswerk::plugin::types::{Quaternion, Vector};

/// `list` as `N` finite values, named `name` in what's wrong.
pub(crate) fn floats<const N: usize>(name: &str, list: &[f32]) -> Result<[f32; N], String> {
    let values: [f32; N] = list
        .try_into()
        .map_err(|_| format!("{} values in `{name}` ({N} expected)", list.len()))?;
    match values.iter().all(|v| v.is_finite()) {
        true => Ok(values),
        false => Err(format!("`{name}` has values that aren't finite")),
    }
}

/// `v`, if it's finite; named `name` in what's wrong.
pub(crate) fn vector(name: &str, v: Vector) -> Result<Vec3, String> {
    let v = Vec3::from(v);
    match v.is_finite() {
        true => Ok(v),
        false => Err(format!("`{name}` has values that aren't finite")),
    }
}

/// The rotation a quaternion w, x, y, z is, normalized.
pub(crate) fn rotation_from((w, x, y, z): Quaternion) -> Result<Quat, String> {
    let q = Quat::from_xyzw(x, y, z, w);
    let length = q.length();
    if !(length > 1e-12 && length.is_finite()) {
        return Err("a rotation of zero length".into());
    }
    Ok(q / length)
}

/// Where something is: scaled, then turned, then moved. Not by a scale of
/// zero.
pub(super) fn placement(
    translation: Vector,
    rotation: Quaternion,
    scale: Vector,
) -> Result<Trs, String> {
    let placement = Trs {
        translation: vector("translation", translation)?,
        rotation: rotation_from(rotation)?,
        scale: vector("scale", scale)?,
    };
    match placement.is_valid() {
        true => Ok(placement),
        false => Err("a scale of zero".into()),
    }
}

impl From<StateChange> for Change {
    fn from(change: StateChange) -> Self {
        match change {
            StateChange::Delete => Self::Delete,
            StateChange::Hide => Self::Hide,
            StateChange::Unhide => Self::Unhide,
            StateChange::Lock => Self::Lock,
            StateChange::Unlock => Self::Unlock,
        }
    }
}

/// `indices` but those past `len`.
pub(super) fn within(mut indices: Vec<u32>, len: usize) -> Vec<u32> {
    indices.retain(|&i| (i as usize) < len);
    indices
}

/// `indices` and their rows of `values`, but those past `len`.
pub(super) fn rows_within(
    indices: Vec<u32>,
    values: SplatValues,
    len: usize,
) -> (Vec<u32>, SplatValues) {
    if indices.iter().all(|&i| (i as usize) < len) {
        return (indices, values);
    }
    let keep: Vec<bool> = indices.iter().map(|&i| (i as usize) < len).collect();
    fn rows<T: Copy>(list: Option<Vec<T>>, keep: &[bool], each: usize) -> Option<Vec<T>> {
        list.map(|list| {
            list.chunks(each.max(1))
                .zip(keep)
                .filter(|(_, k)| **k)
                .flat_map(|(row, _)| row.iter().copied())
                .collect()
        })
    }
    let n = values.sh_rest_count;
    let values = SplatValues {
        positions: rows(values.positions, &keep, 1),
        scales: rows(values.scales, &keep, 1),
        rotations: rows(values.rotations, &keep, 1),
        opacities: rows(values.opacities, &keep, 1),
        sh_dc: rows(values.sh_dc, &keep, 1),
        // A splat's coefficients are a row of `n`; none if there are none.
        sh_rest: values.sh_rest.map(|rest| match n {
            0 => rest,
            n => rows(Some(rest), &keep, n).unwrap_or_default(),
        }),
        sh_rest_count: n,
    };
    (within(indices, len), values)
}

pub(crate) fn check_sh(sh: usize) -> Result<(), String> {
    match [0, 9, 24, 45].contains(&sh) {
        true => Ok(()),
        false => Err(format!(
            "{sh} higher SH coefficients per splat (0, 9, 24 or 45 expected)"
        )),
    }
}

/// `splats` as values for `n` splats with `sh` higher SH coefficients
/// each, or (unless `full`) none of some, if they are; its rotations
/// normalized. Checked here as well as when made, so that the plugin hears
/// what's wrong from the call that asked.
pub(super) fn checked(
    splats: Splats,
    n: usize,
    sh: usize,
    full: bool,
) -> Result<SplatValues, String> {
    // Each list as `N`-value items, if it has any.
    fn items<const N: usize>(
        name: &str,
        list: Vec<f32>,
        n: usize,
        full: bool,
    ) -> Result<Option<Vec<[f32; N]>>, String> {
        Ok(flat(name, list, n, N, full)?.map(|list| list.as_chunks().0.to_vec()))
    }
    // `as_chunks` (above) views a flat list as `[f32; N]` items.
    fn flat(
        name: &str,
        list: Vec<f32>,
        n: usize,
        each: usize,
        full: bool,
    ) -> Result<Option<Vec<f32>>, String> {
        if list.is_empty() && !(full && each > 0) {
            return Ok(None);
        }
        if list.len() != each * n {
            return Err(format!(
                "{} values in `{name}` for {n} splats ({each} each)",
                list.len()
            ));
        }
        if !list.iter().all(|v| v.is_finite()) {
            return Err(format!("`{name}` has values that aren't finite"));
        }
        Ok(Some(list))
    }
    let mut rotations = items::<4>("rotations", splats.rotations, n, full)?;
    rotations.iter_mut().flatten().try_for_each(normalize)?;
    Ok(SplatValues {
        positions: items("positions", splats.positions, n, full)?,
        scales: items("scales", splats.scales, n, full)?,
        rotations,
        opacities: flat("opacities", splats.opacities, n, 1, full)?,
        sh_dc: items("colors", splats.colors, n, full)?,
        sh_rest: flat("sh-rest", splats.sh_rest, n, sh, full)?,
        sh_rest_count: sh,
    })
}

/// Makes a splat's rotation one of length 1.
pub(crate) fn normalize(q: &mut [f32; 4]) -> Result<(), String> {
    let length = q.iter().map(|c| c * c).sum::<f32>().sqrt();
    if !(length > 1e-12 && length.is_finite()) {
        return Err("a rotation of zero length".into());
    }
    *q = q.map(|c| c / length);
    Ok(())
}

/// The `n` splats of `values`, every value there.
pub(super) fn into_cloud(values: SplatValues, n: usize) -> SplatCloud {
    SplatCloud {
        positions: values.positions.unwrap_or_default().into(),
        scales: values.scales.unwrap_or_default().into(),
        rotations: values.rotations.unwrap_or_default().into(),
        opacities: values.opacities.unwrap_or_default().into(),
        sh_dc: values.sh_dc.unwrap_or_default().into(),
        sh_rest: Rows::from_vec(values.sh_rest_count, values.sh_rest.unwrap_or_default()),
        ..SplatCloud::with_capacity(n, 0)
    }
}

/// The color `rgb`, if each channel is 0 to 1, or why not.
pub(crate) fn color_from((r, g, b): (f32, f32, f32)) -> Result<Vec3, String> {
    match [r, g, b].iter().all(|c| (0.0..=1.0).contains(c)) {
        true => Ok(Vec3::new(r, g, b)),
        false => Err(format!("a color of {r}, {g}, {b} (0 to 1 each expected)")),
    }
}

/// `value` if it's 0 to 1, named `what` in why not.
pub(crate) fn unit(what: &str, value: f32) -> Result<f32, String> {
    match (0.0..=1.0).contains(&value) {
        true => Ok(value),
        false => Err(format!("a {what} of {value} (0 to 1 expected)")),
    }
}
