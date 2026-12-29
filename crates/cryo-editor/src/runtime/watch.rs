//! A running game as another computer shows it (see `online.rs`): what the one that runs it tells,
//! besides where things are, and how the other one follows. The other one runs no scripts and no
//! physics: it only shows and plays what it is told.

use super::*;
use crate::scene::{AnimLayer, Entity, Turn};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// What happened in the scene since the last time. Looks and events are read one by one: a broken
/// one is left out alone.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct News {
    pub gone: Vec<u64>,
    /// Objects that are new or look different, without their place.
    pub looks: Vec<(u64, serde_json::Value)>,
    pub motions: Vec<(u64, Option<Motion>)>,
    pub screen: Option<Screen>,
    pub events: Vec<serde_json::Value>,
}

/// What passes at once, and is not seen by looking at the scene.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub enum Event {
    /// A sound that starts, and what happens to it later: `key` is its number for the host.
    Sound { key: u64, file: String, way: Way },
    Change { key: u64, way: Way },
    Stop { key: u64 },
    StopClip { clip: usize },
    Silence,
    Channel { channel: crate::audio::Channel, volume: f32, seconds: f32 },
    Burst { at: Vec3, preset: String, count: u32, tint: Option<[f32; 3]>, toward: Vec3 },
    Effect { effect: Box<crate::fx::Emitter>, at: Vec3 },
    ClearEffects,
    Mark { look: Decal, on: Option<u64>, point: Vec3, normal: Vec3, toward: Vec3, size: f32, turn: Option<f32>, seconds: Option<f32> },
    ClearMarks,
}

/// What is over the scene: the HUD, texts, music, which camera.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct Screen {
    paused: bool,
    hud: String,
    values: BTreeMap<String, (f64, f64)>,
    hidden: Vec<String>,
    feed: Vec<(String, f64)>,
    bars: Vec<(String, f32, [f32; 3])>,
    banner: (String, f64),
    subtitle: (String, f64),
    crosshair: bool,
    fade: f32,
    mouse_lock: bool,
    camera: Option<u64>,
    /// The clips of the Timeline that are playing: a cutscene hides the HUD.
    clips: Vec<usize>,
    music: Option<(String, f32)>,
    /// The video on screen, and when it started.
    film: Option<(String, f64)>,
}

/// How a model is moving. Clips go on by themselves: only what changes their way is told.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct Motion {
    main: Clip,
    mix: Vec<(String, f32)>,
    layers: Vec<Layer>,
    /// The clip before, when the main one has taken over completely, and how long that takes.
    before: Option<(Clip, f64, f32)>,
    look: Option<[f32; 3]>,
    hands: [Option<[f32; 3]>; 2],
    morphs: BTreeMap<String, f32>,
    /// Morphs on their way: from what weight, when they arrive and how long they take.
    turns: Vec<(String, f32, f64, f32)>,
    /// Where the bones of who fell are, as the columns of their matrices.
    limp: Vec<[f32; 12]>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
struct Clip {
    name: String,
    /// Where it was in the clip when the game began: it is at `start + speed * time`.
    start: f64,
    speed: f32,
    looped: bool,
    blend: (String, f32),
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
struct Layer {
    clip: Clip,
    weight: f32,
    mask: String,
    additive: bool,
}

/// Hundredths, or thousandths: short to write, and what is still stays the same.
fn cents(n: f32) -> f32 {
    if n.is_finite() { (n * 100.0).round() / 100.0 } else { 0.0 }
}

fn mills(v: Vec3) -> [f32; 3] {
    v.to_array().map(|n| if n.is_finite() { (n * 1000.0).round() / 1000.0 } else { 0.0 })
}

impl Clip {
    fn of(name: &str, at: f32, speed: f32, looped: bool, blend: (&str, f32), time: f64) -> Clip {
        let speed = if speed.is_finite() { speed } else { 0.0 };
        Clip { name: name.into(), start: at as f64 - speed as f64 * time, speed, looped, blend: (blend.0.into(), cents(blend.1)) }
    }

    fn at(&self, time: f64) -> f32 {
        (self.start + self.speed as f64 * time) as f32
    }

    /// The same, and at the same point but for what nobody sees.
    fn goes_like(&self, other: &Clip) -> bool {
        (self.start - other.start).abs() < 0.02 && *self == Clip { start: self.start, ..other.clone() }
    }
}

impl Motion {
    pub fn of(m: &MeshRenderer, time: f64) -> Option<Motion> {
        let a = &m.anim;
        let still = a.limp.is_none() && a.look.is_none() && a.hands == [None; 2] && m.morphs.is_empty();
        if still && !m.is_animated() {
            return None;
        }
        let fade_len = if a.fade_len > 0.0 { a.fade_len } else { 0.25 };
        Some(Motion {
            main: Clip::of(&m.animation, a.time, m.anim_speed, m.anim_loop, (&m.blend_clip, m.blend), time),
            mix: m.mix.iter().map(|(clip, w)| (clip.clone(), cents(*w))).collect(),
            layers: m.layers.iter().map(|l| Layer { clip: Clip::of(&l.clip, l.time, l.speed, l.looping, ("", 0.0), time), weight: cents(l.weight), mask: l.mask.clone(), additive: l.additive }).collect(),
            before: (a.fade > 0.0).then(|| (Clip::of(&a.prev, a.prev_time, a.prev_speed, a.prev_loop, (&a.prev_blend.0, a.prev_blend.1), time), time + (a.fade * fade_len) as f64, fade_len)),
            look: a.look.map(mills),
            hands: a.hands.map(|h| h.map(mills)),
            morphs: m.morphs.iter().map(|(name, w)| (name.clone(), cents(*w))).collect(),
            turns: a.turns.iter().map(|t| (t.morph.clone(), cents(t.from), time + (t.seconds - t.time) as f64, t.seconds)).collect(),
            limp: a.limp.iter().flat_map(|l| l.bones.iter()).map(|b| {
                let [x, y, z, w] = [b.x_axis, b.y_axis, b.z_axis, b.w_axis].map(|c| mills(c.truncate()));
                [x[0], x[1], x[2], y[0], y[1], y[2], z[0], z[1], z[2], w[0], w[1], w[2]]
            }).collect(),
        })
    }

    /// Whether who follows the other one already shows this one.
    pub fn goes_like(&self, other: &Motion) -> bool {
        let near = |a: f64, b: f64| (a - b).abs() < 0.02;
        let clips = |a: &Clip, b: &Clip| a.goes_like(b);
        clips(&self.main, &other.main)
            && self.layers.len() == other.layers.len()
            && self.layers.iter().zip(&other.layers).all(|(a, b)| clips(&a.clip, &b.clip) && (a.weight, &a.mask, a.additive) == (b.weight, &b.mask, b.additive))
            && match (&self.before, &other.before) {
                (Some(a), Some(b)) => clips(&a.0, &b.0) && near(a.1, b.1) && a.2 == b.2,
                // (it ends by itself)
                (None, _) => true,
                _ => false,
            }
            && self.turns.iter().all(|t| other.turns.iter().any(|o| t.0 == o.0 && t.1 == o.1 && near(t.2, o.2) && t.3 == o.3))
            && (&self.mix, self.look, self.hands, &self.morphs, &self.limp) == (&other.mix, other.look, other.hands, &other.morphs, &other.limp)
    }

    /// Puts it on a model, as it is at that time of the game.
    pub fn put_on(&self, m: &mut MeshRenderer, time: f64) {
        (m.animation, m.anim_speed, m.anim_loop) = (self.main.name.clone(), self.main.speed, self.main.looped);
        (m.blend_clip, m.blend) = self.main.blend.clone();
        (m.mix, m.morphs) = (self.mix.clone(), self.morphs.clone());
        m.layers = self.layers.iter().map(|l| AnimLayer { weight: l.weight, mask: l.mask.clone(), speed: l.clip.speed, looping: l.clip.looped, additive: l.additive, ..AnimLayer::new(&l.clip.name) }).collect();
        m.anim = Default::default();
        m.anim.look = self.look.map(Vec3::from);
        m.anim.hands = self.hands.map(|h| h.map(Vec3::from));
        if let Some((clip, _, seconds)) = &self.before {
            m.anim.prev = clip.name.clone();
            (m.anim.prev_speed, m.anim.prev_loop, m.anim.fade_len) = (clip.speed, clip.looped, *seconds);
            m.anim.prev_blend = clip.blend.clone();
        }
        m.anim.turns = self.turns.iter().map(|(morph, from, _, seconds)| Turn { morph: morph.clone(), from: *from, time: 0.0, seconds: *seconds }).collect();
        if !self.limp.is_empty() {
            let bones = self.limp.iter().map(|b| Mat4::from_cols_array(&[b[0], b[1], b[2], 0.0, b[3], b[4], b[5], 0.0, b[6], b[7], b[8], 0.0, b[9], b[10], b[11], 1.0]));
            m.anim.limp = Some(crate::ragdoll::Limp::new(bones.collect()));
        }
        self.keep_time(m, time);
    }

    /// What goes on by itself, at that time of the game.
    pub fn keep_time(&self, m: &mut MeshRenderer, time: f64) {
        m.anim.time = self.main.at(time);
        for (l, told) in m.layers.iter_mut().zip(&self.layers) {
            l.time = told.clip.at(time);
        }
        if let Some((clip, over, seconds)) = &self.before {
            m.anim.prev_time = clip.at(time);
            m.anim.fade = ((over - time) as f32 / seconds.max(0.001)).clamp(0.0, 1.0);
        }
        for t in &mut m.anim.turns {
            if let Some((_, _, over, seconds)) = self.turns.iter().find(|told| told.0 == t.morph) {
                t.time = seconds - (over - time) as f32;
            }
        }
        m.anim.turns.retain(|t| t.time < t.seconds);
    }
}

/// An object as others see it: without its place, how it is moving, and what only the one that runs
/// the game needs.
pub fn face(e: &Entity) -> Entity {
    let mesh = e.mesh.clone().map(|m| MeshRenderer {
        animation: String::new(),
        anim_speed: 1.0,
        anim_loop: true,
        blend_clip: String::new(),
        blend: 0.0,
        layers: vec![],
        animator: None,
        morphs: BTreeMap::new(),
        mix: vec![],
        anim: Default::default(),
        ..m
    });
    let nowhere = (Vec3::ZERO, Vec3::ZERO, Vec3::ONE);
    let (position, rotation, scale) = nowhere;
    Entity { position, rotation, scale, mesh, physics: None, script: None, area: None, agent: None, nav_link: None, prefab: None, ..e.clone() }
}

/// Whether two objects have the same face, without making them.
pub fn same_face(a: &Entity, b: &Entity) -> bool {
    let mesh = |m: &MeshRenderer, o: &MeshRenderer| {
        // (every field has a name here, for a new one not to be forgotten)
        let MeshRenderer { shape, model, texture, color, shininess, unlit, cast_shadow, decals, model_bounds, ik, root_motion, animation: _, anim_speed: _, anim_loop: _, blend_clip: _, blend: _, layers: _, animator: _, morphs: _, mix: _, anim: _ } = m;
        (shape, model, texture, color, model_bounds, ik) == (&o.shape, &o.model, &o.texture, &o.color, &o.model_bounds, &o.ik) && (shininess, unlit, cast_shadow, decals, root_motion) == (&o.shininess, &o.unlit, &o.cast_shadow, &o.decals, &o.root_motion)
    };
    let Entity { id: _, name, tag, parent, position: _, rotation: _, scale: _, visible, mesh: m, light, camera, physics: _, script: _, emitter, decal, sound, echo, area: _, agent: _, nav_link: _, prefab: _ } = a;
    let meshes = match (m, &b.mesh) {
        (Some(m), Some(o)) => mesh(m, o),
        (None, None) => true,
        _ => false,
    };
    meshes && (name, tag, parent, visible, light, camera) == (&b.name, &b.tag, &b.parent, &b.visible, &b.light, &b.camera) && (emitter, decal, sound, echo) == (&b.emitter, &b.decal, &b.sound, &b.echo)
}

/// Whether a file told by another computer is one of the project: nothing outside of it is opened.
pub fn inside(file: &str) -> bool {
    !file.starts_with(['/', '\\']) && !file.contains(':') && !file.split(['/', '\\']).any(|part| part == "..")
}

/// Whether all the texts of something told are names, or files of the project.
fn all_inside(what: &serde_json::Value) -> bool {
    use serde_json::Value as J;
    match what {
        J::String(s) => inside(s),
        J::Array(list) => list.iter().all(all_inside),
        // (the name of an object and its tag are only words)
        J::Object(map) => map.iter().all(|(key, v)| key == "name" || key == "tag" || all_inside(v)),
        _ => true,
    }
}

/// An object or an event told by another computer.
pub fn read<T: serde::de::DeserializeOwned>(what: serde_json::Value) -> Option<T> {
    all_inside(&what).then(|| serde_json::from_value(what).ok()).flatten()
}

impl Queues {
    pub(super) fn tell(&mut self, what: impl FnOnce() -> Event) {
        if let Some(told) = &mut self.told {
            told.push(what());
        }
    }
}

impl Runtime {
    /// Nobody else shows this game any more.
    pub fn tell_nobody(&mut self) {
        (self.queues.told, self.audio.diary) = (None, None);
    }

    /// What happened since the last time. The first time, it starts to be kept.
    pub fn take_events(&mut self) -> Vec<Event> {
        let mut out = self.queues.told.replace(vec![]).unwrap_or_default();
        out.extend(self.audio.diary.replace(vec![]).unwrap_or_default());
        out
    }

    pub fn screen(&self, paused: bool) -> Screen {
        let q = &self.queues;
        let number = |n: f64| if n.is_finite() { n } else { 0.0 };
        Screen {
            paused,
            hud: self.hud.clone(),
            values: q.hud_values.iter().map(|(k, (v, most))| (k.clone(), (number(*v), number(*most)))).collect(),
            hidden: q.hud_hidden.clone(),
            feed: q.hud_feed.clone(),
            bars: q.bars.iter().map(|(name, v, c)| (name.clone(), number(*v as f64) as f32, c.map(cents))).collect(),
            banner: (q.banner.0.clone(), number(q.banner.1)),
            subtitle: (q.subtitle.0.clone(), number(q.subtitle.1)),
            crosshair: q.crosshair,
            fade: cents(self.fade),
            mouse_lock: q.mouse_lock,
            camera: self.active_camera,
            clips: self.playing.iter().map(|p| p.clip).collect(),
            music: self.audio.tune.clone(),
            film: self.film.as_ref().map(|f| (f.file.clone(), f.started)),
        }
    }

    /// `before`: what was shown until now.
    pub fn show_screen(&mut self, s: Screen, before: &Screen, logs: &mut Vec<LogLine>) {
        let q = &mut self.queues;
        (self.hud, q.hud_values, q.hud_hidden, q.hud_feed, q.bars) = (s.hud, s.values, s.hidden, s.feed, s.bars);
        (q.banner, q.subtitle, q.crosshair, q.mouse_lock) = (s.banner, s.subtitle, s.crosshair, s.mouse_lock);
        (self.fade, self.active_camera) = (s.fade, s.camera);
        self.playing = s.clips.into_iter().map(|clip| Playing { clip, t: 0.0, fresh: false }).collect();
        // (a file that is missing here is missed once, and not whenever something else changes)
        if s.film != before.film {
            q.video_stop = true;
            self.update_film(&InputState::default(), logs);
            if let Some((file, started)) = s.film.filter(|(file, _)| inside(file)) {
                self.queues.video = Some(file);
                self.update_film(&InputState::default(), logs);
                self.film.iter_mut().for_each(|f| f.started = started);
            }
        }
        if s.music != before.music {
            match s.music.filter(|(file, _)| inside(file)) {
                Some((file, volume)) => {
                    if let Err(e) = self.audio.music(&file, volume) {
                        log(logs, LogLevel::Warn, e);
                    }
                }
                None => self.audio.stop_music(),
            }
        }
    }

    /// Something that happened in the game that is followed. `sounds`: the number here of each of
    /// its sounds.
    pub fn happen(&mut self, scene: &Scene, what: Event, sounds: &mut HashMap<u64, u64>, logs: &mut Vec<LogLine>) {
        let done = match what {
            Event::Sound { key, file, way } => self.audio.play_as(&file, way).map(|here| {
                sounds.retain(|_, s| self.audio.is_playing(*s));
                sounds.insert(key, here);
            }),
            Event::Change { key, way } => {
                sounds.get(&key).into_iter().for_each(|s| self.audio.change(*s, |w| *w = way.clone()));
                Ok(())
            }
            Event::Stop { key } => {
                sounds.remove(&key).into_iter().for_each(|s| self.audio.stop(s));
                Ok(())
            }
            Event::StopClip { clip } => {
                self.audio.stop_clip(clip);
                Ok(())
            }
            Event::Silence => {
                self.audio.stop_all();
                Ok(())
            }
            Event::Channel { channel, volume, seconds } => {
                self.audio.set_channel(channel, volume, seconds);
                Ok(())
            }
            Event::Burst { at, preset, count, tint, toward } => self.fx.burst(at, &preset, count, tint, toward),
            Event::Effect { effect, at } => {
                self.fx.play(*effect, Mat4::from_translation(at));
                Ok(())
            }
            Event::ClearEffects => {
                self.fx.clear();
                Ok(())
            }
            Event::Mark { look, on, point, normal, toward, size, turn, seconds } => {
                self.marks.leave(scene, look, crate::decal::Spot { on, point, normal, toward }, size, turn, seconds);
                Ok(())
            }
            Event::ClearMarks => {
                self.marks.clear();
                Ok(())
            }
        };
        if let Err(e) = done {
            log(logs, LogLevel::Warn, e);
        }
    }

    /// Prepares it to show a game that runs elsewhere, by the eyes of a player.
    pub fn only_watch(&mut self, player: u8) {
        self.seat = Some(player);
        self.queues.rpg_def = None;
        self.playing.clear();
    }

    /// A frame of a game that runs elsewhere: `time` and `real_time` are its clocks now.
    pub fn follow(&mut self, scene: &mut Scene, time: f64, real_time: f64, logs: &mut Vec<LogLine>) {
        let dt = (time - self.time).clamp(0.0, 0.1) as f32;
        (self.time, self.real_time, self.queues.real_time) = (time, real_time, real_time);
        self.update_film(&InputState::default(), logs);
        self.queues.broadcast.clear();
        self.fx.run(scene, dt);
        self.marks.update(scene, dt);
        let ears = self.ears(scene);
        for problem in self.sources.update(scene, &mut self.audio, ears, dt) {
            log(logs, LogLevel::Warn, problem);
        }
    }
}

impl Screen {
    pub fn paused(&self) -> bool {
        self.paused
    }
}
