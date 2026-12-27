//! Draws a frame: shadows, sky, meshes, particles, effects and lines.

use super::batch::{describe, mark, Groups, Run};
use super::gpu::{bytes, compares, stream, GpuMesh, Numbers, Program, Store, Timer};
use super::post::Post;
use super::shaders::*;
use super::sun::{self, Sun};
use super::{look_to, DrawItem, MeshRef, RenderFrame, MAX_DIR, MAX_POINT};
use crate::scene::Shape;
use eframe::glow::{self, HasContext};
use glam::{Mat4, Vec3};
use std::cell::Cell;

/// Shadow maps of local lights: 16 tiles of 512 x 512 (a spotlight uses one, a point light six).
const SPOT_ATLAS: i32 = 2048;
const SHADOW_TILES: usize = 16;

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
    sun: Sun,
    /// Shadows of lamps, in tiles.
    lamps: Option<(glow::Framebuffer, glow::Texture)>,
    /// The view of each local-light shadow tile last frame: a tile whose view did not change is
    /// redrawn only every other frame (half the shadow work for lamps that stay still).
    lamp_views: Vec<Mat4>,
    post: Option<Post>,
    frame_no: u64,
}

/// The shadow of a lamp seen from one side: where it is and what casts it.
struct Tile {
    view_proj: Mat4,
    /// `None`: the one of the last frame still serves.
    casters: Option<Vec<Run>>,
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
                mesh: Program::new(gl, &mesh_vs(), MESH_FS, &CORNER)?,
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
                lamps: shadow_map(gl, SPOT_ATLAS).ok(),
                lamp_views: vec![],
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
        let marks: Vec<u64> = f.items.iter().map(mark).collect();
        let sun = self.sun.plan(gl, f, &marks, &groups, &mut lists);
        let (tiles, tile_of) = if self.lamps.is_some() { self.lamp_tiles(f, &groups, &mut lists) } else { (vec![], [-1; MAX_POINT]) };
        let glass = self.see_through(f, &mut lists);
        let numbers = self.numbers.send(gl, &mut describe(f));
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
        give_lists(&self.depth);
        give_lists(&self.cut);
        if let Some(plan) = &sun {
            // what is between the light and a map counts too, pressed against its near side
            gl.enable(glow::DEPTH_CLAMP);
            gl.polygon_offset(1.0, 1.0);
            for (i, (area, casters)) in plan.areas.iter().zip(&plan.draw).enumerate() {
                let Some(casters) = casters else { continue };
                self.sun.begin(gl, i);
                draw.shapes(&self.depth, &self.cut, casters, &area.view_proj(&plan.axes));
            }
            gl.disable(glow::DEPTH_CLAMP);
        }
        gl.polygon_offset(2.0, 4.0);
        if let (false, Some((fbo, _))) = (tiles.is_empty(), self.lamps) {
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
            gl.enable(glow::SCISSOR_TEST);
            let side = SPOT_ATLAS / 4;
            for (t, tile) in tiles.iter().enumerate() {
                let Some(casters) = &tile.casters else { continue };
                let (x, y) = (t as i32 % 4 * side, t as i32 / 4 * side);
                gl.viewport(x, y, side, side);
                gl.scissor(x, y, side, side);
                gl.clear(glow::DEPTH_BUFFER_BIT);
                draw.shapes(&self.depth, &self.cut, casters, &tile.view_proj);
            }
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
        if let (Some(post), Some(target)) = (&self.post, target) {
            post.begin(gl, target);
        }
        let post_on = target.is_some();
        gl.clear(glow::DEPTH_BUFFER_BIT);
        self.draw_sky(gl, f, post_on);

        // --- meshes ---
        let p = &self.mesh;
        give_lists(p);
        self.send_light(gl, f, sun.as_ref(), &tiles, &tile_of, post_on);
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

    /// The shadows of the nearest lights that cast them, which share 4 x 4 tiles: a spotlight takes
    /// one, a point light six (the faces of a cube). Also returns the first tile of each light.
    fn lamp_tiles(&mut self, f: &RenderFrame, groups: &Groups, lists: &mut Vec<u32>) -> (Vec<Tile>, [i32; MAX_POINT]) {
        let mut tiles: Vec<Tile> = vec![];
        let mut tile_of = [-1i32; MAX_POINT];
        let mut lamps: Vec<usize> = (0..f.locals.len()).filter(|i| f.locals[*i].shadow).collect();
        lamps.sort_by(|a, b| f.locals[*a].pos.distance(f.cam_pos).total_cmp(&f.locals[*b].pos.distance(f.cam_pos)));
        let before = std::mem::take(&mut self.lamp_views);
        for li in lamps {
            let l = &f.locals[li];
            let views: Vec<Mat4> = if l.cos_outer > -1.5 {
                let angle = l.cos_outer.clamp(-1.0, 1.0).acos() * 2.0 + 0.1;
                let up = if l.dir.y.abs() > 0.95 { Vec3::X } else { Vec3::Y };
                vec![crate::viewport::perspective(angle.min(3.0), 1.0, 0.1, l.range.max(0.5)) * look_to(l.pos, l.dir, up)]
            } else {
                let proj = crate::viewport::perspective(96f32.to_radians(), 1.0, 0.08, l.range.max(0.5));
                [(Vec3::X, Vec3::Y), (Vec3::NEG_X, Vec3::Y), (Vec3::Y, Vec3::Z), (Vec3::NEG_Y, Vec3::Z), (Vec3::Z, Vec3::Y), (Vec3::NEG_Z, Vec3::Y)]
                    .map(|(d, up)| proj * look_to(l.pos, d, up))
                    .to_vec()
            };
            if tiles.len() + views.len() > SHADOW_TILES {
                continue;
            }
            tile_of[li] = tiles.len() as i32;
            let near = |i: usize| {
                let item = &f.items[i];
                item.cast_shadow && item.center.distance_squared(l.pos) < (l.range + item.radius).powi(2)
            };
            for view_proj in views {
                let t = tiles.len();
                // the same view as last frame: half of these tiles wait a frame
                let same = before.get(t).is_some_and(|old| old.abs_diff_eq(view_proj, 1e-4));
                let waits = same && (t as u64 + self.frame_no) % 2 == 1;
                tiles.push(Tile { view_proj, casters: (!waits).then(|| groups.seen(lists, near)) });
            }
        }
        self.lamp_views = tiles.iter().map(|t| t.view_proj).collect();
        (tiles, tile_of)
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
    unsafe fn send_light(&self, gl: &glow::Context, f: &RenderFrame, sun: Option<&sun::Plan>, tiles: &[Tile], tile_of: &[i32], post_on: bool) {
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
        let lamps = &f.locals[..f.locals.len().min(MAX_POINT)];
        p.int(gl, "u_npoints", lamps.len() as i32);
        if !lamps.is_empty() {
            p.vec3s(gl, "u_ppos[0]", &lamps.iter().map(|l| l.pos.to_array()).collect::<Vec<_>>());
            p.vec3s(gl, "u_pcolor[0]", &lamps.iter().map(|l| l.color).collect::<Vec<_>>());
            p.floats(gl, "u_prange[0]", &lamps.iter().map(|l| l.range).collect::<Vec<_>>());
            p.vec3s(gl, "u_pdir[0]", &lamps.iter().map(|l| l.dir.to_array()).collect::<Vec<_>>());
            p.floats(gl, "u_pcone[0]", &lamps.iter().map(|l| l.cos_outer).collect::<Vec<_>>());
        }
        p.ints(gl, "u_pshadow[0]", tile_of);
        if !tiles.is_empty() {
            p.mat4s(gl, "u_spot_vp[0]", &tiles.iter().map(|t| t.view_proj).collect::<Vec<_>>());
        }
        p.picture(gl, "u_spot_shadow", 2, self.lamps.map(|m| m.1));
        p.pile(gl, "u_sun_map", 1, self.sun.texture());
        p.int(gl, "u_sun_maps", sun.map_or(0, |s| s.areas.len() as i32));
        if let Some(s) = sun {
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

/// A square picture that keeps only depth, and compares it when read.
unsafe fn shadow_map(gl: &glow::Context, size: i32) -> Result<(glow::Framebuffer, glow::Texture), String> {
    let before = gl.get_parameter_framebuffer(glow::DRAW_FRAMEBUFFER_BINDING);
    let tex = gl.create_texture()?;
    gl.bind_texture(glow::TEXTURE_2D, Some(tex));
    let nothing = glow::PixelUnpackData::Slice(None);
    gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::DEPTH_COMPONENT24 as i32, size, size, 0, glow::DEPTH_COMPONENT, glow::FLOAT, nothing);
    compares(gl, glow::TEXTURE_2D);
    let fbo = gl.create_framebuffer()?;
    gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
    gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::DEPTH_ATTACHMENT, glow::TEXTURE_2D, Some(tex), 0);
    gl.draw_buffer(glow::NONE);
    gl.read_buffer(glow::NONE);
    let ok = gl.check_framebuffer_status(glow::FRAMEBUFFER) == glow::FRAMEBUFFER_COMPLETE;
    gl.bind_framebuffer(glow::FRAMEBUFFER, before);
    gl.bind_texture(glow::TEXTURE_2D, None);
    if ok {
        Ok((fbo, tex))
    } else {
        Err(tr!("incomplete shadow framebuffer", "framebuffer de sombras incompleto"))
    }
}
