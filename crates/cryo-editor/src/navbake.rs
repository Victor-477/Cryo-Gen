//! Works out the walkable area (`navmesh.rs`) from what is solid in a scene, a block at a time, and
//! keeps it right while the game runs: when a door opens or a bridge falls, only the blocks it
//! touches are worked out again, by another thread, and the game goes on with the ones it had.

use crate::navmesh::{Block, Key, Leap, Link, NavMesh, NavSettings, SIDE};
use crate::physics::{static_mark, static_shape, StaticShape};
use crate::scene::Scene;
use glam::{Vec2, Vec3};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;

/// Most floors, one above the other, kept in one column.
const LAYERS: usize = 4;
/// Most blocks: a larger world gets larger columns.
const MOST: usize = 4096;
/// Squares, in metres, that say which triangles of a model are near a place.
const SQUARE: f32 = 16.0;
/// The same, inside of what is being worked out.
const BUCKET: f32 = 4.0;

type Triangle = ([Vec3; 3], Vec3);

/// Something solid, ready to be looked at from above.
struct Solid {
    shape: StaticShape,
    lo: Vec3,
    hi: Vec3,
    /// The triangles of a model, in the world, with their normals.
    tris: Vec<Triangle>,
    /// Which ones are in each square of the ground, and the ones that are in too many.
    squares: HashMap<Key, Vec<u32>>,
    wide: Vec<u32>,
}

fn squares_of(lo: Vec2, hi: Vec2, size: f32) -> impl Iterator<Item = Key> {
    let (a, b) = ((lo / size).floor().as_ivec2(), (hi / size).floor().as_ivec2());
    (a.y..=b.y).flat_map(move |z| (a.x..=b.x).map(move |x| (x, z)))
}

fn how_many(lo: Vec2, hi: Vec2, size: f32) -> f64 {
    let n = (hi / size).floor().as_dvec2() - (lo / size).floor().as_dvec2() + 1.0;
    n.x * n.y
}

impl Solid {
    fn new(shape: StaticShape) -> Solid {
        let mut s = Solid { shape, lo: Vec3::INFINITY, hi: Vec3::NEG_INFINITY, tris: vec![], squares: HashMap::new(), wide: vec![] };
        let mut grow = |p: Vec3| (s.lo, s.hi) = (s.lo.min(p), s.hi.max(p));
        match &s.shape {
            StaticShape::Box { center, rot, half } => {
                for i in 0..8 {
                    grow(*center + *rot * (*half * crate::areas::corner(i)));
                }
            }
            StaticShape::Sphere { center, r } => {
                grow(*center - *r);
                grow(*center + *r);
            }
            StaticShape::Tris { mesh, world } => {
                for t in mesh.iter() {
                    let t = t.map(|v| world.transform_point3(v));
                    let n = (t[1] - t[0]).cross(t[2] - t[0]).normalize_or_zero();
                    if n != Vec3::ZERO {
                        t.into_iter().for_each(&mut grow);
                        s.tris.push((t, n));
                    }
                }
            }
            StaticShape::Height { field, world, .. } => {
                for i in 0..4 {
                    let c = crate::areas::corner(i * 2);
                    grow(world.transform_point3(Vec3::new(field.size.x * 0.5 * c.y, 0.0, field.size.y * 0.5 * c.z)));
                }
            }
        }
        for (i, (t, _)) in s.tris.iter().enumerate() {
            let (lo, hi) = around(t);
            if how_many(lo, hi, SQUARE) > 64.0 {
                s.wide.push(i as u32);
            } else {
                squares_of(lo, hi, SQUARE).for_each(|k| s.squares.entry(k).or_default().push(i as u32));
            }
        }
        s
    }

    fn touches(&self, lo: Vec2, hi: Vec2) -> bool {
        self.lo.x <= hi.x && self.hi.x >= lo.x && self.lo.z <= hi.y && self.hi.z >= lo.y
    }

    /// The blocks that it is in or near.
    fn blocks(&self, near: f32, block: f32) -> (Vec2, Vec2, f64) {
        let (lo, hi) = (flat(self.lo) - near, flat(self.hi) + near);
        (lo, hi, if lo.is_finite() && hi.is_finite() { how_many(lo, hi, block) } else { 0.0 })
    }
}

fn flat(v: Vec3) -> Vec2 {
    Vec2::new(v.x, v.z)
}

fn around(t: &[Vec3; 3]) -> (Vec2, Vec2) {
    let t = t.map(flat);
    (t[0].min(t[1]).min(t[2]), t[0].max(t[1]).max(t[2]))
}

/// A surface crossed by the vertical line of a column.
struct Hit {
    y: f32,
    /// Its normal faces up (a floor); otherwise a ceiling.
    up: bool,
    /// How steep: the normal's Y.
    ny: f32,
}

/// What is solid near some place.
struct Near<'a> {
    solids: Vec<&'a Solid>,
    tris: Vec<&'a Triangle>,
    /// Indices into `tris`, by square of the ground.
    buckets: Vec<Vec<u32>>,
    origin: Vec2,
    w: usize,
    h: usize,
    /// How far from a column a wall gets in its way.
    reach: f32,
    /// The size of a column.
    cell: f32,
}

/// What a column goes through.
#[derive(Default)]
struct Column {
    hits: Vec<Hit>,
    /// The heights of the walls that pass close to it.
    walls: Vec<(f32, f32)>,
}

impl<'a> Near<'a> {
    fn new(all: impl Iterator<Item = &'a Solid>, lo: Vec2, hi: Vec2, reach: f32, cell: f32) -> Near<'a> {
        let solids: Vec<&Solid> = all.filter(|s| s.touches(lo - reach, hi + reach)).collect();
        let size = ((hi - lo) / BUCKET).ceil().max(Vec2::ONE);
        let (w, h) = (size.x as usize, size.y as usize);
        let mut near = Near { solids, tris: vec![], buckets: vec![vec![]; w * h], origin: lo, w, h, reach, cell };
        for s in near.solids.iter().filter(|s| !s.tris.is_empty()) {
            let mut some: Vec<u32> = squares_of(lo - reach, hi + reach, SQUARE).filter_map(|k| s.squares.get(&k)).flatten().chain(&s.wide).copied().collect();
            some.sort_unstable();
            some.dedup();
            for i in some {
                let t = &s.tris[i as usize];
                let (a, b) = around(&t.0);
                let (a, b) = ((a - reach - lo) / BUCKET, (b + reach - lo) / BUCKET);
                if b.x < 0.0 || b.y < 0.0 || a.x >= w as f32 || a.y >= h as f32 {
                    continue;
                }
                let n = near.tris.len() as u32;
                near.tris.push(t);
                for z in a.y.max(0.0) as usize..=(b.y as usize).min(h - 1) {
                    for x in a.x.max(0.0) as usize..=(b.x as usize).min(w - 1) {
                        near.buckets[z * w + x].push(n);
                    }
                }
            }
        }
        near
    }

    /// Every surface the vertical line through a place crosses, and the walls close to it.
    fn column(&self, p: Vec2, out: &mut Column) {
        let Column { hits, walls } = out;
        hits.clear();
        walls.clear();
        let reach = self.reach;
        for s in &self.solids {
            if !s.touches(p - reach, p + reach) {
                continue;
            }
            match &s.shape {
                StaticShape::Box { center, rot, half } => {
                    // a vertical line in the box's space
                    let inv = rot.inverse();
                    let o = inv * (Vec3::new(p.x, center.y, p.y) - *center);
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
                        hits.push(Hit { y: center.y + t1, up: true, ny: (*rot * n1).y.abs() });
                        hits.push(Hit { y: center.y + t0, up: false, ny: (*rot * n0).y.abs() });
                    } else if let Some(i) = (0..3).find(|i| d[*i].abs() > 0.999) {
                        // a wall that is thinner than a column goes by between two of them
                        let (j, k) = ((i + 1) % 3, (i + 2) % 3);
                        let far = Vec2::new(o[j].abs() - half[j], o[k].abs() - half[k]).max(Vec2::ZERO).length();
                        if half[j].min(half[k]) * 2.0 < self.cell && far <= self.cell * 0.5 {
                            walls.push((center.y - half[i], center.y + half[i]));
                        }
                    }
                }
                StaticShape::Sphere { center, r } => {
                    let d2 = (p - flat(*center)).length_squared();
                    if d2 < r * r {
                        let hh = (r * r - d2).sqrt();
                        hits.push(Hit { y: center.y + hh, up: true, ny: hh / r });
                        hits.push(Hit { y: center.y - hh, up: false, ny: hh / r });
                    }
                }
                StaticShape::Height { field, world, inv } => {
                    let l = inv.transform_point3(Vec3::new(p.x, 0.0, p.y));
                    if field.covers(l.x, l.z) {
                        let top = world.transform_point3(Vec3::new(l.x, field.height(l.x, l.z), l.z));
                        hits.push(Hit { y: top.y, up: true, ny: field.normal(l.x, l.z).y });
                    }
                    let far = reach * inv.x_axis.truncate().length();
                    let close = field.trunks.around(l.x, l.z, far).filter(|t| Vec2::new(l.x - t.foot.x, l.z - t.foot.z).length() < t.radius + far);
                    walls.extend(close.map(|t| (world.transform_point3(t.foot).y, world.transform_point3(t.foot + Vec3::Y * t.tall).y)));
                }
                StaticShape::Tris { .. } => {}
            }
        }
        let b = ((p - self.origin) / BUCKET).floor();
        if b.x < 0.0 || b.y < 0.0 || b.x as usize >= self.w || b.y as usize >= self.h {
            return;
        }
        for &i in &self.buckets[b.y as usize * self.w + b.x as usize] {
            let (t, n) = self.tris[i as usize];
            let [a, b, c] = t.map(flat);
            if n.y.abs() > 0.3 {
                // a floor or a ceiling: where the vertical line pierces it
                let area = (b - a).perp_dot(c - a);
                if area.abs() < 1e-9 {
                    continue;
                }
                let u = (b - p).perp_dot(c - p) / area;
                let v = (c - p).perp_dot(a - p) / area;
                let w = 1.0 - u - v;
                if u >= -1e-5 && v >= -1e-5 && w >= -1e-5 {
                    hits.push(Hit { y: t[0].y * u + t[1].y * v + t[2].y * w, up: n.y > 0.0, ny: n.y.abs() });
                }
            } else {
                // a wall: blocks the heights it spans when it passes close to the column
                let close = [(a, b), (b, c), (c, a)].iter().any(|&(a, b)| {
                    let ab = b - a;
                    let k = ((p - a).dot(ab) / ab.length_squared().max(1e-9)).clamp(0.0, 1.0);
                    (a + ab * k).distance(p) <= reach
                });
                if close {
                    walls.push((t[0].y.min(t[1].y).min(t[2].y), t[0].y.max(t[1].y).max(t[2].y)));
                }
            }
        }
    }

    /// Whether a point is inside of a box or a sphere (the floor under a crate is no floor), or
    /// under a terrain.
    fn inside(&self, q: Vec3) -> bool {
        self.solids.iter().any(|s| match &s.shape {
            StaticShape::Box { center, rot, half } => (rot.inverse() * (q - *center)).abs().cmplt(*half).all(),
            StaticShape::Sphere { center, r } => q.distance(*center) < *r,
            _ => false,
        })
    }

    /// Whether there is nothing between two heights of a place.
    fn free(&self, p: Vec2, from: f32, to: f32, column: &mut Column) -> bool {
        self.column(p, column);
        let clear = column.hits.iter().all(|h| h.y <= from || h.y >= to) && column.walls.iter().all(|(a, b)| *b <= from || *a >= to);
        let under = |s: &&Solid| match &s.shape {
            StaticShape::Height { field, world, inv } => {
                let l = inv.transform_point3(Vec3::new(p.x, 0.0, p.y));
                field.covers(l.x, l.z) && world.transform_point3(Vec3::new(l.x, field.height(l.x, l.z), l.z)).y >= to
            }
            _ => false,
        };
        clear && !self.inside(Vec3::new(p.x, (from + to) * 0.5, p.y)) && !self.solids.iter().any(under)
    }
}

/// The heights where one can stand in a column.
#[derive(Clone, Copy, Default)]
struct Floors {
    n: usize,
    y: [f32; LAYERS],
}

impl Floors {
    fn all(&self) -> &[f32] {
        &self.y[..self.n]
    }

    fn push(&mut self, y: f32) {
        self.y[self.n] = y;
        self.n += 1;
    }

    fn near(&self, y: f32, step: f32) -> bool {
        self.all().iter().any(|h| (h - y).abs() <= step)
    }
}

/// How the walkable area is worked out, in columns.
#[derive(Clone)]
struct Measures {
    set: NavSettings,
    cell: f32,
    /// Columns that have to be between a spot and an edge.
    inset: i32,
}

impl Measures {
    fn new(set: &NavSettings, cell: f32) -> Measures {
        Measures { set: set.clone(), cell, inset: (set.agent_radius / cell).round() as i32 }
    }

    fn block(&self) -> f32 {
        self.cell * SIDE as f32
    }

    /// How far a wall or a floor changes what is around it.
    fn margin(&self) -> f32 {
        self.reach() + (self.inset + 1) as f32 * self.cell
    }

    fn reach(&self) -> f32 {
        self.cell * 0.5 + self.set.agent_radius * 0.5
    }

    fn leaps(&self) -> bool {
        self.set.drop > 0.0 || self.set.jump > 0.0
    }

    /// Columns from one side of a leap to the other, at most: the gap, and what is kept from both edges.
    fn widest(&self) -> i32 {
        (self.set.jump / self.cell).ceil() as i32 + self.inset * 2 + 1
    }

    /// Blocks around one that a leap from it can get to.
    fn rings(&self) -> i32 {
        if self.leaps() { (self.widest() + SIDE - 1) / SIDE } else { 1 }
    }

    /// Where a block is.
    fn place(&self, key: Key) -> Vec2 {
        Vec2::new(key.0 as f32, key.1 as f32) * self.block()
    }

    /// What is solid in a block and so many columns around it.
    fn near<'a>(&self, solids: &'a BTreeMap<u64, Solid>, key: Key, columns: i32) -> Near<'a> {
        let lo = self.place(key);
        let more = columns as f32 * self.cell;
        Near::new(solids.values(), lo - more, lo + self.block() + more, self.reach(), self.cell)
    }

    /// The floors of a block, at a distance from walls and edges.
    fn floors(&self, solids: &BTreeMap<u64, Solid>, key: Key) -> Block {
        let s = &self.set;
        let near = self.near(solids, key, self.inset);
        if near.solids.is_empty() {
            return Block::default();
        }
        let (side, lo) = ((SIDE + self.inset * 2) as usize, self.place(key) - self.inset as f32 * self.cell);
        let min_ny = s.max_slope.clamp(0.0, 89.0).to_radians().cos();
        let mut floors = vec![Floors::default(); side * side];
        let mut column = Column::default();
        for (i, floors) in floors.iter_mut().enumerate() {
            let p = lo + (Vec2::new((i % side) as f32, (i / side) as f32) + 0.5) * self.cell;
            near.column(p, &mut column);
            column.hits.sort_by(|a, b| b.y.total_cmp(&a.y));
            for (i, f) in column.hits.iter().enumerate() {
                if !f.up || f.ny < min_ny {
                    continue;
                }
                // free height: nothing above within the agent's height
                let room = column.hits[..i].iter().all(|o| o.y >= f.y + s.agent_height || o.y <= f.y + 0.02);
                let walled = column.walls.iter().any(|(a, b)| *b > f.y + s.step && *a < f.y + s.agent_height);
                if room && !walled && !floors.near(f.y, s.agent_height * 0.5) && !near.inside(Vec3::new(p.x, f.y + 0.1, p.y)) {
                    floors.push(f.y);
                    if floors.n == LAYERS {
                        break;
                    }
                }
            }
        }
        // away from the edges (a wall, a drop, the end of the world), a column at a time
        for pass in 1..=self.inset as usize {
            let before = floors.clone();
            for z in pass..side - pass {
                for x in pass..side - pass {
                    let i = z * side + x;
                    let kept = before[i].all().iter().filter(|y| [i - 1, i + 1, i - side, i + side].iter().all(|j| before[*j].near(**y, s.step)));
                    let mut floors_here = Floors::default();
                    kept.for_each(|y| floors_here.push(*y));
                    floors[i] = floors_here;
                }
            }
        }
        let inset = self.inset as usize;
        Block::new((0..(SIDE * SIDE) as usize).map(|i| floors[(i / SIDE as usize + inset) * side + i % SIDE as usize + inset].all()))
    }

    /// The places of a block from where one can jump over a gap or drop from an edge.
    fn leaps_of(&self, whole: &NavMesh, solids: &BTreeMap<u64, Solid>, key: Key) -> Vec<Leap> {
        let mut out = vec![];
        let Some(slot) = whole.slot(key) else { return out };
        let (s, step, wide) = (&self.set, self.set.step, self.widest());
        let mut near = None;
        let mut column = Column::default();
        for from in whole.spots_of(slot) {
            let (c, y) = whole.place(from);
            for (dx, dz) in [(-1, 0), (1, 0), (0, -1), (0, 1)] {
                if whole.spot_near((c.0 + dx, c.1 + dz), y).is_some() {
                    continue;
                }
                let near: &Near = near.get_or_insert_with(|| self.near(solids, key, wide + self.inset));
                let middle = |k: i32| (Vec2::new((c.0 + dx * k) as f32, (c.1 + dz * k) as f32) + 0.5) * self.cell;
                // the whole body has to get through, not only its middle
                let side = Vec2::new(dz as f32, dx as f32) * s.agent_radius;
                let mut free = |k: i32, from: f32, to: f32| [middle(k), middle(k) + side, middle(k) - side].iter().all(|p| near.free(*p, from, to, &mut column));
                // (somewhere on the way there has to be nothing to walk on, or it is only too narrow)
                let mut gap = false;
                let mut fell = s.drop <= 0.0;
                let mut over = Column::default();
                for k in 1..=wide {
                    let at = (c.0 + dx * k, c.1 + dz * k);
                    if !free(k, y + step + 0.05, y + s.agent_height) {
                        break;
                    }
                    let far = (k - 1 - self.inset * 2) as f32 * self.cell;
                    let mut leap = |to: crate::navmesh::Spot, h: f32| {
                        let long = Vec2::new(k as f32, (y - h).max(0.0) / self.cell).length();
                        out.push(Leap { from: from.1, to: (whole.key(to.0), to.1), cost: long * 1.5 + 2.0 });
                    };
                    if let Some((to, h)) = whole.spot_near(at, y) {
                        if gap && s.jump > 0.0 && far <= s.jump {
                            leap(to, h);
                        }
                        break;
                    }
                    // the first place to come down on
                    let below = whole.floors_at(at).find(|(_, h)| *h < y && *h >= y - s.drop);
                    if let Some((to, h)) = below.filter(|_| !fell && far <= s.jump.max(self.cell)) {
                        fell = true;
                        if free(k, h + step + 0.05, y + s.agent_height) {
                            leap(to, h);
                        }
                    }
                    near.column(middle(k), &mut over);
                    gap |= !over.hits.iter().any(|h| h.up && (h.y - y).abs() <= step);
                }
            }
        }
        out
    }
}

/// Does something for each of these, with some threads.
fn each<T: Send>(keys: &[Key], threads: usize, work: impl Fn(Key) -> T + Sync) -> Vec<(Key, T)> {
    if threads < 2 || keys.len() < 4 {
        return keys.iter().map(|k| (*k, work(*k))).collect();
    }
    let next = AtomicUsize::new(0);
    let some = || std::iter::from_fn(|| keys.get(next.fetch_add(1, Ordering::Relaxed))).map(|k| (*k, work(*k))).collect::<Vec<_>>();
    std::thread::scope(|s| {
        let helpers: Vec<_> = (1..threads.min(keys.len())).map(|_| s.spawn(some)).collect();
        let mut all = some();
        helpers.into_iter().for_each(|h| all.extend(h.join().unwrap_or_default()));
        all
    })
}

fn rings(keys: &HashSet<Key>, n: i32) -> HashSet<Key> {
    keys.iter().flat_map(|k| (-n..=n).flat_map(move |z| (-n..=n).map(move |x| (k.0 + x, k.1 + z)))).collect()
}

type Blocks = HashMap<Key, Arc<Block>>;

/// Puts blocks where they go, and says which ones are not what they were.
fn renew(blocks: &mut Blocks, new: Vec<(Key, Block)>) -> HashSet<Key> {
    let mut changed = HashSet::new();
    for (key, block) in new {
        if blocks.get(&key).map_or(block.is_empty(), |b| **b == block) {
            continue;
        }
        changed.insert(key);
        if block.is_empty() {
            blocks.remove(&key);
        } else {
            blocks.insert(key, Arc::new(block));
        }
    }
    changed
}

/// What changed in a scene.
#[derive(Default)]
struct Change {
    gone: Vec<u64>,
    came: Vec<(u64, StaticShape)>,
    links: Option<Vec<Link>>,
}

/// All that is known of what can be walked on.
struct Ground {
    how: Measures,
    solids: BTreeMap<u64, Solid>,
    links: Vec<Link>,
    /// What one could stand on.
    floors: Blocks,
    /// The same, without the specks that nobody gets to.
    clean: Blocks,
    /// The same, with what goes from one block to others.
    done: Blocks,
}

impl Ground {
    fn new(set: &NavSettings) -> Ground {
        Ground { how: Measures::new(set, set.cell.clamp(0.1, 4.0)), solids: BTreeMap::new(), links: vec![], floors: HashMap::new(), clean: HashMap::new(), done: HashMap::new() }
    }

    /// Larger columns when there is too much ground for the ones that were asked for.
    fn fit(&mut self) {
        loop {
            let (block, mut all, mut sum) = (self.how.block(), HashSet::new(), 0.0);
            for s in self.solids.values() {
                let (lo, hi, n) = s.blocks(0.0, block);
                sum = n.max(sum);
                if sum <= MOST as f64 {
                    all.extend(squares_of(lo, hi, block));
                    sum = all.len() as f64;
                }
            }
            if sum <= MOST as f64 {
                return;
            }
            self.how = Measures::new(&self.how.set, self.how.cell * ((sum / MOST as f64).sqrt() as f32).max(1.05));
        }
    }

    /// Works out what changes with something, with some threads. `None`: nothing did.
    fn change(&mut self, what: Change, threads: usize) -> Option<NavMesh> {
        let first = self.solids.is_empty();
        let mut dirty = vec![];
        for id in &what.gone {
            dirty.extend(self.solids.remove(id).map(|s| (s.lo, s.hi)));
        }
        for (id, shape) in what.came {
            let s = Solid::new(shape);
            dirty.push((s.lo, s.hi));
            dirty.extend(self.solids.insert(id, s).map(|s| (s.lo, s.hi)));
        }
        if first {
            self.how = Measures::new(&self.how.set, self.how.set.cell.clamp(0.1, 4.0));
            self.fit();
        }
        let how = self.how.clone();
        let mut keys: HashSet<Key> = HashSet::new();
        for (lo, hi) in dirty.iter().filter(|(lo, hi)| lo.is_finite() && hi.is_finite()) {
            let (lo, hi) = (flat(*lo) - how.margin(), flat(*hi) + how.margin());
            if how_many(lo, hi, how.block()) > MOST as f64 * 4.0 {
                // far more than fits: all of it again, with larger columns
                let all = std::mem::take(&mut self.solids);
                *self = Ground { solids: all, links: std::mem::take(&mut self.links), ..Ground::new(&how.set) };
                self.fit();
                let what = Change { links: what.links, ..Default::default() };
                let every = self.solids.values().flat_map(|s| squares_of(flat(s.lo), flat(s.hi), self.how.block())).collect();
                return self.renew(every, what.links, threads);
            }
            keys.extend(squares_of(lo, hi, how.block()));
        }
        self.renew(keys, what.links, threads)
    }

    fn renew(&mut self, dirty: HashSet<Key>, links: Option<Vec<Link>>, threads: usize) -> Option<NavMesh> {
        let how = &self.how;
        let sorted = |keys: HashSet<Key>| {
            let mut all: Vec<Key> = keys.into_iter().collect();
            all.sort_unstable();
            all
        };
        let new = each(&sorted(dirty.clone()), threads, |k| how.floors(&self.solids, k));
        let changed = renew(&mut self.floors, new);

        // drop specks no one can walk around on (tops of posts, gaps between crates)
        let whole = NavMesh::of(&self.floors, how.cell, how.set.step);
        let least = (2.0 / (how.cell * how.cell)).ceil() as usize;
        let new = each(&sorted(rings(&changed, 1)), threads, |k| whole.without_specks(k, least));
        let changed = renew(&mut self.clean, new);

        // what goes from one block to the next ones
        let whole = NavMesh::of(&self.clean, how.cell, how.set.step);
        let mut touched = rings(&changed, how.rings());
        if how.leaps() {
            // (a wall in the middle of a gap changes no floor)
            touched.extend(rings(&dirty, how.rings()));
        }
        let new = each(&sorted(touched), threads, |k| {
            let leaps = if how.leaps() { how.leaps_of(&whole, &self.solids, k) } else { vec![] };
            whole.with_ways(k, leaps)
        });
        let changed = renew(&mut self.done, new);
        if changed.is_empty() && links.is_none() {
            return None;
        }
        self.links = links.unwrap_or(std::mem::take(&mut self.links));
        Some(self.mesh())
    }

    fn mesh(&self) -> NavMesh {
        let mut mesh = NavMesh::of(&self.done, self.how.cell, self.how.set.step);
        mesh.join(&self.links);
        mesh
    }
}

/// How often it looks for what moved, in seconds.
const LOOK: f32 = 0.1;

/// The walkable area of a running game, which follows what happens in it.
pub struct Keeper {
    mesh: Arc<NavMesh>,
    /// What is solid: its mark when it was last looked at, whether it is part of the ground (not
    /// while it moves), and in which look it was seen.
    seen: HashMap<u64, (u64, bool, u32)>,
    links: Vec<Link>,
    looks: u32,
    wait: f32,
    /// What it knows, until something changes: then another thread has it.
    ground: Option<Ground>,
    worker: Option<(Sender<Change>, Receiver<(usize, Option<NavMesh>)>)>,
    asked: usize,
}

/// Those that walk by themselves, with all that they carry, are no ground.
fn walks(scene: &Scene, walkers: &HashSet<u64>, id: u64) -> bool {
    let mut up = Some(id);
    for _ in 0..64 {
        let Some(i) = up else { return false };
        if walkers.contains(&i) {
            return true;
        }
        up = scene.get(i).and_then(|e| e.parent);
    }
    false
}

/// What is solid and does not walk.
fn solid_things(scene: &Scene) -> impl Iterator<Item = &crate::scene::Entity> {
    let walkers: HashSet<u64> = scene.entities.iter().filter(|e| e.agent.is_some()).map(|e| e.id).collect();
    scene.entities.iter().filter(move |e| e.physics.is_some() && (walkers.is_empty() || !walks(scene, &walkers, e.id)))
}

fn threads() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get()).min(8)
}

fn work_out(scene: &Scene, set: &NavSettings) -> (Ground, NavMesh) {
    let mut ground = Ground::new(set);
    let came = solid_things(scene).filter_map(|e| Some((e.id, static_shape(scene, e)?))).collect();
    let mesh = ground.change(Change { came, links: Some(Link::all(scene)), ..Default::default() }, threads());
    let mesh = mesh.unwrap_or_else(|| ground.mesh());
    (ground, mesh)
}

/// The walkable area of a scene as it is now.
#[cfg(test)]
pub fn bake(scene: &Scene, set: &NavSettings) -> NavMesh {
    work_out(scene, set).1
}

impl Keeper {
    pub fn new(scene: &Scene) -> Keeper {
        let (ground, mesh) = work_out(scene, &scene.navigation);
        let seen = solid_things(scene).filter_map(|e| Some((e.id, (static_mark(scene, e)?, true, 0)))).collect();
        Keeper { mesh: Arc::new(mesh), seen, links: Link::all(scene), looks: 0, wait: LOOK, ground: Some(ground), worker: None, asked: 0 }
    }

    pub fn mesh(&self) -> &Arc<NavMesh> {
        &self.mesh
    }

    /// Looks at what moved, came or went, asks for its blocks, and takes the ones that are ready.
    pub fn follow(&mut self, scene: &Scene, dt: f32) {
        self.take(false);
        self.wait -= dt;
        if self.wait > 0.0 {
            return;
        }
        self.wait = LOOK;
        self.looks += 1;
        let mut what = Change::default();
        for e in solid_things(scene) {
            let Some(mark) = static_mark(scene, e) else { continue };
            let (before, inside, look) = self.seen.entry(e.id).or_insert((0, false, 0));
            *look = self.looks;
            if *before != mark {
                // while it moves there is nothing there: nobody waits for a door to be all open
                *before = mark;
                if std::mem::take(inside) {
                    what.gone.push(e.id);
                }
            } else if !*inside {
                *inside = true;
                what.came.extend(static_shape(scene, e).map(|s| (e.id, s)));
            }
        }
        let looks = self.looks;
        self.seen.retain(|id, (_, inside, look)| {
            if *look != looks && *inside {
                what.gone.push(*id);
            }
            *look == looks
        });
        let links = Link::all(scene);
        if links != self.links {
            self.links = links.clone();
            what.links = Some(links);
        }
        if !what.gone.is_empty() || !what.came.is_empty() || what.links.is_some() {
            self.ask(what);
        }
    }

    fn ask(&mut self, what: Change) {
        if let Some(mut ground) = self.ground.take() {
            let (ask, asked) = channel::<Change>();
            let (give, given) = channel();
            // (half of the processor: the game goes on)
            let threads = (threads() / 2).max(1);
            let work = move || {
                while let Ok(mut what) = asked.recv() {
                    let mut n = 1;
                    let mut new = None;
                    loop {
                        new = ground.change(what, threads).or(new);
                        let Ok(more) = asked.try_recv() else { break };
                        what = more;
                        n += 1;
                    }
                    if give.send((n, new)).is_err() {
                        return;
                    }
                }
            };
            if std::thread::Builder::new().name("navigation".into()).spawn(work).is_ok() {
                self.worker = Some((ask, given));
            }
        }
        if self.worker.as_ref().is_some_and(|(ask, _)| ask.send(what).is_ok()) {
            self.asked += 1;
        }
    }

    fn take(&mut self, wait: bool) {
        let Some((_, given)) = &self.worker else { return };
        while self.asked > 0 {
            let Some((n, new)) = (if wait { given.recv().ok() } else { given.try_recv().ok() }) else { return };
            self.asked -= n;
            if let Some(mesh) = new {
                self.mesh = Arc::new(mesh);
            }
        }
    }

    /// Whether there is something to come: asked for, or that moved a moment ago.
    pub fn busy(&self) -> bool {
        self.asked > 0 || self.seen.values().any(|(_, inside, _)| !inside)
    }

    /// Waits for what it asked for.
    #[cfg(test)]
    pub fn settle(&mut self) {
        self.take(true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::navmesh::{step_agents, Happened, NavAgent, NavLink};
    use crate::runtime::{InputState, Runtime};
    use crate::scene::{BodyKind, ColliderShape, Physics, PhysicsEngine, ScriptRef, Shape};

    const DT: f32 = 1.0 / 60.0;

    fn solid(s: &mut Scene, pos: Vec3, size: Vec3) -> u64 {
        let id = s.add_mesh(Shape::Cube);
        let e = s.get_mut(id).unwrap();
        (e.position, e.scale) = (pos, size);
        e.physics = Some(Physics::new(BodyKind::Static, ColliderShape::Box));
        id
    }

    /// Lets the area follow what was done to the scene.
    fn catch_up(k: &mut Keeper, s: &Scene) {
        for _ in 0..3 {
            k.follow(s, LOOK);
        }
        k.settle();
    }

    #[test]
    fn what_follows_the_scene_ends_as_what_is_worked_out_anew() {
        let mut seed = 7u32;
        let mut dice = |lo: f32, hi: f32| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            lo + (hi - lo) * ((seed >> 8) as f32 / (1 << 24) as f32)
        };
        let mut s = Scene::empty();
        s.navigation = NavSettings { drop: 4.0, jump: 1.5, ..Default::default() };
        solid(&mut s, Vec3::new(0.0, -0.5, 0.0), Vec3::new(50.0, 1.0, 50.0));
        // a ramp and a wall of triangles, with their holes
        let model: Arc<crate::physics::Tris> = Arc::new(vec![
            [Vec3::new(-2.0, 0.0, 3.0), Vec3::new(2.0, 0.0, 3.0), Vec3::new(2.0, 2.0, -3.0)],
            [Vec3::new(-2.0, 0.0, 3.0), Vec3::new(2.0, 2.0, -3.0), Vec3::new(-2.0, 2.0, -3.0)],
            [Vec3::new(-2.0, 0.0, -3.0), Vec3::new(2.0, 0.0, -3.0), Vec3::new(2.0, 4.0, -3.0)],
        ]);
        let mut place = |s: &mut Scene, id: u64| {
            let e = s.get_mut(id).unwrap();
            e.position = Vec3::new(dice(-26.0, 26.0), dice(0.0, 2.5), dice(-26.0, 26.0));
            e.rotation = Vec3::Y * dice(0.0, 360.0);
            e.scale = Vec3::new(dice(0.5, 6.0), dice(0.3, 3.0), dice(0.5, 6.0));
            let p = e.physics.as_mut().unwrap();
            let kind = dice(0.0, 3.0) as u32;
            p.collider = [ColliderShape::Box, ColliderShape::Sphere, ColliderShape::Mesh][kind as usize];
            if kind == 2 {
                e.scale = Vec3::ONE;
                p.mesh = Some(model.clone());
            }
            dice(0.0, 8.0) as u32
        };
        let mut things: Vec<u64> = (0..25).map(|_| solid(&mut s, Vec3::ZERO, Vec3::ONE)).collect();
        for id in &things {
            place(&mut s, *id);
        }
        let mut k = Keeper::new(&s);
        let mut versions = HashSet::from([k.mesh().version]);
        for turn in 0..40 {
            for i in [turn % 25, (turn * 7) % 25] {
                match place(&mut s, things[i]) {
                    0 => {
                        s.remove(things[i]);
                        things[i] = solid(&mut s, Vec3::new(2.0, 1.0, 0.0), Vec3::splat(2.0));
                    }
                    1 => s.get_mut(things[i]).unwrap().visible ^= true,
                    2 => s.get_mut(things[i]).unwrap().physics.as_mut().unwrap().is_trigger ^= true,
                    _ => {}
                }
            }
            catch_up(&mut k, &s);
            versions.insert(k.mesh().version);
            let anew = bake(&s, &s.navigation);
            assert!(anew.count() > 3000 && anew.leaps(Vec3::ZERO, 100.0).count() > 50, "{}", anew.count());
            assert!(k.mesh().same(&anew), "after {turn} changes: {} and {} spots", k.mesh().count(), anew.count());
        }
        assert!(versions.len() > 35);
        // what nothing touches is not worked out again
        let before = k.mesh().clone();
        solid(&mut s, Vec3::new(-20.0, 1.0, -20.0), Vec3::splat(3.0));
        catch_up(&mut k, &s);
        assert!(!k.mesh().same(&before));
        let kept = k.mesh().shared_with(&before);
        assert!(kept >= 6 && kept < k.mesh().blocks_count(), "{kept} of {}", k.mesh().blocks_count());
    }

    #[test]
    fn a_huge_world_gets_larger_columns() {
        let mut s = Scene::empty();
        solid(&mut s, Vec3::new(0.0, -0.5, 0.0), Vec3::new(3000.0, 1.0, 3000.0));
        let nav = bake(&s, &NavSettings { cell: 0.4, ..Default::default() });
        assert!(nav.cell > 1.0 && nav.blocks_count() <= MOST, "{} {}", nav.cell, nav.blocks_count());
        assert!(nav.find_path(Vec3::new(-1400.0, 0.0, 0.0), Vec3::new(-1300.0, 0.0, 50.0)).is_some());
        // something far away does not count
        let mut s = Scene::empty();
        solid(&mut s, Vec3::new(0.0, -0.5, 0.0), Vec3::new(20.0, 1.0, 20.0));
        solid(&mut s, Vec3::new(90_000.0, -0.5, 0.0), Vec3::new(20.0, 1.0, 20.0));
        assert_eq!(bake(&s, &Default::default()).cell, 0.4);
    }

    /// Two rooms with a wall between them, that has a door, and one who wants to get to the other
    /// side.
    fn two_rooms(tag: &str, engine: PhysicsEngine, script: &str) -> (std::path::PathBuf, Scene, u64, u64) {
        let dir = std::env::temp_dir().join(format!("cryo_nav_{tag}_{engine:?}_{}", std::process::id()));
        std::fs::create_dir_all(dir.join("scripts")).unwrap();
        std::fs::write(dir.join("scripts/Door.cryo"), script).unwrap();
        let mut s = Scene::empty();
        s.physics_engine = engine;
        solid(&mut s, Vec3::new(0.0, -0.5, 0.0), Vec3::new(30.0, 1.0, 16.0));
        solid(&mut s, Vec3::new(0.0, 1.5, -4.75), Vec3::new(0.5, 3.0, 6.5));
        solid(&mut s, Vec3::new(0.0, 1.5, 4.75), Vec3::new(0.5, 3.0, 6.5));
        let door = solid(&mut s, Vec3::new(0.0, 1.5, 0.0), Vec3::new(0.4, 3.0, 3.0));
        s.get_mut(door).unwrap().script = Some(ScriptRef { path: "scripts/Door.cryo".into(), ..Default::default() });
        let guard = s.add_mesh(Shape::Cube);
        let e = s.get_mut(guard).unwrap();
        (e.name, e.position, e.scale) = ("Guard".into(), Vec3::new(-6.0, 0.95, 0.0), Vec3::new(0.6, 1.8, 0.6));
        let mut body = Physics::new(BodyKind::Dynamic, ColliderShape::Box);
        body.character = true;
        e.physics = Some(body);
        e.agent = Some(NavAgent { speed: 5.0, ..Default::default() });
        (dir, s, door, guard)
    }

    #[test]
    fn a_door_that_opens_in_the_game_is_a_way() {
        for engine in [PhysicsEngine::Classic, PhysicsEngine::Rapier] {
            let script = r#"script Door {
                var up = 0
                on open() { up = 4 }
                on close() { up = 0 self.position.y = 1.5 }
                on update(dt) { self.position.y = min(self.position.y + 4 * dt, 1.5 + up) }
            }"#;
            let (dir, mut s, door, guard) = two_rooms("door", engine, script);
            let mut logs = vec![];
            let mut rt = Runtime::start(&mut s, &dir, &mut logs);
            let mut run = |rt: &mut Runtime, s: &mut Scene, secs: f32| {
                for _ in 0..(secs / DT) as u32 {
                    rt.update(s, &InputState::default(), DT, &mut logs);
                    rt.settle_navigation();
                }
                assert!(logs.iter().all(|l| l.level != crate::runtime::LogLevel::Error), "{:?}", logs.iter().map(|l| &l.text).collect::<Vec<_>>());
            };
            let there = Vec3::new(6.0, 0.0, 0.0);
            s.get_mut(guard).unwrap().agent.as_mut().unwrap().state.goal = Some(there);
            run(&mut rt, &mut s, 1.0);
            let agent = |s: &Scene| s.get(guard).unwrap().agent.clone().unwrap().state;
            assert!(agent(&s).blocked && s.get(guard).unwrap().position.x < -5.5, "the door is closed");
            rt.send_for_test(door, "open", vec![]);
            run(&mut rt, &mut s, 5.0);
            assert!((s.get(guard).unwrap().position - there).with_y(0.0).length() < 0.5, "{engine:?}: {} {:?}", s.get(guard).unwrap().position, agent(&s));
            // and closed behind it, it is a wall again
            rt.send_for_test(door, "close", vec![]);
            run(&mut rt, &mut s, 0.5);
            s.get_mut(guard).unwrap().agent.as_mut().unwrap().state.goal = Some(-there);
            run(&mut rt, &mut s, 1.0);
            assert!(agent(&s).blocked && s.get(guard).unwrap().position.x > 5.0);
            std::fs::remove_dir_all(dir).ok();
        }
    }

    /// Two platforms with a gap between them, over a floor that is far below.
    fn platforms(gap: f32) -> Scene {
        let mut s = Scene::empty();
        solid(&mut s, Vec3::new(0.0, -0.5, 0.0), Vec3::new(40.0, 1.0, 20.0));
        for side in [-1.0, 1.0] {
            solid(&mut s, Vec3::new(side * (5.0 + gap * 0.5), 1.5, 0.0), Vec3::new(10.0, 3.0, 10.0));
        }
        s
    }

    #[test]
    fn leaps_go_over_gaps_and_down_from_edges_and_nowhere_else() {
        let s = platforms(2.0);
        let (from, to, below) = (Vec3::new(-6.0, 3.0, 0.0), Vec3::new(6.0, 3.0, 1.0), Vec3::new(0.0, 0.0, 8.0));
        let with = |s: &Scene, jump: f32, drop: f32| bake(s, &NavSettings { jump, drop, ..Default::default() });
        let nav = with(&s, 0.0, 0.0);
        assert!(nav.find_path(from, to).is_none() && nav.find_path(from, below).is_none());
        // too wide, wide enough
        assert!(with(&s, 1.2, 0.0).find_path(from, to).is_none());
        let nav = with(&s, 2.2, 0.0);
        let way = nav.find_way(from, to).unwrap();
        assert_eq!(way.leaps.len(), 1, "{way:?}");
        let (a, b) = (way.points[way.leaps[0]], way.points[way.leaps[0] + 1]);
        assert!(a.x < -1.0 && b.x > 1.0 && b.x - a.x < 4.0 && (a.z - b.z).abs() < 0.01, "{way:?}");
        assert!(nav.find_path(from, below).is_none(), "it jumps, but does not let itself fall");
        // down, and not up again
        let nav = with(&s, 0.0, 3.5);
        assert!(nav.find_way(from, below).is_some_and(|w| w.leaps.len() == 1) && nav.find_path(below, from).is_none());
        assert!(with(&s, 0.0, 2.5).find_path(from, below).is_none(), "too high");

        // a wall in the middle of the gap, and one that is low enough
        let mut walled = platforms(2.0);
        let wall = solid(&mut walled, Vec3::new(0.0, 3.0, 0.0), Vec3::new(0.2, 6.0, 10.0));
        assert!(with(&walled, 2.2, 0.0).find_path(from, to).is_none());
        walled.get_mut(wall).unwrap().scale.y = 0.4;
        assert!(with(&walled, 2.2, 0.0).find_path(from, to).is_some());

        // a gap in a wall that is too narrow for them is no gap to jump over
        let mut s = Scene::empty();
        solid(&mut s, Vec3::new(0.0, -0.5, 0.0), Vec3::new(20.0, 1.0, 20.0));
        for side in [-1.0, 1.0] {
            solid(&mut s, Vec3::new(side * 5.2, 1.5, 0.0), Vec3::new(10.0, 3.0, 0.4));
        }
        let nav = with(&s, 3.0, 3.0);
        assert_eq!((nav.leaps(Vec3::ZERO, 100.0).count(), nav.find_path(Vec3::Z * 5.0, Vec3::Z * -5.0)), (0, None));
    }

    #[test]
    fn agents_jump_and_drop_where_their_way_does() {
        for (engine, body) in [(PhysicsEngine::Classic, true), (PhysicsEngine::Rapier, true), (PhysicsEngine::Rapier, false)] {
            let mut s = platforms(2.0);
            s.physics_engine = engine;
            s.gravity = -20.0;
            let id = s.add_mesh(Shape::Cube);
            let e = s.get_mut(id).unwrap();
            let up = if body { 0.92 } else { 0.0 };
            (e.position, e.scale) = (Vec3::new(-6.0, 3.0 + up, 0.0), Vec3::new(0.6, 1.8, 0.6));
            let mut agent = NavAgent { speed: 4.0, ..Default::default() };
            agent.state.goal = Some(Vec3::new(6.0, 3.0, 0.0));
            e.agent = Some(agent);
            if body {
                e.physics = Some(Physics { character: true, ..Physics::new(BodyKind::Dynamic, ColliderShape::Box) });
            }
            let nav = bake(&s, &NavSettings { jump: 2.2, drop: 4.0, ..Default::default() });
            let mut world = crate::physics_rapier::RapierWorld::default();
            let (mut lowest, mut highest) = (f32::INFINITY, f32::NEG_INFINITY);
            let mut happened = vec![];
            let mut go = |s: &mut Scene, secs: f32, happened: &mut Vec<Happened>| {
                for _ in 0..(secs / DT) as u32 {
                    happened.extend(step_agents(s, &nav, DT).into_iter().map(|(_, what)| what));
                    match engine {
                        PhysicsEngine::Rapier => std::mem::drop(world.step(s, DT)),
                        PhysicsEngine::Classic => std::mem::drop(crate::physics::step(s, DT)),
                    }
                    let y = s.get(id).unwrap().position.y - up;
                    (lowest, highest) = (lowest.min(y), highest.max(y));
                }
            };
            go(&mut s, 6.0, &mut happened);
            let p = s.get(id).unwrap().position;
            let what = format!("{engine:?} {body}: {p}, {happened:?}");
            assert!(matches!(happened[..], [Happened::Leapt(..), Happened::Arrived]), "{what}");
            assert!(p.distance(Vec3::new(6.0, 3.0 + up, 0.0)) < 0.5, "{what}");
            // down to the floor
            s.get_mut(id).unwrap().agent.as_mut().unwrap().state.goal = Some(Vec3::new(0.0, 0.0, 8.0));
            happened.clear();
            go(&mut s, 8.0, &mut happened);
            let p = s.get(id).unwrap().position;
            assert!(matches!(happened[..], [Happened::Leapt(..), Happened::Arrived]) && p.distance(Vec3::new(0.0, up, 8.0)) < 0.5, "{engine:?} {body}: {p}, {happened:?}");
            assert!(highest < 4.0 && lowest > -0.2, "{highest} {lowest}");
        }
    }

    #[test]
    fn links_made_by_hand_join_two_places() {
        let mut s = platforms(8.0);
        let (a, b) = (s.add_empty("Ladder"), s.add_empty("Top"));
        s.get_mut(a).unwrap().position = Vec3::new(3.0, 0.0, 0.0);
        s.get_mut(b).unwrap().position = Vec3::new(5.0, 3.0, 0.0);
        s.get_mut(a).unwrap().nav_link = Some(NavLink { to: b, both_ways: false });
        let (floor, top) = (Vec3::new(0.0, 0.0, 6.0), Vec3::new(9.0, 3.0, 3.0));
        let mut k = Keeper::new(&s);
        let way = k.mesh().find_way(floor, top).unwrap();
        assert_eq!(way.leaps.len(), 1);
        assert!(way.points[way.leaps[0]].distance(Vec3::new(3.0, 0.0, 0.0)) < 0.7, "{way:?}");
        assert!(k.mesh().find_path(top, floor).is_none());
        s.get_mut(a).unwrap().nav_link.as_mut().unwrap().both_ways = true;
        catch_up(&mut k, &s);
        assert!(k.mesh().find_path(top, floor).is_some() && k.mesh().find_path(floor, top).is_some());
        // without its end, or hidden, it joins nothing
        s.get_mut(a).unwrap().visible = false;
        catch_up(&mut k, &s);
        assert!(k.mesh().find_path(floor, top).is_none());
        s.get_mut(a).unwrap().visible = true;
        s.remove(b);
        catch_up(&mut k, &s);
        assert!(k.mesh().find_path(floor, top).is_none());
        // a copy of both joins the copies
        let c = s.add_empty("End");
        s.get_mut(c).unwrap().parent = Some(a);
        s.get_mut(a).unwrap().nav_link.as_mut().unwrap().to = c;
        let copy = s.duplicate(a).unwrap();
        let end = s.get(copy).unwrap().nav_link.as_ref().unwrap().to;
        assert!(end != c && s.get(end).unwrap().parent == Some(copy));
    }
}
