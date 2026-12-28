//! Imported assets: 3D models (.obj, .gltf, .glb, .fbx) and textures (.png, .jpg, .dds, .ktx2).

use glam::{Mat3, Mat4, Vec2, Vec3};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use crate::morph::{self, Bend, Morph, Stage};
use crate::skel::{Channel, SkClip, Skeleton, Skin, SkinData, Target};
use crate::texcomp::HOLE;
use std::sync::Arc;

pub const MODEL_EXTS: &[&str] = &["obj", "gltf", "glb", "fbx", "terrain"];
pub const IMAGE_EXTS: &[&str] = &["png", "jpg", "jpeg", "dds", "ktx2"];
pub const SOUND_EXTS: &[&str] = &["wav", "ogg", "mp3"];

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

pub fn next_id() -> u64 {
    NEXT_ID.fetch_add(1, Ordering::Relaxed)
}

pub fn ext_of(path: &str) -> String {
    Path::new(path).extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase()
}

pub struct TextureData {
    pub id: u64,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    /// Already block-compressed for the graphics card (`.dds` / `.ktx2` files).
    pub gpu: Option<Arc<crate::texcomp::GpuTexture>>,
    /// What there is past its edges, sideways and up and down.
    pub past_edge: [PastEdge; 2],
    /// Of a relief map: its green says how much the surface looks down (the way of DirectX), and
    /// not up (the way of OpenGL and glTF, and the one here unless something tells otherwise).
    pub green_down: bool,
    /// Compressed before the card asks for it, that takes it from here.
    pub ready: std::sync::Mutex<Option<crate::texcomp::Ready>>,
}

/// What a surface shows where its texture coordinates leave the picture.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum PastEdge {
    #[default]
    Repeat,
    Mirror,
    /// The colour of the edge goes on.
    Stretch,
}

impl TextureData {
    pub fn new(width: u32, height: u32, rgba: Vec<u8>) -> Self {
        TextureData { id: next_id(), width, height, rgba, gpu: None, past_edge: Default::default(), green_down: false, ready: Default::default() }
    }
}

/// Part of a model with a single material.
pub struct SubMesh {
    /// Interleaved: position (3), normal (3), uv (2).
    pub vertices: Vec<f32>,
    pub indices: Vec<u32>,
    /// Joints and weights, when the sub-mesh follows a skeleton.
    pub skin: Option<Arc<SkinData>>,
    /// What each morph does to it, before the skeleton moves it.
    pub bends: Vec<Bend>,
    pub material: Material,
}

/// How a surface looks.
#[derive(Clone)]
pub struct Material {
    pub color: [f32; 3],
    /// Multiplies the colour, point by point.
    pub texture: Option<Arc<TextureData>>,
    /// Tangent-space normal map: small surface detail that catches the light, and how strong it is.
    pub normal: Option<Arc<TextureData>>,
    pub normal_scale: f32,
    /// Surface finish: roughness 0 (mirror) to 1 (chalk), negative = take it from the entity's
    /// Shininess; metallic 0 to 1.
    pub rough: f32,
    pub metal: f32,
    /// The finish point by point: red is how much of the light of the surroundings gets there
    /// (little in cracks), green multiplies the roughness and blue the metal.
    pub finish: Option<Arc<TextureData>>,
    /// Light the surface gives off by itself (screens, lamps, embers), in linear colour, and the
    /// picture that multiplies it.
    pub emissive: [f32; 3],
    pub glow: Option<Arc<TextureData>>,
    /// 1 is solid; less lets what is behind show through (glass, liquids).
    pub opacity: f32,
    /// Shows its colour as it is, whatever the light.
    pub unlit: bool,
    /// A second texture that takes over on steep slopes (terrains).
    pub blend: Option<Arc<Blend>>,
    /// What is painted over all that (terrains too).
    pub layers: Option<Arc<Layers>>,
    /// Both sides of its faces take the light the same way: blades of grass.
    pub thin: bool,
}

impl Material {
    pub fn see_through(&self) -> bool {
        self.opacity < 0.999
    }
}

impl Default for Material {
    fn default() -> Self {
        Material {
            color: [1.0; 3],
            texture: None,
            normal: None,
            normal_scale: 1.0,
            rough: -1.0,
            metal: 0.0,
            finish: None,
            emissive: [0.0; 3],
            glow: None,
            opacity: 1.0,
            unlit: false,
            blend: None,
            layers: None,
            thin: false,
        }
    }
}

/// The texture of steep ground, mixed in by the slope of the surface.
pub struct Blend {
    pub texture: Option<Arc<TextureData>>,
    pub normal: Option<Arc<TextureData>>,
    /// Height of the surface normal where the two textures are half and half.
    pub steep: f32,
    /// Texture coordinates of the second texture, relative to the first.
    pub uv_scale: f32,
}

/// Pictures painted over a surface, each where a map says.
pub struct Layers {
    pub id: u64,
    /// Changes when what is painted does.
    pub version: u64,
    pub looks: Vec<LayerLook>,
    pub map: crate::terrain::Map,
    /// How much of the map goes by in one of the texture coordinates of the surface; its middle is
    /// where they are 0.
    pub across: [f32; 2],
}

#[derive(Clone)]
pub struct LayerLook {
    pub texture: Option<Arc<TextureData>>,
    pub relief: Option<Arc<TextureData>>,
    pub color: [f32; 3],
    pub rough: f32,
    /// Its texture coordinates, relative to the ones of the surface.
    pub uv_scale: f32,
}

pub struct ModelData {
    pub id: u64,
    /// Changes when the vertices change (animated models keep their id).
    pub version: u64,
    /// Joints, morphs and animation clips.
    pub skeleton: Option<Arc<Skeleton>>,
    pub subs: Vec<SubMesh>,
    pub center: Vec3,
    pub half: Vec3,
    pub triangles: usize,
    /// Simpler versions for when the model is small on screen (level of detail), coarsest last.
    pub lods: Vec<Arc<ModelData>>,
    /// Height field of a terrain (`.terrain` models), for its collider.
    pub terrain: Option<Arc<crate::terrain::Heightfield>>,
    /// What grows on a terrain.
    pub plants: Option<Arc<crate::plants::Sowing>>,
    /// What went wrong with parts of its file, for the Console.
    pub notes: Vec<String>,
}

impl ModelData {
    /// Whether bones move some of it.
    pub fn has_bones(&self) -> bool {
        self.skeleton.as_ref().is_some_and(|sk| !sk.skins.is_empty())
    }
}

/// Cache of assets loaded from disk (CPU side; the GPU side is filled by the renderer).
pub struct Assets {
    pub project_dir: PathBuf,
    models: HashMap<String, Option<Arc<ModelData>>>,
    textures: HashMap<String, Option<Arc<TextureData>>>,
    /// Pictures of decals already asked for.
    decals: HashMap<String, DecalPictures>,
    /// Meshes being edited in the engine: shown instead of the file on disk.
    pub overrides: HashMap<String, Arc<ModelData>>,
    /// Loading errors not yet shown in the Console.
    pub errors: Vec<String>,
    /// Animated models in their current pose, per entity.
    posed: HashMap<u64, (PoseKey, Arc<ModelData>)>,
    card_poses: HashMap<u64, (PoseKey, CardPose)>,
    /// What grows on the terrains, as it is drawn.
    bunches: crate::plants::Bunches,
    /// The triangles of models with a Mesh collider, by the model and its version.
    solids: HashMap<(u64, u64), Arc<crate::physics::Tris>>,
    /// The files of what is loaded, to know when they change.
    pub watch: crate::rereading::Watch,
}

type PoseKey = u64;

/// What the graphics card poses a model with.
#[derive(Clone)]
pub struct CardPose {
    /// The matrices of its joints, by skin.
    pub joints: Arc<Vec<Vec<Mat4>>>,
    /// The weights of its morphs, if any of them does something.
    pub morphs: Option<Arc<Vec<f32>>>,
}

/// The picture of a decal and its relief.
type DecalPictures = (Option<Arc<TextureData>>, Option<Arc<TextureData>>);

/// What is known about each clip of every rigged model loaded (by project path): its length,
/// for state machines that wait for part of a clip, and where its root bone goes, for root motion.
static CLIPS: std::sync::OnceLock<std::sync::Mutex<HashMap<String, Vec<ClipInfo>>>> = std::sync::OnceLock::new();

/// Root positions are sampled this many times a second.
const ROOT_RATE: f32 = 60.0;

struct ClipInfo {
    name: String,
    duration: f32,
    /// Model-space position of the root bone, sampled at `ROOT_RATE` (empty without a root).
    root: Vec<Vec3>,
}

/// Remembers the clips of a model loaded from `rel` (done by `Assets::model`).
pub fn register_clips(rel: &str, model: &ModelData) {
    let Some(sk) = &model.skeleton else { return };
    let root = sk.root_joint();
    let list = sk
        .clips
        .iter()
        .enumerate()
        .map(|(ci, c)| {
            let samples = match root {
                Some(r) => {
                    let n = (c.duration * ROOT_RATE).ceil().max(1.0) as usize;
                    (0..=n).map(|i| sk.globals(&sk.locals(Some(ci), (i as f32 / ROOT_RATE).min(c.duration)))[r].w_axis.truncate()).collect()
                }
                None => vec![],
            };
            ClipInfo { name: c.name.clone(), duration: c.duration, root: samples }
        })
        .collect();
    if let Ok(mut map) = CLIPS.get_or_init(Default::default).lock() {
        map.insert(rel.to_string(), list);
    }
}

/// Length of a clip of a model loaded before (`None` if unknown).
pub fn clip_duration(model: &str, clip: &str) -> Option<f32> {
    let map = CLIPS.get()?.lock().ok()?;
    map.get(model)?.iter().find(|c| c.name == clip).map(|c| c.duration)
}

/// How far the root bone of a clip travels between two clock times (model space), counting
/// every loop in between when it repeats. `None` if the clip or its root is unknown.
pub fn root_motion_delta(model: &str, clip: &str, t0: f32, t1: f32, looping: bool) -> Option<Vec3> {
    let map = CLIPS.get()?.lock().ok()?;
    let c = map.get(model)?.iter().find(|c| c.name == clip)?;
    if c.root.len() < 2 || c.duration <= 0.0 {
        return None;
    }
    let at = |t: f32| -> Vec3 {
        let f = (t.clamp(0.0, c.duration) * ROOT_RATE).min((c.root.len() - 1) as f32);
        let i = f.floor() as usize;
        let j = (i + 1).min(c.root.len() - 1);
        c.root[i].lerp(c.root[j], f - i as f32)
    };
    if !looping {
        return Some(at(t1) - at(t0));
    }
    let d = c.duration;
    let (n0, n1) = ((t0 / d).floor(), (t1 / d).floor());
    let lap = at(d) - at(0.0);
    Some(lap * (n1 - n0) + at(t1 - n1 * d) - at(t0 - n0 * d))
}

impl Assets {
    /// The same models and pictures, without what is only for drawing.
    pub fn share(&self) -> Assets {
        Assets { models: self.models.clone(), textures: self.textures.clone(), decals: self.decals.clone(), ..Assets::empty(self.project_dir.clone()) }
    }

    /// Takes what is in others and not here.
    pub fn accept(&mut self, others: Assets) {
        for (name, s) in others.watch.sources {
            self.watch.sources.entry(name).or_insert(s);
        }
        for (name, m) in others.models {
            self.models.entry(name).or_insert(m);
        }
        for (name, t) in others.textures {
            self.textures.entry(name).or_insert(t);
        }
        for (name, d) in others.decals {
            self.decals.entry(name).or_insert(d);
        }
    }

    /// Only what has one of these names.
    pub fn only(mut self, names: &std::collections::HashSet<String>) -> Assets {
        self.models.retain(|name, _| names.contains(name));
        self.watch.sources.retain(|name, _| names.contains(name));
        self.textures.retain(|name, _| names.contains(name));
        self.decals.retain(|name, _| names.contains(name));
        self
    }

    /// Lets go of a file that nothing shows any more, to be read again if something does.
    pub fn forget(&mut self, rel: &str) {
        self.watch.sources.remove(rel);
        if self.models.remove(rel).is_some() {
            crate::skel::forget(&self.project_dir.join(rel));
        }
        self.textures.remove(rel);
        self.decals.remove(rel);
    }

    /// The pictures that are here.
    pub fn pictures(&self) -> std::collections::HashSet<u64> {
        let models = self.models.values().flatten().flat_map(|m| crate::render::pictures_of(m)).map(|(t, _)| t.id);
        models.chain(self.textures.values().flatten().map(|t| t.id)).collect()
    }

    /// Gives every Mesh collider the triangles of its model, and every model of the scene its box.
    /// Returns what there is to warn about.
    pub fn colliders(&mut self, scene: &mut crate::scene::Scene) -> Vec<String> {
        let mut warnings = vec![];
        // (the same model is the same triangles, many times and while somebody has them)
        self.solids.retain(|_, t| Arc::strong_count(t) > 1);
        for e in &mut scene.entities {
            let Some(m) = &mut e.mesh else { continue };
            let model = m.model.as_ref().and_then(|path| self.model(path));
            if let Some(model) = &model {
                m.model_bounds = Some((model.center.to_array(), model.half.to_array()));
            }
            let Some(p) = &mut e.physics else { continue };
            p.mesh = None;
            if p.collider != crate::scene::ColliderShape::Mesh {
                continue;
            }
            p.terrain = None;
            let Some(model) = model else { continue };
            if let Some(field) = &model.terrain {
                p.terrain = Some(field.clone());
                continue;
            }
            let count: usize = model.subs.iter().map(|s| s.indices.len() / 3).sum();
            if count > 60_000 {
                warnings.push(tr!(
                    "{}: the model has {count} triangles, too many for a Mesh collider (60000); using a box.",
                    "{}: o modelo tem {count} triângulos, demais para um colisor de Malha (60000); usando caixa.",
                    e.name
                ));
                continue;
            }
            let triangles = || {
                let corner = |s: &SubMesh, i: u32| Vec3::from_slice(&s.vertices[i as usize * 8..][..3]);
                model.subs.iter().flat_map(|s| s.indices.chunks_exact(3).map(move |t| [corner(s, t[0]), corner(s, t[1]), corner(s, t[2])])).collect()
            };
            p.mesh = Some(self.solids.entry((model.id, model.version)).or_insert_with(|| Arc::new(triangles())).clone());
        }
        warnings
    }

    pub fn new(project_dir: PathBuf) -> Self {
        // compressed textures are cached in the project; an exported game keeps them in the
        // player's settings folder (its own folder may be read-only)
        let cache = if project_dir.join(crate::project::GAME_CONFIG).is_file() {
            let name: String =
                crate::project::project_key(&project_dir).chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
            crate::settings::settings_dir().map(|d| d.join("texture-cache").join(name))
        } else {
            Some(project_dir.join(".cryo").join("textures"))
        };
        if let Some(c) = cache {
            crate::texcomp::set_cache_dir(c);
        }
        Assets::empty(project_dir)
    }

    fn empty(project_dir: PathBuf) -> Assets {
        Assets { project_dir, models: HashMap::new(), textures: HashMap::new(), decals: HashMap::new(), overrides: HashMap::new(), errors: vec![], posed: HashMap::new(), card_poses: HashMap::new(), bunches: Default::default(), solids: HashMap::new(), watch: Default::default() }
    }

    /// A model already loaded (never loads anything).
    pub fn cached_model(&self, rel: &str) -> Option<Arc<ModelData>> {
        self.models.get(rel).cloned().flatten()
    }

    pub fn model(&mut self, rel: &str) -> Option<Arc<ModelData>> {
        if let Some(m) = self.overrides.get(rel) {
            return Some(m.clone());
        }
        if let Some(m) = self.models.get(rel) {
            return m.clone();
        }
        let path = self.project_dir.join(rel);
        let (loaded, sources) = crate::rereading::noting(&path, || load_model(&path));
        self.watch.sources.insert(rel.to_string(), sources);
        let loaded = match loaded {
            Ok(m) => {
                self.errors.extend(m.notes.iter().map(|note| format!("{rel}: {note}")));
                register_clips(rel, &m);
                let m = Arc::new(m);
                crate::ragdoll::remember(&self.project_dir.join(rel), &m);
                crate::skel::remember(&self.project_dir.join(rel), m.skeleton.clone());
                Some(m)
            }
            Err(e) => {
                self.errors.push(format!("{rel}: {e}"));
                None
            }
        };
        self.models.insert(rel.to_string(), loaded.clone());
        loaded
    }

    pub fn texture(&mut self, rel: &str) -> Option<Arc<TextureData>> {
        if let Some(t) = self.textures.get(rel) {
            return t.clone();
        }
        let path = self.project_dir.join(rel);
        let (loaded, sources) = crate::rereading::noting(&path, || load_texture(&path));
        self.watch.sources.insert(rel.to_string(), sources);
        let loaded = match loaded {
            Ok(t) => Some(Arc::new(t)),
            Err(e) => {
                self.errors.push(format!("{rel}: {e}"));
                None
            }
        };
        self.textures.insert(rel.to_string(), loaded.clone());
        loaded
    }

    /// What grows on a terrain around a place (in the space of the terrain), as it is drawn.
    pub fn sown(&mut self, terrain: &str, sowing: &crate::plants::Sowing, eye: Vec3) -> Vec<crate::plants::Sown> {
        let models: Vec<_> = sowing.kinds.iter().map(|p| self.plant(terrain, &p.model)).collect();
        self.bunches.around(sowing, &models, eye)
    }

    /// The model of a plant: a ready one, or a file beside the terrain.
    pub fn plant(&mut self, terrain: &str, name: &str) -> Option<Arc<ModelData>> {
        crate::plants::ready(name).or_else(|| if name.is_empty() { None } else { self.model(&crate::clips::follow(terrain, name)) })
    }

    /// The picture of a decal and its relief, if it has one: a ready one, or a file of the project
    /// (with the relief of `sign.png` in `sign_n.png`).
    pub fn decal(&mut self, name: &str) -> DecalPictures {
        if name.is_empty() {
            return (None, None);
        }
        if let Some(known) = self.decals.get(name) {
            return known.clone();
        }
        let made = match crate::decal::paint(name) {
            Some((picture, relief)) => (Some(Arc::new(picture)), relief.map(Arc::new)),
            None => {
                let beside = name.rsplit_once('.').and_then(|(stem, ext)| {
                    let files = [ext, "png", "jpg", "jpeg", "dds", "ktx2"].map(|ext| format!("{stem}_n.{ext}"));
                    files.into_iter().find(|f| self.project_dir.join(f).is_file())
                });
                (self.texture(name), beside.and_then(|f| self.texture(&f)))
            }
        };
        self.decals.insert(name.to_string(), made.clone());
        made
    }

    /// Names of the animation clips inside a model (empty when it has no skeleton).
    pub fn clip_names(&mut self, rel: &str) -> Vec<String> {
        self.model(rel)
            .and_then(|m| m.skeleton.as_ref().map(|s| s.clips.iter().map(|c| c.name.clone()).collect()))
            .unwrap_or_default()
    }

    /// Names of the morphs of a model.
    pub fn morph_names(&mut self, rel: &str) -> Vec<String> {
        let model = self.model(rel);
        model.iter().filter_map(|m| m.skeleton.as_ref()).flat_map(|sk| &sk.morphs).map(|m| m.name.clone()).collect()
    }

    /// The entity's current pose, for the graphics card to put the model in it.
    /// `None` for models without a skeleton, or with more joints than the shader takes.
    /// `world` lets inverse kinematics look at the scene (feet on the ground).
    pub fn card_pose(
        &mut self,
        entity: u64,
        base: &Arc<ModelData>,
        m: &crate::scene::MeshRenderer,
        world: Option<&crate::pose::World>,
    ) -> Option<CardPose> {
        let sk = base.skeleton.as_ref()?;
        if sk.skins.iter().any(|s| s.joints.len() > crate::render::MAX_JOINTS) {
            return None;
        }
        let key = crate::pose::key(base.id, m, world);
        if let Some((_, pose)) = self.card_poses.get(&entity).filter(|(k, _)| *k == key) {
            return Some(pose.clone());
        }
        let weights = crate::pose::morphs(sk, m);
        let pose = CardPose {
            joints: Arc::new(sk.skin_matrices(&crate::pose::globals(sk, m, world))),
            morphs: weights.iter().any(|w| *w != 0.0).then(|| Arc::new(weights)),
        };
        if self.card_poses.len() > 2048 {
            self.card_poses.clear();
        }
        self.card_poses.insert(entity, (key, pose.clone()));
        Some(pose)
    }

    /// The model in the pose asked by the entity's mesh component (skeletal animation).
    /// Models without a skeleton are returned as they are.
    pub fn posed(&mut self, entity: u64, base: &Arc<ModelData>, m: &crate::scene::MeshRenderer, world: Option<&crate::pose::World>) -> Arc<ModelData> {
        let Some(sk) = &base.skeleton else { return base.clone() };
        let key = crate::pose::key(base.id, m, world);
        let (id, version) = match self.posed.get(&entity) {
            Some((k, model)) if *k == key => return model.clone(),
            Some((_, model)) => (model.id, model.version + 1),
            None => (next_id(), 0),
        };
        let mats = sk.skin_matrices(&crate::pose::globals(sk, m, world));
        let weights = crate::pose::morphs(sk, m);
        let subs = base
            .subs
            .iter()
            .map(|s| {
                let mut vertices = s.vertices.clone();
                match (&s.skin, morph::sum(&s.bends, &weights, vertices.len() / 8)) {
                    (Some(skin), Some(moves)) => skin.bent(&moves).apply(&mats, &mut vertices),
                    (Some(skin), None) => skin.apply(&mats, &mut vertices),
                    (None, Some(moves)) => {
                        for (v, m) in vertices.chunks_exact_mut(8).zip(moves) {
                            v.iter_mut().zip(m[0].to_array().into_iter().chain(m[1].to_array())).for_each(|(v, by)| *v += by);
                        }
                    }
                    (None, None) => {}
                }
                // already in its pose: drawn like any static mesh
                SubMesh { vertices, indices: s.indices.clone(), skin: None, bends: vec![], material: s.material.clone() }
            })
            .collect();
        let model = Arc::new(ModelData {
            id,
            version,
            skeleton: base.skeleton.clone(),
            subs,
            center: base.center,
            half: base.half,
            triangles: base.triangles,
            lods: vec![],
            terrain: None,
            plants: None,
            notes: vec![],
        });
        if self.posed.len() > 512 {
            self.posed.clear();
        }
        self.posed.insert(entity, (key, model.clone()));
        model
    }

    /// Forgets an asset so it is read from disk again (after re-importing), and the models with clips of it.
    pub fn invalidate(&mut self, rel: &str) {
        let takes = |name: &str, m: &ModelData| m.skeleton.iter().flat_map(|sk| &sk.files).any(|f| crate::clips::follow(name, f) == rel);
        let Assets { models, watch, .. } = self;
        models.retain(|name, m| {
            let stays = name != rel && !m.as_ref().is_some_and(|m| takes(name, m));
            if !stays {
                watch.sources.remove(name);
            }
            stays
        });
        self.watch.sources.remove(rel);
        self.textures.remove(rel);
        self.decals.clear();
    }
}

pub fn load_texture(path: &Path) -> Result<TextureData, String> {
    crate::rereading::opened(path);
    let ext = ext_of(&path.to_string_lossy());
    if ext == "dds" || ext == "ktx2" {
        let bytes = std::fs::read(path).map_err(|e| tr!("could not read ({e})", "não foi possível ler ({e})"))?;
        let gpu = if ext == "dds" { crate::texcomp::load_dds(&bytes)? } else { crate::texcomp::load_ktx2(&bytes)? };
        let (w, h, data) = &gpu.levels[0];
        let plain = TextureData::new(*w, *h, crate::texcomp::decode(gpu.format, data, *w, *h)?);
        return Ok(TextureData { gpu: Some(Arc::new(gpu)), green_down: named_dx(path), ..plain });
    }
    let img = image::open(path).map_err(|e| tr!("invalid image ({e})", "imagem inválida ({e})"))?;
    let img = if img.width().max(img.height()) > 4096 {
        img.resize(4096, 4096, image::imageops::FilterType::Triangle)
    } else {
        img
    };
    let rgba = enlarge_small(img.to_rgba8());
    let green_down = named_dx(path) || of_old_examples(path);
    Ok(TextureData { green_down, ..TextureData::new(rgba.width(), rgba.height(), rgba.into_raw()) })
}

/// Whether the name of a relief map says that it was made the way of DirectX: the sites that have
/// both kinds call them `Rock_NormalDX` and `Rock_NormalGL`, or `rock_nor_dx` and `rock_nor_gl`.
fn named_dx(path: &Path) -> bool {
    let name = path.file_stem().unwrap_or_default().to_string_lossy().to_lowercase();
    ["normaldx", "_dx", "-dx", " dx", "directx"].iter().any(|mark| name.contains(mark))
}

/// The relief maps of the examples (how long the files are, and a number that sums up what is in
/// them): they are made the way of DirectX, like the engine read them all until 0.27.
const OLD_RELIEF: [(u64, u64); 24] = [
    (109773, 0x5be190550ebbdab5), (473664, 0x408989f1db00779d), (183770, 0x5190ffd0d8ee1021), (514709, 0x805cd580739d13e4),
    (211618, 0x9a1dfda1a8c5f3ca), (783690, 0x840857df27fad283), (61512, 0xac1a2ce0073c33e3), (243584, 0x1581a540c116af44),
    (49173, 0x369c5cd058cc9c12), (75608, 0x1cbd27b3081282ce), (450096, 0x281c6b2e4f655982), (87894, 0x069224680d59b0e1),
    (442434, 0x59ebfc2058dc47f8), (411608, 0x25d9648ddbb7e556), (198261, 0x9661863843ae8881), (548948, 0x9d892c3ecf4c543d),
    (373378, 0x3f13d44fee44975e), (4488866, 0x40a7c065797ef7a6), (405773, 0x6b22787429b54b5d), (635399, 0x4bc169987c345afe),
    (245231, 0xf86d5e0541d3f845), (886450, 0x9e2341f2f3734d06), (230395, 0x1b207cfa7716cc3d), (3934376, 0x586527b74c20026b),
];

/// Whether a file is one of `OLD_RELIEF`: projects made from the examples have copies of them.
pub fn of_old_examples(path: &Path) -> bool {
    let long = std::fs::metadata(path).map_or(0, |m| m.len());
    let Some((_, sum)) = OLD_RELIEF.iter().find(|old| old.0 == long) else { return false };
    let bytes = std::fs::read(path).unwrap_or_default();
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h: u64, b| (h ^ *b as u64).wrapping_mul(0x100_0000_01b3)) == *sum
}

/// Pictures smaller than 512 pixels are enlarged once, when loaded: stretched over a wall by
/// the graphics card they would show their pixels as blurry squares. Photos and painted
/// textures are enlarged smoothly (Catmull-Rom); pixel art (few colours) keeps hard pixels.
pub fn enlarge_small(img: image::RgbaImage) -> image::RgbaImage {
    let (w, h) = img.dimensions();
    let side = w.max(h);
    if side == 0 || side >= 512 {
        return img;
    }
    let mut f = 2;
    while side * f < 512 && f < 16 {
        f *= 2;
    }
    let filter = if is_pixel_art(&img) { image::imageops::FilterType::Nearest } else { image::imageops::FilterType::CatmullRom };
    image::imageops::resize(&img, w * f, h * f, filter)
}

/// Few distinct colours in a small picture: drawn pixel by pixel on purpose.
pub fn is_pixel_art(img: &image::RgbaImage) -> bool {
    if img.width().max(img.height()) > 256 {
        return false;
    }
    let mut seen = std::collections::HashSet::new();
    for p in img.pixels() {
        seen.insert(p.0);
        if seen.len() > 48 {
            return false;
        }
    }
    true
}

pub fn load_model(path: &Path) -> Result<ModelData, String> {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
    let (mut terrain, mut plants) = (None, None);
    let mut notes = vec![];
    let (subs, skeleton) = match ext.as_str() {
        "obj" => (load_obj(path)?, None),
        "gltf" | "glb" => load_gltf(path, &mut notes)?,
        "fbx" => crate::fbx::load(path, &mut notes)?,
        "terrain" => {
            let (field, subs, sowing) = crate::terrain::load(path)?;
            (terrain, plants) = (Some(Arc::new(field)), sowing);
            (subs, None)
        }
        other => return Err(tr!("format `.{other}` is not supported (use .obj, .gltf, .glb, .fbx or .terrain)", "o formato `.{other}` não é aceito (use .obj, .gltf, .glb, .fbx ou .terrain)")),
    };
    let mut model = model_of(subs)?;
    model.notes = notes;
    if terrain.is_some() {
        (model.terrain, model.plants) = (terrain, plants);
        return Ok(model);
    }
    if model.subs.iter().any(|s| s.skin.is_some() || !s.bends.is_empty()) {
        model.skeleton = skeleton.map(|mut sk| {
            morph::measure(&mut sk, &model.subs);
            Arc::new(sk)
        });
    }
    if model.triangles > 2500 {
        // detailed models get two simpler versions for when they are far away; animated ones keep
        // their joints and weights, so the simpler versions move the same way
        for cells in [36.0, 14.0] {
            if let Some(lod) = simplify(&model, cells) {
                if lod.triangles * 10 < model.triangles * 8 {
                    model.lods.push(Arc::new(lod));
                }
            }
        }
    }
    Ok(model)
}

/// What moves in a file, for the ones that take clips from it.
pub fn movers(path: &Path) -> Result<Skeleton, String> {
    match ext_of(&path.to_string_lossy()).as_str() {
        "fbx" => crate::fbx::movers(path),
        "gltf" | "glb" => {
            let (doc, buffers) = open_gltf(path).map_err(invalid_gltf)?;
            Ok(read_skeleton(&doc, &buffers).0)
        }
        other => Err(tr!("format `.{other}` has no clips (use .fbx, .glb or .gltf)", "o formato `.{other}` não tem clipes (use .fbx, .glb ou .gltf)")),
    }
}

/// Whether a glTF has clips and no meshes.
pub fn is_bare(path: &Path) -> bool {
    std::fs::read(path).ok().and_then(|bytes| gltf::Gltf::from_slice_without_validation(&bytes).ok()).is_some_and(|f| {
        let root = f.document.as_json();
        root.meshes.is_empty() && !root.animations.is_empty()
    })
}

/// A coarser copy of a model by vertex clustering: vertices in the same cell of a grid
/// (`cells` across the longest side) are merged and triangles that collapse are dropped.
pub fn simplify(model: &ModelData, cells: f32) -> Option<ModelData> {
    let size = (model.half * 2.0).max_element().max(1e-4) / cells;
    let origin = model.center - model.half;
    let mut subs = vec![];
    for s in &model.subs {
        // cell -> (sum of position, normal and uv, count); skinned vertices also sum their
        // rest position and normal, and pool the weight each joint has
        let mut cell_of: HashMap<(i32, i32, i32), usize> = HashMap::new();
        let mut acc: Vec<([f32; 8], f32)> = vec![];
        let mut rest: Vec<(Vec3, Vec3, Vec<(u16, f32)>)> = vec![];
        let mut remap = Vec::with_capacity(s.vertices.len() / 8);
        for (vi, v) in s.vertices.chunks_exact(8).enumerate() {
            let p = (Vec3::new(v[0], v[1], v[2]) - origin) / size;
            // the normal is part of the key, so hard edges between faces survive
            let n = Vec3::new(v[3], v[4], v[5]);
            let axis: usize = if n.x.abs() > n.y.abs() && n.x.abs() > n.z.abs() { 0 } else if n.y.abs() > n.z.abs() { 1 } else { 2 };
            let side = axis as i32 * 2 + (n[axis] < 0.0) as i32;
            let key = (p.x.floor() as i32 * 8 + side, p.y.floor() as i32, p.z.floor() as i32);
            let i = *cell_of.entry(key).or_insert_with(|| {
                acc.push(([0.0; 8], 0.0));
                rest.push((Vec3::ZERO, Vec3::ZERO, vec![]));
                acc.len() - 1
            });
            for k in 0..8 {
                acc[i].0[k] += v[k];
            }
            acc[i].1 += 1.0;
            if let Some(sk) = &s.skin {
                if vi < sk.positions.len() {
                    let r = &mut rest[i];
                    r.0 += sk.positions[vi];
                    r.1 += sk.normals[vi];
                    for k in 0..4 {
                        let (j, w) = (sk.joints[vi][k], sk.weights[vi][k]);
                        if w > 0.0 {
                            match r.2.iter_mut().find(|e| e.0 == j) {
                                Some(e) => e.1 += w,
                                None => r.2.push((j, w)),
                            }
                        }
                    }
                }
            }
            remap.push(i as u32);
        }
        let mut vertices = Vec::with_capacity(acc.len() * 8);
        for (sum, n) in &acc {
            let mut v = sum.map(|x| x / n);
            let nl = Vec3::new(v[3], v[4], v[5]).normalize_or(Vec3::Y);
            v[3..6].copy_from_slice(&nl.to_array());
            vertices.extend_from_slice(&v);
        }
        let skin = s.skin.as_ref().map(|sk| {
            let mut out = SkinData { skin: sk.skin, positions: vec![], normals: vec![], joints: vec![], weights: vec![] };
            for ((pos, nor, js), (_, n)) in rest.iter_mut().zip(&acc) {
                out.positions.push(*pos / *n);
                out.normals.push(nor.normalize_or(Vec3::Y));
                // the four strongest joints, weights summing to one
                js.sort_by(|a, b| b.1.total_cmp(&a.1));
                let total: f32 = js.iter().take(4).map(|e| e.1).sum::<f32>().max(1e-6);
                let (mut j4, mut w4) = ([0u16; 4], [0f32; 4]);
                for (k, e) in js.iter().take(4).enumerate() {
                    j4[k] = e.0;
                    w4[k] = e.1 / total;
                }
                if js.is_empty() {
                    w4[0] = 1.0;
                }
                out.joints.push(j4);
                out.weights.push(w4);
            }
            Arc::new(out)
        });
        let mut indices = vec![];
        for t in s.indices.chunks_exact(3) {
            let (a, b, c) = (remap[t[0] as usize], remap[t[1] as usize], remap[t[2] as usize]);
            if a != b && b != c && a != c {
                indices.extend_from_slice(&[a, b, c]);
            }
        }
        let of: Vec<f32> = acc.iter().map(|(_, n)| *n).collect();
        let bends = s.bends.iter().filter_map(|b| b.merged(&remap, &of)).collect();
        subs.push(SubMesh { vertices, indices, skin, bends, material: s.material.clone() });
    }
    let mut lod = model_of(subs).ok()?;
    lod.skeleton = model.skeleton.clone();
    Some(lod)
}

/// What moves in a glTF file.
#[derive(Default)]
struct Movers {
    skeleton: Skeleton,
    /// Of each mesh, which morph each of its targets is.
    targets: Vec<Vec<usize>>,
    /// The nodes that take their mesh along as it is, like eyes that hang from the head: the skin made
    /// for them, and which of its joints each one is.
    whole: HashMap<usize, (usize, u16)>,
}

/// The names that a program gave to the morphs of a mesh.
fn target_names(mesh: &gltf::Mesh) -> Vec<String> {
    let of = |extras: &gltf::json::Extras| {
        let notes: serde_json::Value = serde_json::from_str(extras.as_ref()?.get()).ok()?;
        Some(notes.get("targetNames")?.as_array()?.iter().map(|n| n.as_str().unwrap_or_default().trim().to_string()).collect())
    };
    of(mesh.extras()).or_else(|| mesh.primitives().find_map(|p| of(p.extras()))).unwrap_or_default()
}

/// The morphs of a glTF file, and which one each target of each mesh is. Targets with the same name in
/// different meshes are the same morph: the teeth go along with the mouth.
fn read_morphs(doc: &gltf::Document) -> (Vec<Morph>, Vec<Vec<usize>>) {
    let count = |mesh: &gltf::Mesh| mesh.primitives().map(|p| p.morph_targets().len()).max().unwrap_or(0);
    let several = doc.meshes().filter(|m| count(m) > 0).count() > 1;
    let mut all: Vec<Morph> = vec![];
    let mut targets: Vec<Vec<usize>> = vec![];
    for mesh in doc.meshes() {
        let names = target_names(&mesh);
        let mut own: Vec<usize> = vec![];
        for i in 0..count(&mesh) {
            let name = names.get(i).filter(|n| !n.is_empty()).cloned().unwrap_or_else(|| match mesh.name() {
                Some(name) if several => format!("{name} {}", i + 1),
                None if several => format!("Mesh {} {}", mesh.index() + 1, i + 1),
                _ => format!("Morph {}", i + 1),
            });
            own.push(morph_named(&mut all, name, &own));
        }
        targets.push(own);
    }
    let on_nodes = doc.nodes().filter_map(|n| Some((n.mesh()?.index(), n.weights()?)));
    for (mesh, weights) in doc.meshes().filter_map(|m| Some((m.index(), m.weights()?))).chain(on_nodes) {
        targets[mesh].iter().zip(weights).for_each(|(k, w)| all[*k].rest = *w);
    }
    (all, targets)
}

/// The place in the list of the morph with this name, put there if it is new. `own` are the ones that
/// the same mesh already has: two of them do not share a name.
pub fn morph_named(all: &mut Vec<Morph>, name: String, own: &[usize]) -> usize {
    let mut free = name.clone();
    for n in 2.. {
        match all.iter().position(|m| m.name == free) {
            Some(i) if own.contains(&i) => free = format!("{name} {n}"),
            Some(i) => return i,
            None => break,
        }
    }
    all.push(Morph { name: free, ..Default::default() });
    all.len() - 1
}

/// Reads the node tree, the skins, the morphs and the animation clips of a glTF document, and which morph
/// each target of each mesh is.
fn read_skeleton(doc: &gltf::Document, buffers: &[gltf::buffer::Data]) -> (Skeleton, Vec<Vec<usize>>) {
    let count = doc.nodes().count();
    let mut sk = Skeleton {
        names: vec![String::new(); count],
        rest: vec![(Vec3::ZERO, glam::Quat::IDENTITY, Vec3::ONE); count],
        parents: vec![None; count],
        ..Default::default()
    };
    for node in doc.nodes() {
        sk.names[node.index()] = node.name().unwrap_or_default().to_string();
        let (t, r, s) = node.transform().decomposed();
        sk.rest[node.index()] = (Vec3::from_array(t), glam::Quat::from_array(r).normalize(), Vec3::from_array(s));
        for child in node.children() {
            sk.parents[child.index()] = Some(node.index());
        }
    }
    // parents before children
    let mut placed = vec![false; count];
    while sk.order.len() < count {
        let before = sk.order.len();
        for i in 0..count {
            if !placed[i] && sk.parents[i].is_none_or(|p| placed[p]) {
                placed[i] = true;
                sk.order.push(i);
            }
        }
        if sk.order.len() == before {
            // a malformed file, with nodes that hang from each other
            (0..count).filter(|i| !placed[*i]).for_each(|i| sk.parents[i] = None);
        }
    }
    for skin in doc.skins() {
        let joints: Vec<usize> = skin.joints().map(|j| j.index()).collect();
        let reader = skin.reader(|b| buffers.get(b.index()).map(|d| &d.0[..]));
        let inverse_bind = reader.read_inverse_bind_matrices().map(|it| it.map(|m| Mat4::from_cols_array_2d(&m)).collect());
        let mut inverse_bind: Vec<Mat4> = inverse_bind.unwrap_or_default();
        inverse_bind.resize(joints.len(), Mat4::IDENTITY);
        sk.skins.push(Skin { joints, inverse_bind });
    }
    let (morphs, targets) = read_morphs(doc);
    sk.morphs = morphs;
    for (i, anim) in doc.animations().enumerate() {
        let mut channels: Vec<Channel> = anim.channels().flat_map(|ch| read_channel(&ch, buffers, &targets)).collect();
        // (Blender counts frames from 1: without this each turn of a loop would stop for a moment)
        let start = channels.iter().map(|c| c.times[0]).fold(f32::INFINITY, f32::min);
        if start > 0.0 {
            channels.iter_mut().flat_map(|c| &mut c.times).for_each(|t| *t -= start);
        }
        if !channels.is_empty() {
            let name = anim.name().map(|n| n.to_string()).unwrap_or_else(|| format!("Animation {}", i + 1));
            let duration = channels.iter().filter_map(|c| c.times.last().copied()).fold(0.0, f32::max);
            sk.clips.push(SkClip { name, duration, channels, file: None });
        }
    }
    (sk, targets)
}

fn read_movers(doc: &gltf::Document, buffers: &[gltf::buffer::Data], path: &Path, notes: &mut Vec<String>) -> Movers {
    let (mut skeleton, targets) = read_skeleton(doc, buffers);
    crate::clips::add_to(&mut skeleton, path, notes);
    let on_nodes = doc.nodes().filter(|n| n.mesh().is_some() && n.skin().is_none());
    let whole = carry_whole(&mut skeleton, on_nodes.map(|n| (n.index(), Mat4::IDENTITY)).collect());
    Movers { skeleton, targets, whole }
}

/// What a channel of a glTF animation moves: a node, or each of the morphs of its mesh.
fn read_channel(ch: &gltf::animation::Channel, buffers: &[gltf::buffer::Data], targets: &[Vec<usize>]) -> Vec<Channel> {
    use gltf::animation::{util::ReadOutputs, Interpolation};
    let reader = ch.reader(|b| buffers.get(b.index()).map(|d| &d.0[..]));
    let (Some(times), Some(outputs)) = (reader.read_inputs(), reader.read_outputs()) else { return vec![] };
    let times: Vec<f32> = times.collect();
    let node = ch.target().node();
    let interpolation = ch.sampler().interpolation();
    let cubic = interpolation == Interpolation::CubicSpline;
    let flat = |v: [f32; 3]| [v[0], v[1], v[2], 0.0];
    let (target, movers, values): (Target, Vec<usize>, Vec<[f32; 4]>) = match outputs {
        ReadOutputs::Translations(it) => (Target::Translation, vec![node.index()], it.map(flat).collect()),
        ReadOutputs::Scales(it) => (Target::Scale, vec![node.index()], it.map(flat).collect()),
        ReadOutputs::Rotations(it) => (Target::Rotation, vec![node.index()], it.into_f32().collect()),
        ReadOutputs::MorphTargetWeights(it) => {
            let own = node.mesh().map(|m| targets[m.index()].clone()).unwrap_or_default();
            (Target::Morph, own, it.into_f32().map(|w| [w, 0.0, 0.0, 0.0]).collect())
        }
    };
    // for each key, the values of all that it moves, and with curves what comes before and after them
    // (in-tangent, value, out-tangent): only the values are kept
    let n = movers.len();
    let per_key = if cubic { n * 3 } else { n };
    if times.is_empty() || n == 0 || values.len() < times.len() * per_key || times.iter().any(|t| !t.is_finite()) {
        return vec![];
    }
    let at = |i: usize| values.chunks_exact(per_key).map(|key| key[if cubic { n + i } else { i }]).collect();
    let step = interpolation == Interpolation::Step;
    movers.iter().enumerate().map(|(i, node)| Channel { node: *node, target, times: times.clone(), values: at(i), step }).collect()
}

/// Meshes that no skin holds, but that hang from a node that moves (a sword from a hand, eyes from a
/// head), go along with it as if it were a bone. `nodes`: the ones with such meshes, and where the mesh
/// is in the space of each. Says which joint of which skin each one that moves is.
pub fn carry_whole(sk: &mut Skeleton, nodes: Vec<(usize, Mat4)>) -> HashMap<usize, (usize, u16)> {
    let mut moves = vec![false; sk.names.len()];
    let bones = sk.skins.iter().flat_map(|s| s.joints.iter().copied());
    let animated = sk.clips.iter().flat_map(|c| &c.channels).filter(|c| sk.moves(c)).map(|c| c.node);
    bones.chain(animated).for_each(|i| if let Some(m) = moves.get_mut(i) { *m = true });
    for i in &sk.order {
        moves[*i] |= sk.parents[*i].is_some_and(|p| moves[p]);
    }
    let nodes: Vec<(usize, Mat4)> = nodes.into_iter().filter(|(i, _)| moves[*i]).collect();
    let mut out = HashMap::new();
    for some in nodes.chunks(crate::render::MAX_JOINTS) {
        out.extend(some.iter().enumerate().map(|(joint, (node, _))| (*node, (sk.skins.len(), joint as u16))));
        let (joints, inverse_bind) = some.iter().copied().unzip();
        sk.skins.push(Skin { joints, inverse_bind });
    }
    out
}

/// A model with these parts.
pub fn model_of(subs: Vec<SubMesh>) -> Result<ModelData, String> {
    let subs: Vec<SubMesh> = subs.into_iter().filter(|s| !s.indices.is_empty()).collect();
    let mut min = Vec3::splat(f32::INFINITY);
    let mut max = Vec3::splat(f32::NEG_INFINITY);
    let mut triangles = 0;
    for s in &subs {
        triangles += s.indices.len() / 3;
        for v in s.vertices.chunks_exact(8) {
            let p = Vec3::new(v[0], v[1], v[2]);
            if !p.is_finite() {
                return Err(tr!("the model contains invalid coordinates", "o modelo tem coordenadas inválidas"));
            }
            min = min.min(p);
            max = max.max(p);
        }
    }
    if triangles == 0 {
        return Err(tr!("the model contains no triangles", "o modelo não tem triângulos"));
    }
    Ok(ModelData {
        id: next_id(),
        version: 0,
        skeleton: None,
        subs,
        center: (min + max) * 0.5,
        half: ((max - min) * 0.5).max(Vec3::splat(0.001)),
        triangles,
        lods: vec![],
        terrain: None,
        plants: None,
        notes: vec![],
    })
}

fn push_vertex(out: &mut Vec<f32>, p: Vec3, n: Vec3, uv: Vec2) {
    out.extend_from_slice(&[p.x, p.y, p.z, n.x, n.y, n.z, uv.x, uv.y]);
}

// ---------------------------------------------------------------------------
// Wavefront OBJ (+ MTL)
// ---------------------------------------------------------------------------

/// A material of an `.mtl` file, with its pictures by file name.
#[derive(Default)]
struct MtlMaterial {
    look: Material,
    texture: Option<String>,
    normal: Option<String>,
    glow: Option<String>,
    /// Occlusion, roughness and metal: the file of each, and the channel to read in it.
    finish: [Option<(String, usize)>; 3],
}

/// The file name in a texture line of a `.mtl`: what is left after the options (`-bm 0.5`,
/// `-s 1 1 1`…). Names may have spaces.
pub fn mtl_file(rest: &str) -> Option<String> {
    let mut rest = rest.trim();
    while rest.starts_with('-') {
        let (option, after) = rest.split_once(char::is_whitespace)?;
        rest = after.trim_start();
        let (least, most) = match option {
            "-o" | "-s" | "-t" => (1, 3),
            "-mm" => (2, 2),
            "-blendu" | "-blendv" | "-cc" | "-clamp" | "-bm" | "-boost" | "-texres" | "-imfchan" | "-type" => (1, 1),
            _ => break, // not an option: a name that starts with a dash
        };
        for i in 0..most {
            let (value, after) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
            if i >= least && value.parse::<f32>().is_err() {
                break;
            }
            rest = after.trim_start();
        }
    }
    (!rest.is_empty()).then(|| rest.replace('\\', "/"))
}

/// Reads a text file made by any program: bytes that are not UTF-8 (accents in old encodings)
/// become a mark instead of making the whole file unreadable.
pub fn read_text(path: &Path) -> std::io::Result<String> {
    crate::rereading::opened(path);
    Ok(match String::from_utf8(std::fs::read(path)?) {
        Ok(s) => s,
        Err(e) => String::from_utf8_lossy(e.as_bytes()).into_owned(),
    })
}

fn load_mtl(path: &Path) -> HashMap<String, MtlMaterial> {
    let mut out: HashMap<String, MtlMaterial> = HashMap::new();
    let Ok(src) = read_text(path) else { return out };
    let mut current = String::new();
    for line in src.lines() {
        let line = line.trim();
        let (key, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        let rest = rest.trim();
        if key == "newmtl" {
            current = rest.to_string();
            let look = Material { color: [0.8; 3], ..Default::default() };
            out.insert(current.clone(), MtlMaterial { look, ..Default::default() });
            continue;
        }
        let Some(m) = out.get_mut(&current) else { continue };
        let numbers: Vec<f32> = rest.split_whitespace().map_while(|t| t.parse().ok()).collect();
        match (key, numbers.as_slice()) {
            ("Kd", [r, g, b, ..]) => m.look.color = [*r, *g, *b],
            ("d", [v, ..]) => m.look.opacity = v.clamp(0.0, 1.0),
            ("Tr", [v, ..]) => m.look.opacity = (1.0 - v).clamp(0.0, 1.0),
            // the extension of the format for physically based materials
            ("Ke", [r, g, b, ..]) => m.look.emissive = [*r, *g, *b],
            ("Pr", [v, ..]) => m.look.rough = v.clamp(0.02, 1.0),
            ("Pm", [v, ..]) => m.look.metal = v.clamp(0.0, 1.0),
            ("map_Kd", _) => m.texture = mtl_file(rest),
            ("map_Ke", _) => m.glow = mtl_file(rest),
            ("norm" | "map_Kn" | "map_Bump" | "map_bump" | "bump", _) => m.normal = mtl_file(rest),
            // grey pictures are the same in any channel; these are the ones of packed pictures
            ("map_Pr", _) => m.finish[1] = mtl_file(rest).map(|f| (f, 1)),
            ("map_Pm", _) => m.finish[2] = mtl_file(rest).map(|f| (f, 2)),
            ("map_ORM", _) => m.finish = [0, 1, 2].map(|c| mtl_file(rest).map(|f| (f, c))),
            ("map_RMA", _) => m.finish = [2, 0, 1].map(|c| mtl_file(rest).map(|f| (f, c))),
            _ => {}
        }
    }
    out
}

impl MtlMaterial {
    /// The material with its pictures, which `picture` finds by file name.
    fn loaded(&self, mut picture: impl FnMut(&str) -> Option<Arc<TextureData>>) -> Material {
        let mut look = self.look.clone();
        look.texture = self.texture.as_deref().and_then(&mut picture);
        look.normal = self.normal.as_deref().and_then(&mut picture);
        look.glow = self.glow.as_deref().and_then(&mut picture);
        let finish = self.finish.clone().map(|f| f.and_then(|(file, channel)| Some(FinishPart::new(picture(&file)?, channel))));
        // a number of 0 next to a picture would undo it: the picture alone is meant
        if finish[1].is_some() && look.rough <= 0.02 {
            look.rough = 1.0;
        }
        if finish[2].is_some() && look.metal == 0.0 {
            look.metal = 1.0;
        }
        if look.glow.is_some() && look.emissive == [0.0; 3] {
            look.emissive = [1.0; 3];
        }
        look.finish = finish_map(finish);
        // with a texture, a plain grey diffuse colour is usually just an exporter default (ignored);
        // a tinted or dark one is meant, and multiplies the texture
        let [r, g, b] = look.color;
        if look.texture.is_some() && (r - g).abs() < 0.01 && (g - b).abs() < 0.01 && r >= 0.6 {
            look.color = [1.0; 3];
        }
        look
    }
}

/// Where a finish map takes one of its three values from.
#[derive(Clone)]
pub struct FinishPart {
    pub picture: Arc<TextureData>,
    pub channel: usize,
    /// The picture holds the opposite (gloss instead of roughness).
    pub inverted: bool,
    /// How much of the picture counts: 0 is as if it were all white.
    pub strength: f32,
}

impl FinishPart {
    pub fn new(picture: Arc<TextureData>, channel: usize) -> Self {
        FinishPart { picture, channel, inverted: false, strength: 1.0 }
    }
}

/// One picture with occlusion, roughness and metal in red, green and blue, from wherever a
/// file keeps them. What is missing is left white (the numbers of the material rule).
pub fn finish_map(parts: [Option<FinishPart>; 3]) -> Option<Arc<TextureData>> {
    let base = parts.iter().flatten().max_by_key(|p| p.picture.width as u64 * p.picture.height as u64)?.picture.clone();
    // many programs already pack them this way
    let packed = |(i, p): (usize, &Option<FinishPart>)| {
        p.as_ref().is_some_and(|p| Arc::ptr_eq(&p.picture, &base) && p.channel == i && !p.inverted && p.strength == 1.0)
    };
    if parts.iter().enumerate().all(packed) {
        return Some(base);
    }
    let (w, h) = (base.width, base.height);
    let mut rgba = vec![255u8; w as usize * h as usize * 4];
    for (i, part) in parts.iter().enumerate() {
        let Some(FinishPart { picture, channel, inverted, strength }) = part else { continue };
        let resized;
        let pixels: &[u8] = if (picture.width, picture.height) == (w, h) {
            &picture.rgba
        } else {
            let small = image::ImageBuffer::<image::Rgba<u8>, &[u8]>::from_raw(picture.width, picture.height, &picture.rgba)?;
            resized = image::imageops::resize(&small, w, h, image::imageops::FilterType::Triangle).into_raw();
            &resized
        };
        for (out, p) in rgba.chunks_exact_mut(4).zip(pixels.chunks_exact(4)) {
            let v = if *inverted { 255 - p[*channel] } else { p[*channel] };
            out[i] = 255 - ((255 - v) as f32 * strength.clamp(0.0, 1.0)).round() as u8;
        }
    }
    Some(Arc::new(TextureData { past_edge: base.past_edge, ..TextureData::new(w, h, rgba) }))
}

fn load_obj(path: &Path) -> Result<Vec<SubMesh>, String> {
    let src = read_text(path).map_err(|e| tr!("could not read ({e})", "não foi possível ler ({e})"))?;
    let dir = path.parent().unwrap_or(Path::new("."));
    let mut pos: Vec<Vec3> = vec![];
    let mut nor: Vec<Vec3> = vec![];
    let mut uvs: Vec<Vec2> = vec![];
    let mut materials: HashMap<String, MtlMaterial> = HashMap::new();

    struct Group {
        material: String,
        vertices: Vec<f32>,
        indices: Vec<u32>,
        lookup: HashMap<(usize, usize, usize), u32>,
    }
    let mut groups: Vec<Group> = vec![];
    let mut current = 0usize;
    let new_group = |name: &str| Group {
        material: name.to_string(),
        vertices: vec![],
        indices: vec![],
        lookup: HashMap::new(),
    };
    groups.push(new_group(""));

    let resolve = |idx: i64, len: usize| -> Option<usize> {
        if idx > 0 && (idx as usize) <= len {
            Some(idx as usize - 1)
        } else if idx < 0 && (-idx) as usize <= len {
            Some(len - (-idx) as usize)
        } else {
            None
        }
    };

    for (ln, line) in src.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut it = line.split_whitespace();
        let key = it.next().unwrap_or("");
        let nums = |it: std::str::SplitWhitespace| -> Vec<f32> { it.filter_map(|t| t.parse().ok()).collect() };
        match key {
            "v" => {
                let v = nums(it);
                if v.len() < 3 {
                    return Err(tr!("line {}: incomplete vertex", "linha {}: vértice incompleto", ln + 1));
                }
                pos.push(Vec3::new(v[0], v[1], v[2]));
            }
            "vn" => {
                let v = nums(it);
                if v.len() >= 3 {
                    nor.push(Vec3::new(v[0], v[1], v[2]));
                }
            }
            "vt" => {
                let v = nums(it);
                if v.len() >= 2 {
                    uvs.push(Vec2::new(v[0], 1.0 - v[1]));
                } else if v.len() == 1 {
                    uvs.push(Vec2::new(v[0], 0.0));
                }
            }
            "mtllib" => {
                let name = line[6..].trim().replace('\\', "/");
                materials.extend(load_mtl(&dir.join(name)));
            }
            "usemtl" => {
                let name = line[6..].trim();
                current = match groups.iter().position(|g| g.material == name) {
                    Some(i) => i,
                    None => {
                        groups.push(new_group(name));
                        groups.len() - 1
                    }
                };
            }
            "f" => {
                let mut corners: Vec<(usize, Option<usize>, Option<usize>)> = vec![];
                for tok in it {
                    let mut parts = tok.split('/');
                    let p = parts.next().and_then(|t| t.parse::<i64>().ok()).and_then(|i| resolve(i, pos.len()));
                    let t = parts.next().and_then(|t| t.parse::<i64>().ok()).and_then(|i| resolve(i, uvs.len()));
                    let n = parts.next().and_then(|t| t.parse::<i64>().ok()).and_then(|i| resolve(i, nor.len()));
                    match p {
                        Some(p) => corners.push((p, t, n)),
                        None => return Err(tr!("line {}: invalid vertex index", "linha {}: número de vértice inválido", ln + 1)),
                    }
                }
                if corners.len() < 3 {
                    continue;
                }
                let face_n = (pos[corners[1].0] - pos[corners[0].0])
                    .cross(pos[corners[2].0] - pos[corners[0].0])
                    .normalize_or_zero();
                let g = &mut groups[current];
                let mut ids = Vec::with_capacity(corners.len());
                for (p, t, n) in &corners {
                    let id = match n {
                        // with its own normal: identical vertices are shared
                        Some(n) => {
                            let key = (*p, t.map(|t| t + 1).unwrap_or(0), *n + 1);
                            match g.lookup.get(&key) {
                                Some(id) => *id,
                                None => {
                                    let id = (g.vertices.len() / 8) as u32;
                                    let uv = t.map(|t| uvs[t]).unwrap_or(Vec2::ZERO);
                                    push_vertex(&mut g.vertices, pos[*p], nor[*n].normalize_or_zero(), uv);
                                    g.lookup.insert(key, id);
                                    id
                                }
                            }
                        }
                        // no normal: use the face normal
                        None => {
                            let id = (g.vertices.len() / 8) as u32;
                            let uv = t.map(|t| uvs[t]).unwrap_or(Vec2::ZERO);
                            push_vertex(&mut g.vertices, pos[*p], face_n, uv);
                            id
                        }
                    };
                    ids.push(id);
                }
                for i in 1..ids.len() - 1 {
                    g.indices.extend_from_slice(&[ids[0], ids[i], ids[i + 1]]);
                }
            }
            _ => {}
        }
    }

    let mut pictures: HashMap<String, Option<Arc<TextureData>>> = HashMap::new();
    let mut picture = |file: &str| {
        pictures.entry(file.to_string()).or_insert_with(|| load_texture(&dir.join(file)).ok().map(Arc::new)).clone()
    };
    let mut looks: HashMap<String, Material> = HashMap::new();
    Ok(groups
        .into_iter()
        .map(|g| {
            let material = looks
                .entry(g.material.clone())
                .or_insert_with(|| materials.get(&g.material).map(|m| m.loaded(&mut picture)).unwrap_or_default())
                .clone();
            SubMesh { vertices: g.vertices, indices: g.indices, skin: None, bends: vec![], material }
        })
        .collect())
}

// ---------------------------------------------------------------------------
// glTF 2.0 (.gltf / .glb)
// ---------------------------------------------------------------------------

/// What a glTF material does with the alpha of its texture.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum TexAlpha {
    /// Ignored: the material is solid, whatever the picture holds in that channel.
    Opaque,
    /// Pixels under this alpha (0 to 255; 256 = all of them) are holes.
    Cutoff(u16),
    AsIs,
}

impl TexAlpha {
    fn apply(self, rgba: &mut [u8]) {
        match self {
            TexAlpha::AsIs => {}
            TexAlpha::Opaque => rgba.chunks_exact_mut(4).for_each(|p| p[3] = 255),
            // moves the material's cutoff onto the shader's, keeping the slope on both sides (so
            // the smaller versions of the texture still average to a smooth edge)
            TexAlpha::Cutoff(cut) => {
                let cut = cut as f32;
                for p in rgba.chunks_exact_mut(4) {
                    let a = p[3] as f32;
                    p[3] = if a < cut {
                        (a / cut * HOLE).min(HOLE - 1.0).max(0.0) as u8
                    } else {
                        (HOLE + 1.0 + (a - cut) / (255.0 - cut).max(1.0) * (254.0 - HOLE)).min(255.0) as u8
                    };
                }
            }
        }
    }
}

/// A picture inside a glTF file, as 8-bit RGBA.
fn to_rgba8(img: &gltf::image::Data) -> Option<Vec<u8>> {
    use gltf::image::Format;
    // 16-bit and float pictures lose what a screen does not show
    let (bytes, format) = match img.format {
        Format::R16 | Format::R16G16 | Format::R16G16B16 | Format::R16G16B16A16 => {
            let b: Vec<u8> = img.pixels.chunks_exact(2).map(|p| (u16::from_ne_bytes([p[0], p[1]]) >> 8) as u8).collect();
            let f = match img.format {
                Format::R16 => Format::R8,
                Format::R16G16 => Format::R8G8,
                Format::R16G16B16 => Format::R8G8B8,
                _ => Format::R8G8B8A8,
            };
            (std::borrow::Cow::Owned(b), f)
        }
        Format::R32G32B32FLOAT | Format::R32G32B32A32FLOAT => {
            let b: Vec<u8> =
                img.pixels.chunks_exact(4).map(|p| (f32::from_ne_bytes([p[0], p[1], p[2], p[3]]).clamp(0.0, 1.0) * 255.0).round() as u8).collect();
            (std::borrow::Cow::Owned(b), if img.format == Format::R32G32B32FLOAT { Format::R8G8B8 } else { Format::R8G8B8A8 })
        }
        f => (std::borrow::Cow::Borrowed(&img.pixels), f),
    };
    Some(match format {
        Format::R8G8B8A8 => bytes.into_owned(),
        Format::R8G8B8 => bytes.chunks_exact(3).flat_map(|p| [p[0], p[1], p[2], 255]).collect(),
        Format::R8 => bytes.iter().flat_map(|p| [*p, *p, *p, 255]).collect(),
        Format::R8G8 => bytes.chunks_exact(2).flat_map(|p| [p[0], p[0], p[0], p[1]]).collect(),
        _ => return None,
    })
}

/// The materials of a glTF file, each read once.
struct GltfLooks<'a> {
    images: &'a [Option<gltf::image::Data>],
    /// Which of them are relief maps of the old examples.
    old_relief: Vec<bool>,
    /// The same picture can be used in different ways: one copy for each.
    pictures: HashMap<(usize, TexAlpha, [PastEdge; 2]), Option<Arc<TextureData>>>,
    looks: HashMap<Option<usize>, GltfLook>,
}

/// A material and how its pictures lie on the surface.
#[derive(Clone)]
struct GltfLook {
    material: Material,
    /// Which of the texture coordinates of the mesh it uses, and what is done to them.
    uv_set: u32,
    uv: Mat3,
}

impl GltfLooks<'_> {
    fn picture(&mut self, texture: &gltf::Texture, alpha: TexAlpha) -> Option<Arc<TextureData>> {
        use gltf::texture::WrappingMode;
        // (one kept only in a format that came after glTF has none here)
        let index = texture.source()?.index();
        let images = self.images;
        let past_edge = [texture.sampler().wrap_s(), texture.sampler().wrap_t()].map(|w| match w {
            WrappingMode::Repeat => PastEdge::Repeat,
            WrappingMode::MirroredRepeat => PastEdge::Mirror,
            WrappingMode::ClampToEdge => PastEdge::Stretch,
        });
        self.pictures
            .entry((index, alpha, past_edge))
            .or_insert_with(|| {
                let img = images.get(index)?.as_ref()?;
                let mut rgba = to_rgba8(img)?;
                alpha.apply(&mut rgba);
                Some(Arc::new(TextureData { past_edge, green_down: self.old_relief[index], ..TextureData::new(img.width, img.height, rgba) }))
            })
            .clone()
    }

    fn of(&mut self, m: &gltf::Material) -> GltfLook {
        if let Some(look) = self.looks.get(&m.index()) {
            return look.clone();
        }
        let look = self.read(m);
        self.looks.insert(m.index(), look.clone());
        look
    }

    fn read(&mut self, m: &gltf::Material) -> GltfLook {
        let pbr = m.pbr_metallic_roughness();
        let c = pbr.base_color_factor();
        let alpha = match m.alpha_mode() {
            gltf::material::AlphaMode::Opaque => TexAlpha::Opaque,
            gltf::material::AlphaMode::Mask => {
                // the factor multiplies the texture's alpha before the comparison
                let cut = m.alpha_cutoff().unwrap_or(0.5) / c[3].max(0.001);
                TexAlpha::Cutoff((cut * 255.0).round().clamp(0.0, 256.0) as u16)
            }
            gltf::material::AlphaMode::Blend => TexAlpha::AsIs,
        };
        // surfaces have one set of texture coordinates here: the one of the most visible
        // picture. The pictures that use another one are left out
        let main = pbr.base_color_texture().or(pbr.metallic_roughness_texture()).or(m.emissive_texture());
        let moved = main.as_ref().and_then(|t| t.texture_transform());
        let uv_set = match (&main, &moved) {
            (Some(t), moved) => moved.as_ref().and_then(|x| x.tex_coord()).unwrap_or(t.tex_coord()),
            _ => m.normal_texture().map(|t| t.tex_coord()).unwrap_or(0),
        };
        // (counter-clockwise as seen on the picture, whose v goes down)
        let uv = moved.map_or(Mat3::IDENTITY, |x| Mat3::from_scale_angle_translation(x.scale().into(), -x.rotation(), x.offset().into()));

        let texture = pbr.base_color_texture().and_then(|t| self.picture(&t.texture(), alpha));
        let normal = m.normal_texture().filter(|t| t.tex_coord() == uv_set);
        let normal_scale = normal.as_ref().map_or(1.0, |t| t.scale());
        let normal = normal.and_then(|t| self.picture(&t.texture(), TexAlpha::AsIs));
        let finish = pbr.metallic_roughness_texture().and_then(|t| self.picture(&t.texture(), TexAlpha::AsIs));
        let occlusion = m.occlusion_texture().filter(|t| t.tex_coord() == uv_set).and_then(|t| {
            Some(FinishPart { strength: t.strength(), ..FinishPart::new(self.picture(&t.texture(), TexAlpha::AsIs)?, 0) })
        });
        let part = |channel| finish.clone().map(|p| FinishPart::new(p, channel));
        let glow = m.emissive_texture().and_then(|t| self.picture(&t.texture(), TexAlpha::Opaque));
        let strength = m.emissive_strength().unwrap_or(1.0);
        let material = Material {
            // the numbers of a glTF are amounts of light; colours here are as seen on screen
            color: [c[0], c[1], c[2]].map(|x| x.clamp(0.0, 1.0).powf(1.0 / 2.2)),
            texture,
            normal,
            normal_scale,
            rough: pbr.roughness_factor().clamp(0.02, 1.0),
            metal: pbr.metallic_factor().clamp(0.0, 1.0),
            finish: finish_map([occlusion, part(1), part(2)]),
            emissive: m.emissive_factor().map(|x| x * strength),
            glow,
            opacity: if m.alpha_mode() == gltf::material::AlphaMode::Blend { c[3].clamp(0.0, 1.0) } else { 1.0 },
            unlit: m.unlit(),
            ..Default::default()
        };
        GltfLook { material, uv_set, uv }
    }
}

fn invalid_gltf(e: gltf::Error) -> String {
    tr!("invalid glTF ({e})", "glTF inválido ({e})")
}

/// Opens a glTF with its buffers. Corners without data are all zeros, as morphs that do not touch a part
/// of the mesh: the standard lets them be, and the library does not.
fn open_gltf(path: &Path) -> Result<(gltf::Document, Vec<gltf::buffer::Data>), gltf::Error> {
    use gltf::json::validation::{Error, Validate};
    let gltf::Gltf { document, blob } = gltf::Gltf::from_slice_without_validation(&std::fs::read(path)?)?;
    let (root, mut wrong) = (document.as_json(), vec![]);
    root.validate(root, gltf::json::Path::new, &mut |path, error| wrong.push((path(), error)));
    wrong.retain(|(path, error)| *error != Error::Missing || !(path.0.starts_with("accessors[") && path.0.ends_with("].bufferView")));
    if !wrong.is_empty() {
        return Err(gltf::Error::Validation(wrong));
    }
    let outside = document.buffers().filter_map(|b| match b.source() {
        gltf::buffer::Source::Uri(uri) => Some(uri),
        _ => None,
    });
    note_uris(path, outside.chain(document.images().filter_map(|i| match i.source() {
        gltf::image::Source::Uri { uri, .. } => Some(uri),
        _ => None,
    })));
    let buffers = gltf::import_buffers(&document, path.parent(), blob)?;
    Ok((document, buffers))
}

/// Tells which other files a glTF is made of.
fn note_uris<'a>(path: &Path, uris: impl Iterator<Item = &'a str>) {
    for uri in uris.filter(|u| !u.starts_with("data:")) {
        crate::rereading::opened(&path.with_file_name(uri.replace("%20", " ")));
    }
}

/// The pictures of a glTF. A model without one of them is worth more than none.
fn gltf_pictures(doc: &gltf::Document, buffers: &[gltf::buffer::Data], path: &Path, notes: &mut Vec<String>) -> Vec<Option<gltf::image::Data>> {
    let mut out = vec![];
    for image in doc.images() {
        let read = gltf::image::Data::from_source(image.source(), path.parent(), buffers);
        if let Err(e) = &read {
            let name = match image.source() {
                gltf::image::Source::Uri { uri, .. } if !uri.starts_with("data:") => uri.to_string(),
                _ => image.name().map_or_else(|| (image.index() + 1).to_string(), str::to_string),
            };
            notes.push(tr!("the picture {name} could not be read ({e}), and the model is shown without it", "não foi possível ler a imagem {name} ({e}), e o modelo aparece sem ela"));
        }
        out.push(read.ok());
    }
    if doc.textures().any(|t| t.source().is_none()) {
        notes.push(tr!("some of its pictures are in a format that is not supported (use .png or .jpg)", "algumas das imagens dele estão em um formato que não é aceito (use .png ou .jpg)"));
    }
    out
}

/// Loads the sub-meshes, and what moves in the model. `notes`: what went wrong with a part of it.
fn load_gltf(path: &Path, notes: &mut Vec<String>) -> Result<(Vec<SubMesh>, Option<Skeleton>), String> {
    let (doc, buffers) = open_gltf(path).map_err(invalid_gltf)?;
    let images = gltf_pictures(&doc, &buffers, path, notes);
    let movers = read_movers(&doc, &buffers, path, notes);
    let rest_mats = movers.skeleton.skin_matrices(&movers.skeleton.globals(&movers.skeleton.rest));
    let old_relief = doc.images().map(|image| match image.source() {
        gltf::image::Source::Uri { uri, .. } => path.parent().is_some_and(|dir| of_old_examples(&dir.join(uri))),
        _ => false,
    });
    let mut looks = GltfLooks { images: &images, old_relief: old_relief.collect(), pictures: HashMap::new(), looks: HashMap::new() };
    let mut subs = vec![];

    // walks the node hierarchy accumulating transforms
    let mut stack: Vec<(gltf::Node, Mat4)> = vec![];
    let scenes: Vec<gltf::Scene> = match doc.default_scene() {
        Some(s) => vec![s],
        None => doc.scenes().collect(),
    };
    for scene in scenes {
        for node in scene.nodes() {
            stack.push((node, Mat4::IDENTITY));
        }
    }
    let mut guard = 0;
    while let Some((node, parent)) = stack.pop() {
        guard += 1;
        if guard > 100_000 {
            break;
        }
        let world = parent * Mat4::from_cols_array_2d(&node.transform().matrix());
        for child in node.children() {
            stack.push((child, world));
        }
        let Some(mesh) = node.mesh() else { continue };
        for prim in mesh.primitives() {
            if prim.mode() != gltf::mesh::Mode::Triangles {
                continue;
            }
            let reader = prim.reader(|b| buffers.get(b.index()).map(|d| &d.0[..]));
            let Some(places) = reader.read_positions() else { continue };
            let places: Vec<Vec3> = places.map(Vec3::from_array).collect();
            let GltfLook { material, uv_set, uv } = looks.of(&prim.material());
            let mut uvs: Vec<Vec2> =
                reader.read_tex_coords(uv_set).map(|t| t.into_f32().map(|p| uv.transform_point2(p.into())).collect()).unwrap_or_default();
            uvs.resize(places.len(), Vec2::ZERO);
            let indices: Vec<u32> = match reader.read_indices() {
                Some(i) => i.into_u32().collect(),
                None => (0..places.len() as u32).collect(),
            };
            if indices.iter().any(|i| *i as usize >= places.len()) {
                return Err(tr!("indices out of range in the model", "o modelo usa vértices que não existem"));
            }
            let normals: Vec<Vec3> = reader.read_normals().map(|it| it.map(Vec3::from_array).collect()).unwrap_or_default();
            let mut part = Part { places, normals, uvs, indices, ..Default::default() };
            // a skinned primitive follows its joints, not its own node
            let held = node.skin().zip(reader.read_joints(0)).zip(reader.read_weights(0)).map(|((skin, joints), weights)| {
                (skin.index(), joints.into_u16().collect::<Vec<_>>(), weights.into_f32().collect::<Vec<_>>())
            });
            let count = part.places.len();
            part.held = held.filter(|(_, joints, weights)| joints.len() == count && weights.len() == count);
            // without normals, each face is flat
            let made_up = part.normals.len() != count;
            let split = (made_up && part.held.is_none()).then(|| part.split());
            if made_up {
                part.make_normals();
            }
            for ((to, turned, _), morph) in reader.read_morph_targets().zip(&movers.targets[mesh.index()]) {
                let mut moves = vec![[Vec3::ZERO; 2]; count];
                for (k, all) in [to, turned].into_iter().enumerate() {
                    moves.iter_mut().zip(all.into_iter().flatten()).for_each(|(m, by)| m[k] = by.into());
                }
                if let Some(from) = &split {
                    moves = from.iter().map(|i| moves[*i as usize]).collect();
                }
                if made_up {
                    morph::turn_normals(&part.places, &part.normals, &part.indices, &mut moves);
                }
                part.bend(*morph, Stage::ONLY, moves);
            }
            if part.held.is_none() {
                part.place(&world, movers.whole.get(&node.index()));
            }
            subs.push(part.done(&rest_mats, material));
        }
    }
    Ok((subs, Some(movers.skeleton)))
}

/// A part of a model while it is being read.
#[derive(Default)]
pub struct Part {
    pub places: Vec<Vec3>,
    pub normals: Vec<Vec3>,
    pub uvs: Vec<Vec2>,
    pub indices: Vec<u32>,
    pub bends: Vec<Bend>,
    /// The skin that moves it, with the joints and the weights of each corner.
    pub held: Option<(usize, Vec<[u16; 4]>, Vec<[f32; 4]>)>,
}

impl Part {
    /// Gives each face corners of its own; says which one each of them was.
    fn split(&mut self) -> Vec<u32> {
        let from = std::mem::take(&mut self.indices);
        self.places = from.iter().map(|i| self.places[*i as usize]).collect();
        self.uvs = from.iter().map(|i| self.uvs[*i as usize]).collect();
        self.indices = (0..from.len() as u32).collect();
        from
    }

    /// Works out the normals from the faces.
    fn make_normals(&mut self) {
        self.normals = vec![Vec3::ZERO; self.places.len()];
        for t in self.indices.chunks_exact(3) {
            let [a, b, c] = [t[0] as usize, t[1] as usize, t[2] as usize];
            let n = (self.places[b] - self.places[a]).cross(self.places[c] - self.places[a]);
            [a, b, c].into_iter().for_each(|i| self.normals[i] += n);
        }
        self.normals.iter_mut().for_each(|n| *n = n.normalize_or_zero());
    }

    /// Adds what a morph, or a stage of it, does to each corner.
    pub fn bend(&mut self, morph: usize, stage: Stage, moves: Vec<[Vec3; 2]>) {
        let (min, max) = self.places.iter().fold((Vec3::INFINITY, Vec3::NEG_INFINITY), |(a, b), p| (a.min(*p), b.max(*p)));
        self.bends.extend(Bend::new(morph, stage, moves, (max - min).max_element() * 1e-5));
    }

    /// Puts it where its node is: for good, or held by it, if it is one that moves (then `joint` is
    /// the skin made for it and the joint in it).
    pub fn place(&mut self, world: &Mat4, joint: Option<&(usize, u16)>) {
        if world.determinant() < 0.0 {
            // a mirror turns the faces inside out
            self.indices.chunks_exact_mut(3).for_each(|t| t.swap(1, 2));
        }
        if let Some((skin, joint)) = joint {
            let count = self.places.len();
            self.held = Some((*skin, vec![[*joint, 0, 0, 0]; count], vec![[1.0, 0.0, 0.0, 0.0]; count]));
            return;
        }
        let turn = Mat3::from_mat4(*world);
        let of_normals = turn.inverse().transpose();
        let turned = |n: Vec3| (of_normals * n).normalize_or_zero();
        for b in &mut self.bends {
            for (m, n) in b.moves.iter_mut().zip(&self.normals[b.first..]) {
                *m = [turn * m[0], turned(*n + m[1]) - turned(*n)];
            }
        }
        self.places.iter_mut().for_each(|p| *p = world.transform_point3(*p));
        self.normals.iter_mut().for_each(|n| *n = turned(*n));
    }

    /// `rest`: the matrices of the joints of each skin when no clip plays.
    pub fn done(self, rest: &[Vec<Mat4>], material: Material) -> SubMesh {
        let mut vertices = Vec::with_capacity(self.places.len() * 8);
        for ((p, n), uv) in self.places.iter().zip(&self.normals).zip(&self.uvs) {
            push_vertex(&mut vertices, *p, *n, *uv);
        }
        let skin = self.held.map(|(skin, joints, weights)| {
            let data = SkinData { skin, positions: self.places, normals: self.normals, joints, weights };
            data.apply(rest, &mut vertices);
            Arc::new(data)
        });
        SubMesh { vertices, indices: self.indices, skin, bends: self.bends, material }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relief_maps_made_the_way_of_directx_are_known() {
        for (name, dx) in [("Rock035_1K_NormalDX.jpg", true), ("Rock035_1K_NormalGL.jpg", false), ("rock_wall_nor_dx_2k.png", true), ("rock_wall_nor_gl_2k.png", false), ("index_n.png", false)] {
            assert_eq!(named_dx(Path::new(name)), dx, "{name}");
        }
        // the ones of the examples say nothing in their names
        let mut known = 0;
        for example in ["ashen", "outpost"] {
            for file in std::fs::read_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("template").join(example)).unwrap().flatten() {
                let map = file.path().file_stem().unwrap().to_string_lossy().ends_with("_n");
                assert_eq!(of_old_examples(&file.path()), map, "{:?}", file.path());
                known += map as usize;
            }
        }
        assert_eq!(known, OLD_RELIEF.len());
        // also through the models that use them
        let model = load_model(&Path::new(env!("CARGO_MANIFEST_DIR")).join("template/ashen/knight.gltf")).unwrap();
        assert!(model.subs.iter().filter_map(|s| s.material.normal.as_ref()).all(|n| n.green_down));
    }

    #[test]
    fn small_textures_are_enlarged_smoothly_and_pixel_art_stays_crisp() {
        // a smooth 64 px gradient becomes 512 px with in-between shades
        let grad = image::RgbaImage::from_fn(64, 32, |x, y| image::Rgba([(x * 4) as u8, (y * 8) as u8, 128, 255]));
        let big = enlarge_small(grad);
        assert_eq!(big.dimensions(), (512, 256));
        let row: std::collections::HashSet<u8> = (0..512).map(|x| big.get_pixel(x, 10).0[0]).collect();
        assert!(row.len() > 200, "smooth: {} shades", row.len());
        // a 16 px two-colour sprite keeps hard edges
        let sprite = image::RgbaImage::from_fn(16, 16, |x, y| if (x / 4 + y / 4) % 2 == 0 { image::Rgba([255, 0, 0, 255]) } else { image::Rgba([0, 0, 255, 255]) });
        assert!(is_pixel_art(&sprite));
        let big = enlarge_small(sprite);
        assert_eq!(big.dimensions(), (256, 256), "16 times, at most");
        let colours: std::collections::HashSet<[u8; 4]> = big.pixels().map(|p| p.0).collect();
        assert_eq!(colours.len(), 2, "still two colours");
        // large pictures are left alone
        let large = image::RgbaImage::new(1024, 600);
        assert_eq!(enlarge_small(large).dimensions(), (1024, 600));
    }

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("cryo_assets_{}_{name}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn obj_with_quad_material_and_negative_indices() {
        let d = tmp("obj");
        std::fs::write(d.join("m.mtl"), "newmtl red\nKd 1 0 0\n").unwrap();
        std::fs::write(
            d.join("q.obj"),
            "mtllib m.mtl\nv 0 0 0\nv 2 0 0\nv 2 0 -4\nv 0 0 -4\nvt 0 0\nvt 1 0\nvt 1 1\nvt 0 1\n\
             usemtl red\nf 1/1 2/2 3/3 4/4\nf -4 -3 -2\n",
        )
        .unwrap();
        let m = load_model(&d.join("q.obj")).unwrap();
        assert_eq!(m.triangles, 3);
        assert_eq!(m.subs.len(), 1);
        assert_eq!(m.subs[0].material.color, [1.0, 0.0, 0.0]);
        assert!((m.center - Vec3::new(1.0, 0.0, -2.0)).length() < 1e-5);
        // the computed face normal points up
        assert!((m.subs[0].vertices[4] - 1.0).abs() < 1e-5);
        std::fs::remove_dir_all(d).ok();
    }

    #[test]
    fn gltf_with_transformed_node() {
        let d = tmp("gltf");
        // one triangle: 3 f32 positions (36 bytes) + 3 u16 indices (6 bytes)
        let mut bin: Vec<u8> = vec![];
        for v in [[0f32, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]] {
            for c in v {
                bin.extend_from_slice(&c.to_le_bytes());
            }
        }
        for i in [0u16, 1, 2] {
            bin.extend_from_slice(&i.to_le_bytes());
        }
        std::fs::write(d.join("t.bin"), &bin).unwrap();
        std::fs::write(
            d.join("t.gltf"),
            r#"{"asset":{"version":"2.0"},"scene":0,"scenes":[{"nodes":[0]}],
            "nodes":[{"mesh":0,"translation":[10,0,0],"scale":[2,2,2]}],
            "materials":[{"pbrMetallicRoughness":{"baseColorFactor":[0,1,0,1]}}],
            "meshes":[{"primitives":[{"attributes":{"POSITION":0},"indices":1,"material":0}]}],
            "buffers":[{"uri":"t.bin","byteLength":42}],
            "bufferViews":[{"buffer":0,"byteOffset":0,"byteLength":36},{"buffer":0,"byteOffset":36,"byteLength":6}],
            "accessors":[{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,0],"max":[1,1,0]},
                         {"bufferView":1,"componentType":5123,"count":3,"type":"SCALAR"}]}"#,
        )
        .unwrap();
        let m = load_model(&d.join("t.gltf")).unwrap();
        assert_eq!(m.triangles, 1);
        assert_eq!(m.subs[0].material.color, [0.0, 1.0, 0.0]);
        // the node transform was applied: x goes from 10 to 12
        assert!((m.center.x - 11.0).abs() < 1e-4, "{:?}", m.center);
        assert!((m.subs[0].vertices[5] - 1.0).abs() < 1e-5, "normal +Z");
        std::fs::remove_dir_all(d).ok();
    }

    #[test]
    fn rigged_gltf_bends_with_its_clips() {
        let path = tmp("rig").join("rig.gltf");
        std::fs::write(&path, crate::made::stalk()).unwrap();
        let base = Arc::new(load_model(&path).unwrap());
        let sk = base.skeleton.clone().expect("the model has a skeleton");
        let names: Vec<&str> = sk.clips.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["Wave", "Curl", "Nod"]);
        assert!((sk.clips[0].duration - 2.0).abs() < 1e-5);
        // rest pose: a straight stalk, 3 m tall
        assert!((base.center.y - 1.5).abs() < 1e-3 && (base.half.y - 1.5).abs() < 1e-3);

        let top = |m: &ModelData| {
            m.subs[0].vertices.chunks_exact(8).map(|v| Vec3::new(v[0], v[1], v[2])).fold(Vec3::ZERO, |a, p| if p.y > a.y { p } else { a })
        };
        let mut assets = Assets::new(std::env::temp_dir());
        let mut mesh = crate::scene::MeshRenderer::primitive(crate::scene::Shape::Cube);
        let rest = assets.posed(7, &base, &mesh, None);
        assert!(top(&rest).z.abs() < 0.2);

        // halfway through "Curl" every joint leans forward, so the tip moves far in +Z and comes down
        mesh.play_animation("Curl", false);
        mesh.anim.time = 1.0;
        let curled = assets.posed(7, &base, &mesh, None);
        let tip = top(&curled);
        assert!(tip.y < 2.6, "the stalk bent: {tip:?}");
        let far = curled.subs[0].vertices.chunks_exact(8).map(|v| v[2]).fold(0.0f32, f32::max);
        assert!(far > 1.2, "tip reaches forward: {far}");
        assert_eq!(curled.id, rest.id, "the same GPU model is reused");
        assert!(curled.version > rest.version);
        // same pose again: nothing is recomputed
        assert!(Arc::ptr_eq(&curled, &assets.posed(7, &base, &mesh, None)));
        // the base of the stalk is held by the first joint, which Curl leaves alone
        let low = curled.subs[0].vertices.chunks_exact(8).filter(|v| v[1] < 0.05).count();
        assert!(low >= 10);
        // the clip loops: 2 s later it is the same pose
        mesh.anim.time = 3.0;
        assert!((top(&assets.posed(7, &base, &mesh, None)) - tip).length() < 1e-3);
        // switching clips blends from the old pose
        mesh.play_animation("Wave", true);
        assert_eq!(mesh.anim.fade, 1.0);
        let blended = top(&assets.posed(7, &base, &mesh, None));
        assert!((blended - tip).length() < 1e-3, "at the start of the blend the pose has not jumped");
        mesh.advance_animation(0.3);
        assert_eq!(mesh.anim.fade, 0.0);
        std::fs::remove_file(path).ok();
    }

    /// The stalk with something changed in it.
    fn other_stalk(d: &Path, name: &str, change: impl Fn(&mut serde_json::Value)) -> PathBuf {
        let mut doc: serde_json::Value = serde_json::from_str(&crate::made::stalk()).unwrap();
        change(&mut doc);
        let path = d.join(name);
        std::fs::write(&path, doc.to_string()).unwrap();
        path
    }

    #[test]
    fn clips_that_begin_late_are_brought_to_the_start() {
        let d = tmp("late");
        // three keys at 1, 1.5 and 2 seconds: the last one is the first again
        let mut f = crate::made::File::default();
        let times = f.times(&[1.0, 1.5, 2.0]);
        let turn = |a: f32| glam::Quat::from_rotation_x(a).to_array();
        let turns = f.decimals("VEC4", &[turn(0.0), turn(1.0), turn(0.0)].concat());
        let later = f.times(&[1.25, 1.5]);
        let two = f.decimals("VEC4", &[turn(0.0), turn(1.0)].concat());
        let text = f.done(serde_json::json!({
            "scenes": [{"nodes": [0]}],
            "nodes": [{"name": "Hips", "children": [1]}, {"name": "Head", "translation": [0, 1, 0]}],
            "animations": [{"name": "Nod", "samplers": [{"input": times, "output": turns}, {"input": later, "output": two}],
                "channels": [{"sampler": 0, "target": {"node": 0, "path": "rotation"}}, {"sampler": 1, "target": {"node": 1, "path": "rotation"}}]}],
        }));
        let path = d.join("Nod.gltf");
        std::fs::write(&path, text).unwrap();
        assert!(is_bare(&path), "clips, and nothing to see");
        let sk = movers(&path).unwrap();
        let clip = &sk.clips[0];
        assert_eq!((clip.duration, clip.channels[0].times.as_slice()), (1.0, [0.0, 0.5, 1.0].as_slice()));
        assert_eq!(clip.channels[1].times, [0.25, 0.5], "what comes later in it still does");
        std::fs::remove_dir_all(d).ok();
    }

    #[test]
    fn gltf_files_that_are_not_as_they_should_still_load() {
        let d = tmp("odd");
        // bones that hang from each other in a ring (nothing can be drawn, but nothing hangs either)
        let ring = other_stalk(&d, "ring.gltf", |doc| {
            doc["nodes"][5]["children"] = serde_json::json!([1]);
            doc["scenes"][0]["nodes"] = serde_json::json!([0]);
        });
        let model = load_model(&ring).unwrap();
        assert!(model.triangles > 100 && model.skeleton.unwrap().order.len() == 6);
        // pictures: one that is lost, one that is not a picture, and one that is right
        let right = format!("data:image/png;base64,{}", crate::made::base64(&png(&[[200, 100, 50]; 2])));
        let painted = other_stalk(&d, "painted.gltf", |doc| {
            doc["images"] = serde_json::json!([{"uri": "lost.png"}, {"uri": "data:image/png;base64,AAAA", "name": "Skin"}, {"uri": right}]);
            doc["textures"] = serde_json::json!([{"source": 0}, {"source": 1}, {"source": 2}]);
            doc["materials"][0]["normalTexture"] = serde_json::json!({"index": 0});
            doc["materials"][0]["occlusionTexture"] = serde_json::json!({"index": 1});
            doc["materials"][0]["pbrMetallicRoughness"]["baseColorTexture"] = serde_json::json!({"index": 2});
        });
        let model = load_model(&painted).unwrap();
        let look = &model.subs[0].material;
        assert!(look.normal.is_none() && look.texture.is_some());
        assert_eq!(model.notes.len(), 2, "{:?}", model.notes);
        assert!(model.notes[0].contains("lost.png") && model.notes[1].contains("Skin"), "{:?}", model.notes);
        std::fs::remove_dir_all(d).ok();
    }

    #[test]
    fn animated_models_get_simpler_versions_that_still_move() {
        let base = Arc::new(load_model(Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/template/outpost/hands.gltf"))).unwrap());
        assert!(base.triangles > 100_000, "high-resolution hands: {}", base.triangles);
        let sk = base.skeleton.as_ref().unwrap();
        assert!(sk.skins[0].joints.len() >= 30, "every finger has its own joints");
        assert!(!base.lods.is_empty());
        for lod in &base.lods {
            assert!(lod.triangles * 2 < base.triangles);
            assert!(lod.skeleton.is_some());
            for s in &lod.subs {
                let skin = s.skin.as_ref().expect("the simple version keeps its skin");
                assert_eq!(skin.positions.len() * 8, s.vertices.len());
                for w in &skin.weights {
                    assert!((w.iter().sum::<f32>() - 1.0).abs() < 1e-3);
                }
            }
        }
        // the trigger finger of the simple version bends with the clip like the full one
        let mut assets = Assets::new(std::env::temp_dir());
        let mut mesh = crate::scene::MeshRenderer::primitive(crate::scene::Shape::Cube);
        mesh.animation = "Fire".into();
        mesh.anim.time = 0.035;
        let full = assets.card_pose(1, &base, &mesh, None).expect("posed on the graphics card").joints;
        let lod = base.lods[0].clone();
        let low = assets.card_pose(2, &lod, &mesh, None).unwrap().joints;
        assert_eq!(full[0].len(), low[0].len());
        assert!(full[0].iter().zip(low[0].iter()).all(|(a, b)| a.abs_diff_eq(*b, 1e-5)));
    }

    #[test]
    fn materials_levels_of_detail_and_glass() {
        let d = tmp("pbr");
        std::fs::write(
            d.join("m.mtl"),
            "newmtl glass\nKd 0.5 0.6 0.7\nd 0.3\nPr 0.05\nPm 0\nnewmtl lamp\nKd 1 1 1\nKe 4 3 2\nnorm lamp_n.png\n",
        )
        .unwrap();
        // a finely divided sphere: thousands of triangles, two materials
        let mut obj = String::from("mtllib m.mtl\n");
        let (rings, segs) = (60, 60);
        for r in 0..=rings {
            for k in 0..segs {
                let (a, b) = (r as f32 / rings as f32 * std::f32::consts::PI, k as f32 / segs as f32 * std::f32::consts::TAU);
                obj += &format!("v {} {} {}\nvn {} {} {}\n", a.sin() * b.cos(), a.cos(), a.sin() * b.sin(), a.sin() * b.cos(), a.cos(), a.sin() * b.sin());
            }
        }
        for r in 0..rings {
            obj += if r < rings / 2 { "usemtl glass\n" } else { "usemtl lamp\n" };
            for k in 0..segs {
                let i = |r: usize, k: usize| r * segs + k % segs + 1;
                let (a, b, c, e) = (i(r, k), i(r + 1, k), i(r + 1, k + 1), i(r, k + 1));
                obj += &format!("f {a}//{a} {b}//{b} {c}//{c}\nf {a}//{a} {c}//{c} {e}//{e}\n");
            }
        }
        std::fs::write(d.join("ball.obj"), obj).unwrap();
        let m = load_model(&d.join("ball.obj")).unwrap();
        let glass = m.subs.iter().find(|s| s.material.opacity < 1.0).expect("a see-through part");
        assert!((glass.material.opacity - 0.3).abs() < 1e-6 && (glass.material.rough - 0.05).abs() < 1e-6);
        let lamp = m.subs.iter().find(|s| s.material.opacity == 1.0).unwrap();
        assert_eq!(lamp.material.emissive, [4.0, 3.0, 2.0]);
        // simpler versions were made, each much lighter, keeping the shape
        assert!(m.triangles > 5000);
        assert_eq!(m.lods.len(), 2, "{}", m.triangles);
        assert!(m.lods[0].triangles * 10 < m.triangles * 8 && m.lods[1].triangles * 3 < m.triangles, "{} {} {}", m.triangles, m.lods[0].triangles, m.lods[1].triangles);
        assert!((m.lods[1].half - m.half).length() < 0.15, "same size: {:?} {:?}", m.lods[1].half, m.half);
        assert!(m.lods[1].subs.iter().any(|s| s.material.opacity < 1.0), "materials are kept");
    }

    fn png(pixels: &[[u8; 3]]) -> Vec<u8> {
        let img = image::RgbImage::from_fn(pixels.len() as u32, 1, |x, _| image::Rgb(pixels[x as usize]));
        let mut out = std::io::Cursor::new(vec![]);
        img.write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    fn pixel(t: &Option<Arc<TextureData>>, x: usize) -> [u8; 3] {
        let t = t.as_ref().expect("a picture");
        [0, 1, 2].map(|c| t.rgba[x * 4 + c])
    }

    #[test]
    fn a_gltf_keeps_every_map_of_its_materials() {
        let d = tmp("maps");
        let uri = |mime: &str, data: &[u8]| format!("data:{mime};base64,{}", crate::made::base64(data));
        // a triangle: positions, then two sets of texture coordinates
        let numbers = [0.0f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5];
        let bytes: Vec<u8> = numbers.iter().flat_map(|n| n.to_le_bytes()).collect();
        let images = [
            png(&[[200, 100, 50], [10, 20, 30]]),    // colour
            png(&[[1, 60, 70], [2, 160, 170]]),      // roughness in green, metal in blue
            png(&[[0, 9, 9], [100, 9, 9]]),          // occlusion in red
            png(&[[0, 0, 0], [255, 128, 0]]),        // light of its own
        ];
        let images: Vec<String> = images.iter().map(|i| format!(r#"{{"uri":"{}"}}"#, uri("image/png", i))).collect();
        let gltf = format!(
            r#"{{"asset":{{"version":"2.0"}},"scene":0,"scenes":[{{"nodes":[0]}}],"nodes":[{{"mesh":0}}],
            "extensionsUsed":["KHR_texture_transform","KHR_materials_emissive_strength"],"extensionsRequired":["KHR_texture_transform"],
            "meshes":[{{"primitives":[{{"attributes":{{"POSITION":0,"TEXCOORD_0":1,"TEXCOORD_1":2}},"material":0}}]}}],
            "materials":[{{"pbrMetallicRoughness":{{"baseColorFactor":[0.5,0,1,1],"roughnessFactor":0.8,"metallicFactor":0.9,
                "baseColorTexture":{{"index":0,"extensions":{{"KHR_texture_transform":{{"offset":[0.25,0],"rotation":1.5707963,"scale":[2,3]}}}}}},
                "metallicRoughnessTexture":{{"index":1}}}},
              "occlusionTexture":{{"index":2,"strength":0.5}},"normalTexture":{{"index":1,"texCoord":1}},
              "emissiveTexture":{{"index":3}},"emissiveFactor":[1,0.5,0.25],"extensions":{{"KHR_materials_emissive_strength":{{"emissiveStrength":4}}}}}}],
            "samplers":[{{"wrapS":33071,"wrapT":33648}}],
            "textures":[{{"source":0,"sampler":0}},{{"source":1}},{{"source":2}},{{"source":3}}],"images":[{}],
            "accessors":[{{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,0],"max":[1,1,0]}},
              {{"bufferView":1,"componentType":5126,"count":3,"type":"VEC2"}},{{"bufferView":2,"componentType":5126,"count":3,"type":"VEC2"}}],
            "bufferViews":[{{"buffer":0,"byteLength":36}},{{"buffer":0,"byteOffset":36,"byteLength":24}},{{"buffer":0,"byteOffset":60,"byteLength":24}}],
            "buffers":[{{"byteLength":84,"uri":"{}"}}]}}"#,
            images.join(","),
            uri("application/octet-stream", &bytes),
        );
        std::fs::write(d.join("m.gltf"), gltf).unwrap();
        let m = load_model(&d.join("m.gltf")).unwrap();
        let look = &m.subs[0].material;
        // half of the light is a brighter grey on screen than half of the white
        assert!((look.color[0] - 0.73).abs() < 0.01 && look.color[1] == 0.0 && look.color[2] == 1.0, "{:?}", look.color);
        assert_eq!((look.rough, look.metal), (0.8, 0.9));
        assert_eq!(pixel(&look.texture, 0), [200, 100, 50]);
        assert_eq!(look.texture.as_ref().unwrap().past_edge, [PastEdge::Stretch, PastEdge::Mirror]);
        assert_eq!((pixel(&look.finish, 0), pixel(&look.finish, 1)), ([127, 60, 70], [177, 160, 170]));
        assert_eq!(pixel(&look.glow, 1), [255, 128, 0]);
        assert_eq!(look.emissive, [4.0, 2.0, 1.0]);
        assert!(look.normal.is_none(), "the coordinates of this picture are not kept");
        // the coordinates (0,0), (1,0) and (0,1): scaled, turned and moved
        let uv: Vec<Vec2> = m.subs[0].vertices.chunks_exact(8).map(|v| Vec2::new(v[6], v[7])).collect();
        for (got, want) in uv.iter().zip([Vec2::new(0.25, 0.0), Vec2::new(0.25, -2.0), Vec2::new(3.25, 0.0)]) {
            assert!((*got - want).length() < 1e-3, "{uv:?}");
        }
        std::fs::remove_dir_all(d).ok();
    }

    #[test]
    fn an_obj_keeps_every_map_of_its_materials() {
        let d = tmp("mtl_maps");
        for (name, grey) in [("rough", 60u8), ("metal", 200), ("glow", 90)] {
            std::fs::write(d.join(format!("{name}.png")), png(&[[grey; 3], [grey; 3]])).unwrap();
        }
        std::fs::write(d.join("orm.png"), png(&[[10, 20, 30], [10, 20, 30]])).unwrap();
        std::fs::write(
            d.join("m.mtl"),
            "newmtl a\nKd 0.8 0.8 0.8\nPr 0\nPm 0\nmap_Pr rough.png\nmap_Pm metal.png\nmap_Ke glow.png\n\
             newmtl b\nPr 0.5\nPm 0.4\nmap_ORM orm.png\nnewmtl c\nmap_RMA orm.png\n",
        )
        .unwrap();
        let faces: String = ["a", "b", "c"].map(|m| format!("usemtl {m}\nf 1 2 3\n")).concat();
        std::fs::write(d.join("m.obj"), format!("mtllib m.mtl\nv 0 0 0\nv 1 0 0\nv 0 1 0\n{faces}")).unwrap();
        let m = load_model(&d.join("m.obj")).unwrap();
        let look = |i: usize| &m.subs[i].material;
        // numbers of 0 next to a picture are what a program writes when it has nothing to say
        assert_eq!((look(0).rough, look(0).metal, look(0).emissive), (1.0, 1.0, [1.0; 3]));
        assert_eq!((pixel(&look(0).finish, 0), pixel(&look(0).glow, 0)), ([255, 60, 200], [90; 3]));
        assert_eq!((look(1).rough, look(1).metal, pixel(&look(1).finish, 0)), (0.5, 0.4, [10, 20, 30]));
        assert_eq!((look(2).rough, pixel(&look(2).finish, 0)), (1.0, [30, 10, 20]));
        std::fs::remove_dir_all(d).ok();
    }

    #[test]
    fn invalid_file_becomes_error() {
        let d = tmp("bad");
        std::fs::write(d.join("x.obj"), "v 0 0 0\n").unwrap();
        assert!(load_model(&d.join("x.obj")).is_err());
        std::fs::write(d.join("x.glb"), "garbage").unwrap();
        assert!(load_model(&d.join("x.glb")).is_err());
        std::fs::remove_dir_all(d).ok();
    }

    #[test]
    fn texture_names_in_mtl_may_have_spaces_and_options() {
        assert_eq!(mtl_file("wall.png").as_deref(), Some("wall.png"));
        assert_eq!(mtl_file("old stone wall.png").as_deref(), Some("old stone wall.png"));
        assert_eq!(mtl_file("-bm 0.5 my bumps.png").as_deref(), Some("my bumps.png"));
        assert_eq!(mtl_file("-s 1 1 1 -o 0.5 -clamp on tex\\a b.png").as_deref(), Some("tex/a b.png"));
        assert_eq!(mtl_file("-mm 0 1 -s 2 2 7 wonders.png").as_deref(), Some("wonders.png"), "up to three numbers belong to -s");
        assert_eq!(mtl_file("-x- strange.png").as_deref(), Some("strange.png"));
        assert_eq!(mtl_file(""), None);
        assert_eq!(mtl_file("-bm 0.5"), None);
    }

    #[test]
    fn obj_files_with_other_encodings_and_spaces_still_load() {
        let d = std::env::temp_dir().join(format!("cryo_latin_{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        image::RgbaImage::from_pixel(4, 4, image::Rgba([200, 10, 10, 255])).save(d.join("red brick.png")).unwrap();
        // "maçã" written in Latin-1: not valid UTF-8
        std::fs::write(d.join("m.mtl"), b"# ma\xe7\xe3\nnewmtl a\nKd 1 1 1\nmap_Kd red brick.png\n").unwrap();
        std::fs::write(d.join("m.obj"), b"# ma\xe7\xe3\nmtllib m.mtl\nv 0 0 0\nv 1 0 0\nv 0 1 0\nusemtl a\nf 1 2 3\n").unwrap();
        let m = load_model(&d.join("m.obj")).unwrap();
        assert!(m.subs[0].material.texture.is_some(), "the texture with a space in its name is found");
        std::fs::remove_dir_all(d).ok();
    }

    #[test]
    fn gltf_alpha_follows_the_material() {
        let px = |a: u8| [9, 9, 9, a];
        let apply = |m: TexAlpha, a: u8| {
            let mut p = px(a).to_vec();
            m.apply(&mut p);
            p[3]
        };
        let hole = |a: u8| (a as f32) < HOLE;
        // a solid material has no holes, whatever its picture says
        assert_eq!(apply(TexAlpha::Opaque, 0), 255);
        assert_eq!(apply(TexAlpha::AsIs, 40), 40);
        for cut in [1u16, 64, 128, 200, 255] {
            for a in 0..=255u8 {
                assert_eq!(hole(apply(TexAlpha::Cutoff(cut), a)), (a as u16) < cut, "alpha {a}, cutoff {cut}");
            }
        }
        assert!(!hole(apply(TexAlpha::Cutoff(0), 0)), "cutoff 0 hides nothing");
        assert!(hole(apply(TexAlpha::Cutoff(256), 255)), "a cutoff over 1 hides everything");
        // 16-bit pictures become 8-bit ones instead of being dropped
        let img = gltf::image::Data {
            pixels: [0xFFFFu16, 0x8000, 0x0000].iter().flat_map(|v| v.to_ne_bytes()).collect(),
            format: gltf::image::Format::R16G16B16,
            width: 1,
            height: 1,
        };
        assert_eq!(to_rgba8(&img).unwrap(), vec![255, 128, 0, 255]);
    }
}
