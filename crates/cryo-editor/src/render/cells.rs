//! Which lamps reach each part of what is seen, and which decals are on it. The view is cut into
//! cells, by where things are on the screen and by how far away they are, and each cell gets the
//! list of the lamps and the one of the decals that may reach what is in it. A pixel only looks at
//! the ones of its cell, however many there are in the view.

use super::RenderFrame;
use glam::{Vec3, Vec4};

/// Cells across the screen, up it, and away from the camera (the shaders know them too).
const ACROSS: usize = 16;
const UP: usize = 9;
const AWAY: usize = 24;
/// In perspective, everything nearer than this is in the first cell.
const FIRST: f32 = 1.0;

/// How the view was cut.
#[derive(Debug, PartialEq)]
pub struct Cells {
    /// How far ahead of the camera a point is: a plane.
    pub ahead: Vec4,
    /// Whether cells get longer with the distance (1) or not (0), where the second one (or the
    /// first) begins, and how many there are for each time that the distance doubles (or metre).
    pub cuts: Vec3,
    /// Where the cells of the lamps and the ones of the decals begin in the lists of the frame. In
    /// each one, the lower 24 bits are where what it has is listed, and the others how much there is.
    pub first: [usize; 2],
}

/// The cells of a frame, written at the end of `lists` with what is in each one: the place of each
/// lamp and how far it reaches, and the same for the decals. When a cell has too many, the first
/// ones of each kind win.
pub fn cut(f: &RenderFrame, kinds: [&[(Vec3, f32)]; 2], lists: &mut Vec<u32>) -> Cells {
    // as the camera sees them: right, up, ahead
    let seen = |(p, r): &(Vec3, f32)| {
        let p = f.view.transform_point3(*p);
        // (a hair larger: the shaders do these sums with a little less care)
        (Vec3::new(p.x, p.y, -p.z), r * 1.001 + 0.001)
    };
    let kinds = kinds.map(|balls| balls.iter().map(seen).collect::<Vec<_>>());
    let far = kinds.iter().flatten().map(|(p, r)| p.z + r).fold(f32::MIN, f32::max);
    let cuts = if f.flat() {
        let near = kinds.iter().flatten().map(|(p, r)| p.z - r).fold(f32::MAX, f32::min);
        Vec3::new(0.0, near.min(far), AWAY as f32 / (far - near).max(0.001))
    } else {
        Vec3::new(1.0, FIRST, (AWAY - 1) as f32 / (far.max(FIRST * 2.0) / FIRST).log2())
    };
    Cells { ahead: -f.view.row(2), cuts, first: kinds.map(|balls| share_out(f, cuts, &balls, lists)) }
}

/// Lists which spheres (as the camera sees them) reach each cell; returns where the cells begin.
fn share_out(f: &RenderFrame, cuts: Vec3, balls: &[(Vec3, f32)], lists: &mut Vec<u32>) -> usize {
    let flat = f.flat();
    // in which cell something at this distance is, and between which distances a cell is
    let cell = |d: f32| {
        let at = if flat {
            (d - cuts.y) * cuts.z
        } else if d > FIRST {
            (d / FIRST).log2() * cuts.z + 1.0
        } else {
            0.0
        };
        (at.max(0.0) as usize).min(AWAY - 1)
    };
    let edge = |i: usize| match (flat, i) {
        (true, _) => cuts.y + i as f32 / cuts.z,
        (false, 0) => 0.0,
        (false, _) => FIRST * ((i - 1) as f32 / cuts.z).exp2(),
    };

    // the rectangle that each one takes at each distance
    let mut boxes: Vec<(u32, usize, [usize; 4])> = vec![];
    let mut counts = vec![0u32; ACROSS * UP * AWAY];
    for (ball, (p, r)) in balls.iter().enumerate() {
        if !flat && p.z + r <= 0.0 {
            continue;
        }
        for i in cell(p.z - r)..=cell(p.z + r) {
            let (near, end) = ((edge(i) * 0.999).max(p.z - r), (edge(i + 1) * 1.001).min(p.z + r));
            // a sphere is thinner away from its middle
            let off = (near - p.z).max(p.z - end).max(0.0);
            let r = (r * r - off * off).max(0.0).sqrt();
            // from one edge to the other of the screen: -1 to 1
            let span = |at: f32, open: f32, cells: usize| {
                let (low, high) = ((at - r) * open, (at + r) * open);
                let (low, high) = if flat {
                    (low, high)
                } else {
                    let (near, end) = (near.max(0.001), end.max(0.001));
                    (low / if low < 0.0 { near } else { end }, high / if high > 0.0 { near } else { end })
                };
                let place = |v: f32| ((v * 0.5 + 0.5) * cells as f32).clamp(0.0, cells as f32 - 1.0) as usize;
                (low <= 1.0 && high >= -1.0).then(|| (place(low - 0.001), place(high + 0.001)))
            };
            let (Some((x0, x1)), Some((y0, y1))) = (span(p.x, f.proj.x_axis.x, ACROSS), span(p.y, f.proj.y_axis.y, UP)) else { continue };
            boxes.push((ball as u32, i, [x0, x1, y0, y1]));
            for y in y0..=y1 {
                let row = (i * UP + y) * ACROSS;
                counts[row + x0..=row + x1].iter_mut().for_each(|c| *c += 1);
            }
        }
    }

    let first = lists.len();
    let mut end = first + counts.len();
    // where the next one of each cell goes
    let mut next = vec![];
    for count in &counts {
        let count = (*count).min(255);
        lists.push(end as u32 | count << 24);
        next.push(end);
        end += count as usize;
    }
    lists.resize(end, 0);
    for (ball, i, [x0, x1, y0, y1]) in boxes {
        for y in y0..=y1 {
            let row = (i * UP + y) * ACROSS;
            for c in row + x0..=row + x1 {
                let cell = lists[first + c];
                if next[c] < first_of(cell) + (cell >> 24) as usize {
                    lists[next[c]] = ball;
                    next[c] += 1;
                }
            }
        }
    }
    first
}

/// Where what is in a cell is listed.
fn first_of(cell: u32) -> usize {
    (cell & 0xFF_FFFF) as usize
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets::Assets;
    use crate::render::{look_to, ortho};
    use crate::scene::Scene;
    use crate::viewport::perspective;

    /// The lamps (0) or the decals (1) of the cell where a point is, found the way the shaders do.
    fn found_at(f: &RenderFrame, cells: &Cells, kind: usize, lists: &[u32], p: Vec3) -> Vec<u32> {
        let clip = f.proj * f.view * p.extend(1.0);
        let (x, y) = (clip.x / clip.w * 0.5 + 0.5, clip.y / clip.w * 0.5 + 0.5);
        let d = cells.ahead.dot(p.extend(1.0));
        let cuts = cells.cuts;
        let away = if cuts.x < 0.5 {
            (d - cuts.y) * cuts.z
        } else if d > cuts.y {
            (d / cuts.y).log2() * cuts.z + 1.0
        } else {
            0.0
        };
        if away < 0.0 || away >= AWAY as f32 {
            return vec![];
        }
        let at = (away as usize * UP + ((y * UP as f32) as usize).min(UP - 1)) * ACROSS + ((x * ACROSS as f32) as usize).min(ACROSS - 1);
        let cell = lists[cells.first[kind] + at];
        lists[first_of(cell)..][..(cell >> 24) as usize].to_vec()
    }

    #[test]
    fn a_point_finds_every_lamp_that_reaches_it_and_few_others() {
        let number = |i: usize, k: f64| ((i as f64 * k + 0.5).fract()) as f32;
        let place = |i: usize, size: f32| (Vec3::new(number(i, 0.7548777), number(i, 0.5698403), number(i, 0.3247180)) - 0.5) * size;
        for (fov, aspect, flat) in [(60.0, 1.77, false), (100.0, 0.6, false), (15.0, 2.4, false), (60.0, 1.5, true)] {
            let proj = if flat { ortho(30.0, 20.0, -2000.0, 2000.0) } else { perspective(f32::to_radians(fov), aspect, 0.1, 500.0) };
            let eye = Vec3::new(3.0, 2.0, 40.0);
            let f = RenderFrame::from_scene(&Scene::empty(), &mut Assets::new(std::env::temp_dir()), look_to(eye, -eye, Vec3::Y), proj, &[]);
            let lamps: Vec<(Vec3, f32)> = (0..100).map(|i| (place(i, 90.0), 2.0 + number(i, 0.8191725) * 9.0)).collect();
            // (a few decals too, that go with other cells)
            let decals: Vec<(Vec3, f32)> = (0..20).map(|i| (place(i + 100, 90.0), 0.5)).collect();
            let mut lists = vec![7; 13];
            let cells = cut(&f, [&lamps, &decals], &mut lists);
            assert_eq!((cells.first[0], &lists[..13]), (13, &[7; 13][..]));
            for (i, (at, _)) in decals.iter().enumerate() {
                let clip = f.proj * f.view * at.extend(1.0);
                if clip.w > 0.0 && clip.x.abs() < clip.w && clip.y.abs() < clip.w {
                    assert!(found_at(&f, &cells, 1, &lists, *at).contains(&(i as u32)), "decal {i} at {at}");
                }
            }
            let (mut points, mut listed, mut needed) = (0, 0, 0);
            for i in 0..20_000 {
                let p = place(i, 110.0);
                let clip = f.proj * f.view * p.extend(1.0);
                if clip.w <= 0.0 || clip.x.abs() > clip.w || clip.y.abs() > clip.w {
                    continue;
                }
                let found = found_at(&f, &cells, 0, &lists, p);
                for (i, (at, reach)) in lamps.iter().enumerate() {
                    if at.distance(p) < *reach {
                        needed += 1;
                        assert!(found.contains(&(i as u32)), "lamp {i} at {at} reaches {p}, {reach} m around");
                    }
                }
                points += 1;
                listed += found.len();
            }
            assert!(points > 500 && needed > 100, "{points} {needed}");
            let most = if fov < 20.0 || flat { 5.0 } else { 4.0 };
            assert!((listed as f32) < (needed + points) as f32 * most, "{listed} listed, {needed} needed by {points} points");
        }
    }

    #[test]
    fn a_view_without_lamps_has_empty_cells() {
        let view = look_to(Vec3::ZERO, Vec3::X, Vec3::Y);
        let f = RenderFrame::from_scene(&Scene::empty(), &mut Assets::new(std::env::temp_dir()), view, perspective(1.0, 1.0, 0.1, 100.0), &[]);
        let mut lists = vec![];
        let cells = cut(&f, [&[], &[]], &mut lists);
        assert!(lists.iter().all(|c| c >> 24 == 0) && cells.cuts.is_finite());
        // more lamps in the same place than a cell can list
        let cells = cut(&f, [&[(Vec3::X * 5.0, 3.0); 300], &[]], &mut lists);
        assert_eq!(found_at(&f, &cells, 0, &lists, Vec3::X * 5.0), (0..255).collect::<Vec<u32>>());
        assert!(found_at(&f, &cells, 0, &lists, Vec3::X * 50.0).is_empty());
        assert!(found_at(&f, &cells, 1, &lists, Vec3::X * 5.0).is_empty());
    }
}
