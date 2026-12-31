//! Draws a frame: shadows, sky, meshes, particles, effects and lines.

use super::batch::{self, describe, Groups, Run};
use super::cells::{self, Cells};
use super::decals;
use super::gpu::{bytes, Early, stream, GpuMesh, Numbers, Program, Store, Timer};
use super::grid;
use super::lamps::{self, Lamps};
use super::order::{self, Block, Step};
use super::post::{self, Post};
use super::shaders::*;
use super::smooth::{self, Step as Join, Sum};
use super::sun::{self, Sun};
use super::{DrawItem, Edges, LocalLight, MeshRef, Quality, RenderFrame, MAX_DIR, MAX_LAMPS};
use crate::assets::TextureData;
use crate::fx::Sprite;
use crate::scene::Shape;
use eframe::glow::{self, HasContext};
use glam::{Mat4, Vec3, Vec4};
use std::cell::Cell;
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

/// What was asked of the graphics card.
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct DrawStats {
    /// Requests to draw: each one is a mesh with one material, however many copies it has.
    pub calls: usize,
    /// Copies of meshes drawn by them, and their triangles.
    pub copies: usize,
    pub triangles: usize,
}

impl std::ops::AddAssign for DrawStats {
    fn add_assign(&mut self, more: DrawStats) {
        self.calls += more.calls;
        self.copies += more.copies;
        self.triangles += more.triangles;
    }
}

pub struct Renderer {
    /// What was drawn since the last time someone took it, shadows included.
    pub stats: DrawStats,
    /// How long it took to tell the card what to draw, in ms, since this was last looked at.
    pub orders_ms: f32,
    /// Views drawn since `card_ms` was last asked for.
    views: u32,
    timer: Timer,
    store: Store,
    mesh: Program,
    /// The same, for what has no holes and lets nothing be seen through.
    solid: Program,
    /// Only how far things are, for shadows: solid ones, and the ones that let some light through.
    depth: Program,
    cut: Program,
    line: Program,
    grid: Program,
    fx: Program,
    sky: Program,
    /// How far what moves went since the last picture.
    moving: Program,
    fx_corners: (glow::VertexArray, glow::Buffer),
    line_corners: (glow::VertexArray, glow::Buffer),
    /// For what is drawn without corners.
    nothing: glow::VertexArray,
    numbers: Numbers,
    lists: Numbers,
    post: Option<Post>,
    panels: HashMap<u64, Panel>,
    frame_no: u64,
    /// What is on its way to the card, before any frame shows it.
    early: VecDeque<Early>,
}

/// Seconds of each frame for what no frame shows yet.
const EARLY: f32 = 0.002;

/// What a view of the program keeps from one picture to the next.
#[derive(Default)]
struct Panel {
    sun: Sun,
    lamps: Lamps,
    sum: Sum,
    /// What the last picture showed (see `batch::picture`), and how many showed the same before it.
    mark: u64,
    still: u32,
    /// The shadows of the last picture were not all up to date.
    waits: bool,
    stats: DrawStats,
    /// Its last frame.
    used: u64,
}

impl Panel {
    unsafe fn delete(&mut self, gl: &glow::Context) {
        self.sun.delete(gl);
        self.lamps.delete(gl);
        self.sum.delete(gl);
    }
}

/// The lights and the decals of a frame, as the program of the meshes gets to know them.
struct Light {
    sun: Option<sun::Plan>,
    cells: Cells,
    /// Where the lamps begin among the numbers of the frame.
    lamps: usize,
    /// The same for the decals, if there are any.
    marks: Option<usize>,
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

/// What lets the things behind it show through, and the order in which it is drawn.
struct Veils {
    /// Parts of things: which part, and which copy.
    parts: Vec<(usize, Run)>,
    steps: Vec<Step>,
    /// The corners of the particles, in the order in which they are drawn.
    corners: Vec<f32>,
}

/// Corners of a particle: two triangles.
const DOT: usize = 6;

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
        p.int(self.gl, "u_part", part.moves.as_ref().map_or(-1, |_| part.place as i32));
        if let Some(moves) = &part.moves {
            p.picture(self.gl, "u_moves", 12, Some(moves.0));
        }
        self.gl.bind_vertex_array(Some(part.vao));
        self.gl.draw_elements_instanced(glow::TRIANGLES, part.count, glow::UNSIGNED_INT, 0, run.count);
        let mut stats = self.stats.get();
        stats += DrawStats { calls: 1, copies: run.count as usize, triangles: (part.count / 3 * run.count) as usize };
        self.stats.set(stats);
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
                orders_ms: 0.0,
                views: 0,
                timer: Timer::default(),
                store: Store::new(gl)?,
                mesh: Program::new(gl, &mesh_vs(), &mesh_fs(false), &CORNER)?,
                solid: Program::new(gl, &mesh_vs(), &mesh_fs(true), &CORNER)?,
                depth: Program::new(gl, &depth_vs(), DEPTH_FS, &CORNER)?,
                cut: Program::new(gl, &depth_vs(), &cut_fs(), &CORNER)?,
                line: Program::new(gl, LINE_VS, LINE_FS, &["a_pos", "a_color"])?,
                grid: Program::new(gl, &grid::vs(), grid::FS, &[])?,
                fx: Program::new(gl, FX_VS, FX_FS, &["a_pos", "a_color", "a_uv", "a_kind"])?,
                sky: Program::new(gl, SKY_VS, SKY_FS, &[])?,
                moving: Program::new(gl, &smooth::moving_vs(), &smooth::moving_fs(), &CORNER)?,
                fx_corners: stream(gl, &[3, 4, 2, 2])?,
                line_corners: stream(gl, &[3, 4])?,
                nothing: gl.create_vertex_array()?,
                numbers: Numbers::decimal(),
                lists: Numbers::whole(),
                post,
                panels: HashMap::new(),
                frame_no: 0,
                early: VecDeque::new(),
            })
        }
    }

    /// Time the graphics card took for the last frame timed, in milliseconds.
    pub fn gpu_ms(&self) -> f32 {
        self.timer.ms
    }

    /// About how long the card worked on all the views drawn since the last time, in ms (0 when it does
    /// not tell).
    pub fn card_ms(&mut self) -> f32 {
        self.timer.ms * std::mem::take(&mut self.views) as f32
    }

    /// Bytes of texture memory in use: (plain, compressed) and the number of textures.
    pub fn tex_bytes(&self) -> (usize, usize, usize) {
        self.store.tex_bytes()
    }

    /// Sends things to the card little by little, with the next frames.
    pub fn send_early(&mut self, what: Vec<Early>) {
        self.early.extend(what);
    }

    /// How many of them did not go yet.
    pub fn waiting(&self) -> usize {
        self.early.len()
    }

    /// Draws a frame. `viewport` = [x, y, width, height] in pixels (already set up by egui).
    /// Tells whether drawing the same once more would still make it better.
    pub fn paint(&mut self, gl: &glow::Context, f: &RenderFrame, viewport: [i32; 4]) -> bool {
        let start = std::time::Instant::now();
        self.frame_no += 1;
        self.views += 1;
        let mut panel = self.panels.remove(&f.panel).unwrap_or_default();
        panel.used = self.frame_no;
        let mut timer = std::mem::take(&mut self.timer);
        unsafe { timer.time(gl, || self.paint_frame(gl, f, &mut panel, viewport)) };
        self.timer = timer;
        let better = panel.waits || f.edges == Edges::Time && self.post.is_some() && panel.still < smooth::SETTLED;
        self.panels.insert(f.panel, panel);
        // views that were closed
        let now = self.frame_no;
        self.panels.retain(|_, panel| {
            let old = now - panel.used > 240;
            if old {
                unsafe { panel.delete(gl) };
            }
            !old
        });
        self.orders_ms += start.elapsed().as_secs_f32() * 1000.0;
        better
    }

    unsafe fn paint_frame(&mut self, gl: &glow::Context, f: &RenderFrame, panel: &mut Panel, viewport: [i32; 4]) {
        self.store.prepare(gl, f);
        let start = std::time::Instant::now();
        while let Some(what) = self.early.pop_front() {
            self.store.send_early(gl, &what);
            if start.elapsed().as_secs_f32() > EARLY {
                break;
            }
        }
        let screen = gl.get_parameter_framebuffer(glow::DRAW_FRAMEBUFFER_BINDING);
        let mut clip = [0i32; 4];
        gl.get_parameter_i32_slice(glow::SCISSOR_BOX, &mut clip);

        // the scene goes to an image of its own first: the window has a single sample in each pixel,
        // and no effects. That image may be smaller than the panel and stretched by the last pass: on
        // very dense screens that costs little sharpness and saves most of the work
        let scale = f.render_scale.clamp(0.25, 1.0);
        let effects = f.bloom > 0.0 || f.ssao > 0.0 || f.reflections > 0.0 || f.indirect > 0.0;
        let adds = f.edges == Edges::Time && self.post.is_some();
        let size = [viewport[2], viewport[3]].map(|v| ((v as f32 * scale).round() as i32).max(1));
        let shape = post::Shape { panel: f.panel, size, smooth: adds };
        let target = self.post.as_mut().and_then(|p| p.targets(gl, shape, self.frame_no));

        let groups = Groups::new(&f.items, f.cam_pos);
        let mark = batch::mix(batch::picture(f, &groups.marks), size.map(|s| s as u64));
        panel.still = if mark == panel.mark && !panel.waits { panel.still + 1 } else { 0 };
        panel.mark = mark;
        if let (Some(post), Some(target)) = (&self.post, target) {
            // the same as before, and as good as it gets: it is only shown again
            if panel.still >= if adds { smooth::SETTLED } else { 1 } && post.ready(target) {
                post.show(gl, target, f, effects, screen, viewport);
                self.stats += panel.stats;
                self.end(gl, f, size[1]);
                return;
            }
        }
        let join = (adds && target.is_some()).then(|| panel.sum.step(f, &groups.marks, size, self.frame_no));
        // what the camera sees, moved by less than a pixel if pictures are added up
        let view_proj = join.as_ref().map_or(f.proj * f.view, |j| j.view_proj);

        // who sees what
        let mut lists = vec![];
        let shown = groups.seen(&mut lists, |i| f.items[i].in_view);
        let chosen = groups.seen(&mut lists, |i| f.items[i].in_view && f.items[i].selected);
        let moved = join.as_ref().map_or(vec![], |j| groups.seen(&mut lists, |i| j.before[i].is_some()));
        let sun = panel.sun.plan(gl, f, &groups, &mut lists);
        let veils = self.veils(f, &mut lists);
        let mut numbers = describe(f, join.as_ref().map_or(&[], |j| &j.before));
        let lamps = lit_by(f);
        let shadows = panel.lamps.plan(gl, f, &lamps, viewport[3] as f32, &groups, &mut lists);
        panel.waits = shadows.waits || sun.as_ref().is_some_and(|s| s.waits);
        let marks = decals::shown(f);
        let balls: Vec<(Vec3, f32)> = lamps.iter().map(|l| l.ball(f.indirect > 0.0)).collect();
        let mark_balls: Vec<(Vec3, f32)> = marks.iter().map(|d| d.ball()).collect();
        let mut light = Light { sun, cells: cells::cut(f, [&balls, &mark_balls], &mut lists), lamps: numbers.len(), marks: None };
        describe_lamps(&lamps, &shadows, &mut numbers);
        if !marks.is_empty() {
            light.marks = Some(numbers.len());
            decals::describe(&marks, &f.items, &self.store.pile, &mut numbers);
        }
        let numbers = self.numbers.send(gl, &mut numbers);
        let lists = self.lists.send(gl, &mut lists);

        gl.enable(glow::DEPTH_TEST);
        gl.depth_func(glow::LEQUAL);
        gl.depth_mask(true);
        gl.disable(glow::BLEND);
        gl.front_face(glow::CCW);
        gl.clear_depth_f32(1.0);

        let draw = Drawing { gl, store: &self.store, items: &f.items, stats: Cell::default() };
        let give_lists = |p: &Program| {
            p.choose(gl);
            p.picture(gl, "u_numbers", 9, numbers);
            p.picture(gl, "u_lists", 10, lists);
            p.picture(gl, "u_moves", 12, Some(self.store.white));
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
                panel.sun.begin(gl, i);
                draw.shapes(&self.depth, &self.cut, casters, &area.view_proj(&plan.axes));
            }
            gl.disable(glow::DEPTH_CLAMP);
        }
        for job in &shadows.draw {
            panel.lamps.begin(gl, job);
            draw.shapes(&self.depth, &self.cut, &job.casters, &job.view_proj);
        }
        gl.disable(glow::POLYGON_OFFSET_FILL);
        gl.bind_framebuffer(glow::FRAMEBUFFER, screen);
        gl.viewport(viewport[0], viewport[1], viewport[2], viewport[3]);
        gl.scissor(clip[0], clip[1], clip[2], clip[3]);
        gl.enable(glow::SCISSOR_TEST);

        // where the picture is, in pixels
        let mut picture = viewport;
        if let (Some(post), Some(target)) = (&mut self.post, target) {
            post.begin(gl, target);
            picture = [0, 0, size[0], size[1]];
        }
        let post_on = effects && target.is_some();
        gl.clear(glow::DEPTH_BUFFER_BIT);
        self.draw_sky(gl, f, &view_proj, post_on);

        // --- meshes ---
        for p in [&self.mesh, &self.solid] {
            give_lists(p);
            self.send_light(gl, p, f, &light, panel, picture, post_on);
            p.mat4(gl, "u_view_proj", &view_proj);
            p.float(gl, "u_finer", if join.is_some() { smooth::FINER } else { 0.0 });
            p.float(gl, "u_turn", join.as_ref().map_or(-1.0, |j| j.turn as f32));
        }
        // (the program with less to do is in use now)
        let mut airy = vec![];
        super::gpu::remember_pictures(true);
        for run in &shown {
            let item = &f.items[run.item];
            self.two_sided(gl, item);
            for part in draw.parts(run).iter().filter(|part| !part.material.see_through()) {
                let holes = self.store.holes(item.texture.as_ref().or(part.material.texture.as_ref()));
                if holes || item.fade > 0.0 {
                    airy.push((run, part, holes));
                    continue;
                }
                self.use_material(gl, &self.solid, &part.material, item);
                draw.part(&self.solid, part, run);
            }
        }
        let p = &self.mesh;
        p.choose(gl);
        // with several samples in each pixel, the edges of the holes of a texture cover some of them
        let several = !airy.is_empty() && gl.get_parameter_i32(glow::SAMPLES) > 1;
        for (run, part, holes) in airy {
            let item = &f.items[run.item];
            self.two_sided(gl, item);
            self.use_material(gl, p, &part.material, item);
            let part_of_pixels = holes && several;
            p.int(gl, "u_holes", holes as i32 + part_of_pixels as i32);
            if part_of_pixels {
                gl.enable(glow::SAMPLE_ALPHA_TO_COVERAGE);
                gl.color_mask(true, true, true, false);
            }
            draw.part(p, part, run);
            if part_of_pixels {
                gl.disable(glow::SAMPLE_ALPHA_TO_COVERAGE);
                gl.color_mask(true, true, true, true);
            }
        }
        p.int(gl, "u_holes", 0);
        super::gpu::remember_pictures(false);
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
        gl.disable(glow::BLEND);
        if let (Some(post), Some(target), Some(join)) = (&self.post, target, &join) {
            post.begin_motion(gl, target);
            give_lists(&self.moving);
            self.draw_moving(&draw, &moved, join, picture);
        }
        if !veils.steps.is_empty() {
            // particles go away little by little into what is solid: for that they read how far it is
            let soft = !f.particles.is_empty() && f.quality != Quality::Low;
            let depth = self.post.as_mut().zip(target).and_then(|(post, target)| post.begin_veils(gl, target, soft));
            // in an image of its own, what is not covered by them keeps on reflecting
            gl.color_mask(true, true, true, target.is_some());
            self.draw_veils(&draw, f, &veils, &view_proj, depth, post_on);
            gl.color_mask(true, true, true, true);
        }
        gl.disable(glow::CULL_FACE);
        gl.front_face(glow::CCW);
        gl.depth_mask(true);
        gl.disable(glow::BLEND);
        panel.stats = draw.stats.get();
        self.stats += panel.stats;
        for unit in (0..15).rev() {
            gl.active_texture(glow::TEXTURE0 + unit);
            gl.bind_texture(glow::TEXTURE_2D, None);
            gl.bind_texture(glow::TEXTURE_2D_ARRAY, None);
        }

        if let (Some(post), Some(target)) = (&mut self.post, target) {
            post.finish(gl, target, f, effects, join.as_ref().map(|j| (&mut panel.sum, j)));
            post.show(gl, target, f, effects, screen, viewport);
        }
        self.end(gl, f, size[1]);
    }

    /// What goes on the finished picture, drawn with so many pixels from top to bottom, and leaves
    /// OpenGL as egui expects it.
    unsafe fn end(&self, gl: &glow::Context, f: &RenderFrame, pixels: i32) {
        self.draw_lines(gl, f, pixels);
        gl.bind_vertex_array(None);
        gl.use_program(None);
        gl.disable(glow::DEPTH_TEST);
    }

    /// What lets things behind it show through, from far to near.
    fn veils(&self, f: &RenderFrame, lists: &mut Vec<u32>) -> Veils {
        let view_proj = f.proj * f.view;
        let (mut parts, mut blocks) = (vec![], vec![]);
        for (item, thing) in f.items.iter().enumerate().filter(|(_, item)| item.in_view) {
            let all = self.store.parts(&thing.mesh);
            for (i, part) in all.iter().enumerate().filter(|(_, part)| part.material.see_through()) {
                blocks.push(if thing.joints.is_some() && part.skin.is_some() {
                    // moved by a skeleton: anywhere around the whole
                    let r = Vec3::splat(thing.radius);
                    Block::new(&Mat4::from_translation(thing.center), [-r, r], &view_proj)
                } else {
                    Block::new(&thing.model, part.bounds, &view_proj)
                });
                parts.push((i, Run { item, first: lists.len() as i32, count: 1 }));
                lists.push(item as u32);
            }
        }
        let dots: Vec<(Vec3, f32)> = f.particles.iter().map(|p| (p.pos, p.size + p.vel.length())).collect();
        let (steps, order) = order::far_to_near(&blocks, &dots, order::eye(&f.view, f.flat()), &view_proj);
        Veils { parts, steps, corners: corners(f, order.iter().map(|i| &f.particles[*i as usize])) }
    }

    /// Writes how far what moved went, on the pixels where it is seen.
    unsafe fn draw_moving(&self, draw: &Drawing, moved: &[Run], join: &Join, picture: [i32; 4]) {
        let (gl, p) = (draw.gl, &self.moving);
        p.mat4(gl, "u_view_proj", &join.view_proj);
        p.mat4(gl, "u_last", &join.last_view_proj);
        p.vec2(gl, "u_aside", [join.aside.x / picture[2] as f32, join.aside.y / picture[3] as f32]);
        p.float(gl, "u_finer", smooth::FINER);
        p.float(gl, "u_turn", join.turn as f32);
        gl.depth_mask(false);
        // (some cards round a little differently in another program)
        gl.enable(glow::POLYGON_OFFSET_FILL);
        gl.polygon_offset(-1.0, -1.0);
        for run in moved {
            let item = &draw.items[run.item];
            self.two_sided(gl, item);
            for part in draw.parts(run).iter().filter(|part| !part.material.see_through()) {
                let texture = item.texture.as_ref().or(part.material.texture.as_ref()).filter(|t| self.store.holes(Some(t)));
                p.picture(gl, "u_tex", 0, self.store.picture(texture).or(Some(self.store.white)));
                draw.part(p, part, run);
            }
        }
        gl.disable(glow::POLYGON_OFFSET_FILL);
        gl.depth_mask(true);
    }

    /// Draws what lets things behind it show through: each colour covers what is there as much as
    /// its last number says. `depth`: how far what is solid is, to make particles soft.
    unsafe fn draw_veils(&self, draw: &Drawing, f: &RenderFrame, veils: &Veils, view_proj: &Mat4, depth: Option<glow::Texture>, post_on: bool) {
        let gl = draw.gl;
        gl.enable(glow::BLEND);
        gl.depth_mask(false);
        gl.blend_func_separate(glow::ONE, glow::ONE_MINUS_SRC_ALPHA, glow::ZERO, glow::ONE_MINUS_SRC_ALPHA);
        if !veils.corners.is_empty() {
            self.ready_particles(gl, f, veils, view_proj, depth, post_on);
        }
        // the faces of one side of a part, or (`None`) all of them
        let part = |i: usize, hidden: Option<u32>| {
            let (part, run) = &veils.parts[i];
            let (part, item) = (&draw.parts(run)[*part], &f.items[run.item]);
            self.mesh.choose(gl);
            gl.front_face(if item.mirrored() { glow::CW } else { glow::CCW });
            match hidden {
                Some(side) => {
                    gl.enable(glow::CULL_FACE);
                    gl.cull_face(side);
                }
                None => gl.disable(glow::CULL_FACE),
            }
            self.use_material(gl, &self.mesh, &part.material, item);
            draw.part(&self.mesh, part, run);
        };
        for step in &veils.steps {
            match step {
                Step::Backs(i) => part(*i, Some(glow::FRONT)),
                Step::Fronts(i) => part(*i, Some(glow::BACK)),
                Step::Whole(i) => part(*i, None),
                Step::Dots(some) => {
                    self.fx.choose(gl);
                    gl.disable(glow::CULL_FACE);
                    gl.bind_vertex_array(Some(self.fx_corners.0));
                    gl.draw_arrays(glow::TRIANGLES, (some.start * DOT) as i32, (some.len() * DOT) as i32);
                }
            }
        }
    }

    /// Sends the particles, and tells their program about the frame.
    unsafe fn ready_particles(&self, gl: &glow::Context, f: &RenderFrame, veils: &Veils, view_proj: &Mat4, depth: Option<glow::Texture>, post_on: bool) {
        let p = &self.fx;
        p.choose(gl);
        p.mat4(gl, "u_view_proj", view_proj);
        p.int(gl, "u_post", post_on as i32);
        // light on smoke: the ambient plus some of the sun
        let sun = f.dir_lights.first().map(|l| l.1).unwrap_or([0.0; 3]);
        p.vec3(gl, "u_light", [0, 1, 2].map(|i| (f.ambient[i] * 1.6 + sun[i] * 0.5).clamp(0.25, 1.6)));
        p.int(gl, "u_soft", depth.is_some() as i32);
        p.picture(gl, "u_depth", 3, depth.or(Some(self.store.white)));
        // from the depth in the picture to metres ahead of the camera, and where these begin
        let inv = f.proj.inverse();
        let near = inv * Vec4::new(0.0, 0.0, -1.0, 1.0);
        p.vec4(gl, "u_metres", [inv.z_axis.z, inv.w_axis.z, inv.z_axis.w, inv.w_axis.w]);
        p.float(gl, "u_near", -near.z / near.w);
        gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.fx_corners.1));
        gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, bytes(&veils.corners), glow::STREAM_DRAW);
    }

    unsafe fn draw_sky(&self, gl: &glow::Context, f: &RenderFrame, view_proj: &Mat4, post_on: bool) {
        let p = &self.sky;
        p.choose(gl);
        p.mat4(gl, "u_inv_view_proj", &view_proj.inverse());
        p.vec3(gl, "u_top", f.sky_top);
        p.vec3(gl, "u_horizon", f.sky_horizon);
        p.int(gl, "u_post", post_on as i32);
        gl.depth_mask(false);
        gl.bind_vertex_array(Some(self.nothing));
        gl.draw_arrays(glow::TRIANGLES, 0, 3);
        gl.depth_mask(true);
    }

    /// Tells a program of the meshes about the camera, the lights and the shadows.
    unsafe fn send_light(&self, gl: &glow::Context, p: &Program, f: &RenderFrame, light: &Light, panel: &Panel, picture: [i32; 4], post_on: bool) {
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
        p.int(gl, "u_cells", light.cells.first[0] as i32);
        p.int(gl, "u_marks", light.marks.map_or(-1, |first| first as i32));
        p.int(gl, "u_mark_cells", light.cells.first[1] as i32);
        let none = Some(self.store.white_pile);
        p.pile(gl, "u_mark_map", 11, self.store.pile.texture().or(none));
        p.pile(gl, "u_layer_map", 13, none);
        p.pile(gl, "u_layer_pile", 14, self.store.grounds.texture().or(none));
        p.vec4(gl, "u_picture", picture.map(|v| v as f32));
        p.vec4(gl, "u_ahead", light.cells.ahead.to_array());
        p.vec3(gl, "u_cuts", light.cells.cuts.to_array());
        p.picture(gl, "u_lamp_map", 2, panel.lamps.texture().or(Some(self.store.no_shadows)));
        p.pile(gl, "u_sun_map", 1, panel.sun.texture().or(Some(self.store.no_shadows_pile)));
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

    unsafe fn use_material(&self, gl: &glow::Context, p: &Program, m: &crate::assets::Material, item: &DrawItem) {
        p.int(gl, "u_mode", (item.unlit || m.unlit) as i32);
        p.vec3(gl, "u_color", m.color);
        p.vec3(gl, "u_emissive", m.emissive);
        p.float(gl, "u_opacity", m.opacity);
        p.float(gl, "u_rough", m.rough);
        p.float(gl, "u_metal", m.metal);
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
        // (the coordinates of a picture go down, and the green of a relief map says up)
        let slopes = |t: Option<&Arc<TextureData>>| [m.normal_scale, if t.is_some_and(|t| t.green_down) { m.normal_scale } else { -m.normal_scale }];
        p.vec2(gl, "u_slopes", slopes(m.normal.as_ref()));
        p.vec2(gl, "u_slopes2", slopes(blend.and_then(|b| b.normal.as_ref())));
        p.int(gl, "u_thin", m.thin as i32);
        p.float(gl, "u_fade", item.fade);
        let map = m.layers.as_ref().and_then(|l| Some((l, self.store.map(l)?)));
        p.int(gl, "u_layers", map.as_ref().map_or(0, |(l, _)| l.looks.len() as i32));
        if let Some((l, map)) = map {
            p.pile(gl, "u_layer_map", 13, Some(map));
            p.vec2(gl, "u_layer_across", l.across);
            let layer = |t: &Option<Arc<TextureData>>, relief| t.as_ref().and_then(|t| self.store.grounds.layer(t, relief)).map_or(-1.0, |i| i as f32);
            let looks: Vec<[f32; 4]> = l.looks.iter().map(|l| [l.color[0], l.color[1], l.color[2], l.rough]).collect();
            let spots: Vec<[f32; 4]> = l.looks.iter().map(|l| [layer(&l.texture, false), layer(&l.relief, true), l.uv_scale, 0.0]).collect();
            p.vec4s(gl, "u_layer_look[0]", &looks);
            p.vec4s(gl, "u_layer_spot[0]", &spots);
        }
        if let Some(b) = blend {
            p.float(gl, "u_blend_steep", b.steep);
            p.float(gl, "u_blend_scale", b.uv_scale);
        }
    }

    /// Lines of the editor: grid, camera gizmos, colliders.
    unsafe fn draw_lines(&self, gl: &glow::Context, f: &RenderFrame, pixels: i32) {
        gl.enable(glow::BLEND);
        gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
        gl.depth_mask(false);
        if f.grid {
            gl.bind_vertex_array(Some(self.nothing));
            grid::draw(gl, &self.grid, f);
        }
        if !f.lines.is_empty() {
            self.line.choose(gl);
            self.line.mat4(gl, "u_view_proj", &(f.proj * f.view));
            let back = f.view.row(2).truncate().extend(0.0);
            self.line.vec4(gl, "u_eye", if f.flat() { back } else { f.cam_pos.extend(1.0) }.to_array());
            // as much as two pixels, at the distance where the line is
            self.line.float(gl, "u_pull", 4.0 / (f.proj.y_axis.y * pixels as f32).abs().max(1e-6));
            gl.bind_vertex_array(Some(self.line_corners.0));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.line_corners.1));
            gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, bytes(&f.lines), glow::DYNAMIC_DRAW);
            gl.draw_arrays(glow::LINES, 0, (f.lines.len() / 7) as i32);
        }
        gl.depth_mask(true);
        gl.disable(glow::BLEND);
    }
}

/// The corners of particles, which look at the camera: 11 numbers each.
fn corners<'a>(f: &RenderFrame, dots: impl Iterator<Item = &'a Sprite>) -> Vec<f32> {
    let inv = f.view.inverse();
    let (right, up, fwd) = (inv.x_axis.truncate(), inv.y_axis.truncate(), -inv.z_axis.truncate());
    let mut out = vec![];
    for sp in dots {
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
        // its shape, whether it glows, and a number that stays its own, so that smoke and flames do
        // not flicker when the order changes
        let kind = sp.shape as f32 + sp.glow as u8 as f32 * 8.0 + (sp.seed % 61) as f32 * 16.0;
        // how far from something solid it starts to go away
        let soft = (sp.size * 0.5).clamp(0.02, 1.0);
        let c = sp.color;
        for k in [0, 1, 2, 0, 2, 3] {
            let (p, s, t) = quad[k];
            out.extend_from_slice(&[p.x, p.y, p.z, c[0], c[1], c[2], c[3], s, t, kind, soft]);
        }
    }
    out
}
