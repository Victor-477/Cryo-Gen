//! Draws a frame: shadows, sky, meshes, particles, effects and lines.

use super::batch::{describe, Groups, Run};
use super::cells::{self, Cells};
use super::gpu::{bytes, stream, GpuMesh, Numbers, Program, Store, Timer};
use super::lamps::{self, Lamps};
use super::post::Post;
use super::shaders::*;
use super::sun::{self, Sun};
use super::{DrawItem, LocalLight, MeshRef, RenderFrame, MAX_DIR, MAX_LAMPS};
use crate::scene::Shape;
use eframe::glow::{self, HasContext};
use glam::{Mat4, Vec3};
use std::cell::Cell;

/// What was asked of the graphics card.
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct DrawStats {
    /// Requests to draw: each one is a mesh with one material, however many copies it has.
    pub calls: usize,
    /// Copies of meshes drawn by them, and their triangles.
    pub copies: usize,
    pub triangles: usize,
}

pub struct Renderer {
    /// What was drawn since the last time someone took it, shadows included.
    pub stats: DrawStats,
    timer: Timer,
    store: Store,
    mesh: Program,
    /// Only how far things are, for shadows: solid ones, and the ones that let some light through.
    depth: Program,
    cut: Program,
    line: Program,
    fx: Program,
    sky: Program,
    fx_corners: (glow::VertexArray, glow::Buffer),
    line_corners: (glow::VertexArray, glow::Buffer),
    /// For what is drawn without corners.
    nothing: glow::VertexArray,
    numbers: Numbers,
    lists: Numbers,
    /// The shadows.
    sun: Sun,
    lamps: Lamps,
    post: Option<Post>,
    frame_no: u64,
}

/// The lights of a frame, as the program of the meshes gets to know them.
struct Light {
    sun: Option<sun::Plan>,
    cells: Cells,
    /// Where the lamps begin among the numbers of the frame.
    lamps: usize,
}

/// The lamps of a frame: if there are too many, the ones nearest to the camera.
fn lit_by(f: &RenderFrame) -> Vec<&LocalLight> {
    let mut lamps: Vec<&LocalLight> = f.locals.iter().collect();
    if lamps.len() > MAX_LAMPS {
        let away = |l: &LocalLight| (l.pos.distance(f.cam_pos) - l.range).max(0.0);
        lamps.sort_by(|a, b| away(a).total_cmp(&away(b)));
        lamps.truncate(MAX_LAMPS);
    }
    lamps
}

/// The numbers that the shaders read about each lamp, four groups of four, and then about the tiles
/// with their shadows, one group for each.
fn describe_lamps(lamps: &[&LocalLight], shadows: &lamps::Plan, out: &mut Vec<[f32; 4]>) {
    let tiles = out.len() + lamps.len() * 4;
    for (l, shadow) in lamps.iter().zip(&shadows.lamps) {
        out.push(l.pos.extend(l.range).to_array());
        out.push([l.color[0], l.color[1], l.color[2], l.cos_outer]);
        out.push(l.dir.extend(shadow.map_or(-1.0, |(first, _)| (tiles + first) as f32)).to_array());
        let [open, near, far] = shadow.map_or([1.0; 3], |s| s.1);
        out.push([open, near, far, 0.0]);
    }
    out.extend(&shadows.tiles);
}

/// What the functions that draw meshes need all the time.
struct Drawing<'a> {
    gl: &'a glow::Context,
    store: &'a Store,
    items: &'a [DrawItem],
    stats: Cell<DrawStats>,
}

impl Drawing<'_> {
    /// Draws one part of the copies of a run with the program in use.
    unsafe fn part(&self, p: &Program, part: &GpuMesh, run: &Run) {
        let joints = part.skin.zip(self.items[run.item].joints.as_ref());
        let skin = joints.map_or(-1, |(skin, all)| all.iter().take(skin).map(|s| s.len() as i32 * 3).sum());
        p.int(self.gl, "u_skin", skin);
        p.int(self.gl, "u_first", run.first);
        self.gl.bind_vertex_array(Some(part.vao));
        self.gl.draw_elements_instanced(glow::TRIANGLES, part.count, glow::UNSIGNED_INT, 0, run.count);
        let s = self.stats.get();
        self.stats.set(DrawStats {
            calls: s.calls + 1,
            copies: s.copies + run.count as usize,
            triangles: s.triangles + (part.count / 3 * run.count) as usize,
        });
    }

    fn parts(&self, run: &Run) -> &[GpuMesh] {
        self.store.parts(&self.items[run.item].mesh)
    }

    /// Everything in `runs`, only as shapes (for shadows): what is solid with one program, what lets
    /// some light through with another.
    unsafe fn shapes(&self, solid: &Program, cut: &Program, runs: &[Run], view_proj: &Mat4) {
        let mut airy = vec![];
        solid.choose(self.gl);
        solid.mat4(self.gl, "u_view_proj", view_proj);
        for run in runs {
            for part in self.parts(run) {
                let texture = self.items[run.item].texture.as_ref().or(part.material.texture.as_ref());
                if part.material.see_through() || self.store.holes(texture) {
                    airy.push((run, part, self.store.picture(texture)));
                } else {
                    self.part(solid, part, run);
                }
            }
        }
        if airy.is_empty() {
            return;
        }
        cut.choose(self.gl);
        cut.mat4(self.gl, "u_view_proj", view_proj);
        for (run, part, picture) in airy {
            cut.picture(self.gl, "u_tex", 0, picture.or(Some(self.store.white)));
            cut.float(self.gl, "u_opacity", part.material.opacity);
            self.part(cut, part, run);
        }
    }
}

impl Renderer {
    pub fn new(gl: &glow::Context) -> Result<Self, String> {
        const CORNER: [&str; 5] = ["a_pos", "a_normal", "a_uv", "a_joints", "a_weights"];
        unsafe {
            // cards that cannot draw shadows or effects go on without them
            let post = if std::env::var("CRYO_POST").as_deref() == Ok("0") {
                None
            } else {
                Post::new(gl).map_err(|e| eprintln!("{}", tr!("post-processing unavailable: {e}", "pós-processamento indisponível: {e}"))).ok()
            };
            Ok(Renderer {
                stats: DrawStats::default(),
                timer: Timer::default(),
                store: Store::new(gl)?,
                mesh: Program::new(gl, &mesh_vs(), &mesh_fs(), &CORNER)?,
                depth: Program::new(gl, &depth_vs(), DEPTH_FS, &CORNER)?,
                cut: Program::new(gl, &depth_vs(), CUT_FS, &CORNER)?,
                line: Program::new(gl, LINE_VS, LINE_FS, &["a_pos", "a_color"])?,
                fx: Program::new(gl, FX_VS, FX_FS, &["a_pos", "a_color", "a_uv", "a_shape"])?,
                sky: Program::new(gl, SKY_VS, SKY_FS, &[])?,
                fx_corners: stream(gl, &[3, 4, 2, 1])?,
                line_corners: stream(gl, &[3, 4])?,
                nothing: gl.create_vertex_array()?,
                numbers: Numbers::decimal(),
                lists: Numbers::whole(),
                sun: Sun::default(),
                lamps: Lamps::default(),
                post,
                frame_no: 0,
            })
        }
    }

    /// Time the graphics card took for the last frame timed, in milliseconds.
    pub fn gpu_ms(&self) -> f32 {
        self.timer.ms
    }

    /// Bytes of texture memory in use: (plain, compressed) and the number of textures.
    pub fn tex_bytes(&self) -> (usize, usize, usize) {
        self.store.tex_bytes
    }

    /// Draws a frame. `viewport` = [x, y, width, height] in pixels (already set up by egui).
    pub fn paint(&mut self, gl: &glow::Context, f: &RenderFrame, viewport: [i32; 4]) {
        let mut timer = std::mem::take(&mut self.timer);
        unsafe { timer.time(gl, || self.paint_frame(gl, f, viewport)) };
        self.timer = timer;
    }

    unsafe fn paint_frame(&mut self, gl: &glow::Context, f: &RenderFrame, viewport: [i32; 4]) {
        self.frame_no += 1;
        self.store.prepare(gl, &f.items);
        let screen = gl.get_parameter_framebuffer(glow::DRAW_FRAMEBUFFER_BINDING);
        let mut clip = [0i32; 4];
        gl.get_parameter_i32_slice(glow::SCISSOR_BOX, &mut clip);

        // who sees what
        let groups = Groups::new(&f.items, f.cam_pos);
        let mut lists = vec![];
        let shown = groups.seen(&mut lists, |i| f.items[i].in_view);
        let chosen = groups.seen(&mut lists, |i| f.items[i].in_view && f.items[i].selected);
        let sun = self.sun.plan(gl, f, &groups, &mut lists);
        let glass = self.see_through(f, &mut lists);
        let mut numbers = describe(f);
        let lamps = lit_by(f);
        let shadows = self.lamps.plan(gl, f, &lamps, viewport[3] as f32, &groups, &mut lists);
        let balls: Vec<(Vec3, f32)> = lamps.iter().map(|l| l.ball(f.indirect > 0.0)).collect();
        let light = Light { sun, cells: cells::cut(f, &balls, &mut lists), lamps: numbers.len() };
        describe_lamps(&lamps, &shadows, &mut numbers);
        let numbers = self.numbers.send(gl, &mut numbers);
        let lists = self.lists.send(gl, &mut lists);

        gl.enable(glow::DEPTH_TEST);
        gl.depth_func(glow::LEQUAL);
        gl.depth_mask(true);
        gl.disable(glow::BLEND);
        gl.front_face(glow::CCW);
        gl.clear_depth_f32(1.0);

        let draw = Drawing { gl, store: &self.store, items: &f.items, stats: Cell::new(self.stats) };
        let give_lists = |p: &Program| {
            p.choose(gl);
            p.picture(gl, "u_numbers", 9, numbers);
            p.picture(gl, "u_lists", 10, lists);
        };

        // --- shadows ---
        gl.disable(glow::CULL_FACE);
        gl.enable(glow::POLYGON_OFFSET_FILL);
        gl.polygon_offset(1.0, 1.0);
        give_lists(&self.depth);
        give_lists(&self.cut);
        if let Some(plan) = &light.sun {
            // what is between the light and a map counts too, pressed against its near side
            gl.enable(glow::DEPTH_CLAMP);
            for (i, (area, casters)) in plan.areas.iter().zip(&plan.draw).enumerate() {
                let Some(casters) = casters else { continue };
                self.sun.begin(gl, i);
                draw.shapes(&self.depth, &self.cut, casters, &area.view_proj(&plan.axes));
            }
            gl.disable(glow::DEPTH_CLAMP);
        }
        for job in &shadows.draw {
            self.lamps.begin(gl, job);
            draw.shapes(&self.depth, &self.cut, &job.casters, &job.view_proj);
        }
        gl.disable(glow::POLYGON_OFFSET_FILL);
        gl.bind_framebuffer(glow::FRAMEBUFFER, screen);
        gl.viewport(viewport[0], viewport[1], viewport[2], viewport[3]);
        gl.scissor(clip[0], clip[1], clip[2], clip[3]);
        gl.enable(glow::SCISSOR_TEST);

        // --- with effects, the scene goes to an image of its own first ---
        // the 3D picture may be drawn smaller than the panel and stretched by the last pass:
        // on very dense screens that costs little sharpness and saves most of the work
        let scale = f.render_scale.clamp(0.25, 1.0);
        let effects = f.bloom > 0.0 || f.ssao > 0.0 || f.reflections > 0.0 || f.indirect > 0.0 || scale < 0.999;
        let [w, h] = [viewport[2], viewport[3]].map(|v| ((v as f32 * scale).round() as i32).max(1));
        let target = self.post.as_mut().filter(|_| effects).and_then(|p| p.targets(gl, w, h, self.frame_no));
        // where the picture is, in pixels
        let mut picture = viewport;
        if let (Some(post), Some(target)) = (&self.post, target) {
            post.begin(gl, target);
            picture = [0, 0, w, h];
        }
        let post_on = target.is_some();
        gl.clear(glow::DEPTH_BUFFER_BIT);
        self.draw_sky(gl, f, post_on);

        // --- meshes ---
        let p = &self.mesh;
        give_lists(p);
        self.send_light(gl, f, &light, picture, post_on);
        for run in &shown {
            self.two_sided(gl, &f.items[run.item]);
            for part in draw.parts(run).iter().filter(|part| !part.material.see_through()) {
                self.use_material(gl, &part.material, &f.items[run.item]);
                draw.part(p, part, run);
            }
        }
        if !chosen.is_empty() {
            // orange outline of what is selected: the inside of a slightly larger copy, drawn over
            // what is behind it and hidden by what is in front
            gl.enable(glow::CULL_FACE);
            gl.cull_face(glow::FRONT);
            gl.depth_mask(false);
            p.int(gl, "u_mode", 2);
            p.vec3(gl, "u_color", [1.0, 0.55, 0.05]);
            p.float(gl, "u_outline", 0.0087 / f.proj.y_axis.y.abs().max(1e-6));
            for run in &chosen {
                gl.front_face(if f.items[run.item].mirrored() { glow::CW } else { glow::CCW });
                draw.parts(run).iter().for_each(|part| draw.part(p, part, run));
            }
            p.float(gl, "u_outline", 0.0);
        }
        // see-through parts, far to near
        gl.enable(glow::BLEND);
        gl.depth_mask(false);
        // the alpha channel of the off-screen image holds reflectivity: leave it alone
        gl.color_mask(true, true, true, false);
        gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
        for (part, run) in &glass {
            self.two_sided(gl, &f.items[run.item]);
            let part = &draw.parts(run)[*part];
            self.use_material(gl, &part.material, &f.items[run.item]);
            draw.part(p, part, run);
        }
        gl.disable(glow::CULL_FACE);
        gl.front_face(glow::CCW);
        self.stats = draw.stats.get();
        self.draw_particles(gl, f, post_on);
        gl.color_mask(true, true, true, true);
        gl.depth_mask(true);
        gl.disable(glow::BLEND);
        for unit in (0..11).rev() {
            gl.active_texture(glow::TEXTURE0 + unit);
            gl.bind_texture(glow::TEXTURE_2D, None);
            gl.bind_texture(glow::TEXTURE_2D_ARRAY, None);
        }

        if let (Some(post), Some(target)) = (&self.post, target) {
            post.finish(gl, target, f, screen, viewport);
        }
        self.draw_lines(gl, f);
        gl.bind_vertex_array(None);
        gl.use_program(None);
        gl.disable(glow::DEPTH_TEST);
    }

    /// The see-through parts in view, far to near: (which part, which copy).
    fn see_through(&self, f: &RenderFrame, lists: &mut Vec<u32>) -> Vec<(usize, Run)> {
        let mut found: Vec<(f32, usize, usize)> = vec![];
        for (i, item) in f.items.iter().enumerate().filter(|(_, item)| item.in_view) {
            for (p, part) in self.store.parts(&item.mesh).iter().enumerate() {
                if part.material.see_through() {
                    let at = if item.joints.is_some() { item.center } else { item.model.transform_point3(part.center) };
                    found.push((at.distance_squared(f.cam_pos), i, p));
                }
            }
        }
        found.sort_by(|a, b| b.0.total_cmp(&a.0));
        found
            .into_iter()
            .map(|(_, item, part)| {
                lists.push(item as u32);
                (part, Run { item, first: lists.len() as i32 - 1, count: 1 })
            })
            .collect()
    }

    unsafe fn draw_sky(&self, gl: &glow::Context, f: &RenderFrame, post_on: bool) {
        let p = &self.sky;
        p.choose(gl);
        p.mat4(gl, "u_inv_view_proj", &(f.proj * f.view).inverse());
        p.vec3(gl, "u_top", f.sky_top);
        p.vec3(gl, "u_horizon", f.sky_horizon);
        p.int(gl, "u_post", post_on as i32);
        gl.depth_mask(false);
        gl.bind_vertex_array(Some(self.nothing));
        gl.draw_arrays(glow::TRIANGLES, 0, 3);
        gl.depth_mask(true);
    }

    /// Tells the program of the meshes about the camera, the lights and the shadows.
    unsafe fn send_light(&self, gl: &glow::Context, f: &RenderFrame, light: &Light, picture: [i32; 4], post_on: bool) {
        let p = &self.mesh;
        p.mat4(gl, "u_view_proj", &(f.proj * f.view));
        p.vec3(gl, "u_cam", f.cam_pos.to_array());
        p.vec3(gl, "u_ambient", f.ambient);
        p.float(gl, "u_fog", f.fog.clamp(0.0, 1.0));
        p.vec3(gl, "u_fog_color", f.sky_horizon);
        p.vec3(gl, "u_sky_top", f.sky_top);
        p.float(gl, "u_relief", f.relief.clamp(0.0, 4.0));
        p.int(gl, "u_post", post_on as i32);
        // with post-processing the screen-space pass bounces the light; the shader's own soft
        // fill from nearby lamps stays only as a faint base
        p.float(gl, "u_indirect", f.indirect.clamp(0.0, 3.0) * if post_on { 0.3 } else { 1.0 });
        let suns = &f.dir_lights[..f.dir_lights.len().min(MAX_DIR)];
        p.int(gl, "u_ndir", suns.len() as i32);
        if !suns.is_empty() {
            p.vec3s(gl, "u_ldir[0]", &suns.iter().map(|l| l.0.to_array()).collect::<Vec<_>>());
            p.vec3s(gl, "u_ldir_color[0]", &suns.iter().map(|l| l.1).collect::<Vec<_>>());
        }
        p.int(gl, "u_lamps", light.lamps as i32);
        p.int(gl, "u_cells", light.cells.first as i32);
        p.vec4(gl, "u_picture", picture.map(|v| v as f32));
        p.vec4(gl, "u_ahead", light.cells.ahead.to_array());
        p.vec3(gl, "u_cuts", light.cells.cuts.to_array());
        p.picture(gl, "u_lamp_map", 2, self.lamps.texture());
        p.pile(gl, "u_sun_map", 1, self.sun.texture());
        p.int(gl, "u_sun_maps", light.sun.as_ref().map_or(0, |s| s.areas.len() as i32));
        if let Some(s) = &light.sun {
            p.mat3(gl, "u_sun_axes", &s.axes);
            p.vec4s(gl, "u_sun_area[0]", &s.areas.iter().map(|a| a.middle.extend(a.half).to_array()).collect::<Vec<_>>());
            p.float(gl, "u_sun_reach", s.reach);
        }
        p.float(gl, "u_outline", 0.0);
    }

    /// Which faces of an object are drawn. Imported models do not always have their faces turned
    /// to the right side: both are.
    unsafe fn two_sided(&self, gl: &glow::Context, item: &DrawItem) {
        gl.front_face(if item.mirrored() { glow::CW } else { glow::CCW });
        if matches!(item.mesh, MeshRef::Shape(Shape::Plane) | MeshRef::Model(_)) {
            gl.disable(glow::CULL_FACE);
        } else {
            gl.enable(glow::CULL_FACE);
            gl.cull_face(glow::BACK);
        }
    }

    unsafe fn use_material(&self, gl: &glow::Context, m: &crate::assets::Material, item: &DrawItem) {
        let p = &self.mesh;
        p.int(gl, "u_mode", (item.unlit || m.unlit) as i32);
        p.vec3(gl, "u_color", m.color);
        p.vec3(gl, "u_emissive", m.emissive);
        p.float(gl, "u_opacity", m.opacity);
        p.float(gl, "u_rough", m.rough);
        p.float(gl, "u_metal", m.metal);
        p.float(gl, "u_normal_scale", m.normal_scale);
        let map = |name, has, unit, t| {
            let picture = self.store.picture(t);
            p.int(gl, has, picture.is_some() as i32);
            p.picture(gl, name, unit, picture.or(Some(self.store.white)));
        };
        // the texture chosen in the Inspector takes priority over the model's
        map("u_tex", "u_has_tex", 0, item.texture.as_ref().or(m.texture.as_ref()));
        map("u_normal_tex", "u_has_normal", 4, m.normal.as_ref());
        map("u_finish", "u_has_finish", 7, m.finish.as_ref());
        map("u_glow", "u_has_glow", 8, m.glow.as_ref());
        // the second texture of a terrain
        let blend = m.blend.as_deref();
        map("u_tex2", "u_blend", 5, blend.and_then(|b| b.texture.as_ref()));
        map("u_normal_tex2", "u_has_normal2", 6, blend.and_then(|b| b.normal.as_ref()));
        if let Some(b) = blend {
            p.float(gl, "u_blend_steep", b.steep);
            p.float(gl, "u_blend_scale", b.uv_scale);
        }
    }

    /// Soft sprites facing the camera, smoke behind glow.
    unsafe fn draw_particles(&self, gl: &glow::Context, f: &RenderFrame, post_on: bool) {
        if f.particles.is_empty() {
            return;
        }
        let inv = f.view.inverse();
        let (right, up) = (inv.x_axis.truncate(), inv.y_axis.truncate());
        let mut order: Vec<&crate::fx::Sprite> = f.particles.iter().collect();
        // covering particles far to near; glowing ones need no order
        order.sort_by(|a, b| (a.glow as u8).cmp(&(b.glow as u8)).then(b.pos.distance_squared(f.cam_pos).total_cmp(&a.pos.distance_squared(f.cam_pos))));
        let split = order.iter().position(|p| p.glow).unwrap_or(order.len());
        let fwd = -inv.z_axis.truncate();
        let mut corners: Vec<f32> = Vec::with_capacity(order.len() * 60);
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
            let quad = [(sp.pos - r - u, 0.0, 0.0), (sp.pos + r - u, 1.0, 0.0), (sp.pos + r + u, 1.0, 1.0), (sp.pos - r + u, 0.0, 1.0)];
            // the shape, and a stable per-particle seed so smoke/flames do not strobe on reorder
            let shape = sp.shape as f32 + (sp.seed % 61) as f32 * 8.0;
            let c = sp.color;
            for k in [0, 1, 2, 0, 2, 3] {
                let (p, s, t) = quad[k];
                corners.extend_from_slice(&[p.x, p.y, p.z, c[0], c[1], c[2], c[3], s, t, shape]);
            }
        }
        let p = &self.fx;
        p.choose(gl);
        p.mat4(gl, "u_view_proj", &(f.proj * f.view));
        p.int(gl, "u_post", post_on as i32);
        // light on smoke: the ambient plus some of the sun
        let sun = f.dir_lights.first().map(|l| l.1).unwrap_or([0.0; 3]);
        p.vec3(gl, "u_light", [0, 1, 2].map(|i| (f.ambient[i] * 1.6 + sun[i] * 0.5).clamp(0.25, 1.6)));
        gl.bind_vertex_array(Some(self.fx_corners.0));
        gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.fx_corners.1));
        gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, bytes(&corners), glow::STREAM_DRAW);
        gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
        p.int(gl, "u_glow", 0);
        gl.draw_arrays(glow::TRIANGLES, 0, (split * 6) as i32);
        gl.blend_func(glow::ONE, glow::ONE);
        p.int(gl, "u_glow", 1);
        gl.draw_arrays(glow::TRIANGLES, (split * 6) as i32, ((order.len() - split) * 6) as i32);
    }

    /// Lines of the editor: grid, camera gizmos, colliders.
    unsafe fn draw_lines(&self, gl: &glow::Context, f: &RenderFrame) {
        if f.lines.is_empty() {
            return;
        }
        gl.enable(glow::BLEND);
        gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
        gl.depth_mask(false);
        self.line.choose(gl);
        self.line.mat4(gl, "u_view_proj", &(f.proj * f.view));
        gl.bind_vertex_array(Some(self.line_corners.0));
        gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.line_corners.1));
        gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, bytes(&f.lines), glow::DYNAMIC_DRAW);
        gl.draw_arrays(glow::LINES, 0, (f.lines.len() / 7) as i32);
        gl.depth_mask(true);
    }
}
