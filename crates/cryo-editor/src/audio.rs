//! Audio: sound effects and music (.wav, .ogg, .mp3) through rodio.

use crate::bus::{Desk, Dials};
use crate::runtime::Event;
use crate::sound::Echoes;
use glam::{Mat4, Vec3};
use rodio::mixer::Mixer;
use rodio::{Decoder, DeviceSinkBuilder, MixerDeviceSink, Player, Source};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::Cursor;
use std::path::PathBuf;
use std::sync::{atomic::Ordering::Relaxed, Arc};

/// Kinds of sounds. Each one has a volume of its own, for who plays the game and for scripts.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug, Default)]
#[serde(rename_all = "snake_case")]
pub enum Channel {
    #[default]
    Effects,
    Music,
    Voices,
    Ambience,
}

impl Channel {
    pub const ALL: [Channel; 4] = [Channel::Effects, Channel::Music, Channel::Voices, Channel::Ambience];

    /// Its name in scripts.
    pub fn code(self) -> &'static str {
        ["effects", "music", "voices", "ambience"][self as usize]
    }

    pub fn named(code: &str) -> Option<Channel> {
        Self::ALL.into_iter().find(|c| c.code() == code)
    }

    pub fn label(self) -> String {
        match self {
            Channel::Effects => tr!("Effects", "Efeitos"),
            Channel::Music => tr!("Music", "Música"),
            Channel::Voices => tr!("Voices", "Vozes"),
            Channel::Ambience => tr!("Ambience", "Ambiente"),
        }
    }
}

/// Where the sound goes: the computer's output, or a mixer read by someone else (a WAV file
/// with `CRYO_AUDIO_CAPTURE=file.wav`, or a test).
enum Output {
    Device(MixerDeviceSink),
    Mixer(Mixer),
}

impl Output {
    fn mixer(&self) -> &Mixer {
        match self {
            Output::Device(d) => d.mixer(),
            Output::Mixer(m) => m,
        }
    }

    fn rate(&self) -> rodio::SampleRate {
        match self {
            Output::Device(d) => d.config().sample_rate(),
            Output::Mixer(_) => RATE,
        }
    }
}

const RATE: rodio::SampleRate = rodio::SampleRate::new(44_100).unwrap();

/// A sound effect that is playing.
struct Effect {
    id: u64,
    way: Way,
    dials: Arc<Dials>,
}

/// How a sound effect is played.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Way {
    pub volume: f32,
    /// 1 is the sound as it is, 2 twice as fast and an octave higher.
    pub pitch: f32,
    /// It starts again when it ends.
    pub looped: bool,
    pub channel: Channel,
    /// Where it comes from. Without a place it is the same everywhere.
    pub place: Option<Vec3>,
    /// The object that it goes along with.
    pub on: Option<u64>,
    /// How far from its place it is half as loud.
    pub reach: f32,
    /// Whether it echoes where the place that is heard does (what belongs to the screen does not).
    pub echoes: bool,
    /// Seconds of its beginning that are left out: as when it began that long ago.
    pub skip: f32,
    /// The clip of the Timeline that it is part of.
    pub clip: Option<usize>,
}

impl Default for Way {
    fn default() -> Self {
        Way { volume: 1.0, pitch: 1.0, looped: false, channel: Channel::Effects, place: None, on: None, reach: REACH, echoes: true, skip: 0.0, clip: None }
    }
}

impl Way {
    /// How a sound that goes along with an object is played (if there is one).
    pub fn from(scene: &crate::scene::Scene, on: Option<u64>) -> Way {
        let on = on.filter(|id| scene.get(*id).is_some());
        Way { on, place: on.map(|id| scene.world_matrix(id).w_axis.truncate()), ..Default::default() }
    }
}

/// How far from its place a sound is half as loud, when nothing else is said.
pub const REACH: f32 = 7.0;

/// How a sound of a place is heard: how loud, and from which side (-1 is the left, 1 the right).
fn heard(place: Vec3, reach: f32, ear: &Mat4) -> (f32, f32) {
    let way = place - ear.w_axis.truncate();
    let d = way.length();
    // (the last hundredth is taken off all along, for it to end somewhere)
    let near = (1.0 / (1.0 + (d / reach.max(0.01)).powi(2)) - 0.01).max(0.0) / 0.99;
    // what goes through the head goes from side to side little by little
    (near, way.dot(ear.x_axis.truncate().normalize_or(Vec3::X)) / (d + 0.3))
}

/// The volume of a channel as scripts change it.
#[derive(Clone, Copy)]
struct Fader {
    now: f32,
    to: f32,
    /// How much it changes in a second.
    speed: f32,
}

pub struct Audio {
    /// The music of the game: its file and volume.
    pub tune: Option<(String, f32)>,
    /// What was played and changed, kept when somebody else shows this game too.
    pub diary: Option<Vec<Event>>,
    project_dir: PathBuf,
    sink: Option<Output>,
    desk: Option<Desk>,
    tried: bool,
    files: HashMap<String, Arc<[u8]>>,
    playing: Vec<Effect>,
    last_id: u64,
    music: Option<(Player, f32)>,
    /// The main menu's own music; the game's waits, paused, until it ends.
    menu_music: Option<(Player, f32)>,
    /// The sound track of the video cutscene on screen.
    film: Option<Player>,
    pub volume: f32,
    /// The player's volumes (settings): of everything, and of each channel.
    mix: (f32, [f32; 4]),
    faders: [Fader; 4],
    /// Who hears: the cameras of the game.
    ears: Vec<Mat4>,
    /// How the place where they are echoes.
    room: Echoes,
    /// Why there is no sound, once.
    warning: Option<String>,
    /// How many sounds were triggered (useful for tests and debugging).
    pub played: usize,
}

impl Audio {
    pub fn new(project_dir: PathBuf) -> Self {
        Audio {
            tune: None,
            diary: None,
            project_dir,
            sink: None,
            desk: None,
            tried: false,
            files: HashMap::new(),
            playing: vec![],
            last_id: 0,
            music: None,
            menu_music: None,
            film: None,
            volume: 1.0,
            mix: (1.0, [1.0; 4]),
            faders: [Fader { now: 1.0, to: 1.0, speed: 0.0 }; 4],
            ears: vec![],
            room: Echoes::default(),
            warning: None,
            played: 0,
        }
    }

    /// Opens the sound output the first time it is needed.
    fn open(&mut self) {
        if self.sink.is_some() || std::mem::replace(&mut self.tried, true) {
            return;
        }
        // CRYO_AUDIO_CAPTURE=out.wav: what the game would play is written to a file, in real
        // time (for testing sound on computers without a sound card)
        if let Ok(path) = std::env::var("CRYO_AUDIO_CAPTURE") {
            return self.attach(Output::Mixer(capture_to_file(PathBuf::from(path))));
        }
        match DeviceSinkBuilder::open_default_sink() {
            Ok(mut s) => {
                s.log_on_drop(false);
                self.attach(Output::Device(s));
            }
            Err(e) => self.warning = Some(tr!("audio output unavailable ({e}); the game continues without sound", "sem saída de áudio ({e}); o jogo continua sem som")),
        }
    }

    fn attach(&mut self, output: Output) {
        let (desk, bus) = crate::bus::bus(output.rate());
        output.mixer().add(bus);
        (self.sink, self.desk) = (Some(output), Some(desk));
    }

    /// Why there is no sound, the first time that it is asked.
    pub fn take_warning(&mut self) -> Option<String> {
        self.warning.take()
    }

    fn bytes(&mut self, rel: &str) -> Result<Arc<[u8]>, String> {
        if let Some(b) = self.files.get(rel) {
            return Ok(b.clone());
        }
        let data = std::fs::read(self.project_dir.join(rel))
            .map_err(|e| tr!("could not read sound `{rel}` ({e})", "não foi possível ler o som `{rel}` ({e})"))?;
        let data: Arc<[u8]> = Arc::from(data);
        self.files.insert(rel.to_string(), data.clone());
        Ok(data)
    }

    /// An Audio whose sound is mixed into the returned source instead of a sound card (tests).
    #[cfg(test)]
    pub fn with_mixer(project_dir: PathBuf) -> (Audio, rodio::mixer::MixerSource) {
        let (mixer, source) = rodio::mixer::mixer(std::num::NonZero::new(2).unwrap(), RATE);
        let mut a = Audio::new(project_dir);
        a.attach(Output::Mixer(mixer));
        (a, source)
    }

    /// Plays once a sound of the screen: menus, buttons.
    pub fn play(&mut self, rel: &str, volume: f32) -> Result<u64, String> {
        self.start(rel, Way { volume, echoes: false, ..Default::default() })
    }

    /// Plays a sound effect in some way. Returns its number, for the functions that change it.
    pub fn play_as(&mut self, rel: &str, way: Way) -> Result<u64, String> {
        let told = self.diary.is_some().then(|| way.clone());
        let key = self.start(rel, way)?;
        if let Some(way) = told {
            self.note(Event::Sound { key, file: rel.into(), way });
        }
        Ok(key)
    }

    fn note(&mut self, what: Event) {
        self.diary.iter_mut().for_each(|d| d.push(what.clone()));
    }

    fn start(&mut self, rel: &str, way: Way) -> Result<u64, String> {
        let data = self.bytes(rel)?;
        self.played += 1;
        self.last_id += 1;
        self.open();
        let Some(desk) = &self.desk else { return Ok(self.last_id) };
        let invalid = |e| tr!("invalid sound `{rel}` ({e})", "som inválido `{rel}` ({e})");
        let skip = std::time::Duration::from_secs_f32(way.skip.clamp(0.0, 3600.0));
        let source: Box<dyn Source + Send> = if way.looped {
            Box::new(Decoder::new_looped(Cursor::new(data)).map_err(invalid)?.skip_duration(skip))
        } else {
            Box::new(Decoder::new(Cursor::new(data)).map_err(invalid)?.skip_duration(skip))
        };
        let effect = Effect { id: self.last_id, way, dials: Default::default() };
        self.turn(&effect);
        desk.play(source, effect.dials.clone(), effect.way.place.is_some(), effect.way.looped);
        self.playing.retain(|p| !p.dials.ended.load(Relaxed));
        self.playing.push(effect);
        // too many at once: the ones that are heard the least go, and those that repeat are not counted,
        // for they are of the place
        if self.playing.iter().filter(|p| !p.way.looped).count() > 48 {
            let level = |p: &Effect| p.dials.level.iter().map(|d| d.get()).sum::<f32>();
            let least = self.playing.iter().filter(|p| !p.way.looped).min_by(|a, b| level(a).total_cmp(&level(b))).map(|p| p.id);
            self.stop_some(|p| Some(p.id) == least);
        }
        Ok(self.last_id)
    }

    /// The volume of a channel, with everything that changes it.
    fn level(&self, channel: Channel) -> f32 {
        let c = channel as usize;
        self.volume * self.mix.0 * self.mix.1[c] * self.faders[c].now
    }

    /// Turns the dials of a sound to how it is to be heard now.
    fn turn(&self, p: &Effect) {
        let level = (p.way.volume * self.level(p.way.channel)).clamp(0.0, 4.0);
        // (music is not something that happens in the place)
        let echo = if p.way.echoes && p.way.channel != Channel::Music { self.room.amount } else { 0.0 };
        p.dials.pitch.set(p.way.pitch.clamp(0.05, 8.0));
        p.dials.aim(match p.way.place {
            None => [level, level, level * echo],
            Some(place) => {
                let here = [Mat4::IDENTITY];
                let ears = if self.ears.is_empty() { &here[..] } else { &self.ears };
                let (near, side) = ears.iter().map(|ear| heard(place, p.way.reach, ear)).max_by(|a, b| a.0.total_cmp(&b.0)).unwrap();
                // equal power: as loud on a side as in the middle. Of what is far, the echo is what is left
                let turn = (side + 1.0) * std::f32::consts::FRAC_PI_4;
                let level = level * std::f32::consts::SQRT_2;
                [level * near * turn.cos(), level * near * turn.sin(), level * near.sqrt() * echo]
            }
        });
    }

    fn turn_all(&mut self) {
        self.playing.retain(|p| !p.dials.ended.load(Relaxed));
        self.playing.iter().for_each(|p| self.turn(p));
        let music = self.level(Channel::Music).clamp(0.0, 4.0);
        for (p, v) in self.music.iter().chain(&self.menu_music) {
            p.set_volume((v * music).clamp(0.0, 4.0));
        }
        if let Some(p) = &self.film {
            p.set_volume((self.volume * self.mix.0).clamp(0.0, 4.0));
        }
    }

    /// What changes from a frame to the next: who hears and how it echoes there, and where the objects
    /// with sounds are (of one that is gone, the sound ends where it was).
    pub fn update(&mut self, dt: f32, ears: Vec<Mat4>, room: Echoes, place: impl Fn(u64) -> Option<Vec3>) {
        if let Some(desk) = &self.desk {
            // (where nothing echoes, what still does ends as it was)
            if room.amount > 0.0 {
                desk.room.seconds.set(room.seconds);
                desk.room.soft.set(room.soft);
            }
        }
        (self.ears, self.room) = (ears, room);
        for f in &mut self.faders {
            f.now += (f.to - f.now).clamp(-f.speed * dt, f.speed * dt);
        }
        for p in &mut self.playing {
            p.way.place = p.way.on.and_then(&place).or(p.way.place);
        }
        self.turn_all();
    }

    pub fn is_playing(&self, id: u64) -> bool {
        self.playing.iter().any(|p| p.id == id && !p.dials.ended.load(Relaxed))
    }

    /// Whether what is played goes anywhere.
    pub fn has_output(&self) -> bool {
        self.sink.is_some()
    }

    pub fn way(&self, id: u64) -> Option<&Way> {
        self.playing.iter().find(|p| p.id == id).map(|p| &p.way)
    }

    /// Changes how a sound plays, while it does.
    pub fn change(&mut self, id: u64, change: impl FnOnce(&mut Way)) {
        if let Some(i) = self.playing.iter().position(|p| p.id == id) {
            change(&mut self.playing[i].way);
            self.turn(&self.playing[i]);
            self.note(Event::Change { key: id, way: self.playing[i].way.clone() });
        }
    }

    pub fn stop(&mut self, id: u64) {
        self.stop_some(|p| p.id == id);
        self.note(Event::Stop { key: id });
    }

    /// Ends the sounds that a clip of the Timeline started.
    pub fn stop_clip(&mut self, clip: usize) {
        self.stop_some(|p| p.way.clip == Some(clip));
        self.note(Event::StopClip { clip });
    }

    fn stop_some(&mut self, which: impl Fn(&Effect) -> bool) {
        self.playing.retain(|p| {
            let goes = which(p);
            if goes {
                p.dials.stop.store(true, Relaxed);
            }
            !goes
        });
    }

    /// Changes the volume of a channel, for scripts: at once, or in some seconds.
    pub fn set_channel(&mut self, channel: Channel, volume: f32, seconds: f32) {
        self.note(Event::Channel { channel, volume, seconds });
        let f = &mut self.faders[channel as usize];
        f.to = volume.clamp(0.0, 2.0);
        f.speed = (f.to - f.now).abs() / seconds.max(1e-3);
        if seconds <= 0.0 {
            f.now = f.to;
            self.turn_all();
        }
    }

    /// Plays looping music (replaces the previous track).
    pub fn music(&mut self, rel: &str, volume: f32) -> Result<(), String> {
        let track = self.looped(rel, volume)?;
        if let (Some((p, _)), true) = (&track, self.menu_music.is_some()) {
            p.pause(); // heard when the menu closes
        }
        self.music = track;
        self.tune = Some((rel.to_string(), volume));
        Ok(())
    }

    /// Plays the main menu's music over the game's, which pauses until `stop_menu_music`.
    pub fn play_menu_music(&mut self, rel: &str, volume: f32) -> Result<(), String> {
        self.menu_music = self.looped(rel, volume)?;
        if let Some((p, _)) = &self.music {
            p.pause();
        }
        Ok(())
    }

    /// Ends the menu's music; the game's goes on from where it was.
    pub fn stop_menu_music(&mut self) {
        if self.menu_music.take().is_some() {
            if let Some((p, _)) = &self.music {
                p.play();
            }
        }
    }

    fn looped(&mut self, rel: &str, volume: f32) -> Result<Option<(Player, f32)>, String> {
        let data = self.bytes(rel)?;
        self.played += 1;
        self.open();
        let Some(sink) = &self.sink else { return Ok(None) };
        let source =
            Decoder::new_looped(Cursor::new(data)).map_err(|e| tr!("invalid music `{rel}` ({e})", "música inválida `{rel}` ({e})"))?;
        let (player, queue_rx) = Player::new();
        player.set_volume((volume * self.level(Channel::Music)).clamp(0.0, 4.0));
        player.append(source);
        sink.mixer().add(queue_rx);
        Ok(Some((player, volume)))
    }

    /// Plays the sound track of a video cutscene (a WAV in memory); replaces the previous one.
    pub fn play_film(&mut self, wav: Vec<u8>) -> Result<(), String> {
        self.played += 1;
        self.film = None;
        self.open();
        let Some(sink) = &self.sink else { return Ok(()) };
        let source = Decoder::new(Cursor::new(wav)).map_err(|e| tr!("invalid sound track in the video ({e})", "trilha de som inválida no vídeo ({e})"))?;
        let (player, queue_rx) = Player::new();
        player.set_volume((self.volume * self.mix.0).clamp(0.0, 4.0));
        player.append(source);
        sink.mixer().add(queue_rx);
        self.film = Some(player);
        Ok(())
    }

    /// Sets the script-controlled master volume (0..=2) and updates all playing sounds immediately.
    pub fn set_volume(&mut self, volume: f32) {
        self.volume = volume.clamp(0.0, 2.0);
        self.turn_all();
    }

    /// Applies the player's volumes (0 to 1; the channels in the order of `Channel::ALL`) to what is
    /// playing and to what plays next.
    pub fn set_mix(&mut self, all: f32, channels: [f32; 4]) {
        let mix = (all.clamp(0.0, 1.0), channels.map(|v| v.clamp(0.0, 1.0)));
        if mix != self.mix {
            self.mix = mix;
            self.turn_all();
        }
    }

    pub fn stop_film(&mut self) {
        self.film = None;
    }

    pub fn stop_music(&mut self) {
        self.music = None;
        self.tune = None;
    }

    pub fn stop_all(&mut self) {
        self.note(Event::Silence);
        self.stop_music();
        self.menu_music = None;
        self.film = None;
        self.stop_some(|_| true);
    }

    pub fn set_paused(&mut self, paused: bool) {
        // under the menu's music the game's stays paused
        let music = if self.menu_music.is_some() { &self.menu_music } else { &self.music };
        self.playing.iter().for_each(|p| p.dials.paused.store(paused, Relaxed));
        for p in music.iter().map(|m| &m.0).chain(&self.film) {
            if paused {
                p.pause();
            } else {
                p.play();
            }
        }
    }
}

/// A mixer whose sound is written to a WAV file (stereo, 16-bit, 44.1 kHz) at the pace of
/// a real sound card, by a thread of its own.
fn capture_to_file(path: PathBuf) -> Mixer {
    use std::io::Write;
    let (mixer, mut source) = rodio::mixer::mixer(std::num::NonZero::new(2).unwrap(), RATE);
    std::thread::spawn(move || {
        let Ok(mut f) = std::fs::File::create(&path) else { return };
        // a header for a long file: readers stop at the real end
        let mut h = Vec::with_capacity(44);
        h.extend_from_slice(b"RIFF");
        h.extend_from_slice(&u32::MAX.to_le_bytes());
        h.extend_from_slice(b"WAVEfmt ");
        h.extend_from_slice(&16u32.to_le_bytes());
        h.extend_from_slice(&1u16.to_le_bytes());
        h.extend_from_slice(&2u16.to_le_bytes());
        h.extend_from_slice(&44_100u32.to_le_bytes());
        h.extend_from_slice(&(44_100u32 * 4).to_le_bytes());
        h.extend_from_slice(&4u16.to_le_bytes());
        h.extend_from_slice(&16u16.to_le_bytes());
        h.extend_from_slice(b"data");
        h.extend_from_slice(&(u32::MAX - 44).to_le_bytes());
        if f.write_all(&h).is_err() {
            return;
        }
        let start = std::time::Instant::now();
        let mut frames: u64 = 0;
        // at most ten minutes, so a forgotten capture cannot fill the disk
        while frames < 44_100 * 600 {
            let due = (start.elapsed().as_secs_f64() * 44_100.0) as u64;
            if due <= frames {
                std::thread::sleep(std::time::Duration::from_millis(5));
                continue;
            }
            let mut buf = Vec::with_capacity(((due - frames) * 4) as usize);
            for _ in frames..due {
                for _ in 0..2 {
                    let v = source.next().unwrap_or(0.0).clamp(-1.0, 1.0);
                    buf.extend_from_slice(&((v * 32767.0) as i16).to_le_bytes());
                }
            }
            frames = due;
            if f.write_all(&buf).and_then(|_| f.flush()).is_err() {
                return;
            }
        }
    });
    mixer
}

/// Generates a WAV file (mono, 16-bit) from a wave function — used for the sample sounds.
pub fn synth_wav(seconds: f32, f: impl Fn(f32) -> f32) -> Vec<u8> {
    let rate = 44_100u32;
    let n = (seconds * rate as f32) as u32;
    let mut out = Vec::with_capacity(44 + n as usize * 2);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + n * 2).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(rate * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&(n * 2).to_le_bytes());
    for i in 0..n {
        let t = i as f32 / rate as f32;
        let s = (f(t).clamp(-1.0, 1.0) * 30_000.0) as i16;
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_wav_is_decodable() {
        let wav = synth_wav(0.1, |t| (t * 440.0 * std::f32::consts::TAU).sin());
        assert_eq!(&wav[..4], b"RIFF");
        let dec = Decoder::new(Cursor::new(wav)).expect("valid WAV");
        assert_eq!(dec.count(), 4410);
    }

    fn rms(source: &mut impl Iterator<Item = f32>, samples: usize) -> f32 {
        let mut sum = 0.0;
        for _ in 0..samples {
            let v = source.next().unwrap_or(0.0);
            sum += v * v;
        }
        (sum / samples as f32).sqrt()
    }

    #[test]
    fn every_bundled_sound_decodes_and_is_heard() {
        // the free sounds (Kenney, CC0) and the example games' generated ones
        let mut checked = 0;
        for (rel, bytes) in crate::free_assets::FILES {
            if !(rel.ends_with(".wav") || rel.ends_with(".ogg")) {
                continue;
            }
            let dec = Decoder::new(Cursor::new(bytes.to_vec())).unwrap_or_else(|e| panic!("{rel}: {e}"));
            use rodio::Source;
            let rate = dec.sample_rate().get() as f32;
            let ch = dec.channels().get() as f32;
            let samples: Vec<f32> = dec.collect();
            let secs = samples.len() as f32 / rate / ch;
            let loud = (samples.iter().map(|v| v * v).sum::<f32>() / samples.len().max(1) as f32).sqrt();
            assert!(secs > 0.03 && secs < 20.0, "{rel}: {secs} s");
            assert!(loud > 0.003, "{rel} is silent ({loud})");
            checked += 1;
        }
        assert!(checked >= 14);
    }

    #[test]
    fn sounds_reach_the_mix_with_the_players_volumes() {
        let dir = std::env::temp_dir().join(format!("cryo_audio_{}", std::process::id()));
        std::fs::create_dir_all(dir.join("sounds")).unwrap();
        crate::free_assets::write(&dir).unwrap();
        std::fs::write(dir.join("sounds/tone.wav"), synth_wav(2.0, |t| (t * 440.0 * std::f32::consts::TAU).sin() * 0.5)).unwrap();
        let (mut a, mut out) = Audio::with_mixer(dir.clone());
        // nothing playing: silence
        assert!(rms(&mut out, 4410) < 1e-4);
        // a menu click and the level-up jingle are heard
        a.play("sounds/ui_click3.wav", 1.0).unwrap();
        assert_eq!(a.take_warning(), None);
        assert!(rms(&mut out, 8820) > 0.01, "the click is heard");
        a.play("sounds/jingle_level_up.ogg", 1.0).unwrap();
        assert!(rms(&mut out, 44_100) > 0.01, "the jingle is heard");
        // music at full, then the music slider at zero silences it
        a.stop_all();
        a.music("sounds/tone.wav", 1.0).unwrap();
        let full = rms(&mut out, 8820);
        assert!(full > 0.2, "music: {full}");
        a.set_mix(1.0, [1.0, 0.0, 1.0, 1.0]);
        let _ = rms(&mut out, 2205); // the change lands at the next block
        assert!(rms(&mut out, 8820) < 0.01, "the music slider silences music");
        // the main menu's music covers the game's, which comes back when the menu closes
        a.stop_all();
        a.set_mix(1.0, [1.0; 4]);
        std::fs::write(dir.join("sounds/quiet.wav"), synth_wav(2.0, |_| 0.0)).unwrap();
        a.music("sounds/tone.wav", 1.0).unwrap();
        a.play_menu_music("sounds/quiet.wav", 1.0).unwrap();
        let _ = rms(&mut out, 2205);
        assert!(rms(&mut out, 8820) < 0.01, "only the menu's music is heard");
        a.set_paused(true);
        a.set_paused(false);
        assert!(rms(&mut out, 8820) < 0.01, "pausing and going on does not mix them");
        a.stop_menu_music();
        let _ = rms(&mut out, 2205);
        assert!(rms(&mut out, 8820) > 0.2, "the game's music is back");
        // music the game starts while the menu is open waits for it too
        a.play_menu_music("sounds/quiet.wav", 1.0).unwrap();
        a.music("sounds/tone.wav", 1.0).unwrap();
        let _ = rms(&mut out, 2205);
        assert!(rms(&mut out, 8820) < 0.01);
        a.stop_menu_music();
        let _ = rms(&mut out, 2205);
        assert!(rms(&mut out, 8820) > 0.2);
        // the effects slider at half: an effect is quieter than at full
        a.stop_all();
        a.set_mix(1.0, [1.0; 4]);
        a.play("sounds/tone.wav", 1.0).unwrap();
        let loud = rms(&mut out, 8820);
        a.stop_all();
        a.set_mix(1.0, [0.5, 1.0, 1.0, 1.0]);
        a.play("sounds/tone.wav", 1.0).unwrap();
        let half = rms(&mut out, 8820);
        assert!(half < loud * 0.7 && half > loud * 0.3, "half volume: {half} vs {loud}");
        // from the middle of it on, and after its end
        a.set_mix(1.0, [1.0; 4]);
        std::fs::write(dir.join("sounds/late.wav"), synth_wav(2.0, |t| if t < 1.0 { 0.0 } else { (t * 440.0 * std::f32::consts::TAU).sin() * 0.5 })).unwrap();
        for (skip, heard) in [(0.0, false), (1.1, true), (2.5, false)] {
            a.stop_all();
            let _ = rms(&mut out, 2205);
            a.play_as("sounds/late.wav", Way { skip, ..Default::default() }).unwrap();
            assert_eq!(rms(&mut out, 8820) > 0.2, heard, "{skip}");
        }
        // a missing file is an error, not a crash
        assert!(a.play("sounds/none.wav", 1.0).is_err());
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn stereo_panning_and_live_volume_update_playing_sounds() {
        let dir = std::env::temp_dir().join(format!("cryo_pan_{}", std::process::id()));
        std::fs::create_dir_all(dir.join("sounds")).unwrap();
        std::fs::write(
            dir.join("sounds/tone.wav"),
            synth_wav(2.0, |t| (t * 440.0 * std::f32::consts::TAU).sin() * 0.5),
        )
        .unwrap();
        let (mut a, mut out) = Audio::with_mixer(dir.clone());
        let channel_rms = |src: &mut rodio::mixer::MixerSource, frames: usize| -> (f32, f32) {
            let (mut sl, mut sr) = (0.0f32, 0.0f32);
            for _ in 0..frames {
                let l = src.next().unwrap_or(0.0);
                let r = src.next().unwrap_or(0.0);
                sl += l * l;
                sr += r * r;
            }
            ((sl / frames as f32).sqrt(), (sr / frames as f32).sqrt())
        };

        let far = |x: f32| Way { place: Some(Vec3::X * x), reach: 1e4, ..Default::default() };

        // Hard left pan (-1.0): left channel loud, right channel silent
        a.play_as("sounds/tone.wav", far(-100.0)).unwrap();
        let (l, r) = channel_rms(&mut out, 4410);
        assert!(l > 0.2 && r < 0.01, "hard left pan failed: L={l}, R={r}");

        // Hard right pan (+1.0): right channel loud, left channel silent
        a.stop_all();
        let _ = channel_rms(&mut out, 4410); // (what stops fades out)
        a.play_as("sounds/tone.wav", far(100.0)).unwrap();
        let (l, r) = channel_rms(&mut out, 4410);
        assert!(r > 0.2 && l < 0.01, "hard right pan failed: L={l}, R={r}");

        // Live script volume update (`set_volume(0.0)`) silences already-playing SFX at once
        a.set_volume(0.0);
        let _ = channel_rms(&mut out, 4410);
        let (l, r) = channel_rms(&mut out, 4410);
        assert!(l < 0.01 && r < 0.01, "set_volume(0.0) did not silence playing SFX: L={l}, R={r}");

        std::fs::remove_dir_all(dir).ok();
    }
}
