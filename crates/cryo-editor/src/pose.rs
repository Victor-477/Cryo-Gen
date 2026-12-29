//! The pose of a rigged model: the main clip (mixed with a second one), the cross-fade from
//! the clip before, the layers on top, then inverse kinematics (feet on the ground, head
//! looking at a target, hands reaching for points).

use crate::scene::{IkSettings, MeshRenderer};
use crate::skel::{Skeleton, Trs};
use glam::{Mat4, Quat, Vec3};
use std::hash::{Hash, Hasher};

/// What inverse kinematics needs to know about the world.
pub struct World<'a> {
    /// Model space to world space.
    pub world: Mat4,
    /// Height of the ground hit by a ray going down from a world point (at most `max` metres).
    pub ground: &'a dyn Fn(Vec3, f32) -> Option<f32>,
}

/// A number that changes whenever the pose would change (for caching).
pub fn key(model_id: u64, m: &MeshRenderer, world: Option<&World>) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    model_id.hash(&mut h);
    let f = |h: &mut std::collections::hash_map::DefaultHasher, x: f32| x.to_bits().hash(h);
    for (name, weight) in &m.morphs {
        name.hash(&mut h);
        f(&mut h, *weight);
    }
    for turn in &m.anim.turns {
        turn.morph.hash(&mut h);
        f(&mut h, turn.from);
        f(&mut h, turn.time);
    }
    if let Some(limp) = &m.anim.limp {
        limp.mark.hash(&mut h);
        return h.finish();
    }
    m.animation.hash(&mut h);
    f(&mut h, m.anim.time);
    m.anim_loop.hash(&mut h);
    m.blend_clip.hash(&mut h);
    f(&mut h, m.blend);
    f(&mut h, m.anim.fade);
    if m.anim.fade > 0.0 {
        m.anim.prev.hash(&mut h);
        f(&mut h, m.anim.prev_time);
        m.anim.prev_blend.0.hash(&mut h);
        f(&mut h, m.anim.prev_blend.1);
        m.anim.lying.as_ref().map(std::sync::Arc::as_ptr).hash(&mut h);
    }
    m.root_motion.hash(&mut h);
    for (c, w) in &m.mix {
        c.hash(&mut h);
        f(&mut h, *w);
    }
    for l in &m.layers {
        l.clip.hash(&mut h);
        l.mask.hash(&mut h);
        l.additive.hash(&mut h);
        f(&mut h, l.weight);
        f(&mut h, l.time);
    }
    if uses_ik(m) {
        if let Some(w) = world {
            for x in w.world.to_cols_array() {
                f(&mut h, x);
            }
        }
        format!("{:?}{:?}{:?}", m.ik, m.anim.look, m.anim.hands).hash(&mut h);
    }
    h.finish()
}

pub fn uses_ik(m: &MeshRenderer) -> bool {
    m.anim.limp.is_none() && m.ik.weight > 0.0 && (m.ik.feet || (m.ik.look && m.anim.look.is_some()) || m.anim.hands.iter().any(|h| h.is_some()))
}

/// What a clip says at a moment: where the nodes are (each measured from its parent), or how much of
/// each morph there is.
trait Say: Sized {
    fn at(sk: &Skeleton, clip: Option<usize>, t: f32) -> Self;
    /// 0 is all this, 1 all the other.
    fn mixed(&self, other: &Self, w: f32) -> Self;
}

impl Say for Vec<Trs> {
    fn at(sk: &Skeleton, clip: Option<usize>, t: f32) -> Self {
        sk.locals(clip, t)
    }
    fn mixed(&self, other: &Self, w: f32) -> Self {
        Skeleton::blend(self, other, w)
    }
}

impl Say for Vec<f32> {
    fn at(sk: &Skeleton, clip: Option<usize>, t: f32) -> Self {
        sk.weights(clip, t)
    }
    fn mixed(&self, other: &Self, w: f32) -> Self {
        self.iter().zip(other).map(|(a, b)| a + (b - a) * w).collect()
    }
}

/// A clip at a time, mixed with a second clip that plays in step with it.
fn sample<S: Say>(sk: &Skeleton, clip: &str, t: f32, looping: bool, blend: (&str, f32)) -> S {
    let c = sk.clip_index(clip);
    let tt = sk.clip_time(c, t, looping);
    let pose = S::at(sk, c, tt);
    let b = sk.clip_index(blend.0);
    if blend.1 <= 0.0 || b.is_none() {
        return pose;
    }
    let (da, db) = (sk.duration(c), sk.duration(b));
    let tb = if da > 0.0 && db > 0.0 { tt / da * db } else { sk.clip_time(b, t, looping) };
    pose.mixed(&S::at(sk, b, tb), blend.1.min(1.0))
}

/// Several clips mixed by weight, all in step with the first (its clock is `t`).
fn sample_mix<S: Say>(sk: &Skeleton, mix: &[(String, f32)], t: f32, looping: bool) -> S {
    let clips: Vec<(usize, f32)> = mix.iter().filter_map(|(c, w)| sk.clip_index(c).map(|i| (i, w.max(0.0)))).filter(|c| c.1 > 0.0).collect();
    let mut pose = S::at(sk, None, 0.0);
    let Some(&(first, _)) = clips.first() else { return pose };
    let d0 = sk.duration(Some(first));
    let phase = if d0 > 0.0 { sk.clip_time(Some(first), t, looping) / d0 } else { 0.0 };
    // a running weighted average: each new clip pulls the pose by its share so far
    let mut total = 0.0;
    for (c, w) in clips {
        total += w;
        pose = pose.mixed(&S::at(sk, Some(c), phase * sk.duration(Some(c))), w / total);
    }
    pose
}

/// What the main clip says, with the ones mixed into it.
fn main_clip<S: Say>(sk: &Skeleton, m: &MeshRenderer) -> S {
    if m.mix.is_empty() {
        sample(sk, &m.animation, m.anim.time, m.anim_loop, (&m.blend_clip, m.blend))
    } else {
        sample_mix(sk, &m.mix, m.anim.time, m.anim_loop)
    }
}

/// What the clip before it said, while the two are being mixed.
fn last_clip<S: Say>(sk: &Skeleton, m: &MeshRenderer) -> S {
    sample(sk, &m.anim.prev, m.anim.prev_time, m.anim.prev_loop, (&m.anim.prev_blend.0, m.anim.prev_blend.1))
}

/// How much of each morph there is now. What was set by hand counts more than the clips.
pub fn morphs(sk: &Skeleton, m: &MeshRenderer) -> Vec<f32> {
    if sk.morphs.is_empty() {
        return vec![];
    }
    let mut now: Vec<f32> = main_clip(sk, m);
    let fade = m.anim.fade.clamp(0.0, 1.0);
    if fade > 0.0 {
        now = now.mixed(&last_clip(sk, m), fade);
    }
    for l in &m.layers {
        let (w, clip) = (l.weight.clamp(0.0, 1.0), sk.clip_index(&l.clip));
        let Some(c) = clip.filter(|_| w > 0.0) else { continue };
        let layer = sk.weights(clip, sk.clip_time(clip, l.time, l.looping));
        let mask = sk.node(&l.mask);
        // only the ones that its clip moves, and that go along with the bones it is for
        for i in sk.clips[c].morphs() {
            let Some(morph) = sk.morphs.get(i) else { continue };
            if l.mask.is_empty() || mask.zip(morph.bone).is_some_and(|(root, bone)| sk.is_under(bone, root)) {
                now[i] += (layer[i] - if l.additive { morph.rest } else { now[i] }) * w;
            }
        }
    }
    for (name, weight) in &m.morphs {
        if let Some(i) = sk.morph(name) {
            now[i] = *weight;
        }
    }
    for turn in &m.anim.turns {
        if let Some(i) = sk.morph(&turn.morph) {
            let k = (turn.time / turn.seconds).clamp(0.0, 1.0);
            now[i] = turn.from + (now[i] - turn.from) * k * k * (3.0 - 2.0 * k);
        }
    }
    now
}

/// Where every node is now, in the space of the model.
pub fn globals(sk: &Skeleton, m: &MeshRenderer, world: Option<&World>) -> Vec<Mat4> {
    match m.anim.limp.as_ref().filter(|l| l.bones.len() == sk.names.len()) {
        Some(limp) => limp.bones.to_vec(),
        None => sk.globals(&locals(sk, m, world)),
    }
}

/// The same places, each one measured from its parent.
pub fn locals_of(sk: &Skeleton, globals: &[Mat4]) -> Vec<Trs> {
    let of = |i: usize| match sk.parents[i] {
        Some(p) => globals[p].inverse() * globals[i],
        None => globals[i],
    };
    (0..globals.len())
        .map(|i| {
            let (scale, turn, at) = of(i).to_scale_rotation_translation();
            (at, turn, scale)
        })
        .collect()
}

/// Local transform of every node for the entity's animation state.
pub fn locals(sk: &Skeleton, m: &MeshRenderer, world: Option<&World>) -> Vec<Trs> {
    let mut pose: Vec<Trs> = main_clip(sk, m);
    let fade = m.anim.fade.clamp(0.0, 1.0);
    if fade > 0.0 {
        // cross-fade from the pose the model was in when the clip changed
        let prev = match m.anim.lying.as_ref().filter(|l| l.len() == pose.len()) {
            Some(lying) => lying.to_vec(),
            None => last_clip(sk, m),
        };
        pose = Skeleton::blend(&pose, &prev, fade);
    }
    if m.root_motion {
        // the entity carries the travel on the ground: keep the root over the origin
        if let Some(r) = sk.root_joint() {
            let parent = sk.parents[r].map(|p| sk.globals(&pose)[p]).unwrap_or(Mat4::IDENTITY);
            let rest = sk.globals(&sk.rest)[r].w_axis.truncate();
            let now = parent.transform_point3(pose[r].0);
            pose[r].0 = parent.inverse().transform_point3(Vec3::new(rest.x, now.y, rest.z));
        }
    }
    for l in &m.layers {
        let w = l.weight.clamp(0.0, 1.0);
        let Some(c) = sk.clip_index(&l.clip) else { continue };
        if w <= 0.0 {
            continue;
        }
        let layer = sk.locals(Some(c), sk.clip_time(Some(c), l.time, l.looping));
        let root = sk.node(&l.mask);
        if !l.mask.is_empty() && root.is_none() {
            continue; // a mask naming a bone this model lacks moves nothing
        }
        for i in 0..pose.len() {
            if let Some(r) = root {
                if !sk.is_under(i, r) {
                    continue;
                }
            }
            let (p, lp, rest) = (pose[i], layer[i], sk.rest[i]);
            pose[i] = if l.additive {
                let turn = Quat::IDENTITY.slerp((lp.1 * rest.1.inverse()).normalize(), w);
                (p.0 + (lp.0 - rest.0) * w, (turn * p.1).normalize(), p.2)
            } else {
                (p.0.lerp(lp.0, w), p.1.slerp(lp.1, w), p.2.lerp(lp.2, w))
            };
        }
    }
    if let Some(world) = world.filter(|_| uses_ik(m)) {
        apply_ik(sk, &mut pose, &m.ik, m.anim.look, m.anim.hands, world);
    }
    pose
}

// ----------------------------------------------------------------------
// finding bones by name
// ----------------------------------------------------------------------

/// The words of a bone's name, in small letters: `mixamorig:LeftUpLeg` has left, up and leg.
pub fn words(name: &str) -> Vec<String> {
    let chars: Vec<char> = name.rsplit(':').next().unwrap_or(name).chars().collect();
    let mut out = vec![String::new()];
    for (i, c) in chars.iter().enumerate() {
        let another = i.checked_sub(1).map(|i| chars[i]).is_some_and(|before| {
            // LegL, and the last capital of several: LArm
            let capital = c.is_uppercase() && (!before.is_uppercase() || chars.get(i + 1).is_some_and(|after| after.is_lowercase()));
            capital || before.is_ascii_digit() != c.is_ascii_digit()
        });
        if another || !c.is_alphanumeric() {
            out.push(String::new());
        }
        if c.is_alphanumeric() {
            out.last_mut().unwrap().extend(c.to_lowercase());
        }
    }
    out.retain(|w| !w.is_empty());
    out
}

/// `Some(true)` for left, `Some(false)` for right, from names like LeftFoot, foot_l, ShinL, Bip01 L Hand.
pub fn side(name: &str) -> Option<bool> {
    let words = words(name);
    let has = |word: &str, letter: &str| words.iter().any(|w| w.contains(word) || w == letter);
    if has("left", "l") {
        Some(true)
    } else {
        has("right", "r").then_some(false)
    }
}

fn find_bone(sk: &Skeleton, left: bool, words: &[&str], avoid: &[&str]) -> Option<usize> {
    sk.names.iter().position(|n| {
        let low = n.to_lowercase();
        side(n) == Some(left) && words.iter().any(|w| low.contains(w)) && !avoid.iter().any(|w| low.contains(w))
    })
}

/// (upper, lower, end) of a limb; `end` is `None` when the lower bone is the last one (its tip
/// is used). `explicit` names the foot/hand, or the shin/forearm.
pub fn limb(sk: &Skeleton, explicit: &str, left: bool, leg: bool) -> Option<(usize, usize, Option<usize>)> {
    let (ends, lowers): (&[&str], &[&str]) =
        if leg { (&["foot", "ankle"], &["shin", "calf", "lowerleg", "lower_leg", "knee"]) } else { (&["hand", "wrist"], &["forearm", "fore", "lowerarm", "lower_arm", "elbow"]) };
    let node = if explicit.is_empty() {
        find_bone(sk, left, ends, &["toe", "finger", "thumb", "index", "end"])
            .or_else(|| find_bone(sk, left, lowers, &[]))
            .or_else(|| {
                // Mixamo: LeftLeg is the shin, LeftUpLeg the thigh
                let word = if leg { "leg" } else { "arm" };
                sk.names.iter().enumerate().position(|(i, n)| {
                    let low = n.to_lowercase();
                    side(n) == Some(left) && low.contains(word) && !low.contains("up") && sk.parents[i].map(|p| sk.names[p].to_lowercase().contains(word)).unwrap_or(false)
                })
            })?
    } else {
        sk.node(explicit)?
    };
    let low = sk.names[node].to_lowercase();
    if ends.iter().any(|w| low.contains(w)) {
        let lower = sk.parents[node]?;
        Some((sk.parents[lower]?, lower, Some(node)))
    } else {
        Some((sk.parents[node]?, node, None))
    }
}

pub fn head(sk: &Skeleton, explicit: &str) -> Option<usize> {
    if !explicit.is_empty() {
        return sk.node(explicit);
    }
    sk.names
        .iter()
        .position(|n| n.rsplit(':').next().unwrap_or(n).eq_ignore_ascii_case("head"))
        .or_else(|| sk.names.iter().position(|n| {
            let l = n.to_lowercase();
            l.contains("head") && !l.contains("top") && !l.contains("end")
        }))
}

// ----------------------------------------------------------------------
// solving
// ----------------------------------------------------------------------

fn rot_of(m: &Mat4) -> Quat {
    m.to_scale_rotation_translation().1
}

fn parent_rot(sk: &Skeleton, globals: &[Mat4], i: usize) -> Quat {
    sk.parents[i].map(|p| rot_of(&globals[p])).unwrap_or(Quat::IDENTITY)
}

/// Turns node `i` by `turn` (in model space) by changing its local rotation.
fn turn_global(sk: &Skeleton, pose: &mut [Trs], globals: &[Mat4], i: usize, turn: Quat) {
    let pr = parent_rot(sk, globals, i);
    let g = pr * pose[i].1;
    pose[i].1 = (pr.inverse() * turn * g).normalize();
}

fn effector(_sk: &Skeleton, pose: &[Trs], globals: &[Mat4], lower: usize, end: Option<usize>) -> Vec3 {
    match end {
        Some(e) => globals[e].w_axis.truncate(),
        // the lower bone is as long as the upper one
        None => globals[lower].transform_point3(pose[lower].0),
    }
}

/// Two-bone inverse kinematics: bends `upper` and `lower` so the effector reaches `target`
/// (model space), keeping the bend on the side it already has (or towards `pole`).
fn two_bone(sk: &Skeleton, pose: &mut Vec<Trs>, upper: usize, lower: usize, end: Option<usize>, target: Vec3, pole: Vec3, w: f32) {
    let globals = sk.globals(pose);
    let a = globals[upper].w_axis.truncate();
    let b = globals[lower].w_axis.truncate();
    let c = effector(sk, pose, &globals, lower, end);
    let t = c.lerp(target, w.clamp(0.0, 1.0));
    let (lab, lcb) = (a.distance(b), b.distance(c));
    if lab < 1e-5 || lcb < 1e-5 {
        return;
    }
    let lat = a.distance(t).clamp(0.01, lab + lcb - 1e-3);
    let ang = |u: Vec3, v: Vec3| u.normalize_or_zero().dot(v.normalize_or_zero()).clamp(-1.0, 1.0).acos();
    let ac_ab_0 = ang(c - a, b - a);
    let ba_bc_0 = ang(a - b, c - b);
    let ac_at_0 = ang(c - a, t - a);
    let ac_ab_1 = ((lcb * lcb - lab * lab - lat * lat) / (-2.0 * lab * lat)).clamp(-1.0, 1.0).acos();
    let ba_bc_1 = ((lat * lat - lab * lab - lcb * lcb) / (-2.0 * lab * lcb)).clamp(-1.0, 1.0).acos();
    let mut axis0 = (c - a).cross(b - a);
    if axis0.length_squared() < 1e-8 {
        axis0 = (c - a).cross(pole); // straight limb: bend towards the pole
    }
    let axis0 = axis0.normalize_or(Vec3::X);
    let axis1 = (c - a).cross(t - a).normalize_or_zero();
    turn_global(sk, pose, &globals, upper, Quat::from_axis_angle(axis0, ac_ab_1 - ac_ab_0));
    let globals2 = sk.globals(pose);
    turn_global(sk, pose, &globals2, lower, Quat::from_axis_angle(axis0, ba_bc_1 - ba_bc_0));
    if axis1 != Vec3::ZERO {
        let globals3 = sk.globals(pose);
        turn_global(sk, pose, &globals3, upper, Quat::from_axis_angle(axis1, ac_at_0));
    }
}

fn apply_ik(sk: &Skeleton, pose: &mut Vec<Trs>, ik: &IkSettings, look: Option<glam::Vec3>, hands: [Option<Vec3>; 2], world: &World) {
    let w = ik.weight.clamp(0.0, 1.0);
    let to_model = world.world.inverse();
    let up_world = Vec3::Y;
    // feet: the animation is made for flat ground at the model's origin; each foot moves by
    // how far the ground under it is from there, and the hips drop for the lower foot
    if ik.feet {
        let legs: Vec<(usize, usize, Option<usize>)> =
            [(&ik.left_foot, true), (&ik.right_foot, false)].into_iter().filter_map(|(n, l)| limb(sk, n, l, true)).collect();
        let globals = sk.globals(pose);
        let base_y = world.world.transform_point3(Vec3::ZERO).y;
        let mut plans = vec![];
        for &(upper, lower, end) in &legs {
            let foot = world.world.transform_point3(effector(sk, pose, &globals, lower, end));
            let from = Vec3::new(foot.x, base_y.max(foot.y) + ik.max_step, foot.z);
            let Some(ground) = (world.ground)(from, ik.max_step * 2.0 + ik.foot_height + (foot.y - base_y).max(0.0)) else { continue };
            let shift = (ground - base_y).clamp(-ik.max_step, ik.max_step);
            // keep the lift of the animation, never below the ground
            let target_y = (foot.y + shift).max(ground + ik.foot_height);
            plans.push((upper, lower, end, Vec3::new(foot.x, target_y, foot.z), target_y - foot.y));
        }
        let drop = plans.iter().map(|p| p.4).fold(0.0f32, f32::min) * w;
        if drop < 0.0 {
            // move the hips (the parent both thighs hang from) down
            if let Some(hips) = legs.first().and_then(|l| sk.parents[l.0]) {
                let down = to_model.transform_vector3(up_world * drop);
                let parent = sk.parents[hips].map(|p| globals[p].inverse()).unwrap_or(Mat4::IDENTITY);
                pose[hips].0 += parent.transform_vector3(down);
            }
        }
        for (upper, lower, end, target, _) in plans {
            let t = to_model.transform_point3(target);
            two_bone(sk, pose, upper, lower, end, t, Vec3::NEG_Z, w);
        }
    }
    // hands reaching for world points
    for (i, target) in hands.iter().enumerate() {
        let Some(target) = target else { continue };
        if let Some((upper, lower, end)) = limb(sk, "", i == 0, false) {
            two_bone(sk, pose, upper, lower, end, to_model.transform_point3(*target), Vec3::Z, w);
        }
    }
    // the head turns to the look target, up to the limit
    if let (true, Some(target)) = (ik.look, look) {
        if let Some(h) = head(sk, &ik.head) {
            let globals = sk.globals(pose);
            let rest = sk.globals(&sk.rest);
            let pos = globals[h].w_axis.truncate();
            let want = (to_model.transform_point3(target) - pos).normalize_or_zero();
            // where the face points now: the model's forward (-Z) turned like the head since rest
            let now = (rot_of(&globals[h]) * rot_of(&rest[h]).inverse()) * Vec3::NEG_Z;
            if want != Vec3::ZERO {
                let full = Quat::from_rotation_arc(now.normalize(), want);
                let (axis, angle) = full.to_axis_angle();
                let limit = ik.look_limit.to_radians().max(0.0);
                let turn = Quat::from_axis_angle(axis, angle.min(limit) * w);
                turn_global(sk, pose, &globals, h, turn);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::{AnimLayer, MeshRenderer, Shape};

    fn knight() -> std::sync::Arc<Skeleton> {
        let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("template/ashen/knight.gltf");
        crate::assets::load_model(&p).unwrap().skeleton.unwrap()
    }

    fn mesh(clip: &str) -> MeshRenderer {
        let mut m = MeshRenderer::primitive(Shape::Cube);
        m.animation = clip.into();
        m
    }

    #[test]
    fn root_motion_moves_the_entity_and_keeps_the_root_over_it() {
        let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("template/ashen/knight.gltf");
        let model = crate::assets::load_model(&p).unwrap();
        crate::assets::register_clips("test/knight_rm.gltf", &model);
        let sk = model.skeleton.clone().unwrap();
        let len = sk.duration(sk.clip_index("Die"));
        let mut m = mesh("Die");
        m.model = Some("test/knight_rm.gltf".into());
        m.anim_loop = false;
        m.root_motion = true;
        let mut travel = Vec3::ZERO;
        let mut t = 0.0;
        while t < len + 0.5 {
            travel += m.advance_animation(0.02);
            t += 0.02;
        }
        // Die carries the hips 0.5 m forward (+Z in the clip); only ground travel is taken
        assert!((travel.z - 0.5).abs() < 0.02 && travel.y == 0.0, "travel {travel}");
        // and the pose keeps the hips over the origin while they still drop
        let r = sk.root_joint().unwrap();
        let g = sk.globals(&locals(&sk, &m, None));
        let hips = g[r].w_axis.truncate();
        assert!(hips.z.abs() < 1e-3 && hips.y < 0.5, "hips {hips}");

        // a looping clip adds a full lap each time it wraps (Walk is in place: no travel)
        let mut w = mesh("Walk");
        w.model = Some("test/knight_rm.gltf".into());
        w.root_motion = true;
        let mut walk = Vec3::ZERO;
        for _ in 0..200 {
            walk += w.advance_animation(0.02);
        }
        assert!(walk.length() < 1e-3);
    }

    #[test]
    fn a_2d_mix_weights_clips_by_distance() {
        use crate::animator::{weights_2d, BlendPoint};
        let pts: Vec<BlendPoint> = [("Idle", 0.0, 0.0), ("Walk", 0.0, 1.0), ("Run", 0.0, 2.0)].iter().map(|(c, x, y)| BlendPoint { clip: c.to_string(), x: *x, y: *y }).collect();
        assert_eq!(weights_2d(&pts, [0.0, 1.0]), vec![0.0, 1.0, 0.0]);
        let w = weights_2d(&pts, [0.0, 1.5]);
        assert!((w.iter().sum::<f32>() - 1.0).abs() < 1e-5 && w[1] > w[0] && (w[1] - w[2]).abs() < 1e-5);
        // one clip in a mix is that clip
        let sk = knight();
        let mut a = mesh("Walk");
        a.anim.time = 0.4;
        let mut b = mesh("Walk");
        b.mix = vec![("Walk".into(), 1.0)];
        b.anim.time = 0.4;
        for (x, y) in locals(&sk, &a, None).iter().zip(locals(&sk, &b, None)) {
            assert!(x.1.angle_between(y.1) < 1e-4);
        }
    }

    #[test]
    fn bones_are_found_by_name() {
        for (n, s) in [("LeftFoot", Some(true)), ("mixamorig:RightHand", Some(false)), ("foot_l", Some(true)), ("ShinR", Some(false)), ("L_Hand", Some(true)), ("Head", None), ("Hips", None)] {
            assert_eq!(side(n), s, "{n}");
        }
        for (n, s) in [("Bip001 L Thigh", Some(true)), ("DEF-shin.R.001", Some(false)), ("LArm", Some(true)), ("leftfoot", Some(true)), ("Skull", None), ("IKTarget", None)] {
            assert_eq!(side(n), s, "{n}");
        }
        assert_eq!(words("mixamorig9:LeftHandThumb1"), ["left", "hand", "thumb", "1"]);
        assert_eq!(words("upperarm_twist_01_l"), ["upperarm", "twist", "01", "l"]);
        let sk = knight();
        let name = |i: usize| sk.names[i].as_str();
        let (u, l, e) = limb(&sk, "", true, true).unwrap();
        assert_eq!((name(u), name(l), e), ("LegL", "ShinL", None));
        let (u, l, _) = limb(&sk, "", false, false).unwrap();
        assert_eq!((name(u), name(l)), ("ArmR", "ForeR"));
        assert_eq!(head(&sk, "").map(name), Some("Head"));
    }

    #[test]
    fn walk_and_run_mix_and_layers_follow_their_mask() {
        let sk = knight();
        let walk = locals(&sk, &mesh("Walk"), None);
        let mut m = mesh("Walk");
        m.blend_clip = "Run".into();
        m.blend = 1.0;
        m.anim.time = 0.3;
        let run_only = {
            let mut r = mesh("Run");
            // same phase: 0.3 s of Walk is the same fraction of Run
            let (dw, dr) = (sk.duration(sk.clip_index("Walk")), sk.duration(sk.clip_index("Run")));
            r.anim.time = 0.3 / dw * dr;
            locals(&sk, &r, None)
        };
        let mixed = locals(&sk, &m, None);
        for (a, b) in mixed.iter().zip(&run_only) {
            assert!(a.1.angle_between(b.1) < 1e-3, "blend 1 is the second clip, in step");
        }
        // an attack layer masked to the right arm leaves the legs walking
        let mut m = mesh("Walk");
        let mut l = AnimLayer::new("Attack1");
        l.mask = "ArmR".into();
        l.time = 0.2;
        m.layers.push(l);
        let layered = locals(&sk, &m, None);
        let attack = locals(&sk, &{
            let mut a = mesh("Attack1");
            a.anim.time = 0.2;
            a
        }, None);
        let (leg, arm) = (sk.node("LegL").unwrap(), sk.node("ForeR").unwrap());
        assert!(layered[leg].1.angle_between(walk[leg].1) < 1e-4);
        assert!(layered[arm].1.angle_between(attack[arm].1) < 1e-4);
    }

    #[test]
    fn feet_reach_a_step_and_the_head_looks_at_a_target() {
        let sk = knight();
        let mut m = mesh("");
        m.ik.feet = true;
        m.ik.look = true;
        // the ground is 0.2 m higher under the left foot (x < 0)
        let ground = |p: Vec3, _max: f32| Some(if p.x < 0.0 { 0.2 } else { 0.0 });
        let world = World { world: Mat4::IDENTITY, ground: &ground };
        let flat = sk.globals(&locals(&sk, &m, None));
        let pose = locals(&sk, &m, Some(&world));
        let g = sk.globals(&pose);
        let (_, shin_l, _) = limb(&sk, "", true, true).unwrap();
        let (_, shin_r, _) = limb(&sk, "", false, true).unwrap();
        let foot = |g: &[Mat4], shin: usize, pose: &[Trs]| effector(&sk, pose, g, shin, None);
        let rest = locals(&sk, &m, None);
        let (l0, l1) = (foot(&flat, shin_l, &rest), foot(&g, shin_l, &pose));
        let (r0, r1) = (foot(&flat, shin_r, &rest), foot(&g, shin_r, &pose));
        assert!((l1.y - l0.y - 0.2).abs() < 0.02, "left foot up the step: {} -> {}", l0.y, l1.y);
        assert!((r1.y - r0.y).abs() < 0.02, "right foot stays: {} -> {}", r0.y, r1.y);
        assert!(Vec3::new(l1.x, 0.0, l1.z).distance(Vec3::new(l0.x, 0.0, l0.z)) < 0.03);

        // a target to the side: the head turns towards it, never more than the limit
        m.anim.look = Some(Vec3::new(-5.0, 1.6, 0.0));
        m.ik.feet = false;
        let pose = locals(&sk, &m, Some(&world));
        let h = sk.node("Head").unwrap();
        let face = rot_of(&sk.globals(&pose)[h]) * rot_of(&sk.globals(&sk.rest)[h]).inverse() * Vec3::NEG_Z;
        assert!(face.x < -0.8, "looks to the left side: {face}");
        m.anim.look = Some(Vec3::new(0.0, 1.6, 5.0)); // right behind
        let pose = locals(&sk, &m, Some(&world));
        let face = rot_of(&sk.globals(&pose)[h]) * rot_of(&sk.globals(&sk.rest)[h]).inverse() * Vec3::NEG_Z;
        let turned = face.angle_between(Vec3::NEG_Z).to_degrees();
        assert!((turned - 70.0).abs() < 1.0, "limited to 70 degrees: {turned}");

        // a hand reaches a point within its length
        m.anim.look = None;
        let (u, l, e) = limb(&sk, "", false, false).unwrap();
        let shoulder = sk.globals(&rest)[u].w_axis.truncate();
        let target = shoulder + Vec3::new(0.1, 0.0, -0.4);
        m.anim.hands[1] = Some(target);
        let pose = locals(&sk, &m, Some(&world));
        let hand = effector(&sk, &pose, &sk.globals(&pose), l, e);
        assert!(hand.distance(target) < 0.02, "hand at {hand}, target {target}");
    }
}
