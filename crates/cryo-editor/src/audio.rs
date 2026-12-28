//! Audio: sound effects and music (.wav, .ogg, .mp3) through rodio.

use rodio::mixer::Mixer;
use rodio::{Decoder, DeviceSinkBuilder, MixerDeviceSink, Player, Source};
use std::collections::HashMap;
use std::io::Cursor;
use std::path::PathBuf;
use std::sync::Arc;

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
}

/// A sound effect that is playing.
struct Effect {
    player: Player,
    way: Way,
}

/// How a sound effect is played.
#[derive(Clone, Copy)]
pub struct Way {
    pub volume: f32,
    /// From -1 (left) to 1 (right).
    pub pan: f32,
    /// Seconds of its beginning that are left out: as when it began that long ago.
    pub skip: f32,
    /// The clip of the Timeline that it is part of.
    pub clip: Option<usize>,
}

impl Default for Way {
    fn default() -> Self {
        Way { volume: 1.0, pan: 0.0, skip: 0.0, clip: None }
    }
}

pub struct Audio {
    project_dir: PathBuf,
    sink: Option<Output>,
    tried: bool,
    files: HashMap<String, Arc<[u8]>>,
    playing: Vec<Effect>,
    music: Option<(Player, f32)>,
    /// The main menu's own music; the game's waits, paused, until it ends.
    menu_music: Option<(Player, f32)>,
    /// The sound track of the video cutscene on screen.
    film: Option<Player>,
    pub volume: f32,
    /// The player's volumes (settings): all, music, effects.
    mix: [f32; 3],
    /// How many sounds were triggered (useful for tests and debugging).
    pub played: usize,
}

/// Frame-aligned equal-power stereo panner that downmixes any source to mono and routes it
/// across Left/Right channels with exact stereo span alignment.
struct StereoPan<I> {
    input: I,
    gains: [f32; 2],
    ch_out: usize,
    sample: Option<f32>,
}

impl<I: rodio::Source> StereoPan<I> {
    fn new(input: I, pan: f32) -> Self {
        let theta = (pan.clamp(-1.0, 1.0) + 1.0) * std::f32::consts::FRAC_PI_4;
        let gains = [theta.cos() * std::f32::consts::SQRT_2, theta.sin() * std::f32::consts::SQRT_2];
        StereoPan { input, gains, ch_out: 2, sample: None }
    }
}

impl<I: rodio::Source> Iterator for StereoPan<I> {
    type Item = rodio::Sample;

    fn next(&mut self) -> Option<Self::Item> {
        if self.ch_out >= 2 {
            self.ch_out = 0;
            let in_ch = self.input.channels().get().max(1) as usize;
            let mut sum = 0.0f32;
            let mut got = 0usize;
            for _ in 0..in_ch {
                if let Some(s) = self.input.next() {
                    sum += s;
                    got += 1;
                }
            }
            self.sample = (got > 0).then(|| sum / got as f32);
        }
        let s = self.sample? * self.gains[self.ch_out];
        self.ch_out += 1;
        Some(s)
    }
}

impl<I: rodio::Source> rodio::Source for StereoPan<I> {
    fn current_span_len(&self) -> Option<usize> {
        let in_ch = self.input.channels().get().max(1) as usize;
        self.input.current_span_len().map(|n| (n / in_ch) * 2)
    }
    fn channels(&self) -> rodio::ChannelCount {
        rodio::ChannelCount::new(2).unwrap()
    }
    fn sample_rate(&self) -> rodio::SampleRate {
        self.input.sample_rate()
    }
    fn total_duration(&self) -> Option<std::time::Duration> {
        self.input.total_duration()
    }
}

impl Audio {
    pub fn new(project_dir: PathBuf) -> Self {
        Audio {
            project_dir,
            sink: None,
            tried: false,
            files: HashMap::new(),
            playing: vec![],
            music: None,
            menu_music: None,
            film: None,
            volume: 1.0,
            mix: [1.0; 3],
            played: 0,
        }
    }

    /// Opens the sound output the first time it is needed.
    fn open(&mut self) -> Result<(), String> {
        if self.sink.is_none() && !self.tried {
            self.tried = true;
            // CRYO_AUDIO_CAPTURE=out.wav: what the game would play is written to a file, in real
            // time (for testing sound on computers without a sound card)
            if let Ok(path) = std::env::var("CRYO_AUDIO_CAPTURE") {
                self.sink = Some(Output::Mixer(capture_to_file(PathBuf::from(path))));
                return Ok(());
            }
            match DeviceSinkBuilder::open_default_sink() {
                Ok(mut s) => {
                    s.log_on_drop(false);
                    self.sink = Some(Output::Device(s));
                }
                Err(e) => return Err(tr!("audio output unavailable ({e}); the game continues without sound", "sem saída de áudio ({e}); o jogo continua sem som")),
            }
        }
        Ok(())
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
        let (mixer, source) = rodio::mixer::mixer(std::num::NonZero::new(2).unwrap(), std::num::NonZero::new(44_100).unwrap());
        let mut a = Audio::new(project_dir);
        a.sink = Some(Output::Mixer(mixer));
        a.tried = true;
        (a, source)
    }

    /// Plays a sound effect once. Returns a (non-fatal) warning if there is no sound output.
    pub fn play(&mut self, rel: &str, volume: f32) -> Result<Option<String>, String> {
        self.play_as(rel, Way { volume, ..Default::default() })
    }

    /// Plays a sound effect in some way.
    pub fn play_as(&mut self, rel: &str, way: Way) -> Result<Option<String>, String> {
        let data = self.bytes(rel)?;
        self.played += 1;
        let warn = self.open().err();
        let Some(sink) = &self.sink else { return Ok(warn) };
        let source = Decoder::new(Cursor::new(data)).map_err(|e| tr!("invalid sound `{rel}` ({e})", "som inválido `{rel}` ({e})"))?;
        let source = source.skip_duration(std::time::Duration::from_secs_f32(way.skip.clamp(0.0, 3600.0)));
        let (player, queue_rx) = Player::new();
        player.set_volume((way.volume * self.volume * self.mix[0] * self.mix[2]).clamp(0.0, 4.0));
        if way.pan.abs() > 1e-3 {
            // (equal power: as loud on a side as in the middle)
            player.append(StereoPan::new(source, way.pan));
        } else {
            player.append(source);
        }
        sink.mixer().add(queue_rx);
        self.playing.retain(|p| !p.player.empty());
        if self.playing.len() > 48 {
            self.playing.remove(0);
        }
        self.playing.push(Effect { player, way });
        Ok(warn)
    }

    /// Ends the sounds that a clip of the Timeline started.
    pub fn stop_clip(&mut self, clip: usize) {
        self.playing.retain(|p| p.way.clip != Some(clip));
    }

    /// Plays looping music (replaces the previous track).
    pub fn music(&mut self, rel: &str, volume: f32) -> Result<Option<String>, String> {
        let (track, warn) = self.looped(rel, volume)?;
        if let (Some((p, _)), true) = (&track, self.menu_music.is_some()) {
            p.pause(); // heard when the menu closes
        }
        self.music = track;
        Ok(warn)
    }

    /// Plays the main menu's music over the game's, which pauses until `stop_menu_music`.
    pub fn play_menu_music(&mut self, rel: &str, volume: f32) -> Result<Option<String>, String> {
        let (track, warn) = self.looped(rel, volume)?;
        self.menu_music = track;
        if let Some((p, _)) = &self.music {
            p.pause();
        }
        Ok(warn)
    }

    /// Ends the menu's music; the game's goes on from where it was.
    pub fn stop_menu_music(&mut self) {
        if self.menu_music.take().is_some() {
            if let Some((p, _)) = &self.music {
                p.play();
            }
        }
    }

    fn looped(&mut self, rel: &str, volume: f32) -> Result<(Option<(Player, f32)>, Option<String>), String> {
        let data = self.bytes(rel)?;
        self.played += 1;
        let warn = self.open().err();
        let Some(sink) = &self.sink else { return Ok((None, warn)) };
        let source =
            Decoder::new_looped(Cursor::new(data)).map_err(|e| tr!("invalid music `{rel}` ({e})", "música inválida `{rel}` ({e})"))?;
        let (player, queue_rx) = Player::new();
        player.set_volume((volume * self.volume * self.mix[0] * self.mix[1]).clamp(0.0, 4.0));
        player.append(source);
        sink.mixer().add(queue_rx);
        Ok((Some((player, volume)), warn))
    }

    /// Plays the sound track of a video cutscene (a WAV in memory); replaces the previous one.
    pub fn play_film(&mut self, wav: Vec<u8>) -> Result<(), String> {
        self.played += 1;
        self.film = None;
        let _ = self.open();
        let Some(sink) = &self.sink else { return Ok(()) };
        let source = Decoder::new(Cursor::new(wav)).map_err(|e| tr!("invalid sound track in the video ({e})", "trilha de som inválida no vídeo ({e})"))?;
        let (player, queue_rx) = Player::new();
        player.set_volume((self.volume * self.mix[0]).clamp(0.0, 4.0));
        player.append(source);
        sink.mixer().add(queue_rx);
        self.film = Some(player);
        Ok(())
    }

    /// Sets the script-controlled master volume (0..=2) and updates all playing sounds immediately.
    pub fn set_volume(&mut self, volume: f32) {
        self.volume = volume.clamp(0.0, 2.0);
        self.playing.retain(|p| !p.player.empty());
        let mix = self.mix;
        for p in &self.playing {
            p.player.set_volume((p.way.volume * self.volume * mix[0] * mix[2]).clamp(0.0, 4.0));
        }
        for (p, v) in self.music.iter().chain(&self.menu_music) {
            p.set_volume((v * self.volume * mix[0] * mix[1]).clamp(0.0, 4.0));
        }
        if let Some(p) = &self.film {
            p.set_volume((self.volume * mix[0]).clamp(0.0, 4.0));
        }
    }

    /// Applies the player's volumes (all, music, effects; 0 to 1) to what is playing and to
    /// what plays next.
    pub fn set_mix(&mut self, master: f32, music: f32, effects: f32) {
        let mix = [master.clamp(0.0, 1.0), music.clamp(0.0, 1.0), effects.clamp(0.0, 1.0)];
        if mix == self.mix {
            return;
        }
        self.mix = mix;
        self.playing.retain(|p| !p.player.empty());
        for p in &self.playing {
            p.player.set_volume((p.way.volume * self.volume * mix[0] * mix[2]).clamp(0.0, 4.0));
        }
        for (p, v) in self.music.iter().chain(&self.menu_music) {
            p.set_volume((v * self.volume * mix[0] * mix[1]).clamp(0.0, 4.0));
        }
        if let Some(p) = &self.film {
            p.set_volume((self.volume * mix[0]).clamp(0.0, 4.0));
        }
    }

    pub fn stop_film(&mut self) {
        self.film = None;
    }

    pub fn stop_music(&mut self) {
        self.music = None;
    }

    pub fn stop_all(&mut self) {
        self.music = None;
        self.menu_music = None;
        self.film = None;
        self.playing.clear();
    }

    pub fn set_paused(&mut self, paused: bool) {
        // under the menu's music the game's stays paused
        let music = if self.menu_music.is_some() { &self.menu_music } else { &self.music };
        for p in self.playing.iter().map(|e| &e.player).chain(music.iter().map(|m| &m.0)) {
            if paused {
                p.pause();
            } else {
                p.play();
            }
        }
        if let Some(p) = &self.film {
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
    let (mixer, mut source) = rodio::mixer::mixer(std::num::NonZero::new(2).unwrap(), std::num::NonZero::new(44_100).unwrap());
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
        assert!(a.play("sounds/ui_click3.wav", 1.0).unwrap().is_none());
        assert!(rms(&mut out, 8820) > 0.01, "the click is heard");
        a.play("sounds/jingle_level_up.ogg", 1.0).unwrap();
        assert!(rms(&mut out, 44_100) > 0.01, "the jingle is heard");
        // music at full, then the music slider at zero silences it
        a.stop_all();
        a.music("sounds/tone.wav", 1.0).unwrap();
        let full = rms(&mut out, 8820);
        assert!(full > 0.2, "music: {full}");
        a.set_mix(1.0, 0.0, 1.0);
        let _ = rms(&mut out, 2205); // the change lands at the next block
        assert!(rms(&mut out, 8820) < 0.01, "the music slider silences music");
        // the main menu's music covers the game's, which comes back when the menu closes
        a.stop_all();
        a.set_mix(1.0, 1.0, 1.0);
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
        a.set_mix(1.0, 1.0, 1.0);
        a.play("sounds/tone.wav", 1.0).unwrap();
        let loud = rms(&mut out, 8820);
        a.stop_all();
        a.set_mix(1.0, 1.0, 0.5);
        a.play("sounds/tone.wav", 1.0).unwrap();
        let half = rms(&mut out, 8820);
        assert!(half < loud * 0.7 && half > loud * 0.3, "half volume: {half} vs {loud}");
        // from the middle of it on, and after its end
        a.set_mix(1.0, 1.0, 1.0);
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

        // Hard left pan (-1.0): left channel loud, right channel silent
        a.play_as("sounds/tone.wav", Way { pan: -1.0, ..Default::default() }).unwrap();
        let (l, r) = channel_rms(&mut out, 4410);
        assert!(l > 0.2 && r < 0.01, "hard left pan failed: L={l}, R={r}");

        // Hard right pan (+1.0): right channel loud, left channel silent
        a.stop_all();
        a.play_as("sounds/tone.wav", Way { pan: 1.0, ..Default::default() }).unwrap();
        let (l, r) = channel_rms(&mut out, 4410);
        assert!(r > 0.2 && l < 0.01, "hard right pan failed: L={l}, R={r}");

        // Live script volume update (`set_volume(0.0)`) silences already-playing SFX immediately
        a.set_volume(0.0);
        let _ = channel_rms(&mut out, 1024);
        let (l, r) = channel_rms(&mut out, 4410);
        assert!(l < 0.01 && r < 0.01, "set_volume(0.0) did not silence playing SFX: L={l}, R={r}");

        std::fs::remove_dir_all(dir).ok();
    }
}
