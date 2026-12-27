//! File > Project settings: the title, icon, version and first scene of the game (kept in
//! `project.json`), and exporting it.

use crate::app::{State, Tab};
use crate::project::{self, ProjectFile, PROJECT_FILE};
use eframe::egui::{self, RichText};
#[cfg(not(test))]
use rfd::FileDialog;
#[cfg(test)]
use crate::app::tests::FileDialog;

/// The window's copy of the settings.
#[derive(Default)]
pub struct ProjectWindow {
    pub open: bool,
    /// Which project it shows; read again when another one is opened.
    dir: std::path::PathBuf,
    info: ProjectFile,
    saved: ProjectFile,
}

impl State {
    /// The settings of the open project, as they are in the window or on disk.
    pub fn project_info(&mut self) -> &mut ProjectFile {
        let w = &mut self.project_window;
        if w.dir != self.project_dir {
            w.dir = self.project_dir.clone();
            w.info = ProjectFile::load(&w.dir);
            w.saved = w.info.clone();
        }
        &mut w.info
    }

    /// Writes the settings when they changed.
    pub fn save_project_info(&mut self) {
        self.project_info();
        let w = &mut self.project_window;
        if w.info == w.saved {
            return;
        }
        w.saved = w.info.clone();
        let done = w.info.save(&w.dir);
        if let Err(e) = done {
            self.error(tr!("Error saving {PROJECT_FILE}: {e}", "Erro ao salvar {PROJECT_FILE}: {e}"));
        }
    }

    pub fn project_window_ui(&mut self, ctx: &egui::Context) {
        if !self.project_window.open {
            return;
        }
        let scenes = project::list_files(&self.project_dir, project::SCENE_EXT);
        let images = self.project_files(&["png", "jpg", "jpeg"]);
        let folder = ProjectFile::default().title_in(&self.project_dir);
        let icon = self.project_info().icon.clone();
        let picture = if icon.is_empty() { None } else { self.picture(ctx, &icon) };
        let open_scene = self.scene_path.clone();
        self.project_info();
        let mut open = true;
        let mut export = None;
        egui::Window::new(tr!("Project settings", "Configurações do projeto"))
            .open(&mut open)
            .default_width(460.0)
            .default_pos(ctx.content_rect().center() - egui::vec2(230.0, 180.0))
            .resizable(false)
            .collapsible(false)
            .show(ctx, |ui| {
                let p = &mut self.project_window.info;
                let text = |ui: &mut egui::Ui, value: &mut String, hint: &str| {
                    ui.add(egui::TextEdit::singleline(value).hint_text(hint).desired_width(260.0))
                };
                egui::Grid::new("project_settings").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                    ui.label(tr!("Title", "Título"));
                    text(ui, &mut p.title, &folder).on_hover_text(tr!("Of the window and of the exported program. Players' saves are kept under it.", "Da janela e do programa exportado. Os jogos salvos dos jogadores ficam sob ele."));
                    ui.end_row();
                    ui.label(tr!("Version", "Versão"));
                    text(ui, &mut p.version, "1.0");
                    ui.end_row();
                    ui.label(tr!("Author", "Autor"));
                    text(ui, &mut p.author, "");
                    ui.end_row();
                    ui.label(tr!("First scene", "Cena inicial")).on_hover_text(tr!("Where the game starts, whatever scene is open here when you export.", "Onde o jogo começa, qualquer que seja a cena aberta aqui ao exportar."));
                    ui.horizontal(|ui| {
                        let shown = if p.start_scene.is_empty() { tr!("(the first of the list)", "(a primeira da lista)").to_string() } else { p.start_scene.clone() };
                        egui::ComboBox::from_id_salt("start_scene").width(200.0).selected_text(shown).show_ui(ui, |ui| {
                            ui.selectable_value(&mut p.start_scene, String::new(), tr!("(the first of the list)", "(a primeira da lista)"));
                            for s in &scenes {
                                ui.selectable_value(&mut p.start_scene, s.clone(), s);
                            }
                        });
                        if ui.button(tr!("The open one", "A aberta")).clicked() {
                            p.start_scene = open_scene.clone();
                        }
                    });
                    ui.end_row();
                    ui.label(tr!("Icon", "Ícone")).on_hover_text(tr!("A square PNG, 256 x 256 or larger, of the project. Shown by the window, and by the program on Windows and macOS.", "Um PNG quadrado do projeto, de 256 x 256 ou mais. Aparece na janela e no programa, no Windows e no macOS."));
                    ui.horizontal(|ui| {
                        if let Some(t) = picture {
                            ui.image((t, egui::vec2(32.0, 32.0)));
                        }
                        let shown = if p.icon.is_empty() { tr!("(Cryo's)", "(o da Cryo)").to_string() } else { p.icon.clone() };
                        egui::ComboBox::from_id_salt("project_icon").width(200.0).selected_text(shown).show_ui(ui, |ui| {
                            ui.selectable_value(&mut p.icon, String::new(), tr!("(Cryo's)", "(o da Cryo)"));
                            for s in &images {
                                ui.selectable_value(&mut p.icon, s.clone(), s);
                            }
                        });
                    });
                    ui.end_row();
                });
                ui.add_space(4.0);
                ui.label(RichText::new(tr!("Saved in {PROJECT_FILE}.", "Salvo em {PROJECT_FILE}.")).small().weak());
                ui.separator();
                ui.horizontal(|ui| {
                    if ui.button(RichText::new(tr!("Export game…", "Exportar jogo…")).strong()).clicked() {
                        export = Some(false);
                    }
                    if ui.button(tr!("For another system…", "Para outro sistema…")).clicked() {
                        export = Some(true);
                    }
                });
            });
        self.project_window.open = open;
        // (not at each letter)
        if !ctx.egui_wants_keyboard_input() || !open || export.is_some() {
            self.save_project_info();
        }
        if let Some(other) = export {
            self.export_with(other);
        }
    }

    /// Exports the game. `other_system`: first asks for the engine program of the system to
    /// export for.
    pub fn export_with(&mut self, other_system: bool) {
        self.save_all_for_export();
        let runtime = if other_system {
            let picked = FileDialog::new()
                .set_title(tr!(
                    "Choose the `cryo` program downloaded for the other system (cryo.exe, or cryo from the Linux or macOS download)",
                    "Escolha o programa `cryo` baixado para o outro sistema (cryo.exe, ou cryo do download de Linux ou macOS)"
                ))
                .pick_file();
            match picked {
                Some(p) => Some(p),
                None => return,
            }
        } else {
            None
        };
        let Some(dest) = FileDialog::new().set_title(tr!("Choose where to save the exported game", "Escolha onde salvar o jogo exportado")).pick_folder()
        else {
            return;
        };
        self.export_to(&dest, runtime.as_deref());
    }

    fn save_all_for_export(&mut self) {
        if self.editor.dirty() {
            self.save_script();
        }
        self.leave_prefabs(true);
        if self.scene_dirty() {
            self.save_scene();
        }
        // which scene starts the game is a choice: the first time, the one that is open
        let scenes = project::list_files(&self.project_dir, project::SCENE_EXT).len();
        let open = self.scene_path.clone();
        let info = self.project_info();
        if info.start_scene.is_empty() && scenes > 1 {
            info.start_scene = open;
        }
        self.save_project_info();
    }

    pub fn export_to(&mut self, dest: &std::path::Path, runtime: Option<&std::path::Path>) {
        self.save_all_for_export();
        match project::export_project(&self.project_dir, dest, runtime) {
            Ok(out) => {
                let scene = self.project_info().clone().first_scene(&self.project_dir).unwrap_or_default();
                self.info(tr!("Game exported: {} (starts on {scene})", "Jogo exportado: {} (começa em {scene})", out.display()));
                self.focus_tab = Some(Tab::Console);
            }
            Err(e) => self.error(e),
        }
    }
}
