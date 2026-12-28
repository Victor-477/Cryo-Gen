//! A copy of the work that is not saved yet, kept in `.cryo/autosave.json` of the project: every
//! two minutes and when Play starts. If the editor stops without the user closing it (a crash,
//! a power cut), the next time the project is opened it offers that work back.

use crate::app::State;
use crate::mesh_edit::EditMesh;
use crate::scene::Scene;
use eframe::egui::{self, RichText};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::time::{Instant, SystemTime};

/// Seconds between copies.
const EVERY: f32 = 120.0;

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
pub struct Copy {
    /// Seconds since 1970.
    time: u64,
    /// Files of the project and what they would have if saved.
    scene: Option<(String, String)>,
    /// Prefabs open by themselves over the scene, one inside the other.
    prefabs: Vec<(String, String)>,
    scripts: Vec<(String, String)>,
    /// (what versions before 0.27 wrote)
    #[serde(skip_serializing)]
    script: Option<(String, String)>,
    /// The mesh being modelled, and the entity it is on.
    mesh: Option<(u64, EditMesh)>,
    /// The entity whose terrain is being edited (there is a copy of its files beside this one).
    terrain: Option<u64>,
}

#[derive(Default)]
pub struct Autosave {
    last: Option<Instant>,
    /// Work found when the project was opened, waiting for an answer.
    pub found: Option<Copy>,
}

impl State {
    fn autosave_file(&self) -> PathBuf {
        self.project_dir.join(".cryo").join("autosave.json")
    }

    /// Writes the copy when it is time, and deletes it when there is nothing left to save.
    pub fn autosave(&mut self, now: bool) {
        if self.game_only || self.autosaved.found.is_some() {
            return;
        }
        let dirty = self.history.dirty() || !self.dirty_scripts().is_empty() || self.mesh_changes().is_some() || self.terrain_changes().is_some() || self.behind.iter().any(|b| b.history.dirty());
        if !dirty {
            if self.autosaved.last.take().is_some() {
                std::fs::remove_file(self.autosave_file()).ok();
            }
            return;
        }
        // the first copy comes one interval after the first change (the editor sleeps when
        // nobody touches it, so it asks to be woken)
        let last = *self.autosaved.last.get_or_insert_with(Instant::now);
        if self.playing() || (!now && last.elapsed().as_secs_f32() < EVERY) {
            return;
        }
        self.autosaved.last = Some(Instant::now());
        self.at_rest(State::write_autosave);
    }

    fn write_autosave(&mut self) {
        // what is open, from the scene to the prefab in front (a mesh needs where it is, to be
        // edited again)
        let front_changed = self.history.dirty() || self.mesh_changes().is_some() || self.terrain_changes().is_some();
        let mut open: Vec<(&String, &Scene, bool)> = self.behind.iter().map(|b| (&b.scene_path, &b.scene, b.history.dirty())).collect();
        open.push((&self.scene_path, &self.scene, front_changed));
        let mut layers = open.into_iter().map(|(path, scene, changed)| changed.then(|| (path.clone(), scene.to_json())));
        let copy = Copy {
            time: SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0),
            scene: layers.next().flatten(),
            prefabs: layers.flatten().collect(),
            scripts: self.dirty_scripts().into_iter().filter_map(|f| Some((f.clone(), self.open_text(&f)?.to_string()))).collect(),
            script: None,
            mesh: self.mesh_changes().map(|(id, m)| (id, m.clone())),
            terrain: self.copy_terrain(),
        };
        let file = self.autosave_file();
        let done = file.parent().map(std::fs::create_dir_all).unwrap_or(Ok(())).and_then(|_| {
            crate::project::write_atomic(&file, serde_json::to_string(&copy).unwrap_or_default())
        });
        if let Err(e) = done {
            self.error(tr!("Could not keep a copy of the unsaved work: {e}", "Não foi possível guardar uma cópia do trabalho não salvo: {e}"));
        }
    }

    /// The project was closed knowing what was not saved. A copy still waiting for an answer
    /// stays for the next time.
    pub fn forget_autosave(&mut self) {
        let waiting = std::mem::take(&mut self.autosaved).found.is_some();
        if !self.game_only && !waiting {
            std::fs::remove_file(self.autosave_file()).ok();
        }
    }

    /// After opening a project: is there work the last session did not save?
    pub fn look_for_autosave(&mut self) {
        self.autosaved = Autosave::default();
        let Ok(text) = std::fs::read_to_string(self.autosave_file()) else { return };
        let Ok(mut copy) = serde_json::from_str::<Copy>(&text) else { return };
        // what reached the disk some other way is not news
        let same = |(p, t): &(String, String)| std::fs::read_to_string(self.project_dir.join(p)).ok().as_ref() == Some(t);
        if copy.scene.as_ref().is_some_and(same) && copy.mesh.is_none() && copy.terrain.is_none() {
            copy.scene = None;
        }
        copy.scripts.extend(copy.script.take());
        copy.scripts.retain(|s| !same(s));
        if copy.scene.is_none() && copy.scripts.is_empty() && copy.prefabs.is_empty() {
            std::fs::remove_file(self.autosave_file()).ok();
            return;
        }
        self.autosaved.found = Some(copy);
    }

    /// Opens the recovered work, as changes not saved yet, or throws it away.
    pub fn answer_autosave(&mut self, take: bool) {
        let Some(copy) = self.autosaved.found.take() else { return };
        if !take {
            return self.forget_autosave();
        }
        self.leave_preview();
        if let Some((path, json)) = copy.scene {
            match Scene::from_json(&json) {
                Ok(scene) => {
                    self.scene = scene;
                    self.scene_path = path;
                    self.selected = None;
                    self.sync_prefabs_on_open();
                    self.history.reset(&self.scene, false);
                }
                Err(e) => self.error(e),
            }
        }
        for (path, json) in copy.prefabs {
            self.open_prefab(&path);
            if let (true, Ok(scene)) = (self.scene_path == path, Scene::from_json(&json)) {
                self.scene = scene;
                self.history.reset(&self.scene, false);
            }
        }
        for (path, text) in copy.scripts {
            self.recover_script(&path, text);
        }
        if let Some((id, mesh)) = copy.mesh {
            self.resume_mesh_edit(id, mesh);
        }
        if let Some(id) = copy.terrain {
            self.resume_terrain_edit(id);
        }
        self.autosaved.last = Some(Instant::now());
        self.info(tr!("Recovered. Save with Ctrl+S to keep it.", "Recuperado. Salve com Ctrl+S para manter."));
    }

    pub fn autosave_ui(&mut self, ctx: &egui::Context) {
        if let Some(last) = self.autosaved.last {
            let left = (EVERY - last.elapsed().as_secs_f32()).clamp(1.0, EVERY);
            ctx.request_repaint_after(std::time::Duration::from_secs_f32(left));
        }
        let Some(copy) = &self.autosaved.found else { return };
        let ago = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0).saturating_sub(copy.time);
        let ago = match ago {
            0..=119 => tr!("a moment ago", "agora há pouco"),
            120..=7199 => tr!("{} minutes ago", "há {} minutos", ago / 60),
            7200..=172_799 => tr!("{} hours ago", "há {} horas", ago / 3600),
            _ => tr!("{} days ago", "há {} dias", ago / 86_400),
        };
        let mut files: Vec<String> = copy.scene.iter().chain(&copy.prefabs).chain(&copy.scripts).map(|f| f.0.clone()).collect();
        if copy.mesh.is_some() {
            files.push(tr!("the mesh being edited", "a malha em edição").to_string());
        }
        if copy.terrain.is_some() {
            files.push(tr!("the terrain being edited", "o terreno em edição"));
        }
        let mut answer = None;
        // (it stays until answered: Esc or a click outside must not throw work away)
        egui::Modal::new(egui::Id::new("autosave")).show(ctx, |ui| {
            ui.set_width(380.0);
            ui.heading(tr!("Recover unsaved work?", "Recuperar trabalho não salvo?"));
            ui.add_space(4.0);
            ui.label(tr!("The editor closed before this was saved. There is a copy from {ago}:", "O editor fechou antes de isto ser salvo. Há uma cópia de {ago}:"));
            for f in &files {
                ui.label(RichText::new(format!("• {f}")).strong());
            }
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ui.button(RichText::new(tr!("Recover", "Recuperar")).strong()).clicked() {
                    answer = Some(true);
                }
                if ui.button(tr!("Discard", "Descartar")).clicked() {
                    answer = Some(false);
                }
            });
        });
        if let Some(a) = answer {
            self.answer_autosave(a);
        }
    }
}
