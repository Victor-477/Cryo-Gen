//! A game played by several computers of one network (an experiment: see docs/multijogador.md).
//!
//! The host runs the whole game, as when several people play at one computer: what a guest does
//! arrives as one more player (`input.player(2)`), and the scripts know no difference. A guest runs
//! no scripts: it gets where everything is, dozens of times a second, and shows it by the camera
//! of its player.

use crate::app::{Play, State};
use crate::i18n;
use crate::net::{self, Door, Frame, Hands, Heard, Link, Place, Sorry, ToGuest, ToHost};
use crate::runtime::{face, inside, log, read, same_face, InputState, LogLevel, LogLine, Motion, News, Runtime, Screen};
use crate::scene::{Entity, Scene};
use eframe::egui::{self, Align2, Color32, RichText};
use glam::{EulerRot, Quat, Vec3};
use std::collections::{HashMap, VecDeque};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::Instant;

/// How many frames of the game are told in a second, at the most.
const RATE: f64 = 60.0;

/// A game with other computers in it.
pub enum Online {
    Host(Box<Host>),
    Guest(Box<Guest>),
}

fn place_of(e: &Entity) -> Place {
    let (p, r, s) = (e.position, e.rotation, e.scale);
    [p.x, p.y, p.z, r.x, r.y, r.z, s.x, s.y, s.z]
}

fn put(e: &mut Entity, p: &Place) {
    (e.position, e.rotation, e.scale) = (Vec3::new(p[0], p[1], p[2]), Vec3::new(p[3], p[4], p[5]), Vec3::new(p[6], p[7], p[8]));
}

/// Whether somebody would see it move: half a millimetre, or a fiftieth of a degree.
fn moved(from: &Place, to: &Place) -> bool {
    let far = |i: usize, least: f32| (from[i] - to[i]).abs() > least;
    (0..3).any(|i| far(i, 0.0005)) || (3..6).any(|i| far(i, 0.02)) || (6..9).any(|i| far(i, 0.0005))
}

/// A place between two others.
fn between(a: &Place, b: &Place, k: f32) -> Place {
    let at = |p: &Place, i: usize| Vec3::new(p[i], p[i + 1], p[i + 2]);
    // (nothing goes that far in so little time: it was taken there at once)
    if at(a, 0).distance(at(b, 0)) > 5.0 {
        return if k < 1.0 { *a } else { *b };
    }
    let quat = |r: Vec3| Quat::from_euler(EulerRot::YXZ, r.y.to_radians(), r.x.to_radians(), r.z.to_radians());
    let (p, s) = (at(a, 0).lerp(at(b, 0), k), at(a, 6).lerp(at(b, 6), k));
    let r = if a[3..6] == b[3..6] {
        at(b, 3)
    } else {
        let (y, x, z) = quat(at(a, 3)).slerp(quat(at(b, 3)), k).to_euler(EulerRot::YXZ);
        Vec3::new(x.to_degrees(), y.to_degrees(), z.to_degrees())
    };
    [p.x, p.y, p.z, r.x, r.y, r.z, s.x, s.y, s.z]
}

// ---- the host: what the others have to know ----

/// An object of the game, as it is told.
struct Now {
    /// As it was when its face was written.
    seen: Entity,
    face: serde_json::Value,
    /// A number that changes with it, and another one for how it moves. 0: as in the file.
    face_mark: u64,
    place: Place,
    motion: Option<Motion>,
    motion_mark: u64,
}

impl Now {
    fn new(e: &Entity, mark: u64) -> Now {
        Now { seen: e.clone(), face: serde_json::to_value(face(e)).unwrap_or_default(), face_mark: mark, place: place_of(e), motion: None, motion_mark: 0 }
    }
}

/// What a guest was told of an object.
#[derive(Clone)]
struct Told {
    place: Place,
    /// It moved since the scene began: the guest knows its place from us, and not only the file.
    by_us: bool,
    face: u64,
    motion: u64,
}

/// The scene that is being played, and what changed in it since the file.
struct Stage {
    file: String,
    print: u64,
    first: HashMap<u64, Told>,
    objects: HashMap<u64, Now>,
    marks: u64,
    screen: Screen,
    /// What happened, with a number each: a guest gets the ones after the last that it got.
    events: VecDeque<(u64, serde_json::Value)>,
    happened: u64,
}

/// A number of the scene as it is in its file. Two copies of a game with the same one show the same.
fn print_of(scene: &Scene, objects: &HashMap<u64, Now>) -> u64 {
    let mut out = 0xcbf2_9ce4_8422_2325u64;
    let mut add = |bytes: &[u8]| bytes.iter().for_each(|b| out = (out ^ *b as u64).wrapping_mul(0x100_0000_01b3));
    for e in &scene.entities {
        let Some(now) = objects.get(&e.id) else { continue };
        add(&e.id.to_le_bytes());
        now.place.iter().for_each(|n| add(&n.to_le_bytes()));
        add(now.face.to_string().as_bytes());
    }
    out
}

impl Stage {
    /// `scene`: as it is in the file, before the game begins.
    fn new(file: &str, scene: &Scene) -> Stage {
        let objects: HashMap<u64, Now> = scene.entities.iter().map(|e| (e.id, Now::new(e, 0))).collect();
        let first = objects.iter().map(|(id, n)| (*id, Told { place: n.place, by_us: false, face: 0, motion: 0 })).collect();
        Stage { file: file.into(), print: print_of(scene, &objects), first, objects, marks: 0, screen: Screen::default(), events: VecDeque::new(), happened: 0 }
    }

    /// Looks at the game as it is now.
    fn look(&mut self, scene: &Scene, rt: &mut Runtime, paused: bool) {
        for e in &scene.entities {
            let now = match self.objects.entry(e.id) {
                std::collections::hash_map::Entry::Occupied(now) => now.into_mut(),
                std::collections::hash_map::Entry::Vacant(new) => {
                    self.marks += 1;
                    new.insert(Now::new(e, self.marks))
                }
            };
            if !same_face(&now.seen, e) {
                self.marks += 1;
                *now = Now { motion: now.motion.take(), motion_mark: now.motion_mark, ..Now::new(e, self.marks) };
            }
            let place = place_of(e);
            if moved(&now.place, &place) && place.iter().all(|n| n.is_finite()) {
                now.place = place;
            }
            let motion = e.mesh.as_ref().and_then(|m| Motion::of(m, rt.time));
            let same = match (&motion, &now.motion) {
                (Some(m), Some(told)) => m.goes_like(told),
                (None, None) => true,
                _ => false,
            };
            if !same {
                self.marks += 1;
                (now.motion, now.motion_mark) = (motion, self.marks);
            }
        }
        if self.objects.len() != scene.entities.len() {
            self.objects.retain(|id, _| scene.get(*id).is_some());
        }
        self.screen = rt.screen(paused);
        for event in rt.take_events() {
            self.happened += 1;
            self.events.push_back((self.happened, serde_json::to_value(event).unwrap_or_default()));
        }
        // (one who is that far behind does without the oldest)
        while self.events.len() > 2000 {
            self.events.pop_front();
        }
    }
}

/// What a guest was told of the scene.
struct Seen {
    level: u32,
    objects: HashMap<u64, Told>,
    screen: Option<Screen>,
    event: u64,
}

impl Seen {
    /// What changed since the guest was last told: the frame, and what they know after it.
    fn news(&self, stage: &Stage) -> (Vec<(u64, Place)>, News) {
        let (mut moves, mut news) = (vec![], News::default());
        for (id, now) in &stage.objects {
            let told = self.objects.get(id);
            if told.is_none_or(|t| t.place != now.place) {
                moves.push((*id, now.place));
            }
            if told.is_none_or(|t| t.face != now.face_mark) {
                news.looks.push((*id, now.face.clone()));
            }
            if told.map_or(0, |t| t.motion) != now.motion_mark {
                news.motions.push((*id, now.motion.clone()));
            }
        }
        news.gone = self.objects.keys().filter(|id| !stage.objects.contains_key(id)).copied().collect();
        news.screen = (self.screen.as_ref() != Some(&stage.screen)).then(|| stage.screen.clone());
        news.events = stage.events.iter().filter(|(n, _)| *n > self.event).map(|(_, e)| e.clone()).collect();
        (moves, news)
    }

    fn told(&mut self, stage: &Stage, moves: &[(u64, Place)], news: Option<&News>) {
        for (id, place) in moves {
            let t = self.objects.entry(*id).or_insert(Told { place: *place, by_us: true, face: 0, motion: 0 });
            (t.place, t.by_us) = (*place, true);
        }
        if let Some(news) = news {
            for id in news.looks.iter().map(|l| l.0).chain(news.motions.iter().map(|m| m.0)) {
                if let (Some(t), Some(now)) = (self.objects.get_mut(&id), stage.objects.get(&id)) {
                    (t.face, t.motion) = (now.face_mark, now.motion_mark);
                }
            }
            news.gone.iter().for_each(|id| _ = self.objects.remove(id));
            if news.screen.is_some() {
                self.screen = news.screen.clone();
            }
        }
        self.event = stage.happened;
    }
}

/// Somebody connected to this game.
struct Visitor {
    link: Link<ToHost>,
    /// Their player, once they said hello.
    player: Option<u8>,
    since: Instant,
    /// What they do now.
    hands: InputState,
    seen: Seen,
}

pub struct Host {
    door: Door,
    pub address: String,
    started: Instant,
    /// How many scenes began: each one starts everything again.
    level: u32,
    stage: Option<Stage>,
    visitors: Vec<Visitor>,
    next_frame: f64,
    /// Something to say on the screen for a while.
    note: Option<(String, Instant)>,
    /// For measuring: how many times it told the others, in how many bytes, and how long that took.
    pub told: u64,
    pub sent: u64,
    pub work: std::time::Duration,
}

impl Host {
    pub fn open(port: u16) -> std::io::Result<Host> {
        let door = Door::open(port)?;
        let address = net::own_address().unwrap_or_else(|| "127.0.0.1".into());
        let address = if door.port == net::PORT { address } else { format!("{address}:{}", door.port) };
        Ok(Host { door, address, started: Instant::now(), level: 0, stage: None, visitors: vec![], next_frame: 0.0, note: None, told: 0, sent: 0, work: Default::default() })
    }

    /// Lets people in and out, and gives what each one does to the game.
    fn listen(&mut self, input: &mut InputState) {
        while let Some(link) = self.door.next() {
            // (who knocks and says nothing takes no place for long)
            if self.visitors.len() < 8 {
                let seen = Seen { level: 0, objects: HashMap::new(), screen: None, event: 0 };
                self.visitors.push(Visitor { link, player: None, since: Instant::now(), hands: InputState::default(), seen });
            }
        }
        let mut notes = vec![];
        let mut taken: Vec<u8> = self.visitors.iter().filter_map(|v| v.player).collect();
        self.visitors.retain_mut(|v| {
            v.hands.pressed.clear();
            v.hands.released.clear();
            (v.hands.mouse_dx, v.hands.mouse_dy, v.hands.scroll) = (0.0, 0.0, 0.0);
            // (one who talks without end does not stop the game: the rest is for the next frame)
            for _ in 0..200 {
                match (v.link.next(), v.player) {
                    (Ok(None), Some(_)) => return true,
                    (Ok(None), None) => return v.since.elapsed().as_secs() < 5,
                    (Ok(Some(ToHost::Hello { protocol })), None) => {
                        let free = (2..=crate::input::PLAYERS as u8).find(|n| !taken.contains(n));
                        let sorry = if protocol != net::PROTOCOL { Some(Sorry::OtherVersion) } else if free.is_none() { Some(Sorry::Full) } else { None };
                        if let Some(sorry) = sorry {
                            v.link.say(&ToGuest::Sorry(sorry));
                            return false;
                        }
                        v.player = free;
                        taken.extend(free);
                        v.link.say(&ToGuest::Welcome { player: free.unwrap_or(2) });
                        notes.push(tr!("Player {} came in ({})", "O jogador {} entrou ({})", free.unwrap_or(2), v.link.address()));
                    }
                    (Ok(Some(ToHost::Hands(hands))), Some(_)) => hands.add_to(&mut v.hands),
                    (_, player) => {
                        // gone, or not speaking as they should
                        if let Some(n) = player {
                            notes.push(tr!("Player {n} left", "O jogador {n} saiu"));
                        }
                        return false;
                    }
                }
            }
            true
        });
        if let Some(note) = notes.pop() {
            self.note = Some((note, Instant::now()));
        }
        input.others = (2..=crate::input::PLAYERS as u8)
            .map(|n| match self.visitors.iter().find(|v| v.player == Some(n)) {
                Some(v) => InputState { down: v.hands.down.clone(), pressed: v.hands.pressed.clone(), released: v.hands.released.clone(), others: vec![], ..v.hands },
                None => InputState::default(),
            })
            .collect();
    }

    /// Tells everyone how the game is now.
    fn tell(&mut self, scene: &Scene, rt: &mut Runtime, paused: bool) {
        let clock = self.started.elapsed().as_secs_f64();
        if self.visitors.iter().all(|v| v.player.is_none()) {
            return rt.tell_nobody();
        }
        // (a frame that is nearly due goes now: the next chance may be a whole frame later)
        if clock < self.next_frame - 0.002 {
            return;
        }
        self.next_frame = (self.next_frame + 1.0 / RATE).max(clock);
        let Some(stage) = &mut self.stage else { return };
        stage.look(scene, rt, paused);
        for v in self.visitors.iter_mut().filter(|v| v.player.is_some()) {
            if v.seen.level != self.level {
                if !v.link.say(&ToGuest::Level { file: stage.file.clone(), print: stage.print }) {
                    continue; // (busy: in the next frame)
                }
                // (of what already passed they hear nothing)
                v.seen = Seen { level: self.level, objects: stage.first.clone(), screen: None, event: stage.happened };
            }
            let (moves, news) = v.seen.news(stage);
            let news = (news != News::default()).then(|| Box::new(news));
            let frame = Frame { clock, time: rt.time, real_time: rt.real_time, moves, news };
            let known = |id: u64| v.seen.objects.get(&id).filter(|t| t.by_us).map(|t| t.place);
            let before = v.link.sent;
            if v.link.show(&frame, known) {
                self.sent += v.link.sent - before;
                v.seen.told(stage, &frame.moves, frame.news.as_deref());
            }
        }
        self.told += 1;
        self.work += self.started.elapsed() - std::time::Duration::from_secs_f64(clock);
    }
}

// ---- a guest ----

/// The clock of the host, seen from here. What is shown is a little in the past: late enough for
/// the next frame to be here already, whatever the network does.
struct Clock {
    /// The clock of the host minus ours, by the message that took the least.
    ahead: f64,
    /// How late the others came, at the worst lately, and how far apart they are.
    late: f64,
    gap: f64,
    last_heard: Option<f64>,
    /// The last answer, and when it was asked for.
    now: f64,
    asked: f64,
}

impl Clock {
    fn new() -> Clock {
        Clock { ahead: 0.0, late: 0.0, gap: 1.0 / RATE, last_heard: None, now: 0.0, asked: 0.0 }
    }

    /// A frame of that instant of the host came at this one of ours.
    fn heard(&mut self, host: f64, here: f64) {
        let ahead = host - here;
        match self.last_heard.replace(host) {
            None => self.ahead = ahead,
            Some(before) => {
                self.gap += ((host - before).clamp(0.0, 0.25) - self.gap) * 0.05;
                // (the clocks of two computers never go at quite the same pace: it follows slowly)
                self.ahead = if ahead > self.ahead { ahead } else { self.ahead + (ahead - self.ahead) * 0.002 };
                self.late = (self.late * 0.998).max(self.ahead - ahead).min(0.25);
            }
        }
    }

    /// The instant of the host to show now.
    fn show(&mut self, here: f64) -> f64 {
        let step = here - std::mem::replace(&mut self.asked, here);
        let off = here + self.ahead - (self.gap + self.late + 0.002) - (self.now + step);
        // (a tenth faster or slower at the most, for nobody to see it; and never back)
        self.now += if off > 0.5 { step + off } else { step + off.clamp(-0.1 * step, 0.1 * step) };
        self.now
    }
}

/// The game of the host, followed.
struct Following {
    start: Instant,
    clock: Clock,
    /// Frames that are not due yet.
    coming: VecDeque<Frame>,
    /// The instant of the last one that was, and the clocks of the game in it.
    at: f64,
    time: f64,
    real_time: f64,
    places: HashMap<u64, Place>,
    motions: HashMap<u64, Motion>,
    sounds: HashMap<u64, u64>,
    screen: Screen,
}

impl Following {
    fn new(scene: &Scene) -> Following {
        let places = scene.entities.iter().map(|e| (e.id, place_of(e))).collect();
        Following { start: Instant::now(), clock: Clock::new(), coming: VecDeque::new(), at: 0.0, time: 0.0, real_time: 0.0, places, motions: HashMap::new(), sounds: HashMap::new(), screen: Screen::default() }
    }

    /// Shows the game as it was a moment ago.
    fn step(&mut self, scene: &mut Scene, rt: &mut Runtime, logs: &mut Vec<LogLine>) {
        let now = self.clock.show(self.start.elapsed().as_secs_f64());
        while self.coming.front().is_some_and(|f| f.clock <= now) {
            let f = self.coming.pop_front().unwrap();
            self.arrive(f, scene, rt, logs);
        }
        let (mut time, mut real_time) = (self.time, self.real_time);
        if let Some(next) = self.coming.front() {
            let k = ((now - self.at) / (next.clock - self.at).max(1e-6)).clamp(0.0, 1.0);
            for (id, to) in &next.moves {
                if let (Some(from), Some(e)) = (self.places.get(id), scene.get_mut(*id)) {
                    put(e, &between(from, to, k as f32));
                }
            }
            time += (next.time - time) * k;
            real_time += (next.real_time - real_time) * k;
        }
        for (id, motion) in &self.motions {
            if let Some(m) = scene.get_mut(*id).and_then(|e| e.mesh.as_mut()) {
                motion.keep_time(m, time);
            }
        }
        rt.follow(scene, time, real_time, logs);
    }

    /// Everything of a frame, that is due.
    fn arrive(&mut self, f: Frame, scene: &mut Scene, rt: &mut Runtime, logs: &mut Vec<LogLine>) {
        (self.at, self.time, self.real_time) = (f.clock, f.time, f.real_time);
        let news = f.news.map(|n| *n).unwrap_or_default();
        if !news.gone.is_empty() {
            let gone: std::collections::HashSet<u64> = news.gone.into_iter().collect();
            scene.entities.retain(|e| !gone.contains(&e.id));
            self.places.retain(|id, _| !gone.contains(id));
            self.motions.retain(|id, _| !gone.contains(id));
        }
        for (id, place) in &f.moves {
            self.places.insert(*id, *place);
            if let Some(e) = scene.get_mut(*id) {
                put(e, place);
            }
        }
        for (id, told) in news.looks {
            let (Some(mut e), Some(place)) = (read::<Entity>(told), self.places.get(&id)) else { continue };
            e.id = id;
            put(&mut e, place);
            if let (Some(motion), Some(m)) = (self.motions.get(&id), &mut e.mesh) {
                motion.put_on(m, f.time);
            }
            match scene.get_mut(id) {
                Some(old) => *old = e,
                None => scene.entities.push(e),
            }
        }
        for (id, told) in news.motions {
            if let Some(m) = scene.get_mut(id).and_then(|e| e.mesh.as_mut()) {
                told.clone().unwrap_or_default().put_on(m, f.time);
            }
            match told {
                Some(motion) => _ = self.motions.insert(id, motion),
                None => _ = self.motions.remove(&id),
            }
        }
        if let Some(screen) = news.screen {
            rt.show_screen(screen.clone(), &self.screen, logs);
            self.screen = screen;
        }
        for event in news.events.into_iter().filter_map(read) {
            rt.happen(scene, event, &mut self.sounds, logs);
        }
    }
}

enum Stand {
    Knocking(Receiver<Result<Link<Heard>, String>>),
    In(Link<Heard>),
    Out(String),
}

pub struct Guest {
    address: String,
    stand: Stand,
    /// Their player, once they are in.
    player: Option<u8>,
    following: Option<Following>,
    /// What the player did that is still to be sent.
    owed: InputState,
}

impl Guest {
    fn new(address: &str) -> Guest {
        Guest { address: address.into(), stand: Stand::Knocking(net::knock(address)), player: None, following: None, owed: InputState::default() }
    }

    fn send_hands(&mut self, input: Option<&InputState>) {
        // (nothing is said before the host lets them in: it could be on its way to a closed door, and
        // then the reason for closing it would be lost)
        let (Stand::In(link), Some(_)) = (&mut self.stand, self.player) else { return };
        let owed = &mut self.owed;
        match input {
            Some(i) => {
                owed.down = i.down.clone();
                owed.pressed.extend(i.pressed.iter().cloned());
                owed.released.extend(i.released.iter().cloned());
                owed.mouse_dx += i.mouse_dx;
                owed.mouse_dy += i.mouse_dy;
                owed.scroll += i.scroll;
                owed.pad = i.pad;
            }
            // in a menu: the hands are off the game
            None => (owed.down, owed.pad) = (Default::default(), [0.0; 6]),
        }
        if link.say(&ToHost::Hands(Hands::of(owed))) {
            *owed = InputState::default();
        }
    }
}

// ---- the program ----

impl State {
    /// Lets other computers of the network into this game.
    pub fn host_game(&mut self, port: u16) {
        match Host::open(port) {
            Ok(host) => {
                self.online = Some(Online::Host(Box::new(host)));
                self.online_level();
            }
            Err(e) => self.error(tr!("Nobody can join: port {port} is not available ({e})", "Ninguém pode entrar: a porta {port} não está disponível ({e})")),
        }
    }

    /// Plays in the game of another computer, instead of the one of this project.
    pub fn join_game(&mut self, address: &str) {
        self.play = None;
        self.leave_menus();
        self.online = Some(Online::Guest(Box::new(Guest::new(address))));
    }

    pub fn is_guest(&self) -> bool {
        matches!(self.online, Some(Online::Guest(_)))
    }

    pub fn is_host(&self) -> bool {
        matches!(self.online, Some(Online::Host(_)))
    }

    /// A scene is about to begin here: the others begin it too.
    pub fn online_level(&mut self) {
        if !self.is_host() {
            return;
        }
        let file = self.running_scene.clone();
        let scene = self.scene_from_file(&file);
        if let (Some(Online::Host(host)), Some(scene)) = (&mut self.online, scene) {
            host.level += 1;
            host.stage = Some(Stage::new(&file, &scene));
        }
        if let Some(play) = &mut self.play {
            play.rt.seat = Some(1);
        }
    }

    /// Before the game moves: what everybody does.
    pub fn online_input(&mut self) {
        let mut online = self.online.take();
        match &mut online {
            Some(Online::Host(host)) => host.listen(&mut self.input),
            Some(Online::Guest(guest)) => {
                let playing = self.menu_screen.is_none();
                guest.send_hands(playing.then_some(&self.input));
            }
            None => {}
        }
        self.online = online;
    }

    /// After the game moved: the host tells how it is.
    pub fn online_tell(&mut self) {
        if let (Some(Online::Host(host)), Some(play)) = (&mut self.online, &mut self.play) {
            host.tell(&self.scene, &mut play.rt, play.paused);
        }
    }

    /// A frame of a guest: listens to the host, and shows its game.
    pub fn online_follow(&mut self) {
        let Some(Online::Guest(mut guest)) = self.online.take() else { return };
        if let Stand::Knocking(answer) = &guest.stand {
            match answer.try_recv() {
                Ok(Ok(link)) => guest.stand = Stand::In(link),
                Ok(Err(e)) => guest.stand = Stand::Out(tr!("Nobody answers at {} ({e})", "Ninguém responde em {} ({e})", guest.address)),
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => guest.stand = Stand::Out(String::new()),
            }
        }
        let mut out = None;
        while let Stand::In(link) = &guest.stand {
            match link.next() {
                Ok(None) => break,
                Ok(Some(Heard::Word(ToGuest::Welcome { player }))) => guest.player = Some(player),
                Ok(Some(Heard::Word(ToGuest::Sorry(why)))) => {
                    out = Some(match why {
                        Sorry::Full => tr!("There is no place left in this game", "Não há mais lugar neste jogo"),
                        Sorry::OtherVersion => tr!("The host has another version of the engine", "O anfitrião tem outra versão da engine"),
                    });
                    break;
                }
                Ok(Some(Heard::Word(ToGuest::Level { file, print }))) => match self.enter(&file, print, guest.player.unwrap_or(2)) {
                    Ok(following) => guest.following = Some(following),
                    Err(e) => {
                        out = Some(e);
                        break;
                    }
                },
                Ok(Some(Heard::Frame(frame, at))) => {
                    if let Some(f) = &mut guest.following {
                        f.clock.heard(frame.clock, at.saturating_duration_since(f.start).as_secs_f64());
                        f.coming.push_back(frame);
                    }
                }
                Err(()) => {
                    out = Some(tr!("The host left", "O anfitrião saiu"));
                    break;
                }
            }
        }
        if let Some(why) = out {
            guest.stand = Stand::Out(why);
            guest.following = None;
            self.play = None;
            // (a pause menu has nothing behind it any more)
            self.leave_menus();
        }
        if let (Some(f), Some(play)) = (&mut guest.following, &mut self.play) {
            f.step(&mut self.scene, &mut play.rt, &mut self.logs);
        }
        self.online = Some(Online::Guest(guest));
    }

    /// Goes to a scene of the host: its file is read here, and what changed in it comes after.
    fn enter(&mut self, file: &str, print: u64, player: u8) -> Result<Following, String> {
        let other = || tr!("This copy of the game is not the same as the host's", "Esta cópia do jogo não é igual à do anfitrião");
        let scene = inside(file).then(|| self.scene_from_file(file)).flatten().ok_or_else(other)?;
        if Stage::new(file, &scene).print != print {
            return Err(other());
        }
        self.scene = scene;
        for e in &mut self.scene.entities {
            let place = place_of(e);
            *e = face(e);
            put(e, &place);
        }
        self.running_scene = file.into();
        self.scene_path = file.into();
        let following = Following::new(&self.scene);
        let mut rt = Runtime::start_carrying(&mut self.scene, &self.project_dir, Default::default(), None, self.texts.now.clone(), Default::default(), &mut self.logs);
        rt.only_watch(player);
        self.play = Some(Play::watching(&self.scene, rt));
        Ok(following)
    }

    /// Whether a button of a menu is only for the one who runs the game.
    pub fn only_for_the_host(&mut self, action: &str) -> bool {
        let no = self.is_guest() && !["resume", "options", "credits", "controls", "back", "screen", "quit"].contains(&action);
        if no {
            let text = tr!("Only the host can do that", "Só o anfitrião pode fazer isso");
            log(&mut self.logs, LogLevel::Info, text);
        }
        no
    }

    /// What there is to say about the others, over the game.
    pub fn online_ui(&mut self, ctx: &egui::Context) {
        let _game = i18n::in_game(&self.texts.now);
        let (mut again, mut text, mut wait) = (false, String::new(), false);
        match &self.online {
            None => return,
            Some(Online::Host(h)) => {
                let alone = h.visitors.iter().all(|v| v.player.is_none());
                match &h.note {
                    Some((note, when)) if when.elapsed().as_secs_f32() < 5.0 => text = note.clone(),
                    _ if alone => text = tr!("Waiting for others at {}", "Esperando os outros em {}", h.address),
                    _ => {}
                }
            }
            Some(Online::Guest(g)) => match &g.stand {
                Stand::Knocking(_) => (text, wait) = (tr!("Looking for {}…", "Procurando {}…", g.address), true),
                Stand::In(_) if g.following.is_none() => (text, wait) = (tr!("Waiting for the game…", "Esperando o jogo…"), true),
                Stand::In(_) if g.following.as_ref().is_some_and(|f| f.screen.paused()) => text = tr!("The host paused the game", "O anfitrião pausou o jogo"),
                Stand::In(_) => {}
                Stand::Out(why) => (text, again) = (why.clone(), true),
            },
        }
        if text.is_empty() {
            return;
        }
        let (side, off) = if again || wait { (Align2::CENTER_CENTER, 0.0) } else { (Align2::CENTER_TOP, 12.0) };
        let mut knock = false;
        egui::Area::new(egui::Id::new("online")).order(egui::Order::Foreground).anchor(side, [0.0, off]).show(ctx, |ui| {
            egui::Frame::new().fill(Color32::from_black_alpha(190)).corner_radius(6.0).inner_margin(egui::Margin::symmetric(14, 8)).show(ui, |ui| {
                ui.vertical_centered(|ui| {
                    ui.label(RichText::new(text).size(if again || wait { 18.0 } else { 14.0 }).color(Color32::WHITE));
                    if again {
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            knock = ui.button(tr!("Try again", "Tentar de novo")).clicked();
                            if ui.button(tr!("Quit", "Sair")).clicked() {
                                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                            }
                        });
                    }
                });
            });
        });
        if knock {
            if let Some(Online::Guest(g)) = &mut self.online {
                **g = Guest::new(&g.address);
            }
        }
        ctx.request_repaint();
    }
}

#[cfg(test)]
#[path = "online_tests.rs"]
mod tests;
