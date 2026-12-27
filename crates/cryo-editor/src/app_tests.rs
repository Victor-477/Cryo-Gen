//! The whole editor driven without a window: frames run on a plain egui context, clicks go to
//! the widgets by the text they show. (Only the 3D picture needs a graphics card.)

use super::*;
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
        let mut b = Bot { ctx, app, time: 0.0, mods: Modifiers::NONE, texts: vec![], cut: vec![], size: egui::vec2(1500.0, 950.0), commands: vec![], dir, keep: false };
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
            events: std::iter::once(Event::ModifiersChanged(self.mods)).chain(events).collect(),
            ..Default::default()
        };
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
    b.st().open_script("scripts/Player.cryo");
    b.st().editor.text.push_str("\n# mine");
    b.st().ask(Pending::Script("scripts/Player.cryo".into()));
    assert!(b.st().editor.text.ends_with("# mine"), "opening it again keeps the changes");
    b.st().ask(Pending::Script("scripts/Coin.cryo".into()));
    b.frames(2);
    b.click("Save");
    assert_eq!(b.st().editor.path.as_deref(), Some("scripts/Coin.cryo"));
    assert!(std::fs::read_to_string(b.dir.join("scripts/Player.cryo")).unwrap().ends_with("# mine"));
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
    st.show_nav = true;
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

/// A user who clicks, drags and types at random: nothing may crash the editor.
/// `CRYO_MONKEY=steps` and `CRYO_SEED=n` try other walks.
fn monkey(mut b: Bot, seed: u64) {
    let var = |n: &str| std::env::var(n).ok().and_then(|v| v.parse::<u64>().ok());
    let steps = var("CRYO_MONKEY").unwrap_or(250);
    let mut state = seed.wrapping_add(var("CRYO_SEED").unwrap_or(0) * 1000).wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    let mut rnd = move |n: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state >> 11) as usize % n
    };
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
