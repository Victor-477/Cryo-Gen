//! Laying a mesh flat, for a picture to be painted or put on it: where it is cut (its seams, and
//! where there is no other way), how each piece unfolds, and how the parts share the picture.
//!
//! What only folds, like a box or a cone, opens like cardboard: nothing is stretched. What is
//! round is first cut open and then pressed flat, changing its triangles as little as it can.

use crate::mesh_edit::EditMesh;
use glam::{DVec2, Vec2, Vec3};
use std::collections::{BTreeSet, BinaryHeap, HashMap, HashSet, VecDeque};

type Edge = (u32, u32);
/// Where an edge begins in a face: the face and the corner.
type Side = (usize, usize);

/// Faces that meet at a larger angle than this (in degrees) are folded, not pressed flat as one.
const SHARP: f32 = 40.0;
/// What would be stretched more than this as one sheet is folded where it bends the most.
const MOST: f64 = 3.0;
/// A tip narrower than this (what is missing around it, in degrees) is cut open.
const TIP: f32 = 60.0;
/// How far from flat a piece may be and still be unfolded as it is (part of its size).
const FLAT: f64 = 1e-3;

fn key(a: u32, b: u32) -> Edge {
    (a.min(b), a.max(b))
}

/// Sets of things that are joined two by two.
struct Sets(Vec<usize>);

impl Sets {
    fn new(n: usize) -> Sets {
        Sets((0..n).collect())
    }
    fn of(&mut self, mut i: usize) -> usize {
        while self.0[i] != i {
            self.0[i] = self.0[self.0[i]];
            i = self.0[i];
        }
        i
    }
    fn join(&mut self, a: usize, b: usize) -> bool {
        let (a, b) = (self.of(a), self.of(b));
        self.0[a.max(b)] = a.min(b);
        a != b
    }
    /// The members of each set, in order.
    fn groups(&mut self) -> Vec<Vec<usize>> {
        let mut out: Vec<Vec<usize>> = vec![];
        let mut place: HashMap<usize, usize> = HashMap::new();
        for i in 0..self.0.len() {
            let r = self.of(i);
            let g = *place.entry(r).or_insert_with(|| {
                out.push(vec![]);
                out.len() - 1
            });
            out[g].push(i);
        }
        out
    }
}

/// Faces laid flat: where each corner is, in metres, x to the right and y up.
#[derive(Clone)]
struct Piece {
    faces: Vec<usize>,
    at: Vec<Vec<DVec2>>,
}

/// Two faces that share an edge that is not cut.
struct Joint {
    a: Side,
    b: Side,
    edge: Edge,
    length: f32,
    /// How much the surface turns there, in degrees.
    bend: f32,
}

/// The faces being unfolded, known here by their place in `faces`.
struct Work<'a> {
    mesh: &'a EditMesh,
    faces: Vec<usize>,
    normals: Vec<Vec3>,
    areas: Vec<f32>,
    /// The triangles of each face, by its corners.
    split: Vec<Vec<[usize; 3]>>,
    joints: Vec<Joint>,
    /// The joints of each face.
    around: Vec<Vec<usize>>,
    /// Overlaps smaller than this are only rounding.
    slack: f64,
}

/// To the right and up on a face, seen from outside.
fn frame(n: Vec3) -> (Vec3, Vec3) {
    let up = if n.y.abs() > 0.95 { Vec3::NEG_Z * n.y.signum() } else { Vec3::Y };
    let right = up.cross(n).normalize_or(Vec3::X);
    (right, n.cross(right))
}

fn turn(v: DVec2, r: DVec2) -> DVec2 {
    DVec2::new(v.x * r.x - v.y * r.y, v.x * r.y + v.y * r.x)
}

/// The turn that brings the first vectors nearest to the second ones.
fn best_turn(pairs: impl Iterator<Item = (DVec2, DVec2, f64)>) -> DVec2 {
    pairs.fold(DVec2::ZERO, |s, (from, to, w)| s + w * DVec2::new(from.dot(to), from.perp_dot(to))).normalize_or(DVec2::X)
}

/// Whether two triangles cover some of the same place.
fn cross(a: &[DVec2; 3], b: &[DVec2; 3], slack: f64) -> bool {
    for t in [a, b] {
        for i in 0..3 {
            let n = (t[(i + 1) % 3] - t[i]).perp().normalize_or_zero();
            let span = |t: &[DVec2; 3]| t.iter().map(|p| p.dot(n)).fold((f64::INFINITY, f64::NEG_INFINITY), |s, v| (s.0.min(v), s.1.max(v)));
            let (sa, sb) = (span(a), span(b));
            if n == DVec2::ZERO || sa.1 - sb.0 <= slack || sb.1 - sa.0 <= slack {
                return false;
            }
        }
    }
    true
}

fn area(t: &[DVec2; 3]) -> f64 {
    (t[1] - t[0]).perp_dot(t[2] - t[0]) * 0.5
}

/// Faces that were laid down, in triangles. `split` is how each one is divided.
fn triangles<'a>(split: impl Iterator<Item = &'a Vec<[usize; 3]>> + 'a, at: &'a [Vec<DVec2>]) -> impl Iterator<Item = [DVec2; 3]> + 'a {
    split.zip(at).flat_map(|(s, c)| s.iter().map(move |t| t.map(|i| c[i])))
}

fn bounds(points: impl Iterator<Item = DVec2>) -> (DVec2, DVec2) {
    points.fold((DVec2::INFINITY, DVec2::NEG_INFINITY), |(lo, hi), p| (lo.min(p), hi.max(p)))
}

/// Whether some of the triangles lie over others.
fn folds_over(tris: &[[DVec2; 3]], slack: f64) -> bool {
    let mut order: Vec<(DVec2, DVec2, usize)> = tris.iter().map(|t| bounds(t.iter().copied())).enumerate().map(|(i, (lo, hi))| (lo, hi, i)).collect();
    order.sort_by(|a, b| a.0.x.total_cmp(&b.0.x));
    (0..order.len()).any(|i| {
        let (_, hi, a) = order[i];
        order[i + 1..].iter().take_while(|o| o.0.x < hi.x).any(|(lo, top, b)| lo.y < hi.y && order[i].0.y < top.y && cross(&tris[a], &tris[*b], slack))
    })
}

/// Springs between points, for finding where they rest.
struct Springs {
    count: usize,
    list: Vec<(usize, usize, f64)>,
    /// Those that stay where they are.
    held: Vec<bool>,
}

impl Springs {
    /// Moves the points to where the springs and the pulls balance (conjugate gradients).
    fn rest(&self, pull: &[DVec2], x: &mut [DVec2]) {
        let free = |i: usize| !self.held[i];
        let apply = |x: &[DVec2]| {
            let mut out = vec![DVec2::ZERO; self.count];
            for &(a, b, w) in &self.list {
                let d = (x[a] - x[b]) * w;
                out[a] += d;
                out[b] -= d;
            }
            out
        };
        let mut stiff = vec![0.0; self.count];
        for &(a, b, w) in &self.list {
            stiff[a] += w;
            stiff[b] += w;
        }
        let now = apply(x);
        let mut left: Vec<DVec2> = (0..self.count).map(|i| if free(i) { pull[i] - now[i] } else { DVec2::ZERO }).collect();
        let soft = |r: &[DVec2]| -> Vec<DVec2> { r.iter().zip(&stiff).map(|(r, s)| *r / s.max(1e-12)).collect() };
        let dot = |a: &[DVec2], b: &[DVec2]| a.iter().zip(b).fold(DVec2::ZERO, |s, (a, b)| s + *a * *b);
        let part = |a: DVec2, b: DVec2| DVec2::new(if b.x.abs() > 1e-300 { a.x / b.x } else { 0.0 }, if b.y.abs() > 1e-300 { a.y / b.y } else { 0.0 });
        let mut z = soft(&left);
        let mut way = z.clone();
        let mut size = dot(&left, &z);
        let enough = size.max_element() * 1e-9;
        for _ in 0..self.count.clamp(20, 400) {
            if size.max_element() <= enough.max(1e-24) {
                break;
            }
            let mut moved = apply(&way);
            moved.iter_mut().enumerate().filter(|(i, _)| !free(*i)).for_each(|(_, m)| *m = DVec2::ZERO);
            let step = part(size, dot(&way, &moved));
            for i in 0..self.count {
                x[i] += way[i] * step;
                left[i] -= moved[i] * step;
            }
            z = soft(&left);
            let new = dot(&left, &z);
            let keep = part(new, size);
            size = new;
            way.iter_mut().zip(&z).for_each(|(w, z)| *w = *z + *w * keep);
        }
    }
}

/// A piece of surface that is one sheet without holes: its triangles, over points that corners
/// share.
struct Sheet {
    /// The point of each corner of each face.
    points: Vec<Vec<usize>>,
    count: usize,
    /// Triangles: their points, how they are when nothing stretches them, and the weights of the
    /// edges opposite to each corner.
    tris: Vec<([usize; 3], [DVec2; 3], [f64; 3])>,
    springs: Springs,
}

impl Sheet {
    fn new(work: &Work, faces: &[usize], points: Vec<Vec<usize>>, count: usize) -> Sheet {
        let mut tris = vec![];
        let mut list = vec![];
        for (f, own) in faces.iter().zip(&points) {
            let corner = |i: usize| work.position((*f, i)).as_dvec3();
            for t in &work.split[*f] {
                let [a, b, c] = t.map(corner);
                let x = (b - a).normalize_or_zero();
                let along = (c - a).dot(x);
                let rest = [DVec2::ZERO, DVec2::new((b - a).length(), 0.0), DVec2::new(along, ((c - a).length_squared() - along * along).max(0.0).sqrt())];
                let weight = |k: usize| {
                    let (p, q) = (rest[(k + 1) % 3] - rest[k], rest[(k + 2) % 3] - rest[k]);
                    (p.dot(q) / p.perp_dot(q).abs().max(1e-12)).clamp(0.02, 20.0)
                };
                let w = [weight(0), weight(1), weight(2)];
                let at = t.map(|i| own[i]);
                (0..3).for_each(|k| list.push((at[(k + 1) % 3], at[(k + 2) % 3], w[k])));
                tris.push((at, rest, w));
            }
        }
        // (an edge between two triangles is one spring)
        list.iter_mut().for_each(|(a, b, _)| (*a, *b) = (*a.min(b), *a.max(b)));
        list.sort_unstable_by_key(|(a, b, _)| (*a, *b));
        list.dedup_by(|next, one| {
            let same = (next.0, next.1) == (one.0, one.1);
            one.2 += if same { next.2 } else { 0.0 };
            same
        });
        Sheet { points, count, tris, springs: Springs { count, list, held: vec![false; count] } }
    }

    /// Turns each triangle as it lies and lets the points rest between them, some times or until
    /// they hardly move.
    fn press(&self, x: &mut [DVec2], turns: &mut [DVec2], times: usize) {
        let (lo, hi) = bounds(x.iter().copied());
        let still = (hi - lo).length() * 2e-5;
        for _ in 0..times {
            let before = x.to_vec();
            let mut pull = vec![DVec2::ZERO; self.count];
            for ((at, rest, w), r) in self.tris.iter().zip(turns.iter()) {
                for k in 0..3 {
                    let (a, b) = ((k + 1) % 3, (k + 2) % 3);
                    let d = turn(rest[a] - rest[b], *r) * w[k];
                    pull[at[a]] += d;
                    pull[at[b]] -= d;
                }
            }
            self.springs.rest(&pull, x);
            self.look(x, turns);
            // (as a whole they may drift: only what moves among themselves counts)
            let drift = x[0] - before[0];
            if x.iter().zip(&before).all(|(a, b)| (*a - *b - drift).length() < still) {
                break;
            }
        }
    }

    /// How each triangle is turned now.
    fn look(&self, x: &[DVec2], turns: &mut [DVec2]) {
        for ((at, rest, w), r) in self.tris.iter().zip(turns) {
            *r = best_turn((0..3).map(|k| {
                let (a, b) = ((k + 1) % 3, (k + 2) % 3);
                (rest[a] - rest[b], x[at[a]] - x[at[b]], w[k])
            }));
        }
    }

    /// Whether every triangle shows its outside and none lies over another.
    fn good(&self, x: &[DVec2], slack: f64) -> bool {
        let tris: Vec<[DVec2; 3]> = self.tris.iter().map(|t| t.0.map(|p| x[p])).collect();
        tris.iter().zip(&self.tris).all(|(t, (_, rest, _))| area(t) > 0.02 * area(rest)) && !folds_over(&tris, slack)
    }

    /// How many times longer or shorter an edge is than it should be, at the most.
    fn stretch(&self, x: &[DVec2]) -> f64 {
        let edges = self.tris.iter().flat_map(|(at, rest, _)| (0..3).map(move |k| (x[at[k]].distance(x[at[(k + 1) % 3]]), rest[k].distance(rest[(k + 1) % 3]))));
        edges.map(|(now, real)| (now / real.max(1e-12)).max(real / now.max(1e-12))).fold(1.0, f64::max)
    }

    /// The points spread inside a circle: always without folds, but stretched.
    fn round(&self) -> Option<Vec<DVec2>> {
        let mut next: HashMap<usize, (usize, f64)> = HashMap::new();
        let mut sides: HashMap<(usize, usize), f64> = HashMap::new();
        for (at, rest, _) in &self.tris {
            for k in 0..3 {
                let (a, b) = (at[k], at[(k + 1) % 3]);
                if sides.remove(&(b, a)).is_none() {
                    sides.insert((a, b), rest[k].distance(rest[(k + 1) % 3]));
                }
            }
        }
        for ((a, b), long) in &sides {
            next.insert(*a, (*b, *long));
        }
        let round: f64 = sides.values().sum();
        let first = *next.keys().min()?;
        let mut x = vec![DVec2::ZERO; self.count];
        let mut held = vec![false; self.count];
        let (mut at, mut gone) = (first, 0.0);
        for _ in 0..sides.len() {
            if std::mem::replace(&mut held[at], true) {
                return None;
            }
            x[at] = DVec2::from_angle(gone / round * std::f64::consts::TAU) * round / std::f64::consts::TAU;
            let (b, long) = next.get(&at)?;
            (at, gone) = (*b, gone + long);
        }
        if at != first {
            return None;
        }
        let even = Springs { count: self.count, list: self.springs.list.iter().map(|(a, b, _)| (*a, *b, 1.0)).collect(), held };
        even.rest(&vec![DVec2::ZERO; self.count], &mut x);
        Some(x)
    }

    fn piece(&self, faces: &[usize], x: &[DVec2]) -> (Piece, f64) {
        (Piece { faces: faces.to_vec(), at: self.points.iter().map(|c| c.iter().map(|p| x[*p]).collect()).collect() }, self.stretch(x))
    }
}

impl<'a> Work<'a> {
    fn new(mesh: &'a EditMesh, faces: Vec<usize>) -> Work<'a> {
        let normals: Vec<Vec3> = faces.iter().map(|f| mesh.face_normal(*f)).collect();
        let areas = faces.iter().map(|f| mesh.face_area(*f)).collect();
        let split = faces.iter().map(|f| mesh.triangles(*f)).collect();
        let mut sides: HashMap<Edge, Vec<Side>> = HashMap::new();
        let mut order = vec![];
        for (i, f) in faces.iter().enumerate() {
            let face = &mesh.faces[*f];
            for c in 0..face.len() {
                let e = key(face[c], face[(c + 1) % face.len()]);
                let list = sides.entry(e).or_default();
                if list.is_empty() {
                    order.push(e);
                }
                list.push((i, c));
            }
        }
        let mut joints = vec![];
        let mut around = vec![vec![]; faces.len()];
        for edge in order {
            let [a, b] = sides[&edge][..] else { continue };
            let from = |s: Side| mesh.faces[faces[s.0]][s.1];
            if a.0 == b.0 || from(a) == from(b) || mesh.seams.contains(&edge) {
                continue;
            }
            around[a.0].push(joints.len());
            around[b.0].push(joints.len());
            let length = mesh.positions[edge.0 as usize].distance(mesh.positions[edge.1 as usize]);
            joints.push(Joint { a, b, edge, length, bend: normals[a.0].angle_between(normals[b.0]).to_degrees() });
        }
        let (lo, hi) = faces.iter().flat_map(|f| &mesh.faces[*f]).map(|v| mesh.positions[*v as usize]).fold((Vec3::INFINITY, Vec3::NEG_INFINITY), |(lo, hi), p| (lo.min(p), hi.max(p)));
        Work { mesh, faces, normals, areas, split, joints, around, slack: (hi - lo).length().max(1e-6) as f64 * 1e-4 }
    }

    fn corners(&self, f: usize) -> &[u32] {
        &self.mesh.faces[self.faces[f]]
    }

    fn position(&self, s: Side) -> Vec3 {
        let face = self.corners(s.0);
        self.mesh.positions[face[s.1 % face.len()] as usize]
    }

    /// A face flat by itself, upright.
    fn lone(&self, f: usize) -> Vec<DVec2> {
        let (right, up) = frame(self.normals[f]);
        (0..self.corners(f).len()).map(|i| self.position((f, i))).map(|p| DVec2::new(p.dot(right) as f64, p.dot(up) as f64)).collect()
    }

    /// The faces pressed flat as one sheet and how much that stretches them, or `None` when they
    /// do not fit as one. They are joined only where they turn by less than `bend`.
    fn flatten(&self, faces: &[usize], bend: f32) -> Option<(Piece, f64)> {
        if let [f] = faces {
            return Some((Piece { faces: vec![*f], at: vec![self.lone(*f)] }, 1.0));
        }
        let place: HashMap<usize, usize> = faces.iter().enumerate().map(|(i, f)| (*f, i)).collect();
        let soft: Vec<usize> = (0..self.joints.len()).filter(|j| self.joints[*j].bend <= bend && place.contains_key(&self.joints[*j].a.0)).filter(|j| place.contains_key(&self.joints[*j].b.0)).collect();
        let cut = self.cuts(faces, &soft);
        let whole: Vec<usize> = soft.into_iter().filter(|j| !cut.contains(j)).collect();
        // corners that are the same point: those joined around a vertex by what is not cut
        let first: Vec<usize> = faces.iter().scan(0, |n, f| Some(std::mem::replace(n, *n + self.corners(*f).len()))).collect();
        let total = first.last()? + self.corners(*faces.last()?).len();
        let mut same = Sets::new(total);
        let corner = |s: Side| first[place[&s.0]] + s.1 % self.corners(s.0).len();
        for j in &whole {
            let Joint { a, b, .. } = &self.joints[*j];
            same.join(corner(*a), corner((b.0, b.1 + 1)));
            same.join(corner((a.0, a.1 + 1)), corner(*b));
        }
        let mut number: HashMap<usize, usize> = HashMap::new();
        let points: Vec<Vec<usize>> = faces.iter().enumerate().map(|(i, f)| {
            (0..self.corners(*f).len()).map(|c| {
                let next = number.len();
                *number.entry(same.of(first[i] + c)).or_insert(next)
            }).collect()
        }).collect();
        let count = number.len();
        // a sheet without holes has one more point and face than edges
        if count + faces.len() != total - whole.len() + 1 {
            return None;
        }
        // each face beside the one before it, as if nothing was bent
        let mut at: Vec<Option<Vec<DVec2>>> = vec![None; faces.len()];
        let start = (0..faces.len()).max_by(|a, b| self.areas[faces[*a]].total_cmp(&self.areas[faces[*b]]).then(b.cmp(a)))?;
        let mut links: Vec<Vec<usize>> = vec![vec![]; faces.len()];
        for j in &whole {
            links[place[&self.joints[*j].a.0]].push(*j);
            links[place[&self.joints[*j].b.0]].push(*j);
        }
        at[start] = Some(self.lone(faces[start]));
        let mut queue = VecDeque::from([start]);
        while let Some(i) = queue.pop_front() {
            for j in &links[i] {
                let (here, there) = self.sides(*j, faces[i]);
                let k = place[&there.0];
                if at[k].is_none() {
                    let placed = self.beside(at[i].as_ref()?, here, &[self.lone(there.0)], 0, there);
                    at[k] = placed.into_iter().next();
                    queue.push_back(k);
                }
            }
        }
        let at: Vec<Vec<DVec2>> = at.into_iter().collect::<Option<_>>()?;
        let (mut mean, mut times) = (vec![DVec2::ZERO; count], vec![0.0; count]);
        for (p, q) in points.iter().flatten().zip(at.iter().flatten()) {
            mean[*p] += *q;
            times[*p] += 1.0;
        }
        mean.iter_mut().zip(&times).for_each(|(m, n)| *m /= *n);
        let (lo, hi) = bounds(mean.iter().copied());
        let apart = points.iter().flatten().zip(at.iter().flatten()).map(|(p, q)| mean[*p].distance(*q)).fold(0.0, f64::max);
        let sheet = Sheet::new(self, faces, points, count);
        if apart <= FLAT * (hi - lo).length() {
            return sheet.good(&mean, self.slack).then(|| sheet.piece(faces, &mean));
        }
        // round: from how the faces came to lie, or from a circle when that folds
        let mut turns = vec![DVec2::X; sheet.tris.len()];
        let laid = triangles(faces.iter().map(|f| &self.split[*f]), &at).collect::<Vec<_>>();
        for ((t, now), r) in sheet.tris.iter().zip(&laid).zip(&mut turns) {
            *r = best_turn((0..3).map(|k| (t.1[(k + 1) % 3] - t.1[k], now[(k + 1) % 3] - now[k], 1.0)));
        }
        sheet.press(&mut mean, &mut turns, 40);
        if sheet.good(&mean, self.slack) {
            return Some(sheet.piece(faces, &mean));
        }
        let mut x = sheet.round()?;
        sheet.look(&x, &mut turns);
        let mut last = sheet.good(&x, self.slack).then(|| x.clone());
        for _ in 0..12 {
            sheet.press(&mut x, &mut turns, 3);
            if !sheet.good(&x, self.slack) {
                break;
            }
            last = Some(x.clone());
        }
        last.map(|x| sheet.piece(faces, &x))
    }

    /// The side of a joint that is in a face, and the other one.
    fn sides(&self, j: usize, f: usize) -> (Side, Side) {
        let Joint { a, b, .. } = &self.joints[j];
        if a.0 == f { (*a, *b) } else { (*b, *a) }
    }

    /// Faces moved so that a side of theirs lies on a side of a face that is placed.
    fn beside(&self, placed: &[DVec2], here: Side, faces: &[Vec<DVec2>], which: usize, there: Side) -> Vec<Vec<DVec2>> {
        let side = |c: &[DVec2], i: usize| (c[i], c[(i + 1) % c.len()]);
        let (a, b) = side(placed, here.1);
        let (q, p) = side(&faces[which], there.1);
        let r = best_turn([(q - p, b - a, 1.0)].into_iter());
        let (from, to) = ((p + q) * 0.5, (a + b) * 0.5);
        faces.iter().map(|c| c.iter().map(|v| to + turn(*v - from, r)).collect()).collect()
    }

    /// The joints to cut so that the faces become one sheet without holes or narrow tips.
    fn cuts(&self, faces: &[usize], soft: &[usize]) -> HashSet<usize> {
        let mut links: HashMap<u32, Vec<(u32, usize)>> = HashMap::new();
        for j in soft {
            let (a, b) = self.joints[*j].edge;
            links.entry(a).or_default().push((b, *j));
            links.entry(b).or_default().push((a, *j));
        }
        let joined: HashSet<Edge> = soft.iter().map(|j| self.joints[*j].edge).collect();
        // the border, in loops
        let mut verts: Vec<u32> = faces.iter().flat_map(|f| self.corners(*f)).copied().collect();
        verts.sort_unstable();
        verts.dedup();
        let index = |v: u32| verts.binary_search(&v).unwrap();
        let mut loops = Sets::new(verts.len());
        let mut open: BTreeSet<u32> = BTreeSet::new();
        for f in faces {
            let c = self.corners(*f);
            for i in 0..c.len() {
                let (a, b) = (c[i], c[(i + 1) % c.len()]);
                if !joined.contains(&key(a, b)) {
                    loops.join(index(a), index(b));
                    open.extend([a, b]);
                }
            }
        }
        let place = |v: u32| self.mesh.positions[v as usize];
        let (lo, hi) = verts.iter().map(|v| place(*v)).fold((Vec3::INFINITY, Vec3::NEG_INFINITY), |(lo, hi), p| (lo.min(p), hi.max(p)));
        // the shortest way between two sets, a little rather behind than in front
        let way = |from: &BTreeSet<u32>, to: &dyn Fn(u32) -> bool| -> Option<(u32, Vec<(u32, usize)>)> {
            #[derive(PartialEq)]
            struct Next(f32, u32);
            impl Eq for Next {}
            impl PartialOrd for Next {
                fn partial_cmp(&self, o: &Next) -> Option<std::cmp::Ordering> {
                    Some(self.cmp(o))
                }
            }
            impl Ord for Next {
                fn cmp(&self, o: &Next) -> std::cmp::Ordering {
                    o.0.total_cmp(&self.0).then(o.1.cmp(&self.1))
                }
            }
            let mut best: HashMap<u32, (f32, Option<(u32, usize)>)> = from.iter().map(|v| (*v, (0.0, None))).collect();
            let mut queue: BinaryHeap<Next> = from.iter().map(|v| Next(0.0, *v)).collect();
            while let Some(Next(far, v)) = queue.pop() {
                if far > best[&v].0 {
                    continue;
                }
                if to(v) {
                    let mut list = vec![];
                    let mut at = v;
                    while let Some((before, j)) = best[&at].1 {
                        list.push((at, j));
                        at = before;
                    }
                    return Some((v, list));
                }
                for (w, j) in links.get(&v).into_iter().flatten() {
                    let front = (place(v).z.max(place(*w).z) - lo.z) / (hi.z - lo.z).max(1e-6);
                    let far = far + self.joints[*j].length * (1.0 + 0.3 * front);
                    if best.get(w).is_none_or(|b| far < b.0) {
                        best.insert(*w, (far, Some((v, *j))));
                        queue.push(Next(far, *w));
                    }
                }
            }
            None
        };
        let mut cut: HashSet<usize> = HashSet::new();
        if open.is_empty() {
            // closed: from the lowest to the highest place
            let by_height = |a: &&u32, b: &&u32| place(**a).y.total_cmp(&place(**b).y);
            let (Some(low), Some(high)) = (verts.iter().min_by(by_height).copied(), verts.iter().max_by(by_height).copied()) else { return cut };
            if let Some((_, list)) = way(&BTreeSet::from([low]), &|v| v == high) {
                open.insert(low);
                for (v, j) in list {
                    open.insert(v);
                    cut.insert(j);
                    let (a, b) = self.joints[j].edge;
                    loops.join(index(a), index(b));
                }
            }
        }
        // one border out of several
        loop {
            let Some(one) = open.iter().next().map(|v| loops.of(index(*v))) else { break };
            let (mine, others): (BTreeSet<u32>, BTreeSet<u32>) = open.iter().partition(|v| loops.of(index(**v)) == one);
            if others.is_empty() {
                break;
            }
            let Some((_, list)) = way(&mine, &|v| others.contains(&v)) else { break };
            for (v, j) in list {
                open.insert(v);
                cut.insert(j);
                let (a, b) = self.joints[j].edge;
                loops.join(index(a), index(b));
            }
        }
        // tips
        let mut angles: HashMap<u32, f32> = HashMap::new();
        for f in faces {
            let n = self.corners(*f).len();
            for i in 0..n {
                let (p, a, b) = (self.position((*f, i)), self.position((*f, i + 1)), self.position((*f, i + n - 1)));
                *angles.entry(self.corners(*f)[i]).or_default() += (a - p).angle_between(b - p).to_degrees();
            }
        }
        for v in &verts {
            if !open.contains(v) && angles[v] < 360.0 - TIP {
                let Some((_, list)) = way(&open, &|w| w == *v) else { continue };
                for (v, j) in list {
                    open.insert(v);
                    cut.insert(j);
                }
            }
        }
        self.open_handles(faces, soft, &mut cut);
        cut
    }

    /// Cuts through what is still like a handle or a ring.
    fn open_handles(&self, faces: &[usize], soft: &[usize], cut: &mut HashSet<usize>) {
        let mut tree = Sets::new(self.faces.len());
        let left: Vec<usize> = soft.iter().copied().filter(|j| !cut.contains(j)).filter(|j| !tree.join(self.joints[*j].a.0, self.joints[*j].b.0)).collect();
        let joined: HashSet<Edge> = soft.iter().filter(|j| !cut.contains(j)).map(|j| self.joints[*j].edge).collect();
        // what ends nowhere is not needed
        let mut degree: HashMap<u32, usize> = HashMap::new();
        for f in faces {
            let c = self.corners(*f);
            for i in 0..c.len() {
                let (a, b) = (c[i], c[(i + 1) % c.len()]);
                if !joined.contains(&key(a, b)) {
                    // (the border holds: it never comes to one)
                    *degree.entry(a).or_default() += 1000;
                    *degree.entry(b).or_default() += 1000;
                }
            }
        }
        for j in &left {
            let (a, b) = self.joints[*j].edge;
            *degree.entry(a).or_default() += 1;
            *degree.entry(b).or_default() += 1;
        }
        let mut left: BTreeSet<usize> = left.into_iter().collect();
        loop {
            let loose: Vec<usize> = left.iter().copied().filter(|j| [self.joints[*j].edge.0, self.joints[*j].edge.1].iter().any(|v| degree[v] <= 1)).collect();
            if loose.is_empty() {
                break;
            }
            for j in loose {
                let (a, b) = self.joints[j].edge;
                for v in [a, b] {
                    *degree.get_mut(&v).unwrap() -= 1;
                }
                left.remove(&j);
            }
        }
        cut.extend(left);
    }

    /// Everything laid flat, in as few parts as folding allows.
    fn parts(&self) -> Vec<Piece> {
        let mut pieces: Vec<Piece> = vec![];
        let mut todo = vec![((0..self.faces.len()).collect::<Vec<_>>(), SHARP)];
        while let Some((faces, bend)) = todo.pop() {
            for group in self.smooth(&faces, bend) {
                let flat = self.flatten(&group, bend);
                if let Some((piece, _)) = flat.as_ref().filter(|(_, stretch)| *stretch <= MOST) {
                    pieces.push(piece.clone());
                    continue;
                }
                let chosen: HashSet<usize> = group.iter().copied().collect();
                let most = self.joints.iter().filter(|j| j.bend <= bend && chosen.contains(&j.a.0) && chosen.contains(&j.b.0)).map(|j| j.bend).fold(0.0, f32::max);
                match flat {
                    _ if most > 2.0 => todo.push((group, most * 0.6)),
                    Some((piece, _)) => pieces.push(piece),
                    None => pieces.extend(group.iter().map(|f| Piece { faces: vec![*f], at: vec![self.lone(*f)] })),
                }
            }
        }
        // (from the first face on, whatever the order they were done in)
        pieces.sort_by_key(|p| p.faces[0]);
        self.join(pieces)
    }

    /// The groups of faces that are joined where the surface turns by less than `bend`.
    fn smooth(&self, faces: &[usize], bend: f32) -> Vec<Vec<usize>> {
        let mut place = vec![usize::MAX; self.faces.len()];
        faces.iter().enumerate().for_each(|(i, f)| place[*f] = i);
        let mut sets = Sets::new(faces.len());
        for j in self.joints.iter().filter(|j| j.bend <= bend) {
            let (a, b) = (place[j.a.0], place[j.b.0]);
            if a != usize::MAX && b != usize::MAX {
                sets.join(a, b);
            }
        }
        sets.groups().into_iter().map(|g| g.into_iter().map(|i| faces[i]).collect()).collect()
    }

    /// Puts pieces beside each other along the edges they share, as long as none lies over
    /// another.
    fn join(&self, pieces: Vec<Piece>) -> Vec<Piece> {
        let mut home = vec![(0, 0); self.faces.len()];
        for (p, piece) in pieces.iter().enumerate() {
            piece.faces.iter().enumerate().for_each(|(i, f)| home[*f] = (p, i));
        }
        // the largest first, rather one that stands than one that lies, and the front before the
        // others of its size
        let size: Vec<f32> = pieces.iter().map(|p| p.faces.iter().map(|f| self.areas[*f]).sum()).collect();
        let facing: Vec<Vec3> = pieces.iter().map(|p| p.faces.iter().map(|f| self.normals[*f] * self.areas[*f]).sum::<Vec3>().normalize_or_zero()).collect();
        let largest = size.iter().copied().fold(0.0, f32::max).max(1e-12);
        let rank = |p: usize| ((size[p] / largest * (1.0 - 0.7 * facing[p].y.abs()) * 1000.0).round() as i64, (facing[p].z * 1000.0) as i64);
        let mut order: Vec<usize> = (0..pieces.len()).collect();
        order.sort_by_key(|p| (std::cmp::Reverse(rank(*p)), *p));
        let mut done = vec![false; pieces.len()];
        let mut parts = vec![];
        for root in order {
            if std::mem::replace(&mut done[root], true) {
                continue;
            }
            let mut part = pieces[root].clone();
            let mut tris: Vec<([DVec2; 3], (DVec2, DVec2))> = triangles(part.faces.iter().map(|f| &self.split[*f]), &part.at).map(|t| (t, bounds(t.into_iter()))).collect();
            // where each of its pieces begins in it
            let mut queue = VecDeque::from([(root, 0)]);
            while let Some((p, start)) = queue.pop_front() {
                let mut shared: HashMap<usize, Vec<usize>> = HashMap::new();
                for f in &pieces[p].faces {
                    for j in &self.around[*f] {
                        let (_, there) = self.sides(*j, *f);
                        if !done[home[there.0].0] {
                            shared.entry(home[there.0].0).or_default().push(*j);
                        }
                    }
                }
                let mut next: Vec<(usize, Vec<usize>)> = shared.into_iter().collect();
                // a row before a column: what is upright goes to the sides
                next.sort_by_key(|(q, list)| {
                    let long: f32 = list.iter().map(|j| self.joints[*j].length).sum();
                    ((facing[*q].y.abs() * 4.0) as i64, std::cmp::Reverse((long / largest.sqrt() * 1000.0) as i64), *q)
                });
                for (q, mut list) in next {
                    if done[q] {
                        continue;
                    }
                    list.sort_by(|a, b| self.joints[*b].length.total_cmp(&self.joints[*a].length).then(a.cmp(b)));
                    for j in list.into_iter().take(12) {
                        let Joint { a, b, .. } = &self.joints[j];
                        let (here, there) = if home[a.0].0 == p { (*a, *b) } else { (*b, *a) };
                        let at = self.beside(&part.at[start + home[here.0].1], here, &pieces[q].at, home[there.0].1, there);
                        let new: Vec<_> = triangles(pieces[q].faces.iter().map(|f| &self.split[*f]), &at).map(|t| (t, bounds(t.into_iter()))).collect();
                        let apart = |a: &(DVec2, DVec2), b: &(DVec2, DVec2)| a.1.x <= b.0.x || b.1.x <= a.0.x || a.1.y <= b.0.y || b.1.y <= a.0.y;
                        if new.iter().any(|(t, b)| tris.iter().any(|(u, c)| !apart(b, c) && cross(t, u, self.slack))) {
                            continue;
                        }
                        done[q] = true;
                        queue.push_back((q, part.faces.len()));
                        part.faces.extend(&pieces[q].faces);
                        part.at.extend(at);
                        tris.extend(new);
                        break;
                    }
                }
            }
            self.stand(&mut part);
            parts.push(part);
        }
        parts
    }

    /// Turns a part so that most of it is upright.
    fn stand(&self, part: &mut Piece) {
        let mut pairs = vec![];
        for (f, at) in part.faces.iter().zip(&part.at) {
            let own = self.lone(*f);
            let upright = (1.0 - self.normals[*f].y.abs()).max(1e-3) * self.areas[*f];
            pairs.extend((0..own.len()).map(|i| (at[(i + 1) % at.len()] - at[i], own[(i + 1) % own.len()] - own[i])).map(|(a, b)| (a, b, upright as f64 / b.length_squared().max(1e-12))));
        }
        let r = best_turn(pairs.into_iter());
        // (rounding would leave a box a hair away from straight)
        let r = DVec2::new(if r.x.abs() < 1e-5 { 0.0 } else { r.x }, if r.y.abs() < 1e-5 { 0.0 } else { r.y }).normalize_or(DVec2::X);
        part.at.iter_mut().flatten().for_each(|p| *p = turn(*p, r));
    }
}

/// Places for boxes beside each other in a square, with a margin that is a part of its side.
/// Gives the lower left corner of each and the side of the square.
fn arrange(boxes: &[Vec2], margin: f32) -> (Vec<Vec2>, f32) {
    let mut order: Vec<usize> = (0..boxes.len()).collect();
    order.sort_by(|a, b| boxes[*b].y.total_cmp(&boxes[*a].y).then(boxes[*b].x.total_cmp(&boxes[*a].x)).then(a.cmp(b)));
    let widest = boxes.iter().map(|b| b.max_element()).fold(0.0, f32::max);
    let mut side = boxes.iter().map(|b| b.x * b.y).sum::<f32>().sqrt().max(widest).max(1e-6);
    loop {
        let gap = side * margin;
        let room = side - gap + side * 1e-5;
        // the top of what is placed, as steps: where each begins, how high it is
        let mut top: Vec<(f32, f32)> = vec![(0.0, 0.0)];
        let mut out = vec![Vec2::ZERO; boxes.len()];
        let all = order.iter().all(|i| {
            let size = boxes[*i] + gap;
            let spot = (0..top.len()).filter(|s| top[*s].0 + size.x <= room).map(|s| {
                let high = top[s..].iter().take_while(|t| t.0 < top[s].0 + size.x - side * 1e-6).map(|t| t.1).fold(0.0, f32::max);
                (high, top[s].0)
            }).min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
            let Some((high, x)) = spot.filter(|s| s.0 + size.y <= room) else { return false };
            out[*i] = Vec2::new(x, high) + gap;
            let end = x + size.x;
            let after = top.iter().rev().find(|t| t.0 <= end).map_or(0.0, |t| t.1);
            top.retain(|t| t.0 < x || t.0 > end);
            top.extend([(x, high + size.y), (end, after)]);
            top.sort_by(|a, b| a.0.total_cmp(&b.0));
            true
        });
        if all {
            return (out, side);
        }
        side *= 1.02;
    }
}

impl EditMesh {
    pub fn face_area(&self, f: usize) -> f32 {
        let p = |i: usize| self.positions[self.faces[f][i] as usize];
        (1..self.faces[f].len().max(2) - 1).map(|i| (p(i) - p(0)).cross(p(i + 1) - p(0))).sum::<Vec3>().length() * 0.5
    }

    // ------------------------------------------------------------------ seams

    pub fn set_seams(&mut self, edges: impl IntoIterator<Item = Edge>, on: bool) {
        for (a, b) in edges {
            if on {
                self.seams.insert(key(a, b));
            } else {
                self.seams.remove(&key(a, b));
            }
        }
    }

    /// Edges of the faces where the surface turns by more than some degrees, or ends.
    pub fn sharp_edges(&self, faces: &BTreeSet<usize>, degrees: f32) -> Vec<Edge> {
        let least = degrees.to_radians().cos();
        let bent = |f: &[usize]| f.len() != 2 || self.face_normal(f[0]).dot(self.face_normal(f[1])) < least;
        let mut out: Vec<Edge> = self.edge_faces().into_iter().filter(|(_, f)| f.iter().any(|f| faces.contains(f)) && bent(f)).map(|(e, _)| e).collect();
        out.sort_unstable();
        out
    }

    /// Seams where the texture does not go on from a face to the next one.
    pub fn seams_from_uv(&mut self) {
        let cut: Vec<Edge> = self.edge_faces().into_iter().filter(|(e, f)| f.len() == 2 && !self.uv_goes_on(*e, f[0], f[1])).map(|(e, _)| e).collect();
        self.set_seams(cut, true);
    }

    /// Whether two faces have the same texture coordinates along an edge of both.
    pub fn uv_goes_on(&self, e: Edge, a: usize, b: usize) -> bool {
        let at = |f: usize, v: u32| self.faces[f].iter().position(|w| *w == v).map(|i| self.corner_uv(f, i));
        [e.0, e.1].iter().all(|v| matches!((at(a, *v), at(b, *v)), (Some(p), Some(q)) if p.distance(q) < 1e-4))
    }

    // ------------------------------------------------------------------ parts of the picture

    fn mat_of(&self, f: usize) -> u32 {
        self.face_mat.get(f).copied().unwrap_or(0)
    }

    /// The faces that lie together in the picture, one list for each part of it.
    pub fn uv_parts(&self) -> Vec<Vec<usize>> {
        let mut sets = Sets::new(self.faces.len());
        for (e, list) in self.edge_faces() {
            for (i, a) in list.iter().enumerate() {
                for b in &list[i + 1..] {
                    if a != b && self.mat_of(*a) == self.mat_of(*b) && self.uv_goes_on(e, *a, *b) {
                        sets.join(*a, *b);
                    }
                }
            }
        }
        sets.groups()
    }

    /// The chosen faces, by the part of the picture they are in.
    fn chosen_parts(&self, faces: &BTreeSet<usize>) -> Vec<Vec<usize>> {
        self.uv_parts().into_iter().map(|p| p.into_iter().filter(|f| faces.contains(f)).collect::<Vec<_>>()).filter(|p| !p.is_empty()).collect()
    }

    /// Where the corners of a face are in the picture.
    pub fn uv_of(&self, f: usize) -> Vec<Vec2> {
        (0..self.faces[f].len()).map(|i| self.corner_uv(f, i)).collect()
    }

    /// Changes the texture coordinates of the faces, from what they are now.
    pub fn map_uv(&mut self, faces: &[usize], change: impl Fn(Vec2) -> Vec2) {
        self.sync();
        for f in faces {
            self.face_uv[*f] = Some(self.uv_of(*f).into_iter().map(|p| change(p).to_array()).collect());
        }
    }

    /// The box around the faces in the picture.
    pub fn uv_box(&self, faces: impl IntoIterator<Item = usize>) -> Option<(Vec2, Vec2)> {
        let (lo, hi) = faces.into_iter().flat_map(|f| self.uv_of(f)).fold((Vec2::INFINITY, Vec2::NEG_INFINITY), |(lo, hi), p| (lo.min(p), hi.max(p)));
        lo.is_finite().then_some((lo, hi))
    }

    /// Unfolds the faces (cut at the seams, and where there is no other way) and puts the parts
    /// side by side in the picture, all at the same size. Gives how many parts there are.
    pub fn unfold(&mut self, faces: &BTreeSet<usize>, margin: f32) -> usize {
        self.sync();
        let mut by_mat: HashMap<u32, Vec<usize>> = HashMap::new();
        for f in faces.iter().copied().filter(|f| *f < self.faces.len() && self.faces[*f].len() > 2) {
            by_mat.entry(self.mat_of(f)).or_default().push(f);
        }
        let mut count = 0;
        for list in by_mat.into_values() {
            let work = Work::new(self, list);
            let parts = work.parts();
            let boxes: Vec<(DVec2, DVec2)> = parts.iter().map(|p| bounds(p.at.iter().flatten().copied())).collect();
            let (places, side) = arrange(&boxes.iter().map(|(lo, hi)| (*hi - *lo).as_vec2()).collect::<Vec<_>>(), margin);
            let mut new = vec![];
            for ((part, (lo, _)), place) in parts.iter().zip(&boxes).zip(places) {
                for (f, at) in part.faces.iter().zip(&part.at) {
                    let uv = at.iter().map(|p| ((*p - *lo).as_vec2() + place) / side).map(|p| [p.x, 1.0 - p.y]).collect();
                    new.push((work.faces[*f], uv));
                }
            }
            count += parts.len();
            for (f, uv) in new {
                self.face_uv[f] = Some(uv);
            }
        }
        count
    }

    /// Puts the parts of the picture side by side, keeping how large they are to one another.
    pub fn arrange_uv(&mut self, faces: &BTreeSet<usize>, margin: f32) {
        let mut by_mat: HashMap<u32, Vec<Vec<usize>>> = HashMap::new();
        for p in self.chosen_parts(faces) {
            by_mat.entry(self.mat_of(p[0])).or_default().push(p);
        }
        for parts in by_mat.into_values() {
            let boxes: Vec<(Vec2, Vec2)> = parts.iter().filter_map(|p| self.uv_box(p.iter().copied())).collect();
            let (places, side) = arrange(&boxes.iter().map(|(lo, hi)| *hi - *lo).collect::<Vec<_>>(), margin);
            for ((part, (lo, hi)), place) in parts.iter().zip(boxes).zip(places) {
                self.map_uv(part, |p| Vec2::new((p.x - lo.x + place.x) / side, 1.0 - (hi.y - p.y + place.y) / side));
            }
        }
    }

    /// Makes one repeat of the picture be some metres long on the faces, each part around its
    /// own middle.
    pub fn uv_real_size(&mut self, faces: &BTreeSet<usize>, metres: f32) {
        for part in self.chosen_parts(faces) {
            let flat = |uv: &[Vec2]| (1..uv.len().max(2) - 1).map(|i| (uv[i] - uv[0]).perp_dot(uv[i + 1] - uv[0])).sum::<f32>().abs() * 0.5;
            let now: f32 = part.iter().map(|f| flat(&self.uv_of(*f))).sum();
            let real: f32 = part.iter().map(|f| self.face_area(*f)).sum();
            let Some((lo, hi)) = self.uv_box(part.iter().copied()) else { continue };
            if now > 1e-12 && real > 0.0 {
                let (center, scale) = ((lo + hi) * 0.5, (real / now).sqrt() / metres.max(0.01));
                self.map_uv(&part, |p| center + (p - center) * scale);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::Shape;

    fn all(m: &EditMesh) -> BTreeSet<usize> {
        (0..m.faces.len()).collect()
    }

    /// How much the most stretched and the most pressed edge differ from the usual one, once it
    /// is certain that nothing lies over something else, inside out or outside the picture.
    fn stretch(m: &EditMesh) -> f32 {
        let at: Vec<Vec<DVec2>> = (0..m.faces.len()).map(|f| m.uv_of(f).iter().map(|p| DVec2::new(p.x as f64, 1.0 - p.y as f64)).collect()).collect();
        let split: Vec<_> = (0..m.faces.len()).map(|f| m.triangles(f)).collect();
        let tris: Vec<_> = triangles(split.iter(), &at).collect();
        assert!(tris.iter().all(|t| area(t) > 0.0), "inside out");
        assert!(!folds_over(&tris, 1e-4), "over one another");
        let (lo, hi) = m.uv_box(0..m.faces.len()).unwrap();
        assert!(lo.min_element() > 0.0 && hi.max_element() < 1.0 && (hi - lo).max_element() > 0.6, "{lo} {hi}");
        let mut scales = vec![];
        for (f, uv) in at.iter().enumerate() {
            for i in 0..uv.len() {
                let j = (i + 1) % uv.len();
                let real = m.positions[m.faces[f][i] as usize].distance(m.positions[m.faces[f][j] as usize]);
                scales.push(uv[i].distance(uv[j]) as f32 / real);
            }
        }
        scales.sort_by(f32::total_cmp);
        let usual = scales[scales.len() / 2];
        (scales[scales.len() - 1] / usual).max(usual / scales[0])
    }

    /// Edges along which the picture goes on from face to face.
    fn whole_edges(m: &EditMesh) -> usize {
        m.edge_faces().iter().filter(|(e, f)| f.len() == 2 && m.uv_goes_on(**e, f[0], f[1])).count()
    }

    fn torus() -> EditMesh {
        let mut m = EditMesh::default();
        let (big, small) = (16u32, 8u32);
        for i in 0..big {
            for j in 0..small {
                let (a, b) = (i as f32 / big as f32 * std::f32::consts::TAU, j as f32 / small as f32 * std::f32::consts::TAU);
                let r = 1.0 + 0.4 * b.cos();
                m.positions.push(Vec3::new(a.cos() * r, 0.4 * b.sin(), -a.sin() * r));
                let at = |i: u32, j: u32| (i % big) * small + j % small;
                m.faces.push(vec![at(i, j), at(i + 1, j), at(i + 1, j + 1), at(i, j + 1)]);
            }
        }
        m.sync();
        m
    }

    #[test]
    fn a_box_opens_like_cardboard() {
        let mut m = EditMesh::from_shape(Shape::Cube);
        m.positions.iter_mut().for_each(|p| *p *= Vec3::new(2.0, 1.0, 3.0));
        assert_eq!(m.unfold(&all(&m), 0.01), 1);
        assert!(stretch(&m) < 1.0001);
        assert_eq!((whole_edges(&m), m.uv_parts().len()), (5, 1));
        // its sides stand upright, in a row
        let side = |x: f32, z: f32| (0..6).find(|f| m.face_normal(*f).distance(Vec3::new(x, 0.0, z)) < 0.01).unwrap();
        for f in [side(1.0, 0.0), side(-1.0, 0.0)] {
            let uv = m.uv_of(f);
            for (v, p) in m.faces[f].iter().zip(&uv) {
                let low = m.positions[*v as usize].y < 0.0;
                let (lo, hi) = m.uv_box([f]).unwrap();
                assert!((p.y - if low { hi.y } else { lo.y }).abs() < 1e-5, "{uv:?}");
            }
        }

        // cut at every edge, each side is a part; cut at some, it opens there
        let edges = m.edges();
        m.set_seams(edges.clone(), true);
        assert_eq!(m.unfold(&all(&m), 0.01), 6);
        assert!(stretch(&m) < 1.0001 && whole_edges(&m) == 0);
        let top: Vec<Edge> = edges.iter().copied().filter(|(a, b)| [a, b].iter().all(|v| m.positions[**v as usize].y > 0.0)).collect();
        m.set_seams(edges, false);
        m.set_seams(top.clone(), true);
        assert_eq!(m.unfold(&all(&m), 0.01), 2, "the lid is by itself");
        for e in top {
            let f = &m.edge_faces()[&e];
            assert!(!m.uv_goes_on(e, f[0], f[1]));
        }
        // only what was chosen changes
        let was = m.face_uv.clone();
        m.unfold(&BTreeSet::from([2]), 0.01);
        assert!((0..6).all(|f| (m.face_uv[f] == was[f]) == (f != 2)));
    }

    #[test]
    fn what_only_folds_is_not_stretched_and_what_is_round_very_little() {
        for (shape, most) in [(Shape::Plane, 1.0001), (Shape::Cylinder, 1.0001), (Shape::Cone, 1.0001), (Shape::Sphere, 2.6), (Shape::Capsule, 2.6)] {
            let mut m = EditMesh::from_shape(shape);
            let parts = m.unfold(&all(&m), 0.01);
            let s = stretch(&m);
            assert!(parts == 1 && s < most, "{shape:?}: {parts} parts, {s}");
        }
        let mut m = torus();
        let parts = m.unfold(&all(&m), 0.01);
        let s = stretch(&m);
        assert!(parts <= 4 && s < 3.0, "ring: {parts} parts, {s}");
        // with the seams somebody would choose for a ball, two halves
        let mut m = EditMesh::from_shape(Shape::Sphere);
        let middle: Vec<Edge> = m.edges().into_iter().filter(|(a, b)| [a, b].iter().all(|v| m.positions[**v as usize].y.abs() < 1e-4)).collect();
        m.set_seams(middle, true);
        assert_eq!(m.unfold(&all(&m), 0.01), 2);
        assert!(stretch(&m) < 1.7);
    }

    #[test]
    fn any_shape_made_here_unfolds_without_lying_over_itself() {
        let mut m = EditMesh::from_shape(Shape::Cube);
        m.inset(&BTreeSet::from([0, 4]), 0.3);
        m.extrude(&BTreeSet::from([0, 4]), 0.7);
        m.bevel(&m.edges().into_iter().step_by(3).collect(), 0.06);
        m.unfold(&all(&m), 0.005);
        assert!(stretch(&m) < 1.2, "{}", stretch(&m));
        // a wall with a round window, by a boolean
        let mut wall = EditMesh::from_shape(Shape::Cube);
        let across = glam::Mat4::from_rotation_x(std::f32::consts::FRAC_PI_2) * glam::Mat4::from_scale(Vec3::new(0.4, 2.0, 0.4));
        wall.boolean(&EditMesh::from_shape(Shape::Cylinder), across, crate::mesh_ops::BoolOp::Subtract, 0);
        wall.unfold(&all(&wall), 0.005);
        assert!(stretch(&wall) < 1.01, "{}", stretch(&wall));
        // a shape with dents, that no part of comes flat by itself
        let mut m = EditMesh::from_shape(Shape::Sphere);
        m.subdivide(&all(&m));
        m.subdivide(&all(&m));
        for p in &mut m.positions {
            *p = p.normalize() * (1.0 + 0.25 * (p.x * 9.0).sin() * (p.y * 7.0).cos());
        }
        let t = std::time::Instant::now();
        let parts = m.unfold(&all(&m), 0.002);
        eprintln!("{} faces in {parts} parts, {:.0} ms, stretched {:.2}", m.faces.len(), t.elapsed().as_secs_f32() * 1000.0, stretch(&m));
        // faces of two materials are two pictures
        let mut m = EditMesh::from_shape(Shape::Cube);
        m.set_material(&BTreeSet::from([0, 1]), 1);
        assert!(m.unfold(&all(&m), 0.01) >= 2);
        for mat in [vec![0, 1], vec![2, 3, 4, 5]] {
            let (lo, hi) = m.uv_box(mat).unwrap();
            assert!((hi - lo).max_element() > 0.9, "each fills its own");
        }
    }

    #[test]
    fn parts_are_arranged_and_sized() {
        let mut m = EditMesh::from_shape(Shape::Cube);
        m.set_seams(m.edges(), true);
        m.unfold(&all(&m), 0.01);
        m.map_uv(&[0], |p| p * 3.0 + 4.0);
        m.arrange_uv(&all(&m), 0.01);
        let wide = |m: &EditMesh, f: usize| {
            let (lo, hi) = m.uv_box([f]).unwrap();
            hi.x - lo.x
        };
        assert!((wide(&m, 0) / wide(&m, 1) - 3.0).abs() < 0.001, "it keeps how large it is");
        let (lo, hi) = m.uv_box(0..6).unwrap();
        assert!(lo.min_element() > 0.0 && hi.max_element() < 1.0);
        m.uv_real_size(&all(&m), 0.5);
        assert!((0..6).all(|f| (wide(&m, f) - 2.0).abs() < 0.001), "a metre is two repeats");
        // a crowd of boxes does not overlap and fills most of the square
        let boxes: Vec<Vec2> = (0..300).map(|i| Vec2::new(0.1 + (i * 37 % 100) as f32 * 0.01, 0.1 + (i * 61 % 100) as f32 * 0.01)).collect();
        let (at, side) = arrange(&boxes, 0.002);
        for i in 0..boxes.len() {
            assert!(at[i].min_element() >= 0.0 && (at[i] + boxes[i]).max_element() <= side);
            assert!((0..i).all(|j| at[i].x >= at[j].x + boxes[j].x || at[j].x >= at[i].x + boxes[i].x || at[i].y >= at[j].y + boxes[j].y || at[j].y >= at[i].y + boxes[i].y));
        }
        let full = boxes.iter().map(|b| b.x * b.y).sum::<f32>() / (side * side);
        assert!(full > 0.75, "{full}");
    }

    #[test]
    fn modelling_keeps_the_picture_where_it_is() {
        let mut m = EditMesh::from_shape(Shape::Cube);
        let before = {
            m.unfold(&all(&m), 0.01);
            m.clone()
        };
        // where a point of the box is in the picture, by the side it is on
        let same = |m: &EditMesh, what: &str| {
            let mut looked = 0;
            for f in 0..if what == "extrude" { 6 } else { m.faces.len() } {
                let n = m.face_normal(f);
                let Some(side) = (0..6).find(|g| before.face_normal(*g).distance(n) < 1e-3) else { continue };
                let plane = before.face_center(side).dot(n);
                for (v, uv) in m.faces[f].iter().zip(m.uv_of(f)) {
                    let p = m.positions[*v as usize];
                    if (p.dot(n) - plane).abs() < 1e-4 {
                        let was = Vec2::from(before.uv_beyond(side, p).unwrap());
                        assert!(was.distance(uv) < 1e-4, "{what}: {p} was at {was}, is at {uv}");
                        looked += 1;
                    }
                }
                assert!(m.face_uv[f].is_some(), "{what}");
            }
            assert!(looked >= 19, "{what}: {looked}");
        };
        let edit = |change: &dyn Fn(&mut EditMesh)| {
            let mut m = before.clone();
            change(&mut m);
            m
        };
        same(&edit(&|m| drop(m.inset(&BTreeSet::from([0, 2]), 0.4))), "inset");
        same(&edit(&|m| drop(m.subdivide(&BTreeSet::from([0, 2, 4])))), "subdivide");
        same(&edit(&|m| drop(m.loop_cut((4, 5), 3, 0.5))), "loop cut");
        same(&edit(&|m| drop(m.bevel(&BTreeSet::from([(6, 7), (4, 5)]), 0.1))), "bevel");
        same(&edit(&|m| drop(m.bevel(&m.edges().into_iter().collect(), 0.1))), "bevel all");
        same(&edit(&|m| drop(m.extrude(&BTreeSet::from([0]), 0.5))), "extrude");
        // the sides of what was pulled out are as large in the picture as they are
        let m = edit(&|m| drop(m.extrude(&BTreeSet::from([0]), 0.5)));
        let flat = |f: usize| {
            let (lo, hi) = m.uv_box([f]).unwrap();
            (hi.x - lo.x) * (hi.y - lo.y)
        };
        assert!((6..10).all(|f| (flat(f) / flat(0) - 0.5).abs() < 1e-3));

        // seams go along
        let mut m = before.clone();
        m.set_seams([(6, 7), (5, 7)], true);
        m.loop_cut((4, 5), 1, 0.5);
        assert_eq!(m.seams.len(), 3, "{:?}", m.seams);
        m.subdivide(&all(&m));
        assert_eq!(m.seams.len(), 6);
        let edges = m.edges();
        assert!(m.seams.iter().all(|e| edges.contains(e)));
        m.delete_faces(&BTreeSet::from([0, 1, 2, 3]));
        let edges = m.edges();
        assert!(!m.seams.is_empty() && m.seams.iter().all(|e| edges.contains(e)));
    }

    #[test]
    fn an_obj_keeps_its_texture_coordinates() {
        let mut m = EditMesh::from_shape(Shape::Cube);
        m.unfold(&all(&m), 0.01);
        let back = EditMesh::from_obj(&m.to_obj()).unwrap();
        for f in 0..6 {
            assert!(back.uv_of(f).iter().zip(m.uv_of(f)).all(|(a, b)| a.distance(b) < 1e-5));
        }
        // and its seams are where the picture is cut
        assert_eq!((back.seams.len(), back.uv_parts().len()), (7, 1));
        // without them the file has none
        let plain = EditMesh::from_obj("v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\nf 1/9 2 3\nf -3 -2 -1\n").unwrap();
        assert!(plain.face_uv.iter().all(|u| u.is_none()) && plain.faces.len() == 3 && plain.seams.is_empty());
        assert!(EditMesh::from_obj("v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 -4\n").is_err());
    }
}
