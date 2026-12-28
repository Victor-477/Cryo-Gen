//! The talking face of "+ Create": a puppet made of a few surfaces. Every surface is a function of the
//! expression on the face, so a morph is only the difference between two faces.
//!
//! It is measured in heads (its radius is 1), with the face towards +Z; what is written is a model of
//! a metre and a half that looks to the front, as the engine has it (-Z).

use crate::anim::{Action, Clip as Scene, Marker, Property};
use crate::made::File;
use glam::{Quat, Vec3};
use serde_json::{json, Value};
use std::f32::consts::{FRAC_PI_2, PI, TAU};

/// Its expressions: the morphs of the model.
pub const MORPHS: [&str; 8] = ["Open", "Wide", "Round", "Smile", "Sad", "Blink", "Surprise", "Angry"];

/// How much there is of each one, in that order.
type Look = [f32; MORPHS.len()];
const REST: Look = [0.0; MORPHS.len()];

/// Metres in the radius of the head.
const SIZE: f32 = 0.45;
/// Where the head turns.
const NECK: Vec3 = Vec3::new(0.0, -0.85, -0.1);
/// From the middle of the head to the floor.
const FLOOR: f32 = 2.32;
/// The middle of the eye of a side (-1 or 1), and the radius of both.
const EYE: Vec3 = Vec3::new(0.35, 0.27, 0.72);
const EYE_SIZE: f32 = 0.27;

/// What the surfaces are made of: name, colour and roughness.
const STUFF: [(&str, [u8; 3], f32); 10] = [
    ("Skin", [232, 150, 92], 0.75),
    ("Lips", [186, 74, 62], 0.5),
    ("Mouth", [70, 16, 24], 0.9),
    ("Teeth", [246, 242, 230], 0.35),
    ("Tongue", [214, 92, 100], 0.5),
    ("Hair", [70, 48, 112], 0.85),
    ("Shirt", [44, 96, 128], 0.9),
    ("White", [250, 250, 250], 0.2),
    ("Iris", [58, 140, 92], 0.3),
    ("Pupil", [12, 12, 16], 0.2),
];
const SKIN: usize = 0;
const LIPS: usize = 1;
const MOUTH: usize = 2;
const TEETH: usize = 3;
const TONGUE: usize = 4;
const HAIR: usize = 5;
const SHIRT: usize = 6;
const WHITE: usize = 7;
const IRIS: usize = 8;
const PUPIL: usize = 9;

/// Surfaces that go together: where their corners are at rest and with each expression, and the
/// triangles between them, each one with what it is made of.
#[derive(Default)]
struct Body {
    places: [Vec<Vec3>; 1 + MORPHS.len()],
    faces: Vec<(usize, [usize; 3])>,
}

impl Body {
    /// Adds a surface made of rows of corners. In a `round` one the last corner of a row meets the
    /// first. It looks away from `inside`. `stuff` tells what is between a row and the next.
    fn add(&mut self, (rows, cols, round): (usize, usize, bool), inside: Vec3, stuff: impl Fn(usize) -> usize, at: impl Fn(&Look, usize, usize) -> Vec3) {
        let first = self.places[0].len();
        for (k, places) in self.places.iter_mut().enumerate() {
            let look: Look = std::array::from_fn(|i| if i + 1 == k { 1.0 } else { 0.0 });
            places.extend((0..rows * cols).map(|i| at(&look, i / cols, i % cols)));
        }
        let rest = &self.places[0];
        let mut faces: Vec<(usize, [usize; 3])> = vec![];
        for r in 0..rows - 1 {
            for c in 0..if round { cols } else { cols - 1 } {
                let [a, b, d, e] = [(r, c), (r, c + 1), (r + 1, c), (r + 1, c + 1)].map(|(r, c)| first + r * cols + c % cols);
                faces.extend([(stuff(r), [a, b, e]), (stuff(r), [a, e, d])]);
            }
        }
        let away = |f: &[usize; 3]| (rest[f[1]] - rest[f[0]]).cross(rest[f[2]] - rest[f[0]]).dot(rest[f[0]] - inside);
        if faces.iter().map(|(_, f)| away(f)).sum::<f32>() < 0.0 {
            faces.iter_mut().for_each(|(_, f)| f.swap(1, 2));
        }
        self.faces.extend(faces);
    }

    /// Something round, stretched to these radii.
    fn ball(&mut self, stuff: usize, middle: Vec3, radii: Vec3, (rows, cols): (usize, usize), moved: impl Fn(&Look, Vec3) -> Vec3) {
        self.add((rows, cols, true), middle, |_| stuff, |look, r, c| {
            let (up, around) = (PI * (r as f32 / (rows - 1) as f32 - 0.5), TAU * c as f32 / cols as f32);
            moved(look, middle + radii * Vec3::new(up.cos() * around.cos(), up.sin(), up.cos() * around.sin()))
        });
    }

    /// Where the surface looks at each corner, with each expression.
    fn normals(&self, places: &[Vec3]) -> Vec<Vec3> {
        let mut out = vec![Vec3::ZERO; places.len()];
        for (_, f) in &self.faces {
            let n = (places[f[1]] - places[f[0]]).cross(places[f[2]] - places[f[0]]);
            f.iter().for_each(|i| out[*i] += n);
        }
        // (the corners at a tip have only slivers around them, that look nowhere in particular)
        out.iter().map(|n| n.normalize_or(Vec3::Y)).collect()
    }

    /// The mesh for the file, around `middle`: a primitive for each thing it is made of.
    fn mesh(&self, f: &mut File, name: &str, middle: Vec3) -> Value {
        // (it turns to the front of the engine)
        let front = |v: Vec3| Vec3::new(-v.x, v.y, -v.z);
        let normals: Vec<Vec<Vec3>> = self.places.iter().map(|p| self.normals(p)).collect();
        let moves = (1..self.places.len()).any(|k| self.places[k] != self.places[0]);
        let mut primitives = vec![];
        for stuff in 0..STUFF.len() {
            let mut corners: Vec<usize> = self.faces.iter().filter(|(s, _)| *s == stuff).flat_map(|(_, f)| *f).collect();
            let faces = corners.clone();
            corners.sort();
            corners.dedup();
            if corners.is_empty() {
                continue;
            }
            let indices: Vec<u16> = faces.iter().map(|i| corners.binary_search(i).unwrap_or(0) as u16).collect();
            let at: Vec<[f32; 3]> = corners.iter().map(|i| (front(self.places[0][*i] - middle) * SIZE).to_array()).collect();
            let toward: Vec<[f32; 3]> = corners.iter().map(|i| front(normals[0][*i]).to_array()).collect();
            let mut primitive = json!({
                "attributes": {"POSITION": f.places(&at), "NORMAL": f.decimals("VEC3", &toward.concat())},
                "indices": f.wholes("SCALAR", &indices), "material": stuff,
            });
            if moves {
                let targets = (1..self.places.len()).map(|k| {
                    let by = |all: &[Vec<Vec3>], scale: f32| corners.iter().map(|i| front(all[k][*i] - all[0][*i]) * scale).collect::<Vec<_>>();
                    json!({"POSITION": f.moves(&by(&self.places, SIZE)), "NORMAL": f.moves(&by(&normals, 1.0))})
                });
                primitive["targets"] = targets.collect();
            }
            primitives.push(primitive);
        }
        let mut mesh = json!({"name": name, "primitives": primitives});
        if moves {
            mesh["extras"] = json!({"targetNames": MORPHS});
        }
        mesh
    }
}

/// From 0 to 1 while `x` goes from `a` to `b`, slowly at both ends.
fn smooth(a: f32, b: f32, x: f32) -> f32 {
    let k = ((x - a) / (b - a)).clamp(0.0, 1.0);
    k * k * (3.0 - 2.0 * k)
}

fn mix(a: f32, b: f32, k: f32) -> f32 {
    a + (b - a) * k
}

/// The surface of the head in a direction from its middle: a little tall, and narrower at the chin.
fn skull(toward: Vec3) -> Vec3 {
    let low = smooth(0.1, 1.0, -toward.y);
    toward * Vec3::new(0.94 * (1.0 - 0.2 * low), 1.06, 0.96)
}

// ----------------------------------------------------------------------
// The mouth, and the head around it
// ----------------------------------------------------------------------

/// How far from the line between them the lips go, as an angle.
const LIP: f32 = 0.14;
/// Half the width of the mouth at rest.
const WIDTH: f32 = 0.37;

/// What an expression does to the mouth.
struct Mouth {
    width: f32,
    /// How far each lip leaves the other.
    up: f32,
    down: f32,
    /// How much the jaw turns.
    jaw: f32,
    /// How much higher the corners are.
    corners: f32,
    /// How far the lips come forward.
    out: f32,
}

fn mouth(look: &Look) -> Mouth {
    let [open, wide, round, smile, sad, _, surprise, angry] = *look;
    Mouth {
        width: WIDTH - 0.03 * open + 0.06 * wide - 0.21 * round + 0.09 * smile - 0.16 * surprise - 0.03 * angry,
        up: 0.05 * open + 0.07 * wide + 0.06 * round + 0.05 * surprise + 0.03 * angry,
        down: 0.02 * open + 0.09 * wide + 0.06 * round + 0.05 * surprise + 0.04 * angry,
        jaw: 0.4 * open + 0.05 * wide + 0.1 * round + 0.22 * surprise,
        corners: 0.17 * smile - 0.14 * sad - 0.07 * angry,
        out: 0.1 * round + 0.05 * surprise,
    }
}

/// Turns what the jaw carries down, around the ears. `share`: how much of it goes along.
fn jaw(look: &Look, at: Vec3, share: f32) -> Vec3 {
    let ears = Vec3::new(0.0, -0.05, -0.05);
    ears + Quat::from_rotation_x(mouth(look).jaw * share) * (at - ears)
}

/// The skin at `away` from the line between the lips (0: on it; PI: the other side of the head),
/// `around` the mouth from its corner at +X, over the upper lip.
fn skin(look: &Look, away: f32, around: f32) -> Vec3 {
    let m = mouth(look);
    let (up, side) = around.sin_cos();
    // how much what the mouth does is felt here
    let near = (-(away / 0.45).powi(2)).exp();
    let across = WIDTH * (1.0 - away / PI) + away + (m.width - WIDTH) * near;
    let parted = up.abs().powf(0.7) * if up > 0.0 { m.up } else { -m.down };
    let (x, y) = (across * side, away * up + (parted + m.corners * side * side) * near);
    // from the mouth, that far in that direction over the head
    let far = x.hypot(y);
    let (middle, above) = (Vec3::new(0.0, -0.4, 0.917), Vec3::new(0.0, 0.917, 0.4));
    let toward = middle * far.cos() + (Vec3::X * x + above * y) * if far > 1e-5 { far.sin() / far } else { 1.0 };
    let lips = if away < LIP { (PI * away / LIP).sin().max(0.0).powf(0.7) * 0.06 * (0.45 + 0.55 * up.abs()) } else { 0.0 };
    let cheek = [-1.0, 1.0].map(|s| toward.distance(Vec3::new(0.6 * s, -0.12, 0.79))).into_iter().fold(9.0, f32::min);
    let full = 0.02 + 0.06 * look[3];
    let out = lips + m.out * (-(away / 0.25).powi(2)).exp() + full * (-(cheek / 0.26).powi(2)).exp();
    jaw(look, skull(toward) + toward * out, lower(up) * (1.0 - smooth(0.7, 1.8, away)))
}

/// How much of the jaw there is this side of the mouth.
fn lower(up: f32) -> f32 {
    (-up).max(0.0).powf(0.6)
}

fn head(body: &mut Body) {
    const AROUND: usize = 44;
    // from the back of the mouth to the lips, and from them to the back of the head
    const DEEP: usize = 6;
    const AWAY: [f32; 21] = [
        0.0, 0.025, 0.06, 0.1, LIP, 0.18, 0.24, 0.32, 0.42, 0.54, 0.68, 0.84, 1.02, 1.22, 1.44, 1.68, 1.94, 2.22, 2.52, 2.84, PI,
    ];
    let stuff = |row: usize| match row {
        0..DEEP => MOUTH,
        _ if AWAY[row - DEEP] < LIP => LIPS,
        _ => SKIN,
    };
    body.add((DEEP + AWAY.len(), AROUND, true), Vec3::ZERO, stuff, |look, row, col| {
        let around = TAU * col as f32 / AROUND as f32;
        if row >= DEEP {
            return skin(look, AWAY[row - DEEP], around);
        }
        let lip = skin(look, 0.0, around);
        if row == DEEP - 1 {
            return lip + Vec3::new(0.0, 0.02, -0.07);
        }
        // a round hollow behind the teeth
        let (up, side) = around.sin_cos();
        let (deep, wide) = (FRAC_PI_2 * (1.0 - row as f32 / (DEEP - 2) as f32)).sin_cos();
        jaw(look, Vec3::new(0.36 * side * wide, -0.42 + 0.19 * up * wide, 0.62 - 0.42 * deep), lower(up))
    });

    // the teeth: the upper ones stay, and the lower ones go with the jaw
    const TOOTH: [(f32, f32); 6] = [(1.0, 0.0), (0.5, 0.012), (0.12, 0.005), (0.0, -0.015), (0.12, -0.035), (1.0, -0.04)];
    for (from, to, front, share) in [(-0.43, -0.3, 0.76, 0.0), (-0.455, -0.55, 0.735, 1.0)] {
        body.add((TOOTH.len(), 41, false), Vec3::new(0.0, -0.42, 0.3), |_| TEETH, |look, row, col| {
            let (up, out) = TOOTH[row];
            let along = col as f32 / 40.0 * 2.0 - 1.0;
            // a groove between each one and the next
            let groove = 0.012 * (1.0 - (along * 5.0 * PI).sin().abs()).powi(3);
            let (x, z) = (along * 1.05).sin_cos();
            let far = 0.27 + out - groove;
            jaw(look, Vec3::new(x * far, mix(from, to, up) + if up < 0.2 { (to - from).signum() * groove } else { 0.0 }, front - 0.27 + z * far), share)
        });
    }
    body.ball(TONGUE, Vec3::new(0.0, -0.52, 0.5), Vec3::new(0.2, 0.06, 0.22), (8, 14), |look, p| jaw(look, p + Vec3::Y * 0.05 * look[1], 0.85));
}

// ----------------------------------------------------------------------
// The rest of the face
// ----------------------------------------------------------------------

/// The lids turn over the eyes like visors, a little away from them.
fn lids(body: &mut Body) {
    for side in [-1.0f32, 1.0] {
        let middle = EYE * Vec3::new(side, 1.0, 1.0);
        for (upper, back) in [(true, 160.0f32), (false, -150.0)] {
            body.add((9, 13, false), middle, |_| SKIN, |look, row, col| {
                let [_, _, _, smile, sad, blink, surprise, angry] = *look;
                // from the end of the eye next to the nose (-1) to the other
                let along = col as f32 / 12.0 * 2.0 - 1.0;
                let edge = if upper {
                    40.0 - 52.0 * blink - 3.0 * smile + 18.0 * surprise - sad * (10.0 + 10.0 * along) - angry * (12.0 - 14.0 * along)
                } else {
                    -44.0 + 32.0 * blink + 14.0 * smile - 8.0 * surprise + 8.0 * angry
                };
                // (the first row is the thickness of the lid)
                let (turn, far) = if row == 0 { (edge, 0.97) } else { (mix(edge, back, ((row - 1) as f32 / 7.0).powf(1.3)), 1.13) };
                let (x, wide) = (along * 0.98 * FRAC_PI_2).sin_cos();
                let (up, front) = turn.to_radians().sin_cos();
                middle + Vec3::new(x * side, wide * up, wide * front) * EYE_SIZE * far
            });
        }
    }
}

fn brows(body: &mut Body) {
    for side in [-1.0f32, 1.0] {
        let line = move |look: &Look, k: f32| {
            let [.., smile, sad, _, surprise, angry] = *look;
            let y = 0.64 + 0.06 * (PI * k).sin() + 0.02 * smile + 0.13 * surprise + sad * mix(0.1, -0.08, k) + angry * mix(-0.13, 0.05, k);
            let x = 0.14 + 0.44 * k - 0.03 * angry;
            let z = (1.0 - (x / 0.94).powi(2) - (y / 1.06).powi(2)).max(0.05).sqrt() * 0.96;
            let out = (Vec3::new(x, y, z) / Vec3::new(0.94, 1.06, 0.96).powf(2.0)).normalize();
            (Vec3::new(x, y, z) + out * 0.05, out)
        };
        let inside = line(&REST, 0.5).0 * Vec3::new(side, 1.0, 1.0);
        body.add((11, 9, true), inside, |_| HAIR, |look, row, col| {
            let k = row as f32 / 10.0;
            let (at, out) = line(look, k);
            let along = (line(look, k + 0.01).0 - line(look, k - 0.01).0).normalize();
            let thick = 0.062 * (PI * k).sin().max(0.0).powf(0.45);
            let (y, z) = (TAU * col as f32 / 9.0).sin_cos();
            (at + (along.cross(out) * y + out * z * 0.7) * thick) * Vec3::new(side, 1.0, 1.0)
        });
    }
}

/// What never moves by itself: nose, ears and hair.
fn still(body: &mut Body) {
    let same = |_: &Look, p: Vec3| p;
    body.ball(SKIN, Vec3::new(0.0, -0.05, 0.99), Vec3::new(0.17, 0.15, 0.17), (9, 16), same);
    for side in [-1.0f32, 1.0] {
        body.ball(SKIN, Vec3::new(0.95 * side, 0.0, -0.06), Vec3::new(0.09, 0.22, 0.17), (9, 12), same);
    }
    // locks that go from the top of the head to the forehead, over the ears and down to the neck
    const AROUND: usize = 72;
    let (top, front) = (Vec3::new(0.0, 0.912, -0.41), Vec3::new(0.0, 0.41, 0.912));
    body.add((12, AROUND, true), Vec3::ZERO, |_| HAIR, |_, row, col| {
        let around = TAU * col as f32 / AROUND as f32;
        let (x, z) = around.sin_cos();
        let lock = (around * 9.0).cos();
        let k = row as f32 / 11.0;
        let far = (1.38 - 0.27 * z + 0.05 * lock) * k.min(0.99);
        let toward = top * far.cos() + (front * z + Vec3::X * x) * far.sin();
        let thick = if row == 11 { -0.02 } else { 0.07 + 0.035 * lock * (PI * k).sin() + 0.06 * (1.0 - k).powi(2) };
        skull(toward) + toward * thick
    });
}

fn bust(body: &mut Body) {
    const SIDES: usize = 28;
    // from the neck to the floor: radius and height
    const TURNED: [(f32, f32); 11] =
        [(0.0, -0.8), (0.33, -0.8), (0.35, -1.06), (0.37, -1.07), (0.56, -1.17), (0.76, -1.34), (0.87, -1.62), (0.9, -2.0), (0.92, -2.28), (0.89, -FLOOR), (0.0, -FLOOR)];
    body.add((TURNED.len(), SIDES, true), Vec3::NEG_Y * 1.6, |row| if row < 2 { SKIN } else { SHIRT }, |_, row, col| {
        let ((x, z), (radius, y)) = ((TAU * col as f32 / SIDES as f32).sin_cos(), TURNED[row]);
        Vec3::new(x * radius, y, z * radius * mix(1.0, 0.72, smooth(-1.05, -1.4, y)))
    });
}

/// An eye that looks to the front. Its colours are caps over each other.
fn eye(body: &mut Body) {
    body.ball(WHITE, Vec3::ZERO, Vec3::splat(EYE_SIZE), (14, 20), |_, p| p);
    let glint = Quat::from_rotation_x(-0.22) * Quat::from_rotation_y(-0.2);
    for (stuff, size, over, turn) in [(IRIS, 0.5, 1.01, Quat::IDENTITY), (PUPIL, 0.25, 1.025, Quat::IDENTITY), (WHITE, 0.09, 1.04, glint)] {
        body.add((5, 20, true), Vec3::ZERO, |_| stuff, |_, row, col| {
            let (x, y) = (TAU * col as f32 / 20.0).sin_cos();
            // (the last row closes the cap against the eye)
            let (far, out) = if row == 4 { (size, 0.99) } else { (size * row as f32 / 3.0, over) };
            turn * Vec3::new(x * far.sin(), y * far.sin(), far.cos()) * EYE_SIZE * out
        });
    }
}

// ----------------------------------------------------------------------
// The file
// ----------------------------------------------------------------------

/// The head: how much it turns to the side, up and down, and tilts, in degrees, at some instants.
type Turns<'a> = &'a [(f32, [f32; 3])];

/// What a word looks like, or a blink: when, and how much there is of each expression.
struct Clip<'a> {
    name: &'a str,
    head: Turns<'a>,
    eyes: Turns<'a>,
    face: Vec<(f32, Look)>,
}

fn turned([side, up, tilt]: [f32; 3]) -> [f32; 4] {
    Quat::from_euler(glam::EulerRot::YXZ, side.to_radians(), up.to_radians(), tilt.to_radians()).to_array()
}

/// It blinks at these instants.
fn blinking(at: &[f32], length: f32) -> Vec<(f32, Look)> {
    let shut: Look = std::array::from_fn(|i| if MORPHS[i] == "Blink" { 1.0 } else { 0.0 });
    let mut keys = vec![(0.0, REST)];
    for t in at {
        keys.extend([(*t, REST), (t + 0.07, shut), (t + 0.12, shut), (t + 0.22, REST)]);
    }
    keys.push((length, REST));
    keys
}

/// Says some sounds, one after the other: "a", "e", "o" and "m", or a space for silence (the same as
/// [`crate::voice::babble`]).
fn saying(sounds: &str, each: f32) -> Vec<(f32, Look)> {
    let of = |c: char| match c {
        'a' => [0.9, 0.0, 0.0, 0.15, 0.0, 0.0, 0.0, 0.0],
        'e' => [0.25, 0.8, 0.0, 0.2, 0.0, 0.0, 0.0, 0.0],
        'o' => [0.45, 0.0, 0.9, 0.0, 0.0, 0.0, 0.0, 0.0],
        _ => [0.0, 0.0, 0.0, 0.15, 0.0, 0.0, 0.0, 0.0],
    };
    sounds.chars().enumerate().map(|(i, c)| (i as f32 * each, of(c))).collect()
}

/// The puppet as a glTF file (text, all in one), with the clips "Idle", "Talk" and "Laugh".
pub fn model() -> String {
    let mut f = File::default();
    let [mut face, mut rest, mut bust_, mut eye_] = [(); 4].map(|_| Body::default());
    head(&mut face);
    lids(&mut face);
    brows(&mut face);
    still(&mut rest);
    bust(&mut bust_);
    eye(&mut eye_);
    let meshes =
        [face.mesh(&mut f, "Face", NECK), rest.mesh(&mut f, "Hair", NECK), bust_.mesh(&mut f, "Bust", Vec3::NEG_Y * FLOOR), eye_.mesh(&mut f, "Eye", Vec3::ZERO)];

    let laugh: Look = [0.75, 0.0, 0.0, 1.0, 0.0, 0.7, 0.0, 0.0];
    let less = laugh.map(|w| w * 0.75);
    let clips = [
        Clip {
            name: "Idle",
            head: &[(0.0, [0.0; 3]), (1.5, [3.0, -1.5, 1.0]), (3.2, [-3.0, 1.0, -1.0]), (5.0, [0.0; 3])],
            eyes: &[(0.0, [0.0; 3]), (1.6, [0.0; 3]), (1.7, [14.0, 2.0, 0.0]), (2.6, [14.0, 2.0, 0.0]), (2.7, [0.0; 3]), (5.0, [0.0; 3])],
            face: blinking(&[1.1, 2.6, 4.2], 5.0),
        },
        Clip {
            name: "Talk",
            head: &[(0.0, [0.0; 3]), (0.6, [2.0, 3.0, 1.0]), (1.3, [-2.0, -2.0, -2.0]), (2.1, [1.0, 3.0, 2.0]), (2.88, [0.0; 3])],
            eyes: &[],
            face: saying("maemoma eamo meaoeam aoemam", 2.88 / 26.0),
        },
        Clip {
            name: "Laugh",
            head: &[(0.0, [0.0, -6.0, 0.0]), (0.15, [0.0, -9.0, 2.0]), (0.3, [0.0, -6.0, 0.0]), (0.45, [0.0, -9.0, -2.0]), (0.6, [0.0, -6.0, 0.0])],
            eyes: &[],
            face: vec![(0.0, less), (0.15, laugh), (0.3, less), (0.45, laugh), (0.6, less)],
        },
    ];
    const HEAD: usize = 1;
    let mut animations = vec![];
    for c in clips {
        let (mut samplers, mut channels) = (vec![], vec![]);
        let mut add = |f: &mut File, nodes: &[usize], path: &str, times: Vec<f32>, output: usize| {
            samplers.push(json!({"input": f.times(&times), "output": output}));
            channels.extend(nodes.iter().map(|n| json!({"sampler": samplers.len() - 1, "target": {"node": n, "path": path}})));
        };
        for (nodes, turns) in [(&[HEAD][..], c.head), (&[HEAD + 1, HEAD + 2][..], c.eyes)] {
            if !turns.is_empty() {
                let output = f.decimals("VEC4", &turns.iter().flat_map(|(_, by)| turned(*by)).collect::<Vec<_>>());
                add(&mut f, nodes, "rotation", turns.iter().map(|k| k.0).collect(), output);
            }
        }
        let output = f.decimals("SCALAR", &c.face.iter().flat_map(|(_, look)| *look).collect::<Vec<_>>());
        add(&mut f, &[HEAD], "weights", c.face.iter().map(|k| k.0).collect(), output);
        animations.push(json!({"name": c.name, "samplers": samplers, "channels": channels}));
    }

    let place = |v: Vec3| json!((Vec3::new(-v.x, v.y, -v.z) * SIZE).to_array());
    let eye_at = |side: f32| place(EYE * Vec3::new(side, 1.0, 1.0) - NECK);
    let linear = |c: u8| (c as f32 / 255.0).powf(2.2);
    let materials = STUFF.iter().map(|(name, [r, g, b], rough)| {
        let color = [linear(*r), linear(*g), linear(*b), 1.0];
        json!({"name": name, "pbrMetallicRoughness": {"baseColorFactor": color, "roughnessFactor": rough, "metallicFactor": 0.0}})
    });
    let materials: Vec<Value> = materials.collect();
    f.done(json!({
        "scenes": [{"nodes": [0, HEAD]}],
        "nodes": [
            {"name": "Bust", "mesh": 2},
            {"name": "Head", "mesh": 0, "translation": place(NECK + Vec3::Y * FLOOR), "children": [2, 3, 4]},
            {"name": "Eye L", "mesh": 3, "translation": eye_at(-1.0)},
            {"name": "Eye R", "mesh": 3, "translation": eye_at(1.0)},
            {"name": "Hair", "mesh": 1},
        ],
        "meshes": meshes,
        "materials": materials,
        "animations": animations,
    }))
}

// ----------------------------------------------------------------------
// What it says
// ----------------------------------------------------------------------

/// Seconds of each sound of its speech, and the ones of the pause after each sentence.
const EACH: f32 = 0.115;
const PAUSE: &str = "     ";

/// The sentences: the sounds of the voice, and what is read below.
fn sentences() -> [(&'static str, String); 3] {
    [
        ("aeo ", tr!("Hello!", "Olá!")),
        ("aeama maoe eoma omoe", tr!("I am a face made of morphs.", "Eu sou um rosto feito de morphs.")),
        ("maeo mea oeama ameoa maeoe", tr!("Drag them in the Inspector, or give them keys here.", "Arraste-os no Inspector, ou dê chaves a eles aqui.")),
    ]
}

/// The voice of its speech, as a WAV file.
pub fn voice() -> Vec<u8> {
    crate::voice::babble(&sentences().map(|s| s.0).join(PAUSE), EACH, 185.0)
}

/// A clip of the Timeline in which the puppet `who` speaks with that voice, kept in a file.
pub fn speech(name: &str, who: u64, sound: &str) -> Scene {
    const START: f32 = 0.4;
    let sentences = sentences();
    let sounds = sentences.each_ref().map(|s| s.0).join(PAUSE);
    let mut clip = Scene::new(name);
    clip.duration = ((START + sounds.len() as f32 * EACH + 1.0) * 10.0).round() / 10.0;
    clip.markers.push(Marker { t: START, action: Action::Sound { file: sound.into(), volume: 1.0 } });
    let mut from = 0;
    for (sounds, text) in &sentences {
        let long = sounds.len() + PAUSE.len();
        clip.markers.push(Marker { t: START + from as f32 * EACH, action: Action::Subtitle { text: text.clone(), seconds: long as f32 * EACH } });
        from += long;
    }
    // the mouth is in each shape a little after its sound begins
    let mut said = saying(&sounds, EACH);
    said.push((sounds.len() as f32 * EACH, REST));
    for (i, morph) in MORPHS.iter().enumerate().take(3) {
        let mut keys: Vec<(f32, f32)> = said.iter().map(|(t, look)| (START + t + 0.3 * EACH, look[i])).collect();
        keys.insert(0, (0.0, 0.0));
        // (what stays as it was needs no key)
        let still = |k: usize| k > 0 && k + 1 < keys.len() && keys[k - 1].1 == keys[k].1 && keys[k + 1].1 == keys[k].1;
        let track = clip.track_mut(who, Property::morph(morph));
        (0..keys.len()).filter(|k| !still(*k)).for_each(|k| _ = track.set_key(keys[k].0, [keys[k].1, 0.0, 0.0]));
    }
    let end = clip.duration;
    let feeling: [(&str, &[(f32, f32)]); 3] = [
        ("Smile", &[(0.0, 0.0), (0.3, 0.8), (1.6, 0.4), (3.6, 0.3), (4.4, 0.6), (end - 0.8, 0.7), (end, 0.0)]),
        ("Surprise", &[(0.0, 0.0), (0.35, 0.35), (0.9, 0.0), (4.0, 0.0), (4.3, 0.25), (5.2, 0.0)]),
        ("Blink", &[(1.2, 0.0), (1.27, 1.0), (1.32, 1.0), (1.42, 0.0), (3.7, 0.0), (3.77, 1.0), (3.82, 1.0), (3.92, 0.0)]),
    ];
    for (morph, keys) in feeling {
        let track = clip.track_mut(who, Property::morph(morph));
        keys.iter().for_each(|(t, weight)| _ = track.set_key(*t, [*weight, 0.0, 0.0]));
    }
    clip.markers.sort_by(|a, b| a.t.total_cmp(&b.t));
    clip
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_puppet_has_its_expressions_and_clips() {
        let dir = std::env::temp_dir().join(format!("cryo_puppet_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("face.gltf");
        std::fs::write(&file, model()).unwrap();
        let model = crate::assets::load_model(&file).unwrap();
        std::fs::remove_dir_all(dir).ok();
        // it stands on the floor, as tall as a child
        assert!((model.center.y - model.half.y).abs() < 0.01 && (1.4..1.7).contains(&(model.half.y * 2.0)), "{} {}", model.center, model.half);
        let sk = model.skeleton.as_ref().unwrap();
        assert_eq!(sk.morphs.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(), MORPHS);
        assert!(sk.morphs.iter().all(|m| (0.01..0.3).contains(&m.reach) && m.bone == sk.node("Head")), "{:?}", sk.morphs);
        // each clip holds only the expressions that it changes, so that "Talk" can go over "Idle"
        let moved = |clip: &str| -> Vec<&str> {
            let mut moved: Vec<usize> = sk.clips[sk.clip_index(clip).unwrap()].morphs().collect();
            moved.sort();
            moved.into_iter().map(|i| MORPHS[i]).collect()
        };
        assert_eq!((moved("Idle"), moved("Talk"), moved("Laugh")), (vec!["Blink"], vec!["Open", "Wide", "Round", "Smile"], vec!["Open", "Smile", "Blink"]));
    }

    #[test]
    fn its_speech_moves_the_mouth_with_the_voice() {
        let clip = speech("Speech", 7, "sounds/Speech.wav");
        let heard = clip.markers.iter().find_map(|m| if let Action::Sound { .. } = m.action { Some(m.t) } else { None }).unwrap();
        let keys = &clip.tracks.iter().find(|t| t.property == Property::morph("Open")).unwrap();
        // what the loudness of the voice says, and what the clip does, are about the same
        let loud = crate::voice::mouth(&voice()).unwrap();
        let (mut same, mut all) = (0, 0);
        for i in 0..(loud.last().unwrap().0 / 0.05) as usize {
            let t = i as f32 * 0.05;
            let k = loud.partition_point(|k| k.0 <= t).clamp(1, loud.len() - 1);
            let ((t0, a), (t1, b)) = (loud[k - 1], loud[k]);
            let heard_open = a + (b - a) * (t - t0) / (t1 - t0) > 0.45;
            let seen_open = keys.sample(heard + t).is_some_and(|v| v[0] > 0.2);
            (same, all) = (same + (heard_open == seen_open) as i32, all + 1);
        }
        assert!(all > 100 && same as f32 > all as f32 * 0.8, "{same} of {all}");
        // three lines, that do not cover each other, and it ends as it began
        let lines: Vec<(f32, f32)> = clip.markers.iter().filter_map(|m| if let Action::Subtitle { seconds, .. } = m.action { Some((m.t, m.t + seconds)) } else { None }).collect();
        assert!(lines.len() == 3 && lines.windows(2).all(|l| l[0].1 <= l[1].0 + 1e-3) && lines[2].1 <= clip.duration, "{lines:?} {}", clip.duration);
        assert!(clip.tracks.iter().all(|t| t.entity == 7 && t.keys.last().unwrap().value[0] == 0.0 && t.keys.last().unwrap().t <= clip.duration));
    }
}
