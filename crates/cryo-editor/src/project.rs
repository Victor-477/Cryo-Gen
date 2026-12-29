//! Project on disk: folders, example scene and file utilities.

use crate::scene::*;
use glam::Vec3;
use std::path::{Path, PathBuf};

pub const SCENE_EXT: &str = "cryoscene";
pub const SCRIPT_EXT: &str = "cryo";
pub const FIRST_PERSON: &str = include_str!("../template/scripts/FirstPerson.cryo");
/// What the example says, in Portuguese (File > Texts and languages).
const TEXTS: &str = include_str!("../template/frostpeak_texts.csv");
pub const TALKING_FACE: &str = include_str!("../template/scripts/TalkingFace.cryo");
pub const NEW_SCRIPT: &str = include_str!("../template/NewScript.cryo");

const TEMPLATE_SCRIPTS: &[(&str, &str)] = &[
    ("Player.cryo", include_str!("../template/scripts/Player.cryo")),
    ("Cap.cryo", include_str!("../template/scripts/Cap.cryo")),
    ("OrbitCamera.cryo", include_str!("../template/scripts/OrbitCamera.cryo")),
    ("Coin.cryo", include_str!("../template/scripts/Coin.cryo")),
    ("Shard.cryo", include_str!("../template/scripts/Shard.cryo")),
    ("Checkpoint.cryo", include_str!("../template/scripts/Checkpoint.cryo")),
    ("MovingPlatform.cryo", include_str!("../template/scripts/MovingPlatform.cryo")),
    ("BouncePad.cryo", include_str!("../template/scripts/BouncePad.cryo")),
    ("Spinner.cryo", include_str!("../template/scripts/Spinner.cryo")),
    ("Spiker.cryo", include_str!("../template/scripts/Spiker.cryo")),
    ("Hopper.cryo", include_str!("../template/scripts/Hopper.cryo")),
    ("HintZone.cryo", include_str!("../template/scripts/HintZone.cryo")),
    ("FollowCamera.cryo", include_str!("../template/scripts/FollowCamera.cryo")),
    ("FreeCamera.cryo", include_str!("../template/scripts/FreeCamera.cryo")),
    ("FirstPerson.cryo", FIRST_PERSON),
];

/// Example model (an 8-faced crystal) to demonstrate .obj import.
const CRYSTAL_OBJ: &str = "# Cryo Engine example crystal\n\
v 0 1 0\nv 0 -1 0\nv 0.5 0 0\nv 0 0 0.5\nv -0.5 0 0\nv 0 0 -0.5\n\
f 1 4 3\nf 1 5 4\nf 1 6 5\nf 1 3 6\nf 2 3 4\nf 2 4 5\nf 2 5 6\nf 2 6 3\n";

/// Makes sure the project folder exists. If it is empty, creates the example game; if it has
/// files but no scene (a folder chosen by mistake, a repository just begun), only a blank scene.
/// Returns the (relative) path of the scene to open.
pub fn ensure_project(dir: &Path) -> Result<String, String> {
    let err = |e: std::io::Error| tr!("could not prepare the project at {}: {e}", "não foi possível preparar o projeto em {}: {e}", dir.display());
    let used = std::fs::read_dir(dir)
        .map(|d| d.flatten().any(|e| !e.file_name().to_string_lossy().starts_with('.') && (e.path().is_file() || !list_all_empty(&e.path()))))
        .unwrap_or(false);
    std::fs::create_dir_all(dir.join("scripts")).map_err(err)?;
    std::fs::create_dir_all(dir.join("scenes")).map_err(err)?;

    if let Some(first) = ProjectFile::load(dir).first_scene(dir) {
        return Ok(first);
    }
    if used {
        let rel = format!("scenes/Main.{SCENE_EXT}");
        std::fs::write(dir.join(&rel), crate::scene::Scene::default_scene().to_json()).map_err(err)?;
        invalidate_file_cache();
        return Ok(rel);
    }
    for (name, src) in TEMPLATE_SCRIPTS {
        let p = dir.join("scripts").join(name);
        if !p.exists() {
            std::fs::write(p, src).map_err(err)?;
        }
    }
    // example assets: synthesised sounds, checker texture and an .obj model
    use crate::audio::synth_wav;
    use std::f32::consts::TAU;
    for sub in ["sounds", "textures", "models"] {
        std::fs::create_dir_all(dir.join(sub)).map_err(err)?;
    }
    let tone = |f: f32, t: f32| (t * f * TAU).sin();
    let sweep = |f0: f32, f1: f32, len: f32, t: f32| (TAU * (f0 * t + (f1 - f0) * t * t / (2.0 * len))).sin();
    let sounds: [(&str, Vec<u8>); 10] = [
        ("coin", synth_wav(0.35, |t| tone(if t < 0.08 { 988.0 } else { 1319.0 }, t) * (-t * 9.0).exp() * 0.6)),
        ("jump", synth_wav(0.18, |t| sweep(300.0, 900.0, 0.18, t) * (1.0 - t / 0.18) * 0.5)),
        ("throw", synth_wav(0.16, |t| sweep(900.0, 350.0, 0.16, t) * (1.0 - t / 0.16) * 0.4)),
        ("bounce", synth_wav(0.3, |t| sweep(220.0, 880.0, 0.3, t) * (-t * 6.0).exp() * 0.6)),
        ("stomp", synth_wav(0.2, |t| sweep(400.0, 90.0, 0.2, t) * (-t * 10.0).exp() * 0.7)),
        ("pound", synth_wav(0.3, |t| sweep(160.0, 40.0, 0.3, t) * (-t * 8.0).exp() * 0.9)),
        ("hurt", synth_wav(0.3, |t| (tone(180.0, t) + tone(187.0, t)) * (-t * 7.0).exp() * 0.4)),
        ("capture", synth_wav(0.45, |t| tone(440.0 + 660.0 * (t * 6.0).floor().min(2.0), t) * (-t * 4.0).exp() * 0.5)),
        (
            "shard",
            synth_wav(0.9, |t| {
                let notes = [523.0, 659.0, 784.0, 1047.0];
                let i = ((t / 0.12) as usize).min(3);
                tone(notes[i], t) * (-(t - i as f32 * 0.12).max(0.0) * 3.0).exp() * 0.5
            }),
        ),
        ("checkpoint", synth_wav(0.4, |t| tone(if t < 0.15 { 660.0 } else { 880.0 }, t) * (-t * 5.0).exp() * 0.5)),
    ];
    for (name, wav) in sounds {
        std::fs::write(dir.join(format!("sounds/{name}.wav")), wav).map_err(err)?;
    }
    let checker = image::RgbaImage::from_fn(256, 256, |x, y| {
        let on = ((x / 32) + (y / 32)) % 2 == 0;
        let v = if on { 240 } else { 205 };
        image::Rgba([v, v, v, 255])
    });
    checker.save(dir.join("textures/checker.png")).map_err(|e| tr!("example texture: {e}", "textura do exemplo: {e}"))?;
    std::fs::write(dir.join("models/crystal.obj"), CRYSTAL_OBJ).map_err(err)?;
    std::fs::write(dir.join(crate::texts::FILE), TEXTS).map_err(err)?;

    let rel = "scenes/Platformer.cryoscene".to_string();
    std::fs::write(dir.join(&rel), template_scene().to_json()).map_err(err)?;
    invalidate_file_cache();
    Ok(rel)
}

/// A folder with nothing in it, or only empty folders.
fn list_all_empty(dir: &Path) -> bool {
    std::fs::read_dir(dir).map(|d| d.flatten().all(|e| e.path().is_dir() && list_all_empty(&e.path()))).unwrap_or(false)
}

struct FileCacheEntry {
    at: std::time::Instant,
    files: Vec<(String, String)>, // (ext, relative path)
}

fn file_cache() -> &'static std::sync::Mutex<std::collections::HashMap<PathBuf, FileCacheEntry>> {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<PathBuf, FileCacheEntry>>> = std::sync::OnceLock::new();
    CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

/// Clears the short-lived directory listing cache used by [`list_files`].
pub fn invalidate_file_cache() {
    if let Ok(mut g) = file_cache().lock() {
        g.clear();
    }
}

/// Lists (recursively) the files with the given extension, relative to the project.
/// Walks each directory at most once every 300 ms and serves all extension queries from that snapshot.
pub fn list_files(dir: &Path, ext: &str) -> Vec<String> {
    fn walk_all(base: &Path, dir: &Path, out: &mut Vec<(String, String)>, depth: usize) {
        if depth > 6 {
            return;
        }
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        for entry in rd.flatten() {
            let p = entry.path();
            if p.is_dir() {
                walk_all(base, &p, out, depth + 1);
            } else if let Some(e) = p.extension().and_then(|e| e.to_str()) {
                if let Ok(rel) = p.strip_prefix(base) {
                    out.push((e.to_string(), rel.to_string_lossy().replace('\\', "/")));
                }
            }
        }
    }
    const TTL: std::time::Duration = std::time::Duration::from_millis(300);
    let now = std::time::Instant::now();
    let key = dir.to_path_buf();
    let snapshot: Vec<(String, String)> = {
        let mut guard = file_cache().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = guard.get(&key) {
            if now.duration_since(entry.at) < TTL {
                entry.files.clone()
            } else {
                let mut files = vec![];
                walk_all(dir, dir, &mut files, 0);
                if !files.is_empty() {
                    guard.insert(key, FileCacheEntry { at: now, files: files.clone() });
                } else {
                    guard.remove(&key);
                }
                files
            }
        } else {
            let mut files = vec![];
            walk_all(dir, dir, &mut files, 0);
            if !files.is_empty() {
                if guard.len() > 32 {
                    guard.clear();
                }
                guard.insert(key, FileCacheEntry { at: now, files: files.clone() });
            }
            files
        }
    };
    let mut out: Vec<String> = snapshot.into_iter().filter_map(|(e, rel)| e.eq_ignore_ascii_case(ext).then_some(rel)).collect();
    out.sort();
    out
}

pub struct DirEntry {
    pub name: String,
    pub rel: String,
    pub is_dir: bool,
}

pub fn list_dir(project: &Path, rel: &str) -> Vec<DirEntry> {
    let mut out = vec![];
    let Ok(rd) = std::fs::read_dir(project.join(rel)) else { return out };
    for entry in rd.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        let child = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
        out.push(DirEntry { name, rel: child, is_dir: entry.path().is_dir() });
    }
    out.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then(a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    out
}

/// Turns any text into a valid identifier for a script name.
pub fn script_ident(name: &str) -> String {
    let mut out = String::new();
    let mut upper = true;
    for c in name.chars() {
        if c.is_alphanumeric() {
            if upper {
                out.extend(c.to_uppercase());
            } else {
                out.push(c);
            }
            upper = false;
        } else {
            upper = true;
        }
    }
    if out.is_empty() || out.chars().next().unwrap().is_numeric() {
        out.insert_str(0, "Script");
    }
    out
}

/// Creates a new script (never overwriting) and returns its relative path.
pub fn create_script(project: &Path, base: &str) -> Result<String, String> {
    let ident = script_ident(base);
    let mut name = ident.clone();
    let mut i = 2;
    let path = loop {
        let p: PathBuf = project.join("scripts").join(format!("{name}.{SCRIPT_EXT}"));
        if !p.exists() {
            break p;
        }
        name = format!("{ident}{i}");
        i += 1;
    };
    std::fs::create_dir_all(project.join("scripts")).map_err(|e| e.to_string())?;
    std::fs::write(&path, NEW_SCRIPT.replace("NAME", &name)).map_err(|e| e.to_string())?;
    Ok(format!("scripts/{name}.{SCRIPT_EXT}"))
}

/// Example game: "Frostpeak Isles", a 3D platformer.
///
/// Five Frost Shards are spread over a chain of floating islands. Each stretch teaches one
/// move: jumping, moving platforms, enemies, capturing a Hopper, wall jumps, the cap bounce
/// and bounce pads. All gameplay lives in the `.cryo` scripts; this function only places things.
pub fn template_scene() -> Scene {
    let mut s = Scene::empty();
    s.physics_engine = crate::scene::PhysicsEngine::Rapier;
    s.gravity = -24.0;
    s.ambient = [0.42, 0.46, 0.55];
    s.sky_top = [0.20, 0.42, 0.78];
    s.sky_horizon = [0.78, 0.88, 0.97];

    fn script(path: &str) -> Option<ScriptRef> {
        Some(ScriptRef { path: format!("scripts/{path}.cryo"), ..Default::default() })
    }
    fn script_with(path: &str, props: &[(&str, PropValue)]) -> Option<ScriptRef> {
        let mut r = ScriptRef { path: format!("scripts/{path}.cryo"), ..Default::default() };
        for (k, v) in props {
            r.props.insert(k.to_string(), v.clone());
        }
        Some(r)
    }
    /// A mesh entity; returns its id.
    fn mesh(s: &mut Scene, name: &str, shape: Shape, pos: Vec3, scale: Vec3, color: [f32; 3]) -> u64 {
        let id = s.add_mesh(shape);
        let e = s.get_mut(id).unwrap();
        e.name = name.into();
        e.position = pos;
        e.scale = scale;
        e.mesh.as_mut().unwrap().color = color;
        id
    }
    /// A static, solid box.
    fn block(s: &mut Scene, name: &str, pos: Vec3, scale: Vec3, color: [f32; 3]) -> u64 {
        let id = mesh(s, name, Shape::Cube, pos, scale, color);
        s.get_mut(id).unwrap().physics = Some(Physics::new(BodyKind::Static, ColliderShape::Box));
        id
    }
    fn child(s: &mut Scene, parent: u64, id: u64) -> u64 {
        s.get_mut(id).unwrap().parent = Some(parent);
        id
    }
    fn trigger(kind: BodyKind, shape: ColliderShape) -> Option<Physics> {
        let mut p = Physics::new(kind, shape);
        p.is_trigger = true;
        p.use_gravity = false;
        Some(p)
    }
    let v = Vec3::new;
    let grass = [0.42, 0.72, 0.45];
    let stone = [0.62, 0.64, 0.70];
    let wood = [0.72, 0.55, 0.38];
    let snow = [0.92, 0.95, 1.0];

    // ---------------------------------------------------------------- camera and lights
    let cam = s.add_camera();
    {
        let e = s.get_mut(cam).unwrap();
        e.position = v(0.0, 5.0, 13.0);
        e.rotation = v(-18.0, 0.0, 0.0);
        e.camera.as_mut().unwrap().fov = 62.0;
        e.script = script("OrbitCamera");
    }
    let sun = s.add_light(LightKind::Directional);
    {
        let e = s.get_mut(sun).unwrap();
        e.name = "Sun".into();
        e.position = v(10.0, 20.0, 10.0);
        e.rotation = v(-52.0, 40.0, 0.0);
        e.light.as_mut().unwrap().intensity = 1.15;
    }

    // ---------------------------------------------------------------- the hero
    // Root: collider + script, no mesh. `KipModel` cancels the root's scale and turns to face
    // the movement direction, so the collider box itself never rotates.
    let player = s.add_empty("Player");
    {
        let e = s.get_mut(player).unwrap();
        e.position = v(0.0, 0.85, 4.0);
        e.scale = v(0.8, 1.6, 0.8);
        let mut p = Physics::new(BodyKind::Dynamic, ColliderShape::Box);
        p.friction = 0.0;
        p.character = true;
        e.physics = Some(p);
        e.script = script("Player");
    }
    let model = s.add_empty("KipModel");
    child(&mut s, player, model);
    s.get_mut(model).unwrap().scale = v(1.25, 0.625, 1.25);
    let blue = [0.22, 0.55, 0.98];
    let red = [0.92, 0.22, 0.25];
    let id = mesh(&mut s, "KipBody", Shape::Capsule, v(0.0, -0.25, 0.0), v(0.72, 0.55, 0.72), blue);
    child(&mut s, model, id);
    let id = mesh(&mut s, "KipHead", Shape::Sphere, v(0.0, 0.42, 0.0), Vec3::splat(0.62), [1.0, 0.86, 0.72]);
    child(&mut s, model, id);
    for x in [-0.13, 0.13] {
        let id = mesh(&mut s, "KipEye", Shape::Sphere, v(x, 0.47, -0.27), Vec3::splat(0.11), [0.08, 0.08, 0.1]);
        child(&mut s, model, id);
    }
    let hat = s.add_empty("KipHat");
    child(&mut s, model, hat);
    s.get_mut(hat).unwrap().position = v(0.0, 0.70, 0.0);
    let id = mesh(&mut s, "HatBrim", Shape::Cylinder, v(0.0, 0.0, 0.0), v(0.80, 0.06, 0.80), red);
    child(&mut s, hat, id);
    let id = mesh(&mut s, "HatTop", Shape::Cylinder, v(0.0, 0.15, 0.0), v(0.50, 0.28, 0.50), red);
    child(&mut s, hat, id);

    // The thrown cap is a separate entity (hidden while Kip wears his hat).
    let cap = s.add_empty("Cap");
    {
        let e = s.get_mut(cap).unwrap();
        e.position = v(0.0, -50.0, 0.0);
        e.scale = v(1.4, 0.7, 1.4);
        e.physics = trigger(BodyKind::Dynamic, ColliderShape::Sphere);
        e.script = script("Cap");
    }
    let id = mesh(&mut s, "CapBrim", Shape::Cylinder, v(0.0, 0.0, 0.0), v(0.64, 0.1, 0.64), red);
    child(&mut s, cap, id);
    let id = mesh(&mut s, "CapTop", Shape::Cylinder, v(0.0, 0.25, 0.0), v(0.4, 0.45, 0.4), red);
    child(&mut s, cap, id);

    // ---------------------------------------------------------------- reusable pieces
    let coin = |s: &mut Scene, parent: u64, pos: Vec3| {
        let id = mesh(s, "Coin", Shape::Cylinder, pos, v(0.6, 0.07, 0.6), [1.0, 0.82, 0.18]);
        let e = s.get_mut(id).unwrap();
        e.parent = Some(parent);
        e.rotation = v(90.0, 0.0, 0.0);
        e.mesh.as_mut().unwrap().shininess = 1.0;
        e.physics = trigger(BodyKind::Static, ColliderShape::Sphere);
        e.script = script("Coin");
    };
    let shard = |s: &mut Scene, n: usize, pos: Vec3| {
        let id = mesh(s, &format!("Frost Shard {n}"), Shape::Cube, pos, Vec3::splat(0.9), [0.45, 0.95, 1.0]);
        let e = s.get_mut(id).unwrap();
        let m = e.mesh.as_mut().unwrap();
        m.model = Some("models/crystal.obj".into());
        m.model_bounds = Some(([0.0; 3], [0.5, 1.0, 0.5]));
        m.shininess = 1.0;
        e.physics = trigger(BodyKind::Static, ColliderShape::Sphere);
        e.script = script("Shard");
        // a soft glow so shards can be spotted from far away
        let l = s.add_light(LightKind::Point);
        let e = s.get_mut(l).unwrap();
        e.name = "Glow".into();
        e.parent = Some(id);
        e.position = Vec3::ZERO;
        let light = e.light.as_mut().unwrap();
        light.color = [0.4, 0.9, 1.0];
        light.intensity = 2.0;
        light.range = 6.0;
    };
    let checkpoint = |s: &mut Scene, pos: Vec3| {
        // a flat pad the player walks over; it turns green once activated
        let id = mesh(s, "Checkpoint", Shape::Cylinder, pos + v(0.0, 0.06, 0.0), v(2.4, 0.12, 2.4), [0.95, 0.35, 0.35]);
        let e = s.get_mut(id).unwrap();
        e.physics = trigger(BodyKind::Static, ColliderShape::Box);
        e.script = script("Checkpoint");
        let pole = mesh(s, "Pole", Shape::Cylinder, v(0.4, 10.0, 0.4), v(0.05, 20.0, 0.05), [0.9, 0.9, 0.95]);
        s.get_mut(pole).unwrap().parent = Some(id);
        let flag = mesh(s, "Flag", Shape::Cube, v(0.26, 17.0, 0.4), v(0.26, 5.0, 0.02), [0.3, 0.7, 1.0]);
        s.get_mut(flag).unwrap().parent = Some(id);
    };
    let hint = |s: &mut Scene, pos: Vec3, size: Vec3, text: &str| {
        let id = s.add_empty("Hint");
        let e = s.get_mut(id).unwrap();
        e.position = pos;
        e.scale = size;
        e.physics = trigger(BodyKind::Static, ColliderShape::Box);
        e.script = script_with("HintZone", &[("message", PropValue::Text(text.into()))]);
    };
    let tree = |s: &mut Scene, parent: u64, pos: Vec3, h: f32| {
        let t = mesh(s, "Trunk", Shape::Cylinder, pos + v(0.0, h * 0.2, 0.0), v(0.35, h * 0.4, 0.35), [0.45, 0.32, 0.22]);
        s.get_mut(t).unwrap().parent = Some(parent);
        let c = mesh(s, "Pine", Shape::Cone, pos + v(0.0, h * 0.7, 0.0), v(1.6, h * 0.8, 1.6), [0.20, 0.52, 0.36]);
        s.get_mut(c).unwrap().parent = Some(parent);
    };

    let coins = s.add_empty("Coins");
    let scenery = s.add_empty("Scenery");

    // sea far below (falling into it sends Kip back to the last checkpoint)
    let sea = mesh(&mut s, "Sea", Shape::Plane, v(0.0, -7.0, -45.0), v(500.0, 1.0, 500.0), [0.16, 0.42, 0.72]);
    {
        let m = s.get_mut(sea).unwrap().mesh.as_mut().unwrap();
        m.shininess = 1.0;
        m.cast_shadow = false;
    }

    // ---------------------------------------------------------------- 1. Start Isle
    let g = block(&mut s, "Start Isle", v(0.0, -1.0, 0.0), v(22.0, 2.0, 22.0), grass);
    s.get_mut(g).unwrap().mesh.as_mut().unwrap().texture = Some("textures/checker.png".into());
    checkpoint(&mut s, v(3.0, 0.0, 6.0));
    for i in 0..5 {
        coin(&mut s, coins, v(0.0, 0.8, 1.0 - i as f32 * 2.0));
    }
    tree(&mut s, scenery, v(8.0, 0.0, 7.0), 3.5);
    tree(&mut s, scenery, v(-8.5, 0.0, 8.0), 4.5);
    tree(&mut s, scenery, v(9.0, 0.0, -7.0), 3.0);
    // a step and a tall pillar: reach the top with a backflip or a triple jump
    block(&mut s, "Step", v(-7.0, 0.8, -2.5), v(3.0, 1.6, 3.0), stone);
    block(&mut s, "Pillar", v(-7.0, 1.75, -6.5), v(3.0, 3.5, 3.0), stone);
    shard(&mut s, 1, v(-7.0, 4.9, -6.5));
    hint(
        &mut s,
        v(-7.0, 1.0, 0.5),
        v(5.0, 2.0, 3.0),
        "Shift + Space: backflip.  Three jumps in a row while running: triple jump.",
    );
    hint(
        &mut s,
        v(0.0, 1.0, -9.0),
        v(8.0, 2.0, 3.0),
        "Shift + Space while running: long jump.  Shift in the air: ground pound.",
    );

    // ---------------------------------------------------------------- 2. stepping stones
    block(&mut s, "Stone 1", v(0.0, 0.5, -15.5), v(4.0, 1.0, 4.0), wood);
    block(&mut s, "Stone 2", v(3.5, 1.5, -21.0), v(4.0, 1.0, 4.0), wood);
    block(&mut s, "Stone 3", v(0.0, 2.5, -26.5), v(4.0, 1.0, 4.0), wood);
    coin(&mut s, coins, v(0.0, 1.8, -15.5));
    coin(&mut s, coins, v(3.5, 2.8, -21.0));
    coin(&mut s, coins, v(0.0, 3.8, -26.5));

    // ---------------------------------------------------------------- 3. moving platform
    let p = block(&mut s, "Moving Platform", v(0.0, 2.75, -32.0), v(4.0, 0.5, 4.0), [0.95, 0.75, 0.30]);
    s.get_mut(p).unwrap().script = script("MovingPlatform");
    for i in 0..3 {
        coin(&mut s, coins, v(0.0, 4.6, -34.0 - i as f32 * 2.5));
    }

    // ---------------------------------------------------------------- 4. Mid Isle
    let g = block(&mut s, "Mid Isle", v(0.0, 1.5, -54.0), v(24.0, 3.0, 20.0), grass);
    s.get_mut(g).unwrap().mesh.as_mut().unwrap().texture = Some("textures/checker.png".into());
    checkpoint(&mut s, v(-2.5, 3.0, -46.0));
    tree(&mut s, scenery, v(10.5, 3.0, -46.0), 4.0);
    tree(&mut s, scenery, v(-10.5, 3.0, -62.5), 3.5);
    for x in [-3.0, 3.0] {
        let id = mesh(&mut s, "Spiker", Shape::Sphere, v(x, 3.6, -50.0 - x), Vec3::splat(1.1), [0.75, 0.25, 0.55]);
        let e = s.get_mut(id).unwrap();
        let mut p = Physics::new(BodyKind::Dynamic, ColliderShape::Box);
        p.friction = 0.0;
        p.character = true;
        e.physics = Some(p);
        e.script = script("Spiker");
        let spike = mesh(&mut s, "Spike", Shape::Cone, v(0.0, 0.55, 0.0), v(0.5, 0.5, 0.5), [0.95, 0.9, 0.95]);
        child(&mut s, id, spike);
    }
    hint(
        &mut s,
        v(0.0, 4.0, -47.0),
        v(10.0, 2.0, 2.0),
        "Spikers: jump on their heads or hit them with your cap (F).",
    );
    // the Hopper and the tower only it can jump onto
    let hopper = mesh(&mut s, "Hopper", Shape::Sphere, v(5.0, 3.7, -53.0), v(1.3, 1.2, 1.3), [0.45, 0.85, 0.5]);
    {
        let e = s.get_mut(hopper).unwrap();
        let mut p = Physics::new(BodyKind::Dynamic, ColliderShape::Box);
        p.friction = 1.0;
        p.character = true;
        e.physics = Some(p);
        e.script = script("Hopper");
    }
    for x in [-0.2, 0.2] {
        let eye = mesh(&mut s, "HopperEye", Shape::Sphere, v(x, 0.25, -0.42), Vec3::splat(0.16), [0.05, 0.05, 0.08]);
        child(&mut s, hopper, eye);
    }
    block(&mut s, "Tower", v(8.0, 6.25, -60.0), v(6.0, 6.5, 6.0), stone);
    shard(&mut s, 2, v(8.0, 10.9, -60.0));
    hint(
        &mut s,
        v(5.0, 4.0, -53.0),
        v(7.0, 2.0, 5.0),
        "Throw your cap (F) at the Hopper to capture it. Its jump reaches the tower!",
    );
    // wall-jump shaft
    block(&mut s, "Wall A", v(-10.0, 8.0, -58.0), v(1.0, 10.0, 5.0), stone);
    block(&mut s, "Wall B", v(-6.0, 8.0, -58.0), v(1.0, 10.0, 5.0), stone);
    for i in 0..3 {
        coin(&mut s, coins, v(-8.0, 5.0 + i as f32 * 1.6, -58.0));
    }
    shard(&mut s, 3, v(-8.0, 10.5, -58.0));
    hint(
        &mut s,
        v(-8.0, 4.0, -54.0),
        v(4.0, 2.0, 2.5),
        "Jump against a wall, then press Space again to wall-jump. Climb between the walls!",
    );

    // ---------------------------------------------------------------- 5. cap gap
    hint(
        &mut s,
        v(0.0, 4.0, -62.5),
        v(8.0, 2.0, 2.5),
        "Too far to jump: throw the cap, keep F held, then jump onto it to bounce across.",
    );
    for i in 0..4 {
        let t = i as f32;
        coin(&mut s, coins, v(0.0, 4.2 + (1.5 - (t - 1.5).abs()) * 0.6, -66.0 - t * 2.2));
    }
    let g = block(&mut s, "Cap Isle", v(0.0, 1.5, -80.5), v(14.0, 3.0, 13.0), snow);
    s.get_mut(g).unwrap().mesh.as_mut().unwrap().texture = Some("textures/checker.png".into());
    checkpoint(&mut s, v(-4.0, 3.0, -76.5));
    shard(&mut s, 4, v(-3.0, 4.3, -82.0));
    tree(&mut s, scenery, v(-5.5, 3.0, -85.0), 3.5);

    // ---------------------------------------------------------------- 6. the summit
    let pad = block(&mut s, "Bounce Pad", v(4.0, 3.15, -84.0), v(2.4, 0.3, 2.4), [0.98, 0.45, 0.75]);
    s.get_mut(pad).unwrap().script = script("BouncePad");
    hint(&mut s, v(4.0, 4.0, -81.5), v(4.0, 2.0, 2.0), "Bounce pads launch you high. Aim for the summit!");
    block(&mut s, "Summit", v(4.0, 10.5, -93.0), v(9.0, 1.0, 9.0), snow);
    let bar = block(&mut s, "Spinner", v(4.0, 11.4, -93.0), v(8.0, 0.6, 0.6), [0.95, 0.35, 0.3]);
    s.get_mut(bar).unwrap().script = script("Spinner");
    block(&mut s, "Spinner Hub", v(4.0, 11.4, -93.0), v(0.9, 0.8, 0.9), stone);
    shard(&mut s, 5, v(4.0, 12.6, -96.2));
    tree(&mut s, scenery, v(7.5, 11.0, -96.5), 3.0);

    // ---------------------------------------------------------------- animations
    // "Intro": a cutscene. A second camera flies from the summit back to the start, then a
    // marker cuts to the gameplay camera and another one sends the player a hint.
    use crate::anim::{Action, Clip, Ease, Marker, Property};
    let intro_cam = s.add_camera();
    s.get_mut(intro_cam).unwrap().name = "Intro Camera".into();
    let shots = [
        (0.0, v(16.0, 17.0, -104.0), v(4.0, 11.0, -93.0)),
        (2.6, v(-14.0, 13.0, -70.0), v(0.0, 4.0, -56.0)),
        (5.0, v(9.0, 8.0, -18.0), v(0.0, 1.0, -6.0)),
        (7.0, v(0.0, 4.7, 12.3), v(0.0, 2.0, 4.0)),
    ];
    let mut intro = Clip::new("Intro");
    intro.duration = 7.0;
    intro.autoplay = true;
    intro.cutscene = true;
    for (t, pos, target) in shots {
        // let the entity work out the rotation that looks at the target
        let e = s.get_mut(intro_cam).unwrap();
        e.position = pos;
        e.look_at(target);
        let rot = e.rotation;
        intro.track_mut(intro_cam, Property::Position).set_key(t, pos.to_array());
        intro.track_mut(intro_cam, Property::Rotation).set_key(t, rot.to_array());
    }
    intro.markers.push(Marker { t: 0.0, action: Action::Camera { entity: intro_cam } });
    intro.markers.push(Marker { t: 7.0, action: Action::Camera { entity: cam } });
    intro.markers.push(Marker {
        t: 7.0,
        action: Action::Send {
            entity: player,
            event: "hint".into(),
            arg: "Find the five Frost Shards!  WASD: move   Space: jump   F: throw cap".into(),
        },
    });
    s.animations.push(intro);

    // "Victory": real-time animation started from Player.cryo with anim.play("Victory").
    // A beacon of light rises from the summit while a sound plays in sync.
    let beacon = mesh(&mut s, "Beacon", Shape::Cylinder, v(4.0, 11.0, -93.0), v(0.01, 0.01, 0.01), [0.5, 0.95, 1.0]);
    {
        let m = s.get_mut(beacon).unwrap().mesh.as_mut().unwrap();
        m.unlit = true;
        m.cast_shadow = false;
    }
    let mut victory = Clip::new("Victory");
    victory.duration = 3.0;
    let scale = victory.track_mut(beacon, Property::Scale);
    scale.set_key(0.0, [0.01, 0.01, 0.01]);
    scale.set_key(0.6, [2.4, 0.3, 2.4]);
    scale.set_key(3.0, [0.7, 120.0, 0.7]);
    scale.keys[0].ease = Ease::Linear;
    let colour = victory.track_mut(beacon, Property::Color);
    colour.set_key(0.0, [1.0, 1.0, 1.0]);
    colour.set_key(3.0, [0.4, 0.9, 1.0]);
    victory.markers.push(Marker { t: 0.0, action: Action::Sound { file: "sounds/shard.wav".into(), volume: 1.0, channel: Default::default(), on: None } });
    victory.markers.push(Marker { t: 0.9, action: Action::Sound { file: "sounds/checkpoint.wav".into(), volume: 0.8, channel: Default::default(), on: None } });
    s.animations.push(victory);

    s
}

/// Destination folder for each kind of imported file.
pub fn import_folder(ext: &str) -> Option<&'static str> {
    use crate::assets::{IMAGE_EXTS, MODEL_EXTS, SOUND_EXTS};
    if MODEL_EXTS.contains(&ext) {
        Some("models")
    } else if IMAGE_EXTS.contains(&ext) {
        Some("textures")
    } else if SOUND_EXTS.contains(&ext) {
        Some("sounds")
    } else if ext == SCRIPT_EXT {
        Some("scripts")
    } else {
        None
    }
}

/// Turns the `%XX` of a web address back into the characters they stand for.
fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
        match (b[i], b.get(i + 1).copied().and_then(hex), b.get(i + 2).copied().and_then(hex)) {
            (b'%', Some(h), Some(l)) => {
                out.push(h * 16 + l);
                i += 3;
            }
            (c, ..) => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| s.to_string())
}

/// Files a model references (materials, buffers, textures), relative to its folder.
fn model_dependencies(src: &Path) -> Vec<String> {
    let ext = crate::assets::ext_of(&src.to_string_lossy());
    let dir = src.parent().unwrap_or(Path::new("."));
    let mut out = vec![];
    match ext.as_str() {
        "obj" => {
            let Ok(text) = crate::assets::read_text(src) else { return out };
            for line in text.lines() {
                if let Some(name) = line.trim().strip_prefix("mtllib ") {
                    let name = name.trim().replace('\\', "/");
                    if let Ok(mtl) = crate::assets::read_text(&dir.join(&name)) {
                        let base = Path::new(&name).parent().map(|p| p.to_path_buf()).unwrap_or_default();
                        for l in mtl.lines() {
                            let Some((key, rest)) = l.trim().split_once(char::is_whitespace) else { continue };
                            if key.starts_with("map_") || ["norm", "bump", "disp", "decal"].contains(&key) {
                                if let Some(file) = crate::assets::mtl_file(rest) {
                                    let file = base.join(file).to_string_lossy().to_string();
                                    if !out.contains(&file) {
                                        out.push(file);
                                    }
                                }
                            }
                        }
                    }
                    out.push(name);
                }
            }
        }
        "gltf" => {
            let Ok(text) = std::fs::read_to_string(src) else { return out };
            let Ok(json) = serde_json::from_str::<serde_json::Value>(&text) else { return out };
            for key in ["buffers", "images"] {
                for item in json[key].as_array().into_iter().flatten() {
                    if let Some(uri) = item["uri"].as_str() {
                        if !uri.starts_with("data:") {
                            out.push(percent_decode(uri));
                        }
                    }
                }
            }
        }
        "fbx" => out = crate::fbx::texture_files(src),
        _ => {}
    }
    out
}

/// Copies an external file (and its dependencies) into the project.
/// Returns the relative path of the imported file.
pub fn import_file(project: &Path, src: &Path) -> Result<String, String> {
    let name = src.file_name().and_then(|n| n.to_str()).ok_or_else(|| tr!("invalid file name", "nome de arquivo inválido"))?.to_string();
    let ext = crate::assets::ext_of(&name);
    let folder = import_folder(&ext).ok_or_else(|| {
        tr!("`{name}`: unsupported type (models .obj/.gltf/.glb/.fbx, images .png/.jpg/.dds/.ktx2, sounds .wav/.ogg/.mp3)", "`{name}`: tipo não aceito (modelos .obj/.gltf/.glb/.fbx, imagens .png/.jpg/.dds/.ktx2, sons .wav/.ogg/.mp3)")
    })?;
    import_to(project, src, if crate::clips::only_clips(src) { crate::clips::FOLDER } else { folder })
}

/// The same, to a folder of the project.
pub fn import_to(project: &Path, src: &Path, folder: &str) -> Result<String, String> {
    let name = src.file_name().and_then(|n| n.to_str()).ok_or_else(|| tr!("invalid file name", "nome de arquivo inválido"))?.to_string();
    let dest_dir = project.join(folder);
    std::fs::create_dir_all(&dest_dir).map_err(|e| e.to_string())?;
    let dest = dest_dir.join(&name);
    // already inside the project? then there is nothing to copy
    let same = std::fs::canonicalize(src).ok() == std::fs::canonicalize(&dest).ok() && dest.exists();
    if !same {
        std::fs::copy(src, &dest).map_err(|e| tr!("could not copy `{name}`: {e}", "não foi possível copiar `{name}`: {e}"))?;
        let src_dir = src.parent().unwrap_or(Path::new("."));
        for dep in model_dependencies(src) {
            let rel = Path::new(&dep);
            // only dependencies inside the model's folder (no `..` or absolute paths)
            if rel.is_absolute() || rel.components().any(|c| !matches!(c, std::path::Component::Normal(_))) {
                continue;
            }
            let to = dest_dir.join(rel);
            if let Some(parent) = to.parent() {
                std::fs::create_dir_all(parent).ok();
            }
            std::fs::copy(src_dir.join(rel), to).ok();
        }
        crate::clips::bring(project, src, &format!("{folder}/{name}"))?;
    }
    Ok(format!("{folder}/{name}"))
}

fn copy_dir(from: &Path, to: &Path, depth: usize) -> std::io::Result<()> {
    if depth > 12 {
        return Ok(());
    }
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)?.flatten() {
        let name = entry.file_name();
        if name.to_string_lossy().starts_with('.') {
            continue;
        }
        let p = entry.path();
        if p.is_dir() {
            copy_dir(&p, &to.join(&name), depth + 1)?;
        } else {
            std::fs::copy(&p, to.join(&name))?;
        }
    }
    Ok(())
}

/// The absolute path with links and `..` resolved, also when the last parts do not exist yet.
fn real_path(path: &Path) -> PathBuf {
    if let Ok(p) = path.canonicalize() {
        return p;
    }
    match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) if !parent.as_os_str().is_empty() => real_path(parent).join(name),
        _ => std::env::current_dir().map(|d| d.join(path)).unwrap_or_else(|_| path.to_path_buf()),
    }
}

/// Writes a file so that it is never left half-written: into a new file beside it, which then
/// takes its name. A crash or a full disk half-way leaves the old version as it was.
pub fn write_atomic(path: &Path, bytes: impl AsRef<[u8]>) -> std::io::Result<()> {
    // through a link, the file it points to is the one that changes
    let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let tmp = path.with_file_name(format!(".{name}.{}.tmp", std::process::id()));
    let old = std::fs::metadata(&path).ok();
    let created = old.is_none();
    if old.as_ref().map(|m| m.permissions().readonly()).unwrap_or(false) {
        return Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, tr!("the file is read-only", "o arquivo é somente leitura")));
    }
    let done = std::fs::write(&tmp, bytes.as_ref()).and_then(|_| {
        if let Some(m) = old {
            std::fs::set_permissions(&tmp, m.permissions()).ok();
        }
        std::fs::rename(&tmp, &path)
    });
    if done.is_err() {
        std::fs::remove_file(&tmp).ok();
    } else if created {
        invalidate_file_cache();
    }
    done
}

/// Things that went wrong while reading files, for the console (see `take_problems`).
#[cfg(not(test))]
fn problems<T: Default>(with: impl FnOnce(&mut Vec<String>) -> T) -> T {
    static ALL: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(vec![]);
    ALL.lock().map(|mut p| with(&mut p)).unwrap_or_default()
}

/// (tests run side by side, and none is to hear of what went wrong in another one)
#[cfg(test)]
fn problems<T: Default>(with: impl FnOnce(&mut Vec<String>) -> T) -> T {
    thread_local!(static ALL: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(vec![]) });
    ALL.with_borrow_mut(with)
}

fn note_problem(text: String) {
    problems(|p| p.push(text));
}

/// What reading and exporting had to say since the last call.
pub fn take_problems() -> Vec<String> {
    problems(std::mem::take)
}

/// Reads a JSON file of the project or the user (settings, saves, HUD, menus...), or the
/// defaults when there is none. A file that cannot be understood is not lost when the defaults
/// are saved over it: a copy stays beside it, called `.broken`.
pub fn read_config<T: serde::de::DeserializeOwned + Default>(path: &Path) -> T {
    read_config_with(path, |text| serde_json::from_str(text).map_err(|e| e.to_string()))
}

/// The same for a file that says the version of its format (see `format.rs`).
pub fn read_versioned<T: serde::de::DeserializeOwned + Default>(path: &Path, key: &str, steps: &[crate::format::Step]) -> T {
    read_config_with(path, |text| crate::format::read(text, key, steps))
}

fn read_config_with<T: Default>(path: &Path, parse: impl Fn(&str) -> Result<T, String>) -> T {
    let Ok(bytes) = std::fs::read(path) else { return T::default() };
    let error = match std::str::from_utf8(&bytes).map_err(|e| e.to_string()).and_then(|t| parse(t)) {
        Ok(v) => return v,
        Err(e) => e,
    };
    if bytes.iter().any(|b| !b.is_ascii_whitespace()) {
        let mut copy = path.as_os_str().to_owned();
        copy.push(".broken");
        std::fs::write(&copy, &bytes).ok();
        let (file, copy) = (path.display(), Path::new(&copy).display());
        note_problem(tr!(
            "{file} could not be understood ({error}); starting from the defaults, a copy is in {copy}",
            "não foi possível entender {file} ({error}); começando com os valores padrão, há uma cópia em {copy}"
        ));
    }
    T::default()
}

/// The name a game keeps its saves, controls and options under: the project's folder in the
/// editor, and the title of the game when exported (every exported game sits in a folder
/// called `game`, so the folder's name would mix them all up).
pub fn project_key(dir: &Path) -> String {
    if let Some(g) = read_game_config(dir) {
        return format!("{} (game)", g.title);
    }
    let named = dir.file_name().and_then(|n| n.to_str()).map(str::to_string);
    named.or_else(|| real_path(dir).file_name().and_then(|n| n.to_str()).map(str::to_string)).unwrap_or_else(|| "game".into())
}

pub const PROJECT_FILE: &str = "project.json";

/// What the project is, in its `project.json` (File > Project settings…).
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct ProjectFile {
    /// The format of the file (see `format.rs`).
    format: u32,
    /// The game's title; empty: the name of the folder.
    pub title: String,
    /// The version of the game, as players see it.
    pub version: String,
    pub author: String,
    /// A picture of the project, for the window and the exported program; empty: Cryo's.
    pub icon: String,
    /// The scene the game starts on; empty: the first one.
    pub start_scene: String,
}

impl Default for ProjectFile {
    fn default() -> Self {
        ProjectFile {
            format: crate::format::current(crate::format::PROJECT),
            title: String::new(),
            version: "1.0".into(),
            author: String::new(),
            icon: String::new(),
            start_scene: String::new(),
        }
    }
}

impl ProjectFile {
    pub fn load(dir: &Path) -> ProjectFile {
        read_versioned(&dir.join(PROJECT_FILE), "format", crate::format::PROJECT)
    }

    pub fn save(&self, dir: &Path) -> std::io::Result<()> {
        write_atomic(&dir.join(PROJECT_FILE), serde_json::to_string_pretty(self).unwrap_or_default())
    }

    pub fn title_in(&self, dir: &Path) -> String {
        let named = self.title.trim();
        if named.is_empty() {
            real_path(dir).file_name().and_then(|n| n.to_str()).unwrap_or("Game").to_string()
        } else {
            named.to_string()
        }
    }

    /// The scene the game starts on: the chosen one if it still exists, else the first.
    pub fn first_scene(&self, dir: &Path) -> Option<String> {
        let chosen = Some(self.start_scene.clone()).filter(|s| !s.is_empty() && dir.join(s).is_file());
        chosen.or_else(|| list_files(dir, SCENE_EXT).into_iter().next())
    }

    /// The icon, and what went wrong with the picture chosen for it.
    pub fn icon_in(&self, dir: &Path) -> (image::RgbaImage, Option<String>) {
        if self.icon.is_empty() {
            return (crate::icon::cryo(), None);
        }
        match crate::icon::load(&dir.join(&self.icon)) {
            Ok(i) => (i, None),
            Err(e) => (crate::icon::cryo(), Some(e)),
        }
    }
}

/// Exports the game as its `project.json` says: title, version, icon and first scene.
pub fn export_project(project: &Path, dest: &Path, runtime: Option<&Path>) -> Result<PathBuf, String> {
    let info = ProjectFile::load(project);
    let scene = info.first_scene(project).ok_or_else(|| tr!("`{}` is not a project: it has no scenes", "`{}` não é um projeto: não tem cenas", project.display()))?;
    export_game_with(project, &scene, &info.title_in(project), dest, runtime)
}

/// Configuration written alongside the exported game.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct GameConfig {
    pub title: String,
    pub scene: String,
}

pub const GAME_CONFIG: &str = "cryo_game.json";

/// Exports the game to `dest`: a copy of the executable plus the `game/` folder with the project.
/// The executable, on finding that folder next to it, opens straight into the game (no editor).
#[cfg_attr(not(test), allow(dead_code))]
pub fn export_game(project: &Path, scene: &str, title: &str, dest: &Path) -> Result<PathBuf, String> {
    export_game_with(project, scene, title, dest, None)
}

/// The system an engine executable was built for, read from the first bytes of the file.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TargetOs {
    Windows,
    MacOs,
    Linux,
}

impl TargetOs {
    pub fn current() -> TargetOs {
        if cfg!(windows) {
            TargetOs::Windows
        } else if cfg!(target_os = "macos") {
            TargetOs::MacOs
        } else {
            TargetOs::Linux
        }
    }

    pub fn of_file(path: &Path) -> Result<TargetOs, String> {
        let program = std::fs::read(path).map_err(|e| tr!("could not read `{}`: {e}", "não foi possível ler `{}`: {e}", path.display()))?;
        let os = match program.get(..4) {
            Some([b'M', b'Z', _, _]) => Some(TargetOs::Windows),
            Some([0x7F, b'E', b'L', b'F']) => Some(TargetOs::Linux),
            Some([0xCF, 0xFA, 0xED, 0xFE] | [0xFE, 0xED, 0xFA, 0xCF] | [0xCA, 0xFE, 0xBA, 0xBE]) => Some(TargetOs::MacOs),
            _ => None,
        };
        // (every engine has the names of its files inside; compressed ones do not show them)
        let name = SCENE_EXT.as_bytes();
        match os {
            Some(os) if (0..program.len()).any(|i| program[i] == name[0] && program[i..].starts_with(name)) => Ok(os),
            Some(_) => Err(tr!("`{}` is not the program of the engine: take `cryo` out of the zip for that system (not the installer, and not the AppImage)", "`{}` não é o programa da engine: tire o `cryo` do zip daquele sistema (não o instalador, nem o AppImage)", path.display())),
            None => Err(tr!("`{}` is not a Cryo Engine executable (choose the `cryo` program from the download for that system)", "`{}` não é um executável da Cryo Engine (escolha o programa `cryo` do download daquele sistema)",
                path.display()
            )),
        }
    }
}

/// Exports the game. `runtime` is the engine executable to ship with it: `None` uses the one
/// running now; the `cryo` program downloaded for another system exports the game for that system.
pub fn export_game_with(
    project: &Path,
    scene: &str,
    title: &str,
    dest: &Path,
    runtime: Option<&Path>,
) -> Result<PathBuf, String> {
    let io = |e: std::io::Error| tr!("export failed: {e}", "a exportação falhou: {e}");
    let (exe, os) = match runtime {
        Some(path) => (path.to_path_buf(), TargetOs::of_file(path)?),
        None => (std::env::current_exe().map_err(io)?, TargetOs::current()),
    };
    let safe: String =
        title.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    let safe = if safe.is_empty() { "Game".to_string() } else { safe };
    // the real places, whatever way they are written (`..`, links): the export replaces a folder,
    // and that folder must never be the project, hold it, or be inside it
    let real_project = project.canonicalize().map_err(io)?;
    let real_dest = real_path(dest);
    if real_dest.starts_with(&real_project) {
        return Err(tr!("choose a folder outside the project to export to", "escolha uma pasta fora do projeto para exportar"));
    }

    let (root, exe_dir, game_dir) = if os == TargetOs::MacOs {
        // macOS .app bundle
        let app = dest.join(format!("{safe}.app"));
        let contents = app.join("Contents");
        (app, contents.join("MacOS"), contents.join("Resources").join("game"))
    } else {
        let root = dest.join(&safe);
        (root.clone(), root.clone(), root.join("game"))
    };
    let real_root = real_path(&root);
    if real_project.starts_with(&real_root) || real_root.starts_with(&real_project) {
        return Err(tr!("the game would be written over the project itself (`{}`): choose another folder", "o jogo seria gravado por cima do próprio projeto (`{}`): escolha outra pasta",
            root.display()
        ));
    }
    if root.exists() {
        // only an earlier export of a game is replaced
        let empty = std::fs::read_dir(&root).map(|mut d| d.next().is_none()).unwrap_or(false);
        if !empty && !game_dir.join(GAME_CONFIG).is_file() {
            return Err(tr!("`{}` already exists and is not an exported game: choose another folder, or move it away first", "`{}` já existe e não é um jogo exportado: escolha outra pasta ou tire-a dali antes",
                root.display()
            ));
        }
        std::fs::remove_dir_all(&root).map_err(io)?;
    }
    std::fs::create_dir_all(&exe_dir).map_err(io)?;
    let exe_name = match os {
        TargetOs::Windows => format!("{safe}.exe"),
        // the program sits next to the `game` folder: they cannot share a name
        _ if exe_dir.join(&safe) == game_dir => format!("{safe}.run"),
        _ => safe.clone(),
    };
    let info = ProjectFile::load(project);
    let (icon, problem) = info.icon_in(project);
    if let Some(e) = problem {
        note_problem(tr!("The icon of the game could not be read ({e}); it has Cryo's.", "Não foi possível ler o ícone do jogo ({e}); ele ficou com o da Cryo."));
    }
    std::fs::copy(&exe, exe_dir.join(&exe_name)).map_err(io)?;
    if os == TargetOs::Windows {
        // (a program that cannot be changed still runs: only its icon is not the game's)
        match std::fs::read(&exe).map_err(|e| e.to_string()).and_then(|b| crate::icon::brand_exe(b, &icon, title, &info.version, &info.author)) {
            Ok(program) => std::fs::write(exe_dir.join(&exe_name), program).map_err(io)?,
            Err(e) => note_problem(tr!("The program kept its own icon: {e}", "O programa ficou com o ícone original: {e}")),
        }
    }
    #[cfg(unix)]
    if os != TargetOs::Windows {
        // a runtime downloaded as a plain file may have lost its "executable" mark
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(exe_dir.join(&exe_name), std::fs::Permissions::from_mode(0o755));
    }
    copy_dir(project, &game_dir, 0).map_err(io)?;
    let config = GameConfig { title: title.to_string(), scene: scene.to_string() };
    std::fs::write(game_dir.join(GAME_CONFIG), serde_json::to_string_pretty(&config).unwrap_or_default())
        .map_err(io)?;
    if os == TargetOs::MacOs {
        let xml = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&apos;");
        let xml_title = xml(title);
        let version = xml(if info.version.trim().is_empty() { "1.0" } else { info.version.trim() });
        std::fs::write(root.join("Contents/Resources/icon.icns"), crate::icon::icns(&icon)).map_err(io)?;
        let plist = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\"><dict>\n<key>CFBundleName</key><string>{xml_title}</string>\n<key>CFBundleExecutable</key><string>{safe}</string>\n<key>CFBundleIdentifier</key><string>com.cryoengine.{safe}</string>\n<key>CFBundlePackageType</key><string>APPL</string>\n<key>CFBundleShortVersionString</key><string>{version}</string>\n<key>CFBundleVersion</key><string>{version}</string>\n<key>CFBundleIconFile</key><string>icon</string>\n<key>NSHighResolutionCapable</key><true/>\n</dict></plist>\n"
        );
        std::fs::write(root.join("Contents").join("Info.plist"), plist).map_err(io)?;
    }
    Ok(root)
}

/// If this executable was exported as a game, returns the embedded `game/` folder.
pub fn bundled_game() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    [dir.join("game"), dir.join("..").join("Resources").join("game")]
        .into_iter()
        .find(|p| p.join(GAME_CONFIG).is_file())
}

pub fn read_game_config(dir: &Path) -> Option<GameConfig> {
    serde_json::from_str(&std::fs::read_to_string(dir.join(GAME_CONFIG)).ok()?).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imports_obj_with_material_and_texture() {
        let base = std::env::temp_dir().join(format!("cryo_import_{}", std::process::id()));
        std::fs::remove_dir_all(&base).ok();
        let ext = base.join("outside/tex");
        std::fs::create_dir_all(&ext).unwrap();
        std::fs::write(base.join("outside/house.obj"), "mtllib house.mtl\nv 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n").unwrap();
        std::fs::write(base.join("outside/house.mtl"), "newmtl a\nmap_Kd tex/wall.png\n").unwrap();
        std::fs::write(ext.join("wall.png"), "x").unwrap();
        let proj = base.join("proj");
        let rel = import_file(&proj, &base.join("outside/house.obj")).unwrap();
        assert_eq!(rel, "models/house.obj");
        assert!(proj.join("models/house.mtl").exists());
        assert!(proj.join("models/tex/wall.png").exists());
        assert!(import_file(&proj, &base.join("outside/house.mtl")).is_err());
        std::fs::remove_dir_all(base).ok();
    }

    #[test]
    fn exports_game_with_config() {
        let base = std::env::temp_dir().join(format!("cryo_export_{}", std::process::id()));
        std::fs::remove_dir_all(&base).ok();
        let proj = base.join("proj");
        let scene = ensure_project(&proj).unwrap();
        let out = export_game(&proj, &scene, "My Game", &base.join("out")).unwrap();
        let game = if cfg!(target_os = "macos") { out.join("Contents/Resources/game") } else { out.join("game") };
        assert_eq!(read_game_config(&game).unwrap().scene, scene);
        assert!(game.join("scripts/Player.cryo").exists());
        assert!(game.join("sounds/coin.wav").exists());
        assert!(export_game(&proj, &scene, "x", &proj.join("inside")).is_err());

        // with the engine program of another system, the game is laid out for that system
        let win = base.join("cryo.exe");
        std::fs::write(&win, b"MZ\x90\x00 not really a program, but it knows .cryoscene").unwrap();
        let out = export_game_with(&proj, &scene, "My Game", &base.join("win"), Some(&win)).unwrap();
        assert!(out.join("My_Game.exe").is_file() && out.join("game/scripts/Player.cryo").is_file());
        let mac = base.join("cryo-mac");
        std::fs::write(&mac, b"\xCF\xFA\xED\xFE\x01 .cryoscene").unwrap();
        let out = export_game_with(&proj, &scene, "My Game", &base.join("mac"), Some(&mac)).unwrap();
        assert!(out.ends_with("My_Game.app") && out.join("Contents/MacOS/My_Game").is_file());
        assert!(out.join("Contents/Info.plist").is_file() && out.join("Contents/Resources/game/sounds/coin.wav").is_file());
        let junk = base.join("notes.txt");
        std::fs::write(&junk, "hello").unwrap();
        assert!(export_game_with(&proj, &scene, "x", &base.join("junk"), Some(&junk)).is_err());
        // an installer is a program of Windows, but it would not play the game
        let setup = base.join("setup.exe");
        std::fs::write(&setup, b"MZ\x90\x00 with everything compressed").unwrap();
        assert!(export_game_with(&proj, &scene, "x", &base.join("setup"), Some(&setup)).unwrap_err().contains("zip"));
        // the program that runs this is an engine
        assert_eq!(TargetOs::of_file(&std::env::current_exe().unwrap()), Ok(TargetOs::current()));
        std::fs::remove_dir_all(base).ok();
    }

    #[test]
    fn exporting_never_deletes_the_project_or_other_folders() {
        let base = std::env::temp_dir().join(format!("cryo_export_safe_{}", std::process::id()));
        std::fs::remove_dir_all(&base).ok();
        let proj = base.join("MyGame");
        let scene = ensure_project(&proj).unwrap();
        let lin = base.join("cryo-linux");
        std::fs::write(&lin, b"\x7FELF\x01 .cryoscene").unwrap();
        // the folder that holds the project: the game would be written over the project itself
        assert!(export_game_with(&proj, &scene, "MyGame", &base, Some(&lin)).is_err());
        assert!(proj.join("scripts/Player.cryo").is_file(), "the project is still there");
        // the same place written another way
        assert!(export_game_with(&proj, &scene, "MyGame", &proj.join(".."), Some(&lin)).is_err());
        assert!(export_game_with(&proj, &scene, "x", &base.join("MyGame/../MyGame"), Some(&lin)).is_err());
        assert!(proj.join("scripts/Player.cryo").is_file());
        // somebody else's folder with the name of the game is left alone
        let out = base.join("out");
        std::fs::create_dir_all(out.join("MyGame")).unwrap();
        std::fs::write(out.join("MyGame/thesis.txt"), "years of work").unwrap();
        assert!(export_game_with(&proj, &scene, "MyGame", &out, Some(&lin)).is_err());
        assert!(out.join("MyGame/thesis.txt").is_file());
        // an earlier export is replaced
        let out = base.join("builds");
        let first = export_game_with(&proj, &scene, "MyGame", &out, Some(&lin)).unwrap();
        std::fs::write(first.join("game/old.txt"), "from the earlier version").unwrap();
        let again = export_game_with(&proj, &scene, "MyGame", &out, Some(&lin)).unwrap();
        assert_eq!(first, again);
        assert!(!again.join("game/old.txt").exists() && again.join("game/scripts/Player.cryo").is_file());
        // a game called "game": the program and its data folder cannot share a name
        let g = export_game_with(&proj, &scene, "game", &out, Some(&lin)).unwrap();
        assert!(g.join("game/scripts/Player.cryo").is_file());
        std::fs::remove_dir_all(base).ok();
    }

    #[test]
    fn exported_games_keep_their_own_saves() {
        let base = std::env::temp_dir().join(format!("cryo_key_{}", std::process::id()));
        std::fs::remove_dir_all(&base).ok();
        let mut files = vec![];
        for title in ["Space Race", "Dungeon"] {
            let game = base.join(title).join("game");
            std::fs::create_dir_all(&game).unwrap();
            std::fs::write(game.join(GAME_CONFIG), format!("{{\"title\":\"{title}\",\"scene\":\"\"}}")).unwrap();
            files.push(crate::settings::save_file(&game).unwrap());
        }
        assert_ne!(files[0], files[1], "two exported games never share a save");
        // projects in the editor go by their folder, as before
        assert_eq!(project_key(&base.join("Frostpeak")), "Frostpeak");
        assert!(crate::settings::save_file(&base.join("Frostpeak")).unwrap().ends_with("saves/Frostpeak.json"));
        std::fs::remove_dir_all(base).ok();
    }

    #[test]
    fn atomic_writes_replace_the_whole_file_and_leave_nothing_behind() {
        let base = std::env::temp_dir().join(format!("cryo_atomic_{}", std::process::id()));
        std::fs::remove_dir_all(&base).ok();
        std::fs::create_dir_all(&base).unwrap();
        let f = base.join("a.json");
        write_atomic(&f, "one, a longer text").unwrap();
        write_atomic(&f, "two").unwrap();
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "two");
        assert_eq!(std::fs::read_dir(&base).unwrap().count(), 1, "no temporary file is left");
        assert!(write_atomic(&base.join("missing/dir/a.json"), "x").is_err());
        std::fs::remove_dir_all(base).ok();
    }

    #[test]
    fn files_are_listed_whatever_the_case_of_their_extension() {
        let base = std::env::temp_dir().join(format!("cryo_case_{}", std::process::id()));
        std::fs::remove_dir_all(&base).ok();
        std::fs::create_dir_all(base.join("models")).unwrap();
        for f in ["models/Tree.FBX", "models/rock.fbx", "models/Photo.PNG"] {
            std::fs::write(base.join(f), "x").unwrap();
        }
        assert_eq!(list_files(&base, "fbx"), vec!["models/Tree.FBX", "models/rock.fbx"]);
        assert_eq!(list_files(&base, "png"), vec!["models/Photo.PNG"]);
        std::fs::remove_dir_all(base).ok();
    }

    #[test]
    fn importing_a_model_brings_every_texture_it_uses() {
        let base = std::env::temp_dir().join(format!("cryo_deps_{}", std::process::id()));
        std::fs::remove_dir_all(&base).ok();
        let out = base.join("outside");
        std::fs::create_dir_all(&out).unwrap();
        std::fs::write(out.join("h.obj"), "mtllib h.mtl\nv 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n").unwrap();
        std::fs::write(out.join("h.mtl"), "newmtl a\nmap_Kd old wall.png\nbump -bm 0.4 wall bumps.png\nnorm n.png\n").unwrap();
        for f in ["old wall.png", "wall bumps.png", "n.png"] {
            std::fs::write(out.join(f), "x").unwrap();
        }
        std::fs::write(out.join("t.gltf"), r#"{"images":[{"uri":"ma%C3%A7%C3%A3%20%231.png"}]}"#).unwrap();
        std::fs::write(out.join("maçã #1.png"), "x").unwrap();
        let proj = base.join("proj");
        import_file(&proj, &out.join("h.obj")).unwrap();
        import_file(&proj, &out.join("t.gltf")).unwrap();
        for f in ["old wall.png", "wall bumps.png", "n.png", "maçã #1.png"] {
            assert!(proj.join("models").join(f).is_file(), "{f}");
        }
        assert_eq!(percent_decode("100%.png"), "100%.png");
        std::fs::remove_dir_all(base).ok();
    }
}
