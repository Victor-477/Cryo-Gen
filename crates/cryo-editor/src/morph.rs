//! Morphs: shapes that a mesh can take, little by little and several at a time, like a smile, closed
//! eyes or a flag that opens. (Other programs call them morph targets, blend shapes or shape keys.)
//! Each one says how far some corners of the mesh go, and has a weight: at 0 nothing changes, at 1 it
//! is whole.

use crate::assets::SubMesh;
use crate::skel::{Skeleton, Target};
use glam::Vec3;
use std::collections::HashMap;

/// A morph of a model.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Morph {
    pub name: String,
    /// Its weight when nothing says another one.
    pub rest: f32,
    /// How far it takes the corner that goes farthest, in the space of the model.
    pub reach: f32,
    /// The bone that holds most of what it moves, if there are bones.
    pub bone: Option<usize>,
}

/// Which part of the way of its morph a [`Bend`] is. Some files say how the mesh is on the way too (eyes
/// half closed): then each stage adds to the ones before it what is missing for the next.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stage {
    /// It begins at this weight of the morph,
    pub from: f32,
    /// and is whole at this one.
    pub whole: f32,
    /// The first goes on below where it begins, and the last above where it ends.
    pub first: bool,
    pub last: bool,
}

impl Stage {
    /// The one of a morph that has no others.
    pub const ONLY: Stage = Stage { from: 0.0, whole: 1.0, first: true, last: true };

    /// The stages of a morph that says how the mesh is at each of these weights, in order.
    pub fn at(weights: &[f32]) -> Vec<Stage> {
        let from = |i: usize| if i == 0 { 0.0 } else { weights[i - 1] };
        weights.iter().enumerate().map(|(i, whole)| Stage { from: from(i), whole: *whole, first: i == 0, last: i + 1 == weights.len() }).collect()
    }

    /// How much of it there is when the morph has this weight.
    pub fn share(&self, weight: f32) -> f32 {
        let share = (weight - self.from) / (self.whole - self.from);
        share.clamp(if self.first { f32::MIN } else { 0.0 }, if self.last { f32::MAX } else { 1.0 })
    }
}

/// How a morph, or a stage of it, changes a part of a model.
#[derive(Clone, Debug)]
pub struct Bend {
    /// Which of the morphs of the model.
    pub morph: usize,
    pub stage: Stage,
    /// The first corner that it moves.
    pub first: usize,
    /// How far that corner and the ones after it go, and how much their normals change.
    pub moves: Vec<[Vec3; 2]>,
}

/// Changes of a normal smaller than this are not seen.
const SAME_NORMAL: f32 = 1e-3;

impl Bend {
    /// `moves` says it of all the corners of the part. `None` if none goes farther than `least`:
    /// programs write tiny numbers for what does not move.
    pub fn new(morph: usize, stage: Stage, mut moves: Vec<[Vec3; 2]>, least: f32) -> Option<Bend> {
        for m in &mut moves {
            if !(m[0].length() > least || m[1].length() > SAME_NORMAL) || !(m[0] + m[1]).is_finite() {
                *m = [Vec3::ZERO; 2];
            }
        }
        let goes = |m: &[Vec3; 2]| *m != [Vec3::ZERO; 2];
        let first = moves.iter().position(goes)?;
        moves.truncate(moves.iter().rposition(goes)? + 1);
        moves.drain(..first);
        Some(Bend { morph, stage, first, moves })
    }

    /// The same for a simpler mesh, where each corner stands for several: `now[i]` is the one that
    /// took the place of corner `i`, and `of[j]` how many the new corner `j` stands for.
    pub fn merged(&self, now: &[u32], of: &[f32]) -> Option<Bend> {
        let mut moves = vec![[Vec3::ZERO; 2]; of.len()];
        for (i, m) in self.moves.iter().enumerate() {
            let j = now[self.first + i] as usize;
            (0..2).for_each(|k| moves[j][k] += m[k] / of[j]);
        }
        Bend::new(self.morph, self.stage, moves, 0.0)
    }
}

/// How far each corner of a part goes, and how much its normal changes, when the morphs have these
/// weights. `None` if everything stays where it is.
pub fn sum(bends: &[Bend], weights: &[f32], corners: usize) -> Option<Vec<[Vec3; 2]>> {
    let mut out: Option<Vec<[Vec3; 2]>> = None;
    for b in bends {
        let share = b.stage.share(weights.get(b.morph).copied().unwrap_or(0.0));
        if share == 0.0 {
            continue;
        }
        let all = out.get_or_insert_with(|| vec![[Vec3::ZERO; 2]; corners]);
        for (to, m) in all.iter_mut().skip(b.first).zip(&b.moves) {
            to[0] += m[0] * share;
            to[1] += m[1] * share;
        }
    }
    out
}

/// Works out from its faces how the normals of a mesh change when the corners go where `moves` says,
/// for files that do not tell. Corners at the same place with the same normal go on having the same.
pub fn turn_normals(places: &[Vec3], normals: &[Vec3], indices: &[u32], moves: &mut [[Vec3; 2]]) {
    let mut known: HashMap<[u32; 6], usize> = HashMap::new();
    let one = |i: usize| -> [u32; 6] {
        let (p, n) = (places[i], normals[i]);
        [p.x, p.y, p.z, n.x, n.y, n.z].map(|x| (x + 0.0).to_bits())
    };
    let group: Vec<usize> = (0..places.len()).map(|i| { let next = known.len(); *known.entry(one(i)).or_insert(next) }).collect();
    let mut faces = vec![[Vec3::ZERO; 2]; known.len()];
    for t in indices.chunks_exact(3) {
        let [a, b, c] = [t[0] as usize, t[1] as usize, t[2] as usize];
        let normal = |at: &dyn Fn(usize) -> Vec3| (at(b) - at(a)).cross(at(c) - at(a));
        let (before, after) = (normal(&|i| places[i]), normal(&|i| places[i] + moves[i][0]));
        for i in [a, b, c] {
            faces[group[i]][0] += before;
            faces[group[i]][1] += after;
        }
    }
    for (m, g) in moves.iter_mut().zip(&group) {
        let [before, after] = faces[*g].map(|n| n.normalize_or_zero());
        if after != Vec3::ZERO {
            m[1] = after - before;
        }
    }
}

/// Works out how far each morph reaches, which bone it goes along with, and which clips move it.
pub fn measure(sk: &mut Skeleton, subs: &[SubMesh]) {
    // a clip says how much there is of every morph of a mesh, also of those that it leaves at rest:
    // one that opens the mouth would keep the eyes from blinking when played over another
    let (morphs, clips) = (&sk.morphs, &mut sk.clips);
    let moves = |morph: usize, values: &[[f32; 4]]| morphs.get(morph).is_some_and(|m| values.iter().any(|v| (v[0] - m.rest).abs() > 1e-4));
    for clip in clips {
        clip.channels.retain(|c| c.target != Target::Morph || moves(c.node, &c.values));
    }
    let rest = sk.skin_matrices(&sk.globals(&sk.rest));
    let mut held: Vec<HashMap<usize, f32>> = vec![HashMap::new(); sk.morphs.len()];
    for s in subs {
        let mut reach = vec![0.0f32; sk.morphs.len()];
        for b in &s.bends {
            let far = b.moves.iter().map(|m| m[0].length()).enumerate().max_by(|a, b| a.1.total_cmp(&b.1));
            let Some((i, mut far)) = far else { continue };
            if let Some(skin) = &s.skin {
                let (i, to) = (b.first + i, b.moves[i][0]);
                far = skin.place(&rest, i, skin.positions[i]).distance(skin.place(&rest, i, skin.positions[i] + to));
                let bones = sk.skins.get(skin.skin).map(|k| k.joints.as_slice()).unwrap_or_default();
                for (i, m) in b.moves.iter().enumerate() {
                    for (joint, weight) in skin.joints[b.first + i].iter().zip(skin.weights[b.first + i]) {
                        if let Some(bone) = bones.get(*joint as usize).filter(|_| weight > 0.0) {
                            *held[b.morph].entry(*bone).or_default() += weight * m[0].length();
                        }
                    }
                }
            }
            reach[b.morph] += far;
        }
        sk.morphs.iter_mut().zip(reach).for_each(|(m, reach)| m.reach = m.reach.max(reach));
    }
    for (morph, held) in sk.morphs.iter_mut().zip(held) {
        // (bones in order, so that a tie always ends the same way)
        morph.bone = held.into_iter().max_by(|a, b| a.1.total_cmp(&b.1).then(b.0.cmp(&a.0))).map(|(bone, _)| bone);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stages_follow_each_other() {
        assert_eq!([-0.5, 0.0, 0.3, 1.0, 1.4].map(|w| Stage::ONLY.share(w)), [-0.5, 0.0, 0.3, 1.0, 1.4]);
        let [a, b, c] = Stage::at(&[0.25, 0.5, 1.0])[..] else { panic!() };
        for (weight, shares) in [
            (-0.5, [-2.0, 0.0, 0.0]),
            (0.0, [0.0, 0.0, 0.0]),
            (0.125, [0.5, 0.0, 0.0]),
            (0.375, [1.0, 0.5, 0.0]),
            (1.0, [1.0, 1.0, 1.0]),
            (1.5, [1.0, 1.0, 2.0]),
        ] {
            assert_eq!([a, b, c].map(|s| s.share(weight)), shares, "{weight}");
        }
    }

    #[test]
    fn only_the_corners_that_move_are_kept() {
        let mut moves = vec![[Vec3::ZERO; 2]; 10];
        moves[1][0] = Vec3::X * 1e-7;
        moves[4][0] = Vec3::Y;
        moves[6][1] = Vec3::Z * 0.5;
        let b = Bend::new(0, Stage::ONLY, moves, 1e-5).unwrap();
        assert_eq!((b.first, b.moves.len()), (4, 3));
        assert!(Bend::new(0, Stage::ONLY, vec![[Vec3::X * 1e-7, Vec3::ZERO]; 3], 1e-5).is_none());
        assert!(sum(&[b.clone()], &[0.0], 10).is_none());
        let half = sum(&[b.clone()], &[0.5], 10).unwrap();
        assert_eq!((half[4][0], half[6][1], half[1]), (Vec3::Y * 0.5, Vec3::Z * 0.25, [Vec3::ZERO; 2]));
        // corners 4 and 5 become one, and 6 another
        let now = [0, 0, 0, 0, 1, 1, 2, 2, 2, 2];
        let simple = b.merged(&now, &[4.0, 2.0, 4.0]).unwrap();
        assert_eq!((simple.first, simple.moves), (1, vec![[Vec3::Y * 0.5, Vec3::ZERO], [Vec3::ZERO, Vec3::Z * 0.125]]));
    }

    #[test]
    fn normals_follow_the_faces() {
        // a roof of two slopes made from a flat square, folded along its middle
        let places = [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0), (1.0, 0.0), (2.0, 0.0), (2.0, 1.0), (1.0, 1.0)].map(|(x, z)| Vec3::new(x, 0.0, -z));
        let mut moves = places.map(|p| [Vec3::Y * if p.x == 1.0 { 1.0 } else { 0.0 }, Vec3::ZERO]);
        turn_normals(&places, &[Vec3::Y; 8], &[0, 1, 2, 0, 2, 3, 4, 5, 6, 4, 6, 7], &mut moves);
        let now = |i: usize| (Vec3::Y + moves[i][1]).normalize();
        assert!(now(0).distance(Vec3::new(-1.0, 1.0, 0.0).normalize()) < 1e-5, "{}", now(0));
        assert!(now(5).distance(Vec3::new(1.0, 1.0, 0.0).normalize()) < 1e-5, "{}", now(5));
        // at the top both sides had the same normal, and still have
        assert!(now(1).distance(now(4)) < 1e-5 && now(2).distance(now(7)) < 1e-5 && now(2).y > 0.9, "{} {}", now(1), now(4));
    }

    use crate::made::File;
    use crate::pose::morphs;
    use crate::scene::{AnimLayer, MeshRenderer, Shape};
    use serde_json::{json, Value};
    use std::path::PathBuf;

    fn saved(name: &str, text: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("cryo_morphs_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join(name);
        std::fs::write(&file, text).unwrap();
        file
    }

    /// A square on the floor, one metre wide.
    const SQUARE: [[f32; 3]; 4] = [[-0.5, 0.0, 0.5], [0.5, 0.0, 0.5], [0.5, 0.0, -0.5], [-0.5, 0.0, -0.5]];

    /// The square as a primitive, with a morph for each function: how far it takes a corner.
    fn square(f: &mut File, morphs: &[fn([f32; 3]) -> [f32; 3]]) -> Value {
        let targets: Vec<Value> = morphs.iter().map(|m| json!({"POSITION": f.places(&SQUARE.map(m))})).collect();
        let normals = f.decimals("VEC3", &[[0.0, 1.0, 0.0]; 4].concat());
        json!({"attributes": {"POSITION": f.places(&SQUARE), "NORMAL": normals}, "indices": f.wholes("SCALAR", &[0, 1, 2, 0, 2, 3]), "targets": targets})
    }

    /// A face with a mouth in another mesh, on a head that nods; and a hat with morphs without names.
    fn face() -> String {
        let mut f = File::default();
        let up = |_| [0.0, 1.0, 0.0];
        let right = |p: [f32; 3]| if p[0] > 0.0 { [2.0, 0.0, 0.0] } else { [0.0; 3] };
        let (skin, mouth, hat) = (square(&mut f, &[up, right]), square(&mut f, &[right]), square(&mut f, &[up]));
        let times = f.times(&[0.0, 1.0]);
        // (each key: the weight of Smile and the one of Blink; with curves, what goes before and after it too)
        let talk = f.decimals("SCALAR", &[0.0, 0.0, 1.0, 0.5]);
        let curves = f.decimals("SCALAR", &[9.0, 9.0, 0.2, 0.4, 9.0, 9.0, 9.0, 9.0, 0.6, 0.8, 9.0, 9.0]);
        let nod = f.decimals("VEC3", &[0.0, 1.0, 0.0, 0.0, 3.0, 0.0]);
        let still = f.decimals("VEC3", &[5.0, 0.0, 0.0, 5.0, 0.0, 0.0]);
        let clip = |name: &str, node: usize, path: &str, output: usize, way: &str| {
            json!({"name": name, "samplers": [{"input": times, "output": output, "interpolation": way}],
                "channels": [{"sampler": 0, "target": {"node": node, "path": path}}]})
        };
        f.done(json!({
            "scenes": [{"nodes": [0, 3]}],
            "nodes": [
                {"name": "Head", "translation": [0, 1, 0], "children": [1, 2]},
                {"name": "Skin", "mesh": 0, "weights": [0.25, 0.0]},
                {"name": "Mouth", "mesh": 1, "scale": [2, 2, 2]},
                {"name": "Hat", "mesh": 2, "translation": [5, 0, 0], "scale": [3, 3, 3]},
            ],
            "meshes": [
                {"primitives": [skin], "extras": {"targetNames": ["Smile", "Blink"]}},
                {"primitives": [mouth], "extras": {"targetNames": ["Smile"]}},
                {"name": "Hat", "primitives": [hat]},
            ],
            "animations": [
                clip("Talk", 1, "weights", talk, "LINEAR"),
                clip("Curves", 1, "weights", curves, "CUBICSPLINE"),
                clip("Nod", 0, "translation", nod, "LINEAR"),
                clip("Still", 3, "translation", still, "LINEAR"),
            ],
        }))
    }

    fn near(a: &[f32], b: &[f32]) -> bool {
        a.len() == b.len() && a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-4)
    }

    /// Where the corners of a part are, posed by the processor.
    fn corners(model: &std::sync::Arc<crate::assets::ModelData>, m: &MeshRenderer, part: usize) -> Vec<Vec3> {
        let mut assets = crate::assets::Assets::new(std::env::temp_dir());
        let posed = assets.posed(1, model, m, None);
        posed.subs[part].vertices.chunks_exact(8).map(|c| Vec3::new(c[0], c[1], c[2])).collect()
    }

    #[test]
    fn a_gltf_brings_its_morphs() {
        let model = std::sync::Arc::new(crate::assets::load_model(&saved("face.gltf", &face())).unwrap());
        let sk = model.skeleton.as_ref().expect("something moves in it");
        let names: Vec<&str> = sk.morphs.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(names, ["Smile", "Blink", "Hat 1"], "the mouth smiles with the skin");
        assert_eq!((sk.morph("blink"), sk.morphs[0].rest), (Some(1), 0.25));
        // the hat goes three times as far, for it is three times as large
        assert!(near(&sk.morphs.iter().map(|m| m.reach).collect::<Vec<_>>(), &[4.0, 2.0, 3.0]), "{:?}", sk.morphs);
        let at = |clip: &str, t: f32| sk.weights(sk.clip_index(clip), t);
        let moved = |clip: &str| sk.clips[sk.clip_index(clip).unwrap()].morphs().count();
        assert_eq!((moved("Talk"), moved("Nod")), (2, 0));
        assert!(near(&at("Talk", 0.5), &[0.5, 0.25, 0.0]) && near(&at("Curves", 0.5), &[0.4, 0.6, 0.0]), "{:?} {:?}", at("Talk", 0.5), at("Curves", 0.5));
        assert!(near(&at("Nod", 0.5), &[0.25, 0.0, 0.0]), "a clip that says nothing about them");
        // what hangs from the head that nods goes with it, and the hat, which no clip takes anywhere, stays
        let head = sk.node("Head");
        assert_eq!(model.subs.iter().map(|s| s.skin.is_some()).collect::<Vec<_>>(), [false, true, true]);
        assert!(sk.morphs[1].bone == sk.node("Skin") && sk.morphs[1].bone.is_some_and(|b| sk.is_under(b, head.unwrap())) && sk.morphs[2].bone.is_none());
        let mut m = MeshRenderer::primitive(Shape::Cube);
        m.play_animation("Nod", false);
        (m.anim.time, m.anim_loop) = (1.0, false);
        m.morphs = [("Blink".to_string(), 0.5), ("Hat 1".to_string(), 1.0)].into();
        let (hat, mouth, skin) = (corners(&model, &m, 0), corners(&model, &m, 1), corners(&model, &m, 2));
        // (at rest there was a quarter of a smile)
        assert!(skin[1].distance(Vec3::new(0.5 + 1.0, 3.25, 0.5)) < 1e-4, "{skin:?}");
        assert!(mouth[1].distance(Vec3::new(1.0 + 1.0, 3.0, 1.0)) < 1e-4, "{mouth:?}");
        assert!(hat[1].distance(Vec3::new(6.5, 3.0, 1.5)) < 1e-4, "{hat:?}");
    }

    #[test]
    fn a_mesh_that_never_moves_has_no_skeleton() {
        let text = face().replace("Hat 1", "").replace("\"targets\"", "\"other\"").replace("\"weights\"", "\"nothing\"");
        let doc: Value = serde_json::from_str(&text).unwrap();
        let mut still = doc.clone();
        still["animations"] = json!([doc["animations"][3].clone()]);
        let file = saved("still.gltf", &still.to_string());
        assert!(crate::assets::load_model(&file).unwrap().skeleton.is_none(), "keys that say where it already is do not make it a skeleton");
    }

    #[test]
    fn clips_layers_and_hands_share_the_morphs() {
        let model = crate::assets::load_model(&saved("shared.gltf", &face())).unwrap();
        let sk = model.skeleton.as_ref().unwrap();
        let mut m = MeshRenderer::primitive(Shape::Cube);
        assert!(near(&morphs(sk, &m), &[0.25, 0.0, 0.0]), "at rest");
        // from one clip to the other, little by little
        (m.animation, m.anim.time, m.anim_loop) = ("Talk".into(), 1.0, false);
        assert!(near(&morphs(sk, &m), &[1.0, 0.5, 0.0]));
        m.play_animation_over("Nod", 1.0);
        m.anim.fade = 0.5;
        assert!(near(&morphs(sk, &m), &[0.625, 0.25, 0.0]), "{:?}", morphs(sk, &m));
        m.anim.fade = 0.0;
        // a layer only counts for the morphs that its clip moves, and for the branch that it is for
        let mut layer = AnimLayer::new("Talk");
        (layer.time, layer.looping, layer.weight) = (1.0, false, 0.5);
        m.layers = vec![layer];
        assert!(near(&morphs(sk, &m), &[0.625, 0.25, 0.0]));
        m.layers[0].additive = true;
        assert!(near(&morphs(sk, &m), &[0.25 + 0.375, 0.25, 0.0]));
        m.layers[0].mask = "Mouth".into();
        assert!(near(&morphs(sk, &m), &[0.25, 0.0, 0.0]), "both go mostly with the skin: {:?}", morphs(sk, &m));
        m.layers[0].mask = "Head".into();
        assert!(near(&morphs(sk, &m), &[0.625, 0.25, 0.0]));
        // what is set by hand counts more, and gets there in the time it is given
        m.set_morph(sk, 1, Some(1.0), 0.0);
        assert!(near(&morphs(sk, &m), &[0.625, 1.0, 0.0]) && m.anim.turns.is_empty());
        m.set_morph(sk, 1, Some(0.0), 2.0);
        assert!(near(&morphs(sk, &m), &[0.625, 1.0, 0.0]));
        m.layers.clear();
        m.animation.clear();
        assert!(m.is_animated());
        m.advance_animation(1.0);
        assert!(near(&morphs(sk, &m), &[0.25, 0.5, 0.0]), "{:?}", morphs(sk, &m));
        // changing its mind on the way, it goes on from where it is
        m.set_morph(sk, 1, None, 1.0);
        assert!(near(&morphs(sk, &m), &[0.25, 0.5, 0.0]) && m.morphs.is_empty());
        m.advance_animation(1.0);
        assert!(near(&morphs(sk, &m), &[0.25, 0.0, 0.0]) && !m.is_animated());
    }
}
