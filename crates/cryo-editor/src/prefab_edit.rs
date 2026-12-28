//! Editing a prefab by itself: a double-click in Content opens it alone, in place of the scene,
//! which waits behind with its undo steps, its selection and its camera. Saving the prefab
//! updates every copy. A prefab placed inside another can be opened from there too.

use crate::app::{Pending, State, Tab, ACCENT};
use crate::prefab;
use crate::scene::Scene;
use eframe::egui::{self, RichText};

/// What was open before a prefab.
pub struct Behind {
    pub scene: Scene,
    pub scene_path: String,
    selected: Option<u64>,
    others: crate::select::Others,
    pub history: crate::history::History,
    cam: crate::viewport::EditorCamera,
    prefabs: crate::prefab_ui::PrefabCache,
    /// The top object of the prefab that is open in front.
    top: u64,
}

impl State {
    /// A prefab is open by itself, instead of a scene.
    pub fn editing_prefab(&self) -> bool {
        !self.behind.is_empty()
    }

    /// Opens a prefab file by itself.
    pub fn open_prefab(&mut self, rel: &str) {
        if self.playing() {
            self.info(tr!("Stop the game before opening a prefab.", "Pare o jogo antes de abrir um prefab."));
            return;
        }
        if self.scene_path == rel || self.behind.iter().any(|b| b.scene_path == rel) {
            self.info(tr!("{rel} is already open.", "{rel} já está aberto."));
            return;
        }
        let parts = match prefab::load_to_edit(&self.project_dir, rel) {
            Ok(p) => p,
            Err(e) => return self.error(format!("{rel}: {e}")),
        };
        self.finish_mesh_edit(true);
        self.leave_preview();
        self.note_changes();
        let mut scene = Scene::empty();
        scene.physics_engine = self.scene.physics_engine;
        let top = parts[0].id;
        // copies in the scenes know the parts by their number: one that was deleted is never
        // given again (the seconds since 1970 are always ahead)
        let now = std::time::SystemTime::now().duration_since(std::time::SystemTime::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        scene.next_id = (parts.iter().map(|e| e.id).max().unwrap_or(0) + 1).max(now);
        scene.entities = parts;
        let mut history = crate::history::History::default();
        history.reset(&scene, true);
        self.behind.push(Behind {
            scene: std::mem::replace(&mut self.scene, scene),
            scene_path: std::mem::replace(&mut self.scene_path, rel.to_string()),
            selected: self.selected.replace(top),
            others: std::mem::take(&mut self.others),
            history: std::mem::replace(&mut self.history, history),
            cam: std::mem::take(&mut self.cam),
            prefabs: std::mem::take(&mut self.prefabs),
            top,
        });
        self.frame_all();
        self.focus_tab = Some(Tab::Scene);
        self.info(tr!("Editing the prefab {rel}. Save with Ctrl+S to update every copy.", "Editando o prefab {rel}. Salve com Ctrl+S para atualizar todas as cópias."));
    }

    /// Goes back to what was open before the prefab, without saving it.
    pub fn leave_prefab(&mut self) {
        self.finish_mesh_edit(true);
        let Some(b) = self.behind.pop() else { return };
        self.scene = b.scene;
        self.scene_path = b.scene_path;
        self.selected = b.selected;
        self.others = b.others;
        self.history = b.history;
        self.cam = b.cam;
        self.prefabs = b.prefabs;
        self.drag = None;
        // the copies here follow what was saved
        self.watch_prefabs();
    }

    /// Goes back to the scene, whatever number of prefabs is open one inside the other. With
    /// `save`, false when one could not be saved: it stays open.
    pub fn leave_prefabs(&mut self, save: bool) -> bool {
        while self.editing_prefab() {
            self.finish_mesh_edit(true);
            self.note_changes();
            if save && self.history.dirty() {
                self.save_scene();
                if self.history.dirty() {
                    return false;
                }
            }
            self.leave_prefab();
        }
        true
    }

    /// Ctrl+S with a prefab open by itself.
    pub fn save_open_prefab(&mut self) {
        let Some(top) = self.behind.last().map(|b| b.top) else { return };
        self.keep_prefab_top();
        // what copies of other prefabs inside it changed goes with them
        self.refresh_prefab_overrides();
        let rel = self.scene_path.clone();
        let json = prefab::to_json(prefab::hierarchy(&self.scene.entities, top));
        if let Err(e) = crate::project::write_atomic(&self.project_dir.join(&rel), json) {
            return self.error(tr!("Could not save the prefab: {e}", "Não foi possível salvar o prefab: {e}"));
        }
        self.history.record(&self.scene);
        self.history.mark_saved();
        for b in &mut self.behind {
            b.prefabs.saved = true;
        }
        self.info(tr!("Prefab saved: {rel}. Every copy follows it.", "Prefab salvo: {rel}. Todas as cópias acompanham."));
    }

    /// A prefab has one top object: what is created beside it goes inside it.
    pub fn keep_prefab_top(&mut self) {
        let Some(top) = self.behind.last().map(|b| b.top) else { return };
        if self.scene.get(top).is_none() {
            return;
        }
        self.set_parent(top, None);
        let loose: Vec<u64> = self.scene.entities.iter().filter(|e| e.parent.is_none() && e.id != top).map(|e| e.id).collect();
        for id in loose {
            self.set_parent(id, Some(top));
        }
    }

    /// The top object of the prefab open by itself.
    pub fn prefab_top(&self) -> Option<u64> {
        self.behind.last().map(|b| b.top)
    }

    /// The bar over the Scene while a prefab is open by itself.
    pub fn prefab_edit_bar(&mut self, ui: &mut egui::Ui) {
        let Some(back) = self.behind.last().map(|b| b.scene_path.clone()) else { return };
        let name = |rel: &str| rel.rsplit('/').next().unwrap_or(rel).to_string();
        let star = if self.scene_dirty() { " *" } else { "" };
        let mut act = None;
        egui::Frame::popup(ui.style()).show(ui, |ui| {
            ui.horizontal(|ui| {
                if ui.button(tr!("◀ Back to {}", "◀ Voltar para {}", name(&back))).clicked() {
                    act = Some(false);
                }
                ui.label(RichText::new(format!("🔗 {}{star}", name(&self.scene_path))).color(crate::prefab_ui::PREFAB_BLUE).strong());
                let save = egui::Button::new(RichText::new(tr!("Save", "Salvar")).color(if star.is_empty() { ui.visuals().weak_text_color() } else { ACCENT }));
                if ui.add_enabled(!star.is_empty(), save).on_hover_text(tr!("Updates every copy (Ctrl+S)", "Atualiza todas as cópias (Ctrl+S)")).clicked() {
                    act = Some(true);
                }
            });
        });
        match act {
            Some(true) => self.save_scene(),
            Some(false) => self.ask(Pending::LeavePrefab),
            None => {}
        }
    }

    /// In place of the Scene settings, which a prefab does not have.
    pub fn prefab_note(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new(tr!("Prefab", "Prefab")).strong());
        ui.label(tr!(
            "This prefab is open by itself. The light, the sky and the physics of the game come from the scene it is placed in; the light here is only for editing.",
            "Este prefab está aberto sozinho. A luz, o céu e a física do jogo vêm da cena em que ele é colocado; a luz daqui é só para editar."
        ));
    }
}
