//! OpenGL 3D renderer (through glow): primitives and imported models, textures,
//! directional/point/spot lights, shadows, sky, grid and selection outline.
//!
//! Here is the description of a frame, put together from the scene; the modules draw it.

mod batch;
mod cells;
mod decals;
mod gpu;
mod grid;
mod lamps;
mod order;
mod post;
mod renderer;
mod shaders;
mod shapes;
mod smooth;
mod sun;

pub use decals::Painted;
pub use gpu::{pictures_of, Early};
pub use renderer::{DrawStats, Renderer};
pub use shapes::build_mesh;

use crate::assets::{Assets, ModelData, TextureData};
use crate::scene::{LightKind, Scene, Shape};
use glam::{Mat4, Vec3, Vec4};
use std::sync::Arc;

pub const MAX_DIR: usize = 4;
/// The most lamps (point lights and spotlights) that light a view.
pub const MAX_LAMPS: usize = 256;
/// Joints per skin that the graphics card takes; larger skeletons are posed by the processor.
pub const MAX_JOINTS: usize = 1024;

/// How much is asked of the graphics card.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Quality {
    Low,
    Medium,
    #[default]
    High,
    Ultra,
}

impl Quality {
    /// The one with this name in the settings.
    pub fn named(name: &str) -> Quality {
        match name {
            "low" => Quality::Low,
            "medium" => Quality::Medium,
            "ultra" => Quality::Ultra,
            _ => Quality::High,
        }
    }
}

/// How the edges of things are made smooth.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Edges {
    /// Several samples in each pixel (MSAA): only the edges of the meshes.
    #[default]
    Samples,
    /// Adding up what a few pictures in a row saw (TAA): also leaves, wire fences and glints.
    Time,
}

impl Edges {
    /// The way with this name in the settings; without a name, the one that suits the quality.
    pub fn named(name: &str, quality: Quality) -> Edges {
        match (name, quality) {
            ("taa", _) => Edges::Time,
            ("msaa", _) | (_, Quality::Low) => Edges::Samples,
            _ => Edges::Time,
        }
    }
}

pub enum MeshRef {
    Shape(Shape),
    Model(Arc<ModelData>),
}

pub struct DrawItem {
    /// The entity, to know it again in the next picture.
    pub id: u64,
    pub model: Mat4,
    pub mesh: MeshRef,
    pub color: [f32; 3],
    pub texture: Option<Arc<TextureData>>,
    pub shininess: f32,
    pub unlit: bool,
    pub selected: bool,
    pub cast_shadow: bool,
    /// Decals are painted on it.
    pub decals: bool,
    /// Joint matrices per skin, when the graphics card puts the model in its pose.
    pub joints: Option<Arc<Vec<Vec<Mat4>>>>,
    /// The weights of its morphs, if any of them does something.
    pub morphs: Option<Arc<Vec<f32>>>,
    /// Bounding sphere in world space, used to skip what the camera cannot see.
    pub center: Vec3,
    pub radius: f32,
    pub in_view: bool,
    /// Its shadow may fall on something in view.
    pub in_shadow: bool,
    /// How far away the last of it is seen: it goes away little by little before that. 0: it does not.
    pub fade: f32,
}

impl DrawItem {
    /// An odd number of negative scales turns an object inside out, like a mirror.
    fn mirrored(&self) -> bool {
        self.model.determinant() < 0.0
    }
}

/// Point light or spotlight.
pub struct LocalLight {
    /// The entity that carries it; 0 for the lights of particles, which cast no shadows.
    pub id: u64,
    pub pos: Vec3,
    pub color: [f32; 3],
    pub range: f32,
    /// Spotlight direction (ignored for point lights).
    pub dir: Vec3,
    /// Cosine of the cone's outer angle; -2 = point light (no cone).
    pub cos_outer: f32,
    pub shadow: bool,
}

impl LocalLight {
    pub fn point(&self) -> bool {
        self.cos_outer < -1.5
    }

    /// Whether it casts shadows.
    fn casts(&self) -> bool {
        self.shadow && self.id != 0 && (self.point() || self.dir.length_squared() > 0.5)
    }

    /// How many pictures of its surroundings its shadows take.
    fn tiles(&self) -> usize {
        if self.point() {
            6
        } else {
            1
        }
    }

    /// A number that changes when the lamp moves, turns or reaches farther.
    fn mark(&self) -> u64 {
        let numbers = [self.pos.x, self.pos.y, self.pos.z, self.dir.x, self.dir.y, self.dir.z, self.range, self.cos_outer];
        batch::mix(0, numbers.map(|n| n.to_bits() as u64))
    }

    /// A sphere around all that it lights. `bounced`: with the light that comes back from there,
    /// which goes a little farther and to all sides.
    fn ball(&self, bounced: bool) -> (Vec3, f32) {
        if bounced {
            (self.pos, self.range * 1.4)
        } else if self.point() {
            (self.pos, self.range)
        } else if self.cos_outer > 0.707 {
            let half = self.range * 0.5 / self.cos_outer;
            (self.pos + self.dir * half, half)
        } else {
            let cos = self.cos_outer.max(0.0);
            (self.pos + self.dir * self.range * cos, self.range * (1.0 - cos * cos).sqrt())
        }
    }
}

/// The six planes around what a camera sees.
struct Sides([Vec4; 6]);

impl Sides {
    fn new(view_proj: &Mat4) -> Sides {
        let [x, y, z, w] = [0, 1, 2, 3].map(|i| view_proj.row(i));
        Sides([w + x, w - x, w + y, w - y, w + z, w - z])
    }

    /// Whether some of a sphere may be inside.
    fn hold(&self, center: Vec3, radius: f32) -> bool {
        self.0.iter().all(|p| p.truncate().dot(center) + p.w >= -radius * p.truncate().length())
    }
}

/// Everything needed to draw one frame (assembled on the UI thread).
pub struct RenderFrame {
    pub view: Mat4,
    pub proj: Mat4,
    pub cam_pos: Vec3,
    pub items: Vec<DrawItem>,
    /// (direction the light travels, colour * intensity)
    pub dir_lights: Vec<(Vec3, [f32; 3])>,
    pub locals: Vec<LocalLight>,
    pub ambient: [f32; 3],
    pub sky_top: [f32; 3],
    pub sky_horizon: [f32; 3],
    pub fog: f32,
    /// Size of the 3D picture relative to the panel (1 = full size).
    pub render_scale: f32,
    pub relief: f32,
    /// Post-processing amounts (0 = off): bloom, ambient occlusion, screen-space reflections.
    pub bloom: f32,
    pub ssao: f32,
    pub reflections: f32,
    pub indirect: f32,
    /// The grid of the editor.
    pub grid: bool,
    /// Lines: x, y, z, r, g, b, a per vertex.
    pub lines: Vec<f32>,
    /// Particles to draw.
    pub particles: Vec<crate::fx::Sprite>,
    /// Pictures projected onto things: the last ones cover the others.
    pub decals: Vec<Painted>,
    /// The first directional light casts shadows, up to this distance from the camera.
    pub shadow: Option<f32>,
    /// What a view without perspective looks at: its shadows are the ones around it.
    pub pivot: Option<Vec3>,
    pub quality: Quality,
    pub edges: Edges,
    /// A game is running: a new picture follows this one right away.
    pub live: bool,
    /// Which view of the program it is for: each one keeps what serves its next picture.
    pub panel: u64,
}

/// How large a sphere is on the screen: 1 = as much as half of its height.
fn size_on_screen(proj: &Mat4, cam_pos: Vec3, center: Vec3, radius: f32) -> f32 {
    let flat = proj.w_axis.w != 0.0;
    radius * proj.y_axis.y.abs() / if flat { 1.0 } else { center.distance(cam_pos).max(0.01) }
}

/// What grows on a terrain near the camera. `flat`: things do not look smaller far away.
fn planted(assets: &mut Assets, path: &str, sowing: &crate::plants::Sowing, id: u64, world: Mat4, eye: Vec3, flat: bool) -> Vec<DrawItem> {
    let Some(inside) = crate::scene::inverse_of(world) else { return vec![] };
    let mut eye = inside.transform_point3(eye);
    if flat {
        // (that camera is far from all it sees)
        eye.y = 0.0;
    }
    let scale = world.determinant().abs().cbrt();
    let draw = |s: crate::plants::Sown| {
        let (model, plant) = (world * s.place, &sowing.kinds[s.kind]);
        let stretch = model.x_axis.truncate().length().max(model.y_axis.truncate().length()).max(model.z_axis.truncate().length());
        DrawItem {
            id: s.id ^ id.rotate_left(48),
            model,
            center: model.transform_point3(s.mesh.center),
            radius: s.mesh.half.length() * stretch,
            mesh: MeshRef::Model(s.mesh),
            color: plant.color,
            texture: None,
            shininess: 0.0,
            unlit: false,
            selected: false,
            cast_shadow: plant.shadow,
            decals: false,
            joints: None,
            morphs: None,
            in_view: true,
            in_shadow: true,
            fade: if flat { 0.0 } else { plant.distance * scale },
        }
    };
    assets.sown(path, sowing, eye).into_iter().map(draw).collect()
}

impl RenderFrame {
    /// Adds what is seen in another scene, that is somewhere in this one (`who` tells it from the
    /// same scene in another place). The frame of the other one is made with the camera in its space.
    pub fn add_part(&mut self, part: RenderFrame, world: Mat4, who: u64) {
        let who = who.rotate_left(40);
        let size = world.determinant().abs().cbrt();
        self.items.extend(part.items.into_iter().map(|item| DrawItem {
            id: item.id ^ who,
            model: world * item.model,
            center: world.transform_point3(item.center),
            radius: item.radius * size,
            fade: item.fade * size,
            ..item
        }));
        self.locals.extend(part.locals.into_iter().map(|l| LocalLight {
            id: l.id ^ who,
            pos: world.transform_point3(l.pos),
            dir: world.transform_vector3(l.dir).normalize_or(l.dir),
            ..l
        }));
        self.decals.extend(part.decals.into_iter().map(|d| Painted { place: world * d.place, ..d }));
    }

    /// Without perspective (Top, Front… views of the editor) things keep their size however far
    /// they are, and the camera has no useful position.
    pub fn flat(&self) -> bool {
        self.proj.w_axis.w != 0.0
    }

    /// Adds the lights of particle emitters (torches, campfires).
    pub fn add_fx_lights(&mut self, lights: &[crate::fx::FxLight]) {
        let sides = Sides::new(&(self.proj * self.view));
        for l in lights {
            let l = LocalLight { id: 0, pos: l.pos, color: l.color, range: l.range.max(0.1), dir: Vec3::NEG_Y, cos_outer: -2.0, shadow: false };
            let (center, radius) = l.ball(self.indirect > 0.0);
            if sides.hold(center, radius) {
                self.locals.push(l);
            }
        }
    }

    pub fn from_scene(scene: &Scene, assets: &mut Assets, view: Mat4, proj: Mat4, selected: &[u64]) -> Self {
        let inv_view = view.inverse();
        let cam_pos = inv_view.w_axis.truncate();
        let mut items = vec![];
        let mut dir_lights = vec![];
        let mut locals = vec![];
        let mut decals = vec![];
        let mut shadow = None;
        // bodies for the rays of inverse kinematics (gathered once, only when needed)
        let mut rays: Option<crate::physics::RayWorld> = None;
        for e in &scene.entities {
            if !scene.is_visible(e.id) {
                continue;
            }
            let world = scene.world_matrix(e.id);
            if let Some(m) = &e.mesh {
                let mut pose: Option<crate::assets::CardPose> = None;
                let mesh = match &m.model {
                    Some(path) => assets.model(path).map(|base| {
                        let ik = base.skeleton.is_some() && crate::pose::uses_ik(m);
                        let rays = if ik { Some(&*rays.get_or_insert_with(|| crate::physics::RayWorld::new(scene))) } else { None };
                        let mut ignore = vec![e.id];
                        let mut up = e.parent;
                        while let Some(p) = up.filter(|_| ik && ignore.len() < 16) {
                            ignore.push(p);
                            up = scene.get(p).and_then(|x| x.parent);
                        }
                        let ground = |from: Vec3, max: f32| -> Option<f32> {
                            rays.and_then(|r| r.cast(from, Vec3::NEG_Y, max, &ignore)).map(|(_, d, _)| from.y - d)
                        };
                        let w = crate::pose::World { world, ground: &ground };
                        let w = if ik { Some(&w) } else { None };
                        pose = assets.card_pose(e.id, &base, m, w);
                        if pose.is_some() {
                            MeshRef::Model(base)
                        } else {
                            MeshRef::Model(assets.posed(e.id, &base, m, w))
                        }
                    }),
                    None => Some(MeshRef::Shape(m.shape)),
                };
                // model that failed to load: show a magenta cube instead
                let (mesh, color) = match mesh {
                    Some(mesh) => (mesh, m.color),
                    None => (MeshRef::Shape(Shape::Cube), [1.0, 0.0, 1.0]),
                };
                if let (MeshRef::Model(md), Some(path)) = (&mesh, &m.model) {
                    if let Some(sowing) = &md.plants {
                        items.extend(planted(assets, path, sowing, e.id, world, cam_pos, proj.w_axis.w != 0.0));
                    }
                }
                let skeleton = match &mesh {
                    MeshRef::Model(md) => md.skeleton.as_ref(),
                    MeshRef::Shape(_) => None,
                };
                let moves = matches!(&mesh, MeshRef::Model(md) if md.has_bones());
                let (joints, morphs) = pose.map_or((None, None), |p| (Some(p.joints), p.morphs));
                let farther = skeleton.zip(morphs.as_ref()).map_or(0.0, |(sk, weights)| sk.reach(weights));
                let (local_center, local_radius) = match &mesh {
                    // an animated model reaches beyond its rest pose
                    MeshRef::Model(md) => (md.center, md.half.length() * if moves { 1.6 } else { 1.0 } + farther),
                    MeshRef::Shape(shape) => (Vec3::ZERO, shape.half_extents().length()),
                };
                let stretch = world.x_axis.truncate().length().max(world.y_axis.truncate().length()).max(world.z_axis.truncate().length());
                items.push(DrawItem {
                    id: e.id,
                    joints,
                    morphs,
                    center: world.transform_point3(local_center),
                    radius: local_radius * stretch,
                    in_view: true,
                    in_shadow: true,
                    model: world,
                    mesh,
                    color,
                    texture: m.texture.as_ref().and_then(|t| assets.texture(t)),
                    shininess: m.shininess,
                    unlit: m.unlit,
                    selected: selected.contains(&e.id),
                    cast_shadow: m.cast_shadow,
                    // (a picture would slide over what a skeleton moves)
                    decals: m.decals && !moves,
                    fade: 0.0,
                });
            }
            if let Some(look) = &e.decal {
                decals.push(Painted::new(assets, look.clone(), world));
            }
            if let Some(l) = &e.light {
                let c = [l.color[0] * l.intensity, l.color[1] * l.intensity, l.color[2] * l.intensity];
                let dir = world.transform_vector3(Vec3::NEG_Z).normalize_or_zero();
                match l.kind {
                    LightKind::Directional if dir_lights.len() < MAX_DIR => {
                        if dir_lights.is_empty() {
                            shadow = l.shadows.then_some(l.shadow_distance.clamp(8.0, 300.0));
                        }
                        dir_lights.push((dir, c));
                    }
                    LightKind::Point | LightKind::Spot => {
                        locals.push(LocalLight {
                            id: e.id,
                            pos: world.w_axis.truncate(),
                            color: c,
                            range: l.range.max(0.01),
                            dir,
                            cos_outer: if l.kind == LightKind::Spot {
                                (l.angle.clamp(1.0, 89.0)).to_radians().cos()
                            } else {
                                -2.0
                            },
                            shadow: l.shadows,
                        });
                    }
                    _ => {}
                }
            }
        }
        // only the lamps that light something in view
        let sides = Sides::new(&(proj * view));
        locals.retain(|l| {
            let (center, radius) = l.ball(scene.indirect > 0.0);
            sides.hold(center, radius)
        });
        let flat = proj.w_axis.w != 0.0;
        // whose shadow may fall on what is seen: what is around the camera, or between that and the sun
        let sun = shadow.zip(dir_lights.first().map(|l| l.0));
        let shades = |item: &DrawItem| {
            sun.is_some_and(|(reach, dir)| {
                let from = item.center - cam_pos;
                let along = from.dot(dir);
                // (the maps cover more than what is seen: see `sun.rs`)
                let room = reach * 2.2 + item.radius;
                flat || along < room && (from - dir * along).length_squared() < room * room
            })
        };
        // skip what is outside the camera's view, and shadow casters too far to matter
        for item in &mut items {
            item.in_view = item.selected || sides.hold(item.center, item.radius);
            let near = |l: &LocalLight| l.shadow && item.center.distance_squared(l.pos) < (l.range + item.radius).powi(2);
            item.in_shadow = item.cast_shadow && (shades(item) || locals.iter().any(near));
        }
        // far away, detailed models switch to their simpler versions; specks are skipped
        for item in &mut items {
            let size = size_on_screen(&proj, cam_pos, item.center, item.radius);
            if size < 0.004 && !item.selected {
                item.in_view = false;
                item.in_shadow = false;
                continue;
            }
            if let MeshRef::Model(m) = &item.mesh {
                // animated models switch too when the graphics card poses them (the joints do not change)
                if (item.joints.is_some() || m.skeleton.is_none()) && !m.lods.is_empty() {
                    let pick = if size < 0.06 { m.lods.len() - 1 } else if size < 0.18 { 0 } else { usize::MAX };
                    if let Some(lod) = m.lods.get(pick) {
                        item.mesh = MeshRef::Model(lod.clone());
                    }
                }
            }
        }
        items.retain(|i| i.in_view || i.in_shadow);
        let mut f = RenderFrame {
            view,
            proj,
            cam_pos,
            items,
            dir_lights,
            locals,
            ambient: scene.ambient,
            sky_top: scene.sky_top,
            sky_horizon: scene.sky_horizon,
            fog: scene.fog,
            relief: scene.relief,
            bloom: scene.bloom,
            ssao: scene.ssao,
            reflections: scene.reflections,
            indirect: scene.indirect,
            render_scale: 1.0,
            grid: false,
            lines: vec![],
            particles: vec![],
            decals: vec![],
            shadow,
            pivot: None,
            quality: Quality::default(),
            edges: Edges::default(),
            live: false,
            panel: 0,
        };
        f.add_decals(decals);
        f
    }

    pub fn line(&mut self, a: Vec3, b: Vec3, c: [f32; 4]) {
        self.lines.extend_from_slice(&[a.x, a.y, a.z, c[0], c[1], c[2], c[3]]);
        self.lines.extend_from_slice(&[b.x, b.y, b.z, c[0], c[1], c[2], c[3]]);
    }

    /// Draws a camera's view volume or a spotlight's cone (in the editor).
    pub fn add_frustum(&mut self, world: Mat4, fov_deg: f32, aspect: f32, depth: f32, c: [f32; 4]) {
        let hh = (fov_deg.to_radians() * 0.5).tan() * depth;
        let hw = hh * aspect;
        let (_, r, t) = world.to_scale_rotation_translation();
        let corners = [
            Vec3::new(-hw, -hh, -depth),
            Vec3::new(hw, -hh, -depth),
            Vec3::new(hw, hh, -depth),
            Vec3::new(-hw, hh, -depth),
        ]
        .map(|p| t + r * p);
        for i in 0..4 {
            self.line(t, corners[i], c);
            self.line(corners[i], corners[(i + 1) % 4], c);
        }
    }

    /// Wireframe box (colliders, model bounds).
    pub fn add_box(&mut self, world: Mat4, center: Vec3, half: Vec3, c: [f32; 4]) {
        let p = |x: f32, y: f32, z: f32| world.transform_point3(center + half * Vec3::new(x, y, z));
        for (a, b) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
            self.line(p(-1.0, a, b), p(1.0, a, b), c);
            self.line(p(a, -1.0, b), p(a, 1.0, b), c);
            self.line(p(a, b, -1.0), p(a, b, 1.0), c);
        }
    }
}

/// View matrix looking along `dir` from `eye`.
pub fn look_to(eye: Vec3, dir: Vec3, up: Vec3) -> Mat4 {
    let f = dir.normalize_or_zero();
    let up = if f.cross(up).length_squared() < 1e-6 { Vec3::X } else { up };
    let r = f.cross(up).normalize();
    let u = r.cross(f);
    Mat4::from_cols_array(&[
        r.x, u.x, -f.x, 0.0,
        r.y, u.y, -f.y, 0.0,
        r.z, u.z, -f.z, 0.0,
        -r.dot(eye), -u.dot(eye), f.dot(eye), 1.0,
    ])
}

/// Symmetric orthographic projection, OpenGL convention.
pub fn ortho(half_w: f32, half_h: f32, near: f32, far: f32) -> Mat4 {
    Mat4::from_cols_array(&[
        1.0 / half_w, 0.0, 0.0, 0.0,
        0.0, 1.0 / half_h, 0.0, 0.0,
        0.0, 0.0, -2.0 / (far - near), 0.0,
        0.0, 0.0, -(far + near) / (far - near), 1.0,
    ])
}
