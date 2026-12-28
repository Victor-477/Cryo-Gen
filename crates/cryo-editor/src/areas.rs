//! Areas: parts of the world in scenes of their own. While the game runs, an object with an area
//! brings the objects of another scene when someone gets near, and takes them away when everybody is
//! far. Another thread reads the file, its models and its pictures, so that the game does not stop
//! for them; only who gets there before it has finished waits for it.

use crate::anim::{Action, Clip, Property};
use crate::assets::{Assets, ModelData};
use crate::physics_rapier::Solid;
use crate::render::{pictures_of, Early};
use crate::scene::{inverse_of, LightKind, Scene};
use crate::texcomp::Kind;
use glam::{EulerRot, Mat4, Quat, Vec3};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender, TryRecvError};
use std::sync::Arc;

/// What an object has to bring another scene to where it is.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Area {
    /// The scene, as a file of the project.
    pub scene: String,
    /// It comes and goes with the distance. If not, it comes when the game starts and stays.
    #[serde(default = "yes")]
    pub by_distance: bool,
    /// How near its edge someone has to be for it to come, and how far for it to go away (0: never).
    #[serde(default = "d_near")]
    pub near: f32,
    #[serde(default = "d_leave")]
    pub leave: f32,
}

fn yes() -> bool {
    true
}

fn d_near() -> f32 {
    40.0
}

fn d_leave() -> f32 {
    60.0
}

impl Default for Area {
    fn default() -> Self {
        Area { scene: String::new(), by_distance: true, near: d_near(), leave: d_leave() }
    }
}

/// A scene of the project, with the copies of prefabs in it up to date. Also what went wrong.
fn read(project: &Path, file: &str) -> Result<(Scene, Vec<String>), String> {
    let text = std::fs::read_to_string(project.join(file)).map_err(|e| tr!("could not read {file}: {e}", "não foi possível ler {file}: {e}"))?;
    let mut scene = Scene::from_json(&text).map_err(|e| format!("{file}: {e}"))?;
    let problems = scene.sync_prefabs(project);
    Ok((scene, problems))
}

/// The box around everything there is to see, touch or hear in a scene (not its cameras, nor its sun).
pub fn size(scene: &Scene) -> Option<(Vec3, Vec3)> {
    let (mut lo, mut hi) = (Vec3::INFINITY, Vec3::NEG_INFINITY);
    for e in scene.entities.iter().filter(|e| scene.is_visible(e.id)) {
        let sun = e.light.as_ref().is_some_and(|l| l.kind == LightKind::Directional);
        let (center, half) = match &e.mesh {
            Some(m) => m.local_bounds(),
            None if e.physics.is_some() || e.decal.is_some() || e.echo.is_some() => (Vec3::ZERO, Vec3::splat(0.5)),
            None if e.camera.is_some() || sun => continue,
            None => (Vec3::ZERO, Vec3::ZERO),
        };
        let world = scene.world_matrix(e.id);
        for i in 0..8 {
            let p = world.transform_point3(center + half * corner(i));
            (lo, hi) = (lo.min(p), hi.max(p));
        }
    }
    (lo.is_finite() && hi.is_finite()).then_some((lo, hi))
}

/// One of the eight corners of a cube with sides of 2.
pub fn corner(i: usize) -> Vec3 {
    Vec3::new([-1.0, 1.0][i & 1], [-1.0, 1.0][i >> 1 & 1], [-1.0, 1.0][i >> 2 & 1])
}

/// How far a place is from a box that is somewhere in the world (0 inside of it).
fn away(from: Vec3, world: &Mat4, (lo, hi): (Vec3, Vec3)) -> f32 {
    let Some(inside) = inverse_of(*world) else { return f32::INFINITY };
    let there = inside.transform_point3(from);
    let nearest = there.clamp(lo, hi);
    if nearest == there { 0.0 } else { world.transform_point3(nearest).distance(from) }
}

fn degrees(turn: Quat) -> Vec3 {
    let (y, x, z) = turn.to_euler(EulerRot::YXZ);
    Vec3::new(x.to_degrees(), y.to_degrees(), z.to_degrees())
}

/// What came to a scene from another one.
#[derive(Clone, Debug, Default)]
pub struct Came {
    pub members: Vec<u64>,
    /// The places of its clips among the ones of the scene.
    pub clips: Vec<usize>,
}

/// Puts what a scene has into another one, at some place. The camera that would show it and its sun
/// stay out when the other scene has its own.
pub fn put(scene: &mut Scene, mut from: Scene, world: Mat4) -> Came {
    let is_sun = |e: &crate::scene::Entity| e.light.as_ref().is_some_and(|l| l.kind == LightKind::Directional);
    let mut ids: HashMap<u64, u64> = HashMap::new();
    if let (Some(mine), Some(its)) = (scene.main_camera(), from.main_camera()) {
        let gone: HashSet<u64> = from.subtree(its).into_iter().collect();
        from.entities.retain(|e| !gone.contains(&e.id));
        // (a cutscene that goes back to it goes back to the one there is)
        ids.insert(its, mine);
    }
    if scene.entities.iter().any(|e| is_sun(e) && scene.is_visible(e.id)) {
        from.entities.iter_mut().filter(|e| is_sun(e)).for_each(|e| e.light = None);
    }
    let mut came = Came::default();
    for e in &from.entities {
        ids.insert(e.id, scene.next_id);
        came.members.push(scene.next_id);
        scene.next_id += 1;
    }
    let parents: HashMap<u64, Option<u64>> = from.entities.iter().map(|e| (e.id, e.parent)).collect();
    let on_top = |id: u64| parents[&id].is_none_or(|p| !parents.contains_key(&p));
    let (size, turn, _) = world.to_scale_rotation_translation();
    for (mut e, id) in from.entities.into_iter().zip(&came.members) {
        let top = on_top(e.id);
        e.parent = e.parent.filter(|_| !top).map(|p| ids[&p]);
        e.id = *id;
        e.remap_refs(|old| ids.get(&old).copied());
        if top && world != Mat4::IDENTITY {
            let (scale, turn, at) = (world * e.local_matrix()).to_scale_rotation_translation();
            (e.position, e.rotation, e.scale) = (at, degrees(turn), scale);
        }
        scene.entities.push(e);
    }
    let level = turn.x == 0.0 && turn.z == 0.0;
    let yaw = degrees(turn).y;
    for mut clip in from.animations {
        clip.tracks.retain(|t| parents.contains_key(&t.entity));
        for t in &mut clip.tracks {
            let moved = world != Mat4::IDENTITY && on_top(t.entity);
            t.entity = ids[&t.entity];
            for key in t.keys.iter_mut().filter(|_| moved) {
                let v = Vec3::from_array(key.value);
                key.value = match t.property {
                    Property::Position => world.transform_point3(v),
                    // (whole turns stay whole turns)
                    Property::Rotation if level => v + Vec3::Y * yaw,
                    Property::Rotation => degrees(turn * Quat::from_euler(EulerRot::YXZ, v.y.to_radians(), v.x.to_radians(), v.z.to_radians())),
                    Property::Scale => v * size,
                    _ => v,
                }
                .to_array();
            }
        }
        for m in &mut clip.markers {
            match &mut m.action {
                Action::Send { entity, .. } | Action::Camera { entity } => *entity = ids.get(entity).copied().unwrap_or(0),
                Action::Sound { on, .. } => *on = on.and_then(|id| ids.get(&id).copied()),
                _ => {}
            }
        }
        // (first the place of a clip that went away with its area)
        let at = scene.animations.iter().position(is_nothing).unwrap_or(scene.animations.len());
        if at == scene.animations.len() {
            scene.animations.push(clip);
        } else {
            scene.animations[at] = clip;
        }
        came.clips.push(at);
    }
    came
}

fn is_nothing(c: &Clip) -> bool {
    c.name.is_empty() && c.tracks.is_empty() && c.markers.is_empty()
}

/// Takes away what came. What someone put in another object that stays (the sword that the player
/// took) stays with it, and so does what someone put in an object of the area.
pub fn take_away(scene: &mut Scene, came: &Came) {
    let members: HashSet<u64> = came.members.iter().copied().collect();
    let parents: HashMap<u64, Option<u64>> = scene.entities.iter().map(|e| (e.id, e.parent)).collect();
    let taken = |id: u64| {
        let above = std::iter::successors(parents.get(&id).copied().flatten(), |p| parents.get(p).copied().flatten());
        above.take(1000).any(|p| parents.contains_key(&p) && !members.contains(&p))
    };
    let gone: HashSet<u64> = members.iter().copied().filter(|id| !taken(*id)).collect();
    let guests: Vec<u64> = scene.entities.iter().filter(|e| !gone.contains(&e.id) && e.parent.is_some_and(|p| gone.contains(&p))).map(|e| e.id).collect();
    for id in guests {
        let (scale, turn, at) = scene.world_matrix(id).to_scale_rotation_translation();
        if let Some(e) = scene.get_mut(id) {
            (e.parent, e.position, e.rotation, e.scale) = (None, at, degrees(turn), scale);
        }
    }
    scene.entities.retain(|e| !gone.contains(&e.id));
    for i in &came.clips {
        // the others keep their places, that what is playing knows them by
        if let Some(c) = scene.animations.get_mut(*i) {
            *c = Clip::new("");
        }
    }
}

/// The files that the objects of a scene show.
pub fn files_of(scene: &Scene) -> HashSet<String> {
    let mut out = HashSet::new();
    for e in &scene.entities {
        let mesh = e.mesh.iter().flat_map(|m| [&m.model, &m.texture]).flatten();
        out.extend(mesh.chain(e.decal.iter().map(|d| &d.picture)).filter(|f| !f.is_empty()).cloned());
    }
    out
}

/// Something to read.
pub struct Job {
    /// The object that wants it, and where it is.
    pub holder: u64,
    pub world: Mat4,
    pub file: String,
    /// The physics of the game is Rapier's.
    pub rapier: bool,
    /// What is in the memory already.
    pub known: Assets,
}

/// A scene and everything that it shows, ready to be used.
pub struct Read {
    pub scene: Scene,
    pub assets: Assets,
    /// What goes to the card.
    pub early: Vec<Early>,
    /// The shapes that Rapier would take long to make.
    solids: Vec<Solid>,
    pub problems: Vec<String>,
}

/// The thread that reads.
pub struct Reader {
    ask: Sender<Job>,
    done: Receiver<(u64, Result<Box<Read>, String>)>,
}

impl Reader {
    pub fn new(project: PathBuf) -> Option<Reader> {
        let (ask, asked) = channel::<Job>();
        let (tell, done) = channel();
        let work = move || {
            // what was read for one is there for the next, that may have been asked before
            let mut last: Option<Assets> = None;
            loop {
                let job = asked.try_recv().or_else(|_| {
                    last = None;
                    asked.recv()
                });
                let Ok(mut job) = job else { return };
                last.take().into_iter().for_each(|last| job.known.accept(last));
                let (holder, file) = (job.holder, job.file.clone());
                let read = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| read_all(&project, job)));
                let read = read.unwrap_or_else(|_| Err(tr!("could not read {file}", "não foi possível ler {file}")));
                last = read.as_ref().ok().map(|r| r.assets.share());
                if tell.send((holder, read)).is_err() {
                    return;
                }
            }
        };
        std::thread::Builder::new().name("areas".into()).spawn(work).ok()?;
        Some(Reader { ask, done })
    }

    pub fn ask(&self, job: Job) -> bool {
        self.ask.send(job).is_ok()
    }

    /// Something that has been read. `Err`: there will be nothing more.
    pub fn take(&self) -> Result<Option<(u64, Result<Box<Read>, String>)>, ()> {
        match self.done.try_recv() {
            Ok(read) => Ok(Some(read)),
            Err(TryRecvError::Empty) => Ok(None),
            Err(TryRecvError::Disconnected) => Err(()),
        }
    }
}

fn read_all(project: &Path, job: Job) -> Result<Box<Read>, String> {
    let mut assets = job.known;
    let had = assets.pictures();
    let (mut scene, mut problems) = read(project, &job.file)?;
    problems.extend(assets.colliders(&mut scene));
    let mut names = files_of(&scene);
    let mut early = vec![];
    for e in &scene.entities {
        for (path, model) in e.mesh.iter().filter_map(|m| m.model.as_ref()).filter_map(|p| Some((p, assets.model(p)?))).collect::<Vec<_>>() {
            show(&model, &mut early);
            for plant in model.plants.iter().flat_map(|s| &s.kinds) {
                names.insert(crate::clips::follow(path, &plant.model));
                assets.plant(path, &plant.model).iter().for_each(|m| show(m, &mut early));
            }
        }
        if let Some(t) = e.mesh.as_ref().and_then(|m| assets.texture(m.texture.as_ref()?)) {
            early.push(Early::Picture(t, Kind::Holes));
        }
        if let Some(d) = &e.decal {
            let (picture, relief) = assets.decal(&d.picture);
            early.extend([(picture, false), (relief, true)].into_iter().filter_map(|(t, relief)| Some(Early::Decal(t?, relief))));
        }
    }
    let mut seen = HashSet::new();
    early.retain(|what| match what {
        Early::Model(m) => seen.insert((m.id, 0)),
        Early::Picture(t, _) => seen.insert((t.id, 0)),
        Early::Decal(t, relief) => seen.insert((t.id, 1 + *relief as u8)),
        Early::Ground(t, relief) => seen.insert((t.id, 3 + *relief as u8)),
    });
    for what in &early {
        if let Early::Picture(t, kind) = what {
            if !had.contains(&t.id) {
                crate::texcomp::make_ready(t, *kind);
            }
        }
    }
    let solids = if job.rapier { Solid::of_scene(&scene, job.world) } else { vec![] };
    problems.append(&mut assets.errors);
    Ok(Box::new(Read { scene, assets: assets.only(&names), early, solids, problems }))
}

/// What the card needs to draw a model, near and far.
fn show(model: &Arc<ModelData>, early: &mut Vec<Early>) {
    for m in std::iter::once(model).chain(&model.lods) {
        early.push(Early::Model(m.clone()));
        early.extend(pictures_of(m).map(|(t, kind)| Early::Picture(t.clone(), kind)));
        for look in m.subs.iter().filter_map(|s| s.material.layers.as_ref()).flat_map(|l| &l.looks) {
            early.extend([(&look.texture, false), (&look.relief, true)].into_iter().filter_map(|(t, relief)| Some(Early::Ground(t.clone()?, relief))));
        }
    }
}

enum Stage {
    Away,
    Asked,
    Ready(Box<Read>),
    Here(Came),
    /// Its file cannot be used.
    Broken,
}

/// An object that has an area, as the game goes on.
struct Zone {
    file: String,
    /// The files of the areas that it came with.
    inside_of: Vec<String>,
    size: Option<(Vec3, Vec3)>,
    stage: Stage,
    /// What it shows, for the memory to be free when it goes.
    files: HashSet<String>,
}

/// What the runtime has to know of.
pub enum Happened {
    Came(String, Came, Vec<Solid>),
    Went(String, Came),
    Problem(String),
}

/// The areas of a running game.
#[derive(Default)]
pub struct Areas {
    zones: HashMap<u64, Zone>,
    reader: Option<Reader>,
    /// What the program has in its memory, not to be read again. (Without a program, as in tests,
    /// nobody has anything.)
    pub known: Option<Assets>,
    /// What was read, for the program to take: models and pictures, and what goes to the card.
    pub brought: Vec<(Assets, Vec<Early>)>,
    /// Files that perhaps nobody shows any more.
    pub left: HashSet<String>,
    /// The card is still getting what was read: what is ready waits for it.
    pub hold: bool,
}

impl Areas {
    pub fn knowing(known: Assets) -> Areas {
        Areas { known: Some(known), ..Default::default() }
    }

    /// The areas that are in the scene: their objects and their files.
    pub fn here(&self) -> Vec<(u64, String)> {
        self.zones.iter().filter(|(_, z)| matches!(z.stage, Stage::Here(_))).map(|(id, z)| (*id, z.file.clone())).collect()
    }

    /// Whether something that is about to come shows a file.
    pub fn expects(&self, file: &str) -> bool {
        self.zones.values().any(|z| matches!(z.stage, Stage::Ready(_)) && z.files.contains(file))
    }

    /// Brings what is near one of the eyes and takes away what is far from all of them. `start`: the
    /// game has not begun yet, so it waits for all that should already be there.
    pub fn update(&mut self, scene: &mut Scene, eyes: &[Vec3], project: &Path, start: bool) -> Vec<Happened> {
        let mut out = vec![];
        loop {
            self.follow(scene, project, &mut out);
            if self.zones.is_empty() {
                return out;
            }
            let came = self.step(scene, eyes, project, start, &mut out);
            // an area may have others inside of it
            if !(start && came) {
                return out;
            }
        }
    }

    /// Notices the objects with areas that are new, and the ones that are gone or hidden.
    fn follow(&mut self, scene: &mut Scene, project: &Path, out: &mut Vec<Happened>) {
        let named = |a: &Area| !a.scene.is_empty();
        let holders: Vec<(u64, Area)> = scene.entities.iter().filter_map(|e| Some((e.id, e.area.clone().filter(named)?))).filter(|(id, _)| scene.is_visible(*id)).collect();
        if holders.is_empty() && self.zones.is_empty() {
            return;
        }
        let on: HashMap<u64, &str> = holders.iter().map(|(id, a)| (*id, a.scene.as_str())).collect();
        let mut gone: Vec<u64> = self.zones.iter().filter(|(id, z)| on.get(id) != Some(&z.file.as_str())).map(|(id, _)| *id).collect();
        gone.sort_unstable();
        for id in gone {
            if let Some(mut zone) = self.zones.remove(&id) {
                self.leave(scene, &mut zone, out);
            }
        }
        for (id, area) in holders {
            if self.zones.contains_key(&id) {
                continue;
            }
            let above = self.zones.values().find(|z| matches!(&z.stage, Stage::Here(c) if c.members.contains(&id)));
            let inside_of: Vec<String> = above.map_or(vec![], |z| z.inside_of.iter().chain([&z.file]).cloned().collect());
            let size_of_other = self.zones.values().find(|z| z.file == area.scene).and_then(|z| z.size);
            let mut zone = Zone { inside_of, size: size_of_other, stage: Stage::Away, files: HashSet::new(), file: area.scene };
            if zone.inside_of.contains(&zone.file) {
                out.push(Happened::Problem(tr!("the area {} is inside of itself, without end: left out", "a área {} está dentro de si mesma, sem fim: ficou de fora", zone.file)));
                zone.stage = Stage::Broken;
            } else if zone.size.is_none() && area.by_distance {
                match read(project, &zone.file) {
                    Ok((s, _)) => zone.size = size(&s),
                    Err(e) => {
                        out.push(Happened::Problem(e));
                        zone.stage = Stage::Broken;
                    }
                }
            }
            self.zones.insert(id, zone);
        }
    }

    /// Returns whether something came.
    fn step(&mut self, scene: &mut Scene, eyes: &[Vec3], project: &Path, start: bool, out: &mut Vec<Happened>) -> bool {
        self.listen(out);
        let mut ids: Vec<u64> = self.zones.keys().copied().collect();
        ids.sort_unstable();
        let mut came = false;
        for id in ids {
            // (it may have gone with an area that has just left)
            let Some(area) = scene.get(id).and_then(|e| e.area.clone()) else { continue };
            let world = scene.world_matrix(id);
            let Some(mut zone) = self.zones.remove(&id) else { continue };
            // (an empty scene is where its object is)
            let size = zone.size.unwrap_or_default();
            let far = if area.by_distance { eyes.iter().map(|eye| away(*eye, &world, size)).fold(f32::INFINITY, f32::min) } else { 0.0 };
            let wanted = far <= area.near;
            // (without anybody to see it, nothing changes)
            let over = area.leave > 0.0 && far > area.leave.max(area.near) && !eyes.is_empty();
            let urgent = wanted && (start || area.by_distance && far <= 0.0);
            if over {
                self.leave(scene, &mut zone, out);
            }
            if wanted && matches!(zone.stage, Stage::Away) {
                let known = self.known.as_ref().map_or_else(|| Assets::new(project.to_path_buf()), Assets::share);
                let rapier = scene.physics_engine == crate::scene::PhysicsEngine::Rapier;
                let job = Job { holder: id, world, file: zone.file.clone(), rapier, known };
                let reader = self.reader.take().or_else(|| Reader::new(project.to_path_buf()));
                zone.stage = if reader.as_ref().is_some_and(|r| r.ask(job)) { Stage::Asked } else { Stage::Broken };
                self.reader = reader;
                if matches!(zone.stage, Stage::Broken) {
                    out.push(Happened::Problem(tr!("could not read {}", "não foi possível ler {}", zone.file)));
                }
            }
            self.zones.insert(id, zone);
            while urgent && self.zones.get(&id).is_some_and(|z| matches!(z.stage, Stage::Asked)) {
                self.listen(out);
                std::thread::sleep(std::time::Duration::from_micros(200));
            }
            // one at a time: each has a price
            let turn = urgent || !self.hold && !came;
            let Some(zone) = self.zones.get_mut(&id).filter(|z| turn && wanted && matches!(z.stage, Stage::Ready(_))) else { continue };
            if let Stage::Ready(read) = std::mem::replace(&mut zone.stage, Stage::Away) {
                let what = put(scene, read.scene, world);
                zone.stage = Stage::Here(what.clone());
                out.push(Happened::Came(zone.file.clone(), what, read.solids));
                came = true;
            }
        }
        came
    }

    /// Takes what the thread has read.
    fn listen(&mut self, out: &mut Vec<Happened>) {
        let Some(reader) = &self.reader else { return };
        loop {
            let (id, read) = match reader.take() {
                Ok(Some(read)) => read,
                Ok(None) => return,
                Err(()) => {
                    self.zones.values_mut().filter(|z| matches!(z.stage, Stage::Asked)).for_each(|z| z.stage = Stage::Broken);
                    return;
                }
            };
            let Some(zone) = self.zones.get_mut(&id).filter(|z| matches!(z.stage, Stage::Asked)) else { continue };
            match read {
                Ok(mut read) => {
                    out.extend(std::mem::take(&mut read.problems).into_iter().map(Happened::Problem));
                    zone.size = size(&read.scene);
                    zone.files = files_of(&read.scene);
                    if self.known.is_some() {
                        self.brought.push((read.assets.share(), std::mem::take(&mut read.early)));
                        // (until the program says that the card has it)
                        self.hold = true;
                    }
                    zone.stage = Stage::Ready(read);
                }
                Err(e) => {
                    out.push(Happened::Problem(e));
                    zone.stage = Stage::Broken;
                }
            }
        }
    }

    fn leave(&mut self, scene: &mut Scene, zone: &mut Zone, out: &mut Vec<Happened>) {
        if matches!(zone.stage, Stage::Broken) {
            return;
        }
        if let Stage::Here(came) = std::mem::replace(&mut zone.stage, Stage::Away) {
            take_away(scene, &came);
            out.push(Happened::Went(zone.file.clone(), came));
        }
        self.left.extend(std::mem::take(&mut zone.files));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::anim::{Key, Marker, Track};
    use crate::runtime::{InputState, LogLevel, LogLine, Runtime};
    use crate::scene::{BodyKind, ColliderShape, Joint, JointKind, Physics, PhysicsEngine, ScriptRef, Shape};

    /// A project with some scenes and scripts.
    struct World {
        dir: PathBuf,
        scene: Scene,
        logs: Vec<LogLine>,
    }

    impl World {
        /// `Main` has a sun and a Player with the camera.
        fn new(tag: &str) -> World {
            let dir = std::env::temp_dir().join(format!("cryo_areas_{tag}_{}", std::process::id()));
            std::fs::remove_dir_all(&dir).ok();
            ["scenes", "scripts", "models"].iter().for_each(|d| std::fs::create_dir_all(dir.join(d)).unwrap());
            let mut scene = Scene::empty();
            let player = scene.add_empty("Player");
            let camera = scene.add_camera();
            scene.get_mut(camera).unwrap().parent = Some(player);
            scene.add_light(LightKind::Directional);
            World { dir, scene, logs: vec![] }
        }
        fn script(&self, name: &str, text: &str) -> Option<ScriptRef> {
            let path = format!("scripts/{name}.cryo");
            std::fs::write(self.dir.join(&path), format!("script {name} {{\n{text}\n}}")).unwrap();
            Some(ScriptRef { path, props: Default::default() })
        }
        /// A scene with a cube somewhere, that says when it starts.
        fn part(&self, name: &str, at: Vec3) -> Scene {
            let mut s = Scene::empty();
            s.add_camera();
            s.add_light(LightKind::Directional);
            let id = s.add_mesh(Shape::Cube);
            let e = s.get_mut(id).unwrap();
            (e.name, e.position) = (format!("{name} Cube"), at);
            e.script = self.script(name, "on start() { emit(\"began\", self.name) }");
            self.keep(name, &s);
            s
        }
        fn keep(&self, name: &str, s: &Scene) {
            std::fs::write(self.dir.join(format!("scenes/{name}.cryoscene")), s.to_json()).unwrap();
        }
        fn area(&mut self, name: &str, at: Vec3) -> u64 {
            let id = self.scene.add_empty(name);
            let e = self.scene.get_mut(id).unwrap();
            (e.position, e.area) = (at, Some(Area { scene: format!("scenes/{name}.cryoscene"), ..Default::default() }));
            id
        }
        fn start(&mut self) -> Runtime {
            Runtime::start(&mut self.scene, &self.dir, &mut self.logs)
        }
        fn frames(&mut self, rt: &mut Runtime, n: usize) {
            for _ in 0..n {
                rt.update(&mut self.scene, &InputState::default(), 1.0 / 60.0, &mut self.logs);
            }
        }
        /// Goes on until something is as it should be; the other thread has its time.
        fn until(&mut self, rt: &mut Runtime, what: impl Fn(&World, &Runtime) -> bool) {
            for _ in 0..2000 {
                self.frames(rt, 1);
                if what(self, rt) {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            panic!("it never happened: {:?} {}", self.names(), rt.hud);
        }
        fn has(&self, name: &str) -> bool {
            self.scene.find_by_name(name).is_some()
        }
        fn names(&self) -> Vec<&str> {
            self.scene.entities.iter().map(|e| e.name.as_str()).collect()
        }
        fn go(&mut self, x: f32) {
            let id = self.scene.find_by_name("Player").unwrap();
            self.scene.get_mut(id).unwrap().position.x = x;
        }
        fn errors(&self) -> Vec<&str> {
            self.logs.iter().filter(|l| l.level == LogLevel::Error).map(|l| l.text.as_str()).collect()
        }
    }

    impl Drop for World {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.dir).ok();
        }
    }

    #[test]
    fn walking_from_one_area_to_the_other() {
        for engine in [PhysicsEngine::Classic, PhysicsEngine::Rapier] {
            let mut w = World::new(&format!("walk{engine:?}"));
            w.scene.physics_engine = engine;
            w.part("West", Vec3::new(-50.0, 0.0, 0.0));
            w.part("East", Vec3::new(50.0, 0.0, 0.0));
            w.area("West", Vec3::ZERO);
            w.area("East", Vec3::ZERO);
            let teller = w.scene.add_empty("Teller");
            w.scene.get_mut(teller).unwrap().script = w.script(
                "Teller",
                "var said = \"\"\n on began(who) { said += who + \".\" }\n on scene_added(f) { said += \"+\" + f + \" \" + scene.added(f) + \".\" }\n\
                 on scene_removed(f) { said += \"-\" + f + \" \" + scene.added(f) + \".\" }\n on update(dt) { hud(said) }",
            );
            w.go(-40.0);
            // it begins where one of them is
            let mut rt = w.start();
            assert!(w.has("West Cube") && !w.has("East Cube"), "{:?}", w.names());
            w.frames(&mut rt, 1);
            assert_eq!(rt.hud, "+scenes/West.cryoscene true.West Cube.");
            // in the middle of the way there is nothing but what was already there
            w.go(9.0);
            w.frames(&mut rt, 1);
            assert!(w.has("West Cube") && !w.has("East Cube"));
            // the other one comes with the game going on
            w.go(9.8);
            w.until(&mut rt, |w, _| w.has("East Cube"));
            assert!(w.has("West Cube"), "both are here for a while");
            w.go(12.0);
            w.frames(&mut rt, 2);
            assert!(!w.has("West Cube") && w.has("East Cube"));
            assert_eq!(rt.hud, "+scenes/West.cryoscene true.West Cube.+scenes/East.cryoscene true.East Cube.-scenes/West.cryoscene false.");
            // and back, faster than anyone reads
            w.go(-50.0);
            w.frames(&mut rt, 1);
            assert!(w.has("West Cube") && !w.has("East Cube"));
            // neither brought a camera or a sun
            assert_eq!(w.scene.entities.iter().filter(|e| e.camera.is_some()).count(), 1);
            assert_eq!(w.scene.entities.iter().filter(|e| e.light.is_some()).count(), 1);
            assert_eq!(w.errors(), Vec::<&str>::new());
        }
    }

    #[test]
    fn a_script_adds_a_scene_and_takes_it_away() {
        let mut w = World::new("add");
        w.part("Cave", Vec3::new(1.0, 2.0, 3.0));
        let id = w.scene.add_empty("Door");
        w.scene.get_mut(id).unwrap().script = w.script(
            "Door",
            "var cave = nil\n on start() { cave = scene.add(\"scenes/Cave.cryoscene\", vec3(100, 0, 0)) }\n on update(dt) { hud(scene.added(cave)) }\n\
             on scene_added(f) { if f == \"scenes/Cave.cryoscene\" and scene.added(f) { after(0.1, \"close\") } }\n on close() { cave.destroy() }",
        );
        let mut rt = w.start();
        assert!(!w.has("Cave Cube"));
        w.until(&mut rt, |w, _| w.has("Cave Cube"));
        let at = w.scene.get(w.scene.find_by_name("Cave Cube").unwrap()).unwrap().position;
        assert_eq!(at, Vec3::new(101.0, 2.0, 3.0));
        w.frames(&mut rt, 1);
        assert_eq!(rt.hud, "true");
        w.until(&mut rt, |w, _| !w.has("Cave Cube"));
        assert!(!w.has("Cave"));
        w.frames(&mut rt, 1);
        assert_eq!(rt.hud, "false");
        assert_eq!(w.errors(), Vec::<&str>::new());
    }

    #[test]
    fn what_an_area_brings_works_where_it_was_put() {
        let mut from = Scene::empty();
        let mut into = World::new("put").scene.clone();
        let camera = from.add_camera();
        let other_camera = from.add_camera();
        let base = from.add_mesh(Shape::Cube);
        let arm = from.add_mesh(Shape::Cube);
        from.get_mut(arm).unwrap().parent = Some(base);
        from.get_mut(base).unwrap().position = Vec3::X * 2.0;
        let mut body = Physics::new(BodyKind::Dynamic, ColliderShape::Box);
        body.joint = Some(Joint { other: base, ..Joint::new(JointKind::Hinge) });
        from.get_mut(arm).unwrap().physics = Some(body);
        let mut clip = Clip::new("Lift");
        clip.tracks = [(base, Property::Position), (base, Property::Rotation), (arm, Property::Position), (camera, Property::Position)]
            .into_iter()
            .map(|(entity, property)| Track { entity, property, keys: vec![Key::new(0.0, [2.0, 0.0, 0.0]), Key::new(1.0, [2.0, 720.0, 0.0])] })
            .collect();
        clip.markers = [other_camera, camera].map(|entity| Marker { t: 0.5, action: Action::Camera { entity } }).to_vec();
        from.animations.push(clip);

        let world = Mat4::from_rotation_translation(Quat::from_rotation_y(90f32.to_radians()), Vec3::new(10.0, 0.0, 0.0));
        let (main, before) = (into.main_camera().unwrap(), into.entities.len());
        let came = put(&mut into, from.clone(), world);
        assert_eq!(came.members.len(), 3, "its first camera stays out");
        assert_eq!((into.entities.len(), into.main_camera()), (before + 3, Some(main)));
        let [other_camera, base, arm] = came.members[..] else { panic!() };
        let at = |s: &Scene, id: u64| s.world_matrix(id).w_axis.truncate();
        let close = |a: Vec3, b: Vec3| assert!(a.distance(b) < 1e-3, "{a} {b}");
        close(at(&into, base), Vec3::new(10.0, 0.0, -2.0));
        assert_eq!(into.get(arm).unwrap().parent, Some(base));
        assert_eq!(into.get(arm).unwrap().physics.as_ref().unwrap().joint.as_ref().unwrap().other, base);
        // its clip moves it here and not where it was made
        let clip = into.animations[came.clips[0]].clone();
        assert_eq!(clip.tracks.iter().map(|t| t.entity).collect::<Vec<_>>(), [base, base, arm]);
        close(clip.tracks[0].keys[0].value.into(), Vec3::new(10.0, 0.0, -2.0));
        close(clip.tracks[1].keys[1].value.into(), Vec3::new(2.0, 810.0, 0.0));
        assert_eq!(clip.tracks[2].keys[0].value, [2.0, 0.0, 0.0], "inside of something it is where it was");
        assert!(matches!(clip.markers[..], [Marker { action: Action::Camera { entity: a }, .. }, Marker { action: Action::Camera { entity: b }, .. }] if (a, b) == (other_camera, main)));

        // the player keeps what they took, and what they left on something falls to the ground
        let player = into.find_by_name("Player").unwrap();
        into.get_mut(arm).unwrap().parent = Some(player);
        let hat = into.add_empty("Hat");
        into.get_mut(hat).unwrap().parent = Some(base);
        into.animations.push(Clip::new("Mine"));
        take_away(&mut into, &came);
        assert!(into.get(base).is_none() && into.get(arm).is_some() && into.get(other_camera).is_none());
        assert_eq!(into.get(hat).unwrap().parent, None);
        close(at(&into, hat), Vec3::new(10.0, 0.0, -2.0));
        // the place of its clip is free for the next one
        let came = put(&mut into, from, Mat4::IDENTITY);
        assert_eq!((came.clips[0], into.animations.len(), into.animations[1].name.as_str()), (0, 2, "Mine"));
    }

    #[test]
    fn areas_inside_of_areas_and_files_that_are_not_there() {
        let mut w = World::new("nested");
        // a house in a town; someone put the town in the house too
        let mut house = w.part("House", Vec3::ZERO);
        let mut town = w.part("Town", Vec3::ZERO);
        for (s, inside, at) in [(&mut town, "House", 5.0), (&mut house, "Town", 1.0)] {
            let id = s.add_empty(inside);
            let e = s.get_mut(id).unwrap();
            (e.position.x, e.area) = (at, Some(Area { scene: format!("scenes/{inside}.cryoscene"), ..Default::default() }));
        }
        w.keep("House", &house);
        w.keep("Town", &town);
        w.area("Town", Vec3::X * 10.0);
        w.area("Nowhere", Vec3::ZERO);
        let mut rt = w.start();
        assert_eq!(w.names().iter().filter(|n| n.ends_with(" Cube")).count(), 2, "{:?}", w.names());
        assert_eq!(w.scene.get(w.scene.find_by_name("House Cube").unwrap()).unwrap().position.x, 15.0);
        w.frames(&mut rt, 5);
        assert_eq!(w.errors().len(), 2, "each says it once: {:?}", w.errors());
        // the house goes with the town
        w.go(500.0);
        w.frames(&mut rt, 2);
        assert!(!w.has("Town Cube") && !w.has("House Cube") && !w.has("House"), "{:?}", w.names());
    }

    #[test]
    fn hiding_the_object_of_an_area_takes_the_area_away() {
        let mut w = World::new("hide");
        w.part("Fair", Vec3::ZERO);
        let id = w.area("Fair", Vec3::ZERO);
        w.scene.get_mut(id).unwrap().visible = false;
        let mut rt = w.start();
        assert!(!w.has("Fair Cube"));
        w.scene.get_mut(id).unwrap().visible = true;
        w.frames(&mut rt, 1);
        assert!(w.has("Fair Cube"), "the player is in the middle of it: the game waited");
        w.scene.get_mut(id).unwrap().visible = false;
        w.frames(&mut rt, 1);
        assert!(!w.has("Fair Cube"));
    }

    #[test]
    fn how_far_a_place_is_from_an_area() {
        let mut s = Scene::empty();
        assert_eq!(size(&s), None);
        s.add_camera();
        assert_eq!(size(&s), None);
        let id = s.add_mesh(Shape::Cube);
        let e = s.get_mut(id).unwrap();
        (e.position, e.scale) = (Vec3::X * 10.0, Vec3::new(4.0, 2.0, 2.0));
        let bounds = size(&s).unwrap();
        assert_eq!(bounds, (Vec3::new(8.0, -1.0, -1.0), Vec3::new(12.0, 1.0, 1.0)));
        assert_eq!(away(Vec3::X * 9.0, &Mat4::IDENTITY, bounds), 0.0);
        assert_eq!(away(Vec3::X * 5.0, &Mat4::IDENTITY, bounds), 3.0);
        // twice as large, in another place
        let world = Mat4::from_scale_rotation_translation(Vec3::splat(2.0), Quat::IDENTITY, Vec3::X * 100.0);
        assert!((away(Vec3::ZERO, &world, bounds) - 116.0).abs() < 1e-3);
    }
}
