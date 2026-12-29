//! Ready pictures for the ground of a terrain, painted by the engine: they need no file, and each
//! one goes on past its edges without a seam.

use crate::assets::TextureData;
use crate::decal::speck;
use glam::{IVec2, Vec2, Vec3};

pub const READY: &[&str] = &["grass", "dirt", "sand", "rock", "gravel", "snow"];

/// The name of a ready ground for people.
pub fn ready_name(ground: &str) -> String {
    match ground {
        "grass" => tr!("Grass", "Grama"),
        "dirt" => tr!("Dirt", "Terra"),
        "sand" => tr!("Sand", "Areia"),
        "rock" => tr!("Rock", "Rocha"),
        "gravel" => tr!("Gravel", "Cascalho"),
        "snow" => tr!("Snow", "Neve"),
        other => other.to_string(),
    }
}

/// How many pixels a side the pictures have.
const SIDE: usize = 512;

/// A point of the ground: its colour, and how high it is (1 = as much as a stone).
#[derive(Clone, Copy)]
struct Dot {
    color: Vec3,
    height: f32,
}

/// Paints a ready ground and its relief.
pub fn paint(name: &str) -> Option<(TextureData, TextureData)> {
    let each = |dot: fn(Vec2) -> Dot| (0..SIDE * SIDE).map(|i| dot(Vec2::new((i % SIDE) as f32, (i / SIDE) as f32) / SIDE as f32)).collect::<Vec<Dot>>();
    let dots = match name {
        "grass" => grass(),
        "dirt" => each(dirt),
        "sand" => each(sand),
        "rock" => each(rock),
        "gravel" => each(gravel),
        "snow" => each(snow),
        _ => return None,
    };
    let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    let picture = dots.iter().flat_map(|d| [byte(d.color.x), byte(d.color.y), byte(d.color.z), 255]).collect();
    let high = |x: usize, y: usize| dots[y % SIDE * SIDE + x % SIDE].height;
    let relief = (0..SIDE * SIDE).flat_map(|i| {
        let (x, y) = (i % SIDE, i / SIDE);
        // (the rows go down)
        let n = Vec3::new(high(x + SIDE - 1, y) - high(x + 1, y), high(x, y + 1) - high(x, y + SIDE - 1), 0.45).normalize() * 0.5 + 0.5;
        [byte(n.x), byte(n.y), byte(n.z), 255]
    });
    let side = SIDE as u32;
    let relief = TextureData::new(side, side, relief.collect());
    Some((TextureData::new(side, side, picture), relief))
}

/// A soft number from 0 to 1 that repeats after `times` steps.
fn noise(p: Vec2, times: i32, seed: u32) -> f32 {
    let p = p * times as f32;
    let (cell, f) = (p.floor().as_ivec2(), p - p.floor());
    let f = f * f * (3.0 - 2.0 * f);
    let at = |x: i32, y: i32| speck((cell.x + x).rem_euclid(times), (cell.y + y).rem_euclid(times), seed);
    let row = |y: i32| at(0, y) + (at(1, y) - at(0, y)) * f.x;
    row(0) + (row(1) - row(0)) * f.y
}

/// Several of them, finer and finer.
fn grain(p: Vec2, times: i32, seed: u32) -> f32 {
    (0..5).map(|k| noise(p, times << k, seed + k as u32) * 0.5f32.powi(k + 1)).sum::<f32>() / 0.96875
}

/// The nearest of many stones spread out in `times` rows: how far its middle is (1 = a row), how
/// much farther the next one is, and a number of its own.
fn stone(p: Vec2, times: i32, seed: u32) -> (f32, f32, f32) {
    let p = p * times as f32;
    let cell = p.floor().as_ivec2();
    let (mut near, mut next, mut own) = (f32::INFINITY, f32::INFINITY, 0.0);
    for i in 0..9 {
        let c = cell + IVec2::new(i % 3 - 1, i / 3 - 1);
        let w = IVec2::new(c.x.rem_euclid(times), c.y.rem_euclid(times));
        let middle = c.as_vec2() + 0.5 + (Vec2::new(speck(w.x, w.y, seed), speck(w.x, w.y, seed + 1)) - 0.5) * 0.8;
        let away = middle.distance(p);
        if away < near {
            (near, next, own) = (away, near, speck(w.x, w.y, seed + 2));
        } else {
            next = next.min(away);
        }
    }
    (near, next - near, own)
}

fn mix(a: [f32; 3], b: [f32; 3], k: f32) -> Vec3 {
    Vec3::from(a).lerp(Vec3::from(b), k.clamp(0.0, 1.0))
}

fn dirt(p: Vec2) -> Dot {
    let lumps = grain(p, 6, 11);
    let (away, _, own) = stone(p, 22, 15);
    // a few small stones, half buried
    let round = if own > 0.72 { (1.0 - away / (0.2 + 0.25 * (own - 0.72))).clamp(0.0, 1.0).sqrt() } else { 0.0 };
    let earth = mix([0.27, 0.19, 0.12], [0.50, 0.37, 0.25], lumps * 1.5 - 0.25) * (0.88 + 0.24 * noise(p, 200, 14));
    let pebble = mix([0.42, 0.37, 0.31], [0.60, 0.55, 0.47], own * 3.5 - 2.5);
    Dot { color: earth.lerp(pebble, (round * 2.0).min(1.0)), height: lumps * 0.9 + round * 0.35 + noise(p, 200, 14) * 0.06 }
}

fn sand(p: Vec2) -> Dot {
    // the wind leaves waves on it
    let bend = grain(p, 4, 21) * 5.0;
    let wave = ((p.y * 14.0 + bend) * std::f32::consts::TAU).sin() * 0.5 + 0.5;
    let grit = noise(p, 256, 22);
    let color = mix([0.72, 0.60, 0.42], [0.87, 0.77, 0.58], wave * 0.45 + grain(p, 8, 25) * 0.55) * (0.93 + 0.14 * grit);
    Dot { color, height: wave * wave * 0.32 + grit * 0.05 }
}

fn rock(p: Vec2) -> Dot {
    // layers with cracks between them
    let warp = Vec2::new(grain(p, 5, 31), grain(p, 5, 37)) * 0.10;
    let (_, edge, own) = stone(p + warp, 5, 33);
    let (_, fine, _) = stone(p + warp * 1.6, 13, 35);
    let crack = (edge * 9.0).min(1.0) * (0.75 + 0.25 * (fine * 10.0).min(1.0));
    let rough = grain(p, 10, 39);
    let color = mix([0.33, 0.32, 0.31], [0.60, 0.58, 0.55], rough * 1.2 + own * 0.35 - 0.25) * (0.45 + 0.55 * crack);
    Dot { color, height: crack * 0.75 + rough * 1.1 + own * 0.2 }
}

fn gravel(p: Vec2) -> Dot {
    let (large, small) = (stone(p, 20, 41), stone(p, 44, 45));
    let round = |s: (f32, f32, f32)| (s.1 * 3.2).min(1.0).powf(0.6);
    // the small ones fill what the large ones leave
    let (top, own, up) = if large.2 > 0.3 && round(large) > 0.35 { (round(large), large.2, 0.4) } else { (round(small) * 0.7, small.2, 0.0) };
    let color = mix([0.34, 0.33, 0.33], [0.68, 0.64, 0.59], own * 1.1) * (0.35 + 0.65 * top) * (0.9 + 0.2 * noise(p, 180, 48));
    Dot { color, height: up + top * 0.9 }
}

fn snow(p: Vec2) -> Dot {
    let soft = grain(p, 4, 51);
    let color = mix([0.80, 0.85, 0.92], [0.97, 0.98, 1.0], soft * 1.6 - 0.2) * (0.97 + 0.06 * noise(p, 256, 55));
    Dot { color, height: soft * 0.8 + noise(p, 64, 53) * 0.05 }
}

/// Many short blades, one over the other.
fn grass() -> Vec<Dot> {
    let place = |i: usize| Vec2::new((i % SIDE) as f32, (i / SIDE) as f32) / SIDE as f32;
    let soil = |p: Vec2| Dot { color: mix([0.10, 0.12, 0.05], [0.18, 0.21, 0.08], grain(p, 12, 61)), height: 0.0 };
    let mut dots: Vec<Dot> = (0..SIDE * SIDE).map(|i| soil(place(i))).collect();
    let blades = 15_000;
    for i in 0..blades {
        let r = |k: u32| speck(i, 7, 70 + k);
        let from = Vec2::new(r(0), r(1)) * SIDE as f32;
        let turn = r(2) * std::f32::consts::TAU;
        let (long, bend) = (10.0 + 18.0 * r(3), (r(4) - 0.5) * 1.6);
        let over = i as f32 / blades as f32;
        // patches of other greens, and some dry blades
        let patch = grain(from / SIDE as f32, 4, 77);
        let green = mix([0.17, 0.27, 0.08], [0.40, 0.50, 0.17], patch * 0.9 + r(5) * 0.45 - 0.15).lerp(Vec3::new(0.55, 0.50, 0.26), if r(6) > 0.93 { 0.7 } else { 0.0 });
        let mut at = from;
        for step in 0..long as usize {
            let along = step as f32 / long;
            let way = Vec2::from_angle(turn + bend * along);
            let wide = (1.6 * (1.0 - along * along)).max(0.6);
            for side in [-0.5, 0.0, 0.5] {
                let p = (at + way.perp() * side * wide).round().as_ivec2().rem_euclid(IVec2::splat(SIDE as i32));
                let light = 0.62 + 0.45 * over + 0.15 * along - 0.08 * side.abs();
                dots[p.y as usize * SIDE + p.x as usize] = Dot { color: green * light, height: over * 0.55 + 0.25 * (along * std::f32::consts::PI).sin() - 0.12 * side.abs() };
            }
            at += way;
        }
    }
    dots
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ready_grounds_have_no_seams() {
        for name in READY {
            let (t, relief) = paint(name).unwrap();
            assert_eq!((t.width, t.height, relief.width), (SIDE as u32, SIDE as u32, SIDE as u32));
            let light = |x: usize, y: usize| t.rgba[(y * SIDE + x) * 4..][..3].iter().map(|v| *v as f32).sum::<f32>() / 3.0;
            // from the last column to the first one there is no more of a step than between any two
            let step = |x: usize| (0..SIDE).map(|y| (light(x, y) - light((x + 1) % SIDE, y)).abs()).sum::<f32>() / SIDE as f32;
            let down = |y: usize| (0..SIDE).map(|x| (light(x, y) - light(x, (y + 1) % SIDE)).abs()).sum::<f32>() / SIDE as f32;
            let usual = |step: &dyn Fn(usize) -> f32| (0..SIDE - 1).step_by(7).map(step).fold(0.0, f32::max);
            assert!(step(SIDE - 1) <= usual(&step) * 1.3, "{name}: {} and {}", step(SIDE - 1), usual(&step));
            assert!(down(SIDE - 1) <= usual(&down) * 1.3, "{name}: {} and {}", down(SIDE - 1), usual(&down));
        }
        assert!(paint("lava").is_none());
    }
}
