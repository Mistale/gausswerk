use std::collections::BTreeSet;

use glam::{Quat, Vec3};

use super::*;
use crate::capture::{Capture, CaptureRef, LostCapture};
use crate::crop::{Crop, CropShape, CropVolume};
use crate::faces::FaceFlag;
use crate::lattice::Interpolation;
use crate::mesh::{Material, Mesh, Primitive};
use crate::{
    ColorAdjust, ContactShadowSettings, Document, History, Layer, SelectionChange, Trs,
    assert_edit_undoes, boxed,
};

fn cloud(n: usize, at: f32) -> SplatCloud {
    let mut c = SplatCloud::with_capacity(n, 9);
    for i in 0..n {
        let f = i as f32;
        c.positions.push([at + f, 0.5 * f, -f]);
        c.scales.push([0.1f32.ln(), 0.2f32.ln(), 0.05f32.ln()]);
        c.rotations.push([1.0, 0.0, 0.0, 0.0]);
        c.opacities.push(1.0);
        c.sh_dc.push([0.3, -0.2, 0.5]);
        c.sh_rest.extend((0..9).map(|k| k as f32 * 0.1));
    }
    c
}

/// A 3 × 3 grid of quads, two triangles each.
fn grid() -> MeshScene {
    let mut positions = Vec::new();
    for y in 0..4 {
        for x in 0..4 {
            positions.push([x as f32, y as f32, 0.0]);
        }
    }
    let mut indices = Vec::new();
    for y in 0..3u32 {
        for x in 0..3u32 {
            let i = y * 4 + x;
            indices.extend([i, i + 1, i + 5, i, i + 5, i + 4]);
        }
    }
    let p = Primitive::new(positions, None, indices, Arc::new(Material::default()));
    MeshScene::single(Mesh::new("grid", vec![p]))
}

fn apply(h: &mut History, doc: &mut Document, name: &str, edit: Edit) -> Result<bool, EditError> {
    let named = Named::new(name, edit, doc);
    h.apply(doc, named)
}

/// Layers: 0 and 1 hold 40 and 20 splats, every third selected; 2 is
/// the grid.
fn doc() -> Document {
    let mut doc = Document::new(cloud(40, 0.0), "a");
    let h = &mut History::default();
    let add = Edit::AddLayer {
        name: "b".into(),
        content: NewLayer::Splats(cloud(20, 50.0)),
        settings: vec![],
        select: false,
    };
    apply(h, &mut doc, "Add", add).unwrap();
    let mesh = Edit::AddLayer {
        name: "m".into(),
        content: NewLayer::Mesh(grid()),
        settings: vec![],
        select: false,
    };
    apply(h, &mut doc, "Import", mesh).unwrap();
    // Every third splat, in both splat layers: a command, as edits
    // select in the active layer only.
    let some = SelectionChange::from_fn("Select", &doc, |i, _| i % 3 == 0);
    h.execute(&mut doc, Box::new(some.expect("selects")));
    doc
}

/// A new layer is the active one, so what was selected is deselected with it,
/// after the edit's other parts, and comes back with the undo.
#[test]
fn an_edit_that_adds_a_layer_leaves_no_selection_in_another() {
    let add = |select| Edit::AddLayer {
        name: "c".into(),
        content: NewLayer::Splats(cloud(5, 90.0)),
        settings: vec![],
        select,
    };
    let hide = Edit::SetStates {
        splats: Splats::Selected,
        change: StateChange::Hide,
    };
    let mut doc = doc();
    let before = doc.selected_indices();
    let h = &mut History::default();
    for (edit, selected, hidden) in [
        (add(false), 0, 0),
        (add(true), 5, 0),
        (Edit::DuplicateLayer { layer: 0 }, 0, 0),
        (Edit::Batch(vec![add(false), hide]), 0, before.len()),
    ] {
        assert_eq!(apply(h, &mut doc, "Add", edit), Ok(true));
        for _ in 0..2 {
            let hid = doc.states().iter().filter(|s| s.is_hidden()).count();
            assert_eq!((doc.selected_count(), hid), (selected, hidden));
            let active = doc.active_layer();
            let layer_of = |i: &u32| usize::from(doc.layer_of()[*i as usize]);
            assert!(doc.selected_indices().iter().all(|i| layer_of(i) == active));
            assert!(h.undo(&mut doc));
            assert_eq!(doc.selected_indices(), before);
            assert!(h.redo(&mut doc));
        }
        assert!(h.undo(&mut doc));
    }
}

/// xorshift64*, enough for picking edits.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }

    fn chance(&mut self, one_in: usize) -> bool {
        self.below(one_in) == 0
    }

    fn unit(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1u64 << 24) as f32
    }
}

/// The kinds of the public enum `name` in `source`, so that a new one is tried
/// here without being added to a list.
fn kinds(source: &'static str, name: &str) -> Vec<&'static str> {
    let start = format!("pub enum {name} {{");
    let (_, body) = source.split_once(&start).expect("the enum");
    let (body, _) = body.split_once("\n}").expect("its end");
    // Kinds start a line at the enum's indent; their fields are deeper.
    body.lines()
        .filter_map(|line| line.strip_prefix("    "))
        .filter(|rest| rest.starts_with(|c: char| c.is_ascii_uppercase()))
        .filter_map(|rest| rest.split(|c: char| !c.is_alphanumeric()).next())
        .collect()
}

/// The kinds of `Edit`, and `AddMeshLayer`, an `AddLayer` whose layer is a mesh.
fn edit_kinds() -> Vec<&'static str> {
    let mut all = kinds(include_str!("../edit.rs"), "Edit");
    all.push("AddMeshLayer");
    all
}

fn layer_change_kinds() -> Vec<&'static str> {
    kinds(include_str!("layer_change.rs"), "LayerChange")
}

/// A change to the scene's lighting or environment map.
fn lighting(rng: &mut Rng, kind: &str) -> Edit {
    if kind == "SetEnvironment" {
        let shade = rng.unit();
        let sky = || Arc::new(HdrImage::new("sky", 2, 1, vec![[shade; 3]; 2]));
        return Edit::SetEnvironment {
            environment: rng.chance(2).then(sky),
        };
    }
    Edit::SetLighting {
        lighting: LightingSettings {
            sun: rng.chance(2),
            exposure: rng.unit(),
            ..LightingSettings::default()
        },
    }
}

/// A view from a point to another (the same point now and then, which
/// no edit keeps).
fn saved_view(rng: &mut Rng) -> SavedView {
    let (same, visible, orthographic) = (rng.chance(8), rng.chance(2), rng.chance(2));
    let fov_y = 0.2 + rng.unit();
    let mut point = || glam::Vec3::new(rng.unit(), rng.unit(), rng.unit());
    let eye = point();
    let target = if same { eye } else { point() };
    SavedView {
        name: "v".into(),
        visible,
        pose: crate::saved_view::ViewPose {
            eye,
            target,
            fov_y,
            orthographic,
        },
    }
}

/// A path of one to three keys, at times that rise now and then not,
/// and a duration now and then before its last key.
fn camera_path(rng: &mut Rng) -> CameraPath {
    let count = 1 + rng.below(3);
    let mut time = 0.0;
    let keys: Vec<crate::camera_path::PathKey> = (0..count)
        .map(|_| {
            time += rng.unit() * 2.0 - 0.1;
            crate::camera_path::PathKey {
                motion: [
                    crate::camera_path::KeyMotion::Smooth,
                    crate::camera_path::KeyMotion::Stop,
                    crate::camera_path::KeyMotion::Linear,
                ][rng.below(3)],
                ..crate::camera_path::PathKey::new(time, saved_view(rng).pose)
            }
        })
        .collect();
    let last = keys.last().map_or(0.0, |k| k.time);
    CameraPath {
        name: "p".into(),
        visible: rng.chance(2),
        duration: last + rng.unit() * 3.0 - 0.2,
        keys,
    }
}

/// A chain of two or three points, or a height above a level plane.
fn measurement(rng: &mut Rng) -> Measurement {
    use crate::measure::MeasureKind;
    let distance = rng.chance(2);
    let mut point = || glam::Vec3::new(rng.unit(), rng.unit(), rng.unit());
    let kind = if distance {
        MeasureKind::Distance {
            points: vec![point(), point(), point()],
        }
    } else {
        MeasureKind::FromPlane {
            point: point(),
            normal: glam::Vec3::Y,
            targets: vec![point()],
        }
    };
    Measurement {
        name: "m".into(),
        visible: true,
        kind,
    }
}

fn mode(rng: &mut Rng) -> SelectionMode {
    [
        SelectionMode::Set,
        SelectionMode::Add,
        SelectionMode::Subtract,
        SelectionMode::Intersect,
    ][rng.below(4)]
}

fn change(rng: &mut Rng) -> StateChange {
    [
        StateChange::Delete,
        StateChange::Hide,
        StateChange::Unhide,
        StateChange::Lock,
        StateChange::Unlock,
    ][rng.below(5)]
}

fn splats(rng: &mut Rng, doc: &Document) -> Splats {
    let n = doc.splats().len();
    match rng.below(6) {
        0 => Splats::Indices((0..1 + rng.below(8)).map(|_| rng.below(n) as u32).collect()),
        1 => Splats::Mask(
            (0..n.div_ceil(32))
                .map(|w| {
                    let word = rng.next() as u32;
                    let valid = n - w * 32;
                    if valid < 32 {
                        word & ((1 << valid) - 1)
                    } else {
                        word
                    }
                })
                .collect(),
        ),
        2 => Splats::All,
        3 => Splats::Selected,
        4 => Splats::Unselected,
        _ => Splats::Layer(rng.below(doc.layers().len())),
    }
}

fn faces(rng: &mut Rng, doc: &Document) -> Faces {
    match rng.below(5) {
        0 => {
            let placed = doc.placed_primitives();
            let mut hits = FaceHits::new();
            if !placed.is_empty() {
                let p = &placed[rng.below(placed.len())];
                let words = p.primitive.triangle_count().div_ceil(32);
                hits.insert(p.key, (0..words).map(|_| rng.next() as u32).collect());
            }
            Faces::Hits(hits)
        }
        1 => Faces::All,
        2 => Faces::Selected,
        3 => Faces::Unselected,
        _ => Faces::Layer(rng.below(doc.layers().len())),
    }
}

fn bounds(doc: &Document) -> (Vec3, Vec3) {
    crate::bounds::points_box(doc.splats().positions.iter().copied())
}

fn layer_change(rng: &mut Rng, doc: &Document, kind: &str) -> LayerChange {
    match kind {
        "Name" => LayerChange::Name(format!("l{}", rng.below(100))),
        "Visible" => LayerChange::Visible(rng.chance(2)),
        "Transform" => LayerChange::Transform(Trs::from_matrix(Mat4::from_translation(Vec3::new(
            rng.unit(),
            0.0,
            1.0,
        )))),
        "Adjust" => LayerChange::Adjust(ColorAdjust {
            hue_deg: 90.0 * rng.unit(),
            opacity: rng.unit(),
            ..ColorAdjust::IDENTITY
        }),
        "ContactShadows" => LayerChange::ContactShadows(ContactShadowSettings {
            casts: rng.chance(2),
            receives: rng.chance(2),
            captured: rng.chance(2),
        }),
        "Relit" => LayerChange::Relit(rng.chance(2)),
        "CapturedLight" => LayerChange::CapturedLight(0.5 + rng.unit()),
        "LightBaked" => LayerChange::LightBaked(rng.chance(2)),
        "Crop" => {
            let (lo, hi) = bounds(doc);
            let far = lo.lerp(hi, 0.3 + 0.5 * rng.unit());
            LayerChange::Crop(Some(Crop::around(CropShape::Box, lo, far)))
        }
        "Capture" => {
            let capture = || CaptureRef::new(Capture::default());
            LayerChange::Capture((!rng.chance(3)).then(capture))
        }
        "LostCapture" => LayerChange::LostCapture(lost_capture(rng.below(100))),
        "NodeVisible" => LayerChange::NodeVisible {
            node: 0,
            visible: rng.chance(2),
        },
        "NodeTransform" => LayerChange::NodeTransform {
            node: 0,
            local: Mat4::from_rotation_z(rng.unit()),
        },
        _ => panic!("a new kind of layer change: make a random {kind} here"),
    }
}

fn lost_capture(folder: usize) -> LostCapture {
    LostCapture {
        root: format!("captures/{folder}"),
        frame: Capture::default().frame,
    }
}

/// A [`LayerChange`] of `kind`, and a layer that takes it (some are for splat
/// layers or for meshes only), or any layer if none does.
fn change_layer(rng: &mut Rng, doc: &Document, kind: &str) -> (usize, LayerChange) {
    let change = layer_change(rng, doc, kind);
    let layers = doc.layers();
    let takes = |&i: &usize| change.clone().set(&mut layers[i].clone(), i).is_ok();
    let mut able: Vec<usize> = (0..layers.len()).filter(takes).collect();
    if able.is_empty() {
        able.extend(0..layers.len());
    }
    (able[rng.below(able.len())], change)
}

/// A few groups of 1 to 3 splats not deleted yet, each first one moved
/// a little, as one [`Edit::MergeSplats`].
fn merge_splats(rng: &mut Rng, doc: &Document) -> Edit {
    let mut free = doc.indices_where(|i| !doc.states()[i].is_deleted());
    let mut splats = Vec::new();
    let mut sizes = Vec::new();
    for _ in 0..1 + rng.below(3) {
        let size = (1 + rng.below(3)).min(free.len());
        if size == 0 {
            break;
        }
        for _ in 0..size {
            splats.push(free.swap_remove(rng.below(free.len())));
        }
        sizes.push(size as u32);
    }
    let mut firsts = Vec::new();
    let mut at = 0;
    for &s in &sizes {
        firsts.push(splats[at]);
        at += s as usize;
    }
    let mut merged = doc.splats().subset(&firsts);
    for p in &mut merged.positions {
        p[1] += rng.unit();
    }
    if rng.chance(2) {
        merged.sh_rest = crate::Rows::new(0);
    }
    Edit::MergeSplats {
        weights: splats.iter().map(|_| 0.5 + rng.unit()).collect(),
        splats,
        sizes,
        merged,
    }
}

/// A few splats moved and recolored, some with their higher SH cut.
fn set_splats(rng: &mut Rng, doc: &Document) -> Edit {
    let n = doc.splats().len();
    let splats: Vec<u32> = (0..1 + rng.below(6)).map(|_| rng.below(n) as u32).collect();
    let k = splats.len();
    let sh = rng.chance(2).then(|| vec![0.25; k * 9]);
    Edit::SetSplats {
        values: SplatValues {
            positions: Some((0..k).map(|_| [rng.unit(), 2.0, 0.0]).collect()),
            sh_dc: rng.chance(2).then(|| vec![[0.1, 0.2, 0.3]; k]),
            sh_rest: sh,
            sh_rest_count: 9,
            ..SplatValues::default()
        },
        splats,
    }
}

/// Random paint on one placed primitive's vertices.
fn paint_faces(rng: &mut Rng, doc: &Document) -> Edit {
    let placed = doc.placed_primitives();
    let faces = placed
        .get(rng.below(placed.len().max(1)))
        .map(|p| FacePaint {
            key: p.key,
            weights: p.primitive.positions.iter().map(|_| rng.unit()).collect(),
            only: rng.chance(2).then(|| {
                let words = p.primitive.triangle_count().div_ceil(32);
                (0..words).map(|_| rng.next() as u32).collect()
            }),
        })
        .into_iter()
        .collect();
    Edit::PaintFaces {
        faces,
        paint: Paint::default(),
    }
}

/// An edit of the scene's measurements, saved views or camera paths, of
/// `kind`.
fn scene_object(rng: &mut Rng, doc: &Document, kind: &str) -> Edit {
    let measurements = doc.measurements().len().max(1);
    let views = doc.views().len().max(1);
    let paths = doc.paths().len().max(1);
    match kind {
        "AddMeasurement" => Edit::AddMeasurement {
            measurement: measurement(rng),
        },
        "ChangeMeasurement" => Edit::ChangeMeasurement {
            index: rng.below(measurements),
            measurement: measurement(rng),
        },
        "RemoveMeasurement" => Edit::RemoveMeasurement {
            index: rng.below(measurements),
        },
        "AddView" => Edit::AddView {
            view: saved_view(rng),
        },
        "ChangeView" => Edit::ChangeView {
            index: rng.below(views),
            view: saved_view(rng),
        },
        "RemoveView" => Edit::RemoveView {
            index: rng.below(views),
        },
        "AddPath" => Edit::AddPath {
            path: camera_path(rng),
        },
        "ChangePath" => Edit::ChangePath {
            index: rng.below(paths),
            path: camera_path(rng),
        },
        "RemovePath" => Edit::RemovePath {
            index: rng.below(paths),
        },
        _ => unreachable!("{kind} isn't a scene object's edit"),
    }
}

fn random_edit(rng: &mut Rng, doc: &Document, kind: &str) -> Edit {
    let layers = doc.layers().len();
    let layer = rng.below(layers);
    let n = doc.splats().len();
    match kind {
        "Select" => Edit::Select {
            splats: splats(rng, doc),
            mode: mode(rng),
        },
        "SelectFaces" => Edit::SelectFaces {
            faces: faces(rng, doc),
            mode: mode(rng),
        },
        "SetStates" => Edit::SetStates {
            splats: splats(rng, doc),
            change: change(rng),
        },
        "SetFaceStates" => Edit::SetFaceStates {
            faces: faces(rng, doc),
            change: change(rng),
        },
        "SplitOffFaces" => Edit::SplitOffFaces {
            faces: faces(rng, doc),
        },
        "SplitOffSplats" => Edit::SplitOffSplats {
            splats: splats(rng, doc),
        },
        "SetSplats" => set_splats(rng, doc),
        "MoveSelection" => Edit::MoveSelection {
            delta: Mat4::from_rotation_translation(
                Quat::from_rotation_y(rng.unit()),
                Vec3::new(rng.unit(), 1.0, 0.0),
            ),
            soft: rng.chance(2).then_some(2.0),
        },
        "AddLayer" => Edit::AddLayer {
            name: "new".into(),
            content: NewLayer::Splats(cloud(1 + rng.below(6), 10.0 * rng.unit())),
            settings: vec![LayerChange::Transform(Trs::from_matrix(Mat4::from_scale(
                Vec3::splat(2.0),
            )))],
            select: rng.chance(2),
        },
        "AddMeshLayer" => Edit::AddLayer {
            name: "mesh".into(),
            content: NewLayer::Mesh(grid()),
            settings: vec![],
            select: rng.chance(2),
        },
        "DuplicateLayer" => Edit::DuplicateLayer { layer },
        "RemoveLayer" => Edit::RemoveLayer { layer },
        "MoveLayer" => Edit::MoveLayer {
            layer,
            target: rng.below(layers),
            above: rng.chance(2),
        },
        "MergeLayer" => Edit::MergeLayer {
            src: layer,
            dst: rng.below(layers),
        },
        "ChangeLayer" => {
            let kinds = layer_change_kinds();
            let kind = kinds[rng.below(kinds.len())];
            let (layer, change) = change_layer(rng, doc, kind);
            Edit::ChangeLayer { layer, change }
        }
        "MoveScene" => Edit::MoveScene {
            scene_move: SceneMove {
                rotation: Quat::from_rotation_y(rng.unit()),
                scale: 0.5 + rng.unit(),
                translation: Vec3::new(0.0, rng.unit(), 0.0),
            },
        },
        "SetUnits" => Edit::SetUnits {
            per_meter: (!rng.chance(3)).then(|| 0.5 + rng.unit()),
        },
        "SetUpAxis" => Edit::SetUpAxis {
            up: UpAxis::ALL[rng.below(UpAxis::ALL.len())],
        },
        "SetPluginData" => Edit::SetPluginData {
            key: "k".into(),
            layer: rng.chance(2).then_some(layer),
            value: (!rng.chance(3)).then(|| format!("v{}", rng.below(4))),
        },
        "AddMeasurement" | "ChangeMeasurement" | "RemoveMeasurement" | "AddView" | "ChangeView"
        | "RemoveView" | "AddPath" | "ChangePath" | "RemovePath" => scene_object(rng, doc, kind),
        "SetLighting" | "SetEnvironment" => lighting(rng, kind),
        "Paint" => {
            let count = 1 + rng.below(10);
            let mut splats: Vec<u32> = (0..count).map(|_| rng.below(n) as u32).collect();
            splats.sort_unstable();
            splats.dedup();
            let weights = splats.iter().map(|_| rng.unit()).collect();
            Edit::Paint {
                splats,
                weights,
                paint: Paint::default(),
            }
        }
        "PaintFaces" => paint_faces(rng, doc),
        "MergeSplats" => merge_splats(rng, doc),
        "Deform" => {
            let (lo, hi) = bounds(doc);
            let mut lattice =
                Lattice::around(lo, hi, Quat::IDENTITY, [2, 2, 2], Interpolation::Smooth);
            let corner = rng.below(lattice.points.len());
            lattice.points[corner] += Vec3::new(0.0, 1.0 + rng.unit(), 0.0);
            Edit::Deform { lattice }
        }
        "ApplyCrop" => {
            let (layer, change) = change_layer(rng, doc, "Crop");
            let crop = Edit::ChangeLayer { layer, change };
            Edit::Batch(vec![crop, Edit::ApplyCrop { layer }])
        }
        "ReduceSh" => Edit::ReduceSh {
            layer,
            keep: rng.below(3) as u8,
        },
        "RewriteSplats" => match set_splats(rng, doc) {
            Edit::SetSplats { splats, values } => Edit::RewriteSplats { splats, values },
            _ => unreachable!("set_splats makes a SetSplats"),
        },
        "Batch" => {
            let mut parts = edit_kinds();
            parts.retain(|kind| *kind != "Batch");
            let mut part = || {
                let kind = parts[rng.below(parts.len())];
                random_edit(rng, doc, kind)
            };
            let first = part();
            Edit::Batch(vec![first, part()])
        }
        _ => panic!("a new kind of edit: make a random {kind} here"),
    }
}

/// Every kind of edit, and of change to a layer, undoes and redoes cleanly,
/// made on documents that earlier edits left: whatever an edit makes, and
/// whatever came before.
#[test]
fn every_kind_of_edit_undoes_and_redoes() {
    let (edits, changes) = (edit_kinds(), layer_change_kinds());
    let kinds: Vec<_> = edits.iter().chain(&changes).collect();
    let mut changed = BTreeSet::new();
    for seed in 1..=6u64 {
        let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        let mut doc = doc();
        for step in 0..4 * kinds.len() {
            let at = step % kinds.len();
            let edit = if at < edits.len() {
                random_edit(&mut rng, &doc, kinds[at])
            } else {
                let (layer, change) = change_layer(&mut rng, &doc, kinds[at]);
                Edit::ChangeLayer { layer, change }
            };
            if assert_edit_undoes(&mut doc, edit) == Ok(true) {
                changed.insert(at);
            }
        }
    }
    let missing: Vec<_> = (0..kinds.len())
        .filter(|at| !changed.contains(at))
        .map(|at| kinds[at])
        .collect();
    assert!(missing.is_empty(), "never changed anything: {missing:?}");
}

/// A layer has a capture or a lost one: setting either takes the other's
/// place, and undoing it brings the other back.
#[test]
fn a_capture_and_a_lost_one_replace_each_other() {
    let mut doc = doc();
    let capture = || LayerChange::Capture(Some(CaptureRef::new(Capture::default())));
    let lost = || LayerChange::LostCapture(lost_capture(0));
    for (change, has_capture) in [(lost(), false), (capture(), true), (lost(), false)] {
        let edit = Edit::ChangeLayer { layer: 0, change };
        assert_eq!(assert_edit_undoes(&mut doc, edit), Ok(true));
        let layer = &doc.layers()[0];
        assert_eq!(layer.capture.is_some(), has_capture);
        assert_eq!(layer.lost_capture.is_some(), !has_capture);
    }
}

#[test]
fn a_scene_move_takes_the_measurements_along() {
    use crate::measure::MeasureKind;
    let mut doc = Document::new(cloud(4, 0.0), "a");
    let h = &mut History::default();
    let kept = Measurement {
        name: "m".into(),
        visible: true,
        kind: MeasureKind::Distance {
            points: vec![glam::Vec3::ZERO, glam::Vec3::X],
        },
    };
    apply(
        h,
        &mut doc,
        "Keep",
        Edit::AddMeasurement {
            measurement: kept.clone(),
        },
    )
    .unwrap();
    let scene_move = SceneMove::scale_about(glam::Vec3::ZERO, 2.0);
    apply(h, &mut doc, "Scale", Edit::MoveScene { scene_move }).unwrap();
    assert_eq!(doc.measurements()[0].length(), 2.0);
    h.undo(&mut doc);
    assert_eq!(doc.measurements(), [kept]);
    h.undo(&mut doc);
    assert!(doc.measurements().is_empty());
    let gone = Edit::ChangeMeasurement {
        index: 0,
        measurement: one_point(),
    };
    assert!(apply(h, &mut doc, "Change", gone).is_err());
}

/// A measurement no edit keeps: one point.
fn one_point() -> Measurement {
    Measurement {
        name: "bad".into(),
        visible: true,
        kind: crate::measure::MeasureKind::Distance {
            points: vec![glam::Vec3::ZERO],
        },
    }
}

#[test]
fn a_crop_deselects_what_it_cuts_away() {
    let mut doc = Document::new(cloud(40, 0.0), "a");
    let h = &mut History::default();
    let all = Edit::Select {
        splats: Splats::All,
        mode: SelectionMode::Set,
    };
    apply(h, &mut doc, "Select All", all).unwrap();
    // Keeping splats 0 to 20 (at (i, i / 2, -i)), with some room.
    let (lo, hi) = (
        glam::Vec3::new(-0.5, -0.5, -20.5),
        glam::Vec3::new(20.5, 10.5, 0.5),
    );
    let mut crop = Crop::around(crate::crop::CropShape::Box, lo, hi);
    let change = LayerChange::Crop(Some(crop.clone()));
    apply(h, &mut doc, "Crop", Edit::ChangeLayer { layer: 0, change }).unwrap();
    let kept = (0..40).filter(|&i| doc.is_kept(i)).count();
    assert_eq!(kept, 21);
    assert_eq!(doc.selected_count(), 21);
    // Without the crop, the splats it cut are back unselected.
    crop.volumes[0].enabled = false;
    let change = LayerChange::Crop(Some(crop));
    apply(h, &mut doc, "Off", Edit::ChangeLayer { layer: 0, change }).unwrap();
    assert_eq!(doc.selected_count(), kept);
    h.undo(&mut doc);
    h.undo(&mut doc);
    assert_eq!(doc.selected_count(), 40);
}

#[test]
fn set_wide_kinds_are_the_active_layers() {
    let mut doc = doc();
    doc.set_active_layer(1);
    let h = &mut History::default();
    let hidden = |doc: &Document, layer: u16| {
        (0..doc.len())
            .filter(|&i| doc.layer_of()[i] == layer && doc.states()[i].is_hidden())
            .count()
    };
    let states = |splats, change| Edit::SetStates { splats, change };
    let hide = states(Splats::Unselected, StateChange::Hide);
    apply(h, &mut doc, "Hide Unselected", hide).unwrap();
    // Layer 1's splats are 40 to 59; every third one is selected.
    let selected = (40..60).filter(|i| i % 3 == 0).count();
    assert_eq!((hidden(&doc, 0), hidden(&doc, 1)), (0, 20 - selected));
    let hide_a = states(Splats::Layer(0), StateChange::Hide);
    apply(h, &mut doc, "Hide", hide_a).unwrap();
    let unhide = states(Splats::All, StateChange::Unhide);
    apply(h, &mut doc, "Unhide All", unhide).unwrap();
    assert_eq!((hidden(&doc, 0), hidden(&doc, 1)), (40, 0));

    // The mesh layer's faces only while it's active.
    let hide_faces = || Edit::SetFaceStates {
        faces: Faces::All,
        change: StateChange::Hide,
    };
    assert_eq!(apply(h, &mut doc, "Hide", hide_faces()), Ok(false));
    doc.set_active_layer(2);
    assert_eq!(apply(h, &mut doc, "Hide", hide_faces()), Ok(true));
    assert!(doc.face_counts().hidden > 0);
}

#[test]
fn an_edit_that_changes_nothing_adds_no_step() {
    let mut doc = doc();
    doc.set_active_layer(0);
    let h = &mut History::default();
    let all = || Edit::Select {
        splats: Splats::All,
        mode: SelectionMode::Set,
    };
    assert_eq!(apply(h, &mut doc, "Select All", all()), Ok(true));
    assert_eq!(apply(h, &mut doc, "Select All", all()), Ok(false));
    // Splats' values set to what they are, in a document with SH.
    assert!(doc.splats().sh_rest_count() > 0);
    let same = Edit::SetSplats {
        splats: vec![0, 1],
        values: SplatValues {
            opacities: Some(doc.splats().opacities.copy_of(0..2)),
            ..SplatValues::default()
        },
    };
    assert_eq!(apply(h, &mut doc, "Set", same), Ok(false));
    assert_eq!(h.done_names().count(), 1);
}

#[test]
fn set_splats_sets_the_selectable_ones_the_last_values_named_winning() {
    let mut doc = doc();
    let h = &mut History::default();
    let hide = Edit::SetStates {
        splats: Splats::Indices(vec![1]),
        change: StateChange::Hide,
    };
    apply(h, &mut doc, "Hide", hide).unwrap();
    let set = |splats: Vec<u32>, values| Edit::SetSplats { splats, values };
    let values = SplatValues {
        positions: Some(vec![[1.0, 2.0, 3.0], [4.0, 5.0, 6.0], [7.0, 8.0, 9.0]]),
        rotations: Some(vec![[2.0, 0.0, 0.0, 0.0]; 3]),
        // Three bands for a document with one: cut to the first.
        sh_rest: Some((0..72).map(|k| k as f32).collect()),
        sh_rest_count: 24,
        ..SplatValues::default()
    };
    let before = doc.splats().clone();
    let edit = set(vec![0, 1, 0], values.clone());
    assert_eq!(apply(h, &mut doc, "Set", edit), Ok(true));
    let cloud = doc.splats();
    assert_eq!(cloud.positions[0], [7.0, 8.0, 9.0], "the later values");
    assert_eq!(cloud.rotations[0], [1.0, 0.0, 0.0, 0.0], "normalized");
    assert_eq!(cloud.positions[1], before.positions[1], "hidden: kept");
    let rest = cloud.sh_rest.row(0);
    assert_eq!(rest, [48.0, 49.0, 50.0, 56.0, 57.0, 58.0, 64.0, 65.0, 66.0]);
    assert_eq!(cloud.scales[0], before.scales[0], "not given: kept");

    let short = SplatValues {
        opacities: Some(vec![0.0]),
        ..SplatValues::default()
    };
    assert!(matches!(
        apply(h, &mut doc, "Set", set(vec![2, 3], short)),
        Err(EditError::Invalid(_))
    ));
    let zero = SplatValues {
        rotations: Some(vec![[0.0; 4]]),
        ..SplatValues::default()
    };
    assert!(apply(h, &mut doc, "Set", set(vec![2], zero)).is_err());
    let past = set(vec![u32::MAX], SplatValues::default());
    assert_eq!(
        apply(h, &mut doc, "Set", past),
        Err(EditError::NoSplat(u32::MAX))
    );
    let hidden = SplatValues {
        opacities: Some(vec![0.0]),
        ..SplatValues::default()
    };
    assert_eq!(apply(h, &mut doc, "Set", set(vec![1], hidden)), Ok(false));
}

#[test]
fn values_no_document_could_take_are_told_without_one() {
    let bad = [
        Edit::SetUnits {
            per_meter: Some(0.0),
        },
        Edit::MoveSelection {
            delta: Mat4::IDENTITY,
            soft: Some(-1.0),
        },
        Edit::ChangeLayer {
            layer: 0,
            change: LayerChange::Name(" ".into()),
        },
        Edit::ChangeLayer {
            layer: 0,
            change: LayerChange::Crop(Some(Crop::new(CropVolume {
                volume: Trs {
                    scale: Vec3::X,
                    ..Trs::IDENTITY
                },
                ..CropVolume::around(CropShape::Box, Vec3::ZERO, Vec3::ONE)
            }))),
        },
        Edit::MergeSplats {
            splats: vec![3, 1, 3],
            sizes: vec![2, 1],
            weights: vec![1.0; 3],
            merged: cloud(2, 0.0),
        },
    ];
    for edit in bad {
        assert!(edit.check().is_err(), "{edit:?}");
        let batch = Edit::Batch(vec![Edit::SetUnits { per_meter: None }, edit]);
        assert!(batch.check().is_err(), "{batch:?}");
        let mut doc = doc();
        assert!(apply(&mut History::default(), &mut doc, "t", batch).is_err());
    }
    // A layer that isn't there takes a document to tell.
    assert_eq!(Edit::RemoveLayer { layer: 99 }.check(), Ok(()));
}

#[test]
fn a_batch_is_one_step_whose_parts_see_the_ones_before() {
    let mut doc = doc();
    let h = &mut History::default();
    let next = doc.layers().len();
    let batch = Edit::Batch(vec![
        Edit::AddLayer {
            name: "new".into(),
            content: NewLayer::Splats(cloud(3, 0.0)),
            settings: vec![],
            select: false,
        },
        Edit::ChangeLayer {
            layer: next,
            change: LayerChange::Name("renamed".into()),
        },
    ]);
    assert_eq!(apply(h, &mut doc, "Paste", batch), Ok(true));
    assert_eq!(doc.layers()[next].name, "renamed");
    assert_eq!(h.undo_name(), Some("Paste"));
    h.undo(&mut doc);
    assert_eq!(doc.layers().len(), next);
}

#[test]
fn a_part_that_fails_leaves_nothing_of_the_batch() {
    let mut doc = doc();
    let h = &mut History::default();
    let selected = doc.selected_indices();
    let batch = Edit::Batch(vec![
        Edit::Select {
            splats: Splats::All,
            mode: SelectionMode::Set,
        },
        Edit::RemoveLayer { layer: 99 },
    ]);
    assert_eq!(apply(h, &mut doc, "t", batch), Err(EditError::NoLayer(99)));
    assert_eq!(doc.selected_indices(), selected);
    assert_eq!(h.done_names().count(), 0);
}

#[test]
fn an_edit_naming_what_an_undo_took_away_since_is_refused() {
    let mut doc = doc();
    let h = &mut History::default();
    let added = doc.layers().len();
    let add = |name: &str| Edit::AddLayer {
        name: name.into(),
        content: NewLayer::Splats(cloud(3, 0.0)),
        settings: vec![],
        select: false,
    };
    apply(h, &mut doc, "Add", add("first")).unwrap();
    let hide = |layer| Edit::ChangeLayer {
        layer,
        change: LayerChange::Visible(false),
    };
    // Both made while layer \`added\` is "first".
    let stale = Named::new("Hide", hide(added), &doc);
    let still_fine = Named::new("Hide", hide(0), &doc);
    h.undo(&mut doc);
    apply(h, &mut doc, "Add", add("second")).unwrap();
    assert_eq!(doc.layers()[added].name, "second");
    assert_eq!(h.apply(&mut doc, stale), Err(EditError::Stale));
    assert!(doc.layers()[added].visible);
    assert_eq!(h.apply(&mut doc, still_fine), Ok(true));
    // Made after the undo, it names "second".
    assert_eq!(apply(h, &mut doc, "Hide", hide(added)), Ok(true));
}

#[test]
fn an_edit_for_another_document_is_refused() {
    let other = doc();
    let mut doc = doc();
    let named = Named::new("Hide", Edit::RemoveLayer { layer: 0 }, &other);
    let h = &mut History::default();
    assert_eq!(h.apply(&mut doc, named), Err(EditError::OtherDocument));
}

#[test]
fn an_edit_is_named_in_the_history_as_asked() {
    let mut doc = doc();
    let h = &mut History::default();
    apply(h, &mut doc, "Throw Away", Edit::RemoveLayer { layer: 1 }).unwrap();
    assert_eq!(h.undo_name(), Some("Throw Away"));
}

/// The edits that replace the editing menu's commands do what they do.
/// Checks that `edit` does to a document with some splats and faces
/// selected, hidden and locked, and layer `active` active, what the
/// command `command` makes does.
fn same(active: usize, edit: Edit, command: &dyn Fn(&Document) -> Option<Box<dyn Command>>) {
    let (mut a, mut b) = (doc(), doc());
    // Some faces selected, some hidden: faces 0 to 5, then 2 and 3.
    for d in [&mut a, &mut b] {
        let key = d.placed_primitives()[0].key;
        let select = |bits| Edit::SelectFaces {
            faces: Faces::Hits(FaceHits::from([(key, vec![bits])])),
            mode: SelectionMode::Set,
        };
        let h = &mut History::default();
        apply(h, d, "t", select(0b1100)).unwrap();
        apply(
            h,
            d,
            "t",
            Edit::SetFaceStates {
                faces: Faces::Selected,
                change: StateChange::Hide,
            },
        )
        .unwrap();
        // Face 0 and splat 0 locked, for the unlocking edits.
        let lock = StateChange::Lock;
        let face = Faces::Hits(FaceHits::from([(key, vec![1])]));
        apply(
            h,
            d,
            "t",
            Edit::SetFaceStates {
                faces: face,
                change: lock,
            },
        )
        .unwrap();
        let splat = Splats::Indices(vec![0]);
        apply(
            h,
            d,
            "t",
            Edit::SetStates {
                splats: splat,
                change: lock,
            },
        )
        .unwrap();
        apply(h, d, "t", select(0b11_0011)).unwrap();
        d.set_active_layer(active);
    }
    let shown = format!("{edit:?}");
    assert!(
        apply(&mut History::default(), &mut a, "t", edit).unwrap(),
        "{shown}"
    );
    command(&b).expect("changes something").apply(&mut b);
    assert_eq!(a.states(), b.states(), "{shown}");
    // Meshes get new ids in each document: compare what they hold.
    let layers = |d: &Document| {
        d.layers()
            .iter()
            .map(|l| {
                let triangles: usize = l.mesh_scene().map_or(0, |s| {
                    s.nodes
                        .iter()
                        .filter_map(|n| n.mesh.as_ref())
                        .flat_map(|m| &m.primitives)
                        .map(Primitive::triangle_count)
                        .sum()
                });
                (l.name.clone(), l.visible, l.removed, triangles)
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(layers(&a), layers(&b), "{shown}");
    let faces = |d: &Document| {
        [FaceFlag::Selected, FaceFlag::Hidden].map(|f| {
            d.flagged_faces(f)
                .iter()
                .map(|(_, b)| b.count())
                .sum::<usize>()
        })
    };
    assert_eq!(faces(&a), faces(&b), "{shown}");
}

#[test]
fn splat_edits_do_what_the_commands_they_replace_do() {
    // In the active layer, 0: the other one's selection is cleared by
    // `Set` and kept otherwise.
    let select = |splats, mode| Edit::Select { splats, mode };
    same(0, select(Splats::All, SelectionMode::Set), &|d| {
        boxed(SelectionChange::from_fn("t", d, |i, _| {
            d.layer_of()[i] == 0
        }))
    });
    same(0, select(Splats::All, SelectionMode::Subtract), &|d| {
        boxed(SelectionChange::from_fn("t", d, |i, s| {
            s && d.layer_of()[i] != 0
        }))
    });
    same(0, select(Splats::Unselected, SelectionMode::Set), &|d| {
        boxed(SelectionChange::from_fn("t", d, |i, s| {
            d.layer_of()[i] == 0 && !s
        }))
    });
    same(1, select(Splats::Layer(1), SelectionMode::Add), &|d| {
        boxed(SelectionChange::from_fn("t", d, |i, s| {
            s || d.layer_of()[i] == 1
        }))
    });
}

#[test]
fn a_mask_within_leaves_out_splats_past_the_end() {
    let within = |words, len| match Splats::mask_within(words, len) {
        Splats::Mask(words) => words,
        other => panic!("{other:?}"),
    };
    assert_eq!(within(vec![u32::MAX; 3], 40), [u32::MAX, 0xff]);
    assert_eq!(within(vec![7], 64), [7]);
    // One that ends before the splats do is whole.
    assert_eq!(within(vec![u32::MAX], 40), [u32::MAX]);
    assert_eq!(within(vec![u32::MAX; 2], 32), [u32::MAX]);
}

#[test]
fn a_layer_added_with_all_its_parts_is_like_it() {
    let mut doc = doc();
    let h = &mut History::default();
    let scene = grid();
    let like = Layer {
        transform: Trs {
            translation: Vec3::X,
            ..Trs::IDENTITY
        },
        visible: false,
        relit: false,
        ..Layer::mesh("m", scene.clone())
    };
    let add = Edit::AddLayer {
        name: "m".into(),
        content: NewLayer::Mesh(scene),
        settings: LayerChange::settings_of(&like),
        select: false,
    };
    apply(h, &mut doc, "Add", add).unwrap();
    assert_eq!(doc.layers().last(), Some(&like));
}

#[test]
fn a_mesh_added_selected_comes_with_its_faces_selected() {
    let mut doc = doc();
    let h = &mut History::default();
    let before = doc.selected_face_count();
    let add = Edit::AddLayer {
        name: "m".into(),
        content: NewLayer::Mesh(grid()),
        settings: vec![],
        select: true,
    };
    apply(h, &mut doc, "Paste", add).unwrap();
    assert_eq!(doc.selected_face_count(), before + 18);
    assert_eq!(h.done_names().count(), 1);
}
