//! Areas in the editor: what they bring, seen where the game will put it, and their controls.

use crate::app::State;
use crate::areas::{self, Area, Job, Reader};
use crate::panels::{num, row};
use crate::project::{list_files, SCENE_EXT};
use crate::render::RenderFrame;
use crate::scene::{inverse_of, Scene};
use eframe::egui;
use glam::{Mat4, Vec3};
use std::collections::HashMap;
use std::time::{Duration, Instant, SystemTime};

/// The scene of an area, as the editor shows it.
pub struct View {
    stamp: Option<(SystemTime, u64)>,
    /// Nothing until it has been read, and what is wrong with it.
    scene: Option<Scene>,
    problem: Option<String>,
    pub size: Option<(Vec3, Vec3)>,
}

/// The scenes of the areas of the open scene. Another thread reads them.
#[derive(Default)]
pub struct Views {
    seen: HashMap<String, View>,
    reader: Option<Reader>,
    asked: HashMap<u64, String>,
    tickets: u64,
    checked: Option<Instant>,
}

impl Views {
    pub fn get(&self, file: &str) -> Option<&View> {
        self.seen.get(file)
    }

    /// How far along a ray something of an area is (the ray in the space of the area).
    pub fn hit(&self, file: &str, origin: Vec3, dir: Vec3, min: f32) -> Option<f32> {
        let scene = self.get(file)?.scene.as_ref()?;
        let one = |e: &crate::scene::Entity| {
            let (center, half) = e.mesh.as_ref()?.local_bounds();
            let inside = inverse_of(scene.world_matrix(e.id)).filter(|_| scene.is_visible(e.id))?;
            crate::viewport::ray_box(inside.transform_point3(origin) - center, inside.transform_vector3(dir), half)
        };
        scene.entities.iter().filter_map(one).filter(|t| *t >= min).min_by(f32::total_cmp)
    }
}

fn stamp(path: &std::path::Path) -> Option<(SystemTime, u64)> {
    let m = std::fs::metadata(path).ok()?;
    Some((m.modified().ok()?, m.len()))
}

impl State {
    /// The scenes that can be an area of the open one.
    pub fn other_scenes(&self) -> Vec<String> {
        list_files(&self.project_dir, SCENE_EXT).into_iter().filter(|f| *f != self.scene_path).collect()
    }

    /// Another scene that comes to this one while the game runs. It is where it was made.
    pub fn add_area(&mut self, file: &str) {
        let name = std::path::Path::new(file).file_stem().and_then(|n| n.to_str()).unwrap_or("Area").to_string();
        let id = self.scene.add_empty(&name);
        if let Some(e) = self.scene.get_mut(id) {
            e.area = Some(Area { scene: file.to_string(), ..Default::default() });
        }
        self.selected = Some(id);
    }

    /// Reads the scenes of the areas, and the ones that changed since then.
    pub fn watch_areas(&mut self, ctx: &egui::Context) {
        if self.playing() || self.game_only {
            return;
        }
        self.take_areas();
        if !self.area_views.asked.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(30));
        }
        let mut files: Vec<String> = self.scene.entities.iter().filter_map(|e| e.area.as_ref()).map(|a| a.scene.clone()).filter(|f| !f.is_empty()).collect();
        files.sort();
        files.dedup();
        let views = &mut self.area_views;
        views.seen.retain(|file, _| files.contains(file));
        let look = views.checked.is_none_or(|t| t.elapsed() > Duration::from_secs(1));
        if !self.show_areas || !look && files.iter().all(|f| views.seen.contains_key(f)) {
            return;
        }
        views.checked = Some(Instant::now());
        for file in files {
            let now = stamp(&self.project_dir.join(&file));
            if views.seen.get(&file).is_some_and(|v| v.stamp == now) {
                continue;
            }
            if let Some(v) = views.seen.get_mut(&file) {
                v.stamp = now;
            } else {
                views.seen.insert(file.clone(), View { stamp: now, scene: None, problem: None, size: None });
            }
            views.reader = views.reader.take().or_else(|| Reader::new(self.project_dir.clone()));
            views.tickets += 1;
            let job = Job { holder: views.tickets, world: Mat4::IDENTITY, file: file.clone(), rapier: false, known: self.assets.share() };
            if views.reader.as_ref().is_some_and(|r| r.ask(job)) {
                views.asked.insert(views.tickets, file);
                ctx.request_repaint_after(Duration::from_millis(30));
            }
        }
    }

    /// Takes what the thread has read.
    fn take_areas(&mut self) {
        while let Some(Ok(Some((ticket, read)))) = self.area_views.reader.as_ref().map(|r| r.take()) {
            let Some(file) = self.area_views.asked.remove(&ticket) else { continue };
            let Some(view) = self.area_views.seen.get_mut(&file) else { continue };
            match read {
                Ok(read) => {
                    self.assets.accept(read.assets);
                    if let Some(mut r) = self.renderer.as_ref().and_then(|r| r.lock().ok()) {
                        r.send_early(read.early);
                    }
                    (view.size, view.problem) = (areas::size(&read.scene), read.problems.into_iter().next());
                    // (its objects must not be taken for the ones of the open scene)
                    let mut alone = Scene::empty();
                    alone.next_id = ticket << 32;
                    areas::put(&mut alone, read.scene, Mat4::IDENTITY);
                    view.scene = Some(alone);
                }
                Err(e) => (view.scene, view.size, view.problem) = (None, None, Some(e)),
            }
        }
    }

    /// Adds what the areas bring to the picture of the Scene tab, that only shows it.
    pub fn show_areas_in(&mut self, frame: &mut RenderFrame, view: Mat4, proj: Mat4) {
        if self.playing() {
            return;
        }
        for e in self.scene.entities.iter().filter(|e| self.scene.is_visible(e.id)) {
            let Some(area) = &e.area else { continue };
            let Some(v) = self.area_views.seen.get(&area.scene) else { continue };
            let world = self.scene.world_matrix(e.id);
            if let Some(scene) = v.scene.as_ref().filter(|_| self.show_areas && inverse_of(world).is_some()) {
                let part = RenderFrame::from_scene(scene, &mut self.assets, view * world, proj, &[]);
                frame.add_part(part, world, e.id);
            }
            let Some((lo, hi)) = v.size.filter(|_| self.selected == Some(e.id)) else { continue };
            let (center, half) = ((lo + hi) * 0.5, (hi - lo) * 0.5);
            frame.add_box(world, center, half, [1.0, 0.75, 0.2, 0.9]);
            if area.by_distance {
                // from where it comes, and from where it goes away
                let (scale, _, _) = world.to_scale_rotation_translation();
                let around = |far: f32| half + Vec3::splat(far) / scale.abs().max(Vec3::splat(1e-3));
                frame.add_box(world, center, around(area.near), [0.4, 0.9, 0.5, 0.7]);
                if area.leave > 0.0 {
                    frame.add_box(world, center, around(area.leave.max(area.near)), [0.95, 0.45, 0.4, 0.5]);
                }
            }
        }
    }

    /// The middle and the size of what an area brings, in the world.
    pub fn area_sphere(&self, id: u64) -> Option<(Vec3, f32)> {
        let (lo, hi) = self.area_views.get(&self.scene.get(id)?.area.as_ref()?.scene)?.size?;
        let world = self.scene.world_matrix(id);
        Some((world.transform_point3((lo + hi) * 0.5), world.transform_vector3((hi - lo) * 0.5).length().max(0.3)))
    }
}

/// The controls of an area. Returns whether its scene is to be opened.
pub fn rows(ui: &mut egui::Ui, a: &mut Area, scenes: &[String], view: Option<&View>) -> bool {
    let mut open = false;
    row(ui, tr!("Scene", "Cena"), |ui| {
        let shown = if a.scene.is_empty() { tr!("(none)", "(nenhuma)") } else { crate::terrain_mode::file_name(&a.scene) };
        egui::ComboBox::from_id_salt("area_scene").selected_text(shown).show_ui(ui, |ui| {
            for f in scenes {
                if ui.selectable_label(a.scene == *f, f).clicked() {
                    a.scene = f.clone();
                }
            }
        });
    });
    row(ui, tr!("Comes", "Chega"), |ui| {
        let by = |on: bool| if on { tr!("By distance", "Por distância") } else { tr!("At the start", "No começo") };
        egui::ComboBox::from_id_salt("area_by").selected_text(by(a.by_distance)).show_ui(ui, |ui| {
            for on in [true, false] {
                ui.selectable_value(&mut a.by_distance, on, by(on));
            }
        });
    });
    if a.by_distance {
        row(ui, tr!("Comes at", "Chega a"), |ui| ui.add(num(&mut a.near).speed(0.5).range(0.0..=10_000.0).max_decimals(0).suffix(" m")))
            .on_hover_text(tr!("How near the edge of what it brings a camera of the game has to be for it to come (the green box)", "A que distância da borda do que ela traz uma câmera do jogo tem de estar para ela chegar (a caixa verde)"));
        row(ui, tr!("Goes at", "Sai a"), |ui| {
            ui.add(num(&mut a.leave).speed(0.5).range(0.0..=20_000.0).custom_formatter(|v, _| if v <= 0.0 { tr!("never", "nunca") } else { format!("{v:.0} m") }))
        })
        .on_hover_text(tr!("How far everybody has to be for it to go away (the red box); 0: it never does", "A que distância todos têm de estar para ela ir embora (a caixa vermelha); 0: nunca vai"));
        if a.leave > 0.0 && a.leave < a.near + 1.0 {
            ui.colored_label(egui::Color32::from_rgb(240, 190, 90), tr!("Make it go farther away than it comes, or it will come and go all the time.", "Faça ela sair mais longe do que chega, ou ela vai chegar e sair o tempo todo."));
        }
    }
    if let Some(v) = view {
        if let Some(problem) = &v.problem {
            ui.colored_label(egui::Color32::LIGHT_RED, problem);
        } else if let Some(scene) = &v.scene {
            let size = v.size.map_or(Vec3::ZERO, |(lo, hi)| hi - lo);
            ui.label(egui::RichText::new(tr!("{} objects, {:.0} × {:.0} m", "{} objetos, {:.0} × {:.0} m", scene.entities.len(), size.x, size.z)).weak().small());
        } else {
            ui.label(egui::RichText::new(tr!("Reading it…", "Lendo…")).weak().small());
        }
    }
    ui.add_enabled_ui(!a.scene.is_empty(), |ui| open = ui.button(tr!("Open this scene", "Abrir esta cena")).clicked());
    ui.label(egui::RichText::new(tr!(
        "Its first camera and its sun stay out when this scene has its own.",
        "A primeira câmera e o sol dela ficam de fora quando esta cena tem os seus."
    )).weak().small());
    open
}
