//! The whole editor driven without a window: frames run on a plain egui context, clicks go to
//! the widgets by the text they show. (Only the 3D picture needs a graphics card.)

use super::*;
use std::path::Path;
use egui::{Event, Modifiers, PointerButton, Pos2, Rect};
use glam::Vec3;
use std::cell::RefCell;

// the real dialogs are not used here
use rfd as _;

thread_local! {
    /// What the system's file dialogs answer, in order (nothing: cancelled).
    static PICKS: RefCell<Vec<PathBuf>> = const { RefCell::new(vec![]) };
}

/// Stands in for the system's file dialogs.
pub struct FileDialog;

impl FileDialog {
    pub fn new() -> Self {
        FileDialog
    }
    pub fn set_title(self, _: impl Into<String>) -> Self {
        self
    }
    pub fn add_filter(self, _: impl Into<String>, _: &[impl ToString]) -> Self {
        self
    }
    fn next() -> Option<PathBuf> {
        PICKS.with(|p| (!p.borrow().is_empty()).then(|| p.borrow_mut().remove(0)))
    }
    pub fn pick_file(self) -> Option<PathBuf> {
        Self::next()
    }
    pub fn pick_files(self) -> Option<Vec<PathBuf>> {
        Self::next().map(|p| vec![p])
    }
    pub fn pick_folder(self) -> Option<PathBuf> {
        Self::next()
    }
}

struct Bot {
    ctx: egui::Context,
    app: App,
    time: f64,
    mods: Modifiers,
    /// Every text on screen in the last frame, with where it is.
    texts: Vec<(String, Rect)>,
    /// Texts that go past the right side of the panel they are in.
    cut: Vec<(String, Rect)>,
    size: egui::Vec2,
    commands: Vec<egui::ViewportCommand>,
    /// The Shift, Ctrl... that the editor was told about.
    told: Modifiers,
    /// For how long nothing has to be drawn again, if no one does anything.
    rest: std::time::Duration,
    dir: PathBuf,
    /// The project stays when this ends, for another one to open.
    keep: bool,
}

impl Drop for Bot {
    fn drop(&mut self) {
        if !self.keep {
            std::fs::remove_dir_all(&self.dir).ok();
        }
    }
}

fn collect(shape: &egui::Shape, clip: Rect, out: &mut Vec<(String, Rect)>) {
    match shape {
        egui::Shape::Vec(v) => v.iter().for_each(|s| collect(s, clip, out)),
        egui::Shape::Text(t) => {
            let r = t.galley.rect.translate(t.pos.to_vec2());
            if clip.intersects(r) {
                out.push((t.galley.text().to_string(), r.intersect(clip)));
            }
        }
        _ => {}
    }
}

fn collect_cut(shape: &egui::Shape, clip: Rect, out: &mut Vec<(String, Rect)>) {
    match shape {
        egui::Shape::Vec(v) => v.iter().for_each(|s| collect_cut(s, clip, out)),
        egui::Shape::Text(t) => {
            let r = t.galley.rect.translate(t.pos.to_vec2());
            if r.right() > clip.right() + 1.0 && r.top() < clip.bottom() && r.bottom() > clip.top() {
                out.push((t.galley.text().to_string(), r));
            }
            // a word broken in the middle: the text got no room at all
            let letter = |g: Option<&egui::epaint::text::Glyph>| g.map(|g| g.chr.is_alphanumeric()).unwrap_or(false);
            if t.galley.rows.windows(2).any(|w| !w[0].ends_with_newline && letter(w[0].glyphs.last()) && letter(w[1].glyphs.first())) {
                out.push((format!("broken: {}", t.galley.text()), r));
            }
        }
        _ => {}
    }
}

fn folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("cryo_ui_{name}_{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    std::fs::create_dir_all(&dir).unwrap();
    dir.canonicalize().unwrap()
}

impl Bot {
    /// The editor on a new project with the example game.
    fn new(name: &str) -> Bot {
        Bot::on(folder(name), None)
    }

    fn on(dir: PathBuf, game: Option<project::GameConfig>) -> Bot {
        let ctx = egui::Context::default();
        let settings = Settings { tour_seen: true, ..Default::default() };
        let app = App::with_context(&ctx, None, dir.clone(), false, game, settings);
        let mut b = Bot { ctx, app, time: 0.0, mods: Modifiers::NONE, told: Modifiers::NONE, texts: vec![], cut: vec![], size: egui::vec2(1500.0, 950.0), commands: vec![], rest: Default::default(), dir, keep: false };
        b.frames(3);
        b
    }

    fn frame(&mut self, events: Vec<Event>) {
        self.frame_with(events, |_| {});
    }

    fn frame_with(&mut self, events: Vec<Event>, change: impl Fn(&mut egui::RawInput)) {
        self.time += 1.0 / 60.0;
        let mut input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
            time: Some(self.time),
            events: (self.mods != self.told).then_some(Event::ModifiersChanged(self.mods)).into_iter().chain(events).collect(),
            ..Default::default()
        };
        self.told = self.mods;
        change(&mut input);
        // the frame-rate limit must not make the tests wait
        self.app.last_frame = Instant::now() - std::time::Duration::from_secs(1);
        let app = &mut self.app;
        let mut out = self.ctx.run_ui(input, |ui| app.run_frame(ui));
        out.textures_delta.clear();
        self.texts.clear();
        self.cut.clear();
        for s in &out.shapes {
            collect_cut(&s.shape, s.clip_rect, &mut self.cut);
            collect(&s.shape, s.clip_rect, &mut self.texts);
        }
        self.rest = out.viewport_output.values().map(|v| v.repaint_delay).min().unwrap();
        self.commands = out.viewport_output.into_values().flat_map(|v| v.commands).collect();
    }

    fn frames(&mut self, n: usize) {
        for _ in 0..n {
            self.frame(vec![]);
        }
    }

    fn click_at(&mut self, pos: Pos2) {
        self.press_at(pos, PointerButton::Primary);
    }

    fn press_at(&mut self, pos: Pos2, button: PointerButton) {
        let ev = |pressed| Event::PointerButton { pos, button, pressed, modifiers: self.mods };
        let (down, up) = (ev(true), ev(false));
        self.frame(vec![Event::PointerMoved(pos)]);
        self.frame(vec![down]);
        self.frame(vec![up]);
        self.frames(2);
    }

    fn find(&self, text: &str) -> Option<Rect> {
        self.texts.iter().rev().find(|(t, _)| t.trim() == text).map(|t| t.1)
    }

    fn sees(&self, part: &str) -> bool {
        self.texts.iter().any(|(t, _)| t.contains(part))
    }

    fn click(&mut self, text: &str) {
        let Some(r) = self.find(text) else {
            let all: Vec<&str> = self.texts.iter().map(|t| t.0.as_str()).collect();
            panic!("no `{text}` on screen: {all:?}");
        };
        self.click_at(r.center());
    }

    fn key(&mut self, key: Key) {
        let ev = |pressed| Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: self.mods };
        let (down, up) = (ev(true), ev(false));
        self.frame(vec![down]);
        self.frame(vec![up]);
        self.frame(vec![]);
    }

    fn cmd(&mut self, key: Key) {
        self.mods = Modifiers::COMMAND | Modifiers::CTRL;
        self.key(key);
        self.mods = Modifiers::NONE;
        self.frame(vec![]);
    }

    fn st(&mut self) -> &mut State {
        &mut self.app.st
    }

    /// egui writes a warning over widgets that share an id (a click on one could answer for another).
    fn id_clashes(&self) -> Vec<&str> {
        self.texts.iter().map(|t| t.0.as_str()).filter(|t| t.contains("use of widget ID") || t.contains("use of ID") || t.contains("Double use")).collect()
    }

    fn errors(&self) -> Vec<String> {
        self.app.st.logs.iter().filter(|l| l.level == LogLevel::Error && !l.text.contains("OpenGL")).map(|l| l.text.clone()).collect()
    }
}

/// Marks the scene as changed, as moving an object does.
fn touch_scene(b: &mut Bot) {
    b.st().scene.entities[0].position.x += 1.0;
    b.frames(2);
    assert!(b.st().scene_dirty());
}

#[test]
fn unsaved_work_is_never_thrown_away_without_asking() {
    let mut b = Bot::new("unsaved");
    let first = b.st().scene_path.clone();
    let file = b.dir.join(&first);
    // nothing changed: a new scene opens at once
    b.st().ask(Pending::NewScene);
    assert_ne!(b.st().scene_path, first);
    b.st().ask(Pending::Scene(first.clone()));
    b.frames(2);
    assert!(b.sees("Save the changes?"), "the new scene was never saved");
    b.click("Don't save");
    assert_eq!(b.st().scene_path, first);

    // Cancel keeps everything as it was
    touch_scene(&mut b);
    let x = b.st().scene.entities[0].position.x;
    b.st().ask(Pending::NewScene);
    b.frames(2);
    b.click("Cancel");
    assert_eq!((b.st().scene_path.clone(), b.st().scene.entities[0].position.x), (first.clone(), x));
    assert!(b.st().scene_dirty() && b.st().pending.is_none());

    // closing the window waits for the answer
    let id = egui::ViewportId::ROOT;
    b.frame_with(vec![], |i| {
        i.viewports.entry(id).or_default().events.push(egui::ViewportEvent::Close);
    });
    assert!(b.commands.iter().any(|c| *c == egui::ViewportCommand::CancelClose), "{:?}", b.commands);
    b.frames(2);
    b.click("Save");
    assert!(b.st().quit_now && !b.st().scene_dirty());
    let saved = Scene::from_json(&std::fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!(saved.entities[0].position.x, x, "Save wrote the scene");
}

#[test]
fn a_script_being_edited_survives_opening_another() {
    let mut b = Bot::new("script");
    let player = "scripts/Player.cryo".to_string();
    b.st().open_script(&player);
    b.st().editor.text.push_str("\n// mine");
    b.st().open_script(&player);
    assert!(b.st().editor.text.ends_with("// mine"), "opening it again keeps the changes");
    b.st().open_script("scripts/Coin.cryo");
    b.frames(2);
    assert_eq!(b.st().editor.path.as_deref(), Some("scripts/Coin.cryo"));
    assert!(b.sees("Player.cryo *") && b.sees("Coin.cryo"), "one tab for each: {:?}", b.texts);
    assert_eq!(b.st().dirty_scripts(), [player.clone()]);
    // a click brings it back as it was; closing it asks
    b.click("Player.cryo *");
    assert!(b.st().editor.text.ends_with("// mine"));
    let close = |b: &mut Bot| {
        b.st().ask(Pending::CloseScript("scripts/Player.cryo".into()));
        b.frames(2);
    };
    close(&mut b);
    assert!(b.sees("Save the changes?"));
    b.click("Cancel");
    assert!(b.st().editor.dirty() && b.st().script_tabs.len() == 2);
    close(&mut b);
    b.click("Save");
    let on_disk = |b: &Bot| std::fs::read_to_string(b.dir.join("scripts/Player.cryo")).unwrap();
    assert!(on_disk(&b).ends_with("// mine"));
    assert_eq!(b.st().editor.path.as_deref(), Some("scripts/Coin.cryo"), "the one beside it is in front");
    // Ctrl+S writes all of them
    b.st().open_script(&player);
    b.st().editor.text.push_str("\n// more");
    b.st().open_script("scripts/Coin.cryo");
    b.st().editor.text.push_str("\n// too");
    b.cmd(Key::S);
    assert!(b.st().dirty_scripts().is_empty() && on_disk(&b).ends_with("// more"));
    assert!(std::fs::read_to_string(b.dir.join("scripts/Coin.cryo")).unwrap().ends_with("// too"));
    assert_eq!(b.errors(), Vec::<String>::new());
}

#[test]
fn a_broken_scene_is_reported_and_never_overwritten() {
    let dir = folder("broken");
    std::fs::create_dir_all(dir.join("scenes")).unwrap();
    std::fs::write(dir.join("scenes/Level.cryoscene"), "{ half a sce").unwrap();
    let mut b = Bot::on(dir.clone(), None);
    assert!(b.errors().iter().any(|e| e.contains("Level.cryoscene")), "{:?}", b.errors());
    b.cmd(Key::S);
    assert_eq!(std::fs::read_to_string(dir.join("scenes/Level.cryoscene")).unwrap(), "{ half a sce");
}

#[test]
fn lists_can_be_typed_with_their_separators() {
    for (sep, typed, want) in [
        (ListSep::Comma, "Easy, Very hard, Insane", vec!["Easy", "Very hard", "Insane"]),
        (ListSep::Space, "1 2 q", vec!["1", "2", "q"]),
        (ListSep::Line, "Mind the gap\nJump twice", vec!["Mind the gap", "Jump twice"]),
    ] {
        let ctx = egui::Context::default();
        let mut items: Vec<String> = vec![];
        let run = |events: Vec<Event>, items: &mut Vec<String>, focus: bool| {
            let mut out = ctx.run_ui(egui::RawInput { events, ..Default::default() }, |ui| {
                let r = list_edit(ui, "list", items, sep, |t| t);
                if focus {
                    r.request_focus();
                }
            });
            out.textures_delta.clear();
        };
        run(vec![], &mut items, true);
        for c in typed.chars() {
            let ev = if c == '\n' {
                Event::Key { key: Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE }
            } else {
                Event::Text(c.to_string())
            };
            run(vec![ev], &mut items, false);
        }
        assert_eq!(items, want);
        // a change from outside shows up even while typing
        items = vec!["other".into()];
        run(vec![Event::Text("x".into())], &mut items, false);
        assert!(items[0].contains("other"), "{items:?}");
    }
}

#[test]
fn shift_ctrl_and_alt_are_keys_and_losing_the_window_lets_go() {
    let mut b = Bot::new("keys");
    b.st().start_play();
    b.frames(2);
    b.mods = Modifiers::SHIFT;
    b.frame(vec![Event::Key { key: Key::ShiftLeft, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::SHIFT }]);
    assert!(b.st().input.pressed.contains("shift") && b.st().input.down.contains("shift"));
    b.frame(vec![]);
    assert!(!b.st().input.pressed.contains("shift") && b.st().input.down.contains("shift"));
    b.mods = Modifiers::NONE;
    b.frame(vec![]);
    assert!(b.st().input.released.contains("shift") && !b.st().input.down.contains("shift"));
    // W held when the player switches to another window
    b.frame(vec![Event::Key { key: Key::W, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE }]);
    assert!(b.st().input.down.contains("w"));
    b.frame_with(vec![], |i| i.focused = false);
    assert!(b.st().input.released.contains("w") && !b.st().input.down.contains("w"));
}

#[test]
fn cancelling_a_mesh_edit_leaves_the_file_alone() {
    let mut b = Bot::new("meshcancel");
    // a model made elsewhere, with normals of its own
    let src = "# from another program\nv 0 0 0\nv 1 0 0\nv 0 1 0\nvn 0 0.6 0.8\nf 1//1 2//1 3//1\n";
    let rel = "models/import.obj";
    std::fs::write(b.dir.join(rel), src).unwrap();
    let id = b.st().scene.add_mesh(Shape::Cube);
    b.st().scene.get_mut(id).unwrap().mesh.as_mut().unwrap().model = Some(rel.into());
    let path = b.dir.join(rel);
    let read = || std::fs::read_to_string(&path).unwrap();
    for save in [false, true] {
        b.st().start_mesh_edit(id);
        assert!(b.st().mesh_edit.is_some());
        b.st().finish_mesh_edit(save);
        assert_eq!(read(), src, "nothing was changed (save: {save})");
    }
    b.st().start_mesh_edit(id);
    b.st().mesh_edit.as_mut().unwrap().selection = [0].into_iter().collect();
    b.st().mesh_op("extrude");
    b.st().finish_mesh_edit(false);
    assert_eq!(read(), src, "cancelled");
    b.st().start_mesh_edit(id);
    b.st().mesh_edit.as_mut().unwrap().selection = [0].into_iter().collect();
    b.st().mesh_op("extrude");
    b.st().finish_mesh_edit(true);
    assert_ne!(read(), src, "saved");
}

#[test]
fn objects_can_be_moved_with_a_key_selected_in_the_curves() {
    let mut b = Bot::new("curves");
    let id = b.st().scene.entities[0].id;
    let mut clip = crate::anim::Clip::new("Move");
    clip.duration = 2.0;
    let tr = clip.track_mut(id, crate::anim::Property::Position);
    tr.set_key(0.0, [0.0; 3]);
    tr.set_key(1.0, [1.0, 0.0, 0.0]);
    let st = b.st();
    st.scene.animations.push(clip);
    st.timeline.clip = st.scene.animations.len() - 1;
    st.timeline.curves = true;
    st.timeline.selected_key = Some((0, 0));
    st.focus_tab = Some(Tab::Timeline);
    b.frames(3);
    b.st().scene.get_mut(id).unwrap().position.x = 7.0; // the gizmo
    b.frames(3);
    assert_eq!(b.st().scene.get(id).unwrap().position.x, 7.0);
}

/// A clip that takes the first of three cubes 2 m to the side in one second, open in the Timeline.
fn a_slide(name: &str) -> (Bot, u64) {
    let mut b = Bot::new(name);
    let id = row_of_cubes(&mut b)[0];
    let mut clip = crate::anim::Clip::new("Slide");
    clip.duration = 1.0;
    let track = clip.track_mut(id, crate::anim::Property::Position);
    track.set_key(0.0, [0.0, 5.0, 0.0]);
    track.set_key(1.0, [2.0, 5.0, 0.0]);
    track.keys[0].ease = crate::anim::Ease::Linear;
    let st = b.st();
    st.scene.animations.push(clip);
    st.timeline.clip = st.scene.animations.len() - 1;
    st.focus_tab = Some(Tab::Timeline);
    st.save_scene();
    b.frames(3);
    (b, id)
}

fn place(b: &mut Bot, id: u64) -> Vec3 {
    b.st().scene.get(id).unwrap().position
}

#[test]
fn a_preview_leaves_the_scene_as_it_was() {
    let (mut b, id) = a_slide("preview");
    let (own, end) = (Vec3::new(0.0, 5.0, 0.0), Vec3::new(2.0, 5.0, 0.0));
    let steps = b.st().history.undo_names().count();
    assert!(!b.st().scene_dirty() && !b.sees("Leave the preview"));
    // it plays to the end, and waits there to be looked at
    b.click("▶ Preview");
    b.frames(20);
    let x = place(&mut b, id).x;
    assert!(x > 0.1 && x < 1.0, "{x}");
    b.frames(60);
    assert_eq!(place(&mut b, id), end);
    assert!(b.sees("Leave the preview") && b.sees("Slide · 1.00 s"));
    assert!(!b.st().scene_dirty() && b.st().history.undo_names().count() == steps, "nothing changed");
    // saving in the middle of it, with something that did change
    b.st().scene.fog = 0.02;
    b.frames(2);
    assert!(b.st().scene_dirty());
    b.cmd(Key::S);
    let file = b.st().scene_path.clone();
    let path = b.dir.join(file);
    let saved = Scene::from_json(&std::fs::read_to_string(path).unwrap()).unwrap();
    assert_eq!((saved.get(id).unwrap().position, saved.fog), (own, 0.02));
    assert!(!b.st().scene_dirty() && place(&mut b, id) == end);
    b.cmd(Key::Z);
    assert!(b.st().scene.fog != 0.02 && place(&mut b, id) == end, "the preview goes on");
    // the button, another tab over the Timeline, and the game
    b.click("◀ Leave the preview");
    assert_eq!(place(&mut b, id), own);
    b.st().timeline_seek(1.0);
    b.click("📁 Content");
    assert!(place(&mut b, id) == own && !b.sees("Leave the preview"));
    b.click("🎬 Timeline");
    assert!(place(&mut b, id) == end && b.sees("Leave the preview"), "it was only waiting");
    b.st().start_play();
    assert_eq!(place(&mut b, id), own);
    b.frames(3);
    b.st().stop_play();
    b.frames(3);
    assert_eq!(place(&mut b, id), own);
    // a clip that goes away takes its pose with it
    b.st().timeline_seek(1.0);
    b.frames(2);
    b.st().scene.animations.clear();
    b.frames(2);
    assert_eq!(place(&mut b, id), own);
}

#[test]
fn what_is_moved_in_a_preview_becomes_a_key_or_goes_back() {
    let (mut b, id) = a_slide("previewkeys");
    let (own, middle, high) = (Vec3::new(0.0, 5.0, 0.0), Vec3::new(1.0, 5.0, 0.0), Vec3::new(1.0, 9.0, 0.0));
    let keys = |b: &mut Bot| b.st().scene.animations.last().unwrap().tracks[0].keys.len();
    b.st().timeline_seek(0.5);
    b.frames(2);
    assert!(place(&mut b, id) == middle && !b.sees("Record key"));
    let lift = |b: &mut Bot| {
        b.st().scene.get_mut(id).unwrap().position = high; // (the gizmo)
        b.frames(3);
        assert!(place(b, id) == high && b.sees("Record key"), "it stays where it was put");
    };
    lift(&mut b);
    assert!(!b.st().scene_dirty());
    b.cmd(Key::Z);
    assert!(place(&mut b, id) == middle && !b.sees("Record key"), "back to where the clip has it");
    // recorded, it is a change like any other
    lift(&mut b);
    b.click("◆ Record key");
    b.frames(2);
    assert!(keys(&mut b) == 3 && b.st().scene_dirty() && !b.sees("Record key"));
    assert_eq!(place(&mut b, id), high);
    b.cmd(Key::Z);
    b.frames(2);
    assert!(keys(&mut b) == 2 && place(&mut b, id) == middle, "the pose follows the clip");
    // without a key it goes back, and that is told
    lift(&mut b);
    b.st().leave_preview();
    assert_eq!(place(&mut b, id), own);
    assert!(b.st().logs.last().unwrap().text.starts_with("Cube went back"));
    // the place of its own is what a new parent keeps
    b.st().timeline_seek(1.0);
    let other = b.st().scene.find_by_name("Cube 3").unwrap();
    b.st().set_parent(id, Some(other));
    b.st().leave_preview();
    assert_eq!(b.st().scene.world_matrix(id).w_axis.truncate(), own);
    assert_eq!(b.st().scene.get(id).unwrap().parent, Some(other));
}

#[test]
fn play_opens_the_game_whatever_the_old_errors_say() {
    let mut b = Bot::new("play");
    b.st().error("an old problem");
    b.st().start_play();
    assert!(b.st().focus_tab == Some(Tab::Game), "old errors do not matter");
    b.frames(5);
    b.st().stop_play();
    b.frames(2);
    // a script that fails while starting does
    std::fs::write(b.dir.join("scripts/Bad.cryo"), "script Bad {\n on start() {\n  nope()\n }\n}\n").unwrap();
    b.st().scene.entities[0].script = Some(crate::scene::ScriptRef { path: "scripts/Bad.cryo".into(), props: Default::default() });
    b.st().start_play();
    assert!(b.st().focus_tab == Some(Tab::Console));
}

#[test]
fn an_exported_game_does_not_stop_with_an_editor_shortcut() {
    let dir = folder("gameonly");
    let scene = project::ensure_project(&dir).unwrap();
    let mut b = Bot::on(dir, Some(project::GameConfig { title: "Game".into(), scene }));
    assert!(b.st().playing());
    b.cmd(Key::P);
    assert!(b.st().playing(), "Ctrl+P is the editor's");
}

/// Every window, tab and object of the example projects is shown at least once.
fn tour(mut b: Bot) {
    for tab in [Tab::Scene, Tab::Game, Tab::Script, Tab::Content, Tab::Console, Tab::Timeline] {
        b.st().focus_tab = Some(tab);
        b.frames(2);
    }
    let st = b.st();
    st.show_about = true;
    st.show_profiler = true;
    st.nav.show = true;
    b.frames(2);
    b.st().show_about = false;
    b.st().show_profiler = false;
    for (open, tabs) in [(0, 8), (1, 1), (2, 8)] {
        let st = b.st();
        (st.show_menus_editor, st.show_hud_editor, st.show_rpg_editor) = (open == 0, open == 1, open == 2);
        for t in 0..tabs {
            let id = egui::Id::new(if open == 0 { "menus_tab" } else { "rpg_tab" });
            b.ctx.data_mut(|d| d.insert_temp(id, t as u8));
            b.frames(2);
            assert_eq!(b.id_clashes(), Vec::<&str>::new());
        }
    }
    let st = b.st();
    (st.show_menus_editor, st.show_hud_editor, st.show_rpg_editor) = (false, false, false);
    b.st().show_controls = true;
    b.st().show_tutorials = true;
    b.frames(2);
    b.st().show_controls = false;
    b.st().show_tutorials = false;
    b.st().focus_tab = Some(Tab::Scene);
    let ids: Vec<u64> = b.st().scene.entities.iter().map(|e| e.id).collect();
    for id in ids {
        b.st().selected = Some(id);
        b.frames(2);
        assert_eq!(b.id_clashes(), Vec::<&str>::new());
    }
    assert_eq!(b.errors(), Vec::<String>::new());
    // and the game itself, for a while
    b.st().start_play();
    b.frames(60);
    assert!(b.st().playing());
    assert_eq!(b.errors(), Vec::<String>::new());
}

#[test]
fn every_panel_works_on_the_example_game() {
    tour(Bot::new("tour"));
}

#[test]
fn every_panel_works_on_ashen_keep() {
    let dir = folder("tour_ashen");
    crate::ashen::create(&dir).unwrap();
    tour(Bot::on(dir, None));
}

#[test]
fn every_panel_works_on_outpost_kestrel() {
    let dir = folder("tour_outpost");
    crate::outpost::create(&dir).unwrap();
    tour(Bot::on(dir, None));
}

#[test]
fn numbers_that_are_not_numbers_are_not_accepted() {
    let mut v = 2.5f32;
    let ctx = egui::Context::default();
    let mut typed = |text: &str| {
        v = 2.5;
        let field = |events: Vec<Event>, v: &mut f32| {
            let mut out = ctx.run_ui(egui::RawInput { events, ..Default::default() }, |ui| {
                let r = ui.add(crate::panels::num(v));
                if !r.has_focus() && ctx.input(|i| i.pointer.latest_pos().is_none()) {
                    r.request_focus();
                }
            });
            out.textures_delta.clear();
        };
        field(vec![], &mut v);
        field(vec![], &mut v);
        let all = Event::Key { key: Key::A, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::COMMAND };
        field(vec![all, Event::Text(text.into())], &mut v);
        field(vec![Event::Key { key: Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE }], &mut v);
        v
    };
    assert_eq!(typed("7"), 7.0);
    assert_eq!(typed("1,5"), 1.5, "a comma is a decimal point too");
    assert_eq!(typed("nan"), 2.5);
    assert_eq!(typed("inf"), 2.5);
    assert_eq!(typed("1e999"), 2.5);
    assert_eq!(typed("1e30"), 1e9);
}

#[test]
fn objects_in_a_parent_squashed_flat_stay_where_they_are() {
    let mut b = Bot::new("flat_parent");
    let parent = b.st().scene.add_mesh(Shape::Cube);
    let child = b.st().scene.add_mesh(Shape::Cube);
    {
        let s = &mut b.st().scene;
        s.get_mut(parent).unwrap().scale = Vec3::new(1.0, 0.0, 1.0);
        let c = s.get_mut(child).unwrap();
        c.parent = Some(parent);
        c.position = Vec3::new(0.0, 1.0, 0.0);
        c.physics = Some(crate::scene::Physics::new(crate::scene::BodyKind::Dynamic, crate::scene::ColliderShape::Box));
        c.physics.as_mut().unwrap().velocity = Vec3::new(1.0, 2.0, 3.0);
    }
    for engine in [crate::scene::PhysicsEngine::Classic, crate::scene::PhysicsEngine::Rapier] {
        b.st().scene.physics_engine = engine;
        b.st().start_play();
        b.frames(20);
        assert!(b.st().scene.get(child).unwrap().position.is_finite(), "{engine:?}");
        b.st().stop_play();
        b.frames(2);
    }
    // a model in millimetres is tiny, not flat: it still collides and can be moved
    let world = glam::Mat4::from_scale(Vec3::splat(0.0005));
    assert!(crate::scene::inverse_of(world).is_some());
    assert!(crate::scene::inverse_of(glam::Mat4::from_scale(Vec3::new(1.0, 0.0, 1.0))).is_none());
}

fn number_from(name: &str, or: u64) -> u64 {
    std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(or)
}

/// Numbers at random below the one given. `CRYO_SEED=n` tries others.
fn dice(seed: u64) -> impl FnMut(usize) -> usize {
    let mut state = seed.wrapping_add(number_from("CRYO_SEED", 0) * 1000).wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    move |n: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state >> 11) as usize % n
    }
}

/// A user who clicks, drags and types at random: nothing may crash the editor.
/// `CRYO_MONKEY=steps` and `CRYO_SEED=n` try other walks.
fn monkey(mut b: Bot, seed: u64) {
    let steps = number_from("CRYO_MONKEY", 250);
    let mut rnd = dice(seed);
    let keys = [
        Key::Delete, Key::Escape, Key::Enter, Key::Tab, Key::Space, Key::A, Key::B, Key::D, Key::E, Key::F, Key::G, Key::I, Key::L, Key::M, Key::N,
        Key::O, Key::R, Key::U, Key::W, Key::X, Key::Num1, Key::Num2, Key::Num3, Key::F1, Key::F4, Key::F5, Key::F9, Key::F10, Key::ArrowUp, Key::ArrowDown,
    ];
    for step in 0..steps {
        let pos = if rnd(3) > 0 && !b.texts.is_empty() {
            // mostly on something written: buttons, fields, rows
            let (text, r) = b.texts[rnd(b.texts.len())].clone();
            if ["English", "Portugu"].iter().any(|l| text.contains(l)) {
                continue; // the language is shared with the tests running beside this one
            }
            r.center()
        } else {
            Pos2::new(rnd(1500) as f32, rnd(950) as f32)
        };
        let end = Pos2::new(rnd(1500) as f32, rnd(950) as f32);
        let here = format!("seed {seed}, step {step}");
        match rnd(20) {
            0..=9 => b.click_at(pos),
            10 => b.press_at(pos, PointerButton::Secondary),
            11..=13 => {
                let button = [PointerButton::Primary, PointerButton::Secondary, PointerButton::Middle][rnd(3)];
                let mods = b.mods;
                b.frame(vec![Event::PointerMoved(pos)]);
                b.frame(vec![Event::PointerButton { pos, button, pressed: true, modifiers: mods }]);
                for i in 1..=4 {
                    b.frame(vec![Event::PointerMoved(pos + (end - pos) * (i as f32 / 4.0) * if rnd(2) == 0 { 0.1 } else { 1.0 })]);
                }
                b.frame(vec![Event::PointerButton { pos: end, button, pressed: false, modifiers: mods }]);
            }
            14 | 15 => b.key(keys[rnd(keys.len())]),
            16 => b.cmd([Key::Z, Key::Y, Key::D, Key::S, Key::P, Key::C, Key::V, Key::A][rnd(8)]),
            17 => {
                let text = ["7", "-1", "0", "1e9", "nan", "a, b", "", "ç ã", "999999999", "\u{1F600}"][rnd(10)];
                b.cmd(Key::A);
                b.frame(vec![Event::Text(text.into())]);
                b.key(Key::Enter);
            }
            18 => {
                b.frame(vec![Event::PointerMoved(pos)]);
                let d = rnd(400) as f32 - 200.0;
                b.frame(vec![Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: egui::vec2(0.0, d),
                    phase: egui::TouchPhase::Move,
                    modifiers: Modifiers::NONE,
                }]);
            }
            _ => {
                // jump to another object
                let ids: Vec<u64> = b.st().scene.entities.iter().map(|e| e.id).collect();
                if !ids.is_empty() {
                    b.st().selected = Some(ids[rnd(ids.len())]);
                }
            }
        }
        b.frames(1);
        let playing = b.st().playing();
        let bad = b
            .st()
            .scene
            .entities
            .iter()
            .find(|e| !e.position.is_finite() || !e.scale.is_finite() || !e.rotation.is_finite())
            .map(|e| format!("{} at {} turned {} scale {}, playing: {playing}, {:?}", e.name, e.position, e.rotation, e.scale, e.physics.as_ref().map(|p| (p.velocity, p.angular))));
        assert_eq!(bad, None, "{here}: an object lost its place");
        assert_eq!(b.id_clashes(), Vec::<&str>::new(), "{here}");
        // what is on screen can always be saved and read back
        if step % 50 == 0 {
            let json = b.st().scene.to_json();
            let again = Scene::from_json(&json).unwrap_or_else(|e| panic!("{here}: {e}"));
            assert_eq!(again.to_json(), json, "{here}");
        }
    }
}

#[test]
fn random_clicks_and_keys_never_crash_the_editor() {
    monkey(Bot::new("monkey"), 7);
}

#[test]
fn random_clicks_and_keys_never_crash_the_rpg_example() {
    let dir = folder("monkey_ashen");
    crate::ashen::create(&dir).unwrap();
    monkey(Bot::on(dir, None), 11);
}

/// On the size of a small laptop nothing in the Inspector is out of reach at the side.
#[test]
fn the_inspector_fits_a_small_window() {
    let dir = folder("narrow");
    crate::outpost::create(&dir).unwrap();
    let mut b = Bot::on(dir, None);
    b.size = egui::vec2(1280.0, 800.0);
    b.st().add_face_example();
    let face = b.st().selected.and_then(|id| b.st().scene.get_mut(id)).and_then(|e| e.mesh.as_mut()).unwrap();
    face.morphs = [("Open".to_string(), 0.5), ("Blink".to_string(), 1.0)].into();
    b.frames(2);
    let mut wrong = std::collections::BTreeSet::new();
    for lang in crate::i18n::Lang::ALL {
        crate::i18n::set_lang(lang);
        // one object of each kind of parts is enough
        let mut seen = std::collections::HashSet::new();
        let mut ids: Vec<u64> = vec![];
        for e in &b.st().scene.entities {
            let kind = (e.mesh.is_some(), e.light.is_some(), e.physics.as_ref().map(|p| p.kind == crate::scene::BodyKind::Dynamic), e.script.as_ref().map(|s| s.path.clone()), e.camera.is_some());
            if seen.insert(format!("{kind:?}")) {
                ids.push(e.id);
            }
        }
        for id in ids {
            b.st().selected = Some(id);
            b.frames(2);
            wrong.extend(b.cut.iter().filter(|(t, _)| t != "☀") // (the sun in the Scene view)
                .filter(|(_, r)| r.left() > 1000.0).map(|(t, r)| format!("{t:?} {id} {:.0}..{:.0} y {:.0}", r.left(), r.right(), r.top())));
        }
    }
    crate::i18n::set_lang(crate::i18n::Lang::En);
    assert!(wrong.is_empty(), "{}", wrong.into_iter().collect::<Vec<_>>().join("\n"));
}

#[test]
fn a_folder_with_files_does_not_become_the_example_game() {
    let dir = folder("papers");
    std::fs::write(dir.join("thesis.txt"), "years of work").unwrap();
    let mut b = Bot::on(dir, None);
    assert_eq!(b.st().scene_path, "scenes/Main.cryoscene");
    let mut names: Vec<String> = std::fs::read_dir(&b.dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| !n.starts_with('.')).collect();
    names.sort();
    assert_eq!(names, ["scenes", "scripts", "thesis.txt"]);
    // an object whose parent is not in the scene is still listed
    let id = b.st().scene.add_empty("Orphan");
    b.st().scene.get_mut(id).unwrap().parent = Some(987_654);
    b.frames(2);
    assert!(b.sees("Orphan"));
}

#[test]
fn materials_of_a_mesh_can_be_undone() {
    let mut b = Bot::new("meshmat");
    let id = b.st().scene.add_mesh(Shape::Cube);
    b.st().start_mesh_edit(id);
    b.st().show_mesh_panel = true;
    b.frames(2);
    let count = |b: &mut Bot| b.st().mesh_edit.as_ref().unwrap().mesh.materials.len();
    let at_first = count(&mut b);
    b.click("+ Material");
    let one = count(&mut b);
    assert!(one > at_first);
    b.click("+ Material");
    assert_eq!(count(&mut b), one + 1);
    b.st().mesh_undo();
    assert_eq!(count(&mut b), one);
    b.st().mesh_undo();
    assert_eq!(count(&mut b), at_first);
}

/// A place of the picture in the UV window, on the screen.
fn in_the_picture(b: &mut Bot, x: f32, y: f32) -> Pos2 {
    let (r, middle, zoom) = b.st().uv.shown.unwrap();
    r.center() + egui::vec2((x - middle.x) * zoom, (y - middle.y) * zoom)
}

/// The box around faces in the picture: left, top, right, bottom.
fn on_picture(b: &mut Bot, faces: &[usize]) -> [f32; 4] {
    let (lo, hi) = b.st().mesh_edit.as_ref().unwrap().mesh.uv_box(faces.iter().copied()).unwrap();
    [lo.x, lo.y, hi.x, hi.y]
}

#[test]
fn a_box_is_unfolded_and_its_parts_moved_on_the_picture() {
    use crate::meshmode::SelectMode;
    use crate::uv_ui::Pick;
    let mut b = Bot::new("uvwindow");
    b.size = egui::vec2(1440.0, 900.0);
    let id = b.st().scene.add_mesh(Shape::Cube);
    // a crate that is a cube made twice as wide
    b.st().scene.get_mut(id).unwrap().scale = Vec3::new(2.0, 1.0, 1.0);
    b.st().start_mesh_edit(id);
    b.st().show_mesh_panel = false;
    b.frames(3);
    b.click("UV window");
    b.frames(3);
    b.click("Unfold");
    b.frames(3);
    let s = |b: &mut Bot| b.st().mesh_edit.as_ref().map(|s| (s.selection.clone(), s.undo.len(), s.mesh.uv_parts().len())).unwrap();
    assert_eq!((s(&mut b).1, s(&mut b).2), (1, 1), "in one part, as one step");
    let front = (0..6).find(|f| b.app.st.mesh_edit.as_ref().unwrap().mesh.face_normal(*f).z > 0.9).unwrap();
    let [l, t, r, d] = on_picture(&mut b, &[front]);
    assert!(((r - l) / (d - t) - 2.0).abs() < 1e-3, "as large as it stands in the scene, not as the cube it is made of");

    // a click takes the whole part, and dragging moves all of it
    let from = in_the_picture(&mut b, (l + r) / 2.0, (t + d) / 2.0);
    b.click_at(from);
    b.frames(2);
    assert_eq!(s(&mut b).0.len(), 6);
    let all = on_picture(&mut b, &[0, 1, 2, 3, 4, 5]);
    let to = in_the_picture(&mut b, (l + r) / 2.0 + 0.1, (t + d) / 2.0 - 0.2);
    drag(&mut b, from, to);
    let moved = on_picture(&mut b, &[0, 1, 2, 3, 4, 5]);
    assert!((moved[0] - all[0] - 0.1).abs() < 0.01 && (moved[1] - all[1] + 0.2).abs() < 0.01, "{all:?} {moved:?}");
    assert_eq!(s(&mut b).1, 2, "one step");
    b.st().mesh_undo();
    assert_eq!(on_picture(&mut b, &[0, 1, 2, 3, 4, 5]), all);

    // one face comes loose from the others
    b.click("Faces");
    b.st().uv.pick = Pick::Faces;
    b.frames(2);
    b.click_at(from);
    b.frames(2);
    assert_eq!(s(&mut b).0.iter().copied().collect::<Vec<_>>(), [front]);
    drag(&mut b, from, from + egui::vec2(9.0, 70.0));
    assert!(b.st().mesh_edit.as_ref().unwrap().mesh.uv_parts().contains(&vec![front]), "it is by itself");
    b.key(egui::Key::F);
    b.frames(2);
    // its handle at the lower right corner makes it larger
    let was = on_picture(&mut b, &[front]);
    let corner = in_the_picture(&mut b, was[2], was[3]) + egui::vec2(7.0, 7.0);
    let half = (corner - in_the_picture(&mut b, was[0], was[1])) * 0.5;
    drag(&mut b, corner, corner + half);
    let large = on_picture(&mut b, &[front]);
    let by = (large[2] - large[0]) / (was[2] - was[0]);
    assert!(by > 1.35 && by < 1.65 && (large[0] - was[0]).abs() < 1e-4 && (large[1] - was[1]).abs() < 1e-4, "{was:?} {large:?}");
    b.st().uv_op("turn");
    let turned = on_picture(&mut b, &[front]);
    assert!(((turned[3] - turned[1]) / (turned[2] - turned[0]) - 2.0).abs() < 1e-3);

    // a corner by itself
    b.st().uv.pick = Pick::Points;
    b.frames(2);
    let at = in_the_picture(&mut b, turned[0], turned[1]);
    b.click_at(at);
    b.frames(2);
    assert_eq!(b.st().uv.points.len(), 1);
    drag(&mut b, at, at - egui::vec2(20.0, 0.0));
    let pulled = on_picture(&mut b, &[front]);
    assert!(pulled[0] < turned[0] - 0.02 && pulled[2] == turned[2]);

    // everything back, one step at a time, with the pointer over the window
    for _ in 0..5 {
        b.cmd(egui::Key::Z);
        b.frames(1);
    }
    assert_eq!(s(&mut b).1, 0);
    assert!(b.st().mesh_edit.as_ref().unwrap().mesh.face_uv.iter().all(|u| u.is_none()));

    // seams: the edges marked are where the box opens
    b.st().uv.pick = Pick::Parts;
    let st = b.st();
    st.mesh_set_mode(SelectMode::Edge);
    st.mesh_op("all");
    st.mesh_op("seam");
    let edges = st.mesh_edit.as_ref().unwrap().mesh.seams.len();
    st.uv_op("unfold");
    assert_eq!((edges, st.mesh_edit.as_ref().unwrap().mesh.uv_parts().len()), (12, 6));
    b.st().mesh_op("seam");
    assert!(b.st().mesh_edit.as_ref().unwrap().mesh.seams.is_empty(), "a second time takes the marks off");
    b.frames(2);
    assert!(b.errors().is_empty() && b.id_clashes().is_empty());
}

#[test]
fn the_outline_of_the_faces_becomes_a_picture_to_paint() {
    let mut b = Bot::new("uvoutline");
    b.size = egui::vec2(1440.0, 900.0);
    let id = b.st().scene.add_mesh(Shape::Cube);
    b.st().scene.get_mut(id).unwrap().name = "Crate".into();
    b.st().start_mesh_edit(id);
    b.st().show_mesh_panel = false;
    b.st().uv.open = true;
    b.frames(3);
    b.click("Unfold");
    b.click("Save outline");
    b.frames(2);
    let look = |b: &mut Bot| b.st().scene.get(id).unwrap().mesh.clone().unwrap().texture;
    assert_eq!(look(&mut b).as_deref(), Some("textures/Crate_uv.png"), "the object had none, so it gets it");
    let img = image::open(b.dir.join("textures/Crate_uv.png")).unwrap().to_rgb8();
    assert_eq!(img.width(), 1024);
    let at = |b: &mut Bot, f: usize| {
        let [l, t, r, d] = on_picture(b, &[f]);
        [(l + r) / 2.0, (t + d) / 2.0, r, d]
    };
    for f in 0..6 {
        let [x, y, ..] = at(&mut b, f);
        assert_eq!(img.get_pixel((x * 1024.0) as u32, (y * 1024.0) as u32).0, [255; 3], "white where there is a face");
    }
    let [l, t, _, _] = on_picture(&mut b, &[0, 1, 2, 3, 4, 5]);
    assert_eq!(img.get_pixel(((l - 0.005) * 1024.0) as u32, ((t - 0.005) * 1024.0) as u32).0, [176, 176, 184]);
    // painted over in another program, it shows as it is now
    let color = |b: &mut Bot| b.st().assets.texture("textures/Crate_uv.png").unwrap().rgba[0];
    assert_eq!(color(&mut b), 176);
    image::RgbaImage::from_pixel(64, 64, image::Rgba([10, 200, 30, 255])).save(b.dir.join("textures/Crate_uv.png")).unwrap();
    until(&mut b, |b| color(b) == 10);
    // and it is not written over
    b.click("Save outline");
    b.frames(2);
    assert!(b.dir.join("textures/Crate_uv2.png").exists());
    assert_eq!(look(&mut b).as_deref(), Some("textures/Crate_uv.png"));
    // the test pattern shows in place of the pictures, only while editing
    let has = |b: &mut Bot| b.st().assets.model("models/Crate.obj").unwrap().subs[0].material.texture.is_some();
    assert!(!has(&mut b));
    b.click("Test pattern");
    b.frames(2);
    assert!(has(&mut b));
    b.st().finish_mesh_edit(true);
    b.frames(2);
    assert!(!has(&mut b));
    assert!(b.st().assets.model("models/Crate.obj").is_some() && b.errors().is_empty());
}

#[test]
fn the_toolbars_fit_a_small_window() {
    use crate::app::Tab;
    let dir = folder("narrowbars");
    crate::ashen::create(&dir).unwrap();
    let mut b = Bot::on(dir, None);
    b.size = egui::vec2(1280.0, 800.0);
    let hero = b.st().scene.entities.iter().find(|e| e.name == "Hero").unwrap().id;
    let mut clip = crate::anim::Clip::new("Walk to the gate");
    clip.duration = 3.0;
    clip.track_mut(hero, crate::anim::Property::Position);
    b.st().scene.animations.push(clip);
    let last = b.st().scene.animations.len() - 1;
    let mut wrong = std::collections::BTreeSet::new();
    let mut look = |b: &mut Bot, what: &str| {
        b.frames(3);
        wrong.extend(b.cut.iter().filter(|(t, _)| t != "☀" && t != "broken: ☀").map(|(t, r)| format!("{what}: {t:?} {:.0}..{:.0} y {:.0}..{:.0}", r.left(), r.right(), r.top(), r.bottom())));
    };
    for lang in crate::i18n::Lang::ALL {
        crate::i18n::set_lang(lang);
        b.st().selected = Some(hero);
        b.st().focus_tab = Some(Tab::Timeline);
        b.st().timeline.clip = last;
        for curves in [false, true] {
            b.st().timeline.curves = curves;
            look(&mut b, "timeline");
        }
        b.st().focus_tab = Some(Tab::Content);
        b.st().show_menus_editor = true;
        look(&mut b, "menus");
        b.st().show_menus_editor = false;
        b.st().show_hud_editor = true;
        look(&mut b, "hud");
        b.st().show_hud_editor = false;
        b.st().show_rpg_editor = true;
        look(&mut b, "rpg");
        b.st().show_rpg_editor = false;
        b.st().show_profiler = true;
        look(&mut b, "profiler");
        b.st().show_profiler = false;
        let cube = b.st().scene.add_mesh(Shape::Cube);
        b.st().start_mesh_edit(cube);
        b.st().show_mesh_panel = true;
        look(&mut b, "mesh");
        b.st().finish_mesh_edit(false);
        b.st().show_mesh_panel = false;
    }
    crate::i18n::set_lang(crate::i18n::Lang::En);
    assert!(wrong.is_empty(), "{}", wrong.into_iter().collect::<Vec<_>>().join("\n"));
    // the menu of events, at the end of the bar, still adds one
    b.st().selected = Some(hero);
    b.st().focus_tab = Some(Tab::Timeline);
    b.st().timeline.clip = last;
    b.frames(3);
    b.click("+ Event");
    b.frames(2);
    b.click("Subtitle");
    assert_eq!(b.st().scene.animations[last].markers.len(), 1);
}

/// Three cubes in a row, two metres apart.
fn row_of_cubes(b: &mut Bot) -> Vec<u64> {
    (0..3)
        .map(|i| {
            let id = b.st().scene.add_mesh(Shape::Cube);
            b.st().scene.get_mut(id).unwrap().position = glam::Vec3::new(i as f32 * 2.0, 5.0, 0.0);
            id
        })
        .collect()
}

#[test]
fn several_objects_are_moved_copied_and_deleted_together() {
    let mut b = Bot::new("several");
    let ids = row_of_cubes(&mut b);
    b.st().scene.entities.retain(|e| ids.contains(&e.id));
    b.frames(2);
    let at = |b: &mut Bot, id: u64| b.st().scene.world_matrix(id).w_axis.truncate();
    // the list: click, Shift+click takes the ones between
    b.click("■ Cube");
    b.mods = Modifiers::SHIFT;
    b.click("■ Cube 3");
    b.mods = Modifiers::NONE;
    assert_eq!(b.st().selection().len(), 3);
    assert!(b.sees("3 objects selected"));
    let steps = b.st().history.undo_names().count();
    // the gizmo moves all of them, on steps of the main one's place
    b.st().settings.snap.metres = 2.0;
    let starts = b.st().drag_starts();
    b.st().drag_objects(&starts, 0, 1.4, 0.0, true);
    b.frames(2);
    for (i, id) in ids.iter().enumerate() {
        assert_eq!(at(&mut b, *id), glam::Vec3::new(i as f32 * 2.0 + 2.0, 5.0, 0.0));
    }
    assert_eq!(b.st().history.undo_names().count(), steps + 1);
    assert_eq!(b.st().history.undo_names().next(), Some("Move 3 objects"));
    b.cmd(Key::Z);
    assert_eq!(at(&mut b, ids[2]).x, 4.0);
    // turned together, around the main one
    b.st().tool = crate::viewport::Tool::Rotate;
    let main = b.st().selected.unwrap();
    assert_eq!(main, ids[0]);
    let starts = b.st().drag_starts();
    b.st().drag_objects(&starts, 1, 0.0, 91.0, true);
    assert!(at(&mut b, ids[2]).distance(glam::Vec3::new(0.0, 5.0, -4.0)) < 1e-3, "{}", at(&mut b, ids[2]));
    b.frames(2);
    b.cmd(Key::Z);
    // copies become the selection
    b.cmd(Key::D);
    let copies = b.st().selection();
    assert!(copies.len() == 3 && copies.iter().all(|c| !ids.contains(c)));
    b.key(Key::Delete);
    assert!(copies.iter().all(|c| b.st().scene.get(*c).is_none()) && b.st().selected.is_none());
    b.cmd(Key::Z);
    assert!(copies.iter().all(|c| b.st().scene.get(*c).is_some()), "one step brings all back");
}

#[test]
fn the_inspector_changes_all_that_is_selected() {
    let mut b = Bot::new("multiedit");
    let ids = row_of_cubes(&mut b);
    let lamp = b.st().scene.add_light(crate::scene::LightKind::Point);
    b.st().scene.get_mut(ids[1]).unwrap().mesh.as_mut().unwrap().shininess = 0.9;
    b.st().select_all(vec![lamp, ids[2], ids[1], ids[0]]);
    let before = b.st().scene.get(ids[0]).unwrap().clone();
    {
        let e = b.st().scene.get_mut(ids[0]).unwrap();
        e.position.y = 1.0;
        e.name = "Only this one".into();
        e.mesh.as_mut().unwrap().color = [1.0, 0.0, 0.0];
        e.physics = Some(crate::scene::Physics::new(crate::scene::BodyKind::Static, crate::scene::ColliderShape::Box));
    }
    b.st().spread_changes(&before);
    for (i, id) in ids.iter().enumerate() {
        let e = b.st().scene.get(*id).unwrap();
        assert_eq!(e.position, glam::Vec3::new(i as f32 * 2.0, 1.0, 0.0), "only what changed");
        assert_eq!(e.mesh.as_ref().unwrap().color, [1.0, 0.0, 0.0]);
        assert!(e.physics.is_some());
    }
    assert_eq!(b.st().scene.get(ids[1]).unwrap().mesh.as_ref().unwrap().shininess, 0.9);
    assert_eq!(b.st().scene.get(ids[1]).unwrap().name, "Cube 2");
    let l = b.st().scene.get(lamp).unwrap();
    assert!(l.mesh.is_none() && l.light.is_some() && l.physics.is_some() && l.position.y == 1.0);
}

#[test]
fn objects_are_grouped_aligned_and_dropped_to_the_floor() {
    let mut b = Bot::new("arrange");
    let ids = row_of_cubes(&mut b);
    b.st().scene.entities.retain(|e| ids.contains(&e.id));
    let floor = b.st().scene.add_mesh(Shape::Cube);
    {
        let e = b.st().scene.get_mut(floor).unwrap();
        (e.position, e.scale) = (glam::Vec3::new(0.0, -0.5, 0.0), glam::Vec3::new(20.0, 1.0, 20.0));
    }
    let at = |b: &mut Bot, id: u64| b.st().scene.world_matrix(id).w_axis.truncate();
    b.st().scene.get_mut(ids[1]).unwrap().position.x = 0.7;
    b.st().scene.get_mut(ids[1]).unwrap().scale.y = 3.0;
    b.st().select_all(ids.clone());
    b.st().distribute_selected(0);
    assert!((at(&mut b, ids[1]).x - 2.0).abs() < 1e-4);
    b.frames(2);
    b.key(Key::End);
    assert!((at(&mut b, ids[0]).y - 0.5).abs() < 1e-3 && (at(&mut b, ids[1]).y - 1.5).abs() < 1e-3, "{} {}", at(&mut b, ids[0]), at(&mut b, ids[1]));
    b.st().align_selected(1);
    assert!((at(&mut b, ids[1]).y - 0.5).abs() < 1e-3);
    b.cmd(Key::G);
    let group = b.st().selected.unwrap();
    assert!(ids.iter().all(|id| b.st().scene.get(*id).unwrap().parent == Some(group)));
    assert!((at(&mut b, ids[2]).x - 4.0).abs() < 1e-4, "nothing moved");
    assert!((at(&mut b, group).x - 2.0).abs() < 1e-4);
    // a group is dropped as one
    b.st().scene.get_mut(group).unwrap().position.y += 7.0;
    b.key(Key::End);
    assert!((at(&mut b, ids[1]).y - 1.5).abs() < 1e-3, "{}", at(&mut b, ids[1]));
}

#[test]
fn a_rectangle_in_the_scene_selects_what_is_inside() {
    let mut b = Bot::new("marquee");
    let ids = row_of_cubes(&mut b);
    b.st().scene.entities.retain(|e| ids.contains(&e.id));
    let floor = b.st().scene.add_mesh(Shape::Cube);
    b.st().scene.get_mut(floor).unwrap().scale = glam::Vec3::new(200.0, 0.1, 200.0);
    b.st().cam.frame(glam::Vec3::new(2.0, 5.0, 0.0), 6.0);
    b.st().focus_tab = Some(crate::app::Tab::Scene);
    b.frames(60);
    let r = b.st().tab_rects[&crate::app::Tab::Scene];
    let (from, to) = (r.lerp_inside(egui::vec2(0.1, 0.12)), r.lerp_inside(egui::vec2(0.9, 0.88)));
    let ev = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
    b.frame(vec![Event::PointerMoved(from)]);
    b.frame(vec![ev(from, true)]);
    b.frame(vec![Event::PointerMoved(from.lerp(to, 0.5))]);
    b.frame(vec![Event::PointerMoved(to)]);
    b.frame(vec![ev(to, false)]);
    b.frame(vec![]);
    let mut got = b.st().selection();
    got.sort();
    assert_eq!(got, ids, "the three cubes, not the ground");
}

#[test]
fn work_that_was_not_saved_is_offered_back() {
    let dir = folder("recover");
    let script;
    {
        let mut b = Bot::on(dir.clone(), None);
        // a cube being modelled, another moved, and a script half-written
        let id = b.st().scene.add_mesh(Shape::Cube);
        b.st().scene.get_mut(id).unwrap().name = "Not saved".into();
        script = b.st().editor.path.clone().expect("the example opens on a script");
        b.st().editor.text.push_str("\n# half a tho");
        b.frames(2);
        b.st().autosave(true);
        b.st().start_mesh_edit(id);
        let s = b.st().mesh_edit.as_mut().unwrap();
        s.mesh.positions[0].y = 3.0;
        b.frames(2);
        b.st().autosave(true);
        // (the editor is killed here: nothing asks, nothing is saved)
        b.keep = true;
    }
    let on_disk = |f: &str| std::fs::read_to_string(dir.join(f)).unwrap();
    assert!(!on_disk(&script).contains("half a tho"));
    let mut b = Bot::on(dir.clone(), None);
    assert!(b.sees("Recover unsaved work?") && b.sees(&script) && b.sees("the mesh being edited"), "{:?}", b.texts);
    // closing the window without answering keeps the copy
    b.st().ask(crate::app::Pending::Quit);
    b.keep = true;
    drop(b);
    let mut b = Bot::on(dir.clone(), None);
    b.click("Recover");
    b.frames(3);
    assert!(b.st().scene.find_by_name("Not saved").is_some() && b.st().scene_dirty());
    assert!(b.st().editor.text.ends_with("# half a tho") && b.st().editor.dirty());
    assert_eq!(b.st().mesh_edit.as_ref().unwrap().mesh.positions[0].y, 3.0);
    b.st().finish_mesh_edit(true);
    b.st().save_scene();
    b.st().save_script();
    b.frames(2);
    assert!(on_disk(&script).contains("half a tho"));
    assert!(!dir.join(".cryo/autosave.json").exists(), "nothing left to recover");
    // discarding, or leaving without saving, forgets it
    b.st().scene.add_mesh(Shape::Cube);
    b.frames(2);
    b.st().autosave(true);
    assert!(dir.join(".cryo/autosave.json").exists());
    b.st().ask(crate::app::Pending::Quit);
    b.frames(2);
    b.click("Don't save");
    assert!(!dir.join(".cryo/autosave.json").exists());
    b.keep = true;
    drop(b);
    let b = Bot::on(dir, None);
    assert!(!b.sees("Recover unsaved work?"));
}

/// A prefab made of a cube with a lamp inside, and two copies of it in the scene.
fn crate_prefab(b: &mut Bot) -> (Vec<u64>, String) {
    let id = b.st().scene.add_mesh(Shape::Cube);
    b.st().scene.get_mut(id).unwrap().name = "Box".into();
    let lamp = b.st().scene.add_light(crate::scene::LightKind::Point);
    b.st().scene.get_mut(lamp).unwrap().parent = Some(id);
    b.st().selected = Some(id);
    b.st().save_prefab();
    let rel = b.st().scene.get(id).unwrap().prefab.as_ref().unwrap().file.clone();
    b.st().add_prefab_to_scene(&rel);
    let other = b.st().selected.unwrap();
    b.st().scene.get_mut(other).unwrap().position = glam::Vec3::new(9.0, 1.0, 9.0);
    b.frames(2);
    b.st().save_scene();
    (vec![id, other], rel)
}

#[test]
fn a_prefab_is_edited_by_itself_and_every_copy_follows() {
    use crate::app::Pending;
    let mut b = Bot::new("prefabalone");
    let (copies, rel) = crate_prefab(&mut b);
    // one copy has its own colour: it stays
    b.st().scene.get_mut(copies[1]).unwrap().mesh.as_mut().unwrap().color = [0.0, 0.0, 1.0];
    b.frames(2);
    let steps = b.st().history.undo_names().count();
    let count = b.st().scene.entities.len();
    b.st().open_prefab(&rel);
    b.frames(3);
    assert!(b.st().editing_prefab() && b.st().scene.entities.len() == 2 && b.sees("◀ Back to Platformer.cryoscene"));
    assert!(!b.st().scene_dirty());
    let top = b.st().selected.unwrap();
    // its shininess changes, and it gains a part
    b.st().scene.get_mut(top).unwrap().mesh.as_mut().unwrap().shininess = 0.77;
    let part = b.st().scene.add_mesh(Shape::Cone);
    b.st().scene.get_mut(part).unwrap().name = "Hat".into();
    b.frames(2);
    assert_eq!(b.st().scene.get(part).unwrap().parent, Some(top), "what is created goes inside the prefab");
    b.st().selected = Some(top);
    b.key(Key::Delete);
    assert!(b.st().scene.get(top).is_some(), "the top stays");
    // back without saving: asks, and nothing changed
    b.click("◀ Back to Platformer.cryoscene");
    assert!(b.sees("Save the changes?") && b.sees("Box.cryoprefab"));
    b.click("Cancel");
    assert!(b.st().editing_prefab());
    b.click("◀ Back to Platformer.cryoscene");
    b.click("Save");
    b.frames(3);
    assert!(!b.st().editing_prefab() && b.st().scene_path == "scenes/Platformer.cryoscene");
    let hats = b.st().scene.entities.iter().filter(|e| e.name == "Hat").count();
    assert_eq!((b.st().scene.entities.len(), hats), (count + 2, 2), "both copies have the new part");
    for (id, blue) in [(copies[0], false), (copies[1], true)] {
        let m = b.st().scene.get(id).unwrap().mesh.clone().unwrap();
        assert_eq!(m.shininess, 0.77);
        assert_eq!(m.color == [0.0, 0.0, 1.0], blue, "what a copy changed stays");
    }
    // the scene kept its own undo steps, and what the prefab brought is not one of them:
    // undone, the copy takes the prefab's colour and keeps the rest of what it brought
    assert_eq!(b.st().history.undo_names().count(), steps);
    let look = |b: &mut Bot| {
        let m = b.st().scene.get(copies[1]).unwrap().mesh.clone().unwrap();
        (m.color == [0.0, 0.0, 1.0], m.shininess, b.st().scene.entities.len())
    };
    b.st().undo();
    b.frames(2);
    assert_eq!(look(&mut b), (false, 0.77, count + 2));
    b.st().redo();
    b.frames(2);
    assert_eq!(look(&mut b), (true, 0.77, count + 2));
    // leaving without saving throws the change away
    b.st().open_prefab(&rel);
    let top = b.st().selected.unwrap();
    b.st().scene.get_mut(top).unwrap().mesh.as_mut().unwrap().shininess = 0.1;
    b.frames(2);
    b.st().ask(Pending::LeavePrefab);
    b.st().answer_pending(Some(false));
    b.frames(3);
    assert_eq!(b.st().scene.get(copies[0]).unwrap().mesh.as_ref().unwrap().shininess, 0.77);
}

#[test]
fn prefabs_open_one_inside_the_other_and_never_contain_themselves() {
    let mut b = Bot::new("prefabnested");
    let (copies, rel) = crate_prefab(&mut b);
    // a wall with the box in it
    let wall = b.st().scene.add_mesh(Shape::Cube);
    b.st().scene.get_mut(wall).unwrap().name = "Wall".into();
    b.st().scene.get_mut(copies[1]).unwrap().parent = Some(wall);
    b.st().selected = Some(wall);
    b.st().save_prefab();
    let outer = b.st().scene.get(wall).unwrap().prefab.as_ref().unwrap().file.clone();
    b.frames(2);
    b.st().save_scene();
    b.st().open_prefab(&outer);
    b.frames(2);
    b.st().open_prefab(&rel);
    b.frames(2);
    assert_eq!(b.st().behind.len(), 2);
    let before = b.st().scene.entities.len();
    b.st().add_prefab_to_scene(&outer);
    assert_eq!(b.st().scene.entities.len(), before, "the box cannot have the wall inside");
    assert!(b.errors().iter().any(|e| e.contains("cannot contain itself")), "{:?}", b.errors());
    let top = b.st().selected.unwrap();
    b.st().scene.get_mut(top).unwrap().mesh.as_mut().unwrap().shininess = 0.66;
    b.frames(2);
    // Play saves it and goes back to the scene, where it is used
    b.st().start_play();
    assert!(b.st().playing() && !b.st().editing_prefab() && b.st().scene_path == "scenes/Platformer.cryoscene");
    assert_eq!(b.st().scene.get(copies[1]).unwrap().mesh.as_ref().unwrap().shininess, 0.66);
    b.st().stop_play();
    assert_eq!(b.st().scene.get(copies[0]).unwrap().mesh.as_ref().unwrap().shininess, 0.66);
}

#[test]
fn a_prefab_being_edited_is_recovered_too() {
    let dir = folder("recoverprefab");
    let rel;
    {
        let mut b = Bot::on(dir.clone(), None);
        rel = crate_prefab(&mut b).1;
        b.st().open_prefab(&rel);
        let top = b.st().selected.unwrap();
        b.st().scene.get_mut(top).unwrap().mesh.as_mut().unwrap().shininess = 0.31;
        b.frames(2);
        b.st().autosave(true);
        b.keep = true;
    }
    let mut b = Bot::on(dir, None);
    assert!(b.sees(&rel));
    b.click("Recover");
    b.frames(2);
    assert!(b.st().editing_prefab() && b.st().scene_path == rel && b.st().scene_dirty());
    let top = b.st().prefab_top().unwrap();
    assert_eq!(b.st().scene.get(top).unwrap().mesh.as_ref().unwrap().shininess, 0.31);
}

/// On a slow computer Ctrl may be pressed and let go within a single frame.
#[test]
fn shortcuts_and_clicks_work_when_ctrl_is_let_go_in_the_same_frame() {
    let mut b = Bot::new("quickkeys");
    let ids: Vec<u64> = (0..2).map(|i| b.st().scene.add_empty(&format!("Quick{i}"))).collect();
    b.st().scene.entities.retain(|e| ids.contains(&e.id));
    b.frames(2);
    assert!(b.st().scene_dirty());
    let ctrl = Modifiers::COMMAND | Modifiers::CTRL;
    let quick = |key| [true, false].map(|pressed| Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: ctrl }).to_vec();
    b.frame(quick(Key::S));
    b.frames(2);
    assert!(!b.st().scene_dirty(), "saved");
    for name in ["One", "Two", "Three"] {
        b.st().scene.get_mut(ids[0]).unwrap().name = name.into();
        b.frames(2);
    }
    // three times in one frame
    b.frame((0..3).flat_map(|_| quick(Key::Z)).collect());
    b.frames(1);
    assert_eq!(b.st().scene.get(ids[0]).unwrap().name, "Quick0");
    // Ctrl+click in one frame, in the Hierarchy
    b.click("○ Quick0");
    let at = b.find("○ Quick1").unwrap().center();
    let button = |pressed| Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: ctrl };
    b.frame(vec![Event::PointerMoved(at)]);
    b.frame(vec![button(true), button(false)]);
    b.frames(1);
    assert_eq!(b.st().selection().len(), 2);
}

#[test]
fn files_dragged_from_content_land_under_the_pointer() {
    let mut b = Bot::new("dragcontent");
    let (_, rel) = crate_prefab(&mut b);
    let floor = b.st().scene.add_mesh(Shape::Cube);
    b.st().scene.get_mut(floor).unwrap().name = "Floor".into();
    let at = glam::Vec3::new(3.0, 2.0, -4.0);
    b.st().drop_content(&rel, None, at);
    let id = b.st().selected.unwrap();
    let p = b.st().scene.get(id).unwrap().position;
    assert!(p.distance(at + glam::Vec3::Y * 0.5) < 1e-3, "it stands on the place: {p}");
    b.st().drop_content("textures/checker.png", Some((floor, at)), at);
    b.st().drop_content("scripts/Player.cryo", Some((floor, at)), at);
    let e = b.st().scene.get(floor).unwrap();
    assert_eq!(e.mesh.as_ref().unwrap().texture.as_deref(), Some("textures/checker.png"));
    assert_eq!(e.script.as_ref().unwrap().path, "scripts/Player.cryo");
}

/// The bar of the FBX tests in a folder of its own, and files with nothing but clips for it.
fn a_bar_and_its_clips(b: &Bot) -> [PathBuf; 3] {
    let dir = b.dir.join("downloads");
    std::fs::create_dir_all(&dir).unwrap();
    let write = |name: &str, text: String| {
        std::fs::write(dir.join(name), text).unwrap();
        dir.join(name)
    };
    [
        write("Bend.fbx", crate::fbx::tests::bare_fbx()),
        write("Swing.fbx", crate::fbx::tests::bare_fbx()),
        write("Bar.fbx", crate::fbx::tests::bar_fbx()),
    ]
}

#[test]
fn a_character_takes_the_clips_of_other_files() {
    let mut b = Bot::new("take_clips");
    let [bend, swing, bar] = a_bar_and_its_clips(&b);
    // (the clip comes first in the list of what was dropped on the window)
    b.st().import_paths(&[bend, bar]);
    b.frames(2);
    let bar = b.st().selected.unwrap();
    let mesh = |b: &mut Bot| b.st().scene.get(bar).unwrap().mesh.clone().unwrap();
    assert_eq!(mesh(&mut b).model.as_deref(), Some("models/Bar.fbx"));
    assert_eq!(mesh(&mut b).animation, "Bend", "it is seen doing the new one");
    let names = |b: &mut Bot| b.st().assets.clip_names("models/Bar.fbx");
    assert_eq!(names(&mut b), ["Wave", "Bend"]);
    let list = |b: &Bot| std::fs::read_to_string(b.dir.join("models/Bar.fbx.clips")).unwrap_or_default();
    assert!(list(&b).contains("\"../animations/Bend.fbx\""), "{}", list(&b));
    assert_eq!(b.st().browser_dir, "animations");

    // one more, dropped on it from Content
    b.st().import_paths(&[swing]);
    b.st().drop_content("animations/Swing.fbx", None, glam::Vec3::ZERO);
    assert_eq!(names(&mut b).len(), 3, "the import gave it to the one that was selected");
    b.st().drop_content("animations/Swing.fbx", Some((bar, glam::Vec3::ZERO)), glam::Vec3::ZERO);
    assert_eq!(names(&mut b), ["Wave", "Bend", "Swing"], "never twice");

    // the rows of the Inspector: one file goes, and comes back from the list of the project
    b.size.y = 2200.0;
    b.frames(3);
    assert!(b.sees("Bend.fbx") && b.sees("Swing.fbx"), "{:?}", b.texts);
    let row = b.texts.iter().find(|(t, _)| t.contains("🏃 Bend.fbx")).unwrap().1;
    let cross = b.texts.iter().find(|(t, r)| t.trim() == "✖" && (r.center().y - row.center().y).abs() < 4.0).unwrap().1;
    b.click_at(cross.center());
    assert_eq!(names(&mut b), ["Wave", "Swing"]);
    b.click("+ Clips…");
    b.click("🏃 Bend.fbx");
    assert_eq!(names(&mut b), ["Wave", "Swing", "Bend"]);

    // nothing of this while the game runs
    b.st().start_play();
    b.frames(2);
    b.st().answer_clips(bar, "models/Bar.fbx", crate::clips::Ask::Remove("animations/Bend.fbx".into()));
    assert_eq!(names(&mut b).len(), 3);
    b.st().stop_play();
    assert_eq!(b.errors(), Vec::<String>::new());
}

#[test]
fn a_file_of_clips_finds_who_it_is_for() {
    let mut b = Bot::new("clips_for");
    let [bend, swing, bar] = a_bar_and_its_clips(&b);
    b.st().import_paths(&[bar.clone()]);
    let one = b.st().selected.unwrap();
    // nobody is selected: there is one body like that in the scene
    b.st().selected = None;
    b.st().import_paths(&[bend.clone()]);
    b.frames(2);
    assert_eq!((b.st().selected, b.st().assets.clip_names("models/Bar.fbx").len()), (Some(one), 2));
    // the same model again in the scene is still the same one, and with another there are two
    b.st().scene.duplicate(one);
    b.st().selected = None;
    b.st().use_clips(&["animations/Bend.fbx".into()]);
    assert!(b.st().selected.is_some());
    std::fs::copy(&bar, bar.with_file_name("Pole.fbx")).unwrap();
    b.st().import_paths(&[bar.with_file_name("Pole.fbx")]);
    b.st().selected = None;
    let models = b.st().scene.entities.len();
    b.st().import_paths(&[swing]);
    b.frames(2);
    assert_eq!((b.st().selected, b.st().scene.entities.len()), (None, models), "it says how to choose");
    assert!(b.st().logs.last().unwrap().text.contains("select a character"), "{}", b.st().logs.last().unwrap().text);

    // an object of the scene that has no bones
    let cube = b.st().scene.add_mesh(Shape::Cube);
    b.st().drop_content("animations/Swing.fbx", Some((cube, glam::Vec3::ZERO)), glam::Vec3::ZERO);
    assert!(b.st().logs.last().unwrap().text.contains("on a character"));
    // a double click in Content, with who it is for selected
    b.st().selected = Some(one);
    b.st().focus_tab = Some(Tab::Content);
    b.st().browser_dir = "animations".into();
    b.frames(60);
    let at = b.find("Swing.fbx").unwrap().center();
    b.click_at(at);
    b.click_at(at);
    assert!(b.st().assets.clip_names("models/Bar.fbx").contains(&"Swing".to_string()));
    // a clip that is imported again with something else in it
    let text = std::fs::read_to_string(&bend).unwrap().replace("a: 0,90", "a: 0,45");
    std::fs::write(&bend, text).unwrap();
    b.st().import_paths(&[bend]);
    let sk = b.st().assets.model("models/Bar.fbx").unwrap().skeleton.clone().unwrap();
    let turned = sk.locals(sk.clip_index("Bend"), 1.0)[sk.node("Tip").unwrap()].1;
    assert!((turned.to_axis_angle().1.to_degrees() - 45.0).abs() < 1.0, "{turned}");
    assert_eq!(b.errors(), Vec::<String>::new());
}

#[test]
fn a_double_click_on_a_folder_does_not_open_what_is_inside() {
    let mut b = Bot::new("double_folder");
    let (entities, script) = (b.st().scene.entities.len(), b.st().editor.path.clone());
    // each folder has a file (or another folder) where the folder itself was
    for folder in ["models", "scripts", "scenes"] {
        b.st().browser_dir.clear();
        b.frames(60);
        let at = b.find(folder).unwrap().center();
        b.click_at(at);
        b.click_at(at);
        assert_eq!(b.st().browser_dir, folder);
        assert_eq!((b.st().scene.entities.len(), &b.st().editor.path), (entities, &script), "{folder}");
    }
    // a file does open with two clicks, not with one here and one there
    b.st().browser_dir = "scripts".into();
    b.frames(60);
    let (cap, coin) = (b.find("Cap.cryo").unwrap().center(), b.find("Coin.cryo").unwrap().center());
    b.click_at(cap);
    b.click_at(coin);
    assert_eq!(b.st().editor.path, script);
    b.click_at(coin);
    assert_eq!(b.st().editor.path.as_deref(), Some("scripts/Coin.cryo"));
    // three clicks are not two times two: one model is placed
    b.st().browser_dir = "models".into();
    b.frames(60);
    let at = b.find("crystal.obj").unwrap().center();
    (0..3).for_each(|_| b.click_at(at));
    assert_eq!(b.st().scene.entities.len(), entities + 1);
}

#[test]
fn the_exported_game_is_the_same_whatever_scene_is_open() {
    let mut b = Bot::new("startscene");
    let out = folder("startscene_out");
    // a second scene, before the first in the list
    b.st().new_scene();
    b.st().scene_path = "scenes/A Test Room.cryoscene".into();
    b.st().save_scene();
    b.st().project_window.open = true;
    b.st().project_info().title = "Ice & Snow".into();
    b.st().project_info().start_scene = "scenes/Platformer.cryoscene".into();
    b.frames(3);
    assert!(b.sees("Project settings") && b.sees("Export game…"));
    let config = |b: &mut Bot| {
        b.st().export_to(&out, None);
        assert_eq!(b.errors(), Vec::<String>::new());
        let root = std::fs::read_dir(&out).unwrap().flatten().map(|e| e.path()).next().unwrap();
        let game = if cfg!(target_os = "macos") { root.join("Contents/Resources/game") } else { root.join("game") };
        project::read_game_config(&game).unwrap()
    };
    let first = config(&mut b);
    b.st().load_scene("scenes/Platformer.cryoscene");
    let second = config(&mut b);
    for c in [first, second] {
        assert_eq!((c.title.as_str(), c.scene.as_str()), ("Ice & Snow", "scenes/Platformer.cryoscene"));
    }
    // the editor opens on that scene too
    assert_eq!(project::ensure_project(&b.dir).unwrap(), "scenes/Platformer.cryoscene");
    std::fs::remove_dir_all(out).ok();
}

#[test]
fn a_script_saved_during_play_changes_the_game() {
    let mut b = Bot::new("live");
    b.st().start_play();
    b.frames(10);
    let said = |b: &mut Bot, part: &str| b.st().logs.iter().any(|l| l.text.contains(part));
    b.st().open_script("scripts/Player.cryo");
    b.frames(2);
    let text = b.st().editor.text.clone();
    b.st().editor.text = text.replacen("on update(dt) {", "on update(dt) {\n        global.tried = 7", 1);
    b.st().check_script();
    b.cmd(Key::S);
    b.frames(3);
    assert!(b.st().playing(), "the game goes on");
    assert!(said(&mut b, "scripts/Player.cryo: new version in the game (objects: 1)"));
    assert_eq!(b.errors(), Vec::<String>::new());
    // one with a mistake is told, and the game keeps the one it had
    b.st().editor.text = text.replacen("on update(dt) {", "on update(dt) {{", 1);
    b.st().check_script();
    b.st().save_script();
    b.frames(3);
    assert!(b.st().playing() && said(&mut b, "the game goes on with the version it had"));
}

#[test]
fn the_debugger_follows_the_steps_into_a_shared_file() {
    let dir = folder("steps");
    let mut b = Bot::on(dir.clone(), None);
    std::fs::write(dir.join("scripts/util.cryo"), "script Util {\n    fn half(x) {\n        return x / 2\n    }\n}\n").unwrap();
    std::fs::write(dir.join("scripts/A.cryo"), "use \"scripts/util.cryo\"\nscript A {\n    on update(dt) {\n        let h = half(8)\n        let g = h + 1\n    }\n}\n").unwrap();
    let id = b.st().scene.entities[0].id;
    b.st().scene.get_mut(id).unwrap().script = Some(crate::scene::ScriptRef { path: "scripts/A.cryo".into(), props: Default::default() });
    b.st().toggle_breakpoint("scripts/A.cryo", 4);
    b.st().start_play();
    b.frames(4);
    assert!(b.st().debug_open && b.sees("Debugger"));
    assert_eq!(b.st().editor.path.as_deref(), Some("scripts/A.cryo"));
    assert_eq!(b.st().debug_line("scripts/A.cryo"), Some(4));
    b.key(Key::F10);
    b.frames(2);
    assert_eq!(b.st().editor.path.as_deref(), Some("scripts/util.cryo"), "the step is in the other file");
    assert_eq!(b.st().debug_line("scripts/util.cryo"), Some(3));
    b.key(Key::F10);
    b.frames(2);
    assert_eq!(b.st().editor.path.as_deref(), Some("scripts/A.cryo"));
    assert_eq!(b.st().debug_line("scripts/A.cryo"), Some(5));
    // a condition that makes no sense is told where the game stopped
    b.st().breakpoints = [("scripts/A.cryo".to_string(), [(5, "hh > 1".to_string())].into())].into();
    b.key(Key::F5);
    b.frames(4);
    assert!(b.st().debug_open && b.sees("hh"));
}

/// The editor on a script of its own, with the keyboard in the code (the cursor at the `|`).
fn writing(name: &str, marked: &str) -> Bot {
    let dir = folder(name);
    let mut b = Bot::on(dir.clone(), None);
    std::fs::write(dir.join("scripts/A.cryo"), marked.replacen('|', "", 1)).unwrap();
    crate::project::invalidate_file_cache();
    b.st().open_script("scripts/A.cryo");
    b.st().go_to_place(&crate::complete::Place { file: None, at: marked.find('|').unwrap() }, 0);
    b.frames(3);
    b
}

/// Types as on a keyboard: one letter per frame, Enter for a line break.
fn type_in(b: &mut Bot, text: &str) {
    for c in text.chars() {
        match c {
            '\n' => b.key(Key::Enter),
            c => b.frame(vec![Event::Text(c.to_string())]),
        }
    }
    b.frames(2);
}

/// What is selected in the code, or the word at the cursor.
fn selected(b: &mut Bot) -> String {
    let ctx = b.ctx.clone();
    b.st().code_word(&ctx).unwrap_or_default()
}

fn code(b: &mut Bot) -> String {
    b.st().editor.text.clone()
}

#[test]
fn writing_a_script_with_suggestions() {
    let mut b = writing("suggest", "script A {\n    var speed = 5\n    |\n}\n");
    // an event is written whole, with the cursor inside
    type_in(&mut b, "on upd");
    assert!(b.sees("on update(dt: num)") || b.sees("on update(dt)"), "{:?}", b.texts);
    b.key(Key::Enter);
    assert_eq!(code(&mut b), "script A {\n    var speed = 5\n    on update(dt) {\n        \n    }\n}\n");
    // a member of a known type, a call with what it takes, a name of the project
    type_in(&mut b, "if input.dow");
    b.key(Key::Tab);
    assert!(b.sees("down(key: text): bool"), "{:?}", b.texts);
    type_in(&mut b, "\"spa");
    b.key(Key::Enter);
    type_in(&mut b, ") {\n");
    type_in(&mut b, "self.posi");
    b.key(Key::Tab);
    type_in(&mut b, ".x += sp");
    b.key(Key::Enter);
    let expected = "script A {\n    var speed = 5\n    on update(dt) {\n        if input.down(\"space\") {\n            self.position.x += speed\n        }\n    }\n}\n";
    assert_eq!(code(&mut b), expected);
    assert!(b.st().editor.problems.is_empty() && b.sees("no errors"), "{:?}", b.st().editor.problems);
    // Enter on a name already written is a new line; Esc closes the list and then leaves the code
    type_in(&mut b, "\n");
    assert!(code(&mut b).contains("speed\n            \n"));
    type_in(&mut b, "sp");
    assert!(b.find("speed").is_some());
    b.key(Key::Escape);
    assert!(b.find("speed").is_none() && b.ctx.egui_wants_keyboard_input(), "{:?}", b.texts);
    b.key(Key::Escape);
    assert!(!b.ctx.egui_wants_keyboard_input());
    // everything typed can be undone
    b.st().go_to_place(&crate::complete::Place { file: None, at: 0 }, 0);
    b.frames(3);
    for _ in 0..80 {
        b.cmd(Key::Z);
    }
    assert_eq!(code(&mut b), "script A {\n    var speed = 5\n    \n}\n");
    assert_eq!(b.errors(), Vec::<String>::new());
}

#[test]
fn quick_keys_keep_their_order() {
    // many keys in one frame, as in a slow one: the ones the editor treats itself wait for the others
    let mut b = writing("quick", "script A {\n    on start() {\n        |\n    }\n}\n");
    let key = |key| Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE };
    let text = |t: &str| Event::Text(t.into());
    b.frame(vec![text("l"), text("e"), text("t"), text(" "), text("a"), text(" "), text("="), text(" "), text("("), text("1"), text(")"), key(Key::Enter), text("l"), text("o"), text("g"), text("("), text("a")]);
    b.frames(8);
    assert_eq!(code(&mut b), "script A {\n    on start() {\n        let a = (1)\n        log(a)\n    }\n}\n");
    b.frame(vec![key(Key::ArrowLeft), key(Key::Backspace), key(Key::Backspace), text("x")]);
    b.frames(8);
    assert_eq!(code(&mut b), "script A {\n    on start() {\n        let a = (1)\n        loxa)\n    }\n}\n");
}

#[test]
fn finding_and_replacing_in_the_open_script() {
    let mut b = writing("find", "|script A {\n    var hp = 5\n    on start() {\n        hp = hp + HP\n    }\n}\n");
    b.cmd(Key::F);
    type_in(&mut b, "hp");
    assert!(b.sees("4 found"), "{:?}", b.texts);
    b.key(Key::Enter);
    assert!(b.sees("1 of 4") && selected(&mut b) == "hp");
    b.key(Key::F3);
    b.key(Key::F3);
    b.key(Key::F3);
    assert!(b.sees("4 of 4") && selected(&mut b) == "HP", "{:?}", b.texts);
    b.key(Key::F3);
    assert!(b.sees("1 of 4"), "it goes around");
    b.click("Aa");
    b.click("\"ab\"");
    assert!(b.sees("1 of 3"));
    // replacing: one, then the others, and all of them in one undo
    b.cmd(Key::H);
    let field = b.find("Replace with").unwrap();
    b.click_at(field.center());
    type_in(&mut b, "life");
    b.click("Replace");
    assert_eq!(code(&mut b).matches("life").count(), 1);
    b.click("Replace all");
    assert_eq!(code(&mut b), "script A {\n    var life = 5\n    on start() {\n        life = life + HP\n    }\n}\n");
    b.st().go_to_place(&crate::complete::Place { file: None, at: 0 }, 0);
    b.frames(2);
    b.cmd(Key::Z);
    b.cmd(Key::Z);
    assert_eq!(code(&mut b).matches("hp").count(), 2, "only the last replacement is undone:\n{}", code(&mut b));
    // going to a line
    b.cmd(Key::G);
    type_in(&mut b, "4\n");
    type_in(&mut b, "x");
    assert!(code(&mut b).contains("\nx        hp"), "{}", code(&mut b));
    // Esc closes the search and gives the keyboard back to the code, with what was found selected
    b.cmd(Key::F);
    b.key(Key::Enter);
    b.key(Key::Escape);
    assert!(!b.sees("Replace with") && selected(&mut b) == "hp", "{:?}", b.texts);
    type_in(&mut b, "z");
    assert!(code(&mut b).contains("\nx        z = hp"), "{}", code(&mut b));
}

#[test]
fn finding_and_replacing_in_every_script() {
    let mut b = writing("findall", "|script A {\n    on start() { emit(\"zap\") }\n}\n");
    let dir = b.dir.clone();
    std::fs::write(dir.join("scripts/B.cryo"), "script B {\r\n    on zap() { log(\"zap\") }\r\n}\r\n").unwrap();
    crate::project::invalidate_file_cache();
    b.st().open_script("scripts/Coin.cryo");
    b.st().editor.text.push_str("\n// zap here");
    let shift = Modifiers::COMMAND | Modifiers::CTRL | Modifiers::SHIFT;
    b.frame(vec![Event::Key { key: Key::F, physical_key: None, pressed: true, repeat: false, modifiers: shift }]);
    b.frames(2);
    b.st().find_all.query.what = "zap".into();
    b.frames(3);
    assert!(b.sees("4 in 3 file(s)"), "{:?}", b.texts);
    let hit = b.texts.iter().find(|t| t.0.contains("on zap() {")).expect("the line is shown").1;
    b.click_at(hit.center());
    assert_eq!(b.st().editor.path.as_deref(), Some("scripts/B.cryo"), "a click opens the place");
    b.st().find_all.with = "boom".into();
    b.st().replace_everywhere();
    b.frames(2);
    let on_disk = |f: &str| std::fs::read_to_string(dir.join(f)).unwrap();
    assert!(on_disk("scripts/A.cryo").contains("emit(\"boom\")"));
    assert_eq!(on_disk("scripts/B.cryo"), "script B {\r\n    on boom() { log(\"boom\") }\r\n}\r\n", "its lines still end as in Windows");
    assert!(!on_disk("scripts/Coin.cryo").contains("boom"), "what was being written is not saved by this");
    assert!(b.st().open_text("scripts/Coin.cryo").unwrap().ends_with("// boom here"));
    b.click("↶ Undo (3 files)");
    assert!(on_disk("scripts/A.cryo").contains("zap") && !on_disk("scripts/B.cryo").contains("boom"));
    assert!(b.st().open_text("scripts/Coin.cryo").unwrap().ends_with("// zap here"));
    // from the keyboard: what is written, Enter to the first one, Esc closes
    let find = |b: &mut Bot| {
        b.frame(vec![Event::Key { key: Key::F, physical_key: None, pressed: true, repeat: false, modifiers: shift }]);
        b.frames(2);
    };
    find(&mut b);
    type_in(&mut b, "emit\n");
    assert_eq!(b.st().editor.path.as_deref(), Some("scripts/A.cryo"));
    assert_eq!(selected(&mut b), "emit");
    find(&mut b);
    b.key(Key::Escape);
    b.frames(2);
    assert!(!b.st().find_all.open && !b.sees("Replace all"));
    assert_eq!(b.errors(), Vec::<String>::new());
}

#[test]
fn going_to_a_definition_and_back() {
    let mut b = writing("goto", "use \"scripts/util.cryo\"\nscript A {\n    on start() { let a = ha|lf(4) }\n}\n");
    std::fs::write(b.dir.join("scripts/util.cryo"), "script Util {\n    // Half of it\n    fn half(x) { return x / 2 }\n}\n").unwrap();
    b.st().check_script();
    b.key(Key::F12);
    b.frames(2);
    assert_eq!(b.st().editor.path.as_deref(), Some("scripts/util.cryo"));
    assert_eq!(selected(&mut b), "half");
    b.mods = Modifiers::ALT;
    b.key(Key::ArrowLeft);
    b.mods = Modifiers::NONE;
    b.frames(2);
    assert_eq!(b.st().editor.path.as_deref(), Some("scripts/A.cryo"));
    // resting on a name explains it
    let at = b.texts.iter().find(|t| t.0.starts_with("use \"scripts/util")).unwrap().1;
    let letter = b.ctx.fonts_mut(|f| f.glyph_width(&egui::FontId::monospace(13.5), '0'));
    let row = b.ctx.fonts_mut(|f| f.row_height(&egui::FontId::monospace(13.5)));
    let name = Pos2::new(at.left() + letter * 26.5, at.top() + row * 2.5);
    b.frame(vec![Event::PointerMoved(name)]);
    b.frames(40);
    assert!(b.sees("Half of it"), "{:?}", b.texts);
    // Ctrl+click goes there too
    b.mods = Modifiers::COMMAND | Modifiers::CTRL;
    b.click_at(name);
    b.mods = Modifiers::NONE;
    b.frames(2);
    assert_eq!(b.st().editor.path.as_deref(), Some("scripts/util.cryo"));
}

#[test]
fn breakpoints_follow_their_lines() {
    let mut b = writing("follow", "script A {\n    on update(dt) {|\n        let a = 1\n        let b = a + 1\n    }\n}\n");
    let id = b.st().scene.entities[0].id;
    b.st().scene.get_mut(id).unwrap().script = Some(crate::scene::ScriptRef { path: "scripts/A.cryo".into(), props: Default::default() });
    b.st().toggle_breakpoint("scripts/A.cryo", 4);
    let lines = |b: &mut Bot| -> Vec<usize> { b.st().breakpoints.get("scripts/A.cryo").map(|s| s.keys().copied().collect()).unwrap_or_default() };
    type_in(&mut b, "\nlog(1)\n");
    assert_eq!(code(&mut b), "script A {\n    on update(dt) {\n        log(1)\n        \n        let a = 1\n        let b = a + 1\n    }\n}\n");
    assert_eq!(lines(&mut b), [6]);
    // the game has the saved file: it still stops at the same instruction while the text changes
    b.st().start_play();
    b.st().breakpoints.clear();
    b.frames(3);
    b.st().go_to_place(&crate::complete::Place { file: None, at: 0 }, 0);
    b.frames(2);
    type_in(&mut b, "// one\n// two\n");
    b.st().toggle_breakpoint("scripts/A.cryo", 8);
    b.frames(3);
    assert!(b.st().debug_open && b.st().editor.dirty());
    assert_eq!(b.st().debug_line("scripts/A.cryo"), Some(8), "`let b` where it is now");
    let stopped = b.st().play.as_ref().unwrap().rt.debug_hit.as_ref().unwrap().place(0).map(|p| p.1);
    assert_eq!(stopped, Some(6), "and where the game has it");
    // deleting a line above brings it up; deleting its own takes it out
    b.st().stop_play();
    b.st().breakpoints = [("scripts/A.cryo".to_string(), [(8, String::new())].into())].into();
    let cut = |b: &mut Bot, line: &str| {
        let at = code(b).find(line).unwrap();
        b.st().go_to_place(&crate::complete::Place { file: None, at }, line.len());
        b.frames(3);
        b.key(Key::Delete);
    };
    cut(&mut b, "        log(1)\n        \n");
    assert_eq!(lines(&mut b), [6]);
    cut(&mut b, "        let b = a + 1\n");
    assert_eq!(code(&mut b), "// one\n// two\nscript A {\n    on update(dt) {\n        let a = 1\n    }\n}\n");
    assert_eq!(lines(&mut b), Vec::<usize>::new());
}

/// Someone who writes, selects, undoes and searches at random in two scripts.
#[test]
fn random_clicks_and_typing_never_break_the_script_tab() {
    let mut b = writing("scribble", "// ação 😀\nuse \"scripts/B.cryo\"\nscript A {\n    var vida = 5\n    on update(dt) {\n        |vida = perto(vida) // é\n    }\n}\n");
    std::fs::write(b.dir.join("scripts/B.cryo"), "script B {\r\n    fn perto(x) {\r\n        return x + 1\r\n    }\r\n}\r\n").unwrap();
    crate::project::invalidate_file_cache();
    let mut rnd = dice(3);
    let bits = [
        "self.", "input.", "scene.find(\"", "if ", "vida", "perto(", "on up", "ção", "😀", "é", "(", ")", "[", "]", "{", "}", "\"", "/", "*", ".", ",", " ", "  ", "1", "=", "\\", "f\"{vida",
        "state ", "goto ", "use \"", "e\u{301}", "//",
    ];
    let keys = [
        Key::Enter, Key::Enter, Key::Tab, Key::Backspace, Key::Backspace, Key::Delete, Key::ArrowLeft, Key::ArrowRight, Key::ArrowUp, Key::ArrowDown, Key::Home, Key::End, Key::PageUp, Key::PageDown,
        Key::Escape, Key::F3, Key::F12,
    ];
    let with_ctrl = [
        Key::Z, Key::Z, Key::Z, Key::Y, Key::A, Key::F, Key::H, Key::G, Key::D, Key::S, Key::Slash, Key::Space, Key::Backspace, Key::Delete, Key::ArrowLeft, Key::ArrowRight, Key::Home, Key::End,
    ];
    let view = egui::Rect::from_min_max(Pos2::new(250.0, 100.0), Pos2::new(1100.0, 640.0));
    for step in 0..number_from("CRYO_MONKEY", 250) * 2 {
        let here = format!("step {step}");
        let mut place = || Pos2::new(view.left() + rnd(view.width() as usize) as f32, view.top() + rnd(view.height() as usize) as f32);
        let (from, to) = (place(), place());
        b.mods.shift = rnd(5) == 0;
        match rnd(24) {
            0..=8 => b.frame(vec![Event::Text(bits[rnd(bits.len())].into())]),
            9..=13 => b.key(keys[rnd(keys.len())]),
            14..=16 => b.cmd(with_ctrl[rnd(with_ctrl.len())]),
            17 => b.frame(vec![Event::Paste(["a\r\nb\r\n", "\n\n", "vida\n    é", "}", "\t\tx"][rnd(5)].into())]),
            18 => b.click_at(from),
            19 => b.press_at(from, PointerButton::Secondary),
            20 => {
                let modifiers = b.mods;
                let button = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers };
                b.frame(vec![Event::PointerMoved(from), button(from, true)]);
                b.frame(vec![Event::PointerMoved(to)]);
                b.frame(vec![button(to, false)]);
            }
            21 => {
                let delta = egui::vec2(rnd(200) as f32 - 100.0, rnd(400) as f32 - 200.0);
                b.frame(vec![Event::PointerMoved(from), Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta, phase: egui::TouchPhase::Move, modifiers: Modifiers::NONE }]);
            }
            22 => {
                let line = rnd(code(&mut b).matches('\n').count() + 1) + 1;
                let file = b.st().editor.path.clone();
                file.iter().for_each(|f| b.st().toggle_breakpoint(f, line));
            }
            _ => match rnd(4) {
                0 => b.st().open_script("scripts/B.cryo"),
                1 => {
                    let file = ["scripts/A.cryo", "scripts/B.cryo"][rnd(2)];
                    std::fs::write(b.dir.join(file), format!("script Outside {{\n    var é = {step}\n}}\n")).unwrap();
                    b.st().watch_now();
                }
                2 => {
                    crate::i18n::set_lang(crate::i18n::Lang::ALL[rnd(2)]);
                    b.st().check_script();
                }
                _ => b.st().open_script("scripts/A.cryo"),
            },
        }
        b.mods = Modifiers::NONE;
        b.frames(1);
        assert_eq!(b.id_clashes(), Vec::<&str>::new(), "{here}");
        // every breakpoint is in a line of its file, here and in the game
        for (all, saved) in [(b.st().breakpoints.clone(), false), (b.st().saved_breakpoints(), true)] {
            for s in b.st().open_scripts() {
                let text = if saved { &s.saved } else { &s.text };
                let lines = text.matches('\n').count() + 1;
                let marks = s.path.as_ref().and_then(|p| all.get(p)).into_iter().flat_map(|m| m.keys());
                marks.for_each(|m| assert!((1..=lines).contains(m), "{here}: line {m} of {lines} (saved: {saved}) in {text:?}"));
            }
        }
        if b.st().editor.path.is_none() {
            b.st().open_script("scripts/A.cryo");
        }
    }
    crate::i18n::set_lang(crate::i18n::Lang::En);
}

#[test]
fn a_click_on_a_line_number_marks_that_line() {
    let body = |n: usize| (0..n).map(|i| format!("        log({i})\n")).collect::<String>();
    let mut b = writing("numbers", &format!("|script A {{\n    on start() {{\n\n{}    }}\n}}\n", body(400)));
    let marks = |b: &mut Bot| -> Vec<usize> { b.st().breakpoints.get("scripts/A.cryo").map(|s| s.keys().copied().collect()).unwrap_or_default() };
    for line in [380, 205, 12] {
        let at = code(&mut b).find(&format!("log({})", line - 4)).unwrap();
        b.st().go_to_place(&crate::complete::Place { file: None, at }, 0);
        b.frames(40); // (the text slides there)
        b.click(&line.to_string());
        assert_eq!(marks(&mut b), [line]);
        b.click(&line.to_string());
        assert!(marks(&mut b).is_empty());
    }
    b.st().go_to_place(&crate::complete::Place { file: None, at: 0 }, 0);
    b.frames(40);
    // where nothing is done, it is the next line where something is; at the end, the last one
    b.click("1");
    assert_eq!(marks(&mut b), [4]);
    b.click("4");
    b.st().go_to_place(&crate::complete::Place { file: None, at: 1 << 20 }, 0);
    b.frames(40);
    b.click("405");
    assert_eq!(marks(&mut b), [403]);
}

#[test]
fn what_is_under_the_pointer_is_explained() {
    let mut b = writing("explain", "|script A {\n    // How many lives\n    var lives = 5\n    on start() {\n        lives = min(lives, 3)\n        lives = lives + wrong\n    }\n}\n");
    let rest = |b: &mut Bot, pos: Pos2| {
        b.frame(vec![Event::PointerMoved(Pos2::new(700.0, 600.0))]);
        b.frames(80);
        b.frame(vec![Event::PointerMoved(pos)]);
        b.frames(80);
    };
    let left = b.find("5").unwrap().left_top(); // (the number of the line)
    let step = b.find("6").unwrap().top() - left.y;
    let code_left = b.texts.iter().find(|t| t.0.starts_with("script A {")).unwrap().1.left();
    let letter = 8.0;
    let at = |line: f32, column: f32| Pos2::new(code_left + column * letter, left.y + (line - 5.0) * step + 5.0);
    rest(&mut b, Pos2::new(left.x + 2.0, left.y + 5.0));
    let help = b.texts.iter().find(|t| t.0.contains("Click a line number")).unwrap_or_else(|| panic!("{:?}", b.texts)).1;
    assert!((help.top() - left.y).abs() < 60.0, "beside the pointer: {help:?}");
    rest(&mut b, at(5.0, 9.0));
    assert!(b.sees("How many lives") && b.sees("line 3"), "{:?}", b.texts);
    rest(&mut b, at(5.0, 17.0));
    assert!(b.sees("The smallest") || b.sees("min("), "{:?}", b.texts);
    rest(&mut b, at(6.0, 25.0));
    assert!(b.sees("⛔"), "{:?}", b.texts);
}

#[test]
fn a_script_changed_by_another_program() {
    let mut b = writing("outside", "|script A {\n}\n");
    let file = b.dir.join("scripts/A.cryo");
    let look = |b: &mut Bot| {
        b.st().watch_now();
        b.frames(2);
    };
    std::fs::write(&file, "// new\nscript A {\n}\n").unwrap();
    look(&mut b);
    assert!(code(&mut b).starts_with("// new") && !b.st().editor.dirty());
    // with work not saved it asks
    b.st().editor.text.push_str("// mine");
    std::fs::write(&file, "// other\nscript A {\n}\n").unwrap();
    look(&mut b);
    assert!(b.sees("Another program changed this file") && code(&mut b).ends_with("// mine"));
    b.click("Keep mine");
    look(&mut b);
    assert!(!b.sees("Another program") && b.st().editor.dirty() && code(&mut b).ends_with("// mine"));
    std::fs::write(&file, "// third\r\nscript A {\r\n}\r\n").unwrap();
    look(&mut b);
    b.click("Use the one on the disk");
    assert_eq!(code(&mut b), "// third\nscript A {\n}\n");
    assert!(!b.st().editor.dirty());
    b.st().editor.text.push_str("// end\n");
    b.st().save_script();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "// third\r\nscript A {\r\n}\r\n// end\r\n");
}

#[test]
fn escape_in_the_code_does_not_stop_the_game() {
    let mut b = writing("escape", "script A {\n    var speed = 5\n    |\n}\n");
    b.st().start_play();
    b.frames(3);
    b.st().go_to_place(&crate::complete::Place { file: None, at: 33 }, 0);
    b.frames(3);
    type_in(&mut b, "va");
    b.key(Key::Escape);
    assert!(b.st().playing(), "closes the suggestions");
    b.key(Key::Escape);
    assert!(b.st().playing(), "leaves the code");
    b.key(Key::Escape);
    assert!(!b.st().playing());
}

/// The texts written in a Rust file: what is between quotes, out of the comments.
fn texts_of_source(src: &str) -> String {
    let mut out = String::new();
    let mut rest = src;
    while let Some(c) = rest.chars().next() {
        let skip = |rest: &str, end: &str, from: usize| rest.get(from..).and_then(|r| r.find(end)).map_or(rest.len(), |n| from + n + end.len());
        let n = if rest.starts_with("//") {
            skip(rest, "\n", 0)
        } else if rest.starts_with("'\"'") {
            3
        } else if rest.starts_with("r#\"") {
            let n = skip(rest, "\"#", 3);
            out += &rest[..n];
            n
        } else if c == '"' {
            let mut end = 1;
            while let Some(c) = rest[end..].chars().next() {
                end += c.len_utf8();
                match c {
                    '\\' => end += rest[end..].chars().next().map_or(0, char::len_utf8),
                    '"' => break,
                    _ => {}
                }
            }
            out += &rest[..end];
            end
        } else {
            c.len_utf8()
        };
        rest = &rest[n..];
    }
    out
}

/// Where a place of the world shows in the Scene.
fn in_the_scene(b: &mut Bot, p: Vec3) -> Pos2 {
    let r = b.st().tab_rects[&crate::app::Tab::Scene];
    let cam = &b.st().cam;
    crate::viewport::project(cam.projection(r.width() / r.height()) * cam.view(), r, p).unwrap()
}

/// A wall that faces the camera, on a floor. Returns the wall.
fn a_wall(b: &mut Bot) -> u64 {
    b.st().scene.entities.clear();
    let mut slab = |name: &str, at: Vec3, size: Vec3| {
        let id = b.st().scene.add_mesh(Shape::Cube);
        let e = b.st().scene.get_mut(id).unwrap();
        (e.name, e.position, e.scale) = (name.into(), at, size);
        id
    };
    slab("Floor", Vec3::new(0.0, -0.5, 0.0), Vec3::new(20.0, 1.0, 20.0));
    let wall = slab("Wall", Vec3::new(0.0, 2.0, -1.0), Vec3::new(8.0, 4.0, 2.0));
    let cam = &mut b.st().cam;
    (cam.pos, cam.yaw, cam.pitch, cam.ortho) = (Vec3::new(0.0, 2.5, 7.0), 0.0, -0.2, false);
    b.st().focus_tab = Some(crate::app::Tab::Scene);
    b.frames(60);
    wall
}

#[test]
fn a_decal_goes_where_the_pointer_is_until_a_click() {
    let mut b = Bot::new("decalplace");
    let wall = a_wall(&mut b);
    assert!(b.st().cam.forward().distance(Vec3::new(0.0, -0.199, -0.98)) < 0.01, "{}", b.st().cam.forward());
    let pose = |b: &mut Bot, id: u64| {
        let world = b.st().scene.world_matrix(id);
        (world.w_axis.truncate(), world.transform_vector3(Vec3::NEG_Z).normalize(), world.transform_vector3(Vec3::Y).normalize())
    };
    // at first in the middle of the view, which is on the wall
    b.st().add_decal("hole");
    let id = b.st().selected.unwrap();
    let (at, ahead, _) = pose(&mut b, id);
    assert!(at.x.abs() < 1e-3 && at.z.abs() < 1e-3 && ahead.distance(Vec3::NEG_Z) < 1e-3, "{at} {ahead}");
    b.key(Key::Escape);
    assert!(b.st().scene.get(id).is_none(), "a new one is given up");

    b.click("+ Create");
    b.click("🖼  Decal");
    b.click("Blood");
    let id = b.st().selected.unwrap();
    assert!(b.sees("Click where the decal goes"));
    // it follows the pointer: over the wall, and over the floor with its top away from the camera
    let on_wall = Vec3::new(2.0, 1.5, 0.0);
    let to = in_the_scene(&mut b, on_wall);
    b.frame(vec![Event::PointerMoved(to)]);
    let (at, ahead, up) = pose(&mut b, id);
    assert!(at.distance(on_wall) < 0.02 && ahead.distance(Vec3::NEG_Z) < 1e-3 && up.distance(Vec3::Y) < 1e-3, "{at} {ahead} {up}");
    let on_floor = Vec3::new(-1.5, 0.0, 2.0);
    let to = in_the_scene(&mut b, on_floor);
    b.click_at(to);
    let (at, ahead, up) = pose(&mut b, id);
    assert!(at.distance(on_floor) < 0.02 && ahead.distance(Vec3::NEG_Y) < 1e-3 && up.distance(Vec3::NEG_Z) < 1e-3, "{at} {ahead} {up}");
    // the click left it there
    assert!(!b.sees("Click where the decal goes"));
    let away = in_the_scene(&mut b, on_wall);
    b.frame(vec![Event::PointerMoved(away)]);
    assert!(pose(&mut b, id).0.distance(on_floor) < 0.02);

    // where it is seen, a click selects it, and beside it what is there
    b.st().selected = Some(wall);
    b.click_at(to);
    assert_eq!(b.st().selected, Some(id));
    // (on the side without the arrows of the gizmo)
    let beside = in_the_scene(&mut b, on_floor - Vec3::X * 0.6);
    b.click_at(beside);
    assert_eq!(b.st().selected.and_then(|id| b.app.st.scene.get(id)).map(|e| e.name.clone()).as_deref(), Some("Floor"));

    // making it and placing it are one thing to undo
    b.cmd(Key::Z);
    assert!(b.st().scene.get(id).is_none() && b.st().scene.entities.len() == 2);
    assert_eq!(b.errors(), Vec::<String>::new());
}

#[test]
fn several_decals_are_left_with_shift_and_escape_gives_up() {
    let mut b = Bot::new("decalshift");
    a_wall(&mut b);
    let decals = |b: &mut Bot| b.st().scene.entities.iter().filter(|e| e.decal.is_some()).map(|e| e.position).collect::<Vec<_>>();
    b.st().add_decal("hole");
    b.frames(2);
    b.mods = Modifiers::SHIFT;
    for x in [-1.0, 0.0, 1.0] {
        let to = in_the_scene(&mut b, Vec3::new(x, 1.0, 0.0));
        b.click_at(to);
    }
    b.mods = Modifiers::NONE;
    b.key(Key::Escape);
    let left = decals(&mut b);
    assert_eq!(left.iter().map(|p| p.x.round()).collect::<Vec<_>>(), [-1.0, 0.0, 1.0], "the one that was still following is gone: {left:?}");
    // one that has its place goes back to it
    let id = b.st().scene.entities.iter().find(|e| e.decal.is_some()).unwrap().id;
    b.st().selected = Some(id);
    b.frames(2);
    b.click("Place on a surface");
    let to = in_the_scene(&mut b, Vec3::new(3.0, 3.0, 0.0));
    b.frame(vec![Event::PointerMoved(to)]);
    assert!(decals(&mut b)[0].x > 2.9);
    b.key(Key::Escape);
    assert_eq!(decals(&mut b), left);
    // the camera can be turned in the meantime
    b.click("Place on a surface");
    b.mods = Modifiers::ALT;
    let button = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::ALT };
    b.frame(vec![Event::PointerMoved(to)]);
    b.frame(vec![button(to, true)]);
    b.frame(vec![Event::PointerMoved(to + egui::vec2(60.0, 0.0))]);
    b.frame(vec![button(to + egui::vec2(60.0, 0.0), false)]);
    b.mods = Modifiers::NONE;
    b.frames(1);
    assert!(b.sees("Click where the decal goes"));
}

#[test]
fn the_editor_rests_when_nothing_moves_or_no_one_looks() {
    let mut b = Bot::new("rest");
    let id = b.st().scene.add_empty("Smoke");
    b.st().scene.get_mut(id).unwrap().emitter = crate::fx::effect("smoke");
    let places = |b: &mut Bot| b.st().editor_fx.sprites().iter().map(|p| p.pos).collect::<Vec<_>>();
    b.frames(30);
    let before = places(&mut b);
    b.frames(1);
    assert!(!before.is_empty() && places(&mut b) != before && b.rest.is_zero(), "{} {:?}", before.len(), b.rest);
    // the person is in another program: the particles stay where they are
    let away = |b: &mut Bot| (0..5).for_each(|_| b.frame_with(vec![], |i| i.focused = false));
    away(&mut b);
    let left = places(&mut b);
    away(&mut b);
    assert!(!left.is_empty() && places(&mut b) == left && b.rest.as_millis() > 100, "{:?}", b.rest);
    b.frames(1);
    assert!(places(&mut b) != left && b.rest.is_zero());
    b.st().preview_fx = false;
    b.frames(5);
    assert!(places(&mut b).is_empty() && b.rest.as_millis() > 100, "{:?}", b.rest);
}

#[test]
fn a_picture_dropped_with_shift_is_a_decal() {
    let mut b = Bot::new("decaldrop");
    let wall = a_wall(&mut b);
    image::RgbaImage::from_pixel(64, 32, image::Rgba([200, 30, 30, 255])).save(b.dir.join("textures/Exit.png")).unwrap();
    image::RgbaImage::from_pixel(64, 32, image::Rgba([128, 128, 255, 255])).save(b.dir.join("textures/Exit_n.png")).unwrap();
    let (from, toward) = (Vec3::new(1.0, 2.0, 5.0), Vec3::NEG_Z);
    b.st().drop_decal("textures/Exit.png", from, toward);
    let id = b.st().selected.unwrap();
    let e = b.st().scene.get(id).unwrap().clone();
    assert_eq!((e.name.as_str(), e.decal.as_ref().unwrap().picture.as_str()), ("Exit", "textures/Exit.png"));
    // twice as wide as it is tall, like the picture
    assert!((e.scale.x - 1.0).abs() < 1e-3 && (e.scale.y - 0.5).abs() < 1e-3, "{}", e.scale);
    assert!(e.position.distance(Vec3::new(1.0, 2.0, 0.0)) < 1e-3);
    assert!(b.st().scene.get(wall).unwrap().mesh.as_ref().unwrap().texture.is_none());
    b.st().drop_decal("textures/Exit.png", from, Vec3::Z);
    assert_eq!(b.st().scene.entities.len(), 3, "nothing is there to take it");
    // another picture is chosen in the Inspector: a square one, with the look of the ready ones.
    // The relief of a picture is not offered as a picture
    b.frames(2);
    b.click("Exit.png");
    assert!(!b.sees("Exit_n.png") && b.sees("(only a colour)"));
    b.click("Blood");
    let e = b.st().scene.get(id).unwrap();
    assert_eq!((e.scale.x, e.scale.y), (1.0, 1.0));
    assert_eq!(e.decal, Some(crate::decal::with_picture("blood").0));
    assert_eq!(b.errors(), Vec::<String>::new());
}

/// The Rust files of the editor, without their tests.
fn sources() -> Vec<(String, String)> {
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let files = [src.clone(), src.join("runtime"), src.join("render")].iter().flat_map(|d| std::fs::read_dir(d).unwrap()).map(|e| e.unwrap().path()).collect::<Vec<_>>();
    let rust = files.into_iter().filter(|f| f.extension().is_some_and(|e| e == "rs") && !f.ends_with("app_tests.rs"));
    rust.map(|f| {
        let text = std::fs::read_to_string(&f).unwrap();
        let end = text.find("#[cfg(test)]\nmod tests").unwrap_or(text.len());
        (f.file_name().unwrap().to_string_lossy().into_owned(), text[..end].to_string())
    })
    .collect()
}

#[test]
fn what_goes_wrong_is_told_in_both_languages() {
    // two words outside `tr!` are a message in one language
    let sentence = |t: &str| t.split('"').next().unwrap().as_bytes().windows(3).any(|w| w[0].is_ascii_lowercase() && w[1] == b' ' && w[2].is_ascii_lowercase());
    let mut wrong = vec![];
    for (file, text) in sources() {
        for start in ["Err(\"", "Err(format!(\"", "map_err(|e| format!(\"", "map_err(|_| format!(\"", "ok_or(\"", "ok_or_else(|| format!(\"", "Error| format!(\""] {
            for (at, _) in text.match_indices(start) {
                if sentence(&text[at + start.len()..]) {
                    wrong.push(format!("{file}, line {}: {}", crate::typing::line_of(&text, at), text[at..].lines().next().unwrap()));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn every_symbol_of_the_editor_can_be_drawn() {
    assert_eq!(texts_of_source("a(\"é\\\"ç\") // \"ã\"\n'\"' \"ô\""), "\"é\\\"ç\"\"ô\"");
    let ctx = egui::Context::default();
    ctx.set_fonts(crate::app::fonts());
    for _ in 0..2 {
        ctx.run_ui(Default::default(), |_| {}).textures_delta.clear();
    }
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let folders = ["src", "src/runtime", "src/render", "template", "template/scripts", "template/ashen_scripts", "template/outpost_scripts"];
    let mut files: Vec<PathBuf> = folders.iter().flat_map(|d| std::fs::read_dir(root.join(d)).unwrap()).map(|e| e.unwrap().path()).collect();
    files.sort();
    let mut missing = vec![];
    for file in files.iter().filter(|f| f.extension().is_some_and(|e| e == "rs" || e == "txt" || e == "cryo") && !f.ends_with("app_tests.rs")) {
        let text = std::fs::read_to_string(file).unwrap();
        let text = if file.extension().is_some_and(|e| e == "rs") { texts_of_source(&text) } else { text };
        let mut chars: Vec<char> = text.chars().filter(|c| !c.is_ascii()).collect();
        chars.sort();
        chars.dedup();
        for font in [egui::FontId::proportional(13.0), egui::FontId::monospace(13.0)] {
            // what no font has is drawn as the same little square
            let drawn = |c: char| ctx.fonts_mut(|f| f.layout_no_wrap(c.to_string(), font.clone(), Color32::WHITE).rows[0].glyphs[0].uv_rect);
            missing.extend(chars.iter().filter(|c| drawn(**c) == drawn('\u{10FFFD}')).map(|c| format!("{} {c} ({:x}) in {:?}", file.file_name().unwrap().to_string_lossy(), *c as u32, font.family)));
        }
    }
    assert!(missing.is_empty(), "{missing:#?}");
}

#[test]
fn a_face_of_the_example_speaks_in_the_timeline() {
    let mut b = Bot::new("face");
    b.st().add_face_example();
    b.frames(4);
    let id = b.st().selected.unwrap();
    assert_eq!(b.errors(), Vec::<String>::new());
    let open = |b: &mut Bot| b.st().morphs_now(id).iter().find(|m| m.0.text() == "Open").unwrap().1;
    let own = |b: &mut Bot| b.st().scene.get(id).unwrap().mesh.as_ref().unwrap().morphs.clone();
    assert!(b.sees("☺ Open") && b.sees("+ Morph…") && open(&mut b) == 0.0);
    // the preview says it aloud and moves the mouth, and gives the scene back
    b.click("▶ Preview");
    let mut most = 0.0f32;
    for _ in 0..60 {
        b.frame(vec![]);
        most = most.max(open(&mut b));
    }
    assert!(most > 0.5, "{most}");
    assert!(b.st().timeline.sound.as_ref().is_some_and(|a| a.played == 1));
    assert!(b.sees("“Hello!”") || b.sees("“I am a face made of morphs.”"));
    b.click("◀ Leave the preview");
    assert!(own(&mut b).is_empty() && b.st().timeline.sound.is_none());
    // from the middle of a sentence it is heard too
    b.st().timeline_seek(2.0);
    b.frame(vec![]);
    b.click("▶ Preview");
    b.frame(vec![]);
    assert!(b.st().timeline.sound.as_ref().is_some_and(|a| a.played == 1));
    b.click("◀ Leave the preview");
    // another one says nothing new: it is the same speech
    b.st().add_face_example();
    b.frames(2);
    assert_eq!(b.st().scene.animations.iter().filter(|c| c.name == "Speech").count(), 1);
    // and when who said it is gone, the speech goes to the new one
    let other = b.st().selected.unwrap();
    b.st().scene.remove(id);
    b.st().scene.remove(other);
    b.st().add_face_example();
    let new = b.st().selected.unwrap();
    let st = b.st();
    assert!(st.scene.animations[st.timeline.clip].name == "Speech" && st.scene.animations[st.timeline.clip].tracks.iter().all(|t| t.entity == new));
    b.frames(2);
    assert_eq!(b.errors(), Vec::<String>::new());
}

#[test]
fn expressions_set_by_hand_become_keys() {
    let mut b = Bot::new("face_keys");
    b.st().add_face_example();
    let id = b.st().selected.unwrap();
    let mut clip = crate::anim::Clip::new("Mood");
    clip.duration = 2.0;
    let st = b.st();
    st.scene.animations = vec![clip];
    st.timeline.clip = 0;
    b.frames(3);
    let set = |b: &mut Bot, name: &str, weight: f32| _ = b.st().scene.get_mut(id).unwrap().mesh.as_mut().unwrap().morphs.insert(name.into(), weight);
    let keys = |b: &mut Bot, name: &str| -> Vec<(f32, f32)> {
        let tracks = &b.st().scene.animations[0].tracks;
        tracks.iter().filter(|t| t.property == crate::anim::Property::morph(name)).flat_map(|t| &t.keys).map(|k| (k.t, k.value[0])).collect()
    };
    // two that were set in the Inspector, at once
    set(&mut b, "Smile", 0.7);
    set(&mut b, "Angry", 0.2);
    b.frame(vec![]);
    b.click("+ Morph…");
    b.frame(vec![]);
    b.click("The 2 set by hand");
    b.frame(vec![]);
    assert_eq!((keys(&mut b, "Smile"), keys(&mut b, "Angry")), (vec![(0.0, 0.7)], vec![(0.0, 0.2)]));
    assert!(!b.sees("The 2 set by hand"), "the menu closed");
    // one by its name, at another instant: how much there is of it now, also from the clip of the model
    b.st().timeline_seek(1.0);
    b.frame(vec![]);
    let m = b.st().scene.get_mut(id).unwrap().mesh.as_mut().unwrap();
    (m.animation, m.anim_loop, m.anim.time) = ("Laugh".into(), false, 0.15);
    b.frame(vec![]);
    b.click("+ Morph…");
    b.frame(vec![]);
    b.click("Open");
    b.frame(vec![]);
    let open = keys(&mut b, "Open");
    assert!(open.len() == 1 && open[0].0 == 1.0 && open[0].1 > 0.5, "{open:?}");
    // a slider moved in the preview has a key to be recorded, like anything else
    set(&mut b, "Smile", 0.1);
    b.frame(vec![]);
    b.click("◆ Record key");
    b.frame(vec![]);
    assert_eq!(keys(&mut b, "Smile"), vec![(0.0, 0.7), (1.0, 0.1)]);
    b.click("◀ Leave the preview");
    assert_eq!(b.st().scene.get(id).unwrap().mesh.as_ref().unwrap().morphs.get("Smile"), Some(&0.7));
    // and all of it is kept in the file
    let scene = &b.st().scene;
    let again = Scene::from_json(&scene.to_json()).unwrap();
    assert!(again.animations == scene.animations && again.get(id).unwrap().mesh.as_ref().unwrap().morphs == scene.get(id).unwrap().mesh.as_ref().unwrap().morphs);
}

#[test]
fn the_inspector_gives_a_morph_back_to_the_clips() {
    let mut b = Bot::new("face_rows");
    b.size = egui::vec2(1280.0, 800.0);
    b.st().add_face_example();
    let id = b.st().selected.unwrap();
    let morphs = |b: &mut Bot| b.st().scene.get(id).unwrap().mesh.as_ref().unwrap().morphs.clone();
    b.st().scene.get_mut(id).unwrap().mesh.as_mut().unwrap().morphs = [("Open".to_string(), 0.5), ("Blink".to_string(), 1.0)].into();
    b.frames(3);
    // what egui leaves outside of the panel is not even drawn
    let at = |b: &Bot, text: &str, y: f32| b.texts.iter().find(|(t, r)| t == text && r.left() > 1000.0 && (y == 0.0 || (r.center().y - y).abs() < 8.0)).map(|(_, r)| *r);
    let row = at(&b, "Blink", 0.0).expect("a row for each morph");
    assert!(at(&b, "1.00", row.center().y).is_some(), "how much there is of it");
    let back = at(&b, "✖", row.center().y).expect("the button of the row fits in the panel");
    b.click_at(back.center());
    b.frame(vec![]);
    assert_eq!(morphs(&mut b).into_keys().collect::<Vec<_>>(), ["Open"]);
    // its slider, from there to its end
    let row = at(&b, "Open", 0.0).unwrap();
    b.click_at(egui::pos2(at(&b, "0.50", row.center().y).unwrap().left() - 14.0, row.center().y));
    b.frame(vec![]);
    assert!(morphs(&mut b)["Open"] > 0.9, "{:?}", morphs(&mut b));
}

#[test]
fn a_mouth_follows_a_recording() {
    let mut b = Bot::new("face_voice");
    b.st().add_face_example();
    let id = b.st().selected.unwrap();
    let mut clip = crate::anim::Clip::new("Line");
    clip.duration = 1.0;
    clip.markers.push(crate::anim::Marker { t: 0.5, action: crate::anim::Action::Sound { file: "sounds/Speech.wav".into(), volume: 1.0, channel: Default::default(), on: None } });
    // a key before the voice stays, and the ones under it go away
    let track = clip.track_mut(id, crate::anim::Property::morph("Open"));
    track.set_key(0.1, [0.9, 0.0, 0.0]);
    track.set_key(0.8, [0.123, 0.0, 0.0]);
    let st = b.st();
    st.scene.animations = vec![clip];
    (st.timeline.clip, st.timeline.selected_marker, st.selected) = (0, Some(0), None);
    b.frames(3);
    b.click("☺ Mouth…");
    b.frame(vec![]);
    assert!(b.sees("Talking Face"), "the only one that has a mouth");
    b.click("Open");
    b.frames(2);
    let clip = &b.st().scene.animations[0];
    let keys = &clip.tracks[0].keys;
    assert!(clip.tracks.len() == 1 && keys.len() > 20 && keys[0].t == 0.1 && keys[1].t == 0.5, "{keys:?}");
    assert!(keys.iter().all(|k| k.value[0] != 0.123) && keys.windows(2).all(|k| k[0].t < k[1].t));
    assert!(clip.duration > 6.0, "it is as long as the voice: {}", clip.duration);
    assert_eq!(b.errors(), Vec::<String>::new());
}

#[test]
fn sounds_and_echoes_are_made_and_changed_in_the_editor() {
    let mut b = Bot::new("sounds");
    b.click("+ Create");
    b.click("🔊  Sound");
    b.click("sounds/coin.wav");
    let id = b.st().selected.unwrap();
    let e = b.st().scene.get(id).unwrap().clone();
    assert_eq!((e.name.as_str(), e.sound.as_ref().unwrap().file.as_str()), ("coin", "sounds/coin.wav"));
    b.frames(2);
    assert!(b.sees("🔊 Sound") && b.sees("coin.wav") && b.sees("Ambience"));
    // it comes from everywhere: there is no reach to set
    assert!(b.sees("Reach"));
    b.click("The same everywhere");
    b.frames(2);
    assert!(b.st().scene.get(id).unwrap().sound.as_ref().unwrap().everywhere && !b.sees("Reach"));
    // hearing it changes nothing, and ends with the selection
    b.click("▶");
    b.frames(2);
    b.st().selected = None;
    b.frames(2);
    assert!(!b.st().trying_sound(id));
    // a zone
    b.click("+ Create");
    b.click("📣  Echo zone");
    b.click("Cave");
    b.frames(2);
    let zone = b.st().selected.unwrap();
    assert_eq!(b.st().scene.get(zone).unwrap().echo.unwrap().echoes, crate::sound::echoes_of("cave"));
    assert!(b.sees("📣 Echo zone") && b.sees("Cave"));
    // both are kept in the scene's file
    let again = crate::scene::Scene::from_json(&b.st().scene.to_json()).unwrap();
    assert_eq!(again.get(zone).unwrap().echo, b.st().scene.get(zone).unwrap().echo);
    assert_eq!(again.get(id).unwrap().sound, b.st().scene.get(id).unwrap().sound);
    b.cmd(egui::Key::Z);
    b.frames(2);
    assert!(b.st().scene.get(zone).is_none() && b.st().scene.get(id).is_some());
}

#[test]
fn two_people_play_on_one_computer() {
    let mut b = Bot::new("two_players");
    b.st().new_scene();
    b.st().add_first_person(); // (its script is the one of the project)
    let alone = b.st().selected.unwrap();
    b.st().scene.remove(alone);
    b.click("+ Create");
    b.click("🎮  Two players (split screen)");
    b.frames(2);
    let ground = b.st().scene.add_mesh(Shape::Cube);
    let g = b.st().scene.get_mut(ground).unwrap();
    (g.position, g.scale) = (Vec3::new(0.0, -0.5, 0.0), Vec3::new(200.0, 1.0, 200.0));
    g.physics = Some(crate::scene::Physics::new(crate::scene::BodyKind::Static, crate::scene::ColliderShape::Box));
    let at = |b: &mut Bot, name: &str| {
        let id = b.st().scene.find_by_name(name).unwrap();
        b.st().scene.get(id).unwrap().position
    };
    // one gamepad, that walks ahead and turns: it is of the second player, and the first one has the keyboard
    b.st().pads = crate::input::Gamepads::recorded(&["0 1000 ly=1"]);
    let start = [at(&mut b, "Player 1"), at(&mut b, "Player 2")];
    let cameras: Vec<u64> = b.st().scene.entities.iter().filter(|e| e.camera.as_ref().is_some_and(|c| c.player > 0)).map(|e| e.id).collect();
    b.st().start_play();
    b.frames(40);
    let views = |b: &mut Bot| { let chosen = b.st().play.as_ref().unwrap().rt.active_camera; b.st().scene.views(chosen) };
    assert_eq!(views(&mut b).iter().map(|v| v.camera).collect::<Vec<_>>(), cameras);
    let now = [at(&mut b, "Player 1"), at(&mut b, "Player 2")];
    // each one has half of the screen (without a graphics card, a text says so in each)
    let halves: Vec<Rect> = b.texts.iter().filter(|t| t.0 == "OpenGL unavailable").map(|t| t.1).collect();
    assert!(halves.len() == 2 && halves[0].top() == halves[1].top() && halves[1].left() > halves[0].right() + 100.0, "{halves:?}");
    assert!((now[0] - start[0]).with_y(0.0).length() < 0.05, "{start:?} {now:?}");
    assert!(now[1].z < start[1].z - 1.0, "{start:?} {now:?}");
    // the keyboard moves only the first one
    b.st().pads = crate::input::Gamepads::recorded(&["0 1000 lx=0"]);
    b.frames(20);
    let before = at(&mut b, "Player 2");
    let w = |pressed| egui::Event::Key { key: egui::Key::W, physical_key: None, pressed, repeat: false, modifiers: Modifiers::NONE };
    b.frame(vec![w(true)]);
    b.frames(40);
    b.frame(vec![w(false)]);
    assert!(at(&mut b, "Player 1").z < start[0].z - 1.0);
    assert!((at(&mut b, "Player 2") - before).with_y(0.0).length() < 0.05);
    // with two gamepads, each one has theirs
    let before = [at(&mut b, "Player 1"), at(&mut b, "Player 2")];
    b.st().pads = crate::input::Gamepads::recorded(&["0 1000 ly=-1", "0 1000 lx=0"]);
    b.frames(40);
    assert!(at(&mut b, "Player 1").z > before[0].z + 1.0);
    assert!((at(&mut b, "Player 2") - before[1]).with_y(0.0).length() < 0.05);
    // a button that was already held when the game began is not a jump
    b.st().stop_play();
    b.st().pads = crate::input::Gamepads::recorded(&["0 1000 pad_a"]);
    b.frames(2);
    b.st().start_play();
    b.frames(2);
    let input = &b.st().input.others[0];
    assert!(input.down.contains("space") && !input.pressed.contains("space"), "{:?} {:?}", input.down, input.pressed);
    assert_eq!(b.errors(), Vec::<String>::new());
    // a project with an older script gets another one
    b.st().stop_play();
    let old = std::fs::read_to_string(b.dir.join("scripts/FirstPerson.cryo")).unwrap().replace("prop player", "prop other");
    std::fs::write(b.dir.join("scripts/FirstPerson.cryo"), old).unwrap();
    b.st().add_two_players();
    let new = *b.st().scene.entities.iter().map(|e| e.id).collect::<Vec<_>>().iter().rev().find(|id| b.app.st.scene.get(**id).unwrap().script.is_some()).unwrap();
    assert_eq!(b.st().scene.get(new).unwrap().script.as_ref().unwrap().path, "scripts/SplitScreen.cryo");
    assert!(std::fs::read_to_string(b.dir.join("scripts/SplitScreen.cryo")).unwrap().contains("script SplitScreen"));
}

/// A new terrain alone in the scene, 64 m a side and flat, seen from above and in front of it.
fn a_field(b: &mut Bot) -> u64 {
    b.st().scene.entities.clear();
    b.st().add_terrain();
    let id = b.st().selected.unwrap();
    let dir = b.dir.join("models");
    image::ImageBuffer::from_fn(129, 129, |_, _| image::Luma([0u16])).save(dir.join("terrain_height.png")).unwrap();
    std::fs::write(dir.join("terrain.terrain"), "heightmap = terrain_height.png\nsize = 64 64\nheight = 10\ntexture = grass # mine\n").unwrap();
    b.st().assets.invalidate("models/terrain.terrain");
    let cam = &mut b.st().cam;
    (cam.pos, cam.yaw, cam.pitch, cam.ortho) = (Vec3::new(0.0, 25.0, 20.0), 0.0, -0.9, false);
    b.st().focus_tab = Some(crate::app::Tab::Scene);
    b.frames(60);
    id
}

/// Drags the brush over the ground, from one place to the other.
fn stroke(b: &mut Bot, from: Vec3, to: Vec3) {
    let (first, last) = (in_the_scene(b, from), in_the_scene(b, to));
    drag(b, first, last);
}

/// Drags with the left button from one place of the screen to another.
fn drag(b: &mut Bot, first: Pos2, last: Pos2) {
    let button = |pos, pressed, modifiers| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers };
    let mods = b.mods;
    b.frame(vec![Event::PointerMoved(first)]);
    b.frame(vec![button(first, true, mods)]);
    for i in 0..=20 {
        b.frame(vec![Event::PointerMoved(first.lerp(last, i as f32 / 20.0))]);
    }
    b.frame(vec![button(last, false, mods)]);
    b.frames(2);
}

fn ground(b: &mut Bot) -> crate::terrain::Ground {
    b.st().terrain_edit.as_ref().unwrap().ground.clone()
}

#[test]
fn a_terrain_is_painted_with_the_mouse() {
    let mut b = Bot::new("paintland");
    let id = a_field(&mut b);
    b.click("✏ Edit terrain");
    assert!(b.st().terrain_edit.is_some() && b.sees("TERRAIN") && b.id_clashes().is_empty(), "{:?}", b.id_clashes());
    let at = |b: &mut Bot, x: f32, z: f32| ground(b).field.height(x, z);
    // the ground goes up where the brush passes, and Shift takes it down
    stroke(&mut b, Vec3::new(4.0, 0.0, 0.0), Vec3::new(8.0, 0.0, 0.0));
    let up = at(&mut b, 6.0, 0.0);
    assert!(up > 0.1 && at(&mut b, 6.0, 12.0) == 0.0, "{up}");
    b.mods = Modifiers::SHIFT;
    stroke(&mut b, Vec3::new(4.0, 0.0, 8.0), Vec3::new(8.0, 0.0, 8.0));
    b.mods = Modifiers::NONE;
    assert!(at(&mut b, 6.0, 8.0) < -0.1);
    // what is seen is what was done, and the terrain is still what is selected
    let shown = b.st().assets.model("models/terrain.terrain").unwrap();
    assert!(shown.half.y > 0.05 && shown.terrain.as_ref().unwrap().height(6.0, 0.0) == up);
    assert_eq!(b.st().selected, Some(id));
    // one step each
    b.cmd(Key::Z);
    assert_eq!((at(&mut b, 6.0, 8.0), at(&mut b, 6.0, 0.0)), (0.0, up));
    b.cmd(Key::Z);
    assert_eq!(at(&mut b, 6.0, 0.0), 0.0);
    b.cmd(Key::Y);
    assert_eq!(at(&mut b, 6.0, 0.0), up);
    assert!(b.st().scene.get(id).is_some(), "Undo is of the terrain, not of the scene");

    // a path of dirt
    b.key(Key::Num2);
    b.click("➕ Layer");
    b.click("Dirt");
    assert_eq!(ground(&mut b).recipe.layers.len(), 1);
    stroke(&mut b, Vec3::new(-10.0, 0.0, -4.0), Vec3::new(-2.0, 0.0, -4.0));
    let dirt = |b: &mut Bot, x: f32, z: f32| ground(b).paint.at(0, x / 64.0 + 0.5, z / 64.0 + 0.5);
    assert!(dirt(&mut b, -6.0, -4.0) > 0.9 && dirt(&mut b, -6.0, 4.0) == 0.0, "{}", dirt(&mut b, -6.0, -4.0));
    // the ground takes it away again
    b.click("Ground");
    stroke(&mut b, Vec3::new(-5.0, 0.0, -4.0), Vec3::new(-2.0, 0.0, -4.0));
    assert!(dirt(&mut b, -4.0, -4.0) < 0.1 && dirt(&mut b, -8.0, -4.0) > 0.9);

    // and pines, that stop who runs into them
    b.key(Key::Num3);
    b.click("➕ Plant");
    b.click("Pine");
    let brush = b.st().terrain_edit.as_mut().unwrap().brush();
    (brush.radius, brush.strength) = (10.0, 1.0);
    stroke(&mut b, Vec3::new(-8.0, 0.0, 6.0), Vec3::new(2.0, 0.0, 6.0));
    let planted: usize = b.st().assets.model("models/terrain.terrain").unwrap().plants.as_ref().unwrap().cells.iter().map(|c| c.places.len()).sum();
    assert!(planted > 2, "{planted}");
    // the brush does not paint under its own panel, and the panel has no part out of reach
    let panel = b.st().terrain_panel_rect.unwrap();
    let before = ground(&mut b);
    b.click_at(panel.right_bottom() - egui::vec2(3.0, 3.0));
    assert!(before.same(&ground(&mut b)));
    assert!(b.cut.iter().all(|(t, r)| !panel.contains(r.left_top()) || t == "☀"), "{:?}", b.cut);

    let file = b.dir.join("models/terrain.terrain");
    let old = std::fs::read_to_string(&file).unwrap();
    assert!(!old.contains("layer"), "nothing was written yet");
    b.click("✔ Done");
    assert!(b.st().terrain_edit.is_none() && b.st().assets.overrides.is_empty() && b.errors().is_empty(), "{:?}", b.errors());
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.contains("texture = grass # mine\n") && text.contains("layer = dirt\n") && text.contains("plant = pine\n"), "{text}");
    let model = b.st().assets.model("models/terrain.terrain").unwrap();
    assert!((model.terrain.as_ref().unwrap().height(6.0, 0.0) - up).abs() < 0.001);
    assert_eq!(model.plants.as_ref().unwrap().cells.iter().map(|c| c.places.len()).sum::<usize>(), planted);
    assert_eq!(model.terrain.as_ref().unwrap().trunks.all.len(), planted);
    b.frames(2);
    assert!(b.sees("✏ Edit terrain"));
}

#[test]
fn a_terrain_can_be_saved_on_the_way_or_left_as_it_was() {
    let mut b = Bot::new("leaveland");
    let id = a_field(&mut b);
    let files = |b: &Bot| -> Vec<(String, Vec<u8>)> {
        let mut all: Vec<_> = std::fs::read_dir(b.dir.join("models")).unwrap().map(|f| f.unwrap().path()).filter(|p| p.file_name().unwrap().to_string_lossy().starts_with("terrain")).collect();
        all.sort();
        all.into_iter().map(|p| (p.display().to_string(), std::fs::read(&p).unwrap())).collect()
    };
    let was = files(&b);
    assert!(was.len() >= 2, "the terrain and its heights: {was:?}");
    b.st().start_terrain_edit(id);
    b.frames(2);
    stroke(&mut b, Vec3::ZERO, Vec3::X);
    b.click("✖ Cancel");
    assert!(b.st().terrain_edit.is_none() && files(&b) == was);
    // Done without having done anything writes nothing
    b.st().start_terrain_edit(id);
    b.frames(2);
    b.key(Key::Escape);
    assert!(b.st().terrain_edit.is_none() && files(&b) == was);
    // Ctrl+S saves and goes on, and what comes after it can be given up
    b.st().start_terrain_edit(id);
    b.frames(2);
    stroke(&mut b, Vec3::ZERO, Vec3::X);
    b.cmd(Key::S);
    let saved = files(&b);
    assert!(b.st().terrain_edit.is_some() && b.st().terrain_changes().is_none() && saved != was);
    stroke(&mut b, Vec3::ZERO, Vec3::X);
    assert!(b.st().terrain_changes().is_some());
    b.cmd(Key::Z);
    assert!(b.st().terrain_changes().is_none(), "back to what was saved");
    b.cmd(Key::Y);
    b.click("✖ Cancel");
    assert!(files(&b) == saved);
    // playing, or choosing something else, keeps the work
    b.st().start_terrain_edit(id);
    b.frames(2);
    stroke(&mut b, Vec3::ZERO, Vec3::X);
    b.st().start_play();
    assert!(b.st().terrain_edit.is_none() && files(&b) != saved);
    b.st().start_terrain_edit(id);
    assert!(b.st().terrain_edit.is_none(), "not while playing");
    b.st().stop_play();
    let saved = files(&b);
    b.st().start_terrain_edit(id);
    b.frames(2);
    stroke(&mut b, Vec3::ZERO, Vec3::X);
    b.st().selected = None;
    b.frames(2);
    assert!(b.st().terrain_edit.is_none() && files(&b) != saved);
    assert!(b.errors().is_empty(), "{:?}", b.errors());
}

#[test]
fn a_terrain_being_painted_is_recovered_too() {
    let dir = folder("recoverland");
    let painted;
    {
        let mut b = Bot::on(dir.clone(), None);
        let id = a_field(&mut b);
        b.cmd(Key::S);
        b.st().start_terrain_edit(id);
        b.frames(2);
        stroke(&mut b, Vec3::ZERO, Vec3::X * 4.0);
        b.key(Key::Num2);
        b.click("➕ Layer");
        b.click("Snow");
        stroke(&mut b, Vec3::ZERO, Vec3::X * 4.0);
        painted = ground(&mut b);
        b.st().autosave(true);
        b.keep = true;
    }
    let mut b = Bot::on(dir, None);
    assert!(b.sees("the terrain being edited"));
    b.click("Recover");
    b.frames(2);
    let now = ground(&mut b);
    assert!(b.st().terrain_changes().is_some() && now.recipe.layers == painted.recipe.layers && now.paint == painted.paint);
    assert!((now.field.height(2.0, 0.0) - painted.field.height(2.0, 0.0)).abs() < 0.001 && now.field.height(2.0, 0.0) > 0.1);
    assert_eq!(now.recipe.heightmap, "terrain_height.png");
    b.click("✔ Done");
    let text = std::fs::read_to_string(b.dir.join("models/terrain.terrain")).unwrap();
    assert!(text.contains("texture = grass # mine\n") && text.contains("layer = snow\n") && b.errors().is_empty(), "{text}");
}

#[test]
fn a_terrain_changed_by_another_program_is_read_again() {
    let mut b = Bot::new("watchland");
    a_field(&mut b);
    let height = |b: &mut Bot| b.st().assets.model("models/terrain.terrain").unwrap().half.y;
    let wait = |b: &mut Bot| {
        std::thread::sleep(std::time::Duration::from_millis(1050));
        b.frames(2);
    };
    wait(&mut b);
    assert!(height(&mut b) < 0.01);
    image::ImageBuffer::from_fn(65, 65, |x, _| image::Luma([x as u16 * 1000])).save(b.dir.join("models/terrain_height.png")).unwrap();
    wait(&mut b);
    assert!((height(&mut b) - 64.0 / 65.535 * 5.0).abs() < 0.01, "{}", height(&mut b));
    assert!(b.errors().is_empty(), "{:?}", b.errors());
}

/// Goes on until something is as it should be; other threads have their time.
fn until(b: &mut Bot, what: impl Fn(&mut Bot) -> bool) {
    for _ in 0..1500 {
        b.frames(1);
        if what(b) {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(4));
    }
    panic!("it never happened: {:?} {:?}", b.errors(), b.texts);
}

#[test]
fn an_area_is_seen_in_the_editor_and_comes_in_the_game() {
    let mut b = Bot::new("areas");
    b.st().new_scene();
    let models: Vec<String> = b.st().project_files(crate::assets::MODEL_EXTS);
    let model = models.iter().find(|m| m.ends_with(".glb") || m.ends_with(".gltf") || m.ends_with(".obj")).expect("a model in the example").clone();
    // a scene with a model that nothing else shows, saved by itself
    let ground = b.st().scene.find_by_name("Ground").unwrap();
    b.st().scene.remove(ground);
    let id = b.st().scene.add_mesh(crate::scene::Shape::Cube);
    let e = b.st().scene.get_mut(id).unwrap();
    (e.name, e.position) = ("Statue".into(), Vec3::new(100.0, 0.0, 0.0));
    e.mesh.as_mut().unwrap().model = Some(model.clone());
    e.physics = Some(crate::scene::Physics::new(crate::scene::BodyKind::Static, crate::scene::ColliderShape::Mesh));
    b.st().scene_path = "scenes/Far.cryoscene".into();
    b.frames(2);
    b.st().save_scene();
    b.st().new_scene();
    b.st().scene_path = "scenes/World.cryoscene".into();
    b.st().assets.invalidate(&model);
    b.frames(3);

    b.click("+ Create");
    b.click("🗺  Area");
    b.click("scenes/Far.cryoscene");
    let holder = b.st().selected.unwrap();
    assert_eq!(b.st().scene.get(holder).unwrap().area.as_ref().unwrap().scene, "scenes/Far.cryoscene");
    until(&mut b, |b| b.st().area_views.get("scenes/Far.cryoscene").is_some_and(|v| v.size.is_some()));
    b.frames(2);
    assert!(b.sees("4 objects,"), "{:?}", b.texts);
    // it is only seen: the scene has nothing of it, and what is seen of it belongs to the area
    assert!(b.st().scene.find_by_name("Statue").is_none());
    let (at, size) = b.st().area_sphere(holder).unwrap();
    assert!(at.x > 30.0 && size > 40.0, "{at} {size}");
    let ray = b.st().area_views.hit("scenes/Far.cryoscene", Vec3::new(100.0, 0.0, 50.0), Vec3::NEG_Z, 0.0);
    assert!(ray.is_some_and(|t| t > 30.0 && t < 50.0), "{ray:?}");
    b.st().save_scene();

    // far from it the game has nothing of it
    let camera = b.st().scene.main_camera().unwrap();
    b.st().scene.get_mut(camera).unwrap().position = Vec3::new(-300.0, 2.0, 0.0);
    b.st().assets.invalidate(&model);
    b.st().start_play();
    b.frames(3);
    assert!(b.st().scene.find_by_name("Statue").is_none() && b.st().assets.cached_model(&model).is_none());
    // it comes with its model and its collider, and only one camera
    b.st().scene.get_mut(camera).unwrap().position.x = 70.0;
    until(&mut b, |b| b.st().scene.find_by_name("Statue").is_some());
    let statue = b.st().scene.find_by_name("Statue").unwrap();
    assert!(b.st().scene.get(statue).unwrap().physics.as_ref().unwrap().mesh.is_some());
    assert!(b.st().assets.cached_model(&model).is_some());
    assert_eq!(b.st().scene.main_camera(), Some(camera));
    // and goes, with its model
    b.st().scene.get_mut(camera).unwrap().position.x = -300.0;
    b.frames(3);
    assert!(b.st().scene.find_by_name("Statue").is_none() && b.st().assets.cached_model(&model).is_none());
    b.st().stop_play();
    b.frames(2);
    assert!(b.st().scene.find_by_name("Statue").is_none() && b.st().scene.get(holder).is_some());

    // from here to there
    b.st().selected = Some(holder);
    b.st().save_scene();
    b.frames(2);
    b.click("Open this scene");
    b.frames(2);
    assert_eq!(b.st().scene_path, "scenes/Far.cryoscene");
    assert_eq!(b.errors(), Vec::<String>::new());
}

#[test]
fn the_walkable_area_follows_the_editor_and_the_game() {
    let mut b = Bot::new("nav_view");
    b.st().new_scene();
    b.st().selected = None;
    b.frames(2);
    b.st().nav.show = true;
    b.frames(3);
    let count = |b: &mut Bot| b.st().navigation_shown().map_or(0, |n| n.count());
    let empty = count(&mut b);
    assert!(empty > 500, "{empty}");
    // a wall put there is left out, and undone it is floor again
    let id = b.st().scene.add_mesh(crate::scene::Shape::Cube);
    let e = b.st().scene.get_mut(id).unwrap();
    (e.position, e.scale) = (Vec3::new(4.0, 1.0, 4.0), Vec3::new(6.0, 4.0, 2.0));
    e.physics = Some(crate::scene::Physics::new(crate::scene::BodyKind::Static, crate::scene::ColliderShape::Box));
    until(&mut b, |b| count(b) < empty);
    b.st().scene.remove(id);
    until(&mut b, |b| count(b) == empty);
    // other settings, another area
    b.st().scene.navigation.agent_radius = 1.0;
    until(&mut b, |b| count(b) < empty);

    // a link, from the menu, with an end of its own
    b.click("+ Create");
    b.click("↷  Jump link");
    b.frames(2);
    let id = b.st().selected.unwrap();
    let end = b.st().scene.get(id).unwrap().nav_link.as_ref().unwrap().to;
    assert_eq!(b.st().scene.get(end).unwrap().parent, Some(id));
    assert!(b.sees("Both ways") && b.sees("End"), "{:?}", b.texts);
    b.cmd(Key::Z);
    b.frames(2);
    assert!(b.st().scene.get(id).is_none() && b.st().scene.get(end).is_none());

    // in the game it is the game's own, when the game has one
    b.st().start_play();
    b.frames(3);
    assert!(b.st().navigation_shown().is_none());
    let cube = b.st().scene.find_by_name("Cube").unwrap();
    let e = b.st().scene.get_mut(cube).unwrap();
    e.agent = Some(Default::default());
    e.agent.as_mut().unwrap().state.goal = Some(Vec3::new(5.0, 0.0, 5.0));
    b.frames(3);
    assert!(count(&mut b) > 100);
    b.st().stop_play();
    b.frames(2);
    assert!(count(&mut b) > 100);
    assert_eq!(b.errors(), Vec::<String>::new());
}

/// The table of a game in a language that does not exist: each text between « and ».
fn marked(dir: &std::path::Path) -> crate::texts::Texts {
    let mut t = crate::texts::Texts { original: "en".into(), ..Default::default() };
    t.add_language("eo");
    let found: Vec<String> = crate::texts::collect(dir).into_iter().chain(crate::texts::of_the_engine()).map(|f| f.text).collect();
    t.add(found.iter().map(|f| f.as_str()));
    t.rows.iter_mut().for_each(|r| r.to[0] = format!("«{}»", r.text));
    t
}

/// The texts on the screen of a game that were not translated: what is left between the marks
/// (and what they have inside) has letters.
fn not_marked(b: &Bot) -> Vec<String> {
    let names = ["TAA", "MSAA", "English", "eo", "Mouse L", "Mouse R", "Mouse M", "LB", "RB", "LT", "RT", "Start", "Space", "SPACE", "Shift", "SHIFT", "ENTER", "ESCAPE", "Enter", "Esc", "TAB"];
    let mut out: Vec<String> = b.texts.iter().flat_map(|(t, _)| t.lines()).map(|t| t.replace('\u{2009}', "")).filter(|t| {
        let mut deep = 0;
        let rest: String = t.chars().filter(|c| {
            deep += (*c == '«') as i32;
            let keep = deep == 0;
            deep -= (*c == '»') as i32;
            keep
        }).collect();
        // (the keys: "[I]", "D-pad", "A")
        rest.chars().filter(|c| c.is_alphabetic()).count() > 1 && !names.contains(&rest.trim()) && !rest.contains("D-pad") && !rest.contains("OpenGL")
    }).collect();
    out.sort();
    out.dedup();
    out
}

fn played_in_another_language(dir: PathBuf, scene: String) {
    let t = marked(&dir);
    t.save(&dir).unwrap();
    let mut b = Bot::on(dir, Some(project::GameConfig { title: "Game".into(), scene }));
    b.st().set_game_language("eo");
    b.frames(2);
    let look = |b: &mut Bot, what: &str| {
        b.frames(3);
        assert_eq!(not_marked(b), Vec::<String>::new(), "{what}");
    };
    look(&mut b, "main menu");
    for screen in ["options", "credits", "pause", "inventory", "talents"] {
        let ok = b.st().open_menu(screen);
        assert!(ok || ["inventory", "talents"].contains(&screen));
        look(&mut b, screen);
        b.st().close_menus();
        b.st().rpg_page = None;
    }
    for i in 0..b.st().menus.screens.len() {
        let id = b.st().menus.screens[i].id.clone();
        b.st().open_menu(&id);
        look(&mut b, &id);
    }
    b.st().close_menus();
    b.st().show_controls = true;
    b.st().open_menu("pause");
    look(&mut b, "controls");
    b.st().show_controls = false;
    let quit = b.st().menus.pause.iter().find(|p| p.confirm).cloned();
    if let Some(q) = quit {
        let ctx = b.ctx.clone();
        b.st().menu_action(&q, &ctx);
        look(&mut b, "are you sure");
        b.st().menu_confirm = None;
    }
    b.st().close_menus();
    for _ in 0..40 {
        b.frames(4);
        assert_eq!(not_marked(&b), Vec::<String>::new(), "playing");
    }
    // (the tests have no graphics card)
    let mut new = b.st().texts.now.take_new();
    new.retain(|t| t != "Renderer unavailable");
    assert_eq!(new, Vec::<String>::new());
    assert_eq!(b.errors(), Vec::<String>::new());
}

#[test]
fn every_text_of_a_game_can_be_translated() {
    let dir = folder("eo");
    let scene = project::ensure_project(&dir).unwrap();
    played_in_another_language(dir, scene);
}

#[test]
fn every_text_of_ashen_keep_can_be_translated() {
    let dir = folder("eo_ashen");
    crate::ashen::create(&dir).unwrap();
    let scene = project::list_files(&dir, project::SCENE_EXT).remove(0);
    played_in_another_language(dir, scene);
}

#[test]
fn every_text_of_the_outpost_can_be_translated() {
    let dir = folder("eo_outpost");
    crate::outpost::create(&dir).unwrap();
    let scene = project::list_files(&dir, project::SCENE_EXT).remove(0);
    played_in_another_language(dir, scene);
}

#[test]
fn a_game_is_translated_in_the_editor_and_its_player_chooses_the_language() {
    let dir = folder("languages");
    project::ensure_project(&dir).unwrap();
    std::fs::remove_file(dir.join("texts.csv")).unwrap();
    let mut b = Bot::on(dir.clone(), None);
    std::fs::write(dir.join("scripts/Talk.cryo"), "script Talk {\n  on start() {\n    log(\"in \" + language.current + \" of \" + len(language.list()))\n    hud(\"Find the lost key\\nKeys: \" + 3)\n    log(translate(\"Keys: {1}\", 5))\n  }\n  on language_changed(code: text) { log(\"now \" + code) }\n  on update(dt: num) { if input.pressed(\"l\") { language.set(\"en\") }\n  if input.pressed(\"m\") { language.set(\"xx\") } }\n}\n").unwrap();
    // (alone on the screen)
    b.st().scene.entities.iter_mut().for_each(|e| e.script = None);
    b.st().scene.animations.clear();
    let id = b.st().scene.add_empty("Talker");
    b.st().scene.get_mut(id).unwrap().script = Some(crate::scene::ScriptRef { path: "scripts/Talk.cryo".into(), props: Default::default() });
    b.st().texts.open = true;
    b.frames(3);
    assert!(b.sees("This game is in one language") && !dir.join("texts.csv").exists(), "looking changes nothing");
    b.click("➕ Language");
    b.click("Português");
    b.frames(3);
    let table = |b: &Bot| crate::texts::Texts::load(&b.dir);
    let t = table(&b);
    assert_eq!((t.original.as_str(), &t.languages[..]), ("en", &["pt".to_string()][..]));
    let row = |t: &crate::texts::Texts, text: &str| t.rows.iter().find(|r| r.text == text).unwrap_or_else(|| panic!("{text}: {t:?}")).to[0].clone();
    assert_eq!((row(&t, "New game"), row(&t, "Keys: {1}")), ("Novo jogo".to_string(), String::new()), "the usual words come translated");
    // what is typed in the window is written
    b.st().texts.table.rows.iter_mut().find(|r| r.text == "Keys: {1}").unwrap().to[0] = "Chaves: {1}".into();
    b.frames(2);
    assert_eq!(b.errors(), Vec::<String>::new());
    // (the frame before the change is the one compared: the file has what the table has)
    let mut now = table(&b);
    now.rows.iter_mut().find(|r| r.text == "Keys: {1}").unwrap().to[0] = "Chaves: {1}".into();
    now.rows.iter_mut().find(|r| r.text == "Find the lost key").unwrap().to[0] = "Ache a chave perdida".into();
    // as a spreadsheet writes it, while the editor is open
    std::thread::sleep(std::time::Duration::from_millis(20));
    now.save(&dir).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(1010));
    b.frames(2);
    assert_eq!(row(&b.st().texts.table, "Find the lost key"), "Ache a chave perdida");
    // here it is played as it was written, until another language is chosen
    b.st().texts.open = false;
    b.st().start_play();
    b.frames(3);
    assert!(b.sees("Find the lost key"), "{:?}", b.texts);
    assert_eq!(b.st().texts.now.code, "en");
    b.st().open_menu("options");
    b.frames(3);
    assert!(b.sees("Language") && b.sees("Graphics"));
    b.click("Português");
    b.frames(2);
    assert!(b.sees("Idioma") && b.sees("Gráficos") && b.sees("Voltar"), "{:?}", b.texts);
    assert!(b.sees("Hierarchy") || b.sees("File"), "the editor stays in its own");
    b.st().close_menus();
    b.frames(3);
    assert!(b.sees("Ache a chave perdida\nChaves: 3"), "{:?}", b.texts);
    let logs = |b: &mut Bot| b.st().logs.iter().filter_map(|l| l.text.strip_prefix("[Talk] ").map(String::from)).collect::<Vec<_>>();
    assert_eq!(logs(&mut b), ["in en of 2", "Keys: 5", "now pt"]);
    // it is kept, also for the next time
    b.st().stop_play();
    b.st().start_play();
    b.frames(3);
    assert_eq!(logs(&mut b)[3..], ["in pt of 2", "Chaves: 5"]);
    // and a script can ask for it
    b.key(Key::L);
    b.frames(3);
    assert!(b.sees("Find the lost key"), "{:?}", b.texts);
    assert_eq!(b.st().texts.now.code, "en");
    assert_eq!(b.errors(), Vec::<String>::new());
    b.key(Key::M);
    assert!(b.errors()[0].contains("the game is not in the language `xx`; it is in: en, pt"), "{:?}", b.errors());
}

#[test]
fn an_exported_game_speaks_the_language_it_was_written_in() {
    let dir = folder("own_language");
    let scene = project::ensure_project(&dir).unwrap();
    std::fs::write(dir.join("texts.csv"), "pt\r\n").unwrap();
    let mut b = Bot::on(dir, Some(project::GameConfig { title: "Game".into(), scene }));
    b.st().open_menu("options");
    b.frames(3);
    assert!(b.sees("Gráficos") && !b.sees("Idioma"), "{:?}", b.texts);
}

/// In the window of an exported game the menus are not in a tab of the editor: they answer to the
/// mouse all the same.
#[test]
fn the_menus_of_an_exported_game_answer_to_the_mouse() {
    let dir = folder("mouse_menus");
    crate::ashen::create(&dir).unwrap();
    let scene = project::ensure_project(&dir).unwrap();
    let mut b = Bot::on(dir, Some(project::GameConfig { title: "Game".into(), scene }));
    let screen = |b: &mut Bot| b.st().menu_screen.clone();
    use crate::menus::Screen;
    assert_eq!(screen(&mut b), Some(Screen::Main));
    b.click("OPTIONS");
    assert_eq!(screen(&mut b), Some(Screen::Options));
    b.click("High");
    assert_eq!(b.st().settings.graphics, "high");
    b.click("BACK");
    b.click("BEGIN");
    until(&mut b, |b| b.st().menu_screen.is_none() && b.st().loading.is_none() && !b.st().play.as_ref().unwrap().paused);
    b.key(Key::Escape);
    assert_eq!(screen(&mut b), Some(Screen::Pause));
    b.click("RESUME");
    assert_eq!(screen(&mut b), None);
    // the pages of the character too
    b.st().open_menu("talents");
    b.frames(3);
    assert!(b.st().rpg_page.is_some());
    b.click("Inventory  [I]");
    assert_eq!(b.st().rpg_page, Some(crate::rpg::Page::Inventory));
}

/// The examples come in Portuguese too: a text that is new, gone or without translation shows here.
#[test]
fn the_examples_are_translated() {
    for (name, make) in [("frostpeak", 0), ("ashen", 1), ("outpost", 2)] {
        let dir = folder(&format!("translated_{name}"));
        match make {
            0 => project::ensure_project(&dir).map(|_| ()).unwrap(),
            1 => crate::ashen::create(&dir).map(|_| ()).unwrap(),
            _ => crate::outpost::create(&dir).map(|_| ()).unwrap(),
        }
        let t = crate::texts::Texts::load(&dir);
        assert_eq!((t.original.as_str(), &t.languages[..], t.done(0)), ("en", &["pt".to_string()][..], t.rows.len()), "{name}");
        let found: Vec<String> = crate::texts::collect(&dir).into_iter().map(|f| f.text).collect();
        let missing: Vec<&String> = found.iter().filter(|f| !t.rows.iter().any(|r| r.text == **f)).collect();
        let gone: Vec<&String> = t.rows.iter().map(|r| &r.text).filter(|r| !found.contains(r)).collect();
        assert!(missing.is_empty() && gone.is_empty(), "{name}: not in the table {missing:#?}, not in the game {gone:#?}");
        // the same numbered parts on both sides
        let parts = |t: &str| (1..9).filter(|n| t.contains(&format!("{{{n}}}"))).collect::<Vec<_>>();
        t.rows.iter().for_each(|r| assert_eq!(parts(&r.text), parts(&r.to[0]), "{}", r.text));
        std::fs::remove_dir_all(&dir).ok();
    }
}

/// What a JSON file had and another one does not have the same: where, and both values. (What is
/// absent now has to be nothing, no, or zero: those are not written.)
fn lost(then: &serde_json::Value, now: Option<&serde_json::Value>, at: &str, out: &mut Vec<String>) {
    use serde_json::Value::*;
    match (then, now) {
        (Object(a), Some(Object(b))) => a.iter().for_each(|(k, v)| lost(v, b.get(k), &format!("{at}.{k}"), out)),
        (Array(a), Some(Array(b))) if a.len() == b.len() => a.iter().zip(b).enumerate().for_each(|(i, (v, w))| lost(v, Some(w), &format!("{at}[{i}]"), out)),
        (Number(a), Some(Number(b))) if (a.as_f64().unwrap() - b.as_f64().unwrap()).abs() < 1e-5 => {}
        (then, Some(now)) if then == now => {}
        (Null | Bool(false), None) => {}
        (Number(n), None) if n.as_f64() == Some(0.0) => {}
        (String(s), None) if s.is_empty() => {}
        (Array(a), None) if a.is_empty() => {}
        (Object(o), None) if o.is_empty() => {}
        (then, now) => out.push(format!("{at}: {then} is now {}", now.map(|n| n.to_string()).unwrap_or("not there".into()))),
    }
}

/// The examples as old versions made them: they open with everything they had, and play.
#[test]
fn projects_of_old_versions_open_and_play() {
    let mut seen = 0;
    for old in std::fs::read_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/old")).unwrap().flatten().map(|f| f.path()) {
        let name = old.file_name().unwrap().to_string_lossy().to_string();
        let dir = folder(&format!("old_{name}"));
        // models, textures and sounds come from the example of now
        match name.rsplit_once('-').unwrap().1 {
            "ashen" => crate::ashen::create(&dir).map(|_| ()).unwrap(),
            "outpost" => crate::outpost::create(&dir).map(|_| ()).unwrap(),
            _ => project::ensure_project(&dir).map(|_| ()).unwrap(),
        }
        for f in std::fs::read_dir(&dir).unwrap().flatten().map(|f| f.path()) {
            let what = f.file_name().unwrap().to_string_lossy().to_string();
            if what == "scripts" || what == "scenes" {
                std::fs::remove_dir_all(&f).unwrap();
            } else if f.is_file() {
                std::fs::remove_file(&f).unwrap();
            }
        }
        let files = files_under(&old);
        for f in &files {
            let to = dir.join(f);
            std::fs::create_dir_all(to.parent().unwrap()).unwrap();
            std::fs::copy(old.join(f), to).unwrap();
        }
        let json = |text: String| serde_json::from_str::<serde_json::Value>(&text).unwrap();
        for f in &files {
            let text = std::fs::read_to_string(old.join(f)).unwrap();
            let now = match f.to_string_lossy().replace('\\', "/").as_str() {
                scene if scene.ends_with(project::SCENE_EXT) => crate::scene::Scene::from_json(&text).unwrap_or_else(|e| panic!("{name}/{scene}: {e}")).to_json(),
                "menus.json" => crate::format::write(&crate::menus::Menus::load(&dir), crate::format::MENUS).unwrap(),
                "hud.json" => crate::format::write(&crate::hud::Hud::load(&dir), crate::format::HUD).unwrap(),
                "rpg.json" => crate::format::write(&crate::rpg::Rpg::load(&dir), crate::format::RPG).unwrap(),
                _ => continue,
            };
            let mut gone = vec![];
            lost(&json(text), Some(&json(now)), "", &mut gone);
            // (shadows reach farther on purpose since 0.28: see format.rs)
            gone.retain(|l| !l.starts_with(".version") && !l.contains("shadow_distance: 26"));
            assert!(gone.is_empty(), "{name}/{}: {gone:#?}", f.display());
        }
        let mut b = Bot::on(dir.clone(), None);
        b.st().start_play();
        b.frames(20);
        for key in [Key::W, Key::Space, Key::Enter, Key::F, Key::E] {
            b.key(key);
            b.frames(15);
        }
        assert!(b.st().playing(), "{name}");
        assert_eq!(b.errors(), Vec::<String>::new(), "{name}");
        drop(b);
        std::fs::remove_dir_all(&dir).ok();
        seen += 1;
    }
    assert!(seen >= 4, "{seen}");
}

/// The editor tells about a new version, shows what is in it and forgets it when told to.
#[test]
fn a_new_version_is_told_about() {
    let mut b = Bot::new("updates");
    b.frames(3);
    assert!(!b.sees("99.0.0"));
    b.st().updates.found = Some(Ok(Some(crate::updates::Release { version: "99.0.0".into(), page: "https://github.com/Victor-477/Cryo-Gen/releases/tag/v99.0.0".into(), notes: "## New in 99.0.0\n- **Everything** is new".into() })));
    b.frames(2);
    b.click("\u{2b06} 99.0.0");
    b.frames(2);
    assert!(b.sees("Cryo Engine 99.0.0 is out") && b.sees("Everything is new"));
    b.click("Skip this version");
    b.frames(2);
    assert!(!b.sees("99.0.0"));
    // whoever asks still sees it
    b.click("Help");
    b.click("Look for updates…");
    b.frames(2);
    assert!(b.sees("Looking for a new version…") || b.sees("could not be read"));
    until(&mut b, |b| b.sees("could not be read")); // (the tests have no network)
    let daily = b.st().settings.updates;
    b.click("Look for new versions once a day");
    assert_eq!((daily, b.st().settings.updates), (None, Some(false)));
    // a game never looks
    assert!(!b.st().updates.looking());
}

/// Every file inside of a folder, by its way from it.
fn files_under(dir: &Path) -> Vec<PathBuf> {
    let mut out = vec![];
    for f in std::fs::read_dir(dir).unwrap().flatten().map(|f| f.path()) {
        let name = PathBuf::from(f.file_name().unwrap());
        if f.is_dir() {
            out.extend(files_under(&f).into_iter().map(|p| name.join(p)));
        } else {
            out.push(name);
        }
    }
    out.sort();
    out
}
