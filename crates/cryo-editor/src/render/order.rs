//! The order in which see-through things are drawn: what is behind first, to show through what is
//! ahead. How far things are is not enough to tell: the middle of a long window may be farther than
//! what is behind one of its ends. So they are compared by the boxes around them: a plane between
//! two boxes tells which of them may hide the other.

use glam::{Mat4, Vec2, Vec3, Vec4};
use std::ops::Range;

/// A box around something, turned like it.
pub struct Block {
    middle: Vec3,
    /// From the middle to three of its faces, along its sides.
    sides: [Vec3; 3],
    /// Where these faces look, with length 1, and how far they are from the middle.
    faces: [(Vec3, f32); 3],
    /// What it takes of the picture, from -1 to 1: the lowest corner and the highest.
    seen: [Vec2; 2],
    /// So thin that it has no inside.
    flat: bool,
}

/// Where something is in relation to something else, for who looks at both.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Place {
    Behind,
    Ahead,
    Inside,
    Around,
    /// Neither hides the other.
    Apart,
}

/// What to draw, one step after the other.
#[derive(Clone, PartialEq, Debug)]
pub enum Step {
    /// The faces of a block that look away from the eye, and the ones that look at it.
    Backs(usize),
    Fronts(usize),
    /// All of them at once: it is flat.
    Whole(usize),
    /// Some dots, from one place to another of their order.
    Dots(Range<usize>),
}

/// The eye of a view: its place and a 1, or what is towards it and a 0 if it is infinitely far (in
/// views without perspective).
pub fn eye(view: &Mat4, flat: bool) -> Vec4 {
    let inv = view.inverse();
    if flat {
        inv.z_axis
    } else {
        inv.w_axis
    }
}

/// A number that grows with the distance.
fn away(p: Vec3, eye: Vec4) -> f32 {
    if eye.w > 0.0 {
        p.distance_squared(eye.truncate())
    } else {
        -p.dot(eye.truncate())
    }
}

impl Block {
    /// The box from `low` to `high`, in the space of `model`.
    pub fn new(model: &Mat4, [low, high]: [Vec3; 2], view_proj: &Mat4) -> Block {
        let half = (high - low) * 0.5;
        let ways = [model.x_axis, model.y_axis, model.z_axis].map(|a| a.truncate());
        let sides = [ways[0] * half.x, ways[1] * half.y, ways[2] * half.z];
        let faces = [0, 1, 2].map(|i| {
            let n = ways[(i + 1) % 3].cross(ways[(i + 2) % 3]).normalize_or_zero();
            (n, n.dot(sides[i]).abs())
        });
        let middle = model.transform_point3((low + high) * 0.5);
        let size = sides.iter().map(|s| s.length()).fold(0.0, f32::max);
        let flat = faces.iter().any(|(_, reach)| *reach < size * 1e-4);
        let mut seen = [Vec2::INFINITY, Vec2::NEG_INFINITY];
        for i in 0..8 {
            let sign = |bit: usize| if i >> bit & 1 == 0 { 1.0 } else { -1.0 };
            let corner = middle + sides[0] * sign(0) + sides[1] * sign(1) + sides[2] * sign(2);
            let clip = *view_proj * corner.extend(1.0);
            if clip.w < 1e-4 {
                // beside the eye or behind it: it may take the whole picture
                seen = [Vec2::NEG_INFINITY, Vec2::INFINITY];
                break;
            }
            let at = Vec2::new(clip.x, clip.y) / clip.w;
            seen = [seen[0].min(at), seen[1].max(at)];
        }
        Block { middle, sides, faces, seen, flat }
    }

    /// How far it goes along a direction, from its middle.
    fn reach(&self, n: Vec3) -> f32 {
        self.sides.iter().map(|s| s.dot(n).abs()).sum()
    }

    /// Where a dot is, in relation to this.
    fn place(&self, dot: Vec3, eye: Vec4) -> Place {
        let mut inside = true;
        for (n, reach) in self.faces {
            let along = (dot - self.middle).dot(n);
            if along.abs() > reach {
                // the dot is out, past this face: this can only hide it from the other side
                let n = n * along.signum();
                if eye.truncate().dot(n) - (self.middle.dot(n) + reach) * eye.w > 0.0 {
                    return Place::Ahead;
                }
                inside = false;
            }
        }
        if inside {
            Place::Inside
        } else {
            Place::Behind
        }
    }
}

fn overlap(a: &[Vec2; 2], b: &[Vec2; 2]) -> bool {
    a[0].cmple(b[1]).all() && b[0].cmple(a[1]).all()
}

/// Where `a` is in relation to `b`.
fn compare(a: &Block, b: &Block, eye: Vec4) -> Place {
    if !overlap(&a.seen, &b.seen) {
        return Place::Apart;
    }
    let between = b.middle - a.middle;
    // until a plane between them says otherwise
    let (mut a_hides, mut b_hides, mut split) = (true, true, false);
    let (mut inside, mut around) = (true, true);
    for (i, (n, _)) in a.faces.iter().chain(&b.faces).enumerate() {
        let (ra, rb) = (a.reach(*n), b.reach(*n));
        let gap = between.dot(*n).abs();
        // (things that touch may be a little into each other)
        let touch = 1e-4 + ra.min(rb) * 0.02;
        if i < 3 {
            around &= gap + rb <= ra + touch;
        } else {
            inside &= gap + ra <= rb + touch;
        }
        if gap >= ra + rb - touch {
            split = true;
            let n = *n * between.dot(*n).signum();
            let side = |edge: f32| eye.truncate().dot(n) - edge * eye.w;
            a_hides &= side(a.middle.dot(n) + ra) < 0.0;
            b_hides &= side(b.middle.dot(n) - rb) > 0.0;
        }
    }
    match (split, a_hides, b_hides) {
        (true, false, false) => Place::Apart,
        (true, true, false) => Place::Ahead,
        (true, false, true) => Place::Behind,
        _ if inside && !around => Place::Inside,
        _ if around && !inside => Place::Around,
        _ if away(a.middle, eye) < away(b.middle, eye) => Place::Ahead,
        _ => Place::Behind,
    }
}

/// The order of the steps `2 * i` (backs) and `2 * i + 1` (fronts) of each block.
fn sort(blocks: &[Block], eye: Vec4) -> Vec<usize> {
    let mut later: Vec<Vec<usize>> = vec![vec![]; blocks.len() * 2];
    let mut waits = vec![0i32; blocks.len() * 2];
    let mut first = |a: usize, then: usize| {
        later[a].push(then);
        waits[then] += 1;
    };
    for (a, block) in blocks.iter().enumerate() {
        first(a * 2, a * 2 + 1);
        for (b, other) in blocks[..a].iter().enumerate() {
            match compare(block, other, eye) {
                Place::Behind => first(a * 2 + 1, b * 2),
                Place::Ahead => first(b * 2 + 1, a * 2),
                Place::Inside => {
                    first(b * 2, a * 2);
                    first(a * 2 + 1, b * 2 + 1);
                }
                Place::Around => {
                    first(a * 2, b * 2);
                    first(b * 2 + 1, a * 2 + 1);
                }
                Place::Apart => {}
            }
        }
    }
    // the farthest first, among those that wait for no other
    let far: Vec<f32> = blocks.iter().map(|b| away(b.middle, eye)).collect();
    let mut left: Vec<usize> = (0..blocks.len() * 2).collect();
    left.sort_by(|a, b| far[b / 2].total_cmp(&far[a / 2]).then(a.cmp(b)));
    let mut order = vec![];
    while !left.is_empty() {
        // (each may hide the next in a circle: no order is right, then)
        let step = left.remove(left.iter().position(|i| waits[*i] <= 0).unwrap_or(0));
        later[step].iter().for_each(|i| waits[*i] -= 1);
        order.push(step);
    }
    order
}

/// What to draw, from what is behind to what is ahead, and the order of the dots, without the ones
/// out of the picture. Each dot is a place and how far it goes around it.
pub fn far_to_near(blocks: &[Block], dots: &[(Vec3, f32)], eye: Vec4, view_proj: &Mat4) -> (Vec<Step>, Vec<u32>) {
    // the dots in the picture, and what they take of it
    let wide = Vec2::new(view_proj.row(0).truncate().length(), view_proj.row(1).truncate().length());
    let mut left: Vec<(f32, u32, [Vec2; 2])> = vec![];
    for (i, (p, size)) in dots.iter().enumerate() {
        let clip = *view_proj * p.extend(1.0);
        if clip.w < -size {
            continue;
        }
        let w = clip.w.max(1e-3);
        let (at, half) = (Vec2::new(clip.x, clip.y) / w, wide * *size / w);
        let seen = [at - half, at + half];
        if overlap(&seen, &[Vec2::NEG_ONE, Vec2::ONE]) {
            left.push((away(*p, eye), i as u32, seen));
        }
    }
    left.sort_by(|a, b| b.0.total_cmp(&a.0));

    let (mut steps, mut order) = (vec![], Vec::with_capacity(left.len()));
    let mut places = vec![];
    for step in sort(blocks, eye) {
        let (block, fronts) = (&blocks[step / 2], step % 2 == 1);
        if block.flat && !fronts {
            continue;
        }
        places.clear();
        places.extend(left.iter().map(|(_, i, seen)| {
            let place = if overlap(seen, &block.seen) { block.place(dots[*i as usize].0, eye) } else { Place::Apart };
            match place {
                // between the backs and the fronts
                Place::Inside if fronts => Place::Behind,
                Place::Inside => Place::Ahead,
                other => other,
            }
        }));
        // all the dots up to the last one behind this, but for the ones ahead of it
        let last = places.iter().rposition(|p| *p == Place::Behind).map_or(0, |i| i + 1);
        let start = order.len();
        let mut at = 0;
        left.retain(|(_, i, _)| {
            let now = at < last && places[at] != Place::Ahead;
            at += 1;
            if now {
                order.push(*i);
            }
            !now
        });
        if order.len() > start {
            steps.push(Step::Dots(start..order.len()));
        }
        steps.push(match (block.flat, fronts) {
            (true, _) => Step::Whole(step / 2),
            (_, true) => Step::Fronts(step / 2),
            _ => Step::Backs(step / 2),
        });
    }
    if !left.is_empty() {
        steps.push(Step::Dots(order.len()..order.len() + left.len()));
        order.extend(left.iter().map(|l| l.1));
    }
    (steps, order)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::{look_to, ortho};
    use crate::viewport::perspective;
    use glam::Quat;

    struct Look {
        eye: Vec4,
        view_proj: Mat4,
    }

    fn from(eye_at: Vec3, target: Vec3) -> Look {
        let view = look_to(eye_at, target - eye_at, Vec3::Y);
        Look { eye: eye(&view, false), view_proj: perspective(1.5, 1.5, 0.1, 500.0) * view }
    }

    fn block(look: &Look, at: Vec3, half: Vec3, turn: Quat) -> Block {
        Block::new(&Mat4::from_rotation_translation(turn, at), [-half, half], &look.view_proj)
    }

    fn fronts(steps: &[Step]) -> Vec<usize> {
        steps.iter().filter_map(|s| if let Step::Fronts(i) | Step::Whole(i) = s { Some(*i) } else { None }).collect()
    }

    #[test]
    fn what_is_behind_a_long_pane_comes_first_from_both_sides() {
        // a pane 20 m long whose middle is far to the side, and a small one on each side of it
        let panes = |look: &Look| {
            let small = Vec3::new(0.3, 0.3, 0.0);
            [
                block(look, Vec3::new(9.0, 0.0, 0.0), Vec3::new(10.0, 1.0, 0.0), Quat::IDENTITY),
                block(look, Vec3::new(0.0, 0.0, -1.0), small, Quat::IDENTITY),
                block(look, Vec3::new(0.0, 0.0, 1.0), small, Quat::from_rotation_y(0.4)),
            ]
        };
        let look = from(Vec3::new(0.0, 0.0, 4.0), Vec3::ZERO);
        assert_eq!(far_to_near(&panes(&look), &[], look.eye, &look.view_proj).0, [Step::Whole(1), Step::Whole(0), Step::Whole(2)]);
        let look = from(Vec3::new(0.0, 0.0, -4.0), Vec3::ZERO);
        assert_eq!(far_to_near(&panes(&look), &[], look.eye, &look.view_proj).0, [Step::Whole(2), Step::Whole(0), Step::Whole(1)]);
        // and without perspective
        for (side, order) in [(1.0, [1, 0, 2]), (-1.0, [2, 0, 1])] {
            let view = look_to(Vec3::new(0.0, 0.0, side * 4.0), Vec3::Z * -side, Vec3::Y);
            let look = Look { eye: eye(&view, true), view_proj: ortho(30.0, 20.0, -2000.0, 2000.0) * view };
            assert_eq!(fronts(&far_to_near(&panes(&look), &[], look.eye, &look.view_proj).0), order);
        }
    }

    #[test]
    fn what_is_in_a_glass_box_comes_between_its_faces() {
        let look = from(Vec3::new(1.0, 2.0, 6.0), Vec3::ZERO);
        let blocks = [
            block(&look, Vec3::ZERO, Vec3::splat(1.0), Quat::from_rotation_y(0.3)),
            block(&look, Vec3::new(0.2, 0.0, 0.1), Vec3::splat(0.3), Quat::IDENTITY),
        ];
        // behind the box, in it (farther and nearer than what it holds), before it, and out of view
        let dots = [
            (Vec3::new(-0.3, -0.7, -3.0), 0.1),
            (Vec3::new(0.05, -0.2, -0.6), 0.1),
            (Vec3::new(0.3, 0.3, 0.9), 0.1),
            (Vec3::new(0.5, 1.0, 3.0), 0.1),
            (Vec3::new(0.0, 0.0, 90.0), 0.1),
            (Vec3::new(400.0, 0.0, -30.0), 0.1),
        ];
        let (steps, order) = far_to_near(&blocks, &dots, look.eye, &look.view_proj);
        assert_eq!(order, [0, 1, 2, 3]);
        let expected = [
            Step::Dots(0..1),
            Step::Backs(0),
            Step::Dots(1..2),
            Step::Backs(1),
            Step::Fronts(1),
            Step::Dots(2..3),
            Step::Fronts(0),
            Step::Dots(3..4),
        ];
        assert_eq!(steps, expected);
        // from inside the box, its fronts are of no use, but nothing is lost
        let look = from(Vec3::new(0.0, 0.0, 0.8), Vec3::ZERO);
        let blocks = [block(&look, Vec3::ZERO, Vec3::splat(1.0), Quat::IDENTITY)];
        let (steps, _) = far_to_near(&blocks, &dots, look.eye, &look.view_proj);
        assert!(steps.contains(&Step::Backs(0)) && steps.contains(&Step::Fronts(0)));
    }

    /// Where a line from the eye enters a block.
    fn hit(b: &Block, eye: Vec3, dir: Vec3) -> Option<f32> {
        let (mut enter, mut leave) = (0.0f32, f32::MAX);
        for (n, reach) in b.faces {
            let (from, speed) = ((eye - b.middle).dot(n), dir.dot(n));
            let (a, c) = ((-reach - from) / speed, (reach - from) / speed);
            (enter, leave) = (enter.max(a.min(c)), leave.min(a.max(c)));
        }
        (enter < leave).then_some(enter)
    }

    #[test]
    fn whatever_a_look_crosses_was_drawn_from_far_to_near() {
        let number = |i: usize, k: f64| ((i as f64 * k + 0.5).fract()) as f32;
        let three = |i: usize| Vec3::new(number(i, 0.7548777), number(i, 0.5698403), number(i, 0.3247180));
        for round in 0..6 {
            let eye_at = Vec3::new(0.0, 1.0, 14.0);
            let look = from(eye_at, Vec3::ZERO);
            // long and thin things all around, that do not go through one another
            let mut blocks: Vec<Block> = vec![];
            for i in 0..4000 {
                let i = i + round * 5000;
                let half = Vec3::new(2.5, 0.2 + number(i, 0.137) * 1.2, 0.02 + number(i, 0.731) * 0.3);
                let turn = three(i + 77) * 6.3;
                let b = block(&look, (three(i) - 0.5) * 12.0, half, Quat::from_euler(glam::EulerRot::YXZ, turn.x, turn.y, turn.z));
                let clear = |o: &Block| {
                    let split = |n: Vec3| (o.middle - b.middle).dot(n).abs() > o.reach(n) + b.reach(n);
                    o.faces.iter().chain(&b.faces).any(|(n, _)| split(*n))
                };
                if blocks.len() < 30 && blocks.iter().all(clear) {
                    blocks.push(b);
                }
            }
            assert!(blocks.len() > 20, "{}", blocks.len());
            let order = fronts(&far_to_near(&blocks, &[], look.eye, &look.view_proj).0);
            assert_eq!(order.len(), blocks.len());
            let mut crossed = 0;
            for i in 0..20_000 {
                let dir = Vec3::new(number(i, 0.7548777) - 0.5, number(i, 0.5698403) - 0.5, -1.0).normalize();
                let hits: Vec<f32> = order.iter().filter_map(|b| hit(&blocks[*b], eye_at, dir)).collect();
                assert!(hits.windows(2).all(|w| w[0] >= w[1]), "round {round}, look {i}: {hits:?}");
                crossed += (hits.len() > 1) as usize;
            }
            assert!(crossed > 1000, "{crossed}");
        }
    }

    #[test]
    fn a_circle_of_panes_that_hide_one_another_is_still_drawn() {
        let look = from(Vec3::new(0.0, 0.0, 10.0), Vec3::ZERO);
        // each long bar goes over the next one, like the flaps of a closed cardboard box
        let blocks: Vec<Block> = (0..4)
            .map(|i| {
                let turn = Quat::from_rotation_z(i as f32 * std::f32::consts::FRAC_PI_2);
                block(&look, turn * Vec3::new(0.5, 1.0, 0.0), Vec3::new(2.0, 0.2, 0.02), turn * Quat::from_rotation_y(0.3))
            })
            .collect();
        let mut order = fronts(&far_to_near(&blocks, &[], look.eye, &look.view_proj).0);
        order.sort();
        assert_eq!(order, [0, 1, 2, 3]);
    }
}
