//! Navigation: where characters can walk, baked from the static colliders of a scene, and
//! agents that follow paths over it while keeping apart from each other.
//!
//! The walkable area is stored as columns of a grid seen from above. Each column keeps the
//! heights where a character of the agent's size can stand (several per column for bridges and
//! floors above floors), so it follows slopes, steps, terrains and mesh colliders. Paths are
//! found with A* over those spots and then straightened.

use crate::physics::StaticShape;
use crate::scene::Scene;
use glam::{Vec2, Vec3};
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::collections::BinaryHeap;

/// How navigation is baked (Scene settings > Navigation).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NavSettings {
    /// Size of a column, in metres (smaller is finer and slower to bake).
    #[serde(default = "d_cell")]
    pub cell: f32,
    /// Keeps paths this far from walls.
    #[serde(default = "d_radius")]
    pub agent_radius: f32,
    /// Free height needed above a spot.
    #[serde(default = "d_height")]
    pub agent_height: f32,
    /// Steepest ground that can be walked, in degrees.
    #[serde(default = "d_slope")]
    pub max_slope: f32,
    /// Highest step that can be climbed between two neighbouring spots.
    #[serde(default = "d_step")]
    pub step: f32,
}

fn d_cell() -> f32 {
    0.4
}
fn d_radius() -> f32 {
    0.4
}
fn d_height() -> f32 {
    1.8
}
fn d_slope() -> f32 {
    40.0
}
fn d_step() -> f32 {
    0.45
}

impl Default for NavSettings {
    fn default() -> Self {
        NavSettings { cell: d_cell(), agent_radius: d_radius(), agent_height: d_height(), max_slope: d_slope(), step: d_step() }
    }
}

/// Most stacked floors kept in one column.
const MAX_LAYERS: usize = 4;
/// Most columns along one side (keeps big scenes bakeable).
const MAX_SIDE: usize = 1600;

/// The baked walkable area.
#[derive(Clone, Debug, Default)]
pub struct NavMesh {
    pub origin: Vec2,
    pub cell: f32,
    pub w: usize,
    pub h: usize,
    /// Heights of the walkable spots of each column (x + z * w), highest first.
    pub spots: Vec<Vec<f32>>,
    pub step: f32,
}

/// Where a spot is: column and which floor of it.
type Node = (usize, u8);

/// A surface crossed by the vertical line of a column.
struct Hit {
    y: f32,
    /// Its normal faces up (a floor); otherwise a ceiling.
    up: bool,
    /// How steep: the normal's Y.
    ny: f32,
}

/// The parts of the static colliders in one bucket of the bake grid.
struct Shapes<'a> {
    list: &'a [(u64, StaticShape)],
    /// Triangles of mesh colliders, flattened, with their normals.
    tris: Vec<([Vec3; 3], Vec3)>,
    /// Indices into `tris` per bucket.
    buckets: Vec<Vec<u32>>,
    bucket: f32,
    origin: Vec2,
    bw: usize,
    bh: usize,
}

impl<'a> Shapes<'a> {
    fn new(list: &'a [(u64, StaticShape)], origin: Vec2, size: Vec2) -> Self {
        let bucket = 4.0;
        let bw = ((size.x / bucket).ceil() as usize).max(1);
        let bh = ((size.y / bucket).ceil() as usize).max(1);
        let mut tris = vec![];
        let mut buckets = vec![vec![]; bw * bh];
        for (_, s) in list {
            if let StaticShape::Tris(ts) = s {
                for t in ts {
                    let n = (t[1] - t[0]).cross(t[2] - t[0]).normalize_or_zero();
                    if n == Vec3::ZERO {
                        continue;
                    }
                    let i = tris.len() as u32;
                    tris.push((*t, n));
                    let lo = t[0].min(t[1]).min(t[2]);
                    let hi = t[0].max(t[1]).max(t[2]);
                    let bx0 = (((lo.x - origin.x) / bucket).floor().max(0.0) as usize).min(bw - 1);
                    let bx1 = (((hi.x - origin.x) / bucket).floor().max(0.0) as usize).min(bw - 1);
                    let bz0 = (((lo.z - origin.y) / bucket).floor().max(0.0) as usize).min(bh - 1);
                    let bz1 = (((hi.z - origin.y) / bucket).floor().max(0.0) as usize).min(bh - 1);
                    for bz in bz0..=bz1 {
                        for bx in bx0..=bx1 {
                            buckets[bz * bw + bx].push(i);
                        }
                    }
                }
            }
        }
        Shapes { list, tris, buckets, bucket, origin, bw, bh }
    }

    /// Every surface the vertical line through (x, z) crosses, and the height spans where a
    /// steep wall of a mesh passes within `reach` of it.
    fn column(&self, x: f32, z: f32, reach: f32, hits: &mut Vec<Hit>, walls: &mut Vec<(f32, f32)>) {
        hits.clear();
        walls.clear();
        let p = Vec2::new(x, z);
        for (_, s) in self.list {
            match s {
                StaticShape::Box { center, rot, half } => {
                    // a vertical line in the box's space
                    let inv = rot.inverse();
                    let o = inv * (Vec3::new(x, center.y, z) - *center);
                    let d = inv * Vec3::Y;
                    let (mut t0, mut t1) = (f32::NEG_INFINITY, f32::INFINITY);
                    let (mut n0, mut n1) = (Vec3::ZERO, Vec3::ZERO);
                    let mut miss = false;
                    for i in 0..3 {
                        if d[i].abs() < 1e-6 {
                            miss |= o[i].abs() > half[i];
                            continue;
                        }
                        let (a, b) = ((-half[i] - o[i]) / d[i], (half[i] - o[i]) / d[i]);
                        let mut axis = Vec3::ZERO;
                        axis[i] = 1.0;
                        let (near, far, nn, nf) = if a < b { (a, b, -axis, axis) } else { (b, a, axis, -axis) };
                        if near > t0 {
                            t0 = near;
                            n0 = nn;
                        }
                        if far < t1 {
                            t1 = far;
                            n1 = nf;
                        }
                    }
                    if !miss && t0 <= t1 {
                        // t grows upwards: t1 is where the line leaves through the top
                        let top = (*rot * n1).y;
                        hits.push(Hit { y: center.y + t1, up: true, ny: top.abs() });
                        hits.push(Hit { y: center.y + t0, up: false, ny: (*rot * n0).y.abs() });
                    }
                }
                StaticShape::Sphere { center, r } => {
                    let d2 = (p - Vec2::new(center.x, center.z)).length_squared();
                    if d2 < r * r {
                        let hh = (r * r - d2).sqrt();
                        hits.push(Hit { y: center.y + hh, up: true, ny: hh / r });
                        hits.push(Hit { y: center.y - hh, up: false, ny: hh / r });
                    }
                }
                StaticShape::Height { field, world, inv } => {
                    let l = inv.transform_point3(Vec3::new(x, 0.0, z));
                    if field.covers(l.x, l.z) {
                        let top = world.transform_point3(Vec3::new(l.x, field.height(l.x, l.z), l.z));
                        let n = field.normal(l.x, l.z);
                        hits.push(Hit { y: top.y, up: true, ny: n.y });
                    }
                }
                StaticShape::Trunks { field, world, inv } => {
                    let l = inv.transform_point3(Vec3::new(x, 0.0, z));
                    let scale = inv.x_axis.truncate().length();
                    let close = field.trunks.around(l.x, l.z, reach * scale).filter(|t| Vec2::new(l.x - t.foot.x, l.z - t.foot.z).length() < t.radius + reach * scale);
                    walls.extend(close.map(|t| (world.transform_point3(t.foot).y, world.transform_point3(t.foot + Vec3::Y * t.tall).y)));
                }
                StaticShape::Tris(_) => {}
            }
        }
        // mesh triangles near the column
        let bx = ((x - self.origin.x) / self.bucket).floor();
        let bz = ((z - self.origin.y) / self.bucket).floor();
        if bx < 0.0 || bz < 0.0 || bx as usize >= self.bw || bz as usize >= self.bh {
            return;
        }
        for &i in &self.buckets[bz as usize * self.bw + bx as usize] {
            let (t, n) = &self.tris[i as usize];
            if n.y.abs() > 0.3 {
                // a floor or a ceiling: where the vertical line pierces it
                let (a, b, c) = (Vec2::new(t[0].x, t[0].z), Vec2::new(t[1].x, t[1].z), Vec2::new(t[2].x, t[2].z));
                let area = (b - a).perp_dot(c - a);
                if area.abs() < 1e-9 {
                    continue;
                }
                let u = (b - p).perp_dot(c - p) / area;
                let v = (c - p).perp_dot(a - p) / area;
                let w = 1.0 - u - v;
                if u >= -1e-5 && v >= -1e-5 && w >= -1e-5 {
                    let y = t[0].y * u + t[1].y * v + t[2].y * w;
                    hits.push(Hit { y, up: n.y > 0.0, ny: n.y.abs() });
                }
            } else {
                // a wall: blocks the heights it spans when it passes close to the column
                let (lo, hi) = (t[0].y.min(t[1].y).min(t[2].y), t[0].y.max(t[1].y).max(t[2].y));
                let close = [(0, 1), (1, 2), (2, 0)].iter().any(|&(i, j)| {
                    let (a, b) = (Vec2::new(t[i].x, t[i].z), Vec2::new(t[j].x, t[j].z));
                    let ab = b - a;
                    let k = ((p - a).dot(ab) / ab.length_squared().max(1e-9)).clamp(0.0, 1.0);
                    (a + ab * k).distance(p) <= reach
                });
                if close {
                    walls.push((lo, hi));
                }
            }
        }
    }
}

/// Whether a point is inside a solid box or sphere (the floor under a crate is not walkable).
fn inside_solid(list: &[(u64, StaticShape)], q: Vec3) -> bool {
    list.iter().any(|(_, s)| match s {
        StaticShape::Box { center, rot, half } => {
            let l = rot.inverse() * (q - *center);
            l.x.abs() < half.x && l.y.abs() < half.y && l.z.abs() < half.z
        }
        StaticShape::Sphere { center, r } => q.distance(*center) < *r,
        _ => false,
    })
}

impl NavMesh {
    /// Bakes the walkable area of the scene's static colliders.
    pub fn bake(scene: &Scene, s: &NavSettings) -> NavMesh {
        let list = crate::physics::static_shapes(scene);
        let cell = s.cell.clamp(0.1, 4.0);
        // area: everything solid, seen from above
        let (mut lo, mut hi) = (Vec2::splat(f32::INFINITY), Vec2::splat(f32::NEG_INFINITY));
        let mut grow = |p: Vec3| {
            lo = lo.min(Vec2::new(p.x, p.z));
            hi = hi.max(Vec2::new(p.x, p.z));
        };
        for (_, sh) in &list {
            match sh {
                StaticShape::Box { center, rot, half } => {
                    for i in 0..8 {
                        let c = Vec3::new(if i & 1 == 0 { -1.0 } else { 1.0 }, if i & 2 == 0 { -1.0 } else { 1.0 }, if i & 4 == 0 { -1.0 } else { 1.0 });
                        grow(*center + *rot * (*half * c));
                    }
                }
                StaticShape::Sphere { center, r } => {
                    grow(*center - Vec3::splat(*r));
                    grow(*center + Vec3::splat(*r));
                }
                StaticShape::Tris(ts) => ts.iter().flatten().for_each(|v| grow(*v)),
                // (they are on their terrain)
                StaticShape::Trunks { .. } => {}
                StaticShape::Height { field, world, .. } => {
                    for (x, z) in [(-0.5, -0.5), (0.5, -0.5), (-0.5, 0.5), (0.5, 0.5)] {
                        grow(world.transform_point3(Vec3::new(field.size.x * x, 0.0, field.size.y * z)));
                    }
                }
            }
        }
        if !lo.is_finite() {
            return NavMesh { cell, step: s.step, ..Default::default() };
        }
        let w = (((hi.x - lo.x) / cell).ceil() as usize).clamp(1, MAX_SIDE);
        let h = (((hi.y - lo.y) / cell).ceil() as usize).clamp(1, MAX_SIDE);
        let cell = cell.max((hi.x - lo.x) / w as f32).max((hi.y - lo.y) / h as f32);
        let shapes = Shapes::new(&list, lo, hi - lo + Vec2::splat(cell));
        let min_ny = s.max_slope.clamp(0.0, 89.0).to_radians().cos();
        let mut spots = vec![vec![]; w * h];
        let (mut hits, mut walls) = (vec![], vec![]);
        for z in 0..h {
            for x in 0..w {
                let (px, pz) = (lo.x + (x as f32 + 0.5) * cell, lo.y + (z as f32 + 0.5) * cell);
                shapes.column(px, pz, cell * 0.5 + s.agent_radius * 0.5, &mut hits, &mut walls);
                hits.sort_by(|a, b| b.y.total_cmp(&a.y));
                let column = &mut spots[z * w + x];
                for (i, f) in hits.iter().enumerate() {
                    if !f.up || f.ny < min_ny {
                        continue;
                    }
                    // free height: nothing above within the agent's height
                    let room = hits[..i].iter().all(|o| o.y >= f.y + s.agent_height || o.y <= f.y + 0.02);
                    let walled = walls.iter().any(|(a, b)| *b > f.y + s.step && *a < f.y + s.agent_height);
                    if room && !walled && !inside_solid(&list, Vec3::new(px, f.y + 0.1, pz)) {
                        if column.iter().all(|y: &f32| (y - f.y).abs() > s.agent_height * 0.5) {
                            column.push(f.y);
                        }
                    }
                    if column.len() >= MAX_LAYERS {
                        break;
                    }
                }
            }
        }
        let mut nav = NavMesh { origin: lo, cell, w, h, spots, step: s.step };
        nav.erode(s.agent_radius);
        // drop specks no one can walk around on (tops of posts, gaps between crates)
        nav.prune((2.0 / (cell * cell)).ceil() as usize);
        nav
    }

    /// Removes the spots closer than `radius` to an edge (a wall, a drop, the end of the area).
    fn erode(&mut self, radius: f32) {
        let passes = (radius / self.cell).round() as usize;
        for _ in 0..passes {
            let mut keep = self.spots.clone();
            for z in 0..self.h {
                for x in 0..self.w {
                    let i = z * self.w + x;
                    keep[i].retain(|y| {
                        [(-1i32, 0i32), (1, 0), (0, -1), (0, 1)].iter().all(|(dx, dz)| self.spot_near((x as i32 + dx, z as i32 + dz), *y).is_some())
                    });
                }
            }
            self.spots = keep;
        }
    }

    /// Removes groups of connected spots smaller than `min` spots.
    fn prune(&mut self, min: usize) {
        let key = |n: Node| n.0 * MAX_LAYERS + n.1 as usize;
        let mut seen = vec![false; self.spots.len() * MAX_LAYERS];
        let mut remove = vec![];
        let mut near = vec![];
        for i in 0..self.spots.len() {
            for l in 0..self.spots[i].len() {
                let start = (i, l as u8);
                if seen[key(start)] {
                    continue;
                }
                seen[key(start)] = true;
                let mut group = vec![start];
                let mut k = 0;
                while k < group.len() {
                    self.neighbours(group[k], &mut near);
                    for &(m, _) in &near {
                        if !seen[key(m)] {
                            seen[key(m)] = true;
                            group.push(m);
                        }
                    }
                    k += 1;
                }
                if group.len() < min {
                    remove.extend(group);
                }
            }
        }
        // highest layer index first, so the indices of the others stay valid
        remove.sort_by(|a, b| b.1.cmp(&a.1));
        for (i, l) in remove {
            self.spots[i].remove(l as usize);
        }
    }

    fn index(&self, c: (i32, i32)) -> Option<usize> {
        (c.0 >= 0 && c.1 >= 0 && (c.0 as usize) < self.w && (c.1 as usize) < self.h).then(|| c.1 as usize * self.w + c.0 as usize)
    }

    /// The floor of column `c` reachable from height `y` by one step.
    fn spot_near(&self, c: (i32, i32), y: f32) -> Option<u8> {
        let i = self.index(c)?;
        self.spots[i].iter().position(|h| (h - y).abs() <= self.step).map(|l| l as u8)
    }

    fn column_of(&self, p: Vec3) -> (i32, i32) {
        (((p.x - self.origin.x) / self.cell).floor() as i32, ((p.z - self.origin.y) / self.cell).floor() as i32)
    }

    fn point(&self, n: Node) -> Vec3 {
        let (x, z) = (n.0 % self.w, n.0 / self.w);
        Vec3::new(self.origin.x + (x as f32 + 0.5) * self.cell, self.spots[n.0][n.1 as usize], self.origin.y + (z as f32 + 0.5) * self.cell)
    }

    /// Number of walkable spots.
    pub fn count(&self) -> usize {
        self.spots.iter().map(|s| s.len()).sum()
    }

    /// Every walkable spot (for drawing).
    pub fn points(&self) -> impl Iterator<Item = Vec3> + '_ {
        self.spots.iter().enumerate().flat_map(move |(i, s)| (0..s.len()).map(move |l| self.point((i, l as u8))))
    }

    /// The walkable spot nearest to `p` (searching up to `reach` metres around it).
    pub fn nearest(&self, p: Vec3, reach: f32) -> Option<(Node, Vec3)> {
        let c = self.column_of(p);
        let r = (reach / self.cell).ceil() as i32;
        let mut best: Option<(f32, Node)> = None;
        for dz in -r..=r {
            for dx in -r..=r {
                let Some(i) = self.index((c.0 + dx, c.1 + dz)) else { continue };
                for (l, y) in self.spots[i].iter().enumerate() {
                    let q = self.point((i, l as u8));
                    // prefer the floor at the point's own height
                    let d = Vec2::new(q.x - p.x, q.z - p.z).length() + (y - p.y).abs() * 2.0;
                    if (y - p.y).abs() < 3.0 && best.map(|b| d < b.0).unwrap_or(true) {
                        best = Some((d, (i, l as u8)));
                    }
                }
            }
            if best.is_some() && dz > 0 && best.unwrap().0 < (dz as f32 - 0.5).max(0.0) * self.cell {
                break;
            }
        }
        best.map(|(_, n)| (n, self.point(n)))
    }

    /// Height of the walkable floor under `p` (the one closest to its height).
    pub fn height_at(&self, p: Vec3) -> Option<f32> {
        let i = self.index(self.column_of(p))?;
        self.spots[i].iter().copied().min_by(|a, b| (a - p.y).abs().total_cmp(&(b - p.y).abs())).filter(|y| (y - p.y).abs() < 2.0)
    }

    fn neighbours(&self, n: Node, out: &mut Vec<(Node, f32)>) {
        out.clear();
        let (x, z) = ((n.0 % self.w) as i32, (n.0 / self.w) as i32);
        let y = self.spots[n.0][n.1 as usize];
        for (dx, dz) in [(-1, 0), (1, 0), (0, -1), (0, 1), (-1, -1), (1, -1), (-1, 1), (1, 1)] {
            let Some(l) = self.spot_near((x + dx, z + dz), y) else { continue };
            if dx != 0 && dz != 0 {
                // no cutting corners past a wall
                if self.spot_near((x + dx, z), y).is_none() || self.spot_near((x, z + dz), y).is_none() {
                    continue;
                }
            }
            let i = self.index((x + dx, z + dz)).unwrap();
            out.push(((i, l), if dx != 0 && dz != 0 { std::f32::consts::SQRT_2 } else { 1.0 }));
        }
    }

    /// A walk in a straight line from `a` to `b` stays on connected floors and ends on `b`'s
    /// own floor (not under or over it).
    fn clear(&self, a: Vec3, b: Vec3) -> bool {
        let len = Vec2::new(b.x - a.x, b.z - a.z).length();
        let steps = (len / (self.cell * 0.5)).ceil().max(1.0) as usize;
        let mut y = a.y;
        let mut col = self.column_of(a);
        for i in 1..=steps {
            let q = a.lerp(b, i as f32 / steps as f32);
            let c = self.column_of(q);
            if c == col {
                continue;
            }
            // moving diagonally across a corner: both sides must be open
            if c.0 != col.0 && c.1 != col.1 && (self.spot_near((c.0, col.1), y).is_none() || self.spot_near((col.0, c.1), y).is_none()) {
                return false;
            }
            match self.spot_near(c, y) {
                Some(l) => y = self.spots[self.index(c).unwrap()][l as usize],
                None => return false,
            }
            col = c;
        }
        (y - b.y).abs() < 0.05
    }

    /// A path over the walkable area from `from` to `to`: corner points, the first being the
    /// start and the last the goal (moved onto the walkable area). `None` when unreachable.
    pub fn find_path(&self, from: Vec3, to: Vec3) -> Option<Vec<Vec3>> {
        let (start, sp) = self.nearest(from, 3.0)?;
        let (goal, gp) = self.nearest(to, 3.0)?;
        if start == goal {
            return Some(vec![sp, gp]);
        }
        #[derive(PartialEq)]
        struct Open(f32, f32, Node);
        impl Eq for Open {}
        impl Ord for Open {
            fn cmp(&self, o: &Self) -> Ordering {
                o.0.total_cmp(&self.0)
            }
        }
        impl PartialOrd for Open {
            fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
                Some(self.cmp(o))
            }
        }
        struct Scratch {
            stamp: Vec<u32>,
            cost: Vec<f32>,
            came: Vec<u32>,
            gen: u32,
        }
        thread_local! {
            static SCRATCH: std::cell::RefCell<Scratch> = const {
                std::cell::RefCell::new(Scratch { stamp: Vec::new(), cost: Vec::new(), came: Vec::new(), gen: 0 })
            };
        }
        let key = |n: Node| n.0 * MAX_LAYERS + n.1 as usize;
        let size = self.spots.len() * MAX_LAYERS;
        let target = self.point(goal);
        let guess = |n: Node| {
            let p = self.point(n);
            let (dx, dz) = ((p.x - target.x).abs() / self.cell, (p.z - target.z).abs() / self.cell);
            dx.max(dz) + (std::f32::consts::SQRT_2 - 1.0) * dx.min(dz)
        };
        let cells = SCRATCH.with(|cell| {
            let mut sc = cell.borrow_mut();
            if sc.stamp.len() < size {
                sc.stamp.resize(size, 0);
                sc.cost.resize(size, f32::INFINITY);
                sc.came.resize(size, u32::MAX);
            }
            sc.gen = sc.gen.wrapping_add(1);
            if sc.gen == 0 {
                sc.stamp.fill(0);
                sc.gen = 1;
            }
            let gen = sc.gen;
            let mut open = BinaryHeap::new();
            let sk = key(start);
            sc.stamp[sk] = gen;
            sc.cost[sk] = 0.0;
            sc.came[sk] = u32::MAX;
            open.push(Open(guess(start), 0.0, start));
            let mut near = vec![];
            let mut found = false;
            let mut budget = 400_000;
            while let Some(Open(_, g, n)) = open.pop() {
                let nk = key(n);
                if sc.stamp[nk] == gen && g > sc.cost[nk] + 1e-5 {
                    continue;
                }
                if n == goal {
                    found = true;
                    break;
                }
                budget -= 1;
                if budget == 0 {
                    return None;
                }
                self.neighbours(n, &mut near);
                for &(m, step) in &near {
                    let mk = key(m);
                    let c = g + step;
                    let cur = if sc.stamp[mk] == gen { sc.cost[mk] } else { f32::INFINITY };
                    if c < cur {
                        sc.stamp[mk] = gen;
                        sc.cost[mk] = c;
                        sc.came[mk] = nk as u32;
                        open.push(Open(c + guess(m), c, m));
                    }
                }
            }
            if !found {
                return None;
            }
            let mut cells = vec![goal];
            let mut k = key(goal);
            while sc.stamp[k] == gen && sc.came[k] != u32::MAX {
                k = sc.came[k] as usize;
                cells.push((k / MAX_LAYERS, (k % MAX_LAYERS) as u8));
            }
            cells.reverse();
            Some(cells)
        })?;
        let raw: Vec<Vec3> = cells.iter().map(|n| self.point(*n)).collect();
        // straighten: from each corner, go to the farthest point still in plain sight
        let mut path = vec![sp];
        let mut i = 0;
        while i < raw.len() - 1 {
            let mut j = raw.len() - 1;
            while j > i + 1 && !self.clear(raw[i], raw[j]) {
                j -= 1;
            }
            path.push(raw[j]);
            i = j;
        }
        *path.last_mut().unwrap() = gp;
        Some(path)
    }
}

/// A character that walks the baked area by itself (Inspector > Nav Agent).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NavAgent {
    #[serde(default = "d_speed")]
    pub speed: f32,
    /// Its own size, for keeping apart from other agents.
    #[serde(default = "d_radius")]
    pub radius: f32,
    /// Stops this close to the goal.
    #[serde(default = "d_stop")]
    pub stop_distance: f32,
    /// Steers around other agents.
    #[serde(default = "yes")]
    pub avoid: bool,
    /// Turns to face where it walks.
    #[serde(default = "yes")]
    pub turn: bool,
    /// Where it is going and the path to it (not saved).
    #[serde(skip)]
    pub state: AgentState,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AgentState {
    pub goal: Option<Vec3>,
    /// Follows this entity, finding a new path when it moves.
    pub chase: Option<u64>,
    pub path: Vec<Vec3>,
    pub next: usize,
    pub repath: f32,
    /// The goal could not be reached.
    pub blocked: bool,
    pub velocity: Vec3,
}

fn d_speed() -> f32 {
    3.5
}
fn d_stop() -> f32 {
    0.3
}
fn yes() -> bool {
    true
}

impl Default for NavAgent {
    fn default() -> Self {
        NavAgent { speed: d_speed(), radius: d_radius(), stop_distance: d_stop(), avoid: true, turn: true, state: AgentState::default() }
    }
}

impl NavAgent {
    pub fn moving(&self) -> bool {
        self.state.goal.is_some()
    }
}

/// Moves every agent with a goal one step: plans a path when needed, walks to the next corner,
/// keeps apart from other agents, turns to face its way. Returns the agents that arrived.
pub fn step_agents(scene: &mut Scene, nav: &NavMesh, dt: f32) -> Vec<u64> {
    let mut arrived = vec![];
    // positions of every agent, for keeping apart
    let others: Vec<(u64, Vec3, f32)> = scene
        .entities
        .iter()
        .filter_map(|e| e.agent.as_ref().map(|a| (e.id, scene.world_matrix(e.id).w_axis.truncate(), a.radius)))
        .collect();
    let ids: Vec<u64> = others.iter().map(|o| o.0).collect();
    for id in ids {
        let pos = scene.world_matrix(id).w_axis.truncate();
        let chase_pos = scene.get(id).and_then(|e| e.agent.as_ref()).and_then(|a| a.state.chase).and_then(|c| scene.get(c).map(|_| scene.world_matrix(c).w_axis.truncate()));
        let parent = scene.parent_matrix(id);
        let Some(e) = scene.get_mut(id) else { continue };
        let dynamic = e.physics.as_ref().map(|p| p.kind == crate::scene::BodyKind::Dynamic).unwrap_or(false);
        let Some(a) = e.agent.as_mut() else { continue };
        if let Some(c) = chase_pos {
            a.state.goal = Some(c);
        }
        let Some(goal) = a.state.goal else {
            a.state.velocity = Vec3::ZERO;
            continue;
        };
        a.state.repath -= dt;
        let goal_moved = a.state.path.last().map(|l| Vec2::new(l.x - goal.x, l.z - goal.z).length() > 0.75 || (l.y - goal.y).abs() > 2.0).unwrap_or(true);
        if a.state.path.is_empty() || (goal_moved && a.state.repath <= 0.0) {
            a.state.repath = 0.4;
            match nav.find_path(pos, goal) {
                Some(p) => {
                    a.state.path = p;
                    a.state.next = 1;
                    a.state.blocked = false;
                }
                None => {
                    a.state.blocked = true;
                    a.state.path.clear();
                    a.state.velocity = Vec3::ZERO;
                    if dynamic {
                        if let Some(p) = &mut e.physics {
                            p.velocity.x = 0.0;
                            p.velocity.z = 0.0;
                        }
                    }
                    continue;
                }
            }
        }
        let end = *a.state.path.last().unwrap();
        let flat = |v: Vec3| Vec3::new(v.x, 0.0, v.z);
        // (right under or over the goal, on another floor, the way is not done yet)
        let same_floor = (end.y - pos.y).abs() < 2.0 || a.state.next + 1 >= a.state.path.len();
        if same_floor && flat(end - pos).length() <= a.stop_distance.max(0.05) {
            if a.state.chase.is_none() {
                a.state.goal = None;
                a.state.path.clear();
                arrived.push(id);
            }
            a.state.velocity = Vec3::ZERO;
            if let Some(p) = e.physics.as_mut().filter(|_| dynamic) {
                p.velocity.x = 0.0;
                p.velocity.z = 0.0;
            }
            continue;
        }
        // next corner: skip the ones already reached
        while a.state.next < a.state.path.len() - 1 && flat(a.state.path[a.state.next] - pos).length() < a.radius.max(0.2) {
            a.state.next += 1;
        }
        let target = a.state.path[a.state.next.min(a.state.path.len() - 1)];
        let mut dir = flat(target - pos).normalize_or_zero();
        // keep apart: push away from agents that are too close
        if a.avoid {
            let mut push = Vec3::ZERO;
            for (oid, op, or) in &others {
                if *oid == id {
                    continue;
                }
                let d = flat(pos - *op);
                let gap = d.length() - (a.radius + or);
                if gap < 0.6 {
                    let away = d.normalize_or(Vec3::X);
                    // pass to the side rather than only backing off
                    let side = Vec3::new(-dir.z, 0.0, dir.x);
                    let k = ((0.6 - gap) / 0.6).clamp(0.0, 1.0);
                    push += (away + side * away.dot(side).signum() * 0.5) * k;
                }
            }
            dir = (dir + push * 0.8).normalize_or(dir);
        }
        // slow down for the last metre
        let left = flat(end - pos).length();
        let speed = a.speed * (left / 1.0).clamp(0.35, 1.0);
        let v = dir * speed;
        a.state.velocity = v;
        let turn = a.turn;
        if dynamic {
            if let Some(p) = &mut e.physics {
                p.velocity.x = v.x;
                p.velocity.z = v.z;
            }
        } else {
            // no body: glide over the floor
            let mut next = pos + v * dt;
            if let Some(y) = nav.height_at(next) {
                next.y = y;
            }
            if let Some(inv) = crate::scene::inverse_of(parent) {
                e.position = inv.transform_point3(next);
            }
        }
        if turn && v.length_squared() > 1e-4 {
            // forward is -Z: face the way it walks, turning smoothly
            let want = (-v.x).atan2(-v.z).to_degrees();
            let diff = (want - e.rotation.y + 540.0).rem_euclid(360.0) - 180.0;
            e.rotation.y += diff * (dt * 10.0).min(1.0);
        }
    }
    arrived
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::{BodyKind, ColliderShape, Physics, Scene, Shape};

    /// A 20 x 20 floor with a wall across the middle that has a gap at one end, a crate, and
    /// a raised platform with a ramp.
    fn level() -> Scene {
        let mut s = Scene::empty();
        let solid = |s: &mut Scene, name: &str, pos: Vec3, scale: Vec3, rot_x: f32| {
            let id = s.add_mesh(Shape::Cube);
            let e = s.get_mut(id).unwrap();
            e.name = name.into();
            e.position = pos;
            e.scale = scale;
            e.rotation.x = rot_x;
            e.physics = Some(Physics::new(BodyKind::Static, ColliderShape::Box));
            id
        };
        solid(&mut s, "Floor", Vec3::new(0.0, -0.5, 0.0), Vec3::new(20.0, 1.0, 20.0), 0.0);
        solid(&mut s, "Wall", Vec3::new(-1.5, 1.5, 0.0), Vec3::new(17.0, 3.0, 0.5), 0.0); // gap at x > 7
        solid(&mut s, "Crate", Vec3::new(-5.0, 0.5, -5.0), Vec3::new(1.0, 1.0, 1.0), 0.0);
        solid(&mut s, "Platform", Vec3::new(5.0, 0.5, 6.0), Vec3::new(4.0, 1.0, 4.0), 0.0);
        s
    }

    #[test]
    fn baking_finds_the_floor_and_leaves_out_walls_and_crates() {
        let s = level();
        let nav = NavMesh::bake(&s, &NavSettings::default());
        assert!(nav.count() > 1000, "{}", nav.count());
        assert!(nav.height_at(Vec3::new(0.0, 0.0, 5.0)).map(|y| y.abs() < 0.01).unwrap_or(false));
        // inside the wall, on and under the crate: not walkable at floor height
        assert!(nav.nearest(Vec3::new(-1.5, 0.0, 0.0), 0.05).is_none(), "wall");
        assert!(nav.height_at(Vec3::new(-5.0, 0.0, -5.0)).map(|y| y > 0.5).unwrap_or(true), "under the crate");
        // the top of the platform is walkable, one metre up
        assert!((nav.height_at(Vec3::new(5.0, 1.0, 6.0)).unwrap() - 1.0).abs() < 0.01);
    }

    #[test]
    fn paths_go_around_the_wall_through_the_gap() {
        let s = level();
        let nav = NavMesh::bake(&s, &NavSettings::default());
        let path = nav.find_path(Vec3::new(-5.0, 0.0, -4.0), Vec3::new(-5.0, 0.0, 4.0)).expect("reachable");
        assert!(path.len() >= 3, "{path:?}");
        // it goes through the gap at the end of the wall
        assert!(path.iter().any(|p| p.x > 6.5), "{path:?}");
        // every straight piece stays walkable
        for w in path.windows(2) {
            assert!(nav.clear(w[0], w[1]), "{:?} -> {:?}", w[0], w[1]);
        }
        // the platform's top (a 1 m step, higher than an agent can climb) cannot be reached
        assert!(nav.find_path(Vec3::new(0.0, 0.0, 6.0), Vec3::new(5.0, 1.0, 6.0)).is_none());
        // with big steps allowed it can
        let tall = NavMesh::bake(&s, &NavSettings { step: 1.1, ..Default::default() });
        assert!(tall.find_path(Vec3::new(0.0, 0.0, 6.0), Vec3::new(5.0, 1.0, 6.0)).is_some());
    }

    #[test]
    fn a_goal_on_the_floor_above_is_reached_by_the_ramp() {
        // a floor, a slab 3 m over it and a ramp between them
        let mut s = Scene::empty();
        let mut solid = |pos: Vec3, size: Vec3, turn: Vec3| {
            let id = s.add_mesh(crate::scene::Shape::Cube);
            let e = s.get_mut(id).unwrap();
            (e.position, e.scale, e.rotation) = (pos, size, turn);
            e.physics = Some(crate::scene::Physics::new(crate::scene::BodyKind::Static, crate::scene::ColliderShape::Box));
        };
        solid(Vec3::new(0.0, -0.1, 0.0), Vec3::new(24.0, 0.2, 12.0), Vec3::ZERO);
        solid(Vec3::new(-6.0, 2.9, 0.0), Vec3::new(10.0, 0.2, 8.0), Vec3::ZERO);
        let slope = (3.0f32 / 8.0).atan();
        let long = (64.0f32 + 9.0).sqrt();
        solid(Vec3::new(3.0, 1.5, 0.0) - Vec3::new(slope.sin(), slope.cos(), 0.0) * 0.1, Vec3::new(long, 0.2, 3.0), Vec3::new(0.0, 0.0, -slope.to_degrees()));
        let nav = NavMesh::bake(&s, &NavSettings::default());
        // right under the goal, and still a whole walk away
        let id = s.add_empty("Agent");
        s.get_mut(id).unwrap().position = Vec3::new(-6.0, 0.0, 0.0);
        let mut a = NavAgent::default();
        a.state.goal = Some(Vec3::new(-6.0, 3.0, 0.0));
        s.get_mut(id).unwrap().agent = Some(a);
        let mut far: f32 = -6.0;
        for i in 0..(60 * 40) {
            let there = step_agents(&mut s, &nav, 1.0 / 60.0);
            let p = s.get(id).unwrap().position;
            far = far.max(p.x);
            if !there.is_empty() {
                assert!((p.y - 3.0).abs() < 0.3, "arrived upstairs, not under it: {p} after {i} frames");
                // (the foot of the ramp is at 7; it may step on where that is one step high)
                assert!(far > 5.0, "by the ramp: {far}");
                return;
            }
        }
        panic!("never arrived: {}", s.get(id).unwrap().position);
    }

    #[test]
    fn agents_walk_to_their_goal_and_keep_apart() {
        let mut s = level();
        let nav = NavMesh::bake(&s, &NavSettings::default());
        // two agents cross the gap at the end of the wall from opposite sides
        let mut agents = vec![];
        for (i, (from, to)) in [(Vec3::new(-6.0, 0.0, -4.0), Vec3::new(-6.0, 0.0, 4.0)), (Vec3::new(8.5, 0.0, 3.0), Vec3::new(8.5, 0.0, -3.0))].iter().enumerate() {
            let id = s.add_empty(&format!("Agent{i}"));
            let e = s.get_mut(id).unwrap();
            e.position = *from;
            let mut a = NavAgent::default();
            a.state.goal = Some(*to);
            e.agent = Some(a);
            agents.push((id, *to));
        }
        let mut arrived = vec![];
        let mut closest = f32::INFINITY;
        for _ in 0..(60 * 30) {
            arrived.extend(step_agents(&mut s, &nav, 1.0 / 60.0));
            let (a, b) = (s.get(agents[0].0).unwrap().position, s.get(agents[1].0).unwrap().position);
            closest = closest.min(Vec2::new(a.x - b.x, a.z - b.z).length());
            if arrived.len() == 2 {
                break;
            }
        }
        assert_eq!(arrived.len(), 2, "both reach their goals");
        assert!(closest > 0.5, "they never walk through each other: {closest}");
        for (id, to) in &agents {
            let p = s.get(*id).unwrap().position;
            assert!(Vec2::new(p.x - to.x, p.z - to.z).length() < 0.4, "{p} vs {to}");
        }
        // the second walked south (-Z), which is forward: it faces about 0 degrees
        let yaw = (s.get(agents[1].0).unwrap().rotation.y + 180.0).rem_euclid(360.0) - 180.0;
        assert!(yaw.abs() < 45.0, "yaw {yaw}");
    }
}
