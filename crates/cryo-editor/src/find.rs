//! Finding and replacing in scripts: Ctrl+F in the open one (the bar is in `script_ui.rs`),
//! Ctrl+Shift+F in all the ones of the project.

use crate::app::{State, ACCENT};
use crate::complete::Place;
use crate::script_ui::left_with;
use eframe::egui::{self, text::LayoutJob, Color32, FontId, Key, RichText, ScrollArea, TextFormat};
use std::ops::Range;
use std::time::Instant;

/// How many places a search shows.
const MOST: usize = 2000;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Query {
    pub what: String,
    /// Capital letters matter.
    pub case: bool,
    /// Only whole words.
    pub word: bool,
}

impl Query {
    /// Where it is in a text, from the first; the places never share letters.
    pub fn find(&self, text: &str) -> Vec<Range<usize>> {
        let Some(first) = self.what.chars().next() else { return vec![] };
        let same = |a: char, b: char| a == b || (!self.case && (a.eq_ignore_ascii_case(&b) || (!a.is_ascii() && a.to_lowercase().eq(b.to_lowercase()))));
        let letter = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
        let mut out = vec![];
        let mut done = 0;
        for (at, c) in text.char_indices() {
            if at < done || !same(c, first) {
                continue;
            }
            let mut rest = text[at..].chars();
            if !self.what.chars().all(|w| rest.next().is_some_and(|c| same(c, w))) {
                continue;
            }
            let end = text.len() - rest.as_str().len();
            let cut = |before: Option<char>, after: Option<char>| letter(before) && letter(after);
            let whole = !cut(text[..at].chars().last(), Some(c)) && !cut(text[..end].chars().last(), text[end..].chars().next());
            if self.word && !whole {
                continue;
            }
            out.push(at..end);
            done = end;
        }
        out
    }

    /// The text with every one of them replaced, and how many there were.
    pub fn replace(&self, text: &str, with: &str) -> (String, usize) {
        let found = self.find(text);
        let mut out = String::with_capacity(text.len());
        let mut done = 0;
        for r in &found {
            out += &text[done..r.start];
            out += with;
            done = r.end;
        }
        out += &text[done..];
        (out, found.len())
    }

    /// The two buttons of a search: capital letters and whole words.
    pub fn options_ui(&mut self, ui: &mut egui::Ui) {
        ui.toggle_value(&mut self.case, "Aa").on_hover_text(tr!("Capital letters matter", "Diferenciar maiúsculas de minúsculas"));
        ui.toggle_value(&mut self.word, "\"ab\"").on_hover_text(tr!("Only whole words", "Só palavras inteiras"));
    }
}

/// A place where the text of a search is.
#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    pub file: String,
    pub line: usize,
    pub at: Range<usize>,
    /// Its line, without the spaces around, and the part of it that was found.
    pub text: String,
    pub mark: Range<usize>,
}

/// The places of a search in a file.
pub fn hits(file: &str, text: &str, query: &Query) -> Vec<Hit> {
    let mut line = 1;
    let mut counted = 0;
    query
        .find(text)
        .into_iter()
        .map(|at| {
            line += text[counted..at.start].matches('\n').count();
            counted = at.start;
            let start = text[..at.start].rfind('\n').map_or(0, |n| n + 1);
            let end = text[at.start..].find('\n').map_or(text.len(), |n| at.start + n);
            let start = start + text[start..at.start].len() - text[start..at.start].trim_start().len();
            let shown = text[start..end].trim_end();
            let mark = (at.start - start).min(shown.len())..(at.end.min(end) - start).min(shown.len());
            Hit { file: file.into(), line, at, text: shown.to_string(), mark }
        })
        .collect()
}

/// The window of Ctrl+Shift+F.
#[derive(Default)]
pub struct FindAll {
    pub open: bool,
    pub query: Query,
    pub with: String,
    /// The field takes the keyboard on the next frame.
    pub focus: bool,
    pub hits: Vec<Hit>,
    looked: Option<(Query, Instant)>,
    /// What "Replace all" changed: the file, as it was and as it became.
    changed: Vec<(String, String, String)>,
}

impl State {
    /// Every script of the project with its text; the ones being edited as they are here.
    pub fn all_scripts(&self) -> Vec<(String, String)> {
        self.project_files(&[crate::project::SCRIPT_EXT])
            .into_iter()
            .filter_map(|file| {
                let text = self.open_text(&file).map(|t| t.to_string()).or_else(|| std::fs::read_to_string(self.project_dir.join(&file)).ok())?;
                Some((file, text))
            })
            .collect()
    }

    pub fn open_find_all(&mut self, what: Option<String>) {
        self.find_all.open = true;
        self.find_all.focus = true;
        if let Some(what) = what.filter(|w| !w.is_empty()) {
            self.find_all.query.what = what;
        }
    }

    fn look_everywhere(&mut self) {
        let f = &self.find_all;
        // (files change by themselves too: it looks again every second)
        let fresh = f.looked.as_ref().is_some_and(|(q, at)| *q == f.query && at.elapsed().as_secs_f32() < 1.0);
        if fresh {
            return;
        }
        let query = f.query.clone();
        let mut found = vec![];
        for (file, text) in self.all_scripts() {
            found.extend(hits(&file, &text, &query));
            if found.len() >= MOST {
                found.truncate(MOST);
                break;
            }
        }
        self.find_all.hits = found;
        self.find_all.looked = Some((query, Instant::now()));
    }

    /// Replaces in every script. The ones being edited keep the changes that were not saved.
    pub fn replace_everywhere(&mut self) {
        let (query, with) = (self.find_all.query.clone(), self.find_all.with.clone());
        let mut changed = vec![];
        let mut places = 0;
        for (file, text) in self.all_scripts() {
            let (new, n) = query.replace(&text, &with);
            if new != text && self.rewrite(&file, &new) {
                places += n;
                changed.push((file, text, new));
            }
        }
        let files = changed.len();
        self.info(tr!("Replaced {places} in {files} script(s).", "{places} trocas em {files} script(s)."));
        self.find_all.changed = changed;
        self.find_all.looked = None;
    }

    /// Puts back what "Replace all" changed, in the scripts that were not changed since.
    fn undo_replace(&mut self) {
        for (file, was, became) in std::mem::take(&mut self.find_all.changed) {
            let now = self.open_text(&file).map(|t| t.to_string()).or_else(|| std::fs::read_to_string(self.project_dir.join(&file)).ok());
            if now.as_ref() == Some(&became) {
                self.rewrite(&file, &was);
            } else {
                self.error(tr!("{file} was changed after the replacement: it was left as it is", "{file} mudou depois da troca: ficou como está"));
            }
        }
        self.find_all.looked = None;
    }

    pub fn find_all_ui(&mut self, ctx: &egui::Context) {
        if !self.find_all.open {
            return;
        }
        self.look_everywhere();
        let mut open = true;
        let mut go: Option<Hit> = None;
        let (mut replace, mut undo, mut close) = (false, false, false);
        let focus = std::mem::take(&mut self.find_all.focus);
        let id = egui::Id::new("find_all_what");
        let size = egui::vec2(620.0, 460.0);
        egui::Window::new(tr!("🔎 Find in scripts", "🔎 Localizar nos scripts"))
            .id(egui::Id::new("find_all"))
            .open(&mut open)
            .default_size(size)
            .default_pos(ctx.content_rect().center() - size / 2.0)
            .show(ctx, |ui| {
                let f = &mut self.find_all;
                ui.horizontal(|ui| {
                    let field = egui::TextEdit::singleline(&mut f.query.what).id(id).desired_width(260.0).hint_text(tr!("Find", "Localizar"));
                    let r = ui.add(field);
                    if focus {
                        r.request_focus();
                        crate::script_ui::select_all(ui.ctx(), id, &f.query.what);
                    }
                    if left_with(ui, &r, Key::Enter) {
                        go = f.hits.first().cloned();
                    }
                    close |= left_with(ui, &r, Key::Escape);
                    f.query.options_ui(ui);
                    let files = f.hits.chunk_by(|a, b| a.file == b.file).count();
                    let n = f.hits.len();
                    let more = if n >= MOST { "+" } else { "" };
                    if !f.query.what.is_empty() {
                        ui.label(RichText::new(tr!("{n}{more} in {files} file(s)", "{n}{more} em {files} arquivo(s)")).weak());
                    }
                });
                ui.horizontal(|ui| {
                    let r = ui.add(egui::TextEdit::singleline(&mut f.with).desired_width(260.0).hint_text(tr!("Replace with", "Trocar por")));
                    close |= left_with(ui, &r, Key::Escape);
                    let some = !f.hits.is_empty();
                    replace = ui.add_enabled(some, egui::Button::new(tr!("Replace all", "Trocar tudo"))).on_hover_text(tr!("In every script of the project", "Em todos os scripts do projeto")).clicked();
                    if !f.changed.is_empty() {
                        let files = f.changed.len();
                        undo = ui.button(tr!("↶ Undo ({files} files)", "↶ Desfazer ({files} arquivos)")).clicked();
                    }
                });
                ui.separator();
                // each file with its lines
                let mut rows: Vec<Result<&Hit, (&str, usize)>> = vec![];
                for group in f.hits.chunk_by(|a, b| a.file == b.file) {
                    rows.push(Err((&group[0].file, group.len())));
                    rows.extend(group.iter().map(Ok));
                }
                let font = FontId::monospace(12.5);
                let height = ui.text_style_height(&egui::TextStyle::Body).max(17.0);
                ScrollArea::both().auto_shrink([false, false]).show_rows(ui, height, rows.len(), |ui, range| {
                    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                    for row in &rows[range] {
                        match row {
                            Err((file, n)) => {
                                ui.label(RichText::new(format!("{file}  ({n})")).strong().color(ACCENT));
                            }
                            Ok(hit) => {
                                let mut job = LayoutJob::default();
                                let mut add = |text: &str, color: Color32, back: Color32| job.append(text, 0.0, TextFormat { font_id: font.clone(), color, background: back, ..Default::default() });
                                let plain = Color32::from_gray(205);
                                add(&format!("{:>5}  ", hit.line), Color32::from_gray(120), Color32::TRANSPARENT);
                                add(&hit.text[..hit.mark.start], plain, Color32::TRANSPARENT);
                                add(&hit.text[hit.mark.clone()], Color32::WHITE, Color32::from_rgb(110, 85, 25));
                                add(&hit.text[hit.mark.end..], plain, Color32::TRANSPARENT);
                                if ui.selectable_label(false, job).clicked() {
                                    go = Some((*hit).clone());
                                }
                            }
                        }
                    }
                });
            });
        if !open || close {
            self.find_all.open = false;
        }
        if replace {
            self.replace_everywhere();
        }
        if undo {
            self.undo_replace();
        }
        if let Some(hit) = go {
            let len = hit.at.len();
            self.go_to_place(&Place { file: Some(hit.file), at: hit.at.start }, len);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn q(what: &str, case: bool, word: bool) -> Query {
        Query { what: what.into(), case, word }
    }

    #[test]
    fn finds_words_whatever_the_letters() {
        let text = "Player player players PLAYER_1 ação AÇÃO";
        let found = |query: Query| -> Vec<&str> { query.find(text).into_iter().map(|r| &text[r]).collect() };
        assert_eq!(found(q("player", false, false)), ["Player", "player", "player", "PLAYER"]);
        assert_eq!(found(q("player", true, false)), ["player", "player"]);
        assert_eq!(found(q("player", false, true)), ["Player", "player"]);
        assert_eq!(found(q("ação", false, false)), ["ação", "AÇÃO"]);
        assert!(found(q("", false, false)).is_empty() && found(q("zzz", false, false)).is_empty());
        assert_eq!(q("aa", false, false).find("aaaaa"), [0..2, 2..4]);
        assert_eq!(q("(", false, true).find("f(x)"), [1..2], "a sign is always whole");
        assert_eq!(q("on x() {\n", true, false).find("on x() {\n}").len(), 1);
    }

    #[test]
    fn replaces_all_of_them() {
        assert_eq!(q("hp", false, true).replace("hp = hp + HP_max", "life"), ("life = life + HP_max".into(), 2));
        assert_eq!(q("a", false, false).replace("aaa", "aa"), ("aaaaaa".into(), 3), "what was put is not looked at again");
        assert_eq!(q("x", false, false).replace("é", "y"), ("é".into(), 0));
    }

    #[test]
    fn each_place_shows_its_line() {
        let text = "script A {\n    on hurt() {  \n        emit(\"hurt\")\n    }\n}";
        let h = hits("scripts/A.cryo", text, &q("hurt", false, false));
        assert_eq!(h.iter().map(|h| (h.line, h.text.as_str(), &h.text[h.mark.clone()])).collect::<Vec<_>>(), [(2, "on hurt() {", "hurt"), (3, "emit(\"hurt\")", "hurt")]);
        assert_eq!(&text[h[1].at.clone()], "hurt");
        // one that goes over the end of its line, or is only spaces
        assert_eq!(hits("a", text, &q("{  \n", true, false))[0].mark, 10..11);
        assert_eq!(hits("a", "x  \ny", &q("  ", true, false))[0].mark, 1..1);
    }
}
