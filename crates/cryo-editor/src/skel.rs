//! What moves in an imported model: its bones, what each one holds, its morphs, and the clips.

use crate::morph::Morph;
use glam::{Mat3, Mat4, Quat, Vec3};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

pub type Trs = (Vec3, Quat, Vec3);

#[derive(Clone, Copy, PartialEq)]
pub enum Target {
    Translation,
    Rotation,
    Scale,
    /// The weight of a morph.
    Morph,
}

pub struct Channel {
    /// The node that it moves, or the morph.
    pub node: usize,
    pub target: Target,
    pub times: Vec<f32>,
    /// xyz for translation and scale, xyzw for rotation, x for a weight.
    pub values: Vec<[f32; 4]>,
    pub step: bool,
}

impl Channel {
    /// Its value at a time.
    pub fn sample(&self, t: f32) -> [f32; 4] {
        let n = self.times.len().min(self.values.len());
        if n == 0 {
            return [0.0, 0.0, 0.0, 1.0];
        }
        if t <= self.times[0] {
            return self.values[0];
        }
        if t >= self.times[n - 1] {
            return self.values[n - 1];
        }
        let i = self.times[..n].partition_point(|x| *x <= t).clamp(1, n - 1);
        let (t0, t1) = (self.times[i - 1], self.times[i]);
        let (a, b) = (self.values[i - 1], self.values[i]);
        if self.step || t1 <= t0 {
            return a;
        }
        let k = (t - t0) / (t1 - t0);
        if self.target == Target::Rotation {
            let q = Quat::from_array(a).normalize().slerp(Quat::from_array(b).normalize(), k);
            q.to_array()
        } else {
            [a[0] + (b[0] - a[0]) * k, a[1] + (b[1] - a[1]) * k, a[2] + (b[2] - a[2]) * k, 0.0]
        }
    }
}

#[derive(Default)]
pub struct SkClip {
    pub name: String,
    pub duration: f32,
    pub channels: Vec<Channel>,
    /// Which of the files of `Skeleton::files` it came in. `None` for the ones of the model itself.
    pub file: Option<usize>,
}

impl SkClip {
    /// The morphs that it moves.
    pub fn morphs(&self) -> impl Iterator<Item = usize> + '_ {
        self.channels.iter().filter(|c| c.target == Target::Morph).map(|c| c.node)
    }
}

pub struct Skin {
    /// Node index of each joint.
    pub joints: Vec<usize>,
    pub inverse_bind: Vec<Mat4>,
}

/// What moves in a model: the tree of its nodes with the skins, its morphs, and the clips.
#[derive(Default)]
pub struct Skeleton {
    /// Name of every node (may be empty).
    pub names: Vec<String>,
    /// Rest pose of every node.
    pub rest: Vec<Trs>,
    pub parents: Vec<Option<usize>>,
    /// Node indices with parents always before their children.
    pub order: Vec<usize>,
    /// Empty when all that moves are the morphs.
    pub skins: Vec<Skin>,
    pub morphs: Vec<Morph>,
    pub clips: Vec<SkClip>,
    /// Other files that gave it clips: the way to each from the folder of the model (see `clips.rs`).
    pub files: Vec<String>,
}

/// What moves in each model seen so far, by its file: for scripts, which have no `Assets` at hand.
static KNOWN: OnceLock<Mutex<HashMap<PathBuf, Option<Arc<Skeleton>>>>> = OnceLock::new();

/// Remembers what moves in the model of a file (done by `Assets::model`).
pub fn remember(file: &Path, skeleton: Option<Arc<Skeleton>>) {
    if let Ok(mut known) = KNOWN.get_or_init(Default::default).lock() {
        known.insert(file.to_path_buf(), skeleton);
    }
}

/// Lets go of it, until someone needs it again.
pub fn forget(file: &Path) {
    if let Some(mut known) = KNOWN.get().and_then(|k| k.lock().ok()) {
        known.remove(file);
    }
}

/// What moves in the model of a file, read if no one did it yet.
pub fn of_file(file: &Path) -> Option<Arc<Skeleton>> {
    if let Some(known) = KNOWN.get_or_init(Default::default).lock().ok()?.get(file) {
        return known.clone();
    }
    let skeleton = crate::assets::load_model(file).ok().and_then(|m| m.skeleton);
    remember(file, skeleton.clone());
    skeleton
}

impl Skeleton {
    pub fn clip_index(&self, name: &str) -> Option<usize> {
        self.clips.iter().position(|c| c.name == name)
    }

    /// The topmost joint of the first skin (the hips of a character): the bone root motion
    /// is taken from.
    pub fn root_joint(&self) -> Option<usize> {
        let joints = &self.skins.first()?.joints;
        joints.iter().copied().find(|j| self.parents.get(*j).copied().flatten().map(|p| !joints.contains(&p)).unwrap_or(true))
    }

    /// Length of a clip in seconds (0 when there is no such clip).
    pub fn duration(&self, clip: Option<usize>) -> f32 {
        clip.and_then(|c| self.clips.get(c)).map(|c| c.duration).unwrap_or(0.0)
    }

    /// The node with this name (exact first, then ignoring case).
    pub fn node(&self, name: &str) -> Option<usize> {
        if name.is_empty() {
            return None;
        }
        self.names.iter().position(|n| n == name).or_else(|| self.names.iter().position(|n| n.eq_ignore_ascii_case(name)))
    }

    /// The morph with this name (exact first, then ignoring case).
    pub fn morph(&self, name: &str) -> Option<usize> {
        let find = |same: &dyn Fn(&str) -> bool| self.morphs.iter().position(|m| same(&m.name));
        find(&|n| n == name).or_else(|| find(&|n| n.eq_ignore_ascii_case(name)))
    }

    /// Whether a channel takes its node away from where it rests. (Many programs write keys for
    /// everything in the file, also for what stands still.)
    pub fn moves(&self, channel: &Channel) -> bool {
        let Some((t, r, s)) = self.rest.get(channel.node).filter(|_| channel.target != Target::Morph) else { return false };
        channel.values.iter().any(|v| match channel.target {
            Target::Rotation => Quat::from_array(*v).normalize().dot(*r).abs() < 1.0 - 1e-6,
            Target::Scale => (Vec3::new(v[0], v[1], v[2]) - *s).abs().max_element() > 1e-4,
            _ => (Vec3::new(v[0], v[1], v[2]) - *t).abs().max_element() > 1e-4,
        })
    }

    /// How far its morphs may take a corner when they have these weights.
    pub fn reach(&self, weights: &[f32]) -> f32 {
        self.morphs.iter().zip(weights).map(|(m, w)| m.reach * w.abs()).sum()
    }

    /// Whether `node` is `root` or hangs below it.
    pub fn is_under(&self, mut node: usize, root: usize) -> bool {
        loop {
            if node == root {
                return true;
            }
            match self.parents.get(node).copied().flatten() {
                Some(p) => node = p,
                None => return false,
            }
        }
    }

    /// Local transform of every node at time `t` of a clip (`None` gives the rest pose).
    pub fn locals(&self, clip: Option<usize>, t: f32) -> Vec<Trs> {
        let mut out = self.rest.clone();
        if let Some(clip) = clip.and_then(|c| self.clips.get(c)) {
            for ch in clip.channels.iter().filter(|c| c.target != Target::Morph) {
                let Some(node) = out.get_mut(ch.node) else { continue };
                let v = ch.sample(t);
                match ch.target {
                    Target::Translation => node.0 = Vec3::new(v[0], v[1], v[2]),
                    Target::Rotation => node.1 = Quat::from_array(v).normalize(),
                    Target::Scale => node.2 = Vec3::new(v[0], v[1], v[2]),
                    Target::Morph => {}
                }
            }
        }
        out
    }

    /// Weight of every morph at time `t` of a clip (`None` gives the ones at rest).
    pub fn weights(&self, clip: Option<usize>, t: f32) -> Vec<f32> {
        let mut out: Vec<f32> = self.morphs.iter().map(|m| m.rest).collect();
        if let Some(clip) = clip.and_then(|c| self.clips.get(c)).filter(|_| !out.is_empty()) {
            for ch in clip.channels.iter().filter(|c| c.target == Target::Morph) {
                if let Some(weight) = out.get_mut(ch.node) {
                    *weight = ch.sample(t)[0];
                }
            }
        }
        out
    }

    /// Mixes two poses: `w` = 0 gives `a`, 1 gives `b`.
    pub fn blend(a: &[Trs], b: &[Trs], w: f32) -> Vec<Trs> {
        a.iter().zip(b).map(|(a, b)| (a.0.lerp(b.0, w), a.1.slerp(b.1, w), a.2.lerp(b.2, w))).collect()
    }

    /// Model-space matrix of every node.
    pub fn globals(&self, locals: &[Trs]) -> Vec<Mat4> {
        let mut out = vec![Mat4::IDENTITY; locals.len()];
        for &i in &self.order {
            let (t, r, s) = locals[i];
            let local = Mat4::from_scale_rotation_translation(s, r, t);
            out[i] = match self.parents[i] {
                Some(p) => out[p] * local,
                None => local,
            };
        }
        out
    }

    /// The matrices that move each vertex from the bind pose to the given pose, per skin.
    pub fn skin_matrices(&self, globals: &[Mat4]) -> Vec<Vec<Mat4>> {
        self.skins
            .iter()
            .map(|s| {
                s.joints
                    .iter()
                    .zip(&s.inverse_bind)
                    .map(|(j, ibm)| globals.get(*j).copied().unwrap_or(Mat4::IDENTITY) * *ibm)
                    .collect()
            })
            .collect()
    }

    /// Time inside the clip for a clock that keeps running: wraps when looping, stops at the end otherwise.
    pub fn clip_time(&self, clip: Option<usize>, t: f32, looping: bool) -> f32 {
        let d = clip.and_then(|c| self.clips.get(c)).map(|c| c.duration).unwrap_or(0.0);
        if d <= 0.0 {
            0.0
        } else if looping {
            t.rem_euclid(d)
        } else {
            t.clamp(0.0, d)
        }
    }
}

/// Skin data of one sub-mesh, one entry per vertex.
#[derive(Clone)]
pub struct SkinData {
    pub skin: usize,
    pub positions: Vec<Vec3>,
    pub normals: Vec<Vec3>,
    pub joints: Vec<[u16; 4]>,
    pub weights: Vec<[f32; 4]>,
}

impl SkinData {
    /// What the joints that hold vertex `i` do to it.
    fn held(&self, mats: &[Mat4], i: usize) -> Mat4 {
        let (j, w) = (self.joints[i], self.weights[i]);
        let mut m = Mat4::ZERO;
        let mut total = 0.0;
        for k in 0..4 {
            if w[k] > 0.0 {
                if let Some(jm) = mats.get(j[k] as usize) {
                    m += *jm * w[k];
                    total += w[k];
                }
            }
        }
        if total < 1e-6 {
            m = Mat4::IDENTITY;
        } else if (total - 1.0).abs() > 1e-4 {
            m *= 1.0 / total;
        }
        m
    }

    /// Where the joints of vertex `i` take a point.
    pub fn place(&self, mats: &[Vec<Mat4>], i: usize, p: Vec3) -> Vec3 {
        mats.get(self.skin).map_or(p, |mats| self.held(mats, i).transform_point3(p))
    }

    /// Writes the skinned positions and normals into interleaved vertices (8 floats each).
    pub fn apply(&self, mats: &[Vec<Mat4>], vertices: &mut [f32]) {
        let Some(mats) = mats.get(self.skin) else { return };
        for (i, v) in vertices.chunks_exact_mut(8).enumerate().take(self.positions.len()) {
            let m = self.held(mats, i);
            let p = m.transform_point3(self.positions[i]);
            let n = (Mat3::from_mat4(m) * self.normals[i]).normalize_or_zero();
            v[0..3].copy_from_slice(&p.to_array());
            v[3..6].copy_from_slice(&n.to_array());
        }
    }

    /// The same after its morphs moved it.
    pub fn bent(&self, moves: &[[Vec3; 2]]) -> SkinData {
        let mut out = self.clone();
        for (i, m) in moves.iter().enumerate().take(out.positions.len()) {
            out.positions[i] += m[0];
            out.normals[i] += m[1];
        }
        out
    }
}
