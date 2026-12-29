//! Terrain mode: in the Scene, a brush raises and lowers the ground of a terrain, paints layers over
//! it (paths, sand, snow) and plants grass and trees. What is shown while it is on is a copy: the
//! files of the terrain (see `terrain.rs`) are only written when the person is done, or with Ctrl+S.

use crate::app::State;
use crate::assets::{ext_of, Layers, ModelData, SubMesh, IMAGE_EXTS, MODEL_EXTS};
use crate::panels::{color_edit, num, row};
use crate::plants::{self, ground_of, Sowing};
use crate::render::RenderFrame;
use crate::terrain::{Brush, Ground, Layer, Patch, Pictures, Recipe, Sculpt, Stroke, MOST};
use crate::{ground, project};
use eframe::egui::{self, Color32, Key, Rect, RichText};
use glam::{Mat4, Vec2, Vec3};
use std::path::PathBuf;
use std::sync::Arc;

/// What the brush works on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Tool {
    Heights,
    Layers,
    Plants,
}

/// What it does to the heights.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Shape {
    Raise,
    Lower,
    Smooth,
    Flatten,
}

/// How many steps back can be undone.
const STEPS: usize = 60;

pub struct TerrainSession {
    pub entity: u64,
    pub path: String,
    /// As in its files.
    saved: Ground,
    pub ground: Ground,
    pictures: Pictures,
    sowing: Sowing,
    pub tool: Tool,
    pub shape: Shape,
    /// What each tool paints with, by `Tool`.
    pub brushes: [Brush; 3],
    /// What is painted: a layer, or the ground that is under all of them.
    pub layer: Option<usize>,
    pub plant: usize,
    undo: Vec<Ground>,
    redo: Vec<Ground>,
    stroke: Option<Going>,
    /// Where the brush is, in the space of the terrain.
    at: Option<Vec3>,
    /// The numbers of the panel changed, and the mouse that changes them is still down.
    changing: bool,
}

/// A stroke that has not ended.
struct Going {
    painted: Option<Stroke>,
    /// How high the ground was where it began.
    level: f32,
    last: Vec2,
}

/// What has to be shown again.
enum Changed {
    All,
    /// Colours and textures.
    Looks,
    /// The models that are planted, or how many.
    Kinds,
    Heights(Patch),
    Paint,
    Plants(Patch),
}

impl TerrainSession {
    fn new(entity: u64, path: String, ground: Ground) -> TerrainSession {
        let radius = (ground.field.size.min_element() * 0.04).clamp(1.0, 12.0);
        let brush = |k: f32, strength, soft| Brush { radius: radius * k, strength, soft };
        TerrainSession {
            entity,
            path,
            sowing: ground.sow(),
            saved: ground.clone(),
            pictures: Pictures::default(),
            tool: Tool::Heights,
            shape: Shape::Raise,
            brushes: [brush(1.6, 0.4, 1.0), brush(0.5, 0.7, 0.5), brush(1.2, 0.4, 0.6)],
            layer: (!ground.recipe.layers.is_empty()).then_some(0),
            plant: 0,
            ground,
            undo: vec![],
            redo: vec![],
            stroke: None,
            at: None,
            changing: false,
        }
    }

    pub fn brush(&mut self) -> &mut Brush {
        &mut self.brushes[self.tool as usize]
    }

    /// Remembers how it is, before a change.
    fn checkpoint(&mut self) {
        self.undo.push(self.ground.clone());
        self.redo.clear();
        if self.undo.len() > STEPS {
            self.undo.remove(0);
        }
    }

    /// The brush goes to a place, or stays there, for some time. `other`: it does the opposite.
    fn go(&mut self, to: Vec3, seconds: f32, other: bool) -> Option<Changed> {
        let (at, brush, size) = (Vec2::new(to.x, to.z), *self.brush(), self.ground.field.size);
        if self.stroke.is_none() {
            let painted = match self.tool {
                Tool::Heights => None,
                Tool::Layers if self.ground.recipe.layers.is_empty() => return None,
                Tool::Layers => Some(Stroke::new(&self.ground.paint)),
                Tool::Plants if self.plant >= self.ground.recipe.plants.len() => return None,
                Tool::Plants => Some(Stroke::new(&self.ground.planted)),
            };
            self.checkpoint();
            self.stroke = Some(Going { painted, level: to.y, last: at });
        }
        let going = self.stroke.as_mut()?;
        // a fast hand leaves no gaps
        let steps = (going.last.distance(at) / (brush.radius * 0.25).max(0.05)).ceil().clamp(1.0, 64.0);
        let mut all: Option<Patch> = None;
        for i in 1..=steps as usize {
            let at = going.last.lerp(at, i as f32 / steps);
            let patch = match (self.tool, &mut going.painted) {
                (Tool::Heights, _) => {
                    let how = match (self.shape, other) {
                        (Shape::Raise, false) | (Shape::Lower, true) => Sculpt::Raise,
                        (Shape::Raise, true) | (Shape::Lower, false) => Sculpt::Lower,
                        (Shape::Smooth, _) => Sculpt::Smooth,
                        (Shape::Flatten, _) => Sculpt::Flatten(going.level),
                    };
                    Arc::make_mut(&mut self.ground.field).sculpt(at, &brush, how, seconds / steps)
                }
                (Tool::Layers, Some(stroke)) => stroke.go(&mut self.ground.paint, size, at, &brush, (seconds / steps).max(0.016), self.layer, other, true),
                (Tool::Plants, Some(stroke)) => stroke.go(&mut self.ground.planted, size, at, &brush, (seconds / steps).max(0.016), Some(self.plant), other, false),
                _ => None,
            };
            all = match (all, patch) {
                (Some(a), Some(b)) => Some(a.join(b)),
                (a, b) => a.or(b),
            };
        }
        going.last = at;
        let patch = all?;
        Some(match self.tool {
            Tool::Heights => Changed::Heights(patch),
            Tool::Layers => Changed::Paint,
            Tool::Plants => Changed::Plants(patch),
        })
    }

    /// Brings what is shown in line with the terrain.
    fn show(&mut self, what: Changed, shown: Option<Arc<ModelData>>, dir: &std::path::Path) -> Option<Arc<ModelData>> {
        let g = &self.ground;
        let size = g.field.size;
        match &what {
            Changed::All | Changed::Kinds if self.sowing.kinds.iter().map(|p| &p.model).eq(g.recipe.plants.iter().map(|p| &p.model)) => {
                self.sowing.kinds.clone_from(&g.recipe.plants);
                self.sowing.redo(&g.field, &g.planted, -size, size);
            }
            Changed::All | Changed::Kinds => self.sowing = g.sow(),
            Changed::Heights(patch) => {
                let (from, to) = ground_of(*patch, [g.field.cols, g.field.rows], size);
                self.sowing.redo(&g.field, &g.planted, from, to);
            }
            Changed::Plants(patch) => {
                let (from, to) = ground_of(*patch, [g.planted.cols, g.planted.rows], size);
                self.sowing.redo(&g.field, &g.planted, from, to);
            }
            Changed::Paint | Changed::Looks => {}
        }
        let mut md = match shown.map(Arc::try_unwrap) {
            Some(Ok(md)) => md,
            // (someone still holds the last one)
            Some(Err(md)) => copy(&md),
            None => crate::assets::model_of(vec![g.mesh(dir, &mut self.pictures)]).ok()?,
        };
        let sub = md.subs.first_mut()?;
        let same_grid = sub.vertices.len() == g.field.heights.len() * 8;
        match what {
            Changed::All if !same_grid => *sub = g.mesh(dir, &mut self.pictures),
            Changed::All | Changed::Looks => {
                let was = sub.material.layers.take();
                sub.material = g.material(dir, &mut self.pictures);
                if let (Some(was), Some(now)) = (was, sub.material.layers.as_mut().and_then(Arc::get_mut)) {
                    (now.id, now.version) = (was.id, was.version + 1);
                }
                if matches!(what, Changed::All) {
                    g.remesh(&mut sub.vertices, Patch { cols: [0, g.field.cols - 1], rows: [0, g.field.rows - 1] });
                }
            }
            Changed::Heights(patch) => g.remesh(&mut sub.vertices, patch),
            Changed::Paint => {
                if let Some(was) = sub.material.layers.take() {
                    let now = Layers { id: was.id, version: was.version + 1, looks: was.looks.clone(), map: g.paint.clone(), across: was.across };
                    sub.material.layers = Some(Arc::new(now));
                }
            }
            Changed::Plants(_) | Changed::Kinds => {}
        }
        if matches!(what, Changed::All | Changed::Heights(_)) {
            md.version += 1;
            let (lo, hi) = g.field.heights.iter().fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), h| (lo.min(*h), hi.max(*h)));
            md.center.y = (lo + hi) * 0.5;
            md.half.y = ((hi - lo) * 0.5).max(0.001);
        }
        md.terrain = Some(g.field.clone());
        md.plants = Some(Arc::new(self.sowing.clone()));
        Some(Arc::new(md))
    }
}

/// A copy of the model of a terrain, to go on changing it.
fn copy(m: &ModelData) -> ModelData {
    let sub = |s: &SubMesh| SubMesh { vertices: s.vertices.clone(), indices: s.indices.clone(), skin: None, bends: vec![], material: s.material.clone() };
    ModelData {
        id: m.id,
        version: m.version,
        skeleton: None,
        subs: m.subs.iter().map(sub).collect(),
        center: m.center,
        half: m.half,
        triangles: m.triangles,
        lods: vec![],
        terrain: None,
        plants: None,
        notes: vec![],
    }
}

impl State {
    /// Whether the mouse and the keys of the Scene belong to a mesh or a terrain being edited.
    pub fn in_mode(&self) -> bool {
        self.mesh_edit.is_some() || self.terrain_edit.is_some()
    }

    /// Leaves the modes of the Scene, keeping the work.
    pub fn leave_modes(&mut self) {
        self.finish_mesh_edit(true);
        self.finish_terrain_edit(true);
        // (what could not be saved was told in the Console)
        if let Some(s) = self.terrain_edit.take() {
            self.assets.overrides.remove(&s.path);
        }
    }

    /// Starts editing the terrain of an entity.
    pub fn start_terrain_edit(&mut self, entity: u64) {
        if self.playing() {
            return self.info(tr!("Stop the game before editing a terrain.", "Pare o jogo antes de editar um terreno."));
        }
        self.leave_modes();
        let Some(path) = self.scene.get(entity).and_then(|e| e.mesh.as_ref()?.model.clone()).filter(|p| ext_of(p) == "terrain") else { return };
        match Ground::open(&self.project_dir.join(&path)) {
            Ok(ground) => {
                self.selected = Some(entity);
                self.terrain_edit = Some(TerrainSession::new(entity, path, ground));
                self.show_terrain(Changed::All);
                self.focus_tab = Some(crate::app::Tab::Scene);
            }
            Err(e) => self.error(format!("{path}: {e}")),
        }
    }

    fn show_terrain(&mut self, what: Changed) {
        let Some(s) = &mut self.terrain_edit else { return };
        let dir = self.project_dir.join(&s.path).parent().map_or(PathBuf::new(), PathBuf::from);
        let shown = self.assets.overrides.remove(&s.path);
        if let Some(model) = s.show(what, shown, &dir) {
            self.assets.overrides.insert(s.path.clone(), model);
        }
    }

    /// Leaves the mode, writing the files of the terrain (`save`) or going back to how it was. When
    /// they cannot be written it stays on: the work is not thrown away.
    pub fn finish_terrain_edit(&mut self, save: bool) {
        if save && !self.save_terrain() {
            return;
        }
        let Some(s) = self.terrain_edit.take() else { return };
        self.assets.overrides.remove(&s.path);
        self.assets.invalidate(&s.path);
        self.note_terrain_files();
        self.drag = None;
    }

    /// Writes the files of the terrain being edited, if something changed. Returns whether it is
    /// as in its files.
    pub fn save_terrain(&mut self) -> bool {
        let Some(s) = &mut self.terrain_edit else { return true };
        s.stroke = None;
        if s.ground.same(&s.saved) {
            return true;
        }
        let (path, done) = (s.path.clone(), s.ground.save(&self.project_dir.join(&s.path), Some(&s.saved)));
        if done.is_ok() {
            s.saved = s.ground.clone();
        }
        match done {
            Ok(()) => self.info(tr!("Terrain saved: {path}", "Terreno salvo: {path}")),
            Err(e) => {
                self.error(format!("{path}: {e}"));
                return false;
            }
        }
        true
    }

    /// The terrain being edited, when it is not as in its files.
    pub fn terrain_changes(&self) -> Option<&TerrainSession> {
        self.terrain_edit.as_ref().filter(|s| !s.ground.same(&s.saved))
    }

    /// Where a copy of the terrain being edited is kept until it is saved.
    fn terrain_copy(&self) -> PathBuf {
        self.project_dir.join(".cryo").join("terrain").join("edited.terrain")
    }

    /// Keeps that copy. Returns the entity, for the list of what was not saved.
    pub fn copy_terrain(&self) -> Option<u64> {
        let s = self.terrain_changes()?;
        let (file, mut ground) = (self.terrain_copy(), s.ground.clone());
        std::fs::create_dir_all(file.parent()?).ok()?;
        // all of it stays in that folder, wherever the pictures of the terrain are
        let r = &mut ground.recipe;
        (r.heightmap, r.paint, r.planted) = ("heights.png".into(), String::new(), String::new());
        ground.save(&file, None).ok()?;
        Some(s.entity)
    }

    /// Goes back to editing a terrain that was not saved.
    pub fn resume_terrain_edit(&mut self, entity: u64) {
        self.start_terrain_edit(entity);
        let copy = Ground::open(&self.terrain_copy());
        match (copy, &mut self.terrain_edit) {
            (Ok(mut ground), Some(s)) if s.entity == entity => {
                s.checkpoint();
                let (r, was) = (&mut ground.recipe, &s.saved.recipe);
                (r.heightmap, r.paint, r.planted) = (was.heightmap.clone(), was.paint.clone(), was.planted.clone());
                s.ground = ground;
                self.show_terrain(Changed::All);
            }
            (Err(e), _) => self.error(e),
            _ => {}
        }
    }

    pub fn terrain_undo(&mut self, back: bool) {
        let Some(s) = &mut self.terrain_edit else { return };
        s.stroke = None;
        let (from, to) = if back { (&mut s.undo, &mut s.redo) } else { (&mut s.redo, &mut s.undo) };
        let Some(ground) = from.pop() else { return };
        to.push(std::mem::replace(&mut s.ground, ground));
        s.layer = s.layer.filter(|i| *i < s.ground.recipe.layers.len());
        s.plant = s.plant.min(s.ground.recipe.plants.len().saturating_sub(1));
        self.show_terrain(Changed::All);
    }

    /// A new scene with a terrain painted in every way (for screenshots).
    pub fn terrain_demo(&mut self) {
        self.new_scene();
        self.scene.entities.retain(|e| e.mesh.is_none());
        self.add_terrain();
        let Some(id) = self.selected else { return };
        self.start_terrain_edit(id);
        let Some(s) = &mut self.terrain_edit else { return };
        for name in ["dirt", "gravel"] {
            s.ground.add_layer(Layer::new(name));
        }
        for name in ["grass", "pine", "tree", "bush"] {
            s.ground.add_plant(plants::usual(name));
        }
        let way = |i: usize| {
            let z = i as f32 - 60.0;
            Vec2::new((z * 0.09).sin() * 7.0, z)
        };
        let paint = |s: &mut TerrainSession, tool, which, radius, off: bool, at: Vec2| {
            (s.tool, s.layer, s.plant, *s.brush()) = (tool, Some(which), which, Brush { radius, strength: 1.0, soft: 0.5 });
            let height = s.ground.field.height(at.x, at.y);
            s.go(Vec3::new(at.x, height, at.y), 0.5, off);
            s.stroke = None;
        };
        for i in 0..120 {
            let side = Vec2::X * if i % 2 == 0 { 19.0 } else { -20.0 };
            (0..4).for_each(|kind| paint(s, Tool::Plants, kind, if kind == 0 { 17.0 } else { 9.0 }, false, way(i) + side));
            paint(s, Tool::Layers, 0, 2.6, false, way(i));
        }
        (0..120).for_each(|i| (0..4).for_each(|kind| paint(s, Tool::Plants, kind, if kind == 0 { 2.4 } else { 5.0 }, true, way(i))));
        (s.tool, s.layer, s.at) = (Tool::Layers, Some(0), None);
        self.show_terrain(Changed::All);
        (self.cam.pos, self.cam.yaw, self.cam.pitch) = (Vec3::new(6.0, 9.0, 34.0), 0.12, -0.28);
    }

    /// Follows the mouse over the terrain. `ray`: where it points, unless it is over something else.
    pub fn terrain_brush(&mut self, ctx: &egui::Context, ray: Option<(Vec3, Vec3)>, down: bool) {
        let Some(s) = &mut self.terrain_edit else { return };
        let world = self.scene.world_matrix(s.entity);
        s.at = ray.zip(crate::scene::inverse_of(world)).and_then(|((from, way), inside)| {
            let (from, way) = (inside.transform_point3(from), inside.transform_vector3(way).normalize_or_zero());
            s.ground.field.raycast(from, way, s.ground.field.size.length() * 4.0 + 4000.0).map(|t| from + way * t)
        });
        if !down {
            if s.stroke.take().is_some() {
                ctx.request_repaint();
            }
            return;
        }
        // it works while the mouse is down, even when it does not move
        ctx.request_repaint();
        let Some(at) = s.at else { return };
        let (seconds, other) = ctx.input(|i| (i.stable_dt.min(0.15), i.modifiers.shift));
        if let Some(what) = s.go(at, seconds, other) {
            self.show_terrain(what);
        }
    }

    /// The circle of the brush, lying on the ground, and a smaller one where it is at its strongest.
    pub fn terrain_brush_lines(&mut self, frame: &mut RenderFrame) {
        let Some(s) = &mut self.terrain_edit else { return };
        let (Some(at), brush) = (s.at, *s.brush()) else { return };
        let world: Mat4 = self.scene.world_matrix(s.entity);
        let field = &s.ground.field;
        let (lift, half) = (0.03 + brush.radius * 0.01, field.size * 0.5);
        let mut ring = |radius: f32, color: [f32; 4]| {
            let point = |i: usize| {
                let p = (Vec2::new(at.x, at.z) + Vec2::from_angle(i as f32 / 64.0 * std::f32::consts::TAU) * radius).clamp(-half, half);
                world.transform_point3(Vec3::new(p.x, field.height(p.x, p.y) + lift, p.y))
            };
            (0..64).for_each(|i| frame.line(point(i), point(i + 1), color));
        };
        ring(brush.radius, [1.0, 1.0, 1.0, 0.95]);
        if brush.soft < 0.97 {
            ring(brush.radius * (1.0 - brush.soft), [1.0, 1.0, 1.0, 0.4]);
        }
    }

    /// Keys of the mode, while the mouse is over the Scene.
    pub fn terrain_keys(&mut self, ctx: &egui::Context) {
        if ctx.egui_wants_keyboard_input() {
            return;
        }
        let keys = crate::input::Strokes::of(ctx);
        for (key, held) in &keys.0 {
            match key {
                Key::Z if held.command => self.terrain_undo(!held.shift),
                Key::Y if held.command => self.terrain_undo(false),
                Key::Escape => return self.finish_terrain_edit(true),
                _ => {}
            }
        }
        let Some(s) = &mut self.terrain_edit else { return };
        for (key, tool) in [(Key::Num1, Tool::Heights), (Key::Num2, Tool::Layers), (Key::Num3, Tool::Plants)] {
            if keys.plain(key) {
                s.tool = tool;
            }
        }
        for (key, k) in [(Key::OpenBracket, 0.8), (Key::CloseBracket, 1.25)] {
            if keys.plain(key) {
                let largest = s.ground.field.size.max_element() * 0.5;
                let brush = s.brush();
                brush.radius = (brush.radius * k).clamp(0.2, largest);
            }
        }
    }

    /// The panel of the mode, over the Scene.
    pub fn terrain_panel(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let Some(s) = &self.terrain_edit else { return };
        let (name, tool, can) = (s.path.rsplit('/').next().unwrap_or_default().to_string(), s.tool, [!s.undo.is_empty(), !s.redo.is_empty()]);
        let (mut finish, mut step) = (None, None);
        let width = 262.0f32.min(rect.width() - 16.0);
        let area = Rect::from_min_size(rect.left_top() + egui::vec2(8.0, 40.0), egui::vec2(width, (rect.height() - 70.0).max(60.0)));
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(area).layout(egui::Layout::top_down(egui::Align::Min)));
        // (so that the brush does not paint through it)
        let panel = egui::Frame::new().fill(Color32::from_rgba_unmultiplied(20, 20, 24, 235)).corner_radius(6.0).inner_margin(egui::Margin::same(8));
        let shown = panel.show(&mut child, |ui| {
            ui.set_width(width - 16.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new(tr!("TERRAIN", "TERRENO")).strong().color(Color32::from_rgb(255, 170, 60)));
                ui.add(egui::Label::new(RichText::new(name).small().weak()).truncate());
            });
            ui.horizontal_wrapped(|ui| {
                if ui.button(RichText::new(tr!("✔ Done", "✔ Concluir")).color(Color32::from_rgb(110, 210, 130))).on_hover_text("Esc").clicked() {
                    finish = Some(true);
                }
                if ui.button(tr!("✖ Cancel", "✖ Cancelar")).on_hover_text(tr!("Goes back to how it was when it was last saved", "Volta a como estava quando foi salvo pela última vez")).clicked() {
                    finish = Some(false);
                }
                if ui.add_enabled(can[0], egui::Button::new("↶")).on_hover_text(tr!("Undo (Ctrl+Z)", "Desfazer (Ctrl+Z)")).clicked() {
                    step = Some(true);
                }
                if ui.add_enabled(can[1], egui::Button::new("↷")).on_hover_text(tr!("Redo (Ctrl+Y)", "Refazer (Ctrl+Y)")).clicked() {
                    step = Some(false);
                }
            });
            ui.separator();
            ui.horizontal(|ui| {
                let Some(s) = &mut self.terrain_edit else { return };
                for (t, label, key) in [(Tool::Heights, tr!("Height", "Altura"), 1), (Tool::Layers, tr!("Layers", "Camadas"), 2), (Tool::Plants, tr!("Plants", "Plantas"), 3)] {
                    if ui.selectable_label(tool == t, label).on_hover_text(format!("{key}")).clicked() {
                        s.tool = t;
                    }
                }
            });
            ui.add_space(4.0);
            self.brush_rows(ui);
            ui.separator();
            egui::ScrollArea::vertical().max_height((area.bottom() - ui.cursor().top() - 12.0).max(40.0)).show(ui, |ui| match tool {
                Tool::Heights => self.height_rows(ui),
                Tool::Layers => self.layer_rows(ui),
                Tool::Plants => self.plant_rows(ui),
            });
        });
        // what is under the panel does not get the mouse
        ui.interact(shown.response.rect, egui::Id::new("terrain panel"), egui::Sense::hover());
        self.terrain_panel_rect = Some(shown.response.rect);
        if let Some(back) = step {
            self.terrain_undo(back);
        }
        if let Some(save) = finish {
            self.finish_terrain_edit(save);
        }
    }

    fn brush_rows(&mut self, ui: &mut egui::Ui) {
        let Some(s) = &mut self.terrain_edit else { return };
        let largest = (s.ground.field.size.max_element() * 0.5).max(1.0);
        let brush = s.brush();
        row(ui, tr!("Size", "Tamanho"), |ui| ui.add(egui::Slider::new(&mut brush.radius, 0.2..=largest).logarithmic(true).max_decimals(1).suffix(" m"))).on_hover_text(tr!("Radius of the brush: [ and ]", "Raio do pincel: [ e ]"));
        row(ui, tr!("Strength", "Força"), |ui| ui.add(egui::Slider::new(&mut brush.strength, 0.02..=1.0).max_decimals(2)));
        row(ui, tr!("Softness", "Suavidade"), |ui| ui.add(egui::Slider::new(&mut brush.soft, 0.0..=1.0).max_decimals(2))).on_hover_text(tr!("How much of the brush fades towards its edge", "Quanto do pincel se desfaz até a borda"));
    }

    fn height_rows(&mut self, ui: &mut egui::Ui) {
        let Some(s) = &mut self.terrain_edit else { return };
        ui.horizontal_wrapped(|ui| {
            for (shape, label, tip) in [
                (Shape::Raise, tr!("Raise", "Levantar"), tr!("Shift: lower", "Shift: abaixar")),
                (Shape::Lower, tr!("Lower", "Abaixar"), tr!("Shift: raise", "Shift: levantar")),
                (Shape::Smooth, tr!("Smooth", "Suavizar"), tr!("Takes away steps and peaks", "Tira degraus e picos")),
                (Shape::Flatten, tr!("Flatten", "Aplainar"), tr!("Takes the ground to the height where the stroke began", "Leva o chão à altura de onde a pincelada começou")),
            ] {
                if ui.selectable_label(s.shape == shape, label).on_hover_text(tip).clicked() {
                    s.shape = shape;
                }
            }
        });
        if let Some(at) = s.at {
            ui.label(RichText::new(tr!("Height here: {:.1} m", "Altura aqui: {:.1} m", at.y)).small().weak());
        }
    }

    /// Runs what changes the numbers of the terrain, and shows it. A slider that is dragged is one
    /// step to undo.
    fn change_terrain(&mut self, ui: &mut egui::Ui, change: impl FnOnce(&mut egui::Ui, &mut TerrainSession)) {
        let Some(s) = &mut self.terrain_edit else { return };
        let before = s.ground.clone();
        let was = before.recipe.clone();
        change(ui, s);
        if s.ground.recipe == before.recipe {
            s.changing &= ui.input(|i| i.pointer.any_down()) || ui.memory(|m| m.focused().is_some());
            return;
        }
        if !s.changing {
            let now = std::mem::replace(&mut s.ground, before);
            s.checkpoint();
            s.ground = now;
            s.changing = true;
        }
        // only what changed is worked out again
        let Some(now) = self.terrain_edit.as_ref().map(|s| &s.ground.recipe) else { return };
        let only_plants = Recipe { plants: now.plants.clone(), ..was.clone() } == *now;
        let what = match (only_plants, was.tile == now.tile && was.plants == now.plants) {
            (true, _) => Changed::Kinds,
            (_, true) => Changed::Looks,
            _ => Changed::All,
        };
        self.show_terrain(what);
    }

    fn layer_rows(&mut self, ui: &mut egui::Ui) {
        let Some(path) = self.terrain_edit.as_ref().map(|s| s.path.clone()) else { return };
        let pictures = self.near(&path, IMAGE_EXTS, |f| !f.contains("_n."));
        self.change_terrain(ui, |ui, s| {
            if ui.selectable_label(s.layer.is_none(), tr!("Ground", "Chão")).on_hover_text(tr!("What is under all the layers: painting with it takes them away", "O que está debaixo de todas as camadas: pintar com ele as tira")).clicked() {
                s.layer = None;
            }
            for (i, l) in s.ground.recipe.layers.iter().enumerate() {
                if ui.selectable_label(s.layer == Some(i), format!("{}. {}", i + 1, name_of_ground(&l.texture))).clicked() {
                    s.layer = Some(i);
                }
            }
            if s.ground.recipe.layers.len() < MOST {
                let more = ui.menu_button(tr!("➕ Layer", "➕ Camada"), |ui| pick(ui, ground::READY, ground::ready_name, &pictures, Some(tr!("Only a colour", "Só uma cor"))));
                if let Some(Some(texture)) = more.inner {
                    s.layer = s.ground.add_layer(Layer::new(&texture));
                }
            }
            ui.separator();
            let Some(i) = s.layer else {
                return ground_rows(ui, &mut s.ground.recipe, &pictures);
            };
            let l = &mut s.ground.recipe.layers[i];
            texture_row(ui, tr!("Texture", "Textura"), &mut l.texture, &pictures);
            row(ui, tr!("Repeats every", "Repete a cada"), |ui| ui.add(num(&mut l.tile).speed(0.05).range(0.1..=200.0).suffix(" m")));
            row(ui, tr!("Colour", "Cor"), |ui| color_edit(ui, &mut l.color));
            row(ui, tr!("Roughness", "Rugosidade"), |ui| ui.add(egui::Slider::new(&mut l.rough, 0.02..=1.0).max_decimals(2)));
            if ui.button(tr!("🗑 Remove layer", "🗑 Remover camada")).clicked() {
                s.ground.remove_layer(i);
                s.layer = (!s.ground.recipe.layers.is_empty()).then(|| i.min(s.ground.recipe.layers.len() - 1));
            }
            ui.label(RichText::new(tr!("Shift: erase", "Shift: apagar")).small().weak());
        });
    }

    fn plant_rows(&mut self, ui: &mut egui::Ui) {
        let Some(path) = self.terrain_edit.as_ref().map(|s| s.path.clone()) else { return };
        let models = self.near(&path, MODEL_EXTS, |f| !f.ends_with(".terrain"));
        self.change_terrain(ui, |ui, s| {
            for (i, p) in s.ground.recipe.plants.iter().enumerate() {
                if ui.selectable_label(s.plant == i, format!("{}. {}", i + 1, name_of_plant(&p.model))).clicked() {
                    s.plant = i;
                }
            }
            if s.ground.recipe.plants.len() < MOST {
                let more = ui.menu_button(tr!("➕ Plant", "➕ Planta"), |ui| pick(ui, plants::READY, plants::ready_name, &models, None));
                if let Some(Some(model)) = more.inner {
                    s.plant = s.ground.add_plant(plants::usual(&model)).unwrap_or(0);
                }
            }
            let i = s.plant;
            let Some(p) = s.ground.recipe.plants.get_mut(i) else {
                ui.label(RichText::new(tr!("Add grass, trees, or any model of the project, and paint where they grow.", "Adicione grama, árvores ou qualquer modelo do projeto, e pinte onde eles nascem.")).small().weak());
                return;
            };
            ui.separator();
            row(ui, tr!("Per m²", "Por m²"), |ui| ui.add(egui::Slider::new(&mut p.density, 0.001..=plants::THICKEST).logarithmic(true).max_decimals(3))).on_hover_text(tr!("How many there are where the most were painted", "Quantas há onde mais foi pintado"));
            row(ui, tr!("Scale", "Escala"), |ui| {
                ui.add(num(&mut p.size[0]).speed(0.01).range(0.01..=100.0));
                ui.label(tr!("to", "a"));
                ui.add(num(&mut p.size[1]).speed(0.01).range(0.01..=100.0));
            });
            row(ui, tr!("Colour", "Cor"), |ui| color_edit(ui, &mut p.color)).on_hover_text(tr!("Multiplies the colours of the plant", "Multiplica as cores da planta"));
            row(ui, tr!("Seen up to", "Vista até"), |ui| ui.add(num(&mut p.distance).speed(1.0).range(2.0..=5000.0).suffix(" m")));
            row(ui, tr!("Casts shadow", "Projeta sombra"), |ui| ui.checkbox(&mut p.shadow, ""));
            row(ui, tr!("Trunk", "Tronco"), |ui| {
                ui.add(num(&mut p.trunk[0]).speed(0.01).range(0.0..=20.0).suffix(" m")).on_hover_text(tr!("Its radius. 0: things go through the plant", "O raio. 0: as coisas atravessam a planta"));
                ui.label("×");
                ui.add(num(&mut p.trunk[1]).speed(0.05).range(0.0..=100.0).suffix(" m")).on_hover_text(tr!("Its height", "A altura"));
            });
            if ui.button(tr!("🗑 Remove plant", "🗑 Remover planta")).clicked() {
                s.ground.remove_plant(i);
                s.plant = i.min(s.ground.recipe.plants.len().saturating_sub(1));
            }
            ui.label(RichText::new(tr!("Shift: erase", "Shift: apagar")).small().weak());
        });
    }

    /// The files of the project with one of these endings, as a terrain names them.
    fn near(&self, terrain: &str, exts: &[&str], wanted: impl Fn(&str) -> bool) -> Vec<String> {
        let mut files: Vec<String> = exts.iter().flat_map(|x| project::list_files(&self.project_dir, x)).filter(|f| wanted(f)).map(|f| crate::clips::way(terrain, &f)).collect();
        // the maps of a terrain are not made to be seen
        files.retain(|f| !["_height.png", "_paint.png", "_plants.png"].iter().any(|end| f.ends_with(end)));
        files.sort();
        files
    }

    /// Terrains changed by another program (their heights in an image editor, their numbers in a
    /// text editor) are read again.
    pub fn watch_terrains(&mut self) {
        if self.playing() || self.game_only || self.terrain_edit.is_some() || self.terrains.checked.is_some_and(|t| t.elapsed().as_secs_f32() < 1.0) {
            return;
        }
        let before = std::mem::take(&mut self.terrains.files);
        self.note_terrain_files();
        for (path, stamp) in &self.terrains.files.clone() {
            if before.iter().any(|(p, s)| p == path && s != stamp) {
                self.assets.invalidate(path);
            }
        }
    }

    /// Remembers how the files of the terrains of the scene are now.
    fn note_terrain_files(&mut self) {
        self.terrains.checked = Some(std::time::Instant::now());
        let mut paths: Vec<&String> = self.scene.entities.iter().filter_map(|e| e.mesh.as_ref()?.model.as_ref()).filter(|p| p.ends_with(".terrain")).collect();
        paths.sort();
        paths.dedup();
        self.terrains.files = paths.into_iter().map(|p| (p.clone(), stamp(&self.project_dir, p))).collect();
    }
}

/// What is known of the files of the terrains of the scene: when they were looked at, and a number
/// for each that changes when they do.
#[derive(Default)]
pub struct Watched {
    checked: Option<std::time::Instant>,
    files: Vec<(String, u64)>,
}

fn stamp(project: &std::path::Path, terrain: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let path = project.join(terrain);
    let recipe = Recipe::read(&std::fs::read_to_string(&path).unwrap_or_default());
    let dir = path.parent().map_or(PathBuf::new(), PathBuf::from);
    let mut h = std::collections::hash_map::DefaultHasher::new();
    let pictures = [&recipe.heightmap, &recipe.paint, &recipe.planted, &recipe.texture, &recipe.steep_texture].into_iter().chain(recipe.layers.iter().map(|l| &l.texture));
    for file in [path].into_iter().chain(pictures.filter(|f| !f.is_empty()).map(|f| dir.join(f))) {
        std::fs::metadata(&file).ok().map(|m| (m.modified().ok(), m.len())).hash(&mut h);
    }
    h.finish()
}

pub fn file_name(path: &str) -> String {
    path.rsplit('/').next().unwrap_or(path).to_string()
}

fn name_of_ground(texture: &str) -> String {
    match texture {
        "" => tr!("Colour", "Cor"),
        t if ground::READY.contains(&t) => ground::ready_name(t),
        t => file_name(t),
    }
}

fn name_of_plant(model: &str) -> String {
    if plants::READY.contains(&model) { plants::ready_name(model) } else { file_name(model) }
}

/// A menu with the ready ones, `none` if there may be none, and the files of the project.
fn pick(ui: &mut egui::Ui, ready: &[&str], name: fn(&str) -> String, files: &[String], none: Option<String>) -> Option<String> {
    let mut chosen = None;
    for r in ready {
        if ui.button(name(r)).clicked() {
            chosen = Some(r.to_string());
        }
    }
    if none.is_some_and(|none| ui.button(none).clicked()) {
        chosen = Some(String::new());
    }
    if !files.is_empty() {
        ui.separator();
        egui::ScrollArea::vertical().max_height(220.0).show(ui, |ui| {
            for f in files {
                if ui.button(file_name(f)).on_hover_text(f).clicked() {
                    chosen = Some(f.clone());
                }
            }
        });
    }
    if chosen.is_some() {
        ui.close();
    }
    chosen
}

fn texture_row(ui: &mut egui::Ui, label: String, texture: &mut String, pictures: &[String]) {
    let shown = name_of_ground(texture);
    let chosen = row(ui, label, |ui| ui.menu_button(format!("{shown} ▾"), |ui| pick(ui, ground::READY, ground::ready_name, pictures, Some(tr!("Only a colour", "Só uma cor")))));
    if let Some(Some(t)) = chosen.inner {
        *texture = t;
    }
}

fn ground_rows(ui: &mut egui::Ui, r: &mut Recipe, pictures: &[String]) {
    texture_row(ui, tr!("Texture", "Textura"), &mut r.texture, pictures);
    row(ui, tr!("Repeats every", "Repete a cada"), |ui| ui.add(num(&mut r.tile).speed(0.05).range(0.1..=200.0).suffix(" m")));
    texture_row(ui, tr!("On slopes", "Nas encostas"), &mut r.steep_texture, pictures);
    if !r.steep_texture.is_empty() {
        row(ui, tr!("Repeats every", "Repete a cada"), |ui| ui.add(num(&mut r.steep_tile).speed(0.05).range(0.1..=200.0).suffix(" m")));
        let mut angle = r.steep.clamp(0.0, 1.0).acos().to_degrees();
        if row(ui, tr!("Steeper than", "Mais íngreme que"), |ui| ui.add(egui::Slider::new(&mut angle, 5.0..=80.0).max_decimals(0).suffix("°"))).changed() {
            r.steep = angle.to_radians().cos();
        }
    }
    row(ui, tr!("Colour", "Cor"), |ui| color_edit(ui, &mut r.color));
    row(ui, tr!("Roughness", "Rugosidade"), |ui| ui.add(egui::Slider::new(&mut r.rough, 0.02..=1.0).max_decimals(2)));
}
