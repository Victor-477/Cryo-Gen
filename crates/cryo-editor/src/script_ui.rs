//! The Script tab: the scripts that are open, the text being written and what helps to write it
//! (what fits at the cursor, what each thing is, where it was declared, finding, breakpoints).

use crate::app::{Pending, State, Tab};
use crate::runtime::{log, LogLevel};
use crate::complete::{CallHelp, Choice, Icon, Place, Spot, Want};
use crate::find::Query;
use crate::highlight::{highlight, Kind};
use crate::outline::{Outline, What};
use crate::typing::{self, Change, Edit};
use cryo_lang::CryoError;
use eframe::egui::{
    self,
    text::{CCursor, CCursorRange, LayoutJob},
    text_edit::TextEditState,
    vec2, Align2, Color32, Event, FontId, Id, Key, Modifiers, Pos2, Rect, RichText, ScrollArea, Sense, Shape, Stroke, TextFormat,
};
use std::ops::Range;
use std::sync::Arc;
use std::time::Instant;

const RED: Color32 = Color32::from_rgb(240, 110, 110);
const YELLOW: Color32 = Color32::from_rgb(250, 210, 100);
const STOP: Color32 = Color32::from_rgb(235, 70, 70);
/// Seconds the pointer rests on a name before it is explained.
const REST: f64 = 0.35;
/// How many suggestions show at once.
const ROWS: usize = 9;

/// A script open in the editor.
#[derive(Default)]
pub struct ScriptEditor {
    pub path: Option<String>,
    pub text: String,
    /// What the file has.
    pub saved: String,
    /// What is certainly wrong in it, and in the files it uses.
    pub problems: Vec<CryoError>,
    /// The lines where the debugger can stop. Empty when the script has a mistake.
    stops: Vec<usize>,
    /// What is known of the text, as it was when it was last looked at.
    outline: Outline,
    /// What changed since it was saved: the game that is running has the lines of that text.
    edits: Vec<Edit>,
    /// Another program wrote the file while there was work here: what it has now (see `read`).
    outside: Option<(String, bool)>,
    /// The lines of the file end as in Windows.
    crlf: bool,
    /// The text with its colours.
    colors: LayoutJob,
    /// Each time it is opened, the cursor and what can be undone begin again.
    opened: u64,
}

/// The text of a script with only `\n` at the end of its lines, and whether it had others.
fn read(dir: &std::path::Path, file: &str) -> std::io::Result<(String, bool)> {
    let text = std::fs::read_to_string(dir.join(file))?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let crlf = text.contains("\r\n");
    Ok((text.replace("\r\n", "\n"), crlf))
}

/// The coloured text of a script in its place.
fn lay_out(ui: &egui::Ui, colors: &mut LayoutJob, text: &str, font: &FontId) -> Arc<egui::Galley> {
    if colors.text != text || colors.sections.is_empty() {
        *colors = highlight(text, font.clone());
        colors.wrap.max_width = f32::INFINITY;
    }
    ui.fonts_mut(|f| f.layout_job(colors.clone()))
}

impl ScriptEditor {
    pub fn dirty(&self) -> bool {
        self.text != self.saved
    }

    /// The field where it is written.
    fn id(&self) -> Id {
        Id::new(("script", &self.path, self.opened))
    }

    /// The line of the saved text that is now in another place, or the other way.
    fn line_here(&self, saved: usize) -> Option<usize> {
        typing::line_after_all(&self.edits, &self.saved, &self.text, saved)
    }

    fn line_saved(&self, here: usize) -> Option<usize> {
        typing::line_before_all(&self.edits, &self.saved, &self.text, here)
    }
}

/// The list of what fits at the cursor.
struct Popup {
    spot: Spot,
    choices: Vec<Choice>,
    /// The chosen one, and the first on screen.
    at: usize,
    top: usize,
    /// It is what was being typed, or the user went to it: Enter takes it.
    sure: bool,
}

/// Finding in the open script.
#[derive(Default)]
struct Find {
    open: bool,
    query: Query,
    with: String,
    replacing: bool,
    /// The field takes the keyboard on the next frame.
    focus: bool,
    hits: Vec<Range<usize>>,
    /// The one it went to (the code forgets what is selected when it loses the keyboard).
    at: Option<Range<usize>>,
    /// What was looked for, and in which text.
    looked: Option<(Query, String)>,
}

/// A breakpoint that only stops when something is true.
struct Condition {
    file: String,
    line: usize,
    text: String,
    /// The window has just opened: its field takes the keyboard.
    new: bool,
}

/// What goes on around the text of the front script.
#[derive(Default)]
pub struct Code {
    popup: Option<Popup>,
    /// What the call around the cursor takes is showing.
    call: bool,
    find: Find,
    /// The number being written of "go to line".
    go_line: Option<String>,
    /// The condition being written of a breakpoint.
    condition: Option<Condition>,
    /// Keys that wait for the next frame: the ones before them move the cursor first.
    later: Vec<Event>,
    /// The letter typed in this frame.
    typed: Option<char>,
    /// What to select in the front script, and show.
    jump: Option<Range<usize>>,
    /// The code, or a field that belongs to it, has the keyboard.
    focus: bool,
    /// The name the pointer rests on, and since when.
    hover: Option<(usize, f64)>,
    /// Where "go to definition" was used, to come back.
    back: Vec<Place>,
    watched: Option<Instant>,
    opened: u64,
}

fn byte_of(text: &str, chars: usize) -> usize {
    text.char_indices().nth(chars).map_or(text.len(), |c| c.0)
}

fn char_of(text: &str, byte: usize) -> CCursor {
    CCursor::new(text.char_indices().take_while(|c| c.0 < byte).count())
}

/// Selects everything in a text field.
pub fn select_all(ctx: &egui::Context, id: Id, text: &str) {
    let mut state = TextEditState::load(ctx, id).unwrap_or_default();
    state.cursor.set_char_range(Some(CCursorRange::two(CCursor::new(0), char_of(text, text.len()))));
    state.store(ctx, id);
}

/// Was this key what made a field be left? The code, which may get the keyboard back in this
/// same frame, does not see it.
pub fn left_with(ui: &egui::Ui, r: &egui::Response, key: Key) -> bool {
    r.lost_focus()
        && ui.input_mut(|i| {
            let n = i.events.len();
            i.events.retain(|e| !matches!(e, Event::Key { key: k, pressed: true, .. } if *k == key));
            i.events.len() < n
        })
}

/// Keys that move the cursor of a text field or change its text.
fn acts(ev: &Event) -> bool {
    match ev {
        Event::Text(_) | Event::Paste(_) | Event::Cut | Event::Copy | Event::Ime(_) => true,
        Event::Key { key, pressed: true, modifiers, .. } => {
            modifiers.any() && !modifiers.shift_only()
                || matches!(key, Key::Enter | Key::Tab | Key::Backspace | Key::Delete | Key::Escape | Key::Home | Key::End | Key::PageUp | Key::PageDown)
                || matches!(key, Key::ArrowUp | Key::ArrowDown | Key::ArrowLeft | Key::ArrowRight)
        }
        _ => false,
    }
}

/// What was done with a key.
enum Did {
    /// It is for the text field.
    Nothing,
    It,
    /// It has to wait for the ones before it.
    Later,
}

// ------------------------------------------------------------------
// The scripts that are open
// ------------------------------------------------------------------
impl State {
    /// The one in front and the others.
    pub fn open_scripts(&self) -> impl Iterator<Item = &ScriptEditor> {
        std::iter::once(&self.editor).chain(&self.scripts)
    }

    fn script(&self, file: &str) -> Option<&ScriptEditor> {
        self.open_scripts().find(|s| s.path.as_deref() == Some(file))
    }

    /// The text of a script as it is in the editor, if it is open.
    pub fn open_text(&self, file: &str) -> Option<&str> {
        self.script(file).map(|s| s.text.as_str())
    }

    /// The open scripts with changes that were not saved.
    pub fn dirty_scripts(&self) -> Vec<String> {
        self.script_tabs.iter().filter(|f| self.script(f).is_some_and(|s| s.dirty())).cloned().collect()
    }

    /// Does something with a script as if it were the front one.
    fn with_script<T>(&mut self, file: &str, act: impl FnOnce(&mut State) -> T) -> Option<T> {
        if self.editor.path.as_deref() == Some(file) {
            return Some(act(self));
        }
        let i = self.scripts.iter().position(|s| s.path.as_deref() == Some(file))?;
        std::mem::swap(&mut self.editor, &mut self.scripts[i]);
        let done = act(self);
        std::mem::swap(&mut self.editor, &mut self.scripts[i]);
        Some(done)
    }

    /// Shows a script in the Script tab, opening it if it is not open.
    pub fn open_script(&mut self, rel: &str) {
        if self.bring_script(rel) {
            self.focus_tab = Some(Tab::Script);
        }
    }

    /// Puts a script in front of the others.
    fn bring_script(&mut self, rel: &str) -> bool {
        if self.editor.path.as_deref() == Some(rel) {
            return true;
        }
        if let Some(i) = self.scripts.iter().position(|s| s.path.as_deref() == Some(rel)) {
            std::mem::swap(&mut self.editor, &mut self.scripts[i]);
        } else {
            let (text, crlf) = match read(&self.project_dir, rel) {
                Ok(t) => t,
                Err(e) => {
                    self.error(tr!("Could not open {rel}: {e}", "Não foi possível abrir {rel}: {e}"));
                    return false;
                }
            };
            self.put_script(rel, text.clone(), text, crlf);
        }
        self.forget_code();
        self.check_script();
        true
    }

    /// Opens a script with this text in front of the others.
    fn put_script(&mut self, rel: &str, text: String, saved: String, crlf: bool) {
        self.code.opened += 1;
        let outline = Outline::new(&saved); // (what was not saved counts as changed)
        let new = ScriptEditor { path: Some(rel.to_string()), text, saved, crlf, outline, opened: self.code.opened, ..Default::default() };
        let old = std::mem::replace(&mut self.editor, new);
        let place = self.script_tabs.iter().position(|t| Some(t) == old.path.as_ref()).map_or(self.script_tabs.len(), |i| i + 1);
        self.script_tabs.insert(place, rel.to_string());
        if old.path.is_some() {
            self.scripts.push(old);
        }
    }

    /// Opens a script with work that was not saved (what the last session left).
    pub fn recover_script(&mut self, rel: &str, text: String) {
        // (the file may be gone: then all of it is new)
        let (saved, crlf) = read(&self.project_dir, rel).unwrap_or_default();
        self.drop_script(rel);
        self.put_script(rel, text, saved, crlf);
        self.forget_code();
        self.check_script();
    }

    /// Closes a script, whatever is in it.
    pub fn drop_script(&mut self, rel: &str) {
        let Some(tab) = self.script_tabs.iter().position(|t| t == rel) else { return };
        self.script_tabs.remove(tab);
        if self.editor.path.as_deref() != Some(rel) {
            self.scripts.retain(|s| s.path.as_deref() != Some(rel));
            return;
        }
        self.editor = ScriptEditor::default();
        self.forget_code();
        // the one beside it comes to the front
        if let Some(next) = self.script_tabs.get(tab).or(self.script_tabs.last()) {
            if let Some(i) = self.scripts.iter().position(|s| s.path.as_ref() == Some(next)) {
                self.editor = self.scripts.remove(i);
                self.check_script();
            }
        }
    }

    pub fn close_all_scripts(&mut self) {
        self.editor = ScriptEditor::default();
        self.scripts.clear();
        self.script_tabs.clear();
        self.code = Code { opened: self.code.opened, ..Default::default() };
        self.find_all = Default::default();
    }

    /// What was showing around the text goes away with it.
    fn forget_code(&mut self) {
        self.code.popup = None;
        self.code.call = false;
        self.code.jump = None;
        self.code.hover = None;
        self.code.later.clear();
        self.code.typed = None;
    }

    /// The text of the front script changed (the cursor is a byte of it): the breakpoints go
    /// with their lines.
    fn script_changed(&mut self, cursor: Option<usize>) -> bool {
        let e = &mut self.editor;
        let Some(path) = &e.path else { return false };
        let old = e.outline.src();
        let Some(edit) = Edit::between(old, &e.text, cursor) else { return false };
        if let Some(set) = self.breakpoints.get_mut(path) {
            let moved = std::mem::take(set).into_iter().filter_map(|(line, when)| Some((edit.line_after(old, &e.text, line)?, when)));
            *set = moved.collect();
            if set.is_empty() {
                self.breakpoints.remove(path);
            }
        }
        match e.edits.last_mut() {
            // what is typed letter by letter is one change
            Some(last) if edit.was == 0 && edit.at == last.at + last.now => last.now += edit.now,
            _ => e.edits.push(edit),
        }
        self.look_at_script();
        true
    }

    /// Looks for mistakes in the front script.
    pub fn check_script(&mut self) {
        if !self.script_changed(None) {
            self.look_at_script();
        }
    }

    fn look_at_script(&mut self) {
        let path = self.editor.path.clone().unwrap_or_default();
        let dir = self.project_dir.clone();
        // the files it uses, as they are here
        let mut read = |file: &str| match self.open_text(file) {
            Some(text) => Ok(text.to_string()),
            None => crate::runtime::read_file(&dir, file),
        };
        let (problems, stops) = match cryo_lang::load_text(&path, &self.editor.text, &mut read) {
            Ok(script) => (crate::api::mistakes(&script), script.stops()),
            Err(e) => (vec![e], vec![]),
        };
        let outline = Outline::with_files(&self.editor.text, &mut |file| read(file).ok());
        self.editor.problems = problems;
        self.editor.stops = stops;
        self.editor.outline = outline;
    }

    /// Writes the front script.
    pub fn save_script(&mut self) {
        self.script_changed(None);
        let Some(rel) = self.editor.path.clone() else { return };
        let e = &mut self.editor;
        let written = if e.crlf { e.text.replace('\n', "\r\n") } else { e.text.clone() };
        if let Err(e) = crate::project::write_atomic(&self.project_dir.join(&rel), written) {
            return self.error(tr!("Error saving {rel}: {e}", "Erro ao salvar {rel}: {e}"));
        }
        e.saved = e.text.clone();
        e.edits.clear();
        e.outside = None;
        crate::project::invalidate_file_cache();
        self.prop_cache.clear(); // (other scripts may use this one)
        // the running game takes it right away
        if let Some(play) = &mut self.play {
            play.rt.script_saved(&rel);
            self.reloaded = None;
        }
        match self.editor.problems.first() {
            None => self.info(tr!("Script saved: {rel}", "Script salvo: {rel}")),
            Some(e) => {
                let msg = tr!("{rel} saved with an error, {e}", "{rel} salvo com erro, {e}");
                log(&mut self.logs, LogLevel::Warn, msg);
            }
        }
    }

    pub fn save_one_script(&mut self, file: &str) {
        self.with_script(file, |st| st.save_script());
    }

    /// Writes every script with changes.
    pub fn save_scripts(&mut self) {
        self.dirty_scripts().iter().for_each(|file| self.save_one_script(file));
    }

    /// Scripts written by another program are read again. Where there is work that was not
    /// saved, the tab asks which one stays.
    pub fn watch_scripts(&mut self) {
        if self.game_only || self.code.watched.is_some_and(|t| t.elapsed().as_secs_f32() < 1.0) {
            return;
        }
        self.code.watched = Some(Instant::now());
        for file in self.script_tabs.clone() {
            let Ok((disk, crlf)) = read(&self.project_dir, &file) else { continue };
            self.with_script(&file, |st| {
                let e = &mut st.editor;
                if disk == e.saved || disk == e.text {
                    e.outside = None;
                    if disk != e.saved {
                        e.saved = disk;
                        e.edits.clear();
                    }
                } else if e.dirty() {
                    e.outside = Some((disk, crlf));
                } else {
                    st.take_from_disk((disk, crlf));
                    st.info(tr!("{file} was changed by another program: read again", "{file} foi alterado por outro programa: lido de novo"));
                }
            });
        }
    }

    /// (tests do not wait)
    #[cfg(test)]
    pub fn watch_now(&mut self) {
        self.code.watched = None;
        self.watch_scripts();
    }

    /// The front script becomes what its file has.
    fn take_from_disk(&mut self, (disk, crlf): (String, bool)) {
        self.editor.crlf = crlf;
        self.editor.text = disk.clone();
        self.script_changed(None);
        self.editor.saved = disk;
        self.editor.edits.clear();
        self.editor.outside = None;
        self.prop_cache.clear();
    }

    /// Changes the text of a script of the project. An open one with work that was not saved
    /// is only changed in the editor.
    pub fn rewrite(&mut self, file: &str, text: &str) -> bool {
        let open = self.with_script(file, |st| {
            let clean = !st.editor.dirty();
            st.editor.text = text.to_string();
            if clean {
                st.save_script();
            }
            st.script_changed(None);
        });
        if open.is_some() {
            return true;
        }
        let crlf = read(&self.project_dir, file).is_ok_and(|f| f.1);
        let text = if crlf { text.replace('\n', "\r\n") } else { text.to_string() };
        let done = crate::project::write_atomic(&self.project_dir.join(file), text);
        if let Err(e) = &done {
            self.error(tr!("Error saving {file}: {e}", "Erro ao salvar {file}: {e}"));
        }
        self.prop_cache.clear();
        done.is_ok()
    }

    /// Shows a place of a script (`None`: the front one), with `len` bytes of it selected.
    pub fn go_to_place(&mut self, place: &Place, len: usize) {
        let here = self.editor.path.clone();
        if let Some(file) = &place.file {
            if !self.bring_script(file) {
                return;
            }
        }
        self.focus_tab = Some(Tab::Script);
        self.code.popup = None;
        self.code.jump = Some(place.at..place.at + len);
        if self.editor.path != here {
            self.code.hover = None;
        }
    }

    /// The breakpoints with the lines the running game has: the ones of the saved texts.
    pub fn saved_breakpoints(&self) -> crate::runtime::Breakpoints {
        let mut all = self.breakpoints.clone();
        for s in self.open_scripts().filter(|s| !s.edits.is_empty()) {
            if let Some(set) = s.path.as_ref().and_then(|p| all.get_mut(p)) {
                *set = std::mem::take(set).into_iter().filter_map(|(line, when)| Some((s.line_saved(line)?, when))).collect();
            }
        }
        all
    }

    /// Where a line of the running game is now in the editor.
    pub fn line_in_editor(&self, file: &str, line: usize) -> Option<usize> {
        match self.script(file) {
            Some(s) => s.line_here(line),
            None => Some(line),
        }
    }
}

// ------------------------------------------------------------------
// The keys
// ------------------------------------------------------------------
impl State {
    /// The bytes selected in the code, and the end of them the cursor is at.
    fn selection_of_code(&self, ctx: &egui::Context) -> (Range<usize>, usize) {
        let text = &self.editor.text;
        let range = TextEditState::load(ctx, self.editor.id()).and_then(|s| s.cursor.char_range()).unwrap_or_default();
        let (a, b) = (byte_of(text, range.primary.index.0), byte_of(text, range.secondary.index.0));
        (a.min(b)..a.max(b), a)
    }

    /// Changes the code as one step that can be undone.
    fn change_code(&mut self, ctx: &egui::Context, change: Change) {
        let id = self.editor.id();
        let e = &mut self.editor;
        let mut state = TextEditState::load(ctx, id).unwrap_or_default();
        let mut undoer = state.undoer();
        undoer.add_undo(&(state.cursor.char_range().unwrap_or_default(), e.text.clone()));
        e.text.replace_range(change.range, &change.with);
        let range = CCursorRange::two(char_of(&e.text, change.select.start), char_of(&e.text, change.select.end));
        undoer.add_undo(&(range, e.text.clone()));
        state.set_undoer(undoer);
        state.cursor.set_char_range(Some(range));
        state.store(ctx, id);
        self.script_changed(Some(change.select.end));
        self.code.jump = Some(change.select); // (keeps it on screen)
    }

    /// Shortcuts that work in the code and in the fields around it.
    fn code_shortcut(&mut self, ctx: &egui::Context, key: Key, m: Modifiers) -> bool {
        match key {
            Key::F if m.command && !m.shift => self.open_find(ctx, false),
            Key::H if m.command => self.open_find(ctx, true),
            Key::G if m.command => self.code.go_line = Some(String::new()),
            Key::F3 => self.find_next(ctx, m.shift),
            Key::F12 => {
                let at = self.selection_of_code(ctx).1;
                self.go_to_definition(at);
            }
            Key::ArrowLeft if m.alt && !m.command => self.go_back(),
            _ => return false,
        }
        true
    }

    /// The keys that do something else in code than in any text. What they change is done before
    /// the field sees the ones that are for it.
    fn code_keys(&mut self, ctx: &egui::Context) {
        let new = ctx.input_mut(|i| std::mem::take(&mut i.events));
        let mut events = std::mem::take(&mut self.code.later);
        events.extend(new);
        let mut pass = vec![];
        let mut touched = false;
        let mut events = events.into_iter();
        while let Some(ev) = events.next() {
            if !acts(&ev) && !matches!(ev, Event::Key { pressed: true, .. }) {
                pass.push(ev);
                continue;
            }
            match self.code_key(ctx, &ev, touched) {
                Did::Nothing => {
                    touched |= acts(&ev);
                    if let Event::Text(t) = &ev {
                        self.code.typed = t.chars().last();
                    }
                    pass.push(ev);
                }
                Did::It => {}
                Did::Later => {
                    let (wait, go): (Vec<Event>, Vec<Event>) = std::iter::once(ev).chain(events).partition(|e| acts(e));
                    self.code.later = wait;
                    pass.extend(go);
                    ctx.request_repaint();
                    break;
                }
            }
        }
        ctx.input_mut(|i| i.events = pass);
    }

    fn code_key(&mut self, ctx: &egui::Context, ev: &Event, touched: bool) -> Did {
        let change = match ev {
            Event::Text(t) => {
                let mut letters = t.chars();
                let (Some(c), None) = (letters.next(), letters.next()) else { return Did::Nothing };
                if !matches!(c, '(' | ')' | '[' | ']' | '{' | '}' | '"') {
                    return Did::Nothing;
                }
                if touched {
                    return Did::Later;
                }
                let sel = self.selection_of_code(ctx).0;
                let change = typing::pair(&self.editor.text, sel, c);
                if change.is_some() {
                    self.code.typed = Some(c);
                }
                change
            }
            Event::Key { key, pressed: true, modifiers: m, .. } => {
                let plain = !m.command && !m.ctrl && !m.alt;
                let mine = match key {
                    Key::Enter | Key::Tab | Key::Backspace | Key::Escape => plain,
                    Key::ArrowUp | Key::ArrowDown | Key::PageUp | Key::PageDown => plain && !m.shift && self.code.popup.is_some(),
                    Key::Slash => m.command,
                    Key::Space => m.ctrl || m.command,
                    Key::F | Key::H | Key::G => m.command,
                    Key::F3 | Key::F12 => true,
                    Key::ArrowLeft => m.alt && !m.command,
                    _ => false,
                };
                if !mine {
                    return Did::Nothing;
                }
                if touched {
                    return Did::Later;
                }
                if let Some(p) = &mut self.code.popup {
                    let last = p.choices.len() - 1;
                    let to = match key {
                        Key::ArrowUp => Some(p.at.checked_sub(1).unwrap_or(last)),
                        Key::ArrowDown => Some(if p.at == last { 0 } else { p.at + 1 }),
                        Key::PageUp => Some(p.at.saturating_sub(ROWS)),
                        Key::PageDown => Some((p.at + ROWS).min(last)),
                        _ => None,
                    };
                    if let Some(to) = to {
                        p.at = to;
                        p.sure = true;
                        p.top = p.top.clamp((to + 1).saturating_sub(ROWS), to);
                        return Did::It;
                    }
                    // (Enter on what is already written is a new line)
                    let same = p.choices[p.at].insert == self.editor.text[p.spot.range.clone()];
                    if *key == Key::Tab && !m.shift || *key == Key::Enter && p.sure && !same {
                        self.accept(ctx);
                        return Did::It;
                    }
                }
                if self.code_shortcut(ctx, *key, *m) {
                    self.code.popup = None;
                    return Did::It;
                }
                let sel = || self.selection_of_code(ctx).0;
                let text = &self.editor.text;
                match key {
                    Key::Escape => {
                        // what is open closes, one thing at a time; then the code is left
                        if self.code.popup.take().is_none() && !std::mem::take(&mut self.code.call) {
                            if self.code.find.open {
                                self.code.find.open = false;
                            } else {
                                ctx.memory_mut(|mem| mem.surrender_focus(self.editor.id()));
                            }
                        }
                        return Did::It;
                    }
                    Key::Space => {
                        let at = self.selection_of_code(ctx).1;
                        self.code.call = true;
                        self.suggest(at, None);
                        return Did::It;
                    }
                    Key::Enter => Some(typing::enter(text, sel())),
                    Key::Tab => Some(typing::tab(text, sel(), m.shift)),
                    Key::Slash => Some(typing::comment(text, sel())),
                    Key::Backspace => typing::backspace(text, sel()),
                    _ => None,
                }
            }
            _ => None,
        };
        let Some(change) = change else { return Did::Nothing };
        self.change_code(ctx, change);
        Did::It
    }

    /// Looks for what fits at the cursor after a letter was typed (`None`: it was asked for).
    fn suggest(&mut self, cursor: usize, typed: Option<char>) {
        // (what is known of the text is set aside: the names come from the whole editor)
        let outline = std::mem::take(&mut self.editor.outline);
        let spot = outline.spot(cursor);
        let open = match (&spot.want, typed) {
            (Want::Nothing, _) => false,
            (_, None) => true,
            (Want::Text(kind), _) => !kind.is_empty(),
            (Want::Member(_), Some('.')) => true,
            (Want::Event | Want::State, Some(' ')) => true,
            (_, Some(c)) => (c.is_alphanumeric() || c == '_') && !spot.typed.is_empty(),
        };
        let choices = if open { outline.choices(&spot, &mut |kind| self.names_of(kind)) } else { vec![] };
        let whole = |c: &Choice| c.insert == self.editor.text[spot.range.clone()];
        self.code.popup = match choices.first() {
            // (nothing else fits, and it is already there)
            Some(only) if choices.len() == 1 && whole(only) && typed.is_some() => None,
            Some(first) => {
                let sure = first.name.to_lowercase().starts_with(&spot.typed.to_lowercase());
                Some(Popup { spot, choices, at: 0, top: 0, sure })
            }
            None => None,
        };
        self.editor.outline = outline;
    }

    /// Writes the chosen suggestion.
    fn accept(&mut self, ctx: &egui::Context) {
        let Some(p) = self.code.popup.take() else { return };
        let Some(c) = p.choices.get(p.at) else { return };
        let mut range = p.spot.range;
        let mut with = c.insert.clone();
        if matches!(p.spot.want, Want::Text(_)) {
            // the cursor goes past the quotes
            range.end += usize::from(self.editor.text[range.end..].starts_with('"'));
            with.push('"');
        }
        self.code.call |= c.icon == Icon::Call;
        self.change_code(ctx, Change::put(range, with, c.back));
    }

    /// Goes to where the name at a byte was declared.
    fn go_to_definition(&mut self, at: usize) {
        let outline = std::mem::take(&mut self.editor.outline);
        let found = outline.definition(at, &mut |event| self.event_place(event));
        self.editor.outline = outline;
        let Some(place) = found else {
            return self.info(tr!("Nothing declared in the scripts has this name.", "Nada declarado nos scripts tem este nome."));
        };
        self.code.back.push(Place { file: self.editor.path.clone(), at });
        self.go_to_place(&place, 0);
        // (the name stays selected)
        let text = self.editor.text.get(place.at..).unwrap_or("");
        let len = text.find(|c: char| !c.is_alphanumeric() && c != '_').unwrap_or(text.len());
        self.code.jump = Some(place.at..place.at + len);
    }

    fn go_back(&mut self) {
        if let Some(place) = self.code.back.pop() {
            self.go_to_place(&place, 0);
        }
    }

    // ------------------------------------------------------------------
    // Finding
    // ------------------------------------------------------------------
    fn open_find(&mut self, ctx: &egui::Context, replacing: bool) {
        let sel = self.selection_of_code(ctx).0;
        let f = &mut self.code.find;
        f.open = true;
        f.focus = true;
        f.replacing |= replacing;
        let text = &self.editor.text[sel];
        if !text.is_empty() && !text.contains('\n') {
            f.query.what = text.to_string();
        }
    }

    fn look(&mut self) {
        let f = &mut self.code.find;
        if !f.looked.as_ref().is_some_and(|(q, t)| *q == f.query && *t == self.editor.text) {
            f.hits = f.query.find(&self.editor.text);
            f.looked = Some((f.query.clone(), self.editor.text.clone()));
        }
    }

    /// The place the search is at, while the cursor stays there.
    fn found(&self, ctx: &egui::Context) -> Option<Range<usize>> {
        let (sel, cursor) = self.selection_of_code(ctx);
        let f = &self.code.find;
        let at = f.at.clone().filter(|at| at.end == cursor).unwrap_or(sel);
        f.hits.contains(&at).then_some(at)
    }

    /// Selects the next place (or the one before), going around at the end.
    fn find_next(&mut self, ctx: &egui::Context, before: bool) {
        self.look();
        let sel = self.found(ctx).unwrap_or(self.selection_of_code(ctx).0);
        let hits = &self.code.find.hits;
        let next = if before {
            hits.iter().rev().find(|h| h.end <= sel.start).or(hits.last())
        } else {
            // (from the start of the selection when it is not one of them)
            let from = if hits.contains(&sel) { sel.end } else { sel.start };
            hits.iter().find(|h| h.start >= from).or(hits.first())
        };
        if let Some(h) = next.cloned() {
            self.select_code(ctx, h.clone());
            self.code.find.at = Some(h.clone());
            self.code.jump = Some(h);
        }
    }

    /// Replaces the selected place, if it is one, and goes to the next.
    fn replace_next(&mut self, ctx: &egui::Context) {
        self.look();
        if let Some(found) = self.found(ctx) {
            let with = self.code.find.with.clone();
            self.change_code(ctx, Change::put(found, with, 0));
        }
        self.find_next(ctx, false);
    }

    fn replace_all(&mut self, ctx: &egui::Context) {
        let f = &self.code.find;
        let (text, n) = f.query.replace(&self.editor.text, &f.with);
        let at = self.selection_of_code(ctx).0.start.min(text.len());
        let at = (0..=at).rev().find(|i| text.is_char_boundary(*i)).unwrap_or(0);
        let all = 0..self.editor.text.len();
        self.change_code(ctx, Change { range: all, with: text, select: at..at });
        self.info(tr!("Replaced {n}. Ctrl+Z in the code undoes it.", "{n} trocas. Ctrl+Z no código desfaz."));
    }

    fn select_code(&mut self, ctx: &egui::Context, range: Range<usize>) {
        let (id, text) = (self.editor.id(), &self.editor.text);
        let mut state = TextEditState::load(ctx, id).unwrap_or_default();
        state.cursor.set_char_range(Some(CCursorRange::two(char_of(text, range.start), char_of(text, range.end))));
        state.store(ctx, id);
    }
}

// ------------------------------------------------------------------
// What is drawn
// ------------------------------------------------------------------
impl State {
    /// The keys of the Script tab belong to it, even while a game runs (Esc closes what is open
    /// in it before stopping the game). Asked once per frame.
    pub fn take_code_focus(&mut self) -> bool {
        std::mem::take(&mut self.code.focus)
    }

    pub fn script_editor(&mut self, ui: &mut egui::Ui) {
        if self.editor.path.is_none() {
            ui.centered_and_justified(|ui| {
                ui.label(RichText::new(tr!("Open a .cryo file from the Content tab (double-click)", "Abra um arquivo .cryo na aba Conteúdo (duplo clique)")).weak());
            });
            return;
        }
        self.script_changed(None);
        self.script_tabs_ui(ui);
        if self.editor.path.is_none() {
            return;
        }
        // with the pointer here and nothing being written, the search is this one
        let ctx = ui.ctx().clone();
        if ctx.memory(|m| m.focused().is_none()) && ui.rect_contains_pointer(ui.max_rect()) {
            for (key, m) in crate::input::Strokes::of(&ctx).0.into_iter().filter(|k| matches!(k.0, Key::F | Key::H | Key::F3)) {
                self.code_shortcut(&ctx, key, m);
            }
        }
        self.script_bar(ui);
        self.outside_ui(ui);
        self.find_ui(ui);
        self.go_line_ui(ui);
        self.code_ui(ui);
        self.condition_ui(ui.ctx());
    }

    /// One tab for each open script.
    fn script_tabs_ui(&mut self, ui: &mut egui::Ui) {
        let (mut show, mut close, mut others) = (None, None, None);
        ScrollArea::horizontal().id_salt("script tabs").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                let name = |f: &str| f.rsplit('/').next().unwrap_or(f).to_string();
                for file in &self.script_tabs {
                    let same = self.script_tabs.iter().filter(|o| name(o) == name(file)).count() > 1;
                    let star = if self.script(file).is_some_and(|s| s.dirty()) { " *" } else { "" };
                    let title = format!("{}{star}", if same { file.clone() } else { name(file) });
                    let front = self.editor.path.as_ref() == Some(file);
                    let r = ui.selectable_label(front, title).on_hover_text(file);
                    if r.clicked() {
                        show = Some(file.clone());
                    }
                    if r.middle_clicked() {
                        close = Some(file.clone());
                    }
                    r.context_menu(|ui| {
                        if ui.button(tr!("Close", "Fechar")).clicked() {
                            close = Some(file.clone());
                            ui.close();
                        }
                        if ui.add_enabled(self.script_tabs.len() > 1, egui::Button::new(tr!("Close the others", "Fechar os outros"))).clicked() {
                            others = Some(file.clone());
                            ui.close();
                        }
                    });
                    let x = egui::Button::new(RichText::new("✖").small().weak()).frame(false);
                    if ui.add(x).on_hover_text(tr!("Close", "Fechar")).clicked() {
                        close = Some(file.clone());
                    }
                    ui.add_space(6.0);
                }
            });
        });
        if let Some(file) = show {
            self.bring_script(&file);
            self.focus_code(ui.ctx());
        }
        if let Some(file) = close {
            self.ask(Pending::CloseScript(file));
        }
        if let Some(keep) = others {
            // (the ones with work to save stay)
            let dirty = self.dirty_scripts();
            for file in self.script_tabs.clone().iter().filter(|f| **f != keep && !dirty.contains(f)) {
                self.drop_script(file);
            }
        }
    }

    fn focus_code(&self, ctx: &egui::Context) {
        ctx.memory_mut(|m| m.request_focus(self.editor.id()));
    }

    /// Saving, what is wrong, what is in the script.
    fn script_bar(&mut self, ui: &mut egui::Ui) {
        let mut go: Option<Place> = None;
        ui.horizontal(|ui| {
            if ui.add_enabled(self.editor.dirty(), egui::Button::new(tr!("💾 Save", "💾 Salvar"))).on_hover_text("Ctrl+S").clicked() {
                self.save_script();
            }
            if ui.button("🔎").on_hover_text(tr!("Find (Ctrl+F), replace (Ctrl+H), find in every script (Ctrl+Shift+F)", "Localizar (Ctrl+F), trocar (Ctrl+H), localizar em todos os scripts (Ctrl+Shift+F)")).clicked() {
                self.open_find(ui.ctx(), false);
            }
            let list = tr!("☰ Functions", "☰ Funções");
            ui.menu_button(list, |ui| {
                ScrollArea::vertical().max_height(420.0).show(ui, |ui| {
                    let mut some = false;
                    for d in self.editor.outline.decls.iter().filter(|d| matches!(d.what, What::Fn | What::Event | What::State)) {
                        some = true;
                        let params: Vec<&str> = d.params.iter().map(|p| p.0.as_str()).collect();
                        let text = match d.what {
                            What::Fn => format!("fn {}({})", d.name, params.join(", ")),
                            What::Event => format!("on {}({})", d.name, params.join(", ")),
                            _ => format!("state {}", d.name),
                        };
                        if ui.button(RichText::new(text).monospace()).on_hover_text(tr!("line {}", "linha {}", d.line)).clicked() {
                            go = Some(Place { file: None, at: d.at });
                            ui.close();
                        }
                    }
                    if !some {
                        ui.label(RichText::new(tr!("No function or event yet", "Nenhuma função ou evento ainda")).weak());
                    }
                });
            });
            let (line, column) = {
                let at = self.selection_of_code(ui.ctx()).1;
                let start = self.editor.text[..at].rfind('\n').map_or(0, |n| n + 1);
                (typing::line_of(&self.editor.text, at), self.editor.text[start..at].chars().count() + 1)
            };
            ui.label(RichText::new(format!("{line}:{column}")).weak().monospace()).on_hover_text(tr!("Line and column of the cursor (Ctrl+G goes to a line)", "Linha e coluna do cursor (Ctrl+G vai para uma linha)"));
            // what is wrong: a click goes there
            let place = |e: &CryoError| -> Place {
                let line = e.line.max(1);
                let file = e.file.as_ref().map(|f| f.to_string());
                let at = |text: &str| typing::line_range(text, line).map_or(0, |r| r.end - text[r].trim_start().len());
                let text = file.as_ref().map(|f| read(&self.project_dir, f).unwrap_or_default().0);
                Place { file, at: at(text.as_deref().unwrap_or(&self.editor.text)) }
            };
            match self.editor.problems.as_slice() {
                [] => {
                    ui.colored_label(Color32::from_rgb(110, 210, 130), tr!("✔ no errors", "✔ sem erros"));
                }
                [e, rest @ ..] => {
                    if !rest.is_empty() {
                        let n = rest.len() + 1;
                        ui.menu_button(RichText::new(format!("⛔ {n}")).color(RED), |ui| {
                            for e in &self.editor.problems {
                                if ui.button(RichText::new(e.to_string()).color(RED)).clicked() {
                                    go = Some(place(e));
                                    ui.close();
                                }
                            }
                        });
                    }
                    let text = RichText::new(if rest.is_empty() { format!("⛔ {e}") } else { e.to_string() }).color(RED);
                    if ui.add(egui::Label::new(text).truncate().sense(Sense::click())).on_hover_text(tr!("Click to go there", "Clique para ir até lá")).clicked() {
                        go = Some(place(e));
                    }
                }
            }
        });
        if let Some(place) = go {
            self.go_to_place(&place, 0);
        }
    }

    /// The file was written by another program while there was work here.
    fn outside_ui(&mut self, ui: &mut egui::Ui) {
        if self.editor.outside.is_none() {
            return;
        }
        let mut take = None;
        egui::Frame::new().fill(Color32::from_rgb(70, 55, 20)).inner_margin(6).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(tr!("⚠ Another program changed this file, and what you did here was not saved.", "⚠ Outro programa alterou este arquivo, e o que você fez aqui não foi salvo."));
                if ui.button(tr!("Use the one on the disk", "Usar o do disco")).clicked() {
                    take = Some(true);
                }
                if ui.button(tr!("Keep mine", "Manter o meu")).clicked() {
                    take = Some(false);
                }
            });
        });
        match (take, self.editor.outside.take()) {
            (Some(true), Some(disk)) => self.take_from_disk(disk),
            // (saving writes over it)
            (Some(false), Some(disk)) => {
                let text = std::mem::take(&mut self.editor.text);
                self.take_from_disk(disk);
                self.editor.text = text;
                self.script_changed(None);
            }
            (_, disk) => self.editor.outside = disk,
        }
    }

    fn find_ui(&mut self, ui: &mut egui::Ui) {
        if !self.code.find.open {
            return;
        }
        self.look();
        let found = self.found(ui.ctx());
        let (what_id, with_id) = (Id::new("find what"), Id::new("find with"));
        let focus = std::mem::take(&mut self.code.find.focus);
        let (mut next, mut replace, mut all, mut close) = (None, false, false, false);
        ui.horizontal(|ui| {
            let f = &mut self.code.find;
            if ui.small_button(if f.replacing { "⏷" } else { "⏵" }).on_hover_text(tr!("Replace (Ctrl+H)", "Trocar (Ctrl+H)")).clicked() {
                f.replacing = !f.replacing;
            }
            let r = ui.add(egui::TextEdit::singleline(&mut f.query.what).id(what_id).desired_width(220.0).hint_text(tr!("Find", "Localizar")));
            if focus {
                r.request_focus();
                select_all(ui.ctx(), what_id, &f.query.what);
            }
            if left_with(ui, &r, Key::Enter) {
                next = Some(ui.input(|i| i.modifiers.shift));
                r.request_focus();
            }
            close |= left_with(ui, &r, Key::Escape);
            f.query.options_ui(ui);
            if ui.button("⬆").on_hover_text("Shift+F3").clicked() {
                next = Some(true);
            }
            if ui.button("⬇").on_hover_text("F3").clicked() {
                next = Some(false);
            }
            let n = f.hits.len();
            if !f.query.what.is_empty() {
                let text = match f.hits.iter().position(|h| Some(h) == found.as_ref()) {
                    Some(i) => tr!("{} of {n}", "{} de {n}", i + 1),
                    None if n == 0 => tr!("not found", "não encontrado"),
                    None => tr!("{n} found", "{n} encontrados"),
                };
                ui.label(RichText::new(text).color(if n == 0 { RED } else { Color32::GRAY }));
            }
            if ui.button("✖").on_hover_text("Esc").clicked() {
                close = true;
            }
        });
        if self.code.find.replacing {
            ui.horizontal(|ui| {
                let f = &mut self.code.find;
                ui.add_space(23.0);
                let r = ui.add(egui::TextEdit::singleline(&mut f.with).id(with_id).desired_width(220.0).hint_text(tr!("Replace with", "Trocar por")));
                if left_with(ui, &r, Key::Enter) {
                    replace = true;
                    r.request_focus();
                }
                close |= left_with(ui, &r, Key::Escape);
                let some = !f.hits.is_empty();
                replace |= ui.add_enabled(some, egui::Button::new(tr!("Replace", "Trocar"))).clicked();
                all = ui.add_enabled(some, egui::Button::new(tr!("Replace all", "Trocar tudo"))).clicked();
            });
        }
        let ctx = ui.ctx().clone();
        self.code.focus |= ctx.memory(|m| m.has_focus(what_id) || m.has_focus(with_id)) || close;
        if self.code.focus {
            for (key, m) in crate::input::Strokes::of(&ctx).0 {
                self.code_shortcut(&ctx, key, m);
            }
        }
        if let Some(before) = next {
            self.find_next(&ctx, before);
        }
        if replace {
            self.replace_next(&ctx);
        }
        if all {
            self.replace_all(&ctx);
        }
        if close {
            self.code.find.open = false;
            self.code.jump = found.or(self.code.jump.take());
            self.focus_code(&ctx);
        }
    }

    fn go_line_ui(&mut self, ui: &mut egui::Ui) {
        let Some(text) = &mut self.code.go_line else { return };
        let id = Id::new("go to line");
        let (mut go, mut close) = (None, false);
        ui.horizontal(|ui| {
            ui.label(tr!("Go to line:", "Ir para a linha:"));
            let r = ui.add(egui::TextEdit::singleline(text).id(id).desired_width(70.0));
            if ui.memory(|m| m.focused().is_none_or(|f| f != id)) && !r.lost_focus() {
                r.request_focus();
            }
            if r.lost_focus() {
                close = true;
                if left_with(ui, &r, Key::Enter) {
                    go = text.trim().parse::<usize>().ok();
                }
                left_with(ui, &r, Key::Escape);
            }
        });
        self.code.focus = true;
        if close {
            self.code.go_line = None;
            self.focus_code(ui.ctx());
        }
        if let Some(line) = go {
            let last = typing::line_of(&self.editor.text, self.editor.text.len());
            let range = typing::line_range(&self.editor.text, line.clamp(1, last)).unwrap_or_default();
            self.go_to_place(&Place { file: None, at: range.start }, 0);
        }
    }

    /// The condition of a breakpoint, asked for with a right click on its line number.
    fn condition_ui(&mut self, ctx: &egui::Context) {
        let Some(Condition { file, line, mut text, new }) = self.code.condition.take() else { return };
        let (mut done, mut cancel, mut remove) = (false, false, false);
        let wrong = (!text.trim().is_empty()).then(|| cryo_lang::parse_expr(&text).err()).flatten();
        let id = Id::new("breakpoint condition");
        egui::Window::new(tr!("Stop at line {line}", "Parar na linha {line}"))
            .id(Id::new("condition"))
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.label(tr!("Only when this is true (empty: every time):", "Só quando isto for verdade (vazio: sempre):"));
                let r = ui.add(egui::TextEdit::singleline(&mut text).id(id).font(egui::TextStyle::Monospace).desired_width(320.0).hint_text("health < 10"));
                if new {
                    r.request_focus();
                }
                done = left_with(ui, &r, Key::Enter);
                cancel = left_with(ui, &r, Key::Escape);
                if let Some(e) = &wrong {
                    ui.label(RichText::new(format!("⛔ {}", e.message)).color(RED));
                }
                ui.horizontal(|ui| {
                    done |= ui.add_enabled(wrong.is_none(), egui::Button::new("OK")).clicked();
                    cancel |= ui.button(tr!("Cancel", "Cancelar")).clicked();
                    remove = ui.button(tr!("Remove the breakpoint", "Remover o ponto de parada")).clicked();
                });
            });
        self.code.focus = true;
        if remove {
            if self.breakpoints.get(&file).is_some_and(|b| b.contains_key(&line)) {
                self.toggle_breakpoint(&file, line);
            }
        } else if done && wrong.is_none() {
            self.breakpoints.entry(file).or_default().insert(line, text.trim().to_string());
        } else if !cancel {
            self.code.condition = Some(Condition { file, line, text, new: false });
        }
    }

    /// Where the game stops when asked to stop at a line of the front script: in the next one
    /// where something is done.
    fn stop_at(&self, line: usize) -> usize {
        let stops = &self.editor.stops;
        let marked = self.editor.path.as_ref().and_then(|p| self.breakpoints.get(p)).is_some_and(|b| b.contains_key(&line));
        if marked {
            return line;
        }
        stops.iter().copied().find(|l| *l >= line).or(stops.last().copied()).unwrap_or(line)
    }

    fn ask_condition(&mut self, file: &str, line: usize) {
        let text = self.breakpoints.get(file).and_then(|b| b.get(&line)).cloned().unwrap_or_default();
        self.code.condition = Some(Condition { file: file.to_string(), line, text, new: true });
    }

    fn code_ui(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        if ctx.memory(|m| m.has_focus(self.editor.id())) {
            self.code.focus = true;
            self.code_keys(&ctx);
        }
        // (a key may have opened another script)
        let Some(path) = self.editor.path.clone() else { return };
        let id = self.editor.id();
        let font = FontId::monospace(13.5);
        let (row, letter) = ui.fonts_mut(|f| (f.row_height(&font), f.glyph_width(&font, '0')));
        let placed = lay_out(ui, &mut self.editor.colors, &self.editor.text, &font);
        let lines = placed.rows.len();
        let left = ((lines.to_string().len().max(3) + 3) as f32 * letter).round();
        let mut area = ScrollArea::both().id_salt(id).auto_shrink([false, false]);
        if let Some(line) = self.scroll_to_line.take() {
            // the debugger's line, a third of the way down
            let top = placed.rows.get(line.saturating_sub(1)).map_or(0.0, |r| r.pos.y);
            area = area.vertical_scroll_offset((top - ui.available_height() / 3.0).max(0.0));
        }
        let jump = self.code.jump.take();
        if let Some(r) = &jump {
            let end = self.editor.text.len();
            self.select_code(&ctx, r.start.min(end)..r.end.min(end));
            if !self.code.find.open || !ctx.memory(|m| m.has_focus(Id::new("find what")) || m.has_focus(Id::new("find with"))) {
                self.focus_code(&ctx);
            }
        }
        let was = self.selection_of_code(&ctx);
        area.show(ui, |ui| {
            let view = ui.clip_rect();
            let room = ui.available_size();
            let behind = ui.painter().add(Shape::Noop);
            let colors = &mut self.editor.colors;
            let mut layouter = |ui: &egui::Ui, text: &dyn egui::TextBuffer, _: f32| lay_out(ui, colors, text.as_str(), &font);
            let wide = placed.size().x + left + 12.0 * letter;
            let margin = egui::Margin { left: left as i8, right: 0, top: 2, bottom: 0 };
            let out = egui::TextEdit::multiline(&mut self.editor.text)
                .id(id)
                .code_editor()
                .font(font.clone())
                .event_filter(egui::EventFilter { tab: true, horizontal_arrows: true, vertical_arrows: true, escape: true })
                .cursor_at_end(false)
                .desired_width(wide.max(room.x))
                .min_size(vec2(wide.max(room.x), room.y.max((lines + 6) as f32 * row)))
                .frame(egui::Frame::NONE.inner_margin(margin))
                .layouter(&mut layouter)
                .show(ui);
            let field = out.response.response.clone();
            let (sel, cursor) = self.selection_of_code(&ctx);
            if field.changed() {
                self.script_changed(Some(cursor));
            }
            self.after_typing(cursor, field.changed(), (sel.clone(), cursor) != was);

            let focused = field.has_focus();
            let text = &self.editor.text.clone();
            let origin = out.galley_pos;
            let rows = &out.galley.rows;
            let row_of = |line: usize| rows.get(line - 1).map(|r| r.rect().translate(origin.to_vec2()));
            // the part of a line between two bytes of the text
            let span = |r: &Range<usize>| -> Option<Rect> {
                let line = typing::line_of(text, r.start);
                let start = typing::line_range(text, line)?.start;
                let placed = rows.get(line - 1)?;
                let x = |byte: usize| origin.x + placed.pos.x + placed.row.x_offset(egui::text::CharIndex(text[start..byte.max(start)].chars().count()));
                let y = row_of(line)?;
                let end = r.end.min(typing::line_range(text, line)?.end);
                Some(Rect::from_x_y_ranges(x(r.start)..=x(end).max(x(r.start) + 2.0), y.y_range()))
            };
            let lines = rows.len();
            let line_at = |y: f32| rows.partition_point(|r| origin.y + r.rect().bottom() <= y) + 1;
            let seen = line_at(view.top())..=line_at(view.bottom()).min(lines);
            let seen_bytes = typing::line_range(text, *seen.start()).map_or(0, |r| r.start)..typing::line_range(text, *seen.end()).map_or(text.len(), |r| r.end);
            let whole = |line: usize| row_of(line).map(|r| Rect::from_x_y_ranges(view.x_range(), r.y_range()));
            let here = self.debug_line(&path);
            let cursor_line = typing::line_of(text, cursor);

            // behind the text: the line of the cursor and of the debugger, what was found
            let mut shapes = vec![];
            if let (true, Some(r)) = (focused && sel.is_empty(), whole(cursor_line)) {
                shapes.push(Shape::rect_filled(r, 0.0, Color32::from_white_alpha(7)));
            }
            if let Some(r) = here.and_then(whole) {
                shapes.push(Shape::rect_filled(r, 0.0, Color32::from_rgb(74, 62, 20)));
            }
            if self.code.find.open {
                self.look(); // (the text may be another one since the search bar was drawn)
                let found = self.found(&ctx);
                for h in self.code.find.hits.iter().filter(|h| h.end >= seen_bytes.start && h.start <= seen_bytes.end) {
                    if let Some(r) = span(h) {
                        let color = if Some(h) == found.as_ref() { Color32::from_rgb(150, 105, 20) } else { Color32::from_rgb(80, 66, 30) };
                        shapes.push(Shape::rect_filled(r, 2.0, color));
                    }
                }
            }
            ui.painter().set(behind, Shape::Vec(shapes));

            // over it: what is wrong
            let mut wrong: Vec<(usize, Rect, String)> = vec![];
            for e in self.editor.problems.iter().filter(|e| e.file.is_none() && seen.contains(&e.line)) {
                if let Some(r) = wrong_part(text, e).and_then(|r| span(&r)) {
                    zigzag(ui.painter(), r);
                    wrong.push((e.line, r, e.message.clone()));
                }
            }

            // the line numbers stay at the left of what is seen
            let numbers = Rect::from_min_max(view.min, Pos2::new(view.left() + left - letter, view.bottom()));
            ui.painter().rect_filled(numbers, 0.0, ui.visuals().panel_fill);
            let marks = self.breakpoints.get(&path).cloned().unwrap_or_default();
            for line in seen.clone() {
                let Some(r) = row_of(line) else { break };
                let color = if Some(line) == here {
                    YELLOW
                } else if wrong.iter().any(|w| w.0 == line) {
                    RED
                } else if line == cursor_line && focused {
                    Color32::from_gray(200)
                } else {
                    Color32::from_gray(110)
                };
                let x = numbers.right() - letter * 0.5;
                ui.painter().text(Pos2::new(x, r.top()), Align2::RIGHT_TOP, line.to_string(), font.clone(), color);
                let dot = Pos2::new(numbers.left() + letter, r.center().y);
                match marks.get(&line) {
                    Some(when) if when.is_empty() => {
                        ui.painter().circle_filled(dot, 4.5, STOP);
                    }
                    Some(_) => {
                        // one with a condition is hollow
                        ui.painter().circle_stroke(dot, 4.0, Stroke::new(2.0, STOP));
                    }
                    None => {}
                }
                if Some(line) == here {
                    ui.painter().text(dot, Align2::CENTER_CENTER, "▶", FontId::proportional(11.0), YELLOW);
                }
            }
            let side = ui.interact(numbers, id.with("numbers"), Sense::click());
            let pointed = side.hover_pos().or(side.interact_pointer_pos()).map(|p| line_at(p.y)).filter(|l| *l <= lines);
            if let Some(line) = pointed {
                let when = marks.get(&line).filter(|w| !w.is_empty()).map(|w| tr!("Stops here when: {w}\n\n", "Para aqui quando: {w}\n\n")).unwrap_or_default();
                let side = side.on_hover_text_at_pointer(format!(
                    "{when}{}",
                    tr!(
                        "Click a line number to stop the game there (breakpoint); the debugger opens when Play reaches it.\nRight-click it to stop only when something is true.",
                        "Clique no número de uma linha para o jogo parar ali (ponto de parada); o depurador abre quando o Play chega nela.\nClique com o botão direito para parar só quando algo for verdade."
                    )
                ));
                if side.clicked() {
                    self.toggle_breakpoint(&path, self.stop_at(line));
                } else if side.secondary_clicked() {
                    self.ask_condition(&path, self.stop_at(line));
                }
            }

            // the cursor stays out of the line numbers
            let caret = out.galley.pos_from_cursor(char_of(text, cursor)).translate(origin.to_vec2());
            if focused && (field.changed() || (sel.clone(), cursor) != was) || jump.is_some() {
                let target = Rect::from_min_max(caret.min - vec2(left + 2.0 * letter, row), caret.max + vec2(4.0 * letter, row));
                let far = jump.is_some() && !view.y_range().contains(caret.center().y);
                ui.scroll_to_rect(target, far.then_some(egui::Align::Center));
            }

            // the pointer over the text
            let at = field.hover_pos().filter(|p| p.x > numbers.right() && view.contains(*p)).and_then(|p| {
                let r = row_of(line_at(p.y))?;
                (p.x <= r.right() + 2.0).then(|| byte_of(text, out.galley.cursor_from_pos(p - origin).index.0))
            });
            let wrong_here = field.hover_pos().and_then(|p| wrong.iter().find(|w| w.1.expand(2.0).contains(p))).map(|w| w.2.clone());
            if field.clicked() && crate::input::click_modifiers(&ctx).command {
                if let Some(at) = at {
                    self.go_to_definition(at);
                }
            }
            self.hover_ui(ui, at, wrong_here, focused);
            if field.secondary_clicked() {
                if let Some(at) = at.filter(|_| sel.is_empty()) {
                    self.select_code(&ctx, at..at);
                }
            }
            field.context_menu(|ui| self.code_menu(ui, &path));
            if focused || self.code.popup.is_some() {
                self.popup_ui(ui, &caret, letter);
            }
        });
        // (a click in the list takes the keyboard for a moment)
        if self.code.popup.is_some() && !ctx.memory(|m| m.has_focus(id)) && !ctx.input(|i| i.pointer.any_down()) {
            self.code.popup = None;
        }
    }

    /// The suggestions and the help of the call follow the cursor.
    fn after_typing(&mut self, cursor: usize, changed: bool, moved: bool) {
        let typed = self.code.typed.take();
        if let Some(c) = typed {
            self.suggest(cursor, Some(c));
            self.code.call |= matches!(c, '(' | ',');
        } else if changed || moved {
            // something else changed it: the list only goes on if a name is still being written
            let going = self.code.popup.as_ref().is_some_and(|p| cursor >= p.spot.range.start && changed);
            if going {
                self.suggest(cursor, None);
                if self.code.popup.as_ref().is_some_and(|p| p.spot.typed.is_empty() && !matches!(p.spot.want, Want::Member(_) | Want::Text(_))) {
                    self.code.popup = None;
                }
            } else if moved {
                self.code.popup = None;
            }
        }
    }

    fn code_menu(&mut self, ui: &mut egui::Ui, path: &str) {
        let ctx = ui.ctx().clone();
        let (sel, at) = self.selection_of_code(&ctx);
        let item = |ui: &mut egui::Ui, text: String, keys: &str| {
            let clicked = ui.add(egui::Button::new(text).shortcut_text(keys)).clicked();
            if clicked {
                ui.close();
            }
            clicked
        };
        if item(ui, tr!("Go to definition", "Ir para a definição"), "F12") {
            self.go_to_definition(at);
        }
        if !self.code.back.is_empty() && item(ui, tr!("Back", "Voltar"), "Alt+←") {
            self.go_back();
        }
        ui.separator();
        if item(ui, tr!("Find…", "Localizar…"), "Ctrl+F") {
            self.open_find(&ctx, false);
        }
        if item(ui, tr!("Replace…", "Trocar…"), "Ctrl+H") {
            self.open_find(&ctx, true);
        }
        if item(ui, tr!("Find in every script…", "Localizar em todos os scripts…"), "Ctrl+Shift+F") {
            self.open_find_all(Some(self.word_or(sel.clone(), at)));
        }
        if item(ui, tr!("Go to line…", "Ir para a linha…"), "Ctrl+G") {
            self.code.go_line = Some(String::new());
        }
        ui.separator();
        if item(ui, tr!("Comment or uncomment", "Comentar ou descomentar"), "Ctrl+/") {
            let change = typing::comment(&self.editor.text, sel);
            self.change_code(&ctx, change);
        }
        let line = typing::line_of(&self.editor.text, at);
        if item(ui, tr!("Breakpoint on this line", "Ponto de parada nesta linha"), "") {
            self.toggle_breakpoint(path, self.stop_at(line));
        }
        if item(ui, tr!("Breakpoint with a condition…", "Ponto de parada com condição…"), "") {
            self.ask_condition(path, self.stop_at(line));
        }
    }

    /// What is selected, or the word at the cursor.
    fn word_or(&self, sel: Range<usize>, at: usize) -> String {
        let text = &self.editor.text;
        if !sel.is_empty() {
            return text[sel].lines().next().unwrap_or("").to_string();
        }
        let letter = |c: char| c.is_alphanumeric() || c == '_';
        let start = text[..at].trim_end_matches(letter).len();
        let end = text.len() - text[at..].trim_start_matches(letter).len();
        text[start..end].to_string()
    }

    /// The text selected in the code, for a search in every script.
    pub fn code_word(&self, ctx: &egui::Context) -> Option<String> {
        let (sel, at) = self.selection_of_code(ctx);
        let word = self.word_or(sel, at);
        (!word.is_empty()).then_some(word)
    }

    /// Explains what the pointer rests on.
    fn hover_ui(&mut self, ui: &egui::Ui, at: Option<usize>, wrong: Option<String>, focused: bool) {
        let now = ui.input(|i| i.time);
        let o = &self.editor.outline;
        let word = at.and_then(|at| o.before(at + 1)).and_then(|k| o.token(k)).filter(|t| at.is_some_and(|a| a < t.end) && t.kind == Kind::Word);
        let what = word.map(|t| t.start).or(wrong.as_ref().and(at));
        let Some(what) = what.filter(|_| self.code.popup.is_none() && !ui.input(|i| i.pointer.any_down())) else {
            self.code.hover = None;
            return;
        };
        let since = match self.code.hover {
            Some((w, since)) if w == what => since,
            _ => now,
        };
        self.code.hover = Some((what, since));
        // with Ctrl, a name that goes somewhere looks like a link
        if focused && ui.input(|i| i.modifiers.command) && self.editor.outline.definition(what, &mut |_| None).is_some() {
            ui.set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if now - since < REST {
            ui.request_repaint_after(std::time::Duration::from_secs_f64(REST - (now - since) + 0.01));
            return;
        }
        let note = word.and_then(|t| self.editor.outline.explain(t.start));
        let value = word.and_then(|t| self.debug_value(&self.editor.text[t.start..t.end]));
        if note.is_none() && wrong.is_none() && value.is_none() {
            return;
        }
        egui::Tooltip::always_open(ui.ctx().clone(), ui.layer_id(), Id::new("code help"), egui::PopupAnchor::Pointer).show(|ui| {
            ui.set_max_width(460.0);
            if let Some(w) = wrong {
                ui.label(RichText::new(format!("⛔ {w}")).color(RED));
            }
            if let Some(v) = value {
                ui.label(RichText::new(format!("= {v}")).monospace().color(YELLOW));
            }
            if let Some(n) = note {
                ui.label(highlight(&n.title, FontId::monospace(12.5)));
                if !n.help.is_empty() {
                    ui.label(n.help);
                }
            }
        });
    }

    /// While the game is stopped by the debugger: what a variable has at that step.
    fn debug_value(&self, name: &str) -> Option<String> {
        let hit = self.play.as_ref()?.rt.debug_hit.as_ref()?;
        let snap = hit.trace.get(self.debug_step)?;
        snap.locals.iter().rev().chain(&snap.fields).find(|v| v.0 == name).map(|v| v.1.clone())
    }

    /// The suggestions under the cursor, and what the call around it takes over it.
    fn popup_ui(&mut self, ui: &egui::Ui, caret: &Rect, letter: f32) {
        let ctx = ui.ctx().clone();
        let view = ui.clip_rect();
        if !view.expand(4.0).contains(caret.center()) {
            return;
        }
        let screen = ctx.content_rect();
        let call = if self.code.call { self.editor.outline.call_help(self.selection_of_code(&ctx).1) } else { None };
        self.code.call = call.is_some();
        // the list goes over the line when there is no room under it
        let height = self.code.popup.as_ref().map_or(0.0, |p| p.choices.len().min(ROWS) as f32 * 20.0 + 90.0);
        let under = caret.bottom() + height < screen.bottom() || caret.top() - height < screen.top();
        if let Some(call) = call {
            let above = under || self.code.popup.is_none();
            call_ui(&ctx, &call, Pos2::new(caret.left(), if above { caret.top() - 4.0 } else { caret.bottom() + 4.0 }), above);
        }
        let Some(p) = &mut self.code.popup else { return };
        let x = caret.left() - p.spot.typed.chars().count() as f32 * letter - 26.0;
        let (pos, pivot) = if under { (Pos2::new(x, caret.bottom() + 3.0), Align2::LEFT_TOP) } else { (Pos2::new(x, caret.top() - 3.0), Align2::LEFT_BOTTOM) };
        let mut take = false;
        egui::Area::new(Id::new("suggestions")).order(egui::Order::Foreground).fixed_pos(pos).pivot(pivot).constrain(true).show(&ctx, |ui| {
            egui::Frame::popup(ui.style()).inner_margin(4).show(ui, |ui| take = p.ui(ui));
        });
        if take {
            self.accept(&ctx);
            self.focus_code(&ctx);
        }
    }
}

/// The part of a line a mistake is about: the name in its message, or all of the line.
fn wrong_part(text: &str, e: &CryoError) -> Option<Range<usize>> {
    let line = typing::line_range(text, e.line)?;
    let whole = &text[line.clone()];
    let named = e.message.split('`').skip(1).step_by(2).find_map(|name| {
        let query = Query { what: name.trim_end_matches("()").to_string(), case: true, word: true };
        query.find(whole).into_iter().next()
    });
    let part = named.unwrap_or_else(|| {
        let start = whole.len() - whole.trim_start().len();
        start..whole.trim_end().len().max(start)
    });
    Some(line.start + part.start..line.start + part.end)
}

fn zigzag(p: &egui::Painter, r: Rect) {
    let y = r.bottom() - 1.5;
    let n = (r.width() / 3.0).ceil() as usize;
    let points = (0..=n).map(|i| Pos2::new((r.left() + i as f32 * 3.0).min(r.right()), y + if i % 2 == 0 { 1.5 } else { -0.5 })).collect();
    p.add(Shape::line(points, Stroke::new(1.0, RED)));
}

/// What a call takes, with the value being written in evidence.
fn call_ui(ctx: &egui::Context, call: &CallHelp, pos: Pos2, above: bool) {
    let pivot = if above { Align2::LEFT_BOTTOM } else { Align2::LEFT_TOP };
    egui::Area::new(Id::new("call help")).order(egui::Order::Foreground).fixed_pos(pos).pivot(pivot).constrain(true).interactable(false).show(ctx, |ui| {
        egui::Frame::popup(ui.style()).inner_margin(6).show(ui, |ui| {
            ui.set_max_width(520.0);
            let font = FontId::monospace(12.5);
            let mut job = LayoutJob::default();
            let mut add = |text: &str, color: Color32| job.append(text, 0.0, TextFormat::simple(font.clone(), color));
            let plain = Color32::from_gray(190);
            add(&format!("{}(", call.name), plain);
            for (i, p) in call.params.iter().enumerate() {
                if i > 0 {
                    add(", ", plain);
                }
                add(p, if i == call.now { YELLOW } else { plain });
            }
            add(")", plain);
            if !call.gives.is_empty() {
                add(&format!(": {}", call.gives), Color32::from_gray(140));
            }
            job.wrap.max_width = 520.0;
            ui.label(job);
            if !call.help.is_empty() {
                ui.label(RichText::new(&call.help).small().weak());
            }
        });
    });
}

impl Popup {
    /// Draws the list; is one of them taken with a click?
    fn ui(&mut self, ui: &mut egui::Ui) -> bool {
        const WIDTH: f32 = 440.0;
        const ROW: f32 = 20.0;
        ui.set_width(WIDTH);
        ui.spacing_mut().item_spacing = vec2(0.0, 3.0);
        let shown = self.choices.len().min(ROWS);
        let (list, r) = ui.allocate_exact_size(vec2(WIDTH, shown as f32 * ROW), Sense::click());
        if r.hovered() {
            let wheel = ui.input_mut(|i| std::mem::take(&mut i.smooth_scroll_delta.y));
            if wheel != 0.0 {
                let to = self.top as f32 - wheel / ROW;
                self.top = if wheel > 0.0 { to.floor() } else { to.ceil() }.clamp(0.0, (self.choices.len() - shown) as f32) as usize;
            }
        }
        let p = ui.painter_at(list);
        let mono = FontId::monospace(13.0);
        for (i, c) in self.choices.iter().enumerate().skip(self.top).take(shown) {
            let rect = Rect::from_min_size(list.min + vec2(0.0, (i - self.top) as f32 * ROW), vec2(WIDTH, ROW));
            if i == self.at {
                if self.sure {
                    p.rect_filled(rect, 3.0, Color32::from_rgb(38, 72, 110));
                } else {
                    p.rect_stroke(rect.shrink(1.0), 3.0, Stroke::new(1.0, Color32::from_rgb(60, 95, 135)), egui::StrokeKind::Inside);
                }
            }
            let (mark, color) = match c.icon {
                Icon::Call => ("ƒ", Color32::from_rgb(200, 150, 250)),
                Icon::Value => ("x", Color32::from_rgb(120, 190, 250)),
                Icon::Word => ("≡", Color32::from_gray(150)),
                Icon::Event => ("⚡", Color32::from_rgb(245, 190, 90)),
                Icon::Text => ("\"", Color32::from_rgb(160, 210, 130)),
            };
            p.text(Pos2::new(rect.left() + 11.0, rect.center().y), Align2::CENTER_CENTER, mark, FontId::proportional(13.0), color);
            let kind = p.layout_no_wrap(c.kind.clone(), FontId::proportional(12.0), Color32::from_gray(135));
            let room = WIDTH - 36.0 - kind.size().x;
            p.galley(Pos2::new(rect.right() - 8.0 - kind.size().x, rect.center().y - kind.size().y / 2.0), kind, Color32::GRAY);
            let mut job = LayoutJob::simple_singleline(c.name.clone(), mono.clone(), Color32::from_gray(225));
            job.wrap = egui::text::TextWrapping::truncate_at_width(room);
            let name = ui.fonts_mut(|f| f.layout_job(job));
            p.galley(Pos2::new(rect.left() + 22.0, rect.center().y - name.size().y / 2.0), name, Color32::WHITE);
        }
        // how much of the list is on screen
        if self.choices.len() > shown {
            let part = |n: usize| list.top() + list.height() * n as f32 / self.choices.len() as f32;
            let bar = Rect::from_x_y_ranges(list.right() - 3.0..=list.right(), part(self.top)..=part(self.top + shown));
            p.rect_filled(bar, 1.5, Color32::from_gray(90));
        }
        // what the chosen one is
        if let Some(c) = self.choices.get(self.at) {
            if c.title != c.name || !c.help.is_empty() {
                ui.separator();
            }
            if c.title != c.name {
                let mut job = highlight(&c.title, FontId::monospace(12.0));
                job.wrap.max_width = WIDTH;
                ui.label(job);
            }
            if !c.help.is_empty() {
                ui.add(egui::Label::new(RichText::new(&c.help).size(12.5).color(Color32::from_gray(170))).wrap());
            }
        }
        let clicked = r.clicked().then(|| r.interact_pointer_pos()).flatten();
        if let Some(pos) = clicked {
            self.at = (self.top + ((pos.y - list.top()) / ROW) as usize).min(self.choices.len() - 1);
        }
        clicked.is_some()
    }
}
