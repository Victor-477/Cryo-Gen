//! Simple, stable physics: gravity, oriented boxes (with rotation) and spheres.
//!
//! Works in world space, so parented entities also collide correctly.
//! Bodies marked "can rotate" also spin, roll and tip over; static bodies may use the
//! triangles of their model as the collider.

use crate::scene::{BodyKind, ColliderShape, Entity, Scene};
use crate::terrain::Heightfield;
use glam::{Mat3, Mat4, Quat, Vec3};
use std::sync::Arc;

#[derive(Clone)]
enum Col {
    Box { half: Vec3 },
    Sphere { r: f32 },
    Mesh(Arc<WorldMesh>),
    /// A terrain's height field, with the terrain's world matrix and its inverse.
    Height { field: Arc<Heightfield>, world: Mat4, inv: Mat4 },
    /// The trunks of what grows on that terrain.
    Trunks { field: Arc<Heightfield>, world: Mat4, inv: Mat4 },
}

/// The triangles of a collider in world space, and the box they fit in.
struct WorldMesh {
    tris: Vec<[Vec3; 3]>,
    lo: Vec3,
    hi: Vec3,
}

pub type Tris = Vec<[Vec3; 3]>;

thread_local! {
    /// The last world-space triangles of each entity: what does not move is not worked out again
    /// for every ray and every step.
    static MESHES: std::cell::RefCell<std::collections::HashMap<u64, (std::sync::Weak<Tris>, Mat4, Arc<WorldMesh>)>> = Default::default();
}

fn world_mesh(id: u64, tris: &Arc<Tris>, world: Mat4) -> Arc<WorldMesh> {
    MESHES.with(|cache| {
        let mut cache = cache.borrow_mut();
        if let Some((of, at, mesh)) = cache.get(&id) {
            if *at == world && std::ptr::eq(of.as_ptr(), Arc::as_ptr(tris)) {
                return mesh.clone();
            }
        }
        let moved: Tris = tris.iter().map(|t| t.map(|v| world.transform_point3(v))).collect();
        let points = || moved.iter().flatten().copied();
        let mesh = Arc::new(WorldMesh {
            lo: points().fold(Vec3::INFINITY, Vec3::min),
            hi: points().fold(Vec3::NEG_INFINITY, Vec3::max),
            tris: moved,
        });
        // (models that are gone are forgotten)
        cache.retain(|_, (of, _, _)| of.strong_count() > 0);
        cache.insert(id, (Arc::downgrade(tris), world, mesh.clone()));
        mesh
    })
}

struct Body {
    idx: usize,
    id: u64,
    /// Collider centre in world space.
    pos: Vec3,
    rot: Quat,
    /// The box is aligned with the world axes (fast, more stable path).
    aligned: bool,
    col: Col,
    dynamic: bool,
    trigger: bool,
    spin: bool,
    /// Converts a world-space displacement into the parent's space.
    parent_inv: Mat4,
}

/// The middle and half the size of what an entity collides with, in its own space.
pub fn collider_box(e: &Entity) -> (Vec3, Vec3) {
    e.mesh.as_ref().map_or((Vec3::ZERO, Vec3::splat(0.5)), |m| m.local_bounds())
}

fn gather(scene: &Scene) -> Vec<Body> {
    scene
        .entities
        .iter()
        .enumerate()
        .flat_map(|(idx, e)| {
            let body = body_of(scene, idx, e);
            let trunks = body.as_ref().and_then(Body::trunks);
            [body, trunks].into_iter().flatten()
        })
        .collect()
}

fn body_of(scene: &Scene, idx: usize, e: &Entity) -> Option<Body> {
    let p = e.physics.as_ref().filter(|p| !p.fallen)?;
    if !scene.is_visible(e.id) {
        return None;
    }
    let world = scene.world_matrix(e.id);
    let world_inv = crate::scene::inverse_of(world)?;
    let (scale, rot, _) = world.to_scale_rotation_translation();
    let (center, base) = collider_box(e);
    let half = base * scale.abs();
    let col = match (p.collider, &p.mesh) {
        (ColliderShape::Sphere, _) => Col::Sphere { r: half.max_element() },
        (ColliderShape::Mesh, _) if p.kind == BodyKind::Static && p.terrain.is_some() => {
            Col::Height { field: p.terrain.clone().unwrap(), world, inv: world_inv }
        }
        (ColliderShape::Mesh, Some(tris)) if p.kind == BodyKind::Static => Col::Mesh(world_mesh(e.id, tris, world)),
        _ => Col::Box { half },
    };
    Some(Body {
        idx,
        id: e.id,
        pos: world.transform_point3(center),
        rot,
        aligned: rot.abs_diff_eq(Quat::IDENTITY, 1e-4) || rot.abs_diff_eq(-Quat::IDENTITY, 1e-4),
        col,
        dynamic: p.kind == BodyKind::Dynamic,
        trigger: p.is_trigger,
        spin: p.can_rotate && p.kind == BodyKind::Dynamic && !p.is_trigger,
        parent_inv: scene.parent_inverse(e.id)?,
    })
}

impl Body {
    /// The trunks on a terrain, which touch things by themselves: what stands on the ground may
    /// have one beside it.
    fn trunks(&self) -> Option<Body> {
        let Col::Height { field, world, inv } = &self.col else { return None };
        let (field, world, inv) = (field.clone(), *world, *inv);
        (!field.trunks.all.is_empty()).then_some(Body { col: Col::Trunks { field, world, inv }, ..*self })
    }
}

fn sign(v: f32) -> f32 {
    if v >= 0.0 {
        1.0
    } else {
        -1.0
    }
}

/// Axis-aligned boxes.
fn aabb(d: Vec3, ha: Vec3, hb: Vec3) -> Option<(Vec3, f32)> {
    let pen = ha + hb - d.abs();
    if pen.x <= 0.0 || pen.y <= 0.0 || pen.z <= 0.0 {
        return None;
    }
    if pen.x <= pen.y && pen.x <= pen.z {
        Some((Vec3::X * sign(d.x), pen.x))
    } else if pen.y <= pen.z {
        Some((Vec3::Y * sign(d.y), pen.y))
    } else {
        Some((Vec3::Z * sign(d.z), pen.z))
    }
}

/// Oriented boxes: separating axis theorem (15 axes).
fn obb(a: &Body, ha: Vec3, b: &Body, hb: Vec3) -> Option<(Vec3, f32)> {
    let ma = Mat3::from_quat(a.rot);
    let mb = Mat3::from_quat(b.rot);
    let ax = [ma.x_axis, ma.y_axis, ma.z_axis];
    let bx = [mb.x_axis, mb.y_axis, mb.z_axis];
    let d = a.pos - b.pos;
    let mut best: Option<(Vec3, f32, f32)> = None;
    let mut test = |axis: Vec3, penalty: f32| -> bool {
        let len = axis.length();
        if len < 1e-5 {
            return true; // parallel axes: already covered by the face axes
        }
        let l = axis / len;
        let ra = ha.x * ax[0].dot(l).abs() + ha.y * ax[1].dot(l).abs() + ha.z * ax[2].dot(l).abs();
        let rb = hb.x * bx[0].dot(l).abs() + hb.y * bx[1].dot(l).abs() + hb.z * bx[2].dot(l).abs();
        let dist = d.dot(l);
        let overlap = ra + rb - dist.abs();
        if overlap <= 0.0 {
            return false;
        }
        // slight preference for face axes (more stable contacts), without inflating push-out depth
        let score = overlap * penalty;
        if best.map(|(_, _, s)| score < s).unwrap_or(true) {
            best = Some((l * sign(dist), overlap, score));
        }
        true
    };
    for i in 0..3 {
        if !test(ax[i], 1.0) || !test(bx[i], 1.0) {
            return None;
        }
    }
    for i in 0..3 {
        for j in 0..3 {
            if !test(ax[i].cross(bx[j]), 1.05) {
                return None;
            }
        }
    }
    best.map(|(n, depth, _)| (n, depth))
}

/// Returns (normal pointing from B to A, depth) if they overlap.
fn overlap(a: &Body, b: &Body) -> Option<(Vec3, f32)> {
    match (&a.col, &b.col) {
        (Col::Mesh(_) | Col::Height { .. } | Col::Trunks { .. }, Col::Mesh(_) | Col::Height { .. } | Col::Trunks { .. }) => None,
        (Col::Height { field, world, inv }, _) => height_overlap(field, world, inv, b).map(|(n, d)| (-n, d)),
        (_, Col::Height { field, world, inv }) => height_overlap(field, world, inv, a),
        (Col::Trunks { field, world, inv }, _) => trunk_overlap(field, world, inv, b).map(|(n, d)| (-n, d)),
        (_, Col::Trunks { field, world, inv }) => trunk_overlap(field, world, inv, a),
        (Col::Mesh(mesh), _) => mesh_overlap(mesh, b).map(|(n, d)| (-n, d)),
        (_, Col::Mesh(mesh)) => mesh_overlap(mesh, a),
        (Col::Box { half: ha }, Col::Box { half: hb }) => {
            let (ha, hb) = (*ha, *hb);
            if a.aligned && b.aligned {
                aabb(a.pos - b.pos, ha, hb)
            } else {
                obb(a, ha, b, hb)
            }
        }
        (Col::Sphere { r: ra }, Col::Sphere { r: rb }) => {
            let d = a.pos - b.pos;
            let dist = d.length();
            let pen = ra + rb - dist;
            if pen <= 0.0 {
                return None;
            }
            let n = if dist > 1e-6 { d / dist } else { Vec3::Y };
            Some((n, pen))
        }
        (Col::Sphere { r }, Col::Box { half }) => sphere_box(a.pos, *r, b, *half),
        (Col::Box { half }, Col::Sphere { r }) => sphere_box(b.pos, *r, a, *half).map(|(n, p)| (-n, p)),
    }
}

/// Gives Mesh colliders that have no shape yet their model's triangles, or the height field
/// of a terrain. The editor does this from its asset cache; this is for games started
/// without it (tests, tools).
pub fn fill_missing_colliders(scene: &mut Scene, project_dir: &std::path::Path) {
    let mut fields: std::collections::HashMap<String, Option<Arc<Heightfield>>> = Default::default();
    for e in &mut scene.entities {
        let (Some(p), Some(m)) = (&mut e.physics, &e.mesh) else { continue };
        if p.collider != ColliderShape::Mesh || p.mesh.is_some() || p.terrain.is_some() {
            continue;
        }
        let Some(rel) = &m.model else { continue };
        let path = project_dir.join(rel);
        if rel.ends_with(".terrain") {
            p.terrain = fields.entry(rel.clone()).or_insert_with(|| crate::terrain::load_field(&path).ok().map(Arc::new)).clone();
        } else if let Ok(model) = crate::assets::load_model(&path) {
            let mut tris = vec![];
            for s in &model.subs {
                let v = |i: u32| Vec3::new(s.vertices[i as usize * 8], s.vertices[i as usize * 8 + 1], s.vertices[i as usize * 8 + 2]);
                for t in s.indices.chunks_exact(3) {
                    tris.push([v(t[0]), v(t[1]), v(t[2])]);
                }
            }
            if tris.len() <= 60_000 {
                p.mesh = Some(Arc::new(tris));
            }
        }
    }
}

/// Contact between a terrain and a box or sphere: the ground's tangent plane under the body.
/// The normal points from the ground towards the body.
fn height_overlap(field: &Heightfield, world: &Mat4, inv: &Mat4, body: &Body) -> Option<(Vec3, f32)> {
    let q = inv.transform_point3(body.pos);
    if !field.covers(q.x, q.z) {
        return None;
    }
    let h = field.height(q.x, q.z);
    let ground = world.transform_point3(Vec3::new(q.x, h, q.z));
    let n = (Mat3::from_mat4(*inv).transpose() * field.normal(q.x, q.z)).normalize_or(Vec3::Y);
    let extent = match &body.col {
        Col::Sphere { r } => *r,
        Col::Box { half } => {
            let r = Mat3::from_quat(body.rot);
            (0..3).map(|i| r.col(i).dot(n).abs() * half[i]).sum()
        }
        _ => return None,
    };
    // anything under the ground is pushed back up, however deep it went
    let pen = extent - (body.pos - ground).dot(n);
    (pen > 0.0).then_some((n, pen))
}

/// Deepest contact between the trunks on a terrain and a box or sphere. The normal points from the
/// trunk towards the body.
fn trunk_overlap(field: &Heightfield, world: &Mat4, inv: &Mat4, body: &Body) -> Option<(Vec3, f32)> {
    let inverse = body.rot.inverse();
    let (reach, half) = match &body.col {
        Col::Sphere { r } => (*r, Vec3::splat(*r)),
        Col::Box { half } => (half.length(), *half),
        _ => return None,
    };
    let round = matches!(body.col, Col::Sphere { .. });
    let (q, scale) = (inv.transform_point3(body.pos), inv.x_axis.truncate().length());
    let mut best: Option<(Vec3, f32)> = None;
    for t in field.trunks.around(q.x, q.z, reach * scale) {
        let (foot, top) = (world.transform_point3(t.foot), world.transform_point3(t.foot + Vec3::Y * t.tall));
        let radius = t.radius / scale.max(1e-6);
        // the point of its middle that is nearest to the body, and the point of the body nearest to it
        let up = (top - foot).normalize_or(Vec3::Y);
        let along = (body.pos - foot).dot(up).clamp(0.0, foot.distance(top));
        let middle = foot + up * along;
        let local = inverse * (middle - body.pos);
        let near = if round { Vec3::ZERO } else { body.rot * local.clamp(-half, half) };
        let way = body.pos + near - middle;
        let flat = way - up * way.dot(up);
        let (away, room) = (flat.length(), if round { reach + radius } else { radius });
        let mut hit = if away > 1e-4 {
            (flat / away, room - away)
        } else {
            // the middle of the trunk is inside of the box: out through its nearest side
            let sides = [Vec3::X, Vec3::Z].map(|a| (body.rot * a, a.dot(half) - a.dot(local).abs(), a.dot(local)));
            let (axis, deep, side) = if sides[0].1 < sides[1].1 { sides[0] } else { sides[1] };
            (axis * -sign(side), deep + radius)
        };
        // what lands on its top stands there
        let low = match &body.col {
            Col::Sphere { r } => *r,
            _ => (0..3).map(|i| Mat3::from_quat(body.rot).col(i).dot(up).abs() * half[i]).sum(),
        };
        let above = (body.pos - foot).dot(up) - low;
        let sunk = foot.distance(top) - above;
        if sunk <= 0.0 || (body.pos - foot).dot(up) + low <= 0.0 {
            continue;
        }
        if sunk < hit.1 {
            hit = (up, sunk);
        }
        if hit.1 > 0.0 && best.is_none_or(|b| hit.1 > b.1) {
            best = Some(hit);
        }
    }
    best
}

/// Deepest contact between a triangle mesh and a box or sphere.
/// The normal points from the mesh towards the body.
fn mesh_overlap(mesh: &WorldMesh, body: &Body) -> Option<(Vec3, f32)> {
    let reach = match &body.col {
        Col::Sphere { r } => *r,
        Col::Box { half } => half.length(),
        Col::Mesh(_) | Col::Height { .. } | Col::Trunks { .. } => return None,
    };
    let (lo, hi) = (body.pos - Vec3::splat(reach), body.pos + Vec3::splat(reach));
    if mesh.lo.cmpgt(hi).any() || mesh.hi.cmplt(lo).any() {
        return None;
    }
    let inv = body.rot.inverse();
    let mut best: Option<(Vec3, f32)> = None;
    for t in &mesh.tris {
        let (tmin, tmax) = (t[0].min(t[1]).min(t[2]), t[0].max(t[1]).max(t[2]));
        if tmin.cmpgt(hi).any() || tmax.cmplt(lo).any() {
            continue;
        }
        let hit = match &body.col {
            Col::Sphere { r } => sphere_triangle(body.pos, *r, t),
            Col::Box { half } => {
                let local = t.map(|v| inv * (v - body.pos));
                box_triangle(*half, &local).map(|(n, d)| (body.rot * n, d))
            }
            Col::Mesh(_) | Col::Height { .. } | Col::Trunks { .. } => None,
        };
        if let Some((n, d)) = hit {
            if best.map(|(_, bd)| d > bd).unwrap_or(true) {
                best = Some((n, d));
            }
        }
    }
    best
}

fn sphere_triangle(c: Vec3, r: f32, t: &[Vec3; 3]) -> Option<(Vec3, f32)> {
    let p = closest_on_triangle(c, t);
    let d = c - p;
    let dist = d.length();
    if dist >= r {
        return None;
    }
    let n = if dist > 1e-5 { d / dist } else { (t[1] - t[0]).cross(t[2] - t[0]).normalize_or(Vec3::Y) };
    Some((n, r - dist))
}

/// Closest point of a triangle to `p` (Ericson, Real-Time Collision Detection).
fn closest_on_triangle(p: Vec3, t: &[Vec3; 3]) -> Vec3 {
    let (a, b, c) = (t[0], t[1], t[2]);
    let (ab, ac, ap) = (b - a, c - a, p - a);
    let (d1, d2) = (ab.dot(ap), ac.dot(ap));
    if d1 <= 0.0 && d2 <= 0.0 {
        return a;
    }
    let bp = p - b;
    let (d3, d4) = (ab.dot(bp), ac.dot(bp));
    if d3 >= 0.0 && d4 <= d3 {
        return b;
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        return a + ab * (d1 / (d1 - d3));
    }
    let cp = p - c;
    let (d5, d6) = (ab.dot(cp), ac.dot(cp));
    if d6 >= 0.0 && d5 <= d6 {
        return c;
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        return a + ac * (d2 / (d2 - d6));
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
        return b + (c - b) * ((d4 - d3) / ((d4 - d3) + (d5 - d6)));
    }
    let denom = 1.0 / (va + vb + vc);
    a + ab * (vb * denom) + ac * (vc * denom)
}

/// Box centred at the origin against a triangle given in the box's space (separating axes).
/// Returns the direction that moves the box out, and how far.
fn box_triangle(half: Vec3, t: &[Vec3; 3]) -> Option<(Vec3, f32)> {
    let edges = [t[1] - t[0], t[2] - t[1], t[0] - t[2]];
    let axes = [
        edges[0].cross(edges[1]),
        Vec3::X,
        Vec3::Y,
        Vec3::Z,
        Vec3::X.cross(edges[0]),
        Vec3::Y.cross(edges[0]),
        Vec3::Z.cross(edges[0]),
        Vec3::X.cross(edges[1]),
        Vec3::Y.cross(edges[1]),
        Vec3::Z.cross(edges[1]),
        Vec3::X.cross(edges[2]),
        Vec3::Y.cross(edges[2]),
        Vec3::Z.cross(edges[2]),
    ];
    let mut best: Option<(Vec3, f32, f32)> = None;
    for (i, axis) in axes.into_iter().enumerate() {
        let len = axis.length();
        if len < 1e-6 {
            continue;
        }
        let l = axis / len;
        let p = [t[0].dot(l), t[1].dot(l), t[2].dot(l)];
        let (tmin, tmax) = (p[0].min(p[1]).min(p[2]), p[0].max(p[1]).max(p[2]));
        let r = half.dot(l.abs());
        if tmin > r || tmax < -r {
            return None;
        }
        // the triangle sits on one side of the box centre: leave through the other
        let (dir, depth) = if tmin + tmax > 0.0 { (-l, r - tmin) } else { (l, tmax + r) };
        // slight preference for the triangle's own face (i == 0), without inflating penetration depth
        let weight = if i == 0 { 1.0 } else { 1.05 };
        let score = depth * weight;
        if best.map(|(_, _, s)| score < s).unwrap_or(true) {
            best = Some((dir, depth, score));
        }
    }
    best.map(|(dir, depth, _)| (dir, depth))
}

/// Where a body touches something that pushes it along `normal`.
fn support_point(b: &Body, normal: Vec3) -> Vec3 {
    match &b.col {
        Col::Sphere { r } => b.pos - normal * *r,
        Col::Box { half } => {
            let mut corners = [(0.0f32, Vec3::ZERO); 8];
            for (i, c) in corners.iter_mut().enumerate() {
                let s = Vec3::new(
                    if i & 1 == 0 { -1.0 } else { 1.0 },
                    if i & 2 == 0 { -1.0 } else { 1.0 },
                    if i & 4 == 0 { -1.0 } else { 1.0 },
                );
                let p = b.pos + b.rot * (s * *half);
                *c = (p.dot(normal), p);
            }
            let lowest = corners.iter().map(|c| c.0).fold(f32::INFINITY, f32::min);
            let eps = 0.02 * half.max_element().max(0.05);
            let (mut sum, mut n) = (Vec3::ZERO, 0.0);
            for (d, p) in corners {
                if d - lowest <= eps {
                    sum += p;
                    n += 1.0;
                }
            }
            sum / n
        }
        Col::Mesh(_) | Col::Height { .. } | Col::Trunks { .. } => b.pos,
    }
}

/// Inverse inertia of a body of mass 1, in world space.
fn inverse_inertia(b: &Body) -> Mat3 {
    let local = match &b.col {
        Col::Sphere { r } => Vec3::splat(0.4 * r * r),
        Col::Box { half } => {
            let s = *half * 2.0;
            Vec3::new(s.y * s.y + s.z * s.z, s.x * s.x + s.z * s.z, s.x * s.x + s.y * s.y) / 12.0
        }
        Col::Mesh(_) | Col::Height { .. } | Col::Trunks { .. } => Vec3::ONE,
    };
    let r = Mat3::from_quat(b.rot);
    r * Mat3::from_diagonal(Vec3::ONE / local.max(Vec3::splat(1e-5))) * r.transpose()
}

/// Collision response for a body that can rotate: an impulse at the contact point changes
/// both its velocity and its spin. `other_v` is the velocity of what it hit.
fn spin_response(
    b: &Body,
    v: &mut Vec3,
    w: &mut Vec3,
    normal: Vec3,
    other_v: Vec3,
    bounce: f32,
    friction: f32,
) {
    let r = support_point(b, normal) - b.pos;
    let inv = inverse_inertia(b);
    let vp = *v + w.cross(r) - other_v;
    let vn = vp.dot(normal);
    if vn >= 0.0 {
        return;
    }
    let restitution = if vn.abs() > 1.0 { bounce } else { 0.0 };
    let k = 1.0 + normal.dot((inv * r.cross(normal)).cross(r));
    let jn = -(1.0 + restitution) * vn / k.max(1e-4);
    *v += normal * jn;
    *w += inv * r.cross(normal * jn);
    // friction acts against the sliding of the contact point; it is what makes things roll
    let vp = *v + w.cross(r) - other_v;
    let vt = vp - normal * vp.dot(normal);
    let speed = vt.length();
    if speed > 1e-4 {
        let t = vt / speed;
        let kt = 1.0 + t.dot((inv * r.cross(t)).cross(r));
        let jt = (speed / kt.max(1e-4)).min(friction * jn);
        *v -= t * jt;
        *w -= inv * r.cross(t * jt);
    }
}

/// Normal pointing from the box to the sphere.
fn sphere_box(sp: Vec3, r: f32, bx: &Body, half: Vec3) -> Option<(Vec3, f32)> {
    // works in the box's local space
    let inv = bx.rot.inverse();
    let local = inv * (sp - bx.pos);
    let closest = local.clamp(-half, half);
    let d = local - closest;
    let dist = d.length();
    if dist > 1e-6 {
        if dist >= r {
            return None;
        }
        Some((bx.rot * (d / dist), r - dist))
    } else {
        // sphere centre inside the box: exit through the nearest side
        let pen = half - local.abs();
        let (n, depth) = if pen.x <= pen.y && pen.x <= pen.z {
            (Vec3::X * sign(local.x), pen.x + r)
        } else if pen.y <= pen.z {
            (Vec3::Y * sign(local.y), pen.y + r)
        } else {
            (Vec3::Z * sign(local.z), pen.z + r)
        };
        Some((bx.rot * n, depth))
    }
}

/// What a body stands on. When it moves between two steps (by a script, a cutscene, the object it is
/// inside of or something under it), the body goes along.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ground {
    pub id: u64,
    /// Where it was in the last step.
    place: Vec3,
    turn: Quat,
    /// Where the body was.
    body: Vec3,
    /// How fast it took the body along (not known in its first step on it).
    pub speed: Option<Vec3>,
}

/// Farther than this in one step, things were put elsewhere and did not move there.
const JUMP: f32 = 2.0;

impl Ground {
    fn new(scene: &Scene, id: u64, body: Vec3, speed: Option<Vec3>) -> Ground {
        let (_, turn, place) = scene.world_matrix(id).to_scale_rotation_translation();
        Ground { id, place, turn, body, speed }
    }

    /// How it takes along something with its feet at `feet`: how far, and how much it turns it
    /// around the vertical.
    fn way(&self, scene: &Scene, feet: Vec3) -> Option<(Vec3, f32)> {
        scene.get(self.id)?.physics.as_ref().filter(|p| p.carries)?;
        let (_, turn, place) = scene.world_matrix(self.id).to_scale_rotation_translation();
        if (turn, place) == (self.turn, self.place) {
            return Some((Vec3::ZERO, 0.0));
        }
        let turned = turn * self.turn.inverse();
        let way = place + turned * (feet - self.place) - feet;
        (way.length() < JUMP).then(|| (way, 2.0 * turned.y.atan2(turned.w)))
    }
}

/// Along the ground only: what jumps from a lift does not go higher because it was rising.
fn level(v: Vec3) -> Vec3 {
    Vec3::new(v.x, 0.0, v.z)
}

/// Where the body of an entity starts at the bottom.
fn feet(scene: &Scene, e: &Entity) -> Option<Vec3> {
    let p = e.physics.as_ref()?;
    let world = scene.world_matrix(e.id);
    let (scale, rot, _) = world.to_scale_rotation_translation();
    let (center, base) = collider_box(e);
    let half = base * scale.abs();
    let reach = match p.collider {
        ColliderShape::Sphere => half.max_element(),
        _ => (0..3).map(|i| (rot * Vec3::AXES[i]).y.abs() * half[i]).sum(),
    };
    Some(world.transform_point3(center) - Vec3::Y * reach)
}

/// How the ground takes a body along in this step. From then on the speed of the body is the one it
/// has over that ground. Who lands does not slip: whoever came straight down stands still there, and
/// so does who jumped from it and still has its speed.
pub fn ride(scene: &mut Scene, id: u64, dt: f32) -> (Vec3, f32) {
    let still = (Vec3::ZERO, 0.0);
    let Some(e) = scene.get(id) else { return still };
    let Some(ground) = e.physics.as_ref().and_then(|p| p.ground) else { return still };
    let here = scene.world_matrix(id).w_axis.truncate();
    let way = feet(scene, e).filter(|_| here.distance(ground.body) < JUMP).and_then(|feet| ground.way(scene, feet));
    let Some(p) = scene.get_mut(id).and_then(|e| e.physics.as_mut()) else { return still };
    let Some((way, yaw)) = way else {
        p.ground = None;
        return still;
    };
    let speed = way / dt;
    let over = level(p.velocity - speed);
    if ground.speed.is_none() && over.length() < level(p.velocity).length() {
        p.velocity -= level(speed);
    }
    p.ground = Some(Ground { speed: Some(speed), ..ground });
    (way, yaw)
}

/// Writes down what a body stands on at the end of a step. What it leaves goes on giving it the
/// speed it had: who jumps from a platform lands on the same spot of it.
pub fn stand(scene: &mut Scene, id: u64, on: Option<u64>) {
    let Some(before) = scene.get(id).and_then(|e| e.physics.as_ref()).map(|p| p.ground) else { return };
    if before.is_none() && on.is_none() {
        return;
    }
    let here = scene.world_matrix(id).w_axis.truncate();
    let same = before.filter(|g| Some(g.id) == on);
    let ground = on.map(|on| Ground::new(scene, on, here, same.and_then(|g| g.speed)));
    let Some(p) = scene.get_mut(id).and_then(|e| e.physics.as_mut()) else { return };
    if let (Some(left), None) = (before.and_then(|g| g.speed), same) {
        p.velocity += level(left);
    }
    p.ground = ground;
}

/// Takes along what stands on things that moved since the last step, from the bottom up: what
/// stands on something that is taken along goes too.
fn carry(scene: &mut Scene, dt: f32) {
    let mut riders: Vec<(f32, u64)> = scene
        .entities
        .iter()
        .filter(|e| e.physics.as_ref().is_some_and(|p| p.kind == BodyKind::Dynamic && p.ground.is_some()))
        .map(|e| (scene.world_matrix(e.id).w_axis.y, e.id))
        .collect();
    riders.sort_by(|a, b| a.0.total_cmp(&b.0));
    for (_, id) in riders {
        let (way, yaw) = ride(scene, id, dt);
        if way == Vec3::ZERO {
            continue;
        }
        let (_, rot, pos) = scene.world_matrix(id).to_scale_rotation_translation();
        // (what cannot turn keeps the rotation that scripts give it)
        let turns = scene.get(id).and_then(|e| e.physics.as_ref()).is_some_and(|p| p.can_rotate);
        let rot = if turns { Quat::from_rotation_y(yaw) * rot } else { rot };
        scene.set_world_pose(id, pos + way, rot);
    }
}

/// A solid, unmoving collider in the world (what navigation is baked from).
pub enum StaticShape {
    Box { center: Vec3, rot: Quat, half: Vec3 },
    Sphere { center: Vec3, r: f32 },
    /// Triangles, in the space of their entity.
    Tris { mesh: Arc<Tris>, world: Mat4 },
    /// A terrain, and the trunks that grow on it.
    Height { field: Arc<Heightfield>, world: Mat4, inv: Mat4 },
}

/// Where a static, solid (not trigger) collider is, or `None` for what is something else.
fn still(scene: &Scene, e: &Entity) -> Option<Mat4> {
    e.physics.as_ref().filter(|p| p.kind == BodyKind::Static && !p.is_trigger && !p.fallen)?;
    scene.is_visible(e.id).then(|| scene.world_matrix(e.id))
}

/// The static, solid collider of an entity.
pub fn static_shape(scene: &Scene, e: &Entity) -> Option<StaticShape> {
    let world = still(scene, e)?;
    let inv = crate::scene::inverse_of(world)?;
    let p = e.physics.as_ref()?;
    let (scale, rot, _) = world.to_scale_rotation_translation();
    let (center, base) = collider_box(e);
    let (center, half) = (world.transform_point3(center), base * scale.abs());
    Some(match (p.collider, &p.mesh, &p.terrain) {
        (ColliderShape::Sphere, _, _) => StaticShape::Sphere { center, r: half.max_element() },
        (ColliderShape::Mesh, _, Some(field)) => StaticShape::Height { field: field.clone(), world, inv },
        (ColliderShape::Mesh, Some(mesh), _) => StaticShape::Tris { mesh: mesh.clone(), world },
        _ => StaticShape::Box { center, rot, half },
    })
}

/// A number that changes when `static_shape` does (by more than a millimetre).
pub fn static_mark(scene: &Scene, e: &Entity) -> Option<u64> {
    use std::hash::{Hash, Hasher};
    let world = still(scene, e)?;
    let p = e.physics.as_ref()?;
    let (center, base) = collider_box(e);
    let mut h = std::collections::hash_map::DefaultHasher::new();
    world.to_cols_array().into_iter().chain(center.to_array()).chain(base.to_array()).for_each(|v| ((v * 1000.0).round() as i64).hash(&mut h));
    (p.collider as u8, p.mesh.as_ref().map(|m| Arc::as_ptr(m) as usize), p.terrain.as_ref().map(|t| Arc::as_ptr(t) as usize)).hash(&mut h);
    Some(h.finish())
}

/// The first solid collider a ray meets: (entity, distance, surface normal).
/// Triggers and the `ignore` entity are skipped; so is a box the ray starts inside.
pub fn raycast(scene: &Scene, origin: Vec3, dir: Vec3, max: f32, ignore: Option<u64>) -> Option<(u64, f32, Vec3)> {
    RayWorld::new(scene).cast(origin, dir, max, ignore.as_slice())
}

/// Returns all solid hits along a ray, sorted nearest first, filtered by optional `mask` bitmask.
pub fn raycast_all(
    scene: &Scene,
    origin: Vec3,
    dir: Vec3,
    max: f32,
    ignore: Option<u64>,
    mask: u32,
) -> Vec<(u64, f32, Vec3)> {
    let d = dir.normalize_or_zero();
    if d == Vec3::ZERO {
        return vec![];
    }
    let world = RayWorld::new(scene);
    let mut hits = vec![];
    for b in &world.bodies {
        if b.trigger || ignore == Some(b.id) {
            continue;
        }
        if let Some(p) = scene.get(b.id).and_then(|e| e.physics.as_ref()) {
            if (mask & (1u32 << p.layer.min(15))) == 0 {
                continue;
            }
        }
        if let Some((t, n)) = ray_body(b, origin, d, max) {
            if t <= max {
                hits.push((b.id, t, n));
            }
        }
    }
    hits.sort_by(|a, b| a.1.total_cmp(&b.1));
    hits
}

/// Returns all solid (non-trigger) entity IDs whose collider overlaps the sphere `(center, radius)`,
/// filtered by collision layer `mask` bitmask.
pub fn overlap_sphere(
    scene: &Scene,
    center: Vec3,
    radius: f32,
    ignore: Option<u64>,
    mask: u32,
) -> Vec<u64> {
    let probe = Body {
        idx: usize::MAX,
        id: 0,
        pos: center,
        rot: Quat::IDENTITY,
        aligned: true,
        col: Col::Sphere { r: radius.max(0.001) },
        dynamic: true,
        trigger: false,
        spin: false,
        parent_inv: Mat4::IDENTITY,
    };
    let mut out = vec![];
    for b in gather(scene) {
        if b.trigger || ignore == Some(b.id) {
            continue;
        }
        if let Some(p) = scene.get(b.id).and_then(|e| e.physics.as_ref()) {
            if (mask & (1u32 << p.layer.min(15))) == 0 {
                continue;
            }
        }
        if overlap(&probe, &b).is_some() {
            out.push(b.id);
        }
    }
    out
}

fn ray_body(b: &Body, origin: Vec3, d: Vec3, max: f32) -> Option<(f32, Vec3)> {
    match &b.col {
        Col::Sphere { r } => {
            let oc = origin - b.pos;
            let half_b = oc.dot(d);
            let disc = half_b * half_b - (oc.length_squared() - r * r);
            let t = -half_b - disc.max(0.0).sqrt();
            (disc >= 0.0 && t >= 0.0).then(|| (t, (origin + d * t - b.pos).normalize_or(Vec3::Y)))
        }
        Col::Box { half } => {
            let inv = b.rot.inverse();
            let (o, dl) = (inv * (origin - b.pos), inv * d);
            let (mut t0, mut t1, mut axis) = (f32::NEG_INFINITY, f32::INFINITY, 0);
            let mut miss = false;
            for i in 0..3 {
                if dl[i].abs() < 1e-7 {
                    miss |= o[i].abs() > half[i];
                    continue;
                }
                let (a, c) = ((-half[i] - o[i]) / dl[i], (half[i] - o[i]) / dl[i]);
                let (near, far) = (a.min(c), a.max(c));
                if near > t0 {
                    t0 = near;
                    axis = i;
                }
                t1 = t1.min(far);
            }
            (!miss && t0 <= t1 && t0 >= 0.0).then(|| {
                let mut n = Vec3::ZERO;
                n[axis] = -sign(dl[axis]);
                (t0, b.rot * n)
            })
        }
        Col::Mesh(mesh) => {
            // the box around it first
            let (a, c) = ((mesh.lo - origin) / d, (mesh.hi - origin) / d);
            let (mut t0, mut t1) = (0.0f32, max);
            for i in 0..3 {
                if d[i] == 0.0 {
                    if origin[i] < mesh.lo[i] || origin[i] > mesh.hi[i] {
                        return None;
                    }
                    continue;
                }
                t0 = t0.max(a[i].min(c[i]));
                t1 = t1.min(a[i].max(c[i]));
            }
            if t0 > t1 + 1e-3 {
                return None;
            }
            let mut nearest: Option<(f32, Vec3)> = None;
            for t in &mesh.tris {
                let (e1, e2) = (t[1] - t[0], t[2] - t[0]);
                let p = d.cross(e2);
                let det = e1.dot(p);
                if det.abs() < 1e-8 {
                    continue;
                }
                let s = origin - t[0];
                let u = s.dot(p) / det;
                let q = s.cross(e1);
                let v = d.dot(q) / det;
                let dist = e2.dot(q) / det;
                if u >= 0.0 && v >= 0.0 && u + v <= 1.0 && dist >= 0.0 && nearest.map(|n| dist < n.0).unwrap_or(true) {
                    let n = e1.cross(e2).normalize_or(Vec3::Y);
                    nearest = Some((dist, if n.dot(d) > 0.0 { -n } else { n }));
                }
            }
            nearest
        }
        Col::Height { field, inv, .. } => {
            let lo = inv.transform_point3(origin);
            let ld = inv.transform_vector3(d);
            let scale = ld.length();
            if scale < 1e-7 {
                return None;
            }
            let t = field.raycast(lo, ld / scale, max * scale)? / scale;
            let lp = lo + ld * t;
            let n = (inv.transpose().transform_vector3(field.normal(lp.x, lp.z))).normalize_or(Vec3::Y);
            Some((t, n))
        }
        Col::Trunks { field, inv, .. } => {
            let (lo, ld) = (inv.transform_point3(origin), inv.transform_vector3(d));
            let scale = ld.length();
            if scale < 1e-7 {
                return None;
            }
            let (t, n) = field.trunks.raycast(lo, ld / scale, max * scale)?;
            Some((t / scale, inv.transpose().transform_vector3(n).normalize_or(Vec3::Y)))
        }
    }
}

/// The solid bodies of a scene gathered once, for many rays in the same frame
/// (feet looking for the ground).
pub struct RayWorld {
    bodies: Vec<Body>,
}

impl RayWorld {
    pub fn new(scene: &Scene) -> Self {
        RayWorld { bodies: gather(scene).into_iter().filter(|b| !b.trigger).collect() }
    }

    /// Like `raycast`, ignoring several entities.
    pub fn cast(&self, origin: Vec3, dir: Vec3, max: f32, ignore: &[u64]) -> Option<(u64, f32, Vec3)> {
        let d = dir.normalize_or_zero();
        if d == Vec3::ZERO {
            return None;
        }
        let mut best: Option<(u64, f32, Vec3)> = None;
        for b in &self.bodies {
            if b.trigger || ignore.contains(&b.id) {
                continue;
            }
            if let Some((t, n)) = ray_body(b, origin, d, max) {
                if t <= max && best.map(|h| t < h.1).unwrap_or(true) {
                    best = Some((b.id, t, n));
                }
            }
        }
        best
    }
}

/// One touch between two entities. `normal` points from `b` towards `a`.
#[derive(Clone, Copy, Debug)]
pub struct Contact {
    pub a: u64,
    pub b: u64,
    pub normal: Vec3,
}

/// Advances the simulation and returns the contacts found.
pub fn step(scene: &mut Scene, dt: f32) -> Vec<Contact> {
    let mut contacts: Vec<Contact> = vec![];
    let dt = dt.min(1.0 / 20.0);
    const SUB: usize = 3;
    let h = dt / SUB as f32;
    let gravity = scene.gravity;

    for e in &mut scene.entities {
        if let Some(p) = &mut e.physics {
            p.grounded = false;
        }
    }
    carry(scene, dt);
    let mut stands: std::collections::HashMap<u64, u64> = Default::default();

    let mut seen_contacts: std::collections::HashSet<(u64, u64)> = std::collections::HashSet::new();
    for _ in 0..SUB {
        // integration
        for e in &mut scene.entities {
            let Some(p) = &mut e.physics else { continue };
            if p.kind != BodyKind::Dynamic {
                continue;
            }
            if p.use_gravity {
                p.velocity.y += gravity * h;
            }
            let step = p.velocity * h;
            e.position += match e.parent {
                None => step,
                Some(_) => Vec3::ZERO, // applied below, converted to the parent's space
            };
        }
        let moved: Vec<(usize, Vec3)> = scene
            .entities
            .iter()
            .enumerate()
            .filter(|(_, e)| e.parent.is_some())
            .filter_map(|(i, e)| {
                let p = e.physics.as_ref()?;
                if p.kind != BodyKind::Dynamic {
                    return None;
                }
                Some((i, scene.parent_inverse(e.id)?.transform_vector3(p.velocity * h)))
            })
            .collect();
        for (i, d) in moved {
            scene.entities[i].position += d;
        }
        // spin
        let spinning: Vec<(u64, Vec3)> = scene
            .entities
            .iter_mut()
            .filter_map(|e| {
                let p = e.physics.as_mut()?;
                if !p.can_rotate || p.kind != BodyKind::Dynamic {
                    p.angular = Vec3::ZERO;
                    return None;
                }
                p.angular *= 1.0 - (0.4 * h).min(1.0); // air drag
                if p.angular.length_squared() > 60.0 * 60.0 {
                    p.angular = p.angular.normalize() * 60.0;
                }
                (p.angular.length_squared() > 1e-8).then_some((e.id, p.angular))
            })
            .collect();
        for (id, w) in spinning {
            let (_, rot, pos) = scene.world_matrix(id).to_scale_rotation_translation();
            scene.set_world_pose(id, pos, (Quat::from_scaled_axis(w * h) * rot).normalize());
        }

        // collisions: X-axis Sweep-and-Prune (SAP) broad-phase turns O(N^2) into O(N log N)
        let mut bodies = gather(scene);
        let reach: Vec<f32> = bodies
            .iter()
            .map(|b| match &b.col {
                Col::Box { half } => half.length(),
                Col::Sphere { r } => *r,
                Col::Mesh(_) | Col::Height { .. } | Col::Trunks { .. } => f32::INFINITY,
            })
            .collect();
        let mut bounded: Vec<(f32, f32, usize)> = Vec::with_capacity(bodies.len());
        let mut unbounded: Vec<usize> = vec![];
        for (idx, b) in bodies.iter().enumerate() {
            let r = reach[idx];
            if r.is_finite() {
                // Small slop keeps near-touching neighbors paired after sequential push-outs.
                let pad = r + 0.15;
                bounded.push((b.pos.x - pad, b.pos.x + pad, idx));
            } else {
                unbounded.push(idx);
            }
        }
        bounded.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));

        let mut pairs: Vec<(usize, usize)> = Vec::new();
        for a in 0..bounded.len() {
            let (_, max_x, ia) = bounded[a];
            let dyn_a = bodies[ia].dynamic;
            for b in (a + 1)..bounded.len() {
                let (min_x, _, ib) = bounded[b];
                if min_x > max_x {
                    break;
                }
                let dyn_b = bodies[ib].dynamic;
                if !dyn_a && !dyn_b {
                    continue;
                }
                let (i, j) = if dyn_a { (ia, ib) } else { (ib, ia) };
                let far = reach[i] + reach[j] + 0.3;
                if bodies[i].pos.distance_squared(bodies[j].pos) <= far * far {
                    pairs.push((i, j));
                }
            }
        }
        if !unbounded.is_empty() {
            for (i, b) in bodies.iter().enumerate() {
                if b.dynamic {
                    for &j in &unbounded {
                        pairs.push((i, j));
                    }
                }
            }
        }

        for (i, j) in pairs {
            let far = reach[i] + reach[j];
            if far.is_finite() && bodies[i].pos.distance_squared(bodies[j].pos) > far * far {
                continue;
            }
            // collision layers
            let (ei, ej) = (bodies[i].idx, bodies[j].idx);
            if let (Some(pi), Some(pj)) = (scene.entities[ei].physics.as_ref(), scene.entities[ej].physics.as_ref()) {
                if !pi.meets(pj) {
                    continue;
                }
            }
            let Some((n, depth)) = overlap(&bodies[i], &bodies[j]) else { continue };
            let pair = (bodies[i].id, bodies[j].id);
            let key = (pair.0.min(pair.1), pair.0.max(pair.1));
            if seen_contacts.insert(key) {
                contacts.push(Contact { a: pair.0, b: pair.1, normal: n });
            }
            if bodies[i].trigger || bodies[j].trigger {
                continue;
            }
            for (me, on, n) in [(i, j, n), (j, i, -n)] {
                if bodies[me].dynamic && n.y > 0.6 {
                    // (of all that it touches, what it stood on already goes first)
                    let before = scene.entities[bodies[me].idx].physics.as_ref().and_then(|p| p.ground);
                    let place = stands.entry(bodies[me].id).or_insert(bodies[on].id);
                    if before.is_some_and(|g| g.id == bodies[on].id) {
                        *place = bodies[on].id;
                    }
                }
            }
            let (wi, wj) = match (bodies[i].dynamic, bodies[j].dynamic) {
                (true, true) => (0.5, 0.5),
                (true, false) => (1.0, 0.0),
                _ => (0.0, 1.0),
            };
            let (di, dj) = (n * depth * wi, -n * depth * wj);
            bodies[i].pos += di;
            bodies[j].pos += dj;
            let (ii, ij) = (bodies[i].idx, bodies[j].idx);
            scene.entities[ii].position += bodies[i].parent_inv.transform_vector3(di);
            scene.entities[ij].position += bodies[j].parent_inv.transform_vector3(dj);

            let vi = scene.entities[ii].physics.as_ref().map(|p| p.velocity).unwrap_or_default();
            let vj = scene.entities[ij].physics.as_ref().map(|p| p.velocity).unwrap_or_default();
            let rel = (vi - vj).dot(n);
            let bounce = scene.entities[ii]
                .physics
                .as_ref()
                .map(|p| p.bounciness)
                .unwrap_or(0.0)
                .max(scene.entities[ij].physics.as_ref().map(|p| p.bounciness).unwrap_or(0.0));
            let friction = scene.entities[ii]
                .physics
                .as_ref()
                .map(|p| p.friction)
                .unwrap_or(0.5)
                .min(scene.entities[ij].physics.as_ref().map(|p| p.friction).unwrap_or(0.5));

            for (idx, w, normal, bi, other_v) in [(ii, wi, n, i, vj), (ij, wj, -n, j, vi)] {
                if w == 0.0 {
                    continue;
                }
                let Some(p) = scene.entities[idx].physics.as_mut() else { continue };
                if bodies[bi].spin {
                    let (mut v, mut spin) = (p.velocity, p.angular);
                    spin_response(&bodies[bi], &mut v, &mut spin, normal, other_v, bounce, friction);
                    // lying still on something: stop the last tremble
                    if normal.y > 0.6 {
                        p.grounded = true;
                        if spin.length_squared() < 0.02 && v.length_squared() < 0.02 {
                            spin = Vec3::ZERO;
                        } else {
                            spin *= 1.0 - (2.0 * h).min(1.0);
                        }
                    }
                    p.velocity = v;
                    p.angular = spin;
                    continue;
                }
                if rel < 0.0 {
                    // removes the approach velocity (with optional bounce)
                    let vn = p.velocity.dot(normal);
                    let restitution = if vn.abs() > 1.0 { bounce } else { 0.0 };
                    if vn < 0.0 {
                        p.velocity -= normal * vn * (1.0 + restitution);
                    }
                }
                if normal.y > 0.6 {
                    p.grounded = true;
                    // ground friction
                    let k = (1.0 - friction * 6.0 * h).clamp(0.0, 1.0);
                    p.velocity.x *= k;
                    p.velocity.z *= k;
                }
            }
        }
    }
    let movers: Vec<u64> = scene.entities.iter().filter(|e| e.physics.as_ref().is_some_and(|p| p.kind == BodyKind::Dynamic)).map(|e| e.id).collect();
    for id in movers {
        stand(scene, id, stands.get(&id).copied());
    }
    contacts
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::{Physics, Shape};

    /// A platform 6 m wide, with its top at the height 0, and someone one metre away from its middle.
    struct Ride {
        s: Scene,
        rapier: Option<crate::physics_rapier::RapierWorld>,
        platform: u64,
        rider: u64,
    }

    impl Ride {
        /// One with each physics.
        fn both() -> [Ride; 2] {
            [false, true].map(|rapier| {
                let mut s = Scene::empty();
                let mut body = |shape, at, scale, kind| {
                    let id = s.add_mesh(shape);
                    let e = s.get_mut(id).unwrap();
                    (e.position, e.scale, e.physics) = (at, scale, Some(Physics::new(kind, ColliderShape::Box)));
                    id
                };
                let platform = body(Shape::Cube, Vec3::new(0.0, -0.25, 0.0), Vec3::new(6.0, 0.5, 6.0), BodyKind::Static);
                let rider = body(Shape::Capsule, Vec3::new(1.0, 1.0, 0.0), Vec3::ONE, BodyKind::Dynamic);
                s.get_mut(rider).unwrap().physics.as_mut().unwrap().character = true;
                let mut r = Ride { s, rapier: rapier.then(Default::default), platform, rider };
                r.steps(60, |_, _| {});
                assert!(r.body().grounded && r.body().ground.unwrap().id == platform);
                r
            })
        }

        /// Steps of 1/60 s, before each of which `change` gets the platform and the time.
        fn steps(&mut self, count: usize, change: impl Fn(&mut Entity, f32)) {
            for i in 1..=count {
                change(self.s.get_mut(self.platform).unwrap(), i as f32 / 60.0);
                match &mut self.rapier {
                    Some(w) => w.step(&mut self.s, 1.0 / 60.0),
                    None => step(&mut self.s, 1.0 / 60.0),
                };
            }
        }

        fn body(&mut self) -> &mut Physics {
            self.s.get_mut(self.rider).unwrap().physics.as_mut().unwrap()
        }

        /// Where the rider is, seen from the platform.
        fn place(&self) -> Vec3 {
            let p = self.s.get(self.platform).unwrap();
            p.rotation_quat().inverse() * (self.s.get(self.rider).unwrap().position - p.position)
        }
    }

    #[test]
    fn moving_ground_takes_along_what_stands_on_it() {
        for (i, mut r) in Ride::both().into_iter().enumerate() {
            let start = r.place();
            // to the side and back, up and down, around itself, and leaning a little
            let ways: [fn(&mut Entity, f32); 4] = [
                |e, t| e.position.x = 4.0 * (1.0 - (t * 2.0).cos()),
                |e, t| e.position.y = -0.25 + 3.0 * (1.0 - (t * 2.0).cos()),
                |e, t| e.rotation.y = 90.0 * t,
                |e, t| e.rotation.z = 10.0 * (t * 2.0).sin(),
            ];
            // (in the simple physics, boxes slip down whatever leans)
            for (w, way) in ways.into_iter().enumerate().take(if i == 0 { 3 } else { 4 }) {
                let mut worst = 0.0f32;
                for part in 0..63 {
                    r.steps(3, |e, t| way(e, t + part as f32 * 0.05));
                    worst = worst.max(r.place().distance(start));
                    assert!(r.body().grounded, "physics {i}, way {w}: in the air");
                }
                assert!(worst < if w == 3 { 0.2 } else { 0.05 }, "physics {i}, way {w}: {worst} m away from its place");
                r.steps(1, |e, _| (e.position, e.rotation) = (Vec3::new(0.0, -0.25, 0.0), Vec3::ZERO));
                r.steps(30, |_, _| {});
            }
        }
    }

    #[test]
    fn who_jumps_from_a_platform_lands_on_the_same_spot() {
        for (i, mut r) in Ride::both().into_iter().enumerate() {
            let start = r.place();
            r.steps(30, |e, _| e.position.x += 0.05);
            r.body().velocity.y = 5.0;
            r.steps(2, |e, _| e.position.x += 0.05);
            let v = r.body().velocity;
            assert!(!r.body().grounded && r.body().ground.is_none() && (v.x - 3.0).abs() < 0.05 && v.y < 5.0, "physics {i}: {v}");
            r.steps(90, |e, _| e.position.x += 0.05);
            assert!(r.body().grounded && r.body().velocity.x.abs() < 0.05, "physics {i}");
            assert!(r.place().distance(start) < 0.1, "physics {i}: from {start} to {}", r.place());
        }
    }

    #[test]
    fn a_platform_that_is_put_elsewhere_or_carries_nothing_leaves_its_rider() {
        for (i, mut r) in Ride::both().into_iter().enumerate() {
            let at = |r: &Ride| r.s.get(r.rider).unwrap().position;
            let start = at(&r);
            r.steps(1, |e, _| e.position.x += 20.0);
            assert!(level(at(&r) - start).length() < 0.01, "physics {i}: {}", at(&r));
            r.steps(1, |e, _| e.position.x -= 20.0);
            r.steps(30, |_, _| {});
            r.s.get_mut(r.platform).unwrap().physics.as_mut().unwrap().carries = false;
            r.steps(30, |e, _| e.position.x += 0.03);
            assert!(level(at(&r) - start).length() < 0.05 && r.body().grounded, "physics {i}: {}", at(&r));
        }
    }

    #[test]
    fn walls_stop_who_is_taken_along_and_push_who_stands_in_their_way() {
        for (i, mut r) in Ride::both().into_iter().enumerate() {
            let wall = r.s.add_mesh(Shape::Cube);
            let e = r.s.get_mut(wall).unwrap();
            (e.position, e.scale) = (Vec3::new(3.0, 2.0, 0.0), Vec3::new(1.0, 4.0, 8.0));
            e.physics = Some(Physics::new(BodyKind::Static, ColliderShape::Box));
            r.steps(60, |e, _| e.position.x += 0.04);
            let at = r.s.get(r.rider).unwrap().position;
            assert!((1.9..2.05).contains(&at.x), "physics {i}: carried to {at}");
            // now the wall comes, two metres in a second
            for _ in 0..60 {
                r.s.get_mut(wall).unwrap().position.x -= 2.0 / 60.0;
                r.steps(1, |_, _| {});
            }
            let at = r.s.get(r.rider).unwrap().position;
            assert!((-0.2..0.1).contains(&at.x), "physics {i}: pushed to {at}");
        }
    }

    #[test]
    fn cube_falls_and_rests_on_ground() {
        let mut s = Scene::default_scene();
        let cube = s.find_by_name("Cube").unwrap();
        let e = s.get_mut(cube).unwrap();
        e.position.y = 5.0;
        e.physics = Some(Physics::new(BodyKind::Dynamic, ColliderShape::Box));
        for _ in 0..300 {
            step(&mut s, 1.0 / 60.0);
        }
        let e = s.get(cube).unwrap();
        assert!((e.position.y - 0.5).abs() < 0.02, "y = {}", e.position.y);
        assert!(e.physics.as_ref().unwrap().grounded);
    }

    #[test]
    fn sphere_rests_on_box() {
        let mut s = Scene::default_scene();
        let id = s.add_mesh(Shape::Sphere);
        let e = s.get_mut(id).unwrap();
        e.position = Vec3::new(3.0, 4.0, 0.0);
        e.physics = Some(Physics::new(BodyKind::Dynamic, ColliderShape::Sphere));
        for _ in 0..300 {
            step(&mut s, 1.0 / 60.0);
        }
        assert!((s.get(id).unwrap().position.y - 0.5).abs() < 0.02);
    }

    #[test]
    fn cube_rests_on_tilted_ramp() {
        // ramp rotated 30 degrees: the cube must rest on the sloped face, not pass through
        let mut s = Scene::empty();
        let ramp = s.add_mesh(Shape::Cube);
        let e = s.get_mut(ramp).unwrap();
        e.scale = Vec3::new(10.0, 1.0, 10.0);
        e.rotation = Vec3::new(0.0, 0.0, 30.0);
        e.physics = Some(Physics::new(BodyKind::Static, ColliderShape::Box));
        let cube = s.add_mesh(Shape::Cube);
        let e = s.get_mut(cube).unwrap();
        e.position = Vec3::new(0.0, 4.0, 0.0);
        let mut p = Physics::new(BodyKind::Dynamic, ColliderShape::Box);
        p.friction = 1.0;
        e.physics = Some(p);
        let mut touched = false;
        for _ in 0..120 {
            touched |= !step(&mut s, 1.0 / 60.0).is_empty();
        }
        assert!(touched);
        // the top face of the ramp passes through y = x·tan(30°) + 0.577; the cube must be above it
        let p = s.get(cube).unwrap().position;
        let surface = p.x * 30f32.to_radians().tan() + 0.577;
        assert!(p.y > surface + 0.3 && p.y < surface + 1.2, "pos = {p:?}, surface = {surface}");
    }

    #[test]
    fn child_of_moved_parent_collides_in_world_space() {
        let mut s = Scene::default_scene();
        let parent = s.add_empty("Parent");
        s.get_mut(parent).unwrap().position = Vec3::new(4.0, 10.0, 0.0);
        let id = s.add_mesh(Shape::Sphere);
        let e = s.get_mut(id).unwrap();
        e.parent = Some(parent);
        e.position = Vec3::new(0.0, -6.0, 0.0); // world: y = 4
        e.physics = Some(Physics::new(BodyKind::Dynamic, ColliderShape::Sphere));
        for _ in 0..300 {
            step(&mut s, 1.0 / 60.0);
        }
        let world_y = s.world_matrix(id).w_axis.y;
        assert!((world_y - 0.5).abs() < 0.03, "y = {world_y}");
    }

    #[test]
    fn ball_rolls_and_a_tilted_box_falls_flat() {
        let mut s = Scene::default_scene(); // has a static ground with its top at y = 0
        // a ball pushed sideways starts to roll: it spins around Z, clockwise seen from +Z
        let ball = s.add_mesh(Shape::Sphere);
        {
            let e = s.get_mut(ball).unwrap();
            e.position = Vec3::new(-6.0, 0.5, 4.0);
            let mut p = Physics::new(BodyKind::Dynamic, ColliderShape::Sphere);
            p.can_rotate = true;
            p.velocity = Vec3::new(4.0, 0.0, 0.0);
            e.physics = Some(p);
        }
        // a box dropped on its edge
        let cube = s.add_mesh(Shape::Cube);
        {
            let e = s.get_mut(cube).unwrap();
            e.position = Vec3::new(5.0, 2.0, 4.0);
            e.rotation = Vec3::new(0.0, 0.0, 35.0);
            let mut p = Physics::new(BodyKind::Dynamic, ColliderShape::Box);
            p.can_rotate = true;
            e.physics = Some(p);
        }
        for _ in 0..30 {
            step(&mut s, 1.0 / 60.0);
        }
        let p = s.get(ball).unwrap().physics.clone().unwrap();
        assert!(p.angular.z < -1.0, "the ball spins as it moves: {:?}", p.angular);
        assert!(p.velocity.x > 1.0 && p.velocity.x < 4.0, "friction turned part of the slide into spin: {:?}", p.velocity);
        // rolling without slipping: speed = spin x radius
        assert!((p.velocity.x + p.angular.z * 0.5).abs() < 0.6, "v = {:?}, w = {:?}", p.velocity, p.angular);

        for _ in 0..600 {
            step(&mut s, 1.0 / 60.0);
        }
        let e = s.get(cube).unwrap();
        let up = e.rotation_quat() * Vec3::Y;
        let flat = up.abs().max_element();
        assert!(flat > 0.995, "the box came to rest on one of its faces: up = {up:?}");
        assert!((e.position.y - 0.5).abs() < 0.05, "y = {}", e.position.y);
        let p = e.physics.as_ref().unwrap();
        assert!(p.angular.length() < 0.05 && p.velocity.length() < 0.2, "and it is at rest: {:?} {:?}", p.angular, p.velocity);
        assert!(e.position.is_finite() && e.position.distance(Vec3::new(5.0, 0.5, 4.0)) < 3.0);
    }

    #[test]
    fn terrain_holds_bodies_on_its_slopes_and_stops_rays() {
        let mut s = Scene::empty();
        // a valley 40 m across: a V along X, 0 m at x = 0 rising 0.4 m per metre
        let (cols, rows) = (41, 41);
        let heights = (0..rows).flat_map(|_| (0..cols).map(|c| (c as f32 - 20.0).abs() * 0.4)).collect();
        let field = std::sync::Arc::new(Heightfield { cols, rows, size: glam::Vec2::new(40.0, 40.0), heights, trunks: Default::default() });
        let ground = s.add_empty("Terrain");
        let mut p = Physics::new(BodyKind::Static, ColliderShape::Mesh);
        p.terrain = Some(field);
        s.get_mut(ground).unwrap().physics = Some(p);
        s.get_mut(ground).unwrap().position = Vec3::new(0.0, -1.0, 0.0);
        let mut bodies = vec![];
        for (i, x) in [-8.0f32, 0.0, 6.0].into_iter().enumerate() {
            let id = s.add_mesh(if i == 1 { Shape::Sphere } else { Shape::Cube });
            let e = s.get_mut(id).unwrap();
            e.position = Vec3::new(x, 8.0, 0.0);
            e.physics = Some(Physics::new(BodyKind::Dynamic, if i == 1 { ColliderShape::Sphere } else { ColliderShape::Box }));
            bodies.push(id);
        }
        for _ in 0..240 {
            step(&mut s, 1.0 / 60.0);
        }
        for id in bodies {
            let p = s.get(id).unwrap().position;
            let ground_y = p.x.abs() * 0.4 - 1.0;
            assert!(p.y > ground_y && p.y < ground_y + 1.0, "resting on the terrain: {p:?}");
        }
        // a shot down into the valley stops at the ground
        let (id, t, n) = raycast(&s, Vec3::new(5.0, 10.0, 3.0), -Vec3::Y, 50.0, None).unwrap();
        assert_eq!(id, ground);
        assert!((10.0 - t - 1.0).abs() < 0.05, "{t}");
        assert!(n.x < -0.3 && n.y > 0.8, "faces back down the slope: {n:?}");
    }

    #[test]
    fn a_model_that_moves_or_changes_takes_its_collider_along() {
        let floor = |y: f32| std::sync::Arc::new(vec![[Vec3::new(-1.0, y, -1.0), Vec3::new(-1.0, y, 1.0), Vec3::new(1.0, y, 0.0)]]);
        let mut s = Scene::empty();
        let id = s.add_empty("Level");
        let mut p = Physics::new(BodyKind::Static, ColliderShape::Mesh);
        p.mesh = Some(floor(0.0));
        s.get_mut(id).unwrap().physics = Some(p);
        let down = |s: &Scene, x: f32| raycast(s, Vec3::new(x, 5.0, 0.0), Vec3::NEG_Y, 100.0, None).map(|h| h.1);
        assert_eq!(down(&s, 0.0), Some(5.0));
        assert_eq!(down(&s, 9.0), None);
        s.get_mut(id).unwrap().position = Vec3::new(9.0, 1.0, 0.0);
        assert_eq!(down(&s, 9.0), Some(4.0));
        assert_eq!(down(&s, 0.0), None);
        s.get_mut(id).unwrap().physics.as_mut().unwrap().mesh = Some(floor(2.0));
        assert_eq!(down(&s, 9.0), Some(2.0));
        // from inside its box, and along a flat one
        assert!(raycast(&s, Vec3::new(8.9, 3.0, 0.0), Vec3::NEG_Y, 1.0, None).is_some());
        assert!(raycast(&s, Vec3::new(0.0, 3.5, 0.0), Vec3::new(9.0, -0.5, 0.0), 100.0, None).is_some());
    }

    #[test]
    fn mesh_collider_follows_the_triangles() {
        // a ramp made of two triangles, rising 1 m for every 2 m in +X, plus a wall at x = 6
        let ramp = vec![
            [Vec3::new(-4.0, -2.0, -3.0), Vec3::new(-4.0, -2.0, 3.0), Vec3::new(6.0, 3.0, 3.0)],
            [Vec3::new(-4.0, -2.0, -3.0), Vec3::new(6.0, 3.0, 3.0), Vec3::new(6.0, 3.0, -3.0)],
            [Vec3::new(6.0, 0.0, -3.0), Vec3::new(6.0, 0.0, 3.0), Vec3::new(6.0, 9.0, 3.0)],
            [Vec3::new(6.0, 0.0, -3.0), Vec3::new(6.0, 9.0, 3.0), Vec3::new(6.0, 9.0, -3.0)],
        ];
        let mut s = Scene::empty();
        let level = s.add_empty("Level");
        let mut p = Physics::new(BodyKind::Static, ColliderShape::Mesh);
        p.mesh = Some(std::sync::Arc::new(ramp));
        s.get_mut(level).unwrap().physics = Some(p);

        let ball = s.add_mesh(Shape::Sphere);
        let e = s.get_mut(ball).unwrap();
        e.position = Vec3::new(0.0, 4.0, 0.0);
        e.physics = Some(Physics::new(BodyKind::Dynamic, ColliderShape::Sphere));
        let cube = s.add_mesh(Shape::Cube);
        let e = s.get_mut(cube).unwrap();
        e.position = Vec3::new(3.0, 5.0, 1.0);
        let mut p = Physics::new(BodyKind::Dynamic, ColliderShape::Box);
        p.friction = 0.0;
        e.physics = Some(p);

        let height = |x: f32| (x + 4.0) * 0.5 - 2.0;
        let mut seen_normal = Vec3::ZERO;
        for _ in 0..70 {
            for c in step(&mut s, 1.0 / 60.0) {
                if c.a == ball || c.b == ball {
                    seen_normal = if c.a == ball { c.normal } else { -c.normal };
                }
            }
        }
        // the contact normal is the slope's, tilted towards -X
        assert!(seen_normal.y > 0.85 && seen_normal.x < -0.3, "{seen_normal:?}");
        for _ in 0..60 {
            step(&mut s, 1.0 / 60.0);
        }
        // both slid down the slope but never fell through it
        for id in [ball, cube] {
            let p = s.get(id).unwrap().position;
            assert!(p.x < -0.5, "slid downhill: {p:?}");
            if p.x > -4.0 {
                assert!(p.y > height(p.x) + 0.3 && p.y < height(p.x) + 1.3, "on the surface: {p:?}");
            }
        }
        // thrown at the wall, the ball stops there
        let e = s.get_mut(ball).unwrap();
        e.position = Vec3::new(4.0, 6.0, 0.0);
        e.physics.as_mut().unwrap().velocity = Vec3::new(20.0, 0.0, 0.0);
        e.physics.as_mut().unwrap().use_gravity = false;
        for _ in 0..30 {
            step(&mut s, 1.0 / 60.0);
        }
        let p = s.get(ball).unwrap().position;
        assert!(p.x < 5.55 && p.x > 5.0, "stopped by the wall: {p:?}");
    }

    /// Not a pass/fail test: prints how long a crowded scene takes to simulate.
    #[test]
    fn crowded_scene_timing() {
        let mut s = Scene::default_scene();
        for i in 0..400 {
            let id = s.add_mesh(Shape::Cube);
            let e = s.get_mut(id).unwrap();
            e.position = Vec3::new((i % 20) as f32 * 4.0 - 40.0, 0.5, (i / 20) as f32 * 4.0 - 40.0);
            e.rotation = Vec3::new(0.0, i as f32 * 7.0, 0.0);
            e.physics = Some(Physics::new(BodyKind::Static, ColliderShape::Box));
        }
        for i in 0..40 {
            let id = s.add_mesh(Shape::Sphere);
            let e = s.get_mut(id).unwrap();
            e.position = Vec3::new((i % 8) as f32 * 9.0 - 30.0, 3.0 + i as f32 * 0.1, (i / 8) as f32 * 9.0 - 20.0);
            e.physics = Some(Physics::new(BodyKind::Dynamic, ColliderShape::Sphere));
        }
        let t = std::time::Instant::now();
        for _ in 0..120 {
            step(&mut s, 1.0 / 60.0);
        }
        println!("PHYSICS 440 bodies: {:.2} ms per frame", t.elapsed().as_secs_f64() * 1000.0 / 120.0);
    }

    #[test]
    fn sap_broad_phase_resolves_dynamic_pairs_and_raycast_all_overlap_sphere() {
        let mut s = Scene::empty();
        let a = s.add_mesh(Shape::Sphere);
        {
            let e = s.get_mut(a).unwrap();
            e.position = Vec3::new(-1.0, 0.0, 0.0);
            let mut p = Physics::new(BodyKind::Dynamic, ColliderShape::Sphere);
            p.use_gravity = false;
            p.velocity = Vec3::new(4.0, 0.0, 0.0);
            e.physics = Some(p);
        }
        let b = s.add_mesh(Shape::Sphere);
        {
            let e = s.get_mut(b).unwrap();
            e.position = Vec3::new(1.0, 0.0, 0.0);
            let mut p = Physics::new(BodyKind::Dynamic, ColliderShape::Sphere);
            p.use_gravity = false;
            p.velocity = Vec3::new(-4.0, 0.0, 0.0);
            e.physics = Some(p);
        }
        let mut collided = false;
        for _ in 0..30 {
            let contacts = step(&mut s, 1.0 / 60.0);
            if contacts.iter().any(|c| (c.a == a && c.b == b) || (c.a == b && c.b == a)) {
                collided = true;
            }
        }
        assert!(collided, "SAP broad-phase must detect head-on dynamic pair collision");
        assert!(s.get(a).unwrap().position.x < s.get(b).unwrap().position.x, "spheres stay separated");

        // Classic raycast_all and overlap_sphere find both spheres in order
        let hits = raycast_all(&s, Vec3::new(-5.0, 0.0, 0.0), Vec3::X, 20.0, None, u32::MAX);
        assert_eq!(hits.len(), 2);
        assert_eq!((hits[0].0, hits[1].0), (a, b));
        let ov = overlap_sphere(&s, Vec3::ZERO, 2.0, None, u32::MAX);
        assert!(ov.contains(&a) && ov.contains(&b));
    }
}
