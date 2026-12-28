//! Where the sound effects are mixed: how loud each one is on each side, its pitch, and how much of it
//! echoes. All of it can change while they play: the game turns the dials, and the thread of the sound
//! card reads them.

use rodio::Source;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;

/// A number that one thread writes and another one reads.
#[derive(Default)]
pub struct Dial(AtomicU32);

impl Dial {
    pub fn new(x: f32) -> Dial {
        Dial(AtomicU32::new(x.to_bits()))
    }

    pub fn set(&self, x: f32) {
        self.0.store(x.to_bits(), Relaxed);
    }

    pub fn get(&self) -> f32 {
        f32::from_bits(self.0.load(Relaxed))
    }
}

/// What the game changes of a sound that is playing.
#[derive(Default)]
pub struct Dials {
    /// How loud it is on the left, on the right, and in the echo.
    pub level: [Dial; 3],
    /// 1 is the sound as it is, 2 twice as fast and an octave higher.
    pub pitch: Dial,
    pub paused: AtomicBool,
    /// It fades out at once and is gone.
    pub stop: AtomicBool,
    /// It came to its end.
    pub ended: AtomicBool,
}

impl Dials {
    pub fn aim(&self, level: [f32; 3]) {
        self.level.iter().zip(level).for_each(|(dial, x)| dial.set(x));
    }
}

/// How the place that is heard echoes.
#[derive(Default)]
pub struct Room {
    /// How long an echo takes to die away (to be a thousandth of what it was).
    pub seconds: Dial,
    /// How much of the high notes the walls take, from 0 (stone) to 1 (cloth).
    pub soft: Dial,
}

/// How many moments are mixed at a time (a thousandth of a second and a half).
const BLOCK: usize = 64;
/// How long a change takes to be heard: without it, one at each frame of the game would crackle.
const EASE: f32 = 0.012;

/// A sound on its way to the mix.
struct Voice {
    dials: Arc<Dials>,
    source: Box<dyn Source + Send>,
    /// A sound that comes from a place has no sides of its own.
    mono: bool,
    looped: bool,
    /// The four moments of the sound around the one that is heard, which is after the second one.
    around: [[f32; 2]; 4],
    at: f32,
    /// How many moments of nothing came after its end.
    over: usize,
    now: [f32; 3],
}

impl Voice {
    fn next(&mut self) -> [f32; 2] {
        let sides = self.source.channels().get();
        let Some(left) = self.source.next() else {
            self.over += 1;
            return [0.0; 2];
        };
        if sides == 1 {
            return [left; 2];
        }
        let right = self.source.next().unwrap_or(left);
        let rest: f32 = (2..sides).filter_map(|_| self.source.next()).sum();
        if self.mono { [(left + right + rest) / sides as f32; 2] } else { [left, right] }
    }

    /// Adds the next moments of it to the mix. Returns whether there is more.
    fn mix(&mut self, rate: f32, out: &mut [[f32; 2]; BLOCK], echo: &mut [f32; BLOCK]) -> bool {
        let (stop, paused) = (self.dials.stop.load(Relaxed), self.dials.paused.load(Relaxed));
        let aim = if stop || paused { [0.0; 3] } else { [0, 1, 2].map(|i| self.dials.level[i].get()) };
        let silent = aim == [0.0; 3] && self.now.iter().all(|x| x.abs() < 1e-4);
        if silent && stop {
            return false;
        }
        // (one that repeats and is too far away waits there for someone to come)
        if silent && (paused || self.looped) {
            return true;
        }
        let ease = 1.0 - (-(BLOCK as f32) / rate / EASE).exp();
        let next = [0, 1, 2].map(|i| self.now[i] + (aim[i] - self.now[i]) * ease);
        let step = (self.source.sample_rate().get() as f32 / rate * self.dials.pitch.get()).clamp(0.0, 32.0);
        for i in 0..BLOCK {
            let k = i as f32 / BLOCK as f32;
            let level = [0, 1, 2].map(|i| self.now[i] + (next[i] - self.now[i]) * k);
            let [left, right] = [0, 1].map(|side| between(self.around.map(|s| s[side]), self.at));
            out[i][0] += left * level[0];
            out[i][1] += right * level[1];
            echo[i] += (left + right) * 0.5 * level[2];
            self.at += step;
            while self.at >= 1.0 {
                self.at -= 1.0;
                self.around.rotate_left(1);
                self.around[3] = self.next();
            }
        }
        self.now = next;
        self.over < 4
    }
}

/// The value of a curve through four points, some way from the second to the third.
fn between([a, b, c, d]: [f32; 4], k: f32) -> f32 {
    b + 0.5 * k * (c - a + k * (2.0 * a - 5.0 * b + 4.0 * c - d + k * (3.0 * (b - c) + d - a)))
}

/// What comes in comes out again later, quieter each time.
struct Comb {
    line: Vec<f32>,
    at: usize,
    dull: f32,
}

impl Comb {
    fn next(&mut self, x: f32, back: f32, soft: f32) -> f32 {
        let out = self.line[self.at];
        self.dull = out * (1.0 - soft) + self.dull * soft;
        self.line[self.at] = x + self.dull * back;
        self.at = (self.at + 1) % self.line.len();
        out
    }
}

/// Spreads in time what goes through, as loud as it was.
struct Spread {
    line: Vec<f32>,
    at: usize,
}

impl Spread {
    fn next(&mut self, x: f32) -> f32 {
        let late = self.line[self.at];
        let out = late - 0.5 * x;
        self.line[self.at] = x + 0.5 * out;
        self.at = (self.at + 1) % self.line.len();
        out
    }
}

/// The echo of a room, the way Schroeder and Moorer did it and Freeverb tuned it: combs side by side,
/// of lengths that have nothing to do with each other, and then a few that spread them.
struct Echo {
    sides: [(Vec<Comb>, Vec<Spread>); 2],
    rate: f32,
    seconds: f32,
    soft: f32,
    /// For how many moments nothing was heard of it.
    quiet: usize,
}

impl Echo {
    fn new(rate: f32) -> Echo {
        let line = |n: usize| vec![0.0; (n as f32 * rate / 44_100.0) as usize];
        // (one side a little longer than the other: they are not the same, and it sounds wide)
        let side = |more: usize| {
            let combs = [1116, 1188, 1277, 1356, 1422, 1491, 1557, 1617].map(|n| Comb { line: line(n + more), at: 0, dull: 0.0 });
            let spreads = [556, 441, 341, 225].map(|n| Spread { line: line(n + more), at: 0 });
            (Vec::from(combs), Vec::from(spreads))
        };
        Echo { sides: [side(0), side(23)], rate, seconds: 1.0, soft: 0.3, quiet: usize::MAX / 2 }
    }

    fn mix(&mut self, room: &Room, x: &[f32; BLOCK], out: &mut [[f32; 2]; BLOCK]) {
        let ease = 1.0 - (-(BLOCK as f32) / self.rate / 0.1).exp();
        self.seconds += (room.seconds.get().clamp(0.1, 20.0) - self.seconds) * ease;
        self.soft += (room.soft.get().clamp(0.0, 1.0) * 0.8 - self.soft) * ease;
        if x.iter().any(|x| x.abs() > 1e-6) {
            self.quiet = 0;
        } else if self.quiet > self.rate as usize / 10 {
            return;
        }
        let mut most = 0.0f32;
        for (side, (combs, spreads)) in self.sides.iter_mut().enumerate() {
            let mut sum = [0.0; BLOCK];
            for comb in combs.iter_mut() {
                let back = 0.001f32.powf(comb.line.len() as f32 / self.rate / self.seconds);
                // (so that long echoes are longer, and not louder)
                let level = ((1.0 - back * back) / 8.0).sqrt();
                sum.iter_mut().zip(x).for_each(|(sum, x)| *sum += comb.next(x * level, back, self.soft));
            }
            for (i, y) in sum.into_iter().enumerate() {
                let y = spreads.iter_mut().fold(y, |y, s| s.next(y));
                out[i][side] += y;
                most = most.max(y.abs());
            }
        }
        self.quiet = if most > 1e-5 { 0 } else { self.quiet + BLOCK };
    }
}

/// How the game puts sounds into the mix.
pub struct Desk {
    add: Sender<Voice>,
    pub room: Arc<Room>,
}

impl Desk {
    /// Starts a sound. `mono`: it comes from a place.
    pub fn play(&self, source: Box<dyn Source + Send>, dials: Arc<Dials>, mono: bool, looped: bool) {
        let mut voice = Voice { now: [0, 1, 2].map(|i| dials.level[i].get()), dials, source, mono, looped, around: Default::default(), at: 0.0, over: 0 };
        for i in 1..4 {
            voice.around[i] = voice.next();
        }
        let _ = self.add.send(voice);
    }
}

/// All the sound effects as a single sound, that never ends.
pub struct Bus {
    new: Receiver<Voice>,
    voices: Vec<Voice>,
    room: Arc<Room>,
    echo: Echo,
    rate: rodio::SampleRate,
    block: [[f32; 2]; BLOCK],
    /// How much of the block was already given.
    given: usize,
}

pub fn bus(rate: rodio::SampleRate) -> (Desk, Bus) {
    let (add, new) = channel();
    let room = Arc::new(Room { seconds: Dial::new(1.0), soft: Dial::new(0.3) });
    let echo = Echo::new(rate.get() as f32);
    (Desk { add, room: room.clone() }, Bus { new, voices: vec![], room, echo, rate, block: [[0.0; 2]; BLOCK], given: BLOCK * 2 })
}

impl Iterator for Bus {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        if self.given == BLOCK * 2 {
            self.given = 0;
            self.block = [[0.0; 2]; BLOCK];
            self.voices.extend(self.new.try_iter());
            let (rate, mut echo) = (self.rate.get() as f32, [0.0; BLOCK]);
            self.voices.retain_mut(|v| {
                let more = v.mix(rate, &mut self.block, &mut echo);
                if !more {
                    v.dials.ended.store(true, Relaxed);
                }
                more
            });
            self.echo.mix(&self.room, &echo, &mut self.block);
        }
        self.given += 1;
        Some(self.block[(self.given - 1) / 2][(self.given - 1) % 2])
    }
}

impl Source for Bus {
    fn current_span_len(&self) -> Option<usize> {
        None
    }
    fn channels(&self) -> rodio::ChannelCount {
        rodio::ChannelCount::new(2).unwrap()
    }
    fn sample_rate(&self) -> rodio::SampleRate {
        self.rate
    }
    fn total_duration(&self) -> Option<std::time::Duration> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::TAU;

    const RATE: u32 = 44_100;

    /// A sound made of numbers.
    fn sound(rate: u32, sides: u16, samples: Vec<f32>) -> Box<dyn Source + Send> {
        Box::new(rodio::buffer::SamplesBuffer::new(rodio::ChannelCount::new(sides).unwrap(), rodio::SampleRate::new(rate).unwrap(), samples))
    }

    fn tone(rate: u32, hz: f32, seconds: f32) -> Vec<f32> {
        (0..(rate as f32 * seconds) as usize).map(|i| (i as f32 / rate as f32 * hz * TAU).sin() * 0.5).collect()
    }

    fn dials(level: [f32; 3], pitch: f32) -> Arc<Dials> {
        let d = Dials { pitch: Dial::new(pitch), ..Default::default() };
        d.aim(level);
        Arc::new(d)
    }

    fn desk() -> (Desk, Bus) {
        bus(rodio::SampleRate::new(RATE).unwrap())
    }

    /// The next moments of the mix.
    fn hear(bus: &mut Bus, seconds: f32) -> Vec<[f32; 2]> {
        (0..(seconds * RATE as f32) as usize).map(|_| [bus.next().unwrap(), bus.next().unwrap()]).collect()
    }

    fn loud(heard: &[[f32; 2]]) -> [f32; 2] {
        [0, 1].map(|side| (heard.iter().map(|s| s[side] * s[side]).sum::<f32>() / heard.len() as f32).sqrt())
    }

    /// How many times a second it goes up through the middle.
    fn hz(heard: &[[f32; 2]]) -> f32 {
        heard.windows(2).filter(|w| w[0][0] < 0.0 && w[1][0] >= 0.0).count() as f32 * RATE as f32 / heard.len() as f32
    }

    #[test]
    fn a_sound_that_nothing_changes_is_heard_as_it_is() {
        let (desk, mut bus) = desk();
        let samples: Vec<f32> = tone(RATE, 440.0, 0.1).into_iter().zip(tone(RATE, 700.0, 0.1)).flat_map(|(a, b)| [a, b]).collect();
        let d = dials([1.0, 1.0, 0.0], 1.0);
        desk.play(sound(RATE, 2, samples.clone()), d.clone(), false, false);
        let mut heard = hear(&mut bus, 0.09).concat();
        assert!(!d.ended.load(Relaxed));
        heard.extend(hear(&mut bus, 0.01).concat());
        assert!(heard.iter().zip(&samples).all(|(a, b)| (a - b).abs() < 1e-6));
        assert_eq!(loud(&hear(&mut bus, 0.1)[8..]), [0.0; 2]);
        assert!(d.ended.load(Relaxed) && bus.voices.is_empty());
    }

    #[test]
    fn other_rates_and_pitches() {
        for (rate, pitch, want) in [(22_050, 1.0, 440.0), (48_000, 1.0, 440.0), (44_100, 2.0, 880.0), (22_050, 0.5, 220.0)] {
            let (desk, mut bus) = desk();
            desk.play(sound(rate, 1, tone(rate, 440.0, 1.0)), dials([1.0, 1.0, 0.0], pitch), false, false);
            let heard = hear(&mut bus, 0.4);
            assert!((hz(&heard) - want).abs() < 6.0, "{rate} {pitch}: {}", hz(&heard));
            // (a sine at half of the height)
            assert!((loud(&heard)[0] - 0.5f32 / 2f32.sqrt()).abs() < 0.01, "{:?}", loud(&heard));
        }
        // the pitch changes while it plays
        let (desk, mut bus) = desk();
        let d = dials([1.0, 1.0, 0.0], 1.0);
        desk.play(sound(RATE, 1, tone(RATE, 440.0, 1.0)), d.clone(), false, false);
        hear(&mut bus, 0.1);
        d.pitch.set(1.5);
        assert!((hz(&hear(&mut bus, 0.3)) - 660.0).abs() < 6.0);
    }

    #[test]
    fn a_sound_goes_from_one_side_to_the_other_without_a_crackle() {
        let (desk, mut bus) = desk();
        let d = dials([1.0, 0.0, 0.0], 1.0);
        desk.play(sound(RATE, 1, tone(RATE, 100.0, 1.0)), d.clone(), true, false);
        let left = hear(&mut bus, 0.1);
        d.aim([0.0, 1.0, 0.0]);
        let moving = hear(&mut bus, 0.1);
        let right = hear(&mut bus, 0.1);
        assert!(loud(&left)[0] > 0.3 && loud(&left)[1] == 0.0 && loud(&right)[0] < 1e-3 && loud(&right)[1] > 0.3);
        // (this tone moves 0.007 from one moment to the next)
        let jump = moving.windows(2).flat_map(|w| [0, 1].map(|side| (w[1][side] - w[0][side]).abs())).fold(0.0, f32::max);
        assert!(jump < 0.012, "{jump}");
    }

    #[test]
    fn sounds_wait_and_stop() {
        let (desk, mut bus) = desk();
        let d = dials([1.0, 1.0, 0.0], 1.0);
        let ramp: Vec<f32> = (0..RATE).map(|i| i as f32 / RATE as f32).collect();
        desk.play(sound(RATE, 1, ramp), d.clone(), false, false);
        let before = hear(&mut bus, 0.25).last().unwrap()[0];
        d.paused.store(true, Relaxed);
        hear(&mut bus, 0.2);
        assert_eq!(loud(&hear(&mut bus, 0.5)), [0.0; 2]);
        d.paused.store(false, Relaxed);
        let after = hear(&mut bus, 0.2).last().unwrap()[0];
        assert!(after > before + 0.19 && after < before + 0.32, "it goes on from where it was: {before} {after}");
        d.stop.store(true, Relaxed);
        hear(&mut bus, 0.2);
        assert!(d.ended.load(Relaxed) && bus.voices.is_empty());
        // one that repeats and cannot be heard does not run, and one that does not repeat does
        for (looped, waits) in [(true, true), (false, false)] {
            let d = dials([0.0; 3], 1.0);
            desk.play(sound(RATE, 1, tone(RATE, 440.0, 0.2)), d.clone(), true, looped);
            hear(&mut bus, 0.5);
            assert_eq!(d.ended.load(Relaxed), !waits);
            d.aim([1.0, 1.0, 0.0]);
            assert_eq!(loud(&hear(&mut bus, 0.1))[0] > 0.2, waits);
            d.stop.store(true, Relaxed);
            hear(&mut bus, 0.2);
        }
    }

    #[test]
    fn echoes_last_what_the_room_says_and_die() {
        for seconds in [0.6, 2.0] {
            let (desk, mut bus) = desk();
            desk.room.seconds.set(seconds);
            desk.room.soft.set(0.0);
            hear(&mut bus, 1.0); // (the room changes little by little)
            let mut noise = 1u32;
            let burst: Vec<f32> = (0..RATE / 10).map(|_| { noise = noise.wrapping_mul(1664525).wrapping_add(1013904223); (noise >> 16) as f32 / 32768.0 - 1.0 }).collect();
            let dry = loud(&burst.iter().map(|x| [*x; 2]).collect::<Vec<_>>())[0];
            desk.play(sound(RATE, 1, burst), dials([0.0, 0.0, 1.0], 1.0), true, false);
            hear(&mut bus, 0.15);
            // it falls 60 decibels in that time: 20 in a third of it
            let first = loud(&hear(&mut bus, 0.05));
            hear(&mut bus, seconds / 3.0 - 0.05);
            let later = loud(&hear(&mut bus, 0.05));
            for side in 0..2 {
                let fell = 20.0 * (first[side] / later[side]).log10();
                assert!((fell - 20.0).abs() < 3.0, "{seconds} s: {fell} decibels");
            }
            assert!(first[0] < dry && first[0] > dry * 0.1, "{first:?} {dry}");
            hear(&mut bus, seconds * 2.0);
            assert_eq!(loud(&hear(&mut bus, 0.1)), [0.0; 2], "nothing is left to compute");
        }
        // a wall of cloth takes the high notes first
        let high = |soft: f32| {
            let (desk, mut bus) = desk();
            desk.room.soft.set(soft);
            desk.room.seconds.set(2.0);
            hear(&mut bus, 1.0);
            desk.play(sound(RATE, 1, tone(RATE, 6000.0, 0.2)), dials([0.0, 0.0, 1.0], 1.0), true, false);
            hear(&mut bus, 0.5);
            loud(&hear(&mut bus, 0.1))[0]
        };
        assert!(high(0.9) < high(0.1) * 0.1, "{} {}", high(0.9), high(0.1));
    }
}
