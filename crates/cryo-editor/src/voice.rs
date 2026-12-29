//! Voices: a mouth that follows a recording, and a voice without words for the examples.

use crate::anim::{Action, Clip, Marker, Name, Property};
use crate::app::State;
use crate::audio::Channel;
use crate::runtime::{log, LogLevel};
use eframe::egui::{self, RichText};
use rodio::{Decoder, Source};
use std::f32::consts::{PI, TAU};
use std::io::Cursor;

/// How many times a second the loudness is looked at.
const LOOKS: f32 = 30.0;
/// A key is left out when the ones around it already put the mouth this close to it.
const CLOSE: f32 = 0.1;

/// How far a mouth opens while a recording plays, from 0 to 1, as keys (time, weight): as much as it
/// is loud, whatever its volume is.
pub fn mouth(sound: &[u8]) -> Result<Vec<(f32, f32)>, String> {
    let source = Decoder::new(Cursor::new(sound.to_vec())).map_err(|e| tr!("this sound cannot be read ({e})", "não foi possível ler este som ({e})"))?;
    let (channels, rate) = (source.channels().get() as usize, source.sample_rate().get() as f32);
    let window = ((rate / LOOKS) as usize).max(1) * channels;
    // what makes a mouth open is between these two: below there is rumble, and an "s" is above
    let (low, high) = (1.0 - (-TAU * 120.0 / rate).exp(), 1.0 - (-TAU * 2200.0 / rate).exp());
    let (mut slow, mut fast) = (vec![0.0; channels], vec![0.0; channels]);
    let (mut loud, mut sum) = (vec![], 0.0);
    for (i, x) in source.enumerate() {
        let c = i % channels;
        slow[c] += (x - slow[c]) * low;
        fast[c] += (x - slow[c] - fast[c]) * high;
        sum += fast[c] * fast[c];
        if (i + 1) % window == 0 {
            loud.push((sum / window as f32).sqrt());
            sum = 0.0;
        }
    }
    // the loudest is a mouth that is quite open, not a single shout among whispers
    let mut order: Vec<f32> = loud.iter().copied().filter(|x| x.is_finite()).collect();
    order.sort_by(f32::total_cmp);
    let most = order.last().copied().unwrap_or(0.0);
    let voiced = &order[order.partition_point(|x| *x < most * 0.1)..];
    let whole = voiced.get(voiced.len() * 9 / 10).copied().unwrap_or(0.0);
    if whole < 1e-4 {
        return Err(tr!("this sound is silent", "este som está em silêncio"));
    }
    let open: Vec<f32> = loud.iter().map(|x| ((x / whole - 0.08) / 0.92).clamp(0.0, 1.0).powf(0.7)).collect();
    // a mouth does not tremble, and is closed before and after
    let at = |i: isize| open.get(usize::try_from(i).unwrap_or(usize::MAX)).copied().unwrap_or(0.0);
    let calm = (-1..=open.len() as isize).map(|i| (((i as f32 + 0.5) / LOOKS).max(0.0), (at(i - 1) + 2.0 * at(i) + at(i + 1)) / 4.0));
    let mut calm: Vec<(f32, f32)> = calm.collect();
    calm[0].1 = 0.0;
    calm.push(((open.len() as f32 + 1.5) / LOOKS, 0.0));
    let mut keys = vec![calm[0]];
    simpler(&calm, &mut keys);
    Ok(keys)
}

/// Adds the last point of a line, and before it those that it cannot do without.
fn simpler(line: &[(f32, f32)], out: &mut Vec<(f32, f32)>) {
    let (a, b) = (line[0], line[line.len() - 1]);
    let off = |p: &(f32, f32)| (p.1 - (a.1 + (b.1 - a.1) * (p.0 - a.0) / (b.0 - a.0).max(1e-6))).abs();
    match (1..line.len().max(1) - 1).max_by(|i, k| off(&line[*i]).total_cmp(&off(&line[*k]))) {
        Some(i) if off(&line[i]) > CLOSE => {
            simpler(&line[..=i], out);
            simpler(&line[i..], out);
        }
        _ => out.push(b),
    }
}

/// Whether a morph has one of the names that programs give to the one that opens the mouth.
fn opens(name: &str) -> bool {
    let name = name.to_lowercase();
    let last = name.rsplit(['_', '.', ' ', '-']).next().unwrap_or_default();
    name.contains("open") && !name.contains("eye") || ["a", "aa", "ah", "jaw", "jawdrop"].contains(&last)
}

impl State {
    /// Asks which mouth follows a voice: a morph of the selected object, or of any other.
    pub fn mouth_menu(&mut self, ui: &mut egui::Ui) -> Option<(u64, Name)> {
        let mut faces: Vec<u64> = self.selected.into_iter().filter(|id| !self.morphs_now(*id).is_empty()).collect();
        if faces.is_empty() {
            let models: Vec<u64> = self.scene.entities.iter().filter(|e| e.mesh.as_ref().is_some_and(|m| m.model.is_some())).map(|e| e.id).collect();
            faces = models.into_iter().filter(|id| !self.morphs_now(*id).is_empty()).collect();
        }
        if faces.is_empty() {
            ui.label(tr!("No object of this scene has a model with morphs.", "Nenhum objeto desta cena tem um modelo com morphs."));
        }
        let mut picked = None;
        for id in faces {
            let name = self.scene.get(id).map(|e| e.name.clone()).unwrap_or_default();
            ui.label(RichText::new(name).strong());
            let mut morphs = self.morphs_now(id);
            morphs.sort_by_key(|(name, _)| !opens(name.text()));
            let likely: Vec<Name> = morphs.iter().map(|m| m.0).filter(|name| opens(name.text())).take(1).collect();
            let choice = ui.push_id(id, |ui| crate::anim_ui::morph_menu(ui, &morphs, &likely)).inner;
            picked = picked.or(choice.first().map(|name| (id, *name)));
        }
        picked
    }

    /// Gives a morph the keys that make it follow a sound that starts at an instant of a clip.
    pub fn follow_voice(&mut self, clip: &mut Clip, from: f32, sound: &str, who: u64, morph: Name) {
        let bytes = std::fs::read(self.project_dir.join(sound)).map_err(|e| e.to_string());
        let keys = match bytes.and_then(|b| mouth(&b)) {
            Ok(keys) => keys,
            Err(e) => return log(&mut self.logs, LogLevel::Error, format!("{sound}: {e}")),
        };
        let end = from + keys.last().map_or(0.0, |k| k.0);
        clip.duration = clip.duration.max((end * 10.0).ceil() / 10.0);
        let track = clip.track_mut(who, Property::Morph(morph));
        track.keys.retain(|k| k.t < from || k.t > end);
        for (t, weight) in &keys {
            track.set_key(from + t, [*weight, 0.0, 0.0]);
        }
        let name = self.scene.get(who).map(|e| e.name.clone()).unwrap_or_default();
        self.info(tr!("☺ {} of {name} follows {sound}: {} keys.", "☺ {} de {name} acompanha {sound}: {} chaves.", morph.text(), keys.len()));
    }
}

/// How much of each frequency there is in a sound of [`babble`]: where the mouth makes it louder.
fn sound_of(c: char) -> ([f32; 3], f32) {
    match c {
        'a' => ([800.0, 1200.0, 2500.0], 1.0),
        'e' => ([420.0, 1950.0, 2600.0], 0.75),
        'o' => ([450.0, 820.0, 2400.0], 0.9),
        'm' => ([240.0, 900.0, 2100.0], 0.14),
        _ => ([500.0, 1500.0, 2500.0], 0.0),
    }
}

/// A voice that says these sounds, each one for so many seconds: "a", "e", "o", "m" (a hum with the
/// mouth shut) or a space, which is silence. `pitch` is how high it is, in Hz. Returns a WAV file.
pub fn babble(sounds: &str, each: f32, pitch: f32) -> Vec<u8> {
    const TONES: usize = 26;
    let said: Vec<[f32; TONES]> = sounds
        .chars()
        .map(|c| {
            let (places, loud) = sound_of(c);
            std::array::from_fn(|n| {
                let hz = pitch * (n + 1) as f32;
                let shape: f32 = places.iter().zip([1.0, 0.6, 0.3]).map(|(at, size)| size / (1.0 + ((hz - at) / (60.0 + at * 0.08)).powi(2))).sum();
                loud * (shape + 0.03) / (1.0 + hz / 1500.0)
            })
        })
        .collect();
    let count = said.len();
    crate::audio::synth_wav(count as f32 * each, |t| {
        // each sound turns into the next one around the instant between them
        let along = t / each;
        let (i, k) = (along as usize, along.fract());
        let (now, next) = (said[i.min(count - 1)], said.get(i + 1).copied().unwrap_or([0.0; TONES]));
        let turn = ((k - 0.62) / 0.38).clamp(0.0, 1.0);
        let turn = turn * turn * (3.0 - 2.0 * turn);
        // the pitch goes up and down as it speaks
        let phase = TAU * pitch * t + 1.9 * (TAU * 0.9 * t).sin() + 0.35 * (TAU * 5.3 * t).sin();
        let voice: f32 = (0..TONES).map(|n| (now[n] + (next[n] - now[n]) * turn) * (phase * (n + 1) as f32 + n as f32).sin()).sum();
        let ends = (t / 0.03).min((count as f32 * each - t) / 0.03).clamp(0.0, 1.0);
        voice * 0.42 * (ends * PI / 2.0).sin()
    })
}

/// Sentences said one after the other by a voice without words.
pub struct Speech {
    /// The sounds of each one (as in [`babble`]), and what is read meanwhile.
    pub lines: Vec<(&'static str, String)>,
    /// Seconds of each sound.
    pub each: f32,
    pub pitch: f32,
}

impl Speech {
    /// What is between a sentence and the next.
    const PAUSE: &str = "     ";

    pub fn sounds(&self) -> String {
        self.lines.iter().map(|l| l.0).collect::<Vec<_>>().join(Self::PAUSE)
    }

    pub fn seconds(&self) -> f32 {
        self.sounds().len() as f32 * self.each
    }

    pub fn wav(&self) -> Vec<u8> {
        babble(&self.sounds(), self.each, self.pitch)
    }

    /// The sound, that is in a file, and the subtitles, for a clip in which it begins at an instant.
    pub fn markers(&self, start: f32, file: &str) -> Vec<Marker> {
        let mut out = vec![Marker { t: start, action: Action::Sound { file: file.into(), volume: 1.0, channel: Channel::Voices, on: None } }];
        let mut t = start;
        for (sounds, text) in &self.lines {
            let seconds = (sounds.len() + Self::PAUSE.len()) as f32 * self.each;
            out.push(Marker { t, action: Action::Subtitle { text: text.clone(), seconds } });
            t += seconds;
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(keys: &[(f32, f32)], t: f32) -> f32 {
        let i = keys.partition_point(|k| k.0 <= t).clamp(1, keys.len() - 1);
        let ((t0, a), (t1, b)) = (keys[i - 1], keys[i]);
        a + (b - a) * ((t - t0) / (t1 - t0)).clamp(0.0, 1.0)
    }

    #[test]
    fn a_mouth_follows_a_voice() {
        let sounds = "a o  ememoma ";
        let wav = babble(sounds, 0.2, 170.0);
        let keys = mouth(&wav).unwrap();
        assert!(keys.windows(2).all(|k| k[0].0 < k[1].0) && keys.iter().all(|k| (0.0..=1.0).contains(&k.1)), "{keys:?}");
        assert_eq!((keys[0].1, keys[keys.len() - 1].1), (0.0, 0.0), "shut before and after");
        for (i, c) in sounds.chars().enumerate() {
            let open = at(&keys, (i as f32 + 0.4) * 0.2);
            match c {
                'a' | 'o' | 'e' => assert!(open > 0.6, "{i} {c}: {open}"),
                _ => assert!(open < 0.35, "{i} {c}: {open}"),
            }
        }
        // the volume does not change it, and few keys are enough
        assert!(keys.len() < 40, "{} keys: {keys:.2?}", keys.len());
        let quiet: Vec<u8> = wav[..44].iter().copied().chain(wav[44..].chunks(2).flat_map(|s| (i16::from_le_bytes([s[0], s[1]]) / 6).to_le_bytes())).collect();
        let same = mouth(&quiet).unwrap();
        assert!((0..24).all(|i| (at(&keys, i as f32 * 0.1) - at(&same, i as f32 * 0.1)).abs() < 0.05));
    }

    #[test]
    fn silence_and_what_is_not_a_sound_say_so() {
        assert!(mouth(&crate::audio::synth_wav(0.5, |_| 0.0)).unwrap_err().contains("silent"));
        assert!(mouth(b"not a sound").unwrap_err().contains("cannot be read"));
        assert!(mouth(&crate::audio::synth_wav(0.0, |_| 0.0)).is_err());
    }
}
