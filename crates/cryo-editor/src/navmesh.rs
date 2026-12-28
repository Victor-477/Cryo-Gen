//! Navigation: where characters can walk (worked out by `navbake.rs`), the way from one place to
//! another, and agents that follow it while keeping apart from each other.
//!
//! The walkable area is stored as columns of a grid seen from above, in square blocks. Each column
//! keeps the heights where a character of the agent's size can stand (several per column for
//! bridges and floors above floors), so it follows slopes, steps, terrains and mesh colliders.
//! Leaps go through the air from one of those spots to another. Paths are found with A* over the
//! spots and then straightened.

use crate::scene::Scene;
use glam::{Vec2, Vec3};
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap, HashSet};
use std::sync::atomic::AtomicU64;
use std::sync::Arc;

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
    /// Agents let themselves fall from edges up to this high; 0: they do not.
    #[serde(default)]
    pub drop: f32,
    /// Agents jump over gaps up to this wide; 0: they do not.
    #[serde(default)]
    pub jump: f32,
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
        NavSettings { cell: d_cell(), agent_radius: d_radius(), agent_height: d_height(), max_slope: d_slope(), step: d_step(), drop: 0.0, jump: 0.0 }
    }
}

/// Columns along one side of a block.
pub const SIDE: i32 = 32;
/// Which block it is: (x, z), from the middle of the world.
pub type Key = (i32, i32);
/// A place to stand: the block (its number in the `NavMesh`) and which spot of it.
pub type Spot = (u32, u16);

const NONE: u32 = u32::MAX;

/// A way through the air, from a spot of a block to one of some block.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Leap {
    pub from: u16,
    pub to: (Key, u16),
    pub cost: f32,
}

/// A square of the walkable area. A spot is a height of one of its columns.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Block {
    /// The first spot of each column, and one more at the end.
    first: Vec<u16>,
    /// The heights of the spots, the highest first in each column.
    heights: Vec<f32>,
    /// The column of each spot.
    columns: Vec<u16>,
    /// The part of the block that each spot is in: one can walk inside of the block from any spot of
    /// a part to the others.
    part: Vec<u16>,
    parts: u16,
    /// From which part one gets to which part of another block (or of this one, with a leap).
    ways: Vec<(u16, Key, u16)>,
    /// In the order of the spots that they are from.
    leaps: Vec<Leap>,
}

impl Block {
    pub fn new<'a>(columns: impl Iterator<Item = &'a [f32]>) -> Block {
        let mut b = Block { first: Vec::with_capacity((SIDE * SIDE) as usize + 1), ..Default::default() };
        b.first.push(0);
        for (i, column) in columns.enumerate() {
            b.heights.extend(column);
            b.columns.extend(column.iter().map(|_| i as u16));
            b.first.push(b.heights.len() as u16);
        }
        b
    }

    pub fn is_empty(&self) -> bool {
        self.heights.is_empty()
    }

    fn spots(&self, column: usize) -> std::ops::Range<usize> {
        self.first[column] as usize..self.first[column + 1] as usize
    }

    fn leaps_from(&self, spot: u16) -> &[Leap] {
        let a = self.leaps.partition_point(|l| l.from < spot);
        let n = self.leaps[a..].iter().take_while(|l| l.from == spot).count();
        &self.leaps[a..a + n]
    }
}

/// A way that somebody made, between two places of the world: a jump, a ladder, a hole in a wall.
#[derive(Clone, Debug, PartialEq)]
pub struct Link {
    pub from: Vec3,
    pub to: Vec3,
    pub both_ways: bool,
}

impl Link {
    /// The ones of a scene.
    pub fn all(scene: &Scene) -> Vec<Link> {
        let place = |id: u64| scene.world_matrix(id).w_axis.truncate();
        let one = |e: &crate::scene::Entity| {
            let l = e.nav_link.as_ref()?;
            let to = scene.get(l.to).filter(|_| scene.is_visible(e.id))?.id;
            Some(Link { from: place(e.id), to: place(to), both_ways: l.both_ways })
        };
        scene.entities.iter().filter_map(one).collect()
    }
}

/// A jump from where the object is to another object (Inspector > Jump link).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NavLink {
    /// The object where it ends; 0: none yet.
    #[serde(default)]
    pub to: u64,
    #[serde(default = "yes")]
    pub both_ways: bool,
}

impl Default for NavLink {
    fn default() -> Self {
        NavLink { to: 0, both_ways: true }
    }
}

/// How far from the walkable area the ends of a link may be.
const LINK_REACH: f32 = 1.5;

/// The walkable area.
#[derive(Clone, Debug, Default)]
pub struct NavMesh {
    pub cell: f32,
    step: f32,
    /// Another one for each that takes the place of another.
    pub version: u64,
    keys: Vec<Key>,
    blocks: Vec<Arc<Block>>,
    slots: HashMap<Key, u32>,
    /// The blocks around each one, itself in the middle.
    around: Vec<[u32; 9]>,
    /// The numbers of the first spot and of the first part of each block, and one more at the end.
    spots: Vec<u32>,
    parts: Vec<u32>,
    links: HashMap<Spot, Vec<(Spot, f32)>>,
    /// The same, from part to part.
    link_ways: HashMap<u32, Vec<u32>>,
}

/// A way over the walkable area.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Way {
    /// Corner points; the first is the start and the last the goal, moved onto the walkable area.
    pub points: Vec<Vec3>,
    /// Which points begin a leap to the next one.
    pub leaps: Vec<usize>,
}

fn block_of(c: Key) -> (Key, usize) {
    ((c.0.div_euclid(SIDE), c.1.div_euclid(SIDE)), (c.1.rem_euclid(SIDE) * SIDE + c.0.rem_euclid(SIDE)) as usize)
}

impl NavMesh {
    /// Bakes the walkable area of the scene's static colliders.
    #[cfg(test)]
    pub fn bake(scene: &Scene, s: &NavSettings) -> NavMesh {
        crate::navbake::bake(scene, s)
    }

    pub fn of(blocks: &HashMap<Key, Arc<Block>>, cell: f32, step: f32) -> NavMesh {
        static VERSION: AtomicU64 = AtomicU64::new(1);
        let mut keys: Vec<Key> = blocks.keys().copied().collect();
        keys.sort_unstable();
        let slots: HashMap<Key, u32> = keys.iter().copied().zip(0..).collect();
        let around = |k: &Key| std::array::from_fn(|i| slots.get(&(k.0 + i as i32 % 3 - 1, k.1 + i as i32 / 3 - 1)).copied().unwrap_or(NONE));
        let blocks: Vec<Arc<Block>> = keys.iter().map(|k| blocks[k].clone()).collect();
        let sums = |n: fn(&Block) -> u32| {
            let mut sum = 0;
            std::iter::once(0).chain(blocks.iter().map(|b| (sum += n(b), sum).1)).collect::<Vec<u32>>()
        };
        NavMesh {
            cell,
            step,
            version: VERSION.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            around: keys.iter().map(around).collect(),
            spots: sums(|b| b.heights.len() as u32),
            parts: sums(|b| b.parts as u32),
            keys,
            blocks,
            slots,
            links: HashMap::new(),
            link_ways: HashMap::new(),
        }
    }

    /// Adds the ways that somebody made. (Ends that are not near the walkable area join nothing.)
    pub fn join(&mut self, links: &[Link]) {
        for l in links {
            let (Some((a, p)), Some((b, q))) = (self.nearest(l.from, LINK_REACH), self.nearest(l.to, LINK_REACH)) else { continue };
            let cost = p.distance(q) / self.cell * 1.5 + 2.0;
            for (a, b) in [(a, b), (b, a)].into_iter().take(1 + l.both_ways as usize).filter(|(a, b)| a != b) {
                self.links.entry(a).or_default().push((b, cost));
                let (a, b) = (self.part_of(a), self.part_of(b));
                self.link_ways.entry(a).or_default().push(b);
            }
        }
    }

    /// A block without the groups of connected spots smaller than `least`, and with its parts.
    pub fn without_specks(&self, key: Key, least: usize) -> Block {
        let Some(slot) = self.slot(key) else { return Block::default() };
        let old = &self.blocks[slot as usize];
        // the parts: every spot points at another one of its part, up to the first of them
        let mut up: Vec<u16> = (0..old.heights.len() as u16).collect();
        fn top(up: &mut [u16], mut i: u16) -> u16 {
            while up[i as usize] != i {
                up[i as usize] = up[up[i as usize] as usize];
                i = up[i as usize];
            }
            i
        }
        let mut near = vec![];
        for n in self.spots_of(slot) {
            self.neighbours(n, &mut near);
            for (m, _) in near.iter().filter(|(m, _)| m.0 == slot) {
                let (a, b) = (top(&mut up, n.1), top(&mut up, m.1));
                up[a.max(b) as usize] = a.min(b);
            }
        }
        let tops: Vec<u16> = (0..up.len() as u16).map(|i| top(&mut up, i)).collect();
        let mut sizes = vec![0; up.len()];
        tops.iter().for_each(|t| sizes[*t as usize] += 1);
        // the small ones may go on in the next blocks
        let mut number: Vec<Option<u16>> = vec![None; up.len()];
        let mut b = Block::default();
        for (i, t) in tops.iter().enumerate().filter(|(i, t)| *i == **t as usize) {
            if sizes[i] >= least || self.at_least((slot, *t), least) {
                number[i] = Some(b.parts);
                b.parts += 1;
            }
        }
        b.first.push(0);
        for c in 0..(SIDE * SIDE) as usize {
            for i in old.spots(c) {
                if let Some(part) = number[tops[i] as usize] {
                    b.heights.push(old.heights[i]);
                    b.columns.push(c as u16);
                    b.part.push(part);
                }
            }
            b.first.push(b.heights.len() as u16);
        }
        b
    }

    /// Whether one can walk from a spot to so many others.
    fn at_least(&self, from: Spot, least: usize) -> bool {
        let (mut group, mut near) = (vec![from], vec![]);
        let mut k = 0;
        while k < group.len() && group.len() < least {
            self.neighbours(group[k], &mut near);
            for (m, _) in &near {
                if !group.contains(m) {
                    group.push(*m);
                }
            }
            k += 1;
        }
        group.len() >= least
    }

    /// A block with the ways from it to others.
    pub fn with_ways(&self, key: Key, leaps: Vec<Leap>) -> Block {
        let Some(slot) = self.slot(key) else { return Block::default() };
        let mut b = Block::clone(&self.blocks[slot as usize]);
        let mut near = vec![];
        for n in self.spots_of(slot) {
            let c = b.columns[n.1 as usize] as i32;
            let inside = |v: i32| v > 0 && v < SIDE - 1;
            if inside(c % SIDE) && inside(c / SIDE) {
                continue;
            }
            self.neighbours(n, &mut near);
            for (m, _) in near.iter().filter(|(m, _)| m.0 != slot) {
                b.ways.push((b.part[n.1 as usize], self.key(m.0), self.blocks[m.0 as usize].part[m.1 as usize]));
            }
        }
        for l in &leaps {
            let Some(to) = self.slot(l.to.0) else { continue };
            b.ways.push((b.part[l.from as usize], l.to.0, self.blocks[to as usize].part[l.to.1 as usize]));
        }
        b.ways.sort_unstable();
        b.ways.dedup();
        b.leaps = leaps;
        b
    }

    pub fn slot(&self, key: Key) -> Option<u32> {
        self.slots.get(&key).copied()
    }

    pub fn key(&self, slot: u32) -> Key {
        self.keys[slot as usize]
    }

    pub fn spots_of(&self, slot: u32) -> impl Iterator<Item = Spot> {
        (0..self.blocks[slot as usize].heights.len() as u16).map(move |i| (slot, i))
    }

    fn number(&self, n: Spot) -> usize {
        self.spots[n.0 as usize] as usize + n.1 as usize
    }

    fn part_of(&self, n: Spot) -> u32 {
        self.parts[n.0 as usize] + self.blocks[n.0 as usize].part[n.1 as usize] as u32
    }

    /// The column and the height of a spot.
    pub fn place(&self, n: Spot) -> (Key, f32) {
        let (b, k) = (&self.blocks[n.0 as usize], self.keys[n.0 as usize]);
        let c = b.columns[n.1 as usize] as i32;
        ((k.0 * SIDE + c % SIDE, k.1 * SIDE + c / SIDE), b.heights[n.1 as usize])
    }

    fn point(&self, n: Spot) -> Vec3 {
        let (c, y) = self.place(n);
        Vec3::new((c.0 as f32 + 0.5) * self.cell, y, (c.1 as f32 + 0.5) * self.cell)
    }

    fn column_of(&self, p: Vec3) -> Key {
        ((p.x / self.cell).floor() as i32, (p.z / self.cell).floor() as i32)
    }

    /// The spots of a column, with their heights.
    pub fn floors_at(&self, c: Key) -> impl Iterator<Item = (Spot, f32)> + '_ {
        let (key, column) = block_of(c);
        self.slot(key).into_iter().flat_map(move |s| {
            let b = &self.blocks[s as usize];
            b.spots(column).map(move |i| ((s, i as u16), b.heights[i]))
        })
    }

    /// The floor of column `c` reachable from height `y` by one step.
    pub fn spot_near(&self, c: Key, y: f32) -> Option<(Spot, f32)> {
        self.floors_at(c).find(|(_, h)| (h - y).abs() <= self.step)
    }

    /// The same, for a column of a block or right beside it.
    fn beside(&self, slot: u32, x: i32, z: i32, y: f32) -> Option<Spot> {
        let (i, x, z) = ((x >= 0) as usize + (x >= SIDE) as usize + 3 * ((z >= 0) as usize + (z >= SIDE) as usize), x & (SIDE - 1), z & (SIDE - 1));
        let slot = if i == 4 { slot } else { self.around[slot as usize][i] };
        let b = self.blocks.get(slot as usize)?;
        b.spots((z * SIDE + x) as usize).find(|i| (b.heights[*i] - y).abs() <= self.step).map(|i| (slot, i as u16))
    }

    #[cfg(test)]
    pub fn blocks_count(&self) -> usize {
        self.blocks.len()
    }

    #[cfg(test)]
    pub fn same(&self, o: &NavMesh) -> bool {
        (self.cell, &self.keys, &self.blocks) == (o.cell, &o.keys, &o.blocks)
    }

    /// How many blocks are the very same in another one.
    #[cfg(test)]
    pub fn shared_with(&self, o: &NavMesh) -> usize {
        self.keys.iter().zip(&self.blocks).filter(|(k, b)| o.slot(**k).is_some_and(|s| Arc::ptr_eq(b, &o.blocks[s as usize]))).count()
    }

    /// Number of walkable spots.
    pub fn count(&self) -> usize {
        self.spots.last().map_or(0, |n| *n as usize)
    }

    /// Every walkable spot of the blocks near a place (for drawing).
    pub fn points(&self, eye: Vec3, far: f32) -> impl Iterator<Item = Vec3> + '_ {
        self.near_blocks(eye, far).flat_map(|s| self.spots_of(s).map(|n| self.point(n)))
    }

    /// The leaps that begin in the blocks near a place (for drawing).
    pub fn leaps(&self, eye: Vec3, far: f32) -> impl Iterator<Item = (Vec3, Vec3)> + '_ {
        self.near_blocks(eye, far).flat_map(move |s| {
            self.blocks[s as usize].leaps.iter().filter_map(move |l| Some((self.point((s, l.from)), self.point((self.slot(l.to.0)?, l.to.1)))))
        })
    }

    fn near_blocks(&self, eye: Vec3, far: f32) -> impl Iterator<Item = u32> + '_ {
        let size = self.cell * SIDE as f32;
        let eye = Vec2::new(eye.x, eye.z);
        let near = move |k: &Key| {
            let lo = Vec2::new(k.0 as f32, k.1 as f32) * size;
            eye.clamp(lo, lo + size).distance(eye) <= far
        };
        self.keys.iter().zip(0..).filter(move |(k, _)| near(k)).map(|(_, s)| s)
    }

    /// The walkable spot nearest to `p` (searching up to `reach` metres around it), and the place
    /// of it to go to: `p` itself where that is walkable.
    pub fn nearest(&self, p: Vec3, reach: f32) -> Option<(Spot, Vec3)> {
        let c = self.column_of(p);
        let r = (reach / self.cell).ceil() as i32;
        let mut best: Option<(f32, Spot)> = None;
        for dz in -r..=r {
            for dx in -r..=r {
                for (n, y) in self.floors_at((c.0 + dx, c.1 + dz)) {
                    let q = if (dx, dz) == (0, 0) { p } else { self.point(n) };
                    // prefer the floor at the point's own height
                    let d = Vec2::new(q.x - p.x, q.z - p.z).length() + (y - p.y).abs() * 2.0;
                    if (y - p.y).abs() < 3.0 && best.map(|b| d < b.0).unwrap_or(true) {
                        best = Some((d, n));
                    }
                }
            }
            if best.is_some() && dz > 0 && best.unwrap().0 < (dz as f32 - 0.5).max(0.0) * self.cell {
                break;
            }
        }
        let (_, n) = best?;
        let (at, y) = self.place(n);
        Some((n, if at == c { Vec3::new(p.x, y, p.z) } else { self.point(n) }))
    }

    /// Height of the walkable floor under `p` (the one closest to its height).
    pub fn height_at(&self, p: Vec3) -> Option<f32> {
        self.floors_at(self.column_of(p)).map(|(_, y)| y).min_by(|a, b| (a - p.y).abs().total_cmp(&(b - p.y).abs())).filter(|y| (y - p.y).abs() < 2.0)
    }

    /// Where one can step to from a spot.
    fn neighbours(&self, n: Spot, out: &mut Vec<(Spot, f32)>) {
        out.clear();
        let b = &self.blocks[n.0 as usize];
        let c = b.columns[n.1 as usize] as i32;
        let (x, z, y) = (c % SIDE, c / SIDE, b.heights[n.1 as usize]);
        let at = |dx: i32, dz: i32| self.beside(n.0, x + dx, z + dz, y);
        let sides = [(-1, 0), (1, 0), (0, -1), (0, 1)].map(|(dx, dz)| at(dx, dz));
        out.extend(sides.iter().flatten().map(|m| (*m, 1.0)));
        for (dx, dz) in [(-1, -1), (1, -1), (-1, 1), (1, 1)] {
            // no cutting corners past a wall
            if sides[(dx > 0) as usize].is_some() && sides[2 + (dz > 0) as usize].is_some() {
                out.extend(at(dx, dz).map(|m| (m, std::f32::consts::SQRT_2)));
            }
        }
    }

    /// Where one can jump to from a spot.
    fn leaps_from(&self, n: Spot, out: &mut Vec<(Spot, f32)>) {
        let leaps = self.blocks[n.0 as usize].leaps_from(n.1);
        out.extend(leaps.iter().filter_map(|l| Some(((self.slot(l.to.0)?, l.to.1), l.cost))));
        out.extend(self.links.get(&n).into_iter().flatten());
    }

    /// Whether there may be a way, without looking for it: from part to part of the blocks.
    fn may_reach(&self, from: Spot, to: Spot) -> bool {
        let goal = self.part_of(to);
        let mut seen = HashSet::from([self.part_of(from)]);
        let mut next = vec![(from.0, self.blocks[from.0 as usize].part[from.1 as usize])];
        while let Some((slot, part)) = next.pop() {
            let number = self.parts[slot as usize] + part as u32;
            if number == goal {
                return true;
            }
            let b = &self.blocks[slot as usize];
            let first = b.ways.partition_point(|w| w.0 < part);
            let ways = b.ways[first..].iter().take_while(|w| w.0 == part).filter_map(|w| Some((self.slot(w.1)?, w.2)));
            let links = self.link_ways.get(&number).into_iter().flatten().map(|p| {
                let slot = self.parts.partition_point(|first| first <= p) - 1;
                (slot as u32, (p - self.parts[slot]) as u16)
            });
            next.extend(ways.chain(links).filter(|(s, p)| seen.insert(self.parts[*s as usize] + *p as u32)));
        }
        false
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
                Some((_, h)) => y = h,
                None => return false,
            }
            col = c;
        }
        (y - b.y).abs() < 0.05
    }

    /// The corner points of a path over the walkable area from `from` to `to`. `None` when
    /// unreachable.
    pub fn find_path(&self, from: Vec3, to: Vec3) -> Option<Vec<Vec3>> {
        self.find_way(from, to).map(|w| w.points)
    }

    /// The same, and where it goes through the air.
    pub fn find_way(&self, from: Vec3, to: Vec3) -> Option<Way> {
        let (start, sp) = self.nearest(from, 3.0)?;
        let (goal, gp) = self.nearest(to, 3.0)?;
        if start == goal {
            return Some(Way { points: vec![sp, gp], leaps: vec![] });
        }
        if !self.may_reach(start, goal) {
            return None;
        }
        #[derive(PartialEq)]
        struct Open(f32, f32, Spot);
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
            came: Vec<Spot>,
            gen: u32,
        }
        thread_local! {
            static SCRATCH: std::cell::RefCell<Scratch> = const {
                std::cell::RefCell::new(Scratch { stamp: Vec::new(), cost: Vec::new(), came: Vec::new(), gen: 0 })
            };
        }
        const NOWHERE: Spot = (NONE, 0);
        let size = self.count();
        let target = self.point(goal);
        let guess = |n: Spot| {
            let p = self.point(n);
            let (dx, dz) = ((p.x - target.x).abs() / self.cell, (p.z - target.z).abs() / self.cell);
            dx.max(dz) + (std::f32::consts::SQRT_2 - 1.0) * dx.min(dz)
        };
        let spots = SCRATCH.with(|cell| {
            let mut sc = cell.borrow_mut();
            if sc.stamp.len() < size {
                sc.stamp.resize(size, 0);
                sc.cost.resize(size, f32::INFINITY);
                sc.came.resize(size, NOWHERE);
            }
            sc.gen = sc.gen.wrapping_add(1);
            if sc.gen == 0 {
                sc.stamp.fill(0);
                sc.gen = 1;
            }
            let gen = sc.gen;
            let mut open = BinaryHeap::new();
            let first = self.number(start);
            (sc.stamp[first], sc.cost[first], sc.came[first]) = (gen, 0.0, NOWHERE);
            open.push(Open(guess(start), 0.0, start));
            let mut near = vec![];
            let mut found = false;
            let mut budget = 400_000;
            while let Some(Open(_, g, n)) = open.pop() {
                let k = self.number(n);
                if sc.stamp[k] == gen && g > sc.cost[k] + 1e-5 {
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
                self.leaps_from(n, &mut near);
                for &(m, step) in &near {
                    let mk = self.number(m);
                    let c = g + step;
                    let cur = if sc.stamp[mk] == gen { sc.cost[mk] } else { f32::INFINITY };
                    if c < cur {
                        (sc.stamp[mk], sc.cost[mk], sc.came[mk]) = (gen, c, n);
                        open.push(Open(c + guess(m), c, m));
                    }
                }
            }
            if !found {
                return None;
            }
            let mut spots = vec![goal];
            let mut n = sc.came[self.number(goal)];
            while n != NOWHERE {
                spots.push(n);
                n = sc.came[self.number(n)];
            }
            spots.reverse();
            Some(spots)
        })?;
        let raw: Vec<Vec3> = spots.iter().map(|n| self.point(*n)).collect();
        let mut near = vec![];
        let mut leaps = vec![];
        for (i, w) in spots.windows(2).enumerate() {
            self.neighbours(w[0], &mut near);
            if near.iter().all(|(m, _)| *m != w[1]) {
                leaps.push(i);
            }
        }
        // straighten: from each corner, go to the farthest point still in plain sight, and no
        // farther than the next leap
        let mut way = Way { points: vec![sp], leaps: vec![] };
        let mut i = 0;
        while i < raw.len() - 1 {
            let leap = leaps.iter().copied().find(|l| *l >= i);
            let mut j = leap.unwrap_or(raw.len() - 1);
            if leap == Some(i) {
                way.leaps.push(way.points.len() - 1);
                j = i + 1;
            }
            while j > i + 1 && !self.clear(raw[i], raw[j]) {
                j -= 1;
            }
            way.points.push(raw[j]);
            i = j;
        }
        *way.points.last_mut().unwrap() = gp;
        Some(way)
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
    /// Which corners of the path begin a leap to the next one.
    pub leaps: Vec<usize>,
    pub next: usize,
    pub repath: f32,
    /// The walkable area that the path was found in.
    pub version: u64,
    /// The goal could not be reached.
    pub blocked: bool,
    pub velocity: Vec3,
    pub flight: Option<Flight>,
}

/// On the way through the air.
#[derive(Clone, Debug, PartialEq)]
pub struct Flight {
    from: Vec3,
    to: Vec3,
    /// How long it lasted already, and how long it lasts in all.
    time: f32,
    total: f32,
    /// The speed upwards at the start, and how much of it is lost each second.
    up: f32,
    pull: f32,
}

impl Flight {
    fn new(from: Vec3, to: Vec3, gravity: f32) -> Flight {
        let pull = if gravity < -0.5 { -gravity } else { 9.81 };
        let rise = to.y - from.y;
        // a low hop to come down, a higher one to go far or up
        let top = rise.max(0.0) + 0.2 + if rise > -0.5 { 0.1 + 0.08 * Vec2::new(to.x - from.x, to.z - from.z).length() } else { 0.0 };
        let up = (2.0 * pull * top).sqrt();
        Flight { from, to, time: 0.0, total: up / pull + (2.0 * (top - rise) / pull).sqrt(), up, pull }
    }

    /// Where who has no body is.
    fn place(&self) -> Vec3 {
        let mut p = self.from.lerp(self.to, (self.time / self.total).min(1.0));
        p.y = if self.time < self.total { self.from.y + self.up * self.time - self.pull * self.time * self.time * 0.5 } else { self.to.y };
        p
    }
}

/// What happened to an agent.
#[derive(Clone, Debug, PartialEq)]
pub enum Happened {
    Arrived,
    /// It jumps to a place, and will be in the air for some seconds.
    Leapt(Vec3, f32),
}

/// Paths looked for in one frame, at most.
const PLANS: usize = 8;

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

/// Turns to face a direction (forward is -Z), smoothly.
fn face(e: &mut crate::scene::Entity, way: Vec3, dt: f32) {
    if way.x * way.x + way.z * way.z > 1e-4 {
        let want = (-way.x).atan2(-way.z).to_degrees();
        let diff = (want - e.rotation.y + 540.0).rem_euclid(360.0) - 180.0;
        e.rotation.y += diff * (dt * 10.0).min(1.0);
    }
}

/// Moves every agent with a goal one step: plans a path when needed, walks to the next corner,
/// jumps where the path does, keeps apart from other agents, turns to face its way.
pub fn step_agents(scene: &mut Scene, nav: &NavMesh, dt: f32) -> Vec<(u64, Happened)> {
    let mut happened = vec![];
    let mut plans = PLANS;
    let gravity = scene.gravity;
    let flat = |v: Vec3| Vec3::new(v.x, 0.0, v.z);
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
        // in the air there is nothing to decide
        if let Some(f) = &mut a.state.flight {
            f.time += dt;
            let left = f.total - f.time;
            let landed;
            if let Some(p) = e.physics.as_mut().filter(|_| dynamic) {
                let v = flat(f.to - pos) / left.max(dt * 4.0).max(0.05);
                (p.velocity.x, p.velocity.z) = (v.x, v.z);
                if !p.use_gravity {
                    p.velocity.y = f.up - f.pull * f.time;
                }
                landed = (f.time > f.total * 0.5 && p.grounded) || f.time > f.total + 1.0;
            } else {
                landed = left <= 0.0;
                if let Some(inv) = crate::scene::inverse_of(parent) {
                    e.position = inv.transform_point3(f.place());
                }
            }
            let (from, to) = (f.from, f.to);
            a.state.velocity = flat(to - from) / f.total;
            if landed {
                a.state.flight = None;
                if flat(to - pos).length() > 1.0 {
                    // it fell somewhere else
                    a.state.path.clear();
                }
            }
            if a.turn {
                face(e, to - from, dt);
            }
            continue;
        }
        a.state.repath -= dt;
        let goal_moved = a.state.path.last().map(|l| Vec2::new(l.x - goal.x, l.z - goal.z).length() > 0.75 || (l.y - goal.y).abs() > 2.0).unwrap_or(true);
        // (the way to where nobody gets is looked for again now and then, not in every frame)
        let new = a.state.path.is_empty() && !a.state.blocked;
        if plans > 0 && (new || ((goal_moved || a.state.version != nav.version) && a.state.repath <= 0.0)) {
            plans -= 1;
            a.state.repath = 0.4;
            a.state.version = nav.version;
            match nav.find_way(pos, goal) {
                Some(way) => {
                    a.state.path = way.points;
                    // (one that begins with a leap begins where the leap does)
                    a.state.next = 1 - way.leaps.contains(&0) as usize;
                    a.state.leaps = way.leaps;
                    a.state.blocked = false;
                }
                None => {
                    a.state.blocked = true;
                    a.state.path.clear();
                }
            }
        }
        let Some(&end) = a.state.path.last() else {
            a.state.velocity = Vec3::ZERO;
            if let Some(p) = e.physics.as_mut().filter(|_| dynamic) {
                p.velocity.x = 0.0;
                p.velocity.z = 0.0;
            }
            continue;
        };
        // (right under or over the goal, on another floor, the way is not done yet)
        let same_floor = (end.y - pos.y).abs() < 2.0 || a.state.next + 1 >= a.state.path.len();
        if same_floor && flat(end - pos).length() <= a.stop_distance.max(0.05) {
            if a.state.chase.is_none() {
                a.state.goal = None;
                a.state.path.clear();
                happened.push((id, Happened::Arrived));
            }
            a.state.velocity = Vec3::ZERO;
            if let Some(p) = e.physics.as_mut().filter(|_| dynamic) {
                p.velocity.x = 0.0;
                p.velocity.z = 0.0;
            }
            continue;
        }
        // next corner: skip the ones already reached
        let mut leaps = false;
        while !leaps && a.state.next < a.state.path.len() - 1 {
            let edge = a.state.leaps.contains(&a.state.next);
            let near = if edge { (a.speed * dt * 1.5).max(0.25) } else { a.radius.max(0.2) };
            if flat(a.state.path[a.state.next] - pos).length() >= near {
                break;
            }
            a.state.next += 1;
            leaps = edge;
        }
        if leaps {
            let (from, to) = (a.state.path[a.state.next - 1], a.state.path[a.state.next]);
            let flight = Flight::new(from, to, gravity);
            happened.push((id, Happened::Leapt(to, flight.total)));
            if let Some(p) = e.physics.as_mut().filter(|_| dynamic) {
                p.velocity = flat(to - pos) / flight.total + Vec3::Y * flight.up;
            }
            a.state.flight = Some(flight);
            continue;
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
        if turn {
            face(e, v, dt);
        }
    }
    happened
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
