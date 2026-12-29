//! Sounds that belong to objects, and places that echo: the components, what they do while a game runs,
//! and how scripts say how a sound is to be played.

use crate::app::State;
use crate::audio::{Audio, Channel, Way, REACH};
use crate::panels::{num, row};
use crate::scene::Scene;
use cryo_lang::Value;
use eframe::egui;
use glam::{Mat4, Vec3};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// A sound that an object makes, wherever it goes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SoundSource {
    /// The file, from the project's folder.
    pub file: String,
    pub volume: f32,
    pub pitch: f32,
    pub looped: bool,
    /// Whether it plays, from the start of the game on (scripts: `sounding`).
    pub playing: bool,
    /// It is the same in the whole scene, and comes from no side.
    pub everywhere: bool,
    /// How far it is half as loud.
    pub reach: f32,
    pub channel: Channel,
}

impl Default for SoundSource {
    fn default() -> Self {
        SoundSource { file: String::new(), volume: 1.0, pitch: 1.0, looped: true, playing: true, everywhere: false, reach: REACH, channel: Channel::Ambience }
    }
}

impl SoundSource {
    fn way(&self, scene: &Scene, id: u64) -> Way {
        let from = Way::from(scene, (!self.everywhere).then_some(id));
        Way { volume: self.volume, pitch: self.pitch, looped: self.looped, channel: self.channel, reach: self.reach, ..from }
    }
}

/// How a place echoes.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Echoes {
    /// How loud the echo is: 0 is none, 1 is as loud as the sound.
    pub amount: f32,
    /// How long it takes to die away.
    pub seconds: f32,
    /// How much the walls take of the high notes: 0 is stone, 1 is cloth.
    pub soft: f32,
}

impl Default for Echoes {
    fn default() -> Self {
        Echoes { amount: 0.0, seconds: 1.0, soft: 0.3 }
    }
}

/// A box of the scene where sounds echo: the object is the box, one metre on each side at scale 1.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct EchoZone {
    #[serde(flatten)]
    pub echoes: Echoes,
    /// How many metres inside of the box it takes to be all there.
    pub edge: f32,
}

/// Places to start from.
pub const PLACES: [&str; 6] = ["room", "hall", "cathedral", "cave", "tunnel", "forest"];

pub fn place_name(code: &str) -> String {
    match code {
        "room" => tr!("Room", "Quarto"),
        "hall" => tr!("Stone hall", "Salão de pedra"),
        "cathedral" => tr!("Cathedral", "Catedral"),
        "cave" => tr!("Cave", "Caverna"),
        "tunnel" => tr!("Tunnel", "Túnel"),
        _ => tr!("Forest", "Floresta"),
    }
}

pub fn echoes_of(place: &str) -> Echoes {
    let (amount, seconds, soft) = match place {
        "room" => (0.25, 0.5, 0.6),
        "hall" => (0.45, 1.8, 0.35),
        "cathedral" => (0.6, 5.0, 0.4),
        "cave" => (0.6, 2.8, 0.2),
        "tunnel" => (0.7, 1.4, 0.1),
        _ => (0.15, 1.2, 0.8),
    };
    Echoes { amount, seconds, soft }
}

impl Default for EchoZone {
    fn default() -> Self {
        EchoZone { echoes: echoes_of("hall"), edge: 2.0 }
    }
}

impl EchoZone {
    /// How much of it there is at a point: 0 outside of its box, 1 well inside.
    fn at(&self, world: Mat4, point: Vec3) -> f32 {
        let size = Vec3::new(world.x_axis.length(), world.y_axis.length(), world.z_axis.length());
        if size.min_element() < 1e-4 {
            return 0.0;
        }
        let deep = ((Vec3::splat(0.5) - world.inverse().transform_point3(point).abs()) * size).min_element();
        if self.edge > 1e-3 { (deep / self.edge).clamp(0.0, 1.0) } else { (deep >= 0.0) as u8 as f32 }
    }
}

/// How a point of the scene echoes: as the zone that is loudest there.
pub fn echoes_at(scene: &Scene, point: Vec3) -> Echoes {
    let zones = scene.entities.iter().filter_map(|e| Some((e.id, e.echo.as_ref()?))).filter(|(id, _)| scene.is_visible(*id));
    let here = zones.map(|(id, z)| Echoes { amount: z.echoes.amount * z.at(scene.world_matrix(id), point), ..z.echoes });
    here.max_by(|a, b| a.amount.total_cmp(&b.amount)).unwrap_or_default()
}

/// Tells who hears the game, and where the objects with sounds are now.
pub fn listen(scene: &Scene, audio: &mut Audio, ears: Vec<Mat4>, dt: f32) {
    let here = ears.iter().map(|ear| echoes_at(scene, ear.w_axis.truncate())).max_by(|a, b| a.amount.total_cmp(&b.amount));
    audio.update(dt, ears, here.unwrap_or_default(), |id| scene.get(id).map(|_| scene.world_matrix(id).w_axis.truncate()));
}

/// The sounds that the objects of a running game are making: the object, and the number of the sound.
#[derive(Default)]
pub struct Sources(HashMap<u64, u64>);

impl Sources {
    /// Brings what is heard up to what the scene says. `ears`: who hears. Says what went wrong.
    pub fn update(&mut self, scene: &mut Scene, audio: &mut Audio, ears: Vec<Mat4>, dt: f32) -> Vec<String> {
        let mut problems = vec![];
        self.0.retain(|id, sound| {
            let stays = scene.get(*id).is_some_and(|e| e.sound.as_ref().is_some_and(|s| s.playing)) && scene.is_visible(*id);
            if !stays {
                // (of what is no longer there, a cry goes on to its end)
                if scene.get(*id).is_some() || audio.way(*sound).is_some_and(|w| w.looped) {
                    audio.stop(*sound);
                }
            }
            stays
        });
        let ids: Vec<u64> = scene.entities.iter().filter(|e| e.sound.as_ref().is_some_and(|s| s.playing && !s.file.is_empty())).map(|e| e.id).collect();
        for id in ids {
            if !scene.is_visible(id) {
                continue;
            }
            let Some(source) = scene.get(id).and_then(|e| e.sound.as_ref()) else { continue };
            let way = source.way(scene, id);
            let goes_on = match self.0.get(&id) {
                Some(sound) if audio.is_playing(*sound) => {
                    audio.change(*sound, |w| *w = way);
                    true
                }
                // (without a sound card nothing plays, and so nothing ends)
                Some(_) => !audio.has_output(),
                None => match audio.play_as(&source.file, way) {
                    Ok(sound) => self.0.insert(id, sound).is_none(),
                    Err(e) => {
                        problems.push(e);
                        false
                    }
                },
            };
            if !goes_on {
                self.0.remove(&id);
                scene.get_mut(id).and_then(|e| e.sound.as_mut()).unwrap().playing = false;
            }
        }
        listen(scene, audio, ears, dt);
        problems.extend(audio.take_warning());
        problems
    }
}

/// A sound that is being heard in the Inspector.
pub struct Trying {
    entity: u64,
    audio: Audio,
    sound: u64,
}

impl State {
    /// A new object with a sound, in front of the camera of the editor.
    pub fn add_sound(&mut self, file: &str) {
        let name = file.rsplit('/').next().unwrap_or(file);
        let id = self.scene.add_empty(name.split('.').next().unwrap_or(name));
        self.scene.get_mut(id).unwrap().sound = Some(SoundSource { file: file.into(), ..Default::default() });
        self.place_new(id);
    }

    /// A new box where sounds echo.
    pub fn add_echo(&mut self, place: &str) {
        let id = self.scene.add_empty(&tr!("Echo", "Eco"));
        let e = self.scene.get_mut(id).unwrap();
        e.echo = Some(EchoZone { echoes: echoes_of(place), ..Default::default() });
        e.scale = Vec3::new(10.0, 6.0, 10.0);
        self.place_new(id);
    }

    pub fn trying_sound(&self, id: u64) -> bool {
        self.trying.as_ref().is_some_and(|t| t.entity == id)
    }

    /// Plays the sound of an object in the editor, or stops it if it was playing.
    pub fn try_sound(&mut self, id: u64) {
        if self.trying.take().is_some_and(|t| t.entity == id) {
            return;
        }
        let Some(source) = self.scene.get(id).and_then(|e| e.sound.clone()) else { return };
        let mut audio = Audio::new(self.project_dir.clone());
        match audio.play_as(&source.file, Way { volume: source.volume, pitch: source.pitch, looped: source.looped, ..Default::default() }) {
            Ok(sound) => {
                if let Some(warning) = audio.take_warning() {
                    return self.error(warning);
                }
                self.trying = Some(Trying { entity: id, audio, sound });
            }
            Err(e) => self.error(e),
        }
    }

    /// The sound being tried follows the sliders, and ends with the selection.
    pub fn watch_sound(&mut self) {
        let Some(t) = &mut self.trying else { return };
        let source = self.scene.get(t.entity).and_then(|e| e.sound.as_ref()).filter(|_| self.play.is_none() && self.selected == Some(t.entity));
        match source.filter(|_| t.audio.is_playing(t.sound)) {
            Some(s) => t.audio.change(t.sound, |way| (way.volume, way.pitch) = (s.volume, s.pitch)),
            None => self.trying = None,
        }
    }
}

/// How a script wants a sound: a volume, or a map with what is not as usual.
pub fn change_way(way: &mut Way, how: &Value) -> Result<(), String> {
    const NAMES: [&str; 5] = ["volume", "pitch", "loop", "channel", "reach"];
    let map = match how {
        Value::Num(volume) => {
            way.volume = *volume as f32;
            return Ok(());
        }
        Value::Map(map) => map.borrow(),
        other => return Err(tr!("a sound is played with a volume or a map, like {{volume: 0.5, pitch: 1.2}}, not with `{}`", "um som é tocado com um volume ou um mapa, como {{volume: 0.5, pitch: 1.2}}, não com `{}`", other.type_name())),
    };
    for (name, value) in map.iter() {
        match (&**name, value) {
            ("volume", Value::Num(x)) => way.volume = *x as f32,
            ("pitch", Value::Num(x)) => way.pitch = *x as f32,
            ("reach", Value::Num(x)) => way.reach = *x as f32,
            ("loop", Value::Bool(x)) => way.looped = *x,
            ("channel", Value::Text(x)) => way.channel = channel_named(x)?,
            (name, value) if NAMES.contains(&name) => {
                return Err(tr!("`{name}` of a sound cannot be `{}`", "`{name}` de um som não pode ser `{}`", value.type_name()));
            }
            (name, _) => {
                let (maybe, all) = (crate::api::did_you_mean(name, NAMES.into_iter()), NAMES.join(", "));
                return Err(tr!("a sound has no `{name}`{maybe}. It has: {all}", "um som não tem `{name}`{maybe}. Ele tem: {all}"));
            }
        }
    }
    Ok(())
}

pub fn channel_named(name: &str) -> Result<Channel, String> {
    Channel::named(name).ok_or_else(|| {
        let codes = Channel::ALL.map(Channel::code);
        let (maybe, all) = (crate::api::did_you_mean(name, codes.into_iter()), codes.join(", "));
        tr!("there is no channel `{name}`{maybe}. There are: {all}", "não há um canal `{name}`{maybe}. Há: {all}")
    })
}

/// A list of the channels, to choose one.
pub fn channel_combo(ui: &mut egui::Ui, salt: &str, channel: &mut Channel) {
    let combo = egui::ComboBox::from_id_salt(salt).selected_text(channel.label()).show_ui(ui, |ui| {
        for c in Channel::ALL {
            ui.selectable_value(channel, c, c.label());
        }
    });
    combo.response.on_hover_text(tr!("Each channel has a volume of its own: who plays sets it in the options, and scripts with audio.set_channel", "Cada canal tem o seu volume: quem joga ajusta nas opções, e scripts com audio.set_channel"));
}

/// The sound of an object in the Inspector. Returns whether it is to be heard now (or to stop).
pub fn source_rows(ui: &mut egui::Ui, s: &mut SoundSource, files: &[String], trying: bool) -> bool {
    let mut listen = false;
    row(ui, tr!("Sound", "Som"), |ui| {
        let shown = if s.file.is_empty() { tr!("(choose)", "(escolha)") } else { s.file.rsplit('/').next().unwrap_or_default().to_string() };
        egui::ComboBox::from_id_salt("sound_file").selected_text(shown).show_ui(ui, |ui| {
            for f in files {
                ui.selectable_value(&mut s.file, f.clone(), f);
            }
        });
        let tip = tr!("Hear it here", "Ouvir aqui");
        listen = ui.add_enabled(!s.file.is_empty(), egui::Button::new(if trying { "⏹" } else { "▶" })).on_hover_text(tip).clicked();
    });
    ui.checkbox(&mut s.playing, tr!("Plays from the start", "Toca desde o começo")).on_hover_text(tr!("Scripts: self.sounding = true or false", "Scripts: self.sounding = true ou false"));
    ui.checkbox(&mut s.looped, tr!("Starts again when it ends", "Recomeça ao terminar"));
    row(ui, tr!("Volume", "Volume"), |ui| ui.add(egui::Slider::new(&mut s.volume, 0.0..=2.0)));
    row(ui, tr!("Pitch", "Tom"), |ui| ui.add(egui::Slider::new(&mut s.pitch, 0.25..=4.0).logarithmic(true))).on_hover_text(tr!("2 is twice as fast and an octave higher", "2 é duas vezes mais rápido e uma oitava acima"));
    row(ui, tr!("Channel", "Canal"), |ui| channel_combo(ui, "sound_channel", &mut s.channel));
    ui.checkbox(&mut s.everywhere, tr!("The same everywhere", "Igual em todo lugar")).on_hover_text(tr!("For the wind or the rain: it does not come from the object", "Para o vento ou a chuva: não vem do objeto"));
    if !s.everywhere {
        row(ui, tr!("Reach", "Alcance"), |ui| ui.add(num(&mut s.reach).speed(0.1).range(0.2..=500.0).suffix(" m"))).on_hover_text(tr!("How far it is half as loud. Ten times farther, it is not heard", "A que distância ele tem metade do volume. Dez vezes mais longe, não se ouve"));
    }
    listen
}

pub fn zone_rows(ui: &mut egui::Ui, z: &mut EchoZone) {
    let same = PLACES.into_iter().find(|p| echoes_of(p) == z.echoes);
    row(ui, tr!("Place", "Lugar"), |ui| {
        egui::ComboBox::from_id_salt("echo_place").selected_text(same.map_or_else(|| tr!("Another", "Outro"), place_name)).show_ui(ui, |ui| {
            for p in PLACES {
                if ui.selectable_label(same == Some(p), place_name(p)).clicked() {
                    z.echoes = echoes_of(p);
                }
            }
        });
    });
    row(ui, tr!("Echo", "Eco"), |ui| ui.add(egui::Slider::new(&mut z.echoes.amount, 0.0..=1.0)));
    row(ui, tr!("Lasts", "Dura"), |ui| ui.add(egui::Slider::new(&mut z.echoes.seconds, 0.2..=10.0).logarithmic(true).suffix(" s")));
    row(ui, tr!("Softness", "Maciez"), |ui| ui.add(egui::Slider::new(&mut z.echoes.soft, 0.0..=1.0))).on_hover_text(tr!("Of the walls: stone gives back the high notes, cloth and wood take them", "Das paredes: a pedra devolve os agudos, o pano e a madeira ficam com eles"));
    row(ui, tr!("Edge", "Borda"), |ui| ui.add(num(&mut z.edge).speed(0.05).range(0.0..=100.0).suffix(" m"))).on_hover_text(tr!("How many metres inside of the box the echo takes to be all there", "Quantos metros para dentro da caixa o eco leva para estar inteiro"));
    ui.label(egui::RichText::new(tr!("The box is the object: change its scale.", "A caixa é o objeto: mude a escala dele.")).weak().small());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::InputState;
    use crate::runtime::{LogLevel, LogLine, Runtime};
    use rodio::mixer::MixerSource;
    use std::path::PathBuf;

    /// A game with a camera at the origin, that looks at -Z, and what is heard of it.
    struct Heard {
        dir: PathBuf,
        scene: Scene,
        rt: Runtime,
        out: MixerSource,
        logs: Vec<LogLine>,
    }

    impl Heard {
        /// `build` puts things in the scene and may return a script for an object at the origin.
        fn new(tag: &str, build: impl FnOnce(&mut Scene) -> &'static str) -> Heard {
            let dir = std::env::temp_dir().join(format!("cryo_heard_{tag}_{}", std::process::id()));
            std::fs::create_dir_all(dir.join("sounds")).unwrap();
            std::fs::create_dir_all(dir.join("scripts")).unwrap();
            let wave = |t: f32| (t * 440.0 * std::f32::consts::TAU).sin() * 0.5;
            std::fs::write(dir.join("sounds/growl.wav"), crate::audio::synth_wav(3.0, wave)).unwrap();
            std::fs::write(dir.join("sounds/click.wav"), crate::audio::synth_wav(0.2, wave)).unwrap();
            let mut scene = Scene::empty();
            let eye = scene.add_camera();
            let eye = scene.get_mut(eye).unwrap();
            (eye.position, eye.rotation) = (Vec3::ZERO, Vec3::ZERO);
            let code = build(&mut scene);
            if !code.is_empty() {
                std::fs::write(dir.join("scripts/Test.cryo"), code).unwrap();
                let id = scene.add_empty("Scripted");
                scene.get_mut(id).unwrap().script = Some(crate::scene::ScriptRef { path: "scripts/Test.cryo".into(), ..Default::default() });
            }
            let mut logs = vec![];
            let mut rt = Runtime::start(&mut scene, &dir, &mut logs);
            let (audio, out) = Audio::with_mixer(dir.clone());
            rt.audio = audio;
            // (what `start` plays would be lost)
            if let Some(id) = scene.find_by_name("Scripted") {
                rt.send_for_test(id, "go", vec![]);
            }
            Heard { dir, scene, rt, out, logs }
        }

        /// Plays the game for some seconds, and gives how loud it was on each side in the last tenth.
        fn after(&mut self, seconds: f32) -> [f32; 2] {
            let frames = (seconds * 60.0).round() as usize;
            let mut heard = vec![];
            for _ in 0..frames {
                self.rt.update(&mut self.scene, &InputState::default(), 1.0 / 60.0, &mut self.logs);
                heard.extend((0..735).map(|_| [self.out.next().unwrap(), self.out.next().unwrap()]));
            }
            let last = &heard[heard.len() - heard.len().min(4410)..];
            [0, 1].map(|side| (last.iter().map(|s| s[side] * s[side]).sum::<f32>() / last.len() as f32).sqrt())
        }

        fn named(&mut self, name: &str) -> &mut crate::scene::Entity {
            let id = self.scene.find_by_name(name).unwrap();
            self.scene.get_mut(id).unwrap()
        }

        fn problems(&self) -> Vec<&String> {
            self.logs.iter().filter(|l| l.level != LogLevel::Info).map(|l| &l.text).collect()
        }

        fn end(self) {
            assert!(self.problems().is_empty(), "{:?}", self.problems());
            std::fs::remove_dir_all(self.dir).ok();
        }
    }

    fn beast(scene: &mut Scene, at: Vec3, sound: Option<SoundSource>) {
        let id = scene.add_empty("Beast");
        let e = scene.get_mut(id).unwrap();
        (e.position, e.sound) = (at, sound);
    }

    /// (changes are eased: nothing is quite 0 at once)
    fn quiet(sides: [f32; 2]) -> bool {
        sides.iter().all(|x| *x < 1e-3)
    }

    fn growl() -> SoundSource {
        SoundSource { file: "sounds/growl.wav".into(), ..Default::default() }
    }

    #[test]
    fn an_enemy_that_passes_changes_side_while_it_growls() {
        // with the component, and with a script
        for (source, code) in [
            (Some(growl()), ""),
            (None, "script Test {\n on go() { audio.play_on(scene.find(\"Beast\"), \"sounds/growl.wav\", {loop: true}) }\n}"),
        ] {
            let mut g = Heard::new("pass", |scene| {
                beast(scene, Vec3::new(-6.0, 0.0, -1.0), source);
                code
            });
            let [left, right] = g.after(0.3);
            assert!(left > right * 3.0 && left > 0.1, "{left} {right}");
            assert_eq!(g.rt.audio.played, 1);
            g.named("Beast").position.x = 0.0;
            let [l, r] = g.after(0.2);
            assert!((l - r).abs() < 0.01 && l > left, "in front, and nearer: {l} {r}");
            g.named("Beast").position.x = 6.0;
            let [l, r] = g.after(0.2);
            assert!(r > l * 3.0 && (r - left).abs() < 0.02, "{l} {r}");
            // the one who listens turns around
            g.named("Camera").rotation.y = 180.0;
            let [l, r] = g.after(0.2);
            assert!(l > r * 3.0, "{l} {r}");
            // far away it is not heard, and it is still the same sound when it is near again
            g.named("Beast").position.x = 200.0;
            assert!(quiet(g.after(0.3)));
            g.named("Beast").position.x = 1.0;
            assert!(g.after(0.2)[0] > 0.2);
            assert_eq!(g.rt.audio.played, 1);
            // it is gone, and so is its growl
            let id = g.scene.find_by_name("Beast").unwrap();
            g.scene.remove(id);
            if code.is_empty() {
                g.after(0.1);
                assert!(quiet(g.after(0.1)));
            }
            g.end();
        }
    }

    #[test]
    fn a_sound_repeats_ends_and_hides_with_its_object() {
        let mut g = Heard::new("ends", |scene| {
            beast(scene, Vec3::NEG_Z, Some(SoundSource { file: "sounds/click.wav".into(), ..growl() }));
            ""
        });
        assert!(g.after(0.5)[0] > 0.2, "it starts again");
        g.named("Beast").visible = false;
        g.after(0.1);
        assert!(quiet(g.after(0.1)));
        g.named("Beast").visible = true;
        assert!(g.after(0.1)[0] > 0.2);
        // once: it says when it ended
        g.named("Beast").sound.as_mut().unwrap().looped = false;
        g.named("Beast").sound.as_mut().unwrap().playing = false;
        g.after(0.1);
        g.named("Beast").sound.as_mut().unwrap().playing = true;
        assert!(g.after(0.1)[0] > 0.2 && g.named("Beast").sound.as_ref().unwrap().playing);
        g.after(0.3);
        assert!(!g.named("Beast").sound.as_ref().unwrap().playing);
        // a file that is not there is said once
        let s = g.named("Beast").sound.as_mut().unwrap();
        (s.file, s.playing) = ("sounds/none.wav".into(), true);
        g.after(0.1);
        assert_eq!(g.problems().len(), 1, "{:?}", g.problems());
        g.logs.clear();
        g.end();
    }

    #[test]
    fn it_echoes_inside_of_the_zone_and_only_there() {
        let mut g = Heard::new("echo", |scene| {
            let id = scene.add_empty("Cave");
            let e = scene.get_mut(id).unwrap();
            (e.position, e.scale) = (Vec3::X * 100.0, Vec3::new(20.0, 10.0, 20.0));
            e.echo = Some(EchoZone { echoes: Echoes { amount: 1.0, seconds: 3.0, soft: 0.1 }, edge: 2.0 });
            "script Test {\n on shout() { audio.play(\"sounds/click.wav\") }\n}"
        });
        let id = g.scene.find_by_name("Scripted").unwrap();
        // how loud it still is a quarter of a second after the sound ended
        let rest = |g: &mut Heard, x: f32| {
            g.named("Camera").position.x = x;
            g.after(5.0);
            g.rt.send_for_test(id, "shout", vec![]);
            g.after(0.45)[0]
        };
        assert_eq!(rest(&mut g, 0.0), 0.0);
        let inside = rest(&mut g, 100.0);
        assert!(inside > 0.02, "{inside}");
        let edge = rest(&mut g, 91.0);
        assert!(edge > inside * 0.2 && edge < inside * 0.8, "halfway in: {edge} of {inside}");
        assert_eq!(rest(&mut g, 89.0), 0.0);
        g.end();
        // the sounds of the menus do not
        let zone = EchoZone::default();
        assert_eq!((zone.at(Mat4::from_scale(Vec3::splat(10.0)), Vec3::ZERO), zone.at(Mat4::from_scale(Vec3::splat(10.0)), Vec3::X * 5.1)), (1.0, 0.0));
        assert!((zone.at(Mat4::from_scale(Vec3::splat(10.0)), Vec3::X * 4.0) - 0.5).abs() < 1e-3);
        assert_eq!(zone.at(Mat4::ZERO, Vec3::ZERO), 0.0);
    }

    #[test]
    fn scripts_change_sounds_while_they_play() {
        let mut g = Heard::new("scripts", |scene| {
            beast(scene, Vec3::NEG_Z, None);
            r#"script Test {
                var s = nil
                on go() { s = audio.play("sounds/growl.wav", {loop: true, volume: 0.5}) }
                on louder() { audio.set(s, 1) }
                on higher() { audio.set(s, {pitch: 2, channel: "voices"}) }
                on hush() { audio.set_channel("voices", 0, 0.5) }
                on back() { audio.set_channel("voices", 1) }
                on end() { log(audio.playing(s))  audio.stop(s)  log(audio.playing(s))  audio.set(s, 1)  audio.stop(nil) }
                on radio() { let b = scene.find("Beast")  log(b.sounding)  b.sounding = true  b.sound_volume = 0.25  b.sound_pitch = b.sound_pitch * 2 }
            }"#
        });
        let id = g.scene.find_by_name("Scripted").unwrap();
        let send = |g: &mut Heard, event: &str| {
            g.rt.send_for_test(id, event, vec![]);
            g.after(0.2)[0]
        };
        let half = g.after(0.2)[0];
        let loud = send(&mut g, "louder");
        assert!((loud / half - 2.0).abs() < 0.05, "{half} {loud}");
        assert!((send(&mut g, "higher") - loud).abs() < 0.02);
        let going = send(&mut g, "hush");
        assert!(going < loud * 0.85 && going > loud * 0.4, "little by little: {going}");
        g.after(0.4);
        assert!(quiet(g.after(0.1)));
        assert!((send(&mut g, "back") - loud).abs() < 0.02);
        send(&mut g, "end");
        assert!(quiet(g.after(0.1)), "{:?}", g.logs.iter().map(|l| &l.text).collect::<Vec<_>>());
        assert!(g.logs.iter().map(|l| l.text.rsplit(' ').next().unwrap()).eq(["true", "false"]), "{:?}", g.logs.iter().map(|l| &l.text).collect::<Vec<_>>());
        // the Sound of an object
        g.logs.clear();
        g.named("Beast").sound = Some(SoundSource { playing: false, everywhere: true, ..growl() });
        let radio = send(&mut g, "radio");
        assert!((radio / loud - 0.25).abs() < 0.02, "{radio} {loud}");
        assert_eq!(g.named("Beast").sound.as_ref().unwrap().pitch, 2.0);
        g.named("Beast").sound = None;
        send(&mut g, "radio");
        assert!(g.problems().len() == 1 && g.problems()[0].contains("sound"), "{:?}", g.problems());
        g.logs.clear();
        g.end();
        // what is written wrong is said
        for (name, value, says) in [("volum", Value::Num(1.0), "volume"), ("channel", Value::text("ambient"), "ambience"), ("loop", Value::Num(1.0), "`loop`")] {
            let wrong = change_way(&mut Way::default(), &Value::map([(name, value)])).unwrap_err();
            assert!(wrong.contains(says), "{wrong}");
        }
        assert!(change_way(&mut Way::default(), &Value::Bool(true)).is_err());
    }
}
