//! Animator: a state machine that picks the clip of a rigged model.
//!
//! States play a clip (optionally mixed with a second one by a parameter, like walk/run by
//! speed). Transitions move between states when their conditions on the parameters hold,
//! optionally only after a part of the clip has played (exit time), and cross-fade over a
//! duration. Scripts only set parameters: `model.set_param("speed", 3)`, `model.trigger("attack")`.

use crate::scene::MeshRenderer;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const EXT: &str = "cryoanim";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ParamKind {
    Float,
    Bool,
    /// Set by `trigger(...)`, cleared when a transition uses it.
    Trigger,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Param {
    pub name: String,
    pub kind: ParamKind,
    /// Starting value (bools: 0 or 1).
    #[serde(default)]
    pub value: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct State {
    pub name: String,
    pub clip: String,
    #[serde(default = "one")]
    pub speed: f32,
    #[serde(default = "yes")]
    pub looping: bool,
    /// Mixed with `clip` by the value of `blend_param` (0 = only `clip`, 1 = only this one).
    #[serde(default)]
    pub blend_clip: String,
    #[serde(default)]
    pub blend_param: String,
    /// Range of the parameter mapped to 0..1 of the mix.
    #[serde(default)]
    pub blend_min: f32,
    #[serde(default = "one")]
    pub blend_max: f32,
    /// Where the box is drawn in the graph.
    #[serde(default)]
    pub pos: [f32; 2],
    /// A 2D mix: clips placed on a plane (X = `blend_param`, Y = `param_y`), weighted by how
    /// close the two parameters are to each (walking in 8 directions, aiming up and down).
    /// When not empty it replaces `clip` and `blend_clip`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blend2d: Vec<BlendPoint>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub param_y: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BlendPoint {
    pub clip: String,
    pub x: f32,
    pub y: f32,
}

/// Weights of the points of a 2D mix for the position `p`: inverse squared distance, so a
/// point reached exactly gets all of it; the weights add up to 1.
pub fn weights_2d(points: &[BlendPoint], p: [f32; 2]) -> Vec<f32> {
    if points.is_empty() {
        return vec![];
    }
    let d2: Vec<f32> = points.iter().map(|q| (q.x - p[0]).powi(2) + (q.y - p[1]).powi(2)).collect();
    if let Some(i) = d2.iter().position(|d| *d < 1e-8) {
        return (0..points.len()).map(|j| if j == i { 1.0 } else { 0.0 }).collect();
    }
    let inv: Vec<f32> = d2.iter().map(|d| 1.0 / d).collect();
    let total: f32 = inv.iter().sum();
    inv.iter().map(|w| w / total).collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Op {
    Greater,
    Less,
    IsTrue,
    IsFalse,
    Triggered,
}

impl Op {
    pub const ALL: [Op; 5] = [Op::Greater, Op::Less, Op::IsTrue, Op::IsFalse, Op::Triggered];
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Cond {
    pub param: String,
    pub op: Op,
    #[serde(default)]
    pub value: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Transition {
    /// `None` = from any state.
    pub from: Option<usize>,
    pub to: usize,
    #[serde(default)]
    pub conditions: Vec<Cond>,
    /// Only after this fraction of the current clip has played (0.9 = 90 %).
    #[serde(default)]
    pub exit_time: Option<f32>,
    /// Cross-fade, in seconds.
    #[serde(default = "fade")]
    pub duration: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Animator {
    #[serde(default)]
    pub params: Vec<Param>,
    pub states: Vec<State>,
    #[serde(default)]
    pub entry: usize,
    #[serde(default)]
    pub transitions: Vec<Transition>,
}

fn one() -> f32 {
    1.0
}
fn yes() -> bool {
    true
}
fn fade() -> f32 {
    0.2
}

/// Where an entity's state machine is (not saved).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MachineState {
    pub started: bool,
    pub state: usize,
    /// Seconds spent in the current state.
    pub time: f32,
    pub params: BTreeMap<String, f32>,
    /// How many states were entered (lets tests and the graph see a change).
    pub entered: u32,
}

impl State {
    pub fn new(name: &str, clip: &str, pos: [f32; 2]) -> State {
        State {
            name: name.into(),
            clip: clip.into(),
            speed: 1.0,
            looping: true,
            blend_clip: String::new(),
            blend_param: String::new(),
            blend_min: 0.0,
            blend_max: 1.0,
            blend2d: vec![],
            param_y: String::new(),
            pos,
        }
    }
}

impl Animator {
    /// A starting graph for a model: a state per clip, Idle (or the first) as the entry, and,
    /// when the model has them, a locomotion state mixing Walk and Run by `speed`, plus
    /// one-shot attack and hit states triggered by `attack` and `hit` that go back by themselves.
    pub fn from_clips(clips: &[String]) -> Animator {
        let find = |n: &str| clips.iter().find(|c| c.eq_ignore_ascii_case(n)).cloned();
        let mut a = Animator { params: vec![], states: vec![], entry: 0, transitions: vec![] };
        let idle = find("idle").or_else(|| clips.first().cloned()).unwrap_or_default();
        a.states.push(State::new("Idle", &idle, [120.0, 100.0]));
        if let Some(walk) = find("walk").or_else(|| find("run")) {
            a.params.push(Param { name: "speed".into(), kind: ParamKind::Float, value: 0.0 });
            let mut s = State::new("Move", &walk, [330.0, 100.0]);
            if let (Some(run), true) = (find("run"), find("walk").is_some()) {
                s.blend_clip = run;
                s.blend_param = "speed".into();
                s.blend_min = 2.0;
                s.blend_max = 6.0;
            }
            a.states.push(s);
            let cond = |op, value| Cond { param: "speed".into(), op, value };
            a.transitions.push(Transition { from: Some(0), to: 1, conditions: vec![cond(Op::Greater, 0.1)], exit_time: None, duration: 0.2 });
            a.transitions.push(Transition { from: Some(1), to: 0, conditions: vec![cond(Op::Less, 0.1)], exit_time: None, duration: 0.25 });
        }
        let mut y = 220.0;
        for (clip, trigger) in [("attack1", "attack"), ("attack", "attack"), ("hit", "hit"), ("jump", "jump")] {
            let Some(c) = find(clip) else { continue };
            if a.params.iter().any(|p| p.name == trigger) {
                continue;
            }
            a.params.push(Param { name: trigger.into(), kind: ParamKind::Trigger, value: 0.0 });
            let mut s = State::new(&c, &c, [200.0, y]);
            s.looping = false;
            a.states.push(s);
            let i = a.states.len() - 1;
            a.transitions.push(Transition {
                from: None,
                to: i,
                conditions: vec![Cond { param: trigger.into(), op: Op::Triggered, value: 0.0 }],
                exit_time: None,
                duration: 0.1,
            });
            a.transitions.push(Transition { from: Some(i), to: 0, conditions: vec![], exit_time: Some(0.9), duration: 0.2 });
            y += 80.0;
        }
        if let Some(die) = find("die").or_else(|| find("death")) {
            a.params.push(Param { name: "dead".into(), kind: ParamKind::Bool, value: 0.0 });
            let mut s = State::new("Die", &die, [390.0, 220.0]);
            s.looping = false;
            a.states.push(s);
            let i = a.states.len() - 1;
            // nothing else may pull a dead model out of Die (a hit or an attack from Any)
            for t in a.transitions.iter_mut().filter(|t| t.from.is_none()) {
                t.conditions.push(Cond { param: "dead".into(), op: Op::IsFalse, value: 0.0 });
            }
            a.transitions.push(Transition {
                from: None,
                to: i,
                conditions: vec![Cond { param: "dead".into(), op: Op::IsTrue, value: 0.0 }],
                exit_time: None,
                duration: 0.15,
            });
        }
        a
    }

    pub fn param(&self, name: &str) -> Option<&Param> {
        self.params.iter().find(|p| p.name == name)
    }

    /// Gives a parameter another name, everywhere it is used.
    pub fn rename_param(&mut self, i: usize, name: &str) {
        let Some(p) = self.params.get_mut(i) else { return };
        let old = std::mem::replace(&mut p.name, name.to_string());
        if self.params.iter().any(|p| p.name == old) {
            return; // two had the same name: the other one keeps its uses
        }
        let uses = self.transitions.iter_mut().flat_map(|t| t.conditions.iter_mut().map(|c| &mut c.param));
        let mixes = self.states.iter_mut().flat_map(|s| [&mut s.blend_param, &mut s.param_y]);
        for used in uses.chain(mixes).filter(|u| **u == old) {
            *used = name.to_string();
        }
    }

    /// Fixes indices after states were removed.
    pub fn remove_state(&mut self, i: usize) {
        if self.states.len() <= 1 || i >= self.states.len() {
            return;
        }
        self.states.remove(i);
        self.transitions.retain(|t| t.to != i && t.from != Some(i));
        for t in &mut self.transitions {
            if t.to > i {
                t.to -= 1;
            }
            if let Some(f) = &mut t.from {
                if *f > i {
                    *f -= 1;
                }
            }
        }
        if self.entry >= i && self.entry > 0 {
            self.entry -= 1;
        }
    }
}

impl MachineState {
    pub fn value(&self, a: &Animator, name: &str) -> f32 {
        self.params.get(name).copied().or_else(|| a.param(name).map(|p| p.value)).unwrap_or(0.0)
    }
}

fn passes(a: &Animator, st: &MachineState, c: &Cond) -> bool {
    let v = st.value(a, &c.param);
    match c.op {
        Op::Greater => v > c.value,
        Op::Less => v < c.value,
        Op::IsTrue | Op::Triggered => v > 0.5,
        Op::IsFalse => v <= 0.5,
    }
}

fn enter(m: &mut MeshRenderer, a: &Animator, i: usize, fade: f32) {
    let Some(s) = a.states.get(i) else { return };
    // a 2D mix keeps time with its first clip
    let clip = s.blend2d.first().map(|p| p.clip.as_str()).unwrap_or(&s.clip);
    m.play_animation_over(clip, fade);
    m.anim_speed = s.speed;
    m.anim_loop = s.looping;
    m.anim.machine.state = i;
    m.anim.machine.time = 0.0;
    m.anim.machine.entered += 1;
}

/// Advances the state machine of a mesh: takes a transition when one is ready and keeps the
/// mix of the current state up to date.
pub fn step(m: &mut MeshRenderer, dt: f32) {
    let Some(a) = m.animator.take() else { return };
    if a.states.is_empty() {
        m.animator = Some(a);
        return;
    }
    if !m.anim.machine.started {
        m.anim.machine.started = true;
        for p in &a.params {
            m.anim.machine.params.entry(p.name.clone()).or_insert(if p.kind == ParamKind::Trigger { 0.0 } else { p.value });
        }
        enter(m, &a, a.entry.min(a.states.len() - 1), 0.0);
    }
    let cur = m.anim.machine.state.min(a.states.len() - 1);
    // how much of the current clip has played (seconds when its length is not known)
    let length = m.model.as_deref().and_then(|model| crate::assets::clip_duration(model, a.states[cur].blend2d.first().map(|p| p.clip.as_str()).unwrap_or(&a.states[cur].clip))).unwrap_or(1.0);
    let played = if length > 0.0 { m.anim.time / length } else { 1.0 };
    let candidates = a.transitions.iter().filter(|t| t.from.is_none() && t.to != cur).chain(a.transitions.iter().filter(|t| t.from == Some(cur)));
    let mut taken = None;
    for t in candidates {
        if t.to >= a.states.len() {
            continue;
        }
        let ready = t.exit_time.map(|e| played >= e).unwrap_or(true);
        if ready && t.conditions.iter().all(|c| passes(&a, &m.anim.machine, c)) && (t.exit_time.is_some() || !t.conditions.is_empty()) {
            taken = Some(t);
            break;
        }
    }
    if let Some(t) = taken {
        for c in &t.conditions {
            if c.op == Op::Triggered {
                m.anim.machine.params.insert(c.param.clone(), 0.0);
            }
        }
        enter(m, &a, t.to, t.duration);
    }
    let s = &a.states[m.anim.machine.state.min(a.states.len() - 1)];
    if !s.blend2d.is_empty() {
        let p = [m.anim.machine.value(&a, &s.blend_param), m.anim.machine.value(&a, &s.param_y)];
        m.mix = s.blend2d.iter().zip(weights_2d(&s.blend2d, p)).map(|(q, w)| (q.clip.clone(), w)).collect();
        m.blend_clip.clear();
        m.blend = 0.0;
    } else if s.blend_clip.is_empty() {
        m.mix.clear();
        m.blend_clip.clear();
        m.blend = 0.0;
    } else {
        m.mix.clear();
        m.blend_clip.clone_from(&s.blend_clip);
        let v = m.anim.machine.value(&a, &s.blend_param);
        // `blend_min` may be the larger one: the blend then runs the other way
        let span = s.blend_max - s.blend_min;
        m.blend = if span.abs() < 1e-4 { (v > s.blend_min) as i32 as f32 } else { ((v - s.blend_min) / span).clamp(0.0, 1.0) };
    }
    m.anim.machine.time += dt;
    m.animator = Some(a);
}

/// Sets a parameter of the entity's state machine (`trigger` = set until a transition uses it).
pub fn set_param(m: &mut MeshRenderer, name: &str, value: f32) -> Result<(), String> {
    let Some(a) = &m.animator else { return Err(tr!("this model has no Animator", "este modelo não tem Animator")) };
    if a.param(name).is_none() {
        let names: Vec<&str> = a.params.iter().map(|p| p.name.as_str()).collect();
        return Err(tr!("the Animator has no parameter `{name}` (it has: {})", "o Animator não tem o parâmetro `{name}` (ele tem: {})", names.join(", ")));
    }
    m.anim.machine.params.insert(name.to_string(), value);
    Ok(())
}

pub fn state_name(m: &MeshRenderer) -> String {
    match &m.animator {
        Some(a) if m.anim.machine.started => a.states.get(m.anim.machine.state).map(|s| s.name.clone()).unwrap_or_default(),
        Some(a) => a.states.get(a.entry).map(|s| s.name.clone()).unwrap_or_default(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::{MeshRenderer, Shape};

    fn knight_clips() -> Vec<String> {
        ["Idle", "Run", "Walk", "Attack1", "Hit", "Die"].iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn a_renamed_parameter_keeps_its_uses() {
        let mut a = Animator::from_clips(&knight_clips());
        let i = a.params.iter().position(|p| p.name == "speed").unwrap();
        a.rename_param(i, "pace");
        assert!(!serde_json::to_string(&a).unwrap().contains("\"speed\":\"") && a.states.iter().any(|s| s.blend_param == "pace"));
        let mut m = MeshRenderer::primitive(Shape::Cube);
        m.animator = Some(a);
        set_param(&mut m, "pace", 4.0).unwrap();
        m.advance_animation(0.016);
        assert_eq!(state_name(&m), "Move");
    }

    #[test]
    fn the_default_graph_moves_with_parameters_and_triggers() {
        let mut m = MeshRenderer::primitive(Shape::Cube);
        m.animator = Some(Animator::from_clips(&knight_clips()));
        m.advance_animation(0.016);
        assert_eq!(m.animation, "Idle");
        assert_eq!(state_name(&m), "Idle");

        // speed: Idle -> Move, mixing Walk and Run
        set_param(&mut m, "speed", 4.0).unwrap();
        m.advance_animation(0.016);
        assert_eq!(state_name(&m), "Move");
        assert_eq!(m.animation, "Walk");
        assert_eq!(m.blend_clip, "Run");
        assert!((m.blend - 0.5).abs() < 1e-4, "speed 4 is half way between 2 and 6: {}", m.blend);
        assert!(m.anim.fade > 0.0, "cross-fades");

        // a trigger goes to the attack from any state and is used up
        set_param(&mut m, "attack", 1.0).unwrap();
        m.advance_animation(0.016);
        assert_eq!(state_name(&m), "Attack1");
        assert!(!m.anim_loop);
        assert_eq!(m.anim.machine.params["attack"], 0.0);
        // it goes back to Idle after 90 % of the clip (length unknown here: 1 s)
        for _ in 0..50 {
            m.advance_animation(0.016);
        }
        assert_eq!(state_name(&m), "Attack1");
        let mut ticks = 0;
        while state_name(&m) == "Attack1" && ticks < 30 {
            m.advance_animation(0.016);
            ticks += 1;
        }
        assert!(ticks < 30);
        assert_eq!(state_name(&m), "Idle");
        // and from Idle to Move again, as speed is still 4
        m.advance_animation(0.016);
        assert_eq!(state_name(&m), "Move");

        // dead wins from anywhere and stays
        set_param(&mut m, "dead", 1.0).unwrap();
        m.advance_animation(0.016);
        assert_eq!(state_name(&m), "Die");
        let entered = m.anim.machine.entered;
        for _ in 0..100 {
            m.advance_animation(0.016);
        }
        assert_eq!(m.anim.machine.entered, entered, "an Any transition never re-enters its own state");
        set_param(&mut m, "hit", 1.0).unwrap();
        m.advance_animation(0.016);
        assert_eq!(state_name(&m), "Die", "a hit does not wake the dead");
        assert!(set_param(&mut m, "nope", 1.0).is_err());
    }

    #[test]
    fn a_2d_state_mixes_its_clips_by_two_parameters() {
        let mut a = Animator::from_clips(&knight_clips());
        a.params.push(Param { name: "move_x".into(), kind: ParamKind::Float, value: 0.0 });
        a.params.push(Param { name: "move_y".into(), kind: ParamKind::Float, value: 0.0 });
        let mut s = State::new("Strafe", "", [0.0, 0.0]);
        s.blend_param = "move_x".into();
        s.param_y = "move_y".into();
        for (c, x, y) in [("Idle", 0.0, 0.0), ("Walk", 0.0, 1.0), ("Run", 0.0, 2.0)] {
            s.blend2d.push(BlendPoint { clip: c.into(), x, y });
        }
        a.states.push(s);
        a.entry = a.states.len() - 1;
        let mut m = MeshRenderer::primitive(Shape::Cube);
        m.animator = Some(a);
        m.advance_animation(0.016);
        assert_eq!(m.animation, "Idle", "keeps time with its first clip");
        assert_eq!(m.mix[0], ("Idle".to_string(), 1.0));
        set_param(&mut m, "move_y", 2.0).unwrap();
        m.advance_animation(0.016);
        assert_eq!(m.mix.iter().find(|c| c.0 == "Run").unwrap().1, 1.0);
        let text = serde_json::to_string(m.animator.as_ref().unwrap()).unwrap();
        assert!(text.contains("blend2d"));
    }

    #[test]
    fn graphs_save_and_states_can_be_removed() {
        let mut a = Animator::from_clips(&knight_clips());
        let text = serde_json::to_string_pretty(&a).unwrap();
        let back: Animator = serde_json::from_str(&text).unwrap();
        assert_eq!(a, back);
        let n = a.transitions.len();
        a.remove_state(1); // Move
        assert!(a.transitions.len() < n);
        assert!(a.transitions.iter().all(|t| t.to < a.states.len() && t.from.map(|f| f < a.states.len()).unwrap_or(true)));
    }

    #[test]
    fn a_blend_can_run_backwards_and_a_fading_clip_keeps_its_speed() {
        let mut a = Animator::from_clips(&["Idle".to_string(), "Walk".to_string(), "Run".to_string()]);
        let i = a.states.iter().position(|s| !s.blend_clip.is_empty()).expect("a blended state");
        a.entry = i;
        a.states[i].blend_min = 6.0;
        a.states[i].blend_max = 2.0;
        a.states[i].speed = 1.0;
        let param = a.states[i].blend_param.clone();
        a.transitions.clear();
        let mut m = MeshRenderer::primitive(crate::scene::Shape::Cube);
        m.animator = Some(a);
        m.anim.machine.state = i;
        for (v, blend) in [(6.0, 0.0), (5.0, 0.25), (2.0, 1.0), (0.0, 1.0)] {
            set_param(&mut m, &param, v).unwrap();
            step(&mut m, 0.01);
            step(&mut m, 0.01);
            assert!((m.blend - blend).abs() < 1e-4, "{v} gives {}", m.blend);
        }
        // slow clip fading out while a fast one starts
        let mut m = MeshRenderer::primitive(crate::scene::Shape::Cube);
        m.play_animation("Slow", false);
        m.anim_speed = 0.5;
        m.advance_animation(1.0);
        m.play_animation("Fast", true);
        m.anim_speed = 4.0;
        m.advance_animation(0.1);
        assert!((m.anim.prev_time - 0.55).abs() < 1e-4, "{}", m.anim.prev_time);
        assert!((m.anim.time - 0.4).abs() < 1e-4, "{}", m.anim.time);
    }
}
