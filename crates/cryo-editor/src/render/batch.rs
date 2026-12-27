//! Copies of the same mesh are drawn together, by one call for each of its materials. Here what a
//! frame shows is sorted into groups, and each view (the camera, the sun, a lamp) gets the list of
//! the copies it sees.

use super::{DrawItem, MeshRef, RenderFrame};
use crate::scene::Shape;
use glam::{Mat4, Vec3};
use std::collections::HashMap;

/// What copies share to be drawn by the same call.
#[derive(PartialEq, Eq, Hash)]
struct Look {
    mesh: Mesh,
    texture: Option<u64>,
    unlit: bool,
    mirrored: bool,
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
            };
            let place = *places.entry(look).or_insert(order.len());
            if place == order.len() {
                order.push(vec![]);
            }
            order[place].push(i);
        }
        Groups { order }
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

/// A number that tells apart the shadow of a thing: it changes when the thing moves, turns, bends
/// or takes another shape. Adding up the marks of several things tells apart what they cast together.
pub fn mark(item: &DrawItem) -> u64 {
    let mut mark = match &item.mesh {
        MeshRef::Shape(s) => *s as u64,
        MeshRef::Model(m) => (m.id << 20) ^ m.version.rotate_left(40) ^ (1 << 63),
    };
    let mut mix = |n: u64| mark = (mark.rotate_left(5) ^ n).wrapping_mul(0x517c_c1b7_2722_0a95);
    mix(item.texture.as_ref().map_or(0, |t| t.id));
    item.model.to_cols_array().iter().for_each(|n| mix(n.to_bits() as u64));
    for joint in item.joints.iter().flat_map(|skins| skins.iter().flatten()) {
        joint.to_cols_array().iter().for_each(|n| mix(n.to_bits() as u64));
    }
    mark
}

/// How many groups of four numbers describe a copy (see `Copy` in the shaders).
const COPY: usize = 8;

/// The numbers that the shaders read about each copy, in the order of the frame's list, followed by
/// the joints of the ones that a skeleton moves.
pub fn describe(f: &RenderFrame) -> Vec<[f32; 4]> {
    let items = &f.items;
    let mut out = Vec::with_capacity(items.len() * COPY);
    let mut joints: Vec<[f32; 4]> = vec![];
    for item in items {
        let place = match &item.joints {
            Some(skins) => {
                let place = items.len() * COPY + joints.len();
                skins.iter().flatten().for_each(|m| joints.extend(rows(m)));
                place as f32
            }
            None => -1.0,
        };
        out.extend(rows(&item.model));
        let c = item.color;
        // only the lamps whose light can reach this object are shaded for it
        // (the soft fill around a lamp goes a little farther than its light)
        let reaches = |l: &super::LocalLight| item.center.distance_squared(l.pos) < (l.range * 1.4 + item.radius).powi(2);
        let lamps = f.locals.iter().take(super::MAX_POINT).enumerate().filter(|(_, l)| reaches(l)).fold(0, |m, (i, _)| m | 1 << i);
        out.push([place, 0.0, lamps as f32, 0.0]);
        out.push([c[0], c[1], c[2], item.shininess.clamp(0.0, 1.0)]);
        out.extend(rows(&item.model));
    }
    out.append(&mut joints);
    out
}

/// The three rows that say something in the matrix of a movement.
fn rows(m: &Mat4) -> [[f32; 4]; 3] {
    let t = m.transpose();
    [t.x_axis, t.y_axis, t.z_axis].map(|r| r.to_array())
}
