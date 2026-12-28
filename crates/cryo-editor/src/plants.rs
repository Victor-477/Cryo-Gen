//! What grows on a terrain: grass, bushes, trees, or any model, each where a picture says how much
//! of it there is (see `terrain.rs`).
//!
//! No file says where each plant is: the same terrain always gives the same places. They are kept
//! by squares of the ground, so that painting works out again only the squares under the brush.
//! Small things are drawn many at a time, all the ones of a square together, and only near the
//! camera; trees one by one.

use crate::assets::{model_of, Material, ModelData, SubMesh, TextureData};
use crate::decal::speck;
use crate::terrain::{Heightfield, Map, Patch, Plant};
use glam::{Mat4, Quat, Vec2, Vec3};
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

/// Plants that need no file.
pub const READY: &[&str] = &["grass", "bush", "pine", "tree"];
/// The most that there can be of a kind in a square metre.
pub const THICKEST: f32 = 16.0;
/// The side of the squares, in metres.
const SQUARE: f32 = 16.0;
/// Models with more corners than this are drawn one by one.
const SMALL: usize = 200;

/// The name of a ready plant for people.
pub fn ready_name(plant: &str) -> String {
    match plant {
        "grass" => tr!("Grass", "Grama"),
        "bush" => tr!("Bush", "Arbusto"),
        "pine" => tr!("Pine", "Pinheiro"),
        "tree" => tr!("Tree", "Árvore"),
        other => other.to_string(),
    }
}

/// How something is planted unless someone says otherwise.
pub fn usual(model: &str) -> Plant {
    let tree = Plant { model: model.to_string(), density: 0.02, size: [0.8, 1.25], color: [1.0; 3], distance: 250.0, shadow: true, trunk: [0.25, 4.0] };
    match model {
        "grass" => Plant { density: 5.0, size: [0.7, 1.3], distance: 45.0, shadow: false, trunk: [0.0; 2], ..tree },
        "bush" => Plant { density: 0.08, distance: 120.0, trunk: [0.0; 2], ..tree },
        _ => tree,
    }
}

/// Where a plant is, in the space of the terrain.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    pub at: Vec3,
    /// Where the ground under it looks.
    pub up: Vec3,
    pub turn: f32,
    pub size: f32,
}

/// The plants of a kind in a square of the ground.
#[derive(Debug, PartialEq)]
pub struct Square {
    pub id: u64,
    pub version: u64,
    pub kind: usize,
    /// Which square, from the corner of the terrain.
    at: [usize; 2],
    pub places: Vec<Place>,
}

/// All that is planted on a terrain.
#[derive(Clone, Debug, PartialEq)]
pub struct Sowing {
    pub kinds: Vec<Plant>,
    /// (none without a plant)
    pub cells: Vec<Arc<Square>>,
}

impl Sowing {
    pub fn new(kinds: &[Plant], field: &Heightfield, map: &Map) -> Sowing {
        let mut sowing = Sowing { kinds: kinds.to_vec(), cells: vec![] };
        for kind in 0..kinds.len() {
            for [x, z] in squares(field.size) {
                let places = sowing.places(kind, [x, z], field, map);
                if !places.is_empty() {
                    sowing.cells.push(Arc::new(Square { id: crate::assets::next_id(), version: 0, kind, at: [x, z], places }));
                }
            }
        }
        sowing
    }

    /// Works out again what grows in part of the ground, after the picture or the heights changed
    /// there. `from`, `to`: its corners.
    pub fn redo(&mut self, field: &Heightfield, map: &Map, from: Vec2, to: Vec2) {
        let mut known: HashMap<(usize, [usize; 2]), usize> = self.cells.iter().enumerate().map(|(i, s)| ((s.kind, s.at), i)).collect();
        for kind in 0..self.kinds.len() {
            for at in squares(field.size) {
                let (lo, hi) = corners(field.size, at);
                if lo.cmpgt(to).any() || hi.cmplt(from).any() {
                    continue;
                }
                let places = self.places(kind, at, field, map);
                match known.remove(&(kind, at)) {
                    Some(i) if self.cells[i].places != places => {
                        let was = &self.cells[i];
                        self.cells[i] = Arc::new(Square { id: was.id, version: was.version + 1, kind, at, places });
                    }
                    None if !places.is_empty() => self.cells.push(Arc::new(Square { id: crate::assets::next_id(), version: 0, kind, at, places })),
                    _ => {}
                }
            }
        }
    }

    /// The plants of a kind in a square. Each has a place of its own in a grid as fine as they are
    /// dense, a little aside, and is there or not according to how much was painted.
    fn places(&self, kind: usize, at: [usize; 2], field: &Heightfield, map: &Map) -> Vec<Place> {
        let plant = &self.kinds[kind];
        if plant.density <= 0.0 {
            return vec![];
        }
        let same = self.kinds[..kind].iter().filter(|p| p.model == plant.model).count();
        let seed = plant.model.bytes().fold(same as u32 * 977, |h, b| h.wrapping_mul(31).wrapping_add(b as u32));
        let (lo, hi) = corners(field.size, at);
        let (corner, step) = (field.size * -0.5, plant.density.sqrt().recip());
        let first = ((lo - corner) / step).floor().as_ivec2() - 1;
        let last = ((hi - corner) / step).ceil().as_ivec2() + 1;
        let mut out = vec![];
        for j in first.y..=last.y {
            for i in first.x..=last.x {
                let r = |k: u32| speck(i, j, seed.wrapping_add(k * 7919));
                let p = corner + (Vec2::new(i as f32, j as f32) + Vec2::new(r(0), r(1))) * step;
                if p.cmplt(lo).any() || p.cmpge(hi).any() {
                    continue;
                }
                let across = p / field.size + 0.5;
                if r(2) * 0.998 + 0.001 > map.at(kind, across.x, across.y) {
                    continue;
                }
                let size = plant.size[0] + (plant.size[1] - plant.size[0]) * r(4);
                out.push(Place { at: Vec3::new(p.x, field.height(p.x, p.y), p.y), up: field.normal(p.x, p.y), turn: r(3) * std::f32::consts::TAU, size });
            }
        }
        out
    }
}

/// The squares of a terrain of this size.
fn squares(size: Vec2) -> impl Iterator<Item = [usize; 2]> {
    let count = |metres: f32| (metres / SQUARE).ceil().max(1.0) as usize;
    let (cols, rows) = (count(size.x), count(size.y));
    (0..rows).flat_map(move |z| (0..cols).map(move |x| [x, z]))
}

fn corners(size: Vec2, at: [usize; 2]) -> (Vec2, Vec2) {
    let lo = size * -0.5 + Vec2::new(at[0] as f32, at[1] as f32) * SQUARE;
    (lo, (lo + SQUARE).min(size * 0.5))
}

/// Which part of the ground a patch of a grid is.
pub fn ground_of(patch: Patch, [cols, rows]: [usize; 2], size: Vec2) -> (Vec2, Vec2) {
    let step = size / Vec2::new((cols - 1) as f32, (rows - 1) as f32);
    let at = |c: usize, r: usize| Vec2::new(c as f32, r as f32) * step - size * 0.5;
    (at(patch.cols[0], patch.rows[0]) - step, at(patch.cols[1], patch.rows[1]) + step)
}

/// Something of a sowing to draw: a model, where it goes (in the space of the terrain), its kind
/// and a number of its own.
pub struct Sown {
    pub mesh: Arc<ModelData>,
    pub place: Mat4,
    pub kind: usize,
    pub id: u64,
}

/// The meshes with all the plants of a square, for the ones that were seen lately.
#[derive(Default)]
pub struct Bunches {
    made: HashMap<u64, (Arc<ModelData>, u64)>,
    clock: u64,
}

impl Bunches {
    /// What there is to draw around a place. `models`: the model of each kind, if it could be read.
    pub fn around(&mut self, sowing: &Sowing, models: &[Option<Arc<ModelData>>], eye: Vec3) -> Vec<Sown> {
        self.clock += 1;
        let mut out = vec![];
        for square in sowing.cells.iter().filter(|s| !s.places.is_empty()) {
            let (Some(model), plant) = (&models[square.kind], &sowing.kinds[square.kind]) else { continue };
            let near = |at: Vec3, room: f32| at.distance_squared(eye) < (plant.distance + room).powi(2);
            if !near(square.places[0].at, SQUARE * 1.6) {
                continue;
            }
            if model.subs.iter().map(|s| s.vertices.len() / 8).sum::<usize>() > SMALL {
                let one = |(i, p): (usize, &Place)| Sown { mesh: model.clone(), place: p.matrix(false), kind: square.kind, id: square.id << 20 | i as u64 };
                out.extend(square.places.iter().enumerate().filter(|(_, p)| near(p.at, 0.0)).map(one));
                continue;
            }
            let known = self.made.get(&square.id).filter(|(m, _)| m.version == square.version).map(|(m, _)| m.clone());
            let Some(mesh) = known.or_else(|| bunch(square, model, plant.model == "grass")) else { continue };
            self.made.insert(square.id, (mesh.clone(), self.clock));
            out.push(Sown { mesh, place: Mat4::IDENTITY, kind: square.kind, id: square.id << 20 });
        }
        if self.made.len() > 128 {
            let now = self.clock;
            self.made.retain(|_, (_, used)| now - *used < 240);
        }
        out
    }
}

impl Place {
    /// `leans`: it stands on the ground as the ground is, and not upright.
    fn matrix(&self, leans: bool) -> Mat4 {
        let turn = Quat::from_rotation_y(self.turn);
        let turn = if leans { Quat::from_rotation_arc(Vec3::Y, self.up) * turn } else { turn };
        Mat4::from_scale_rotation_translation(Vec3::splat(self.size), turn, self.at)
    }
}

/// All the plants of a square in one mesh.
fn bunch(square: &Square, model: &ModelData, leans: bool) -> Option<Arc<ModelData>> {
    let subs = model.subs.iter().map(|s| {
        let mut vertices = Vec::with_capacity(s.vertices.len() * square.places.len());
        let mut indices = Vec::with_capacity(s.indices.len() * square.places.len());
        for p in &square.places {
            let first = (vertices.len() / 8) as u32;
            let place = p.matrix(leans);
            for v in s.vertices.chunks_exact(8) {
                let at = place.transform_point3(Vec3::new(v[0], v[1], v[2]));
                // (the ones of grass look up: it takes the light as the ground does)
                let n = if leans { p.up } else { place.transform_vector3(Vec3::new(v[3], v[4], v[5])).normalize_or_zero() };
                vertices.extend_from_slice(&[at.x, at.y, at.z, n.x, n.y, n.z, v[6], v[7]]);
            }
            indices.extend(s.indices.iter().map(|i| i + first));
        }
        SubMesh { vertices, indices, skin: None, bends: vec![], material: s.material.clone() }
    });
    let made = model_of(subs.collect()).ok()?;
    Some(Arc::new(ModelData { id: square.id, version: square.version, ..made }))
}

/// A ready plant.
pub fn ready(name: &str) -> Option<Arc<ModelData>> {
    static MADE: OnceLock<HashMap<&str, Arc<ModelData>>> = OnceLock::new();
    let all = MADE.get_or_init(|| {
        let made = [("grass", vec![tuft()]), ("bush", bush()), ("pine", pine()), ("tree", tree())];
        made.into_iter().filter_map(|(name, subs)| Some((name, Arc::new(model_of(subs).ok()?)))).collect()
    });
    all.get(name).cloned()
}

/// Three pictures of the same blades that cross each other.
fn tuft() -> SubMesh {
    let (mut vertices, mut indices) = (vec![], vec![]);
    for k in 0..3 {
        let side = Quat::from_rotation_y(k as f32 * std::f32::consts::FRAC_PI_3 + 0.2) * Vec3::X;
        let aside = side.cross(Vec3::Y) * 0.06;
        for (x, y) in [(-1.0, 0.0), (1.0, 0.0), (1.0, 1.0), (-1.0, 1.0)] {
            let at = side * (x * 0.30) + aside + Vec3::Y * (y * 0.42 - 0.03);
            vertices.extend_from_slice(&[at.x, at.y, at.z, 0.0, 1.0, 0.0, x * 0.5 + 0.5, 1.0 - y]);
        }
        indices.extend([0, 1, 2, 0, 2, 3].map(|i| i + k * 4));
    }
    let material = Material { texture: Some(Arc::new(blades())), rough: 0.9, thin: true, ..Default::default() };
    SubMesh { vertices, indices, skin: None, bends: vec![], material }
}

/// The picture of a tuft of grass: clear, except where the blades are.
fn blades() -> TextureData {
    const SIDE: usize = 128;
    let mut rgba: Vec<u8> = [70, 96, 34, 0].repeat(SIDE * SIDE);
    for i in 0..26 {
        let r = |k: u32| speck(i, 3, 200 + k);
        let from = 0.5 + (r(0) - 0.5) * 0.72;
        let (tall, lean) = (0.55 + 0.42 * r(1), (from - 0.5) * 0.55 + (r(2) - 0.5) * 0.35);
        let wide = 0.016 + 0.012 * r(3);
        let green = Vec3::new(0.24, 0.35, 0.10).lerp(Vec3::new(0.46, 0.52, 0.20), r(4));
        for y in 0..SIDE {
            let up = (y as f32 + 0.5) / SIDE as f32 / tall;
            if up >= 1.0 {
                continue;
            }
            let middle = from + lean * up * up;
            let half = wide * (1.0 - up * up);
            for x in 0..SIDE {
                let away = ((x as f32 + 0.5) / SIDE as f32 - middle).abs();
                let cover = ((half - away) * SIDE as f32 + 0.5).clamp(0.0, 1.0);
                if cover > 0.0 {
                    // darker down where the others keep the light away
                    let color = green * (0.55 + 0.6 * up);
                    let p = &mut rgba[((SIDE - 1 - y) * SIDE + x) * 4..][..4];
                    for (p, c) in p.iter_mut().zip(color.to_array()) {
                        *p = (*p as f32 + (c.min(1.0) * 255.0 - *p as f32) * cover) as u8;
                    }
                    p[3] = p[3].max((cover * 255.0) as u8);
                }
            }
        }
    }
    let past_edge = [crate::assets::PastEdge::Stretch; 2];
    TextureData { past_edge, ..TextureData::new(SIDE as u32, SIDE as u32, rgba) }
}

/// Flat faces made one by one.
#[derive(Default)]
struct Faces {
    vertices: Vec<f32>,
    indices: Vec<u32>,
}

impl Faces {
    fn face(&mut self, [a, b, c]: [Vec3; 3]) {
        let n = (b - a).cross(c - a).normalize_or(Vec3::Y);
        for p in [a, b, c] {
            self.indices.push(self.indices.len() as u32);
            self.vertices.extend_from_slice(&[p.x, p.y, p.z, n.x, n.y, n.z, 0.0, 0.0]);
        }
    }

    /// A trunk or a cone that stands: how high and how thick it begins and ends.
    fn cone(&mut self, sides: usize, [y0, r0]: [f32; 2], [y1, r1]: [f32; 2], turn: f32) {
        let at = |i: usize, y: f32, r: f32| Quat::from_rotation_y(i as f32 / sides as f32 * std::f32::consts::TAU + turn) * Vec3::new(r, 0.0, 0.0) + Vec3::Y * y;
        for i in 0..sides {
            let (a, b, c, d) = (at(i, y0, r0), at(i + 1, y0, r0), at(i, y1, r1), at(i + 1, y1, r1));
            self.face([a, b, c]);
            if r1 > 0.0 {
                self.face([b, d, c]);
            }
            if r0 > r1 && r1 == 0.0 {
                // (it is seen from below)
                self.face([Vec3::Y * (y0 + (y1 - y0) * 0.12), b, a]);
            }
        }
    }

    /// A ball of leaves, a little out of shape.
    fn ball(&mut self, middle: Vec3, size: Vec3, seed: u32) {
        let (rings, sides) = (5, 8);
        let at = |ring: usize, side: usize| {
            let (down, round) = (ring as f32 / rings as f32 * std::f32::consts::PI, (side % sides) as f32 / sides as f32 * std::f32::consts::TAU + ring as f32 * 0.4);
            let bump = if ring == 0 || ring == rings { 1.0 } else { 0.84 + 0.32 * speck(ring as i32, (side % sides) as i32, seed) };
            middle + Vec3::new(down.sin() * round.cos(), down.cos(), down.sin() * round.sin()) * size * bump
        };
        for ring in 0..rings {
            for side in 0..sides {
                let (a, b, c, d) = (at(ring, side), at(ring, side + 1), at(ring + 1, side), at(ring + 1, side + 1));
                if ring > 0 {
                    self.face([a, b, c]);
                }
                if ring + 1 < rings {
                    self.face([b, d, c]);
                }
            }
        }
    }

    fn done(self, color: [f32; 3]) -> SubMesh {
        let material = Material { color, rough: 0.95, ..Default::default() };
        SubMesh { vertices: self.vertices, indices: self.indices, skin: None, bends: vec![], material }
    }
}

const BARK: [f32; 3] = [0.34, 0.25, 0.18];

fn pine() -> Vec<SubMesh> {
    let (mut trunk, mut leaves) = (Faces::default(), Faces::default());
    trunk.cone(7, [-0.4, 0.24], [2.4, 0.15], 0.0);
    for (i, (y, r, tall)) in [(1.1, 1.75, 2.4), (2.3, 1.4, 2.2), (3.4, 1.05, 2.0), (4.4, 0.7, 1.7)].into_iter().enumerate() {
        leaves.cone(9, [y, r], [y + tall, 0.0], i as f32 * 0.5);
    }
    vec![trunk.done(BARK), leaves.done([0.15, 0.30, 0.17])]
}

fn tree() -> Vec<SubMesh> {
    let (mut trunk, mut leaves) = (Faces::default(), Faces::default());
    trunk.cone(7, [-0.4, 0.27], [2.9, 0.16], 0.0);
    leaves.ball(Vec3::new(0.0, 4.0, 0.0), Vec3::new(1.65, 1.45, 1.65), 1);
    leaves.ball(Vec3::new(1.05, 3.4, 0.35), Vec3::new(1.05, 0.9, 1.05), 2);
    leaves.ball(Vec3::new(-0.8, 3.3, -0.75), Vec3::new(1.1, 0.95, 1.1), 3);
    vec![trunk.done(BARK), leaves.done([0.27, 0.42, 0.15])]
}

fn bush() -> Vec<SubMesh> {
    let mut leaves = Faces::default();
    leaves.ball(Vec3::new(0.0, 0.38, 0.0), Vec3::new(0.62, 0.5, 0.62), 5);
    leaves.ball(Vec3::new(0.45, 0.26, 0.2), Vec3::new(0.4, 0.34, 0.4), 6);
    vec![leaves.done([0.24, 0.37, 0.14])]
}

/// The trunks of what grows on a terrain, for what must not go through them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Trunks {
    pub all: Vec<Trunk>,
    /// Which ones touch each square of the ground, by the square (`ROOM` metres a side).
    near: HashMap<[i32; 2], Vec<u32>>,
}

/// One that stands: where its foot is, how thick (its radius) and how tall.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Trunk {
    pub foot: Vec3,
    pub radius: f32,
    pub tall: f32,
}

const ROOM: f32 = 8.0;

fn room_of(v: f32) -> i32 {
    (v / ROOM).floor() as i32
}

impl Trunks {
    pub fn new(kinds: &[Plant], sowing: &Sowing) -> Trunks {
        let mut trunks = Trunks::default();
        for square in &sowing.cells {
            let [radius, tall] = kinds[square.kind].trunk;
            if radius > 0.0 && tall > 0.0 {
                square.places.iter().for_each(|p| trunks.add(Trunk { foot: p.at, radius: radius * p.size, tall: tall * p.size }));
            }
        }
        trunks
    }

    pub fn add(&mut self, t: Trunk) {
        for z in room_of(t.foot.z - t.radius)..=room_of(t.foot.z + t.radius) {
            for x in room_of(t.foot.x - t.radius)..=room_of(t.foot.x + t.radius) {
                self.near.entry([x, z]).or_default().push(self.all.len() as u32);
            }
        }
        self.all.push(t);
    }

    /// The ones that something so wide around a place may touch.
    pub fn around(&self, x: f32, z: f32, reach: f32) -> impl Iterator<Item = &Trunk> {
        let rooms = (room_of(z - reach)..=room_of(z + reach)).flat_map(move |j| (room_of(x - reach)..=room_of(x + reach)).map(move |i| [i, j]));
        rooms.filter_map(|room| self.near.get(&room)).flatten().map(|i| &self.all[*i as usize])
    }

    /// The first one that a ray meets, and where its surface looks. `d` has length 1.
    pub fn raycast(&self, origin: Vec3, d: Vec3, max: f32) -> Option<(f32, Vec3)> {
        if self.all.is_empty() {
            return None;
        }
        let mut best: Option<(f32, Vec3)> = None;
        // from room to room, in the order in which the ray goes through them
        let flat = Vec2::new(d.x, d.z);
        let mut t = 0.0;
        while t <= max && best.is_none_or(|b| b.0 >= t) {
            let p = origin + d * t;
            let room = [room_of(p.x), room_of(p.z)];
            for trunk in self.near.get(&room).into_iter().flatten().map(|i| &self.all[*i as usize]) {
                if let Some(hit) = trunk.raycast(origin, d).filter(|h| h.0 <= max && best.is_none_or(|b| h.0 < b.0)) {
                    best = Some(hit);
                }
            }
            let out = |p: f32, d: f32, room: i32| match d {
                d if d > 1e-6 => ((room + 1) as f32 * ROOM - p) / d,
                d if d < -1e-6 => (room as f32 * ROOM - p) / d,
                _ => f32::INFINITY,
            };
            let next = out(p.x, flat.x, room[0]).min(out(p.z, flat.y, room[1]));
            t += next.max(0.0) + 1e-3;
        }
        best
    }
}

impl Trunk {
    fn raycast(&self, origin: Vec3, d: Vec3) -> Option<(f32, Vec3)> {
        let from = origin - self.foot;
        let inside = |p: Vec3| p.x * p.x + p.z * p.z <= self.radius * self.radius;
        if inside(from) && (0.0..=self.tall).contains(&from.y) {
            return None;
        }
        // its side, and then its top
        let (a, b, c) = (d.x * d.x + d.z * d.z, from.x * d.x + from.z * d.z, from.x * from.x + from.z * from.z - self.radius * self.radius);
        if a > 1e-9 && b * b >= a * c {
            let t = (-b - (b * b - a * c).sqrt()) / a;
            let p = from + d * t;
            if t >= 0.0 && (0.0..=self.tall).contains(&p.y) {
                return Some((t, Vec3::new(p.x, 0.0, p.z).normalize_or(Vec3::X)));
            }
        }
        let t = (self.tall - from.y) / d.y;
        (d.y < -1e-6 && t >= 0.0 && inside(from + d * t)).then_some((t, Vec3::Y))
    }

    /// Its faces, for the physics that takes triangles.
    pub fn triangles(&self) -> impl Iterator<Item = [Vec3; 3]> + '_ {
        const SIDES: usize = 8;
        let at = move |i: usize, y: f32| {
            let (s, c) = ((i % SIDES) as f32 / SIDES as f32 * std::f32::consts::TAU).sin_cos();
            // (as wide between two corners as the round one)
            self.foot + Vec3::new(c * self.radius * 1.04, y, s * self.radius * 1.04)
        };
        (0..SIDES).flat_map(move |i| {
            let (a, b, c, d) = (at(i, -0.2), at(i + 1, -0.2), at(i, self.tall), at(i + 1, self.tall));
            [[a, c, b], [b, c, d], [self.foot + Vec3::Y * self.tall, d, c]]
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terrain::{Brush, Stroke};

    /// A flat terrain with sides of 64 m, planted all over.
    fn field(plants: Vec<Plant>) -> (Heightfield, Map, Sowing) {
        let field = Heightfield { cols: 65, rows: 65, size: Vec2::splat(64.0), heights: vec![0.0; 65 * 65], trunks: Trunks::default() };
        let mut map = Map::new(field.size, 0.5, 512, plants.len());
        map.levels.iter_mut().for_each(|l| Arc::make_mut(l).fill(255));
        let sowing = Sowing::new(&plants, &field, &map);
        (field, map, sowing)
    }

    fn all(s: &Sowing) -> Vec<Place> {
        let mut all: Vec<Place> = s.cells.iter().flat_map(|c| c.places.clone()).collect();
        all.sort_by(|a, b| a.at.x.total_cmp(&b.at.x).then(a.at.z.total_cmp(&b.at.z)));
        all
    }

    #[test]
    fn plants_are_as_many_as_asked_and_always_in_the_same_places() {
        let (field, map, sowing) = field(vec![Plant { density: 0.5, ..usual("bush") }]);
        let places = all(&sowing);
        assert!((places.len() as f32 - 2048.0).abs() < 60.0, "{}", places.len());
        assert_eq!(places, all(&Sowing::new(&sowing.kinds, &field, &map)));
        // half as much paint, half as many: the ones that stay do not move
        let mut half = map.clone();
        Arc::make_mut(&mut half.levels[0]).fill(128);
        let fewer = all(&Sowing::new(&sowing.kinds, &field, &half));
        assert!((fewer.len() as f32 - 1024.0).abs() < 100.0, "{}", fewer.len());
        assert!(fewer.iter().all(|p| places.contains(p)));
    }

    #[test]
    fn painting_changes_only_the_squares_under_the_brush() {
        let (field, mut map, mut sowing) = field(vec![Plant { density: 0.5, ..usual("bush") }]);
        let before = sowing.clone();
        let brush = Brush { radius: 3.0, strength: 1.0, soft: 0.0 };
        let patch = Stroke::new(&map).go(&mut map, field.size, Vec2::new(-24.0, -24.0), &brush, 1.0, Some(0), true, false).unwrap();
        let (from, to) = ground_of(patch, [map.cols, map.rows], field.size);
        sowing.redo(&field, &map, from, to);
        let changed: Vec<bool> = before.cells.iter().zip(&sowing.cells).map(|(a, b)| !Arc::ptr_eq(a, b)).collect();
        assert_eq!((changed.len(), changed.iter().filter(|c| **c).count()), (16, 1));
        assert!(all(&sowing).iter().all(|p| p.at.distance(Vec3::new(-24.0, 0.0, -24.0)) > 2.5));
        assert_eq!(all(&sowing), all(&Sowing::new(&sowing.kinds, &field, &map)), "as if it was all worked out again");
        let (a, b) = (&before.cells[0], &sowing.cells[0]);
        assert_eq!((a.id, a.version + 1), (b.id, b.version));
    }

    #[test]
    fn only_what_is_near_is_drawn_and_grass_many_at_a_time() {
        let grass = Plant { density: 2.0, distance: 20.0, ..usual("grass") };
        let pines = Plant { density: 0.05, distance: 30.0, ..usual("pine") };
        let (_, _, sowing) = field(vec![grass, pines]);
        let models: Vec<_> = sowing.kinds.iter().map(|p| ready(&p.model)).collect();
        let mut bunches = Bunches::default();
        let eye = Vec3::new(-30.0, 1.7, -30.0);
        let drawn = bunches.around(&sowing, &models, eye);
        let (grass, pines): (Vec<&Sown>, Vec<&Sown>) = drawn.iter().partition(|s| s.kind == 0);
        assert!((1..=9).contains(&grass.len()), "{}", grass.len());
        assert!(grass[0].mesh.triangles > 1000, "{}", grass[0].mesh.triangles);
        assert!(!pines.is_empty() && pines.iter().all(|p| p.place.w_axis.truncate().distance(eye) < 30.0));
        let mut ids: Vec<u64> = drawn.iter().map(|s| s.id).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), drawn.len());
        let again = bunches.around(&sowing, &models, eye);
        assert!(Arc::ptr_eq(&again[0].mesh, &drawn[0].mesh), "the mesh of a square is made once");
    }

    #[test]
    fn rays_find_trunks_from_any_side() {
        let (field, _, sowing) = field(vec![Plant { density: 0.02, trunk: [0.3, 4.0], size: [1.0, 1.0], ..usual("pine") }]);
        let trunks = Trunks::new(&sowing.kinds, &sowing);
        assert!(trunks.all.len() > 40 && field.trunks.all.is_empty());
        for (i, t) in trunks.all.iter().enumerate() {
            let way = Quat::from_rotation_y(i as f32) * Vec3::X;
            let from = t.foot + Vec3::Y - way * 2.0;
            let (away, n) = trunks.raycast(from, way, 100.0).unwrap();
            // (another one may be in front of it)
            assert!(away < 1.701 && (away < 1.69 || n.distance(-way) < 0.01), "{i}: {away} {n}");
            assert_eq!(trunks.raycast(from, way, 0.1), None);
            assert_eq!(trunks.raycast(t.foot + Vec3::Y * 9.0, Vec3::NEG_Y, 100.0), Some((5.0, Vec3::Y)));
            assert!(trunks.around(t.foot.x, t.foot.z, 0.5).any(|o| o == t));
        }
        // as looking at every one of them
        for k in 0..200 {
            let r = |i: u32| speck(k, 5, i);
            let (from, way) = (Vec3::new(r(0) * 64.0 - 32.0, 1.0 + r(1), r(2) * 64.0 - 32.0), Vec3::new(r(3) - 0.5, (r(4) - 0.5) * 0.1, r(5) - 0.5).normalize());
            let slow = trunks.all.iter().filter_map(|t| t.raycast(from, way)).map(|h| h.0).fold(60.0, f32::min);
            assert_eq!(trunks.raycast(from, way, 60.0).map_or(60.0, |h| h.0), slow, "{k}");
        }
    }
}
