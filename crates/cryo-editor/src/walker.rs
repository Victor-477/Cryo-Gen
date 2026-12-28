//! How a character gets around in the Rapier physics: it goes as far as it can and slides along
//! what stops it, climbs steps, and keeps its feet on the ground on the way down.
//!
//! (Rapier's own controller is not used: on flat ground it loses whole steps of a walk to rounding,
//! it calls almost any wall "ground", and it takes characters along with what moves a step late.)

use crate::physics_rapier::{gv, rv};
use glam::Vec3;
use rapier3d::parry::bounding_volume::BoundingVolume;
use rapier3d::parry::query::ShapeCastOptions;
use rapier3d::parry::shape::Shape;
use rapier3d::pipeline::QueryPipeline;
use rapier3d::prelude as rp;

/// The gap that a character keeps around itself. It is part of its size: its feet touch the ground.
/// (What is this near counts as touching: Rapier's own limit is 0.02.)
pub const SKIN: f32 = 0.015;
/// How near things may come before they are in the way. Less than the gap, so that what a character
/// slides along does not stop it.
const NEAR: f32 = 0.01;
/// How high it climbs without jumping, and how far down it goes without falling.
const STEP: f32 = 0.45;
/// How much the way out of the ground points up on the steepest slope that it climbs (46 degrees).
const FLAT: f32 = 0.695;

/// What a character ran into: the collider, the way out of it, and where.
#[derive(Clone, Copy, Debug)]
pub struct Hit {
    pub what: rp::ColliderHandle,
    pub normal: Vec3,
    pub point: Vec3,
}

impl Hit {
    /// Ground to walk on.
    pub fn is_ground(&self) -> bool {
        self.normal.y >= FLAT
    }
}

/// A character on its way: what is around it, its shape and where it is.
#[derive(Clone)]
pub struct Walker<'a> {
    pub world: QueryPipeline<'a>,
    pub shape: &'a dyn Shape,
    pub turned: rapier3d::math::Rotation,
    pub at: Vec3,
    pub hits: Vec<Hit>,
}

fn level(v: Vec3) -> Vec3 {
    Vec3::new(v.x, 0.0, v.z)
}

/// A slope that is too steep is a wall for who walks into it.
pub fn upright(normal: Vec3) -> Vec3 {
    if (0.0..FLAT).contains(&normal.y) { level(normal).normalize_or(normal) } else { normal }
}

/// What is left of a movement when walls are in its way: all of it, the part along one of them,
/// the part along the edge between two, or nothing.
fn along(way: Vec3, walls: &[Vec3]) -> Vec3 {
    let clear = |w: Vec3| walls.iter().all(|n| w.dot(*n) >= -1e-4 * way.length());
    if clear(way) {
        return way;
    }
    if let Some(slid) = walls.iter().map(|n| way - *n * way.dot(*n).min(0.0)).find(|w| clear(*w)) {
        return slid;
    }
    let pairs = walls.iter().enumerate().flat_map(|(i, a)| walls[..i].iter().map(move |b| a.cross(*b)));
    pairs.filter_map(Vec3::try_normalize).map(|edge| edge * way.dot(edge)).find(|w| clear(*w)).unwrap_or(Vec3::ZERO)
}

/// The same for a character. Walking, it climbs no slope that is too steep; falling, it slides down
/// that slope, but not down the ground.
fn around(way: Vec3, walls: &[Vec3]) -> Vec3 {
    let steep: Vec<Vec3> = walls.iter().map(|n| upright(*n)).collect();
    let landed = way.y < 0.0 && walls.iter().any(|n| n.y >= FLAT);
    along(level(way), &steep) + if landed { Vec3::ZERO } else { along(Vec3::Y * way.y, walls) }
}

impl Walker<'_> {
    fn pose(&self, at: Vec3) -> rp::Pose {
        rp::Pose::from_parts(rv(at), self.turned)
    }

    /// Half of its size.
    fn half(&self) -> Vec3 {
        gv(self.shape.compute_local_aabb().half_extents()) + SKIN
    }

    /// As high as it climbs: half its own height at most.
    fn step(&self) -> f32 {
        STEP.min(self.half().y)
    }

    /// How far a thing is from a place where it could be, when that is less than twice the gap.
    fn touch(&self, at: Vec3, what: rp::ColliderHandle, thing: &rp::Collider) -> Option<(f32, Hit)> {
        let here = self.pose(at);
        let touch = self.world.dispatcher.contact(&here.inv_mul(thing.position()), self.shape, thing.shape(), SKIN * 2.0).ok()??;
        Some((touch.dist, Hit { what, normal: -gv(here.rotation * touch.normal1), point: gv(here * touch.point1) }))
    }

    /// How far it can go from a place, and what stops it there. (A little less than nothing when it
    /// has to go back to keep its gap.)
    fn look(&self, from: Vec3, way: Vec3) -> Option<(f32, Hit)> {
        let far = way.length();
        let dir = way.try_normalize()?;
        let options = ShapeCastOptions { max_time_of_impact: far, target_distance: NEAR, stop_at_penetration: false, compute_impact_geometry_on_penetration: true };
        let (what, hit) = self.world.cast_shape(&self.pose(from), rv(dir), self.shape, options)?;
        let far = hit.time_of_impact;
        // (the distance on the way is only right to a few millimetres: measured there, it is exact)
        let there = self.world.colliders.get(what).and_then(|c| self.touch(from + dir * far, what, c));
        let (near, hit) = there.unwrap_or((NEAR, Hit { what, normal: gv(hit.normal1), point: gv(hit.witness1) }));
        Some((far - (SKIN - near) / (-dir.dot(hit.normal)).max(0.3), hit))
    }

    /// Out of what came too near: a wall that moves, a lift.
    pub fn free(&mut self) {
        for _ in 0..4 {
            let around = self.shape.compute_aabb(&self.pose(self.at)).loosened(SKIN);
            let near = self.world.intersect_aabb_conservative(around).filter_map(|(what, c)| self.touch(self.at, what, c)).find(|(far, _)| *far < SKIN - 1e-3);
            let Some((far, hit)) = near else { return };
            self.at += hit.normal * (SKIN - far);
            self.hits.push(hit);
        }
    }

    /// Goes as far as it can, sliding along what stops it.
    pub fn go(&mut self, way: Vec3) {
        let mut walls: Vec<Vec3> = vec![];
        let mut left = way;
        let mut rest = 1.0;
        for _ in 0..6 {
            let far = left.length() * rest;
            if far < 1e-5 {
                return;
            }
            let Some((free, hit)) = self.look(self.at, left * rest) else {
                self.at += left * rest;
                return;
            };
            let done = (free / far).clamp(0.0, 1.0);
            self.at += left * rest * done;
            rest *= 1.0 - done;
            walls.push(hit.normal);
            self.hits.push(hit);
            left = around(way, &walls);
        }
    }

    /// Puts its feet on ground that is at most `drop` below them.
    fn settle(&mut self, drop: f32) -> bool {
        let Some((far, hit)) = self.look(self.at, Vec3::NEG_Y * (drop + SKIN)).filter(|(far, _)| *far <= drop) else { return false };
        if !hit.is_ground() && !self.on_a_stair(&hit) {
            return false;
        }
        self.at.y -= far;
        self.hits.push(hit);
        true
    }

    /// Its round end rolls over the edges of stairs. It is on one when what it touches is the edge
    /// of something flat, with ground under its middle too: at the edge of a cliff it falls.
    fn on_a_stair(&self, edge: &Hit) -> bool {
        let behind = edge.point - level(edge.normal).normalize_or_zero() * 0.03;
        self.flat_below(behind + Vec3::Y * 0.2, 0.4) && self.flat_below(self.at, self.half().y + self.step())
    }

    /// Is what a place has right under it, no more than so far away, ground to walk on?
    fn flat_below(&self, from: Vec3, far: f32) -> bool {
        let ray = rp::Ray::new(rv(from), rv(Vec3::NEG_Y));
        self.world.cast_ray_and_get_normal(&ray, far, true).is_some_and(|(_, hit)| hit.normal.y >= FLAT)
    }

    /// A step on the ground: up the stairs in its way, and without leaving the ground on the way
    /// down. `fixed` says what does not give way: anything else is pushed instead of climbed. False
    /// when there is no more ground.
    pub fn walk(&mut self, way: Vec3, fixed: impl Fn(rp::ColliderHandle) -> bool) -> bool {
        let (from, seen) = (self.at, self.hits.len());
        self.go(way);
        let stair = self.hits[seen..].iter().find(|h| (-0.1..FLAT).contains(&h.normal.y) && fixed(h.what));
        if let Some((there, on)) = stair.and_then(|h| self.climb(from, way, h)) {
            self.at = there;
            self.hits.truncate(seen);
            self.hits.push(on);
            return true;
        }
        self.settle(self.step())
    }

    /// Where a step gets it when what stopped it is a stair: up, over the edge and down on it.
    fn climb(&self, from: Vec3, way: Vec3, wall: &Hit) -> Option<(Vec3, Hit)> {
        let up = self.look(from, Vec3::Y * self.step()).map_or(self.step(), |(far, _)| far.max(0.0));
        let high = from + Vec3::Y * up;
        // is there a place to stand on, right behind the edge?
        let half = self.half();
        let behind = level(-wall.normal).try_normalize()? * (0.35 * half.x.min(half.z) + SKIN + 0.01);
        if self.look(high, behind).is_some() {
            return None;
        }
        let feet = from.y - half.y;
        self.look(high + behind, Vec3::NEG_Y * up).filter(|(_, top)| top.is_ground() && top.point.y < feet + self.step() + 0.01)?;
        let mut over = Walker { at: high, hits: vec![], ..self.clone() };
        over.go(way);
        let (far, on) = over.look(over.at, Vec3::NEG_Y * (up + self.step()))?;
        Some((over.at - Vec3::Y * far, on))
    }

    /// A step through the air. True when it ends on the ground.
    pub fn fly(&mut self, way: Vec3) -> bool {
        let (from, seen) = (self.at, self.hits.len());
        self.go(way);
        if way.y > 0.0 {
            return false;
        }
        // (what holds it up from more than one side is ground too)
        let landed = self.hits[seen..].iter().any(Hit::is_ground);
        self.settle(if landed { self.step() } else { 0.01 }) || (way.y < -1e-4 && self.at.y - from.y > way.y * 0.1)
    }
}

#[cfg(test)]
mod tests {
    use crate::physics::Contact;
    use crate::physics_rapier::RapierWorld;
    use crate::scene::{BodyKind, ColliderShape, Joint, JointKind, Physics, PhysicsEngine, Scene, Shape};
    use glam::Vec3;
    use std::sync::Arc;

    /// Someone 0.6 m wide and 1.8 m tall on flat ground at height zero.
    struct Place {
        s: Scene,
        w: RapierWorld,
        hero: u64,
        dt: f32,
        contacts: Vec<Contact>,
    }

    fn v(x: f32, y: f32, z: f32) -> Vec3 {
        Vec3::new(x, y, z)
    }

    impl Place {
        fn new() -> Place {
            let mut s = Scene::empty();
            s.physics_engine = PhysicsEngine::Rapier;
            s.gravity = -20.0;
            let mut p = Place { s, w: RapierWorld::default(), hero: 0, dt: 1.0 / 60.0, contacts: vec![] };
            p.solid(v(0.0, -0.5, 0.0), v(200.0, 1.0, 200.0));
            p.hero = p.someone(v(0.0, 0.9, 0.0), v(0.6, 1.8, 0.6));
            p
        }
        fn body(&mut self, at: Vec3, size: Vec3, kind: BodyKind) -> u64 {
            let id = self.s.add_mesh(Shape::Cube);
            let e = self.s.get_mut(id).unwrap();
            (e.position, e.scale) = (at, size);
            e.physics = Some(Physics::new(kind, ColliderShape::Box));
            id
        }
        fn solid(&mut self, at: Vec3, size: Vec3) -> u64 {
            self.body(at, size, BodyKind::Static)
        }
        fn loose(&mut self, at: Vec3, size: Vec3) -> u64 {
            let id = self.body(at, size, BodyKind::Dynamic);
            self.s.get_mut(id).unwrap().physics.as_mut().unwrap().can_rotate = true;
            id
        }
        fn someone(&mut self, at: Vec3, size: Vec3) -> u64 {
            let id = self.body(at, size, BodyKind::Dynamic);
            self.physics(id).character = true;
            id
        }
        fn slope(&mut self, degrees: f32) -> u64 {
            // its upper face goes up from the origin, along X
            let id = self.solid(Vec3::ZERO, v(40.0, 1.0, 20.0));
            let e = self.s.get_mut(id).unwrap();
            e.rotation.z = degrees;
            e.position = e.rotation_quat() * v(0.0, -0.5, 0.0);
            id
        }
        fn physics(&mut self, id: u64) -> &mut Physics {
            self.s.get_mut(id).unwrap().physics.as_mut().unwrap()
        }
        fn at(&self, id: u64) -> Vec3 {
            self.s.get(id).unwrap().position
        }
        fn step(&mut self) {
            self.contacts = self.w.step(&mut self.s, self.dt);
        }
        /// Walks with a speed (sideways), and gives how many frames it was not on the ground.
        fn walk(&mut self, speed: Vec3, seconds: f32) -> usize {
            let mut air = 0;
            for _ in 0..(seconds / self.dt).round() as usize {
                let hero = self.hero;
                let p = self.physics(hero);
                p.velocity = v(speed.x, p.velocity.y, speed.z);
                self.step();
                air += !self.physics(hero).grounded as usize;
            }
            air
        }
        /// The way out of a thing that the hero touches.
        fn touched(&self, what: u64) -> Option<Vec3> {
            self.contacts.iter().find_map(|c| if (c.a, c.b) == (self.hero, what) { Some(c.normal) } else if (c.b, c.a) == (self.hero, what) { Some(-c.normal) } else { None })
        }
    }

    #[test]
    fn a_walk_on_flat_ground_loses_nothing() {
        // on one box, and on many small triangles
        for tiles in [false, true] {
            let mut p = Place::new();
            if tiles {
                let mut tris = vec![];
                for i in 0..60 {
                    for k in 0..60 {
                        let c = |a: i32, b: i32| v((i + a) as f32 * 0.37 - 1.0, 0.0, (k + b) as f32 * 0.37 - 1.0);
                        tris.push([c(0, 0), c(0, 1), c(1, 0)]);
                        tris.push([c(1, 0), c(0, 1), c(1, 1)]);
                    }
                }
                let ground = p.s.entities[0].id;
                p.s.get_mut(ground).unwrap().scale = Vec3::ONE;
                p.s.get_mut(ground).unwrap().position = Vec3::ZERO;
                p.physics(ground).collider = ColliderShape::Mesh;
                p.physics(ground).mesh = Some(Arc::new(tris));
            }
            p.walk(Vec3::ZERO, 0.2);
            let from = p.at(p.hero);
            let air = p.walk(v(5.3, 0.0, 4.1), 2.0);
            let went = p.at(p.hero) - from;
            assert!((went.length() - v(5.3, 0.0, 4.1).length() * 2.0).abs() < 0.02, "tiles {tiles}: went {went}");
            assert!((p.at(p.hero).y - 0.9).abs() < 2e-3, "tiles {tiles}: {}", p.at(p.hero));
            assert_eq!(air, 0, "tiles {tiles}: always on the ground");
        }
    }

    #[test]
    fn a_wall_stops_it_and_it_slides_along() {
        let mut p = Place::new();
        let ground = p.s.entities[0].id;
        let wall = p.solid(v(3.0, 2.0, 0.0), v(1.0, 4.0, 60.0));
        p.walk(v(4.0, 0.0, 0.0), 1.5);
        assert!((p.at(p.hero) - v(2.2, 0.9, 0.0)).length() < 0.01, "right at the wall: {}", p.at(p.hero));
        // contacts tell the way out: up from the ground, away from the wall
        assert!(p.touched(wall).is_some_and(|n| n.distance(Vec3::NEG_X) < 0.01), "{:?}", p.touched(wall));
        assert!(p.touched(ground).is_some_and(|n| n.distance(Vec3::Y) < 0.01), "{:?}", p.touched(ground));
        let hero = p.hero;
        assert!(p.physics(hero).velocity.x.abs() < 0.01, "no speed is kept against the wall");
        // at an angle it goes on along the wall
        p.walk(v(3.0, 0.0, 3.0), 1.0);
        assert!((p.at(p.hero) - v(2.2, 0.9, 3.0)).length() < 0.05, "{}", p.at(p.hero));
        // and in a corner it stays
        p.solid(v(0.0, 2.0, 5.0), v(8.0, 4.0, 1.0));
        p.walk(v(3.0, 0.0, 3.0), 2.0);
        let corner = p.at(p.hero);
        assert!((corner - v(2.2, 0.9, 4.2)).length() < 0.02, "{corner}");
        p.walk(v(3.0, 0.0, 3.0), 1.0);
        assert!((p.at(p.hero) - corner).length() < 0.005, "it does not tremble: {} from {corner}", p.at(p.hero));
    }

    #[test]
    fn it_goes_up_and_down_stairs() {
        for (speed, angle) in [(6.0, 0.0), (3.0, 0.0), (1.0, 0.0), (3.0, 50.0f32)] {
            let mut p = Place::new();
            for i in 0..5 {
                let top = 0.3 * (i + 1) as f32;
                p.solid(v(2.0 + 0.4 * i as f32 + 10.0, top * 0.5, 0.0), v(20.0, top, 60.0));
            }
            let way = glam::Quat::from_rotation_y(angle.to_radians()) * v(speed, 0.0, 0.0);
            let time = 5.0 / way.x;
            let air = p.walk(way, time);
            let up = p.at(p.hero);
            assert!((up.y - 2.4).abs() < 0.01, "speed {speed}, angle {angle}: got to {up}");
            assert_eq!(air, 0, "speed {speed}, angle {angle}: its feet stay on the stairs on the way up");
            assert!(up.x > 4.4, "speed {speed}, angle {angle}: the stairs hardly slow it down: {up}");
            let air = p.walk(-way, time);
            assert!((p.at(p.hero).y - 0.9).abs() < 0.01, "speed {speed}, angle {angle}: back at {}", p.at(p.hero));
            assert_eq!(air, 0, "speed {speed}, angle {angle}: and on the way down");
        }
        // half a metre is a wall
        let mut p = Place::new();
        p.solid(v(11.0, 0.25, 0.0), v(20.0, 0.5, 20.0));
        p.walk(v(3.0, 0.0, 0.0), 2.0);
        assert!((p.at(p.hero) - v(0.7, 0.9, 0.0)).length() < 0.01, "{}", p.at(p.hero));
        // stopped halfway up a stair it stays there
        let mut p = Place::new();
        p.solid(v(11.0, 0.15, 0.0), v(20.0, 0.3, 20.0));
        p.walk(v(1.5, 0.0, 0.0), 0.5);
        let halfway = p.at(p.hero);
        assert!(halfway.y > 0.95 && halfway.y < 1.19, "{halfway}");
        p.walk(Vec3::ZERO, 1.0);
        assert!(p.at(p.hero).distance(halfway) < 0.01, "from {halfway} to {}", p.at(p.hero));
    }

    #[test]
    fn it_climbs_slopes_up_to_46_degrees() {
        let mut p = Place::new();
        p.slope(40.0);
        let air = p.walk(v(3.0, 0.0, 0.0), 2.0);
        let up = p.at(p.hero);
        assert!(up.y > 2.5 && air == 0, "got to {up}, {air} frames in the air");
        // standing there it does not slip
        p.walk(Vec3::ZERO, 2.0);
        assert!(p.at(p.hero).distance(up) < 0.02, "from {up} to {}", p.at(p.hero));
        // and down again with its feet on the ground, faster than it falls
        let air = p.walk(v(-6.0, 0.0, 0.0), 1.0);
        assert!((p.at(p.hero).y - 0.9).abs() < 0.01 && air == 0, "back at {}, {air} frames in the air", p.at(p.hero));

        let mut p = Place::new();
        p.slope(55.0);
        p.walk(v(3.0, 0.0, 0.0), 2.0);
        assert!(p.at(p.hero).y < 1.0, "too steep: {}", p.at(p.hero));
        // put on it, it slides down
        let hero = p.hero;
        p.s.get_mut(hero).unwrap().position = v(4.0, 7.5, 0.0);
        p.walk(Vec3::ZERO, 3.0);
        assert!((p.at(p.hero).y - 0.9).abs() < 0.01, "{}", p.at(p.hero));
    }

    #[test]
    fn it_pushes_loose_things_instead_of_climbing_them() {
        let mut p = Place::new();
        let light = p.loose(v(2.0, 0.2, 0.0), v(0.4, 0.4, 0.4));
        let heavy = p.loose(v(0.0, 2.0, 5.0), v(4.0, 4.0, 4.0));
        p.walk(v(3.0, 0.0, 0.0), 2.0);
        assert!((p.at(p.hero).y - 0.9).abs() < 0.01 && p.at(p.hero).x > 5.0, "not on top of it: {}", p.at(p.hero));
        assert!(p.at(light).x > 5.4, "the box went ahead: {}", p.at(light));
        // a block the size of a room does not care
        let hero = p.hero;
        p.s.get_mut(hero).unwrap().position = v(0.0, 0.9, 0.0);
        p.walk(v(0.0, 0.0, 3.0), 2.0);
        assert!((p.at(heavy).z - 5.0).abs() < 0.1, "{}", p.at(heavy));
        assert!(p.at(p.hero).z < 2.8, "{}", p.at(p.hero));
        // someone low is not a step either
        let mut p = Place::new();
        p.someone(v(2.0, 0.2, 0.0), v(0.4, 0.4, 0.4));
        p.walk(v(3.0, 0.0, 0.0), 1.5);
        assert!((p.at(p.hero).y - 0.9).abs() < 0.01 && p.at(p.hero).x < 1.6, "{}", p.at(p.hero));
    }

    #[test]
    fn it_weighs_on_what_it_stands_on() {
        let mut p = Place::new();
        let plank = p.loose(v(0.0, 2.0, 0.0), v(6.0, 0.2, 1.0));
        let mut hinge = Joint::new(JointKind::Hinge);
        hinge.axis = [0.0, 0.0, 1.0];
        p.physics(plank).joint = Some(hinge);
        let hero = p.hero;
        p.s.get_mut(hero).unwrap().position = v(2.0, 3.05, 0.0);
        p.walk(Vec3::ZERO, 0.5);
        let tilt = p.s.get(plank).unwrap().rotation.z;
        assert!(tilt < -5.0, "the plank went down on its side: {tilt}");
    }

    #[test]
    fn a_jump_is_as_high_at_any_frame_rate() {
        let heights: Vec<f32> = [25.0, 60.0, 240.0]
            .map(|rate| {
                let mut p = Place::new();
                p.dt = 1.0 / rate;
                p.walk(Vec3::ZERO, 0.2);
                let hero = p.hero;
                p.physics(hero).velocity.y = 9.0;
                let mut top = 0.0f32;
                for _ in 0..rate as usize {
                    p.step();
                    top = top.max(p.at(hero).y - 0.9);
                }
                assert!((p.at(hero).y - 0.9).abs() < 2e-3 && p.physics(hero).grounded, "back on the ground: {}", p.at(hero));
                top
            })
            .to_vec();
        for h in &heights {
            assert!((h - 9.0 * 9.0 / 40.0).abs() < 0.02, "{heights:?}");
        }
    }

    #[test]
    fn edges_doors_and_low_ceilings() {
        // it stands on an edge with its middle over it, and falls with its middle well beyond it
        for (x, stays) in [(0.0, true), (0.15, true), (0.28, false)] {
            let mut p = Place::new();
            p.solid(v(-5.0, 1.5, 0.0), v(10.0, 3.0, 10.0));
            let hero = p.hero;
            p.s.get_mut(hero).unwrap().position = v(x, 3.9, 0.0);
            p.walk(Vec3::ZERO, 1.5);
            assert_eq!(p.at(hero).y > 3.5, stays, "{x} beyond the edge: {}", p.at(hero));
        }
        // a door a finger wider and taller than itself
        for (wide, tall, passes) in [(0.62, 1.82, true), (0.62, 1.6, false), (0.5, 2.5, false)] {
            let mut p = Place::new();
            for side in [-1.0, 1.0] {
                p.solid(v(2.0, 1.5, side * (2.0 + wide * 0.5)), v(0.3, 3.0, 4.0));
            }
            p.solid(v(2.0, tall + 1.0, 0.0), v(0.3, 2.0, 4.0));
            p.walk(v(3.0, 0.0, 0.0), 1.5);
            assert_eq!(p.at(p.hero).x > 4.0, passes, "a door {wide} wide and {tall} tall: {}", p.at(p.hero));
        }
    }

    #[test]
    fn what_is_wider_than_tall_stands_on_the_ground() {
        for size in [v(1.6, 0.5, 1.6), v(1.3, 1.2, 1.3), v(0.3, 0.3, 0.3), v(0.6, 1.8, 0.6)] {
            let mut p = Place::new();
            let id = p.someone(v(5.0, size.y * 0.5 + 0.3, 0.0), size);
            for _ in 0..60 {
                p.step();
            }
            assert!((p.at(id).y - size.y * 0.5).abs() < 3e-3 && p.physics(id).grounded, "{size}: {}", p.at(id));
        }
    }

    #[test]
    fn a_wall_that_comes_pushes_it_smoothly() {
        let mut p = Place::new();
        let wall = p.solid(v(-1.0, 1.0, 0.0), v(1.0, 2.0, 6.0));
        p.walk(Vec3::ZERO, 0.2);
        let mut steps = vec![];
        for _ in 0..120 {
            let before = p.at(p.hero).x;
            p.s.get_mut(wall).unwrap().position.x += 0.5 * p.dt;
            p.walk(Vec3::ZERO, p.dt);
            steps.push(p.at(p.hero).x - before);
        }
        // (the wall is at 0 - 0.5 + 0.5 = 0 and the hero 0.3 from it)
        assert!((p.at(p.hero).x - 0.8).abs() < 0.03, "{}", p.at(p.hero));
        let last = &steps[60..];
        assert!(last.iter().all(|s| *s < 0.012), "no jumps: {last:?}");
    }
}
