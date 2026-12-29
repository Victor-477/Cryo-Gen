//! Copies of the same mesh are drawn together, by one call for each of its materials. Here what a
//! frame shows is sorted into groups, and each view (the camera, the sun, a lamp) gets the list of
//! the copies it sees.

use super::gpu::MOST_MOVES;
use super::smooth::Thing;
use super::{DrawItem, MeshRef, RenderFrame};
use crate::scene::Shape;
use glam::{Mat4, Vec3};
use std::collections::HashMap;
use std::sync::Arc;

/// What copies share to be drawn by the same call.
#[derive(PartialEq, Eq, Hash)]
struct Look {
    mesh: Mesh,
    texture: Option<u64>,
    unlit: bool,
    mirrored: bool,
    fade: u32,
}

#[derive(PartialEq, Eq, Hash)]
enum Mesh {
    Shape(Shape),
    Model(u64),
}

/// Copies that follow one another in the list of a view.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Run {
    /// One of the copies: whatever is asked of it is the same for all.
    pub item: usize,
    pub first: i32,
    pub count: i32,
}

/// The things of a frame, sorted: equal ones together, near ones first.
pub struct Groups {
    order: Vec<Vec<u32>>,
    /// Of each thing, a number that tells apart the shadow that it casts: it changes when the thing
    /// moves, turns, bends or takes another shape. The sum of the marks of several things tells
    /// apart what they cast together.
    pub marks: Vec<u64>,
}

impl Groups {
    pub fn new(items: &[DrawItem], eye: Vec3) -> Groups {
        let mut near_first: Vec<(f32, u32)> =
            items.iter().enumerate().map(|(i, item)| (item.center.distance_squared(eye), i as u32)).collect();
        near_first.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut places: HashMap<Look, usize> = HashMap::new();
        let mut order: Vec<Vec<u32>> = vec![];
        for (_, i) in near_first {
            let item = &items[i as usize];
            let look = Look {
                mesh: match &item.mesh {
                    MeshRef::Shape(s) => Mesh::Shape(*s),
                    MeshRef::Model(m) => Mesh::Model(m.id),
                },
                texture: item.texture.as_ref().map(|t| t.id),
                unlit: item.unlit,
                mirrored: item.mirrored(),
                fade: item.fade.to_bits(),
            };
            let place = *places.entry(look).or_insert(order.len());
            if place == order.len() {
                order.push(vec![]);
            }
            order[place].push(i);
        }
        Groups { order, marks: items.iter().map(mark).collect() }
    }

    /// Writes the list of the copies that a view shows at the end of `lists`; returns what to draw.
    pub fn seen(&self, lists: &mut Vec<u32>, shows: impl Fn(usize) -> bool) -> Vec<Run> {
        let mut runs = vec![];
        for group in &self.order {
            let first = lists.len();
            lists.extend(group.iter().copied().filter(|i| shows(*i as usize)));
            if lists.len() > first {
                runs.push(Run { item: group[0] as usize, first: first as i32, count: (lists.len() - first) as i32 });
            }
        }
        runs
    }
}

fn mark(item: &DrawItem) -> u64 {
    let mesh = match &item.mesh {
        MeshRef::Shape(s) => *s as u64,
        MeshRef::Model(m) => (m.id << 20) ^ m.version.rotate_left(40) ^ (1 << 63),
    };
    let mark = mix(mesh, [item.texture.as_ref().map_or(0, |t| t.id)]);
    let mark = mix(mark, item.morphs.iter().flat_map(|all| all.iter().map(|w| w.to_bits() as u64)));
    let joints = item.joints.iter().flat_map(|skins| skins.iter().flatten());
    [&item.model].into_iter().chain(joints).fold(mark, |mark, m| mix(mark, m.to_cols_array().map(|n| n.to_bits() as u64)))
}

/// A number that changes whenever the picture of a frame does. `marks`: the ones of its things.
pub fn picture(f: &RenderFrame, marks: &[u64]) -> u64 {
    // (all by their names, so that whatever is added to a frame has to be thought of here)
    let RenderFrame {
        view, proj, items, dir_lights, locals, ambient, sky_top, sky_horizon, fog, render_scale, relief, bloom, ssao,
        reflections, indirect, particles, decals, shadow, pivot, quality, edges, cam_pos: _, grid: _, lines: _, live: _, panel: _,
    } = f;
    let mut mark = mix(0, [*quality as u64, *edges as u64, items.len() as u64, locals.len() as u64]);
    let mut add = |numbers: &[f32]| mark = mix(mark, numbers.iter().map(|n| n.to_bits() as u64));
    add(&view.to_cols_array());
    add(&proj.to_cols_array());
    [ambient, sky_top, sky_horizon].iter().for_each(|c| add(*c));
    add(&[*fog, *render_scale, *relief, *bloom, *ssao, *reflections, *indirect, shadow.unwrap_or(-1.0)]);
    add(&pivot.unwrap_or(Vec3::NAN).to_array());
    for (dir, color) in dir_lights {
        add(&[dir.x, dir.y, dir.z, color[0], color[1], color[2]]);
    }
    for l in locals {
        add(&[l.color[0], l.color[1], l.color[2], l.shadow as u8 as f32]);
    }
    for p in particles {
        add(&[p.pos.x, p.pos.y, p.pos.z, p.size, p.color[0], p.color[1], p.color[2], p.color[3], p.vel.x, p.vel.y, p.vel.z, p.angle]);
        add(&[p.glow as u8 as f32, p.shape as f32, p.seed as f32]);
    }
    for i in items {
        let ways = i.unlit as u8 + i.selected as u8 * 2 + i.cast_shadow as u8 * 4 + i.decals as u8 * 8;
        add(&[i.color[0], i.color[1], i.color[2], i.shininess, ways as f32, i.fade]);
        if let MeshRef::Model(m) = &i.mesh {
            for l in m.subs.iter().filter_map(|s| s.material.layers.as_ref()) {
                // (painting changes what is seen, and no shadow)
                add(&[f32::from_bits(l.id as u32), f32::from_bits(l.version as u32)]);
            }
        }
    }
    for d in decals {
        let look = &d.look;
        add(&d.place.to_cols_array());
        add(&[look.color[0], look.color[1], look.color[2], look.opacity, look.shininess, look.glow]);
    }
    let pictures = decals.iter().flat_map(|d| [d.picture.as_ref().map_or(0, |t| t.id), d.relief.as_ref().map_or(0, |t| t.id), d.only.map_or(0, |id| id + 1)]);
    mix(mark, marks.iter().copied().chain(locals.iter().map(|l| l.mark())).chain(pictures))
}

/// Stirs numbers into another one.
pub fn mix(mark: u64, numbers: impl IntoIterator<Item = u64>) -> u64 {
    numbers.into_iter().fold(mark, |mark, n| (mark.rotate_left(5) ^ n).wrapping_mul(0x517c_c1b7_2722_0a95))
}

/// How many groups of four numbers describe a copy (see `Copy` in the shaders).
const COPY: usize = 8;

/// The numbers that the shaders read about each copy, in the order of the frame's list, followed by
/// the joints of the ones that a skeleton moves and what bends the ones with morphs. `before`: of the
/// ones that moved, how they were in the last picture (or nothing at all, if no one asks for that).
pub fn describe(f: &RenderFrame, before: &[Option<Thing>]) -> Vec<[f32; 4]> {
    let items = &f.items;
    let start = items.len() * COPY;
    let mut out = Vec::with_capacity(start);
    let mut after: Vec<[f32; 4]> = vec![];
    let put = |skins: &Vec<Vec<Mat4>>, after: &mut Vec<[f32; 4]>| {
        let place = start + after.len();
        skins.iter().flatten().for_each(|m| after.extend(rows(m)));
        place as f32
    };
    for (i, item) in items.iter().enumerate() {
        let was = before.get(i).and_then(|b| b.as_ref());
        let place = item.joints.as_ref().map_or(-1.0, |now| put(now, &mut after));
        // (another model has other joints)
        let alike = |old: &&Arc<Vec<Vec<Mat4>>>| item.joints.as_ref().is_some_and(|now| now.iter().map(Vec::len).eq(old.iter().map(Vec::len)));
        let same_model = was.and_then(|was| was.joints.as_ref()).filter(alike);
        let old_place = same_model.map_or(place, |old| put(old, &mut after));
        let morphs = match same_model {
            Some(_) => [&item.morphs, &was.expect("just looked at").morphs],
            None => [&item.morphs; 2],
        };
        let table = bends(&item.mesh, morphs, start, &mut after);
        out.extend(rows(&item.model));
        let c = item.color;
        // (which one it is, from 1, for the decals painted only on it; 0: it takes none)
        out.push([place, old_place, if item.decals { i as f32 + 1.0 } else { 0.0 }, table]);
        out.push([c[0], c[1], c[2], item.shininess.clamp(0.0, 1.0)]);
        out.extend(rows(&was.map_or(item.model, |was| was.model)));
    }
    out.append(&mut after);
    out
}

/// Says what bends a copy of a model with morphs of these weights, now and in the last picture. First,
/// for each part, where its bends begin and how many they are, for now and for then; and after that the
/// bends: where their moves are among the ones of the part, the first corner, how many, and how much
/// they count. Returns where it is (see `bend` in the shaders), or -1 if nothing bends it.
fn bends(mesh: &MeshRef, morphs: [&Option<Arc<Vec<f32>>>; 2], start: usize, out: &mut Vec<[f32; 4]>) -> f32 {
    let MeshRef::Model(m) = mesh else { return -1.0 };
    if morphs == [&None; 2] {
        return -1.0;
    }
    let table = out.len();
    out.resize(table + m.subs.len(), [0.0; 4]);
    for (part, s) in m.subs.iter().enumerate() {
        for (when, weights) in morphs.iter().enumerate() {
            let first = out.len();
            let mut moves = 0;
            for b in &s.bends {
                let place = moves;
                moves += b.moves.len();
                let share = weights.as_ref().and_then(|w| w.get(b.morph)).map_or(0.0, |w| b.stage.share(*w));
                // (less than this no one sees)
                if share.abs() > 5e-4 && moves <= MOST_MOVES {
                    out.push([place as f32 * 2.0, b.first as f32, b.moves.len() as f32, share]);
                }
            }
            out[table + part][when * 2] = (start + first) as f32;
            out[table + part][when * 2 + 1] = (out.len() - first) as f32;
        }
    }
    (start + table) as f32
}

/// The three rows that say something in the matrix of a movement.
fn rows(m: &Mat4) -> [[f32; 4]; 3] {
    let t = m.transpose();
    [t.x_axis, t.y_axis, t.z_axis].map(|r| r.to_array())
}
