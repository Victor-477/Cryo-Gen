//! The shadows of lamps. They share one large map, in tiles whose size depends on how much of the
//! picture each lamp lights: one tile for a spotlight and six for a point light, which sees around
//! itself like from inside a cube. A tile is drawn again only when something moves in it, so lamps
//! among things that stay still cost nothing.

use super::batch::{Groups, Run};
use super::{look_to, LocalLight, Quality, RenderFrame};
use eframe::glow::{self, HasContext};
use glam::{Mat4, Vec3, Vec4};
use std::collections::{HashMap, VecDeque};

/// Sides of the tiles, in pixels: each size is half of the one before.
const LARGEST: i32 = 1024;
const SMALLEST: i32 = 64;
/// Tiles drawn again in a frame of a running game, when more than that have something moving in
/// them: the others wait for their turn. (The larger ones get theirs more often)
const TURNS: usize = 8;
/// Frames that a lamp keeps tiles larger than it needs, to not change them back and forth.
const PATIENCE: u64 = 60;
/// How far from the middle of each face of its cube a point light sees, as a tangent: a little
/// more than 45 degrees, so that there is something past the edges to smooth them with.
const OPEN: f32 = 1.11;

/// The directions in which a point light looks, and what is up in each one (the shaders know them).
const FACES: [(Vec3, Vec3); 6] = [
    (Vec3::X, Vec3::Y),
    (Vec3::NEG_X, Vec3::Y),
    (Vec3::Y, Vec3::Z),
    (Vec3::NEG_Y, Vec3::Z),
    (Vec3::Z, Vec3::Y),
    (Vec3::NEG_Z, Vec3::Y),
];

/// Shares out a square in smaller ones, each size a quarter of the one before.
struct Room {
    /// The corners of the free squares of each size, the largest first.
    free: Vec<Vec<[i32; 2]>>,
}

fn size_index(side: i32) -> usize {
    (LARGEST / side).trailing_zeros() as usize
}

impl Room {
    fn new(side: i32) -> Room {
        let mut free = vec![vec![]; size_index(SMALLEST) + 1];
        let n = side / LARGEST;
        free[0] = (0..n * n).map(|i| [i % n * LARGEST, i / n * LARGEST]).collect();
        Room { free }
    }

    fn take(&mut self, side: i32) -> Option<[i32; 2]> {
        if let Some(corner) = self.free[size_index(side)].pop() {
            return Some(corner);
        }
        if side == LARGEST {
            return None;
        }
        let [x, y] = self.take(side * 2)?;
        self.free[size_index(side)].extend([[x + side, y + side], [x, y + side], [x + side, y]]);
        Some([x, y])
    }

    fn give(&mut self, corner: [i32; 2], side: i32) {
        let free = &mut self.free[size_index(side)];
        free.push(corner);
        // four free ones side by side make one of the next size
        let whole = corner.map(|c| c / (side * 2) * (side * 2));
        let four = [[0, 0], [side, 0], [0, side], [side, side]].map(|[x, y]| [whole[0] + x, whole[1] + y]);
        if side < LARGEST && four.iter().all(|c| free.contains(c)) {
            free.retain(|c| !four.contains(c));
            self.give(whole, side * 2);
        }
    }
}

struct Tile {
    corner: [i32; 2],
    /// The marks of the lamp and of what casts shadows in it, when it was drawn.
    shown: Option<(u64, u64)>,
    /// Frames since something in it moved.
    waiting: usize,
}

/// The tiles of a lamp.
struct Share {
    side: i32,
    tiles: Vec<Tile>,
    /// Frames in which the lamp was last in view, and last needed tiles this large.
    seen: u64,
    needed: u64,
}

/// A tile to draw now.
pub struct Job {
    pub corner: [i32; 2],
    pub side: i32,
    pub view_proj: Mat4,
    pub casters: Vec<Run>,
}

/// The shadows of the lamps of a frame.
#[derive(Default)]
pub struct Plan {
    /// Of each lamp: its first tile in `tiles`, how far it opens (a tangent), and where its sight
    /// begins and ends. `None`: it casts no shadows.
    pub lamps: Vec<Option<(usize, [f32; 3])>>,
    /// Of each tile, from 0 to 1 in the map: its corner and its side; and the pixels of its side.
    pub tiles: Vec<[f32; 4]>,
    pub draw: Vec<Job>,
    /// Something moved in a tile that waits for its turn.
    pub waits: bool,
}

struct Map {
    buffer: glow::Framebuffer,
    texture: glow::Texture,
    side: i32,
}

#[derive(Default)]
pub struct Lamps {
    map: Option<Map>,
    /// The card cannot do it: lamps cast no shadows.
    failed: bool,
    room: Option<Room>,
    shares: HashMap<u64, Share>,
    frame: u64,
}

/// Where a lamp looks through one of its tiles.
struct Sight {
    at: Vec3,
    right: Vec3,
    up: Vec3,
    ahead: Vec3,
    open: f32,
}

impl Sight {
    fn new(at: Vec3, ahead: Vec3, up: Vec3, open: f32) -> Sight {
        let right = ahead.cross(up).normalize_or(Vec3::X);
        Sight { at, right, up: right.cross(ahead), ahead, open }
    }

    /// Whether a sphere may be seen.
    fn sees(&self, center: Vec3, radius: f32) -> bool {
        let from = center - self.at;
        let away = from.dot(self.ahead);
        // the sides of the view lean outwards: a sphere touches them from a little farther
        let room = away * self.open + radius * (1.0 + self.open * self.open).sqrt();
        away > -radius && from.dot(self.right).abs() < room && from.dot(self.up).abs() < room
    }

    /// Whether some of what it lights, up to `far`, may be in a picture. (For a face of a cube this is
    /// a little more than it is asked about)
    fn shows(&self, far: f32, view_proj: &Mat4) -> bool {
        let corner = |x: f32, y: f32| self.at + (self.ahead + (self.right * x + self.up * y) * self.open) * far;
        let all = [self.at, corner(-1.0, -1.0), corner(1.0, -1.0), corner(1.0, 1.0), corner(-1.0, 1.0)].map(|p| *view_proj * p.extend(1.0));
        // it is out of the picture when all of it is past one of its sides, or behind the camera
        let past = |side: fn(Vec4) -> f32| all.iter().all(|c| side(*c) > c.w * 1.01);
        !(past(|c| c.x) || past(|c| -c.x) || past(|c| c.y) || past(|c| -c.y) || past(|c| -c.z))
    }

    fn view_proj(&self, near: f32, far: f32) -> Mat4 {
        crate::viewport::perspective(self.open.atan() * 2.0, 1.0, near, far) * look_to(self.at, self.ahead, self.up)
    }
}

/// What a lamp sees: through one tile, or through six.
fn sights(l: &LocalLight) -> Vec<Sight> {
    if l.point() {
        return FACES.iter().map(|(ahead, up)| Sight::new(l.pos, *ahead, *up, OPEN)).collect();
    }
    let up = if l.dir.y.abs() > 0.95 { Vec3::X } else { Vec3::Y };
    let half = (l.cos_outer.clamp(-1.0, 1.0).acos() + 0.05).min(1.5);
    vec![Sight::new(l.pos, l.dir, up, half.tan())]
}

/// Where the sight of a lamp begins and ends: what is closer (the lamp itself, as a rule) does not
/// get in its way.
fn reach(l: &LocalLight) -> [f32; 2] {
    [if l.point() { 0.08 } else { 0.1 }, l.range.max(0.5)]
}

/// The side that the tiles of a lamp should have so that the pixels of its shadows are about as
/// large as the ones of the screen, `height` pixels high.
fn ideal(f: &RenderFrame, l: &LocalLight, height: f32) -> f32 {
    // how much of the picture it lights, from bottom to top
    let size = l.range * f.proj.y_axis.y / if f.flat() { 1.0 } else { l.pos.distance(f.cam_pos).max(l.range) };
    // narrow lights need less
    let open = if l.point() { 1.0 } else { l.cos_outer.clamp(0.1, 1.0).acos().tan().clamp(0.4, 1.0) };
    height * 0.5 * size * open * if f.quality == Quality::Ultra { 1.5 } else { 1.0 }
}

/// The sides of the tiles of each lamp (`wanted`: how large they should be, and how many the lamp
/// has), all made smaller if there is no room for so much.
fn sides(wanted: &[(f32, usize)], map: i32) -> Vec<i32> {
    let mut shrink = 1.0;
    loop {
        let side = |w: f32| ((w * shrink).max(1.0).log2().round().exp2() as i32).clamp(SMALLEST, LARGEST.min(map / 4));
        let sides: Vec<i32> = wanted.iter().map(|(w, _)| side(*w)).collect();
        let area: i64 = sides.iter().zip(wanted).map(|(s, (_, n))| *s as i64 * *s as i64 * *n as i64).sum();
        // (some is left for the lamps that go out of view, which may come back)
        if area * 10 <= map as i64 * map as i64 * 8 || sides.iter().all(|s| *s == SMALLEST) {
            return sides;
        }
        shrink *= 0.84;
    }
}

impl Lamps {
    /// Decides the tiles of each of `lamps` and which must be drawn now. `height`: of the picture,
    /// in pixels.
    pub unsafe fn plan(
        &mut self,
        gl: &glow::Context,
        f: &RenderFrame,
        lamps: &[&LocalLight],
        height: f32,
        groups: &Groups,
        lists: &mut Vec<u32>,
    ) -> Plan {
        let side = if f.quality == Quality::Medium { 2048 } else { 4096 };
        let mut casting: Vec<(f32, &LocalLight)> = lamps.iter().filter(|l| l.casts()).map(|l| (ideal(f, l, height), *l)).collect();
        if f.quality == Quality::Low || casting.is_empty() || !self.make(gl, side) {
            return Plan { lamps: vec![None; lamps.len()], ..Default::default() };
        }
        self.frame += 1;
        // more lamps than fit even in the smallest tiles: the ones that light less of the picture go without
        casting.sort_by(|a, b| b.0.total_cmp(&a.0));
        let mut room = (side / SMALLEST).pow(2) as usize * 8 / 10;
        casting.retain(|(_, l)| {
            let fits = l.tiles() <= room;
            room = if fits { room - l.tiles() } else { 0 };
            fits
        });
        self.arrange(&casting, side);
        self.jobs(f, lamps, side, groups, lists)
    }

    /// Gives tiles to the lamps that cast shadows (each with the side that its tiles should have).
    fn arrange(&mut self, casting: &[(f32, &LocalLight)], map: i32) {
        let wanted: Vec<(f32, usize)> = casting.iter().map(|(w, l)| (*w, l.tiles())).collect();
        let mut order: Vec<(i32, &LocalLight)> = sides(&wanted, map).into_iter().zip(casting.iter().map(|c| c.1)).collect();
        // the largest first: they need the most room together
        order.sort_by_key(|(side, _)| -side);
        for (side, l) in &order {
            if let Some(share) = self.shares.get_mut(&l.id) {
                share.seen = self.frame;
                if share.side <= *side {
                    share.needed = self.frame;
                }
            }
        }
        let mut whole = false;
        let mut queue: VecDeque<(i32, &LocalLight)> = order.iter().copied().collect();
        while let Some((side, l)) = queue.pop_front() {
            if let Some(share) = self.shares.get(&l.id) {
                let serves = share.side == side || share.side > side && self.frame - share.needed < PATIENCE;
                if share.tiles.len() == l.tiles() && serves {
                    continue;
                }
                self.free(l.id);
            }
            match self.give(l, side) {
                // lamps in view that had more than they needed get what they need
                Ok(moved) => queue.extend(order.iter().filter(|(_, l)| moved.contains(&l.id))),
                // there is room, but in pieces: all the lamps find their places again
                Err(()) if !whole => {
                    whole = true;
                    self.shares.clear();
                    self.room = Some(Room::new(map));
                    queue = order.iter().copied().collect();
                }
                Err(()) => {}
            }
        }
    }

    fn free(&mut self, id: u64) {
        if let (Some(share), Some(room)) = (self.shares.remove(&id), &mut self.room) {
            share.tiles.iter().for_each(|t| room.give(t.corner, share.side));
        }
    }

    /// Finds room for the tiles of a lamp, taking it if need be from lamps that went out of view, and
    /// then from ones with larger tiles than they need. Tells which of these were left without any.
    fn give(&mut self, l: &LocalLight, side: i32) -> Result<Vec<u64>, ()> {
        let now = self.frame;
        let mut moved = vec![];
        loop {
            let room = self.room.as_mut().ok_or(())?;
            let corners: Vec<[i32; 2]> = std::iter::from_fn(|| room.take(side)).take(l.tiles()).collect();
            if corners.len() == l.tiles() {
                let tiles = corners.into_iter().map(|corner| Tile { corner, shown: None, waiting: 0 }).collect();
                self.shares.insert(l.id, Share { side, tiles, seen: now, needed: now });
                return Ok(moved);
            }
            corners.into_iter().for_each(|c| room.give(c, side));
            let spare = self.shares.iter().filter(|(_, s)| s.seen < now || s.needed < now);
            let (id, seen) = spare.min_by_key(|(id, s)| (s.seen, s.needed, **id)).map(|(id, s)| (*id, s.seen)).ok_or(())?;
            self.free(id);
            if seen == now {
                moved.push(id);
            }
        }
    }

    fn jobs(&mut self, f: &RenderFrame, lamps: &[&LocalLight], map: i32, groups: &Groups, lists: &mut Vec<u32>) -> Plan {
        let mut plan = Plan::default();
        let casters: Vec<usize> = (0..f.items.len()).filter(|i| f.items[*i].cast_shadow && f.items[*i].in_shadow).collect();
        let near = |l: &LocalLight, i: usize| {
            let item = &f.items[i];
            item.cast_shadow && item.center.distance_squared(l.pos) < (l.range + item.radius).powi(2)
        };
        // tiles to draw now, and the ones where only something moved: with how much they matter
        let mut now: Vec<(usize, u64, usize, Sight, &LocalLight)> = vec![];
        let mut moved = vec![];
        let camera = f.proj * f.view;
        for l in lamps {
            let Some(share) = self.shares.get_mut(&l.id).filter(|s| l.casts() && s.seen == self.frame) else {
                plan.lamps.push(None);
                continue;
            };
            let around: Vec<usize> = casters.iter().copied().filter(|i| near(l, *i)).collect();
            let (own, sights) = (l.mark(), sights(l));
            let [start, end] = reach(l);
            plan.lamps.push(Some((plan.tiles.len(), [sights[0].open, start, end])));
            for (i, (tile, sight)) in share.tiles.iter_mut().zip(sights).enumerate() {
                let [x, y] = tile.corner.map(|c| c as f32 / map as f32);
                plan.tiles.push([x, y, share.side as f32 / map as f32, share.side as f32]);
                let seen = around.iter().filter(|i| sight.sees(f.items[**i].center, f.items[**i].radius));
                let marks = seen.fold(0u64, |sum, i| sum.wrapping_add(groups.marks[*i]));
                match tile.shown {
                    Some(shown) if shown == (own, marks) => tile.waiting = 0,
                    // only something in it moved: it may wait a little while
                    Some((lamp, _)) if lamp == own && f.live => {
                        tile.waiting += 1;
                        if !sight.shows(end, &camera) {
                            continue;
                        }
                        moved.push((tile.waiting * share.side as usize, marks, i, sight, *l));
                    }
                    _ => now.push((0, marks, i, sight, *l)),
                }
            }
        }
        moved.sort_by_key(|m| std::cmp::Reverse((m.0, m.4.id, m.2)));
        plan.waits = moved.len() > TURNS;
        now.extend(moved.into_iter().take(TURNS));
        for (_, marks, i, sight, l) in now {
            let Some(share) = self.shares.get_mut(&l.id) else { continue };
            let tile = &mut share.tiles[i];
            (tile.shown, tile.waiting) = (Some((l.mark(), marks)), 0);
            let [start, end] = reach(l);
            let casters = groups.seen(lists, |i| near(l, i) && sight.sees(f.items[i].center, f.items[i].radius));
            plan.draw.push(Job { corner: tile.corner, side: share.side, view_proj: sight.view_proj(start, end), casters });
        }
        plan
    }

    pub fn texture(&self) -> Option<glow::Texture> {
        self.map.as_ref().map(|m| m.texture)
    }

    /// Gets ready to draw a tile.
    pub unsafe fn begin(&self, gl: &glow::Context, job: &Job) {
        let Some(map) = &self.map else { return };
        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(map.buffer));
        gl.enable(glow::SCISSOR_TEST);
        gl.viewport(job.corner[0], job.corner[1], job.side, job.side);
        gl.scissor(job.corner[0], job.corner[1], job.side, job.side);
        gl.clear(glow::DEPTH_BUFFER_BIT);
    }

    pub unsafe fn delete(&mut self, gl: &glow::Context) {
        if let Some(old) = self.map.take() {
            gl.delete_framebuffer(old.buffer);
            gl.delete_texture(old.texture);
        }
    }

    unsafe fn make(&mut self, gl: &glow::Context, side: i32) -> bool {
        if self.map.as_ref().is_some_and(|m| m.side == side) {
            return true;
        }
        if self.failed {
            return false;
        }
        self.delete(gl);
        self.shares.clear();
        self.room = Some(Room::new(side));
        self.map = Map::new(gl, side).map_err(|e| eprintln!("{}", tr!("lamps without shadows: {e}", "lâmpadas sem sombras: {e}"))).ok();
        self.failed = self.map.is_none();
        !self.failed
    }
}

impl Map {
    unsafe fn new(gl: &glow::Context, side: i32) -> Result<Map, String> {
        let screen = gl.get_parameter_framebuffer(glow::DRAW_FRAMEBUFFER_BINDING);
        let texture = gl.create_texture()?;
        gl.bind_texture(glow::TEXTURE_2D, Some(texture));
        let nothing = glow::PixelUnpackData::Slice(None);
        gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::DEPTH_COMPONENT24 as i32, side, side, 0, glow::DEPTH_COMPONENT, glow::FLOAT, nothing);
        super::gpu::compares(gl, glow::TEXTURE_2D);
        let buffer = gl.create_framebuffer()?;
        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(buffer));
        gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::DEPTH_ATTACHMENT, glow::TEXTURE_2D, Some(texture), 0);
        gl.draw_buffer(glow::NONE);
        gl.read_buffer(glow::NONE);
        let whole = gl.check_framebuffer_status(glow::FRAMEBUFFER) == glow::FRAMEBUFFER_COMPLETE;
        gl.bind_framebuffer(glow::FRAMEBUFFER, screen);
        gl.bind_texture(glow::TEXTURE_2D, None);
        if whole {
            Ok(Map { buffer, texture, side })
        } else {
            Err(tr!("incomplete shadow framebuffer", "framebuffer de sombras incompleto"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiles_never_overlap_and_what_is_given_back_is_whole_again() {
        let mut room = Room::new(2048);
        let mut taken: Vec<([i32; 2], i32)> = vec![];
        for i in 0..4000usize {
            let side = SMALLEST << (i * 7 % 5);
            if i % 3 == 2 && !taken.is_empty() {
                let (corner, side) = taken.swap_remove(i * 31 % taken.len());
                room.give(corner, side);
            } else if let Some([x, y]) = room.take(side) {
                assert!(x % side == 0 && y % side == 0 && x + side <= 2048 && y + side <= 2048);
                let apart = |([a, b], s): &([i32; 2], i32)| x + side <= *a || a + s <= x || y + side <= *b || b + s <= y;
                assert!(taken.iter().all(apart), "{x} {y} {side}");
                taken.push(([x, y], side));
            }
        }
        assert!(taken.len() > 3);
        taken.into_iter().for_each(|(corner, side)| room.give(corner, side));
        assert_eq!(room.free.iter().map(|f| f.len()).collect::<Vec<_>>(), [4, 0, 0, 0, 0]);
        // all of it can be used
        assert_eq!(std::iter::from_fn(|| room.take(SMALLEST)).count(), 32 * 32);
    }

    #[test]
    fn many_lamps_share_the_map_in_smaller_tiles() {
        assert_eq!(sides(&[(900.0, 6), (300.0, 1), (10.0, 6), (5000.0, 1)], 4096), [1024, 256, 64, 1024]);
        let many = sides(&[(700.0, 6); 256], 4096);
        assert!(many.iter().all(|s| *s == many[0]) && many[0] >= 64);
        assert!(many.len() as i64 * 6 * (many[0] as i64).pow(2) <= 4096 * 4096);
        // the ones that matter less shrink too, but stay smaller
        let mixed = sides(&[(900.0, 6), (900.0, 6), (900.0, 6), (120.0, 6), (120.0, 6)], 4096);
        assert!(mixed[0] > mixed[4] && mixed[0] >= 512, "{mixed:?}");
    }

    #[test]
    fn only_the_tiles_that_the_camera_sees_are_drawn_again() {
        let camera = crate::viewport::perspective(1.0, 1.5, 0.1, 500.0) * look_to(Vec3::ZERO, Vec3::NEG_Z, Vec3::Y);
        let faces = |at: Vec3, far: f32| FACES.map(|(ahead, up)| Sight::new(at, ahead, up, OPEN).shows(far, &camera));
        // a lamp behind the camera lights what is ahead only with the face that looks there
        assert_eq!(faces(Vec3::new(0.0, 0.0, 3.0), 10.0), [false, false, false, false, false, true]);
        // one that does not get so far lights nothing of it, and neither does one at its side
        assert_eq!(faces(Vec3::new(0.0, 0.0, 12.0), 10.0), [false; 6]);
        assert_eq!(faces(Vec3::new(40.0, 0.0, -5.0), 10.0), [false; 6]);
        assert_eq!(faces(Vec3::new(0.0, 0.0, -5.0), 3.0), [true; 6]);
        // whatever is lit and seen is in a tile that is drawn
        let mut lit = 0;
        for i in 0..20_000 {
            let n = |k: usize| (i * k % 997) as f32 / 997.0 * 2.0 - 1.0;
            let (at, from) = (Vec3::new(n(7), n(11), n(13)) * 12.0, Vec3::new(n(17), n(19), n(23)) * 9.0);
            let c = camera * (at + from).extend(1.0);
            if from.length() > 9.0 || c.w <= 0.1 || c.x.abs() > c.w || c.y.abs() > c.w {
                continue;
            }
            lit += 1;
            let face = FACES.iter().max_by(|a, b| a.0.dot(from).total_cmp(&b.0.dot(from))).unwrap();
            assert!(Sight::new(at, face.0, face.1, OPEN).shows(9.0, &camera), "{at} {from}");
        }
        assert!(lit > 500, "{lit}");
    }

    #[test]
    fn a_lamp_sees_what_is_in_each_of_its_tiles() {
        let sight = Sight::new(Vec3::ONE, Vec3::X, Vec3::Y, OPEN);
        assert!(sight.sees(Vec3::new(5.0, 1.0, 1.0), 0.1) && !sight.sees(Vec3::new(-5.0, 1.0, 1.0), 0.1));
        // on the edge between two faces, both see it
        let edge = Vec3::ONE + Vec3::new(5.0, 5.0, 0.0);
        let up = Sight::new(Vec3::ONE, Vec3::Y, Vec3::Z, OPEN);
        assert!(sight.sees(edge, 0.01) && up.sees(edge, 0.01));
        // something around the lamp is seen by all
        assert!(FACES.iter().all(|(ahead, up)| Sight::new(Vec3::ONE, *ahead, *up, OPEN).sees(Vec3::ZERO, 3.0)));
        // the matrix agrees with the sums above
        let m = sight.view_proj(0.1, 20.0);
        for p in [Vec3::new(4.0, 2.0, 0.5), Vec3::new(9.0, -3.0, 7.0)] {
            let from = p - sight.at;
            let clip = m * p.extend(1.0);
            let away = from.dot(sight.ahead) * sight.open;
            assert!((clip.x / clip.w - from.dot(sight.right) / away).abs() < 1e-4, "{clip}");
            assert!((clip.y / clip.w - from.dot(sight.up) / away).abs() < 1e-4, "{clip}");
        }
    }
}
