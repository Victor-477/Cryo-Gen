//! Play mode: connects Cryo scripts to the scene (`self`, `input`, `scene`, `time` API).

mod live;
mod watch;
pub use watch::{face, inside, read, same_face, Event, Motion, News, Screen};

pub use live::{read_file, read_script, Breakpoints};

use crate::texts::Table;
use crate::anim::{Action, Playing};
use crate::api;
use crate::areas::{Areas, Happened};
use crate::audio::{Audio, Way};
use crate::sound::change_way;
use crate::decal::Decal;
use crate::physics;
use crate::qte::{Outcome, Qte, QteKind};
use crate::scene::{BodyKind, ColliderShape, MeshRenderer, Physics, PropValue, Scene, Shape};
use cryo_lang::{Host, Instance, Value};
use glam::{Mat4, Vec3};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::rc::Rc;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LogLevel {
    Info,
    Warn,
    Error,
}

#[derive(Clone, Debug)]
pub struct LogLine {
    pub level: LogLevel,
    pub text: String,
}

pub fn log(logs: &mut Vec<LogLine>, level: LogLevel, text: impl Into<String>) {
    if logs.len() > 2000 {
        logs.drain(0..500);
    }
    let text = text.into();
    // (an exported game has no Console)
    if std::env::var_os("CRYO_LOG").is_some_and(|v| v == "1") {
        eprintln!("{text}");
    }
    logs.push(LogLine { level, text });
}

#[derive(Default)]
pub struct InputState {
    pub down: HashSet<String>,
    pub pressed: HashSet<String>,
    pub released: HashSet<String>,
    /// Mouse movement this frame (pixels) and scroll.
    pub mouse_dx: f32,
    pub mouse_dy: f32,
    pub scroll: f32,
    /// Gamepad: left stick x/y, right stick x/y (y up), left and right triggers.
    pub pad: [f32; 6],
    /// Whether the player has something to play with.
    pub connected: bool,
    /// How many gamepads there are, whoever has them.
    pub gamepads: usize,
    /// What the players after the first one do.
    pub others: Vec<InputState>,
}

impl InputState {
    /// What the player of an `input` object of a script does.
    fn of(&self, object: &str) -> &InputState {
        static NOBODY: std::sync::LazyLock<InputState> = std::sync::LazyLock::new(InputState::default);
        match object["input".len()..].parse::<usize>() {
            Ok(n) => self.others.get(n.wrapping_sub(2)).unwrap_or(&NOBODY),
            Err(_) => self,
        }
    }

    fn axis(&self, name: &str) -> Option<f64> {
        let key = |k: &str| self.down.contains(k) as i32 as f64;
        Some(match name {
            "horizontal" => ((key("d") + key("right")).min(1.0) - (key("a") + key("left")).min(1.0) + self.pad[0] as f64).clamp(-1.0, 1.0),
            "vertical" => ((key("w") + key("up")).min(1.0) - (key("s") + key("down")).min(1.0) + self.pad[1] as f64).clamp(-1.0, 1.0),
            "look_x" => self.pad[2] as f64,
            "look_y" => self.pad[3] as f64,
            "pad_lt" => self.pad[4] as f64,
            "pad_rt" => self.pad[5] as f64,
            _ => return None,
        })
    }
}

pub fn prop_to_value(p: &PropValue) -> Value {
    match p {
        PropValue::Num(n) => Value::Num(*n),
        PropValue::Bool(b) => Value::Bool(*b),
        PropValue::Text(s) => Value::text(s),
        PropValue::Vec3(v) => Value::Vec3(*v),
    }
}

pub fn value_to_prop(v: &Value) -> Option<PropValue> {
    Some(match v {
        Value::Num(n) => PropValue::Num(*n),
        Value::Bool(b) => PropValue::Bool(*b),
        Value::Text(s) => PropValue::Text(s.to_string()),
        Value::Vec3(v) => PropValue::Vec3(*v),
        _ => return None,
    })
}

fn to_v(v: Vec3) -> Value {
    Value::Vec3([v.x as f64, v.y as f64, v.z as f64])
}

fn from_v(v: &Value, what: &str) -> Result<Vec3, String> {
    match v {
        Value::Vec3(a) => {
            let v = Vec3::new(a[0] as f32, a[1] as f32, a[2] as f32);
            // an object placed there would vanish, and take what touches it along
            if !v.is_finite() {
                return Err(tr!("`{what}` got ({}, {}, {}), which is not a place (a division by zero?)", "`{what}` recebeu ({}, {}, {}), que não é um lugar (uma divisão por zero?)", a[0], a[1], a[2]));
            }
            Ok(v)
        }
        other => Err(wrong_type(what, "vec3", other)),
    }
}

/// A scheduled `send`: created by `after(...)` and `every(...)` in scripts.
struct Timer {
    at: f64,
    entity: u64,
    event: String,
    args: Vec<Value>,
    every: Option<f64>,
}

enum AnimCmd {
    Play(String),
    Stop(String),
}

/// What scripts ask the engine to do, applied between events, plus the state they share.
#[derive(Default)]
struct Queues {
    /// The walkable area for agents and `scene.path`, baked the first time it is needed.
    nav: Option<crate::navbake::Keeper>,
    destroy: Vec<u64>,
    /// Entities placed from prefabs this frame: their scripts start at the end of the frame.
    spawned: Vec<u64>,
    /// `scene.load(...)`: the scene to switch to.
    load_scene: Option<String>,
    /// The areas that are in the scene: the objects that brought them, and their files.
    areas: Vec<(u64, String)>,
    /// `menu.open(id)` / `menu.close()` (empty text): asked of the game's menus.
    menu_request: Option<String>,
    /// The texts of the game, in the language of the player; `language.set(code)` asks for another.
    texts: Rc<Table>,
    language_request: Option<String>,
    /// A menu screen is on (told by the app each frame).
    menu_open: bool,
    /// The game's own options (menus.json), as scripts read them with `option(id)`.
    options: std::collections::BTreeMap<String, Value>,
    messages: Vec<(u64, String, Vec<Value>)>,
    /// Prefabs already read by `scene.spawn_prefab`, with their colliders: a shooter spawns the
    /// same bullet again and again.
    prefabs: HashMap<String, Rc<Vec<crate::scene::Entity>>>,
    /// `emit(...)`: events for every script in the scene.
    broadcast: Vec<(String, Vec<Value>)>,
    timers: Vec<Timer>,
    cancel: Vec<(u64, String)>,
    anim: Vec<AnimCmd>,
    camera: Option<u64>,
    /// A quick time event waiting to start, and a request to cancel the current one.
    qte: Option<Qte>,
    /// How many people play: what a script said, or the last one that a script asked for.
    players: Option<usize>,
    asked: usize,
    qte_cancel: bool,
    qte_active: bool,
    qte_progress: f32,
    /// `global.name`: values shared by every script.
    globals: HashMap<String, Value>,
    /// `bar("Health", 0.7)`: meters on the game screen, in the order they were created.
    bars: Vec<(String, f32, [f32; 3])>,
    /// `banner("text", seconds)`: big text in the middle of the screen, and when it leaves (real time).
    banner: (String, f64),
    crosshair: bool,
    real_time: f64,
    /// `time.scale`: 1 is normal speed, 0.25 is slow motion.
    time_scale: f64,
    /// `input.lock_mouse(true)`: the game keeps the mouse (first-person cameras).
    mouse_lock: bool,
    /// `video.play(file)` or a Timeline event: a video waiting to start, and a request to stop.
    video: Option<String>,
    video_stop: bool,
    video_active: bool,
    /// `subtitle("text", seconds)`: a line at the bottom of the screen, and when it leaves.
    subtitle: (String, f64),
    /// `fade(to, seconds)`: a fade asked this frame.
    fade: Option<(f32, f32)>,
    /// `hud.set(key, value, max)`: values the HUD's texts and bars show.
    hud_values: std::collections::BTreeMap<String, (f64, f64)>,
    /// `hud.show(id, false)`: HUD elements hidden by scripts.
    hud_hidden: Vec<String>,
    /// `hud.message(text)` and what the RPG reports, with when (real seconds).
    hud_feed: Vec<(String, f64)>,
    /// The game's RPG data (rpg.json) when it is switched on, and what the player has.
    rpg_def: Option<Rc<crate::rpg::Rpg>>,
    rpg: crate::rpg::RpgState,
    /// Sounds the RPG asks for (level up, item, talent).
    rpg_sounds: Vec<String>,
    /// What happens and is not seen in the scene, kept when somebody else shows this game too.
    told: Option<Vec<Event>>,
}

impl Queues {
    fn players(&self) -> usize {
        self.players.unwrap_or(self.asked).max(1)
    }

    /// Tells every script what happened to the player, with the sounds the game chose.
    fn rpg_happened(&mut self, events: Vec<crate::rpg::RpgEvent>) {
        use crate::rpg::RpgEvent as E;
        let Some(def) = self.rpg_def.clone() else { return };
        for e in events {
            let sound = match &e {
                E::LevelUp(_) => &def.screens.sound_level,
                E::ItemAdded(..) | E::Equipped(..) | E::ItemUsed(_) => &def.screens.sound_item,
                E::TalentLearned(..) => &def.screens.sound_talent,
                _ => &String::new(),
            };
            if !sound.is_empty() && !self.rpg_sounds.contains(sound) {
                self.rpg_sounds.push(sound.clone());
            }
            let texts = self.texts.clone();
            let _game = crate::i18n::in_game(&texts);
            let note = match &e {
                E::ItemAdded(id, n) => Some(format!("+{n} {}", texts.of(def.item(id).map(|i| i.name.as_str()).unwrap_or(id)))),
                E::LevelUp(l) => Some(tr!("Level {l}!", "Nível {l}!")),
                E::SkillLearned(id) => Some(tr!("New skill: {}", "Nova habilidade: {}", texts.of(def.skill(id).map(|i| i.name.as_str()).unwrap_or(id)))),
                _ => None,
            };
            if let Some(n) = note {
                self.message(n);
            }
            let (name, args) = e.event();
            self.broadcast.push((name.to_string(), args));
        }
    }

    fn message(&mut self, text: String) {
        self.hud_feed.retain(|(_, at)| self.real_time - at < 5.0);
        if self.hud_feed.len() >= 12 {
            self.hud_feed.remove(0);
        }
        self.hud_feed.push((text, self.real_time));
    }

    fn rpg_parts(&mut self) -> Result<(Rc<crate::rpg::Rpg>, &mut crate::rpg::RpgState), String> {
        match &self.rpg_def {
            Some(d) => Ok((d.clone(), &mut self.rpg)),
            None => Err(tr!("this game has no RPG systems: switch them on in File > RPG", "este jogo não tem os sistemas de RPG: ligue em Arquivo > RPG")),
        }
    }
}

fn qte_from_args(method: &str, all: &[Value], me: u64) -> Result<Qte, String> {
    // an optional last text names the event, so one script can tell several apart
    let (args, id) = match all {
        [rest @ .., Value::Text(id)] if rest.len() >= 2 => (rest, id.to_string()),
        _ => (all, method.to_string()),
    };
    let one = |k: &Rc<str>| vec![k.to_string()];
    let mut q = match (method, args) {
        ("press", [Value::Text(k), Value::Num(s)]) => Qte::new(&id, QteKind::Press, one(k), *s as f32),
        ("mash", [Value::Text(k), Value::Num(count), Value::Num(s)]) => {
            let mut q = Qte::new(&id, QteKind::Mash, one(k), *s as f32);
            q.count = count.round().clamp(1.0, 500.0) as u32;
            q
        }
        ("hold", [Value::Text(k), Value::Num(hold), Value::Num(s)]) => {
            let mut q = Qte::new(&id, QteKind::Hold, one(k), *s as f32);
            q.hold = (*hold as f32).max(0.05);
            q
        }
        ("sequence", [Value::List(keys), Value::Num(s)]) => {
            let keys: Vec<String> = keys.borrow().iter().map(|k| k.to_string()).collect();
            Qte::new(&id, QteKind::Sequence, keys, *s as f32)
        }
        _ => {
            return Err(api::wrong_call("qte", method, all));
        }
    };
    if q.keys.is_empty() {
        return Err(tr!("`qte.{method}` needs at least one key", "`qte.{method}` precisa de pelo menos uma tecla"));
    }
    q.owner = Some(me);
    Ok(q)
}

/// Values a game keeps between sessions (`save.set` / `save.get`), in a JSON file in the
/// user's Cryo Engine folder.
#[derive(Default)]
pub struct Saves {
    pub path: Option<std::path::PathBuf>,
    pub data: std::collections::BTreeMap<String, serde_json::Value>,
}

impl Saves {
    /// Where the file says the version of its format.
    const VERSION: &'static str = "cryo_save";

    pub fn open(path: Option<std::path::PathBuf>) -> Saves {
        let read = |p: &std::path::PathBuf| crate::project::read_versioned(p, Self::VERSION, crate::format::SAVE);
        let mut data: std::collections::BTreeMap<String, serde_json::Value> = path.as_ref().map(read).unwrap_or_default();
        data.remove(Self::VERSION);
        Saves { path, data }
    }
    fn write(&self) -> Result<(), String> {
        let Some(p) = &self.path else { return Ok(()) };
        if let Some(dir) = p.parent() {
            std::fs::create_dir_all(dir).map_err(|e| tr!("could not save: {e}", "não foi possível salvar: {e}"))?;
        }
        let mut file = self.data.clone();
        file.insert(Self::VERSION.into(), crate::format::current(crate::format::SAVE).into());
        crate::project::write_atomic(p, serde_json::to_string_pretty(&file).unwrap_or_default()).map_err(|e| tr!("could not save: {e}", "não foi possível salvar: {e}"))
    }
}

fn to_json(v: &Value) -> Result<serde_json::Value, String> {
    to_json_at(v, 0)
}

fn to_json_at(v: &Value, depth: usize) -> Result<serde_json::Value, String> {
    if depth > 64 {
        return Err(tr!("lists and maps nested too deep to be saved (does one contain itself?)", "listas e mapas uns dentro dos outros demais para salvar (algum contém a si mesmo?)"));
    }
    let to_json = |v: &Value| to_json_at(v, depth + 1);
    Ok(match v {
        Value::Nil => serde_json::Value::Null,
        Value::Num(n) if !n.is_finite() => return Err(tr!("the number `{n}` cannot be saved", "o número `{n}` não pode ser salvo")),
        Value::Num(n) => serde_json::json!(n),
        Value::Bool(b) => serde_json::json!(b),
        Value::Text(s) => serde_json::json!(&**s),
        Value::Vec3(a) => serde_json::json!({ "vec3": a }),
        Value::List(l) => serde_json::Value::Array(l.borrow().iter().map(to_json).collect::<Result<_, _>>()?),
        Value::Map(m) => serde_json::Value::Object(
            m.borrow().iter().map(|(k, v)| Ok((k.to_string(), to_json(v)?))).collect::<Result<_, String>>()?,
        ),
        Value::Entity(_) | Value::Object(_) => return Err(tr!("`{}` values cannot be saved", "valores `{}` não podem ser salvos", v.type_name())),
    })
}

fn from_json(j: &serde_json::Value) -> Value {
    match j {
        serde_json::Value::Null => Value::Nil,
        serde_json::Value::Bool(b) => Value::Bool(*b),
        serde_json::Value::Number(n) => Value::Num(n.as_f64().unwrap_or(0.0)),
        serde_json::Value::String(s) => Value::text(s),
        serde_json::Value::Array(a) => Value::list(a.iter().map(from_json).collect()),
        serde_json::Value::Object(o) => {
            if let (1, Some(serde_json::Value::Array(a))) = (o.len(), o.get("vec3")) {
                if a.len() == 3 {
                    return Value::Vec3([0, 1, 2].map(|i| a[i].as_f64().unwrap_or(0.0)));
                }
            }
            Value::map(o.iter().map(|(k, v)| (k.as_str(), from_json(v))))
        }
    }
}

struct EngineHost<'a> {
    fx: &'a mut crate::fx::Particles,
    marks: &'a mut crate::decal::Marks,
    saves: &'a mut Saves,
    scene: &'a mut Scene,
    rapier: &'a mut Option<crate::physics_rapier::RapierWorld>,
    me: u64,
    input: &'a InputState,
    time: f64,
    dt: f64,
    logs: &'a mut Vec<LogLine>,
    queues: &'a mut Queues,
    hud: &'a mut String,
    audio: &'a mut Audio,
    playing: &'a [Playing],
    script_name: &'a str,
    project_dir: &'a std::path::Path,
}

/// A thing of the engine a script asked for that the object does not have.
fn needs(what: &str, component: &str, component_pt: &str) -> String {
    tr!(
        "`{what}` needs the {component} component (add it in the Inspector)",
        "`{what}` precisa do componente {component_pt} (adicione no Inspetor)"
    )
}

fn needs_physics(what: &str) -> String {
    needs(what, "Physics", "Física")
}

fn needs_sound(what: &str) -> String {
    needs(what, "Sound", "Som")
}

fn needs_animator(what: &str) -> String {
    needs(what, "Animator", "Animator")
}

fn needs_rig(what: &str) -> String {
    tr!("`{what}` needs an object with a rigged model", "`{what}` precisa de um objeto com um modelo com esqueleto")
}

/// The place of a morph in a model, by its name. The error says which ones there are.
fn find_morph(sk: Option<&crate::skel::Skeleton>, name: &str) -> Result<usize, String> {
    let all: Vec<&str> = sk.map(|sk| sk.morphs.iter().map(|m| m.name.as_str()).collect()).unwrap_or_default();
    if let Some(i) = sk.and_then(|sk| sk.morph(name)) {
        return Ok(i);
    }
    if all.is_empty() {
        return Err(tr!("this object has no model with morphs (the shape keys of Blender)", "este objeto não tem um modelo com morphs (as shape keys do Blender)"));
    }
    let maybe = api::did_you_mean(name, all.iter().copied());
    let some = all.iter().take(12).map(|n| format!("\"{n}\"")).collect::<Vec<_>>().join(", ") + if all.len() > 12 { "…" } else { "" };
    Err(tr!("the model has no morph `{name}`{maybe}. It has {some}", "o modelo não tem o morph `{name}`{maybe}. Ele tem {some}"))
}

fn only_cameras() -> String {
    tr!("only objects with a Camera component have `fov`", "só objetos com o componente Câmera têm `fov`")
}

fn no_color() -> String {
    tr!("this object has no mesh and no decal, so it has no `color`", "este objeto não tem malha nem decalque, então não tem `color`")
}

fn wrong_type(what: &str, wanted: &str, got: &Value) -> String {
    let got = got.type_name();
    tr!("`{what}` expects `{wanted}`, not `{got}`", "`{what}` espera `{wanted}`, não `{got}`")
}

/// What a ray found, for scripts.
/// What a ray that goes along `d` found.
fn hit_value((id, distance, normal): (u64, f32, Vec3), from: Vec3, d: Vec3) -> Value {
    Value::map([
        ("entity", Value::Entity(id)),
        ("distance", Value::Num(distance as f64)),
        ("point", to_v(from + d * distance)),
        ("normal", to_v(normal)),
        ("direction", to_v(d)),
    ])
}

/// The place that a hit says, for a mark: what `scene.raycast` gives, or a map with at least the
/// `point` and the `normal`.
fn spot_of(hit: &Value) -> Result<crate::decal::Spot, String> {
    let Value::Map(m) = hit else { return Err(wrong_type("fx.mark", "map", hit)) };
    let m = m.borrow();
    let get = |name: &str| m.get(name).unwrap_or(&Value::Nil);
    let (point, normal) = (from_v(get("point"), "point")?, from_v(get("normal"), "normal")?);
    let on = if let Value::Entity(id) = get("entity") { Some(*id) } else { None };
    let toward = if let Value::Nil = get("direction") { -normal } else { from_v(get("direction"), "direction")? };
    Ok(crate::decal::Spot { on, point, normal, toward: toward.normalize_or(Vec3::NEG_Y) })
}

/// The last arguments of the questions about what is around: an object to ignore and the layers.
fn ignore_and_mask(rest: &[Value]) -> Option<(Option<u64>, u32)> {
    let ignore = match rest.first() {
        None | Some(Value::Nil) => None,
        Some(Value::Entity(e)) => Some(*e),
        _ => return None,
    };
    let mask = match rest.get(1) {
        None => 0xFFFF,
        Some(Value::Num(m)) => (*m as u32) & 0xFFFF,
        _ => return None,
    };
    (rest.len() <= 2).then_some((ignore, mask))
}

impl EngineHost<'_> {
    fn entity(&mut self, id: u64) -> Result<&mut crate::scene::Entity, String> {
        self.scene.get_mut(id).ok_or_else(|| tr!("the object no longer exists (it was destroyed)", "o objeto não existe mais (foi destruído)"))
    }

    /// Plays a sound for a script, changed by its last argument, if there is one. Gives its number.
    fn sound(&mut self, file: &str, mut way: Way, how: &[Value]) -> Result<Value, String> {
        how.iter().try_for_each(|how| change_way(&mut way, how))?;
        Ok(Value::Num(self.audio.play_as(file, way)? as f64))
    }

    /// What moves in the model of an object.
    fn skeleton_of(&mut self, id: u64) -> Result<Option<std::sync::Arc<crate::skel::Skeleton>>, String> {
        let model = self.entity(id)?.mesh.as_ref().and_then(|m| m.model.clone());
        Ok(model.and_then(|file| crate::skel::of_file(&self.project_dir.join(file))))
    }
}

impl Queues {
    /// The baked walkable area of the scene (baked now if it was not yet).
    fn navmesh(&mut self, scene: &Scene) -> std::sync::Arc<crate::navmesh::NavMesh> {
        self.nav.get_or_insert_with(|| crate::navbake::Keeper::new(scene)).mesh().clone()
    }
}

impl Host for EngineHost<'_> {
    fn global(&mut self, name: &Rc<str>) -> Option<Value> {
        match &**name {
            "self" => Some(Value::Entity(self.me)),
            "input" | "scene" | "time" | "audio" | "anim" | "qte" | "global" | "fx" | "save" | "video" | "menu" | "language" | "hud" | "inventory" | "level" | "skills" | "talents" => Some(Value::Object(name.clone())),
            _ => None,
        }
    }

    fn get_member(&mut self, target: &Value, name: &str) -> Result<Value, String> {
        match target {
            Value::Entity(id) => {
                let e = self.entity(*id)?;
                Ok(match name {
                    // (these three look at the objects it is inside of)
                    "world_position" => to_v(self.scene.world_matrix(*id).w_axis.truncate()),
                    "world_forward" | "world_right" | "world_up" => {
                        let m = self.scene.world_matrix(*id);
                        let axis = match name {
                            "world_forward" => -m.z_axis,
                            "world_right" => m.x_axis,
                            _ => m.y_axis,
                        };
                        to_v(axis.truncate().normalize_or_zero())
                    }
                    "name" => Value::text(&e.name),
                    "tag" => Value::text(&e.tag),
                    "animation" => Value::text(e.mesh.as_ref().map(|m| m.animation.as_str()).unwrap_or("")),
                    "animation_time" => Value::Num(e.mesh.as_ref().map(|m| m.anim.time as f64).unwrap_or(0.0)),
                    "anim_state" => Value::text(&e.mesh.as_ref().map(crate::animator::state_name).unwrap_or_default()),
                    "moving" => Value::Bool(e.agent.as_ref().map(|a| a.moving()).unwrap_or(false)),
                    "nav_blocked" => Value::Bool(e.agent.as_ref().map(|a| a.state.blocked).unwrap_or(false)),
                    "parent" => e.parent.map(Value::Entity).unwrap_or(Value::Nil),
                    "position" => to_v(e.position),
                    "rotation" => to_v(e.rotation),
                    "scale" => to_v(e.scale),
                    "visible" => Value::Bool(e.visible),
                    "forward" => to_v(e.forward()),
                    "right" => to_v(e.right()),
                    "up" => to_v(e.up()),
                    "color" => match (&e.mesh, &e.decal) {
                        (Some(MeshRenderer { color, .. }), _) | (None, Some(Decal { color, .. })) => Value::Vec3(color.map(|c| c as f64)),
                        (None, None) => return Err(no_color()),
                    },
                    "velocity" => to_v(e.physics.as_ref().map(|p| p.velocity).unwrap_or_default()),
                    "sounding" => Value::Bool(e.sound.as_ref().is_some_and(|s| s.playing)),
                    "sound_volume" => Value::Num(e.sound.as_ref().ok_or_else(|| needs_sound(name))?.volume as f64),
                    "sound_pitch" => Value::Num(e.sound.as_ref().ok_or_else(|| needs_sound(name))?.pitch as f64),
                    "emitting" => Value::Bool(e.emitter.as_ref().map(|m| m.playing).unwrap_or(false)),
                    "grounded" => Value::Bool(e.physics.as_ref().map(|p| p.grounded).unwrap_or(false)),
                    "ground" => e.physics.as_ref().and_then(|p| p.ground).filter(|g| self.scene.get(g.id).is_some()).map_or(Value::Nil, |g| Value::Entity(g.id)),
                    "trigger" => Value::Bool(e.physics.as_ref().map(|p| p.is_trigger).unwrap_or(false)),
                    "layer" => Value::Num(e.physics.as_ref().map(|p| p.layer as f64).unwrap_or(0.0)),
                    "mask" => Value::Num(e.physics.as_ref().map(|p| p.mask as f64).unwrap_or(0xFFFF as f64)),
                    "fov" => match &e.camera {
                        Some(c) => Value::Num(c.fov as f64),
                        None => return Err(only_cameras()),
                    },
                    _ => return Err(api::no_member("entity", name)),
                })
            }
            Value::Object(o) => match (api::kind(o), name) {
                ("time", "dt") => Ok(Value::Num(self.dt)),
                ("time", "total") => Ok(Value::Num(self.time)),
                ("time", "scale") => Ok(Value::Num(self.queues.time_scale)),
                ("qte", "active") => Ok(Value::Bool(self.queues.qte_active || self.queues.qte.is_some())),
                ("qte", "progress") => Ok(Value::Num(self.queues.qte_progress as f64)),
                ("input", "mouse_locked") => Ok(Value::Bool(self.queues.mouse_lock)),
                // a global that was never set reads as nil
                ("global", _) => Ok(self.queues.globals.get(name).cloned().unwrap_or(Value::Nil)),
                ("input", "mouse_dx") => Ok(Value::Num(self.input.of(o).mouse_dx as f64)),
                ("input", "mouse_dy") => Ok(Value::Num(self.input.of(o).mouse_dy as f64)),
                ("input", "scroll") => Ok(Value::Num(self.input.of(o).scroll as f64)),
                ("input", "connected") => Ok(Value::Bool(self.input.of(o).connected)),
                ("input", "gamepads") => Ok(Value::Num(self.input.gamepads as f64)),
                ("input", "players") => Ok(Value::Num(self.queues.players() as f64)),
                ("audio", "volume") => Ok(Value::Num(self.audio.volume as f64)),
                ("video", "playing") => Ok(Value::Bool(self.queues.video_active)),
                ("menu", "is_open") => Ok(Value::Bool(self.queues.menu_open)),
                ("language", "current") => Ok(Value::text(&self.queues.texts.code)),
                ("level", "value" | "xp" | "next" | "points") => {
                    let (def, st) = self.queues.rpg_parts()?;
                    Ok(Value::Num(match name {
                        "value" => st.level as f64,
                        "xp" => st.xp,
                        "next" => st.xp_next(&def),
                        _ => st.points as f64,
                    }))
                }
                ("inventory", "items") => {
                    let (def, st) = self.queues.rpg_parts()?;
                    let list = st
                        .bag
                        .iter()
                        .flatten()
                        .map(|s| {
                            Value::map([
                                ("id", Value::text(&s.id)),
                                ("name", Value::text(def.item(&s.id).map(|i| i.name.as_str()).unwrap_or(&s.id))),
                                ("count", Value::Num(s.count as f64)),
                            ])
                        })
                        .collect();
                    Ok(Value::list(list))
                }
                ("skills", "bar") => {
                    let (_, st) = self.queues.rpg_parts()?;
                    Ok(Value::list(st.bar.iter().map(|b| if b.is_empty() { Value::Nil } else { Value::text(b) }).collect()))
                }
                _ => Err(api::no_member(o, name)),
            },
            other => Err(api::no_member(other.type_name(), name)),
        }
    }

    fn set_member(&mut self, target: &Value, name: &str, value: Value) -> Result<(), String> {
        if let (Value::Object(o), "volume", Value::Num(v)) = (target, name, &value) {
            if &**o == "audio" {
                self.audio.set_volume(*v as f32);
                return Ok(());
            }
        }
        if let Value::Object(o) = target {
            match (&**o, name, &value) {
                ("global", _, _) => {
                    if self.queues.globals.len() >= 10_000 && !self.queues.globals.contains_key(name) {
                        return Err(tr!("too many globals (10000)", "globais demais (10000)"));
                    }
                    self.queues.globals.insert(name.to_string(), value);
                    return Ok(());
                }
                ("input", "players", Value::Num(n)) => {
                    self.queues.players = Some((*n).clamp(1.0, crate::input::PLAYERS as f64) as usize);
                    return Ok(());
                }
                ("time", "scale", Value::Num(s)) => {
                    self.queues.time_scale = s.clamp(0.0, 10.0);
                    return Ok(());
                }
                _ => {}
            }
        }
        let of = if let Value::Object(o) = target { api::kind(o) } else { target.type_name() };
        match api::member(of, name) {
            None => return Err(api::no_member(of, name)),
            Some(m) if m.read_only => {
                return Err(tr!("`{name}` can be read, not changed", "`{name}` pode ser lido, não mudado"));
            }
            Some(m) if !matches!(target, Value::Entity(_)) => return Err(wrong_type(name, m.ty, &value)),
            Some(_) => {}
        }
        let Value::Entity(id) = target else { return Err(api::no_member(of, name)) };
        if name == "world_position" {
            let place = from_v(&value, name)?;
            // (inside something flattened to nothing there is no way back from the world)
            let inside = self.scene.parent_inverse(*id).map(|inv| inv.transform_point3(place));
            self.entity(*id)?.position = inside.unwrap_or(place);
            return Ok(());
        }
        let e = self.entity(*id)?;
        match name {
            "position" => e.position = from_v(&value, name)?,
            "rotation" => e.rotation = from_v(&value, name)?,
            "scale" => e.scale = from_v(&value, name)?,
            "name" => e.name = value.to_string(),
            "tag" => e.tag = value.to_string(),
            "visible" => match value {
                Value::Bool(b) => e.visible = b,
                v => return Err(wrong_type(name, "bool", &v)),
            },
            "color" => {
                let c = from_v(&value, name)?;
                match (&mut e.mesh, &mut e.decal) {
                    (Some(MeshRenderer { color, .. }), _) | (None, Some(Decal { color, .. })) => *color = c.to_array(),
                    (None, None) => return Err(no_color()),
                }
            }
            "velocity" => {
                let v = from_v(&value, name)?;
                match &mut e.physics {
                    Some(p) => p.velocity = v,
                    None => return Err(needs_physics(name)),
                }
            }
            "sounding" => match (&mut e.sound, value) {
                (Some(s), Value::Bool(b)) => s.playing = b,
                (None, _) => return Err(needs_sound(name)),
                (_, v) => return Err(wrong_type(name, "bool", &v)),
            },
            "sound_volume" | "sound_pitch" => match (&mut e.sound, value) {
                (Some(s), Value::Num(v)) => *(if name == "sound_volume" { &mut s.volume } else { &mut s.pitch }) = v as f32,
                (None, _) => return Err(needs_sound(name)),
                (_, v) => return Err(wrong_type(name, "num", &v)),
            },
            // self.emitting = false stops the entity's particles (Inspector > Particles)
            "emitting" => match (&mut e.emitter, value) {
                (Some(m), Value::Bool(b)) => m.playing = b,
                (None, _) => return Err(needs(name, "Particles", "Partículas")),
                (_, v) => return Err(wrong_type(name, "bool", &v)),
            },
            "fov" => match (&mut e.camera, value) {
                (Some(c), Value::Num(v)) => c.fov = (v as f32).clamp(5.0, 170.0),
                (None, _) => return Err(only_cameras()),
                (_, v) => return Err(wrong_type(name, "num", &v)),
            },
            "trigger" => match (&mut e.physics, value) {
                (Some(p), Value::Bool(b)) => p.is_trigger = b,
                (None, _) => return Err(needs_physics(name)),
                (_, v) => return Err(wrong_type(name, "bool", &v)),
            },
            "layer" => match (&mut e.physics, value) {
                (Some(p), Value::Num(v)) => p.layer = (v.round() as i64).clamp(0, 15) as u8,
                (None, _) => return Err(needs_physics(name)),
                (_, v) => return Err(wrong_type(name, "num", &v)),
            },
            "mask" => match (&mut e.physics, value) {
                (Some(p), Value::Num(v)) => p.mask = (v.round() as i64).clamp(0, 0xFFFF) as u32,
                (None, _) => return Err(needs_physics(name)),
                (_, v) => return Err(wrong_type(name, "num", &v)),
            },
            _ => return Err(api::no_member("entity", name)),
        }
        Ok(())
    }

    fn call(&mut self, target: Option<&Value>, name: &str, args: &[Value]) -> Result<Value, String> {
        match target {
            None => match name {
                "log" => {
                    let parts: Vec<String> = args.iter().map(|a| a.to_string()).collect();
                    log(self.logs, LogLevel::Info, format!("[{}] {}", self.script_name, parts.join(" ")));
                    Ok(Value::Nil)
                }
                // bar("Name", value 0..1) or bar("Name", value, colour); a negative value removes it.
                // A name starting with "!" is drawn as a wide boss bar at the bottom.
                "bar" => match args {
                    [Value::Text(name), Value::Num(v), rest @ ..] => {
                        let color = match rest {
                            [Value::Vec3(c)] => Some(c.map(|x| x as f32)),
                            _ => None,
                        };
                        let bars = &mut self.queues.bars;
                        if *v < 0.0 {
                            bars.retain(|b| b.0 != **name);
                        } else if let Some(b) = bars.iter_mut().find(|b| b.0 == **name) {
                            b.1 = (*v as f32).min(1.0);
                            if let Some(c) = color {
                                b.2 = c;
                            }
                        } else if bars.len() < 12 {
                            bars.push((name.to_string(), (*v as f32).min(1.0), color.unwrap_or([0.85, 0.2, 0.2])));
                        }
                        Ok(Value::Nil)
                    }
                    _ => Err(api::wrong_call("functions", name, args)),
                },
                // crosshair(true) draws an aiming mark in the middle of the screen
                "crosshair" => match args {
                    [Value::Bool(on)] => {
                        self.queues.crosshair = *on;
                        Ok(Value::Nil)
                    }
                    _ => Err(api::wrong_call("functions", name, args)),
                },
                // option("difficulty"): a setting of the game the player chose in Options
                // option("difficulty", "Normal"): the second value is used when the option is not set
                "option" => match args {
                    [Value::Text(id)] => match self.queues.options.get(&**id) {
                        Some(v) => Ok(v.clone()),
                        None => Err(tr!("there is no game option `{id}` (File > Game menus > Options)", "não existe a opção de jogo `{id}` (Arquivo > Menus do jogo > Opções)")),
                    },
                    [Value::Text(id), fallback] => Ok(self.queues.options.get(&**id).cloned().unwrap_or_else(|| fallback.clone())),
                    _ => Err(api::wrong_call("functions", name, args)),
                },
                // translate("Found: {1}", name): a text of the game in the language of the player
                "translate" => match args {
                    [Value::Text(text), rest @ ..] => {
                        let texts = &self.queues.texts;
                        let parts: Vec<String> = rest.iter().map(|v| if let Value::Text(t) = v { texts.of(t) } else { v.to_string() }).collect();
                        let text = texts.of(text);
                        Ok(Value::text(&if parts.is_empty() { text } else { crate::texts::fill(&text, &parts) }))
                    }
                    _ => Err(api::wrong_call("functions", name, args)),
                },
                // subtitle("text", seconds): a line of dialogue at the bottom of the screen
                "subtitle" => match args {
                    [Value::Text(text), Value::Num(seconds)] => {
                        self.queues.subtitle = (text.to_string(), self.queues.real_time + seconds.max(0.0));
                        Ok(Value::Nil)
                    }
                    _ => Err(api::wrong_call("functions", name, args)),
                },
                // fade(1, 0.5) goes to black in half a second; fade(0, 1) comes back
                "fade" => match args {
                    [Value::Num(to), Value::Num(seconds)] => {
                        self.queues.fade = Some((to.clamp(0.0, 1.0) as f32, seconds.max(0.0) as f32));
                        Ok(Value::Nil)
                    }
                    _ => Err(api::wrong_call("functions", name, args)),
                },
                "banner" => match args {
                    [Value::Text(text), Value::Num(seconds)] => {
                        self.queues.banner = (text.to_string(), self.queues.real_time + seconds.max(0.0));
                        Ok(Value::Nil)
                    }
                    _ => Err(api::wrong_call("functions", name, args)),
                },
                "hud" => {
                    let parts: Vec<String> = args.iter().map(|a| a.to_string()).collect();
                    *self.hud = parts.join(" ");
                    Ok(Value::Nil)
                }
                // after(seconds, "event", args...) / every(seconds, "event", args...):
                // run `on event(...)` on this entity later, once or repeatedly
                "after" | "every" => match args {
                    [Value::Num(seconds), Value::Text(event), rest @ ..] => {
                        if name == "every" && *seconds < 0.02 {
                            return Err(tr!("`every` needs an interval of at least 0.02 seconds", "`every` precisa de um intervalo de pelo menos 0.02 segundos"));
                        }
                        if self.queues.timers.len() > 5000 {
                            return Err(tr!("too many timers pending (5000)", "temporizadores demais esperando (5000)"));
                        }
                        self.queues.timers.push(Timer {
                            at: self.time + seconds.max(0.0),
                            entity: self.me,
                            event: event.to_string(),
                            args: rest.to_vec(),
                            every: (name == "every").then_some(*seconds),
                        });
                        Ok(Value::Nil)
                    }
                    _ => Err(api::wrong_call("functions", name, args)),
                },
                // emit("event", args...): runs `on event(...)` in every script of the scene
                "emit" => match args {
                    [Value::Text(event), rest @ ..] => {
                        if self.queues.broadcast.len() > 2000 {
                            return Err(tr!("too many events emitted in one frame (2000)", "eventos demais emitidos em um quadro (2000)"));
                        }
                        self.queues.broadcast.push((event.to_string(), rest.to_vec()));
                        Ok(Value::Nil)
                    }
                    _ => Err(api::wrong_call("functions", name, args)),
                },
                "cancel" => match args {
                    [Value::Text(event)] => {
                        self.queues.cancel.push((self.me, event.to_string()));
                        Ok(Value::Nil)
                    }
                    _ => Err(api::wrong_call("functions", name, args)),
                },
                _ => Err(api::no_method("functions", name)),
            },
            Some(Value::Entity(id)) => {
                let id = *id;
                match (name, args) {
                    ("translate", [v]) => {
                        let d = from_v(v, name)?;
                        self.entity(id)?.position += d;
                    }
                    ("rotate", [v]) => {
                        let d = from_v(v, name)?;
                        self.entity(id)?.rotation += d;
                    }
                    ("look_at", [v]) => {
                        // the point is a place in the world, also for an entity inside another
                        let t = from_v(v, name)?;
                        self.entity(id)?;
                        self.scene.look_at(id, t);
                    }
                    ("distance_to", [Value::Entity(o)]) => {
                        self.entity(id)?;
                        self.entity(*o)?;
                        let at = |id: u64| self.scene.world_matrix(id).w_axis.truncate();
                        return Ok(Value::Num(at(id).distance(at(*o)) as f64));
                    }
                    ("add_impulse", [v]) => {
                        let imp = from_v(v, name)?;
                        if self.entity(id)?.physics.is_none() {
                            return Err(needs_physics(name));
                        }
                        if self.scene.physics_engine == crate::scene::PhysicsEngine::Rapier {
                            self.rapier.get_or_insert_with(Default::default).apply_impulse(self.scene, id, imp);
                        } else if let Some(p) = self.entity(id)?.physics.as_mut() {
                            p.velocity += imp;
                            if imp.y > 0.05 {
                                p.grounded = false;
                            }
                        }
                    }
                    ("add_force", [v]) => {
                        let f = from_v(v, name)?;
                        let dt = self.dt as f32;
                        let p = self.entity(id)?.physics.as_mut().ok_or_else(|| needs_physics(name))?;
                        p.velocity += f * dt;
                        if p.fallen {
                            self.rapier.get_or_insert_with(Default::default).speed_up(id, f * dt);
                        }
                    }
                    ("add_torque", [v]) => {
                        let tq = from_v(v, name)?;
                        if self.entity(id)?.physics.is_none() {
                            return Err(needs_physics(name));
                        }
                        if self.scene.physics_engine == crate::scene::PhysicsEngine::Rapier {
                            self.rapier.get_or_insert_with(Default::default).apply_torque_impulse(self.scene, id, tq);
                        } else if let Some(p) = self.entity(id)?.physics.as_mut() {
                            p.angular += tq;
                        }
                    }
                    ("destroy", []) => self.queues.destroy.push(id),
                    // animate("Walk") or animate("Walk", speed): plays a clip of a rigged model,
                    // blending from the current pose; animate("") goes back to the rest pose
                    ("animate", [Value::Text(clip), rest @ ..]) => {
                        let (speed, looping) = match rest {
                            [] => (None, None),
                            [Value::Num(s)] => (Some(*s as f32), None),
                            [Value::Num(s), Value::Bool(l)] => (Some(*s as f32), Some(*l)),
                            _ => return Err(api::wrong_call("entity", name, args)),
                        };
                        let Some(m) = &mut self.entity(id)?.mesh else {
                            return Err(needs_rig(name));
                        };
                        if m.animation == **clip && looping == Some(false) {
                            m.anim.time = 0.0; // asking again for a one-shot clip restarts it
                        }
                        m.play_animation(clip, true);
                        if let Some(l) = looping {
                            m.anim_loop = l;
                        }
                        if let Some(s) = speed {
                            m.anim_speed = s.clamp(-10.0, 10.0);
                        }
                    }
                    // blend_with("Run", 0.5): mixes a second clip into the one playing
                    ("blend_with", [Value::Text(clip), Value::Num(amount)]) => {
                        let Some(m) = &mut self.entity(id)?.mesh else {
                            return Err(needs_rig(name));
                        };
                        m.blend_clip = clip.to_string();
                        m.blend = (*amount as f32).clamp(0.0, 1.0);
                    }
                    // layer("Attack1", 1, "Chest"): plays a clip over the main one (fading in),
                    // on the whole body or only on a bone and the ones below it; weight 0 removes it
                    ("layer", [Value::Text(clip), Value::Num(weight), rest @ ..]) => {
                        let mask = match rest {
                            [] => None,
                            [Value::Text(b)] => Some(b.to_string()),
                            _ => return Err(api::wrong_call("entity", name, args)),
                        };
                        let Some(m) = &mut self.entity(id)?.mesh else {
                            return Err(needs_rig(name));
                        };
                        let restart = !m.layers.iter().any(|l| l.clip == **clip);
                        m.set_layer(clip, *weight as f32, mask.as_deref());
                        if restart {
                            if let Some(l) = m.layers.iter_mut().find(|l| l.clip == **clip) {
                                l.time = 0.0;
                            }
                        }
                    }
                    // set_morph("Smile", 1, 0.3): how much of a morph there is, reached in so many seconds;
                    // `nil` leaves it to the clips again
                    ("set_morph", [Value::Text(morph), weight, rest @ ..]) => {
                        let (weight, seconds) = match (weight, rest) {
                            (Value::Nil, []) => (None, 0.0),
                            (Value::Nil, [Value::Num(s)]) => (None, *s),
                            (Value::Num(w), []) => (Some(*w), 0.0),
                            (Value::Num(w), [Value::Num(s)]) => (Some(*w), *s),
                            _ => return Err(api::wrong_call("entity", name, args)),
                        };
                        let sk = self.skeleton_of(id)?;
                        let i = find_morph(sk.as_deref(), morph)?;
                        let (Some(sk), Some(m)) = (sk, &mut self.entity(id)?.mesh) else { return Err(needs_rig(name)) };
                        m.set_morph(&sk, i, weight.map(|w| w as f32), seconds as f32);
                    }
                    ("morph", [Value::Text(morph)]) => {
                        let sk = self.skeleton_of(id)?;
                        let i = find_morph(sk.as_deref(), morph)?;
                        let weight = sk.zip(self.entity(id)?.mesh.as_ref()).map(|(sk, m)| crate::pose::morphs(&sk, m)[i]);
                        return Ok(Value::Num(weight.unwrap_or(0.0) as f64));
                    }
                    ("morphs", []) => {
                        let sk = self.skeleton_of(id)?;
                        return Ok(Value::list(sk.iter().flat_map(|sk| &sk.morphs).map(|m| Value::text(&m.name)).collect()));
                    }
                    // ragdoll(true) lets it fall from the pose it is in, ragdoll(true, vec3(0, 3, 6)) throws
                    // it, and ragdoll(false) gets it up again
                    ("ragdoll", [Value::Bool(on), rest @ ..]) => {
                        let throw = match rest {
                            [] => Vec3::ZERO,
                            [v] if *on => from_v(v, name)?,
                            _ => return Err(api::wrong_call("entity", name, args)),
                        };
                        if self.entity(id)?.mesh.as_ref().is_none_or(|m| m.model.is_none()) {
                            return Err(needs_rig(name));
                        }
                        if self.scene.physics_engine != crate::scene::PhysicsEngine::Rapier {
                            let note = tr!("`ragdoll` needs the Rapier physics (Scene settings > Physics)", "`ragdoll` precisa da física Rapier (Configurações da cena > Física)");
                            if *on && !self.logs.iter().any(|l| l.text == note) {
                                log(self.logs, LogLevel::Warn, note);
                            }
                            return Ok(Value::Bool(false));
                        }
                        let world = self.rapier.get_or_insert_with(Default::default);
                        if !on {
                            world.rise(self.scene, id);
                            return Ok(Value::Bool(false));
                        }
                        return Ok(Value::Bool(world.fall(self.scene, id, self.project_dir, throw)));
                    }
                    // the state machine (Animator): parameters, triggers, current state
                    ("set_param", [Value::Text(p), v]) => {
                        let value = match v {
                            Value::Num(n) => *n as f32,
                            Value::Bool(b) => *b as i32 as f32,
                            _ => return Err(api::wrong_call("entity", name, args)),
                        };
                        let Some(m) = &mut self.entity(id)?.mesh else { return Err(needs_animator(name)) };
                        crate::animator::set_param(m, p, value)?;
                    }
                    ("trigger", [Value::Text(p)]) => {
                        let Some(m) = &mut self.entity(id)?.mesh else { return Err(needs_animator(name)) };
                        crate::animator::set_param(m, p, 1.0)?;
                    }
                    ("param", [Value::Text(p)]) => {
                        let e = self.entity(id)?;
                        let v = match e.mesh.as_ref().and_then(|m| m.animator.as_ref().map(|a| m.anim.machine.value(a, p))) {
                            Some(v) => v,
                            None => return Err(needs_animator(name)),
                        };
                        return Ok(Value::Num(v as f64));
                    }
                    // inverse kinematics
                    ("ik_look", [target]) => {
                        let point = match target {
                            Value::Nil => None,
                            Value::Entity(o) => Some(self.scene.world_matrix(*o).transform_point3(Vec3::ZERO) + Vec3::Y * 1.5),
                            v => Some(from_v(v, "ik_look")?),
                        };
                        let Some(m) = &mut self.entity(id)?.mesh else { return Err(needs_rig(name)) };
                        m.ik.look = true;
                        m.anim.look = point;
                    }
                    ("ik_reach", [Value::Text(side), target]) => {
                        let i = match &**side {
                            "left" => 0,
                            "right" => 1,
                            _ => return Err(tr!("`ik_reach` moves the \"left\" or the \"right\" hand, not `{side}`", "`ik_reach` move a mão \"left\" ou \"right\", não `{side}`")),
                        };
                        let point = match target {
                            Value::Nil => None,
                            Value::Entity(o) => Some(self.scene.world_matrix(*o).transform_point3(Vec3::ZERO)),
                            v => Some(from_v(v, "ik_reach")?),
                        };
                        let Some(m) = &mut self.entity(id)?.mesh else { return Err(needs_rig(name)) };
                        m.anim.hands[i] = point;
                    }
                    // navigation: walk to a point or keep following an entity over the baked
                    // walkable area; `on arrived()` when it gets there
                    ("move_to" | "chase", [target]) => {
                        let (point, follow) = match target {
                            Value::Entity(o) => (self.scene.world_matrix(*o).w_axis.truncate(), Some(*o)),
                            v => (from_v(v, name)?, None),
                        };
                        if name == "chase" && follow.is_none() {
                            return Err(api::wrong_call("entity", name, args));
                        }
                        self.queues.navmesh(self.scene);
                        let e = self.entity(id)?;
                        let a = e.agent.get_or_insert_with(Default::default);
                        a.state.goal = Some(point);
                        a.state.chase = if name == "chase" { follow } else { None };
                        a.state.path.clear();
                        a.state.blocked = false;
                    }
                    ("stop_moving", []) => {
                        if let Some(a) = &mut self.entity(id)?.agent {
                            a.state = Default::default();
                        }
                    }
                    ("foot_ik", [Value::Bool(on)]) => {
                        let Some(m) = &mut self.entity(id)?.mesh else { return Err(needs_rig(name)) };
                        m.ik.feet = *on;
                    }
                    ("child", [Value::Text(n)]) => {
                        let found = self
                            .scene
                            .children(Some(id))
                            .into_iter()
                            .find(|c| self.scene.get(*c).map(|e| e.name == **n).unwrap_or(false));
                        return Ok(found.map(Value::Entity).unwrap_or(Value::Nil));
                    }
                    ("children", []) => {
                        return Ok(Value::list(
                            self.scene.children(Some(id)).into_iter().map(Value::Entity).collect(),
                        ))
                    }
                    ("exists", []) => return Ok(Value::Bool(self.scene.get(id).is_some())),
                    ("send", [Value::Text(event), rest @ ..]) => {
                        self.queues.messages.push((id, event.to_string(), rest.to_vec()));
                    }
                    ("add_physics", [Value::Text(kind), Value::Text(shape)]) => {
                        let kind = match &**kind {
                            "dynamic" => BodyKind::Dynamic,
                            "static" => BodyKind::Static,
                            k => return Err(tr!("there is no kind of body `{k}`: use \"dynamic\" or \"static\"", "não existe o tipo de corpo `{k}`: use \"dynamic\" ou \"static\"")),
                        };
                        let shape = match &**shape {
                            "box" => ColliderShape::Box,
                            "sphere" => ColliderShape::Sphere,
                            s => return Err(tr!("there is no body shape `{s}`: use \"box\" or \"sphere\"", "não existe a forma de corpo `{s}`: use \"box\" ou \"sphere\"")),
                        };
                        self.entity(id)?.physics = Some(Physics::new(kind, shape));
                    }
                    _ => return Err(api::wrong_call("entity", name, args)),
                }
                Ok(Value::Nil)
            }
            Some(Value::Object(o)) => match (api::kind(o), name, args) {
                ("input", "player", [Value::Num(n)]) => {
                    let n = *n as usize;
                    if !(1..=crate::input::PLAYERS).contains(&n) {
                        return Err(tr!("players go from 1 to 4, and there is no player {n}", "os jogadores vão de 1 a 4, e não há um jogador {n}"));
                    }
                    self.queues.asked = self.queues.asked.max(n);
                    Ok(Value::Object(if n == 1 { "input".into() } else { format!("input{n}").into() }))
                }
                ("input", "axis", [Value::Text(n)]) => self
                    .input
                    .of(o)
                    .axis(n)
                    .map(Value::Num)
                    .ok_or_else(|| {
                        let names = crate::input::AXES.join(", ");
                        tr!("there is no axis `{n}` (there are: {names})", "não existe o eixo `{n}` (existem: {names})")
                    }),
                ("input", "down", [Value::Text(k)]) => Ok(Value::Bool(self.input.of(o).down.contains(&**k))),
                ("input", "pressed", [Value::Text(k)]) => {
                    Ok(Value::Bool(self.input.of(o).pressed.contains(&**k)))
                }
                ("input", "released", [Value::Text(k)]) => {
                    Ok(Value::Bool(self.input.of(o).released.contains(&**k)))
                }
                ("input", "lock_mouse", [Value::Bool(on)]) => {
                    self.queues.mouse_lock = *on;
                    Ok(Value::Nil)
                }
                ("qte", "press" | "mash" | "hold" | "sequence", _) => {
                    self.queues.qte = Some(qte_from_args(name, args, self.me)?);
                    Ok(Value::Nil)
                }
                ("qte", "cancel", []) => {
                    self.queues.qte = None;
                    self.queues.qte_cancel = true;
                    Ok(Value::Nil)
                }
                // scene.raycast(origin, direction, max_distance[, ignore_entity[, layer_mask]]): the first
                // solid thing in that direction, as { entity, point, normal, direction, distance }, or nil
                ("scene", "raycast", [origin, dir, Value::Num(max), rest @ ..]) => {
                    let Some((ignore, mask)) = ignore_and_mask(rest) else { return Err(api::wrong_call(o, name, args)) };
                    let (from, d) = (from_v(origin, "raycast")?, from_v(dir, "raycast")?);
                    let hit = if self.scene.physics_engine == crate::scene::PhysicsEngine::Rapier {
                        self.rapier
                            .get_or_insert_with(Default::default)
                            .raycast(self.scene, from, d, *max as f32, ignore, mask)
                    } else if mask == 0xFFFF {
                        physics::raycast(self.scene, from, d, *max as f32, ignore)
                    } else {
                        physics::raycast_all(self.scene, from, d, *max as f32, ignore, mask).into_iter().next()
                    };
                    Ok(hit.map_or(Value::Nil, |hit| hit_value(hit, from, d.normalize_or_zero())))
                }
                // scene.raycast_all(origin, direction, max_distance[, ignore[, mask]]):
                // all solid hits sorted nearest first
                ("scene", "raycast_all", [origin, dir, Value::Num(max), rest @ ..]) => {
                    let Some((ignore, mask)) = ignore_and_mask(rest) else { return Err(api::wrong_call(o, name, args)) };
                    let (from, d) = (from_v(origin, "raycast_all")?, from_v(dir, "raycast_all")?);
                    let hits = if self.scene.physics_engine == crate::scene::PhysicsEngine::Rapier {
                        self.rapier
                            .get_or_insert_with(Default::default)
                            .raycast_all(self.scene, from, d, *max as f32, ignore, mask)
                    } else {
                        physics::raycast_all(self.scene, from, d, *max as f32, ignore, mask)
                    };
                    let dn = d.normalize_or_zero();
                    let list = hits.into_iter().map(|hit| hit_value(hit, from, dn)).collect();
                    Ok(Value::list(list))
                }
                // scene.overlap_sphere(center, radius[, ignore[, mask]]):
                // all solid entities overlapping the sphere (AoE, explosions, AI awareness)
                ("scene", "overlap_sphere", [center, Value::Num(radius), rest @ ..]) => {
                    let Some((ignore, mask)) = ignore_and_mask(rest) else { return Err(api::wrong_call(o, name, args)) };
                    let c = from_v(center, "overlap_sphere")?;
                    let ids = if self.scene.physics_engine == crate::scene::PhysicsEngine::Rapier {
                        self.rapier
                            .get_or_insert_with(Default::default)
                            .overlap_sphere(self.scene, c, *radius as f32, ignore, mask)
                    } else {
                        physics::overlap_sphere(self.scene, c, *radius as f32, ignore, mask)
                    };
                    Ok(Value::list(ids.into_iter().map(Value::Entity).collect()))
                }
                ("scene", "tagged", [Value::Text(tag)]) => Ok(Value::list(
                    self.scene.entities.iter().filter(|e| e.tag == **tag).map(|e| Value::Entity(e.id)).collect(),
                )),
                ("audio", "music", [Value::Text(file), rest @ ..]) => {
                    let volume = match rest {
                        [] => 1.0,
                        [Value::Num(v)] => *v as f32,
                        _ => return Err(api::wrong_call(o, name, args)),
                    };
                    self.audio.music(file, volume)?;
                    Ok(Value::Nil)
                }
                ("audio", "play", [Value::Text(file), how @ ..]) if how.len() <= 1 => self.sound(file, Way::default(), how),
                // both are quieter far from the camera, and to the side where they are, all along
                ("audio", "play_at", [Value::Text(file), place, how @ ..]) if how.len() <= 1 => {
                    let place = Some(from_v(place, "play_at")?);
                    self.sound(file, Way { place, ..Default::default() }, how)
                }
                ("audio", "play_on", [Value::Entity(id), Value::Text(file), how @ ..]) if how.len() <= 1 => {
                    self.entity(*id)?;
                    self.sound(file, Way::from(self.scene, Some(*id)), how)
                }
                ("audio", "set", [Value::Num(sound), how]) => {
                    let Some(mut way) = self.audio.way(*sound as u64).cloned() else { return Ok(Value::Nil) };
                    change_way(&mut way, how)?;
                    self.audio.change(*sound as u64, |w| *w = way);
                    Ok(Value::Nil)
                }
                ("audio", "set" | "stop", [Value::Nil, ..]) => Ok(Value::Nil),
                ("audio", "stop", [Value::Num(sound)]) => {
                    self.audio.stop(*sound as u64);
                    Ok(Value::Nil)
                }
                ("audio", "playing", [sound @ (Value::Num(_) | Value::Nil)]) => {
                    Ok(Value::Bool(matches!(sound, Value::Num(n) if self.audio.is_playing(*n as u64))))
                }
                ("audio", "set_channel", [Value::Text(channel), Value::Num(volume), seconds @ ..]) => {
                    let seconds = match seconds {
                        [] => 0.0,
                        [Value::Num(s)] => *s as f32,
                        _ => return Err(api::wrong_call(o, name, args)),
                    };
                    self.audio.set_channel(crate::sound::channel_named(channel)?, *volume as f32, seconds);
                    Ok(Value::Nil)
                }
                // fx.burst(position, "sparks") / (position, preset, count) / (..., count, colour) / (..., colour, direction)
                ("fx", "burst", [pos, Value::Text(preset), rest @ ..]) => {
                    let p = from_v(pos, "fx.burst")?;
                    let (count, tint, toward) = match rest {
                        [] => (24, None, Vec3::ZERO),
                        [Value::Num(n)] => (*n as u32, None, Vec3::ZERO),
                        [Value::Num(n), c] => (*n as u32, Some(from_v(c, "fx.burst")?.to_array()), Vec3::ZERO),
                        [Value::Num(n), c, dir] => (
                            *n as u32,
                            if matches!(c, Value::Nil) { None } else { Some(from_v(c, "fx.burst")?.to_array()) },
                            from_v(dir, "fx.burst")?.normalize_or_zero(),
                        ),
                        _ => return Err(api::wrong_call(o, name, args)),
                    };
                    self.fx.burst(p, preset, count, tint, toward)?;
                    self.queues.tell(|| Event::Burst { at: p, preset: preset.to_string(), count, tint, toward });
                    Ok(Value::Nil)
                }
                // video.play("videos/intro.cryovid"): the game waits while the film is on screen
                ("video", "play", [Value::Text(file)]) => {
                    self.queues.video = Some(file.to_string());
                    Ok(Value::Nil)
                }
                ("video", "stop", []) => {
                    self.queues.video_stop = true;
                    Ok(Value::Nil)
                }
                ("fx", "clear", []) => {
                    self.fx.clear();
                    self.queues.tell(|| Event::ClearEffects);
                    Ok(Value::Nil)
                }
                // fx.play("torch", position) or fx.play("effects/smoke.cryofx", position): one
                // cycle of an emitter at a place (a looping one plays for its duration)
                ("fx", "play", [Value::Text(what), pos, rest @ ..]) => {
                    let p = from_v(pos, "fx.play")?;
                    let mut e = crate::fx::load_effect(self.project_dir, what)?;
                    match rest {
                        [] => {}
                        [Value::Num(secs)] => e.duration = (*secs as f32).max(0.05),
                        _ => return Err(api::wrong_call(o, name, args)),
                    }
                    self.queues.tell(|| Event::Effect { effect: Box::new(e.clone()), at: p });
                    self.fx.play(e, glam::Mat4::from_translation(p));
                    Ok(Value::Nil)
                }
                // fx.mark("hole", scene.raycast(...)), and then the size, how long it stays, its colour
                // and how much it is turned: a picture left on what the ray found (nothing, no mark)
                ("fx", "mark", [Value::Text(picture), hit, rest @ ..]) => {
                    if !crate::decal::READY.contains(&&**picture) && !self.project_dir.join(&**picture).is_file() {
                        let ready = crate::decal::READY.join(", ");
                        return Err(tr!("there is no picture `{picture}` for a mark (use a file of the project, or one of: {ready})", "não há a imagem `{picture}` para uma marca (use um arquivo do projeto, ou uma destas: {ready})"));
                    }
                    let (mut look, mut size) = crate::decal::with_picture(picture);
                    let (mut seconds, mut turn) = (None, None);
                    if rest.len() > 4 {
                        return Err(api::wrong_call(o, name, args));
                    }
                    for (i, v) in rest.iter().enumerate() {
                        match (i, v) {
                            (_, Value::Nil) => {}
                            (0, Value::Num(n)) => size = *n as f32,
                            (1, Value::Num(n)) => seconds = Some(*n as f32),
                            (2, Value::Vec3(c)) => look.color = c.map(|c| c as f32),
                            (3, Value::Num(n)) => turn = Some(*n as f32),
                            _ => return Err(api::wrong_call(o, name, args)),
                        }
                    }
                    if !matches!(hit, Value::Nil) {
                        let spot = spot_of(hit)?;
                        self.queues.tell(|| Event::Mark { look: look.clone(), on: spot.on, point: spot.point, normal: spot.normal, toward: spot.toward, size, turn, seconds });
                        self.marks.leave(self.scene, look, spot, size, turn, seconds);
                    }
                    Ok(Value::Nil)
                }
                ("fx", "clear_marks", []) => {
                    self.marks.clear();
                    self.queues.tell(|| Event::ClearMarks);
                    Ok(Value::Nil)
                }
                ("save", "set", [Value::Text(k), v]) => {
                    let j = to_json(v)?;
                    self.saves.data.insert(k.to_string(), j);
                    self.saves.write()?;
                    Ok(Value::Nil)
                }
                ("save", "get", [Value::Text(k), default]) => {
                    Ok(self.saves.data.get(&**k).map(from_json).unwrap_or_else(|| default.clone()))
                }
                ("save", "has", [Value::Text(k)]) => Ok(Value::Bool(self.saves.data.contains_key(&**k))),
                ("save", "remove", [Value::Text(k)]) => {
                    self.saves.data.remove(&**k);
                    self.saves.write()?;
                    Ok(Value::Nil)
                }
                ("save", "clear", []) => {
                    self.saves.data.clear();
                    self.saves.write()?;
                    Ok(Value::Nil)
                }
                // scene.path(from, to): corner points of a walkable way around obstacles, or nil
                ("scene", "path", [a, b, rest @ ..]) => {
                    let radius = match rest {
                        [] => 0.45,
                        [Value::Num(r)] => (*r as f32).clamp(0.05, 3.0),
                        _ => return Err(api::wrong_call(o, name, args)),
                    };
                    let me = self.me;
                    let (from, to) = (from_v(a, "path")?, from_v(b, "path")?);
                    // the baked walkable area when the scene has one, else a grid around the two points
                    let nav = self.queues.navmesh(self.scene);
                    if nav.count() > 0 && rest.is_empty() {
                        return Ok(match nav.find_path(from, to) {
                            Some(points) => Value::list(points.into_iter().map(to_v).collect()),
                            None => Value::Nil,
                        });
                    }
                    Ok(match crate::nav::find_path(self.scene, from, to, radius, &[me]) {
                        Some(points) => Value::list(points.into_iter().map(to_v).collect()),
                        None => Value::Nil,
                    })
                }
                ("audio", "stop_music", []) => {
                    self.audio.stop_music();
                    Ok(Value::Nil)
                }
                ("audio", "stop", []) => {
                    self.audio.stop_all();
                    Ok(Value::Nil)
                }
                ("scene", "find", [Value::Text(n)]) => {
                    Ok(self.scene.find_by_name(n).map(Value::Entity).unwrap_or(Value::Nil))
                }
                ("scene", "spawn", [Value::Text(shape), pos]) => {
                    let Some(shape) = Shape::from_script_name(shape) else {
                        return Err(tr!(
                            "there is no shape `{shape}` (there are: cube, sphere, plane, cylinder, cone, capsule)",
                            "não existe a forma `{shape}` (existem: cube, sphere, plane, cylinder, cone, capsule)"
                        ));
                    };
                    let p = from_v(pos, "spawn")?;
                    if self.scene.entities.len() > 5000 {
                        return Err(tr!("the scene has reached the limit of 5000 objects", "a cena chegou ao limite de 5000 objetos"));
                    }
                    let id = self.scene.add_mesh(shape);
                    self.scene.get_mut(id).unwrap().position = p;
                    Ok(Value::Entity(id))
                }
                // scene.spawn_prefab("prefabs/Enemy.cryoprefab", position): a copy of a prefab,
                // with its scripts running from the next frame
                ("scene", "spawn_prefab", [Value::Text(file), rest @ ..]) => {
                    let pos = match rest {
                        [] => None,
                        [p] => Some(from_v(p, "spawn_prefab")?),
                        _ => return Err(api::wrong_call(o, name, args)),
                    };
                    if self.scene.entities.len() > 5000 {
                        return Err(tr!("the scene has reached the limit of 5000 objects", "a cena chegou ao limite de 5000 objetos"));
                    }
                    // nested prefabs and variants come up to date with their own files
                    let ents = match self.queues.prefabs.get(&**file) {
                        Some(e) => e.clone(),
                        None => {
                            let mut alone = Scene::empty();
                            alone.entities = crate::prefab::load(self.project_dir, file)?;
                            physics::fill_missing_colliders(&mut alone, self.project_dir);
                            let ents = Rc::new(alone.entities);
                            self.queues.prefabs.insert(file.to_string(), ents.clone());
                            ents
                        }
                    };
                    let ids = self.scene.instantiate_entities(ents.to_vec(), None, pos, None);
                    self.queues.spawned.extend(ids.iter().copied());
                    Ok(Value::Entity(ids[0]))
                }
                // scene.load("scenes/Level2.cryoscene"): switches level at the end of the frame
                ("scene", "load", [Value::Text(file)]) => {
                    if !self.project_dir.join(&**file).is_file() {
                        return Err(tr!("there is no scene `{file}`", "não existe a cena `{file}`"));
                    }
                    self.queues.load_scene = Some(file.to_string());
                    Ok(Value::Nil)
                }
                // scene.add("scenes/Cave.cryoscene", position): its objects come to this scene when
                // another thread has read them, and go away with the object it returns
                ("scene", "add", [Value::Text(file), rest @ ..]) => {
                    let position = match rest {
                        [] => Vec3::ZERO,
                        [p] => from_v(p, "add")?,
                        _ => return Err(api::wrong_call(o, name, args)),
                    };
                    if !self.project_dir.join(&**file).is_file() {
                        return Err(tr!("there is no scene `{file}`", "não existe a cena `{file}`"));
                    }
                    if self.scene.entities.len() > 5000 {
                        return Err(tr!("the scene has reached the limit of 5000 objects", "a cena chegou ao limite de 5000 objetos"));
                    }
                    let id = self.scene.add_empty(Path::new(&**file).file_stem().and_then(|n| n.to_str()).unwrap_or("Area"));
                    let holder = self.scene.get_mut(id).unwrap();
                    holder.position = position;
                    holder.area = Some(crate::areas::Area { scene: file.to_string(), by_distance: false, ..Default::default() });
                    Ok(Value::Entity(id))
                }
                ("scene", "added", [Value::Text(file)]) => Ok(Value::Bool(self.queues.areas.iter().any(|(_, f)| **f == **file))),
                ("scene", "added", [Value::Entity(id)]) => Ok(Value::Bool(self.queues.areas.iter().any(|(holder, _)| holder == id))),
                // menu.open("pause" | "main" | "options" | "credits" | a screen of the game)
                ("menu", "open", [Value::Text(id)]) => {
                    self.queues.menu_request = Some(id.to_string());
                    Ok(Value::Nil)
                }
                ("menu", "close", []) => {
                    self.queues.menu_request = Some(String::new());
                    Ok(Value::Nil)
                }
                ("language", "list", []) => Ok(Value::list(self.queues.texts.codes.iter().map(|c| Value::text(c)).collect())),
                // language.set("pt"): what the game shows changes at once, and the player's choice is kept
                ("language", "set", [Value::Text(code)]) => {
                    let codes = &self.queues.texts.codes;
                    if !codes.iter().any(|c| **c == **code) {
                        let all = codes.join(", ");
                        return Err(tr!("the game is not in the language `{code}`; it is in: {all} (File > Texts and languages)", "o jogo não está no idioma `{code}`; está em: {all} (Arquivo > Textos e idiomas)"));
                    }
                    self.queues.language_request = Some(code.to_string());
                    Ok(Value::Nil)
                }
                // hud.set("potions", 3) or hud.set("Health", 70, 100): a value the HUD shows
                ("hud", "set", [Value::Text(k), Value::Num(v), rest @ ..]) => {
                    let max = match rest {
                        [] => 1.0,
                        [Value::Num(m)] => *m,
                        _ => return Err(api::wrong_call(o, name, args)),
                    };
                    if self.queues.hud_values.len() > 500 && !self.queues.hud_values.contains_key(&**k) {
                        return Err(tr!("too many HUD values (500)", "valores demais no HUD (500)"));
                    }
                    self.queues.hud_values.insert(k.to_string(), (*v, max));
                    Ok(Value::Nil)
                }
                // hud.message("The door is locked"): a line in the HUD's messages for a few seconds
                ("hud", "message", [v]) => {
                    let text = self.queues.texts.of(&v.to_string());
                    self.queues.message(text);
                    Ok(Value::Nil)
                }
                ("hud", "get", [Value::Text(k)]) => Ok(self.queues.hud_values.get(&**k).map(|v| Value::Num(v.0)).unwrap_or(Value::Nil)),
                // hud.show("minimap", false) hides an element placed in Game > HUD
                ("hud", "show", [Value::Text(id), Value::Bool(on)]) => {
                    self.queues.hud_hidden.retain(|h| h != &**id);
                    if !on {
                        self.queues.hud_hidden.push(id.to_string());
                    }
                    Ok(Value::Nil)
                }
                ("inventory", "add", [Value::Text(id), rest @ ..]) => {
                    let n = match rest {
                        [] => 1,
                        [Value::Num(n)] => n.max(0.0) as u32,
                        _ => return Err(api::wrong_call(o, name, args)),
                    };
                    let (def, st) = self.queues.rpg_parts()?;
                    if def.item(id).is_none() {
                        return Err(tr!("there is no item `{id}` (File > RPG > Items)", "não existe o item `{id}` (Arquivo > RPG > Itens)"));
                    }
                    let added = st.add_item(&def, id, n);
                    if added > 0 {
                        self.queues.rpg_happened(vec![crate::rpg::RpgEvent::ItemAdded(id.to_string(), added)]);
                    }
                    Ok(Value::Num(added as f64))
                }
                ("inventory", "remove", [Value::Text(id), rest @ ..]) => {
                    let n = match rest {
                        [] => 1,
                        [Value::Num(n)] => n.max(0.0) as u32,
                        _ => return Err(api::wrong_call(o, name, args)),
                    };
                    let (_, st) = self.queues.rpg_parts()?;
                    Ok(Value::Num(st.remove_item(id, n) as f64))
                }
                ("inventory", "count", [Value::Text(id)]) => Ok(Value::Num(self.queues.rpg_parts()?.1.count(id) as f64)),
                ("inventory", "has", [Value::Text(id)]) => Ok(Value::Bool(self.queues.rpg_parts()?.1.count(id) > 0)),
                ("inventory", "use", [Value::Text(id)]) => {
                    let (def, st) = self.queues.rpg_parts()?;
                    let ev = st.use_item(&def, id);
                    let ok = !ev.is_empty();
                    self.queues.rpg_happened(ev);
                    Ok(Value::Bool(ok))
                }
                ("inventory", "equip", [Value::Text(id)]) => {
                    let (def, st) = self.queues.rpg_parts()?;
                    let ev = st.equip(&def, id);
                    let ok = !ev.is_empty();
                    self.queues.rpg_happened(ev);
                    Ok(Value::Bool(ok))
                }
                ("inventory", "unequip", [Value::Text(slot)]) => {
                    let (def, st) = self.queues.rpg_parts()?;
                    let ev = st.unequip(&def, slot);
                    let ok = !ev.is_empty();
                    self.queues.rpg_happened(ev);
                    Ok(Value::Bool(ok))
                }
                ("inventory", "equipped", [Value::Text(slot)]) => Ok(self.queues.rpg_parts()?.1.equipped.get(&**slot).map(Value::text).unwrap_or(Value::Nil)),
                ("inventory", "open", []) => {
                    self.queues.rpg_parts()?;
                    self.queues.menu_request = Some("inventory".into());
                    Ok(Value::Nil)
                }
                ("talents", "open", []) => {
                    self.queues.rpg_parts()?;
                    self.queues.menu_request = Some("talents".into());
                    Ok(Value::Nil)
                }
                ("level", "add_xp", [Value::Num(n)]) => {
                    let (def, st) = self.queues.rpg_parts()?;
                    let ev = st.add_xp(&def, *n);
                    let ups = ev.len();
                    self.queues.rpg_happened(ev);
                    Ok(Value::Num(ups as f64))
                }
                ("level", "give_points", [Value::Num(n)]) => {
                    let (_, st) = self.queues.rpg_parts()?;
                    st.points += n.max(0.0) as u32;
                    Ok(Value::Nil)
                }
                // level.stat("damage"): what levels, talents and worn items add up to
                ("level", "stat", [Value::Text(k)]) => {
                    let (def, st) = self.queues.rpg_parts()?;
                    Ok(Value::Num(st.stat(&def, k)))
                }
                // level.save() / level.load(): the player's progress in the game's save file
                ("level", "save", []) => {
                    let (_, st) = self.queues.rpg_parts()?;
                    let v = serde_json::to_value(&*st).map_err(|e| e.to_string())?;
                    self.saves.data.insert("rpg".into(), v);
                    self.saves.write()?;
                    Ok(Value::Nil)
                }
                ("level", "load", []) => {
                    let saved = self.saves.data.get("rpg").cloned();
                    let (_, st) = self.queues.rpg_parts()?;
                    match saved.and_then(|v| serde_json::from_value::<crate::rpg::RpgState>(v).ok()) {
                        Some(loaded) => {
                            *st = loaded;
                            Ok(Value::Bool(true))
                        }
                        None => Ok(Value::Bool(false)),
                    }
                }
                ("skills", "ready", [Value::Text(id)]) => Ok(Value::Bool(self.queues.rpg_parts()?.1.ready(id))),
                ("skills", "knows", [Value::Text(id)]) => Ok(Value::Bool(self.queues.rpg_parts()?.1.known.iter().any(|k| k == &**id))),
                ("skills", "cooldown", [Value::Text(id)]) => Ok(Value::Num(self.queues.rpg_parts()?.1.cooldowns.get(&**id).copied().unwrap_or(0.0) as f64)),
                ("skills", "reset", [Value::Text(id)]) => {
                    self.queues.rpg_parts()?.1.cooldowns.remove(&**id);
                    Ok(Value::Nil)
                }
                ("skills", "learn", [Value::Text(id)]) => {
                    let (def, st) = self.queues.rpg_parts()?;
                    if def.skill(id).is_none() {
                        return Err(tr!("there is no skill `{id}` (File > RPG > Skills)", "não existe a habilidade `{id}` (Arquivo > RPG > Habilidades)"));
                    }
                    let ev = st.learn_skill(&def, id);
                    self.queues.rpg_happened(ev);
                    Ok(Value::Nil)
                }
                // skills.use("whirlwind"): true (and the cooldown starts) when it was ready
                ("skills", "use", [Value::Text(id)]) => {
                    let (def, st) = self.queues.rpg_parts()?;
                    Ok(Value::Bool(st.use_skill(&def, id).is_some()))
                }
                ("talents", "rank", [Value::Text(id)]) => Ok(Value::Num(self.queues.rpg_parts()?.1.rank(id) as f64)),
                ("talents", "learn", [Value::Text(id)]) => {
                    let (def, st) = self.queues.rpg_parts()?;
                    let ev = st.learn_talent(&def, id);
                    let ok = !ev.is_empty();
                    self.queues.rpg_happened(ev);
                    Ok(Value::Bool(ok))
                }
                ("scene", "destroy", [Value::Entity(id)]) => {
                    self.queues.destroy.push(*id);
                    Ok(Value::Nil)
                }
                ("scene", "set_camera", [Value::Entity(id)]) => {
                    if self.scene.get(*id).map(|e| e.camera.is_none()).unwrap_or(true) {
                        return Err(tr!("`scene.set_camera` expects an object with a Camera component", "`scene.set_camera` espera um objeto com o componente Câmera"));
                    }
                    self.queues.camera = Some(*id);
                    Ok(Value::Nil)
                }
                ("anim", "play" | "stop", [Value::Text(clip)]) => {
                    if !self.scene.animations.iter().any(|c| c.name == **clip) {
                        return Err(tr!("there is no animation named `{clip}` in this scene", "não existe uma animação chamada `{clip}` nesta cena"));
                    }
                    self.queues.anim.push(if name == "play" {
                        AnimCmd::Play(clip.to_string())
                    } else {
                        AnimCmd::Stop(clip.to_string())
                    });
                    Ok(Value::Nil)
                }
                ("anim", "playing", [Value::Text(clip)]) => Ok(Value::Bool(self.playing.iter().any(|p| {
                    self.scene.animations.get(p.clip).map(|c| c.name == **clip).unwrap_or(false)
                }))),
                ("scene", "all", []) => Ok(Value::list(
                    self.scene.entities.iter().map(|e| Value::Entity(e.id)).collect(),
                )),
                _ => Err(api::wrong_call(o, name, args)),
            },
            Some(other) => Err(api::no_method(other.type_name(), name)),
        }
    }
}

struct Running {
    inst: Instance,
    name: String,
    /// The script file, as the editor's breakpoints name it.
    path: String,
}

/// Where the game stopped at a breakpoint, and every statement recorded from there to the
/// end of that event (the debugger steps through them while the game waits).
#[derive(Clone, Debug)]
pub struct DebugHit {
    pub entity: u64,
    pub entity_name: String,
    pub script: String,
    pub event: String,
    pub trace: Vec<cryo_lang::Snapshot>,
    /// Why the condition of the breakpoint could not be checked.
    pub note: Option<String>,
}

impl DebugHit {
    /// The file and the line of a step.
    pub fn place(&self, step: usize) -> Option<(&str, usize)> {
        let s = self.trace.get(step)?;
        Some((s.file.as_deref().unwrap_or(&self.script), s.line))
    }
}

/// Time spent by each part of the game in one frame, in milliseconds.
#[derive(Clone, Copy, Debug, Default)]
pub struct FrameProfile {
    pub scripts: f32,
    pub physics: f32,
    pub animation: f32,
    pub navigation: f32,
    pub particles: f32,
    /// Preparing the picture on the processor and drawing it on the graphics card
    /// (filled by the editor after the frame is drawn).
    pub render: f32,
    pub gpu: f32,
    pub total: f32,
}

/// The last frames' timings and the slowest scripts (Window > Profiler).
#[derive(Default)]
pub struct Profiler {
    pub frames: std::collections::VecDeque<FrameProfile>,
    cur: FrameProfile,
    /// Average milliseconds per frame of each script file (smoothed).
    pub scripts: HashMap<String, f32>,
    script_frame: HashMap<String, f32>,
}

impl Profiler {
    pub const KEEP: usize = 600;

    fn end_frame(&mut self, total: f32) {
        self.cur.total = total;
        self.frames.push_back(self.cur);
        while self.frames.len() > Self::KEEP {
            self.frames.pop_front();
        }
        self.cur = FrameProfile::default();
        for v in self.scripts.values_mut() {
            *v *= 0.95;
        }
        for (k, ms) in self.script_frame.drain() {
            *self.scripts.entry(k).or_insert(0.0) += ms * 0.05;
        }
        self.scripts.retain(|_, v| *v > 1e-4);
    }

    /// The editor adds how long drawing the last frame took.
    pub fn add_render(&mut self, cpu_ms: f32, gpu_ms: f32) {
        if let Some(f) = self.frames.back_mut() {
            f.render = cpu_ms;
            f.gpu = gpu_ms;
        }
    }

    /// Averages over the last `n` frames.
    pub fn average(&self, n: usize) -> FrameProfile {
        let k = self.frames.len().min(n).max(1);
        let mut a = FrameProfile::default();
        for f in self.frames.iter().rev().take(k) {
            a.scripts += f.scripts / k as f32;
            a.physics += f.physics / k as f32;
            a.animation += f.animation / k as f32;
            a.navigation += f.navigation / k as f32;
            a.particles += f.particles / k as f32;
            a.render += f.render / k as f32;
            a.gpu += f.gpu / k as f32;
            a.total += f.total / k as f32;
        }
        a
    }
}

/// A running game session.
pub struct Runtime {
    instances: HashMap<u64, Running>,
    pub time: f64,
    pub hud: String,
    pub audio: Audio,
    /// What the objects with a Sound are playing.
    sources: crate::sound::Sources,
    /// The player at this screen, when the others have a screen of their own.
    pub seat: Option<u8>,
    /// Particles started by scripts.
    pub fx: crate::fx::Particles,
    /// Marks that scripts left on things.
    pub marks: crate::decal::Marks,
    pub saves: Saves,
    queues: Queues,
    /// Clips currently playing.
    pub playing: Vec<Playing>,
    /// Camera chosen by a cutscene or a script (otherwise the first camera in the scene).
    pub active_camera: Option<u64>,
    /// The quick time event on screen, if any.
    pub qte: Option<Qte>,
    /// Result of the last quick time event and when it ended (real seconds), for the on-screen flash.
    pub qte_result: Option<(bool, f64)>,
    /// Seconds since Play started, never slowed down by `time.scale`.
    pub real_time: f64,
    /// Pairs of entities touching in the last physics step.
    contacts: HashSet<(u64, u64)>,
    /// The parts of the world that come and go.
    pub areas: Areas,
    project_dir: std::path::PathBuf,
    /// Scripts already read and parsed, by path.
    scripts: HashMap<String, live::Loaded>,
    /// The video cutscene on screen.
    pub film: Option<Film>,
    /// Black over the picture, 0 to 1, and the fade under way: (from, to, start, seconds).
    pub fade: f32,
    fading: Option<(f32, f32, f64, f32)>,
    /// The Rapier world, for scenes that use it.
    rapier: Option<crate::physics_rapier::RapierWorld>,
    /// Set in the script editor (`set_breakpoints`).
    breakpoints: Breakpoints,
    /// The breakpoint the game is stopped at (the editor pauses while it is set).
    pub debug_hit: Option<DebugHit>,
    pub prof: Profiler,
}

/// A video cutscene being played.
pub struct Film {
    pub file: String,
    pub video: std::sync::Arc<crate::video::Video>,
    /// Real time when it started.
    pub started: f64,
}

impl Runtime {
    /// Compiles the scene's scripts, creates the instances and fires `start`.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn start(scene: &mut Scene, project_dir: &Path, logs: &mut Vec<LogLine>) -> Runtime {
        Self::start_with(scene, project_dir, Default::default(), logs)
    }

    /// Starts the scripts with the player's options already set, so `on start()` sees them.
    pub fn start_with(
        scene: &mut Scene,
        project_dir: &Path,
        options: std::collections::BTreeMap<String, Value>,
        logs: &mut Vec<LogLine>,
    ) -> Runtime {
        let texts = crate::texts::Texts::load(project_dir);
        let texts = Table::new(&texts, &texts.original);
        Self::start_carrying(scene, project_dir, options, None, texts, Areas::default(), logs)
    }

    /// Starts a level with what the player had on the last one (RPG systems), in their language,
    /// and with what the program knows for its areas.
    pub fn start_carrying(
        scene: &mut Scene,
        project_dir: &Path,
        options: std::collections::BTreeMap<String, Value>,
        carried: Option<crate::rpg::RpgState>,
        texts: Rc<Table>,
        areas: Areas,
        logs: &mut Vec<LogLine>,
    ) -> Runtime {
        crate::physics::fill_missing_colliders(scene, project_dir);
        let rpg_def = crate::rpg::Rpg::load(project_dir);
        let (rpg_def, rpg) = if rpg_def.enabled {
            let st = carried.unwrap_or_else(|| crate::rpg::RpgState::new(&rpg_def));
            (Some(Rc::new(rpg_def)), st)
        } else {
            (None, Default::default())
        };
        let mut rt = Runtime {
            instances: HashMap::new(),
            time: 0.0,
            hud: String::new(),
            audio: Audio::new(project_dir.to_path_buf()),
            sources: Default::default(),
            seat: None,
            queues: Queues { time_scale: 1.0, options, rpg_def, rpg, texts, ..Default::default() },
            playing: vec![],
            active_camera: None,
            qte: None,
            qte_result: None,
            real_time: 0.0,
            contacts: HashSet::new(),
            areas,
            fx: crate::fx::Particles::default(),
            marks: Default::default(),
            saves: Saves::open(crate::settings::save_file(project_dir)),
            project_dir: project_dir.to_path_buf(),
            scripts: HashMap::new(),
            film: None,
            fade: 0.0,
            fading: None,
            rapier: None,
            breakpoints: HashMap::new(),
            debug_hit: None,
            prof: Profiler::default(),
        };
        let input = InputState::default();
        rt.follow_areas(scene, true, logs);
        // bake the walkable area now when the level uses it, not in the middle of the game
        let wants_nav = scene.entities.iter().any(|e| e.agent.is_some())
            || scene.entities.iter().filter_map(|e| e.script.as_ref()).any(|s| {
                std::fs::read_to_string(project_dir.join(&s.path))
                    .map(|t| t.contains("scene.path(") || t.contains(".move_to(") || t.contains(".chase("))
                    .unwrap_or(false)
            });
        if wants_nav {
            rt.queues.navmesh(scene);
        }
        let with_scripts: Vec<u64> = scene.entities.iter().filter(|e| e.script.as_ref().map(|s| !s.path.is_empty()).unwrap_or(false)).map(|e| e.id).collect();
        rt.create_instances(scene, &with_scripts, logs);

        for (i, clip) in scene.animations.iter().enumerate() {
            if clip.autoplay {
                rt.playing.push(Playing { clip: i, t: 0.0, fresh: true });
            }
        }
        let ears = rt.ears(scene);
        crate::sound::listen(scene, &mut rt.audio, ears, 0.0);
        let mut ids: Vec<u64> = rt.instances.keys().copied().collect();
        ids.sort_unstable();
        for id in ids {
            rt.dispatch(scene, &input, 0.0, logs, id, "start", &[]);
        }
        rt.flush(scene, &input, 0.0, logs);
        rt
    }

    /// Sends an event to every script (menu buttons use it), delivered on the next update.
    pub fn emit(&mut self, event: &str, args: Vec<Value>) {
        self.queues.broadcast.push((event.to_string(), args));
    }

    /// How many people play.
    pub fn players(&self) -> usize {
        self.queues.players()
    }

    /// The game's RPG data and what the player has, when the game uses them.
    pub fn rpg(&self) -> Option<(&crate::rpg::Rpg, &crate::rpg::RpgState)> {
        self.queues.rpg_def.as_deref().map(|d| (d, &self.queues.rpg))
    }

    /// What the player has, to carry it to the next level.
    pub fn rpg_state(&self) -> Option<crate::rpg::RpgState> {
        self.queues.rpg_def.as_ref().map(|_| self.queues.rpg.clone())
    }

    /// Something the player did on the inventory or talent screen. Returns whether it did anything.
    pub fn rpg_act(&mut self, act: &crate::rpg::Act) -> bool {
        use crate::rpg::Act;
        let Ok((def, st)) = self.queues.rpg_parts() else { return false };
        let ev = match act {
            Act::UseSlot(i) => st.use_slot(&def, *i),
            Act::Unequip(slot) => st.unequip(&def, slot),
            Act::Learn(id) => st.learn_talent(&def, id),
            Act::Assign(slot, id) => {
                st.assign(*slot, id);
                return true;
            }
            _ => return false,
        };
        let did = !ev.is_empty();
        self.queues.rpg_happened(ev);
        self.play_rpg_sounds();
        did
    }

    /// A key of the skill bar was pressed: the skill fires (`on skill(id)`) when ready.
    pub fn rpg_press(&mut self, slot: usize) -> bool {
        let Ok((def, st)) = self.queues.rpg_parts() else { return false };
        match st.press_slot(&def, slot) {
            Some(e) => {
                self.queues.rpg_happened(vec![e]);
                true
            }
            None => false,
        }
    }

    fn play_rpg_sounds(&mut self) {
        for s in std::mem::take(&mut self.queues.rpg_sounds) {
            let _ = self.audio.play(&s, 0.8);
        }
    }

    pub fn hud_values(&self) -> &std::collections::BTreeMap<String, (f64, f64)> {
        &self.queues.hud_values
    }

    pub fn hud_hidden(&self) -> &[String] {
        &self.queues.hud_hidden
    }

    pub fn hud_feed(&self) -> &[(String, f64)] {
        &self.queues.hud_feed
    }

    /// What a script asked of the menus: a screen to open, or "" to close them.
    pub fn take_menu_request(&mut self) -> Option<String> {
        self.queues.menu_request.take()
    }

    /// The language a script asked for with `language.set(...)`, once.
    pub fn take_language_request(&mut self) -> Option<String> {
        self.queues.language_request.take()
    }

    pub fn set_texts(&mut self, texts: Rc<Table>) {
        self.queues.texts = texts;
    }

    pub fn set_menu_open(&mut self, open: bool) {
        self.queues.menu_open = open;
    }

    /// The game's options as the player set them.
    pub fn set_options(&mut self, options: std::collections::BTreeMap<String, Value>) {
        self.queues.options = options;
    }

    /// The scene a script asked to switch to with `scene.load(...)`, once.
    pub fn take_scene_request(&mut self) -> Option<String> {
        self.queues.load_scene.take()
    }

    /// Creates the script instances of these entities (scripts are read once and kept).
    fn create_instances(&mut self, scene: &mut Scene, ids: &[u64], logs: &mut Vec<LogLine>) {
        let input = InputState::default();
        let with_scripts: Vec<(u64, crate::scene::ScriptRef)> = ids
            .iter()
            .filter_map(|id| scene.get(*id).and_then(|e| e.script.clone()).filter(|s| !s.path.is_empty()).map(|s| (*id, s)))
            .collect();
        for (id, sref) in with_scripts {
            let Some(script) = self.script(&sref.path, logs) else { continue };
            let name = script.name.clone();
            if moves_what_it_touches(&script) {
                if let Some(p) = scene.get_mut(id).and_then(|e| e.physics.as_mut()) {
                    p.carries = false;
                }
            }
            let created = Instance::new(script, &mut self.host(scene, &input, 0.0, logs, id, &name));
            match created {
                Ok(mut inst) => {
                    for (k, v) in &sref.props {
                        if let Err(e) = inst.set_prop(k, prop_to_value(v)) {
                            log(logs, LogLevel::Warn, format!("{}: {e}", sref.path));
                        }
                    }
                    let mut running = Running { inst, name, path: sref.path };
                    self.put_breakpoints(&mut running);
                    self.instances.insert(id, running);
                }
                Err(e) => log(logs, LogLevel::Error, format!("{}: {e}", sref.path)),
            }
        }
    }

    /// Puts in a picture of the scene what only a running game has: particles, with their light, and
    /// the marks that scripts left.
    pub fn show_in(&mut self, frame: &mut crate::render::RenderFrame, scene: &Scene, assets: &mut crate::assets::Assets) {
        frame.particles = self.fx.sprites();
        frame.add_fx_lights(&self.fx.lights);
        frame.add_decals(self.marks.painted(scene, assets));
    }

    /// The engine as the script of an object sees it.
    fn host<'a>(
        &'a mut self,
        scene: &'a mut Scene,
        input: &'a InputState,
        dt: f64,
        logs: &'a mut Vec<LogLine>,
        me: u64,
        script_name: &'a str,
    ) -> EngineHost<'a> {
        EngineHost {
            fx: &mut self.fx,
            marks: &mut self.marks,
            saves: &mut self.saves,
            scene,
            rapier: &mut self.rapier,
            me,
            input,
            time: self.time,
            dt,
            logs,
            queues: &mut self.queues,
            hud: &mut self.hud,
            audio: &mut self.audio,
            playing: &self.playing,
            script_name,
            project_dir: &self.project_dir,
        }
    }

    fn dispatch(
        &mut self,
        scene: &mut Scene,
        input: &InputState,
        dt: f64,
        logs: &mut Vec<LogLine>,
        id: u64,
        event: &str,
        args: &[Value],
    ) {
        if scene.get(id).is_none() {
            self.instances.remove(&id);
            return;
        }
        let Some(mut running) = self.instances.remove(&id) else { return };
        if !running.inst.has_handler(event) {
            self.instances.insert(id, running);
            return;
        }
        let started = std::time::Instant::now();
        let result = running.inst.call_event(event, args, &mut self.host(scene, input, dt, logs, id, &running.name));
        let ms = started.elapsed().as_secs_f32() * 1000.0;
        self.prof.cur.scripts += ms;
        *self.prof.script_frame.entry(running.path.clone()).or_insert(0.0) += ms;
        if let Some(hook) = running.inst.debug.as_mut().filter(|h| h.hit) {
            if self.debug_hit.is_none() {
                self.debug_hit = Some(DebugHit {
                    entity: id,
                    entity_name: scene.get(id).map(|e| e.name.clone()).unwrap_or_default(),
                    script: running.path.clone(),
                    event: event.to_string(),
                    trace: std::mem::take(&mut hook.trace),
                    note: hook.note.take(),
                });
            }
            hook.hit = false;
            hook.trace.clear();
        }
        match result {
            Ok(_) => {
                self.instances.insert(id, running);
            }
            Err(e) => {
                let who = scene.get(id).map(|e| e.name.clone()).unwrap_or_default();
                let name = &running.name;
                log(
                    logs,
                    LogLevel::Error,
                    tr!(
                        "[{name}] error in `{event}` ({who}), {e}: this script has stopped on this object",
                        "[{name}] erro em `{event}` ({who}), {e}: este script parou neste objeto"
                    ),
                );
            }
        }
    }

    /// Delivers messages (`send`) and applies pending destroys.
    fn flush(&mut self, scene: &mut Scene, input: &InputState, dt: f64, logs: &mut Vec<LogLine>) {
        for _ in 0..8 {
            // entities placed from prefabs: their scripts start now
            let spawned = std::mem::take(&mut self.queues.spawned);
            if !spawned.is_empty() {
                self.create_instances(scene, &spawned, logs);
                // `start` comes before anything already sent to them by who placed them
                let mut first: Vec<_> = spawned.into_iter().filter(|id| self.instances.contains_key(id)).map(|id| (id, "start".to_string(), vec![])).collect();
                first.append(&mut self.queues.messages);
                self.queues.messages = first;
            }
            if !self.queues.broadcast.is_empty() {
                let mut ids: Vec<u64> = self.instances.keys().copied().collect();
                ids.sort_unstable();
                for (event, args) in std::mem::take(&mut self.queues.broadcast) {
                    for id in &ids {
                        self.queues.messages.push((*id, event.clone(), args.clone()));
                    }
                }
            }
            if self.queues.messages.is_empty() && self.queues.spawned.is_empty() {
                break;
            }
            let msgs = std::mem::take(&mut self.queues.messages);
            for (id, event, args) in msgs {
                self.dispatch(scene, input, dt, logs, id, &event, &args);
            }
        }
        // two scripts that answer each other without end go on in the next frame; answers that
        // multiply are stopped before they take all the memory
        let waiting = self.queues.messages.len() + self.queues.broadcast.len();
        if waiting > 20_000 {
            log(logs, LogLevel::Error, tr!("{waiting} messages waiting (events that send events without end?): dropped", "{waiting} mensagens esperando (eventos que enviam eventos sem fim?): descartadas"));
            self.queues.messages.clear();
            self.queues.broadcast.clear();
        }
        if std::mem::take(&mut self.queues.qte_cancel) {
            self.qte = None;
        }
        if let Some(q) = self.queues.qte.take() {
            self.qte = Some(q);
        }
        self.queues.qte_active = self.qte.is_some();
        self.queues.qte_progress = self.qte.as_ref().map(|q| q.fraction()).unwrap_or(0.0);
        for (entity, event) in std::mem::take(&mut self.queues.cancel) {
            self.queues.timers.retain(|t| !(t.entity == entity && t.event == event));
        }
        for cmd in std::mem::take(&mut self.queues.anim) {
            let (AnimCmd::Play(name) | AnimCmd::Stop(name)) = &cmd;
            let Some(index) = scene.animations.iter().position(|c| &c.name == name) else { continue };
            self.playing.retain(|p| p.clip != index);
            if matches!(cmd, AnimCmd::Play(_)) {
                self.playing.push(Playing { clip: index, t: 0.0, fresh: true });
            }
        }
        if let Some(cam) = self.queues.camera.take() {
            self.active_camera = Some(cam);
        }
        self.destroy_asked(scene, input, dt, logs);
        self.instances.retain(|id, _| scene.get(*id).is_some());
    }

    /// Removes the objects destroyed by scripts. Each one, and what is inside it, gets
    /// `on destroy()` while it is still there; that may destroy others, which go too.
    fn destroy_asked(&mut self, scene: &mut Scene, input: &InputState, dt: f64, logs: &mut Vec<LogLine>) {
        let mut told = HashSet::new();
        while !self.queues.destroy.is_empty() {
            let asked = std::mem::take(&mut self.queues.destroy);
            for id in &asked {
                for one in scene.subtree(*id) {
                    if told.insert(one) {
                        self.dispatch(scene, input, dt, logs, one, "destroy", &[]);
                    }
                }
            }
            for id in asked {
                scene.remove(id);
            }
        }
    }

    /// A cutscene is playing: the player's input is blocked.
    pub fn in_cutscene(&self, scene: &Scene) -> bool {
        self.playing.iter().any(|p| scene.animations.get(p.clip).map(|c| c.cutscene).unwrap_or(false))
    }

    fn run_action(&mut self, scene: &Scene, action: &Action, clip: Option<usize>, logs: &mut Vec<LogLine>) {
        match action {
            Action::Send { entity, event, arg } => {
                let args = if arg.is_empty() { vec![] } else { vec![Value::text(arg)] };
                self.queues.messages.push((*entity, event.clone(), args));
            }
            Action::Sound { file, volume, channel, on } => {
                if let Err(e) = self.audio.play_as(file, Way { volume: *volume, channel: *channel, clip, ..Way::from(scene, *on) }) {
                    log(logs, LogLevel::Error, e);
                }
            }
            Action::Camera { entity } => self.active_camera = Some(*entity),
            Action::Hud { text } => self.hud = text.clone(),
            Action::Broadcast { event, arg } => {
                let args = if arg.is_empty() { vec![] } else { vec![Value::text(arg)] };
                self.queues.broadcast.push((event.clone(), args));
            }
            Action::Qte { id, kind, keys, count, hold, seconds } => {
                let keys: Vec<String> =
                    keys.split(|c: char| c == ',' || c.is_whitespace()).map(|k| k.to_string()).collect();
                let mut q = Qte::new(id, *kind, keys, *seconds);
                q.count = (*count).max(1);
                q.hold = hold.max(0.05);
                q.freeze = true;
                if q.keys.is_empty() {
                    log(logs, LogLevel::Warn, tr!("quick time event `{id}` has no key; skipped", "o evento de reação `{id}` não tem tecla; pulado"));
                } else {
                    self.queues.qte = Some(q);
                }
            }
            Action::Play { clip } => self.queues.anim.push(AnimCmd::Play(clip.clone())),
            Action::TimeScale { scale } => self.queues.time_scale = (*scale as f64).clamp(0.0, 10.0),
            Action::Video { file } => self.queues.video = Some(file.clone()),
            Action::Subtitle { text, seconds } => self.queues.subtitle = (text.clone(), self.real_time + seconds.max(0.0) as f64),
            Action::Fade { to, seconds } => self.queues.fade = Some((to.clamp(0.0, 1.0), seconds.max(0.0))),
        }
    }

    /// The line of dialogue asked with `subtitle(...)`, while it is still due on screen.
    pub fn subtitle(&self) -> Option<&str> {
        (self.real_time < self.queues.subtitle.1 && !self.queues.subtitle.0.is_empty()).then_some(self.queues.subtitle.0.as_str())
    }

    /// The frame of the video cutscene to show now.
    pub fn film_frame(&self) -> Option<(&Film, usize)> {
        self.film.as_ref().map(|f| (f, f.video.frame_at(self.real_time - f.started)))
    }

    /// Starts and stops video cutscenes asked by scripts or the Timeline, and moves fades.
    /// Returns true while a video is on screen (the game waits).
    fn update_film(&mut self, input: &InputState, logs: &mut Vec<LogLine>) -> bool {
        if let Some((to, seconds)) = self.queues.fade.take() {
            self.fading = Some((self.fade, to, self.real_time, seconds));
        }
        if let Some((from, to, start, seconds)) = self.fading {
            let k = if seconds <= 0.0 { 1.0 } else { (((self.real_time - start) as f32) / seconds).clamp(0.0, 1.0) };
            self.fade = from + (to - from) * k;
            if k >= 1.0 {
                self.fading = None;
            }
        }
        if let Some(file) = self.queues.video.take() {
            match crate::video::Video::open(&self.project_dir.join(&file)) {
                Ok(video) => {
                    if let Some(wav) = video.audio() {
                        if let Err(e) = self.audio.play_film(wav) {
                            log(logs, LogLevel::Warn, e);
                        }
                    }
                    self.film = Some(Film { file, video: std::sync::Arc::new(video), started: self.real_time });
                }
                Err(e) => {
                    log(logs, LogLevel::Error, tr!("video `{file}`: {e}", "vídeo `{file}`: {e}"));
                    // scripts waiting for the end must not wait for ever
                    self.queues.broadcast.push(("video_end".into(), vec![Value::text(&file)]));
                }
            }
        }
        let stop = std::mem::take(&mut self.queues.video_stop);
        if let Some(f) = &self.film {
            let over = (self.real_time - f.started) as f32 >= f.video.duration();
            let skipped = ["enter", "escape", "space"].iter().any(|k| input.pressed.contains(*k));
            if over || skipped || stop {
                let file = f.file.clone();
                self.film = None;
                self.audio.stop_film();
                self.queues.broadcast.push(("video_end".into(), vec![Value::text(&file)]));
            }
        }
        self.queues.video_active = self.film.is_some();
        self.film.is_some()
    }

    /// Delivers an event to one entity's script, as `entity.send(...)` would.
    #[cfg(test)]
    pub fn send_for_test(&mut self, id: u64, event: &str, args: Vec<Value>) {
        self.queues.messages.push((id, event.to_string(), args));
    }

    /// Waits for what another thread is working out of the walkable area.
    #[cfg(test)]
    pub fn settle_navigation(&mut self) {
        self.queues.nav.iter_mut().for_each(|n| n.settle());
    }

    /// The walkable area, when the game uses it.
    pub fn navigation(&self) -> Option<&std::sync::Arc<crate::navmesh::NavMesh>> {
        self.queues.nav.as_ref().map(|n| n.mesh())
    }

    /// Meters asked by the game with `bar(...)`.
    pub fn bars(&self) -> &[(String, f32, [f32; 3])] {
        &self.queues.bars
    }

    /// The game asked for an aiming mark.
    pub fn crosshair(&self) -> bool {
        self.queues.crosshair
    }

    /// Text asked with `banner(...)`, while it is still due on screen.
    pub fn banner(&self) -> Option<&str> {
        (self.real_time < self.queues.banner.1 && !self.queues.banner.0.is_empty()).then_some(self.queues.banner.0.as_str())
    }

    /// The game asked to keep the mouse (`input.lock_mouse(true)`).
    pub fn mouse_locked(&self) -> bool {
        self.queues.mouse_lock
    }

    /// `time.scale` set by the game.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn time_scale(&self) -> f64 {
        self.queues.time_scale
    }

    /// Reads the player's answer to the quick time event on screen and reports the result.
    fn update_qte(&mut self, input: &InputState, real_dt: f32) {
        let Some(q) = &mut self.qte else { return };
        let outcome = q.update(input, real_dt);
        self.queues.qte_progress = q.fraction();
        if outcome == Outcome::Running {
            return;
        }
        let q = self.qte.take().unwrap();
        let success = outcome == Outcome::Success;
        let event = if success { "qte_success" } else { "qte_fail" };
        let args = vec![Value::text(&q.id)];
        match q.owner {
            Some(owner) => self.queues.messages.push((owner, event.into(), args)),
            None => self.queues.broadcast.push((event.into(), args)),
        }
        self.queues.qte_active = false;
        self.qte_result = Some((success, self.real_time));
    }

    /// Advances the playing clips: moves the animated entities and fires the markers crossed.
    /// `skip` jumps every cutscene straight to its end: what is left in it to hear or to read is
    /// over, and what changes the game still happens.
    fn advance_clips(&mut self, scene: &mut Scene, dt: f32, skip: bool, logs: &mut Vec<LogLine>) {
        let mut finished: Vec<String> = vec![];
        let mut actions: Vec<(usize, Action)> = vec![];
        let mut playing = std::mem::take(&mut self.playing);
        // (out of the scene while they move its entities, instead of a copy every frame)
        let clips = std::mem::take(&mut scene.animations);
        playing.retain_mut(|p| {
            let Some(clip) = clips.get(p.clip) else { return false };
            let duration = clip.duration.max(0.01);
            let from = p.t;
            let fresh = std::mem::replace(&mut p.fresh, false);
            let mut to = from + dt;
            let skipped = skip && clip.cutscene && !clip.looping;
            if skipped {
                to = duration;
                self.audio.stop_clip(p.clip);
                if clip.markers.iter().any(|m| matches!(&m.action, Action::Subtitle { text, .. } if *text == self.queues.subtitle.0)) {
                    self.queues.subtitle = Default::default();
                }
            }
            let mut pass = |from: f32, to: f32, start: bool| {
                let passed = clip.markers_between(from, to, start).into_iter().map(|m| (p.clip, m.action.clone()));
                actions.extend(passed.filter(|(_, a)| !skipped || !matches!(a, Action::Sound { .. } | Action::Subtitle { .. } | Action::Video { .. })));
            };
            let mut keep = true;
            if to >= duration {
                pass(from, duration, fresh);
                if clip.looping {
                    to %= duration;
                    pass(0.0, to, true);
                } else {
                    to = duration;
                    keep = false;
                    finished.push(clip.name.clone());
                }
            } else {
                pass(from, to, fresh);
            }
            p.t = to;
            clip.apply(scene, to);
            keep
        });
        scene.animations = clips;
        // clips started by the actions below must not be lost
        playing.append(&mut self.playing);
        self.playing = playing;
        for (clip, action) in &actions {
            self.run_action(scene, action, Some(*clip), logs);
        }
        // every script hears `on animation_end(name)`
        for name in finished {
            self.queues.broadcast.push(("animation_end".into(), vec![Value::text(&name)]));
        }
    }

    /// Ends every cutscene now (used by the Enter key and by tests).
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn skip_cutscenes(&mut self, scene: &mut Scene, logs: &mut Vec<LogLine>) {
        self.advance_clips(scene, 0.0, true, logs);
        let input = InputState::default();
        self.flush(scene, &input, 0.0, logs);
    }

    pub fn update(&mut self, scene: &mut Scene, input: &InputState, dt: f32, logs: &mut Vec<LogLine>) {
        self.advance(scene, input, dt, logs);
        if self.follow_areas(scene, false, logs) {
            self.flush(scene, &InputState::default(), 0.0, logs);
        }
        let ears = self.ears(scene);
        // (who shows this game too plays the sounds of the objects by themselves)
        let diary = self.audio.diary.take();
        for problem in self.sources.update(scene, &mut self.audio, ears, dt) {
            log(logs, LogLevel::Warn, problem);
        }
        self.audio.diary = diary;
    }

    /// Brings the areas that are near and takes away the ones that are far. `start`: the game is
    /// about to begin, and starts the scripts and the clips of the areas with the others. Returns
    /// whether anything changed.
    fn follow_areas(&mut self, scene: &mut Scene, start: bool, logs: &mut Vec<LogLine>) -> bool {
        // what is on the screen, and where the player is while a cutscene shows something else
        let cameras = scene.views(self.active_camera).into_iter().map(|v| v.camera).chain(scene.main_camera());
        let eyes: Vec<Vec3> = cameras.map(|id| scene.world_matrix(id).w_axis.truncate()).collect();
        let mut changed = false;
        for what in self.areas.update(scene, &eyes, &self.project_dir, start) {
            match what {
                Happened::Came(file, came, solids) => {
                    if scene.physics_engine == crate::scene::PhysicsEngine::Rapier {
                        self.rapier.get_or_insert_with(Default::default).know(solids);
                    }
                    if !start {
                        self.queues.spawned.extend(&came.members);
                        let by_itself = came.clips.iter().filter(|i| scene.animations[**i].autoplay);
                        self.playing.extend(by_itself.map(|i| Playing { clip: *i, t: 0.0, fresh: true }));
                    }
                    self.queues.broadcast.push(("scene_added".into(), vec![Value::text(&file)]));
                    changed = true;
                }
                Happened::Went(file, came) => {
                    self.playing.retain(|p| !came.clips.contains(&p.clip));
                    came.clips.iter().for_each(|i| self.audio.stop_clip(*i));
                    self.rapier.iter_mut().for_each(|w| w.tidy());
                    self.queues.broadcast.push(("scene_removed".into(), vec![Value::text(&file)]));
                    changed = true;
                }
                Happened::Problem(what) => log(logs, LogLevel::Error, what),
            }
        }
        if changed {
            self.queues.areas = self.areas.here();
        }
        changed
    }

    /// Where the game is heard from: the cameras that it is seen through.
    fn ears(&self, scene: &Scene) -> Vec<Mat4> {
        scene.views_for(self.active_camera, self.seat).iter().map(|v| scene.world_matrix(v.camera)).collect()
    }

    fn advance(&mut self, scene: &mut Scene, input: &InputState, dt: f32, logs: &mut Vec<LogLine>) {
        let frame_start = std::time::Instant::now();
        let real_dt = dt.clamp(0.0, 0.1);
        self.real_time += real_dt as f64;
        self.queues.real_time = self.real_time;
        // quick time events read the real keyboard in real time, even in cutscenes and slow motion
        self.update_qte(input, real_dt);
        // a video cutscene: nothing in the game moves until it ends or is skipped
        if self.update_film(input, logs) {
            return;
        }
        let frozen = self.qte.as_ref().map(|q| q.freeze).unwrap_or(false);

        let dt = real_dt * self.queues.time_scale as f32;
        self.time += dt as f64;

        // during a cutscene the scripts see no input; Enter skips it
        let no_input = InputState::default();
        let cutscene = self.in_cutscene(scene);
        let skip = cutscene && !frozen && input.pressed.contains("enter");
        let input = if cutscene { &no_input } else { input };

        // `on key_down(key)` and `on key_up(key)` (skip broadcast allocation when no script listens)
        if !input.pressed.is_empty() && self.instances.values().any(|r| r.inst.has_handler("key_down")) {
            let mut keys: Vec<&String> = input.pressed.iter().collect();
            keys.sort();
            for k in keys {
                self.queues.broadcast.push(("key_down".into(), vec![Value::text(k)]));
            }
        }
        if !input.released.is_empty() && self.instances.values().any(|r| r.inst.has_handler("key_up")) {
            let mut keys: Vec<&String> = input.released.iter().collect();
            keys.sort();
            for k in keys {
                self.queues.broadcast.push(("key_up".into(), vec![Value::text(k)]));
            }
        }

        // the RPG: cooldowns run, the skill bar's keys fire skills, sounds asked last frame play
        if let Some(def) = self.queues.rpg_def.clone() {
            self.queues.rpg.tick(dt);
            for (i, key) in def.screens.bar_keys.iter().enumerate() {
                if input.pressed.contains(key) {
                    self.rpg_press(i);
                }
            }
        }
        self.play_rpg_sounds();

        // timers created with after(...) and every(...)
        let now = self.time;
        let mut due = vec![];
        self.queues.timers.retain_mut(|t| {
            if scene.get(t.entity).is_none() {
                return false; // its entity was destroyed
            }
            if t.at > now {
                return true;
            }
            due.push((t.entity, t.event.clone(), t.args.clone()));
            match t.every {
                Some(interval) => {
                    let step = interval.max(0.02);
                    while t.at <= now {
                        t.at += step;
                    }
                    true
                }
                None => false,
            }
        });
        self.queues.messages.extend(due);

        // a cutscene waits while its quick time event is on screen
        if !frozen {
            self.advance_clips(scene, dt, skip, logs);
        }
        self.flush(scene, input, dt as f64, logs);

        let mut ids: Vec<u64> = self.instances.keys().copied().collect();
        ids.sort_unstable();
        for id in ids {
            self.dispatch(scene, input, dt as f64, logs, id, "update", &[Value::Num(dt as f64)]);
        }
        self.flush(scene, input, dt as f64, logs);

        // particles: the scene's emitters, the effects scripts played, every particle moving
        let t = std::time::Instant::now();
        self.fx.run(scene, dt);
        self.marks.update(scene, dt);
        self.prof.cur.particles += t.elapsed().as_secs_f32() * 1000.0;

        // agents walking the baked area, which follows what opens, closes, comes and goes
        let t = std::time::Instant::now();
        if let Some(nav) = &mut self.queues.nav {
            nav.follow(scene, dt);
        }
        if scene.entities.iter().any(|e| e.agent.as_ref().map(|a| a.moving()).unwrap_or(false)) {
            let nav = self.queues.navmesh(scene);
            for (id, what) in crate::navmesh::step_agents(scene, &nav, dt) {
                self.queues.messages.push(match what {
                    crate::navmesh::Happened::Arrived => (id, "arrived".into(), vec![]),
                    crate::navmesh::Happened::Leapt(to, time) => (id, "jump".into(), vec![to_v(to), Value::Num(time as f64)]),
                });
            }
        }
        self.prof.cur.navigation += t.elapsed().as_secs_f32() * 1000.0;

        // skeletal animation of rigged models
        let t = std::time::Instant::now();
        let mut moved = vec![];
        for e in &mut scene.entities {
            if let Some(m) = &mut e.mesh {
                let d = m.advance_animation(dt);
                if d != Vec3::ZERO {
                    moved.push((e.id, d));
                }
            }
        }
        apply_root_motion(scene, &moved, dt);
        self.prof.cur.animation += t.elapsed().as_secs_f32() * 1000.0;

        // `on collide(other, normal)`: the normal points from `other` towards the entity
        // receiving the event (straight up when it is standing on `other`).
        // `on touch_start(other)` fires once when two entities begin to touch, and
        // `on touch_end(other)` once when they separate.
        if dt <= 0.0 {
            // stopped (`time.scale = 0`): nothing moves, so what touches goes on touching
            self.prof.end_frame(frame_start.elapsed().as_secs_f32() * 1000.0);
            return;
        }
        let mut touching = HashSet::new();
        let t = std::time::Instant::now();
        let contacts = if scene.physics_engine == crate::scene::PhysicsEngine::Rapier {
            self.rapier.get_or_insert_with(Default::default).step(scene, dt)
        } else {
            self.rapier.take().into_iter().for_each(|w| w.leave(scene));
            physics::step(scene, dt)
        };
        self.prof.cur.physics += t.elapsed().as_secs_f32() * 1000.0;
        for c in contacts {
            // something destroyed by the touch before (a coin picked up) is not touched again
            if self.queues.destroy.contains(&c.a) || self.queues.destroy.contains(&c.b) {
                continue;
            }
            let n = c.normal;
            let pair = (c.a.min(c.b), c.a.max(c.b));
            if touching.insert(pair) && !self.contacts.contains(&pair) {
                self.dispatch(scene, input, dt as f64, logs, c.a, "touch_start", &[Value::Entity(c.b)]);
                self.dispatch(scene, input, dt as f64, logs, c.b, "touch_start", &[Value::Entity(c.a)]);
            }
            self.dispatch(scene, input, dt as f64, logs, c.a, "collide", &[Value::Entity(c.b), to_v(n)]);
            self.dispatch(scene, input, dt as f64, logs, c.b, "collide", &[Value::Entity(c.a), to_v(-n)]);
        }
        let mut ended: Vec<(u64, u64)> = self.contacts.difference(&touching).copied().collect();
        ended.sort_unstable();
        for (a, b) in ended {
            if scene.get(a).is_some() && scene.get(b).is_some() {
                self.dispatch(scene, input, dt as f64, logs, a, "touch_end", &[Value::Entity(b)]);
                self.dispatch(scene, input, dt as f64, logs, b, "touch_end", &[Value::Entity(a)]);
            }
        }
        self.contacts = touching;
        self.flush(scene, input, dt as f64, logs);
        self.prof.end_frame(frame_start.elapsed().as_secs_f32() * 1000.0);
    }

    /// Lets the game go on after a breakpoint (whatever was recorded meanwhile is dropped).
    pub fn debug_continue(&mut self) {
        self.debug_hit = None;
        for r in self.instances.values_mut() {
            if let Some(h) = &mut r.inst.debug {
                h.hit = false;
                h.trace.clear();
            }
        }
    }
}

/// Whether a script moves by itself what touches its object. That is how platforms carried things
/// until 0.28, as the manual showed: they would go twice as far if the ground took them along too.
fn moves_what_it_touches(script: &cryo_lang::ast::Script) -> bool {
    use cryo_lang::ast::{Expr, ExprKind, StmtKind};
    let events = script.handlers.iter().chain(script.states.iter().flat_map(|s| &s.handlers));
    let mut moves = script.uses.iter().filter_map(|u| u.script.as_ref()).any(|s| moves_what_it_touches(s));
    for (_, event) in events.filter(|(name, f)| *name == "collide" && !f.params.is_empty()) {
        let other = |e: &Expr| matches!(&e.kind, ExprKind::Ident(name) if *name == event.params[0].name);
        let place = |e: &Expr| matches!(&e.kind, ExprKind::Member(of, name) if name == "position" && other(of));
        event.each(&mut |s| match &s.kind {
            StmtKind::Expr(Expr { kind: ExprKind::Call(f, _), .. }) => moves |= matches!(&f.kind, ExprKind::Member(of, name) if name == "translate" && other(of)),
            StmtKind::Assign { target, .. } => moves |= place(target) || matches!(&target.kind, ExprKind::Member(of, _) if place(of)),
            _ => {}
        });
    }
    moves
}

/// Moves characters by the root motion of their clips: the model's travel (model space) turned
/// into world space and given to the first entity up the tree with a physics body (as
/// velocity when it is dynamic, so it still collides), or to the model itself.
pub fn apply_root_motion(scene: &mut Scene, moved: &[(u64, Vec3)], dt: f32) {
    for &(id, d) in moved {
        let world = scene.world_matrix(id).transform_vector3(d);
        let mut target = id;
        let mut cur = Some(id);
        while let Some(c) = cur {
            if scene.get(c).map(|e| e.physics.is_some()).unwrap_or(false) {
                target = c;
                break;
            }
            cur = scene.get(c).and_then(|e| e.parent);
        }
        let parent_inv = scene.parent_inverse(target);
        let Some(e) = scene.get_mut(target) else { continue };
        match &mut e.physics {
            Some(p) if p.kind == crate::scene::BodyKind::Dynamic && dt > 0.0 => {
                p.velocity.x = world.x / dt;
                p.velocity.z = world.z / dt;
            }
            _ => e.position += parent_inv.map(|inv| inv.transform_vector3(world)).unwrap_or(Vec3::ZERO),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::ScriptRef;

    #[test]
    fn script_moves_entity_and_sends_message() {
        let dir = std::env::temp_dir().join(format!("cryo_test_{}", std::process::id()));
        std::fs::create_dir_all(dir.join("scripts")).unwrap();
        std::fs::write(
            dir.join("scripts/A.cryo"),
            "script A {\n prop speed: num = 1\n var n = 0\n\
             on start() { self.send(\"add\", 5) }\n\
             on add(q) { n += q \n hud(\"n=\" + n) }\n\
             on update(dt) { self.position.x += speed * dt \n let c = scene.find(\"Ground\") \n if c != nil { c.destroy() } }\n}",
        )
        .unwrap();
        let mut scene = Scene::default_scene();
        let cube = scene.find_by_name("Cube").unwrap();
        let mut props = std::collections::BTreeMap::new();
        props.insert("speed".to_string(), PropValue::Num(10.0));
        scene.get_mut(cube).unwrap().script = Some(ScriptRef { path: "scripts/A.cryo".into(), props });
        let mut logs = vec![];
        let mut rt = Runtime::start(&mut scene, &dir, &mut logs);
        assert_eq!(rt.hud, "n=5");
        let input = InputState::default();
        for _ in 0..10 {
            rt.update(&mut scene, &input, 0.1, &mut logs);
        }
        let errs: Vec<_> = logs.iter().filter(|l| l.level == LogLevel::Error).map(|l| l.text.clone()).collect();
        assert!(errs.is_empty(), "{errs:?}");
        assert!((scene.get(cube).unwrap().position.x - 10.0).abs() < 1e-3);
        assert!(scene.find_by_name("Ground").is_none());
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn a_platform_whose_script_carries_does_not_carry_twice() {
        // the way the manual showed until 0.28, and the way of now
        let old = "script Lift {\n var delta = vec3(0)\n on update(dt) { delta = vec3(3 * dt, 0, 0)\n self.translate(delta) }\n\
                   on collide(other, normal) { if normal.y < -0.5 and not other.trigger { other.translate(delta) } }\n}";
        let new = "script Lift {\n on update(dt) { self.position.x += 3 * dt }\n on collide(other, normal) { other.send(\"hello\") }\n}";
        for (name, text) in [("old", old), ("new", new)] {
            let dir = std::env::temp_dir().join(format!("cryo_test_lift_{name}_{}", std::process::id()));
            std::fs::create_dir_all(dir.join("scripts")).unwrap();
            std::fs::write(dir.join("scripts/Lift.cryo"), text).unwrap();
            std::fs::write(dir.join("scripts/Who.cryo"), "script Who {\n on update(dt) { hud(self.ground == nil ? \"air\" : self.ground.name) }\n}").unwrap();
            let mut scene = Scene::default_scene();
            let (ground, cube) = (scene.find_by_name("Ground").unwrap(), scene.find_by_name("Cube").unwrap());
            scene.get_mut(ground).unwrap().script = Some(ScriptRef { path: "scripts/Lift.cryo".into(), props: Default::default() });
            let e = scene.get_mut(cube).unwrap();
            e.position = Vec3::new(1.0, 0.5, 0.0);
            e.physics = Some(Physics::new(BodyKind::Dynamic, ColliderShape::Box));
            e.script = Some(ScriptRef { path: "scripts/Who.cryo".into(), props: Default::default() });
            let mut logs = vec![];
            let mut rt = Runtime::start(&mut scene, &dir, &mut logs);
            for _ in 0..60 {
                rt.update(&mut scene, &InputState::default(), 1.0 / 60.0, &mut logs);
            }
            let x = |id| scene.get(id).unwrap().position.x;
            assert!((x(ground) - 3.0).abs() < 0.01 && (x(cube) - 4.0).abs() < 0.12, "{name}: the ground went to {}, the cube to {}", x(ground), x(cube));
            assert_eq!(rt.hud, "Ground");
            assert!(logs.iter().all(|l| l.level != LogLevel::Error));
            std::fs::remove_dir_all(dir).ok();
        }
    }

    #[test]
    fn root_motion_moves_the_body_that_carries_the_model() {
        let mut scene = Scene::default_scene();
        let cube = scene.find_by_name("Cube").unwrap();
        let child = scene.add_empty("Model");
        scene.get_mut(child).unwrap().parent = Some(cube);
        scene.get_mut(cube).unwrap().rotation = Vec3::new(0.0, 90.0, 0.0);
        // no physics anywhere: the model itself moves, turned by its parent's rotation
        scene.get_mut(cube).unwrap().physics = None;
        let before = scene.world_matrix(child).w_axis.truncate();
        apply_root_motion(&mut scene, &[(child, Vec3::new(0.0, 0.0, 1.0))], 0.1);
        let d = scene.world_matrix(child).w_axis.truncate() - before;
        assert!((d - Vec3::new(1.0, 0.0, 0.0)).length() < 1e-4, "{d}");
        // a dynamic body gets the travel as velocity instead
        scene.get_mut(cube).unwrap().physics = Some(crate::scene::Physics::new(crate::scene::BodyKind::Dynamic, crate::scene::ColliderShape::Box));
        apply_root_motion(&mut scene, &[(child, Vec3::new(0.0, 0.0, 1.0))], 0.1);
        let v = scene.get(cube).unwrap().physics.as_ref().unwrap().velocity;
        assert!((v.x - 10.0).abs() < 1e-3 && v.z.abs() < 1e-3, "{v}");
    }

    #[test]
    fn scripts_drive_the_animator_layers_and_ik() {
        let dir = std::env::temp_dir().join(format!("cryo_test_anim_{}", std::process::id()));
        std::fs::create_dir_all(dir.join("scripts")).unwrap();
        std::fs::write(
            dir.join("scripts/A.cryo"),
            "script A {\n var t = 0\n\
             on update(dt) {\n t += dt\n self.set_param(\"speed\", 4)\n\
               if t > 0.3 and t < 0.35 { self.trigger(\"attack\") }\n\
               self.layer(\"Wave\", 0.5, \"Joint2\")\n\
               self.ik_look(vec3(3, 1, 0))\n\
               self.ik_reach(\"left\", nil)\n\
               hud(self.anim_state + \" \" + str(self.param(\"speed\")))\n }\n}",
        )
        .unwrap();
        let mut scene = Scene::default_scene();
        let cube = scene.find_by_name("Cube").unwrap();
        {
            let m = scene.get_mut(cube).unwrap().mesh.as_mut().unwrap();
            let clips: Vec<String> = ["Idle", "Walk", "Run", "Attack1"].iter().map(|s| s.to_string()).collect();
            m.animator = Some(crate::animator::Animator::from_clips(&clips));
        }
        scene.get_mut(cube).unwrap().script = Some(ScriptRef { path: "scripts/A.cryo".into(), props: Default::default() });
        let mut logs = vec![];
        let mut rt = Runtime::start(&mut scene, &dir, &mut logs);
        let input = InputState::default();
        let mut seen = vec![];
        for _ in 0..40 {
            rt.update(&mut scene, &input, 0.05, &mut logs);
            seen.push(rt.hud.clone());
        }
        let errs: Vec<_> = logs.iter().filter(|l| l.level == LogLevel::Error).map(|l| l.text.clone()).collect();
        assert!(errs.is_empty(), "{errs:?}");
        assert!(seen.iter().any(|h| h == "Move 4"), "{seen:?}");
        assert!(seen.iter().any(|h| h == "Attack1 4"), "{seen:?}");
        let m = scene.get(cube).unwrap().mesh.as_ref().unwrap();
        assert_eq!(m.layers.len(), 1);
        assert_eq!(m.layers[0].mask, "Joint2");
        assert!((m.layers[0].weight - 0.5).abs() < 1e-4, "faded in to its weight");
        assert_eq!(m.anim.look, Some(Vec3::new(3.0, 1.0, 0.0)));
        assert!(m.ik.look);
        std::fs::remove_dir_all(dir).ok();
    }

    // ------------------------------------------------------------------
    // The example platformer, played by the test harness
    // ------------------------------------------------------------------

    struct Game {
        dir: std::path::PathBuf,
        scene: Scene,
        rt: Runtime,
        input: InputState,
        logs: Vec<LogLine>,
    }

    impl Game {
        fn new(tag: &str) -> Game {
            Game::new_with(tag, crate::scene::PhysicsEngine::Rapier)
        }
        fn new_with(tag: &str, engine: crate::scene::PhysicsEngine) -> Game {
            let dir = std::env::temp_dir().join(format!("cryo_platformer_{}_{tag}", std::process::id()));
            std::fs::remove_dir_all(&dir).ok();
            let rel = crate::project::ensure_project(&dir).unwrap();
            let mut scene = Scene::from_json(&std::fs::read_to_string(dir.join(rel)).unwrap()).unwrap();
            assert_eq!(scene.physics_engine, crate::scene::PhysicsEngine::Rapier, "what new projects get");
            scene.physics_engine = engine;
            let mut logs = vec![];
            let mut rt = Runtime::start(&mut scene, &dir, &mut logs);
            // the level opens with a cutscene; these tests are about the gameplay after it
            rt.update(&mut scene, &InputState::default(), 1.0 / 60.0, &mut logs);
            assert!(rt.in_cutscene(&scene), "the intro cutscene should be playing");
            rt.skip_cutscenes(&mut scene, &mut logs);
            let mut g = Game { dir, scene, rt, input: InputState::default(), logs };
            g.frames(30); // let everything settle on the ground
            g
        }
        fn frame(&mut self) {
            self.rt.update(&mut self.scene, &self.input, 1.0 / 60.0, &mut self.logs);
            self.input.pressed.clear();
            self.input.released.clear();
        }
        fn frames(&mut self, n: usize) {
            for _ in 0..n {
                self.frame();
            }
        }
        fn press(&mut self, key: &str) {
            self.input.pressed.insert(key.into());
            self.input.down.insert(key.into());
        }
        fn release(&mut self, key: &str) {
            self.input.released.insert(key.into());
            self.input.down.remove(key);
        }
        fn tap(&mut self, key: &str) {
            self.press(key);
            self.frame();
            self.release(key);
        }
        fn id(&self, name: &str) -> u64 {
            self.scene.find_by_name(name).unwrap_or_else(|| panic!("no entity named {name}"))
        }
        fn pos(&self, name: &str) -> Vec3 {
            self.scene.world_matrix(self.id(name)).w_axis.truncate()
        }
        fn grounded(&self, name: &str) -> bool {
            self.scene.get(self.id(name)).unwrap().physics.as_ref().unwrap().grounded
        }
        fn teleport(&mut self, name: &str, p: Vec3) {
            let id = self.id(name);
            let e = self.scene.get_mut(id).unwrap();
            e.position = p;
            if let Some(ph) = &mut e.physics {
                ph.velocity = Vec3::ZERO;
            }
        }
        /// Runs until the player is on the ground again; returns the highest point reached.
        fn until_landed(&mut self) -> f32 {
            let mut top = f32::MIN;
            for i in 0..600 {
                self.frame();
                top = top.max(self.pos("Player").y);
                if i > 5 && self.grounded("Player") {
                    break;
                }
            }
            top
        }
        fn finish(self) {
            let errs: Vec<_> =
                self.logs.iter().filter(|l| l.level == LogLevel::Error).map(|l| l.text.clone()).collect();
            assert!(errs.is_empty(), "{errs:?}");
            std::fs::remove_dir_all(self.dir).ok();
        }
    }

    #[test]
    fn platformer_boots_and_idles_without_errors() {
        let mut g = Game::new("boot");
        g.frames(240);
        assert!(g.grounded("Player"));
        assert!(g.rt.hud.contains("Shards 0/5"), "{}", g.rt.hud);
        assert!(g.rt.hud.contains("HP 3/3"), "{}", g.rt.hud);
        g.finish();
    }

    /// Plays a test in both physics: new projects have Rapier, older ones the classic.
    fn in_both(tag: &str, play: fn(Game)) {
        for engine in [crate::scene::PhysicsEngine::Rapier, crate::scene::PhysicsEngine::Classic] {
            play(Game::new_with(&format!("{tag}_{engine:?}"), engine));
        }
    }

    /// How the hero moves, in numbers: a run, what it takes to stop, a jump with Space held or
    /// just tapped, a jump on the run, and a slide along a wall.
    fn feel(engine: crate::scene::PhysicsEngine) -> Vec<(&'static str, f32)> {
        let mut g = Game::new_with(&format!("feel_{engine:?}"), engine);
        let ground = g.pos("Player").y;
        let run = |g: &mut Game, frames| {
            let from = g.pos("Player");
            g.frames(frames);
            (g.pos("Player") - from).with_y(0.0).length()
        };
        let mut told = vec![("standing height", ground)];
        g.teleport("Player", Vec3::new(-10.0, ground, 10.0));
        g.frames(10);
        (g.press("w"), g.press("d"));
        told.push(("a second of running", run(&mut g, 60)));
        (g.release("w"), g.release("d"));
        told.push(("metres to stop", run(&mut g, 60)));
        for (what, held) in [("a jump with Space held", 200), ("a jump with Space tapped", 3)] {
            g.press("space");
            g.frames(held.min(3));
            if held == 3 {
                g.release("space");
            }
            told.push((what, g.until_landed() - ground));
            g.release("space");
            g.frames(40);
        }
        g.teleport("Player", Vec3::new(-10.0, ground, 10.0));
        g.frames(10);
        (g.press("w"), g.press("d"));
        g.frames(30);
        let from = g.pos("Player");
        g.press("space");
        g.until_landed();
        told.push(("a jump on the run", (g.pos("Player") - from).with_y(0.0).length()));
        g.release("space");
        let wall = g.scene.add_mesh(Shape::Cube);
        let e = g.scene.get_mut(wall).unwrap();
        (e.position, e.scale) = (Vec3::new(0.0, 2.0, 0.0), Vec3::new(20.0, 4.0, 1.0));
        e.physics = Some(Physics::new(BodyKind::Static, ColliderShape::Box));
        g.teleport("Player", Vec3::new(-6.0, ground, 3.0));
        g.frames(60);
        told.push(("half a second along a wall", run(&mut g, 30)));
        told.push(("the place it has at the wall", g.pos("Player").z));
        g.finish();
        told
    }

    #[test]
    fn the_hero_moves_the_same_in_both_physics() {
        let (classic, rapier) = (feel(crate::scene::PhysicsEngine::Classic), feel(crate::scene::PhysicsEngine::Rapier));
        for ((what, a), (_, b)) in classic.iter().zip(&rapier) {
            assert!((a - b).abs() < 0.03, "{what}: {a} in the classic physics, {b} in Rapier");
        }
        assert!(classic.iter().all(|(_, x)| *x > 0.2), "{classic:?}");
    }

    #[test]
    fn a_breakpoint_stops_the_game_with_a_recording_and_the_profiler_measures() {
        let mut g = Game::new("debug");
        g.frames(10);
        assert!(g.rt.prof.frames.len() >= 10);
        assert!(g.rt.prof.scripts.contains_key("scripts/Player.cryo"), "{:?}", g.rt.prof.scripts.keys().collect::<Vec<_>>());
        // line 113 of Player.cryo: the first statement of `on update`
        g.rt.set_breakpoints(&[("scripts/Player.cryo".to_string(), [(113, String::new())].into())].into());
        g.frame();
        let hit = g.rt.debug_hit.clone().expect("stopped at the breakpoint");
        assert_eq!(hit.script, "scripts/Player.cryo");
        assert_eq!(hit.event, "update");
        assert_eq!(hit.trace[0].line, 113);
        assert!(hit.trace.len() > 5, "the rest of the event was recorded: {}", hit.trace.len());
        assert!(hit.trace[0].locals.iter().any(|(k, _)| k == "dt"), "{:?}", hit.trace[0].locals);
        assert!(hit.trace[0].fields.iter().any(|(k, _)| k == "hurt_timer"));
        // the editor waits while it is set; going on clears it, and the breakpoint stops it again
        g.rt.debug_continue();
        assert!(g.rt.debug_hit.is_none());
        g.frame();
        assert!(g.rt.debug_hit.is_some());
        g.rt.set_breakpoints(&Default::default());
        g.rt.debug_continue();
        g.frames(3);
        assert!(g.rt.debug_hit.is_none());
        g.finish();
    }

    #[test]
    fn platformer_jumps_get_higher_in_a_chain() {
        in_both("jumps", |mut g| {
            let ground = g.pos("Player").y;
            // run diagonally across the island so three jumps fit, and so the chain counts
            g.teleport("Player", Vec3::new(-10.0, ground, 10.0));
            g.frames(10);
            g.press("w");
            g.press("d");
            g.frames(12);
            let mut peaks = vec![];
            for _ in 0..3 {
                g.press("space");
                peaks.push(g.until_landed() - ground);
                g.release("space");
                g.frame();
            }
            assert!(peaks[0] > 1.8 && peaks[0] < 2.4, "single jump: {peaks:?}");
            assert!(peaks[1] > peaks[0] + 0.4, "double jump: {peaks:?}");
            assert!(peaks[2] > 3.7, "triple jump: {peaks:?}");
            g.release("w");
            g.finish();
        });
    }

    #[test]
    fn platformer_backflip_long_jump_and_ground_pound() {
        in_both("moves", |mut g| {
            let start = g.pos("Player");
            // backflip: crouch + jump while standing still
            g.press("shift");
            g.frames(3);
            g.press("space");
            let top = g.until_landed() - start.y;
            g.release("space");
            g.release("shift");
            assert!(top > 3.4, "backflip height {top}");

            // long jump: run, crouch + jump -> travels much further than a normal jump
            g.teleport("Player", start);
            g.frames(10);
            g.press("w");
            g.frames(40);
            let from = g.pos("Player").z;
            g.press("shift");
            g.press("space");
            g.frame();
            g.release("shift");
            g.until_landed();
            g.release("space");
            let dist = from - g.pos("Player").z;
            assert!(dist > 6.5, "long jump distance {dist}");
            g.release("w");

            // ground pound: slam down much faster than falling
            g.teleport("Player", start);
            g.frames(10);
            g.tap("space");
            g.frames(20);
            g.tap("shift");
            g.frames(18);
            let vy = g.scene.get(g.id("Player")).unwrap().physics.as_ref().unwrap().velocity.y;
            assert!(vy < -20.0 || g.grounded("Player"), "ground pound speed {vy}");
            g.until_landed();
            g.finish();
        });
    }

    #[test]
    fn platformer_cap_flies_out_and_returns() {
        let mut g = Game::new("cap");
        let cap = g.id("Cap");
        assert!(!g.scene.get(cap).unwrap().visible);
        g.tap("f");
        g.frames(12);
        assert!(g.scene.get(cap).unwrap().visible, "cap should be flying");
        let out = (g.pos("Cap") - g.pos("Player")).length();
        assert!(out > 2.0, "cap distance {out}");
        g.frames(120);
        assert!(!g.scene.get(cap).unwrap().visible, "cap should be back home");
        // and it can be thrown again
        g.tap("f");
        g.frames(5);
        assert!(g.scene.get(cap).unwrap().visible);
        g.finish();
    }

    #[test]
    fn platformer_capture_the_hopper_and_super_jump() {
        let mut g = Game::new("capture");
        // stand facing the Hopper (the player starts facing -Z)
        let hopper = g.pos("Hopper");
        g.teleport("Player", hopper + Vec3::new(0.0, 0.2, 3.5));
        g.frames(20);
        g.tap("f");
        g.frames(40);
        let player = g.id("Player");
        assert!(!g.scene.get(player).unwrap().visible, "player should be inside the Hopper");
        let base = g.pos("Hopper").y;
        g.frames(30);
        g.tap("space");
        let mut top = 0.0f32;
        for _ in 0..90 {
            g.frame();
            top = top.max(g.pos("Hopper").y - base);
        }
        assert!(top > 6.8, "hopper jump {top}");
        g.tap("e");
        g.frames(3);
        assert!(g.scene.get(player).unwrap().visible, "player should be out again");
        g.frames(120);
        g.finish();
    }

    #[test]
    fn platformer_hopper_reaches_the_tower_shard() {
        in_both("tower", |mut g| {
            let hopper = g.pos("Hopper");
            g.teleport("Player", hopper + Vec3::new(0.0, 0.2, 3.5));
            g.frames(20);
            g.tap("f");
            g.frames(40);
            // hop to the foot of the tower, then jump on top while pushing forward and right
            g.teleport("Hopper", Vec3::new(8.0, 3.7, -55.5));
            g.frames(30);
            g.press("w");
            g.tap("space");
            g.frames(70);
            g.release("w");
            g.frames(80);
            assert!(g.pos("Hopper").y > 9.5, "hopper should stand on the tower: {:?} hud {}", g.pos("Hopper"), g.rt.hud);
            // leave the Hopper next to the shard and grab it
            g.tap("e");
            g.frames(5);
            if let Some(shard) = g.scene.find_by_name("Frost Shard 2") {
                let p = g.scene.get(shard).unwrap().position;
                g.teleport("Player", p);
                g.frames(5);
            }
            assert!(g.rt.hud.contains("Shards 1/5"), "{}", g.rt.hud);
            g.finish();
        });
    }

    #[test]
    fn platformer_cap_bounce_crosses_the_big_gap() {
        in_both("gap", |mut g| {
            g.teleport("Player", Vec3::new(0.0, 3.85, -59.0));
            g.frames(20);
            // throw the cap from the edge and keep the button held so it hovers
            g.press("w");
            let mut thrown = false;
            let mut jumped = false;
            for _ in 0..400 {
                let z = g.pos("Player").z;
                if !thrown && z < -62.6 {
                    g.press("f");
                    thrown = true;
                }
                if !jumped && z < -63.6 {
                    g.press("space");
                    jumped = true;
                }
                g.frame();
                if jumped && g.grounded("Player") {
                    break;
                }
                assert!(g.pos("Player").y > -4.0, "fell into the sea at {:?}", g.pos("Player"));
            }
            let p = g.pos("Player");
            assert!(p.z < -74.5 && p.y > 3.5, "should land on Cap Isle, got {p:?}");
            g.release("f");
            g.release("w");
            g.finish();
        });
    }

    #[test]
    fn platformer_wall_jumps_climb_the_shaft() {
        in_both("walls", |mut g| {
            // between the two walls (inner faces at x = -9.5 and x = -6.5)
            g.teleport("Player", Vec3::new(-8.0, 3.85, -58.0));
            g.frames(20);
            let mut top = 0.0f32;
            let mut side = "a"; // push left first (towards Wall A at -X)
            g.press("space");
            g.frame();
            g.release("space");
            g.press(side);
            for _ in 0..600 {
                g.frame();
                let p = g.pos("Player");
                top = top.max(p.y);
                let x = p.x;
                // when touching a wall, jump off it and push towards the other one
                let touching = if side == "a" { x < -9.05 } else { x > -6.95 };
                if touching && !g.grounded("Player") {
                    g.release(side);
                    side = if side == "a" { "d" } else { "a" };
                    g.press(side);
                    g.tap("space");
                }
                if g.rt.hud.contains("Shards 1/5") {
                    break;
                }
            }
            assert!(g.rt.hud.contains("Shards 1/5"), "highest point {top}, hud: {}", g.rt.hud);
            g.finish();
        });
    }

    #[test]
    fn platformer_pickups_enemies_platforms_and_respawn() {
        in_both("misc", |mut g| {
            // coins
            let coin = g.scene.entities.iter().find(|e| e.name == "Coin").unwrap().id;
            let p = g.scene.world_matrix(coin).w_axis.truncate();
            g.teleport("Player", p);
            g.frames(3);
            assert!(g.rt.hud.contains("Coins 1"), "{}", g.rt.hud);
            assert!(g.scene.get(coin).is_none());

            // the moving platform carries the player along
            let plat = g.pos("Moving Platform");
            g.teleport("Player", plat + Vec3::new(0.0, 1.1, 0.0));
            g.frames(10);
            let place = g.pos("Player") - g.pos("Moving Platform");
            g.frames(140);
            let d = g.pos("Player") - g.pos("Moving Platform");
            assert!(d.distance(place) < 0.02 && (d.y - 1.05).abs() < 0.02, "not carried: from {place} to {d}");
            assert!((g.pos("Moving Platform").z - plat.z).abs() > 2.0, "platform did not move");

            // stomping a Spiker removes it and bounces the player; touching its side hurts
            let spikers = g.scene.entities.iter().filter(|e| e.name == "Spiker").count();
            let sp = g.pos("Spiker");
            g.teleport("Player", sp + Vec3::new(0.0, 2.2, 0.0));
            g.frames(40);
            assert_eq!(g.scene.entities.iter().filter(|e| e.name == "Spiker").count(), spikers - 1);
            assert!(g.rt.hud.contains("HP 3/3"), "{}", g.rt.hud);
            g.until_landed();
            let sp = g.pos("Spiker");
            g.teleport("Player", sp + Vec3::new(0.0, 0.25, 0.9));
            g.frames(10);
            assert!(g.rt.hud.contains("HP 2/3"), "{}", g.rt.hud);

            // checkpoint, then a fall into the sea brings the player back to it
            let cp = g.scene.entities.iter().filter(|e| e.name == "Checkpoint").nth(1).unwrap().position;
            g.teleport("Player", cp + Vec3::new(0.0, 0.9, 0.0));
            g.frames(30);
            g.teleport("Player", Vec3::new(30.0, 0.0, -30.0));
            g.frames(90);
            let back = g.pos("Player");
            assert!((back - cp).length() < 3.0, "respawned at {back:?}, checkpoint {cp:?}");

            // the bounce pad reaches the summit
            let pad = g.pos("Bounce Pad");
            g.teleport("Player", pad + Vec3::new(0.0, 1.2, 0.0));
            let mut top = 0.0f32;
            for _ in 0..120 {
                g.frame();
                top = top.max(g.pos("Player").y);
            }
            assert!(top > 12.2, "bounce pad height {top}");

            // every shard can be collected, which wins the game
            for n in 1..=5 {
                let p = g.pos(&format!("Frost Shard {n}"));
                g.teleport("Player", p);
                g.frames(3);
            }
            assert!(g.rt.hud.contains("Shards 5/5"), "{}", g.rt.hud);
            assert!(g.rt.hud.contains("Thanks for playing"), "{}", g.rt.hud);
            assert!(g.rt.audio.played > 5);
            g.finish();
        });
    }

    #[test]
    fn platformer_intro_cutscene_locks_input_and_cuts_cameras() {
        let dir = std::env::temp_dir().join(format!("cryo_platformer_{}_intro", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        let rel = crate::project::ensure_project(&dir).unwrap();
        let mut scene = Scene::from_json(&std::fs::read_to_string(dir.join(rel)).unwrap()).unwrap();
        let mut logs = vec![];
        let mut rt = Runtime::start(&mut scene, &dir, &mut logs);
        let intro_cam = scene.find_by_name("Intro Camera").unwrap();
        let main_cam = scene.find_by_name("Camera").unwrap();
        let player = scene.find_by_name("Player").unwrap();

        // during the cutscene: the intro camera is active and moving, and the player ignores keys
        let mut input = InputState::default();
        input.down.insert("w".into());
        let start = scene.get(player).unwrap().position;
        let cam0 = scene.get(intro_cam).unwrap().position;
        for _ in 0..120 {
            rt.update(&mut scene, &input, 1.0 / 60.0, &mut logs);
        }
        assert!(rt.in_cutscene(&scene));
        assert_eq!(rt.active_camera, Some(intro_cam));
        assert!((scene.get(intro_cam).unwrap().position - cam0).length() > 5.0, "camera should be flying");
        let p = scene.get(player).unwrap().position;
        assert!((p.x - start.x).abs() < 0.05 && (p.z - start.z).abs() < 0.05, "input must be locked: {p:?}");

        // it ends by itself after 7 seconds: gameplay camera, hint delivered, input back
        for _ in 0..330 {
            rt.update(&mut scene, &input, 1.0 / 60.0, &mut logs);
        }
        assert!(!rt.in_cutscene(&scene));
        assert_eq!(rt.active_camera, Some(main_cam));
        assert!(rt.hud.contains("Find the five Frost Shards"), "{}", rt.hud);
        assert!(scene.get(player).unwrap().position.z < start.z - 0.5, "the player can move again");

        let errs: Vec<_> = logs.iter().filter(|l| l.level == LogLevel::Error).map(|l| l.text.clone()).collect();
        assert!(errs.is_empty(), "{errs:?}");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn timers_clips_and_markers_stay_in_sync() {
        use crate::anim::{Action, Clip, Marker, Property};
        let dir = std::env::temp_dir().join(format!("cryo_sync_{}", std::process::id()));
        std::fs::create_dir_all(dir.join("scripts")).unwrap();
        std::fs::write(
            dir.join("scripts/T.cryo"),
            "script T {\n var log_text = \"\"\n var ticks = 0\n\
             on start() { after(0.5, \"late\", 7) \n every(0.2, \"tick\") \n anim.play(\"Slide\") }\n\
             on late(n) { log_text = log_text + \"late\" + n + \" \" }\n\
             on tick() { ticks += 1 \n if ticks == 3 { cancel(\"tick\") } }\n\
             on door(which) { log_text = log_text + \"door:\" + which + \"@\" + round(self.position.x) + \" \" }\n\
             on animation_end(name) { log_text = log_text + \"end:\" + name + \" \" }\n\
             on update(dt) { hud(log_text + \"ticks=\" + ticks + \" playing=\" + anim.playing(\"Slide\")) }\n}",
        )
        .unwrap();
        let mut scene = Scene::default_scene();
        let cube = scene.find_by_name("Cube").unwrap();
        scene.get_mut(cube).unwrap().script = Some(ScriptRef { path: "scripts/T.cryo".into(), ..Default::default() });
        let mut clip = Clip::new("Slide");
        clip.duration = 1.0;
        let track = clip.track_mut(cube, Property::Position);
        track.set_key(0.0, [0.0, 0.5, 0.0]);
        track.set_key(1.0, [10.0, 0.5, 0.0]);
        track.keys[0].ease = crate::anim::Ease::Linear;
        // the marker fires exactly when the cube is halfway
        clip.markers.push(Marker { t: 0.5, action: Action::Send { entity: cube, event: "door".into(), arg: "A".into() } });
        scene.animations.push(clip);

        let mut logs = vec![];
        let mut rt = Runtime::start(&mut scene, &dir, &mut logs);
        let input = InputState::default();
        for _ in 0..30 {
            rt.update(&mut scene, &input, 1.0 / 60.0, &mut logs);
        }
        assert!(rt.hud.contains("playing=true"), "{}", rt.hud);
        for _ in 0..60 {
            rt.update(&mut scene, &input, 1.0 / 60.0, &mut logs);
        }
        let errs: Vec<_> = logs.iter().filter(|l| l.level == LogLevel::Error).map(|l| l.text.clone()).collect();
        assert!(errs.is_empty(), "{errs:?}");
        assert!(rt.hud.contains("door:A@5 "), "marker in sync with the motion: {}", rt.hud);
        assert!(rt.hud.contains("late7 "), "{}", rt.hud);
        assert!(rt.hud.contains("end:Slide "), "{}", rt.hud);
        assert!(rt.hud.contains("ticks=3 "), "every() repeats until cancelled: {}", rt.hud);
        assert!(rt.hud.contains("playing=false"), "{}", rt.hud);
        assert!((scene.get(cube).unwrap().position.x - 10.0).abs() < 1e-3);
        std::fs::remove_dir_all(dir).ok();
    }

    fn keys(pressed: &[&str], down: &[&str]) -> InputState {
        let mut i = InputState::default();
        i.pressed = pressed.iter().map(|s| s.to_string()).collect();
        i.down = down.iter().chain(pressed).map(|s| s.to_string()).collect();
        i
    }

    fn no_errors(logs: &[LogLine]) {
        let errs: Vec<_> = logs.iter().filter(|l| l.level == LogLevel::Error).map(|l| l.text.clone()).collect();
        assert!(errs.is_empty(), "{errs:?}");
    }

    #[test]
    fn scripts_read_what_each_player_does() {
        let (dir, mut scene, _) = one_script("players", r#"script T {
            on update(dt) {
                let two = input.player(2)
                global.same = input.player(1) == input
                global.said = [two.down("space"), two.pressed("space"), input.down("space"), two.axis("horizontal"), two.mouse_dx, two.connected, input.connected]
                global.three = [input.player(3).down("space"), input.player(3).connected, input.player(3).axis("vertical")]
                global.count = [input.players, input.gamepads]
            }
            on alone() { input.players = 1 }
            on five() { input.player(5) }
        }"#);
        let mut logs = vec![];
        let mut rt = Runtime::start(&mut scene, &dir, &mut logs);
        let two = InputState { down: ["space".to_string()].into(), pressed: ["space".to_string()].into(), pad: [-0.5, 0.0, 0.0, 0.0, 0.0, 0.0], mouse_dx: 3.0, connected: true, ..Default::default() };
        let input = InputState { connected: true, gamepads: 1, others: vec![two], ..Default::default() };
        assert_eq!(rt.players(), 1);
        rt.update(&mut scene, &input, 0.016, &mut logs);
        assert_eq!(rt.players(), 3, "as many as were asked for");
        rt.update(&mut scene, &input, 0.016, &mut logs);
        let said = |rt: &Runtime, name: &str| rt.queues.globals[name].to_string();
        assert_eq!(said(&rt, "said"), "[true, true, false, -0.5, 3, true, true]");
        assert_eq!(said(&rt, "three"), "[false, false, 0]");
        assert_eq!((said(&rt, "count"), said(&rt, "same")), ("[3, 1]".into(), "true".into()));
        let id = scene.find_by_name("Cube").unwrap();
        rt.send_for_test(id, "alone", vec![]);
        rt.update(&mut scene, &input, 0.016, &mut logs);
        assert_eq!(rt.players(), 1);
        assert_eq!(errors(&logs), Vec::<String>::new());
        rt.send_for_test(id, "five", vec![]);
        rt.update(&mut scene, &input, 0.016, &mut logs);
        assert!(errors(&logs)[0].contains("no player 5"), "{:?}", errors(&logs));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn events_reach_every_script_and_globals_are_shared() {
        let dir = std::env::temp_dir().join(format!("cryo_events_{}", std::process::id()));
        std::fs::create_dir_all(dir.join("scripts")).unwrap();
        std::fs::write(
            dir.join("scripts/Boss.cryo"),
            "script Boss {\n on start() { global.alarm = 0 }\n\
             on key_down(key) { if key == \"k\" { emit(\"alarm\", 3) } }\n\
             on update(dt) { hud(\"alarm=\" + global.alarm + \" enemies=\" + len(scene.tagged(\"enemy\")) + \" none=\" + global.never_set) }\n}",
        )
        .unwrap();
        std::fs::write(
            dir.join("scripts/Guard.cryo"),
            "script Guard {\n on alarm(level) { global.alarm += level \n self.tag = \"alert\" }\n}",
        )
        .unwrap();
        let mut scene = Scene::default_scene();
        let boss = scene.find_by_name("Cube").unwrap();
        scene.get_mut(boss).unwrap().script = Some(ScriptRef { path: "scripts/Boss.cryo".into(), ..Default::default() });
        let mut guards = vec![];
        for _ in 0..2 {
            let g = scene.add_empty("Guard");
            let e = scene.get_mut(g).unwrap();
            e.tag = "enemy".into();
            e.script = Some(ScriptRef { path: "scripts/Guard.cryo".into(), ..Default::default() });
            guards.push(g);
        }
        let mut logs = vec![];
        let mut rt = Runtime::start(&mut scene, &dir, &mut logs);
        rt.update(&mut scene, &InputState::default(), 0.016, &mut logs);
        assert_eq!(rt.hud, "alarm=0 enemies=2 none=nil");
        rt.update(&mut scene, &keys(&["k"], &[]), 0.016, &mut logs);
        rt.update(&mut scene, &InputState::default(), 0.016, &mut logs);
        no_errors(&logs);
        // both guards heard it, and changed their own tag
        assert_eq!(rt.hud, "alarm=6 enemies=0 none=nil");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn touch_events_fire_once_per_contact() {
        let dir = std::env::temp_dir().join(format!("cryo_touch_{}", std::process::id()));
        std::fs::create_dir_all(dir.join("scripts")).unwrap();
        std::fs::write(
            dir.join("scripts/Zone.cryo"),
            "script Zone {\n var inside = 0\n var enters = 0\n var exits = 0\n var frames = 0\n\
             on touch_start(other) { inside += 1 \n enters += 1 }\n\
             on touch_end(other) { inside -= 1 \n exits += 1 }\n\
             on collide(other) { frames += 1 }\n\
             on update(dt) { hud(\"inside=\" + inside + \" enters=\" + enters + \" exits=\" + exits + \" many=\" + (frames > 5)) }\n}",
        )
        .unwrap();
        let mut scene = Scene::empty();
        let zone = scene.add_mesh(Shape::Cube);
        {
            let e = scene.get_mut(zone).unwrap();
            e.scale = Vec3::splat(2.0);
            let mut p = Physics::new(BodyKind::Static, ColliderShape::Box);
            p.is_trigger = true;
            e.physics = Some(p);
            e.script = Some(ScriptRef { path: "scripts/Zone.cryo".into(), ..Default::default() });
        }
        let ball = scene.add_mesh(Shape::Sphere);
        {
            let e = scene.get_mut(ball).unwrap();
            e.position = Vec3::new(-5.0, 0.0, 0.0);
            let mut p = Physics::new(BodyKind::Dynamic, ColliderShape::Sphere);
            p.use_gravity = false;
            e.physics = Some(p);
        }
        let mut logs = vec![];
        let mut rt = Runtime::start(&mut scene, &dir, &mut logs);
        let input = InputState::default();
        // the ball crosses the zone from one side to the other
        for _ in 0..200 {
            scene.get_mut(ball).unwrap().position.x += 0.05;
            rt.update(&mut scene, &input, 1.0 / 60.0, &mut logs);
        }
        no_errors(&logs);
        assert_eq!(rt.hud, "inside=0 enters=1 exits=1 many=true");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn quick_time_events_from_scripts_and_cutscenes() {
        use crate::anim::{Action, Clip, Marker, Property};
        let dir = std::env::temp_dir().join(format!("cryo_qte_{}", std::process::id()));
        std::fs::create_dir_all(dir.join("scripts")).unwrap();
        std::fs::write(
            dir.join("scripts/Hero.cryo"),
            "script Hero {\n var out = \"\"\n\
             on dodge() { qte.press(\"e\", 1.0, \"dodge\") \n time.scale = 0.2 }\n\
             on door() { qte.mash(\"space\", 3, 2.0) }\n\
             on qte_success(id) { out = out + \"ok:\" + id + \" \" \n time.scale = 1 }\n\
             on qte_fail(id) { out = out + \"fail:\" + id + \" \" \n time.scale = 1 }\n\
             on update(dt) { hud(out + \"active=\" + qte.active) }\n}",
        )
        .unwrap();
        let mut scene = Scene::default_scene();
        let cube = scene.find_by_name("Cube").unwrap();
        scene.get_mut(cube).unwrap().script = Some(ScriptRef { path: "scripts/Hero.cryo".into(), ..Default::default() });
        // a cutscene with a QTE in the middle: the clip must wait for the answer
        let mut clip = Clip::new("Escape");
        clip.duration = 1.0;
        clip.cutscene = true;
        let track = clip.track_mut(cube, Property::Position);
        track.set_key(0.0, [0.0, 0.5, 0.0]);
        track.set_key(1.0, [10.0, 0.5, 0.0]);
        track.keys[0].ease = crate::anim::Ease::Linear;
        clip.markers.push(Marker {
            t: 0.5,
            action: Action::Qte { id: "jump".into(), kind: QteKind::Press, keys: "space".into(), count: 1, hold: 1.0, seconds: 3.0 },
        });
        scene.animations.push(clip);

        let mut logs = vec![];
        let mut rt = Runtime::start(&mut scene, &dir, &mut logs);
        let idle = InputState::default();
        let step = 1.0 / 60.0;

        // 1) from a script, answered in time; the game runs in slow motion meanwhile
        rt.queues.messages.push((cube, "dodge".into(), vec![]));
        rt.update(&mut scene, &idle, step, &mut logs);
        assert!(rt.qte.is_some());
        let before = rt.time;
        for _ in 0..10 {
            rt.update(&mut scene, &idle, step, &mut logs);
        }
        assert!((rt.time - before - 10.0 * step as f64 * 0.2).abs() < 1e-4, "time.scale slows the game clock");
        assert!(rt.hud.ends_with("active=true"), "{}", rt.hud);
        rt.update(&mut scene, &keys(&["e"], &[]), step, &mut logs);
        rt.update(&mut scene, &idle, step, &mut logs);
        assert_eq!(rt.hud, "ok:dodge active=false");
        assert_eq!(rt.time_scale(), 1.0);

        // 2) mashing too slowly fails; the default name is the kind of event
        rt.queues.messages.push((cube, "door".into(), vec![]));
        rt.update(&mut scene, &idle, step, &mut logs);
        rt.update(&mut scene, &keys(&["space"], &[]), step, &mut logs);
        for _ in 0..130 {
            rt.update(&mut scene, &idle, step, &mut logs);
        }
        assert_eq!(rt.hud, "ok:dodge fail:mash active=false");

        // 3) in a cutscene: the clip freezes at the marker until the player answers
        rt.queues.anim.push(AnimCmd::Play("Escape".into()));
        for _ in 0..120 {
            rt.update(&mut scene, &idle, step, &mut logs);
        }
        let x = scene.get(cube).unwrap().position.x;
        assert!(rt.qte.is_some() && rt.in_cutscene(&scene));
        assert!((x - 5.0).abs() < 0.3, "the cutscene waits at the QTE marker, x = {x}");
        // Enter does not skip while the prompt is up
        rt.update(&mut scene, &keys(&["enter"], &[]), step, &mut logs);
        assert!(rt.in_cutscene(&scene));
        rt.update(&mut scene, &keys(&["space"], &[]), step, &mut logs);
        for _ in 0..60 {
            rt.update(&mut scene, &idle, step, &mut logs);
        }
        no_errors(&logs);
        assert!(rt.hud.contains("ok:jump "), "{}", rt.hud);
        assert!((scene.get(cube).unwrap().position.x - 10.0).abs() < 1e-3, "the clip finished after the answer");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn first_person_controller_looks_walks_and_jumps() {
        let dir = std::env::temp_dir().join(format!("cryo_fps_{}", std::process::id()));
        std::fs::create_dir_all(dir.join("scripts")).unwrap();
        std::fs::write(dir.join("scripts/FirstPerson.cryo"), crate::project::FIRST_PERSON).unwrap();
        let mut scene = Scene::default_scene();
        let old_camera = scene.main_camera().unwrap();
        let body = scene.add_empty("First Person Player");
        {
            let e = scene.get_mut(body).unwrap();
            e.position = Vec3::new(3.0, 0.95, 3.0);
            e.scale = Vec3::new(0.6, 1.8, 0.6);
            let mut p = Physics::new(BodyKind::Dynamic, ColliderShape::Box);
            p.friction = 0.0;
            e.physics = Some(p);
            e.script = Some(ScriptRef { path: "scripts/FirstPerson.cryo".into(), ..Default::default() });
        }
        let head = scene.add_camera();
        {
            let e = scene.get_mut(head).unwrap();
            e.name = "Head".into();
            e.parent = Some(body);
            e.position = Vec3::new(0.0, 0.4, 0.0);
            e.rotation = Vec3::ZERO;
        }
        let mut logs = vec![];
        let mut rt = Runtime::start(&mut scene, &dir, &mut logs);
        let step = 1.0 / 60.0;
        for _ in 0..30 {
            rt.update(&mut scene, &InputState::default(), step, &mut logs);
        }
        assert!(rt.mouse_locked(), "the controller takes the mouse");
        assert_eq!(rt.active_camera, Some(head), "and the game looks through the head, not {old_camera}");
        assert!(scene.get(body).unwrap().physics.as_ref().unwrap().grounded);

        // mouse to the right and up: the head turns, the body does not
        let mut look = InputState::default();
        look.mouse_dx = 750.0; // 750 px * 0.12 = 90 degrees to the right
        look.mouse_dy = -100.0;
        rt.update(&mut scene, &look, step, &mut logs);
        let h = scene.get(head).unwrap().rotation;
        assert!((h.y + 90.0).abs() < 1e-3 && (h.x - 12.0).abs() < 1e-3, "{h:?}");
        assert_eq!(scene.get(body).unwrap().rotation, Vec3::ZERO);

        // W now walks towards +X (where the camera looks)
        let start = scene.get(body).unwrap().position;
        for _ in 0..60 {
            rt.update(&mut scene, &keys(&[], &["w"]), step, &mut logs);
        }
        let p = scene.get(body).unwrap().position;
        assert!(p.x - start.x > 4.0 && (p.z - start.z).abs() < 0.05, "walked {:?}", p - start);

        // the same with a body turned in the editor: W goes where the camera looks
        scene.get_mut(body).unwrap().rotation = Vec3::new(0.0, 90.0, 0.0);
        let from = scene.get(body).unwrap().position;
        for _ in 0..30 {
            rt.update(&mut scene, &keys(&[], &["w"]), step, &mut logs);
        }
        let (walked, look) = (scene.get(body).unwrap().position - from, scene.world_matrix(head).transform_vector3(Vec3::NEG_Z));
        let flat = |v: Vec3| Vec3::new(v.x, 0.0, v.z).normalize();
        assert!(flat(walked).dot(flat(look)) > 0.99, "walked {walked:?}, looking at {look:?}");

        // Space jumps
        rt.update(&mut scene, &keys(&["space"], &[]), step, &mut logs);
        let mut top: f32 = 0.0;
        for _ in 0..90 {
            rt.update(&mut scene, &InputState::default(), step, &mut logs);
            top = top.max(scene.get(body).unwrap().position.y);
        }
        assert!(top - start.y > 1.0, "jump height {}", top - start.y);
        assert!((scene.get(body).unwrap().position.y - start.y).abs() < 0.05, "landed again");

        // Tab gives the mouse back
        rt.update(&mut scene, &keys(&["tab"], &[]), step, &mut logs);
        rt.update(&mut scene, &InputState::default(), step, &mut logs);
        assert!(!rt.mouse_locked());
        no_errors(&logs);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn what_is_picked_up_is_picked_up_once() {
        let dir = std::env::temp_dir().join(format!("cryo_once_{}", std::process::id()));
        std::fs::create_dir_all(dir.join("scripts")).unwrap();
        std::fs::write(dir.join("scripts/Coin.cryo"), "script Coin { on collide(other, normal) { log(\"coin\") self.destroy() } }").unwrap();
        std::fs::write(dir.join("scripts/Hand.cryo"), "script Hand { on collide(other, normal) { log(\"hand\") } }").unwrap();
        for engine in [crate::scene::PhysicsEngine::Classic, crate::scene::PhysicsEngine::Rapier] {
            let mut scene = Scene::empty();
            scene.physics_engine = engine;
            let coin = scene.add_mesh(Shape::Sphere);
            let mut p = Physics::new(BodyKind::Static, ColliderShape::Sphere);
            p.is_trigger = true;
            let e = scene.get_mut(coin).unwrap();
            e.physics = Some(p);
            e.script = Some(ScriptRef { path: "scripts/Coin.cryo".into(), ..Default::default() });
            for x in [-0.6, 0.6] {
                let id = scene.add_mesh(Shape::Sphere);
                let e = scene.get_mut(id).unwrap();
                e.position.x = x;
                e.physics = Some(Physics::new(BodyKind::Dynamic, ColliderShape::Sphere));
                e.script = Some(ScriptRef { path: "scripts/Hand.cryo".into(), ..Default::default() });
            }
            let mut logs = vec![];
            let mut rt = Runtime::start(&mut scene, &dir, &mut logs);
            rt.update(&mut scene, &InputState::default(), 1.0 / 60.0, &mut logs);
            let said = |t: &str| logs.iter().filter(|l| l.text.contains(t)).count();
            assert_eq!((said("coin"), said("hand")), (1, 1), "{engine:?}: {logs:?}");
        }
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn prefabs_spawn_with_running_scripts_and_scenes_switch() {
        let dir = std::env::temp_dir().join(format!("cryo_prefab_{}", std::process::id()));
        std::fs::create_dir_all(dir.join("scripts")).unwrap();
        std::fs::create_dir_all(dir.join("prefabs")).unwrap();
        std::fs::create_dir_all(dir.join("scenes")).unwrap();
        // the prefab: a "Coin" with a child, whose script counts its own updates
        std::fs::write(dir.join("scripts/Coin.cryo"), "script Coin {\n var n = 0\n on start() {\n self.name = \"Live Coin\"\n }\n on update(dt) {\n n += 1\n self.rotation = vec3(0, n, 0)\n }\n}").unwrap();
        let mut src = Scene::empty();
        let coin = src.add_mesh(Shape::Cylinder);
        src.get_mut(coin).unwrap().name = "Coin".into();
        src.get_mut(coin).unwrap().script = Some(ScriptRef { path: "scripts/Coin.cryo".into(), ..Default::default() });
        let glint = src.add_empty("Glint");
        src.get_mut(glint).unwrap().parent = Some(coin);
        std::fs::write(dir.join("prefabs/Coin.cryoprefab"), src.prefab_json(coin).unwrap()).unwrap();
        std::fs::write(dir.join("scenes/Two.cryoscene"), Scene::empty().to_json()).unwrap();
        std::fs::write(
            dir.join("scripts/Spawner.cryo"),
            "script Spawner {\n var c = nil\n on start() {\n c = scene.spawn_prefab(\"prefabs/Coin.cryoprefab\", vec3(3, 1, 0))\n }\n on next() {\n scene.load(\"scenes/Two.cryoscene\")\n }\n}",
        )
        .unwrap();
        let mut scene = Scene::empty();
        let spawner = scene.add_empty("Spawner");
        scene.get_mut(spawner).unwrap().script = Some(ScriptRef { path: "scripts/Spawner.cryo".into(), ..Default::default() });
        let mut logs = vec![];
        let mut rt = Runtime::start(&mut scene, &dir, &mut logs);
        let idle = InputState::default();
        for _ in 0..3 {
            rt.update(&mut scene, &idle, 0.02, &mut logs);
        }
        let errors: Vec<&str> = logs.iter().filter(|l| l.level == LogLevel::Error).map(|l| l.text.as_str()).collect();
        assert!(errors.is_empty(), "{errors:?}");
        // the copy is in the scene with its child, where it was asked, and its script runs
        let live = scene.find_by_name("Live Coin").expect("the prefab's script started");
        let e = scene.get(live).unwrap();
        assert_eq!(e.position, Vec3::new(3.0, 1.0, 0.0));
        assert!(e.rotation.y >= 1.0, "update ran");
        assert!(scene.entities.iter().any(|g| g.name == "Glint" && g.parent == Some(live)));
        // a level change is asked for, once
        rt.send_for_test(spawner, "next", vec![]);
        rt.update(&mut scene, &idle, 0.02, &mut logs);
        assert_eq!(rt.take_scene_request().as_deref(), Some("scenes/Two.cryoscene"));
        assert_eq!(rt.take_scene_request(), None);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn scripts_open_menus_and_read_the_players_options() {
        let dir = std::env::temp_dir().join(format!("cryo_menuopt_{}", std::process::id()));
        std::fs::create_dir_all(dir.join("scripts")).unwrap();
        std::fs::write(
            dir.join("scripts/Boss.cryo"),
            "script Boss {\n on start() {\n self.position = vec3(option(\"hp\", 5), 0, 0)\n if option(\"hard\", false) { self.name = \"Hard\" } else { self.name = \"Soft\" }\n }\n on died() {\n menu.open(\"gameover\")\n }\n on hide() {\n if menu.is_open { menu.close() }\n }\n on option_changed(id, v) {\n self.rotation = vec3(v, 0, 0)\n }\n}",
        )
        .unwrap();
        let mut scene = Scene::empty();
        let boss = scene.add_empty("Boss");
        scene.get_mut(boss).unwrap().script = Some(ScriptRef { path: "scripts/Boss.cryo".into(), ..Default::default() });
        let mut logs = vec![];
        let mut opts = std::collections::BTreeMap::new();
        opts.insert("hard".to_string(), Value::Bool(true));
        let mut rt = Runtime::start_with(&mut scene, &dir, opts, &mut logs);
        let idle = InputState::default();
        rt.update(&mut scene, &idle, 0.02, &mut logs);
        let errors: Vec<&str> = logs.iter().filter(|l| l.level == LogLevel::Error).map(|l| l.text.as_str()).collect();
        assert!(errors.is_empty(), "{errors:?}");
        let e = scene.get(boss).unwrap();
        // an option nobody set gives the fallback; one the player set gives theirs
        assert_eq!(e.position.x, 5.0);
        assert_eq!(e.name, "Hard");
        rt.send_for_test(boss, "died", vec![]);
        rt.update(&mut scene, &idle, 0.02, &mut logs);
        assert_eq!(rt.take_menu_request().as_deref(), Some("gameover"));
        assert_eq!(rt.take_menu_request(), None);
        rt.set_menu_open(true);
        rt.send_for_test(boss, "hide", vec![]);
        rt.update(&mut scene, &idle, 0.02, &mut logs);
        assert_eq!(rt.take_menu_request().as_deref(), Some(""));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn scripts_leave_marks_on_what_a_ray_finds() {
        let dir = std::env::temp_dir().join(format!("cryo_marks_{}", std::process::id()));
        std::fs::create_dir_all(dir.join("scripts")).unwrap();
        image::RgbaImage::from_pixel(8, 8, image::Rgba([0, 255, 0, 255])).save(dir.join("sign.png")).unwrap();
        std::fs::write(
            dir.join("scripts/Gun.cryo"),
            "script Gun {
                on start() {
                    let hit = scene.raycast(vec3(0, 1, 5), vec3(0, 0, -1), 50)
                    fx.mark(\"hole\", hit)
                    fx.mark(\"sign.png\", hit, 0.5, 2, vec3(1, 0, 0), 90)
                    fx.mark(\"blood\", {point: vec3(3, 0, 0), normal: vec3(0, 1, 0)}, nil, nil, nil, 0)
                    // up there, there is nothing
                    fx.mark(\"hole\", scene.raycast(vec3(0, 50, 0), vec3(0, 1, 0), 10))
                    hud(\"\" + hit.direction)
                }
                on wash() { fx.clear_marks() }
                on wrong(what) { fx.mark(what, {point: vec3(), normal: vec3(0, 1, 0)}) }
                on paint() { self.color = vec3(0, 1, 0)\n hud(\"\" + self.color) }
            }",
        )
        .unwrap();
        let mut scene = Scene::empty();
        let wall = scene.add_mesh(Shape::Cube);
        scene.get_mut(wall).unwrap().scale = Vec3::new(4.0, 4.0, 0.2);
        scene.get_mut(wall).unwrap().physics = Some(Physics::new(BodyKind::Static, ColliderShape::Box));
        // (an object that is only a decal has a colour too)
        let gun = scene.add_empty("Gun");
        let e = scene.get_mut(gun).unwrap();
        e.decal = Some(Decal::default());
        e.script = Some(crate::scene::ScriptRef { path: "scripts/Gun.cryo".into(), ..Default::default() });
        let mut logs = vec![];
        let mut rt = Runtime::start(&mut scene, &dir, &mut logs);
        let mut assets = crate::assets::Assets::new(dir.clone());
        let idle = InputState::default();
        let told = |logs: &[LogLine]| logs.iter().filter(|l| l.level == LogLevel::Error).map(|l| l.text.clone()).collect::<Vec<_>>();
        assert_eq!((told(&logs), rt.hud.as_str()), (vec![], "(0, 0, -1)"));
        let marks = rt.marks.painted(&scene, &mut assets);
        assert_eq!(marks.iter().map(|m| m.look.picture.as_str()).collect::<Vec<_>>(), ["hole", "sign.png", "blood"]);
        let (hole, sign, blood) = (&marks[0], &marks[1], &marks[2]);
        assert!((hole.place.w_axis.truncate() - Vec3::new(0.0, 1.0, 0.1)).length() < 1e-4, "{}", hole.place);
        assert!(hole.relief.is_some() && sign.relief.is_none() && sign.picture.as_ref().unwrap().rgba[1] == 255);
        assert_eq!(sign.look.color, [1.0, 0.0, 0.0]);
        // half a metre wide, with its top to the left
        assert!((sign.place.y_axis.truncate() - Vec3::NEG_X * 0.5).length() < 1e-4, "{}", sign.place);
        assert!(blood.look.color[0] > blood.look.color[1] * 5.0 && blood.place.z_axis.y > 0.0);
        for _ in 0..70 {
            rt.update(&mut scene, &idle, 1.0 / 30.0, &mut logs);
        }
        assert_eq!(rt.marks.painted(&scene, &mut assets).len(), 2, "the sign was to stay for 2 seconds");
        rt.send_for_test(gun, "paint", vec![]);
        rt.send_for_test(gun, "wash", vec![]);
        rt.update(&mut scene, &idle, 1.0 / 30.0, &mut logs);
        assert!(rt.marks.painted(&scene, &mut assets).is_empty());
        assert_eq!((rt.hud.as_str(), scene.get(gun).unwrap().decal.as_ref().unwrap().color), ("(0, 1, 0)", [0.0, 1.0, 0.0]));
        assert_eq!(told(&logs), Vec::<String>::new());
        rt.send_for_test(gun, "wrong", vec![Value::text("hoel")]);
        rt.update(&mut scene, &idle, 1.0 / 30.0, &mut logs);
        assert!(told(&logs)[0].contains("`hoel`") && told(&logs)[0].contains("scorch"), "{:?}", told(&logs));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn emitters_run_while_playing_and_scripts_play_and_stop_effects() {
        let dir = std::env::temp_dir().join(format!("cryo_fxrt_{}", std::process::id()));
        std::fs::create_dir_all(dir.join("scripts")).unwrap();
        std::fs::create_dir_all(dir.join("effects")).unwrap();
        std::fs::write(dir.join("effects/puff.cryofx"), serde_json::to_string(&crate::fx::effect("smoke").unwrap()).unwrap()).unwrap();
        std::fs::write(
            dir.join("scripts/Fire.cryo"),
            "script Fire {\n var was = false\n on start() {\n was = self.emitting\n fx.play(\"sparks\", vec3(5, 1, 0), 0.3)\n fx.play(\"effects/puff.cryofx\", vec3(-5, 0, 0))\n }\n on douse() {\n self.emitting = false\n hud(\"was \" + was + \" now \" + self.emitting)\n }\n}",
        )
        .unwrap();
        let mut scene = Scene::empty();
        let fire = scene.add_empty("Fire");
        {
            let e = scene.get_mut(fire).unwrap();
            e.emitter = crate::fx::effect("campfire");
            e.script = Some(ScriptRef { path: "scripts/Fire.cryo".into(), ..Default::default() });
        }
        let mut logs = vec![];
        let mut rt = Runtime::start(&mut scene, &dir, &mut logs);
        let idle = InputState::default();
        for _ in 0..30 {
            rt.update(&mut scene, &idle, 1.0 / 30.0, &mut logs);
        }
        let errors: Vec<&str> = logs.iter().filter(|l| l.level == LogLevel::Error).map(|l| l.text.as_str()).collect();
        assert!(errors.is_empty(), "{errors:?}");
        // the campfire burns, lights its surroundings, and the two played effects showed up
        assert!(rt.fx.list.iter().filter(|p| p.pos.x.abs() < 1.0).count() > 20, "campfire particles");
        assert_eq!(rt.fx.lights.len(), 1);
        assert!(rt.fx.list.iter().any(|p| p.pos.x < -3.0), "the smoke effect from the file");
        // doused by a script: no more light, the flames die out
        rt.send_for_test(fire, "douse", vec![]);
        for _ in 0..60 {
            rt.update(&mut scene, &idle, 1.0 / 30.0, &mut logs);
        }
        assert_eq!(rt.hud, "was true now false");
        assert!(rt.fx.lights.is_empty());
        assert_eq!(rt.fx.list.iter().filter(|p| p.pos.x.abs() < 1.0 && p.glow).count(), 0);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn a_skipped_cutscene_is_not_heard_any_more() {
        let (dir, mut scene, _) = one_script("skipped", "script T {\n var heard = \"\"\n on hint(text) { heard += text }\n on update(dt) { hud(heard) }\n}");
        std::fs::create_dir_all(dir.join("sounds")).unwrap();
        std::fs::write(dir.join("sounds/tone.wav"), crate::audio::synth_wav(5.0, |t| (t * 2800.0).sin() * 0.5)).unwrap();
        let mut clip = crate::anim::Clip::new("Intro");
        (clip.duration, clip.cutscene, clip.autoplay) = (10.0, true, true);
        let sound = Action::Sound { file: "sounds/tone.wav".into(), volume: 1.0, channel: Default::default(), on: None };
        for (t, action) in [
            (0.0, sound.clone()),
            (0.1, Action::Subtitle { text: "Once upon a time".into(), seconds: 9.0 }),
            (5.0, sound),
            (6.0, Action::Subtitle { text: "The end".into(), seconds: 3.0 }),
            (7.0, Action::Broadcast { event: "hint".into(), arg: "run!".into() }),
        ] {
            clip.markers.push(crate::anim::Marker { t, action });
        }
        scene.animations = vec![clip];
        let (mut logs, mut input) = (vec![], InputState::default());
        let mut rt = Runtime::start(&mut scene, &dir, &mut logs);
        let (audio, mut out) = Audio::with_mixer(dir.clone());
        rt.audio = audio;
        let mut loud = |frames: usize| ((0..frames * 2).map(|_| out.next().unwrap_or(0.0).powi(2)).sum::<f32>() / frames as f32).sqrt() > 0.1;
        for _ in 0..10 {
            rt.update(&mut scene, &input, 0.05, &mut logs);
        }
        assert!(rt.in_cutscene(&scene) && rt.subtitle() == Some("Once upon a time") && rt.audio.played == 1 && loud(4410));
        input.pressed.insert("enter".into());
        rt.update(&mut scene, &input, 0.05, &mut logs);
        input.pressed.clear();
        rt.update(&mut scene, &input, 0.05, &mut logs);
        loud(4410);
        assert!(!rt.in_cutscene(&scene) && rt.subtitle().is_none() && rt.audio.played == 1 && !loud(4410), "{:?} {}", rt.subtitle(), rt.audio.played);
        assert_eq!(rt.hud, "run!", "what the rest of it does to the game still happens");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn video_cutscenes_pause_the_game_and_subtitles_and_fades_show() {
        let dir = std::env::temp_dir().join(format!("cryo_film_{}", std::process::id()));
        std::fs::create_dir_all(dir.join("scripts")).unwrap();
        let frame = |c: [u8; 3]| {
            let mut out = std::io::Cursor::new(vec![]);
            image::RgbImage::from_pixel(16, 8, image::Rgb(c)).write_to(&mut out, image::ImageFormat::Jpeg).unwrap();
            out.into_inner()
        };
        // half a second of film: 5 frames at 10 a second
        let frames: Vec<Vec<u8>> = (0..5).map(|i| frame([i * 50, 0, 0])).collect();
        crate::video::write(&dir.join("videos/intro.cryovid"), 10.0, 16, 8, &frames, None).unwrap();
        std::fs::write(
            dir.join("scripts/T.cryo"),
            "script T {\n var n = 0\n var ended = \"\"\n on start() {\n video.play(\"videos/intro.cryovid\")\n subtitle(\"Long ago...\", 5)\n fade(1, 0)\n }\n\
             on update(dt) {\n n += 1\n hud(n + \" \" + ended + \" \" + video.playing)\n }\n\
             on video_end(file) {\n ended = file\n fade(0, 0.2)\n }\n\
             on again() {\n video.play(\"videos/intro.cryovid\")\n }\n on missing() {\n video.play(\"videos/none.cryovid\")\n }\n}",
        )
        .unwrap();
        let mut scene = Scene::default_scene();
        let cube = scene.find_by_name("Cube").unwrap();
        scene.get_mut(cube).unwrap().script = Some(ScriptRef { path: "scripts/T.cryo".into(), ..Default::default() });
        let mut logs = vec![];
        let mut rt = Runtime::start(&mut scene, &dir, &mut logs);
        let idle = InputState::default();
        let y0 = scene.get(cube).unwrap().position;
        // while the film plays, scripts and physics wait and the frames advance in real time
        for _ in 0..12 {
            rt.update(&mut scene, &idle, 0.02, &mut logs);
        }
        let (film, index) = rt.film_frame().expect("the film is on screen");
        assert_eq!((film.file.as_str(), index), ("videos/intro.cryovid", 2));
        assert_eq!(rt.hud, "", "no update ran yet");
        assert_eq!(scene.get(cube).unwrap().position, y0);
        assert_eq!(rt.subtitle(), Some("Long ago..."));
        assert_eq!(rt.fade, 1.0);
        // it ends by itself after half a second; the script hears about it and fades back in
        for _ in 0..16 {
            rt.update(&mut scene, &idle, 0.02, &mut logs);
        }
        assert!(rt.film.is_none());
        assert!(rt.hud.ends_with("videos/intro.cryovid false"), "{}", rt.hud);
        for _ in 0..12 {
            rt.update(&mut scene, &idle, 0.02, &mut logs);
        }
        assert_eq!(rt.fade, 0.0);
        // played again, Enter skips it at once
        rt.send_for_test(cube, "again", vec![]);
        rt.update(&mut scene, &idle, 0.02, &mut logs);
        rt.update(&mut scene, &idle, 0.02, &mut logs);
        assert!(rt.film.is_some());
        let mut enter = InputState::default();
        enter.pressed.insert("enter".into());
        rt.update(&mut scene, &enter, 0.02, &mut logs);
        assert!(rt.film.is_none());
        // a missing file is an error in the console, and the game goes on
        assert!(logs.iter().all(|l| l.level != LogLevel::Error), "{:?}", logs.iter().map(|l| &l.text).collect::<Vec<_>>());
        rt.send_for_test(cube, "missing", vec![]);
        rt.update(&mut scene, &idle, 0.02, &mut logs);
        rt.update(&mut scene, &idle, 0.02, &mut logs);
        assert!(rt.film.is_none());
        assert!(logs.iter().any(|l| l.level == LogLevel::Error && l.text.contains("none.cryovid")));
        // the same from the Timeline
        rt.run_action(&scene, &Action::Video { file: "videos/intro.cryovid".into() }, None, &mut logs);
        rt.run_action(&scene, &Action::Subtitle { text: "Now".into(), seconds: 1.0 }, None, &mut logs);
        rt.update(&mut scene, &idle, 0.02, &mut logs);
        assert!(rt.film.is_some() && rt.subtitle() == Some("Now"));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn saves_effects_sound_and_paths_from_scripts() {
        let dir = std::env::temp_dir().join(format!("cryo_newapi_{}", std::process::id()));
        std::fs::create_dir_all(dir.join("scripts")).unwrap();
        std::fs::write(
            dir.join("scripts/T.cryo"),
            "script T {\n on start() {\n\
             save.set(\"level\", 3)\n save.set(\"spot\", vec3(1, 2, 3))\n save.set(\"bag\", { keys: [\"red\"], gold: 12 })\n\
             fx.burst(vec3(0, 1, 0), \"sparks\", 20)\n fx.burst(vec3(0, 1, 0), \"smoke\", 5, vec3(1, 0, 0), vec3(0, 1, 0))\n\
             let p = scene.path(vec3(0, 0.9, 6), vec3(0, 0.9, -6))\n\
             hud(save.get(\"level\", 0) + \" \" + save.get(\"spot\", nil).y + \" \" + save.get(\"bag\", nil).keys[0] + \" \" + save.get(\"none\", \"default\") + \" \" + len(p))\n }\n}",
        )
        .unwrap();
        let mut scene = Scene::default_scene();
        let cube = scene.find_by_name("Cube").unwrap();
        scene.get_mut(cube).unwrap().script = Some(ScriptRef { path: "scripts/T.cryo".into(), ..Default::default() });
        // a wall between the two ends of the path
        let wall = scene.add_mesh(Shape::Cube);
        {
            let e = scene.get_mut(wall).unwrap();
            e.position = Vec3::new(0.0, 1.5, 0.0);
            e.scale = Vec3::new(10.0, 3.0, 1.0);
            e.physics = Some(Physics::new(BodyKind::Static, ColliderShape::Box));
        }
        let save_file = dir.join("save.json");
        std::fs::remove_file(&save_file).ok();
        let mut logs = vec![];
        let mut rt = Runtime::start(&mut scene, &dir, &mut logs);
        // the real runtime keeps saves in the user's folder; here they go to a temporary file
        rt.saves = Saves::open(Some(save_file.clone()));
        rt.queues.messages.push((cube, "start".into(), vec![]));
        rt.update(&mut scene, &InputState::default(), 0.016, &mut logs);
        let errs: Vec<_> = logs.iter().filter(|l| l.level == LogLevel::Error).map(|l| l.text.clone()).collect();
        assert!(errs.is_empty(), "{errs:?}");
        let parts: Vec<&str> = rt.hud.split(' ').collect();
        assert_eq!(&parts[..4], ["3", "2", "red", "default"], "{}", rt.hud);
        assert!(parts[4].parse::<usize>().unwrap() >= 2, "the path bends round the wall: {}", rt.hud);
        assert!(rt.fx.list.len() >= 50, "two bursts, from start and from the message");
        // the file survives the session
        let again = Saves::open(Some(save_file.clone()));
        assert_eq!(again.data.get("level"), Some(&serde_json::json!(3.0)));
        for _ in 0..300 {
            rt.update(&mut scene, &InputState::default(), 1.0 / 60.0, &mut logs);
        }
        assert!(rt.fx.list.is_empty(), "particles end");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn new_physics_queries_impulses_layers_and_touch_end_safety() {
        let dir = std::env::temp_dir().join(format!("cryo_phys_api_{}", std::process::id()));
        std::fs::create_dir_all(dir.join("scripts")).unwrap();
        std::fs::write(
            dir.join("scripts/Probe.cryo"),
            r#"script Probe {
                var ended = 0
                on start() {
                    self.layer = 2
                    audio.volume = 0.4
                    let hits = scene.raycast_all(vec3(0, 1, 0), vec3(1, 0, 0), 25, self)
                    let ov = scene.overlap_sphere(vec3(4, 1, 0), 1.5, self)
                    self.add_impulse(vec3(0, 12, 0))
                    hud(f"hits={len(hits)} ov={len(ov)} layer={self.layer}")
                }
                on touch_start(other) {
                    other.destroy()
                }
                on touch_end(other) {
                    ended += 1
                }
            }"#,
        )
        .unwrap();

        let mut scene = Scene::empty();
        scene.physics_engine = crate::scene::PhysicsEngine::Rapier;
        let probe = scene.add_mesh(Shape::Sphere);
        {
            let e = scene.get_mut(probe).unwrap();
            e.position = Vec3::new(0.0, 1.0, 0.0);
            let mut p = Physics::new(BodyKind::Dynamic, ColliderShape::Sphere);
            p.use_gravity = false;
            e.physics = Some(p);
            e.script = Some(ScriptRef { path: "scripts/Probe.cryo".into(), ..Default::default() });
        }
        // A trigger sitting right on the probe so `touch` destroys it on frame 1 and frame 2 tests `touch_end` safety
        let pickup = scene.add_mesh(Shape::Sphere);
        {
            let e = scene.get_mut(pickup).unwrap();
            e.position = Vec3::new(0.0, 1.0, 0.0);
            let mut p = Physics::new(BodyKind::Static, ColliderShape::Sphere);
            p.is_trigger = true;
            e.physics = Some(p);
        }
        // Two solid targets along +X
        for x in [4.0, 10.0] {
            let t = scene.add_mesh(Shape::Cube);
            let e = scene.get_mut(t).unwrap();
            e.position = Vec3::new(x, 1.0, 0.0);
            e.physics = Some(Physics::new(BodyKind::Static, ColliderShape::Box));
        }

        let mut logs = vec![];
        let mut rt = Runtime::start(&mut scene, &dir, &mut logs);
        rt.update(&mut scene, &InputState::default(), 1.0 / 60.0, &mut logs);
        rt.update(&mut scene, &InputState::default(), 1.0 / 60.0, &mut logs);
        let errs: Vec<_> = logs.iter().filter(|l| l.level == LogLevel::Error).map(|l| l.text.clone()).collect();
        assert!(errs.is_empty(), "unexpected runtime errors: {errs:?}");
        assert_eq!(rt.hud, "hits=2 ov=1 layer=2");
        assert!(scene.get(pickup).is_none(), "pickup was destroyed on touch");
        assert!(
            scene.get(probe).unwrap().physics.as_ref().unwrap().velocity.y > 5.0,
            "impulse should launch probe upward"
        );
        std::fs::remove_dir_all(dir).ok();
    }

    /// A project with one script on the default scene's cube.
    fn one_script(tag: &str, src: &str) -> (std::path::PathBuf, Scene, u64) {
        let dir = std::env::temp_dir().join(format!("cryo_{tag}_{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        std::fs::create_dir_all(dir.join("scripts")).unwrap();
        std::fs::create_dir_all(dir.join("prefabs")).unwrap();
        std::fs::write(dir.join("scripts/T.cryo"), src).unwrap();
        let mut scene = Scene::default_scene();
        let cube = scene.find_by_name("Cube").unwrap();
        scene.get_mut(cube).unwrap().script = Some(ScriptRef { path: "scripts/T.cryo".into(), ..Default::default() });
        (dir, scene, cube)
    }

    fn errors(logs: &[LogLine]) -> Vec<String> {
        logs.iter().filter(|l| l.level == LogLevel::Error).map(|l| l.text.clone()).collect()
    }

    /// What the engine gains in a new version does not take the names of the scripts that exist:
    /// a script's own fields, functions and events win over functions and objects of the engine.
    #[test]
    fn the_names_of_a_script_win_over_the_ones_of_the_engine() {
        let src = r#"script T {
            var time = "my time"
            var language = 3
            fn translate(x: num) -> num { return x * 2 }
            fn choose(a: num, b: num) -> num { return a + b }
            fn log_all(fx: num) { log(time, language, translate(4), choose(1, 2), fx) }
            on start() {
                let scene = "my scene"
                for input in ["my input"] { log(scene, input) }
                log_all(7)
            }
        }"#;
        let (dir, mut scene, _) = one_script("own_names", src);
        let script = cryo_lang::parse(src).unwrap();
        assert!(crate::api::mistakes(&script).is_empty());
        let mut logs = vec![];
        let _rt = Runtime::start(&mut scene, &dir, &mut logs);
        let said: Vec<&str> = logs.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(said, ["[T] my scene my input", "[T] my time 3 8 3 7"]);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The cube of `one_script` becomes a skeleton that walks, with a body of its size, on a floor.
    fn a_walker(dir: &Path, scene: &mut Scene, cube: u64, engine: crate::scene::PhysicsEngine) {
        let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("template/ashen");
        for f in std::fs::read_dir(from).unwrap().flatten().filter(|f| ["skeleton", "tex_"].iter().any(|n| f.file_name().to_string_lossy().starts_with(n))) {
            std::fs::copy(f.path(), dir.join(f.file_name())).unwrap();
        }
        (scene.physics_engine, scene.gravity) = (engine, -9.81);
        let floor = scene.add_mesh(Shape::Cube);
        let e = scene.get_mut(floor).unwrap();
        (e.position, e.scale) = (Vec3::new(0.0, -0.5, 0.0), Vec3::new(40.0, 1.0, 40.0));
        e.physics = Some(Physics::new(BodyKind::Static, ColliderShape::Box));
        let e = scene.get_mut(cube).unwrap();
        e.position = Vec3::new(0.0, 0.02, 0.0);
        let mut body = Physics::new(BodyKind::Dynamic, ColliderShape::Box);
        body.character = true;
        e.physics = Some(body);
        let m = e.mesh.as_mut().unwrap();
        (m.model, m.animation) = (Some("skeleton.gltf".into()), "Walk".into());
        m.model_bounds = Some(([0.0, 0.9, 0.0], [0.4, 0.9, 0.4]));
    }

    #[test]
    fn scripts_let_a_model_fall_like_a_rag_doll_and_get_it_up() {
        use crate::scene::PhysicsEngine;
        for engine in [PhysicsEngine::Rapier, PhysicsEngine::Classic] {
            let (dir, mut scene, cube) = one_script(
                &format!("ragdoll_{engine:?}"),
                "script T {\n var n = 0\n var fell = false\n\
                 on update(dt) {\n n += 1\n self.velocity = vec3(0, self.velocity.y, 0)\n\
                 if n >= 20 and n < 25 { fell = self.ragdoll(true, vec3(0, 1, 1)) }\n\
                 if n == 200 { self.ragdoll(false) }\n\
                 hud(str(fell)) }\n}",
            );
            a_walker(&dir, &mut scene, cube, engine);
            let (mut logs, input) = (vec![], InputState::default());
            let mut rt = Runtime::start(&mut scene, &dir, &mut logs);
            let mut frames = |scene: &mut Scene, n: usize, logs: &mut Vec<LogLine>| {
                (0..n).for_each(|_| rt.update(scene, &input, 1.0 / 60.0, logs));
                rt.hud.clone()
            };
            frames(&mut scene, 60, &mut logs);
            let time = |scene: &Scene| scene.get(cube).unwrap().mesh.as_ref().unwrap().anim.time;
            let clip = time(&scene);
            let hud = frames(&mut scene, 60, &mut logs);
            let e = scene.get(cube).unwrap();
            let (limp, fallen) = (e.mesh.as_ref().unwrap().anim.limp.is_some(), e.physics.as_ref().unwrap().fallen);
            let notes = logs.iter().filter(|l| l.level == LogLevel::Warn && l.text.contains("Rapier")).count();
            if engine == PhysicsEngine::Rapier {
                assert!(hud == "true" && limp && fallen && notes == 0);
                assert!(e.position.z > 0.8, "thrown five times: {}", e.position);
                assert_eq!(time(&scene), clip, "its clip waits");
                frames(&mut scene, 120, &mut logs);
                let e = scene.get(cube).unwrap();
                assert!(e.mesh.as_ref().unwrap().anim.limp.is_none() && !e.physics.as_ref().unwrap().fallen);
                assert!(e.physics.as_ref().unwrap().grounded && time(&scene) > clip, "up again, it walks");
                // and it stands when the game changes to the classic physics while it lies
                scene.get_mut(cube).unwrap().mesh.as_mut().unwrap().play_animation("Idle", false);
                let project = dir.clone();
                let mut world = crate::physics_rapier::RapierWorld::default();
                assert!(world.fall(&mut scene, cube, &project, Vec3::ZERO));
                world.leave(&mut scene);
                let e = scene.get(cube).unwrap();
                assert!(e.mesh.as_ref().unwrap().anim.limp.is_none() && !e.physics.as_ref().unwrap().fallen);
            } else {
                assert!(hud == "false" && !limp && !fallen && time(&scene) > clip);
                assert_eq!(notes, 1, "says what is missing, once: {:?}", logs.iter().map(|l| &l.text).collect::<Vec<_>>());
            }
            assert_eq!(errors(&logs), Vec::<String>::new());
            std::fs::remove_dir_all(dir).ok();
        }
        // on an object without a model, the error says what it needs
        let (dir, mut scene, cube) = one_script("ragdoll_none", "script T {\n on start() { self.ragdoll(true) }\n}");
        scene.get_mut(cube).unwrap().mesh.as_mut().unwrap().model = None;
        let mut logs = vec![];
        Runtime::start(&mut scene, &dir, &mut logs).update(&mut scene, &InputState::default(), 0.05, &mut logs);
        assert!(errors(&logs).iter().any(|e| e.contains(&needs_rig("ragdoll"))), "{:?}", errors(&logs));
        std::fs::remove_dir_all(dir).ok();
    }

    /// The object of `one_script` becomes the puppet of "+ Create".
    fn a_face(dir: &Path, scene: &mut Scene, id: u64) {
        std::fs::write(dir.join("face.gltf"), crate::puppet::model()).unwrap();
        let m = scene.get_mut(id).unwrap().mesh.as_mut().unwrap();
        (m.model, m.animation) = (Some("face.gltf".into()), "Idle".into());
    }

    #[test]
    fn scripts_move_the_morphs_of_a_model() {
        let (dir, mut scene, cube) = one_script(
            "morphs",
            "script T {\n var n = 0\n var seen = []\n\
             on start() {\n self.set_morph(\"smile\", 1)\n self.set_morph(\"Open\", 0.8, 0.5) }\n\
             on update(dt) {\n n += 1\n\
             if n == 15 { self.set_morph(\"Smile\", nil) }\n\
             hud(str(len(self.morphs())) + \" \" + self.morphs()[0] + \" \" + round(self.morph(\"Open\") * 100) + \" \" + self.morph(\"Smile\")) }\n}",
        );
        a_face(&dir, &mut scene, cube);
        let (mut logs, input) = (vec![], InputState::default());
        let mut rt = Runtime::start(&mut scene, &dir, &mut logs);
        let mut frames = |scene: &mut Scene, n: usize, logs: &mut Vec<LogLine>| {
            (0..n).for_each(|_| rt.update(scene, &input, 0.05, logs));
            rt.hud.clone()
        };
        assert_eq!(frames(&mut scene, 1, &mut logs), "8 Open 0 1", "a name that is not written quite like it is found too");
        assert_eq!(frames(&mut scene, 5, &mut logs), "8 Open 40 1", "half of the time, half of the way");
        assert_eq!(frames(&mut scene, 8, &mut logs), "8 Open 80 1");
        assert_eq!(frames(&mut scene, 1, &mut logs), "8 Open 80 0", "the clip has no smile");
        // the clip that plays goes on blinking
        let blinks = (0..60).any(|_| {
            frames(&mut scene, 1, &mut logs);
            let sk = crate::skel::of_file(&dir.join("face.gltf")).unwrap();
            crate::pose::morphs(&sk, scene.get(cube).unwrap().mesh.as_ref().unwrap())[5] > 0.4
        });
        assert!(blinks);
        assert_eq!(errors(&logs), Vec::<String>::new());
        std::fs::remove_dir_all(dir).ok();

        // what there is not, says what there is
        for (call, model, wanted) in [
            ("self.set_morph(\"Smlie\", 1)", true, "the model has no morph `Smlie` (did you mean `Smile`?). It has \"Open\", \"Wide\", \"Round\""),
            ("self.morph(\"Smile\")", false, "this object has no model with morphs"),
            ("self.set_morph(\"Smile\", \"much\")", true, "`set_morph` expects (name: text, weight: num|nil, seconds?: num), not (text, text)"),
        ] {
            let (dir, mut scene, cube) = one_script("morphs_wrong", &format!("script T {{\n on start() {{ {call} }}\n}}"));
            if model {
                a_face(&dir, &mut scene, cube);
            }
            let mut logs = vec![];
            Runtime::start(&mut scene, &dir, &mut logs).update(&mut scene, &InputState::default(), 0.05, &mut logs);
            assert!(errors(&logs).iter().any(|e| e.contains(wanted)), "{call}: {:?}", errors(&logs));
            std::fs::remove_dir_all(dir).ok();
        }
    }

    #[test]
    fn the_example_face_speaks_when_the_player_comes_near() {
        let (dir, mut scene, cube) = one_script("face_speech", crate::project::TALKING_FACE);
        a_face(&dir, &mut scene, cube);
        std::fs::create_dir_all(dir.join("sounds")).unwrap();
        std::fs::write(dir.join("sounds/Speech.wav"), crate::puppet::speech().wav()).unwrap();
        scene.animations.push(crate::puppet::speaking("Speech", cube, "sounds/Speech.wav"));
        let player = scene.add_empty("Someone");
        let e = scene.get_mut(player).unwrap();
        (e.tag, e.position) = ("player".into(), Vec3::new(3.0, 0.0, -20.0));
        let (mut logs, input) = (vec![], InputState::default());
        let mut rt = Runtime::start(&mut scene, &dir, &mut logs);
        let sk = crate::skel::of_file(&dir.join("face.gltf")).unwrap();
        let open = |scene: &Scene| crate::pose::morphs(&sk, scene.get(cube).unwrap().mesh.as_ref().unwrap())[0];
        for _ in 0..40 {
            rt.update(&mut scene, &input, 0.05, &mut logs);
            assert!(open(&scene) == 0.0 && rt.playing.is_empty(), "too far to say anything");
        }
        assert!(scene.get(cube).unwrap().mesh.as_ref().unwrap().anim.look.is_some(), "but it looks");
        scene.get_mut(player).unwrap().position.z = -6.0;
        let (mut most, mut subtitles) = (0.0f32, vec![]);
        let length = scene.animations.last().unwrap().duration;
        for _ in 0..(length / 0.05) as usize + 20 {
            rt.update(&mut scene, &input, 0.05, &mut logs);
            most = most.max(open(&scene));
            if let Some(line) = rt.subtitle().map(String::from).filter(|line| subtitles.last() != Some(line)) {
                subtitles.push(line);
            }
        }
        assert!(most > 0.8 && subtitles.len() == 3 && rt.audio.played == 1, "{most} {subtitles:?} {}", rt.audio.played);
        assert!(rt.playing.is_empty() && scene.get(cube).unwrap().mesh.as_ref().unwrap().morphs.is_empty(), "the clips have it again");
        assert_eq!(errors(&logs), Vec::<String>::new());
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn impulses_throw_characters_too() {
        use crate::scene::PhysicsEngine;
        // how high an impulse of 6 takes it: for Rapier someone tall weighs 0.7 and one as wide as tall
        // 0.79 (their volume), and the classic physics knows no weight
        for (engine, tall, most) in [(PhysicsEngine::Rapier, 1.8, 3.7), (PhysicsEngine::Rapier, 1.0, 2.98), (PhysicsEngine::Classic, 1.8, 1.83)] {
            let (dir, mut scene, cube) = one_script(
                &format!("impulse_{engine:?}_{tall}"),
                "script T {\n var n = 0\n on update(dt) {\n n += 1\n if n == 20 { self.add_impulse(vec3(4, 6, 0)) } }\n}",
            );
            a_walker(&dir, &mut scene, cube, engine);
            if tall < 1.5 {
                scene.get_mut(cube).unwrap().mesh.as_mut().unwrap().model_bounds = Some(([0.0, 0.5, 0.0], [0.5; 3]));
            }
            let mut logs = vec![];
            let mut rt = Runtime::start(&mut scene, &dir, &mut logs);
            let mut high = 0f32;
            for _ in 0..80 {
                rt.update(&mut scene, &InputState::default(), 1.0 / 60.0, &mut logs);
                high = high.max(scene.get(cube).unwrap().position.y);
            }
            assert_eq!(errors(&logs), Vec::<String>::new());
            let far = scene.get(cube).unwrap().position.x;
            assert!((high - most).abs() < 0.15 && (3.0..6.0).contains(&far), "{engine:?} {tall}: {high} m up, {far} m away");
            std::fs::remove_dir_all(dir).ok();
        }
    }

    #[test]
    fn prefabs_start_before_they_hear_anything_and_know_the_time() {
        let (dir, mut scene, _) = one_script(
            "spawn_order",
            "script T {\n var t = 0\n on update(dt) {\n t += dt\n if t > 0.5 and t < 0.55 {\n\
             let b = scene.spawn_prefab(\"prefabs/B.cryoprefab\", vec3(0, 5, 0))\n b.send(\"aim\", 7)\n } } }",
        );
        std::fs::write(
            dir.join("scripts/B.cryo"),
            "script B {\n var born = -1\n var log = \"\"\n var made = time.total\n\
             on start() { born = time.total \n log += \"start \" }\n\
             on aim(n) { log += \"aim\" + n \n hud(log + \" \" + (made > 0.4)) } }",
        )
        .unwrap();
        let mut p = Scene::empty();
        let b = p.add_empty("B");
        p.get_mut(b).unwrap().script = Some(ScriptRef { path: "scripts/B.cryo".into(), ..Default::default() });
        std::fs::write(dir.join("prefabs/B.cryoprefab"), p.prefab_json(b).unwrap()).unwrap();
        let mut logs = vec![];
        let mut rt = Runtime::start(&mut scene, &dir, &mut logs);
        for _ in 0..14 {
            rt.update(&mut scene, &InputState::default(), 0.05, &mut logs);
        }
        assert_eq!(errors(&logs), Vec::<String>::new());
        assert_eq!(rt.hud, "start aim7 true");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn long_conversations_go_on_in_the_next_frame_and_endless_ones_are_cut() {
        let (dir, mut scene, _) = one_script(
            "talk",
            "script T {\n on start() { self.send(\"count\", 20) }\n\
             on count(n) { if n > 0 { self.send(\"count\", n - 1) } else { hud(\"done\") } }\n\
             on boom() { self.send(\"boom\") \n self.send(\"boom\") \n self.send(\"boom\") \n self.send(\"boom\") } }",
        );
        let mut logs = vec![];
        let mut rt = Runtime::start(&mut scene, &dir, &mut logs);
        for _ in 0..4 {
            rt.update(&mut scene, &InputState::default(), 0.05, &mut logs);
        }
        assert_eq!(rt.hud, "done", "no message is lost");
        rt.emit("boom", vec![]);
        for _ in 0..4 {
            rt.update(&mut scene, &InputState::default(), 0.05, &mut logs);
        }
        assert!(errors(&logs).iter().any(|e| e.contains("without end")), "{logs:?}");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn distances_and_look_at_work_for_entities_inside_others() {
        let (dir, mut scene, cube) = one_script(
            "nested_look",
            "script T {\n on start() {\n let g = scene.find(\"Goal\")\n self.look_at(vec3(10, 1, -10))\n hud(self.distance_to(g)) } }",
        );
        let holder = scene.add_empty("Holder");
        {
            let h = scene.get_mut(holder).unwrap();
            h.position = Vec3::new(10.0, 1.0, 0.0);
            h.rotation = Vec3::new(0.0, 90.0, 0.0);
            let c = scene.get_mut(cube).unwrap();
            c.parent = Some(holder);
            c.position = Vec3::ZERO;
            let goal = scene.add_empty("Goal");
            scene.get_mut(goal).unwrap().position = Vec3::new(10.0, 1.0, -6.0);
        }
        let mut logs = vec![];
        let rt = Runtime::start(&mut scene, &dir, &mut logs);
        assert_eq!(errors(&logs), Vec::<String>::new());
        assert_eq!(rt.hud, "6");
        let f = scene.world_matrix(cube).transform_vector3(Vec3::NEG_Z);
        assert!((f - Vec3::NEG_Z).length() < 1e-3, "looks along the world's -Z: {f}");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn bad_numbers_and_endless_lists_are_errors_not_disasters() {
        for (line, says) in [
            ("let z = 0\n self.position = vec3(sqrt(-1), 0, 0)", ""),
            ("var l = [1]\n l.push(l)\n save.set(\"l\", l)", "too deep"),
        ] {
            let (dir, mut scene, cube) = one_script("bad_numbers", &format!("script T {{\n on start() {{\n {line}\n }} }}"));
            let mut logs = vec![];
            let mut rt = Runtime::start(&mut scene, &dir, &mut logs);
            rt.update(&mut scene, &InputState::default(), 0.05, &mut logs);
            assert!(scene.get(cube).unwrap().position.is_finite());
            assert!(errors(&logs).iter().any(|e| e.contains(says)), "{line}: {logs:?}");
            std::fs::remove_dir_all(dir).ok();
        }
    }

    #[test]
    fn a_damaged_save_file_is_kept_aside() {
        let dir = std::env::temp_dir().join(format!("cryo_badsave_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("save.json");
        std::fs::write(&file, "{ \"gold\": 12, ").unwrap();
        let s = Saves::open(Some(file.clone()));
        assert!(s.data.is_empty());
        s.write().unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("save.json.broken")).unwrap(), "{ \"gold\": 12, ");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn a_stopped_game_touches_nothing_new() {
        for engine in [crate::scene::PhysicsEngine::Classic, crate::scene::PhysicsEngine::Rapier] {
            let (dir, mut scene, cube) = one_script(
                "frozen",
                "script T {\n var n = 0\n var ends = 0\n on collide(o, k) { n += 1 }\n on touch_end(o) { ends += 1 }\n\
                 on key_down(k) { if k == \"space\" { time.scale = 0 } }\n on update(dt) { hud(n + \" \" + ends) } }",
            );
            scene.physics_engine = engine;
            {
                let e = scene.get_mut(cube).unwrap();
                e.position = Vec3::new(0.0, 0.5, 0.0);
                e.physics = Some(Physics::new(BodyKind::Dynamic, ColliderShape::Box));
            }
            let mut logs = vec![];
            let mut rt = Runtime::start(&mut scene, &dir, &mut logs);
            for _ in 0..30 {
                rt.update(&mut scene, &InputState::default(), 1.0 / 60.0, &mut logs);
            }
            rt.update(&mut scene, &keys(&["space"], &[]), 1.0 / 60.0, &mut logs);
            rt.update(&mut scene, &InputState::default(), 1.0 / 60.0, &mut logs);
            let frozen = rt.hud.clone();
            assert!(!frozen.starts_with("0 "), "it stands on the ground: {frozen}");
            for _ in 0..30 {
                rt.update(&mut scene, &InputState::default(), 1.0 / 60.0, &mut logs);
            }
            assert_eq!(rt.hud, frozen, "{engine:?}");
            assert_eq!(errors(&logs), Vec::<String>::new());
            std::fs::remove_dir_all(dir).ok();
        }
    }
}
