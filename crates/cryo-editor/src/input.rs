//! Game controllers and remappable controls.
//!
//! A gamepad's buttons become input names that scripts read like keys (`pad_a`, `pad_b`,
//! `pad_x`, `pad_y`, `pad_lb`, `pad_rb`, `pad_lt`, `pad_rt`, `pad_start`, `pad_select`,
//! `pad_up`, `pad_down`, `pad_left`, `pad_right`, `pad_ls`, `pad_rs`). The left stick adds to
//! `input.axis("horizontal")` and `"vertical"`, the right stick moves like the mouse (and is
//! also `input.axis("look_x")`, `"look_y"`), and the triggers are `"pad_lt"`, `"pad_rt"` axes.
//!
//! **Bindings** let one name stand for several inputs: with `space = [space, pad_a]`, a script
//! that reads `input.pressed("space")` also jumps with the gamepad's A button. A project may
//! list its own in `input.json`; the player can change them in the pause menu (Controls), and
//! those changes are kept in the user's settings.

use eframe::egui;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::Path;

/// The keys pressed in this frame, each with the modifiers (Ctrl, Shift...) held at that
/// instant. At the end of a slow frame Ctrl may be up again: read there, a quick Ctrl+S would
/// be lost.
pub struct Strokes(pub Vec<(egui::Key, egui::Modifiers)>);

impl Strokes {
    pub fn of(ctx: &egui::Context) -> Strokes {
        ctx.input(|i| {
            Strokes(
                i.events
                    .iter()
                    .filter_map(|e| match e {
                        egui::Event::Key { key, pressed: true, modifiers, .. } => Some((*key, *modifiers)),
                        _ => None,
                    })
                    .collect(),
            )
        })
    }

    pub fn pressed(&self, key: egui::Key) -> bool {
        self.0.iter().any(|k| k.0 == key)
    }

    /// Pressed with Ctrl (Cmd on macOS).
    pub fn cmd(&self, key: egui::Key) -> bool {
        self.0.iter().any(|k| k.0 == key && k.1.command)
    }

    /// Pressed without Ctrl.
    pub fn plain(&self, key: egui::Key) -> bool {
        self.0.iter().any(|k| k.0 == key && !k.1.command)
    }
}

/// The modifiers held when the mouse button of this frame was pressed or let go.
pub fn click_modifiers(ctx: &egui::Context) -> egui::Modifiers {
    ctx.input(|i| {
        let click = i.events.iter().rev().find_map(|e| match e {
            egui::Event::PointerButton { modifiers, .. } => Some(*modifiers),
            _ => None,
        });
        click.unwrap_or(i.modifiers)
    })
}

/// The names of `input.axis(...)`.
pub const AXES: [&str; 6] = ["horizontal", "vertical", "look_x", "look_y", "pad_lt", "pad_rt"];

/// One name a game reads (`input.down("space")`), with what the player can press for it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Binding {
    pub name: String,
    /// What it does, shown in the Controls menu.
    #[serde(default)]
    pub label: String,
    pub inputs: Vec<String>,
}

/// `input.json`.
#[derive(Serialize, Deserialize, Default)]
pub struct File {
    #[serde(default)]
    bindings: Vec<Binding>,
}

/// Bindings every project starts with: the keys the examples use, each with a gamepad button.
pub fn defaults() -> Vec<Binding> {
    let b = |name: &str, label: String, inputs: &[&str]| Binding {
        name: name.into(),
        label,
        inputs: inputs.iter().map(|s| s.to_string()).collect(),
    };
    vec![
        b("space", tr!("Jump / roll", "Pular / rolar"), &["space", "pad_a"]),
        b("shift", tr!("Run / guard", "Correr / defender"), &["shift", "pad_lb"]),
        b("mouse_left", tr!("Attack / fire", "Atacar / atirar"), &["mouse_left", "pad_rt"]),
        b("mouse_right", tr!("Heavy attack / aim", "Ataque forte / mirar"), &["mouse_right", "pad_lt"]),
        b("j", tr!("Attack", "Atacar"), &["j", "pad_x"]),
        b("k", tr!("Heavy attack", "Ataque forte"), &["k", "pad_y"]),
        b("e", tr!("Use", "Usar"), &["e", "pad_x"]),
        b("f", tr!("Special", "Especial"), &["f", "pad_y"]),
        b("q", tr!("Item", "Item"), &["q", "pad_rb"]),
        b("r", tr!("Reload", "Recarregar"), &["r", "pad_b"]),
        b("enter", tr!("Skip / confirm", "Pular cena / confirmar"), &["enter", "pad_a"]),
        // the skill bar of RPG games: the d-pad on a controller
        b("1", tr!("Skill 1", "Habilidade 1"), &["1", "pad_up"]),
        b("2", tr!("Skill 2", "Habilidade 2"), &["2", "pad_right"]),
        b("3", tr!("Skill 3", "Habilidade 3"), &["3", "pad_down"]),
        b("4", tr!("Skill 4", "Habilidade 4"), &["4", "pad_left"]),
    ]
}

/// The name scripts use for a key: the Shift, Ctrl and Alt of both sides are one key each.
pub fn key_name(name: &str) -> String {
    let name = name.to_lowercase();
    match name.as_str() {
        "shiftleft" | "shiftright" => "shift".into(),
        "controlleft" | "controlright" => "ctrl".into(),
        "altleft" | "altright" => "alt".into(),
        _ => name,
    }
}

fn read(project_dir: &Path) -> Option<Result<File, String>> {
    let text = std::fs::read_to_string(project_dir.join("input.json")).ok()?;
    Some(crate::format::read(&text, "format", crate::format::CONTROLS))
}

/// Why the project's `input.json` is not used, if it has one that cannot be.
pub fn problem(project_dir: &Path) -> Option<String> {
    let why = read(project_dir)?.err()?;
    Some(tr!("input.json could not be understood ({why}); the usual controls are used", "não foi possível entender o input.json ({why}); valem os controles de sempre"))
}

/// The project's bindings (`input.json`, else the defaults) with the player's changes on top.
pub fn load(project_dir: &Path, player: Option<&HashMap<String, Vec<String>>>) -> Vec<Binding> {
    let mut list = read(project_dir)
        .and_then(|f| f.ok())
        .map(|f| f.bindings)
        .filter(|b| !b.is_empty())
        .unwrap_or_else(defaults);
    if let Some(changes) = player {
        for b in &mut list {
            if let Some(inputs) = changes.get(&b.name) {
                b.inputs = inputs.iter().map(|k| key_name(k)).collect();
            }
        }
    }
    list
}

/// How many people may play on one computer.
pub const PLAYERS: usize = 4;

/// The state of a gamepad. One that is not connected has no name.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pad {
    pub name: Option<String>,
    pub buttons: HashSet<&'static str>,
    /// Left and right sticks (x right, y up), and the triggers, after the dead zone.
    pub lx: f32,
    pub ly: f32,
    pub rx: f32,
    pub ry: f32,
    pub lt: f32,
    pub rt: f32,
}

impl Pad {
    /// Several gamepads as if they were one.
    pub fn joined<'a>(pads: impl IntoIterator<Item = &'a Pad>) -> Pad {
        let mut all = Pad::default();
        for p in pads {
            all.name = all.name.take().or_else(|| p.name.clone());
            all.buttons.extend(&p.buttons);
            for (a, b) in [(&mut all.lx, p.lx), (&mut all.ly, p.ly), (&mut all.rx, p.rx), (&mut all.ry, p.ry), (&mut all.lt, p.lt), (&mut all.rt, p.rt)] {
                if b.abs() > a.abs() {
                    *a = b;
                }
            }
        }
        all
    }

    pub fn axes(&self) -> [f32; 6] {
        [self.lx, self.ly, self.rx, self.ry, self.lt, self.rt]
    }
}

/// The gamepads of each player, by their places in the list. One who plays alone may take any. Where
/// there are more people than gamepads, the first one, who has the keyboard, goes without.
pub fn share(pads: usize, players: usize) -> [Vec<usize>; PLAYERS] {
    let with_keyboard = (players > 1 && players > pads) as usize;
    std::array::from_fn(|n| match n {
        0 if players < 2 => (0..pads).collect(),
        _ => n.checked_sub(with_keyboard).filter(|i| *i < pads).into_iter().collect(),
    })
}

/// Gives a place to each gamepad that is connected. One that comes loose keeps its place, for nobody
/// to become another player: it is taken by the next gamepad to come, which may be the same.
fn seat(places: &mut Vec<usize>, connected: &[usize]) {
    for id in connected {
        if !places.contains(id) {
            match places.iter_mut().find(|p| !connected.contains(p)) {
                Some(free) => *free = *id,
                None => places.push(*id),
            }
        }
    }
}

pub struct Gamepads {
    gilrs: Option<gilrs::Gilrs>,
    /// The gamepad in each place, in the order in which they came.
    places: Vec<usize>,
    /// Recorded controllers (`CRYO_FAKE_PAD=file`, or several files separated as in `PATH`): what is
    /// pressed when, for testing games without a controller plugged in.
    fake: Vec<Vec<FakeInput>>,
    started: std::time::Instant,
}

/// One line of a fake controller file: `start seconds  how long  input` where the input is a
/// button (`pad_a`) or an axis with a value (`lx=-1`, `rt=0.8`).
#[derive(Clone, Debug, PartialEq)]
pub struct FakeInput {
    pub at: f32,
    pub hold: f32,
    pub what: String,
    pub value: f32,
}

/// Reads a fake controller file; lines starting with # are comments.
pub fn parse_fake_pad(text: &str) -> Result<Vec<FakeInput>, String> {
    let mut out = vec![];
    for (n, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let parts: Vec<&str> = line.split_whitespace().collect();
        let err = || format!("line {}: expected `start hold input`, got `{line}`", n + 1);
        if parts.len() != 3 {
            return Err(err());
        }
        let at: f32 = parts[0].parse().map_err(|_| err())?;
        let hold: f32 = parts[1].parse().map_err(|_| err())?;
        let (what, value) = match parts[2].split_once('=') {
            Some((a, v)) => (a.to_string(), v.parse().map_err(|_| err())?),
            None => (parts[2].to_string(), 1.0),
        };
        out.push(FakeInput { at, hold, what, value });
    }
    Ok(out)
}

/// The state of a fake controller `t` seconds after it started.
pub fn fake_pad_at(list: &[FakeInput], t: f32) -> Pad {
    let mut pad = Pad { name: Some("Fake controller".into()), ..Default::default() };
    for f in list.iter().filter(|f| t >= f.at && t < f.at + f.hold.max(0.02)) {
        match f.what.as_str() {
            "lx" => pad.lx = f.value,
            "ly" => pad.ly = f.value,
            "rx" => pad.rx = f.value,
            "ry" => pad.ry = f.value,
            "lt" => pad.lt = f.value,
            "rt" => pad.rt = f.value,
            b => {
                if let Some(name) = BUTTONS.iter().find(|x| **x == b) {
                    pad.buttons.insert(name);
                }
            }
        }
    }
    if pad.lt > 0.5 {
        pad.buttons.insert("pad_lt");
    }
    if pad.rt > 0.5 {
        pad.buttons.insert("pad_rt");
    }
    pad
}

/// Every gamepad button name.
pub const BUTTONS: [&str; 16] = [
    "pad_a", "pad_b", "pad_x", "pad_y", "pad_lb", "pad_rb", "pad_lt", "pad_rt", "pad_start", "pad_select", "pad_up", "pad_down", "pad_left", "pad_right", "pad_ls", "pad_rs",
];

fn dead(v: f32) -> f32 {
    let d = 0.18;
    if v.abs() < d {
        0.0
    } else {
        (v - d * v.signum()) / (1.0 - d)
    }
}

impl Gamepads {
    pub fn new() -> Gamepads {
        let files = std::env::var_os("CRYO_FAKE_PAD").unwrap_or_default();
        let read = |path: std::path::PathBuf| match std::fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|t| parse_fake_pad(&t)) {
            Ok(list) => Some(list),
            Err(e) => {
                eprintln!("CRYO_FAKE_PAD {}: {e}", path.display());
                None
            }
        };
        let fake: Vec<_> = std::env::split_paths(&files).filter(|p| !p.as_os_str().is_empty()).filter_map(read).collect();
        Gamepads { gilrs: if fake.is_empty() { gilrs::Gilrs::new().ok() } else { None }, places: vec![], fake, started: std::time::Instant::now() }
    }

    /// Controllers that press what they are told, whatever is plugged in.
    #[cfg(test)]
    pub fn recorded(lists: &[&str]) -> Gamepads {
        Gamepads { gilrs: None, places: vec![], fake: lists.iter().map(|l| parse_fake_pad(l).unwrap()).collect(), started: std::time::Instant::now() }
    }

    /// Reads the controllers (call once a frame).
    pub fn poll(&mut self) -> Vec<Pad> {
        if !self.fake.is_empty() {
            let t = self.started.elapsed().as_secs_f32();
            return self.fake.iter().map(|list| fake_pad_at(list, t)).collect();
        }
        let Some(g) = &mut self.gilrs else { return vec![] };
        while g.next_event().is_some() {}
        let connected: Vec<usize> = g.gamepads().filter(|(_, p)| p.is_connected()).map(|(id, _)| id.into()).collect();
        seat(&mut self.places, &connected);
        self.places.iter().map(|place| g.gamepads().find(|(id, p)| usize::from(*id) == *place && p.is_connected()).map(|(_, p)| Self::read(p)).unwrap_or_default()).collect()
    }

    fn read(pad: gilrs::Gamepad) -> Pad {
        use gilrs::{Axis, Button};
        let mut out = Pad { name: Some(pad.name().to_string()), ..Default::default() };
        for (button, name) in [
            (Button::South, "pad_a"),
            (Button::East, "pad_b"),
            (Button::West, "pad_x"),
            (Button::North, "pad_y"),
            (Button::LeftTrigger, "pad_lb"),
            (Button::RightTrigger, "pad_rb"),
            (Button::LeftTrigger2, "pad_lt"),
            (Button::RightTrigger2, "pad_rt"),
            (Button::Start, "pad_start"),
            (Button::Select, "pad_select"),
            (Button::DPadUp, "pad_up"),
            (Button::DPadDown, "pad_down"),
            (Button::DPadLeft, "pad_left"),
            (Button::DPadRight, "pad_right"),
            (Button::LeftThumb, "pad_ls"),
            (Button::RightThumb, "pad_rs"),
        ] {
            if pad.is_pressed(button) {
                out.buttons.insert(name);
            }
        }
        out.lx = dead(pad.value(Axis::LeftStickX));
        out.ly = dead(pad.value(Axis::LeftStickY));
        out.rx = dead(pad.value(Axis::RightStickX));
        out.ry = dead(pad.value(Axis::RightStickY));
        out.lt = pad.button_data(Button::LeftTrigger2).map(|d| d.value()).unwrap_or(0.0);
        out.rt = pad.button_data(Button::RightTrigger2).map(|d| d.value()).unwrap_or(0.0);
        // analog triggers count as pressed past half way
        if out.lt > 0.5 {
            out.buttons.insert("pad_lt");
        }
        if out.rt > 0.5 {
            out.buttons.insert("pad_rt");
        }
        out
    }
}

/// Turns raw inputs (keys, mouse buttons, gamepad buttons) into what the game reads: a bound
/// name is down while any of its inputs is down.
#[derive(Default)]
pub struct Resolver {
    down: HashSet<String>,
}

impl Resolver {
    /// `raw_down`: what is held now; `raw_pressed`/`raw_released`: what changed this frame (a
    /// quick tap can be pressed and released within one frame). Returns (down, pressed,
    /// released) as the game sees them.
    pub fn resolve(
        &mut self,
        raw_down: &HashSet<String>,
        raw_pressed: &HashSet<String>,
        raw_released: &HashSet<String>,
        bindings: &[Binding],
    ) -> (HashSet<String>, HashSet<String>, HashSet<String>) {
        let bound: HashSet<&str> = bindings.iter().map(|b| b.name.as_str()).collect();
        // a bound name follows its inputs only (its own key may have been moved elsewhere)
        let free = |k: &String| !bound.contains(k.as_str());
        let mut down: HashSet<String> = raw_down.iter().filter(|k| free(k)).cloned().collect();
        let mut pressed: HashSet<String> = raw_pressed.iter().filter(|k| free(k)).cloned().collect();
        let mut released: HashSet<String> = raw_released.iter().filter(|k| free(k)).cloned().collect();
        for b in bindings {
            if b.inputs.iter().any(|i| raw_down.contains(i)) {
                down.insert(b.name.clone());
            }
            if b.inputs.iter().any(|i| raw_pressed.contains(i)) && !self.down.contains(&b.name) {
                pressed.insert(b.name.clone());
            }
        }
        for b in bindings {
            if self.down.contains(&b.name) && !down.contains(&b.name) {
                released.insert(b.name.clone());
            }
        }
        self.down = down.clone();
        (down, pressed, released)
    }
}

/// What someone holds, has just pressed, and has just let go.
#[derive(Default, Clone)]
pub struct Keys {
    pub down: HashSet<String>,
    pub pressed: HashSet<String>,
    pub released: HashSet<String>,
}

impl Keys {
    /// The buttons of a gamepad, compared with the frame before: whoever had it then, a button that is
    /// held was not pressed now.
    pub fn add(&mut self, now: &Pad, before: &Pad) {
        let names = |of: &HashSet<&'static str>, but: &HashSet<&'static str>| of.difference(but).map(|b| b.to_string()).collect::<Vec<_>>();
        self.pressed.extend(names(&now.buttons, &before.buttons));
        self.released.extend(names(&before.buttons, &now.buttons));
        self.down.extend(now.buttons.iter().map(|b| b.to_string()));
    }

    /// What the game reads, with the names that the bindings give. `player`: what they held before.
    pub fn read(mut self, player: &mut Resolver, bindings: &[Binding]) -> Keys {
        // a key or click pressed and let go within one frame still counts as down for that frame
        self.down.extend(self.pressed.iter().cloned());
        let (down, pressed, released) = player.resolve(&self.down, &self.pressed, &self.released, bindings);
        Keys { down, pressed, released }
    }
}

/// How an input is shown in the Controls menu.
pub fn label(input: &str) -> String {
    match input {
        "pad_a" => "A".into(),
        "pad_b" => "B".into(),
        "pad_x" => "X".into(),
        "pad_y" => "Y".into(),
        "pad_lb" => "LB".into(),
        "pad_rb" => "RB".into(),
        "pad_lt" => "LT".into(),
        "pad_rt" => "RT".into(),
        "pad_start" => "Start".into(),
        "pad_select" => "Select".into(),
        "pad_up" => "D-pad ↑".into(),
        "pad_down" => "D-pad ↓".into(),
        "pad_left" => "D-pad ←".into(),
        "pad_right" => "D-pad →".into(),
        "pad_ls" => "L3".into(),
        "pad_rs" => "R3".into(),
        "mouse_left" => "Mouse L".into(),
        "mouse_right" => "Mouse R".into(),
        "mouse_middle" => "Mouse M".into(),
        other => crate::qte::key_label(other),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(keys: &[&str]) -> HashSet<String> {
        keys.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn both_shift_keys_are_one_key() {
        assert_eq!(key_name("ShiftLeft"), "shift");
        assert_eq!(key_name("ControlRight"), "ctrl");
        assert_eq!(key_name("W"), "w");
        // a control changed in an older version, when the sides had names of their own
        let player = [("shift".to_string(), vec!["shiftright".to_string()])].into_iter().collect();
        let list = load(Path::new("/nowhere"), Some(&player));
        assert_eq!(list.iter().find(|b| b.name == "shift").unwrap().inputs, vec!["shift"]);
    }

    #[test]
    fn a_fake_controller_presses_buttons_and_moves_sticks_on_time() {
        let list = parse_fake_pad("# menu\n1.0 0.2 pad_down\n2 3 ly=1\n2.5 0.5 rt=1\n").unwrap();
        assert_eq!(list.len(), 3);
        assert!(fake_pad_at(&list, 0.5).buttons.is_empty());
        assert!(fake_pad_at(&list, 1.1).buttons.contains("pad_down"));
        assert!(!fake_pad_at(&list, 1.3).buttons.contains("pad_down"));
        let p = fake_pad_at(&list, 2.7);
        assert_eq!(p.ly, 1.0);
        assert!(p.buttons.contains("pad_rt"), "a trigger past half way is a button too");
        assert!(parse_fake_pad("1 pad_a").is_err());
    }

    #[test]
    fn gamepads_are_shared_among_the_players() {
        let of = |pads, players| share(pads, players).map(|p| p.iter().map(|i| i + 1).collect::<Vec<_>>());
        let none = Vec::new;
        // alone: any of them. The second one is still known, for someone to join with it
        assert_eq!(of(2, 1), [vec![1, 2], vec![2], none(), none()]);
        // one for each, or the first player on the keyboard
        assert_eq!(of(2, 2), [vec![1], vec![2], none(), none()]);
        assert_eq!(of(1, 2), [none(), vec![1], none(), none()]);
        assert_eq!(of(2, 3), [none(), vec![1], vec![2], none()]);
        assert_eq!(of(4, 4), [vec![1], vec![2], vec![3], vec![4]]);
        assert_eq!(of(0, 2), [none(), none(), none(), none()]);
        // one that comes loose keeps its place until another one comes
        let mut places = vec![];
        for (connected, then) in [(vec![7], vec![7]), (vec![3, 7], vec![7, 3]), (vec![3], vec![7, 3]), (vec![3, 5], vec![5, 3]), (vec![5, 3, 7], vec![5, 3, 7])] {
            seat(&mut places, &connected);
            assert_eq!(places, then, "{connected:?}");
        }
        // several as one
        let (a, b) = (Pad { lx: -0.4, buttons: ["pad_a"].into(), ..Default::default() }, Pad { name: Some("B".into()), lx: 0.9, ly: 0.1, buttons: ["pad_b"].into(), ..Default::default() });
        let both = Pad::joined([&a, &b]);
        assert_eq!((both.name.as_deref(), both.lx, both.ly, both.buttons.len()), (Some("B"), 0.9, 0.1, 2));
    }

    #[test]
    fn a_gamepad_that_changes_hands_presses_nothing() {
        let bindings = defaults();
        let pad = |buttons: &[&'static str]| Pad { buttons: buttons.iter().copied().collect(), ..Default::default() };
        let (none, a) = (pad(&[]), pad(&["pad_a"]));
        let (mut one, mut two) = (Resolver::default(), Resolver::default());
        let play = |who: &mut Resolver, pads: &[(&Pad, &Pad)]| {
            let mut keys = Keys::default();
            pads.iter().for_each(|(now, before)| keys.add(now, before));
            let k = keys.read(who, &bindings);
            (k.pressed.contains("space"), k.down.contains("space"), k.released.contains("space"), k.pressed.contains("pad_a"))
        };
        assert_eq!(play(&mut one, &[(&a, &none)]), (true, true, false, true));
        assert_eq!(play(&mut one, &[(&a, &a)]), (false, true, false, false));
        // it goes to the second player with the button held
        assert_eq!(play(&mut one, &[]), (false, false, true, false));
        assert_eq!(play(&mut two, &[(&a, &a)]), (false, true, false, false));
        assert_eq!(play(&mut two, &[(&none, &a)]), (false, false, true, false));
        // a quick tap of a key is not lost
        let tap = Keys { pressed: set(&["w"]), released: set(&["w"]), ..Default::default() }.read(&mut one, &bindings);
        assert!(tap.down.contains("w") && tap.pressed.contains("w"));
    }

    #[test]
    fn bindings_join_keys_and_gamepad_buttons_and_can_be_remapped() {
        let mut r = Resolver::default();
        let b = defaults();
        let none = set(&[]);
        // the gamepad's A button is "space" for the game
        let (down, pressed, _) = r.resolve(&set(&["pad_a"]), &set(&["pad_a"]), &none, &b);
        assert!(down.contains("space") && pressed.contains("space") && pressed.contains("pad_a"));
        // held: no new press; let go: released
        let (_, pressed, _) = r.resolve(&set(&["pad_a"]), &none, &none, &b);
        assert!(!pressed.contains("space"));
        let (down, _, released) = r.resolve(&none, &none, &set(&["pad_a"]), &b);
        assert!(!down.contains("space") && released.contains("space"));
        // keys nobody bound pass through untouched
        let (down, pressed, _) = r.resolve(&set(&["w"]), &set(&["w"]), &none, &b);
        assert!(down.contains("w") && pressed.contains("w"));
        // a tap within one frame is still a press
        let (down, pressed, _) = r.resolve(&none, &set(&["space"]), &set(&["space"]), &b);
        assert!(!down.contains("space") && pressed.contains("space"));

        // the player moves jump to K: the space bar no longer jumps
        let mut changes = HashMap::new();
        changes.insert("space".to_string(), vec!["k".to_string(), "pad_a".to_string()]);
        let dir = std::env::temp_dir().join(format!("cryo_input_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mine = load(&dir, Some(&changes));
        let mut r = Resolver::default();
        let (down, _, _) = r.resolve(&set(&["space"]), &set(&["space"]), &none, &mine);
        assert!(!down.contains("space"));
        let (down, _, _) = r.resolve(&set(&["k"]), &set(&["k"]), &none, &mine);
        assert!(down.contains("space"));

        // a project can bring its own list
        assert_eq!(problem(&dir), None);
        std::fs::write(dir.join("input.json"), "{ half").unwrap();
        assert!(problem(&dir).unwrap().contains("input.json") && load(&dir, None) == defaults());
        std::fs::write(dir.join("input.json"), r#"{"bindings":[{"name":"jump","label":"Jump","inputs":["w","pad_a"]}]}"#).unwrap();
        assert_eq!(problem(&dir), None);
        let own = load(&dir, None);
        assert_eq!(own.len(), 1);
        let mut r = Resolver::default();
        assert!(r.resolve(&set(&["pad_a"]), &none, &none, &own).0.contains("jump"));
        std::fs::remove_dir_all(dir).ok();
    }
}
