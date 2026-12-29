//! Keyframe animation: clips with property tracks and timed markers (events).
//!
//! A clip animates entity properties over time and fires markers at exact instants, which is
//! how sounds, script events and camera cuts stay in sync with the motion. Clips are used both
//! for real-time animation (doors, platforms, effects started from a script) and for cutscenes.

use crate::scene::Scene;
use glam::Vec3;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::sync::Mutex;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Property {
    Position,
    Rotation,
    Scale,
    Color,
    /// Camera field of view (uses the first component).
    Fov,
    /// How much of a morph of its model there is (the first component). The second one is 1 when
    /// nothing was set by hand, and the clips of the model move it.
    Morph(Name),
}

impl Property {
    /// What objects have, whatever their model is.
    pub const ALL: [Property; 5] =
        [Property::Position, Property::Rotation, Property::Scale, Property::Color, Property::Fov];

    pub fn morph(name: &str) -> Property {
        Property::Morph(Name::new(name))
    }

    /// What each of its numbers is called.
    pub fn parts(self) -> &'static [&'static str] {
        match self {
            Property::Color => &["R", "G", "B"],
            Property::Fov | Property::Morph(_) => &[""],
            _ => &["X", "Y", "Z"],
        }
    }
}

/// A name that the program keeps only once, and passes around as easily as a number.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
pub struct Name(&'static str);

impl Name {
    pub fn new(text: &str) -> Name {
        static ALL: Mutex<BTreeSet<&'static str>> = Mutex::new(BTreeSet::new());
        let mut all = ALL.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(name) = all.get(text) {
            return Name(name);
        }
        let name: &'static str = Box::leak(text.into());
        all.insert(name);
        Name(name)
    }

    pub fn text(self) -> &'static str {
        self.0
    }
}

impl<'de> Deserialize<'de> for Name {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Name, D::Error> {
        Ok(Name::new(&String::deserialize(d)?))
    }
}

/// How the value moves from one key to the next.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Ease {
    Linear,
    /// Slow start and slow end.
    #[default]
    Smooth,
    /// Holds the value until the next key.
    Step,
    /// Starts slowly, arrives fast.
    EaseIn,
    /// Leaves fast, arrives slowly.
    EaseOut,
    /// Passes the target a little and comes back.
    Overshoot,
    /// Bounces on arrival, like a ball on the floor.
    Bounce,
    /// A curve shaped by two handles (drawn in the Curves view of the Timeline).
    Curve,
}

impl Ease {
    pub const ALL: [Ease; 8] =
        [Ease::Smooth, Ease::Linear, Ease::Step, Ease::EaseIn, Ease::EaseOut, Ease::Overshoot, Ease::Bounce, Ease::Curve];

    /// Maps the progress between two keys (0 to 1) to how much of the way is covered.
    pub fn apply(self, k: f32) -> f32 {
        match self {
            Ease::Linear => k,
            Ease::Smooth | Ease::Curve => k * k * (3.0 - 2.0 * k),
            Ease::Step => 0.0,
            Ease::EaseIn => k * k * k,
            Ease::EaseOut => 1.0 - (1.0 - k).powi(3),
            Ease::Overshoot => {
                let c = 1.70158;
                1.0 + (c + 1.0) * (k - 1.0).powi(3) + c * (k - 1.0).powi(2)
            }
            Ease::Bounce => {
                let (n, d) = (7.5625, 2.75);
                if k < 1.0 / d {
                    n * k * k
                } else if k < 2.0 / d {
                    let k = k - 1.5 / d;
                    n * k * k + 0.75
                } else if k < 2.5 / d {
                    let k = k - 2.25 / d;
                    n * k * k + 0.9375
                } else {
                    let k = k - 2.625 / d;
                    n * k * k + 0.984375
                }
            }
        }
    }
}

/// The default handles of a curve: the same shape as Smooth.
pub const SMOOTH_HANDLES: [f32; 4] = [0.42, 0.0, 0.58, 1.0];

/// A cubic Bézier from (0,0) to (1,1) with handles (x1,y1) and (x2,y2), like CSS
/// `cubic-bezier`: the progress covered at time fraction `k`.
pub fn bezier(h: [f32; 4], k: f32) -> f32 {
    let [x1, y1, x2, y2] = [h[0].clamp(0.0, 1.0), h[1], h[2].clamp(0.0, 1.0), h[3]];
    let curve = |a: f32, b: f32, s: f32| 3.0 * a * s * (1.0 - s) * (1.0 - s) + 3.0 * b * s * s * (1.0 - s) + s * s * s;
    // find s with x(s) = k (x is monotonic because the handles stay inside 0..1)
    let (mut lo, mut hi) = (0.0f32, 1.0f32);
    for _ in 0..30 {
        let mid = (lo + hi) * 0.5;
        if curve(x1, x2, mid) < k {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    curve(y1, y2, (lo + hi) * 0.5)
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Key {
    pub t: f32,
    pub value: [f32; 3],
    /// Applies to the stretch that starts at this key.
    #[serde(default)]
    pub ease: Ease,
    /// Handles of the curve when `ease` is Curve.
    #[serde(default = "smooth_handles", skip_serializing_if = "is_smooth")]
    pub handles: [f32; 4],
}

fn smooth_handles() -> [f32; 4] {
    SMOOTH_HANDLES
}

fn is_smooth(h: &[f32; 4]) -> bool {
    *h == SMOOTH_HANDLES
}

impl Key {
    pub fn new(t: f32, value: [f32; 3]) -> Key {
        Key { t, value, ease: Ease::default(), handles: SMOOTH_HANDLES }
    }

    /// The progress at fraction `k` of the stretch that starts at this key.
    pub fn progress(&self, k: f32) -> f32 {
        if self.ease == Ease::Curve {
            bezier(self.handles, k)
        } else {
            self.ease.apply(k)
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Track {
    pub entity: u64,
    pub property: Property,
    pub keys: Vec<Key>,
}

impl Track {
    /// Value at time `t`, or `None` for a track without keys.
    pub fn sample(&self, t: f32) -> Option<[f32; 3]> {
        let first = self.keys.first()?;
        if t <= first.t {
            return Some(first.value);
        }
        for pair in self.keys.windows(2) {
            let (a, b) = (&pair[0], &pair[1]);
            if t < b.t {
                let span = (b.t - a.t).max(1e-6);
                let mut k = ((t - a.t) / span).clamp(0.0, 1.0);
                k = a.progress(k);
                return Some(Vec3::from_array(a.value).lerp(Vec3::from_array(b.value), k).to_array());
            }
        }
        self.keys.last().map(|k| k.value)
    }

    /// Adds a key, or replaces the one already at that time. Returns its index.
    pub fn set_key(&mut self, t: f32, value: [f32; 3]) -> usize {
        if let Some(i) = self.keys.iter().position(|k| (k.t - t).abs() < 1e-3) {
            self.keys[i].value = value;
            return i;
        }
        let i = self.keys.iter().position(|k| k.t > t).unwrap_or(self.keys.len());
        self.keys.insert(i, Key::new(t, value));
        i
    }

    pub fn sort(&mut self) {
        self.keys.sort_by(|a, b| a.t.partial_cmp(&b.t).unwrap_or(std::cmp::Ordering::Equal));
    }
}

/// Something that happens at an exact instant of a clip.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Action {
    /// Runs `on <event>(arg)` in the entity's script (`arg` is omitted when empty).
    Send { entity: u64, event: String, #[serde(default)] arg: String },
    /// Plays a sound file from the project, as if it came from an object if there is one.
    Sound {
        file: String,
        #[serde(default = "one")]
        volume: f32,
        #[serde(default)]
        channel: crate::audio::Channel,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        on: Option<u64>,
    },
    /// Switches the game to another camera (a camera cut).
    Camera { entity: u64 },
    /// Shows text on the game screen.
    Hud { text: String },
    /// Runs `on <event>(arg)` in every script of the scene.
    Broadcast { event: String, #[serde(default)] arg: String },
    /// Shows a quick time event; the clip waits for the player's answer.
    /// The result reaches every script as `on qte_success(id)` or `on qte_fail(id)`.
    Qte {
        id: String,
        #[serde(default)]
        kind: crate::qte::QteKind,
        /// One key, or several separated by spaces for a sequence.
        keys: String,
        #[serde(default = "ten")]
        count: u32,
        #[serde(default = "one")]
        hold: f32,
        seconds: f32,
    },
    /// Starts another clip.
    Play { clip: String },
    /// Changes the speed of the game (1 = normal, 0.25 = slow motion).
    TimeScale { scale: f32 },
    /// Plays a video over the game screen (`videos/name.cryovid`); the game and the clip
    /// wait until it ends or the player skips it.
    Video { file: String },
    /// A line of dialogue or narration at the bottom of the screen, for some seconds.
    Subtitle { text: String, seconds: f32 },
    /// Fades the picture to black (`to` = 1) or back from black (`to` = 0) over some seconds.
    Fade { to: f32, seconds: f32 },
}

fn ten() -> u32 {
    10
}

fn one() -> f32 {
    1.0
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Marker {
    pub t: f32,
    pub action: Action,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Clip {
    pub name: String,
    pub duration: f32,
    #[serde(default)]
    pub looping: bool,
    /// Starts by itself when the game starts.
    #[serde(default)]
    pub autoplay: bool,
    /// Cutscene: the player's input is blocked and black bars are shown while it plays.
    #[serde(default)]
    pub cutscene: bool,
    #[serde(default)]
    pub tracks: Vec<Track>,
    #[serde(default)]
    pub markers: Vec<Marker>,
}

impl Clip {
    pub fn new(name: impl Into<String>) -> Clip {
        Clip {
            name: name.into(),
            duration: 3.0,
            looping: false,
            autoplay: false,
            cutscene: false,
            tracks: vec![],
            markers: vec![],
        }
    }

    pub fn track_mut(&mut self, entity: u64, property: Property) -> &mut Track {
        let i = match self.tracks.iter().position(|t| t.entity == entity && t.property == property) {
            Some(i) => i,
            None => {
                self.tracks.push(Track { entity, property, keys: vec![] });
                self.tracks.len() - 1
            }
        };
        &mut self.tracks[i]
    }

    /// Copies of keys (track entity and property, time relative to the first one).
    pub fn copy_keys(&self, picks: &[(usize, usize)]) -> Vec<CopiedKey> {
        let mut out: Vec<CopiedKey> = picks
            .iter()
            .filter_map(|(ti, ki)| {
                let tr = self.tracks.get(*ti)?;
                Some(CopiedKey { entity: tr.entity, property: tr.property, key: tr.keys.get(*ki)?.clone() })
            })
            .collect();
        let first = out.iter().map(|c| c.key.t).fold(f32::INFINITY, f32::min);
        for c in &mut out {
            c.key.t -= first;
        }
        out
    }

    /// Pastes copied keys starting at time `at` (on their tracks, created if needed);
    /// `entity` moves them all to another entity. Returns the pasted (track, key) pairs.
    pub fn paste_keys(&mut self, keys: &[CopiedKey], at: f32, entity: Option<u64>) -> Vec<(usize, usize)> {
        let mut placed = vec![];
        for c in keys {
            let e = entity.unwrap_or(c.entity);
            let t = (at + c.key.t).clamp(0.0, self.duration);
            let track = self.track_mut(e, c.property);
            let ki = track.set_key(t, c.key.value);
            track.keys[ki].ease = c.key.ease;
            track.keys[ki].handles = c.key.handles;
            let ti = self.tracks.iter().position(|tr| tr.entity == e && tr.property == c.property).unwrap_or(0);
            placed.push((ti, ki));
        }
        placed
    }

    /// Writes every track's value at time `t` into the scene.
    pub fn apply(&self, scene: &mut Scene, t: f32) {
        for track in &self.tracks {
            if let Some(v) = track.sample(t) {
                write_property(scene, track.entity, track.property, v);
            }
        }
    }

    /// Markers in the half-open interval `(from, to]` (plus the ones at exactly 0 when `from` is 0
    /// and `include_start` is set), in time order.
    pub fn markers_between(&self, from: f32, to: f32, include_start: bool) -> Vec<&Marker> {
        let mut out: Vec<&Marker> = self
            .markers
            .iter()
            .filter(|m| (m.t > from && m.t <= to) || (include_start && m.t <= from))
            .collect();
        out.sort_by(|a, b| a.t.partial_cmp(&b.t).unwrap_or(std::cmp::Ordering::Equal));
        out
    }
}

/// A key on the clipboard.
#[derive(Clone, Debug, PartialEq)]
pub struct CopiedKey {
    pub entity: u64,
    pub property: Property,
    pub key: Key,
}

/// Current value of a property on an entity (what a new key records).
pub fn read_property(scene: &Scene, entity: u64, property: Property) -> Option<[f32; 3]> {
    let e = scene.get(entity)?;
    Some(match property {
        Property::Position => e.position.to_array(),
        Property::Rotation => e.rotation.to_array(),
        Property::Scale => e.scale.to_array(),
        Property::Color => e.mesh.as_ref()?.color,
        Property::Fov => [e.camera.as_ref()?.fov, 0.0, 0.0],
        Property::Morph(name) => match e.mesh.as_ref().filter(|m| m.model.is_some())?.morphs.get(name.text()) {
            Some(weight) => [*weight, 0.0, 0.0],
            None => [0.0, 1.0, 0.0],
        },
    })
}

/// Gives a property of an entity this value, if it has such a thing.
pub fn write_property(scene: &mut Scene, entity: u64, property: Property, v: [f32; 3]) {
    let Some(e) = scene.get_mut(entity) else { return };
    match property {
        Property::Position => e.position = Vec3::from_array(v),
        Property::Rotation => e.rotation = Vec3::from_array(v),
        Property::Scale => e.scale = Vec3::from_array(v),
        Property::Color => {
            if let Some(m) = &mut e.mesh {
                m.color = v;
            }
        }
        Property::Fov => {
            if let Some(c) = &mut e.camera {
                c.fov = v[0].clamp(5.0, 170.0);
            }
        }
        Property::Morph(name) => {
            let Some(m) = &mut e.mesh else { return };
            match m.morphs.get_mut(name.text()) {
                _ if v[1] > 0.5 => _ = m.morphs.remove(name.text()),
                Some(weight) => *weight = v[0],
                None => _ = m.morphs.insert(name.text().into(), v[0]),
            }
        }
    }
}

/// A clip being played.
#[derive(Clone, Debug)]
pub struct Playing {
    pub clip: usize,
    pub t: f32,
    /// The clip has not been advanced yet (markers at time 0 still have to fire).
    pub fresh: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(keys: &[(f32, f32, Ease)]) -> Track {
        Track {
            entity: 1,
            property: Property::Position,
            keys: keys.iter().map(|(t, x, ease)| Key { ease: *ease, ..Key::new(*t, [*x, 0.0, 0.0]) }).collect(),
        }
    }

    #[test]
    fn sampling_interpolates_and_clamps() {
        let tr = track(&[(1.0, 0.0, Ease::Linear), (3.0, 10.0, Ease::Linear)]);
        assert_eq!(tr.sample(0.0).unwrap()[0], 0.0);
        assert!((tr.sample(2.0).unwrap()[0] - 5.0).abs() < 1e-5);
        assert_eq!(tr.sample(9.0).unwrap()[0], 10.0);
        assert!(track(&[]).sample(1.0).is_none());
    }

    #[test]
    fn step_holds_and_smooth_eases() {
        let step = track(&[(0.0, 0.0, Ease::Step), (2.0, 10.0, Ease::Step)]);
        assert_eq!(step.sample(1.9).unwrap()[0], 0.0);
        assert_eq!(step.sample(2.0).unwrap()[0], 10.0);
        let smooth = track(&[(0.0, 0.0, Ease::Smooth), (2.0, 10.0, Ease::Smooth)]);
        assert!(smooth.sample(0.5).unwrap()[0] < 2.5, "starts slowly");
        assert!((smooth.sample(1.0).unwrap()[0] - 5.0).abs() < 1e-4);
    }

    #[test]
    fn curves_follow_their_handles_and_keys_copy_and_paste() {
        // the default handles give the same shape as Smooth
        for k in [0.1, 0.3, 0.5, 0.8] {
            assert!((bezier(SMOOTH_HANDLES, k) - Ease::Smooth.apply(k)).abs() < 0.03, "{k}");
        }
        assert!((bezier([0.0, 0.0, 1.0, 1.0], 0.37) - 0.37).abs() < 1e-3, "straight handles are linear");
        assert!(bezier([0.2, 1.6, 0.4, 1.0], 0.5) > 1.0, "handles above 1 overshoot");
        let mut tr = track(&[(0.0, 0.0, Ease::Curve), (1.0, 10.0, Ease::Linear)]);
        tr.keys[0].handles = [0.9, 0.0, 1.0, 0.1]; // very slow start
        assert!(tr.sample(0.5).unwrap()[0] < 1.0);

        let mut clip = Clip::new("c");
        clip.tracks.push(tr);
        let copied = clip.copy_keys(&[(0, 0), (0, 1)]);
        assert_eq!(copied.len(), 2);
        let placed = clip.paste_keys(&copied, 2.0, Some(9));
        assert_eq!(placed.len(), 2);
        let t9 = clip.tracks.iter().find(|t| t.entity == 9).unwrap();
        assert_eq!(t9.keys.iter().map(|k| k.t).collect::<Vec<_>>(), [2.0, 3.0]);
        assert_eq!(t9.keys[0].ease, Ease::Curve);
        assert_eq!(t9.keys[0].handles, [0.9, 0.0, 1.0, 0.1]);
        // keys pasted past the end stop at the end of the clip
        clip.paste_keys(&copied, 2.5, Some(9));
        let t9 = clip.tracks.iter().find(|t| t.entity == 9).unwrap();
        assert!(t9.keys.iter().all(|k| k.t <= clip.duration));
        // old files without handles still load
        let k: Key = serde_json::from_str(r#"{"t":1.0,"value":[1,2,3],"ease":"Linear"}"#).unwrap();
        assert_eq!(k.handles, SMOOTH_HANDLES);
    }

    #[test]
    fn set_key_keeps_order_and_replaces() {
        let mut tr = track(&[]);
        tr.set_key(2.0, [2.0, 0.0, 0.0]);
        tr.set_key(1.0, [1.0, 0.0, 0.0]);
        tr.set_key(3.0, [3.0, 0.0, 0.0]);
        assert_eq!(tr.set_key(2.0, [9.0, 0.0, 0.0]), 1);
        let times: Vec<f32> = tr.keys.iter().map(|k| k.t).collect();
        assert_eq!(times, [1.0, 2.0, 3.0]);
        assert_eq!(tr.keys[1].value[0], 9.0);
    }

    #[test]
    fn markers_fire_once_per_interval() {
        let mut clip = Clip::new("c");
        for t in [0.0, 1.0, 2.0] {
            clip.markers.push(Marker { t, action: Action::Hud { text: format!("{t}") } });
        }
        assert_eq!(clip.markers_between(0.0, 0.5, true).len(), 1);
        assert_eq!(clip.markers_between(0.5, 1.0, false).len(), 1);
        assert_eq!(clip.markers_between(1.0, 1.5, false).len(), 0);
        assert_eq!(clip.markers_between(1.5, 3.0, false).len(), 1);
    }

    #[test]
    fn clip_applies_tracks_to_the_scene() {
        let mut scene = Scene::default_scene();
        let cube = scene.find_by_name("Cube").unwrap();
        let mut clip = Clip::new("move");
        clip.track_mut(cube, Property::Position).set_key(0.0, [0.0, 0.5, 0.0]);
        clip.track_mut(cube, Property::Position).set_key(2.0, [4.0, 0.5, 0.0]);
        clip.track_mut(cube, Property::Color).set_key(0.0, [1.0, 0.0, 0.0]);
        clip.apply(&mut scene, 2.0);
        let e = scene.get(cube).unwrap();
        assert_eq!(e.position.x, 4.0);
        assert_eq!(e.mesh.as_ref().unwrap().color, [1.0, 0.0, 0.0]);
        // a track pointing at a deleted entity is ignored
        scene.remove(cube);
        clip.apply(&mut scene, 1.0);
    }
}
