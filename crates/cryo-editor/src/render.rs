//! OpenGL 3D renderer (through glow): primitives and imported models, textures,
//! directional/point/spot lights, shadows, sky, grid and selection outline.

use crate::assets::{Assets, Material, ModelData, PastEdge, TextureData};
use crate::scene::{LightKind, Scene, Shape};
use eframe::glow::{self, HasContext};
use glam::{Mat3, Mat4, Vec3};
use std::collections::HashMap;
use std::sync::Arc;

pub const MAX_DIR: usize = 4;
pub const MAX_POINT: usize = 16;
/// Joints per skin that the vertex shader accepts; larger skeletons are skinned on the CPU.
pub const MAX_JOINTS: usize = 64;
const SHADOW_SIZE: i32 = 2048;
/// Shadow maps of local lights: 16 tiles of 512 x 512 (a spotlight uses one, a point light six).
const SPOT_ATLAS: i32 = 2048;
const SHADOW_TILES: usize = 16;

pub enum MeshRef {
    Shape(Shape),
    Model(Arc<ModelData>),
}

pub struct DrawItem {
    pub model: Mat4,
    pub mesh: MeshRef,
    pub color: [f32; 3],
    pub texture: Option<Arc<TextureData>>,
    pub shininess: f32,
    pub unlit: bool,
    pub selected: bool,
    pub cast_shadow: bool,
    /// Joint matrices per skin, when the model is animated by its skeleton.
    pub joints: Option<Arc<Vec<Vec<Mat4>>>>,
    /// Bounding sphere in world space, used to skip what the camera cannot see.
    pub center: Vec3,
    pub radius: f32,
    pub in_view: bool,
    pub in_shadow: bool,
}

/// Point light or spotlight.
pub struct LocalLight {
    pub pos: Vec3,
    pub color: [f32; 3],
    pub range: f32,
    /// Spotlight direction (ignored for point lights).
    pub dir: Vec3,
    /// Cosine of the cone's outer angle; -2 = point light (no cone).
    pub cos_outer: f32,
    /// A spotlight that casts shadows.
    pub shadow: bool,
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
    /// Lines: x, y, z, r, g, b, a per vertex.
    pub lines: Vec<f32>,
    /// Particles to draw.
    pub particles: Vec<crate::fx::Sprite>,
    /// Shadows from the first directional light: (centre of the covered area, radius).
    pub shadow: Option<(Vec3, f32)>,
}

impl RenderFrame {
    /// Adds the lights of particle emitters (torches, campfires), keeping the ones that
    /// matter most when there are too many.
    pub fn add_fx_lights(&mut self, lights: &[crate::fx::FxLight]) {
        if lights.is_empty() {
            return;
        }
        for l in lights {
            self.locals.push(LocalLight { pos: l.pos, color: l.color, range: l.range.max(0.1), dir: Vec3::NEG_Y, cos_outer: -2.0, shadow: false });
        }
        if self.locals.len() > MAX_POINT {
            let cam = self.cam_pos;
            self.locals.sort_by(|a, b| {
                let score = |l: &LocalLight| (l.pos.distance(cam) - l.range).max(0.0);
                score(a).total_cmp(&score(b))
            });
            self.locals.truncate(MAX_POINT);
        }
    }

    pub fn from_scene(scene: &Scene, assets: &mut Assets, view: Mat4, proj: Mat4, selected: &[u64]) -> Self {
        let inv_view = view.inverse();
        let cam_pos = inv_view.w_axis.truncate();
        let mut items = vec![];
        let mut dir_lights = vec![];
        let mut locals = vec![];
        let mut first_dir_shadows = None;
        // bodies for the rays of inverse kinematics (gathered once, only when needed)
        let mut rays: Option<crate::physics::RayWorld> = None;
        for e in &scene.entities {
            if !scene.is_visible(e.id) {
                continue;
            }
            let world = scene.world_matrix(e.id);
            if let Some(m) = &e.mesh {
                let mut joints = None;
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
                        joints = assets.pose_matrices(e.id, &base, m, w);
                        if joints.is_some() {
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
                let (local_center, local_radius) = match &mesh {
                    // an animated model reaches beyond its rest pose
                    MeshRef::Model(md) => (md.center, md.half.length() * if md.skeleton.is_some() { 1.6 } else { 1.0 }),
                    MeshRef::Shape(shape) => (Vec3::ZERO, shape.half_extents().length()),
                };
                let stretch = world.x_axis.truncate().length().max(world.y_axis.truncate().length()).max(world.z_axis.truncate().length());
                items.push(DrawItem {
                    joints,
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
                });
            }
            if let Some(l) = &e.light {
                let c = [l.color[0] * l.intensity, l.color[1] * l.intensity, l.color[2] * l.intensity];
                let dir = world.transform_vector3(Vec3::NEG_Z).normalize_or_zero();
                match l.kind {
                    LightKind::Directional if dir_lights.len() < MAX_DIR => {
                        if dir_lights.is_empty() {
                            first_dir_shadows = l.shadows.then_some(l.shadow_distance.clamp(8.0, 150.0));
                        }
                        dir_lights.push((dir, c));
                    }
                    LightKind::Point | LightKind::Spot => {
                        locals.push(LocalLight {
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
        // shadow area centred a little ahead of the camera
        let forward = inv_view.transform_vector3(Vec3::NEG_Z).normalize_or_zero();
        let shadow = first_dir_shadows.map(|reach| (cam_pos + forward * reach * 0.54, reach));
        // more lights than the shader takes: keep the ones that matter most to this view
        if locals.len() > MAX_POINT {
            locals.sort_by(|a, b| {
                let score = |l: &LocalLight| (l.pos.distance(cam_pos) - l.range).max(0.0);
                score(a).total_cmp(&score(b))
            });
            locals.truncate(MAX_POINT);
        }
        // skip what is outside the camera's view, and shadow casters too far to matter
        let vp = proj * view;
        let rows = [vp.row(0), vp.row(1), vp.row(2), vp.row(3)];
        let planes = [rows[3] + rows[0], rows[3] - rows[0], rows[3] + rows[1], rows[3] - rows[1], rows[3] + rows[2], rows[3] - rows[2]];
        for item in &mut items {
            item.in_view = item.selected
                || planes.iter().all(|p| {
                    let n = p.truncate();
                    n.dot(item.center) + p.w >= -item.radius * n.length()
                });
            let in_dir_shadow = match shadow {
                Some((c, reach)) => item.cast_shadow && item.center.distance_squared(c) < (reach * 1.8 + item.radius).powi(2),
                None => false,
            };
            let in_local_shadow = item.cast_shadow
                && locals.iter().any(|l| l.shadow && item.center.distance_squared(l.pos) < (l.range + item.radius).powi(2));
            item.in_shadow = in_dir_shadow || in_local_shadow;
        }
        // far away, detailed models switch to their simpler versions; specks are skipped
        let focal = proj.y_axis.y.abs();
        // without perspective (Top, Front… views) things keep their size however far they are
        let flat = proj.w_axis.w != 0.0;
        for item in &mut items {
            let size = item.radius * focal / if flat { 1.0 } else { item.center.distance(cam_pos).max(0.01) };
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
        RenderFrame {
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
            lines: vec![],
            particles: vec![],
            shadow,
        }
    }

    pub fn line(&mut self, a: Vec3, b: Vec3, c: [f32; 4]) {
        self.lines.extend_from_slice(&[a.x, a.y, a.z, c[0], c[1], c[2], c[3]]);
        self.lines.extend_from_slice(&[b.x, b.y, b.z, c[0], c[1], c[2], c[3]]);
    }

    /// Editor grid on the XZ plane, with the X (red) and Z (blue) axes.
    pub fn add_grid(&mut self, half: i32) {
        let h = half as f32;
        for i in -half..=half {
            let f = i as f32;
            let strong = i % 10 == 0;
            let a = if strong { 0.38 } else { 0.16 };
            let c = [0.75, 0.75, 0.78, a];
            if i == 0 {
                self.line(Vec3::new(-h, 0.0, 0.0), Vec3::new(h, 0.0, 0.0), [0.90, 0.25, 0.25, 0.8]);
                self.line(Vec3::new(0.0, 0.0, -h), Vec3::new(0.0, 0.0, h), [0.25, 0.45, 0.95, 0.8]);
            } else {
                self.line(Vec3::new(-h, 0.0, f), Vec3::new(h, 0.0, f), c);
                self.line(Vec3::new(f, 0.0, -h), Vec3::new(f, 0.0, h), c);
            }
        }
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

struct GpuMesh {
    vao: glow::VertexArray,
    buffers: [glow::Buffer; 2],
    count: i32,
    material: Material,
    /// Index of the skin whose joints move this mesh on the graphics card.
    skin: Option<usize>,
}

/// Tells the shader whether the next mesh follows a skeleton, and sends its joints.
unsafe fn bind_skin(
    gl: &glow::Context,
    flag: &Option<glow::UniformLocation>,
    mats: &Option<glow::UniformLocation>,
    part: &GpuMesh,
    joints: &Option<Arc<Vec<Vec<Mat4>>>>,
) {
    if let (Some(skin), Some(all)) = (part.skin, joints) {
        if let Some(list) = all.get(skin) {
            let count = list.len().min(MAX_JOINTS);
            let mut flat = [0.0f32; MAX_JOINTS * 16];
            for (i, m) in list.iter().take(count).enumerate() {
                flat[i * 16..(i + 1) * 16].copy_from_slice(&m.to_cols_array());
            }
            gl.uniform_matrix_4_f32_slice(mats.as_ref(), false, &flat[..count * 16]);
            gl.uniform_1_i32(flag.as_ref(), 1);
            return;
        }
    }
    gl.uniform_1_i32(flag.as_ref(), 0);
}

pub struct Renderer {
    /// Time the graphics card took for the last frame timed, in milliseconds.
    pub gpu_ms: f32,
    gpu_query: Option<glow::Query>,
    gpu_pending: bool,
    gpu_failed: bool,
    mesh_prog: glow::Program,
    depth_prog: glow::Program,
    line_prog: glow::Program,
    fx_prog: glow::Program,
    fx_vao: glow::VertexArray,
    fx_vbo: glow::Buffer,
    sky_prog: glow::Program,
    shapes: HashMap<Shape, GpuMesh>,
    models: HashMap<u64, Vec<GpuMesh>>,
    model_version: HashMap<u64, u64>,
    textures: HashMap<u64, glow::Texture>,
    line_vao: glow::VertexArray,
    line_vbo: glow::Buffer,
    empty_vao: glow::VertexArray,
    shadow_fbo: Option<glow::Framebuffer>,
    shadow_tex: Option<glow::Texture>,
    /// Shadows of up to four spotlights, one quarter of this image each.
    spot_fbo: Option<glow::Framebuffer>,
    spot_tex: Option<glow::Texture>,
    /// The view of each local-light shadow tile last frame: a tile whose view did not change is
    /// redrawn only every other frame (half the shadow work for lamps that stay still).
    spot_views: Vec<Mat4>,
    /// Uniform locations already asked of the driver, per program and name.
    uniforms: HashMap<glow::Program, HashMap<String, Option<glow::UniformLocation>>>,
    post: Option<crate::post::Post>,
    /// Strongest anisotropic filtering the card offers (sharper textures seen at an angle).
    anisotropy: f32,
    /// Block formats the card draws directly (compressed textures).
    pub tex_support: crate::texcomp::Support,
    /// Bytes of texture memory in use: (plain, compressed) and the number of textures.
    pub tex_bytes: (usize, usize, usize),
    /// 1×1 white texture bound when a mesh has no texture (some drivers, notably on macOS,
    /// complain about a sampler with nothing bound even if it is never sampled).
    white_tex: Option<glow::Texture>,
    /// Frame counter and the frame each model/texture was last drawn in, to free GPU resources
    /// no longer used (mesh editing and asset reloads create new IDs on every change).
    frame_no: u64,
    model_used: HashMap<u64, u64>,
    /// Texture last-used frame and accounted memory: (last_frame, plain_bytes, compressed_bytes).
    tex_used: HashMap<u64, (u64, usize, usize)>,
}

const MESH_VS: &str = r#"
in vec3 a_pos;
in vec3 a_normal;
in vec2 a_uv;
in vec4 a_joints;
in vec4 a_weights;
uniform mat4 u_joints[64];
uniform int u_skinned;
mat4 skin_matrix() {
    if (u_skinned == 0) return mat4(1.0);
    return a_weights.x * u_joints[int(a_joints.x)] + a_weights.y * u_joints[int(a_joints.y)]
         + a_weights.z * u_joints[int(a_joints.z)] + a_weights.w * u_joints[int(a_joints.w)];
}
uniform mat4 u_view_proj;
uniform mat4 u_model;
uniform mat3 u_normal_mat;
uniform float u_outline;
out vec3 v_world;
out vec3 v_normal;
out vec2 v_uv;
void main() {
    mat4 skin = skin_matrix();
    vec4 w = u_model * (skin * vec4(a_pos, 1.0));
    vec3 local_n = mat3(skin) * a_normal;
    v_normal = u_normal_mat * local_n;
    v_uv = a_uv;
    vec4 clip = u_view_proj * w;
    if (u_outline > 0.0) {
        vec3 n = normalize(u_normal_mat * local_n);
        w.xyz += n * u_outline * max(clip.w, 0.1);
        clip = u_view_proj * w;
    }
    v_world = w.xyz;
    gl_Position = clip;
}
"#;

const MESH_FS: &str = r#"
in vec3 v_world;
in vec3 v_normal;
in vec2 v_uv;
out vec4 frag;
uniform vec3 u_color;
uniform vec3 u_cam;
uniform vec3 u_ambient;
uniform float u_fog;
uniform vec3 u_fog_color;
uniform float u_relief;
uniform vec3 u_sky_top;
uniform int u_ndir;
uniform vec3 u_ldir[4];
uniform vec3 u_ldir_color[4];
uniform int u_npoints;
// which of the local lights reach this object (bit i = light i)
uniform int u_lmask;
uniform vec3 u_ppos[16];
uniform vec3 u_pcolor[16];
uniform float u_prange[16];
uniform vec3 u_pdir[16];
uniform float u_pcone[16];
uniform float u_shine;
uniform int u_mode; // 0 = lit, 1 = unlit, 2 = flat colour (outline)
uniform sampler2D u_tex;
uniform int u_has_tex;
uniform sampler2DShadow u_shadow;
uniform mat4 u_light_vp;
uniform int u_has_shadow;
uniform sampler2DShadow u_spot_shadow;
uniform mat4 u_spot_vp[16];
uniform int u_pshadow[16];
uniform int u_post;
uniform sampler2D u_normal_tex;
uniform int u_has_normal;
// terrains: a second texture mixed in where the ground is steep
uniform int u_blend;
uniform sampler2D u_tex2;
uniform sampler2D u_normal_tex2;
uniform int u_has_normal2;
uniform float u_blend_steep;
uniform float u_blend_scale;
uniform float u_normal_scale;
uniform float u_rough;
uniform float u_metal;
// red: how much of the light of the surroundings gets there; green and blue: roughness and metal
uniform sampler2D u_finish;
uniform int u_has_finish;
uniform vec3 u_emissive;
uniform sampler2D u_glow;
uniform int u_has_glow;
uniform float u_opacity;
uniform float u_indirect;

float spot_shadow(int i, vec3 n) {
    int tile = u_pshadow[i];
    if (tile < 0) return 1.0;
    if (u_pcone[i] < -1.5) {
        // a point light: the face of its shadow cube that looks towards this point
        vec3 d = v_world - u_ppos[i];
        vec3 a = abs(d);
        tile += a.x >= a.y && a.x >= a.z ? (d.x > 0.0 ? 0 : 1) : (a.y >= a.z ? (d.y > 0.0 ? 2 : 3) : (d.z > 0.0 ? 4 : 5));
    }
    vec4 lp = u_spot_vp[tile] * vec4(v_world + n * 0.05, 1.0);
    if (lp.w <= 0.0) return 1.0;
    vec3 p = lp.xyz / lp.w * 0.5 + 0.5;
    if (p.z >= 1.0) return 1.0;
    float texel = 1.0 / float(textureSize(u_spot_shadow, 0).x);
    vec2 inner = clamp(p.xy, vec2(texel * 6.0), vec2(1.0 - texel * 6.0));
    if (u_pcone[i] > -1.5 && (p.x <= 0.0 || p.x >= 1.0 || p.y <= 0.0 || p.y >= 1.0)) return 1.0;
    vec2 base = (inner + vec2(float(tile - (tile / 4) * 4), float(tile / 4))) * 0.25;
    float sum = 0.0;
    for (int x = -1; x <= 1; x++)
        for (int y = -1; y <= 1; y++)
            sum += texture(u_spot_shadow, vec3(base + vec2(float(x), float(y)) * texel, p.z - 0.0008));
    return sum / 9.0;
}

// surface finish of the pixel being shaded (set in main)
float g_rough;
float g_metal;
vec3 g_f0;

// a direction with length 1, or `other` when `v` has no length: normalizing zero gives "not a
// number", which spreads through every later step and shows as black specks
vec3 safe_normal(vec3 v, vec3 other) {
    float len2 = dot(v, v);
    return len2 > 1e-20 ? v * inversesqrt(len2) : other;
}

// physically based light: GGX microfacets, Smith shadowing, Schlick Fresnel
vec3 shade(vec3 n, vec3 v, vec3 l, vec3 lc, vec3 base) {
    float ndl = max(dot(n, l), 0.0);
    if (ndl <= 0.0) return vec3(0.0);
    // rounding takes these products a hair over 1, and `pow` of a negative number is undefined
    vec3 h = safe_normal(l + v, n);
    float ndh = clamp(dot(n, h), 0.0, 1.0);
    float ndv = clamp(dot(n, v), 0.001, 1.0);
    float vdh = clamp(dot(v, h), 0.0, 1.0);
    float a = g_rough * g_rough;
    float a2 = a * a;
    float d = ndh * ndh * (a2 - 1.0) + 1.0;
    float D = a2 / (3.14159 * d * d);
    float k = (g_rough + 1.0) * (g_rough + 1.0) / 8.0;
    float G = ndl / (ndl * (1.0 - k) + k) * ndv / (ndv * (1.0 - k) + k);
    vec3 F = g_f0 + (1.0 - g_f0) * pow(1.0 - vdh, 5.0);
    vec3 spec = D * G * F / (4.0 * ndl * ndv);
    vec3 kd = (1.0 - F) * (1.0 - g_metal);
    return lc * (kd * base + spec * 3.14159) * ndl;
}

// normal mapping without stored tangents: the frame comes from screen-space derivatives
vec3 perturb(sampler2D map, vec3 N, vec3 p, vec2 uv) {
    // only red and green are read (blue is rebuilt), so two-channel BC5 normal maps work too
    vec2 xy = texture(map, uv).xy * 2.0 - 1.0;
    vec3 m = vec3(xy * u_normal_scale, sqrt(max(0.0, 1.0 - dot(xy, xy))));
    vec3 dp1 = dFdx(p);
    vec3 dp2 = dFdy(p);
    vec2 duv1 = dFdx(uv);
    vec2 duv2 = dFdy(uv);
    vec3 dp2perp = cross(dp2, N);
    vec3 dp1perp = cross(N, dp1);
    vec3 T = dp2perp * duv1.x + dp1perp * duv2.x;
    vec3 B = dp2perp * duv1.y + dp1perp * duv2.y;
    float invmax = inversesqrt(max(max(dot(T, T), dot(B, B)), 1e-20));
    return safe_normal(mat3(T * invmax, B * invmax, N) * m, N);
}

float shadow_factor(vec3 n) {
    if (u_has_shadow == 0) return 1.0;
    vec4 lp = u_light_vp * vec4(v_world + n * 0.06, 1.0);
    vec3 p = lp.xyz / lp.w * 0.5 + 0.5;
    if (p.x <= 0.0 || p.x >= 1.0 || p.y <= 0.0 || p.y >= 1.0 || p.z >= 1.0) return 1.0;
    float texel = 1.0 / float(textureSize(u_shadow, 0).x);
    float sum = 0.0;
    for (int x = -1; x <= 1; x++)
        for (int y = -1; y <= 1; y++)
            sum += texture(u_shadow, vec3(p.xy + vec2(float(x), float(y)) * texel * 1.3, p.z - 0.0015));
    // softens the edge of the covered area
    vec2 e = abs(p.xy * 2.0 - 1.0);
    float fade = smoothstep(0.85, 1.0, max(e.x, e.y));
    return mix(sum / 9.0, 1.0, fade);
}

void main() {
    if (u_mode == 2) { frag = vec4(u_post == 1 ? pow(u_color, vec3(2.2)) : u_color, 0.0); return; }
    vec3 albedo = u_color;
    bool see_through = u_opacity < 0.999;
    float tex_alpha = 1.0;
    if (u_has_tex == 1) {
        vec4 t = texture(u_tex, v_uv);
        // solid things have holes where the picture is clear; see-through ones fade with it
        if (t.a < (see_through ? 0.004 : 0.3)) discard;
        if (see_through) tex_alpha = t.a;
        albedo *= t.rgb;
    }
    float steepness = 0.0;
    if (u_blend == 1) {
        // the mix follows the slope, with the textures' own detail breaking up the edge
        float flat_y = safe_normal(v_normal, vec3(0.0, 1.0, 0.0)).y;
        vec3 rock = texture(u_tex2, v_uv * u_blend_scale).rgb;
        float detail = (dot(rock, vec3(0.333)) - 0.35) * 0.12;
        steepness = 1.0 - smoothstep(u_blend_steep - 0.07, u_blend_steep + 0.07, flat_y + detail);
        albedo = mix(albedo, u_color * rock, steepness);
    }
    // unlit things (flames, lamps, screens) glow when there is bloom
    if (u_mode == 1) { frag = u_post == 1 ? vec4(pow(albedo, vec3(2.2)) * 3.0, 0.0) : vec4(albedo, 1.0); return; }
    vec3 base = pow(max(albedo, vec3(0.0)), vec3(2.2));
    // models can carry vertices without a normal: the face itself tells where it looks
    vec3 n = dot(v_normal, v_normal) > 1e-12 ? normalize(v_normal) : safe_normal(cross(dFdx(v_world), dFdy(v_world)), vec3(0.0, 1.0, 0.0));
    if (!gl_FrontFacing) n = -n;
    if (u_blend == 1 && (u_has_normal == 1 || u_has_normal2 == 1)) {
        vec3 n_flat = u_has_normal == 1 ? perturb(u_normal_tex, n, v_world, v_uv) : n;
        vec3 n_steep = u_has_normal2 == 1 ? perturb(u_normal_tex2, n, v_world, v_uv * u_blend_scale) : n_flat;
        n = safe_normal(mix(n_flat, n_steep, steepness), n);
    } else if (u_has_normal == 1) {
        n = perturb(u_normal_tex, n, v_world, v_uv);
    } else if (u_relief > 0.0 && u_has_tex == 1) {
        // bump mapping without a normal map: the brightness of the texture is the height,
        // and screen-space derivatives give the slope (Mikkelsen's method)
        float h = dot(texture(u_tex, v_uv).rgb, vec3(0.333));
        vec3 dpx = dFdx(v_world);
        vec3 dpy = dFdy(v_world);
        float dhx = dFdx(h);
        float dhy = dFdy(h);
        vec3 r1 = cross(dpy, n);
        vec3 r2 = cross(n, dpx);
        float det = dot(dpx, r1);
        vec3 grad = sign(det) * (dhx * r1 + dhy * r2);
        n = safe_normal(abs(det) * n - u_relief * 0.06 * grad, n);
    }
    vec3 v = safe_normal(u_cam - v_world, n);
    // surface finish: from the material, or from the entity's Shininess for older content
    g_rough = u_rough >= 0.0 ? u_rough : clamp(1.0 - u_shine * 0.9, 0.08, 1.0);
    if (u_relief > 0.0 && u_has_tex == 1 && u_has_normal == 0) {
        // darker spots of a texture (grime, joints) are rougher than the polished ones
        float bright = dot(albedo, vec3(0.333)) / max(dot(u_color, vec3(0.333)), 0.05);
        g_rough = clamp(g_rough + (0.6 - bright) * 0.35, 0.05, 1.0);
    }
    g_metal = clamp(u_metal, 0.0, 1.0);
    float open = 1.0;
    if (u_has_finish == 1) {
        vec3 finish = texture(u_finish, v_uv).rgb;
        open = finish.r;
        g_rough *= finish.g;
        g_metal *= finish.b;
    }
    // a perfect mirror would divide zero by zero in the highlight
    g_rough = max(g_rough, 0.03);
    g_f0 = mix(vec3(0.04), base, g_metal);
    vec3 amb = mix(u_ambient * 0.45, u_ambient, n.y * 0.5 + 0.5) * open;
    vec3 col = base * (1.0 - g_metal) * amb;
    for (int i = 0; i < 4; i++) {
        if (i >= u_ndir) break;
        float s = i == 0 ? shadow_factor(n) : 1.0;
        col += shade(n, v, normalize(-u_ldir[i]), u_ldir_color[i], base) * s;
    }
    for (int i = 0; i < 16; i++) {
        if (i >= u_npoints) break;
        if ((u_lmask & (1 << i)) == 0) continue;
        vec3 d = u_ppos[i] - v_world;
        float dist = length(d);
        vec3 l = d / max(dist, 0.0001);
        float att = clamp(1.0 - dist / u_prange[i], 0.0, 1.0);
        att *= att;
        if (u_pcone[i] > -1.5) {
            float c = dot(-l, u_pdir[i]);
            att *= smoothstep(u_pcone[i], mix(u_pcone[i], 1.0, 0.25), c);
        }
        if (att > 0.0) att *= spot_shadow(i, n);
        col += shade(n, v, l, u_pcolor[i] * att, base);
        if (u_indirect > 0.0) {
            // light bounced off the surroundings: a soft fill around each lamp, from all sides
            float soft = clamp(1.0 - dist / (u_prange[i] * 1.4), 0.0, 1.0);
            col += base * (1.0 - g_metal) * u_pcolor[i] * soft * soft * u_indirect * 0.18 * open;
        }
    }
    // the surroundings mirrored in the surface: sharp on smooth materials, a soft
    // average of the sky on rough ones, strongest at grazing angles (Fresnel)
    vec3 r = reflect(-v, n);
    vec3 env = r.y >= 0.0 ? mix(u_fog_color, u_sky_top, clamp(r.y * 1.5, 0.0, 1.0))
                          : u_fog_color * mix(1.0, 0.2, clamp(-r.y * 3.0, 0.0, 1.0));
    vec3 env_lin = mix(pow(env, vec3(2.2)), pow(mix(u_fog_color, u_sky_top, 0.5), vec3(2.2)) * 0.6, g_rough);
    float ndv = clamp(dot(n, v), 0.0, 1.0);
    vec3 fr = g_f0 + (max(vec3(1.0 - g_rough), g_f0) - g_f0) * pow(1.0 - ndv, 5.0);
    col += env_lin * fr * mix(1.6, 0.5, g_rough) * open;
    float reflectivity = max(fr.r, max(fr.g, fr.b)) * (1.0 - g_rough) * (1.0 - g_rough) * open;
    vec3 own = u_emissive;
    if (u_has_glow == 1) own *= pow(texture(u_glow, v_uv).rgb, vec3(2.2));
    col += own;
    // see-through materials turn more opaque at grazing angles, like real glass
    float alpha = see_through ? mix(u_opacity, 1.0, pow(1.0 - ndv, 4.0)) * tex_alpha : 1.0;
    if (u_post == 1) {
        // post-processing does the tone curve; this pass stays in linear light
        float fd = length(u_cam - v_world) * u_fog;
        col = mix(col, pow(u_fog_color, vec3(2.2)), 1.0 - exp(-fd * fd));
        frag = vec4(col, see_through ? alpha : reflectivity);
        return;
    }
    if (u_relief > 0.0) {
        // filmic tone curve: deep shadows, highlights that roll off instead of clipping
        col *= 1.5;
        col = clamp((col * (2.51 * col + 0.03)) / (col * (2.43 * col + 0.59) + 0.14), 0.0, 1.0);
    } else {
        col = col / (col + vec3(0.6)) * 1.6; // soft tone mapping
    }
    col = pow(clamp(col, 0.0, 1.0), vec3(1.0 / 2.2));
    float fog_d = length(u_cam - v_world) * u_fog;
    col = mix(col, u_fog_color, 1.0 - exp(-fog_d * fog_d));
    frag = vec4(col, alpha);
}
"#;

const FX_VS: &str = r#"
in vec3 a_pos;
in vec4 a_color;
in vec2 a_uv;
in float a_shape;
uniform mat4 u_view_proj;
out vec4 v_color;
out vec2 v_uv;
flat out int v_shape;
out float v_seed;
void main() {
    v_color = a_color;
    v_uv = a_uv;
    v_shape = int(a_shape + 0.5) & 7;
    v_seed = floor(a_shape / 8.0);
    gl_Position = u_view_proj * vec4(a_pos, 1.0);
}
"#;

const FX_FS: &str = r#"
in vec4 v_color;
in vec2 v_uv;
flat in int v_shape;
in float v_seed;
out vec4 frag;
uniform int u_post;
uniform int u_glow;
uniform vec3 u_light;
float hash(vec2 p) { return fract(sin(dot(p, vec2(127.1, 311.7))) * 43758.5453); }
// 1 up to `near`, falling smoothly to 0 at `far` (smoothstep with its limits swapped is undefined)
float fall(float far, float near, float x) { return 1.0 - smoothstep(near, far, x); }
float noise(vec2 p) {
    vec2 i = floor(p), f = fract(p);
    vec2 u = f * f * (3.0 - 2.0 * f);
    return mix(mix(hash(i), hash(i + vec2(1, 0)), u.x), mix(hash(i + vec2(0, 1)), hash(i + vec2(1, 1)), u.x), u.y);
}
void main() {
    vec2 q = v_uv * 2.0 - 1.0;
    float d = length(q);
    float a;
    if (v_shape == 1) {
        // spark: a thin bright streak with a hot core (the quad is stretched along the motion)
        a = fall(1.0, 0.0, abs(q.y)) * fall(1.0, 0.6, abs(q.x));
        a = a * a;
    } else if (v_shape == 2) {
        // smoke: a billowing puff, different for each particle
        float n = noise(q * 2.2 + v_seed * 13.7) * 0.6 + noise(q * 4.7 - v_seed * 7.1) * 0.4;
        a = fall(1.0, 0.2, d + (0.5 - n) * 0.7);
    } else if (v_shape == 3) {
        // star: a glowing point with four rays
        float rays = max(fall(0.16, 0.0, abs(q.x)) * (1.0 - abs(q.y)), fall(0.16, 0.0, abs(q.y)) * (1.0 - abs(q.x)));
        a = max(exp(-d * d * 9.0), rays * 0.85);
    } else if (v_shape == 4) {
        // ring
        a = fall(0.2, 0.0, abs(d - 0.7));
    } else if (v_shape == 5) {
        // flame: a tongue, narrow at the top, licking with noise
        vec2 p = vec2(q.x * (1.3 + q.y * 0.5), q.y);
        float n = noise(vec2(q.x * 3.0, q.y * 2.0 - v_seed * 3.1) + v_seed);
        a = fall(1.0, 0.3, length(p * vec2(1.0, 0.85)) + (n - 0.5) * 0.55);
    } else {
        a = fall(1.0, 0.25, d);
    }
    a *= v_color.a;
    if (a < 0.003) discard;
    vec3 c = v_color.rgb;
    // smoke and dust take the light of the scene; glowing particles make their own
    if (u_glow == 0) c *= u_light;
    if (u_post == 1) c = pow(max(c, vec3(0.0)), vec3(2.2)) * (u_glow == 1 ? 4.0 : 1.0);
    frag = u_glow == 1 ? vec4(c * a, 1.0) : vec4(c, a);
}
"#;

const DEPTH_VS: &str = r#"
in vec3 a_pos;
in vec4 a_joints;
in vec4 a_weights;
uniform mat4 u_joints[64];
uniform int u_skinned;
mat4 skin_matrix() {
    if (u_skinned == 0) return mat4(1.0);
    return a_weights.x * u_joints[int(a_joints.x)] + a_weights.y * u_joints[int(a_joints.y)]
         + a_weights.z * u_joints[int(a_joints.z)] + a_weights.w * u_joints[int(a_joints.w)];
}
uniform mat4 u_mvp;
void main() { gl_Position = u_mvp * (skin_matrix() * vec4(a_pos, 1.0)); }
"#;

const DEPTH_FS: &str = r#"
void main() {}
"#;

const LINE_VS: &str = r#"
in vec3 a_pos;
in vec4 a_color;
uniform mat4 u_view_proj;
out vec4 v_color;
void main() {
    v_color = a_color;
    gl_Position = u_view_proj * vec4(a_pos, 1.0);
}
"#;

const LINE_FS: &str = r#"
in vec4 v_color;
out vec4 frag;
void main() { frag = v_color; }
"#;

const SKY_VS: &str = r#"
uniform mat4 u_inv_view_proj;
out vec3 v_dir;
void main() {
    vec2 p = vec2(float((gl_VertexID << 1) & 2), float(gl_VertexID & 2)) * 2.0 - 1.0;
    vec4 near = u_inv_view_proj * vec4(p, -1.0, 1.0);
    vec4 far = u_inv_view_proj * vec4(p, 1.0, 1.0);
    v_dir = far.xyz / far.w - near.xyz / near.w;
    gl_Position = vec4(p, 0.9999, 1.0);
}
"#;

const SKY_FS: &str = r#"
in vec3 v_dir;
out vec4 frag;
uniform vec3 u_top;
uniform vec3 u_horizon;
uniform int u_post;
void main() {
    float y = normalize(v_dir).y;
    vec3 ground = u_horizon * 0.35;
    vec3 c = y >= 0.0 ? mix(u_horizon, u_top, pow(y, 0.55))
                      : mix(u_horizon, ground, pow(min(-y * 4.0, 1.0), 0.6));
    frag = u_post == 1 ? vec4(pow(c, vec3(2.2)), 0.0) : vec4(c, 1.0);
}
"#;

fn bytes<T>(v: &[T]) -> &[u8] {
    // Safe for f32/u32: plain types, no padding.
    unsafe { std::slice::from_raw_parts(v.as_ptr() as *const u8, std::mem::size_of_val(v)) }
}

unsafe fn compile(gl: &glow::Context, vs: &str, fs: &str, attribs: &[&str]) -> Result<glow::Program, String> {
    let header = "#version 150\n";
    let program = gl.create_program()?;
    let mut shaders = vec![];
    for (kind, src) in [(glow::VERTEX_SHADER, vs), (glow::FRAGMENT_SHADER, fs)] {
        let sh = gl.create_shader(kind)?;
        gl.shader_source(sh, &format!("{header}{src}"));
        gl.compile_shader(sh);
        if !gl.get_shader_compile_status(sh) {
            return Err(tr!("shader error: {}", "erro de shader: {}", gl.get_shader_info_log(sh)));
        }
        gl.attach_shader(program, sh);
        shaders.push(sh);
    }
    for (i, name) in attribs.iter().enumerate() {
        gl.bind_attrib_location(program, i as u32, name);
    }
    gl.link_program(program);
    if !gl.get_program_link_status(program) {
        return Err(tr!("shader link error: {}", "erro ao ligar os shaders: {}", gl.get_program_info_log(program)));
    }
    for sh in shaders {
        gl.detach_shader(program, sh);
        gl.delete_shader(sh);
    }
    Ok(program)
}

unsafe fn upload_mesh(
    gl: &glow::Context,
    verts: &[f32],
    idx: &[u32],
) -> Result<(glow::VertexArray, [glow::Buffer; 2], i32), String> {
    let vao = gl.create_vertex_array()?;
    gl.bind_vertex_array(Some(vao));
    let vbo = gl.create_buffer()?;
    gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
    gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, bytes(verts), glow::STATIC_DRAW);
    let ebo = gl.create_buffer()?;
    gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(ebo));
    gl.buffer_data_u8_slice(glow::ELEMENT_ARRAY_BUFFER, bytes(idx), glow::STATIC_DRAW);
    gl.enable_vertex_attrib_array(0);
    gl.vertex_attrib_pointer_f32(0, 3, glow::FLOAT, false, 32, 0);
    gl.enable_vertex_attrib_array(1);
    gl.vertex_attrib_pointer_f32(1, 3, glow::FLOAT, false, 32, 12);
    gl.enable_vertex_attrib_array(2);
    gl.vertex_attrib_pointer_f32(2, 2, glow::FLOAT, false, 32, 24);
    Ok((vao, [vbo, ebo], idx.len() as i32))
}

/// Like `upload_mesh`, for vertices that carry joints and weights (16 floats each).
unsafe fn upload_skinned(
    gl: &glow::Context,
    verts: &[f32],
    idx: &[u32],
) -> Result<(glow::VertexArray, [glow::Buffer; 2], i32), String> {
    let vao = gl.create_vertex_array()?;
    gl.bind_vertex_array(Some(vao));
    let vbo = gl.create_buffer()?;
    gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
    gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, bytes(verts), glow::STATIC_DRAW);
    let ebo = gl.create_buffer()?;
    gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(ebo));
    gl.buffer_data_u8_slice(glow::ELEMENT_ARRAY_BUFFER, bytes(idx), glow::STATIC_DRAW);
    for (i, (size, offset)) in [(3, 0), (3, 12), (2, 24), (4, 32), (4, 48)].into_iter().enumerate() {
        gl.enable_vertex_attrib_array(i as u32);
        gl.vertex_attrib_pointer_f32(i as u32, size, glow::FLOAT, false, 64, offset);
    }
    Ok((vao, [vbo, ebo], idx.len() as i32))
}

impl Renderer {
    pub fn new(gl: &glow::Context) -> Result<Self, String> {
        unsafe {
            let mesh_prog = compile(gl, MESH_VS, MESH_FS, &["a_pos", "a_normal", "a_uv", "a_joints", "a_weights"])?;
            let depth_prog = compile(gl, DEPTH_VS, DEPTH_FS, &["a_pos", "a_normal", "a_uv", "a_joints", "a_weights"])?;
            let line_prog = compile(gl, LINE_VS, LINE_FS, &["a_pos", "a_color"])?;
            let fx_prog = compile(gl, FX_VS, FX_FS, &["a_pos", "a_color", "a_uv", "a_shape"])?;
            let fx_vao = gl.create_vertex_array()?;
            gl.bind_vertex_array(Some(fx_vao));
            let fx_vbo = gl.create_buffer()?;
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(fx_vbo));
            gl.enable_vertex_attrib_array(0);
            gl.vertex_attrib_pointer_f32(0, 3, glow::FLOAT, false, 40, 0);
            gl.enable_vertex_attrib_array(1);
            gl.vertex_attrib_pointer_f32(1, 4, glow::FLOAT, false, 40, 12);
            gl.enable_vertex_attrib_array(2);
            gl.vertex_attrib_pointer_f32(2, 2, glow::FLOAT, false, 40, 28);
            gl.enable_vertex_attrib_array(3);
            gl.vertex_attrib_pointer_f32(3, 1, glow::FLOAT, false, 40, 36);
            gl.bind_vertex_array(None);
            let sky_prog = compile(gl, SKY_VS, SKY_FS, &[])?;

            let mut shapes = HashMap::new();
            for shape in Shape::ALL {
                let (verts, idx) = build_mesh(shape);
                let (vao, buffers, count) = upload_mesh(gl, &verts, &idx)?;
                shapes.insert(shape, GpuMesh { vao, buffers, count, skin: None, material: Material::default() });
            }

            let line_vao = gl.create_vertex_array()?;
            gl.bind_vertex_array(Some(line_vao));
            let line_vbo = gl.create_buffer()?;
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(line_vbo));
            gl.enable_vertex_attrib_array(0);
            gl.vertex_attrib_pointer_f32(0, 3, glow::FLOAT, false, 28, 0);
            gl.enable_vertex_attrib_array(1);
            gl.vertex_attrib_pointer_f32(1, 4, glow::FLOAT, false, 28, 12);
            let empty_vao = gl.create_vertex_array()?;
            gl.bind_vertex_array(None);

            // shadow map (if the card does not support it, the engine carries on without shadows)
            let (shadow_fbo, shadow_tex) = match Self::create_shadow_map(gl, SHADOW_SIZE) {
                Ok((f, t)) => (Some(f), Some(t)),
                Err(_) => (None, None),
            };
            let (spot_fbo, spot_tex) = match Self::create_shadow_map(gl, SPOT_ATLAS) {
                Ok((f, t)) => (Some(f), Some(t)),
                Err(_) => (None, None),
            };
            let post = if std::env::var("CRYO_POST").as_deref() == Ok("0") {
                None
            } else {
                let progs = (|| -> Result<_, String> {
                    Ok((
                        compile(gl, crate::post::QUAD_VS, &crate::post::ao_fs(), &[])?,
                        compile(gl, crate::post::QUAD_VS, crate::post::BRIGHT_FS, &[])?,
                        compile(gl, crate::post::QUAD_VS, crate::post::BLUR_FS, &[])?,
                        compile(gl, crate::post::QUAD_VS, &crate::post::composite_fs(), &[])?,
                    ))
                })();
                match progs {
                    Ok((ao_prog, bright_prog, blur_prog, composite_prog)) => {
                        let max_samples = gl.get_parameter_i32(glow::MAX_SAMPLES);
                        let wanted = std::env::var("CRYO_POST_MSAA").ok().and_then(|v| v.parse().ok()).unwrap_or(4);
                        Some(crate::post::Post {
                            ao_prog,
                            bright_prog,
                            blur_prog,
                            composite_prog,
                            targets: vec![],
                            samples: wanted.min(max_samples),
                        })
                    }
                    Err(e) => {
                        eprintln!("{}", tr!("post-processing unavailable: {e}", "pós-processamento indisponível: {e}"));
                        None
                    }
                }
            };
            let exts = gl.supported_extensions();
            let anisotropy = if exts.contains("GL_EXT_texture_filter_anisotropic") || exts.contains("GL_ARB_texture_filter_anisotropic") {
                gl.get_parameter_f32(0x84FF).min(16.0)
            } else {
                0.0
            };
            let version = gl.version();
            let tex_support = crate::texcomp::Support {
                s3tc: exts.contains("GL_EXT_texture_compression_s3tc") || exts.contains("GL_S3_s3tc") || exts.contains("GL_EXT_texture_compression_dxt1"),
                // core since OpenGL 3.0
                rgtc: !version.is_embedded || exts.contains("GL_EXT_texture_compression_rgtc"),
                bptc: (!version.is_embedded && (version.major, version.minor) >= (4, 2)) || exts.contains("GL_ARB_texture_compression_bptc") || exts.contains("GL_EXT_texture_compression_bptc"),
            };

            Ok(Renderer {
                tex_support,
                tex_bytes: (0, 0, 0),
                gpu_ms: 0.0,
                gpu_query: None,
                gpu_pending: false,
                gpu_failed: false,
                mesh_prog,
                depth_prog,
                line_prog,
                fx_prog,
                fx_vao,
                fx_vbo,
                sky_prog,
                shapes,
                models: HashMap::new(),
                model_version: HashMap::new(),
                textures: HashMap::new(),
                line_vao,
                line_vbo,
                empty_vao,
                shadow_fbo,
                shadow_tex,
                spot_fbo,
                spot_tex,
                spot_views: vec![],
                uniforms: HashMap::new(),
                post,
                anisotropy,
                white_tex: None,
                frame_no: 0,
                model_used: HashMap::new(),
                tex_used: HashMap::new(),
            })
        }
    }

    unsafe fn create_shadow_map(gl: &glow::Context, size: i32) -> Result<(glow::Framebuffer, glow::Texture), String> {
        let prev = gl.get_parameter_framebuffer(glow::DRAW_FRAMEBUFFER_BINDING);
        let tex = gl.create_texture()?;
        gl.bind_texture(glow::TEXTURE_2D, Some(tex));
        gl.tex_image_2d(
            glow::TEXTURE_2D,
            0,
            glow::DEPTH_COMPONENT24 as i32,
            size,
            size,
            0,
            glow::DEPTH_COMPONENT,
            glow::FLOAT,
            glow::PixelUnpackData::Slice(None),
        );
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::LINEAR as i32);
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, glow::LINEAR as i32);
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE as i32);
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE as i32);
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_COMPARE_MODE, glow::COMPARE_REF_TO_TEXTURE as i32);
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_COMPARE_FUNC, glow::LEQUAL as i32);
        let fbo = gl.create_framebuffer()?;
        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
        gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::DEPTH_ATTACHMENT, glow::TEXTURE_2D, Some(tex), 0);
        gl.draw_buffer(glow::NONE);
        gl.read_buffer(glow::NONE);
        let ok = gl.check_framebuffer_status(glow::FRAMEBUFFER) == glow::FRAMEBUFFER_COMPLETE;
        gl.bind_framebuffer(glow::FRAMEBUFFER, prev);
        gl.bind_texture(glow::TEXTURE_2D, None);
        if ok {
            Ok((fbo, tex))
        } else {
            Err(tr!("incomplete shadow framebuffer", "framebuffer de sombras incompleto"))
        }
    }

    unsafe fn ensure_texture(&mut self, gl: &glow::Context, t: &Arc<TextureData>, kind: crate::texcomp::Kind) -> Option<glow::Texture> {
        if let Some(tex) = self.textures.get(&t.id) {
            if let Some(entry) = self.tex_used.get_mut(&t.id) {
                entry.0 = self.frame_no;
            }
            return Some(*tex);
        }
        if t.rgba.len() != (t.width as usize) * (t.height as usize) * 4 || t.width == 0 {
            return None;
        }
        let tex = gl.create_texture().ok()?;
        gl.bind_texture(glow::TEXTURE_2D, Some(tex));
        gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);
        // compressed when the card can draw it: files already compressed as they are, plain
        // pictures compressed once (and cached) unless turned off or too small to matter
        let sup = self.tex_support;
        let pre = t.gpu.clone().filter(|g| sup.has(g.format));
        let made = if pre.is_none() && t.gpu.is_none() && crate::texcomp::enabled() && t.width.min(t.height) >= 64 {
            let f = crate::texcomp::format_for(&t.rgba, kind);
            sup.has(f).then(|| Arc::new(crate::texcomp::compressed_for(&t.rgba, t.width, t.height, kind)))
        } else {
            None
        };
        let mut uploaded = false;
        let mut plain_bytes = 0usize;
        let mut comp_bytes = 0usize;
        if let Some(g) = pre.or(made) {
            while gl.get_error() != glow::NO_ERROR {}
            for (level, (w, h, data)) in g.levels.iter().enumerate() {
                gl.compressed_tex_image_2d(
                    glow::TEXTURE_2D,
                    level as i32,
                    g.format.gl_format() as i32,
                    *w as i32,
                    *h as i32,
                    0,
                    data.len() as i32,
                    data,
                );
            }
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAX_LEVEL, g.levels.len() as i32 - 1);
            uploaded = gl.get_error() == glow::NO_ERROR;
            if uploaded {
                comp_bytes = g.bytes();
                self.tex_bytes.1 += comp_bytes;
            } else {
                gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAX_LEVEL, 1000);
            }
        }
        if !uploaded {
            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                glow::RGBA8 as i32,
                t.width as i32,
                t.height as i32,
                0,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(Some(&t.rgba)),
            );
            gl.generate_mipmap(glow::TEXTURE_2D);
            plain_bytes = t.rgba.len() * 4 / 3;
            self.tex_bytes.0 += plain_bytes;
        }
        self.tex_bytes.2 += 1;
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::LINEAR_MIPMAP_LINEAR as i32);
        if self.anisotropy > 1.0 {
            gl.tex_parameter_f32(glow::TEXTURE_2D, 0x84FE, self.anisotropy);
        }
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, glow::LINEAR as i32);
        for (axis, past) in [glow::TEXTURE_WRAP_S, glow::TEXTURE_WRAP_T].into_iter().zip(t.past_edge) {
            let mode = match past {
                PastEdge::Repeat => glow::REPEAT,
                PastEdge::Mirror => glow::MIRRORED_REPEAT,
                PastEdge::Stretch => glow::CLAMP_TO_EDGE,
            };
            gl.tex_parameter_i32(glow::TEXTURE_2D, axis, mode as i32);
        }
        gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 4);
        self.textures.insert(t.id, tex);
        self.tex_used.insert(t.id, (self.frame_no, plain_bytes, comp_bytes));
        Some(tex)
    }

    unsafe fn ensure_model(&mut self, gl: &glow::Context, m: &Arc<ModelData>) {
        if self.models.contains_key(&m.id) {
            if self.model_version.get(&m.id) == Some(&m.version) {
                return;
            }
            // an animated model moved: replace its vertices
            for part in self.models.remove(&m.id).unwrap_or_default() {
                gl.delete_vertex_array(part.vao);
                gl.delete_buffer(part.buffers[0]);
                gl.delete_buffer(part.buffers[1]);
            }
        }
        self.model_version.insert(m.id, m.version);
        let mut parts = vec![];
        for s in &m.subs {
            let uploaded = match (&s.skin, &m.skeleton) {
                (Some(skin), Some(_)) => {
                    // bind-pose vertices plus joints and weights: the shader poses them
                    let mut v = Vec::with_capacity(skin.positions.len() * 16);
                    for i in 0..skin.positions.len() {
                        v.extend_from_slice(&skin.positions[i].to_array());
                        v.extend_from_slice(&skin.normals[i].to_array());
                        v.extend_from_slice(&s.vertices[i * 8 + 6..i * 8 + 8]);
                        v.extend(skin.joints[i].map(|j| (j as usize).min(MAX_JOINTS - 1) as f32));
                        let w = skin.weights[i];
                        let total: f32 = w.iter().sum();
                        v.extend(if total > 1e-6 { w.map(|x| x / total) } else { [1.0, 0.0, 0.0, 0.0] });
                    }
                    upload_skinned(gl, &v, &s.indices).map(|r| (r, Some(skin.skin)))
                }
                _ => upload_mesh(gl, &s.vertices, &s.indices).map(|r| (r, None)),
            };
            if let Ok(((vao, buffers, count), skin)) = uploaded {
                parts.push(GpuMesh { vao, buffers, count, skin, material: s.material.clone() });
            }
        }
        self.models.insert(m.id, parts);
    }

    /// Draws the frame. `viewport` = [x, y, width, height] in pixels (already set up by egui).
    /// Draws a frame, timing it on the graphics card (the result arrives a frame later).
    pub fn paint(&mut self, gl: &glow::Context, f: &RenderFrame, viewport: [i32; 4]) {
        unsafe {
            if let (Some(q), true) = (self.gpu_query, self.gpu_pending) {
                if gl.get_query_parameter_u32(q, glow::QUERY_RESULT_AVAILABLE) != 0 {
                    let ns = gl.get_query_parameter_u64(q, glow::QUERY_RESULT);
                    self.gpu_ms = ns as f32 / 1.0e6;
                    self.gpu_pending = false;
                }
            }
            if self.gpu_query.is_none() && !self.gpu_failed {
                match gl.create_query() {
                    Ok(q) => self.gpu_query = Some(q),
                    Err(_) => self.gpu_failed = true,
                }
            }
            let timing = self.gpu_query.filter(|_| !self.gpu_pending);
            if let Some(q) = timing {
                gl.begin_query(glow::TIME_ELAPSED, q);
            }
            self.paint_frame(gl, f, viewport);
            if timing.is_some() {
                gl.end_query(glow::TIME_ELAPSED);
                self.gpu_pending = true;
            }
        }
    }

    fn paint_frame(&mut self, gl: &glow::Context, f: &RenderFrame, viewport: [i32; 4]) {
        let view_proj = f.proj * f.view;
        unsafe {
            // uploads to the GPU whatever has not been uploaded yet
            self.frame_no += 1;
            for item in &f.items {
                if let MeshRef::Model(m) = &item.mesh {
                    self.model_used.insert(m.id, self.frame_no);
                    self.ensure_model(gl, m);
                    for s in &m.subs {
                        use crate::texcomp::Kind;
                        let (m, b) = (&s.material, s.material.blend.as_deref());
                        for t in [&m.texture, &m.finish, &m.glow].into_iter().chain(b.map(|b| &b.texture)).flatten() {
                            self.ensure_texture(gl, t, Kind::Color);
                        }
                        for t in [&m.normal].into_iter().chain(b.map(|b| &b.normal)).flatten() {
                            self.ensure_texture(gl, t, Kind::Normal);
                        }
                    }
                }
                if let Some(t) = &item.texture {
                    self.ensure_texture(gl, t, crate::texcomp::Kind::Color);
                }
            }

            // every few seconds, free models and textures that have not been drawn for a while
            if self.frame_no % 240 == 0 {
                let now = self.frame_no;
                let stale: Vec<u64> =
                    self.model_used.iter().filter(|(_, used)| now - **used > 600).map(|(id, _)| *id).collect();
                for id in stale {
                    self.model_used.remove(&id);
                    self.model_version.remove(&id);
                    for part in self.models.remove(&id).unwrap_or_default() {
                        gl.delete_vertex_array(part.vao);
                        gl.delete_buffer(part.buffers[0]);
                        gl.delete_buffer(part.buffers[1]);
                    }
                }
                let stale_tex: Vec<u64> =
                    self.tex_used.iter().filter(|(_, (used, _, _))| now - *used > 600).map(|(id, _)| *id).collect();
                for id in stale_tex {
                    if let Some((_, plain, comp)) = self.tex_used.remove(&id) {
                        self.tex_bytes.0 = self.tex_bytes.0.saturating_sub(plain);
                        self.tex_bytes.1 = self.tex_bytes.1.saturating_sub(comp);
                        self.tex_bytes.2 = self.tex_bytes.2.saturating_sub(1);
                    }
                    if let Some(tex) = self.textures.remove(&id) {
                        gl.delete_texture(tex);
                    }
                }
            }

            // uniform locations never change for a program: ask the driver once
            let cache = std::cell::RefCell::new(std::mem::take(&mut self.uniforms));
            let loc = |p: glow::Program, name: &str| -> Option<glow::UniformLocation> {
                let mut c = cache.borrow_mut();
                let per = c.entry(p).or_default();
                if let Some(l) = per.get(name) {
                    return l.clone();
                }
                let l = gl.get_uniform_location(p, name);
                per.insert(name.to_string(), l.clone());
                l
            };

            gl.enable(glow::DEPTH_TEST);
            gl.depth_func(glow::LEQUAL);
            gl.depth_mask(true);
            gl.disable(glow::BLEND);
            gl.front_face(glow::CCW);

            // --- shadow pass (texel-snapped to prevent directional shadow swimming) ---
            let mut light_vp = Mat4::IDENTITY;
            let mut has_shadow = false;
            if let (Some((center, radius)), Some((dir, _)), Some(fbo)) = (f.shadow, f.dir_lights.first(), self.shadow_fbo) {
                let light_view = look_to(Vec3::ZERO, *dir, Vec3::Y);
                let texel = (2.0 * radius) / SHADOW_SIZE as f32;
                let mut lc = light_view.transform_point3(center);
                lc.x = (lc.x / texel).floor() * texel;
                lc.y = (lc.y / texel).floor() * texel;
                let snapped_center = light_view.inverse().transform_point3(lc);
                let eye = snapped_center - *dir * radius * 2.0;
                light_vp = ortho(radius, radius, 0.1, radius * 4.0) * look_to(eye, *dir, Vec3::Y);
                let prev = gl.get_parameter_framebuffer(glow::DRAW_FRAMEBUFFER_BINDING);
                gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
                gl.viewport(0, 0, SHADOW_SIZE, SHADOW_SIZE);
                gl.disable(glow::SCISSOR_TEST);
                gl.clear_depth_f32(1.0);
                gl.clear(glow::DEPTH_BUFFER_BIT);
                gl.use_program(Some(self.depth_prog));
                let u_mvp = loc(self.depth_prog, "u_mvp");
                gl.disable(glow::CULL_FACE);
                gl.enable(glow::POLYGON_OFFSET_FILL);
                gl.polygon_offset(2.0, 4.0);
                let d_flag = loc(self.depth_prog, "u_skinned");
                let d_mats = loc(self.depth_prog, "u_joints[0]");
                gl.uniform_1_i32(d_flag.as_ref(), 0);
                for item in f.items.iter().filter(|i| i.cast_shadow && i.in_shadow) {
                    gl.uniform_matrix_4_f32_slice(u_mvp.as_ref(), false, &(light_vp * item.model).to_cols_array());
                    match &item.mesh {
                        MeshRef::Shape(s) => {
                            if let Some(m) = self.shapes.get(s) {
                                gl.bind_vertex_array(Some(m.vao));
                                gl.draw_elements(glow::TRIANGLES, m.count, glow::UNSIGNED_INT, 0);
                            }
                        }
                        MeshRef::Model(model) => {
                            for m in self.models.get(&model.id).into_iter().flatten() {
                                bind_skin(gl, &d_flag, &d_mats, m, &item.joints);
                                gl.bind_vertex_array(Some(m.vao));
                                gl.draw_elements(glow::TRIANGLES, m.count, glow::UNSIGNED_INT, 0);
                            }
                            gl.uniform_1_i32(d_flag.as_ref(), 0);
                        }
                    }
                }
                gl.disable(glow::POLYGON_OFFSET_FILL);
                gl.bind_framebuffer(glow::FRAMEBUFFER, prev);
                gl.viewport(viewport[0], viewport[1], viewport[2], viewport[3]);
                gl.enable(glow::SCISSOR_TEST);
                has_shadow = true;
            }

            // --- shadows of local lights: the nearest ones that cast shadows share a 4 x 4 atlas.
            // A spotlight takes one tile; a point light takes six, one per face of a cube.
            let mut tile_vps: Vec<Mat4> = vec![];
            let mut tile_of = [-1i32; MAX_POINT];
            if let Some(fbo) = self.spot_fbo {
                let mut casters: Vec<usize> = f.locals.iter().enumerate().filter(|(_, l)| l.shadow).map(|(i, _)| i).collect();
                casters.sort_by(|a, b| f.locals[*a].pos.distance(f.cam_pos).total_cmp(&f.locals[*b].pos.distance(f.cam_pos)));
                let mut jobs: Vec<(usize, Vec<Mat4>)> = vec![];
                let mut used = 0;
                for li in casters {
                    let l = &f.locals[li];
                    let views: Vec<Mat4> = if l.cos_outer > -1.5 {
                        let angle = l.cos_outer.clamp(-1.0, 1.0).acos() * 2.0 + 0.1;
                        let up = if l.dir.y.abs() > 0.95 { Vec3::X } else { Vec3::Y };
                        vec![crate::viewport::perspective(angle.min(3.0), 1.0, 0.1, l.range.max(0.5)) * look_to(l.pos, l.dir, up)]
                    } else {
                        let proj = crate::viewport::perspective(96f32.to_radians(), 1.0, 0.08, l.range.max(0.5));
                        [(Vec3::X, Vec3::Y), (Vec3::NEG_X, Vec3::Y), (Vec3::Y, Vec3::Z), (Vec3::NEG_Y, Vec3::Z), (Vec3::Z, Vec3::Y), (Vec3::NEG_Z, Vec3::Y)]
                            .into_iter()
                            .map(|(d, up)| proj * look_to(l.pos, d, up))
                            .collect()
                    };
                    if used + views.len() > SHADOW_TILES {
                        continue;
                    }
                    tile_of[li] = used as i32;
                    used += views.len();
                    jobs.push((li, views));
                }
                if !jobs.is_empty() {
                    let prev = gl.get_parameter_framebuffer(glow::DRAW_FRAMEBUFFER_BINDING);
                    gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
                    // the panel's own clip rectangle, put back afterwards
                    let mut panel_scissor = [0i32; 4];
                    gl.get_parameter_i32_slice(glow::SCISSOR_BOX, &mut panel_scissor);
                    gl.enable(glow::SCISSOR_TEST);
                    gl.clear_depth_f32(1.0);
                    gl.use_program(Some(self.depth_prog));
                    let last_views = std::mem::take(&mut self.spot_views);
                    let frame_no = self.frame_no;
                    let u_mvp = loc(self.depth_prog, "u_mvp");
                    let d_flag = loc(self.depth_prog, "u_skinned");
                    let d_mats = loc(self.depth_prog, "u_joints[0]");
                    gl.disable(glow::CULL_FACE);
                    gl.enable(glow::POLYGON_OFFSET_FILL);
                    gl.polygon_offset(2.0, 4.0);
                    let tile = SPOT_ATLAS / 4;
                    for (li, views) in jobs {
                        let l = &f.locals[li];
                        for vp in views {
                            let t = tile_vps.len() as i32;
                            // the same view as last frame: half of these tiles wait a frame
                            let same = last_views.get(t as usize).map(|old| old.abs_diff_eq(vp, 1e-4)).unwrap_or(false);
                            if same && (t as u64 + frame_no) % 2 == 1 {
                                tile_vps.push(vp);
                                continue;
                            }
                            gl.viewport((t % 4) * tile, (t / 4) * tile, tile, tile);
                            gl.scissor((t % 4) * tile, (t / 4) * tile, tile, tile);
                            gl.clear(glow::DEPTH_BUFFER_BIT);
                            for item in f.items.iter().filter(|i| i.cast_shadow && i.center.distance_squared(l.pos) < (l.range + i.radius) * (l.range + i.radius)) {
                                gl.uniform_matrix_4_f32_slice(u_mvp.as_ref(), false, &(vp * item.model).to_cols_array());
                                let parts: &[GpuMesh] = match &item.mesh {
                                    MeshRef::Shape(s) => self.shapes.get(s).map(std::slice::from_ref).unwrap_or(&[]),
                                    MeshRef::Model(m) => self.models.get(&m.id).map(|v| v.as_slice()).unwrap_or(&[]),
                                };
                                for m in parts {
                                    bind_skin(gl, &d_flag, &d_mats, m, &item.joints);
                                    gl.bind_vertex_array(Some(m.vao));
                                    gl.draw_elements(glow::TRIANGLES, m.count, glow::UNSIGNED_INT, 0);
                                }
                            }
                            gl.uniform_1_i32(d_flag.as_ref(), 0);
                            tile_vps.push(vp);
                        }
                    }
                    self.spot_views = tile_vps.clone();
                    gl.scissor(panel_scissor[0], panel_scissor[1], panel_scissor[2], panel_scissor[3]);
                    gl.disable(glow::POLYGON_OFFSET_FILL);
                    gl.bind_framebuffer(glow::FRAMEBUFFER, prev);
                    gl.viewport(viewport[0], viewport[1], viewport[2], viewport[3]);
                    gl.enable(glow::SCISSOR_TEST);
                }
            }

            // --- post-processing: draw into an off-screen image first ---
            // the 3D picture may be drawn smaller than the panel and stretched by the last pass:
            // on very dense screens that costs little sharpness and saves most of the work
            let scale = f.render_scale.clamp(0.25, 1.0);
            let use_post = f.bloom > 0.0 || f.ssao > 0.0 || f.reflections > 0.0 || f.indirect > 0.0 || scale < 0.999;
            let frame_no = self.frame_no;
            let (vw, vh) = (((viewport[2] as f32 * scale).round() as i32).max(1), ((viewport[3] as f32 * scale).round() as i32).max(1));
            let screen_fbo = gl.get_parameter_framebuffer(glow::DRAW_FRAMEBUFFER_BINDING);
            let target = match (&mut self.post, use_post) {
                (Some(post), true) => post.targets(gl, vw, vh, frame_no),
                _ => None,
            };
            if let (Some(post), Some(ti)) = (&self.post, target) {
                let t = &post.targets[ti];
                gl.bind_framebuffer(glow::FRAMEBUFFER, Some(t.msaa_fbo.unwrap_or(t.scene_fbo)));
                gl.viewport(0, 0, vw, vh);
                gl.disable(glow::SCISSOR_TEST);
                gl.clear_color(0.0, 0.0, 0.0, 0.0);
                gl.clear(glow::COLOR_BUFFER_BIT);
            }
            let post_on = target.is_some();

            gl.clear_depth_f32(1.0);
            gl.clear(glow::DEPTH_BUFFER_BIT);
            gl.disable(glow::CULL_FACE);

            // --- sky ---
            gl.use_program(Some(self.sky_prog));
            gl.uniform_matrix_4_f32_slice(
                loc(self.sky_prog, "u_inv_view_proj").as_ref(),
                false,
                &view_proj.inverse().to_cols_array(),
            );
            gl.uniform_3_f32_slice(loc(self.sky_prog, "u_top").as_ref(), &f.sky_top);
            gl.uniform_3_f32_slice(loc(self.sky_prog, "u_horizon").as_ref(), &f.sky_horizon);
            gl.uniform_1_i32(loc(self.sky_prog, "u_post").as_ref(), post_on as i32);
            gl.depth_mask(false);
            gl.bind_vertex_array(Some(self.empty_vao));
            gl.draw_arrays(glow::TRIANGLES, 0, 3);
            gl.depth_mask(true);

            // --- meshes ---
            let p = self.mesh_prog;
            gl.use_program(Some(p));
            gl.uniform_matrix_4_f32_slice(loc(p, "u_view_proj").as_ref(), false, &view_proj.to_cols_array());
            gl.uniform_3_f32_slice(loc(p, "u_cam").as_ref(), &f.cam_pos.to_array());
            gl.uniform_3_f32_slice(loc(p, "u_ambient").as_ref(), &f.ambient);
            gl.uniform_1_f32(loc(p, "u_fog").as_ref(), f.fog.clamp(0.0, 1.0));
            gl.uniform_1_f32(loc(p, "u_relief").as_ref(), f.relief.clamp(0.0, 4.0));
            // with post-processing the screen-space pass bounces the light; the shader's own soft
            // fill from nearby lamps stays only as a faint base
            let fill = if post_on { 0.3 } else { 1.0 };
            gl.uniform_1_f32(loc(p, "u_indirect").as_ref(), f.indirect.clamp(0.0, 3.0) * fill);
            gl.uniform_3_f32_slice(loc(p, "u_sky_top").as_ref(), &f.sky_top);
            gl.uniform_1_i32(loc(p, "u_post").as_ref(), post_on as i32);
            // Batch-upload light and shadow uniform arrays in one GL call per array (zero format! allocations).
            let mut pshadow = [-1i32; MAX_POINT];
            for i in 0..f.locals.len().min(MAX_POINT) {
                pshadow[i] = tile_of[i];
            }
            gl.uniform_1_i32_slice(loc(p, "u_pshadow[0]").as_ref(), &pshadow);
            if !tile_vps.is_empty() {
                let mut vp_buf = [0.0f32; SHADOW_TILES * 16];
                let count = tile_vps.len().min(SHADOW_TILES);
                for (i, vp) in tile_vps.iter().take(count).enumerate() {
                    vp_buf[i * 16..(i + 1) * 16].copy_from_slice(&vp.to_cols_array());
                }
                gl.uniform_matrix_4_f32_slice(loc(p, "u_spot_vp[0]").as_ref(), false, &vp_buf[..count * 16]);
            }
            gl.uniform_1_i32(loc(p, "u_spot_shadow").as_ref(), 2);
            gl.active_texture(glow::TEXTURE2);
            gl.bind_texture(glow::TEXTURE_2D, self.spot_tex.or(self.shadow_tex));
            gl.uniform_3_f32_slice(loc(p, "u_fog_color").as_ref(), &f.sky_horizon);
            let ndir = f.dir_lights.len().min(MAX_DIR);
            gl.uniform_1_i32(loc(p, "u_ndir").as_ref(), ndir as i32);
            if ndir > 0 {
                let mut ldir = [0.0f32; MAX_DIR * 3];
                let mut lcol = [0.0f32; MAX_DIR * 3];
                for (i, (dir, color)) in f.dir_lights.iter().take(ndir).enumerate() {
                    ldir[i * 3..(i + 1) * 3].copy_from_slice(&dir.to_array());
                    lcol[i * 3..(i + 1) * 3].copy_from_slice(color);
                }
                gl.uniform_3_f32_slice(loc(p, "u_ldir[0]").as_ref(), &ldir[..ndir * 3]);
                gl.uniform_3_f32_slice(loc(p, "u_ldir_color[0]").as_ref(), &lcol[..ndir * 3]);
            }
            let npts = f.locals.len().min(MAX_POINT);
            gl.uniform_1_i32(loc(p, "u_npoints").as_ref(), npts as i32);
            if npts > 0 {
                let mut ppos = [0.0f32; MAX_POINT * 3];
                let mut pcol = [0.0f32; MAX_POINT * 3];
                let mut prng = [0.0f32; MAX_POINT];
                let mut pdir = [0.0f32; MAX_POINT * 3];
                let mut pcone = [0.0f32; MAX_POINT];
                for (i, l) in f.locals.iter().take(npts).enumerate() {
                    ppos[i * 3..(i + 1) * 3].copy_from_slice(&l.pos.to_array());
                    pcol[i * 3..(i + 1) * 3].copy_from_slice(&l.color);
                    prng[i] = l.range;
                    pdir[i * 3..(i + 1) * 3].copy_from_slice(&l.dir.to_array());
                    pcone[i] = l.cos_outer;
                }
                gl.uniform_3_f32_slice(loc(p, "u_ppos[0]").as_ref(), &ppos[..npts * 3]);
                gl.uniform_3_f32_slice(loc(p, "u_pcolor[0]").as_ref(), &pcol[..npts * 3]);
                gl.uniform_1_f32_slice(loc(p, "u_prange[0]").as_ref(), &prng[..npts]);
                gl.uniform_3_f32_slice(loc(p, "u_pdir[0]").as_ref(), &pdir[..npts * 3]);
                gl.uniform_1_f32_slice(loc(p, "u_pcone[0]").as_ref(), &pcone[..npts]);
            }
            gl.uniform_1_i32(loc(p, "u_tex").as_ref(), 0);
            gl.uniform_1_i32(loc(p, "u_shadow").as_ref(), 1);
            gl.uniform_1_i32(loc(p, "u_has_shadow").as_ref(), has_shadow as i32);
            gl.uniform_matrix_4_f32_slice(loc(p, "u_light_vp").as_ref(), false, &light_vp.to_cols_array());
            // unit 1 always needs a valid depth texture
            gl.active_texture(glow::TEXTURE1);
            gl.bind_texture(glow::TEXTURE_2D, self.shadow_tex);
            gl.active_texture(glow::TEXTURE0);

            let u_model = loc(p, "u_model");
            let u_normal = loc(p, "u_normal_mat");
            let u_color = loc(p, "u_color");
            let u_shine = loc(p, "u_shine");
            let u_mode = loc(p, "u_mode");
            let u_outline = loc(p, "u_outline");
            let u_has_tex = loc(p, "u_has_tex");
            let u_has_normal = loc(p, "u_has_normal");
            let u_rough = loc(p, "u_rough");
            let u_metal = loc(p, "u_metal");
            gl.uniform_1_i32(loc(p, "u_normal_tex").as_ref(), 4);
            gl.uniform_1_i32(loc(p, "u_finish").as_ref(), 7);
            gl.uniform_1_i32(loc(p, "u_glow").as_ref(), 8);
            let u_has_finish = loc(p, "u_has_finish");
            let u_has_glow = loc(p, "u_has_glow");
            let u_normal_scale = loc(p, "u_normal_scale");
            gl.uniform_1_i32(loc(p, "u_tex2").as_ref(), 5);
            gl.uniform_1_i32(loc(p, "u_normal_tex2").as_ref(), 6);
            let u_blend = loc(p, "u_blend");
            let u_has_normal2 = loc(p, "u_has_normal2");
            let u_blend_steep = loc(p, "u_blend_steep");
            let u_blend_scale = loc(p, "u_blend_scale");
            gl.uniform_1_i32(u_blend.as_ref(), 0);
            if self.white_tex.is_none() {
                if let Ok(t) = gl.create_texture() {
                    gl.bind_texture(glow::TEXTURE_2D, Some(t));
                    gl.tex_image_2d(
                        glow::TEXTURE_2D,
                        0,
                        glow::RGBA8 as i32,
                        1,
                        1,
                        0,
                        glow::RGBA,
                        glow::UNSIGNED_BYTE,
                        glow::PixelUnpackData::Slice(Some(&[255, 255, 255, 255])),
                    );
                    gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::NEAREST as i32);
                    gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, glow::NEAREST as i32);
                    self.white_tex = Some(t);
                }
            }
            let white = self.white_tex;

            let u_flag = loc(p, "u_skinned");
            let u_mats = loc(p, "u_joints[0]");
            // opaque parts first (front-to-back for early-Z); then see-through ones, far to near
            let mut order: Vec<&DrawItem> = f.items.iter().filter(|i| i.in_view).collect();
            order.sort_by(|a, b| a.center.distance_squared(f.cam_pos).total_cmp(&b.center.distance_squared(f.cam_pos)));
            let u_emissive = loc(p, "u_emissive");
            let u_opacity = loc(p, "u_opacity");
            let u_lmask = loc(p, "u_lmask");
            let mut has_transparent = false;
            for pass in 0..2 {
            if pass == 1 {
                if !has_transparent {
                    break;
                }
                order.reverse();
                gl.enable(glow::BLEND);
                gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
                gl.depth_mask(false);
                gl.color_mask(true, true, true, false);
            }
            for item in order.iter().copied() {
                let parts: &[GpuMesh] = match &item.mesh {
                    MeshRef::Shape(s) => self.shapes.get(s).map(std::slice::from_ref).unwrap_or(&[]),
                    MeshRef::Model(m) => self.models.get(&m.id).map(|v| v.as_slice()).unwrap_or(&[]),
                };
                if pass == 0 {
                    if !has_transparent && parts.iter().any(|m| m.material.opacity < 0.999) {
                        has_transparent = true;
                    }
                    if !item.selected && !parts.iter().any(|m| m.material.opacity >= 0.999) {
                        continue;
                    }
                } else if !parts.iter().any(|m| m.material.opacity < 0.999) {
                    continue;
                }
                gl.uniform_matrix_4_f32_slice(u_model.as_ref(), false, &item.model.to_cols_array());
                // only the lamps whose light can reach this object are shaded for it
                let mut mask = 0i32;
                for (i, l) in f.locals.iter().enumerate().take(16) {
                    // (the soft fill around a lamp goes a little farther than its light: see `soft`)
                    let max_r = l.range * 1.4 + item.radius;
                    if item.center.distance_squared(l.pos) < max_r * max_r {
                        mask |= 1 << i;
                    }
                }
                gl.uniform_1_i32(u_lmask.as_ref(), mask);
                let m3 = Mat3::from_mat4(item.model);
                let nm = if m3.determinant().abs() > 1e-18 { m3.inverse().transpose() } else { Mat3::IDENTITY };
                gl.uniform_matrix_3_f32_slice(u_normal.as_ref(), false, &nm.to_cols_array());
                // negative scale flips face winding
                let flipped = item.model.determinant() < 0.0;
                // imported models do not always have consistently oriented faces
                let two_sided = matches!(item.mesh, MeshRef::Shape(Shape::Plane) | MeshRef::Model(_));
                if item.selected && pass == 0 {
                    // orange outline: slightly larger inverted hull
                    gl.enable(glow::CULL_FACE);
                    gl.cull_face(if flipped { glow::BACK } else { glow::FRONT });
                    gl.uniform_1_i32(u_mode.as_ref(), 2);
                    gl.uniform_1_f32(u_outline.as_ref(), 0.005);
                    gl.uniform_3_f32(u_color.as_ref(), 1.0, 0.55, 0.05);
                    gl.depth_mask(false);
                    for m in parts {
                        bind_skin(gl, &u_flag, &u_mats, m, &item.joints);
                        gl.bind_vertex_array(Some(m.vao));
                        gl.draw_elements(glow::TRIANGLES, m.count, glow::UNSIGNED_INT, 0);
                    }
                    gl.depth_mask(true);
                }

                if two_sided {
                    gl.disable(glow::CULL_FACE);
                } else {
                    gl.enable(glow::CULL_FACE);
                    gl.cull_face(if flipped { glow::FRONT } else { glow::BACK });
                }
                gl.uniform_1_f32(u_outline.as_ref(), 0.0);
                gl.uniform_1_f32(u_shine.as_ref(), item.shininess.clamp(0.0, 1.0));
                for part in parts {
                    let m = &part.material;
                    if (m.opacity < 0.999) != (pass == 1) {
                        continue;
                    }
                    gl.uniform_1_i32(u_mode.as_ref(), (item.unlit || m.unlit) as i32);
                    gl.uniform_3_f32_slice(u_emissive.as_ref(), &m.emissive);
                    gl.uniform_1_f32(u_opacity.as_ref(), m.opacity);
                    let c = [item.color[0] * m.color[0], item.color[1] * m.color[1], item.color[2] * m.color[2]];
                    gl.uniform_3_f32_slice(u_color.as_ref(), &c);
                    gl.uniform_1_f32(u_rough.as_ref(), m.rough);
                    gl.uniform_1_f32(u_metal.as_ref(), m.metal);
                    gl.uniform_1_f32(u_normal_scale.as_ref(), m.normal_scale);
                    // the texture chosen in the Inspector takes priority over the model's
                    let maps = [
                        (0, &u_has_tex, item.texture.as_ref().or(m.texture.as_ref())),
                        (4, &u_has_normal, m.normal.as_ref()),
                        (7, &u_has_finish, m.finish.as_ref()),
                        (8, &u_has_glow, m.glow.as_ref()),
                    ];
                    for (unit, flag, map) in maps {
                        let tex = map.and_then(|t| self.textures.get(&t.id).copied());
                        gl.uniform_1_i32(flag.as_ref(), tex.is_some() as i32);
                        gl.active_texture(glow::TEXTURE0 + unit);
                        gl.bind_texture(glow::TEXTURE_2D, tex.or(white));
                    }
                    let second = m.blend.as_ref().and_then(|b| b.texture.as_ref().and_then(|t| self.textures.get(&t.id).copied()).map(|t| (b, t)));
                    gl.uniform_1_i32(u_blend.as_ref(), second.is_some() as i32);
                    if let Some((b, t)) = second {
                        let n2 = b.normal.as_ref().and_then(|t| self.textures.get(&t.id).copied());
                        gl.active_texture(glow::TEXTURE5);
                        gl.bind_texture(glow::TEXTURE_2D, Some(t));
                        gl.active_texture(glow::TEXTURE6);
                        gl.bind_texture(glow::TEXTURE_2D, n2.or(white));
                        gl.uniform_1_i32(u_has_normal2.as_ref(), n2.is_some() as i32);
                        gl.uniform_1_f32(u_blend_steep.as_ref(), b.steep);
                        gl.uniform_1_f32(u_blend_scale.as_ref(), b.uv_scale);
                    }
                    gl.active_texture(glow::TEXTURE0);
                    bind_skin(gl, &u_flag, &u_mats, part, &item.joints);
                    gl.bind_vertex_array(Some(part.vao));
                    gl.draw_elements(glow::TRIANGLES, part.count, glow::UNSIGNED_INT, 0);
                }
            }
            }
            gl.disable(glow::BLEND);
            gl.depth_mask(true);
            gl.color_mask(true, true, true, true);
            gl.uniform_1_f32(u_opacity.as_ref(), 1.0);
            gl.uniform_3_f32(u_emissive.as_ref(), 0.0, 0.0, 0.0);
            gl.disable(glow::CULL_FACE);

            // --- particles: soft sprites facing the camera, smoke behind glow ---
            if !f.particles.is_empty() {
                let inv = f.view.inverse();
                let (right, up) = (inv.x_axis.truncate(), inv.y_axis.truncate());
                let mut order: Vec<&crate::fx::Sprite> = f.particles.iter().collect();
                // covering particles far to near; glowing ones need no order
                order.sort_by(|a, b| (a.glow as u8).cmp(&(b.glow as u8)).then(b.pos.distance_squared(f.cam_pos).total_cmp(&a.pos.distance_squared(f.cam_pos))));
                let split = order.iter().position(|p| p.glow).unwrap_or(order.len());
                let fwd = -inv.z_axis.truncate();
                let mut verts: Vec<f32> = Vec::with_capacity(order.len() * 60);
                for sp in &order {
                    // stretched along the motion as seen on screen, or turned by its angle
                    let along = sp.vel - fwd * sp.vel.dot(fwd);
                    let (r, u) = if along.length() > 0.001 {
                        let dir = along.normalize();
                        let side = fwd.cross(dir).normalize_or_zero();
                        (dir * (sp.size + along.length()), side * sp.size)
                    } else if sp.angle != 0.0 {
                        let (s, c) = sp.angle.sin_cos();
                        ((right * c + up * s) * sp.size, (up * c - right * s) * sp.size)
                    } else {
                        (right * sp.size, up * sp.size)
                    };
                    let corners = [(sp.pos - r - u, 0.0, 0.0), (sp.pos + r - u, 1.0, 0.0), (sp.pos + r + u, 1.0, 1.0), (sp.pos - r + u, 0.0, 1.0)];
                    // the shape, and a stable per-particle seed so smoke/flames do not strobe on reorder
                    let shape = sp.shape as f32 + (sp.seed % 61) as f32 * 8.0;
                    let c = sp.color;
                    for k in [0, 1, 2, 0, 2, 3] {
                        let (p, s, t) = corners[k];
                        verts.extend_from_slice(&[p.x, p.y, p.z, c[0], c[1], c[2], c[3], s, t, shape]);
                    }
                }
                gl.use_program(Some(self.fx_prog));
                gl.uniform_matrix_4_f32_slice(loc(self.fx_prog, "u_view_proj").as_ref(), false, &view_proj.to_cols_array());
                gl.uniform_1_i32(loc(self.fx_prog, "u_post").as_ref(), post_on as i32);
                // light on smoke: the ambient plus some of the sun
                let sun = f.dir_lights.first().map(|l| l.1).unwrap_or([0.0; 3]);
                let lit = [0, 1, 2].map(|i| (f.ambient[i] * 1.6 + sun[i] * 0.5).clamp(0.25, 1.6));
                gl.uniform_3_f32(loc(self.fx_prog, "u_light").as_ref(), lit[0], lit[1], lit[2]);
                gl.bind_vertex_array(Some(self.fx_vao));
                gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.fx_vbo));
                gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, bytes(&verts), glow::STREAM_DRAW);
                gl.enable(glow::BLEND);
                gl.depth_mask(false);
                // the alpha channel of the off-screen image holds reflectivity: leave it alone
                gl.color_mask(true, true, true, false);
                gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
                gl.uniform_1_i32(loc(self.fx_prog, "u_glow").as_ref(), 0);
                gl.draw_arrays(glow::TRIANGLES, 0, (split * 6) as i32);
                gl.blend_func(glow::ONE, glow::ONE);
                gl.uniform_1_i32(loc(self.fx_prog, "u_glow").as_ref(), 1);
                gl.draw_arrays(glow::TRIANGLES, (split * 6) as i32, ((order.len() - split) * 6) as i32);
                gl.color_mask(true, true, true, true);
                gl.depth_mask(true);
                gl.disable(glow::BLEND);
                gl.use_program(Some(p));
            }

            gl.bind_texture(glow::TEXTURE_2D, None);
            gl.active_texture(glow::TEXTURE1);
            gl.bind_texture(glow::TEXTURE_2D, None);
            gl.active_texture(glow::TEXTURE2);
            gl.bind_texture(glow::TEXTURE_2D, None);
            for unit in [8, 7, 6, 5, 4, 0] {
                gl.active_texture(glow::TEXTURE0 + unit);
                gl.bind_texture(glow::TEXTURE_2D, None);
            }

            // --- post-processing: occlusion, bloom, reflections, tone curve ---
            if let (Some(post), Some(ti)) = (&self.post, target) {
                let t = &post.targets[ti];
                if let Some(ms) = t.msaa_fbo {
                    gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(ms));
                    gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(t.scene_fbo));
                    gl.blit_framebuffer(0, 0, vw, vh, 0, 0, vw, vh, glow::COLOR_BUFFER_BIT, glow::NEAREST);
                    gl.blit_framebuffer(0, 0, vw, vh, 0, 0, vw, vh, glow::DEPTH_BUFFER_BIT, glow::NEAREST);
                }
                gl.disable(glow::DEPTH_TEST);
                gl.bind_vertex_array(Some(self.empty_vao));
                let texel = [1.0 / vw as f32, 1.0 / vh as f32];
                let inv_proj = f.proj.inverse();
                let bind = |unit: u32, tex: glow::Texture| {
                    gl.active_texture(glow::TEXTURE0 + unit);
                    gl.bind_texture(glow::TEXTURE_2D, Some(tex));
                };
                // ambient occlusion and bounced light
                if f.ssao > 0.0 || f.indirect > 0.0 {
                    // at half size: both are soft, and the last pass smooths them
                    gl.bind_framebuffer(glow::FRAMEBUFFER, Some(t.ao_fbo));
                    gl.viewport(0, 0, (vw / 2).max(1), (vh / 2).max(1));
                    let q = post.ao_prog;
                    gl.use_program(Some(q));
                    bind(0, t.depth);
                    bind(1, t.color);
                    gl.uniform_1_i32(loc(q, "u_depth").as_ref(), 0);
                    gl.uniform_1_i32(loc(q, "u_color").as_ref(), 1);
                    gl.uniform_1_f32(loc(q, "u_gi").as_ref(), f.indirect.clamp(0.0, 3.0));
                    gl.uniform_matrix_4_f32_slice(loc(q, "u_inv_proj").as_ref(), false, &inv_proj.to_cols_array());
                    gl.uniform_matrix_4_f32_slice(loc(q, "u_proj").as_ref(), false, &f.proj.to_cols_array());
                    gl.uniform_2_f32_slice(loc(q, "u_texel").as_ref(), &texel);
                    gl.uniform_1_f32(loc(q, "u_radius").as_ref(), 0.7);
                    gl.draw_arrays(glow::TRIANGLES, 0, 3);
                }
                // bloom: bright parts at half size, blurred twice each way
                let (bw, bh) = ((vw / 2).max(1), (vh / 2).max(1));
                gl.bind_framebuffer(glow::FRAMEBUFFER, Some(t.bloom_fbo[0]));
                gl.viewport(0, 0, bw, bh);
                if f.bloom > 0.0 {
                    let q = post.bright_prog;
                    gl.use_program(Some(q));
                    bind(0, t.color);
                    gl.uniform_1_i32(loc(q, "u_src").as_ref(), 0);
                    gl.uniform_2_f32_slice(loc(q, "u_texel").as_ref(), &texel);
                    gl.draw_arrays(glow::TRIANGLES, 0, 3);
                    let q = post.blur_prog;
                    gl.use_program(Some(q));
                    gl.uniform_1_i32(loc(q, "u_src").as_ref(), 0);
                    for pass in 0..4 {
                        let (from, to) = (pass % 2, 1 - pass % 2);
                        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(t.bloom_fbo[to]));
                        bind(0, t.bloom[from]);
                        let spread = 1.0 + (pass / 2) as f32 * 1.5;
                        let step = if pass % 2 == 0 { [spread / bw as f32, 0.0] } else { [0.0, spread / bh as f32] };
                        gl.uniform_2_f32_slice(loc(q, "u_step").as_ref(), &step);
                        gl.draw_arrays(glow::TRIANGLES, 0, 3);
                    }
                } else {
                    gl.clear_color(0.0, 0.0, 0.0, 0.0);
                    gl.clear(glow::COLOR_BUFFER_BIT);
                }
                // composite into the panel, writing depth so the editor's lines are hidden properly
                gl.bind_framebuffer(glow::FRAMEBUFFER, screen_fbo);
                gl.viewport(viewport[0], viewport[1], viewport[2], viewport[3]);
                gl.enable(glow::SCISSOR_TEST);
                gl.enable(glow::DEPTH_TEST);
                gl.depth_func(glow::ALWAYS);
                gl.depth_mask(true);
                let q = post.composite_prog;
                gl.use_program(Some(q));
                bind(0, t.color);
                bind(1, t.depth);
                bind(2, t.ao);
                bind(3, t.bloom[0]);
                for (name, unit) in [("u_color", 0), ("u_depth", 1), ("u_ao", 2), ("u_bloom", 3)] {
                    gl.uniform_1_i32(loc(q, name).as_ref(), unit);
                }
                gl.uniform_matrix_4_f32_slice(loc(q, "u_inv_proj").as_ref(), false, &inv_proj.to_cols_array());
                gl.uniform_matrix_4_f32_slice(loc(q, "u_proj").as_ref(), false, &f.proj.to_cols_array());
                gl.uniform_2_f32_slice(loc(q, "u_texel").as_ref(), &texel);
                gl.uniform_1_f32(loc(q, "u_ssao").as_ref(), f.ssao);
                gl.uniform_1_f32(loc(q, "u_bloom_amount").as_ref(), f.bloom);
                gl.uniform_1_f32(loc(q, "u_ssr").as_ref(), f.reflections);
                gl.uniform_1_f32(loc(q, "u_gi").as_ref(), f.indirect.clamp(0.0, 3.0));
                // enlarging a smaller picture: sharp filter, and sharpening that grows with the stretch
                let upscale = if scale < 0.999 && std::env::var("CRYO_SHARP").as_deref() != Ok("0") { (0.25 + (1.0 - scale) * 0.6).min(0.55) } else { 0.0 };
                gl.uniform_1_f32(loc(q, "u_upscale").as_ref(), upscale);
                gl.draw_arrays(glow::TRIANGLES, 0, 3);
                gl.depth_func(glow::LEQUAL);
                for unit in (0..4).rev() {
                    gl.active_texture(glow::TEXTURE0 + unit);
                    gl.bind_texture(glow::TEXTURE_2D, None);
                }
            }

            // --- lines (grid, camera gizmos, colliders) ---
            if !f.lines.is_empty() {
                gl.enable(glow::BLEND);
                gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
                gl.depth_mask(false);
                gl.use_program(Some(self.line_prog));
                gl.uniform_matrix_4_f32_slice(
                    loc(self.line_prog, "u_view_proj").as_ref(),
                    false,
                    &view_proj.to_cols_array(),
                );
                gl.bind_vertex_array(Some(self.line_vao));
                gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.line_vbo));
                gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, bytes(&f.lines), glow::DYNAMIC_DRAW);
                gl.draw_arrays(glow::LINES, 0, (f.lines.len() / 7) as i32);
                gl.depth_mask(true);
            }

            gl.bind_vertex_array(None);
            gl.use_program(None);
            gl.disable(glow::DEPTH_TEST);
            self.uniforms = cache.into_inner();
        }
    }
}

// ---------------------------------------------------------------------------
// Primitive mesh generation (position + normal + uv, u32 indices)
// ---------------------------------------------------------------------------

struct Builder {
    v: Vec<f32>,
    i: Vec<u32>,
}

impl Builder {
    fn vert(&mut self, p: Vec3, n: Vec3, u: f32, v: f32) -> u32 {
        self.v.extend_from_slice(&[p.x, p.y, p.z, n.x, n.y, n.z, u, v]);
        (self.v.len() / 8 - 1) as u32
    }
    /// Triangle whose winding is fixed automatically to face along the normal.
    fn tri(&mut self, a: u32, b: u32, c: u32) {
        let p = |i: u32| {
            let k = i as usize * 8;
            (
                Vec3::new(self.v[k], self.v[k + 1], self.v[k + 2]),
                Vec3::new(self.v[k + 3], self.v[k + 4], self.v[k + 5]),
            )
        };
        let (pa, na) = p(a);
        let (pb, nb) = p(b);
        let (pc, nc) = p(c);
        let face = (pb - pa).cross(pc - pa);
        if face.dot(na + nb + nc) >= 0.0 {
            self.i.extend_from_slice(&[a, b, c]);
        } else {
            self.i.extend_from_slice(&[a, c, b]);
        }
    }
    fn quad(&mut self, a: u32, b: u32, c: u32, d: u32) {
        self.tri(a, b, c);
        self.tri(a, c, d);
    }
}

const SEG: usize = 32;

fn ring(i: usize) -> (f32, f32) {
    let a = i as f32 / SEG as f32 * std::f32::consts::TAU;
    (a.cos(), a.sin())
}

fn build_mesh(shape: Shape) -> (Vec<f32>, Vec<u32>) {
    let mut b = Builder { v: vec![], i: vec![] };
    match shape {
        Shape::Cube => {
            for n in [Vec3::X, Vec3::NEG_X, Vec3::Y, Vec3::NEG_Y, Vec3::Z, Vec3::NEG_Z] {
                let u = if n.y.abs() > 0.5 { Vec3::X } else { Vec3::Y };
                let w = n.cross(u);
                let c = n * 0.5;
                let q = [
                    b.vert(c - u * 0.5 - w * 0.5, n, 0.0, 1.0),
                    b.vert(c + u * 0.5 - w * 0.5, n, 0.0, 0.0),
                    b.vert(c + u * 0.5 + w * 0.5, n, 1.0, 0.0),
                    b.vert(c - u * 0.5 + w * 0.5, n, 1.0, 1.0),
                ];
                b.quad(q[0], q[1], q[2], q[3]);
            }
        }
        Shape::Plane => {
            let q = [
                b.vert(Vec3::new(-0.5, 0.0, -0.5), Vec3::Y, 0.0, 0.0),
                b.vert(Vec3::new(0.5, 0.0, -0.5), Vec3::Y, 1.0, 0.0),
                b.vert(Vec3::new(0.5, 0.0, 0.5), Vec3::Y, 1.0, 1.0),
                b.vert(Vec3::new(-0.5, 0.0, 0.5), Vec3::Y, 0.0, 1.0),
            ];
            b.quad(q[0], q[1], q[2], q[3]);
        }
        Shape::Sphere => sphere_part(&mut b, 0.0, true, true),
        Shape::Capsule => {
            sphere_part(&mut b, 0.5, true, false);
            sphere_part(&mut b, -0.5, false, true);
            side(&mut b, 0.5, 0.5, -0.5, 0.5);
        }
        Shape::Cylinder => {
            side(&mut b, 0.5, 0.5, -0.5, 0.5);
            cap(&mut b, 0.5, Vec3::Y);
            cap(&mut b, -0.5, Vec3::NEG_Y);
        }
        Shape::Cone => {
            side(&mut b, 0.5, 0.0, -0.5, 0.5);
            cap(&mut b, -0.5, Vec3::NEG_Y);
        }
    }
    (b.v, b.i)
}

/// Sphere of radius 0.5 (or only the top/bottom hemisphere), offset in Y.
fn sphere_part(b: &mut Builder, y_off: f32, top: bool, bottom: bool) {
    let stacks = SEG / 2;
    let (s0, s1) = match (top, bottom) {
        (true, true) => (0, stacks),
        (true, false) => (0, stacks / 2),
        _ => (stacks / 2, stacks),
    };
    let mut rows: Vec<Vec<u32>> = vec![];
    for s in s0..=s1 {
        let phi = s as f32 / stacks as f32 * std::f32::consts::PI;
        let mut row = vec![];
        for i in 0..=SEG {
            let (c, sn) = ring(i);
            let n = Vec3::new(phi.sin() * c, phi.cos(), phi.sin() * sn);
            row.push(b.vert(n * 0.5 + Vec3::Y * y_off, n, 1.0 - i as f32 / SEG as f32, s as f32 / stacks as f32));
        }
        rows.push(row);
    }
    for r in 0..rows.len() - 1 {
        for i in 0..SEG {
            b.quad(rows[r][i], rows[r][i + 1], rows[r + 1][i + 1], rows[r + 1][i]);
        }
    }
}

/// Side of a truncated cone between y0 (radius r0) and y1 (radius r1).
fn side(b: &mut Builder, r0: f32, r1: f32, y0: f32, y1: f32) {
    let slope = (r0 - r1) / (y1 - y0);
    let mut lo = vec![];
    let mut hi = vec![];
    for i in 0..=SEG {
        let (c, s) = ring(i);
        let n = Vec3::new(c, slope, s).normalize();
        let u = 1.0 - i as f32 / SEG as f32;
        lo.push(b.vert(Vec3::new(c * r0, y0, s * r0), n, u, 1.0));
        hi.push(b.vert(Vec3::new(c * r1, y1, s * r1), n, u, 0.0));
    }
    for i in 0..SEG {
        if r1 > 0.0 {
            b.quad(lo[i], lo[i + 1], hi[i + 1], hi[i]);
        } else {
            b.tri(lo[i], lo[i + 1], hi[i]);
        }
    }
}

fn cap(b: &mut Builder, y: f32, n: Vec3) {
    let center = b.vert(Vec3::new(0.0, y, 0.0), n, 0.5, 0.5);
    let mut rim = vec![];
    for i in 0..=SEG {
        let (c, s) = ring(i);
        rim.push(b.vert(Vec3::new(c * 0.5, y, s * 0.5), n, 0.5 + c * 0.5, 0.5 + s * 0.5));
    }
    for i in 0..SEG {
        b.tri(center, rim[i], rim[i + 1]);
    }
}
