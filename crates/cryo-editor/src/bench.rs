//! `cryo <project> --bench[=seconds] [--costs]`: runs the game, measures how long its frames take,
//! writes a report and quits. With `--costs` it also tells what each part of the picture costs:
//! the game goes on, half a second with everything and half a second without that part, a few
//! times over, so that neither what happens in the game nor a computer that gets hot counts for
//! one part more than for another. At the end the resolution adjusts itself, as for the players (see
//! `pace.rs`): until then it stays the same, for the numbers of two versions to be compared.

use crate::app::{App, State};
use crate::render::{DrawStats, Edges, RenderFrame};
use eframe::egui;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

/// Seconds to measure for, after the ones of `WARMUP`.
pub static SECONDS: OnceLock<f32> = OnceLock::new();
/// `--costs` was asked for.
pub static COSTS: OnceLock<()> = OnceLock::new();

const WARMUP: f32 = 3.0;
/// Seconds with a resolution that adjusts itself: until it finds one, and then measured.
const ADJUSTS: [f32; 2] = [7.0, 5.0];

/// Takes something out of a frame.
type Without = fn(&mut RenderFrame);

/// The parts of the picture, and how a frame goes without each.
const PARTS: [(&str, Without); 13] = [
    ("everything in the scene", |f| {
        f.items.clear();
        f.particles.clear();
        f.decals.clear();
    }),
    ("shadows of the sun", |f| f.shadow = None),
    ("shadows of the lamps", |f| f.locals.iter_mut().for_each(|l| l.shadow = false)),
    ("lamps, with their shadows", |f| f.locals.clear()),
    ("particles", |f| f.particles.clear()),
    ("decals", |f| f.decals.clear()),
    ("ambient occlusion", |f| f.ssao = 0.0),
    ("reflections", |f| f.reflections = 0.0),
    ("bounced light", |f| f.indirect = 0.0),
    ("bloom", |f| f.bloom = 0.0),
    ("the four effects above", |f| (f.ssao, f.reflections, f.indirect, f.bloom) = (0.0, 0.0, 0.0, 0.0)),
    ("TAA (with MSAA in its place)", |f| f.edges = Edges::Samples),
    ("three of every four pixels", |f| f.render_scale *= 0.5),
];

/// What a frame that is being measured goes without, and a number that is another one in the next
/// frame: a picture where nothing changed would not be drawn again.
#[derive(Clone, Copy)]
pub struct Measured(Option<Without>, bool);

impl Measured {
    pub fn change(&self, frame: &mut RenderFrame) {
        if let Some(without) = self.0 {
            without(frame);
        }
        // (too little to be seen)
        frame.fog += if self.1 { 1e-7 } else { 0.0 };
    }
}

/// The second half of the benchmark: a slice of time with everything, one without the first part,
/// one with everything, one without the second part...
struct Costs {
    started: Option<Instant>,
    /// Frames of this slice so far; when the first one that counts began.
    seen: u32,
    from: Option<(u32, Instant)>,
    /// Of each slice that is over, in ms: how long a frame took.
    slices: Vec<f32>,
}

impl Costs {
    const ROUNDS: usize = 5;
    const SLICE: Duration = Duration::from_millis(500);
    /// The start of a slice does not count: the card still works on the frames before it, and
    /// has pictures of other sizes to make room for.
    const SKIP: Duration = Duration::from_millis(200);

    fn new() -> Costs {
        Costs { started: None, seen: 0, from: None, slices: vec![] }
    }

    fn over(&self) -> bool {
        self.slices.len() > PARTS.len() * 2 * Self::ROUNDS
    }

    fn without(&self) -> Option<Without> {
        let slice = self.slices.len();
        (slice % 2 == 1).then(|| PARTS[slice / 2 % PARTS.len()].1)
    }

    /// A frame begins.
    fn frame(&mut self, now: Instant) {
        let started = *self.started.get_or_insert(now);
        self.seen += 1;
        match self.from {
            // (a slow computer needs more time for a few frames)
            None if now - started >= Self::SKIP && self.seen > 4 => self.from = Some((self.seen, now)),
            Some((first, from)) if now - started >= Self::SLICE && self.seen >= first + 4 => {
                self.slices.push((now - from).as_secs_f32() * 1000.0 / (self.seen - first) as f32);
                (self.started, self.seen, self.from) = (Some(now), 0, None);
            }
            _ => {}
        }
    }

    /// Of a part, how much longer a frame takes with it: in the middle, the least and the most.
    fn cost(&self, part: usize) -> [f32; 3] {
        let mut found: Vec<f32> = (0..Self::ROUNDS)
            .filter_map(|round| self.slices.get((round * PARTS.len() + part) * 2..)?.get(..3))
            .map(|around| (around[0] + around[2]) * 0.5 - around[1])
            .collect();
        found.sort_by(f32::total_cmp);
        [found.len() / 2, 0, found.len().saturating_sub(1)].map(|i| found.get(i).copied().unwrap_or(0.0))
    }

    fn report(&self) -> String {
        let whole: Vec<f32> = self.slices.iter().copied().step_by(2).collect();
        let mean = whole.iter().sum::<f32>() / whole.len().max(1) as f32;
        let mut out = format!("\nwhat each part costs, of {mean:.2} ms per frame (measured {} times: the least and the most)\n", Self::ROUNDS);
        for (i, (name, _)) in PARTS.iter().enumerate() {
            let [cost, least, most] = self.cost(i);
            out += &format!("  {name:<30}{cost:>7.2} ms   ({least:.2} to {most:.2})\n");
        }
        // (a computer that gets hot goes slower and slower)
        let rounds: Vec<String> = whole.chunks_exact(PARTS.len()).map(|all| format!("{:.2}", all.iter().sum::<f32>() / all.len() as f32)).collect();
        out + &format!("  a whole frame, from the first time to the last: {} ms\n", rounds.join(", "))
    }
}

pub struct Bench {
    started: Instant,
    last: Option<Instant>,
    seconds: f32,
    /// Time between frames (everything: game, drawing, the graphics card), in ms.
    frames: Vec<f32>,
    /// Time the main thread spent on the game and on preparing the frame, in ms.
    cpu: Vec<f32>,
    /// What the graphics card said that frames took, in ms.
    gpu: Vec<f32>,
    /// Time spent telling the card what to draw, in ms.
    orders: Vec<f32>,
    /// What was drawn, all together and in the frame with the most triangles.
    drawn: DrawStats,
    most: usize,
    pixels: [f32; 2],
    costs: Option<Costs>,
    other: bool,
    /// When the resolution began to adjust itself; how long the last frames took since then, and by
    /// how much the picture got smaller.
    adjusting: Option<Instant>,
    adjusted: Vec<f32>,
    smaller: f32,
}

impl Bench {
    /// Whether the resolution may change now.
    pub fn adjusts(&self) -> bool {
        self.adjusting.is_some()
    }

    pub fn new() -> Option<Bench> {
        SECONDS.get().map(|&seconds| Bench {
            started: Instant::now(),
            last: None,
            seconds,
            frames: vec![],
            cpu: vec![],
            gpu: vec![],
            orders: vec![],
            drawn: DrawStats::default(),
            most: 0,
            pixels: [0.0; 2],
            costs: COSTS.get().map(|_| Costs::new()),
            other: false,
            adjusting: None,
            adjusted: vec![],
            smaller: 1.0,
        })
    }

    fn report(&self, gpu: &str, st: &State) -> String {
        let mut f = self.frames.clone();
        f.sort_by(|a, b| a.total_cmp(b));
        let pct = |p: f32| if f.is_empty() { 0.0 } else { f[((f.len() - 1) as f32 * p).round() as usize] };
        let mean = |all: &[f32]| all.iter().sum::<f32>() / all.len().max(1) as f32;
        let tris: usize = st
            .scene
            .entities
            .iter()
            .filter_map(|e| e.mesh.as_ref().and_then(|m| m.model.as_ref()))
            .filter_map(|p| st.assets.cached_model(p))
            .map(|m| m.triangles)
            .sum();
        let count = f.len().max(1);
        let mut out = format!(
            "Cryo Engine {} benchmark\n\
             project: {}\n\
             system: {} {}\n\
             graphics card: {gpu}\n\
             resolution: {:.0} x {:.0}\n\
             graphics quality: {}\n\
             entities: {}, model triangles in the scene: {tris}\n\
             frames measured: {} over {:.1} s (after {WARMUP:.0} s warm-up), vsync off\n\
             average: {:.1} fps ({:.2} ms per frame)\n\
             frame time: median {:.2} ms, 95% {:.2} ms, 99% {:.2} ms, worst {:.2} ms\n\
             1% low: {:.1} fps\n\
             main thread (game + preparing the frame): {:.2} ms per frame\n\
             telling the graphics card what to draw: {:.2} ms per frame\n\
             graphics card, by its own clock: {:.2} ms per frame\n\
             drawn: {} thousand triangles per frame (at most {}), by {} calls\n\
             frames by their time: {}\n",
            env!("CARGO_PKG_VERSION"),
            st.project_dir.display(),
            std::env::consts::OS,
            std::env::consts::ARCH,
            self.pixels[0],
            self.pixels[1],
            if st.settings.graphics.is_empty() { "high" } else { &st.settings.graphics },
            st.scene.entities.len(),
            f.len(),
            f.iter().sum::<f32>() / 1000.0,
            1000.0 / mean(&f).max(1e-3),
            mean(&f),
            pct(0.5),
            pct(0.95),
            pct(0.99),
            f.last().copied().unwrap_or(0.0),
            1000.0 / pct(0.99).max(1e-3),
            mean(&self.cpu),
            mean(&self.orders),
            mean(&self.gpu),
            self.drawn.triangles / count / 1000,
            self.most / 1000,
            self.drawn.calls / count,
            spread(&f),
        );
        if let Some(costs) = &self.costs {
            out += &costs.report();
            let mean = mean(&self.adjusted).max(1e-3);
            out += &format!("\nwith the resolution that adjusts itself: {:.1} fps ({mean:.2} ms per frame), with {:.0}% of the height\n", 1000.0 / mean, self.smaller * 100.0);
        }
        out
    }
}

/// How many frames took about as long, in steps of 2 ms (or more, if they are slow); `sorted`: their
/// times. Two heaps tell of work that is done only in some frames.
fn spread(sorted: &[f32]) -> String {
    let Some(slow) = sorted.get(sorted.len() * 95 / 100) else { return String::new() };
    let wide = ((slow / 30.0).ceil() as usize * 2).max(2);
    let step = |ms: &f32| *ms as usize / wide;
    let parts = sorted.chunk_by(|a, b| step(a) == step(b)).filter(|same| same.len() * 100 >= sorted.len());
    let told: Vec<String> =
        parts.map(|same| format!("{}-{} ms {:.0}%", step(&same[0]) * wide, (step(&same[0]) + 1) * wide, same.len() as f32 * 100.0 / sorted.len() as f32)).collect();
    told.join(", ")
}

impl App {
    /// Records one frame of the benchmark; when it is over, writes the report and quits.
    pub fn bench_frame(&mut self, ctx: &egui::Context, frame_start: Instant) {
        let Some(b) = &mut self.bench else { return };
        // it is the game that is measured, not the one that waits behind the main menu
        if self.st.menu_screen.is_some() {
            self.st.close_menus();
        }
        let now = Instant::now();
        let since = b.started.elapsed().as_secs_f32();
        let drawn = self.st.renderer.as_ref().and_then(|r| r.lock().ok()).map(|mut r| (r.gpu_ms(), std::mem::take(&mut r.stats), std::mem::take(&mut r.orders_ms)));
        if since <= WARMUP + b.seconds {
            if let (Some(last), true) = (b.last, since > WARMUP) {
                b.frames.push((frame_start - last).as_secs_f32() * 1000.0);
                b.cpu.push((now - frame_start).as_secs_f32() * 1000.0);
                if let Some((gpu, drawn, orders)) = drawn {
                    b.gpu.push(gpu);
                    b.orders.push(orders);
                    b.most = b.most.max(drawn.triangles);
                    b.drawn += drawn;
                }
            }
        } else if let Some(began) = b.adjusting {
            if (frame_start - began).as_secs_f32() > ADJUSTS[0] {
                b.adjusted.extend(b.last.map(|last| (frame_start - last).as_secs_f32() * 1000.0));
                b.smaller = self.st.pace.scale();
            }
        } else if let Some(costs) = &mut b.costs {
            costs.frame(frame_start);
            if costs.over() {
                b.adjusting = Some(frame_start);
            }
        }
        b.last = Some(frame_start);
        let r = ctx.content_rect();
        b.pixels = [r.width() * ctx.pixels_per_point(), r.height() * ctx.pixels_per_point()];
        ctx.request_repaint();
        let over = since >= WARMUP + b.seconds;
        let adjusted = b.adjusting.is_some_and(|began| (now - began).as_secs_f32() > ADJUSTS[0] + ADJUSTS[1]);
        if !over || b.costs.is_some() && !adjusted {
            b.other = !b.other;
            let costs = b.costs.as_ref().filter(|costs| over && !costs.over());
            self.st.measured = costs.map(|costs| Measured(costs.without(), b.other));
            return;
        }
        let report = b.report(&self.gpu, &self.st);
        println!("{report}");
        let path = self.st.project_dir.join("bench-report.txt");
        if std::fs::write(&path, &report).is_ok() {
            println!("{}", tr!("written to {}", "gravado em {}", path.display()));
        }
        self.bench = None;
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_part_costs_is_found_while_the_game_gets_slower() {
        let mut costs = Costs::new();
        let mut now = Instant::now();
        let mut frames = 0;
        while !costs.over() {
            costs.frame(now);
            // each frame of the game takes a little longer than the one before; two parts take
            // time, and the first frames of a slice still show the slice before it
            let part = costs.without().map(|_| costs.slices.len() / 2 % PARTS.len());
            let saved = if costs.seen < 4 { 9.0 } else { [(1, 4.0), (7, 1.5)].iter().find(|c| Some(c.0) == part).map_or(0.0, |c| c.1) };
            now += Duration::from_secs_f32((20.0 + frames as f32 * 0.002 - saved) / 1000.0);
            frames += 1;
        }
        for i in 0..PARTS.len() {
            let [cost, least, most] = costs.cost(i);
            let wanted = [(1, 4.0), (7, 1.5)].iter().find(|c| c.0 == i).map_or(0.0, |c| c.1);
            assert!((cost - wanted).abs() < 0.05 && least <= cost && cost <= most && most - least < 0.1, "{}: {least} {cost} {most}", PARTS[i].0);
        }
        let report = costs.report();
        assert!(report.lines().count() == PARTS.len() + 3 && report.contains("shadows of the sun"), "{report}");
        // it got slower and slower, and that is told
        let last = report.lines().last().unwrap();
        let rounds: Vec<f32> = last.split([' ', ',']).filter_map(|word| word.parse().ok()).collect();
        assert!(rounds.len() == Costs::ROUNDS && rounds.is_sorted() && rounds[4] > rounds[0] + 1.0, "{last}");
    }

    #[test]
    fn two_kinds_of_frames_are_told_apart() {
        let mut times = vec![9.0; 30];
        times.extend([20.5; 69]);
        times.push(300.0);
        assert_eq!(spread(&times), "8-10 ms 30%, 20-22 ms 69%, 300-302 ms 1%");
        assert_eq!(spread(&[]), "");
        assert_eq!(spread(&[181.0, 185.0, 199.0]), "168-182 ms 33%, 182-196 ms 33%, 196-210 ms 33%");
    }
}
