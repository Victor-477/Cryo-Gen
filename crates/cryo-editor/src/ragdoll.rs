//! Rag dolls: a rigged model that falls, its bones moved by the physics instead of by its clips.
//!
//! Nothing has to be prepared: the bodies come from the model itself. Each bone of some size gets
//! one in the shape of what it moves (small ones, like fingers, go along with the one before),
//! hung from the next at its joint, and it bends as far as it does in the clips of the model.

use crate::assets::ModelData;
use crate::physics_rapier::{gq, gv, pose, rv};
use crate::scene::Scene;
use crate::skel::Skeleton;
use glam::{Mat3, Mat4, Quat, Vec3};
use rapier3d::prelude as rp;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, Weak};

/// The most pieces a body is made of.
const MOST: usize = 24;

/// A bone, with the small ones after it, that falls as one piece.
pub struct Part {
    pub node: usize,
    /// The piece that it hangs from.
    pub parent: Option<usize>,
    /// The corners of what it moves, in the space of the bone.
    corners: Vec<Vec3>,
    bend: Bend,
}

/// How a bone turns around the one that it hangs from.
#[derive(Clone, Debug)]
pub struct Bend {
    /// Its axes in the space of the bone before, and in its own. The first one is what a hinge turns
    /// around, or where the bone points to: at the middle of how far it goes, and now.
    before: Quat,
    own: Quat,
    /// How far it turns around the first axis, in radians.
    turn: [f32; 2],
    /// How far it points away from the middle. A hinge does not.
    swing: Option<f32>,
}

/// The pieces that a rigged model falls apart into.
pub struct Rig {
    pub skeleton: Arc<Skeleton>,
    pub parts: Vec<Part>,
}

// ----------------------------------------------------------------------
// From the model
// ----------------------------------------------------------------------

struct Known {
    model: Weak<ModelData>,
    /// Worked out when it falls for the first time. Inside, `None` is a model without bones.
    rig: Option<Option<Arc<Rig>>>,
}

/// The models that were loaded, by file.
static KNOWN: OnceLock<Mutex<HashMap<PathBuf, Known>>> = OnceLock::new();

/// Remembers a model that was loaded, or loaded again (done by `Assets::model`).
pub fn remember(file: &Path, model: &Arc<ModelData>) {
    if let Ok(mut known) = KNOWN.get_or_init(Default::default).lock() {
        known.insert(file.to_path_buf(), Known { model: Arc::downgrade(model), rig: None });
    }
}

/// The pieces of the model in a file, or `None` if it has no bones.
pub fn rig(file: &Path) -> Option<Arc<Rig>> {
    let known = KNOWN.get_or_init(Default::default);
    let model = match known.lock().ok()?.get(file) {
        Some(Known { rig: Some(rig), .. }) => return rig.clone(),
        found => found.and_then(|k| k.model.upgrade()),
    };
    let model = model.or_else(|| crate::assets::load_model(file).ok().map(Arc::new));
    let rig = model.as_deref().and_then(Rig::of).map(Arc::new);
    let seen = Known { model: model.as_ref().map(Arc::downgrade).unwrap_or_default(), rig: Some(rig.clone()) };
    known.lock().ok()?.insert(file.to_path_buf(), seen);
    rig
}

impl Rig {
    pub fn of(model: &ModelData) -> Option<Rig> {
        let skeleton = model.skeleton.clone()?;
        let sk = &*skeleton;
        let rest = sk.globals(&sk.rest);
        // what each bone moves: the corners that follow it more than any other, in its own space
        let mut moved: Vec<Vec<Vec3>> = vec![vec![]; rest.len()];
        for skin in model.subs.iter().filter_map(|s| s.skin.as_ref()) {
            let Some(bones) = sk.skins.get(skin.skin) else { continue };
            for ((at, joints), weights) in skin.positions.iter().zip(&skin.joints).zip(&skin.weights) {
                let most = (0..4).fold(0, |a, b| if weights[b] > weights[a] { b } else { a });
                let bone = joints[most] as usize;
                let Some((&node, bind)) = bones.joints.get(bone).zip(bones.inverse_bind.get(bone)) else { continue };
                if weights[most] > 0.0 && node < moved.len() {
                    moved[node].push(bind.transform_point3(*at));
                }
            }
        }
        // (a few hundred corners tell the shape of a bone as well as thousands)
        moved.iter_mut().for_each(|all| *all = outline(all));
        let all = || moved.iter().zip(&rest).flat_map(|(corners, at)| corners.iter().map(|c| at.transform_point3(*c)));
        let (low, high) = all().fold((Vec3::INFINITY, Vec3::NEG_INFINITY), |(low, high), p| (low.min(p), high.max(p)));
        let size = (high - low).max_element();
        if !size.is_finite() || size <= 0.0 {
            return None;
        }
        // bones shorter than this go along with the one before
        let mut least = 0.08 * size;
        let mut pieces = pieces(sk, &rest, &moved, least);
        while pieces.len() > MOST {
            least *= 1.25;
            pieces = self::pieces(sk, &rest, &moved, least);
        }
        let bends = bends(sk, &rest, &pieces);
        let parts = pieces.into_iter().zip(bends).map(|(p, bend)| Part { node: p.node, parent: p.parent, corners: p.corners, bend }).collect();
        Some(Rig { skeleton, parts })
    }
}

struct Piece {
    node: usize,
    parent: Option<usize>,
    corners: Vec<Vec3>,
}

/// The farthest corners in many directions: few, with nearly the same shape around them.
fn outline(corners: &[Vec3]) -> Vec<Vec3> {
    if corners.len() <= 8 {
        return corners.to_vec();
    }
    let mut out: Vec<Vec3> = vec![];
    for x in -1..=1 {
        for y in -1..=1 {
            for z in -1..=1 {
                let way = Vec3::new(x as f32, y as f32, z as f32);
                if way != Vec3::ZERO {
                    let far = corners.iter().fold(corners[0], |a, b| if b.dot(way) > a.dot(way) { *b } else { a });
                    if !out.contains(&far) {
                        out.push(far);
                    }
                }
            }
        }
    }
    out
}

/// Chooses the bones that get a body, each one after the one that it hangs from.
fn pieces(sk: &Skeleton, rest: &[Mat4], moved: &[Vec<Vec3>], least: f32) -> Vec<Piece> {
    let place = |n: usize| rest[n].w_axis.truncate();
    let above = |n: usize| std::iter::successors(sk.parents[n], |p| sk.parents[*p]);
    let mut corners: Vec<Vec<Vec3>> = moved.to_vec();
    // the chosen ones that hang from each bone, also through others that were left out
    let mut hang: Vec<Vec<usize>> = vec![vec![]; rest.len()];
    let mut chosen: Vec<usize> = vec![];
    for &n in sk.order.iter().rev() {
        if corners[n].is_empty() && hang[n].is_empty() {
            continue;
        }
        let far = |all: &mut dyn Iterator<Item = Vec3>| all.map(|p| p.distance(place(n))).fold(0.0, f32::max);
        let long = if hang[n].is_empty() { far(&mut corners[n].iter().map(|c| rest[n].transform_point3(*c))) } else { far(&mut hang[n].iter().map(|h| place(*h))) };
        let name = sk.names[n].to_lowercase();
        let collar = !hang[n].is_empty() && long < 1.5 * least && ["shoulder", "clavicle", "collar"].iter().any(|w| name.contains(w));
        // (the first of all holds the others together, whatever its size)
        let first = !above(n).any(|p| !moved[p].is_empty());
        if corners[n].len() >= 4 && (first || long >= least && !collar) {
            chosen.push(n);
            if let Some(p) = sk.parents[n] {
                hang[p].push(n);
            }
        } else if let Some(p) = sk.parents[n] {
            let to = rest[p].inverse() * rest[n];
            let along: Vec<Vec3> = corners[n].iter().map(|c| to.transform_point3(*c)).filter(|c| c.is_finite()).collect();
            corners[p].extend(along);
            let hung = std::mem::take(&mut hang[n]);
            hang[p].extend(hung);
        }
    }
    chosen.reverse();
    let index = |n: usize| chosen.iter().position(|c| *c == n);
    chosen.iter().map(|&n| Piece { node: n, parent: above(n).find_map(index), corners: outline(&corners[n]) }).collect()
}

/// The same turn by the short way: every one can be written in two ways.
fn short(q: Quat) -> Quat {
    if q.w < 0.0 { -q } else { q }.normalize()
}

/// How far a turn goes around X, whatever it does to the other sides.
fn around_x(q: Quat) -> f32 {
    let q = short(q);
    2.0 * q.x.atan2(q.w)
}

/// A turn as an axis as long as its angle.
fn turn_vector(q: Quat) -> Vec3 {
    short(q).to_scaled_axis()
}

fn turn_of(m: &Mat4) -> Quat {
    m.to_scale_rotation_translation().1
}

/// How far each piece bends: as in the clips of the model, and a little more, since who falls has no
/// strength to hold on.
fn bends(sk: &Skeleton, rest: &[Mat4], pieces: &[Piece]) -> Vec<Bend> {
    // how each one is turned in relation to the one before, at rest and all along the clips
    let between = |at: &[Mat4], p: &Piece| p.parent.map(|before| (turn_of(&at[pieces[before].node]).inverse() * turn_of(&at[p.node])).normalize()).unwrap_or_default();
    let still: Vec<Quat> = pieces.iter().map(|p| between(rest, p)).collect();
    let mut seen: Vec<Vec<Quat>> = vec![vec![]; pieces.len()];
    let long: f32 = sk.clips.iter().map(|c| c.duration).sum();
    let every = (long / 400.0).max(1.0 / 12.0);
    for (i, clip) in sk.clips.iter().enumerate() {
        for k in 0..=(clip.duration / every).ceil() as usize {
            let at = sk.globals(&sk.locals(Some(i), (k as f32 * every).min(clip.duration)));
            for ((p, still), seen) in pieces.iter().zip(&still).zip(&mut seen) {
                // (in the space of the one before)
                seen.push((between(&at, p) * still.inverse()).normalize());
            }
        }
    }
    let many = |n: usize| pieces.iter().filter(|p| p.parent == Some(n)).count() > 1;
    pieces
        .iter()
        .enumerate()
        .map(|(i, p)| {
            hinge(&seen[i], still[i]).unwrap_or_else(|| {
                // along the bone: to what hangs from it, or to the middle of what it moves
                let hung: Vec<Vec3> = pieces.iter().filter(|q| q.parent == Some(i)).map(|q| rest[q.node].w_axis.truncate()).collect();
                let own = p.corners.iter().map(|c| rest[p.node].transform_point3(*c));
                let ends: Vec<Vec3> = if hung.is_empty() { own.collect() } else { hung };
                let middle = ends.iter().sum::<Vec3>() / ends.len().max(1) as f32;
                let along = turn_of(&rest[p.node]).inverse() * (middle - rest[p.node].w_axis.truncate());
                // (the trunk is stiffer than what hangs from it)
                ball(&seen[i], still[i], along.normalize_or(Vec3::Y), if many(i) { 25.0 } else { 45.0 })
            })
        })
        .collect()
}

/// A knee, an elbow: a bone that turns around one axis and to one side only.
fn hinge(seen: &[Quat], still: Quat) -> Option<Bend> {
    let turns: Vec<Vec3> = seen.iter().map(|q| turn_vector(*q)).collect();
    // the axis that it turns around most
    let spread = turns.iter().fold(Mat3::ZERO, |m, t| m + Mat3::from_cols(*t * t.x, *t * t.y, *t * t.z));
    let mut axis = turns.iter().copied().fold(Vec3::ZERO, |a, b| if b.length_squared() > a.length_squared() { b } else { a }).normalize_or_zero();
    for _ in 0..16 {
        axis = (spread * axis).normalize_or_zero();
    }
    let along = |t: &Vec3| t.dot(axis);
    if turns.iter().map(along).sum::<f32>() < 0.0 {
        axis = -axis;
    }
    let along = |t: &Vec3| t.dot(axis);
    let (low, high) = turns.iter().map(along).fold((0f32, 0f32), |(low, high), x| (low.min(x), high.max(x)));
    let aside = turns.iter().map(|t| (*t - axis * along(t)).length()).fold(0.0, f32::max);
    let wide = high - low;
    if axis == Vec3::ZERO || wide < 35f32.to_radians() || -low > 0.2 * wide || aside > (0.25 * wide).max(8f32.to_radians()) {
        return None;
    }
    let before = Quat::from_rotation_arc(Vec3::X, axis);
    let most = (high * 1.2 + 0.25).clamp(100f32.to_radians(), 150f32.to_radians());
    Some(Bend { before, own: still.inverse() * before, turn: [low - 0.05, most], swing: None })
}

/// Any other joint: the bone points to every side, at least `free` degrees away from the middle of
/// where it does in the clips, and turns less around itself.
fn ball(seen: &[Quat], still: Quat, along: Vec3, free: f32) -> Bend {
    let ways: Vec<Vec3> = seen.iter().chain([&Quat::IDENTITY]).map(|q| *q * still * along).collect();
    // the middle: going to the farthest one, a little less each time
    let mut middle = ways[0];
    for i in 1..=64 {
        let far = ways.iter().fold(middle, |a, b| if b.dot(middle) < a.dot(middle) { *b } else { a });
        middle = (middle + (far - middle) / (i + 1) as f32).normalize_or(middle);
    }
    let before = Quat::from_rotation_arc(Vec3::X, middle);
    // (at rest it is not turned around itself)
    let own = still.inverse() * Quat::from_rotation_arc(middle, (still * along).normalize()) * before;
    let far = ways.iter().map(|w| w.angle_between(middle)).fold(0.0, f32::max);
    let swing = (far + 0.1).clamp(free.to_radians(), 110f32.to_radians());
    let least = (free * 0.6).to_radians();
    let (low, high) = seen.iter().map(|q| around_x(before.inverse() * *q * still * own)).fold((0.0, 0.0), |(low, high): (f32, f32), a| (low.min(a), high.max(a)));
    let most = 90f32.to_radians();
    Bend { before, own, turn: [(low - 0.1).clamp(-most, -least), (high + 0.1).clamp(least, most)], swing: Some(swing) }
}

// ----------------------------------------------------------------------
// In the world
// ----------------------------------------------------------------------

/// What a body of the physics belongs to, written in the bodies and shapes of Rapier: the object,
/// and for a piece of who fell, which piece (from 1) and which fall.
pub fn label(entity: u64, piece: usize, fall: u32) -> u128 {
    entity as u128 | (piece as u128 & 0xffff_ffff) << 64 | (fall as u128) << 96
}

/// Whether a label is of a piece of someone who fell.
pub fn is_piece(label: u128) -> bool {
    label >> 64 != 0
}

/// Someone who fell.
pub struct Doll {
    /// The model that it fell with, as the scene names it.
    pub file: Option<String>,
    rig: Arc<Rig>,
    bodies: Vec<rp::RigidBodyHandle>,
    /// The piece that takes each bone along, and where it is from that piece.
    bones: Vec<(usize, Mat4)>,
    /// Where each piece hangs from the one before.
    hangs: Vec<Vec3>,
    /// The object that goes where the model goes: the one with its body, or the model itself.
    pub owner: u64,
    /// The heaviest piece, and where the owner is from there.
    main: usize,
    away: Vec3,
    /// The pieces that may touch each piece, one bit each: not the ones beside it, nor the ones that
    /// were inside each other from the start.
    meet: Vec<u32>,
    /// What the owner has inside: none of it gets in the way of the pieces.
    inside: HashSet<u64>,
    fall: u32,
    /// How much all of it weighs, and what it touches.
    pub mass: f32,
    groups: rp::InteractionGroups,
    /// Where the owner was put last, to notice when a script moves it.
    placed: Vec3,
    /// The pose that was given to the model last, and where the model was then.
    given: (u64, Mat4),
}

/// Where the bones of a model that fell are (not saved with the scene).
#[derive(Clone, Debug, PartialEq)]
pub struct Limp {
    /// Every node of the skeleton, in the space of the model.
    pub bones: Arc<Vec<Mat4>>,
    /// A number that is never the same for two poses.
    pub mark: u64,
}

impl Limp {
    pub fn new(bones: Vec<Mat4>) -> Limp {
        Limp { bones: Arc::new(bones), mark: new_mark() }
    }
}

fn new_mark() -> u64 {
    static LAST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    LAST.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// The smallest solid shape around some corners.
fn shape_around(corners: &[Vec3]) -> rp::SharedShape {
    let points: Vec<_> = corners.iter().map(|c| rv(*c)).collect();
    let (low, high) = corners.iter().fold((Vec3::INFINITY, Vec3::NEG_INFINITY), |(low, high), p| (low.min(*p), high.max(*p)));
    let thin = 0.01;
    if (high - low).min_element() > thin {
        if let Some(shape) = rp::SharedShape::convex_hull(&points).filter(|s| s.mass_properties(1.0).mass() > thin.powi(3)) {
            return shape;
        }
    }
    // flat like a cloth, or thin like a rod: a box
    let half = ((high - low) * 0.5).max(Vec3::splat(thin));
    let around = rp::SharedShape::cuboid(half.x, half.y, half.z);
    rp::SharedShape::compound(vec![(pose((low + high) * 0.5, Quat::IDENTITY), around)])
}

/// How heavy the pieces are in relation to each other: as big as they are, but from the main one
/// outwards none is heavier than the one before, nor less than a third of it. (Something light
/// between two heavy ones, like the arm of a hand with a big sword, does not hold them together.)
fn weights(parts: &[Part], volumes: &[f32], main: usize) -> Vec<f32> {
    let mut out = volumes.to_vec();
    let mut known = vec![main];
    let mut at = 0;
    while let Some(&from) = known.get(at) {
        for i in 0..parts.len() {
            if (parts[i].parent == Some(from) || parts[from].parent == Some(i)) && !known.contains(&i) {
                out[i] = volumes[i].max(out[from] / 3.0).min(out[from]);
                known.push(i);
            }
        }
        at += 1;
    }
    out
}

/// How a model falls: with what, from which pose, and how fast.
pub struct Fall<'a> {
    pub model: u64,
    pub owner: u64,
    pub rig: Arc<Rig>,
    /// Every node of the skeleton in the space of the model: now, and a moment ago (`dt` seconds).
    pub now: Vec<Mat4>,
    pub before: Vec<Mat4>,
    pub dt: f32,
    /// The speed of the owner, and the one it is thrown at.
    pub speed: Vec3,
    pub throw: Vec3,
    /// How much all of it weighs, if someone knows.
    pub mass: Option<f32>,
    pub groups: rp::InteractionGroups,
    pub scene: &'a Scene,
}

impl Doll {
    pub fn new(w: &mut rp::PhysicsWorld, fall: u32, f: Fall) -> Option<Doll> {
        let world = f.scene.world_matrix(f.model);
        let parts = &f.rig.parts;
        let at: Vec<Mat4> = f.now.iter().map(|m| world * *m).collect();
        let was: Vec<Mat4> = f.before.iter().map(|m| world * *m).collect();
        if parts.is_empty() || at.len() != f.rig.skeleton.names.len() || !at.iter().all(|m| m.is_finite()) {
            return None;
        }
        // the pieces, in their shapes
        let places: Vec<(Vec3, Quat, Vec3)> = parts.iter().map(|p| at[p.node].to_scale_rotation_translation()).collect();
        let shapes: Vec<rp::SharedShape> = parts.iter().zip(&places).map(|(p, (scale, ..))| shape_around(&p.corners.iter().map(|c| *c * *scale).collect::<Vec<_>>())).collect();
        let volumes: Vec<f32> = shapes.iter().map(|s| s.mass_properties(1.0).mass()).collect();
        let main = (0..parts.len()).fold(0, |a, b| if volumes[b] > volumes[a] { b } else { a });
        let shares = weights(parts, &volumes, main);
        let total: f32 = shares.iter().sum();
        let mass = f.mass.unwrap_or(total);
        // thrown, the top goes faster than the feet: it topples over
        let middles: Vec<Vec3> = shapes.iter().zip(&places).map(|(s, (_, rot, pos))| *pos + *rot * gv(s.mass_properties(1.0).local_com)).collect();
        let height = |p: &Vec3| p.y;
        let (low, high) = middles.iter().map(height).fold((f32::MAX, f32::MIN), |(a, b), y| (a.min(y), b.max(y)));
        let mut bodies = vec![];
        for (i, part) in parts.iter().enumerate() {
            let (_, rot, pos) = places[i];
            let (_, old_rot, old_pos) = was[part.node].to_scale_rotation_translation();
            // it goes on moving as the clip did
            let clip = |v: Vec3, most: f32| if f.dt > 0.0 && v.is_finite() { (v / f.dt).clamp_length_max(most) } else { Vec3::ZERO };
            let middle = middles[i];
            let old_middle = old_pos + old_rot * (rot.inverse() * (middle - pos));
            let turning = clip(turn_vector(rot * old_rot.inverse()), 15.0);
            let going = clip(middle - old_middle, 8.0);
            let top = if high - low > 0.1 { (middle.y - low) / (high - low) } else { 0.5 };
            let body = rp::RigidBodyBuilder::dynamic()
                .pose(pose(pos, rot))
                .angvel(rv(turning))
                .linear_damping(0.05)
                .angular_damping(1.0)
                .ccd_enabled(true)
                .additional_solver_iterations(8)
                .user_data(label(f.owner, i + 1, fall))
                .build();
            // (something long and thin would spin around itself at the lightest touch)
            let mut weight = shapes[i].mass_properties(1.0);
            weight.set_mass(mass * shares[i] / total, true);
            let inertia = gv(weight.principal_inertia());
            weight.inv_principal_inertia = rv(inertia.max(Vec3::splat(inertia.max_element() * 0.5)).recip());
            let shape = rp::ColliderBuilder::new(shapes[i].clone())
                .mass_properties(weight)
                .friction(0.8)
                .restitution(0.0)
                .collision_groups(f.groups)
                .active_hooks(rp::ActiveHooks::FILTER_CONTACT_PAIRS)
                .user_data(label(f.owner, i + 1, fall));
            let (body, _) = w.insert(body, shape);
            if let Some(b) = w.bodies.get_mut(body) {
                b.activation_mut().normalized_linear_threshold = 0.1;
                b.set_linvel(rv(f.speed + going + f.throw * (0.5 + top)), true);
            }
            bodies.push(body);
        }
        // hung from each other
        let mut hangs = vec![Vec3::ZERO; parts.len()];
        for (i, part) in parts.iter().enumerate() {
            let Some(before) = part.parent else { continue };
            let ((_, rot, pos), (_, before_rot, before_pos)) = (places[i], places[before]);
            hangs[i] = before_rot.inverse() * (pos - before_pos);
            let bend = &part.bend;
            let one = before_rot * bend.before;
            let turned = around_x(one.inverse() * rot * bend.own);
            // (never less than it is bent already: it would jump)
            let turn = [bend.turn[0].min(turned - 0.02), bend.turn[1].max(turned + 0.02)];
            let mut joint = rp::GenericJoint::new(if bend.swing.is_some() { rp::JointAxesMask::LOCKED_SPHERICAL_AXES } else { rp::JointAxesMask::LOCKED_REVOLUTE_AXES });
            let own = match bend.swing {
                Some(swing) => {
                    let now = (one * Vec3::X).angle_between(rot * bend.own * Vec3::X);
                    joint.coupled_axes = rp::JointAxesMask::ANG_Y | rp::JointAxesMask::ANG_Z;
                    joint.set_limits(rp::JointAxis::AngY, [-1.0, swing.max(now + 0.02)]);
                    bend.own
                }
                // (a hinge goes through the pose of now, that may be a little off it)
                None => rot.inverse() * one * Quat::from_rotation_x(turned),
            };
            // (what stops a turn pushes around the axis of the first body: the bone itself has to be that
            // one, or a raised arm would swing around instead of turning back)
            joint.set_limits(rp::JointAxis::AngX, [-turn[1], -turn[0]]);
            joint.set_local_frame1(pose(Vec3::ZERO, own)).set_local_frame2(pose(hangs[i], bend.before)).set_contacts_enabled(false);
            joint.softness = rp::SpringCoefficients::new(1000.0, 1.0);
            w.impulse_joints.insert(bodies[i], bodies[before], joint, true);
        }
        // every bone goes along with a piece
        let up = |n: usize| std::iter::successors(Some(n), |p| f.rig.skeleton.parents[*p]);
        let piece_of = |n: usize| up(n).find_map(|n| parts.iter().position(|p| p.node == n));
        let bones = (0..at.len())
            .map(|n| {
                // (the ones before the first piece go along with the main one)
                let piece = piece_of(n).unwrap_or(main);
                let (_, rot, pos) = places[piece];
                (piece, Mat4::from_rotation_translation(rot, pos).inverse() * at[n])
            })
            .collect();
        let owner = f.scene.world_matrix(f.owner).w_axis.truncate();
        let (_, rot, pos) = places[main];
        Some(Doll {
            file: f.scene.get(f.model).and_then(|e| e.mesh.as_ref()).and_then(|m| m.model.clone()),
            meet: meetings(parts, &shapes, &places),
            rig: f.rig.clone(),
            bodies,
            bones,
            hangs,
            owner: f.owner,
            main,
            away: rot.inverse() * (owner - pos),
            inside: f.scene.subtree(f.owner).into_iter().collect(),
            fall,
            mass,
            groups: f.groups,
            placed: owner,
            given: (0, Mat4::IDENTITY),
        })
    }

    pub fn remove(self, w: &mut rp::PhysicsWorld) {
        for b in self.bodies {
            w.remove_body_with_colliders(b, true);
        }
    }

    pub fn bodies(&self) -> impl Iterator<Item = rp::RigidBodyHandle> + '_ {
        self.bodies.iter().copied()
    }

    /// Whether it did not come to rest yet.
    pub fn moves(&self, w: &rp::PhysicsWorld) -> bool {
        self.bodies.iter().any(|b| w.bodies.get(*b).is_some_and(|b| b.is_enabled() && !b.is_sleeping()))
    }

    /// Whether a label is of a piece of this one.
    pub fn is_mine(&self, label: u128) -> bool {
        is_piece(label) && (label >> 96) as u32 == self.fall
    }

    /// Whether two pieces of it (by their labels) stop each other.
    pub fn meet(&self, a: u128, b: u128) -> bool {
        let piece = |label: u128| (label >> 64) as u32 as usize - 1;
        self.meet.get(piece(a)).is_some_and(|with| with >> piece(b) & 1 == 1)
    }

    /// Whether something is worn or held by who fell.
    pub fn holds(&self, entity: u64) -> bool {
        self.inside.contains(&entity)
    }

    /// Whether it is where a ray finds it and the world stops it (not while the model is hidden).
    pub fn show(&self, w: &mut rp::PhysicsWorld, visible: bool) {
        for b in &self.bodies {
            let Some(b) = w.bodies.get_mut(*b).filter(|b| b.is_enabled() != visible) else { continue };
            b.set_enabled(visible);
            // (rays look at the shapes, that would only know in the next step)
            for c in b.colliders() {
                w.colliders.get_mut(*c).into_iter().for_each(|c| c.set_enabled(visible));
            }
        }
    }

    /// The friction of the joints: neighbours stop turning over each other after a while (a head that
    /// hangs would swing for ever), and the body as a whole goes on as it goes.
    pub fn stiffen(&self, w: &mut rp::PhysicsWorld, dt: f32) {
        let less = 1.0 - (-8.0 * dt).exp();
        for (part, body) in self.rig.parts.iter().zip(&self.bodies) {
            let Some(before) = part.parent.map(|p| self.bodies[p]) else { continue };
            let of = |b: rp::RigidBodyHandle| w.bodies.get(b).filter(|b| b.is_enabled() && !b.is_sleeping()).map(|b| (gv(b.angvel()), b.mass()));
            let (Some((mine, light)), Some((its, heavy))) = (of(*body), of(before)) else { continue };
            let change = (mine - its) * less / (light + heavy);
            for (b, speed) in [(*body, mine - change * heavy), (before, its + change * light)] {
                if let Some(b) = w.bodies.get_mut(b) {
                    b.set_angvel(rv(speed), false);
                }
            }
        }
    }

    /// Adds to the speed of every piece.
    pub fn add_speed(&self, w: &mut rp::PhysicsWorld, more: Vec3) {
        for b in &self.bodies {
            if let Some(b) = w.bodies.get_mut(*b) {
                let speed = b.linvel();
                b.set_linvel(speed + rv(more), true);
            }
        }
    }

    pub fn spin(&self, w: &mut rp::PhysicsWorld, torque: Vec3) {
        if let Some(b) = w.bodies.get_mut(self.bodies[self.main]) {
            b.apply_torque_impulse(rv(torque), true);
        }
    }

    /// Goes along when a script puts the owner somewhere else. Says which bodies are in a new place.
    pub fn go_along(&mut self, w: &mut rp::PhysicsWorld, scene: &Scene) -> Vec<rp::RigidBodyHandle> {
        let at = scene.world_matrix(self.owner).w_axis.truncate();
        let way = at - self.placed;
        if way.length_squared() < 1e-6 || !way.is_finite() {
            return vec![];
        }
        for b in &self.bodies {
            if let Some(b) = w.bodies.get_mut(*b) {
                let to = b.translation() + rv(way);
                b.set_translation(to, true);
            }
        }
        self.placed = at;
        self.bodies.clone()
    }

    /// Writes where the pieces went into the scene: the owner goes along, and the model gets its pose.
    pub fn write(&mut self, w: &rp::PhysicsWorld, scene: &mut Scene, model: u64) {
        let Some(main) = w.bodies.get(self.bodies[self.main]) else { return };
        let at = gv(main.translation()) + gq(*main.rotation()) * self.away;
        let back = scene.parent_inverse(self.owner);
        let Some(e) = scene.get_mut(self.owner) else { return };
        if let Some(p) = &mut e.physics {
            p.velocity = gv(main.linvel());
            p.angular = Vec3::ZERO;
        }
        // (lying still, not even the last digits change)
        if let Some(back) = back.filter(|_| at.is_finite() && at.distance_squared(self.placed) > 1e-10) {
            e.position = back.transform_point3(at);
            // (as it reads from the scene: what a script does next is measured from here)
            self.placed = scene.world_matrix(self.owner).w_axis.truncate();
        }
        let world = scene.world_matrix(model);
        let has = scene.get(model).and_then(|e| e.mesh.as_ref()).and_then(|m| m.anim.limp.as_ref()).map(|l| (l.mark, world));
        if has == Some(self.given) && self.bodies.iter().all(|b| w.bodies.get(*b).is_none_or(|b| b.is_sleeping())) {
            return;
        }
        let bones = Arc::new(self.pose(w, world));
        self.given = (new_mark(), world);
        if let Some(m) = scene.get_mut(model).and_then(|e| e.mesh.as_mut()) {
            m.anim.limp = Some(Limp { bones, mark: self.given.0 });
        }
    }

    /// Every node of the skeleton in the space of the model, that is at `world`.
    fn pose(&self, w: &rp::PhysicsWorld, world: Mat4) -> Vec<Mat4> {
        let mut places: Vec<Mat4> = vec![];
        for (i, b) in self.bodies.iter().enumerate() {
            let (turn, at) = w.bodies.get(*b).map(|b| (gq(*b.rotation()), gv(b.translation()))).unwrap_or_default();
            // (a hard hit pulls the joints apart for a moment: in the picture they hold)
            let at = self.rig.parts[i].parent.map_or(at, |before| places[before].transform_point3(self.hangs[i]));
            places.push(Mat4::from_rotation_translation(turn, at));
        }
        let back = crate::scene::inverse_of(world).unwrap_or(Mat4::IDENTITY);
        self.bones.iter().map(|(piece, from)| back * places[*piece] * *from).collect()
    }

    /// Puts the owner on its feet where it lies, and gives the model the pose to get up from. It looks
    /// to where it did before: in some games scripts turn the model, in others the owner.
    pub fn rise(&self, w: &rp::PhysicsWorld, scene: &mut Scene, model: u64) {
        let Some(main) = w.bodies.get(self.bodies[self.main]) else { return };
        let sk = &*self.rig.skeleton;
        let rest = sk.globals(&sk.rest);
        let world = scene.world_matrix(model);
        let lying: Vec<Mat4> = self.pose(w, world).iter().map(|m| world * *m).collect();
        // the middle of its heaviest piece stays over the same spot
        let (size, _, owner) = scene.world_matrix(self.owner).to_scale_rotation_translation();
        let (_, turned, at) = (world * rest[self.rig.parts[self.main].node]).to_scale_rotation_translation();
        let middle = gv(main.center_of_mass());
        let mut to = middle + owner - (at + turned * gv(main.local_center_of_mass()));
        // how far its feet are under it: the end of its body, or of the model
        let feet = match scene.get(self.owner).filter(|e| e.physics.is_some()) {
            Some(e) => {
                let (center, half) = crate::physics::collider_box(e);
                let half = half * size.abs();
                let round = e.physics.as_ref().is_some_and(|p| p.collider == crate::scene::ColliderShape::Sphere);
                if round { half.max_element() - center.y * size.y } else { half.y - center.y * size.y }
            }
            None => {
                let low = self.rig.parts.iter().flat_map(|p| p.corners.iter().map(|c| world.transform_point3(rest[p.node].transform_point3(*c)).y));
                owner.y - low.fold(f32::MAX, f32::min)
            }
        };
        let others = |_: rp::ColliderHandle, c: &rp::Collider| !is_piece(c.user_data) && !self.holds(c.user_data as u64);
        let filter = rp::QueryFilter::default().exclude_sensors().groups(self.groups).predicate(&others);
        let from = middle + Vec3::Y * 0.2;
        let under = w.query_pipeline_with_filter(filter).cast_ray(&rp::Ray::new(rv(from), rv(Vec3::NEG_Y)), (from.y - to.y + feet).max(0.5), true);
        if let Some((_, far)) = under {
            to.y = to.y.max(from.y - far + feet + crate::walker::SKIN);
        }
        let back = scene.parent_inverse(self.owner).filter(|_| to.is_finite());
        if let Some(e) = scene.get_mut(self.owner) {
            if let Some(back) = back {
                e.position = back.transform_point3(to);
            }
            if let Some(p) = &mut e.physics {
                p.velocity = Vec3::ZERO;
                p.fallen = false;
            }
        }
        // the pose on the ground, as seen from there
        let back = crate::scene::inverse_of(scene.world_matrix(model)).unwrap_or(Mat4::IDENTITY);
        let pose: Vec<Mat4> = lying.iter().map(|m| back * *m).collect();
        if let Some(m) = scene.get_mut(model).and_then(|e| e.mesh.as_mut()) {
            m.anim.limp = None;
            m.anim.lying = Some(Arc::new(crate::pose::locals_of(sk, &pose)));
            m.anim.fade = 1.0;
            m.anim.fade_len = 0.4;
        }
    }
}

/// The pieces that stop each other. The ones that overlap at the start would fly apart, and the ones
/// that hang from the same one are always close.
fn meetings(parts: &[Part], shapes: &[rp::SharedShape], places: &[(Vec3, Quat, Vec3)]) -> Vec<u32> {
    let beside = |a: usize, b: usize| parts[a].parent == Some(b) || parts[b].parent == Some(a) || parts[a].parent.is_some() && parts[a].parent == parts[b].parent;
    let at = |i: usize| pose(places[i].2, places[i].1);
    let apart = |a: usize, b: usize| rapier3d::parry::query::distance(&at(a), &*shapes[a], &at(b), &*shapes[b]).is_ok_and(|d| d.distance > 0.01);
    let mut out = vec![0; parts.len()];
    for a in 0..parts.len() {
        for b in a + 1..parts.len() {
            if !beside(a, b) && apart(a, b) {
                out[a] |= 1 << b;
                out[b] |= 1 << a;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::physics_rapier::RapierWorld;
    use crate::scene::{BodyKind, ColliderShape, Physics, PhysicsEngine, Shape};

    fn models() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("template/ashen")
    }

    /// Someone with a body and a model inside, as in the examples, on a wide floor.
    struct Place {
        scene: Scene,
        world: RapierWorld,
        dt: f32,
        floor: u64,
        who: u64,
        model: u64,
    }

    impl Place {
        /// `who` stands there for a moment, in the middle of a clip.
        fn new(file: &str, clip: &str, time: f32) -> Place {
            let mut scene = Scene::empty();
            scene.physics_engine = PhysicsEngine::Rapier;
            scene.gravity = -9.81;
            let mut p = Place { scene, world: RapierWorld::default(), dt: 1.0 / 60.0, floor: 0, who: 0, model: 0 };
            p.floor = p.body(Vec3::new(0.0, -0.5, 0.0), Vec3::new(60.0, 1.0, 60.0), BodyKind::Static);
            (p.who, p.model) = p.someone(Vec3::ZERO, file, clip, time);
            p.steps(3);
            p
        }

        fn someone(&mut self, at: Vec3, file: &str, clip: &str, time: f32) -> (u64, u64) {
            let who = self.body(at + Vec3::Y * 0.9, Vec3::new(0.8, 1.8, 0.8), BodyKind::Dynamic);
            self.physics(who).character = true;
            let model = self.scene.add_mesh(Shape::Cube);
            let e = self.scene.get_mut(model).unwrap();
            e.parent = Some(who);
            (e.position, e.scale) = (Vec3::new(0.0, -0.5, 0.0), Vec3::new(1.0 / 0.8, 1.0 / 1.8, 1.0 / 0.8));
            let m = e.mesh.as_mut().unwrap();
            (m.model, m.animation, m.anim.time) = (Some(file.to_string()), clip.to_string(), time);
            (who, model)
        }

        fn body(&mut self, at: Vec3, size: Vec3, kind: BodyKind) -> u64 {
            let id = self.scene.add_mesh(Shape::Cube);
            let e = self.scene.get_mut(id).unwrap();
            (e.position, e.scale) = (at, size);
            e.physics = Some(Physics::new(kind, ColliderShape::Box));
            id
        }

        fn physics(&mut self, id: u64) -> &mut Physics {
            self.scene.get_mut(id).unwrap().physics.as_mut().unwrap()
        }

        fn fall(&mut self, throw: Vec3) -> bool {
            self.world.fall(&mut self.scene, self.model, &models(), throw)
        }

        fn steps(&mut self, n: usize) {
            for _ in 0..n {
                self.world.step(&mut self.scene, self.dt);
            }
        }

        fn seconds(&mut self, s: f32) {
            self.steps((s / self.dt).round() as usize);
        }

        fn doll(&self) -> &Doll {
            self.world.doll(self.model).unwrap()
        }

        fn mesh(&self) -> &crate::scene::MeshRenderer {
            self.scene.get(self.model).unwrap().mesh.as_ref().unwrap()
        }

        fn at(&self, id: u64) -> Vec3 {
            self.scene.world_matrix(id).w_axis.truncate()
        }

        /// Where every bone is drawn.
        fn bones(&self) -> Vec<Vec3> {
            let (m, world) = (self.mesh(), self.scene.world_matrix(self.model));
            let rig = rig(&models().join(m.model.as_ref().unwrap())).unwrap();
            crate::pose::globals(&rig.skeleton, m, None).iter().map(|b| (world * *b).w_axis.truncate()).collect()
        }

        /// How far the bones went from where they were, at most.
        fn moved(&self, before: &[Vec3]) -> f32 {
            self.bones().iter().zip(before).map(|(a, b)| a.distance(*b)).fold(0.0, f32::max)
        }

        /// How far apart the joints are, and how many degrees over their limits, at most.
        fn strain(&self) -> (f32, f32) {
            let w = self.world.inside();
            w.impulse_joints.iter().fold((0.0, 0.0), |(apart, over): (f32, f32), (_, j)| {
                let (a, b) = (*w.bodies[j.body1()].position() * j.data.local_frame1, *w.bodies[j.body2()].position() * j.data.local_frame2);
                let turned = gq(a.rotation).inverse() * gq(b.rotation);
                let (turn, swing) = (around_x(turned), Vec3::X.angle_between(turned * Vec3::X));
                let most = if j.data.coupled_axes.is_empty() { 0.0 } else { j.data.limits[4].max };
                let out = (j.data.limits[3].min - turn).max(turn - j.data.limits[3].max).max(swing - most);
                (apart.max(gv(a.translation).distance(gv(b.translation))), over.max(out.to_degrees()))
            })
        }

        /// How high the lowest and the highest corner of its pieces are.
        fn heights(&self) -> (f32, f32) {
            let (d, w) = (self.doll(), self.world.inside());
            let corners = d.rig.parts.iter().zip(&d.bodies).flat_map(|(part, b)| {
                let b = &w.bodies[*b];
                part.corners.iter().map(|c| gv(b.translation()).y + (gq(*b.rotation()) * *c).y)
            });
            corners.fold((f32::MAX, f32::MIN), |(low, high), y| (low.min(y), high.max(y)))
        }
    }

    #[test]
    fn the_pieces_come_from_the_bones_and_the_joints_from_the_clips() {
        let rig = rig(&models().join("skeleton.gltf")).unwrap();
        let name = |i: usize| rig.skeleton.names[rig.parts[i].node].as_str();
        let hangs: Vec<(&str, Option<&str>)> = (0..rig.parts.len()).map(|i| (name(i), rig.parts[i].parent.map(name))).collect();
        let limbs = [("ArmL", "Chest"), ("ForeL", "ArmL"), ("ArmR", "Chest"), ("ForeR", "ArmR"), ("LegL", "Hips"), ("ShinL", "LegL"), ("LegR", "Hips"), ("ShinR", "LegR")];
        let all: Vec<(&str, Option<&str>)> = [("Hips", None), ("Chest", Some("Hips")), ("Head", Some("Chest"))].into_iter().chain(limbs.map(|(a, b)| (a, Some(b)))).collect();
        assert_eq!(hangs, all, "a body each, without the joints that move nothing");
        for (part, i) in rig.parts.iter().zip(0..) {
            let [low, high] = part.bend.turn.map(f32::to_degrees);
            if ["ForeL", "ForeR", "ShinL", "ShinR"].contains(&name(i)) {
                // elbows and knees bend a lot, to one side each: forearms go up in front, and shins go back
                assert!(part.bend.swing.is_none() && low > -10.0 && high > 95.0, "{}: {:?}", name(i), part.bend);
                let axis = part.bend.before * Vec3::X;
                assert!(axis.dot(if name(i).starts_with("Fore") { Vec3::X } else { Vec3::NEG_X }) > 0.99, "{} turns around {axis}", name(i));
            } else {
                let swing = part.bend.swing.expect("points to every side").to_degrees();
                assert!((20.0..=111.0).contains(&swing) && low <= -14.0 && high >= 14.0 && high - low < 181.0, "{}: {:?}", name(i), part.bend);
            }
        }
        // a wall has no bones to fall apart into (and that is remembered, instead of reading it again)
        let wall = models().join("pier.obj");
        assert!(super::rig(&wall).is_none());
        assert!(KNOWN.get().unwrap().lock().unwrap()[&wall].rig.as_ref().is_some_and(|r| r.is_none()));
    }

    #[test]
    fn no_piece_is_much_lighter_than_what_hangs_from_it() {
        let rig = rig(&models().join("skeleton.gltf")).unwrap();
        let of = |bone: &str| rig.parts.iter().position(|p| rig.skeleton.names[p.node] == bone).unwrap();
        // a thin arm with a big sword in its hand, and hips of nearly nothing
        let mut volumes = vec![1.0; rig.parts.len()];
        (volumes[of("Chest")], volumes[of("ArmR")], volumes[of("ForeR")], volumes[of("Hips")]) = (30.0, 0.1, 20.0, 0.01);
        let w = weights(&rig.parts, &volumes, of("Chest"));
        assert_eq!((w[of("Chest")], w[of("ArmR")], w[of("ForeR")], w[of("Hips")]), (30.0, 10.0, 10.0, 10.0));
        for (i, p) in rig.parts.iter().enumerate() {
            let before = p.parent.map_or(w[i], |b| w[b]);
            assert!((1.0 / 3.1..3.1).contains(&(w[i] / before)), "{} weighs {} and hangs from {before}", rig.skeleton.names[p.node], w[i]);
        }
    }

    #[test]
    fn falls_from_the_pose_of_the_clip_and_comes_to_rest() {
        let mut bent = 0;
        for (file, clip, time, hz, throw) in [
            ("skeleton.gltf", "Walk", 0.3, 60.0, Vec3::new(0.0, 1.0, 3.0)),
            ("knight.gltf", "Run", 0.2, 60.0, Vec3::new(4.0, 2.0, 0.0)),
            ("archer.gltf", "Idle", 0.0, 144.0, Vec3::ZERO),
            ("boss.gltf", "Idle", 0.4, 30.0, Vec3::new(-2.0, 0.0, -2.0)),
            ("brute.gltf", "Heavy", 0.5, 20.0, Vec3::new(1.0, 4.0, 5.0)),
        ] {
            let mut p = Place::new(file, clip, time);
            p.dt = 1.0 / hz;
            let (before, tall) = (p.bones(), p.at(p.who).y * 2.0);
            assert!(p.fall(throw) && p.physics(p.who).fallen);
            assert!(p.moved(&before) < 0.002, "{file}: nothing jumps: {}", p.moved(&before));
            p.steps(2);
            assert!(p.moved(&before) > 0.001 && p.doll().moves(p.world.inside()));
            let mut deepest = 0f32;
            for _ in 0..(14.0 * hz) as usize {
                p.steps(1);
                deepest = deepest.min(p.heights().0);
            }
            // it lies still on the ground, whole
            let (low, high) = p.heights();
            assert!(!p.doll().moves(p.world.inside()), "{file} goes on moving");
            assert!(deepest > -0.45 && low > -0.03 && low < 0.03 && high < 0.75 * tall, "{file}: from {low} to {high}, once at {deepest}");
            let (apart, over) = p.strain();
            assert!(apart < 0.02 && over < 30.0, "{file}: {apart} m apart, {over} degrees over");
            bent += (over > 5.0) as usize;
            // its object went along, and nothing changes any more (nothing has to be drawn again)
            let nearest = p.bones().iter().map(|b| b.distance(p.at(p.who))).fold(f32::MAX, f32::min);
            assert!(nearest < 0.6, "{file}: its object is {nearest} m away");
            let (limp, at) = (p.mesh().anim.limp.clone(), p.at(p.who));
            p.steps(5);
            assert!(p.mesh().anim.limp == limp && p.at(p.who) == at);
        }
        assert!(bent <= 1, "{bent} of them ended with a joint turned too far");
    }

    #[test]
    fn goes_on_the_way_it_went_and_where_it_is_thrown() {
        let after = |speed: Vec3, throw: Vec3| {
            let mut p = Place::new("skeleton.gltf", "Idle", 0.0);
            p.physics(p.who).velocity = speed;
            p.fall(throw);
            p.seconds(1.0);
            p.at(p.who)
        };
        let (still, ran, thrown) = (after(Vec3::ZERO, Vec3::ZERO), after(Vec3::new(0.0, 0.0, -5.0), Vec3::ZERO), after(Vec3::ZERO, Vec3::new(5.0, 2.0, 0.0)));
        assert!(still.with_y(0.0).length() < 1.0, "{still}");
        assert!(ran.z < -1.5 && ran.x.abs() < 1.0, "{ran}");
        assert!(thrown.x > 1.8 && thrown.z.abs() < 1.2, "{thrown}");
        // what it stood on takes it along, too
        let mut p = Place::new("skeleton.gltf", "Idle", 0.0);
        for _ in 0..30 {
            p.scene.get_mut(p.floor).unwrap().position.x += 3.0 * p.dt;
            p.steps(1);
        }
        let from = p.at(p.who).x;
        assert!(from > 1.0, "the floor carries it: {from}");
        p.fall(Vec3::ZERO);
        p.steps(20);
        assert!(p.at(p.who).x > from + 0.5, "{} after {from}", p.at(p.who).x);
    }

    #[test]
    fn pushes_move_who_fell_and_its_speed_does_not() {
        let mut p = Place::new("skeleton.gltf", "Idle", 0.0);
        p.fall(Vec3::new(0.0, 0.0, 2.0));
        p.seconds(8.0);
        // scripts go on writing the speed they walk at
        let lies = p.bones();
        for _ in 0..30 {
            p.physics(p.who).velocity = Vec3::new(6.0, 0.0, 0.0);
            p.steps(1);
        }
        assert!(p.moved(&lies) < 0.01, "{}", p.moved(&lies));
        // a push throws all of it, as fast as its weight allows
        let (who, mass) = (p.who, p.doll().mass);
        p.world.apply_impulse(&mut p.scene, who, Vec3::new(0.0, 5.0, 4.0) * mass);
        p.steps(1);
        assert!((p.physics(who).velocity - Vec3::new(0.0, 5.0, 4.0)).length() < 0.6, "{}", p.physics(who).velocity);
        let from = p.at(who);
        p.seconds(0.6);
        assert!(p.at(who).z > from.z + 1.2, "{} after {from}", p.at(who));
        // falling again while it lies is one more push
        p.seconds(6.0);
        let from = p.at(who);
        assert!(p.fall(Vec3::new(-4.0, 4.0, 0.0)));
        p.seconds(0.6);
        assert!(p.at(who).x < from.x - 1.0, "{} after {from}", p.at(who));
    }

    #[test]
    fn a_script_drags_it_and_rays_find_all_of_it() {
        let mut p = Place::new("skeleton.gltf", "Idle", 0.0);
        p.fall(Vec3::new(0.0, 0.0, 2.0));
        p.seconds(8.0);
        // put elsewhere, every piece goes along as it lies
        let (lies, way) = (p.bones(), Vec3::new(7.0, 0.0, -3.0));
        p.scene.get_mut(p.who).unwrap().position += way;
        p.steps(1);
        let there: Vec<Vec3> = lies.iter().map(|b| *b + way).collect();
        assert!(p.moved(&there) < 0.02, "{}", p.moved(&there));
        // a ray hits its head, that is part of it, and not the box it had when it stood
        let head = p.bones()[p.doll().rig.skeleton.node("Head").unwrap()];
        let down = |p: &mut Place, at: Vec3, ignore| p.world.raycast(&p.scene, at.with_y(3.0), Vec3::NEG_Y, 5.0, ignore, u32::MAX).map(|h| h.0);
        let (who, floor) = (p.who, p.floor);
        assert_eq!(down(&mut p, head, None), Some(who));
        assert_eq!(down(&mut p, head, Some(who)), Some(floor));
        let mut near = p.world.overlap_sphere(&p.scene, head, 0.5, None, u32::MAX);
        near.sort_unstable();
        assert_eq!(near, [floor, who], "each one once");
        let all = p.world.raycast_all(&p.scene, head.with_y(3.0), Vec3::NEG_Y, 5.0, None, u32::MAX);
        assert_eq!(all.iter().map(|h| h.0).collect::<Vec<_>>(), [who, floor]);
        // hidden, it is not there; shown again, it is
        p.scene.get_mut(p.model).unwrap().visible = false;
        assert_eq!(down(&mut p, head, None), Some(floor));
        p.scene.get_mut(p.model).unwrap().visible = true;
        p.steps(1);
        assert_eq!(down(&mut p, head, None), Some(who));
    }

    #[test]
    fn the_living_walk_through_the_fallen() {
        let mut p = Place::new("skeleton.gltf", "Idle", 0.0);
        p.fall(Vec3::new(0.0, 0.0, 1.0));
        p.seconds(8.0);
        let (lies, at) = (p.bones(), p.at(p.who));
        let (hero, _) = p.someone(Vec3::new(at.x - 3.0, 0.0, at.z), "knight.gltf", "Idle", 0.0);
        let mut touched = false;
        for _ in 0..120 {
            p.physics(hero).velocity.x = 3.0;
            let contacts = p.world.step(&mut p.scene, p.dt);
            touched |= contacts.iter().any(|c| [c.a, c.b].contains(&hero) && [c.a, c.b].contains(&p.who));
            assert!((p.at(hero).y - 0.9).abs() < 0.03, "never steps on it: {}", p.at(hero));
        }
        assert!(p.at(hero).x > at.x + 2.5 && !touched, "{}", p.at(hero));
        assert!(p.moved(&lies) < 0.01, "nor kicks it: {}", p.moved(&lies));
        // but a crate lands on it
        let chest = p.bones()[p.doll().rig.skeleton.node("Chest").unwrap()];
        let load = p.body(chest.with_y(1.5), Vec3::splat(0.5), BodyKind::Dynamic);
        let mut hit = false;
        for _ in 0..60 {
            hit |= p.world.step(&mut p.scene, p.dt).iter().any(|c| [c.a, c.b].contains(&load) && [c.a, c.b].contains(&p.who));
        }
        assert!(hit);
    }

    #[test]
    fn gets_up_where_it_lies() {
        for (file, throw) in [("skeleton.gltf", Vec3::new(0.0, 1.0, 4.0)), ("knight.gltf", Vec3::new(-4.0, 1.0, 0.0))] {
            let mut p = Place::new(file, "Idle", 0.0);
            p.fall(throw);
            p.seconds(5.0);
            let (lies, model) = (p.bones(), p.model);
            let middle = lies.iter().sum::<Vec3>() / lies.len() as f32;
            p.world.rise(&mut p.scene, model);
            // its body stands on the ground over the place, and what is seen did not move yet
            let at = p.at(p.who);
            assert!((at.y - 0.9).abs() < 0.03 && at.with_y(0.0).distance(middle.with_y(0.0)) < 0.7, "{file}: {at} over {middle}");
            assert!(p.moved(&lies) < 0.01, "{file}: {}", p.moved(&lies));
            let up = |p: &Place| (p.scene.world_matrix(p.who).to_scale_rotation_translation().1 * Vec3::Y).y;
            assert!(!p.physics(p.who).fallen && p.mesh().anim.limp.is_none() && up(&p) > 0.999);
            // then it goes to its clip little by little, also when a script starts another one at once
            p.scene.get_mut(model).unwrap().mesh.as_mut().unwrap().play_animation("Walk", true);
            let mut last = p.bones();
            for _ in 0..30 {
                p.scene.get_mut(model).unwrap().mesh.as_mut().unwrap().advance_animation(p.dt);
                p.steps(1);
                assert!(p.moved(&last) < 0.35, "{file}: {} in one frame", p.moved(&last));
                last = p.bones();
            }
            assert!(p.mesh().anim.lying.is_none() && p.mesh().animation == "Walk" && p.physics(p.who).grounded);
            let head = p.bones()[rig(&models().join(file)).unwrap().skeleton.node("Head").unwrap()];
            assert!(head.y > 1.2, "{file}: its head is at {head}");
            // and it may fall again
            assert!(p.fall(Vec3::ZERO));
        }
    }

    #[test]
    fn the_rest_of_the_world_goes_on_the_same_while_someone_falls() {
        // on a slow computer the step goes in parts then: what scripts move has to go in parts too
        let push = |falls: bool| {
            let mut p = Place::new("skeleton.gltf", "Idle", 0.0);
            p.dt = 1.0 / 20.0;
            let wall = p.body(Vec3::new(10.0, 0.5, 0.0), Vec3::new(0.5, 1.0, 2.0), BodyKind::Static);
            let load = p.body(Vec3::new(10.9, 0.5, 0.0), Vec3::ONE, BodyKind::Dynamic);
            if falls {
                assert!(p.fall(Vec3::new(0.0, 4.0, -2.0)));
            }
            let mut touches = 0;
            for _ in 0..30 {
                p.scene.get_mut(wall).unwrap().position.x += 2.0 * p.dt;
                let contacts = p.world.step(&mut p.scene, p.dt);
                touches += contacts.iter().filter(|c| [c.a, c.b] == [wall, load] || [c.b, c.a] == [wall, load]).count();
            }
            (p.at(load).x - p.at(wall).x, p.physics(load).velocity.x, touches)
        };
        let (alone, with) = (push(false), push(true));
        assert!((0.7..1.0).contains(&alone.0) && (alone.0 - with.0).abs() < 0.1, "{alone:?} {with:?}");
        assert!((alone.1 - with.1).abs() < 0.3 && with.2 > 0 && with.2 <= 30, "{alone:?} {with:?}");
    }

    #[test]
    fn copies_stand_and_who_disappears_takes_its_pieces_along() {
        let mut p = Place::new("skeleton.gltf", "Idle", 0.0);
        p.fall(Vec3::ZERO);
        p.steps(30);
        let count = |p: &Place| p.world.inside().bodies.len();
        let with = count(&p);
        assert_eq!(with, 1 + p.doll().rig.parts.len(), "the floor and the pieces");
        // a copy has a body of its own, and stands
        let copy = p.scene.duplicate(p.who).unwrap();
        p.steps(2);
        let its = p.scene.entities.iter().find(|e| e.parent == Some(copy)).unwrap();
        assert!(its.mesh.as_ref().unwrap().anim.limp.is_none() && !p.scene.get(copy).unwrap().physics.as_ref().unwrap().fallen);
        assert_eq!(count(&p), with + 1);
        // another model in its place stands as well
        p.scene.get_mut(p.model).unwrap().mesh.as_mut().unwrap().model = Some("knight.gltf".into());
        p.steps(2);
        assert!(p.mesh().anim.limp.is_none() && !p.physics(p.who).fallen);
        assert_eq!(count(&p), 3, "the floor and two bodies");
        assert!(p.fall(Vec3::ZERO));
        p.scene.remove(p.who);
        p.steps(2);
        assert_eq!(count(&p), 2);
        // without bones, or out of sight, nothing falls
        for hidden in [false, true] {
            let mut p = Place::new("skeleton.gltf", "Idle", 0.0);
            let e = p.scene.get_mut(p.model).unwrap();
            e.visible = !hidden;
            if !hidden {
                e.mesh.as_mut().unwrap().model = Some("pier.obj".into());
            }
            assert!(!p.fall(Vec3::ZERO) && !p.physics(p.who).fallen);
        }
    }
}
