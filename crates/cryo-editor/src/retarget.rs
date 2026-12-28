//! Takes the clips of one skeleton to another. The bones are linked by their names, and what each one
//! turns, from how it stands with the body at rest, goes to the one linked to it. So the two bodies can
//! have other sizes and other axes in their bones, face another way, and stand with the arms open or
//! lowered.

use crate::pose::{side, words};
use crate::skel::{Channel, SkClip, Skeleton, Target, Trs};
use glam::{Mat4, Quat, Vec3};
use std::collections::HashMap;

/// Keys that the ones around them already give, to this angle (radians) or to this part of the size of
/// the body, are left out.
const CLOSE: f32 = 0.0009;
/// What a bone slides counts when it is more than this part of the size of the body.
const SLIDES: f32 = 0.004;
/// Longest time between two keys, in seconds: between them the bones turn each on its own.
const STEP: f32 = 1.0 / 30.0;

/// The clips of `from` for the body of `to`, or why they do not fit it.
pub fn clips(from: &Skeleton, to: &Skeleton) -> Result<Vec<SkClip>, String> {
    if from.clips.is_empty() {
        return Err(tr!("there are no clips in it", "não há clipes nele"));
    }
    let link = Link::new(from, to);
    let (found, all) = link.found();
    let morphs = from.clips.iter().flat_map(|c| c.morphs()).filter(|m| link.morph(*m).is_some()).count();
    // hands without fingers take the clip of one that has them all, and a body does not take the clip of another
    // just because both have a head
    let enough = found > 0 && (found * 4 >= all || found * 2 >= to.skins.first().map_or(0, |s| s.joints.len()));
    if !enough && morphs == 0 {
        return Err(tr!(
            "its bones have other names: only {found} of the {all} that move are in this model",
            "os ossos dele têm outros nomes: só {found} dos {all} que se movem estão neste modelo"
        ));
    }
    Ok((0..from.clips.len()).map(|clip| link.clip(clip)).collect())
}

/// Where each node is, and how it is turned, in the space of the model.
#[derive(Clone)]
struct Stand {
    turn: Vec<Quat>,
    at: Vec<Vec3>,
}

impl Stand {
    fn new(sk: &Skeleton, locals: &[Trs]) -> Stand {
        let mut turn = vec![Quat::IDENTITY; locals.len()];
        for &i in &sk.order {
            turn[i] = (sk.parents[i].map_or(Quat::IDENTITY, |p| turn[p]) * locals[i].1).normalize();
        }
        Stand { turn, at: sk.globals(locals).iter().map(|m| m.w_axis.truncate()).collect() }
    }

    fn turned(mut self, by: Quat) -> Stand {
        self.turn.iter_mut().for_each(|t| *t = by * *t);
        self.at.iter_mut().for_each(|p| *p = by * *p);
        self
    }

    /// The way along some nodes, from one to the next.
    fn along(&self, nodes: &[usize]) -> f32 {
        nodes.windows(2).map(|w| self.at[w[0]].distance(self.at[w[1]])).sum()
    }

    /// Where a node is as another one sees it.
    fn seen(&self, node: usize, by: usize) -> Vec3 {
        self.turn[by].inverse() * (self.at[node] - self.at[by])
    }
}

/// How large a body is.
fn size(sk: &Skeleton) -> f32 {
    let at = Stand::new(sk, &sk.rest).at;
    let (lo, hi) = at.iter().fold((Vec3::INFINITY, Vec3::NEG_INFINITY), |(lo, hi), p| (lo.min(*p), hi.max(*p)));
    (hi - lo).max_element().max(1e-6)
}

fn above(sk: &Skeleton, node: usize) -> impl Iterator<Item = usize> + '_ {
    std::iter::successors(sk.parents[node], |p| sk.parents[*p])
}

/// The ways to turn a thing so that its axes fall on the axes again.
fn square_turns() -> impl Iterator<Item = Quat> {
    let quarter = std::f32::consts::FRAC_PI_2;
    (0..64).map(move |i| Quat::from_euler(glam::EulerRot::YXZ, (i % 4) as f32 * quarter, (i / 4 % 4) as f32 * quarter, (i / 16) as f32 * quarter))
}

/// How the bones stand with the body at rest: as they were when the mesh was tied to them. A file may have
/// been left in any other pose (Blender writes an FBX as it was on the screen).
fn stance(sk: &Skeleton) -> Vec<Trs> {
    let rest = sk.globals(&sk.rest);
    let size = size(sk);
    let mut tied: Vec<Option<Mat4>> = vec![None; rest.len()];
    for skin in &sk.skins {
        let joints: Vec<(usize, Mat4)> = skin.joints.iter().copied().zip(skin.inverse_bind.iter().copied()).filter(|(j, m)| *j < rest.len() && m.determinant().abs() > 1e-20).collect();
        let Some(top) = joints.iter().min_by_key(|(j, _)| above(sk, *j).count()) else { continue };
        // the mesh can be in other units, or lying down: the same for all the bones
        let whole = rest[top.0] * top.1;
        let as_left = |(j, m): &(usize, Mat4)| {
            let [now, then] = [rest[*j], whole * m.inverse()].map(|m| m.to_scale_rotation_translation());
            now.1.angle_between(then.1) < 0.01 && now.2.distance(then.2) < size * 0.002
        };
        if joints.iter().all(as_left) {
            continue;
        }
        let mut votes: Vec<(Quat, usize)> = vec![];
        for (j, m) in &joints {
            let turn = (rest[*j] * *m).to_scale_rotation_translation().1;
            let square = square_turns().max_by(|a, b| a.dot(turn).abs().total_cmp(&b.dot(turn).abs())).unwrap();
            match votes.iter_mut().find(|v| v.0.dot(square).abs() > 0.99) {
                Some(v) => v.1 += 1,
                None => votes.push((square, 1)),
            }
        }
        let turn = votes.iter().max_by_key(|v| v.1).unwrap().0;
        let mut whole = Mat4::from_scale_rotation_translation(whole.to_scale_rotation_translation().0, turn, Vec3::ZERO);
        let gone = rest[top.0].w_axis - (whole * top.1.inverse()).w_axis;
        if gone.truncate().length() > size * 0.5 {
            whole.w_axis += gone.truncate().extend(0.0);
        }
        for (j, m) in joints {
            tied[j].get_or_insert(whole * m.inverse());
        }
    }
    let mut out = sk.rest.clone();
    let mut globals = rest;
    for &i in &sk.order {
        let parent = sk.parents[i].map_or(Mat4::IDENTITY, |p| globals[p]);
        if let Some(tied) = tied[i] {
            let (scale, turn, at) = (parent.inverse() * tied).to_scale_rotation_translation();
            if scale.is_finite() && turn.is_finite() && at.is_finite() {
                out[i] = (at, turn, scale);
            }
        }
        globals[i] = parent * Mat4::from_scale_rotation_translation(out[i].2, out[i].1, out[i].0);
    }
    out
}

/// Whether a file was left in the middle of one of its clips. Without a mesh to tell how the bones stood
/// when they were tied to it, how it stands says nothing then.
fn caught(sk: &Skeleton) -> bool {
    let still = |clip: usize, t: f32| {
        let now = sk.locals(Some(clip), t);
        now.iter().zip(&sk.rest).all(|(a, b)| a.1.angle_between(b.1) < 0.02)
    };
    (0..sk.clips.len()).any(|c| times(&sk.clips[c]).into_iter().any(|t| still(c, t)))
}

/// How the bones are turned along the clips, on average.
fn usual(sk: &Skeleton) -> Vec<Trs> {
    let mut sum = vec![glam::Vec4::ZERO; sk.rest.len()];
    for (clip, c) in sk.clips.iter().enumerate() {
        let times = times(c);
        for t in &times {
            for ((sum, now), rest) in sum.iter_mut().zip(sk.locals(Some(clip), *t)).zip(&sk.rest) {
                // (a turn and its opposite are the same)
                let same = if now.1.dot(rest.1) < 0.0 { -now.1 } else { now.1 };
                *sum += glam::Vec4::from(same) / times.len() as f32;
            }
        }
    }
    let turn = |v: glam::Vec4, rest: Quat| if v.length() > 0.1 { Quat::from_vec4(v.normalize()) } else { rest };
    sk.rest.iter().zip(sum).map(|(rest, sum)| (rest.0, turn(sum, rest.1), rest.2)).collect()
}

/// The times of the keys of a clip, and some more where they are far from each other.
fn times(clip: &SkClip) -> Vec<f32> {
    let mut all: Vec<f32> = clip.channels.iter().flat_map(|c| c.times.iter().copied()).filter(|t| (0.0..=clip.duration).contains(t)).collect();
    all.extend([0.0, clip.duration]);
    all.sort_by(f32::total_cmp);
    let mut out: Vec<f32> = vec![0.0];
    for t in all {
        let last = *out.last().unwrap();
        let steps = ((t - last) / STEP - 0.01).ceil().max(1.0);
        if t - last > 1e-3 {
            out.extend((1..=steps as usize).map(|i| last + (t - last) * i as f32 / steps));
        }
    }
    out
}

// ----------------------------------------------------------------------
// which bone is which
// ----------------------------------------------------------------------

/// What some programs put at the end of the last bones, to say how long they are.
fn tip(sk: &Skeleton, bone: usize) -> Option<usize> {
    let ends = |i: &usize| words(&sk.names[*i]).iter().any(|w| ["end", "nub", "tip", "site"].contains(&w.as_str()));
    (0..sk.names.len()).find(|i| sk.parents[*i] == Some(bone) && ends(i))
}

/// Words of bones that only help the others, or that people pull to pose them.
const HELPERS: [&str; 16] = ["ik", "fk", "pole", "target", "twist", "roll", "helper", "ctrl", "control", "end", "nub", "tip", "site", "mch", "org", "effector"];
const FINGERS: [&[&str]; 5] = [&["thumb"], &["index"], &["middle"], &["ring"], &["pinky", "pinkie", "little"]];

/// The bones of a body with two arms and two legs, told by what they are called and by where they are.
struct Body {
    hips: usize,
    /// From the one over the hips to the one that holds the arms.
    spine: Vec<usize>,
    /// From the one over the spine to the one under the head.
    neck: Vec<usize>,
    head: Option<usize>,
    /// Of the left and of the right: thigh, shin, foot and toes.
    legs: [[Option<usize>; 4]; 2],
    /// Shoulder, arm, forearm and hand.
    arms: [[Option<usize>; 4]; 2],
    /// Of each hand, the bones of each finger, from the thumb on.
    fingers: [[Vec<usize>; 5]; 2],
}

fn has(name: &str, words: &[&str]) -> bool {
    words.iter().any(|w| name.contains(w))
}

/// Which finger a bone is of.
fn finger(words: &[String]) -> Option<usize> {
    if has(&words.concat(), &["toe", "foot", "string", "spring", "earring"]) {
        return None;
    }
    // 3ds Max numbers them: Finger0 is the thumb, Finger11 the second bone of the next one
    let numbered = words.windows(2).find(|w| w[0].ends_with("finger")).and_then(|w| w[1].chars().next()?.to_digit(10));
    let named = FINGERS.iter().position(|names| words.iter().any(|w| has(w, names)));
    // (the bones inside the palm are not of the fingers, but for the thumb)
    named.or(numbered.map(|n| n as usize)).filter(|f| *f < 5 && (*f == 0 || !has(&words.concat(), &["metacarpal"])))
}

impl Body {
    fn of(sk: &Skeleton) -> Option<Body> {
        struct Bone {
            node: usize,
            side: Option<bool>,
            words: Vec<String>,
            /// The words together, without the side.
            name: String,
        }
        let mut bones: Vec<Bone> = sk
            .names
            .iter()
            .enumerate()
            .map(|(node, name)| {
                let mut words = words(name);
                words.retain(|w| !["l", "r", "left", "right"].contains(&w.as_str()));
                Bone { node, side: side(name), name: words.concat(), words }
            })
            .filter(|b| !b.words.iter().any(|w| HELPERS.contains(&w.as_str())))
            .collect();
        // the first one with a name is the one nearest to the root (and not a mesh that is called like it)
        let moves = moving(sk);
        let real = |i: usize| moves[i] || sk.skins.iter().any(|s| s.joints.contains(&i));
        bones.sort_by_key(|b| (!real(b.node), above(sk, b.node).count()));
        let find = |side: Option<bool>, test: &dyn Fn(&str) -> bool| -> std::vec::IntoIter<usize> {
            let found: Vec<usize> = bones.iter().filter(|b| b.side == side && test(&b.name)).map(|b| b.node).collect();
            found.into_iter()
        };

        let legs = [true, false].map(|left| {
            let find = |test: &dyn Fn(&str) -> bool| find(Some(left), test);
            let (upper, lower) = (["thigh", "upleg", "upperleg"], ["shin", "calf", "lowerleg", "lowleg", "knee"]);
            // LeftLeg is the shin of LeftUpLeg, and LegL the thigh of ShinL
            let mut others = find(&|n| n.contains("leg") && !has(n, &upper) && !has(n, &lower));
            let thigh = find(&|n| has(n, &upper) || n == "hip").next().or_else(|| others.next());
            let shin = find(&|n| has(n, &lower)).next().or_else(|| others.next());
            let foot = find(&|n| has(n, &["foot", "ankle"]) && !n.contains("toe")).next();
            [thigh, shin, foot, find(&|n| n.contains("toe") || n == "ball").next()]
        });
        let arms = [true, false].map(|left| {
            let find = |test: &dyn Fn(&str) -> bool| find(Some(left), test);
            let (upper, lower) = (["upperarm", "uparm", "shldr"], ["forearm", "lowerarm", "lowarm", "elbow"]);
            let mut others = find(&|n| n.contains("arm") && !has(n, &upper) && !has(n, &lower) && !has(n, &["armo", "armpit"]));
            let shoulder = find(&|n| n.contains("shoulder")).next();
            let arm = find(&|n| has(n, &upper)).next().or_else(|| others.next()).or(shoulder);
            let fore = find(&|n| has(n, &lower) || n == "fore").next().or_else(|| others.next());
            let shoulder = find(&|n| has(n, &["clavicle", "collar", "scapula"])).next().or(shoulder).filter(|s| Some(*s) != arm);
            let mut hands = bones.iter().filter(|b| b.side == Some(left) && has(&b.name, &["hand", "wrist"]) && !b.name.contains("handle") && finger(&b.words).is_none());
            [shoulder, arm, fore, hands.next().map(|b| b.node)]
        });
        let fingers = [true, false].map(|left| {
            let of = |f: usize| bones.iter().filter(|b| b.side == Some(left) && finger(&b.words) == Some(f)).map(|b| b.node).collect();
            std::array::from_fn(of)
        });
        if legs.iter().any(|l| l[0].is_none() || l[1].is_none()) || arms.iter().any(|a| a[1].is_none() || a[2].is_none()) {
            return None;
        }

        let both = |a: usize, b: usize| std::iter::once(a).chain(above(sk, a)).find(|x| sk.is_under(b, *x));
        let hips = find(None, &|n| has(n, &["hips", "pelvis"]) || n.ends_with("hip")).next().or_else(|| both(legs[0][0]?, legs[1][0]?))?;
        // (3ds Max hangs the arms from the neck)
        let chest = both(arms[0][1]?, arms[1][1]?);
        let chest = chest.and_then(|c| std::iter::once(c).chain(above(sk, c)).find(|i| !words(&sk.names[*i]).concat().contains("neck")));
        let up_to = |from: Option<usize>, stop: &dyn Fn(usize) -> bool| -> Vec<usize> {
            let mut way: Vec<usize> = from.into_iter().flat_map(|c| std::iter::once(c).chain(above(sk, c))).take_while(|i| !stop(*i)).collect();
            way.reverse();
            way
        };
        let head = find(None, &|n| n.ends_with("head")).next().or_else(|| find(None, &|n| n.contains("head")).next());
        let spine = up_to(chest, &|i| sk.is_under(hips, i));
        let neck = up_to(head.and_then(|h| sk.parents[h]), &|i| sk.is_under(hips, i) || chest.is_none_or(|c| sk.is_under(c, i)));
        Some(Body { hips, spine, neck, head, legs, arms, fingers })
    }

    /// Whether its two sides stand the same way, as with a body at rest.
    fn even(&self, stand: &Stand, size: f32) -> bool {
        let at = |i: usize| stand.at[i];
        let (Some(l), Some(r)) = (self.legs[0][0], self.legs[1][0]) else { return false };
        let (middle, side) = ((at(l) + at(r)) * 0.5, (at(l) - at(r)).normalize_or_zero());
        let limbs = |s: usize| self.legs[s].iter().chain(&self.arms[s]).copied().collect::<Vec<_>>();
        let pairs = limbs(0).into_iter().zip(limbs(1)).filter_map(|(l, r)| Some((at(l?) - middle, at(r?) - middle)));
        pairs.map(|(l, r)| l.reflect(side).distance(r)).fold(0.0, f32::max) < size * 0.03
    }

    /// Where its hips look.
    fn looks(&self, stand: &Stand) -> Option<Vec3> {
        let at = |i: Option<usize>| Some(stand.at[i?]);
        let (l, r) = (at(self.legs[0][0])?, at(self.legs[1][0])?);
        let chest = (at(self.arms[0][1])? + at(self.arms[1][1])?) * 0.5;
        Some((l - r).cross(chest - (l + r) * 0.5).normalize_or_zero())
    }

    /// How to turn it to look there most of the time.
    fn facing(&self, sk: &Skeleton, there: Vec3) -> Quat {
        let mut mean = Vec3::ZERO;
        for (i, clip) in sk.clips.iter().enumerate() {
            let times = times(clip);
            let looks = times.iter().filter_map(|t| self.looks(&Stand::new(sk, &sk.locals(Some(i), *t))));
            mean += looks.sum::<Vec3>() / (times.len() * sk.clips.len()) as f32;
        }
        // (only about the vertical: people may lie down along a clip, and files do not)
        let quarters = (0..4).map(|i| Quat::from_rotation_y(i as f32 * std::f32::consts::FRAC_PI_2));
        let best = quarters.max_by(|a, b| (*a * mean).dot(there).total_cmp(&(*b * mean).dot(there))).unwrap();
        if (best * mean - mean).dot(there) > 0.3 { best } else { Quat::IDENTITY }
    }

    /// The bones of this body, each with the one of another that is the same part.
    fn parts(&self, other: &Body) -> Vec<(usize, usize)> {
        let mut out = vec![(self.hips, other.hips)];
        out.extend(self.head.zip(other.head));
        for (own, theirs) in [(&self.spine, &other.spine), (&self.neck, &other.neck)] {
            // the last one, which holds what comes after, goes along with the last one
            let (a, b) = (own.len(), theirs.len());
            out.extend(own.iter().enumerate().filter(|_| b > 0).map(|(i, node)| (*node, theirs[(((i + 1) * b * 2 + a) / (a * 2)).max(1) - 1])));
        }
        for s in 0..2 {
            let limbs = self.legs[s].iter().zip(&other.legs[s]).chain(self.arms[s].iter().zip(&other.arms[s]));
            out.extend(limbs.filter_map(|(a, b)| a.zip(*b)));
            for (own, theirs) in self.fingers[s].iter().zip(&other.fingers[s]) {
                out.extend(own.iter().copied().zip(theirs.iter().copied()));
            }
        }
        out
    }
}

/// A name without what the programs put around it.
fn bare(name: &str) -> String {
    let name: String = name.rsplit(':').next().unwrap_or(name).to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect();
    match name.strip_prefix("mixamorig") {
        Some(rest) => rest.trim_start_matches(|c: char| c.is_ascii_digit()).to_string(),
        None => name,
    }
}

/// Which nodes some clip of a skeleton moves.
fn moving(sk: &Skeleton) -> Vec<bool> {
    let mut out = vec![false; sk.names.len()];
    sk.clips.iter().flat_map(|c| &c.channels).filter(|c| sk.moves(c)).for_each(|c| out[c.node] = true);
    out
}

/// For each bone of `to`, the one of `from` with its name. Some files have two nodes with the same one:
/// they go in order, and the ones that move come first.
fn namesakes(from: &Skeleton, to: &Skeleton) -> Vec<Option<usize>> {
    let (mut out, mut taken) = (vec![None; to.names.len()], vec![false; from.names.len()]);
    let sorted = |last: &dyn Fn(usize) -> bool, count: usize| {
        let mut nodes: Vec<usize> = (0..count).collect();
        nodes.sort_by_key(|i| last(*i));
        nodes
    };
    let moves = moving(from);
    let theirs = sorted(&|i| !moves[i], from.names.len());
    let own = sorted(&|i| !to.skins.iter().any(|s| s.joints.contains(&i)), to.names.len());
    for called in [str::to_string as fn(&str) -> String, bare] {
        let mut known: HashMap<String, Vec<usize>> = HashMap::new();
        for i in theirs.iter().rev().filter(|i| !taken[**i]) {
            known.entry(called(&from.names[*i])).or_default().push(*i);
        }
        known.remove("");
        for i in &own {
            if out[*i].is_none() {
                out[*i] = known.get_mut(&called(&to.names[*i])).and_then(Vec::pop);
                out[*i].iter().for_each(|a| taken[*a] = true);
            }
        }
    }
    out
}

// ----------------------------------------------------------------------
// from one body to the other
// ----------------------------------------------------------------------

/// A bone that has to turn for something under it to be seen that way from something else.
struct Aim {
    node: usize,
    from: usize,
    to: usize,
    way: Vec3,
    /// What it already points along, and can only turn about.
    along: Option<Vec3>,
}

impl Aim {
    /// What turns `now` to the way.
    fn turn(&self, now: Vec3) -> Quat {
        let across = |v: Vec3| self.along.map_or(v, |along| v.reject_from_normalized(along)).normalize_or_zero();
        let (now, way) = (across(now), across(self.way));
        match self.along {
            _ if now == Vec3::ZERO || way == Vec3::ZERO => Quat::IDENTITY,
            Some(along) => Quat::from_axis_angle(along, now.cross(way).dot(along).atan2(now.dot(way))),
            None => Quat::from_rotation_arc(now, way),
        }
    }
}

struct Link<'a> {
    from: &'a Skeleton,
    to: &'a Skeleton,
    /// Of each bone of `to`, the one of `from` that it goes along with.
    with: Vec<Option<usize>>,
    /// The nearest bone over each one that goes along with another.
    over: Vec<Option<usize>>,
    /// The body of `to`, and the one of `from`, if they have arms and legs.
    body: Option<Body>,
    their_body: Option<Body>,
    /// What turns `from` so that it faces like `to`.
    facing: Quat,
    /// How many times larger `to` is.
    larger: f32,
    /// How `from` stands, already turned.
    theirs: Stand,
    /// How `to` stands when it does as `from`: its arms are as open as the ones of `from`.
    own: Stand,
    own_locals: Vec<Trs>,
}

impl<'a> Link<'a> {
    fn new(from: &'a Skeleton, to: &'a Skeleton) -> Link<'a> {
        let mut with = namesakes(from, to);
        let (body, their_body) = (Body::of(to), Body::of(from));
        let moves = moving(from);
        // the names alone could take the shin of one for the thigh of the other, as both call it LeftLeg
        let all_named = (0..moves.len()).all(|i| !moves[i] || with.contains(&Some(i)));
        if let Some((own, theirs)) = body.as_ref().zip(their_body.as_ref()).filter(|_| !all_named) {
            let parts = own.parts(theirs);
            with.iter_mut().filter(|w| parts.iter().any(|(_, b)| **w == Some(*b))).for_each(|w| *w = None);
            parts.into_iter().for_each(|(a, b)| with[a] = Some(b));
        }
        let mut over = vec![None; with.len()];
        for &i in &to.order {
            over[i] = to.parents[i].and_then(|p| if with[p].is_some() { Some(p) } else { over[p] });
        }

        let own_locals = stance(to);
        let still = Stand::new(to, &own_locals);
        let theirs = Stand::new(from, &stance(from));
        let pairs: Vec<(usize, usize)> = with.iter().enumerate().filter_map(|(i, a)| Some((i, (*a)?))).collect();
        let left = from.skins.is_empty() && their_body.as_ref().is_some_and(|b| !b.even(&theirs, size(from)));
        let looks = body.as_ref().and_then(|b| b.looks(&still)).filter(|_| left);
        let facing = match (looks, &their_body) {
            (Some(looks), Some(theirs)) => theirs.facing(from, looks),
            _ => facing(&pairs, &still, &theirs),
        };
        let mut out = Link { from, to, with, over, body, their_body, facing, larger: 1.0, theirs: theirs.turned(facing), own: still, own_locals };
        out.larger = out.compare();
        if left || from.skins.is_empty() && caught(from) {
            out.stand_up(left);
        }
        out.stand_like_theirs();
        out
    }

    /// How many of the bones that move in `from` have one here, and how many move.
    fn found(&self) -> (usize, usize) {
        let moves = moving(self.from);
        ((0..moves.len()).filter(|i| moves[*i] && self.with.contains(&Some(*i))).count(), moves.iter().filter(|m| **m).count())
    }

    fn morph(&self, theirs: usize) -> Option<usize> {
        self.to.morph(&self.from.morphs.get(theirs)?.name)
    }

    /// The limbs of the body, from the trunk on: the legs up to the feet, and the arms up to the hands.
    fn limbs(&self, legs: bool) -> Vec<Vec<usize>> {
        let limbs = self.body.iter().flat_map(|b| if legs { b.legs.map(|l| l[..3].to_vec()) } else { b.arms.map(|a| a[1..].to_vec()) });
        limbs.map(|limb| limb.into_iter().flatten().filter(|i| self.with[*i].is_some()).collect()).collect()
    }

    /// How many times larger this body is: by the legs, so that the feet do not slide, or by all that both have.
    fn compare(&self) -> f32 {
        let theirs = |own: &[usize]| own.iter().filter_map(|i| self.with[*i]).collect::<Vec<usize>>();
        let mut ways = self.limbs(true);
        if ways.iter().all(|w| w.len() < 2) {
            ways = (0..self.with.len()).filter(|i| self.with[*i].is_some()).filter_map(|i| Some(vec![self.over[i]?, i])).collect();
        }
        let (mut a, mut b) = (0.0, 0.0);
        for way in ways {
            a += self.own.along(&way);
            b += self.theirs.along(&theirs(&way));
        }
        let ratio = a / b;
        if ratio.is_finite() && ratio > 1e-6 { ratio } else { 1.0 }
    }

    /// The file was left in some pose of its clip: its body is put to stand as this one does, bone by bone,
    /// each with the ones under it. `anyhow`: also when the bones have other axes.
    fn stand_up(&mut self, anyhow: bool) {
        let alike = self.same_axes();
        let aims = if alike.is_empty() && anyhow { self.aims() } else { vec![] };
        if alike.is_empty() && aims.is_empty() {
            return;
        }
        // (where they point says nothing of how the head looks to the sides, nor of how the arms are turned
        // about themselves: in the middle of what the clip does there are fewer chances to be wrong)
        let before = if alike.is_empty() { Stand::new(self.from, &usual(self.from)).turned(self.facing) } else { self.theirs.clone() };
        let mut by = vec![Quat::IDENTITY; before.at.len()];
        for &a in &self.from.order {
            let up = self.from.parents[a];
            by[a] = up.map_or(Quat::IDENTITY, |p| by[p]);
            if let Some((i, _)) = alike.iter().find(|p| p.1 == a) {
                by[a] = self.own.turn[*i] * before.turn[a].inverse();
            }
            for aim in aims.iter().filter(|aim| aim.node == a) {
                by[a] = aim.turn(by[a] * (before.at[aim.to] - before.at[aim.from])) * by[a];
            }
            self.theirs.turn[a] = by[a] * before.turn[a];
            self.theirs.at[a] = up.map_or(before.at[a], |p| self.theirs.at[p] + by[p] * (before.at[a] - before.at[p]));
        }
        // on the ground, under where this one is
        let linked = |i: usize| Some((i, self.with[i]?));
        let hips = self.body.as_ref().and_then(|b| linked(b.hips));
        let Some(top) = hips.or_else(|| self.to.order.iter().find_map(|i| linked(*i))) else { return };
        let feet: Vec<(usize, usize)> = self.limbs(true).iter().filter_map(|l| linked(*l.last()?)).collect();
        let gone = |p: &(usize, usize)| self.own.at[p.0] / self.larger - self.theirs.at[p.1];
        let mut by = gone(&top);
        if !feet.is_empty() {
            by.y = feet.iter().map(|f| gone(f).y).sum::<f32>() / feet.len() as f32;
        }
        self.theirs.at.iter_mut().for_each(|p| *p += by);
    }

    /// The bones that have the axes of the ones they go along with, if most do: what hangs from them is
    /// at the same sides.
    fn same_axes(&self) -> Vec<(usize, usize)> {
        let mut hang: Vec<Vec<[Vec3; 2]>> = vec![vec![]; self.with.len()];
        for (i, a) in self.with.iter().enumerate().filter_map(|(i, a)| Some((i, (*a)?))) {
            if let Some(p) = self.to.parents[i].filter(|p| self.with[*p].is_some() && self.with[*p] == self.from.parents[a]) {
                hang[p].push([self.to.rest[i].0, self.from.rest[a].0]);
            }
        }
        let alike = |hang: &[[Vec3; 2]]| {
            // of many, only how they are from each other counts: necks and shoulders are longer or shorter
            let middle = hang.iter().fold([Vec3::ZERO; 2], |m, h| [m[0] + h[0], m[1] + h[1]]).map(|m| m / hang.len() as f32);
            let from = if hang.len() > 1 { middle } else { [Vec3::ZERO; 2] };
            let sum = |a: usize, b: usize| hang.iter().map(|h| (h[a] - from[a]).dot(h[b] - from[b])).sum::<f32>();
            sum(0, 1) >= 0.9 * (sum(0, 0) * sum(1, 1)).sqrt()
        };
        // (one bone after another does not tell how they are turned about themselves: several from one do)
        if hang.iter().all(|h| h.len() < 2) {
            return vec![];
        }
        let mut same = vec![true; self.with.len()];
        for &i in &self.to.order {
            same[i] = self.to.parents[i].is_none_or(|p| same[p]) && (hang[i].is_empty() || alike(&hang[i]));
        }
        let linked: Vec<(usize, usize)> = (0..same.len()).filter_map(|i| Some((i, self.with[i]?))).collect();
        let alike: Vec<(usize, usize)> = linked.iter().copied().filter(|(i, _)| same[*i]).collect();
        if alike.len() * 5 >= linked.len() * 4 { alike } else { vec![] }
    }

    /// Where the bones of `from` have to point for its body to stand as this one.
    fn aims(&self) -> Vec<Aim> {
        let Some((own, theirs)) = self.body.as_ref().zip(self.their_body.as_ref()) else { return vec![] };
        let way = |own: [usize; 2]| Some((self.own.at[own[1]] - self.own.at[own[0]]).normalize_or_zero()).filter(|w| *w != Vec3::ZERO);
        let mut chains: Vec<Vec<usize>> = vec![std::iter::once(own.hips).chain(own.spine.iter().chain(&own.neck).copied()).chain(own.head).collect()];
        for s in 0..2 {
            chains.push(own.legs[s].into_iter().flatten().collect());
            chains.push(own.arms[s].into_iter().flatten().chain(own.fingers[s][2].first().copied()).collect());
            chains.extend(own.fingers[s].iter().cloned());
        }
        let mut out = vec![];
        for chain in chains {
            let mut chain: Vec<(usize, usize)> = chain.into_iter().filter_map(|i| Some((i, self.with[i]?))).collect();
            chain.extend(chain.last().and_then(|(i, a)| tip(self.to, *i).zip(tip(self.from, *a))));
            for w in chain.windows(2) {
                let ((i, a), (j, b)) = (w[0], w[1]);
                let Some(way) = way([i, j]) else { continue };
                // (all the ones from one to the other, when there are more)
                let mut to = b;
                for from in above(self.from, b).take_while(|p| self.from.is_under(*p, a)) {
                    out.push(Aim { node: from, from, to, way, along: None });
                    to = from;
                }
            }
        }
        // the hips and the chest have sides too
        let thighs = |b: &Body| Some([b.legs[0][0]?, b.legs[1][0]?]);
        let arms = |b: &Body| Some([b.arms[0][0].or(b.arms[0][1])?, b.arms[1][0].or(b.arms[1][1])?]);
        let chest = own.spine.last().and_then(|i| self.with[*i]);
        for (node, own, theirs) in [(self.with[own.hips], thighs(own), thighs(theirs)), (chest, arms(own), arms(theirs))] {
            if let (Some(node), Some(way), Some([from, to])) = (node, own.and_then(way), theirs) {
                let along = out.iter().find(|aim| aim.node == node).map(|aim| aim.way);
                out.push(Aim { node, from, to, way, along });
            }
        }
        out
    }

    /// Opens or closes the arms, and the legs, as the ones of `from` are.
    fn stand_like_theirs(&mut self) {
        let mut turned: Vec<Option<Quat>> = vec![None; self.with.len()];
        let mut follow = |chain: &[usize], mut by: Quat| {
            for w in chain.windows(2) {
                let (Some(a), Some(b)) = (self.with[w[0]], self.with[w[1]]) else { break };
                let own = (by * (self.own.at[w[1]] - self.own.at[w[0]])).normalize_or_zero();
                let their = (self.theirs.at[b] - self.theirs.at[a]).normalize_or_zero();
                if own != Vec3::ZERO && their != Vec3::ZERO {
                    by = Quat::from_rotation_arc(own, their) * by;
                }
                turned[w[0]] = Some(by);
            }
            by
        };
        for limb in self.limbs(true) {
            follow(&limb, Quat::IDENTITY);
        }
        for (arm, fingers) in self.limbs(false).iter().zip(self.body.iter().flat_map(|b| &b.fingers)) {
            let by = follow(arm, Quat::IDENTITY);
            for finger in fingers {
                let finger: Vec<usize> = finger.iter().copied().filter(|i| self.with[*i].is_some()).collect();
                follow(&finger, by);
            }
        }
        // the feet stay on the ground, whatever the legs do
        let feet: Vec<usize> = self.body.iter().flat_map(|b| b.legs.iter().filter_map(|l| l[2])).collect();
        feet.iter().for_each(|f| turned[*f] = Some(Quat::IDENTITY));

        let before = self.own.clone();
        for &i in &self.to.order {
            let parent = self.to.parents[i];
            turned[i] = turned[i].or(parent.and_then(|p| turned[p]));
            self.own.turn[i] = turned[i].unwrap_or_default() * before.turn[i];
            self.own_locals[i].1 = (parent.map_or(Quat::IDENTITY, |p| self.own.turn[p]).inverse() * self.own.turn[i]).normalize();
        }
        self.own = Stand::new(self.to, &self.own_locals);
        let Some(hips) = self.body.as_ref().map(|b| b.hips) else { return };
        let ends: Vec<usize> = self.limbs(true).iter().filter_map(|l| l.last().copied()).collect();
        if ends.is_empty() {
            return;
        }
        let up = ends.iter().map(|i| before.at[*i] - self.own.at[*i]).sum::<Vec3>() / ends.len() as f32;
        let parent = self.to.parents[hips].map_or(Mat4::IDENTITY, |p| self.to.globals(&self.own_locals)[p]);
        let by = parent.inverse().transform_vector3(up);
        if by.is_finite() {
            self.own_locals[hips].0 += by;
            self.own = Stand::new(self.to, &self.own_locals);
        }
    }

    /// One of the clips of `from`, for the bones of `to`.
    fn clip(&self, index: usize) -> SkClip {
        let clip = &self.from.clips[index];
        let times = times(clip);
        let locals: Vec<Vec<Trs>> = times.iter().map(|t| self.from.locals(Some(index), *t)).collect();
        let theirs: Vec<Stand> = locals.iter().map(|l| Stand::new(self.from, l).turned(self.facing)).collect();
        let (count, body_size) = (self.with.len(), size(self.from));
        let mut moves = vec![false; self.from.names.len()];
        clip.channels.iter().filter(|c| self.from.moves(c)).for_each(|c| moves[c.node] = true);

        // which bones go somewhere, besides turning: the hips do; of the others, only the ones that slide
        // along the clip (bodies of other sizes have other bones, and each keeps the length of its own)
        let slides: Vec<bool> = (0..count)
            .map(|i| {
                let Some(a) = self.with[i] else { return false };
                let over = self.over[i].filter(|p| moves[self.with[*p].unwrap()]).and_then(|p| self.with[p]);
                let place = |s: &Stand| over.map_or(s.at[a], |p| s.seen(a, p));
                let carries = over.is_none() || self.body.as_ref().is_some_and(|b| self.to.is_under(b.hips, i));
                let start = if carries { place(&self.theirs) } else { place(&theirs[0]) };
                theirs.iter().any(|s| place(s).distance(start) > body_size * SLIDES)
            })
            .collect();
        let swells: Vec<bool> = (0..count)
            .map(|i| {
                let Some(a) = self.with[i] else { return false };
                let by = |l: &Vec<Trs>| l[a].2 / self.from.rest[a].2;
                locals.iter().all(|l| by(l).is_finite()) && locals.iter().any(|l| (by(l) - Vec3::ONE).abs().max_element() > 0.01)
            })
            .collect();

        let mut keys: Vec<[Vec<[f32; 4]>; 3]> = (0..count).map(|_| Default::default()).collect();
        let flat = |v: Vec3| [v.x, v.y, v.z, 0.0];
        for (theirs, locals) in theirs.iter().zip(&locals) {
            let (mut turn, mut mats) = (vec![Quat::IDENTITY; count], vec![Mat4::IDENTITY; count]);
            let since = |a: usize| theirs.turn[a] * self.theirs.turn[a].inverse();
            for &i in &self.to.order {
                let (parent, over) = self.to.parents[i].map_or((Mat4::IDENTITY, Quat::IDENTITY), |p| (mats[p], turn[p]));
                let mut local = self.own_locals[i];
                if let Some(a) = self.with[i] {
                    local.1 = (over.inverse() * since(a) * self.own.turn[i]).normalize();
                    if swells[i] {
                        let by = locals[a].2 / self.from.rest[a].2;
                        // squashing only means the same where the axes are the same
                        let same = self.own.turn[i].angle_between(self.theirs.turn[a]) < 0.2;
                        local.2 *= if same { by } else { Vec3::splat(by.element_sum() / 3.0) };
                    }
                    if slides[i] {
                        let place = match self.over[i].map(|p| (p, self.with[p].unwrap())) {
                            None => self.own.at[i] + (theirs.at[a] - self.theirs.at[a]) * self.larger,
                            Some((p, b)) => {
                                let slid = theirs.turn[b] * (theirs.seen(a, b) - self.theirs.seen(a, b)) * self.larger;
                                mats[p].w_axis.truncate() + since(b) * (self.own.at[i] - self.own.at[p]) + slid
                            }
                        };
                        let place = parent.inverse().transform_point3(place);
                        local.0 = if place.is_finite() { place } else { local.0 };
                    }
                    keys[i][0].push(flat(local.0));
                    keys[i][1].push(local.1.to_array());
                    keys[i][2].push(flat(local.2));
                }
                turn[i] = over * local.1;
                mats[i] = parent * Mat4::from_scale_rotation_translation(local.2, local.1, local.0);
            }
        }

        let mut channels = vec![];
        let (tall, globals) = (size(self.to), self.to.globals(&self.own_locals));
        for (i, keys) in keys.into_iter().enumerate() {
            let own = self.own_locals[i];
            // (a bone that goes along with none stays as it stands)
            let still = [flat(own.0), own.1.to_array(), flat(own.2)];
            for ((target, values), still) in [Target::Translation, Target::Rotation, Target::Scale].into_iter().zip(keys).zip(still) {
                let (times, values) = if values.is_empty() { (vec![0.0], vec![still]) } else { (times.clone(), values) };
                let channel = Channel { node: i, target, times, values, step: false };
                if self.to.moves(&channel) {
                    // (the place of a bone is in the units of its parent)
                    let unit = self.to.parents[i].map_or(1.0, |p| globals[p].x_axis.length()).max(1e-6);
                    channels.push(thinned(channel, if target == Target::Translation { CLOSE * tall / unit } else { CLOSE }));
                }
            }
        }
        for c in clip.channels.iter().filter(|c| c.target == Target::Morph) {
            if let Some(node) = self.morph(c.node) {
                channels.push(Channel { node, target: Target::Morph, times: c.times.clone(), values: c.values.clone(), step: c.step });
            }
        }
        SkClip { name: clip.name.clone(), duration: clip.duration, channels, file: None }
    }
}

/// How to turn `theirs` for its bones to be where the ones of `own` are. Bodies are made facing one way
/// or the other, or lying down, but never somewhere in between.
fn facing(pairs: &[(usize, usize)], own: &Stand, theirs: &Stand) -> Quat {
    let middle = |at: &mut dyn Iterator<Item = Vec3>| at.sum::<Vec3>() / pairs.len().max(1) as f32;
    let a = middle(&mut pairs.iter().map(|p| own.at[p.0]));
    let b = middle(&mut pairs.iter().map(|p| theirs.at[p.1]));
    let alike = |turn: Quat| pairs.iter().map(|p| (turn * (theirs.at[p.1] - b)).dot(own.at[p.0] - a)).sum::<f32>();
    let most: f32 = pairs.iter().map(|p| (theirs.at[p.1] - b).length() * (own.at[p.0] - a).length()).sum();
    let mut best = (Quat::IDENTITY, alike(Quat::IDENTITY));
    for turn in square_turns() {
        let alike = alike(turn);
        if alike > best.1 + most * 0.02 {
            best = (turn, alike);
        }
    }
    best.0
}

/// A channel without the keys that the ones around them already give.
fn thinned(c: Channel, close: f32) -> Channel {
    let far = |a: [f32; 4], b: [f32; 4]| match c.target {
        Target::Rotation => Quat::from_array(a).angle_between(Quat::from_array(b)),
        _ => Vec3::new(a[0] - b[0], a[1] - b[1], a[2] - b[2]).length(),
    };
    let last = c.times.len() - 1;
    if c.values.iter().all(|v| far(*v, c.values[0]) < close) {
        return Channel { times: vec![c.times[0]], values: vec![c.values[0]], ..c };
    }
    let mut keep = vec![false; last + 1];
    (keep[0], keep[last]) = (true, true);
    let mut spans = vec![(0, last)];
    while let Some((a, b)) = spans.pop() {
        let line = Channel { times: vec![c.times[a], c.times[b]], values: vec![c.values[a], c.values[b]], ..c };
        let worst = (a + 1..b).map(|i| (i, far(line.sample(c.times[i]), c.values[i]))).max_by(|x, y| x.1.total_cmp(&y.1));
        if let Some((i, _)) = worst.filter(|w| w.1 > close) {
            keep[i] = true;
            spans.extend([(a, i), (i, b)]);
        }
    }
    let kept = |i: &usize| keep[*i];
    let times = (0..=last).filter(kept).map(|i| c.times[i]).collect();
    let values = (0..=last).filter(kept).map(|i| c.values[i]).collect();
    Channel { times, values, ..c }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::skel::Skin;
    use std::f32::consts::{PI, TAU};

    /// A person who looks at +Z with open arms: the parts, the one that each hangs from, and where it begins.
    const MIDDLE: [(&str, &str, [f32; 3]); 5] =
        [("hips", "", [0.0, 1.0, 0.0]), ("spine", "hips", [0.0, 1.1, 0.0]), ("chest", "spine", [0.0, 1.25, 0.0]), ("neck", "chest", [0.0, 1.5, 0.0]), ("head", "neck", [0.0, 1.6, 0.0])];
    const LEFT: [(&str, &str, [f32; 3]); 10] = [
        ("shoulder", "chest", [0.05, 1.45, 0.0]),
        ("arm", "shoulder", [0.2, 1.45, 0.0]),
        ("forearm", "arm", [0.48, 1.45, 0.0]),
        ("hand", "forearm", [0.74, 1.45, 0.0]),
        ("thumb", "hand", [0.78, 1.45, 0.04]),
        ("finger", "hand", [0.84, 1.45, 0.0]),
        ("thigh", "hips", [0.1, 0.95, 0.0]),
        ("shin", "thigh", [0.1, 0.52, 0.01]),
        ("foot", "shin", [0.1, 0.1, -0.02]),
        ("toes", "foot", [0.1, 0.02, 0.12]),
    ];

    /// What programs call the parts, in that order.
    struct Names([&'static str; 15], [&'static str; 2]);

    #[rustfmt::skip]
    const MIXAMO: Names = Names([
        "mixamorig:Hips", "mixamorig:Spine", "mixamorig:Spine1", "mixamorig:Neck", "mixamorig:Head", "mixamorig:*Shoulder", "mixamorig:*Arm", "mixamorig:*ForeArm",
        "mixamorig:*Hand", "mixamorig:*HandThumb1", "mixamorig:*HandMiddle1", "mixamorig:*UpLeg", "mixamorig:*Leg", "mixamorig:*Foot", "mixamorig:*ToeBase",
    ], ["Left", "Right"]);
    #[rustfmt::skip]
    const UNREAL: Names = Names([
        "pelvis", "spine_01", "spine_02", "neck_01", "head", "clavicle_*", "upperarm_*", "lowerarm_*",
        "hand_*", "thumb_01_*", "middle_01_*", "thigh_*", "calf_*", "foot_*", "ball_*",
    ], ["l", "r"]);
    #[rustfmt::skip]
    const BIPED: Names = Names([
        "Bip001 Pelvis", "Bip001 Spine", "Bip001 Spine1", "Bip001 Neck", "Bip001 Head", "Bip001 * Clavicle", "Bip001 * UpperArm", "Bip001 * Forearm",
        "Bip001 * Hand", "Bip001 * Finger0", "Bip001 * Finger2", "Bip001 * Thigh", "Bip001 * Calf", "Bip001 * Foot", "Bip001 * Toe0",
    ], ["L", "R"]);
    #[rustfmt::skip]
    const BLENDER: Names = Names([
        "hips", "spine", "chest", "neck", "head", "shoulder.*", "upper_arm.*", "forearm.*",
        "hand.*", "thumb.01.*", "f_middle.01.*", "thigh.*", "shin.*", "foot.*", "toe.*",
    ], ["L", "R"]);

    struct Part {
        name: &'static str,
        left: bool,
        over: Option<usize>,
        at: Vec3,
    }

    fn parts() -> Vec<Part> {
        let mut out: Vec<Part> = vec![];
        let sides = [true, false].into_iter().flat_map(|left| LEFT.map(|p| (p, left)));
        for ((name, over, [x, y, z]), left) in MIDDLE.map(|p| (p, true)).into_iter().chain(sides) {
            let over = out.iter().position(|p| p.name == over && (p.left == left || MIDDLE.iter().any(|m| m.0 == over)));
            out.push(Part { name, left, over, at: Vec3::new(if left { x } else { -x }, y, z) });
        }
        out
    }

    fn degrees(x: f32, y: f32, z: f32) -> Quat {
        Quat::from_euler(glam::EulerRot::YXZ, y.to_radians(), x.to_radians(), z.to_radians())
    }

    /// What a part turns along the clip of the tests, from how it is with open arms, besides the ones over it.
    fn swing(part: &Part, t: f32) -> Quat {
        let (wave, side) = ((t * TAU).sin(), if part.left { 1.0 } else { -1.0 });
        match part.name {
            "hips" => degrees(10.0 * wave, 40.0 * t, 5.0),
            "spine" => degrees(8.0, 10.0 * wave, 0.0),
            "chest" => degrees(12.0 * wave, 15.0, 4.0),
            "neck" | "head" => degrees(5.0, 12.0 * wave, 0.0),
            "shoulder" => degrees(0.0, 6.0 * wave, 5.0 * side),
            "arm" => degrees(20.0 * wave, 10.0 * side, -50.0 * side),
            "forearm" => degrees(10.0, (-45.0 - 30.0 * wave) * side, 0.0),
            "hand" => degrees(10.0 * wave, 0.0, -8.0),
            "thigh" => degrees(-35.0 * wave * side, 0.0, 3.0 * side),
            "shin" => degrees(25.0 + 20.0 * wave * side, 0.0, 0.0),
            "foot" => degrees(-10.0 * wave, 5.0 * side, 0.0),
            _ => degrees(5.0 * wave, 0.0, -15.0 * side),
        }
    }

    fn above_rest(t: f32) -> Vec3 {
        Vec3::new(0.04 * (t * TAU).sin(), -0.05 + 0.03 * (t * TAU * 2.0).cos(), 0.8 * t)
    }

    /// The same person as some program would write them.
    struct Rig {
        names: Names,
        tall: f32,
        /// How much the arms are lowered at rest, in degrees.
        lowered: f32,
        /// How a bone that goes this way is turned.
        axes: fn(Vec3) -> Quat,
        faces: Quat,
        /// The units of the bones, in metres.
        unit: f32,
        skin: bool,
        /// The file was left at this time of the clip.
        left: Option<f32>,
    }

    fn as_the_world(_: Vec3) -> Quat {
        Quat::IDENTITY
    }

    fn y_along(way: Vec3) -> Quat {
        if way.y < -0.99 { Quat::from_rotation_arc(Vec3::NEG_Y, way) * Quat::from_rotation_x(PI) } else { Quat::from_rotation_arc(Vec3::Y, way) }
    }

    fn x_along(way: Vec3) -> Quat {
        Quat::from_rotation_arc(Vec3::X, way) * Quat::from_rotation_x(1.2)
    }

    fn mixamo() -> Rig {
        Rig { names: MIXAMO, tall: 1.0, lowered: 0.0, axes: as_the_world, faces: Quat::IDENTITY, unit: 0.01, skin: true, left: None }
    }

    fn unreal() -> Rig {
        Rig { names: UNREAL, tall: 1.05, lowered: 45.0, axes: x_along, ..mixamo() }
    }

    fn biped() -> Rig {
        Rig { names: BIPED, tall: 2.4, lowered: 20.0, axes: x_along, faces: Quat::from_rotation_y(PI), unit: 0.0254, ..mixamo() }
    }

    fn blender() -> Rig {
        Rig { names: BLENDER, tall: 0.5, lowered: 60.0, axes: y_along, unit: 1.0, ..mixamo() }
    }

    impl Rig {
        /// How the bones are at a time of the clip, or at rest.
        fn stand(&self, t: Option<f32>) -> Stand {
            let parts = parts();
            let lower = |p: &Part| if p.name == "arm" { degrees(0.0, 0.0, if p.left { -self.lowered } else { self.lowered }) } else { Quat::IDENTITY };
            let posed = |swing: &dyn Fn(&Part) -> Quat, hips: Vec3| {
                let mut out = Stand { turn: vec![], at: vec![] };
                for p in &parts {
                    let over = p.over.map(|o| (out.turn[o], out.at[o], parts[o].at));
                    out.at.push(over.map_or(p.at + hips, |(turn, at, open)| at + turn * (p.at - open)));
                    out.turn.push(over.map_or(Quat::IDENTITY, |o| o.0) * swing(p));
                }
                out
            };
            let rest = posed(&lower, Vec3::ZERO);
            let mut now = t.map_or_else(|| rest.clone(), |t| posed(&|p| swing(p, t), above_rest(t)));
            for (i, p) in parts.iter().enumerate() {
                let next = match p.name {
                    "chest" => parts.iter().position(|q| q.name == "neck"),
                    "hand" => parts.iter().position(|q| q.name == "finger" && q.left == p.left),
                    _ => parts.iter().position(|q| q.over == Some(i)),
                };
                let way = next.map_or_else(|| rest.at[i] - rest.at[p.over.unwrap()], |n| rest.at[n] - rest.at[i]);
                now.turn[i] = self.faces * now.turn[i] * rest.turn[i].inverse() * (self.axes)(way.normalize());
                now.at[i] = self.faces * now.at[i] * self.tall;
            }
            now
        }

        fn locals(&self, t: Option<f32>) -> Vec<Trs> {
            let (now, root) = (self.stand(t), degrees(-90.0, 0.0, 0.0));
            let part = |(i, p): (usize, Part)| {
                let (turn, at) = p.over.map_or((root, Vec3::ZERO), |o| (now.turn[o], now.at[o]));
                (turn.inverse() * (now.at[i] - at) / self.unit, turn.inverse() * now.turn[i], Vec3::ONE)
            };
            std::iter::once((Vec3::ZERO, root, Vec3::splat(self.unit))).chain(parts().into_iter().enumerate().map(part)).collect()
        }

        fn skeleton(&self) -> Skeleton {
            let parts = parts();
            let name = |(i, p): (usize, &Part)| self.names.0[if i < 15 { i } else { i - 10 }].replace('*', self.names.1[!p.left as usize]);
            let mut sk = Skeleton {
                names: std::iter::once("Armature".to_string()).chain(parts.iter().enumerate().map(name)).collect(),
                rest: self.locals(self.left),
                parents: std::iter::once(None).chain(parts.iter().map(|p| Some(p.over.map_or(0, |o| o + 1)))).collect(),
                order: (0..=parts.len()).collect(),
                ..Default::default()
            };
            if self.skin {
                // (the mesh of an FBX is often in centimetres and lying down)
                let mesh = Mat4::from_rotation_x(-PI / 2.0) * Mat4::from_scale(Vec3::splat(0.01));
                let tied = sk.globals(&self.locals(None));
                sk.skins.push(Skin { joints: (1..=parts.len()).collect(), inverse_bind: tied[1..].iter().map(|m| m.inverse() * mesh).collect() });
            }
            let times: Vec<f32> = (0..=30).map(|i| i as f32 / 30.0).collect();
            let poses: Vec<Vec<Trs>> = times.iter().map(|t| self.locals(Some(*t))).collect();
            let channel = |node: usize, target: Target, value: &dyn Fn(&Trs) -> [f32; 4]| Channel { node, target, times: times.clone(), values: poses.iter().map(|p| value(&p[node])).collect(), step: false };
            let mut channels = vec![channel(1, Target::Translation, &|l| [l.0.x, l.0.y, l.0.z, 0.0])];
            channels.extend((1..=parts.len()).map(|i| channel(i, Target::Rotation, &|l| l.1.to_array())));
            sk.clips.push(SkClip { name: "Dance".into(), duration: 1.0, channels, file: None });
            sk
        }
    }

    /// How far the clip of a rig is, on another, from how that one does it: the worst turn, in degrees, and
    /// the worst place, in parts of the height. Not of the parts with these names.
    fn off(from: &Rig, to: &Rig, but: &[&str]) -> (f32, f32) {
        let mut sk = to.skeleton();
        sk.clips = clips(&from.skeleton(), &sk).unwrap();
        assert_eq!((sk.clips.len(), sk.clips[0].duration), (1, 1.0));
        let mut worst = (0.0f32, 0.0f32);
        for t in (0..=20).map(|i| i as f32 / 20.0) {
            let (now, right) = (Stand::new(&sk, &sk.locals(Some(0), t)), to.stand(Some(t)));
            for (i, _) in parts().iter().enumerate().filter(|(_, p)| !but.contains(&p.name)) {
                worst.0 = worst.0.max(now.turn[i + 1].angle_between(right.turn[i]).to_degrees());
                worst.1 = worst.1.max(now.at[i + 1].distance(right.at[i]) / to.tall);
            }
        }
        worst
    }

    #[test]
    fn every_body_does_a_clip_the_same_way() {
        let lying = || Rig { faces: Quat::from_rotation_x(-PI / 2.0), ..blender() };
        let left = || Rig { left: Some(0.3), ..blender() };
        let bare = || Rig { skin: false, ..unreal() };
        let rigs: [(&str, fn() -> Rig); 7] = [("mixamo", mixamo), ("unreal", unreal), ("biped", biped), ("blender", blender), ("lying", lying), ("left", left), ("bare", bare)];
        for (a, from) in rigs {
            for (b, to) in rigs {
                let (turn, place) = off(&from(), &to(), &[]);
                assert!(turn < 1.0 && place < 0.005, "{a} to {b}: {turn} degrees, {place} of the height");
            }
        }
    }

    #[test]
    fn a_file_left_in_the_middle_of_its_clip_is_put_to_stand() {
        // with nothing but bones, and with the axes that the character has
        for rig in [mixamo, unreal, biped, blender] {
            let from = Rig { left: Some(0.3), skin: false, tall: 1.4, ..rig() };
            let (turn, place) = off(&from, &rig(), &[]);
            assert!(turn < 1.0 && place < 0.005, "{turn} degrees, {place} of the height");
        }
        // turned to look elsewhere, and far from where it began
        for (from, to) in [(unreal(), unreal()), (blender(), biped()), (biped(), blender())] {
            let from = Rig { left: Some(4.0), skin: false, ..from };
            let (_, place) = off(&from, &to, &["thumb", "finger"]);
            assert!(place < 0.02, "{place} of the height");
        }
        // with others, no one can say how each arm was turned about itself, but all go to the right places
        for (from, to) in [(mixamo(), blender()), (blender(), mixamo()), (unreal(), blender()), (biped(), mixamo())] {
            let from = Rig { left: Some(0.3), skin: false, ..from };
            assert!(caught(&from.skeleton()));
            let (_, place) = off(&from, &to, &["thumb", "finger"]);
            assert!(place < 0.02, "{place} of the height");
            let limbs = ["shoulder", "arm", "forearm", "hand", "thumb", "finger", "thigh", "shin", "foot", "toes"];
            let (head, trunk) = (off(&from, &to, &limbs).0, off(&from, &to, &[&limbs[..], &["neck", "head"]].concat()).0);
            assert!(trunk < 2.0 && head < 12.0, "{trunk} degrees, and {head} in the head");
        }
    }

    #[test]
    fn a_part_that_only_one_has_does_not_matter() {
        // no fingers here, and one more bone in the spine there
        let without = |rig: Rig, parts: &[&str]| {
            let mut sk = rig.skeleton();
            for i in 0..sk.names.len() {
                if parts.iter().any(|p| sk.names[i].contains(p)) {
                    sk.names[i] = format!("Extra{i}");
                }
            }
            sk
        };
        let hands = ["Thumb", "Middle", "Toe"];
        let mut to = without(mixamo(), &hands);
        to.clips = clips(&blender().skeleton(), &to).unwrap();
        let mut from = without(biped(), &["Spine1"]);
        let end = |sk: &Skeleton, clip: Option<usize>, name: &str| Stand::new(sk, &sk.locals(clip, 0.7)).at[sk.names.iter().position(|n| n == name).unwrap()];
        let right = mixamo().stand(Some(0.7));
        for (name, part) in [("mixamorig:LeftHand", 8), ("mixamorig:RightFoot", 23), ("mixamorig:Head", 4)] {
            let at = end(&to, Some(0), name);
            assert!(at.distance(right.at[part]) < 0.005, "{name}: {at} and not {}", right.at[part]);
        }
        from.names[3] = "Bip001 Something".into();
        let mut to = mixamo().skeleton();
        to.clips = clips(&from, &to).unwrap();
        // (the legs do not know of the spine)
        let at = end(&to, Some(0), "mixamorig:RightFoot");
        assert!(at.distance(right.at[23]) < 0.005, "{at} and not {}", right.at[23]);
        // what goes along with nothing stays as it is with the mesh at rest
        let extra = to.names.len() - 1;
        assert!(!to.clips[0].channels.iter().any(|c| c.node == 0 || (c.node == extra && c.target == Target::Translation)));
    }

    /// A pole with a flag at its end.
    fn flag(size: f32, turn: Quat, names: [&str; 2]) -> Skeleton {
        let wave = |deg: f32| (turn.inverse() * Quat::from_rotation_z(deg.to_radians()) * turn).to_array();
        let channel = Channel { node: 1, target: Target::Rotation, times: vec![0.0, 0.5, 1.0], values: vec![wave(0.0), wave(60.0), wave(0.0)], step: false };
        Skeleton {
            names: names.map(str::to_string).to_vec(),
            rest: vec![(Vec3::ZERO, turn, Vec3::ONE), (turn.inverse() * Vec3::Y * size, Quat::IDENTITY, Vec3::ONE)],
            parents: vec![None, Some(0)],
            order: vec![0, 1],
            clips: vec![SkClip { name: "Wave".into(), duration: 1.0, channels: vec![channel], file: None }],
            ..Default::default()
        }
    }

    #[test]
    fn things_that_are_not_bodies_go_by_the_names() {
        let (from, mut to) = (flag(1.0, Quat::IDENTITY, ["Pole", "Flag"]), flag(3.0, Quat::from_rotation_y(1.0), ["pole", "FLAG"]));
        to.clips = clips(&from, &to).unwrap();
        let now = Stand::new(&to, &to.locals(Some(0), 0.5));
        let turned = now.turn[1] * Stand::new(&to, &to.rest).turn[1].inverse();
        assert!(turned.angle_between(Quat::from_rotation_z(PI / 3.0)) < 0.01, "{turned}");
        assert_eq!(to.clips[0].channels.len(), 1, "the pole does not move");
        // a person is not a flag
        let refused = clips(&from, &mixamo().skeleton()).err().unwrap();
        assert!(refused.contains("0") && refused.contains("1"), "{refused}");
        assert!(clips(&mixamo().skeleton(), &to).is_err());
        assert!(clips(&Skeleton { clips: vec![], ..from }, &to).is_err());
    }

    #[test]
    fn names_that_repeat_go_in_order() {
        // a mesh called like the bone, before it
        let mut from = flag(1.0, Quat::IDENTITY, ["Pole", "Flag"]);
        from.names.insert(0, "Flag".into());
        from.rest.insert(0, (Vec3::ZERO, Quat::IDENTITY, Vec3::ONE));
        (from.parents, from.order) = (vec![None, None, Some(1)], vec![0, 1, 2]);
        from.clips[0].channels[0].node = 2;
        assert_eq!(namesakes(&from, &flag(1.0, Quat::IDENTITY, ["Pole", "Flag"])), [Some(1), Some(2)]);
        assert_eq!(namesakes(&flag(1.0, Quat::IDENTITY, ["mixamorig:Hips", "mixamorig9:Head"]), &flag(1.0, Quat::IDENTITY, ["Hips", "head"])), [Some(0), Some(1)]);
    }

    #[test]
    fn keys_that_say_nothing_are_left_out() {
        let times: Vec<f32> = (0..=20).map(|i| i as f32 / 20.0).collect();
        let slide = |x: &dyn Fn(f32) -> f32| Channel { node: 0, target: Target::Translation, times: times.clone(), values: times.iter().map(|t| [x(*t), 0.0, 0.0, 0.0]).collect(), step: false };
        assert_eq!(thinned(slide(&|_| 2.0), 0.01).times, [0.0]);
        assert_eq!(thinned(slide(&|t| t * 3.0), 0.01).times, [0.0, 1.0]);
        let corner = thinned(slide(&|t| (t - 0.5).abs()), 0.01);
        assert_eq!(corner.times, [0.0, 0.5, 1.0]);
        let curve = thinned(slide(&|t| (t * TAU).sin()), 0.01);
        assert!(curve.times.len() < 21 && times.iter().all(|t| (curve.sample(*t)[0] - (t * TAU).sin()).abs() < 0.011));
    }

    #[test]
    fn faces_take_clips_by_the_names_of_the_morphs() {
        let face = |names: &[&str]| Skeleton { morphs: names.iter().map(|n| crate::morph::Morph { name: n.to_string(), rest: 0.0, reach: 1.0, bone: None }).collect(), ..Default::default() };
        let mut from = face(&["Blink", "Open"]);
        let channel = |node: usize| Channel { node, target: Target::Morph, times: vec![0.0, 1.0], values: vec![[0.0; 4], [1.0, 0.0, 0.0, 0.0]], step: false };
        from.clips.push(SkClip { name: "Talk".into(), duration: 1.0, channels: vec![channel(0), channel(1)], file: None });
        let clip = clips(&from, &face(&["Smile", "open"])).unwrap().remove(0);
        assert_eq!(clip.morphs().collect::<Vec<_>>(), [1]);
        assert!(clips(&from, &face(&["Smile"])).is_err());
    }
}
