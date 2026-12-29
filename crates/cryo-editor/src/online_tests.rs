//! Two copies of the engine playing together, through the real network of this computer.

use super::*;
use crate::app::App;
use crate::project::GameConfig;
use crate::settings::Settings;
use std::path::PathBuf;
use std::time::Duration;

/// A program with a project open, without a window.
struct Side {
    ctx: egui::Context,
    app: App,
    time: f64,
    texts: Vec<String>,
    /// Where each text is.
    places: Vec<egui::Pos2>,
}

fn texts_of(shape: &egui::Shape, out: &mut Vec<(String, egui::Pos2)>) {
    match shape {
        egui::Shape::Text(t) => out.push((t.galley.text().to_string(), t.visual_bounding_rect().center())),
        egui::Shape::Vec(list) => list.iter().for_each(|s| texts_of(s, out)),
        _ => {}
    }
}

impl Side {
    fn new(dir: &std::path::Path) -> Side {
        let ctx = egui::Context::default();
        let settings = Settings { tour_seen: true, ..Default::default() };
        let app = App::with_context(&ctx, None, dir.to_path_buf(), false, Some(GameConfig { title: "Game".into(), scene: crate::project::ensure_project(dir).unwrap() }), settings);
        Side { ctx, app, time: 0.0, texts: vec![], places: vec![] }
    }

    fn frame(&mut self, events: Vec<egui::Event>) {
        self.time += 1.0 / 60.0;
        let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 700.0))), time: Some(self.time), events, ..Default::default() };
        self.app.last_frame = Instant::now() - Duration::from_secs(1);
        let app = &mut self.app;
        let mut out = self.ctx.run_ui(input, |ui| app.run_frame(ui));
        out.textures_delta.clear();
        let mut texts = vec![];
        out.shapes.iter().for_each(|s| texts_of(&s.shape, &mut texts));
        (self.texts, self.places) = texts.into_iter().unzip();
    }

    fn click(&mut self, pos: egui::Pos2) {
        let button = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
        for event in [egui::Event::PointerMoved(pos), button(true), button(false)] {
            self.frame(vec![event]);
        }
    }

    fn key(&mut self, key: egui::Key, pressed: bool) {
        self.frame(vec![egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::NONE }]);
    }

    fn sees(&self, part: &str) -> bool {
        self.texts.iter().any(|t| t.contains(part))
    }

    fn at(&self, name: &str) -> Vec3 {
        let scene = &self.app.st.scene;
        scene.find_by_name(name).and_then(|id| scene.get(id)).map_or(Vec3::NAN, |e| e.position)
    }

    fn play(&self) -> &Play {
        self.app.st.play.as_ref().unwrap()
    }

    fn errors(&self) -> Vec<String> {
        self.app.st.logs.iter().filter(|l| l.level != LogLevel::Info && !l.text.contains("OpenGL") && !l.text.starts_with("audio output")).map(|l| l.text.clone()).collect()
    }
}

/// Both go on, a frame each, until something is so.
#[track_caller]
fn until(host: &mut Side, guest: &mut Side, what: impl Fn(&Side, &Side) -> bool) {
    let start = Instant::now();
    while start.elapsed().as_secs() < 10 {
        host.frame(vec![]);
        guest.frame(vec![]);
        if what(host, guest) {
            return;
        }
        std::thread::sleep(Duration::from_millis(3));
    }
    panic!("it never happened: {:?} {:?} / {:?} {:?}", host.texts, host.errors(), guest.texts, guest.errors());
}

const WALKER: &str = r#"script Walker {
    prop player = 1
    var steps = 0
    on update(dt) {
        let mine = input.player(player)
        self.position += vec3(mine.axis("horizontal"), 0, 0) * dt * 3
        if mine.pressed("space") {
            steps += 1
            self.color = vec3(1, 0, steps / 10)
            hud(f"player {player} jumped {steps}")
            fx.burst(self.position, "sparks", 5)
            audio.play("sounds/beep.wav", {volume: 0.5, pitch: 2})
            audio.music("sounds/beep.wav", 0.2)
            banner("Hop: again!", 3)
            let twin = scene.spawn_prefab("prefabs/Twin.cryoprefab", vec3(steps, 5, 0))
            twin.name = f"Twin {steps}"
        }
        if mine.pressed("e") { scene.load("scenes/other.cryoscene") }
        if mine.pressed("r") { scene.find("Cube").destroy() }
    }
}"#;

/// A small game with two players, and another scene.
fn a_game(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("cryo_net_{name}_{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    for folder in ["scenes", "scripts", "prefabs", "sounds"] {
        std::fs::create_dir_all(dir.join(folder)).unwrap();
    }
    std::fs::write(dir.join("scripts/Walker.cryo"), WALKER).unwrap();
    std::fs::write(dir.join("sounds/beep.wav"), crate::audio::synth_wav(0.1, |t| (t * 2000.0).sin() * 0.1)).unwrap();
    let mut scene = Scene::default_scene();
    scene.entities.retain(|e| e.camera.is_none());
    let twin = scene.add_mesh(crate::scene::Shape::Sphere);
    std::fs::write(dir.join("prefabs/Twin.cryoprefab"), scene.prefab_json(twin).unwrap()).unwrap();
    scene.entities.retain(|e| e.id != twin);
    for n in 1..=2 {
        let id = scene.add_mesh(crate::scene::Shape::Capsule);
        let e = scene.get_mut(id).unwrap();
        (e.name, e.position) = (format!("P{n}"), Vec3::new(0.0, 1.0, n as f32 * 3.0));
        let props = [("player".to_string(), crate::scene::PropValue::Num(n as f64))].into();
        e.script = Some(crate::scene::ScriptRef { path: "scripts/Walker.cryo".into(), props });
        let camera = scene.add_camera();
        let e = scene.get_mut(camera).unwrap();
        (e.name, e.parent, e.position) = (format!("Eye {n}"), Some(id), Vec3::new(0.0, 1.0, 4.0));
        e.camera.as_mut().unwrap().player = n;
    }
    std::fs::write(dir.join("scenes/main.cryoscene"), scene.to_json()).unwrap();
    scene.entities[0].name = "Only here".into();
    std::fs::write(dir.join("scenes/other.cryoscene"), scene.to_json()).unwrap();
    dir.canonicalize().unwrap()
}

fn together(dir: &std::path::Path) -> (Side, Side) {
    let (mut host, mut guest) = together_in(dir);
    assert!(guest.app.st.scene.find_by_name("P2").is_some());
    until(&mut host, &mut guest, |_, g| g.play().rt.time > 0.1);
    (host, guest)
}

fn together_in(dir: &std::path::Path) -> (Side, Side) {
    let mut host = Side::new(dir);
    host.app.st.host_game(0);
    let Some(Online::Host(h)) = &host.app.st.online else { panic!("{:?}", host.errors()) };
    let port = h.door.port;
    let mut guest = Side::new(dir);
    guest.app.st.join_game(&format!("127.0.0.1:{port}"));
    // the host is still in the main menu: the guest already sees the place
    until(&mut host, &mut guest, |_, g| g.sees("The host paused the game"));
    host.app.st.close_menus();
    until(&mut host, &mut guest, |_, g| g.app.st.play.as_ref().is_some_and(|p| p.rt.time > 0.1));
    (host, guest)
}

/// What is different in the two sides, but for what is on its way.
fn differences(host: &Side, guest: &Side) -> Vec<String> {
    let (h, g) = (&host.app.st.scene, &guest.app.st.scene);
    let mut out = vec![];
    let ids = |s: &Scene| s.entities.iter().map(|e| e.id).collect::<std::collections::BTreeSet<_>>();
    ids(h).symmetric_difference(&ids(g)).for_each(|id| out.push(format!("only one has {id}")));
    for (a, b) in h.entities.iter().filter_map(|a| Some((a, g.get(a.id)?))) {
        if moved(&place_of(a), &place_of(b)) {
            out.push(format!("{} is at {:?}, not {:?}", a.name, place_of(b), place_of(a)));
        }
        if !same_face(&face(a), b) {
            out.push(format!("{} looks different: {b:?} not {a:?}", a.name));
        }
        let motion = |e: &Entity, rt: &Runtime| e.mesh.as_ref().and_then(|m| Motion::of(m, rt.time)).unwrap_or_default();
        let (x, y) = (motion(a, &host.play().rt), motion(b, &guest.play().rt));
        if !x.goes_like(&y) {
            out.push(format!("{} moves differently: {y:?} not {x:?}", a.name));
        }
    }
    out
}

/// The game stops, and what was on its way arrives: then both must show the same.
fn compare(host: &mut Side, guest: &mut Side) {
    host.app.st.play.as_mut().unwrap().paused = true;
    let time = host.play().rt.time;
    until(host, guest, |_, g| g.play().rt.time == time);
    for _ in 0..30 {
        host.frame(vec![]);
        guest.frame(vec![]);
        std::thread::sleep(Duration::from_millis(5));
    }
    let different = differences(host, guest);
    assert!(different.is_empty(), "{} differences: {:#?}", different.len(), &different[..different.len().min(5)]);
    host.app.st.play.as_mut().unwrap().paused = false;
}

#[test]
fn a_guest_plays_in_the_game_of_the_host() {
    let dir = a_game("two");
    let (mut host, mut guest) = together(&dir);
    assert!(host.sees("2") && host.texts.iter().any(|t| t.contains("came in")), "{:?}", host.texts);
    // each one sees by the camera of their player, on the whole screen
    let view = |s: &Side| s.app.st.scene.views_for(s.play().rt.active_camera, s.play().rt.seat);
    for (side, eye) in [(&host, "Eye 1"), (&guest, "Eye 2")] {
        assert_eq!(view(side).iter().map(|v| (v.camera, v.area)).collect::<Vec<_>>(), [(side.app.st.scene.find_by_name(eye).unwrap(), [0.0, 0.0, 1.0, 1.0])]);
    }
    // who runs the scripts is the host: the keys of the guest move the second player, in both
    guest.key(egui::Key::D, true);
    until(&mut host, &mut guest, |h, g| h.at("P2").x > 0.5 && g.at("P2").x > 0.5);
    guest.key(egui::Key::D, false);
    host.key(egui::Key::D, true);
    until(&mut host, &mut guest, |h, g| h.at("P1").x > 0.5 && g.at("P1").x > 0.5);
    host.key(egui::Key::D, false);
    until(&mut host, &mut guest, |h, g| h.at("P1").distance(g.at("P1")) < 0.001 && h.at("P2").distance(g.at("P2")) < 0.001);
    // what the scripts do is seen: colours, new objects, texts and particles; and heard
    let quiet = guest.play().rt.audio.played;
    guest.key(egui::Key::Space, true);
    guest.key(egui::Key::Space, false);
    until(&mut host, &mut guest, |_, g| g.play().rt.hud == "player 2 jumped 1" && !g.play().rt.fx.list.is_empty());
    let color = |s: &Side, name: &str| s.app.st.scene.get(s.app.st.scene.find_by_name(name).unwrap()).unwrap().mesh.as_ref().unwrap().color;
    assert_eq!((host.errors(), guest.errors()), (vec![], vec![]));
    assert_eq!(color(&guest, "P2"), [1.0, 0.0, 0.1]);
    assert_eq!(guest.at("Twin 1"), Vec3::new(1.0, 5.0, 0.0));
    assert!(guest.sees("Hop: again!") && host.sees("Hop: again!"));
    assert_eq!((guest.play().rt.audio.played, guest.play().rt.audio.tune.clone()), (quiet + 2, Some(("sounds/beep.wav".into(), 0.2))));
    // and what is gone is gone
    guest.key(egui::Key::R, true);
    guest.key(egui::Key::R, false);
    until(&mut host, &mut guest, |_, g| g.app.st.scene.find_by_name("Cube").is_none());
    // the other scene
    guest.key(egui::Key::E, true);
    guest.key(egui::Key::E, false);
    until(&mut host, &mut guest, |h, g| [h, g].iter().all(|s| s.app.st.scene.find_by_name("Only here").is_some()));
    until(&mut host, &mut guest, |_, g| g.play().rt.time > 0.1);
    compare(&mut host, &mut guest);
    assert_eq!((host.errors(), guest.errors()), (vec![], vec![]));
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn the_guests_of_a_game_come_and_go() {
    let dir = a_game("doors");
    let (mut host, mut guest) = together(&dir);
    let port = |s: &Side| match &s.app.st.online {
        Some(Online::Host(h)) => h.door.port,
        _ => panic!(),
    };
    let address = format!("127.0.0.1:{}", port(&host));
    let join = |dir: &std::path::Path| {
        let mut side = Side::new(dir);
        side.app.st.join_game(&address);
        side
    };
    // two more, and there is no place for the next one
    let mut others = [join(&dir), join(&dir)];
    for other in &mut others {
        until(&mut host, other, |_, g| g.app.st.play.as_ref().is_some_and(|p| p.rt.time > 0.1));
    }
    let mut fifth = join(&dir);
    until(&mut host, &mut fifth, |_, g| g.sees("There is no place left in this game"));
    // one leaves, and the place is taken at the second try
    drop(others);
    until(&mut host, &mut guest, |h, _| h.sees("left"));
    if let Some(Online::Guest(g)) = &mut fifth.app.st.online {
        **g = Guest::new(&address);
    }
    until(&mut host, &mut fifth, |_, g| g.app.st.play.as_ref().is_some_and(|p| p.rt.time > 0.1));
    // a copy of the game with something else in it cannot be followed
    let other = a_game("changed");
    let scene = std::fs::read_to_string(other.join("scenes/main.cryoscene")).unwrap();
    std::fs::write(other.join("scenes/main.cryoscene"), scene.replace("\"P1\"", "\"Somebody\"")).unwrap();
    let mut stranger = join(&other);
    until(&mut host, &mut stranger, |_, g| g.sees("This copy of the game is not the same as the host's"));
    // the menus of a guest are their own: the game goes on, and what is of the host stays with the host
    guest.key(egui::Key::Escape, true);
    guest.key(egui::Key::Escape, false);
    until(&mut host, &mut guest, |_, g| g.sees("Resume"));
    assert!(!host.play().paused && guest.app.st.only_for_the_host("restart") && !guest.app.st.only_for_the_host("resume"));
    assert!(!host.app.st.only_for_the_host("restart"));
    // without the host there is no game
    drop(host);
    let start = Instant::now();
    while !guest.sees("The host left") {
        guest.frame(vec![]);
        std::thread::sleep(Duration::from_millis(3));
        assert!(start.elapsed().as_secs() < 10, "{:?}", guest.texts);
    }
    assert!(guest.app.st.play.is_none());
    guest.click(egui::pos2(20.0, 20.0));
    guest.click(egui::pos2(500.0, 600.0));
    let button = guest.texts.iter().position(|t| t == "Try again").unwrap();
    guest.click(guest.places[button]);
    guest.frame(vec![]);
    assert!(guest.sees("Looking for"), "{:?}", guest.texts);
    std::fs::remove_dir_all(dir).ok();
    std::fs::remove_dir_all(other).ok();
}

/// The games that come with the engine, with somebody watching: everything that they do arrives.
fn watched(name: &str, make: impl Fn(&std::path::Path), keys: &[egui::Key]) {
    let dir = a_game(name);
    std::fs::remove_dir_all(&dir).unwrap();
    make(&dir);
    let (mut host, mut guest) = together_in(&dir);
    for round in 0..6 {
        for key in keys {
            host.key(*key, round % 2 == 0);
            for _ in 0..30 {
                host.frame(vec![]);
                guest.frame(vec![]);
            }
        }
        compare(&mut host, &mut guest);
    }
    assert!(host.play().rt.time > 5.0, "{}", host.play().rt.time);
    if let (Some(Online::Host(h)), Ok(_)) = (&host.app.st.online, std::env::var("CRYO_MEASURE")) {
        let frames = h.told.max(1) as f64;
        println!("MEASURE {name}: {} objects, {:.0} bytes a frame, {:.0} KB/s at 60 a second, {:.3} ms of work", host.app.st.scene.entities.len(), h.sent as f64 / frames, h.sent as f64 / frames * 60.0 / 1024.0, h.work.as_secs_f64() * 1000.0 / frames);
    }
    assert_eq!((host.errors(), guest.errors()), (vec![], vec![]));
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn ashen_keep_is_watched_by_somebody_else() {
    watched("ashen", |dir| crate::ashen::create(dir).map(|_| ()).unwrap(), &[egui::Key::W, egui::Key::J, egui::Key::D, egui::Key::Space]);
}

#[test]
fn the_outpost_is_watched_by_somebody_else() {
    watched("outpost", |dir| crate::outpost::create(dir).map(|_| ()).unwrap(), &[egui::Key::W, egui::Key::F, egui::Key::A, egui::Key::Space]);
}

/// Every object of the examples is understood by who gets it, and looks the same to them.
#[test]
fn a_face_is_the_same_after_the_trip() {
    let dir = a_game("faces");
    std::fs::remove_dir_all(&dir).unwrap();
    crate::ashen::create(&dir.join("a")).unwrap();
    crate::outpost::create(&dir.join("o")).unwrap();
    let mut seen = 0;
    for project in ["a", "o"] {
        for file in std::fs::read_dir(dir.join(project).join("scenes")).unwrap() {
            let scene = Scene::from_json(&std::fs::read_to_string(file.unwrap().path()).unwrap()).unwrap();
            for e in &scene.entities {
                let there: Entity = read(serde_json::to_value(face(e)).unwrap()).unwrap_or_else(|| panic!("{e:?}"));
                assert!(same_face(e, &there), "{e:?}\n{there:?}");
                seen += 1;
            }
        }
    }
    assert!(seen > 300, "{seen}");
    // files are of the project, and nothing else
    for bad in ["/etc/passwd", "../secret.png", "a/../../b.png", "C:\\x.png", "\\\\server\\x.png", "sounds\\..\\..\\x.wav"] {
        assert!(!inside(bad), "{bad}");
        let mut e = Scene::default_scene().entities.pop().unwrap();
        e.mesh = Some(crate::scene::MeshRenderer { texture: Some(bad.into()), ..crate::scene::MeshRenderer::primitive(crate::scene::Shape::Cube) });
        assert!(read::<Entity>(serde_json::to_value(face(&e)).unwrap()).is_none());
        e.mesh = None;
        e.name = bad.into();
        assert!(read::<Entity>(serde_json::to_value(face(&e)).unwrap()).is_some());
    }
    assert!(inside("models/hero.glb") && inside("sounds/two..dots.wav") && inside(""));
    std::fs::remove_dir_all(dir).ok();
}

/// What a network does to the time of a guest: frames come late, by some amount and never the same.
#[test]
fn time_goes_evenly_whatever_the_network_does() {
    // (late by at least, and by up to, in milliseconds; and how far from now it may be shown)
    for (least, most, far) in [(0.0, 0.0, 25.0), (1.0, 4.0, 30.0), (40.0, 60.0, 90.0), (20.0, 120.0, 160.0)] {
        let mut clock = Clock::new();
        let mut random = 7u32;
        let mut arrivals: Vec<(f64, f64)> = vec![];
        let mut last = 0.0f64;
        for i in 0..1200 {
            random = random.wrapping_mul(1664525).wrapping_add(1013904223);
            let host = i as f64 / 60.0;
            // (one never overtakes another)
            last = last.max(host + (least + (most - least) * (random >> 8) as f64 / (1 << 24) as f64) / 1000.0);
            arrivals.push((last, host));
        }
        // our clock is seven seconds behind theirs
        let (mut next, mut before, mut missing, mut slowest, mut fastest) = (0, 0.0, 0, f64::MAX, 0.0f64);
        for i in 0..1100 {
            let here = i as f64 / 60.0;
            while arrivals[next].0 <= here {
                clock.heard(arrivals[next].1 + 7.0, arrivals[next].0);
                next += 1;
            }
            let now = clock.show(here) - 7.0;
            if i > 300 {
                missing += (now > arrivals[next - 1].1) as u32;
                slowest = slowest.min((now - before) * 60.0);
                fastest = fastest.max((now - before) * 60.0);
                assert!((here - now) * 1000.0 < far, "{least}..{most}: {} ms ago", (here - now) * 1000.0);
            }
            before = now;
        }
        assert!(missing <= 16, "{least}..{most}: nothing to show in {missing} of 800 frames");
        assert!(slowest > 0.89 && fastest < 1.11, "{least}..{most}: from {slowest} to {fastest}");
    }
}

/// A road to the host on which everything takes a while: from `least` to `most` milliseconds each way.
/// Returns its port.
fn slow_road(to: u16, least: u64, most: u64) -> u16 {
    use std::io::{Read, Write};
    let door = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = door.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for guest in door.incoming().flatten() {
            let host = std::net::TcpStream::connect(("127.0.0.1", to)).unwrap();
            let ways = [(guest.try_clone().unwrap(), host.try_clone().unwrap()), (host, guest)];
            for (mut from, mut to) in ways {
                to.set_nodelay(true).unwrap();
                let (send, late) = std::sync::mpsc::channel::<(Instant, Vec<u8>)>();
                std::thread::spawn(move || {
                    let (mut random, mut part) = (99u64, vec![0; 65536]);
                    while let Ok(n @ 1..) = from.read(&mut part) {
                        random = random.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                        let wait = least + (random >> 33) % (most - least + 1);
                        if send.send((Instant::now() + Duration::from_millis(wait), part[..n].to_vec())).is_err() {
                            break;
                        }
                    }
                });
                std::thread::spawn(move || {
                    while let Ok((when, data)) = late.recv() {
                        std::thread::sleep(when.saturating_duration_since(Instant::now()));
                        if to.write_all(&data).is_err() {
                            break;
                        }
                    }
                    to.shutdown(std::net::Shutdown::Both).ok();
                });
            }
        }
    });
    port
}

/// Both at 60 frames a second, as on a screen, until something is so: how long it took, in milliseconds.
fn in_real_time(host: &mut Side, guest: &mut Side, what: impl Fn(&Side, &Side) -> bool) -> f64 {
    let start = Instant::now();
    for i in 1..1200 {
        host.frame(vec![]);
        guest.frame(vec![]);
        if what(host, guest) {
            return start.elapsed().as_secs_f64() * 1000.0;
        }
        std::thread::sleep((start + Duration::from_micros(i * 16667)).saturating_duration_since(Instant::now()));
    }
    panic!("it never happened: {:?} {:?}", guest.texts, guest.errors());
}

/// On a slower network the game is the same, only later: as late as the road is long, and not more.
/// (With `CRYO_MEASURE=1` it says how much, for docs/multijogador.md.)
#[test]
fn a_slow_network_only_makes_it_late() {
    let dir = a_game("slow");
    for (least, most) in [(0, 0), (1, 3), (10, 20), (40, 60)] {
        let mut host = Side::new(&dir);
        host.app.st.host_game(0);
        let Some(Online::Host(h)) = &host.app.st.online else { panic!() };
        let port = if most == 0 { h.door.port } else { slow_road(h.door.port, least, most) };
        let mut guest = Side::new(&dir);
        guest.app.st.join_game(&format!("127.0.0.1:{port}"));
        host.app.st.close_menus();
        in_real_time(&mut host, &mut guest, |_, g| g.app.st.play.as_ref().is_some_and(|p| p.rt.time > 1.0));
        // how long a key takes to be seen to do something, where it was pressed
        let mut late = vec![];
        for i in 0..8 {
            let (key, x) = ([egui::Key::D, egui::Key::A][i % 2], guest.at("P2").x);
            guest.key(key, true);
            late.push(in_real_time(&mut host, &mut guest, |_, g| (g.at("P2").x - x).abs() > 0.02));
            guest.key(key, false);
            in_real_time(&mut host, &mut guest, |h, g| h.at("P2").distance(g.at("P2")) < 0.001);
        }
        late.sort_by(f64::total_cmp);
        if std::env::var("CRYO_MEASURE").is_ok() {
            println!("MEASURE {least}..{most} ms each way: a key is seen after {:.0} ms, from {:.0} to {:.0}", late[4], late[0], late[7]);
        }
        // there and back, the time of a frame at each end, and what is kept for the ones that are
        // late; and some more, for a computer that is doing other things
        let most_ever = 2.0 * most as f64 + (most - least) as f64 + 300.0;
        assert!(late[4] < most_ever, "{least}..{most}: {late:?}");
        compare(&mut host, &mut guest);
    }
    std::fs::remove_dir_all(dir).ok();
}
