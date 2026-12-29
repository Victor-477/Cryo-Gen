//! File > Texts and languages: the table of the texts of the game (`texts.csv`, see `texts.rs`),
//! and in which language the game is played.

use crate::app::State;
use crate::i18n;
use crate::texts::{self, Found, Table, Texts, FILE};
use eframe::egui::{self, Color32, RichText};
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Instant, SystemTime};

/// The table of the open project, and its window.
#[derive(Default)]
pub struct GameTexts {
    pub open: bool,
    /// What the player reads.
    pub now: Rc<Table>,
    pub table: Texts,
    /// Which project it is of, and when its file was written.
    dir: PathBuf,
    written: Option<SystemTime>,
    looked: Option<Instant>,
    /// What the files of the game have, looked for when the window opens.
    found: Option<Vec<Found>>,
    /// Texts that a running game showed and the table does not have.
    seen: BTreeSet<String>,
    find: String,
    only_missing: bool,
}

impl GameTexts {
    fn written_now(&self) -> Option<SystemTime> {
        std::fs::metadata(self.dir.join(FILE)).and_then(|m| m.modified()).ok()
    }

    /// Texts of the files of the game that the table does not have.
    fn missing(&self) -> Vec<&Found> {
        let known: std::collections::HashSet<&str> = self.table.rows.iter().map(|r| r.text.as_str()).collect();
        self.found.iter().flatten().filter(|f| !known.contains(f.text.as_str())).collect()
    }

    fn add_missing(&mut self) -> usize {
        let new: Vec<String> = self.missing().into_iter().map(|f| f.text.clone()).collect();
        let n = self.table.add(new.iter().map(|t| t.as_str()));
        self.table.fill_ready();
        n
    }
}

impl State {
    /// The texts of the open project, read again when their file changed.
    pub fn read_texts(&mut self) {
        let t = &mut self.texts;
        if t.dir == self.project_dir && (t.looked.is_some_and(|l| l.elapsed().as_secs_f32() < 1.0) || t.written == t.written_now()) {
            return;
        }
        t.looked = Some(Instant::now());
        if t.dir != self.project_dir {
            *t = GameTexts { open: t.open, dir: self.project_dir.clone(), ..Default::default() };
        }
        t.written = t.written_now();
        t.table = Texts::load(&self.project_dir);
        self.choose_language();
    }

    /// The language the player reads: the one they chose, else (in an exported game) the one of
    /// their computer, or English when the game does not have that. In the editor, the language
    /// the game was written in.
    fn choose_language(&mut self) {
        let t = &self.texts.table;
        let chosen = self.settings.game_language.get(&crate::project::project_key(&self.project_dir)).and_then(|c| t.nearest(c));
        let code = chosen.or_else(|| {
            let system = if self.game_only { texts::of_the_system() } else { String::new() };
            t.nearest(&system).or_else(|| t.nearest("en").filter(|_| !system.is_empty()))
        });
        self.texts.now = Table::new(t, &code.or_else(|| t.codes().into_iter().next()).unwrap_or_default());
        if self.game_only && !self.texts.now.code.is_empty() {
            i18n::set_lang(self.texts.now.lang());
        }
        if let Some(p) = &mut self.play {
            p.rt.set_texts(self.texts.now.clone());
        }
    }

    /// The player chose a language, in the options or through a script.
    pub fn set_game_language(&mut self, code: &str) {
        if self.texts.now.code == code {
            return;
        }
        self.settings.game_language.insert(crate::project::project_key(&self.project_dir), code.to_string());
        self.settings.save();
        self.choose_language();
        self.reload_bindings();
        if let Some(p) = &mut self.play {
            p.rt.emit("language_changed", vec![cryo_lang::Value::text(&self.texts.now.code)]);
        }
    }

    /// The languages of the game, each with its own name, to choose one.
    pub fn language_choice(&mut self, ui: &mut egui::Ui) {
        ui.label(tr!("Language", "Idioma"));
        let mut chosen = None;
        ui.horizontal_wrapped(|ui| {
            for code in &self.texts.now.codes {
                if ui.selectable_label(self.texts.now.code == *code, name(ui.ctx(), code)).clicked() {
                    chosen = Some(code.clone());
                }
            }
        });
        if let Some(code) = chosen {
            self.set_game_language(&code);
        }
    }

    pub fn texts_window_ui(&mut self, ctx: &egui::Context) {
        self.read_texts();
        if self.playing() && !self.texts.table.languages.is_empty() {
            let new = self.texts.now.take_new();
            self.texts.seen.extend(new);
        }
        if !self.texts.open {
            self.texts.found = None;
            return;
        }
        // the letters that a font of the game brings can be read here too
        self.menu_look(ctx);
        if self.texts.found.is_none() {
            self.look_for_texts();
        }
        if self.texts.table.original.is_empty() {
            self.texts.table.original = i18n::lang().code().to_string();
        }
        let before = self.texts.table.clone();
        let mut open = true;
        let mut play_in = None;
        egui::Window::new(tr!("Texts and languages", "Textos e idiomas"))
            .open(&mut open)
            .default_size([860.0, 560.0])
            .default_pos(ctx.content_rect().center() - egui::vec2(430.0, 290.0))
            .show(ctx, |ui| {
                let t = &mut self.texts;
                ui.horizontal(|ui| {
                    ui.label(tr!("Written in", "Escrito em")).on_hover_text(tr!("The language of the texts as they are in the game", "O idioma dos textos como estão no jogo"));
                    let mut code = t.table.original.clone();
                    egui::ComboBox::from_id_salt("texts_original").selected_text(name(ctx, &code)).show_ui(ui, |ui| {
                        for c in texts::languages() {
                            ui.selectable_value(&mut code, c.to_string(), name(ctx, c));
                        }
                    });
                    if !t.table.languages.contains(&code) {
                        t.table.original = code;
                    }
                    ui.menu_button(tr!("➕ Language", "➕ Idioma"), |ui| {
                        let codes = t.table.codes();
                        egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                            for c in texts::languages().filter(|c| !codes.iter().any(|k| k == c)) {
                                if ui.button(name(ctx, c)).clicked() {
                                    let first = t.table.languages.is_empty();
                                    if first && t.table.rows.is_empty() && i18n::lang() == i18n::Lang::Pt {
                                        // as the spreadsheet programs of who writes 1,5 expect it
                                        t.table.separator = ';';
                                    }
                                    t.table.add_language(c);
                                    t.add_missing();
                                    t.found = None;
                                    ui.close();
                                }
                            }
                        });
                    });
                    if !t.table.languages.is_empty() {
                        ui.separator();
                        ui.label(tr!("Play in", "Jogar em")).on_hover_text(tr!("The language of the game when it is played here. In the exported game it is the one of the player's computer, until they choose another in Options.", "O idioma do jogo quando é jogado aqui. No jogo exportado é o do computador do jogador, até ele escolher outro em Opções."));
                        egui::ComboBox::from_id_salt("texts_play").selected_text(name(ctx, &t.now.code)).show_ui(ui, |ui| {
                            for c in t.table.codes() {
                                if ui.selectable_label(t.now.code == c, name(ctx, &c)).clicked() {
                                    play_in = Some(c);
                                }
                            }
                        });
                    }
                });
                if t.table.languages.is_empty() {
                    ui.add_space(8.0);
                    ui.label(tr!(
                        "This game is in one language. Add another, and the texts of its menus, HUD, scenes and scripts come here to be translated.",
                        "Este jogo está em um idioma. Adicione outro, e os textos dos menus, do HUD, das cenas e dos scripts vêm para cá para serem traduzidos."
                    ));
                    ui.label(RichText::new(tr!("Nothing changes in the scripts: they go on with the texts they have.", "Nada muda nos scripts: eles seguem com os textos que têm.")).small().weak());
                    return;
                }
                t.news_ui(ui);
                t.table_ui(ui);
            });
        self.texts.open = open;
        if self.texts.table != before {
            if let Err(e) = self.texts.table.save(&self.project_dir) {
                self.error(tr!("Could not save the texts: {e}", "Não foi possível salvar os textos: {e}"));
            }
            self.texts.written = self.texts.written_now();
            self.choose_language();
        }
        if let Some(code) = play_in {
            self.set_game_language(&code);
        }
    }

    fn look_for_texts(&mut self) {
        crate::project::invalidate_file_cache();
        let mut found = texts::collect(&self.project_dir);
        let list = &self.texts.table.languages;
        if list.iter().any(|l| Table::new(&self.texts.table, l).foreign()) {
            found.extend(texts::of_the_engine());
        }
        self.texts.found = Some(found);
    }
}

impl GameTexts {
    /// What the game has and the table does not.
    fn news_ui(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut self.find).hint_text(tr!("🔍 Find", "🔍 Localizar")).desired_width(170.0));
            ui.checkbox(&mut self.only_missing, tr!("Only without translation", "Só sem tradução"));
            let n = self.missing().len();
            if n > 0 {
                if ui.button(RichText::new(tr!("Add {n} new text(s) of the game", "Adicionar {n} texto(s) novo(s) do jogo")).color(crate::app::ACCENT)).clicked() {
                    self.add_missing();
                }
            } else if ui.button(tr!("⟳ Look for new texts", "⟳ Procurar textos novos")).on_hover_text(tr!("In the menus, the HUD, the RPG lists, the scenes, the prefabs and the scripts, as they were last saved", "Nos menus, no HUD, nas listas do RPG, nas cenas, nos prefabs e nos scripts, como foram salvos por último")).clicked() {
                self.found = None;
            }
        });
        self.seen.retain(|t| !self.table.rows.iter().any(|r| r.text == *t));
        if !self.seen.is_empty() {
            ui.horizontal_wrapped(|ui| {
                let some: Vec<String> = self.seen.iter().take(3).map(|t| format!("“{t}”")).collect();
                ui.label(RichText::new(tr!("Seen in the game, and not in the table: {} {}", "Vistos no jogo, e fora da tabela: {} {}", some.join(", "), if self.seen.len() > 3 { "…" } else { "" })).small());
                if ui.small_button(tr!("Add {}", "Adicionar {}", self.seen.len())).clicked() {
                    let seen = std::mem::take(&mut self.seen);
                    self.table.add(seen.iter().map(|t| t.as_str()));
                }
                if ui.small_button(tr!("Leave them", "Deixar")).clicked() {
                    self.seen.clear();
                }
            });
        }
    }

    fn table_ui(&mut self, ui: &mut egui::Ui) {
        let find = self.find.to_lowercase();
        let rows: Vec<usize> = self.table.rows.iter().enumerate().filter(|(_, r)| {
            (find.is_empty() || r.text.to_lowercase().contains(&find) || r.to.iter().any(|t| t.to_lowercase().contains(&find)))
                && (!self.only_missing || r.to.iter().any(|t| t.trim().is_empty()))
        }).map(|(i, _)| i).collect();
        let places: std::collections::HashMap<&str, &str> = self.found.iter().flatten().map(|f| (f.text.as_str(), f.place.as_str())).collect();
        let ctx = ui.ctx().clone();
        let n = self.table.languages.len() as f32;
        let wide = ((ui.available_width() - 60.0) / (n + 1.0) - 8.0).max(170.0);
        let (mut remove, mut gone) = (None, None);
        let high = ui.spacing().interact_size.y + 4.0;
        egui::ScrollArea::horizontal().show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.allocate_ui_with_layout([wide, high].into(), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.set_width(wide);
                    ui.label(RichText::new(tr!("{}: {} texts", "{}: {} textos", name(&ctx, &self.table.original), self.table.rows.len())).strong());
                });
                for (i, code) in self.table.languages.iter().enumerate() {
                    let done = self.table.done(i) * 100 / self.table.rows.len().max(1);
                    let unread = unreadable(&ctx, self.table.rows.iter().map(|r| r.to[i].as_str()));
                    ui.allocate_ui_with_layout([wide, high].into(), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.set_width(wide);
                        ui.label(RichText::new(format!("{} ({code})", name(&ctx, code))).strong());
                        ui.label(RichText::new(format!("{done} %")).weak());
                        if !unread.is_empty() {
                            ui.label(RichText::new("⚠").color(Color32::from_rgb(255, 190, 90))).on_hover_text(tr!(
                                "The fonts do not have these letters: {unread}\nPut a .ttf or .otf font that has them in the project and choose it in Game menus > Look > Text font.",
                                "As fontes não têm estas letras: {unread}\nPonha no projeto uma fonte .ttf ou .otf que as tenha e escolha-a em Menus do jogo > Aparência > Fonte dos textos."
                            ));
                        }
                        ui.menu_button("🗑", |ui| {
                            if ui.button(tr!("Remove {} and its translations", "Remover {} e suas traduções", name(&ctx, code))).clicked() {
                                gone = Some(i);
                                ui.close();
                            }
                        });
                    });
                }
            });
            ui.separator();
            egui::ScrollArea::vertical().auto_shrink([false, false]).max_height((ui.available_height() - 24.0).max(160.0)).show_rows(ui, high, rows.len(), |ui, range| {
                for i in range {
                    let row = &mut self.table.rows[rows[i]];
                    ui.push_id(&row.text, |ui| ui.horizontal(|ui| {
                        let place = places.get(row.text.as_str()).map_or_else(|| tr!("Not in the files of the game: seen while playing, or no longer used", "Não está nos arquivos do jogo: visto durante o jogo, ou não é mais usado"), |p| p.to_string());
                        let text = if places.contains_key(row.text.as_str()) { RichText::new(&row.text) } else { RichText::new(&row.text).italics().weak() };
                        ui.allocate_ui_with_layout([wide, high - 4.0].into(), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            ui.set_width(wide);
                            ui.add(egui::Label::new(text).truncate()).on_hover_text(format!("{}\n\n{place}", row.text));
                        });
                        for to in &mut row.to {
                            let missing = to.trim().is_empty();
                            let edit = egui::TextEdit::singleline(to).hint_text(if missing { tr!("(as in the game)", "(como no jogo)") } else { String::new() });
                            ui.add_sized([wide, high - 4.0], edit);
                        }
                        if ui.small_button("🗑").on_hover_text(tr!("Take this text out of the table", "Tirar este texto da tabela")).clicked() {
                            remove = Some(rows[i]);
                        }
                    }));
                }
            });
        });
        ui.label(RichText::new(tr!(
            "Saved in {FILE}, which any spreadsheet program opens. {{1}}, {{2}}… are the parts that change: keep them, in any order.",
            "Salvo em {FILE}, que qualquer programa de planilhas abre. {{1}}, {{2}}… são as partes que mudam: mantenha-as, em qualquer ordem."
        )).small().weak());
        if let Some(i) = remove {
            self.table.rows.remove(i);
        }
        if let Some(i) = gone {
            self.table.remove_language(i);
        }
    }
}

fn name(ctx: &egui::Context, code: &str) -> String {
    texts::name_of(code, |t| unreadable(ctx, [t]).is_empty())
}

/// The letters of some texts that no font has, a few of them.
fn unreadable<'a>(ctx: &egui::Context, texts: impl IntoIterator<Item = &'a str>) -> String {
    let mut chars: BTreeSet<char> = texts.into_iter().flat_map(|t| t.chars()).filter(|c| !c.is_ascii()).collect();
    let font = egui::FontId::proportional(13.0);
    ctx.fonts_mut(|f| chars.retain(|c| !f.has_glyph(&font, *c)));
    chars.into_iter().take(12).collect()
}
