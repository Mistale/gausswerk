use std::f32::consts::{FRAC_PI_2, PI};
use std::sync::Arc;

use glam::{Quat, Vec3};
use gw_core::crop::{Crop, CropShape};
use gw_core::mesh::{Material, Mesh, MeshScene, Primitive};
use gw_core::primitive::{Shape, SplatStyle, surfels_to_cloud};
use gw_core::{Layer, SplatCloud, SplatState};

use super::*;

const CELL: f32 = 0.1;
/// Surfaces read within about a cell of where the splats lie.
const TOLERANCE: f32 = CELL * 1.01;
const BODY: Body = Body {
    radius: 0.25,
    height: 1.8,
    step: 0.35,
};
const GRAVITY: f32 = 9.81;
const DT: f32 = 1.0 / 60.0;

/// Splats covering `shape`, turned by `rotation` and moved to `offset`.
fn splats(shape: Shape, rotation: Quat, offset: Vec3) -> SplatCloud {
    let mut surfels = shape.surfels(0.05, 0.3, 7);
    for s in &mut surfels {
        s.position = rotation * s.position + offset;
        s.rotation = rotation * s.rotation;
    }
    surfels_to_cloud(
        &surfels,
        &vec![Vec3::ONE; surfels.len()],
        &SplatStyle::default(),
    )
}

fn floor() -> SplatCloud {
    let plane = Shape::Plane {
        width: 10.0,
        depth: 10.0,
    };
    splats(plane, Quat::IDENTITY, Vec3::ZERO)
}

fn document(parts: &[SplatCloud]) -> Document {
    let mut cloud = SplatCloud::with_capacity(0, 0);
    for part in parts {
        cloud.append(part);
    }
    Document::new(cloud, "test")
}

fn grid(doc: &Document) -> CollisionGrid {
    CollisionGrid::build(doc, Quat::IDENTITY, &CollisionParams::with_cell(CELL))
}

/// Steps `walker` for `seconds` at `velocity`.
fn walk(walker: &mut Walker, grid: &CollisionGrid, velocity: Vec3, seconds: f32) {
    for _ in 0..(seconds / DT) as usize {
        walker.step(grid, &BODY, velocity, None, GRAVITY, DT);
    }
}

#[test]
fn floor_is_found_and_floaters_are_dropped() {
    // A few splats floating at head height.
    let floater = splats(Shape::Disc { radius: 0.06 }, Quat::IDENTITY, Vec3::Y * 1.5);
    let doc = document(&[floor(), floater]);
    let grid = grid(&doc);
    let g = grid.ground(Vec3::ZERO, 0.1, 1.0, -1.0).expect("floor");
    assert!(g.abs() <= TOLERANCE, "floor at {g}");
    assert!(!grid.is_solid(grid.cell_of(Vec3::Y * 1.5)));
    // From above the floater, the floor is the only ground.
    let g = grid.ground(Vec3::ZERO, 0.1, 3.0, -1.0).unwrap();
    assert!(g.abs() <= TOLERANCE);
    // Nothing outside the floor.
    assert_eq!(grid.ground(Vec3::X * 20.0, 0.1, 3.0, -10.0), None);
}

#[test]
fn faint_and_hidden_splats_are_not_solid() {
    let mut faint = floor();
    let style = SplatStyle {
        opacity: 0.01,
        ..Default::default()
    };
    faint
        .opacities
        .fill(gw_core::encoding::logit(style.opacity));
    assert_eq!(grid(&document(&[faint])).solid_cells(), 0);

    // Spread so wide by its Mip-Splatting filter that hardly any is left.
    let mut spread = floor();
    spread.filter_3d = Some(vec![10.0; spread.len()].into());
    assert_eq!(grid(&document(&[spread])).solid_cells(), 0);

    let mut doc = document(&[floor()]);
    doc.layer_mut(0).visible = false;
    assert_eq!(grid(&doc).solid_cells(), 0);
}

#[test]
fn walker_falls_and_lands() {
    let doc = document(&[floor()]);
    let grid = grid(&doc);
    let mut walker = Walker::new(&grid, Vec3::Y * 3.0, &BODY);
    assert!(!walker.on_ground);
    walk(&mut walker, &grid, Vec3::ZERO, 2.0);
    assert!(walker.on_ground);
    assert!(
        walker.feet.y.abs() <= TOLERANCE,
        "feet at {}",
        walker.feet.y
    );
    // And stays there while walking.
    walk(&mut walker, &grid, Vec3::X * 1.5, 2.0);
    assert!(walker.on_ground);
    assert!(
        (walker.feet.x - 3.0).abs() < 0.05,
        "feet at {}",
        walker.feet
    );
    assert!(walker.feet.y.abs() <= TOLERANCE);
}

#[test]
fn walker_starting_below_eye_height_stands_on_the_floor() {
    let doc = document(&[floor()]);
    let grid = grid(&doc);
    // Feet under the floor, head above it.
    let walker = Walker::new(&grid, Vec3::Y * -1.0, &BODY);
    assert!(walker.on_ground);
    assert!(walker.feet.y.abs() <= TOLERANCE);
}

#[test]
fn walls_stop_the_walker_and_it_slides_along_them() {
    // A wall facing −X at x = 2.
    let wall = Shape::Plane {
        width: 3.0,
        depth: 10.0,
    };
    let wall = splats(
        wall,
        Quat::from_rotation_z(FRAC_PI_2),
        Vec3::new(2.0, 1.5, 0.0),
    );
    let doc = document(&[floor(), wall]);
    let grid = grid(&doc);
    let mut walker = Walker::new(&grid, Vec3::ZERO, &BODY);
    // Diagonally into the wall: blocked along X, still moving along Z.
    walk(&mut walker, &grid, Vec3::new(1.5, 0.0, 1.5), 3.0);
    let gap = 2.0 - walker.feet.x;
    assert!(
        gap > BODY.radius - 2.0 * CELL && gap < BODY.radius + 2.0 * CELL,
        "feet at {}",
        walker.feet
    );
    assert!(walker.feet.z > 4.0, "feet at {}", walker.feet);
    assert!(walker.on_ground);
}

#[test]
fn low_ledges_are_climbed_and_high_ones_block() {
    let step = |height: f32| {
        let size = Vec3::new(2.0, height, 4.0);
        splats(
            Shape::Box { size },
            Quat::IDENTITY,
            Vec3::new(2.0, height * 0.5, 0.0),
        )
    };
    for (height, climbed) in [(0.2, true), (0.7, false)] {
        let doc = document(&[floor(), step(height)]);
        let grid = grid(&doc);
        let mut walker = Walker::new(&grid, Vec3::new(-1.0, 0.0, 0.0), &BODY);
        walk(&mut walker, &grid, Vec3::X * 1.5, 2.0);
        assert_eq!(
            walker.feet.x > 1.0,
            climbed,
            "{height}: feet at {}",
            walker.feet
        );
        if climbed {
            assert!(
                (walker.feet.y - height).abs() <= TOLERANCE,
                "feet at {}",
                walker.feet
            );
        }
    }
}

#[test]
fn ceilings_stop_jumps() {
    let ceiling = Shape::Plane {
        width: 10.0,
        depth: 10.0,
    };
    let ceiling = splats(ceiling, Quat::from_rotation_x(PI), Vec3::Y * 2.2);
    let doc = document(&[floor(), ceiling]);
    let grid = grid(&doc);
    let mut walker = Walker::new(&grid, Vec3::ZERO, &BODY);
    let mut highest: f32 = 0.0;
    walker.step(&grid, &BODY, Vec3::ZERO, Some(4.0), GRAVITY, DT);
    for _ in 0..120 {
        walker.step(&grid, &BODY, Vec3::ZERO, None, GRAVITY, DT);
        highest = highest.max(walker.feet.y);
    }
    // The head stays below the ceiling (a 4 m/s jump would rise 0.8 m).
    assert!(highest + BODY.height <= 2.2 + CELL, "rose to {highest}");
    assert!(highest > 0.2);
    assert!(walker.on_ground);
}

#[test]
fn walker_hovers_where_there_is_no_ground() {
    let doc = document(&[floor()]);
    let grid = grid(&doc);
    let mut walker = Walker::new(&grid, Vec3::new(20.0, 1.0, 0.0), &BODY);
    walk(&mut walker, &grid, Vec3::ZERO, 1.0);
    assert!(walker.no_ground);
    assert_eq!(walker.feet.y, 1.0);
}

#[test]
fn up_axis_frame_is_applied() {
    // −Y up, as in COLMAP scenes: the walker starts at world y = −3, above
    // the floor, and falls towards +Y.
    let doc = document(&[floor()]);
    let frame = Quat::from_rotation_x(PI);
    let grid = CollisionGrid::build(&doc, frame, &CollisionParams::with_cell(CELL));
    let start = grid.to_grid(Vec3::new(0.5, -3.0, 0.5));
    let mut walker = Walker::new(&grid, start, &BODY);
    walk(&mut walker, &grid, Vec3::ZERO, 2.0);
    assert!(walker.on_ground);
    let feet = grid.to_world(walker.feet);
    assert!(feet.y.abs() <= TOLERANCE, "feet at {feet}");
}

#[test]
fn meshes_are_solid() {
    let positions = vec![
        [-5.0, 0.0, -5.0],
        [5.0, 0.0, -5.0],
        [5.0, 0.0, 5.0],
        [-5.0, 0.0, 5.0],
    ];
    let prim = Primitive::new(
        positions,
        None,
        vec![0, 2, 1, 0, 3, 2],
        Arc::new(Material::default()),
    );
    let scene = MeshScene::single(Mesh::new("floor", vec![prim]));
    let mut doc = Document::with_layer(Layer::mesh("floor", scene));
    doc.layer_mut(0).transform.translation = Vec3::Y * 1.0;
    let grid = grid(&doc);
    let g = grid.ground(Vec3::ZERO, 0.1, 3.0, -1.0).expect("mesh floor");
    assert!((g - 1.0).abs() <= TOLERANCE, "floor at {g}");

    // Cropped, it's solid only as far as it shows.
    doc.layer_mut(0).crop = Some(Crop::around(CropShape::Box, Vec3::splat(-2.0), Vec3::ONE));
    let grid = self::grid(&doc);
    assert!(grid.ground(Vec3::ZERO, 0.1, 3.0, -1.0).is_some());
    assert!(grid.ground(Vec3::X * 3.0, 0.1, 3.0, -1.0).is_none());
}

#[test]
fn a_mesh_in_a_cell_with_splats_sets_its_height() {
    // A splat floor and a mesh floor a little above it, in the same cells.
    let positions = vec![
        [-5.0, 0.07, -5.0],
        [5.0, 0.07, -5.0],
        [5.0, 0.07, 5.0],
        [-5.0, 0.07, 5.0],
    ];
    let prim = Primitive::new(
        positions,
        None,
        vec![0, 2, 1, 0, 3, 2],
        Arc::new(Material::default()),
    );
    let mut doc = document(&[splats(
        Shape::Plane {
            width: 10.0,
            depth: 10.0,
        },
        Quat::IDENTITY,
        Vec3::Y * 0.02,
    )]);
    let ground = |doc: &Document| grid(doc).ground(Vec3::ZERO, 0.1, 1.0, -1.0).unwrap();
    let splats_only = ground(&doc);
    assert!((splats_only - 0.07).abs() > 0.02, "splats at {splats_only}");
    let scene = MeshScene::single(Mesh::new("floor", vec![prim]));
    let empty = SplatCloud::with_capacity(0, 0);
    doc.add_layer(Layer::mesh("floor", scene), empty, SplatState::default(), 1);
    let g = ground(&doc);
    assert!((g - 0.07).abs() < 0.005, "floor at {g}");
}

#[test]
fn crouching_fits_under_low_overhangs() {
    // A 1.4 m high slab over x in [1, 3]: too low to stand under.
    let slab = Shape::Plane {
        width: 2.0,
        depth: 10.0,
    };
    let slab = splats(slab, Quat::from_rotation_x(PI), Vec3::new(2.0, 1.4, 0.0));
    let doc = document(&[floor(), slab]);
    let grid = grid(&doc);
    let crouched = Body {
        height: 1.1,
        ..BODY
    };
    let mut walker = Walker::new(&grid, Vec3::ZERO, &crouched);
    assert!(walker.fits(&grid, &BODY));
    // Crouched, the walker gets under the slab, where it can't stand up.
    for _ in 0..(1.5 / DT) as usize {
        walker.step(&grid, &crouched, Vec3::X * 1.5, None, GRAVITY, DT);
    }
    assert!(walker.feet.x > 2.0, "feet at {}", walker.feet);
    assert!(walker.feet.y.abs() <= TOLERANCE, "feet at {}", walker.feet);
    assert!(!walker.fits(&grid, &BODY));
    assert!(walker.fits(&grid, &crouched));
}

#[test]
fn tiles_built_one_by_one_match_the_whole_grid() {
    // A floor across the four tiles around the origin, a wall along a tile
    // edge, and a floater straddling one (dropped in both tiles).
    let wall = Shape::Plane {
        width: 3.0,
        depth: 10.0,
    };
    let wall = splats(
        wall,
        Quat::from_rotation_z(FRAC_PI_2),
        Vec3::new(0.0, 1.5, 0.0),
    );
    let floater = splats(
        Shape::Disc { radius: 0.06 },
        Quat::IDENTITY,
        Vec3::new(TILE as f32 * CELL, 2.5, 1.0),
    );
    let doc = document(&[floor(), wall, floater]);
    let whole = grid(&doc);
    let source = CollisionSource::new(&doc, Quat::IDENTITY, &CollisionParams::with_cell(CELL));
    let mut tiled = CollisionGrid::new(&source);
    for key in source.tiles() {
        tiled.insert(source.build_tile(key));
    }
    assert!(whole.solid_cells() > 0);
    assert_eq!(tiled.solid_cells(), whole.solid_cells());
    for x in -60..60 {
        for z in -60..60 {
            for y in -2..32 {
                let c = IVec3::new(x, y, z);
                assert_eq!(tiled.is_solid(c), whole.is_solid(c), "cell {c}");
            }
        }
    }
    assert!(!whole.is_solid(whole.cell_of(Vec3::new(TILE as f32 * CELL, 2.5, 1.0))));
}

#[test]
fn grid_holds_only_the_tiles_it_was_given() {
    let doc = document(&[floor()]);
    let source = CollisionSource::new(&doc, Quat::IDENTITY, &CollisionParams::with_cell(CELL));
    let mut grid = CollisionGrid::new(&source);
    grid.insert(source.build_tile(IVec2::ZERO));
    let inside = Vec3::new(1.0, 0.0, 1.0);
    let outside = Vec3::new(-1.0, 0.0, 1.0);
    assert!(grid.ground(inside, 0.1, 1.0, -1.0).is_some());
    assert_eq!(grid.ground(outside, 0.1, 1.0, -1.0), None);
    let one_tile = grid.solid_cells();
    // Building a tile again replaces it.
    grid.insert(source.build_tile(IVec2::ZERO));
    assert_eq!(grid.solid_cells(), one_tile);
    grid.insert(source.build_tile(IVec2::new(-1, 0)));
    assert!(grid.ground(outside, 0.1, 1.0, -1.0).is_some());
    grid.retain_tiles(|key| key != IVec2::ZERO);
    assert_eq!(grid.ground(inside, 0.1, 1.0, -1.0), None);
    assert!(grid.ground(outside, 0.1, 1.0, -1.0).is_some());
    assert_eq!(grid.solid_cells(), one_tile);
    assert_eq!(grid.tile_count(), 1);
    // The tiles around a point.
    let keys: Vec<_> = tiles_around(Vec3::new(0.5, 7.0, -0.5), 1.0, CELL).collect();
    assert_eq!(keys.len(), 4);
    assert!(keys.contains(&IVec2::new(-1, -1)) && keys.contains(&IVec2::new(0, 0)));
}
