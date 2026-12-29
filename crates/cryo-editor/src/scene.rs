//! Scene model: entities, components and serialisation (.cryoscene).

use glam::{EulerRot, Mat4, Quat, Vec3};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Shape {
    Cube,
    Sphere,
    Plane,
    Cylinder,
    Cone,
    Capsule,
}

impl Shape {
    pub const ALL: [Shape; 6] =
        [Shape::Cube, Shape::Sphere, Shape::Plane, Shape::Cylinder, Shape::Cone, Shape::Capsule];

    pub fn label(self) -> &'static str {
        match self {
            Shape::Cube => "Cube",
            Shape::Sphere => "Sphere",
            Shape::Plane => "Plane",
            Shape::Cylinder => "Cylinder",
            Shape::Cone => "Cone",
            Shape::Capsule => "Capsule",
        }
    }

    /// Name used in scripts: `scene.spawn("cube", pos)`.
    pub fn from_script_name(s: &str) -> Option<Shape> {
        Some(match s.to_lowercase().as_str() {
            "cube" => Shape::Cube,
            "sphere" => Shape::Sphere,
            "plane" => Shape::Plane,
            "cylinder" => Shape::Cylinder,
            "cone" => Shape::Cone,
            "capsule" => Shape::Capsule,
            _ => return None,
        })
    }

    /// Half extents of the volume enclosing the mesh, in local space.
    pub fn half_extents(self) -> Vec3 {
        match self {
            Shape::Plane => Vec3::new(0.5, 0.01, 0.5),
            Shape::Capsule => Vec3::new(0.5, 1.0, 0.5),
            _ => Vec3::splat(0.5),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MeshRenderer {
    pub shape: Shape,
    /// Imported model (.obj, .gltf, .glb, .fbx), relative to the project. When present, replaces `shape`.
    #[serde(default)]
    pub model: Option<String>,
    /// Texture (.png, .jpg) applied over the colour.
    #[serde(default)]
    pub texture: Option<String>,
    pub color: [f32; 3],
    /// 0 = matte, 1 = glossy
    #[serde(default = "default_shine")]
    pub shininess: f32,
    /// Ignores lighting (good for objects that "glow").
    #[serde(default)]
    pub unlit: bool,
    #[serde(default = "yes")]
    pub cast_shadow: bool,
    /// Whether decals are painted on it (never on what a skeleton moves).
    #[serde(default = "yes", skip_serializing_if = "is_yes")]
    pub decals: bool,
    /// Bounding box of the imported model (centre, half size), in local space.
    #[serde(default)]
    pub model_bounds: Option<([f32; 3], [f32; 3])>,
    /// Animation clip of a rigged model playing on this entity (empty = rest pose).
    #[serde(default)]
    pub animation: String,
    #[serde(default = "one")]
    pub anim_speed: f32,
    #[serde(default = "yes")]
    pub anim_loop: bool,
    /// A second clip mixed into the main one (walk + run): `blend` 0 is only `animation`,
    /// 1 is only `blend_clip`. Both play in step, whatever their lengths.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub blend_clip: String,
    #[serde(default)]
    pub blend: f32,
    /// Clips played over the main one, on the whole body or on one branch of the skeleton
    /// (an attack on the arms while the legs keep running).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub layers: Vec<AnimLayer>,
    /// A state machine that chooses the clip from parameters set by scripts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub animator: Option<crate::animator::Animator>,
    /// Inverse kinematics: feet on the ground, head looking at a target, hands reaching.
    #[serde(default, skip_serializing_if = "IkSettings::is_off")]
    pub ik: IkSettings,
    /// The clip moves the character: the root bone's travel on the ground is taken out of the
    /// pose and applied to the entity (or to the first parent with a physics body).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub root_motion: bool,
    /// Weights of its morphs (a smile, closed eyes) that do not come from the clips, by name: set in the
    /// Inspector, by a script or by the Timeline.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub morphs: BTreeMap<String, f32>,
    /// Several clips mixed by weight, playing in step (a 2D blend of the Animator); when not
    /// empty it replaces `animation` + `blend_clip` in the pose.
    #[serde(skip)]
    pub mix: Vec<(String, f32)>,
    #[serde(skip)]
    pub anim: AnimState,
}

/// A clip playing over the main animation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AnimLayer {
    pub clip: String,
    #[serde(default = "one")]
    pub weight: f32,
    /// Only this bone and the ones below it are moved (empty = the whole body).
    #[serde(default)]
    pub mask: String,
    #[serde(default = "one")]
    pub speed: f32,
    #[serde(default = "yes")]
    pub looping: bool,
    /// Adds its motion on top of the pose instead of replacing it (breathing, recoil, leaning).
    #[serde(default)]
    pub additive: bool,
    #[serde(skip)]
    pub time: f32,
    /// The weight the layer is fading to (scripts); it is removed once it fades to 0.
    #[serde(skip)]
    pub target: Option<f32>,
}

impl AnimLayer {
    pub fn new(clip: &str) -> Self {
        AnimLayer { clip: clip.into(), weight: 1.0, mask: String::new(), speed: 1.0, looping: true, additive: false, time: 0.0, target: None }
    }
}

/// Inverse kinematics settings of a rigged model. Bone names left empty are found by name
/// ("Foot", "LeftLeg", "ShinL", "Head"...).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct IkSettings {
    /// Plants the feet on the ground under them (slopes, steps).
    #[serde(default)]
    pub feet: bool,
    #[serde(default)]
    pub left_foot: String,
    #[serde(default)]
    pub right_foot: String,
    /// Height of the ankle (or of the end of the shin) above the sole.
    #[serde(default = "foot_height")]
    pub foot_height: f32,
    /// How far up or down a foot may move to reach the ground.
    #[serde(default = "max_step")]
    pub max_step: f32,
    /// Turns the head towards the look target set by scripts.
    #[serde(default)]
    pub look: bool,
    #[serde(default)]
    pub head: String,
    /// Largest turn of the head, in degrees.
    #[serde(default = "look_limit")]
    pub look_limit: f32,
    #[serde(default = "one")]
    pub weight: f32,
}

fn foot_height() -> f32 {
    0.08
}

fn max_step() -> f32 {
    0.45
}

fn look_limit() -> f32 {
    70.0
}

impl Default for IkSettings {
    fn default() -> Self {
        IkSettings {
            feet: false,
            left_foot: String::new(),
            right_foot: String::new(),
            foot_height: foot_height(),
            max_step: max_step(),
            look: false,
            head: String::new(),
            look_limit: look_limit(),
            weight: 1.0,
        }
    }
}

impl IkSettings {
    pub fn is_off(&self) -> bool {
        *self == IkSettings::default()
    }
}

/// Where the entity's skeletal animation is right now (not saved with the scene).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AnimState {
    pub time: f32,
    /// The clip that was playing before, while the two are being blended.
    pub prev: String,
    pub prev_time: f32,
    pub prev_speed: f32,
    pub prev_loop: bool,
    /// 1 right after changing clips, falling to 0 as the new one takes over.
    pub fade: f32,
    /// Seconds the current cross-fade lasts (0 = the default quarter of a second).
    pub fade_len: f32,
    /// The mix the previous clip had when it was replaced.
    pub prev_blend: (String, f32),
    /// Where the state machine is.
    pub machine: crate::animator::MachineState,
    /// World point the head turns to (scripts: `look_at_point`).
    pub look: Option<Vec3>,
    /// World points the left and right hands reach for (scripts: `reach`).
    pub hands: [Option<Vec3>; 2],
    /// Where the bones are while it falls like a rag doll: the clips wait.
    pub limp: Option<crate::ragdoll::Limp>,
    /// The pose it gets up from, instead of the clip before, until the fade is over.
    pub lying: Option<std::sync::Arc<Vec<crate::skel::Trs>>>,
    /// Morphs on their way to another weight.
    pub turns: Vec<Turn>,
}

/// A morph that goes little by little from a weight to the one it should have.
#[derive(Clone, Debug, PartialEq)]
pub struct Turn {
    pub morph: String,
    pub from: f32,
    pub time: f32,
    pub seconds: f32,
}

fn one() -> f32 {
    1.0
}

fn default_shine() -> f32 {
    0.3
}

impl MeshRenderer {
    /// Switches to another clip, blending from the current pose (`blend` seconds).
    pub fn play_animation(&mut self, clip: &str, blend: bool) {
        if self.animation == clip {
            return;
        }
        self.play_animation_over(clip, if blend { 0.25 } else { 0.0 });
    }

    /// Switches to another clip, cross-fading over `seconds` (0 = cut).
    pub fn play_animation_over(&mut self, clip: &str, seconds: f32) {
        // (getting up, it goes on from the ground)
        if seconds > 0.0 && self.anim.lying.is_some() && self.anim.fade > 0.0 {
            self.animation = clip.to_string();
            self.anim.time = 0.0;
            return;
        }
        self.anim.lying = None;
        self.anim.prev = std::mem::replace(&mut self.animation, clip.to_string());
        self.anim.prev_blend = (self.blend_clip.clone(), self.blend);
        self.anim.prev_time = self.anim.time;
        self.anim.prev_speed = self.anim_speed;
        self.anim.prev_loop = self.anim_loop;
        self.anim.fade = if seconds > 0.0 { 1.0 } else { 0.0 };
        self.anim.fade_len = seconds;
        self.anim.time = 0.0;
    }

    /// Gives one of its morphs this weight, in so many seconds. `None` leaves it to the clips again.
    pub fn set_morph(&mut self, sk: &crate::skel::Skeleton, morph: usize, weight: Option<f32>, seconds: f32) {
        let from = crate::pose::morphs(sk, self)[morph];
        let name = &sk.morphs[morph].name;
        self.anim.turns.retain(|t| t.morph != *name);
        match weight.filter(|w| w.is_finite()) {
            Some(w) => _ = self.morphs.insert(name.clone(), w.clamp(-10.0, 10.0)),
            None => _ = self.morphs.remove(name),
        }
        if seconds > 0.0 {
            self.anim.turns.push(Turn { morph: name.clone(), from, time: 0.0, seconds });
        }
    }

    /// Adds a layer playing `clip`, or changes the one already playing it; the weight fades
    /// over 0.2 s, and a layer faded to 0 is removed.
    pub fn set_layer(&mut self, clip: &str, weight: f32, mask: Option<&str>) {
        let weight = weight.clamp(0.0, 1.0);
        match self.layers.iter_mut().find(|l| l.clip == clip) {
            Some(l) => {
                l.target = Some(weight);
                if let Some(m) = mask {
                    l.mask = m.to_string();
                }
            }
            None if weight > 0.0 => {
                let mut l = AnimLayer::new(clip);
                l.weight = 0.0;
                l.target = Some(weight);
                l.mask = mask.unwrap_or_default().to_string();
                self.layers.push(l);
            }
            None => {}
        }
    }

    /// Advances the animation clock (and the state machine, the layers and their fades).
    /// Returns how far root motion moved the model this step, in model space (zero without it).
    pub fn advance_animation(&mut self, dt: f32) -> Vec3 {
        self.anim.turns.iter_mut().for_each(|t| t.time += dt);
        self.anim.turns.retain(|t| t.time < t.seconds);
        // the clips of who fell wait until it gets up, and its face still moves
        if self.anim.limp.is_some() {
            return Vec3::ZERO;
        }
        if self.animator.is_some() {
            crate::animator::step(self, dt);
        }
        for l in &mut self.layers {
            l.time += dt * l.speed;
            if let Some(target) = l.target {
                let step = dt / 0.2;
                l.weight = if l.weight < target { (l.weight + step).min(target) } else { (l.weight - step).max(target) };
            }
        }
        self.layers.retain(|l| !(l.target == Some(0.0) && l.weight <= 0.0));
        if self.animation.is_empty() && self.anim.fade <= 0.0 && self.mix.is_empty() {
            return Vec3::ZERO;
        }
        let t0 = self.anim.time;
        self.anim.time += dt * self.anim_speed;
        self.anim.prev_time += dt * self.anim.prev_speed;
        let len = if self.anim.fade_len > 0.0 { self.anim.fade_len } else { 0.25 };
        self.anim.fade = (self.anim.fade - dt / len).max(0.0);
        if self.anim.fade <= 0.0 {
            self.anim.lying = None;
        }
        if !self.root_motion {
            return Vec3::ZERO;
        }
        let Some(model) = self.model.as_deref() else { return Vec3::ZERO };
        // the clips playing now move the model by their weights, each in step with the first
        // (the clip being faded out does not move it)
        let t1 = self.anim.time;
        let mut clips: Vec<(&str, f32)> = if self.mix.is_empty() {
            let b = if self.blend_clip.is_empty() { 0.0 } else { self.blend.clamp(0.0, 1.0) };
            vec![(self.animation.as_str(), 1.0 - b), (self.blend_clip.as_str(), b)]
        } else {
            self.mix.iter().map(|(c, w)| (c.as_str(), *w)).collect()
        };
        clips.retain(|c| c.1 > 0.0 && !c.0.is_empty());
        let total: f32 = clips.iter().map(|c| c.1).sum();
        let first = clips.first().and_then(|c| crate::assets::clip_duration(model, c.0)).unwrap_or(0.0);
        let mut d = Vec3::ZERO;
        for (clip, w) in clips {
            let len = crate::assets::clip_duration(model, clip).unwrap_or(0.0);
            let k = if first > 0.0 && len > 0.0 { len / first } else { 1.0 };
            d += crate::assets::root_motion_delta(model, clip, t0 * k, t1 * k, self.anim_loop).unwrap_or(Vec3::ZERO) * (w / total.max(1e-6));
        }
        Vec3::new(d.x, 0.0, d.z)
    }

    /// Whether the pose changes over time or depends on more than one clip.
    pub fn is_animated(&self) -> bool {
        let clips = !self.animation.is_empty() || !self.mix.is_empty() || !self.layers.is_empty();
        clips || self.animator.is_some() || self.anim.fade > 0.0 || !self.anim.turns.is_empty()
    }

    pub fn primitive(shape: Shape) -> Self {
        MeshRenderer {
            shape,
            model: None,
            texture: None,
            color: [0.8, 0.8, 0.82],
            shininess: 0.3,
            unlit: false,
            cast_shadow: true,
            decals: true,
            model_bounds: None,
            animation: String::new(),
            anim_speed: 1.0,
            anim_loop: true,
            blend_clip: String::new(),
            blend: 0.0,
            layers: vec![],
            animator: None,
            ik: IkSettings::default(),
            root_motion: false,
            morphs: BTreeMap::new(),
            mix: vec![],
            anim: AnimState::default(),
        }
    }

    /// (centre, half extents) of the volume enclosing the mesh, in local space.
    pub fn local_bounds(&self) -> (Vec3, Vec3) {
        match (&self.model, &self.model_bounds) {
            (Some(_), Some((c, h))) => (Vec3::from_array(*c), Vec3::from_array(*h)),
            _ => (Vec3::ZERO, self.shape.half_extents()),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum LightKind {
    Directional,
    Point,
    /// Spotlight: cone of light pointing along the entity's forward (-Z).
    Spot,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Light {
    pub kind: LightKind,
    pub color: [f32; 3],
    pub intensity: f32,
    pub range: f32,
    /// Cone opening (degrees) — spotlights only.
    #[serde(default = "default_angle")]
    pub angle: f32,
    /// Casts shadows (first directional light only).
    #[serde(default = "yes")]
    pub shadows: bool,
    /// How far from the camera the shadows of a directional light reach, in metres.
    #[serde(default = "shadow_reach")]
    pub shadow_distance: f32,
}

pub fn shadow_reach() -> f32 {
    100.0
}

fn default_angle() -> f32 {
    35.0
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Camera {
    pub fov: f32,
    pub near: f32,
    pub far: f32,
    /// Whose part of the screen it fills (1 to 4), when the screen is divided. 0: all of it.
    #[serde(default, skip_serializing_if = "is_zero_u8")]
    pub player: u8,
}

impl Default for Camera {
    fn default() -> Self {
        Camera { fov: 60.0, near: 0.1, far: 500.0, player: 0 }
    }
}

/// A part of the screen, and the camera that fills it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    pub camera: u64,
    pub player: u8,
    /// Left, top, width and height, from 0 to 1.
    pub area: [f32; 4],
}

/// The parts of the screen, for some players. With three, the first one has half of it.
fn areas(players: usize, stacked: bool) -> Vec<[f32; 4]> {
    let halves = |[x, y, w, h]: [f32; 4], stacked: bool| {
        if stacked { [[x, y, w, h / 2.0], [x, y + h / 2.0, w, h / 2.0]] } else { [[x, y, w / 2.0, h], [x + w / 2.0, y, w / 2.0, h]] }
    };
    let all = [0.0, 0.0, 1.0, 1.0];
    let [first, second] = halves(all, stacked);
    match players {
        0 | 1 => vec![all],
        2 => vec![first, second],
        3 => [vec![first], halves(second, !stacked).to_vec()].concat(),
        // (in the order in which one reads)
        _ => halves(all, true).into_iter().flat_map(|half| halves(half, false)).collect(),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum BodyKind {
    /// Does not move; other bodies collide with it.
    Static,
    /// Moved by physics (gravity, collisions).
    Dynamic,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum ColliderShape {
    Box,
    Sphere,
    /// The triangles of the imported model (static bodies only; others fall back to Box).
    /// On a terrain model it is the terrain's height field.
    Mesh,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Physics {
    pub kind: BodyKind,
    pub collider: ColliderShape,
    pub use_gravity: bool,
    pub bounciness: f32,
    pub friction: f32,
    /// Trigger: detects contact (`collide` event) but does not block.
    pub is_trigger: bool,
    /// Dynamic bodies only: collisions also make the body spin, roll and tip over.
    #[serde(default)]
    pub can_rotate: bool,
    #[serde(skip)]
    pub velocity: Vec3,
    /// Spin in world space (radians per second around each axis).
    #[serde(skip)]
    pub angular: Vec3,
    #[serde(skip)]
    pub grounded: bool,
    /// What it stands on.
    #[serde(skip)]
    pub ground: Option<crate::physics::Ground>,
    /// Triangles of a Mesh collider in local space, filled when Play starts.
    #[serde(skip)]
    pub mesh: Option<std::sync::Arc<Vec<[Vec3; 3]>>>,
    /// Filled when the model is a terrain: the Mesh collider then uses its height field.
    #[serde(skip)]
    pub terrain: Option<std::sync::Arc<crate::terrain::Heightfield>>,
    /// Whether what stands on it goes along when it moves and turns (platforms, lifts).
    #[serde(default = "yes", skip_serializing_if = "is_yes")]
    pub carries: bool,
    /// Collision layer (0 to 15): bodies collide only when each one's mask has the other's layer.
    #[serde(default, skip_serializing_if = "is_zero_u8")]
    pub layer: u8,
    /// The layers this body collides with (a bit per layer; all by default).
    #[serde(default = "all_layers", skip_serializing_if = "is_all_layers")]
    pub mask: u32,
    /// Moved by a character controller (Rapier physics): climbs steps, walks slopes, sticks to
    /// the ground going down, slides along walls. Scripts set its velocity as usual.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub character: bool,
    /// Continuous collision detection (Rapier physics): fast bodies (bullets, thrown objects)
    /// never pass through thin walls.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ccd: bool,
    /// Joined to another body or to the world (Rapier physics).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub joint: Option<Joint>,
    /// Its model fell like a rag doll: the pieces of the model are its body now.
    #[serde(skip)]
    pub fallen: bool,
}

pub(crate) fn is_zero_u8(v: &u8) -> bool {
    *v == 0
}
fn all_layers() -> u32 {
    u32::MAX
}
fn is_all_layers(v: &u32) -> bool {
    *v == u32::MAX
}

/// Which physics simulates a scene.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum PhysicsEngine {
    /// Cryo's own simple physics (what scenes made before 0.23 use).
    #[default]
    Classic,
    /// The Rapier engine: stable stacks, joints, character controller, fast bodies.
    Rapier,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum JointKind {
    /// Holds the two together rigidly.
    Fixed,
    /// Turns around an axis (doors, wheels, levers).
    Hinge,
    /// Turns freely around a point (chains, ragdoll shoulders).
    Ball,
    /// Pulls towards a rest length, like a spring.
    Spring,
    /// Keeps them at most a length apart (ropes, chains).
    Rope,
}

impl JointKind {
    pub const ALL: [JointKind; 5] = [JointKind::Hinge, JointKind::Ball, JointKind::Fixed, JointKind::Spring, JointKind::Rope];
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Joint {
    pub kind: JointKind,
    /// The other entity (0 = fixed to the world at the anchor).
    #[serde(default)]
    pub other: u64,
    /// Where the joint is, in this entity's space.
    #[serde(default)]
    pub anchor: [f32; 3],
    /// Hinge axis, in this entity's space.
    #[serde(default = "y_axis")]
    pub axis: [f32; 3],
    /// Hinge limits in degrees (none when min >= max).
    #[serde(default)]
    pub limits: [f32; 2],
    /// Spring: rest length (also the rope's length).
    #[serde(default = "one")]
    pub length: f32,
    #[serde(default = "d_stiffness")]
    pub stiffness: f32,
    #[serde(default = "d_damping")]
    pub damping: f32,
}

fn y_axis() -> [f32; 3] {
    [0.0, 1.0, 0.0]
}
fn d_stiffness() -> f32 {
    40.0
}
fn d_damping() -> f32 {
    2.0
}

impl Joint {
    pub fn new(kind: JointKind) -> Self {
        Joint { kind, other: 0, anchor: [0.0; 3], axis: y_axis(), limits: [0.0; 2], length: 1.0, stiffness: d_stiffness(), damping: d_damping() }
    }
}

impl Physics {
    pub fn new(kind: BodyKind, collider: ColliderShape) -> Self {
        Physics {
            kind,
            collider,
            use_gravity: true,
            bounciness: 0.0,
            friction: 0.5,
            is_trigger: false,
            velocity: Vec3::ZERO,
            grounded: false,
            ground: None,
            carries: true,
            can_rotate: false,
            angular: Vec3::ZERO,
            mesh: None,
            terrain: None,
            layer: 0,
            mask: u32::MAX,
            character: false,
            ccd: false,
            joint: None,
            fallen: false,
        }
    }

    /// Whether two bodies' layers let them collide.
    pub fn meets(&self, other: &Physics) -> bool {
        self.mask & (1 << other.layer.min(15)) != 0 && other.mask & (1 << self.layer.min(15)) != 0
    }
}

/// Value of a script `prop` saved in the scene.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum PropValue {
    Num(f64),
    Bool(bool),
    Text(String),
    Vec3([f64; 3]),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct ScriptRef {
    /// Path relative to the project folder, e.g. `scripts/Player.cryo`.
    pub path: String,
    /// `prop` values changed in the Inspector.
    #[serde(default)]
    pub props: BTreeMap<String, PropValue>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Entity {
    pub id: u64,
    pub name: String,
    /// Free label used to find groups of entities from scripts (`scene.tagged("enemy")`).
    #[serde(default)]
    pub tag: String,
    #[serde(default)]
    pub parent: Option<u64>,
    pub position: Vec3,
    /// Euler angles in degrees (X, Y, Z).
    pub rotation: Vec3,
    pub scale: Vec3,
    #[serde(default = "yes")]
    pub visible: bool,
    #[serde(default)]
    pub mesh: Option<MeshRenderer>,
    #[serde(default)]
    pub light: Option<Light>,
    #[serde(default)]
    pub camera: Option<Camera>,
    #[serde(default)]
    pub physics: Option<Physics>,
    #[serde(default)]
    pub script: Option<ScriptRef>,
    /// Particles it keeps emitting (Inspector > Particles).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emitter: Option<crate::fx::Emitter>,
    /// A picture projected onto what is inside its box.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decal: Option<crate::decal::Decal>,
    /// A sound that it makes, wherever it goes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sound: Option<crate::sound::SoundSource>,
    /// Sounds echo inside of its box.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub echo: Option<crate::sound::EchoZone>,
    /// Another scene that comes to where it is when someone gets near (see `areas.rs`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub area: Option<crate::areas::Area>,
    /// Walks the baked navigation area by itself (scripts: `move_to`, `chase`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<crate::navmesh::NavAgent>,
    /// Agents jump from it to another object.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nav_link: Option<crate::navmesh::NavLink>,
    /// Placed from a prefab and still linked to it (see `prefab.rs`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefab: Option<crate::prefab::PrefabLink>,
}

fn yes() -> bool {
    true
}

fn is_yes(on: &bool) -> bool {
    *on
}

impl Entity {
    pub fn rotation_quat(&self) -> Quat {
        Quat::from_euler(
            EulerRot::YXZ,
            self.rotation.y.to_radians(),
            self.rotation.x.to_radians(),
            self.rotation.z.to_radians(),
        )
    }
    pub fn local_matrix(&self) -> Mat4 {
        Mat4::from_scale_rotation_translation(self.scale, self.rotation_quat(), self.position)
    }
    pub fn forward(&self) -> Vec3 {
        self.rotation_quat() * Vec3::NEG_Z
    }
    pub fn right(&self) -> Vec3 {
        self.rotation_quat() * Vec3::X
    }
    pub fn up(&self) -> Vec3 {
        self.rotation_quat() * Vec3::Y
    }
    /// Rewrites what the entity's components say about other entities (the body at the other end
    /// of a joint, the end of a jump link) after ids changed. `None` forgets the reference.
    pub fn remap_refs(&mut self, new_id: impl Fn(u64) -> Option<u64>) {
        if let Some(l) = self.nav_link.as_mut().filter(|l| l.to != 0) {
            l.to = new_id(l.to).unwrap_or(0);
        }
        if let Some(j) = self.physics.as_mut().and_then(|p| p.joint.as_mut()) {
            if j.other != 0 {
                j.other = new_id(j.other).unwrap_or(0);
            }
        }
    }
    /// Rotates the entity so its forward (-Z) points at `target`.
    pub fn look_at(&mut self, target: Vec3) {
        let d = target - self.position;
        if d.length_squared() < 1e-10 {
            return;
        }
        let d = d.normalize();
        let yaw = (-d.x).atan2(-d.z);
        let pitch = d.y.clamp(-1.0, 1.0).asin();
        self.rotation = Vec3::new(pitch.to_degrees(), yaw.to_degrees(), 0.0);
    }
}

/// Self-healing O(1) entity-ID -> Vec index lookup cache. Transparent to Eq and serde.
#[derive(Clone, Debug, Default)]
struct IdIndex(std::cell::RefCell<std::collections::HashMap<u64, usize>>);

impl PartialEq for IdIndex {
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Scene {
    /// The format of the file (see `format.rs`).
    #[serde(default)]
    pub version: u32,
    pub entities: Vec<Entity>,
    pub next_id: u64,
    pub ambient: [f32; 3],
    pub sky_top: [f32; 3],
    pub sky_horizon: [f32; 3],
    #[serde(default = "default_gravity")]
    pub gravity: f32,
    /// Distance fog, in the colour of the horizon: 0 is off, 0.02 is a light haze, 0.06 is thick.
    #[serde(default)]
    pub fog: f32,
    /// Surface relief: textures also bump the lighting (0 is off, 1 is normal, 2 is strong).
    #[serde(default)]
    pub relief: f32,
    /// Post-processing (0 = off): glow around bright lights, shading in creases and corners,
    /// and reflections of what is on screen in glossy surfaces.
    #[serde(default)]
    pub bloom: f32,
    #[serde(default)]
    pub ssao: f32,
    #[serde(default)]
    pub reflections: f32,
    /// Light bounced around by lamps (an approximation of global illumination): 0 is off.
    #[serde(default)]
    pub indirect: f32,
    /// Animation clips and cutscenes (see `anim.rs`).
    #[serde(default)]
    pub animations: Vec<crate::anim::Clip>,
    /// How the walkable area for agents is baked.
    #[serde(default)]
    pub navigation: crate::navmesh::NavSettings,
    #[serde(default)]
    pub physics_engine: PhysicsEngine,
    /// The screens of two players are one above the other, and not side by side.
    #[serde(default)]
    pub stacked: bool,
    #[serde(skip)]
    id_index: IdIndex,
}

fn default_gravity() -> f32 {
    -9.81
}

/// The inverse of an object's matrix, or `None` when it has none that can be used: a scale of 0
/// in some direction. (Models in millimetres scaled by 0.001 are small but fine.)
pub fn inverse_of(m: Mat4) -> Option<Mat4> {
    let d = m.determinant();
    if !d.is_finite() || d.abs() < 1e-18 {
        return None;
    }
    Some(m.inverse()).filter(|i| i.is_finite())
}

impl Scene {
    pub fn empty() -> Self {
        Scene {
            version: crate::format::current(crate::format::SCENE),
            entities: vec![],
            next_id: 1,
            ambient: [0.30, 0.33, 0.40],
            sky_top: [0.16, 0.32, 0.58],
            sky_horizon: [0.66, 0.78, 0.90],
            fog: 0.0,
            relief: 0.0,
            bloom: 0.0,
            ssao: 0.0,
            reflections: 0.0,
            indirect: 0.0,
            gravity: default_gravity(),
            animations: vec![],
            navigation: Default::default(),
            physics_engine: PhysicsEngine::Classic,
            stacked: false,
            id_index: IdIndex::default(),
        }
    }

    /// Starting scene: ground, cube, light and camera — as in the well-known engines.
    pub fn default_scene() -> Self {
        let mut s = Scene::empty();
        let cam = s.add_camera();
        let e = s.get_mut(cam).unwrap();
        e.position = Vec3::new(0.0, 3.0, 8.0);
        e.rotation = Vec3::new(-15.0, 0.0, 0.0);
        s.add_light(LightKind::Directional);
        let ground = s.add_mesh(Shape::Cube);
        let e = s.get_mut(ground).unwrap();
        e.name = "Ground".into();
        e.position = Vec3::new(0.0, -0.25, 0.0);
        e.scale = Vec3::new(20.0, 0.5, 20.0);
        e.mesh.as_mut().unwrap().color = [0.35, 0.42, 0.36];
        e.physics = Some(Physics::new(BodyKind::Static, ColliderShape::Box));
        let cube = s.add_mesh(Shape::Cube);
        s.get_mut(cube).unwrap().position = Vec3::new(0.0, 0.5, 0.0);
        s
    }

    fn index_of(&self, id: u64) -> Option<usize> {
        {
            let map = self.id_index.0.borrow();
            if let Some(&idx) = map.get(&id) {
                if self.entities.get(idx).map(|e| e.id == id).unwrap_or(false) {
                    return Some(idx);
                }
            }
        }
        // not where the cache says: really absent (asked often for destroyed entities, so the
        // cache is left alone), or the list changed
        self.entities.iter().position(|e| e.id == id)?;
        let mut map = self.id_index.0.borrow_mut();
        map.clear();
        map.reserve(self.entities.len());
        for (i, e) in self.entities.iter().enumerate() {
            map.insert(e.id, i);
        }
        map.get(&id).copied()
    }

    pub fn get(&self, id: u64) -> Option<&Entity> {
        self.index_of(id).and_then(|i| self.entities.get(i))
    }
    pub fn get_mut(&mut self, id: u64) -> Option<&mut Entity> {
        self.index_of(id).and_then(|i| self.entities.get_mut(i))
    }
    pub fn find_by_name(&self, name: &str) -> Option<u64> {
        self.entities.iter().find(|e| e.name == name).map(|e| e.id)
    }

    fn unique_name(&self, base: &str) -> String {
        // which of "base", "base 2", "base 3"... exist: with n names, one of the first n + 1 is free
        let mut taken = vec![false; self.entities.len() + 2];
        for e in &self.entities {
            let Some(rest) = e.name.strip_prefix(base) else { continue };
            let number = rest.strip_prefix(' ').and_then(|r| r.parse().ok().filter(|n: &usize| *n > 1 && n.to_string() == r));
            if let Some(place) = if rest.is_empty() { Some(1) } else { number }.and_then(|n| taken.get_mut(n)) {
                *place = true;
            }
        }
        match taken.iter().skip(1).position(|t| !t) {
            None | Some(0) => base.to_string(),
            Some(i) => format!("{base} {}", i + 1),
        }
    }

    pub fn add_empty(&mut self, name: &str) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        let idx = self.entities.len();
        self.entities.push(Entity {
            id,
            name: self.unique_name(name),
            tag: String::new(),
            parent: None,
            position: Vec3::ZERO,
            rotation: Vec3::ZERO,
            scale: Vec3::ONE,
            visible: true,
            mesh: None,
            light: None,
            camera: None,
            physics: None,
            script: None,
            emitter: None,
            decal: None,
            sound: None,
            echo: None,
            area: None,
            agent: None,
            nav_link: None,
            prefab: None,
        });
        self.id_index.0.borrow_mut().insert(id, idx);
        id
    }

    pub fn add_mesh(&mut self, shape: Shape) -> u64 {
        let id = self.add_empty(shape.label());
        self.get_mut(id).unwrap().mesh = Some(MeshRenderer::primitive(shape));
        id
    }

    pub fn add_light(&mut self, kind: LightKind) -> u64 {
        let (name, pos, rot) = match kind {
            LightKind::Directional => {
                ("Directional Light", Vec3::new(3.0, 6.0, 3.0), Vec3::new(-50.0, 35.0, 0.0))
            }
            LightKind::Point => ("Point Light", Vec3::new(0.0, 3.0, 0.0), Vec3::ZERO),
            LightKind::Spot => ("Spotlight", Vec3::new(0.0, 5.0, 0.0), Vec3::new(-90.0, 0.0, 0.0)),
        };
        let id = self.add_empty(name);
        let e = self.get_mut(id).unwrap();
        e.position = pos;
        e.rotation = rot;
        e.light = Some(Light {
            kind,
            color: [1.0, 0.96, 0.9],
            intensity: if kind == LightKind::Directional { 1.0 } else { 2.0 },
            range: 12.0,
            angle: 35.0,
            shadows: true,
            shadow_distance: shadow_reach(),
        });
        id
    }

    pub fn add_camera(&mut self) -> u64 {
        let id = self.add_empty("Camera");
        self.get_mut(id).unwrap().camera = Some(Camera::default());
        id
    }

    pub fn children(&self, id: Option<u64>) -> Vec<u64> {
        self.entities.iter().filter(|e| e.parent == id).map(|e| e.id).collect()
    }

    pub fn is_descendant(&self, id: u64, ancestor: u64) -> bool {
        let mut cur = self.get(id).and_then(|e| e.parent);
        let mut guard = 0;
        while let Some(p) = cur {
            if p == ancestor {
                return true;
            }
            cur = self.get(p).and_then(|e| e.parent);
            guard += 1;
            if guard > 1000 {
                break;
            }
        }
        false
    }

    /// Removes the entity and all its children.
    /// An object and everything inside it, each one before what it holds.
    pub fn subtree(&self, id: u64) -> Vec<u64> {
        let mut out: Vec<u64> = self.get(id).map(|e| e.id).into_iter().collect();
        let mut i = 0;
        while i < out.len() {
            let inside = self.children(Some(out[i]));
            out.extend(inside);
            i += 1;
        }
        out
    }

    pub fn remove(&mut self, id: u64) {
        let gone: std::collections::HashSet<u64> = self.subtree(id).into_iter().collect();
        self.entities.retain(|e| !gone.contains(&e.id));
    }

    pub fn duplicate(&mut self, id: u64) -> Option<u64> {
        self.duplicate_all(&[id]).pop()
    }

    /// Copies several objects (none of them inside another), with what is under each. Gives the
    /// copies, in the same order.
    pub fn duplicate_all(&mut self, list: &[u64]) -> Vec<u64> {
        let mut ids = std::collections::HashMap::new();
        let mut copies = vec![];
        for id in list {
            let Some(src) = self.get(*id).cloned() else { continue };
            let copy = self.dup_rec(&src, src.parent, &mut ids);
            copies.push((copy, src.name));
        }
        // joints between the copied parts join the copies
        for copy in ids.values() {
            if let Some(e) = self.get_mut(*copy) {
                e.remap_refs(|old| Some(ids.get(&old).copied().unwrap_or(old)));
            }
        }
        for (copy, name) in &copies {
            let name = self.unique_name(name);
            if let Some(e) = self.get_mut(*copy) {
                e.name = name;
            }
        }
        copies.into_iter().map(|c| c.0).collect()
    }

    fn dup_rec(&mut self, src: &Entity, parent: Option<u64>, ids: &mut std::collections::HashMap<u64, u64>) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        ids.insert(src.id, id);
        let mut e = src.clone();
        e.id = id;
        e.parent = parent;
        self.entities.push(e);
        let kids: Vec<Entity> =
            self.entities.iter().filter(|e| e.parent == Some(src.id)).cloned().collect();
        for k in kids {
            self.dup_rec(&k, Some(id), ids);
        }
        id
    }

    pub fn world_matrix(&self, id: u64) -> Mat4 {
        let mut m = Mat4::IDENTITY;
        let mut cur = Some(id);
        let mut guard = 0;
        while let Some(i) = cur {
            let Some(e) = self.get(i) else { break };
            m = e.local_matrix() * m;
            cur = e.parent;
            guard += 1;
            if guard > 1000 {
                break;
            }
        }
        m
    }

    pub fn parent_matrix(&self, id: u64) -> Mat4 {
        match self.get(id).and_then(|e| e.parent) {
            Some(p) => self.world_matrix(p),
            None => Mat4::IDENTITY,
        }
    }

    /// From the world to the space of `id`'s parent; `None` when the parent is squashed flat
    /// (a scale of 0), as nothing can be placed inside it.
    pub fn parent_inverse(&self, id: u64) -> Option<Mat4> {
        inverse_of(self.parent_matrix(id))
    }

    /// Sets world position and rotation (converting to the parent's space).
    pub fn set_world_pose(&mut self, id: u64, pos: Vec3, rot: Quat) {
        let parent = self.parent_matrix(id);
        let Some(inv) = inverse_of(parent) else { return };
        if !pos.is_finite() || !rot.is_finite() {
            return; // better to stay than to vanish
        }
        let (_, prot, _) = parent.to_scale_rotation_translation();
        let local_pos = inv.transform_point3(pos);
        let local_rot = prot.inverse() * rot;
        let (y, x, z) = local_rot.to_euler(EulerRot::YXZ);
        if let Some(e) = self.get_mut(id) {
            e.position = local_pos;
            e.rotation = Vec3::new(x.to_degrees(), y.to_degrees(), z.to_degrees());
        }
    }

    /// Turns an entity so its forward (-Z) points at a place in the world.
    pub fn look_at(&mut self, id: u64, target: Vec3) {
        let parent = self.parent_matrix(id);
        let Some(e) = self.get_mut(id) else { return };
        if e.parent.is_none() {
            e.look_at(target);
            return;
        }
        let d = target - parent.transform_point3(e.position);
        if d.length_squared() < 1e-10 || inverse_of(parent).is_none() {
            return;
        }
        let mut free = e.clone();
        free.position = Vec3::ZERO;
        free.look_at(d);
        let (_, turned, _) = parent.to_scale_rotation_translation();
        let (y, x, z) = (turned.inverse() * free.rotation_quat()).to_euler(EulerRot::YXZ);
        e.rotation = Vec3::new(x.to_degrees(), y.to_degrees(), z.to_degrees());
    }

    pub fn is_visible(&self, id: u64) -> bool {
        let mut cur = Some(id);
        let mut guard = 0;
        while let Some(i) = cur {
            let Some(e) = self.get(i) else { return false };
            if !e.visible {
                return false;
            }
            cur = e.parent;
            guard += 1;
            if guard > 1000 {
                break;
            }
        }
        true
    }

    /// The scene without its entities: light, sky, physics, animations... (`next_id` is left out:
    /// undoing something never gives an id again).
    pub fn settings(&self) -> Scene {
        Scene {
            version: self.version,
            entities: vec![],
            next_id: 0,
            ambient: self.ambient,
            sky_top: self.sky_top,
            sky_horizon: self.sky_horizon,
            gravity: self.gravity,
            fog: self.fog,
            relief: self.relief,
            bloom: self.bloom,
            ssao: self.ssao,
            reflections: self.reflections,
            indirect: self.indirect,
            animations: self.animations.clone(),
            navigation: self.navigation.clone(),
            physics_engine: self.physics_engine,
            stacked: self.stacked,
            id_index: Default::default(),
        }
    }

    pub fn set_settings(&mut self, from: &Scene) {
        let (entities, next_id) = (std::mem::take(&mut self.entities), self.next_id);
        *self = Scene { entities, next_id, ..from.settings() };
    }

    pub fn main_camera(&self) -> Option<u64> {
        self.entities.iter().find(|e| e.camera.is_some() && e.visible).map(|e| e.id)
    }

    /// What fills the screen: the camera that a cutscene or a script chose, or the first one. If it
    /// belongs to a player, the screen is divided among the visible cameras of all the players.
    pub fn views(&self, chosen: Option<u64>) -> Vec<View> {
        let camera = |id: u64| self.get(id).and_then(|e| e.camera.as_ref());
        let Some(one) = chosen.filter(|id| camera(*id).is_some()).or(self.main_camera()) else { return vec![] };
        let mut players: Vec<(u8, u64)> = self.entities.iter().filter_map(|e| Some((e.camera.as_ref()?.player, e.id))).filter(|(n, id)| *n > 0 && self.is_visible(*id)).collect();
        // (one camera for each: the chosen one, or the first)
        players.sort_by_key(|(n, id)| (*n, *id != one));
        players.dedup_by_key(|(n, _)| *n);
        if !players.iter().any(|(_, id)| *id == one) {
            players = vec![(0, one)];
        }
        let areas = areas(players.len(), self.stacked);
        players.into_iter().zip(areas).map(|((player, camera), area)| View { camera, player, area }).collect()
    }

    /// The same, for a screen that has only one of the players (`seat`).
    pub fn views_for(&self, chosen: Option<u64>, seat: Option<u8>) -> Vec<View> {
        let views = self.views(chosen);
        match seat {
            Some(seat) if views.len() > 1 => {
                let own = views.iter().find(|v| v.player == seat).unwrap_or(&views[0]);
                vec![View { area: [0.0, 0.0, 1.0, 1.0], ..*own }]
            }
            _ => views,
        }
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_default()
    }

    /// An entity and everything under it, as a prefab (`.cryoprefab`): a reusable piece that
    /// can be placed many times, in the editor or from a script. Instances inside it stay
    /// linked to their own prefabs (nested prefabs; a variant when the top is an instance).
    pub fn prefab_json(&self, id: u64) -> Option<String> {
        self.get(id)?;
        Some(crate::prefab::to_json(crate::prefab::hierarchy(&self.entities, id)))
    }

    /// Places copies of entities (a loaded prefab): new ids, the top one under `parent` and at
    /// `position` (if given). With `link`, the copy stays linked to that prefab file.
    /// Returns the new entities, top first.
    pub fn instantiate_entities(&mut self, ents: Vec<Entity>, parent: Option<u64>, position: Option<Vec3>, link: Option<&str>) -> Vec<u64> {
        let mut map = std::collections::HashMap::new();
        for e in &ents {
            map.insert(e.id, self.next_id);
            self.next_id += 1;
        }
        let mut out = vec![];
        for (i, mut e) in ents.into_iter().enumerate() {
            let key = e.id;
            e.id = map[&e.id];
            e.parent = if i == 0 { parent } else { e.parent.and_then(|p| map.get(&p).copied()) };
            e.remap_refs(|old| map.get(&old).copied());
            if i == 0 {
                if let Some(p) = position {
                    e.position = p;
                }
            }
            e.prefab = link.map(|f| crate::prefab::PrefabLink { file: f.to_string(), key, root: i == 0, ..Default::default() });
            out.push(e.id);
            self.entities.push(e);
        }
        out
    }

    /// Places a copy of a prefab's JSON, not linked (nested prefabs as they were saved).
    #[allow(dead_code)]
    pub fn instantiate(&mut self, json: &str, parent: Option<u64>, position: Option<Vec3>) -> Result<Vec<u64>, String> {
        let ents = crate::prefab::parse(json)?;
        Ok(self.instantiate_entities(ents, parent, position, None))
    }

    /// Places a linked copy of a prefab file (with its nested prefabs up to date).
    #[allow(dead_code)]
    pub fn place_prefab(&mut self, project: &std::path::Path, rel: &str, position: Option<Vec3>) -> Result<Vec<u64>, String> {
        let ents = crate::prefab::load(project, rel)?;
        Ok(self.instantiate_entities(ents, None, position, Some(rel)))
    }

    /// Brings every prefab instance up to date with its file (overrides are kept). Returns
    /// problems met (missing or broken prefabs), one line each.
    #[allow(dead_code)]
    pub fn sync_prefabs(&mut self, project: &std::path::Path) -> Vec<String> {
        let mut cache: std::collections::HashMap<String, Result<Vec<Entity>, String>> = Default::default();
        self.sync_prefabs_with(&mut |file| cache.entry(file.to_string()).or_insert_with(|| crate::prefab::load(project, file)).clone())
    }

    /// Same, with prefabs given by `get` (the editor keeps them loaded).
    pub fn sync_prefabs_with(&mut self, get: &mut dyn FnMut(&str) -> Result<Vec<Entity>, String>) -> Vec<String> {
        let mut problems = vec![];
        for (root, file) in crate::prefab::instance_roots(&self.entities) {
            match get(&file) {
                Ok(src) => {
                    let mut next = self.next_id;
                    crate::prefab::sync(&mut self.entities, root, &src, &mut |_| {
                        next += 1;
                        next - 1
                    });
                    self.next_id = next;
                }
                Err(e) => {
                    if !problems.contains(&e) {
                        problems.push(e);
                    }
                }
            }
        }
        problems
    }

    pub fn from_json(s: &str) -> Result<Scene, String> {
        let mut scene: Scene = crate::format::read(s, "version", crate::format::SCENE).map_err(|e| tr!("invalid scene: {e}", "cena inválida: {e}"))?;
        scene.heal();
        Ok(scene)
    }

    /// Puts right what a file changed outside the editor may bring (two versions of a level
    /// joined by git, for one): two objects with the same id, parents that do not exist or are
    /// inside their own children.
    fn heal(&mut self) {
        let mut top = self.entities.iter().map(|e| e.id).max().unwrap_or(0);
        self.next_id = self.next_id.max(top + 1);
        let mut seen = std::collections::HashSet::new();
        for e in &mut self.entities {
            if !seen.insert(e.id) {
                top = self.next_id;
                self.next_id += 1;
                e.id = top;
                seen.insert(top);
            }
        }
        let mut parents: std::collections::HashMap<u64, Option<u64>> = self.entities.iter().map(|e| (e.id, e.parent)).collect();
        for e in &mut self.entities {
            let mut up = e.parent;
            for step in 0..=parents.len() {
                let Some(p) = up else { break };
                let above = parents.get(&p).copied();
                if p == e.id || (step == 0 && above.is_none()) {
                    // (one cut opens the circle: the others in it keep their parents)
                    e.parent = None;
                    parents.insert(e.id, None);
                    break;
                }
                up = above.flatten();
            }
        }
    }
}

pub const PREFAB_EXT: &str = "cryoprefab";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_objects_get_names_of_their_own_quickly() {
        let mut s = Scene::empty();
        let name = |s: &Scene, id| s.get(id).unwrap().name.clone();
        let ids: Vec<u64> = (0..5).map(|_| s.add_empty("Box")).collect();
        assert_eq!(ids.iter().map(|i| name(&s, *i)).collect::<Vec<_>>(), ["Box", "Box 2", "Box 3", "Box 4", "Box 5"]);
        // the first free number, and only names written like that count
        s.remove(ids[1]);
        s.get_mut(ids[3]).unwrap().name = "Box 04".into();
        s.get_mut(ids[4]).unwrap().name = "Box +5".into();
        assert_eq!(s.unique_name("Box"), "Box 2");
        s.add_empty("Box");
        assert_eq!(s.unique_name("Box"), "Box 4");
        s.remove(ids[0]);
        assert_eq!((s.unique_name("Box"), s.unique_name("Box 3"), s.unique_name("Bo")), ("Box".into(), "Box 3 2".into(), "Bo".into()));
        let t = std::time::Instant::now();
        (0..3000).for_each(|_| _ = s.add_empty("Tree"));
        assert_eq!(s.unique_name("Tree"), "Tree 3001");
        assert!(t.elapsed().as_secs_f32() < 3.0, "{:?}", t.elapsed());
    }

    #[test]
    fn id_index_stays_consistent_across_mutations_and_serde() {
        let mut s = Scene::empty();
        let a = s.add_mesh(Shape::Cube);
        let b = s.add_mesh(Shape::Sphere);
        let c = s.add_mesh(Shape::Cylinder);
        assert_eq!(s.get(a).unwrap().id, a);
        assert_eq!(s.get(b).unwrap().id, b);
        assert_eq!(s.get(c).unwrap().id, c);

        // Remove middle entity -> shifts indices; self-healing O(1) index must find `c` accurately
        s.remove(b);
        assert!(s.get(b).is_none());
        assert_eq!(s.get(c).unwrap().id, c);
        s.get_mut(c).unwrap().name = "MovedC".into();
        assert_eq!(s.get(c).unwrap().name, "MovedC");

        // Direct vec swap + duplicate + JSON round-trip
        let d = s.duplicate(c).unwrap();
        s.entities.swap(0, 1);
        assert_eq!(s.get(a).unwrap().id, a);
        assert_eq!(s.get(c).unwrap().id, c);
        assert_eq!(s.get(d).unwrap().id, d);

        let back = Scene::from_json(&s.to_json()).unwrap();
        assert_eq!(back, s);
        assert_eq!(back.get(c).unwrap().name, "MovedC");
        assert_eq!(back.get(d).unwrap().id, d);
    }

    #[test]
    fn scenes_of_before_open_and_say_their_version_when_saved() {
        // a level of the first version (no materials, animations, layers, choice of physics...)
        let old = r#"{
          "entities": [
            { "id": 1, "name": "Ground", "parent": null, "position": [0.0, -0.25, 0.0], "rotation": [0.0, 0.0, 0.0], "scale": [20.0, 0.5, 20.0],
              "mesh": { "shape": "Cube", "color": [0.35, 0.42, 0.36], "shininess": 0.2 }, "light": null, "camera": null,
              "physics": { "kind": "Static", "collider": "Box", "use_gravity": true, "bounciness": 0.0, "friction": 0.5, "is_trigger": false }, "script": null }
          ],
          "next_id": 2, "ambient": [0.3, 0.33, 0.4], "sky_top": [0.16, 0.32, 0.58], "sky_horizon": [0.66, 0.78, 0.9]
        }"#;
        let s = Scene::from_json(old).unwrap();
        let version = crate::format::current(crate::format::SCENE);
        assert_eq!((s.version, s.entities.len(), s.physics_engine), (version, 1, PhysicsEngine::Classic));
        let json = s.to_json();
        assert!(json.contains(&format!("\"version\": {version}")));
        assert_eq!(Scene::from_json(&json).unwrap(), s);
        let newer = json.replace(&format!("\"version\": {version}"), "\"version\": 99");
        assert!(Scene::from_json(&newer).unwrap_err().contains("newer version"));
        // one of version 0.25, with every kind of component
        let s = Scene::from_json(include_str!("../testdata/scene-0.25.cryoscene")).unwrap();
        assert_eq!((s.version, s.next_id, s.physics_engine), (version, 302, PhysicsEngine::Rapier));
        let named = |n: &str| s.get(s.find_by_name(n).unwrap()).unwrap();
        assert!(named("Setting Sun").light.is_some() && named("Camera").camera.is_some() && named("Flame").emitter.is_some());
        assert!(named("Hills").mesh.as_ref().unwrap().model.is_some() && named("HeroModel").mesh.as_ref().unwrap().ik.feet);
        assert!(!named("Bailey Gate").script.as_ref().unwrap().props.is_empty());
        let joint = named("Hanging lamp").physics.as_ref().unwrap().joint.clone().unwrap();
        assert_eq!((joint.kind, joint.other, joint.limits), (JointKind::Hinge, named("Setting Sun").id, [-45.0, 45.0]));
        assert_eq!((named("Guard").agent.as_ref().unwrap().speed, named("Guard").prefab.as_ref().unwrap().overrides.len()), (2.5, 1));
        assert_eq!((s.animations[0].name.as_str(), s.animations[0].markers.len()), ("Intro", 2));
        assert_eq!(Scene::from_json(&s.to_json()).unwrap(), s);
        // the reach of the shadows that nobody had chosen follows the new one
        assert_eq!(named("Setting Sun").light.as_ref().unwrap().shadow_distance, 46.0);
        let reach = |version: u32, metres: f32| {
            let mut s = Scene::empty();
            let id = s.add_light(LightKind::Directional);
            s.get_mut(id).unwrap().light.as_mut().unwrap().shadow_distance = metres;
            s.version = version;
            Scene::from_json(&s.to_json()).unwrap().get(id).unwrap().light.as_ref().unwrap().shadow_distance
        };
        assert_eq!((reach(1, 26.0), reach(1, 27.0), reach(2, 26.0)), (shadow_reach(), 27.0, 26.0));
        let parts = crate::prefab::parse(include_str!("../testdata/prefab-0.25.cryoprefab")).unwrap();
        assert_eq!((parts.len(), parts[1].parent), (2, Some(1)));
    }

    #[test]
    fn a_scene_joined_by_hand_is_put_right() {
        let mut s = Scene::empty();
        let ids: Vec<u64> = (0..7).map(|i| s.add_empty(&format!("E{i}"))).collect();
        // two people added an object with the same number; a parent was deleted; a circle
        s.entities[1].id = ids[0];
        s.entities[2].parent = Some(999);
        s.entities[3].parent = Some(ids[4]);
        s.entities[4].parent = Some(ids[3]);
        s.entities[5].parent = Some(ids[4]);
        s.entities[6].parent = Some(ids[6]);
        s.next_id = 2;
        let s = Scene::from_json(&s.to_json()).unwrap();
        let unique: std::collections::HashSet<u64> = s.entities.iter().map(|e| e.id).collect();
        assert_eq!(unique.len(), 7);
        assert!(s.entities.iter().all(|e| e.id < s.next_id));
        let parent = |i: usize| s.entities[i].parent;
        assert_eq!((parent(2), parent(3), parent(4), parent(5), parent(6)), (None, None, Some(ids[3]), Some(ids[4]), None));
    }

    #[test]
    fn entities_are_found_after_the_list_is_shuffled() {
        let mut s = Scene::empty();
        let ids: Vec<u64> = (0..6).map(|i| s.add_empty(&format!("E{i}"))).collect();
        assert!(ids.iter().all(|id| s.get(*id).is_some()));
        // same length and same ends, but the middle moved
        s.entities.swap(1, 4);
        s.entities.swap(2, 3);
        for id in &ids {
            assert_eq!(s.get(*id).map(|e| e.id), Some(*id));
        }
        // one replaced by another in the middle
        s.entities[2].id = 77;
        assert_eq!(s.get(77).map(|e| e.id), Some(77));
        assert!(s.get(999).is_none());
    }

    #[test]
    fn the_screen_is_divided_among_the_cameras_of_the_players() {
        let mut s = Scene::empty();
        assert!(s.views(None).is_empty());
        let wide = s.add_camera();
        let whole = |camera: u64| vec![View { camera, player: 0, area: [0.0, 0.0, 1.0, 1.0] }];
        assert_eq!(s.views(None), whole(wide));
        let mut of = |player: u8| {
            let id = s.add_camera();
            s.get_mut(id).unwrap().camera.as_mut().unwrap().player = player;
            id
        };
        let (two, one) = (of(2), of(1));
        // the first camera of the scene is of nobody: it fills the screen until one of a player is chosen
        assert_eq!(s.views(None), whole(wide));
        let split = |s: &Scene, chosen: u64| s.views(Some(chosen)).iter().map(|v| (v.camera, v.player, v.area)).collect::<Vec<_>>();
        assert_eq!(split(&s, two), [(one, 1, [0.0, 0.0, 0.5, 1.0]), (two, 2, [0.5, 0.0, 0.5, 1.0])]);
        s.stacked = true;
        assert_eq!(split(&s, one), [(one, 1, [0.0, 0.0, 1.0, 0.5]), (two, 2, [0.0, 0.5, 1.0, 0.5])]);
        // someone leaves: the other one gets all of it
        s.get_mut(two).unwrap().visible = false;
        assert_eq!(split(&s, one), [(one, 1, [0.0, 0.0, 1.0, 1.0])]);
        s.get_mut(two).unwrap().visible = true;
        // a second camera of the same player takes the place of the first one when it is chosen
        let mut of = |player: u8| {
            let id = s.add_camera();
            s.get_mut(id).unwrap().camera.as_mut().unwrap().player = player;
            id
        };
        let (again, three) = (of(1), of(3));
        s.stacked = false;
        assert_eq!(split(&s, again), [(again, 1, [0.0, 0.0, 0.5, 1.0]), (two, 2, [0.5, 0.0, 0.5, 0.5]), (three, 3, [0.5, 0.5, 0.5, 0.5])]);
        assert_eq!(split(&s, one)[0].0, one);
        // four, in the order in which one reads, and all of the screen is used
        s.get_mut(wide).unwrap().camera.as_mut().unwrap().player = 4;
        let four = split(&s, one);
        assert_eq!(four.iter().map(|v| (v.1, v.2[0], v.2[1])).collect::<Vec<_>>(), [(1, 0.0, 0.0), (2, 0.5, 0.0), (3, 0.0, 0.5), (4, 0.5, 0.5)]);
        // kept in the file, and nothing is written for a camera of nobody
        let again = Scene::from_json(&s.to_json()).unwrap();
        assert_eq!(split(&again, one), four);
        assert_eq!(s.to_json().matches("\"player\"").count(), 5);
    }
}
