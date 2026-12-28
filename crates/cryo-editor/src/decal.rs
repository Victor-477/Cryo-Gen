//! Decals: pictures projected onto what is already there, without touching its material. There are
//! two ways to leave one:
//!
//! * a component of an object (Inspector > Decal, or Create > Decal): signs, stains, cracks. What
//!   is inside the box of the object gets the picture, along its forward (-Z);
//! * a **mark** that a script leaves on what a ray found: `fx.mark("hole", hit)`. It goes wherever
//!   the thing it is on goes, and when there are too many the oldest ones fade away.
//!
//! They are painted on the surfaces while these are drawn (see `render/decals.rs`), so they get the
//! same lights, shadows and fog as what they are on.

use crate::assets::{Assets, TextureData};
use crate::render::Painted;
use crate::scene::{inverse_of, Entity, Scene};
use glam::{Mat3, Mat4, Quat, Vec2, Vec3};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

/// How a decal looks.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Decal {
    /// One of `READY`, or a picture of the project. Its relief, if it has one, is in a file beside
    /// it: `sign_n.png` for `sign.png`.
    pub picture: String,
    /// Multiplies the colours of the picture.
    pub color: [f32; 3],
    pub opacity: f32,
    /// From dull, like dirt (0), to wet (1).
    pub shininess: f32,
    /// How much light of its own it gives.
    pub glow: f32,
}

impl Default for Decal {
    fn default() -> Self {
        Decal { picture: String::new(), color: [1.0; 3], opacity: 1.0, shininess: 0.3, glow: 0.0 }
    }
}

/// Pictures that need no file.
pub const READY: &[&str] = &["hole", "scorch", "blood", "crack", "puddle", "grime", "slash"];

/// A decal with this picture and how large it is, in metres. The ready ones look like the real thing.
pub fn with_picture(picture: &str) -> (Decal, f32) {
    let (color, shininess, size) = match picture {
        "hole" => ([1.0; 3], 0.1, 0.14),
        "scorch" => ([1.0; 3], 0.0, 1.6),
        "blood" => ([0.30, 0.01, 0.008], 0.8, 0.7),
        "crack" => ([1.0; 3], 0.1, 1.0),
        "puddle" => ([1.0; 3], 1.0, 1.6),
        "grime" => ([1.0; 3], 0.05, 1.2),
        "slash" => ([1.0; 3], 0.2, 0.8),
        _ => ([1.0; 3], 0.3, 1.0),
    };
    (Decal { picture: picture.to_string(), color, shininess, ..Default::default() }, size)
}

/// The name of a ready picture for people.
pub fn ready_name(picture: &str) -> String {
    match picture {
        "hole" => tr!("Bullet hole", "Buraco de tiro"),
        "scorch" => tr!("Scorch mark", "Queimado"),
        "blood" => tr!("Blood", "Sangue"),
        "crack" => tr!("Cracks", "Rachaduras"),
        "puddle" => tr!("Puddle", "Poça"),
        "grime" => tr!("Grime", "Sujeira escorrida"),
        "slash" => tr!("Slash", "Corte"),
        other => other.to_string(),
    }
}

/// Whether a picture may be on its side or upside down: the project's own ones may be signs, and
/// dirt goes down a wall.
fn any_way_up(picture: &str) -> bool {
    READY.contains(&picture) && picture != "grime"
}

/// The box of a decal on a surface that looks along `normal`: the picture faces outwards, with its
/// top towards `up`, turned by an angle (counter-clockwise, in radians).
pub fn on_surface(point: Vec3, normal: Vec3, up: Vec3, size: Vec3, turn: f32) -> Mat4 {
    let z = normal.normalize_or(Vec3::Y);
    let up = if up.cross(z).length_squared() > 1e-4 { up } else { z.any_orthonormal_vector() };
    let x = up.cross(z).normalize();
    let facing = Quat::from_mat3(&Mat3::from_cols(x, z.cross(x), z));
    Mat4::from_scale_rotation_translation(size, Quat::from_axis_angle(z, turn) * facing, point)
}

/// How deep a decal of this size reaches: enough for what is not flat, and, for the marks of
/// scripts, for what stops rays with a box around it.
pub fn depth(size: f32) -> f32 {
    (size * 0.6).max(0.3)
}

/// The surface that is seen along a ray, of what takes decals: which thing it is, how far away it
/// is, and where the surface looks.
pub fn surface(scene: &Scene, assets: &mut Assets, from: Vec3, toward: Vec3) -> Option<(u64, f32, Vec3)> {
    let things: Vec<&Entity> = scene.entities.iter().filter(|e| takes(e, assets) && scene.is_visible(e.id)).collect();
    seen(scene, assets, &things, from, toward)
}

/// Where a mark is left.
pub struct Spot {
    /// The object it is on.
    pub on: Option<u64>,
    pub point: Vec3,
    pub normal: Vec3,
    /// Where what made it was going.
    pub toward: Vec3,
}

struct Mark {
    look: Decal,
    /// The thing it is on. Without one, it stays where it was made.
    on: Option<u64>,
    /// Its box, from the side of that thing.
    place: Mat4,
    /// Where that thing was when the mark was made: if it moves, only it keeps the mark, and not
    /// what was around it.
    was: Mat4,
    /// Seconds until it is gone.
    left: f32,
    /// It is still where a ray stopped, and not on the surface that is seen: which way to look for it.
    toward: Option<Vec3>,
}

/// How many marks there are at the most, before the oldest ones go away.
pub const MOST: usize = 300;
/// How many seconds a mark takes to go away.
const FADE: f32 = 1.0;

/// The marks that the scripts of a game left.
#[derive(Default)]
pub struct Marks {
    list: VecDeque<Mark>,
    /// How many were made, to turn each one differently.
    made: u32,
}

impl Marks {
    /// Leaves a mark. `turn`: how many degrees it is turned (if not told, the ready ones that may
    /// be any way up are all different); `seconds`: how long it stays.
    pub fn leave(&mut self, scene: &Scene, look: Decal, spot: Spot, size: f32, turn: Option<f32>, seconds: Option<f32>) {
        self.made += 1;
        let any = if any_way_up(&look.picture) { self.made as f32 * 137.508 } else { 0.0 };
        let turn = turn.unwrap_or(any).to_radians();
        let size = size.clamp(0.001, 100.0);
        let place = on_surface(spot.point, spot.normal, Vec3::Y, Vec3::new(size, size, depth(size)), turn);
        let thing = spot.on.and_then(|id| Some((id, scene.world_matrix(id), inverse_of(scene.world_matrix(id))?)));
        let (on, was, inside) = thing.map_or((None, Mat4::IDENTITY, Mat4::IDENTITY), |(id, world, inv)| (Some(id), world, inv));
        let left = seconds.filter(|s| *s > 0.0).unwrap_or(f32::INFINITY);
        self.list.push_back(Mark { look, on, place: inside * place, was, left, toward: Some(spot.toward) });
        // (many in the same instant do not wait)
        while self.list.len() > MOST + 100 {
            self.list.pop_front();
        }
        let extra = self.list.len().saturating_sub(MOST);
        self.list.iter_mut().take(extra).for_each(|m| m.left = m.left.min(FADE));
    }

    /// Lets time pass. Marks on things that are gone go too.
    pub fn update(&mut self, scene: &Scene, dt: f32) {
        self.list.iter_mut().for_each(|m| m.left -= dt);
        self.list.retain(|m| m.left > 0.0 && m.on.is_none_or(|id| scene.get(id).is_some()));
    }

    pub fn clear(&mut self) {
        self.list.clear();
    }

    /// The marks as they are now, from the oldest to the newest.
    pub fn painted(&mut self, scene: &Scene, assets: &mut Assets) -> Vec<Painted> {
        self.list.retain_mut(|m| m.settle(scene, assets));
        let mut out = vec![];
        for m in self.list.iter().filter(|m| m.on.is_none_or(|id| scene.is_visible(id))) {
            let world = m.on.map_or(Mat4::IDENTITY, |id| scene.world_matrix(id));
            let mut look = m.look.clone();
            look.opacity *= (m.left / FADE).min(1.0);
            let moved = m.on.filter(|id| world != m.was && scene.get(*id).is_some_and(|e| e.mesh.is_some()));
            out.push(Painted { only: moved, ..Painted::new(assets, look, world * m.place) });
        }
        out
    }
}

impl Mark {
    /// Rays stop at the colliders: often a box around something round. Puts a new mark on the
    /// surface that is seen, further along the way of the ray. Returns whether it stays: not on
    /// what takes no decals.
    fn settle(&mut self, scene: &Scene, assets: &mut Assets) -> bool {
        let Some((toward, id)) = self.toward.take().zip(self.on) else { return true };
        let parts: Vec<&Entity> = scene.entities.iter().filter(|e| e.mesh.is_some() && (e.id == id || scene.is_descendant(e.id, id)) && scene.is_visible(e.id)).collect();
        let takers: Vec<&Entity> = parts.iter().copied().filter(|e| takes(e, assets)).collect();
        if takers.is_empty() {
            // (a collider by itself is for something else that is seen there)
            return parts.is_empty();
        }
        let (size, turn, point) = (scene.world_matrix(id) * self.place).to_scale_rotation_translation();
        let from = point - toward * 0.05;
        if let Some((thing, away, normal)) = seen(scene, assets, &takers, from, toward) {
            let world = scene.world_matrix(thing);
            if let Some(inside) = inverse_of(world) {
                (self.on, self.was) = (Some(thing), world);
                // turned as little as possible
                let turn = Quat::from_rotation_arc(turn * Vec3::Z, normal) * turn;
                self.place = inside * Mat4::from_scale_rotation_translation(size, turn, from + toward * away);
            }
        }
        true
    }
}

/// Whether decals are painted on an object. They would slide over what a skeleton moves.
pub fn takes(e: &Entity, assets: &mut Assets) -> bool {
    e.mesh.as_ref().is_some_and(|m| m.decals && m.model.as_ref().and_then(|path| assets.model(path)).is_none_or(|m| m.skeleton.is_none()))
}

/// Where a ray meets what is seen of some objects: which one it is, how far away it is, and where
/// the surface looks.
fn seen(scene: &Scene, assets: &mut Assets, things: &[&Entity], from: Vec3, toward: Vec3) -> Option<(u64, f32, Vec3)> {
    let mut best: Option<(u64, f32, Vec3)> = None;
    for e in things {
        let Some(m) = &e.mesh else { continue };
        let world = scene.world_matrix(e.id);
        let Some(inv) = inverse_of(world) else { continue };
        // (the direction keeps its length, so that distances are the same as in the world)
        let (o, d) = (inv.transform_point3(from), inv.transform_vector3(toward));
        let model = m.model.as_ref().and_then(|path| assets.model(path));
        // (most things are not on the way)
        let (middle, half) = model.as_ref().map_or(m.local_bounds(), |model| (model.center, model.half));
        if crate::viewport::ray_box(o - middle, d, half * 1.001 + 1e-4).is_none() {
            continue;
        }
        let mut parts = |corners: &[f32], indices: &[u32]| {
            for t in indices.chunks_exact(3) {
                let p = [t[0], t[1], t[2]].map(|i| Vec3::from_slice(&corners[i as usize * 8..]));
                let Some(away) = meets(o, d, p) else { continue };
                if best.is_none_or(|b| away < b.1) {
                    let side = |a: Vec3| world.transform_vector3(a);
                    let n = side(p[1] - p[0]).cross(side(p[2] - p[0])).normalize_or_zero();
                    // whichever way its corners go around, it is seen from where the ray comes
                    best = Some((e.id, away, if n.dot(toward) > 0.0 { -n } else { n }));
                }
            }
        };
        match model {
            Some(model) => model.subs.iter().for_each(|s| parts(&s.vertices, &s.indices)),
            None => {
                let (corners, indices) = crate::render::build_mesh(m.shape);
                parts(&corners, &indices);
            }
        }
    }
    best.filter(|b| b.2 != Vec3::ZERO)
}

/// How far along a ray a triangle is.
fn meets(from: Vec3, toward: Vec3, [a, b, c]: [Vec3; 3]) -> Option<f32> {
    let (ab, ac) = (b - a, c - a);
    let p = toward.cross(ac);
    let det = ab.dot(p);
    if det.abs() < 1e-12 {
        return None;
    }
    let t = from - a;
    let u = t.dot(p) / det;
    let q = t.cross(ab);
    let v = toward.dot(q) / det;
    let away = ac.dot(q) / det;
    (u >= 0.0 && v >= 0.0 && u + v <= 1.0 && away >= 0.0).then_some(away)
}

// ------------------------------------------------------------------
// Ready pictures
// ------------------------------------------------------------------

/// Pixels on each side of a ready picture.
const SIDE: usize = 256;

/// What a ready picture has at a place: its colour, how much of the surface it covers, and how high
/// it is (in halves of the side of the picture, which go from -1 to 1).
#[derive(Clone, Copy, Default)]
struct Dot {
    color: Vec3,
    cover: f32,
    height: f32,
}

impl Dot {
    fn grey(tone: f32, cover: f32) -> Dot {
        Dot { color: Vec3::splat(tone), cover, height: 0.0 }
    }

    /// Puts something over it.
    fn under(self, top: Dot) -> Dot {
        let cover = top.cover + self.cover * (1.0 - top.cover);
        let color = (top.color * top.cover + self.color * self.cover * (1.0 - top.cover)) / cover.max(1e-4);
        Dot { color, cover, height: self.height + top.height }
    }
}

/// The ready picture with this name, and its relief.
pub fn paint(name: &str) -> Option<(TextureData, Option<TextureData>)> {
    let each = |dot: fn(Vec2) -> Dot| (0..SIDE * SIDE).map(|i| dot(place(i))).collect::<Vec<Dot>>();
    let dots = match name {
        "hole" => each(hole),
        "scorch" => each(scorch),
        "blood" => blood(),
        "crack" => crack(),
        "puddle" => each(puddle),
        "grime" => each(grime),
        "slash" => each(slash),
        _ => return None,
    };
    let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    let picture = dots.iter().flat_map(|d| [byte(d.color.x), byte(d.color.y), byte(d.color.z), byte(d.cover)]).collect();
    let relief = dots.iter().any(|d| d.height != 0.0).then(|| {
        let high = |x: usize, y: usize| dots[y.min(SIDE - 1) * SIDE + x.min(SIDE - 1)].height;
        let slopes = |i: usize| {
            let (x, y) = (i % SIDE, i / SIDE);
            let k = SIDE as f32 / 4.0;
            // (the rows go down)
            Vec3::new((high(x.saturating_sub(1), y) - high(x + 1, y)) * k, (high(x, y + 1) - high(x, y.saturating_sub(1))) * k, 1.0).normalize() * 0.5 + 0.5
        };
        (0..SIDE * SIDE).map(slopes).flat_map(|n| [byte(n.x), byte(n.y), byte(n.z), 255]).collect()
    });
    let picture_of = |rgba| TextureData::new(SIDE as u32, SIDE as u32, rgba);
    Some((picture_of(picture), relief.map(picture_of)))
}

/// Where a pixel is, from -1 to 1, with y going up.
fn place(i: usize) -> Vec2 {
    let at = |k: usize| (k as f32 + 0.5) / SIDE as f32 * 2.0 - 1.0;
    Vec2::new(at(i % SIDE), -at(i / SIDE))
}

/// From 0 to 1 between two numbers.
fn smooth(from: f32, to: f32, v: f32) -> f32 {
    let k = ((v - from) / (to - from)).clamp(0.0, 1.0);
    k * k * (3.0 - 2.0 * k)
}

/// A number from 0 to 1 that is always the same for the same place.
fn speck(x: i32, y: i32, seed: u32) -> f32 {
    let mut h = (x as u32).wrapping_mul(0x8da6_b343) ^ (y as u32).wrapping_mul(0xd816_3841) ^ seed.wrapping_mul(0xcb1a_b31f);
    h = (h ^ h >> 13).wrapping_mul(0x5bd1_e995);
    h = (h ^ h >> 15).wrapping_mul(0x27d4_eb2f);
    (h ^ h >> 16) as f32 / u32::MAX as f32
}

/// The same, going softly from one place to the next.
fn noise(p: Vec2, seed: u32) -> f32 {
    let (cell, f) = (p.floor().as_ivec2(), p - p.floor());
    let f = f * f * (3.0 - 2.0 * f);
    let row = |y: i32| {
        let (a, b) = (speck(cell.x, cell.y + y, seed), speck(cell.x + 1, cell.y + y, seed));
        a + (b - a) * f.x
    };
    row(0) + (row(1) - row(0)) * f.y
}

/// Several of them, finer and finer.
fn grain(p: Vec2, seed: u32) -> f32 {
    let layers = (0..5).map(|k| noise(p * (1 << k) as f32 + 17.0 * k as f32, seed + k) * 0.5f32.powi(k as i32 + 1));
    layers.sum::<f32>() / 0.96875
}

/// Noise that goes around a point.
fn around(p: Vec2, waves: f32, seed: u32) -> f32 {
    noise(p.normalize_or(Vec2::X) * waves + 40.0, seed)
}

/// A shot in plaster or concrete: a dark bore in a pale chipped bowl.
fn hole(p: Vec2) -> Dot {
    let r = p.length();
    let edge = 0.46 + 0.30 * around(p, 1.7, 1) + 0.14 * around(p, 6.0, 2);
    let bore = 0.17 + 0.07 * around(p, 2.0, 3);
    let dust = Dot::grey(0.10, 0.42 * (1.0 - smooth(edge * 0.8, 0.98, r)));
    let chip = 1.0 - smooth(edge - 0.05, edge, r);
    let tone = 0.42 + 0.26 * grain(p * 9.0, 5) - 0.30 * (1.0 - smooth(bore, bore + 0.22, r));
    let bowl = -0.20 * (1.0 - (r / edge).min(1.0).powi(2)) + 0.03 * grain(p * 7.0, 6) * chip;
    let deep = 1.0 - smooth(bore * 0.75, bore * 1.05, r);
    let mut dot = dust;
    // hairline cracks that go outwards
    for k in 0..6 {
        let angle = (k as f32 + 0.7 * speck(k, 0, 8)) / 6.0 * std::f32::consts::TAU;
        let (along, across) = (p.dot(Vec2::from_angle(angle)), p.perp_dot(Vec2::from_angle(angle)));
        let bends = 0.16 * (noise(Vec2::new(along * 6.0, k as f32 * 9.0), 9) - 0.5) + 0.05 * (noise(Vec2::new(along * 22.0, k as f32 * 9.0), 10) - 0.5);
        let long = 0.74 + 0.22 * speck(k, 1, 8);
        if along > 0.0 && along < long {
            let half = 0.022 * (1.0 - along / long);
            dot = dot.under(Dot::grey(0.04, 0.85 * (1.0 - smooth(half * 0.5, half + 0.008, (across - bends).abs()))));
        }
    }
    dot = dot.under(Dot { height: bowl, ..Dot::grey(tone, chip) });
    dot.under(Dot { height: -0.25 * deep, ..Dot::grey(0.015, deep) })
}

/// Soot thrown outwards by an explosion.
fn scorch(p: Vec2) -> Dot {
    let r = p.length();
    let far = 0.62 + 0.26 * around(p, 3.5, 1) + 0.12 * around(p, 14.0, 2);
    let soot = (1.0 - smooth(0.12, far, r)).powf(0.8) * (0.70 + 0.55 * grain(p * 5.0, 3));
    // pale ash where it began
    let ash = (1.0 - smooth(0.05, 0.42, r)) * grain(p * 8.0, 4);
    Dot::grey(0.02 + 0.13 * ash, soot.min(0.96))
}

/// A splash: a few large drops together, and small ones thrown around them.
fn blood() -> Vec<Dot> {
    let number = |k: usize, what: i32| speck(k as i32, what, 21);
    let drops: Vec<(Vec2, Vec2, f32)> = (0..52)
        .map(|k| {
            let out = Vec2::from_angle(number(k, 0) * std::f32::consts::TAU);
            if k < 9 {
                return (out * 0.24 * number(k, 1), out, 0.10 + 0.13 * number(k, 2));
            }
            let away = 0.34 + 0.56 * number(k, 1).powf(1.3);
            (out * away, out, (0.012 + 0.045 * number(k, 2).powi(2)) * (1.25 - away))
        })
        .collect();
    (0..SIDE * SIDE)
        .map(|i| {
            let p = place(i);
            let p = p + (Vec2::new(grain(p * 3.0, 30), grain(p * 3.0, 31)) - 0.5) * 0.10;
            // the drops melt into each other; the ones thrown far are longer
            let thick: f32 = drops
                .iter()
                .map(|(at, out, size)| {
                    let d = p - *at;
                    let long = if at.length() > 0.3 { 1.0 + at.length() } else { 1.0 };
                    let away = (d.dot(*out) / long).powi(2) + d.perp_dot(*out).powi(2);
                    (size * size / away.max(1e-6)).min(40.0)
                })
                .sum();
            let cover = smooth(0.85, 1.05, thick) * (1.0 - smooth(0.9, 1.0, p.abs().max_element()));
            Dot { height: 0.035 * smooth(0.85, 2.2, thick), ..Dot::grey(1.0 - 0.40 * smooth(1.0, 14.0, thick), cover * 0.97) }
        })
        .collect()
}

/// Cracks that branch out from a point.
fn crack() -> Vec<Dot> {
    let mut lines: Vec<(Vec2, Vec2, f32)> = vec![];
    // where each branch is, where it goes, how wide it is and how many steps it has left
    let mut tips: Vec<(Vec2, f32, f32, u32)> = (0..5).map(|k| (Vec2::ZERO, (k as f32 + 0.6 * speck(k, 0, 3)) / 5.0 * std::f32::consts::TAU, 0.026, 11)).collect();
    let mut made = 0;
    let mut number = || {
        made += 1;
        speck(made, 0, 7)
    };
    while let Some((at, angle, wide, steps)) = tips.pop() {
        if steps == 0 || lines.len() > 400 {
            continue;
        }
        let to = at + Vec2::from_angle(angle) * (0.06 + 0.06 * number());
        if to.abs().max_element() > 0.95 {
            continue;
        }
        lines.push((at, to, wide));
        if number() < 0.30 {
            let side = if number() < 0.5 { 1.0 } else { -1.0 };
            tips.push((to, angle + side * (0.5 + 0.6 * number()), wide * 0.55, steps * 2 / 3));
        }
        tips.push((to, angle + (number() - 0.5) * 1.0, wide * 0.86, steps - 1));
    }
    // how far each pixel is from the nearest line, in widths of that line
    let mut far = vec![9.0f32; SIDE * SIDE];
    for (a, b, wide) in lines {
        let wide = wide.max(0.006);
        let pixel = |v: f32| ((v * 0.5 + 0.5) * SIDE as f32).clamp(0.0, SIDE as f32 - 1.0) as usize;
        let (lo, hi) = (a.min(b) - wide * 6.0, a.max(b) + wide * 6.0);
        for y in pixel(-hi.y)..=pixel(-lo.y) {
            for x in pixel(lo.x)..=pixel(hi.x) {
                let i = y * SIDE + x;
                let p = place(i);
                let along = ((p - a).dot(b - a) / (b - a).length_squared()).clamp(0.0, 1.0);
                far[i] = far[i].min(p.distance(a + (b - a) * along) / wide);
            }
        }
    }
    far.iter()
        .map(|d| {
            let line = 1.0 - smooth(0.5, 1.3, *d);
            let dirt = Dot::grey(0.10, 0.30 * (1.0 - smooth(1.0, 5.0, *d)));
            dirt.under(Dot { height: -0.05 * (1.0 - smooth(0.0, 1.6, *d)), ..Dot::grey(0.02, line * 0.95) })
        })
        .collect()
}

/// Water on the ground: a dark film (its shininess does the rest).
fn puddle(p: Vec2) -> Dot {
    let shore = 0.60 - Vec2::new(p.x, p.y * 1.25).length() + 1.15 * (grain(p * 1.3 + 3.0, 14) - 0.5);
    let wet = smooth(0.0, 0.05, shore) * (1.0 - smooth(0.90, 0.99, p.abs().max_element()));
    Dot::grey(0.05, 0.62 * wet)
}

/// Dirt that the rain took down a wall.
fn grime(p: Vec2) -> Dot {
    let down = 0.5 - p.y * 0.5;
    let lane = 0.55 * noise(Vec2::new(p.x * 7.0, 0.3), 1) + 0.45 * noise(Vec2::new(p.x * 24.0, down * 1.5), 2);
    let long = 0.30 + 0.70 * noise(Vec2::new(p.x * 5.0, 0.7), 3);
    let cover = smooth(0.28, 0.72, lane) * (1.0 - smooth(long * 0.25, long, down)) * smooth(0.0, 0.02, down);
    let sides = 1.0 - smooth(0.70, 0.98, p.x.abs());
    Dot { color: Vec3::new(0.10, 0.085, 0.065), cover: cover * sides * (0.65 + 0.35 * grain(p * 8.0, 4)), height: 0.0 }
}

/// The cut of a blade, from side to side, with its edges raised.
fn slash(p: Vec2) -> Dot {
    let half = 0.055 * (1.0 - (p.x / 0.94).powi(2)).max(0.0).powf(0.7) * (0.75 + 0.5 * noise(Vec2::new(p.x * 11.0, 0.0), 1));
    let across = (p.y - 0.06 * p.x * p.x + 0.02 * (noise(Vec2::new(p.x * 6.0, 4.0), 2) - 0.5)).abs();
    if half < 0.002 {
        return Dot::default();
    }
    let d = across / half;
    let lips = Dot { height: 0.02 * smooth(2.2, 1.2, d), ..Dot::grey(0.48, 0.75 * (1.0 - smooth(1.2, 2.2, d))) };
    lips.under(Dot { height: -0.07 * (1.0 - smooth(0.0, 1.2, d)), ..Dot::grey(0.03, 1.0 - smooth(0.7, 1.1, d)) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::Shape;

    fn hit(on: u64, point: Vec3, toward: Vec3) -> Spot {
        Spot { on: Some(on), point, normal: -toward, toward }
    }

    #[test]
    fn marks_go_with_what_they_are_on() {
        let mut scene = Scene::empty();
        let mut assets = Assets::new(std::env::temp_dir());
        let wall = scene.add_mesh(Shape::Cube);
        let door = scene.add_mesh(Shape::Cube);
        scene.get_mut(door).unwrap().position = Vec3::X * 2.0;
        let mut marks = Marks::default();
        for (on, x) in [(wall, 0.0), (door, 2.0)] {
            marks.leave(&scene, with_picture("hole").0, hit(on, Vec3::new(x, 0.0, 0.5), Vec3::NEG_Z), 0.1, None, None);
        }
        let place = |m: &Painted| m.place.w_axis.truncate();
        let now = marks.painted(&scene, &mut assets);
        assert!(now.iter().all(|m| m.only.is_none()));
        assert!((place(&now[1]) - Vec3::new(2.0, 0.0, 0.5)).length() < 1e-4);
        // the door opens: only it takes its hole along
        scene.get_mut(door).unwrap().rotation.y = 90.0;
        let now = marks.painted(&scene, &mut assets);
        assert_eq!((now[0].only, now[1].only), (None, Some(door)));
        assert!((place(&now[1]) - Vec3::new(2.5, 0.0, 0.0)).length() < 1e-4, "{}", now[1].place);
        scene.get_mut(door).unwrap().visible = false;
        assert_eq!(marks.painted(&scene, &mut assets).len(), 1);
        scene.get_mut(door).unwrap().visible = true;
        scene.remove(door);
        marks.update(&scene, 0.1);
        assert_eq!((marks.painted(&scene, &mut assets).len(), marks.list.len()), (1, 1));
        scene.get_mut(wall).unwrap().mesh.as_mut().unwrap().decals = false;
        marks.leave(&scene, Decal::default(), hit(wall, Vec3::Z * 0.5, Vec3::NEG_Z), 0.1, None, None);
        assert_eq!(marks.painted(&scene, &mut assets).len(), 1, "it takes no more");
    }

    #[test]
    fn a_mark_goes_from_the_collider_to_what_is_seen() {
        let mut scene = Scene::empty();
        let mut assets = Assets::new(std::env::temp_dir());
        // a collider by itself, with a ball and a small cube in it
        let body = scene.add_empty("Body");
        let ball = scene.add_mesh(Shape::Sphere);
        let cube = scene.add_mesh(Shape::Cube);
        for (id, x) in [(ball, 0.0), (cube, 3.0)] {
            let e = scene.get_mut(id).unwrap();
            (e.parent, e.position.x) = (Some(body), x);
        }
        scene.get_mut(body).unwrap().rotation.y = 30.0;
        let world = scene.world_matrix(body);
        let mut mark = |from: Vec3| {
            let mut marks = Marks::default();
            let toward = world.transform_vector3(Vec3::NEG_Z);
            marks.leave(&scene, Decal::default(), hit(body, world.transform_point3(from), toward), 0.1, None, None);
            let place = marks.painted(&scene, &mut assets)[0].place;
            let back = world.inverse() * place;
            (marks.list[0].on, back.w_axis.truncate(), back.z_axis.truncate().normalize())
        };
        // to the right of the middle of the ball: there it looks to that side
        let (on, at, normal) = mark(Vec3::new(0.3, 0.0, 0.5));
        assert_eq!(on, Some(ball));
        assert!((at - Vec3::new(0.3, 0.0, 0.4)).length() < 0.02 && (normal - Vec3::new(0.6, 0.0, 0.8)).length() < 0.15, "{at} {normal}");
        let (on, at, normal) = mark(Vec3::new(3.2, 0.1, 0.6));
        assert_eq!(on, Some(cube));
        assert!((at - Vec3::new(3.2, 0.1, 0.5)).length() < 1e-3 && (normal - Vec3::Z).length() < 1e-3, "{at} {normal}");
        // beside both: it stays where the ray stopped
        let (on, at, _) = mark(Vec3::new(1.5, 0.0, 0.5));
        assert_eq!(on, Some(body));
        assert!((at - Vec3::new(1.5, 0.0, 0.5)).length() < 1e-3, "{at}");
    }

    #[test]
    fn old_marks_fade_when_there_are_too_many() {
        let mut scene = Scene::empty();
        let mut assets = Assets::new(std::env::temp_dir());
        let wall = scene.add_mesh(Shape::Cube);
        let mut marks = Marks::default();
        let leave = |marks: &mut Marks, seconds| marks.leave(&scene, Decal::default(), hit(wall, Vec3::Z * 0.5, Vec3::NEG_Z), 0.1, None, seconds);
        (0..MOST + 10).for_each(|_| leave(&mut marks, None));
        marks.update(&scene, FADE * 0.5);
        let now = marks.painted(&scene, &mut assets);
        assert_eq!(now.len(), MOST + 10);
        assert!((now[9].look.opacity - 0.5).abs() < 1e-4 && now[10].look.opacity == 1.0, "{} {}", now[9].look.opacity, now[10].look.opacity);
        marks.update(&scene, FADE);
        assert_eq!(marks.list.len(), MOST);
        // thousands at once do not wait to fade
        (0..5000).for_each(|_| leave(&mut marks, Some(3.0)));
        assert!(marks.list.len() <= MOST + 100);
        marks.update(&scene, 3.0);
        assert!(marks.list.is_empty());
    }

    #[test]
    fn ready_pictures_end_before_their_edges_and_repeat_nothing() {
        let mut seen = vec![];
        for name in READY {
            let (picture, relief) = paint(name).unwrap();
            if let Ok(dir) = std::env::var("CRYO_TEST_PICTURES") {
                for (what, t) in [("", Some(&picture)), ("_n", relief.as_ref())] {
                    let Some(t) = t else { continue };
                    let file = std::path::Path::new(&dir).join(format!("ready_{name}{what}.png"));
                    image::save_buffer(file, &t.rgba, t.width, t.height, image::ColorType::Rgba8).unwrap();
                }
            }
            let cover = |x: usize, y: usize| picture.rgba[(y * SIDE + x) * 4 + 3];
            for k in 0..SIDE {
                let edge = [cover(k, 0), cover(k, SIDE - 1), cover(0, k), cover(SIDE - 1, k)];
                assert!(edge.iter().all(|a| *a < 20), "{name} is cut at an edge: {edge:?}");
            }
            let covered = picture.rgba.chunks_exact(4).filter(|p| p[3] > 100).count() as f32 / (SIDE * SIDE) as f32;
            assert!((0.01..0.9).contains(&covered), "{name} covers {covered}");
            assert!(ready_name(name) != *name && with_picture(name).1 > 0.0);
            seen.push(picture.rgba);
        }
        assert!(paint("textures/sign.png").is_none());
        seen.dedup();
        assert_eq!(seen.len(), READY.len());
    }

    #[test]
    fn the_box_of_a_decal_faces_outwards_and_stands_upright() {
        for normal in [Vec3::Z, Vec3::NEG_X, Vec3::new(0.6, 0.0, 0.8), Vec3::Y, Vec3::NEG_Y, Vec3::new(0.3, 0.5, -0.7).normalize()] {
            let m = on_surface(Vec3::new(1.0, 2.0, 3.0), normal, Vec3::Y, Vec3::new(2.0, 1.0, 0.5), 0.0);
            assert!((m.z_axis.truncate().normalize() - normal).length() < 1e-5, "{normal}: {m}");
            assert!((m.w_axis.truncate() - Vec3::new(1.0, 2.0, 3.0)).length() < 1e-5);
            assert!(m.determinant() > 0.0, "it is not a mirror image");
            if normal.y.abs() < 0.9 {
                assert!(m.y_axis.y > 0.0 && m.x_axis.y.abs() < 1e-5, "{normal}: {m}");
            }
        }
        // a quarter of a turn: what was its top goes to the left
        let m = on_surface(Vec3::ZERO, Vec3::Z, Vec3::Y, Vec3::ONE, std::f32::consts::FRAC_PI_2);
        assert!((m.y_axis.truncate() - Vec3::NEG_X).length() < 1e-5, "{m}");
    }
}
