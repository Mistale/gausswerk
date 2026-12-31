//! Walk mode: right-drag navigation with gravity and collisions (Tab toggles
//! it with flying). The collision math lives in `gw_op_collision`; this
//! module keeps the grid up to date and moves the camera with the walker.

use std::collections::HashSet;
use std::sync::{Arc, mpsc};

use eframe::egui;
use glam::Vec3;
use gw_core::Document;
use gw_core::mesh::Id;
use gw_op_collision::{
    Body, CollisionGrid, CollisionParams, CollisionSource, TILE, Tile, TileKey, Walker,
    tiles_around,
};
use gw_render::{OrbitCamera, UpAxis};
use rayon::prelude::*;

/// Walking options, saved between sessions (except the scene's scale).
#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub(crate) struct WalkSettings {
    /// Scene units per meter. Scans have arbitrary units, so this scales the
    /// body, speeds and gravity to the scene. It belongs to the scene: the
    /// document's own (`Document::units_per_meter`, set by measuring, the
    /// slider or the wheel while walking) or else guessed when walking starts
    /// in a newly opened one (see [`guess_units_per_meter`]).
    #[serde(skip)]
    pub units_per_meter: f32,
    /// Eye height above the feet, in meters.
    pub eye_height: f32,
}

impl Default for WalkSettings {
    fn default() -> Self {
        Self {
            units_per_meter: 1.0,
            eye_height: 1.65,
        }
    }
}

impl WalkSettings {
    pub(crate) const MIN_UNITS_PER_METER: f32 = 1e-3;
    pub(crate) const MAX_UNITS_PER_METER: f32 = 1e3;

    /// Eye height above the feet in scene units, standing or crouching.
    fn eye(&self, crouching: bool) -> f32 {
        let crouch = if crouching { CROUCH_HEIGHT } else { 1.0 };
        self.eye_height * crouch * self.units_per_meter
    }

    fn body(&self, crouching: bool) -> Body {
        let u = self.units_per_meter;
        Body {
            radius: 0.25 * u,
            // The top of the head, a little above the eyes.
            height: self.eye(crouching) + 0.12 * u,
            step: 0.35 * u,
        }
    }

    /// Collision cell size in scene units.
    fn cell(&self) -> f32 {
        0.1 * self.units_per_meter
    }

    /// Scales the player by `factor` (the wheel while walking).
    pub(crate) fn scale(&mut self, factor: f32) {
        self.units_per_meter = (self.units_per_meter * factor)
            .clamp(Self::MIN_UNITS_PER_METER, Self::MAX_UNITS_PER_METER);
    }
}

/// Walking speed in m/s; Shift runs, crouching (Ctrl) is slower.
const WALK_SPEED: f32 = 1.4;
const RUN_FACTOR: f32 = 2.5;
const CROUCH_FACTOR: f32 = 0.5;
/// Eye height while crouching, as a fraction of the standing one.
const CROUCH_HEIGHT: f32 = 0.6;
/// How quickly the eye follows crouching and standing up, per second.
const CROUCH_SMOOTHING: f32 = 12.0;
const JUMP_SPEED: f32 = 3.0;
const GRAVITY: f32 = 9.81;
/// The grid is rebuilt when the player is scaled by more than this.
const CELL_TOLERANCE: f32 = 1.3;
/// How quickly the eye catches up with a step up or down, per second.
const STEP_SMOOTHING: f32 = 15.0;

/// Tiles within this many cells of the walker (along the ground) must be
/// built before it moves: more than its radius plus a frame's movement.
const NEEDED_CELLS: f32 = 16.0;
/// Tiles within this many cells are built ahead in the background.
const AHEAD_CELLS: f32 = TILE as f32;
/// Tiles farther away than this are dropped.
const KEEP_CELLS: f32 = 2.0 * TILE as f32;
/// Most tiles built in the background at once.
const MAX_BUILDS: usize = 4;

/// What a grid was built from, to tell when it's out of date.
#[derive(Clone, Copy, PartialEq)]
struct GridKey {
    document: Id,
    revision: u64,
    up: UpAxis,
}

/// A collision grid and what it's built from. Only the tiles around the
/// walker are built (see `gw_op_collision`), so memory and build time
/// don't grow with the scene.
struct Collision {
    key: GridKey,
    /// Shared with the threads building tiles.
    source: Arc<CollisionSource>,
    grid: CollisionGrid,
    /// Tiles being built in the background.
    building: HashSet<TileKey>,
    generation: u64,
}

/// The channel background tile builds send their tiles back on.
struct Built {
    sender: mpsc::Sender<(u64, Tile)>,
    receiver: mpsc::Receiver<(u64, Tile)>,
}

impl Default for Built {
    fn default() -> Self {
        let (sender, receiver) = mpsc::channel();
        Self { sender, receiver }
    }
}

impl Collision {
    fn new(key: GridKey, source: Arc<CollisionSource>, generation: u64) -> Self {
        Self {
            key,
            grid: CollisionGrid::new(&source),
            source,
            building: HashSet::new(),
            generation,
        }
    }

    /// Tiles within `cells` of `at` (in the grid frame), nearest first.
    fn tiles_near(&self, at: Vec3, cells: f32) -> Vec<TileKey> {
        let cell = self.grid.cell();
        let mut keys: Vec<TileKey> = tiles_around(at, cells * cell, cell).collect();
        keys.sort_by(|a, b| tile_gap(*a, at, cell).total_cmp(&tile_gap(*b, at, cell)));
        keys
    }

    /// Whether the tiles a walker at `at` could touch are built.
    fn ready(&self, at: Vec3) -> bool {
        self.tiles_near(at, NEEDED_CELLS)
            .into_iter()
            .all(|key| self.grid.has_tile(key))
    }

    /// Builds the tiles needed at `at` right away, side by side.
    fn build_now(&mut self, at: Vec3) {
        let missing: Vec<TileKey> = self
            .tiles_near(at, NEEDED_CELLS)
            .into_iter()
            .filter(|&key| !self.grid.has_tile(key))
            .collect();
        let source = &*self.source;
        let tiles: Vec<Tile> = missing
            .par_iter()
            .map(|&key| source.build_tile(key))
            .collect();
        for tile in tiles {
            self.grid.insert(tile);
        }
    }

    /// Starts building the missing tiles near `at`, nearest first, in the
    /// background.
    fn request(&mut self, ctx: &egui::Context, built: &Built, at: Vec3) {
        for key in self.tiles_near(at, AHEAD_CELLS) {
            if self.building.len() >= MAX_BUILDS {
                return;
            }
            if self.grid.has_tile(key) || self.building.contains(&key) {
                continue;
            }
            self.building.insert(key);
            let source = Arc::clone(&self.source);
            let sender = built.sender.clone();
            let generation = self.generation;
            // A tile whose build crashed stays "building": it isn't tried
            // again during this walk.
            crate::threads::spawn(
                ctx,
                move || {
                    let tile = source.build_tile(key);
                    // The walk may have ended (and the receiver with it).
                    let _ = sender.send((generation, tile));
                },
                || {},
            );
        }
    }

    /// Drops tiles far from `at`.
    fn drop_far(&mut self, at: Vec3) {
        let cell = self.grid.cell();
        self.grid
            .retain_tiles(|key| tile_gap(key, at, cell) <= KEEP_CELLS * cell);
    }
}

/// How far `p` is from tile `key` along X or Z (0 inside it).
fn tile_gap(key: TileKey, p: Vec3, cell: f32) -> f32 {
    let size = TILE as f32 * cell;
    let lo = key.as_vec2() * size;
    let hi = lo + size;
    let p = glam::Vec2::new(p.x, p.z);
    (lo - p).max(p - hi).max(glam::Vec2::ZERO).max_element()
}

/// Walk-mode state: its options, whether right-drag walks or flies, and the
/// walker.
#[derive(Default)]
pub(crate) struct Walk {
    pub settings: WalkSettings,
    /// Right-drag walks (instead of flying). Sticks across drags.
    pub enabled: bool,
    /// Right-dragging in the viewport (last frame): Tab then toggles walking
    /// instead of moving keyboard focus.
    pub navigating: bool,
    /// Tab was pressed while navigating (taken out of egui's input first).
    pub tab_pressed: bool,
    /// Tab went down while navigating and wasn't let go since.
    tab_held: bool,
    /// The collision grid walked on.
    collision: Option<Collision>,
    /// A newer one (after an edit or rescaling), used once it has the tiles
    /// around the walker.
    next: Option<Collision>,
    /// Numbers [`Collision`]s, so tiles built for an old one are dropped.
    generation: u64,
    /// Tiles built in the background arrive here.
    built: Built,
    /// Walking waits for collision tiles: "Building collision…".
    waiting: bool,
    walker: Option<Walker>,
    /// Horizontal velocity in the grid frame, eased toward what the keys ask
    /// for so steps start and stop smoothly.
    velocity: Vec3,
    /// The eye position the walker last put the camera at: if the camera is
    /// elsewhere, something else moved it and the walker starts afresh.
    eye: Option<Vec3>,
    /// The feet's height in the grid frame as shown: eased over steps.
    feet_y: f32,
    /// The eye's height above the feet as shown: eased into crouches.
    eye_lift: f32,
    pub crouching: bool,
    /// Ctrl was let go, but there's no room to stand up.
    no_headroom: bool,
    /// The document `WalkSettings::units_per_meter` belongs to, and its
    /// own scale then (see `Document::units_per_meter`): when either changes,
    /// the player is sized afresh.
    scaled: Option<(Id, Option<f32>)>,
    /// The wheel changed the scale: the app records it in the document once
    /// the right-drag ends (one undo step for the whole walk).
    pub rescaled: bool,
}

/// Movement keys while walking, read by `viewport::navigate`.
pub(crate) struct WalkInput {
    /// x = right, z = forward (y unused).
    pub direction: Vec3,
    pub run: bool,
    pub crouch: bool,
    pub jump: bool,
    pub dt: f32,
}

impl Walk {
    /// Switches between walking and flying.
    pub(crate) fn toggle(&mut self) {
        self.enabled = !self.enabled;
        self.walker = None;
    }

    /// Stops walking (E takes off into flight).
    pub(crate) fn take_off(&mut self) {
        self.enabled = false;
        self.walker = None;
    }

    /// A note for the viewport: what walking is waiting for, if anything.
    pub(crate) fn note(&self) -> Option<&'static str> {
        if self.waiting {
            Some("Building collision…")
        } else if self.walker.is_some_and(|w| w.no_ground) {
            Some("No ground below")
        } else if self.no_headroom {
            Some("No room to stand up")
        } else {
            None
        }
    }

    /// Puts the tiles built in the background into the grid they're for.
    fn receive_tiles(&mut self) {
        while let Ok((generation, tile)) = self.built.receiver.try_recv() {
            let target = [&mut self.collision, &mut self.next]
                .into_iter()
                .flatten()
                .find(|c| c.generation == generation);
            if let Some(c) = target {
                c.building.remove(&tile.key());
                c.grid.insert(tile);
            }
        }
    }

    /// One frame of walking: moves `camera`'s eye with the walker.
    pub(crate) fn update(
        &mut self,
        ctx: &egui::Context,
        camera: &mut OrbitCamera,
        doc: Option<&Document>,
        input: &WalkInput,
    ) {
        let Some(doc) = doc else {
            return;
        };
        let scale = (doc.id(), doc.units_per_meter());
        if self.scaled != Some(scale) {
            self.settings.units_per_meter = doc
                .units_per_meter()
                .unwrap_or_else(|| guess_units_per_meter(doc))
                .clamp(
                    WalkSettings::MIN_UNITS_PER_METER,
                    WalkSettings::MAX_UNITS_PER_METER,
                );
            self.scaled = Some(scale);
        }
        let key = GridKey {
            document: doc.id(),
            revision: doc.revision(),
            up: camera.up,
        };
        let cell = self.settings.cell();
        let fresh = |c: &Collision| {
            let ratio = cell / c.grid.cell();
            c.key == key && ratio < CELL_TOLERANCE && ratio > 1.0 / CELL_TOLERANCE
        };
        let frame = camera.up.to_y_up();
        let at = frame * camera.eye();
        if !self.collision.as_ref().is_some_and(fresh) && !self.next.as_ref().is_some_and(fresh) {
            if self.collision.is_none() && !self.waiting {
                // Show the note first: gathering the splats can take a moment.
                self.waiting = true;
                ctx.request_repaint();
                return;
            }
            let params = CollisionParams::with_cell(cell);
            let source = Arc::new(CollisionSource::new(doc, frame, &params));
            self.generation += 1;
            let mut next = Collision::new(key, source, self.generation);
            // Nothing to walk on meanwhile: build what's needed now. On the
            // web `request` below builds those tiles on job workers instead,
            // so the page keeps drawing (the note shows) while walking waits
            // for them.
            if self.collision.is_none() && !cfg!(target_arch = "wasm32") {
                next.build_now(at);
            }
            self.next = Some(next);
        }
        self.receive_tiles();
        // A newer grid replaces the one walked on once it has the tiles
        // around the walker.
        if let Some(next) = &mut self.next {
            next.request(ctx, &self.built, at);
            if next.ready(at) {
                if self
                    .collision
                    .as_ref()
                    .is_none_or(|c| c.grid.frame() != next.grid.frame())
                {
                    self.walker = None;
                }
                self.collision = self.next.take();
            }
        }
        let Some(collision) = &mut self.collision else {
            self.waiting = true;
            ctx.request_repaint();
            return;
        };
        collision.request(ctx, &self.built, at);
        collision.drop_far(at);
        // Wait for the tiles the walker could touch this frame.
        self.waiting = !collision.ready(at);
        if self.waiting {
            ctx.request_repaint();
            return;
        }
        let grid = &collision.grid;

        let u = self.settings.units_per_meter;
        let eye = camera.eye();
        // Mouse look keeps the eye in place, up to rounding (relative to
        // the orbit distance, as the eye is computed from the target).
        let tolerance = 1e-3 * self.settings.eye(false).max(camera.distance);
        let moved = self.eye.is_none_or(|e| e.distance(eye) > tolerance);
        if moved || self.walker.is_none() {
            let eye = grid.to_grid(eye);
            let eye_height = self.settings.eye(self.crouching);
            let body = self.settings.body(self.crouching);
            self.feet_y = eye.y - eye_height;
            self.eye_lift = eye_height;
            self.walker = Some(Walker::new(grid, eye - Vec3::Y * eye_height, &body));
            self.velocity = Vec3::ZERO;
        }
        // `grid` borrows from `self.collision` and `walker` borrows
        // `self.walker`: the borrow checker allows both because they are
        // different fields.
        let Some(walker) = &mut self.walker else {
            return;
        };

        // Forward and right along the ground, from the camera's yaw (see
        // `OrbitCamera::eye`: the eye sits at +(sin, cos) from the target).
        let (sin, cos) = camera.yaw.sin_cos();
        let forward = Vec3::new(-sin, 0.0, -cos);
        let right = Vec3::new(cos, 0.0, -sin);
        // Crouch while Ctrl is held, and stand up once there's room.
        if input.crouch {
            self.crouching = true;
        } else if self.crouching && walker.fits(grid, &self.settings.body(false)) {
            self.crouching = false;
        }
        self.no_headroom = self.crouching && !input.crouch;
        let body = self.settings.body(self.crouching);
        let mut speed = WALK_SPEED * u;
        if self.crouching {
            speed *= CROUCH_FACTOR;
        } else if input.run {
            speed *= RUN_FACTOR;
        }
        let direction =
            (right * input.direction.x + forward * input.direction.z).normalize_or_zero();
        self.velocity = crate::viewport::approach(self.velocity, direction * speed, input.dt);
        let jump = input.jump.then_some(JUMP_SPEED * u);
        walker.step(grid, &body, self.velocity, jump, GRAVITY * u, input.dt);
        if self.velocity != Vec3::ZERO {
            ctx.request_repaint();
        }

        // Ease the feet over steps (but follow falls and jumps exactly) and
        // the eye into crouches.
        let ease = |shown: &mut f32, target: f32, rate: f32| {
            *shown += (target - *shown) * (1.0 - (-rate * input.dt).exp());
            (target - *shown).abs() > 1e-3 * self.settings.eye(false)
        };
        let mut easing = ease(
            &mut self.eye_lift,
            self.settings.eye(self.crouching),
            CROUCH_SMOOTHING,
        );
        if walker.on_ground {
            easing |= ease(&mut self.feet_y, walker.feet.y, STEP_SMOOTHING);
        } else {
            self.feet_y = walker.feet.y;
        }
        if easing {
            ctx.request_repaint();
        }
        let eye_y = self.feet_y + self.eye_lift;
        let new_eye = grid.to_world(Vec3::new(walker.feet.x, eye_y, walker.feet.z));
        camera.target += new_eye - eye;
        self.eye = Some(camera.eye());
    }
}

/// Most scans are of a room, a house or a street: assume the bulk of a scene
/// reaches this many meters from its center.
const ASSUMED_SCENE_RADIUS: f32 = 8.0;

/// A first guess at a scene's units per meter, from its size (see
/// [`ASSUMED_SCENE_RADIUS`]). Mesh-only scenes are in meters (glTF's unit).
pub(crate) fn guess_units_per_meter(doc: &Document) -> f32 {
    // A sample of the visible splats is plenty for the scene's extent.
    let stride = (doc.splats().len() / 100_000).max(1);
    let points: Vec<[f32; 3]> = (0..doc.splats().len())
        .step_by(stride)
        .filter(|&i| !doc.states()[i].is_deleted() && doc.layer(i).is_shown() && doc.is_kept(i))
        .map(|i| {
            let model = doc.layer_matrix(doc.layer_of()[i] as usize);
            model
                .transform_point3(doc.splats().positions[i].into())
                .into()
        })
        .collect();
    match gw_core::bounds::robust_bounds(&points) {
        Some((_, radius)) if radius > 0.0 => (radius / ASSUMED_SCENE_RADIUS).clamp(
            WalkSettings::MIN_UNITS_PER_METER,
            WalkSettings::MAX_UNITS_PER_METER,
        ),
        _ => 1.0,
    }
}

/// Takes Tab presses out of egui's input while right-dragging in the
/// viewport, so they toggle walking instead of moving keyboard focus (egui
/// handles focus before the app sees the input). Until it's let go, that is,
/// also past the drag's end.
pub(crate) fn intercept_tab(walk: &mut Walk, raw: &mut egui::RawInput) {
    raw.events.retain(|event| match *event {
        egui::Event::Key {
            key: egui::Key::Tab,
            pressed,
            ..
        } if walk.navigating || walk.tab_held => {
            // The event's `repeat` is false for repeats too: egui sets it later.
            walk.tab_pressed |= pressed && !walk.tab_held;
            walk.tab_held = pressed;
            false
        }
        // Its release won't come.
        egui::Event::WindowFocused(false) => {
            walk.tab_held = false;
            true
        }
        _ => true,
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whether a Tab event toggles walking, and whether egui still gets it.
    fn tab(walk: &mut Walk, pressed: bool) -> (bool, bool) {
        let mut raw = egui::RawInput::default();
        raw.events.push(egui::Event::Key {
            key: egui::Key::Tab,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });
        intercept_tab(walk, &mut raw);
        (
            std::mem::take(&mut walk.tab_pressed),
            !raw.events.is_empty(),
        )
    }

    #[test]
    fn holding_tab_toggles_walking_once() {
        let mut walk = Walk {
            navigating: true,
            ..Walk::default()
        };
        assert_eq!(tab(&mut walk, true), (true, false));
        assert_eq!(tab(&mut walk, true), (false, false), "a repeat");
        // The right button is let go first: Tab doesn't move the focus.
        walk.navigating = false;
        assert_eq!(tab(&mut walk, true), (false, false));
        assert_eq!(tab(&mut walk, false), (false, false));
        assert_eq!(tab(&mut walk, true), (false, true), "pressed anew");
    }
}
