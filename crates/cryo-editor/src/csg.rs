//! Union, subtraction and intersection of solids. Each face is cut by the faces of the other
//! solid that touch it, and its pieces are kept or not by being inside or outside of it.
//!
//! What comes out is made whole again: a face that lost nothing is as it was, the pieces of the
//! others are joined where they can be, slivers go away, and neighbours share their corners. The
//! texture coordinates are cut with the faces.

use crate::mesh_edit::EditMesh;
use crate::mesh_ops::BoolOp;
use glam::{DVec2, DVec3, Mat4};
use std::collections::{BTreeSet, HashMap, HashSet};

/// How near a plane or a line is on it, for solids this large (1 = as far as their farthest
/// corner).
const NEAR: f64 = 6e-7;
const ON_LINE: f64 = 8e-6;
/// Corners nearer than this are the same one. (More than what is on a line, so that there is
/// nothing so small that it may be on it or not.)
const SAME: f64 = 2.4e-5;
/// The largest opening that is closed by making it a point, and the widest that is closed by
/// bringing its two sides together.
const OPENING: f64 = 1e-3;
const SLIT: f64 = 3e-4;

#[derive(Clone, Copy, Debug)]
struct Corner {
    p: DVec3,
    uv: DVec2,
}

impl Corner {
    fn toward(self, o: Corner, t: f64) -> Corner {
        Corner { p: self.p.lerp(o.p, t), uv: self.uv.lerp(o.uv, t) }
    }
}

/// A convex piece of a face.
#[derive(Clone, Debug)]
struct Poly {
    corners: Vec<Corner>,
    plane: Plane,
    /// The face it comes from.
    of: usize,
}

/// The area of a polygon, along its normal.
fn area(points: impl Iterator<Item = DVec3> + Clone) -> DVec3 {
    let first = points.clone().next().unwrap_or_default();
    let next = points.clone().skip(1).chain([first]);
    points.zip(next).map(|(a, b)| (a - first).cross(b - first)).sum::<DVec3>() * 0.5
}

impl Poly {
    fn new(corners: Vec<Corner>, of: usize) -> Option<Poly> {
        let n = area(corners.iter().map(|c| c.p)).try_normalize()?;
        Some(Poly { plane: Plane { n, w: n.dot(corners[0].p) }, corners, of })
    }
    fn flip(&mut self) {
        self.corners.reverse();
        self.plane = Plane { n: -self.plane.n, w: -self.plane.w };
    }
    fn size(&self) -> f64 {
        area(self.corners.iter().map(|c| c.p)).length()
    }
    fn middle(&self) -> DVec3 {
        self.corners.iter().map(|c| c.p).sum::<DVec3>() / self.corners.len() as f64
    }
    /// How much of what is around a point this covers (all around is 4 pi; less than nothing
    /// when it is seen from its outer side).
    fn seen_from(&self, p: DVec3) -> f64 {
        let at = |i: usize| self.corners[i].p - p;
        (1..self.corners.len() - 1).map(|i| {
            let (a, b, c) = (at(0), at(i), at(i + 1));
            let (x, y, z) = (a.length(), b.length(), c.length());
            2.0 * a.dot(b.cross(c)).atan2(x * y * z + a.dot(b) * z + b.dot(c) * x + c.dot(a) * y)
        }).sum()
    }
}

#[derive(Clone, Copy, Debug)]
struct Plane {
    n: DVec3,
    w: f64,
}

impl Plane {
    fn far(&self, p: DVec3) -> f64 {
        self.n.dot(p) - self.w
    }

    /// The two sides of a polygon that this plane crosses.
    fn split(&self, p: &Poly, near: f64) -> [Poly; 2] {
        let far: Vec<f64> = p.corners.iter().map(|c| self.far(c.p)).collect();
        let (mut before, mut behind) = (vec![], vec![]);
        for i in 0..far.len() {
            let j = (i + 1) % far.len();
            if far[i] >= -near {
                before.push(p.corners[i]);
            }
            if far[i] <= near {
                behind.push(p.corners[i]);
            }
            if (far[i] > near && far[j] < -near) || (far[i] < -near && far[j] > near) {
                let c = p.corners[i].toward(p.corners[j], far[i] / (far[i] - far[j]));
                before.push(c);
                behind.push(c);
            }
        }
        [before, behind].map(|corners| Poly { corners, ..*p })
    }
}

/// Where a polygon meets the plane of another one: the ends of the line.
fn meets(q: &Poly, plane: &Plane, near: f64) -> Option<[DVec3; 2]> {
    let mut on: Vec<DVec3> = vec![];
    let far: Vec<f64> = q.corners.iter().map(|c| plane.far(c.p)).collect();
    for i in 0..far.len() {
        let j = (i + 1) % far.len();
        if far[i].abs() <= near {
            on.push(q.corners[i].p);
        } else if far[j].abs() > near && (far[i] > 0.0) != (far[j] > 0.0) {
            on.push(q.corners[i].p.lerp(q.corners[j].p, far[i] / (far[i] - far[j])));
        }
    }
    let first = *on.first()?;
    let a = on.iter().copied().max_by(|a, b| a.distance_squared(first).total_cmp(&b.distance_squared(first)))?;
    let b = on.iter().copied().max_by(|x, y| x.distance_squared(a).total_cmp(&y.distance_squared(a)))?;
    (a.distance_squared(b) > 0.0).then_some([a, b])
}

/// Whether a line goes through the inside of a piece, and not only along its border.
fn goes_through(piece: &Poly, [a, b]: [DVec3; 2], near: f64) -> bool {
    let (mut from, mut to) = (0.0f64, 1.0f64);
    for i in 0..piece.corners.len() {
        let (p, q) = (piece.corners[i].p, piece.corners[(i + 1) % piece.corners.len()].p);
        let Some(inwards) = piece.plane.n.cross(q - p).try_normalize() else { continue };
        let (da, db) = (inwards.dot(a - p) - near, inwards.dot(b - p) - near);
        if da <= 0.0 && db <= 0.0 {
            return false;
        }
        let t = da / (da - db);
        if da < 0.0 {
            from = from.max(t);
        } else if db < 0.0 {
            to = to.min(t);
        }
    }
    (to - from) * a.distance(b) > near
}

type Bounds = (DVec3, DVec3);

fn around(bounds: impl Iterator<Item = Bounds>) -> Bounds {
    bounds.fold((DVec3::INFINITY, DVec3::NEG_INFINITY), |a, b| (a.0.min(b.0), a.1.max(b.1)))
}

/// Some of the faces of a solid, for finding those near a place.
struct Branch {
    bounds: Bounds,
    /// The sum of their areas along their normals, and the middle of them: from far away they
    /// look like one.
    area: DVec3,
    middle: DVec3,
    /// Faces (from, to) of the leaves, or the two branches.
    faces: (usize, usize),
    parts: Option<(usize, usize)>,
}

/// One of the solids.
struct Solid {
    polys: Vec<Poly>,
    branches: Vec<Branch>,
}

impl Solid {
    fn new(polys: Vec<Poly>) -> Solid {
        let mut list: Vec<(Bounds, Poly)> = polys.into_iter().map(|p| (around(p.corners.iter().map(|c| (c.p, c.p))), p)).collect();
        let mut branches = vec![];
        if !list.is_empty() {
            grow(&mut list, 0, &mut branches);
        }
        Solid { polys: list.into_iter().map(|p| p.1).collect(), branches }
    }

    /// The faces whose bounds touch these.
    fn near(&self, (lo, hi): Bounds, out: &mut Vec<usize>) {
        out.clear();
        let mut left = if self.branches.is_empty() { vec![] } else { vec![0] };
        while let Some(b) = left.pop() {
            let b: &Branch = &self.branches[b];
            if b.bounds.0.cmpgt(hi).any() || b.bounds.1.cmplt(lo).any() {
                continue;
            }
            match b.parts {
                Some((x, y)) => left.extend([x, y]),
                None => out.extend(b.faces.0..b.faces.1),
            }
        }
        out.sort_unstable();
    }

    /// Whether a point is inside: how much of what is seen from it, all around, is the inner side
    /// of the solid. (Small holes in the solid do not matter.)
    fn inside(&self, p: DVec3) -> bool {
        let mut seen = 0.0;
        let mut left = if self.branches.is_empty() { vec![] } else { vec![0] };
        while let Some(b) = left.pop() {
            let b = &self.branches[b];
            let to = b.middle - p;
            let size = (b.bounds.1 - b.bounds.0).length();
            match b.parts {
                _ if to.length() > size * 3.0 => seen += b.area.dot(to) / to.length().powi(3),
                Some((x, y)) => left.extend([x, y]),
                None => seen += self.polys[b.faces.0..b.faces.1].iter().map(|f| f.seen_from(p)).sum::<f64>(),
            }
        }
        seen > std::f64::consts::TAU
    }

    /// Where a piece is, that none of the faces cross. `among` has the faces near it.
    fn place(&self, piece: &Poly, among: &[usize], near: f64) -> Place {
        let middle = piece.middle();
        let on = |p: DVec3, q: &Poly| {
            let count = q.corners.len();
            let within = |i: usize| q.plane.n.cross(q.corners[(i + 1) % count].p - q.corners[i].p).normalize_or_zero().dot(p - q.corners[i].p) >= -near;
            q.plane.far(p).abs() <= near * 4.0 && (0..count).all(within)
        };
        // where the solids only touch, there is no telling: another point of it says
        for p in std::iter::once(middle).chain(piece.corners.iter().map(|c| middle.lerp(c.p, 0.37))) {
            match among.iter().map(|q| &self.polys[*q]).find(|q| on(p, q)).map(|q| q.plane.n.dot(piece.plane.n)) {
                Some(way) if way > 1.0 - 1e-6 => return Place::On,
                Some(way) if way < 1e-6 - 1.0 => return Place::Against,
                Some(_) => {}
                None => return if self.inside(p) { Place::Inside } else { Place::Outside },
            }
        }
        Place::Outside
    }
}

/// Divides faces in two, and those in two, until there are few.
fn grow(list: &mut [(Bounds, Poly)], from: usize, out: &mut Vec<Branch>) -> usize {
    let me = out.len();
    let bounds = around(list.iter().map(|p| p.0));
    let area: DVec3 = list.iter().map(|p| p.1.plane.n * p.1.size()).sum();
    let weight: f64 = list.iter().map(|p| p.1.size()).sum();
    let middle = list.iter().map(|p| p.1.middle() * p.1.size()).sum::<DVec3>() / weight.max(1e-300);
    out.push(Branch { bounds, area, middle, faces: (from, from + list.len()), parts: None });
    if list.len() > 4 {
        let size = bounds.1 - bounds.0;
        let k = (0..3).max_by(|a, b| size[*a].total_cmp(&size[*b])).unwrap_or(0);
        let half = list.len() / 2;
        list.select_nth_unstable_by(half, |a, b| (a.0 .0[k] + a.0 .1[k]).total_cmp(&(b.0 .0[k] + b.0 .1[k])));
        let (a, b) = list.split_at_mut(half);
        let first = grow(a, from, out);
        let second = grow(b, from + half, out);
        out[me].parts = Some((first, second));
    }
    me
}

/// Where a piece of one solid is in the other one.
#[derive(Clone, Copy, PartialEq)]
enum Place {
    Inside,
    Outside,
    /// On a face that looks the same way, or against it.
    On,
    Against,
}

/// The pieces of a solid that are in the places wanted of the other one.
fn cut(solid: &Solid, other: &Solid, near: f64, wanted: &(dyn Fn(Place) -> bool + Sync)) -> Vec<Poly> {
    let one = |p: &Poly, among: &mut Vec<usize>, out: &mut Vec<Poly>| {
        let (lo, hi) = around(p.corners.iter().map(|c| (c.p, c.p)));
        other.near((lo - near * 4.0, hi + near * 4.0), among);
        let mut pieces = vec![p.clone()];
        for q in among.iter().map(|q| &other.polys[*q]) {
            let Some(along) = p.plane.n.cross(q.plane.n).try_normalize().filter(|_| p.plane.n.dot(q.plane.n).abs() <= 1.0 - 1e-12) else { continue };
            let Some(line) = meets(q, &p.plane, near) else { continue };
            let n = p.plane.n.cross(along).normalize_or_zero();
            let knife = Plane { n, w: n.dot((line[0] + line[1]) * 0.5) };
            pieces = pieces.into_iter().flat_map(|piece| {
                if goes_through(&piece, line, near) { knife.split(&piece, near).into_iter().filter(|p| p.corners.len() > 2).collect() } else { vec![piece] }
            }).collect();
        }
        out.extend(pieces.into_iter().filter(|piece| wanted(other.place(piece, among, near))));
    };
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).min(8);
    let share = solid.polys.len().div_ceil(threads).max(64);
    std::thread::scope(|scope| {
        let work: Vec<_> = solid.polys.chunks(share).map(|chunk| scope.spawn(move || {
            let (mut among, mut out) = (vec![], vec![]);
            chunk.iter().for_each(|p| one(p, &mut among, &mut out));
            out
        })).collect();
        work.into_iter().flat_map(|w| w.join().unwrap_or_default()).collect()
    })
}

fn combine(a: Vec<Poly>, b: Vec<Poly>, op: BoolOp, near: f64) -> Vec<Poly> {
    let (a, b) = (Solid::new(a), Solid::new(b));
    let (of_a, of_b): (&(dyn Fn(Place) -> bool + Sync), Place) = match op {
        BoolOp::Union => (&|p| matches!(p, Place::Outside | Place::On), Place::Outside),
        BoolOp::Subtract => (&|p| matches!(p, Place::Outside | Place::Against), Place::Inside),
        BoolOp::Intersect => (&|p| matches!(p, Place::Inside | Place::On), Place::Inside),
    };
    let mut out = cut(&a, &b, near, of_a);
    let mut others = cut(&b, &a, near, &|p| p == of_b);
    if op == BoolOp::Subtract {
        others.iter_mut().for_each(Poly::flip);
    }
    out.append(&mut others);
    out
}

/// A face of one of the solids, as it goes in.
struct Source {
    corners: Vec<Corner>,
    /// Whether its texture coordinates are its own.
    own: bool,
    mat: u32,
    size: f64,
}

/// A face as it comes out: its corners among the points, and where they are in the picture.
#[derive(Clone)]
struct Out {
    face: Vec<u32>,
    uv: Vec<DVec2>,
    of: usize,
}

/// The points that come out. Those that are very near each other are one.
struct Points {
    at: Vec<DVec3>,
    cells: HashMap<[i64; 3], Vec<u32>>,
    same: f64,
    line: f64,
}

impl Points {
    fn cell(&self, p: DVec3) -> [i64; 3] {
        (p / (self.same * 2.0)).floor().to_array().map(|v| v as i64)
    }

    fn take(&mut self, p: DVec3) -> u32 {
        self.near(p).map_or_else(|| self.add(p), |n| n.1)
    }

    fn near(&self, p: DVec3) -> Option<(f64, u32)> {
        let [x, y, z] = self.cell(p);
        let around = (-1..=1).flat_map(|i| (-1..=1).flat_map(move |j| (-1..=1).map(move |k| [x + i, y + j, z + k])));
        let near = around.filter_map(|c| self.cells.get(&c)).flatten().map(|i| (self.at[*i as usize].distance(p), *i)).filter(|n| n.0 <= self.same);
        near.min_by(|a, b| a.0.total_cmp(&b.0))
    }

    fn add(&mut self, p: DVec3) -> u32 {
        self.at.push(p);
        let (i, cell) = (self.at.len() as u32 - 1, self.cell(p));
        self.cells.entry(cell).or_default().push(i);
        i
    }

    /// Takes the corners of a solid as they are, except where they are on those of another one.
    fn add_solid(&mut self, corners: impl Iterator<Item = DVec3>) {
        let others = self.at.len() as u32;
        for p in corners {
            if !self.near(p).is_some_and(|(far, i)| i < others || far < self.line * 0.1) {
                self.add(p);
            }
        }
    }

    fn face(&mut self, corners: &[Corner], of: usize) -> Out {
        let mut out = Out { face: vec![], uv: vec![], of };
        for c in corners {
            let i = self.take(c.p);
            if out.face.last() != Some(&i) && out.face.first() != Some(&i) {
                out.face.push(i);
                out.uv.push(c.uv);
            }
        }
        out
    }

    /// Whether a face is only a line.
    fn sliver(&self, f: &Out) -> bool {
        let at = |i: usize| self.at[f.face[i % f.face.len()] as usize];
        let long = (0..f.face.len()).map(|i| at(i).distance(at(i + 1))).fold(0.0, f64::max);
        f.face.len() < 3 || 2.0 * area(f.face.iter().map(|v| self.at[*v as usize])).length() < long * self.line
    }

    /// How far a point is on one side of a line (seen against `n`), or beside it.
    fn aside(&self, a: u32, v: u32, b: u32, n: DVec3) -> f64 {
        let (a, v, b) = (self.at[a as usize], self.at[v as usize], self.at[b as usize]);
        (v - a).cross(b - v).dot(n) / (b - a).length().max(self.same)
    }
}

/// Finds the points that are on a line between two of them.
struct OnLines {
    /// The points used, in order along each axis.
    sorted: [Vec<(f64, u32)>; 3],
}

impl OnLines {
    fn new(points: &Points, faces: &[Out]) -> OnLines {
        OnLines::of(points, faces.iter().flat_map(|f| &f.face).copied().collect())
    }

    fn of(points: &Points, used: BTreeSet<u32>) -> OnLines {
        let along = |k: usize| {
            let mut list: Vec<(f64, u32)> = used.iter().map(|v| (points.at[*v as usize][k], *v)).collect();
            list.sort_by(|a, b| a.0.total_cmp(&b.0));
            list
        };
        OnLines { sorted: [along(0), along(1), along(2)] }
    }

    /// The points between `a` and `b`, no farther than `near` from the line, in order and with
    /// how far along they are.
    fn between(&self, points: &Points, a: u32, b: u32, near: f64) -> Vec<(f64, u32)> {
        let (p, q) = (points.at[a as usize], points.at[b as usize]);
        let part = |k: usize| {
            let list = &self.sorted[k];
            let (lo, hi) = (p[k].min(q[k]) - near, p[k].max(q[k]) + near);
            &list[list.partition_point(|e| e.0 < lo)..list.partition_point(|e| e.0 <= hi)]
        };
        let few = (0..3).map(part).min_by_key(|l| l.len()).unwrap_or(&[]);
        let long = (q - p).length_squared();
        let mut out: Vec<(f64, u32)> = few.iter().filter(|e| e.1 != a && e.1 != b).filter_map(|(_, v)| {
            let x = points.at[*v as usize];
            let t = (x - p).dot(q - p) / long;
            (t > 0.0 && t < 1.0 && x.distance(p.lerp(q, t)) <= near).then_some((t, *v))
        }).collect();
        out.sort_by(|a, b| a.0.total_cmp(&b.0));
        out
    }
}

/// Gives each face the corners of others that are on its sides (those that `which` says).
fn share_corners(points: &Points, faces: &mut [Out], lines: &OnLines, near: f64, which: impl Fn(u32, u32) -> bool) {
    for f in faces {
        if !(0..f.face.len()).any(|i| which(f.face[i], f.face[(i + 1) % f.face.len()])) {
            continue;
        }
        let had: HashSet<u32> = f.face.iter().copied().collect();
        let (mut face, mut uv) = (vec![], vec![]);
        for i in 0..f.face.len() {
            let j = (i + 1) % f.face.len();
            face.push(f.face[i]);
            uv.push(f.uv[i]);
            if !which(f.face[i], f.face[j]) {
                continue;
            }
            for (t, v) in lines.between(points, f.face[i], f.face[j], near) {
                if !had.contains(&v) {
                    face.push(v);
                    uv.push(f.uv[i].lerp(f.uv[j], t));
                }
            }
        }
        (f.face, f.uv) = (face, uv);
    }
}

/// Two pieces that share a side as one, when it is convex.
fn joined(points: &Points, a: &Out, i: usize, b: &Out, j: usize, n: DVec3) -> Option<Out> {
    let ring = |o: &Out, from: usize, count: usize| -> Vec<(u32, DVec2)> { (0..count).map(|k| (from + k) % o.face.len()).map(|k| (o.face[k], o.uv[k])).collect() };
    // from the end of the shared side around to its start, and then around the other
    let mut all = ring(a, i + 1, a.face.len());
    all.extend(ring(b, j + 2, b.face.len() - 2));
    // where they share more than that side, it goes there and back
    while let Some(k) = (0..all.len()).find(|k| all.len() > 3 && all[(k + all.len() - 1) % all.len()].0 == all[(k + 1) % all.len()].0) {
        let next = (k + 1) % all.len();
        all.remove(k.max(next));
        all.remove(k.min(next));
    }
    let count = all.len();
    let whole = all.iter().map(|c| c.0).collect::<HashSet<_>>().len() == count;
    let convex = (0..count).all(|k| points.aside(all[(k + count - 1) % count].0, all[k].0, all[(k + 1) % count].0, n) >= -points.line);
    (count > 2 && whole && convex).then(|| Out { face: all.iter().map(|c| c.0).collect(), uv: all.iter().map(|c| c.1).collect(), of: a.of })
}

/// The pieces of one face in as few as joining them two by two gives.
fn join_pieces(points: &Points, mut pieces: Vec<Out>) -> Vec<Out> {
    let normal = |o: &Out| area(o.face.iter().map(|v| points.at[*v as usize])).normalize_or_zero();
    'again: loop {
        let sides: HashMap<(u32, u32), (usize, usize)> = pieces.iter().enumerate().flat_map(|(p, o)| (0..o.face.len()).map(move |i| ((o.face[i], o.face[(i + 1) % o.face.len()]), (p, i)))).collect();
        let mut shared: Vec<(f64, usize, usize, usize, usize)> = sides.iter().filter_map(|((a, b), (p, i))| {
            let (q, j) = sides.get(&(*b, *a))?;
            (p < q).then(|| (points.at[*a as usize].distance(points.at[*b as usize]), *p, *i, *q, *j))
        }).collect();
        shared.sort_by(|a, b| b.0.total_cmp(&a.0).then((a.1, a.2).cmp(&(b.1, b.2))));
        for (_, p, i, q, j) in shared {
            let n = normal(&pieces[p]);
            if n.dot(normal(&pieces[q])) < 1.0 - 1e-7 {
                continue;
            }
            if let Some(one) = joined(points, &pieces[p], i, &pieces[q], j, n) {
                pieces[p] = one;
                pieces.swap_remove(q);
                continue 'again;
            }
        }
        return pieces;
    }
}

/// Takes out the corners that cuts left in the middle of straight sides, where every face there
/// goes on straight.
fn drop_straight(points: &Points, faces: &mut [Out], keep: usize) {
    let mut at: HashMap<u32, Vec<usize>> = HashMap::new();
    for (f, o) in faces.iter().enumerate() {
        o.face.iter().filter(|v| **v as usize >= keep).for_each(|v| at.entry(*v).or_default().push(f));
    }
    let mut order: Vec<u32> = at.keys().copied().collect();
    order.sort_unstable();
    for v in order {
        let straight = |f: &usize| {
            let o = &faces[*f];
            let (n, i) = (o.face.len(), o.face.iter().position(|w| *w == v)?);
            let (a, b) = ((i + n - 1) % n, (i + 1) % n);
            let (p, x, q) = (points.at[o.face[a] as usize], points.at[v as usize], points.at[o.face[b] as usize]);
            let t = (x - p).dot(q - p) / (q - p).length_squared().max(1e-300);
            let on = t > 0.0 && t < 1.0 && x.distance(p.lerp(q, t)) <= points.line;
            (n > 3 && on && o.uv[i].distance(o.uv[a].lerp(o.uv[b], t)) < 1e-4).then_some((i, o.face[a], o.face[b]))
        };
        let Some(places) = at[&v].iter().map(straight).collect::<Option<Vec<_>>>() else { continue };
        // (the side that is left has to be the same one for the faces on both sides of it)
        let (mut there, mut back): (Vec<_>, Vec<_>) = places.iter().map(|(_, a, b)| ((*a, *b), (*b, *a))).unzip();
        there.sort_unstable();
        back.sort_unstable();
        if there != back {
            continue;
        }
        for (f, (i, ..)) in at[&v].iter().zip(places) {
            faces[*f].face.remove(i);
            faces[*f].uv.remove(i);
        }
    }
}

/// Closes what is still open between the faces, when it is very small or very thin: the sides of
/// slits get the corners of each other, and all around the others becomes one point.
fn close(points: &Points, faces: &mut Vec<Out>, far: f64) {
    for turn in 0..5 {
        let mut sides: HashMap<(u32, u32), i32> = HashMap::new();
        for f in faces.iter() {
            for i in 0..f.face.len() {
                let (a, b) = (f.face[i], f.face[(i + 1) % f.face.len()]);
                *sides.entry((a.min(b), a.max(b))).or_default() += if a < b { 1 } else { -1 };
            }
        }
        let open: BTreeSet<(u32, u32)> = sides.into_iter().filter(|(_, n)| *n != 0).map(|(e, _)| e).collect();
        if open.is_empty() {
            return;
        }
        if turn % 2 == 0 {
            let lines = OnLines::of(points, open.iter().flat_map(|e| [e.0, e.1]).collect());
            share_corners(points, faces, &lines, far * SLIT, |a, b| open.contains(&(a.min(b), a.max(b))));
            continue;
        }
        let small = |(a, b): &(u32, u32)| points.at[*a as usize].distance(points.at[*b as usize]) < far * OPENING;
        let mut one: HashMap<u32, u32> = HashMap::new();
        let root = |one: &HashMap<u32, u32>, mut v: u32| {
            while let Some(w) = one.get(&v) {
                v = *w;
            }
            v
        };
        for (a, b) in open.into_iter().filter(small) {
            let (a, b) = (root(&one, a), root(&one, b));
            if a != b {
                // (the first points are those that were there before)
                one.insert(a.max(b), a.min(b));
            }
        }
        for f in faces.iter_mut() {
            let all: Vec<(u32, DVec2)> = f.face.iter().map(|v| root(&one, *v)).zip(f.uv.iter().copied()).collect();
            let kept: Vec<(u32, DVec2)> = (0..all.len()).filter(|i| all[*i].0 != all[(i + 1) % all.len()].0).map(|i| all[i]).collect();
            (f.face, f.uv) = kept.into_iter().unzip();
        }
        faces.retain(|f| f.face.len() > 2);
    }
}

impl EditMesh {
    /// Union, subtraction or intersection with another closed mesh (`other_to_self` brings its
    /// points into this mesh's space). The other mesh's faces take material `other_mat`. Gives
    /// the faces that come from it.
    pub fn boolean(&mut self, other: &EditMesh, other_to_self: Mat4, op: BoolOp, other_mat: u32) -> BTreeSet<usize> {
        let (a, b) = (self.baked(), other.baked());
        let place = other_to_self.as_dmat4();
        let mut sources: Vec<Source> = vec![];
        let mut polys = [vec![], vec![]];
        let mut far: f64 = 0.0;
        for (k, m) in [&a, &b].into_iter().enumerate() {
            for (f, face) in m.faces.iter().enumerate() {
                let own = m.face_uv.get(f).is_some_and(|uv| uv.as_ref().is_some_and(|uv| uv.len() == face.len()));
                let mut corners: Vec<Corner> = face.iter().enumerate().map(|(i, v)| {
                    let p = m.positions[*v as usize].as_dvec3();
                    Corner { p: if k == 0 { p } else { place.transform_point3(p) }, uv: if own { m.corner_uv(f, i).as_dvec2() } else { DVec2::ZERO } }
                }).collect();
                let mut triangles = m.triangles(f);
                // (a mirrored object has its faces the other way around)
                if k == 1 && place.determinant() < 0.0 {
                    corners.reverse();
                    triangles.iter_mut().for_each(|t| *t = t.map(|i| face.len() - 1 - i));
                    triangles.iter_mut().for_each(|t| t.reverse());
                }
                far = corners.iter().map(|c| c.p.abs().max_element()).fold(far, f64::max);
                let mat = if k == 0 { m.face_mat.get(f).copied().unwrap_or(0) } else { other_mat };
                polys[k].push((sources.len(), triangles));
                sources.push(Source { corners, own, mat, size: 0.0 });
            }
        }
        let near = far * NEAR;
        // whole when it is flat and convex, in triangles otherwise
        let [pa, pb] = polys.map(|list| {
            let mut out = vec![];
            for (s, triangles) in list {
                let corners = sources[s].corners.clone();
                let whole = Poly::new(corners.clone(), s).filter(|p| p.flat_and_convex(near));
                let from = out.len();
                match whole {
                    Some(p) => out.push(p),
                    None => out.extend(triangles.iter().filter_map(|t| Poly::new(t.map(|i| corners[i]).to_vec(), s))),
                }
                sources[s].size = out[from..].iter().map(Poly::size).sum();
            }
            out
        });
        let pieces = combine(pa, pb, op, near);
        let mut points = Points { at: vec![], cells: HashMap::new(), same: far * SAME, line: far * ON_LINE };
        // the corners that were there come first, and stay as they were
        let (of_a, of_b) = sources.split_at(a.faces.len());
        points.add_solid(of_a.iter().flat_map(|s| &s.corners).map(|c| c.p));
        points.add_solid(of_b.iter().flat_map(|s| &s.corners).map(|c| c.p));
        let keep = points.at.len();
        let mut of: Vec<Vec<Poly>> = vec![vec![]; sources.len()];
        pieces.into_iter().for_each(|p| of[p.of].push(p));
        let mut faces: Vec<Out> = vec![];
        for (s, list) in of.iter().enumerate().filter(|(_, l)| !l.is_empty()) {
            let source = &sources[s];
            let left: f64 = list.iter().map(Poly::size).sum();
            if (left - source.size).abs() <= source.size * 1e-9 + near * near {
                let turned = area(source.corners.iter().map(|c| c.p)).dot(list[0].plane.n) < 0.0;
                let mut corners = source.corners.clone();
                if turned {
                    corners.reverse();
                }
                faces.push(points.face(&corners, s));
            } else {
                faces.extend(list.iter().map(|p| points.face(&p.corners, s)));
            }
        }
        faces.retain(|f| !points.sliver(f));
        let lines = OnLines::new(&points, &faces);
        share_corners(&points, &mut faces, &lines, points.line, |_, _| true);
        close(&points, &mut faces, far);
        let mut whole: Vec<Out> = vec![];
        let mut rest = faces.into_iter().peekable();
        while let Some(first) = rest.next() {
            let mut group = vec![first];
            while let Some(f) = rest.next_if(|f| f.of == group[0].of) {
                group.push(f);
            }
            whole.extend(if group.len() > 1 { join_pieces(&points, group) } else { group });
        }
        drop_straight(&points, &mut whole, keep);

        let mut m = EditMesh { smooth: self.smooth, materials: self.materials.clone(), ..Default::default() };
        m.positions = points.at.iter().map(|p| p.as_vec3()).collect();
        // seams go on where their edges do
        let lines = OnLines::new(&points, &whole);
        let edges: HashSet<(u32, u32)> = whole.iter().flat_map(|o| (0..o.face.len()).map(|i| (o.face[i], o.face[(i + 1) % o.face.len()]))).map(|(a, b)| (a.min(b), a.max(b))).collect();
        for (mesh, xf) in [(&a, glam::DMat4::IDENTITY), (&b, place)] {
            for (v, w) in &mesh.seams {
                let [v, w] = [v, w].map(|v| points.take(xf.transform_point3(mesh.positions[*v as usize].as_dvec3())));
                let line: Vec<u32> = std::iter::once(v).chain(lines.between(&points, v, w, points.line).into_iter().map(|p| p.1)).chain([w]).collect();
                m.seams.extend(line.windows(2).map(|p| (p[0].min(p[1]), p[0].max(p[1]))).filter(|e| edges.contains(e)));
            }
        }
        let mut new = BTreeSet::new();
        for o in whole {
            if o.of >= a.faces.len() {
                new.insert(m.faces.len());
            }
            m.faces.push(o.face);
            m.face_mat.push(sources[o.of].mat);
            m.face_uv.push(sources[o.of].own.then(|| o.uv.iter().map(|p| p.as_vec2().to_array()).collect()));
        }
        m.remove_unused();
        if !m.faces.is_empty() && other_mat as usize >= m.materials.len() && !m.materials.is_empty() {
            m.set_material(&BTreeSet::new(), other_mat);
        }
        *self = m;
        new
    }
}

impl Poly {
    fn flat_and_convex(&self, near: f64) -> bool {
        let count = self.corners.len();
        let at = |i: usize| self.corners[i % count].p;
        (0..count).all(|i| {
            let (a, v, b) = (at(i), at(i + 1), at(i + 2));
            (self.plane.n.dot(v) - self.plane.w).abs() <= near && (v - a).cross(b - v).dot(self.plane.n) >= -near * (b - a).length()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh_ops::Projection;
    use crate::scene::Shape;
    use glam::{EulerRot, Quat, Vec2, Vec3};

    /// What is wrong with a solid: sides without a neighbour, and faces that are only a line.
    fn faults(m: &EditMesh) -> String {
        let mut sides: HashMap<(u32, u32), i32> = HashMap::new();
        for face in &m.faces {
            (0..face.len()).for_each(|i| *sides.entry((face[i], face[(i + 1) % face.len()])).or_default() += 1);
        }
        let open = sides.iter().filter(|((a, b), n)| **n != sides.get(&(*b, *a)).copied().unwrap_or(0)).count();
        let thin = (0..m.faces.len()).filter(|f| {
            let at = |i: usize| m.positions[m.faces[*f][i % m.faces[*f].len()] as usize];
            let long = (0..m.faces[*f].len()).map(|i| at(i).distance(at(i + 1))).fold(0.0, f32::max);
            2.0 * m.face_area(*f) < long * 5e-6
        }).count();
        if open + thin == 0 { String::new() } else { format!("{open} open sides, {thin} slivers in {} faces", m.faces.len()) }
    }

    fn volume(m: &EditMesh) -> f64 {
        m.faces.iter().enumerate().flat_map(|(f, face)| m.triangles(f).into_iter().map(move |t| t.map(|i| m.positions[face[i] as usize].as_dvec3()))).map(|[a, b, c]| a.dot(b.cross(c)) / 6.0).sum()
    }

    /// A wall of 4 x 3 m with bricks of 1 m a repeat.
    fn wall() -> EditMesh {
        let mut m = EditMesh::from_shape(Shape::Cube);
        m.positions.iter_mut().for_each(|p| *p *= Vec3::new(4.0, 3.0, 0.3));
        for f in 0..6 {
            m.project_uv(&[f].into(), Projection::Planar, 1.0);
        }
        m
    }

    #[test]
    fn a_hole_in_a_wall_leaves_its_texture_where_it_was() {
        let before = wall();
        let window = Mat4::from_scale_rotation_translation(Vec3::new(1.2, 2.0, 1.2), Quat::from_rotation_x(std::f32::consts::FRAC_PI_2), Vec3::new(0.7, 0.2, 0.0));
        let mut m = before.clone();
        let new = m.boolean(&EditMesh::from_shape(Shape::Cylinder), window, BoolOp::Subtract, 1);
        assert_eq!(faults(&m), "");
        assert!(!new.is_empty() && new.iter().all(|f| m.face_mat[*f] == 1), "the inside of the hole is of the other material");
        let mut large = 0.0;
        for f in (0..m.faces.len()).filter(|f| !new.contains(f)) {
            let n = m.face_normal(f);
            let old = (0..6).find(|o| before.face_normal(*o).dot(n) > 0.999).unwrap();
            // the old face says where each point is in the picture
            let at = |i: usize| (before.positions[before.faces[old][i] as usize], before.corner_uv(old, i));
            let ((a, ua), (b, ub), (c, uc)) = (at(0), at(1), at(3));
            for (i, v) in m.faces[f].iter().enumerate() {
                let d = m.positions[*v as usize] - a;
                let (s, t) = (d.dot(b - a) / (b - a).length_squared(), d.dot(c - a) / (c - a).length_squared());
                let should: Vec2 = ua + (ub - ua) * s + (uc - ua) * t;
                assert!(m.corner_uv(f, i).distance(should) < 1e-4, "face {f}: {} and not {should}", m.corner_uv(f, i));
            }
            large += if n.z > 0.9 { m.face_area(f) } else { 0.0 };
        }
        assert!((large - (12.0 - 3.0 * 0.36)).abs() < 1e-3, "{large}");
        // what the window does not touch is whole
        assert_eq!((0..m.faces.len()).filter(|f| m.face_normal(*f).z.abs() < 0.9 && !new.contains(f)).count(), 4);
        // and there are not many more pieces than corners in the window
        assert!(m.faces.len() - new.len() - 4 <= 2 * new.len(), "{} faces, {} new", m.faces.len(), new.len());
    }

    #[test]
    fn solids_at_random_stay_closed_and_their_volumes_add_up() {
        let mut seed = 7u32;
        let mut next = || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed >> 8) as f32 / (1 << 24) as f32
        };
        let shapes = [Shape::Cube, Shape::Cylinder, Shape::Cone, Shape::Sphere];
        let mut wrong = vec![];
        // (more of them, to look for what only seldom goes wrong: CRYO_STRESS=9000)
        let count: usize = std::env::var("CRYO_STRESS").ok().and_then(|v| v.parse().ok()).unwrap_or(60);
        for k in 0..count {
            let mut some = || EditMesh::from_shape(shapes[(next() * 3.99) as usize]);
            let (a, b) = (some(), some());
            // in some of them the sides are in line, as when they are placed with the grid
            let grid = k % 3 == 0;
            let turn = if grid { Quat::from_rotation_y(((next() * 4.0) as i32) as f32 * std::f32::consts::FRAC_PI_2) } else { Quat::from_euler(EulerRot::XYZ, next() * 6.0, next() * 6.0, next() * 6.0) };
            let step = |v: f32| if grid { ((v - 0.5) * 4.0).round() * 0.25 } else { (v - 0.5) * 0.8 };
            let xf = Mat4::from_scale_rotation_translation(Vec3::splat(if grid { 1.0 } else { 0.5 + next() }), turn, Vec3::new(step(next()), step(next()), step(next())));
            let of = |op| {
                let mut m = a.clone();
                m.boolean(&b, xf, op, 0);
                m
            };
            let (or, and, less) = (of(BoolOp::Union), of(BoolOp::Intersect), of(BoolOp::Subtract));
            for (name, m) in [("union", &or), ("intersection", &and), ("subtraction", &less)] {
                if !faults(m).is_empty() {
                    wrong.push(format!("{k} {name}: {}", faults(m)));
                }
            }
            let (va, vb) = (volume(&a), volume(&b) * xf.determinant() as f64);
            for (what, off) in [("a + b", volume(&or) + volume(&and) - va - vb), ("a - b", volume(&less) + volume(&and) - va)] {
                if off.abs() > 1e-4 {
                    wrong.push(format!("{k} {what}: {off:.5}"));
                }
            }
        }
        assert!(wrong.is_empty(), "{} wrong:\n{}", wrong.len(), wrong.join("\n"));
    }

    #[test]
    fn a_house_is_made_with_many_cuts() {
        let cube = EditMesh::from_shape(Shape::Cube);
        let block = |size: Vec3, at: Vec3| Mat4::from_scale_rotation_translation(size, Quat::IDENTITY, at);
        let mut m = EditMesh::from_shape(Shape::Cube);
        m.positions.iter_mut().for_each(|p| *p *= Vec3::new(8.0, 3.0, 6.0));
        // the room, a door down to the floor, a row of windows through two walls, and a step
        m.boolean(&cube, block(Vec3::new(7.6, 2.6, 5.6), Vec3::ZERO), BoolOp::Subtract, 0);
        assert_eq!(m.faces.len(), 12, "a box inside of a box");
        m.boolean(&cube, block(Vec3::new(1.0, 2.0, 0.4), Vec3::new(-3.0, -0.3, 2.9)), BoolOp::Subtract, 0);
        assert_eq!(faults(&m), "");
        for i in 0..5 {
            m.boolean(&cube, block(Vec3::new(0.8, 1.0, 8.0), Vec3::new(-1.6 + i as f32 * 1.2, 0.3, 0.0)), BoolOp::Subtract, 0);
            assert_eq!(faults(&m), "", "window {i}");
        }
        m.boolean(&cube, block(Vec3::new(1.4, 0.2, 0.6), Vec3::new(-3.0, -1.4, 3.3)), BoolOp::Union, 0);
        assert_eq!(faults(&m), "");
        let walls = 8.0 * 3.0 * 6.0 - 7.6 * 2.6 * 5.6;
        let holes = 1.0 * 2.0 * 0.2 + 5.0 * 2.0 * 0.8 * 1.0 * 0.2;
        assert!((volume(&m) - (walls - holes + 1.4 * 0.2 * 0.6)).abs() < 1e-4, "{}", volume(&m));
        assert!(m.faces.len() < 135, "{} faces", m.faces.len());
    }

    #[test]
    fn solids_with_many_faces_are_cut_too() {
        let mut ball = EditMesh::from_shape(Shape::Sphere);
        for _ in 0..3 {
            ball.subdivide(&(0..ball.faces.len()).collect());
            ball.positions.iter_mut().for_each(|p| *p = p.normalize() * 0.5);
        }
        let place = Mat4::from_translation(Vec3::new(0.31, 0.12, 0.05));
        let whole = volume(&ball);
        let mut sum = 0.0;
        for op in [BoolOp::Subtract, BoolOp::Intersect, BoolOp::Union] {
            let (mut m, start) = (ball.clone(), std::time::Instant::now());
            m.boolean(&ball, place, op, 0);
            eprintln!("{} faces, {op:?}: {:.0} ms", ball.faces.len(), start.elapsed().as_secs_f32() * 1000.0);
            assert_eq!(faults(&m), "", "{op:?}");
            sum += volume(&m) * if op == BoolOp::Intersect { 2.0 } else { 1.0 };
        }
        // a - b, twice what both have, and a + b: twice a and once b
        assert!((sum - 3.0 * whole).abs() < 1e-4, "{sum} {whole}");
    }

    #[test]
    fn seams_and_what_is_far_stay() {
        let mut m = wall();
        let seams: Vec<(u32, u32)> = m.edges().into_iter().filter(|(a, b)| m.positions[*a as usize].x > 0.0 && m.positions[*b as usize].x > 0.0).collect();
        m.set_seams(seams, true);
        let long = |m: &EditMesh| m.seams.iter().map(|(a, b)| m.positions[*a as usize].distance(m.positions[*b as usize])).sum::<f32>();
        let before = long(&m);
        // a bite at the edge of the wall cuts one of the seams in two
        let bite = Mat4::from_scale_rotation_translation(Vec3::new(1.0, 1.0, 2.0), Quat::IDENTITY, Vec3::new(2.0, 0.0, 0.0));
        m.boolean(&EditMesh::from_shape(Shape::Cube), bite, BoolOp::Subtract, 0);
        assert_eq!(faults(&m), "");
        assert!((long(&m) - (before - 2.0)).abs() < 1e-3, "{before} {}", long(&m));
        // a cone that touches the wall of a box, right in the middle of it, takes nothing from it
        let mut m = EditMesh::from_shape(Shape::Cube);
        m.boolean(&EditMesh::from_shape(Shape::Cone), Mat4::from_translation(Vec3::new(0.0, 0.5, 1.0)), BoolOp::Subtract, 0);
        assert!(faults(&m).is_empty() && (volume(&m) - 1.0).abs() < 1e-6 && m.faces.len() == 6, "{} {}", faults(&m), volume(&m));
        // nothing happens to a solid that is far away
        let same = wall();
        let mut m = same.clone();
        m.boolean(&EditMesh::from_shape(Shape::Sphere), Mat4::from_translation(Vec3::X * 9.0), BoolOp::Subtract, 0);
        assert_eq!((m.faces.len(), m.positions.len()), (6, 8));
        assert_eq!(m.face_uv.iter().flatten().count(), 6);
    }
}
