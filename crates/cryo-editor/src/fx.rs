//! Particles. Two ways to make them:
//!
//! * **Bursts** from scripts: `fx.burst(position, "sparks")`, a handful of particles at once
//!   (sparks, smoke, dust, fire, embers, magic, explosion, blood, heal, shock, splash, snow).
//! * **Emitters**: a component on an entity (Inspector > Particles, or Create > Effect) that
//!   keeps emitting: torches, campfires, smoke columns, fountains, snow, rain, fireflies,
//!   magic auras... Each emitter has a shape it emits from, rate, speed, life, size and colour
//!   over life, gravity and drag, how its particles look (soft, spark, smoke, star, ring,
//!   flame), stretching along the motion, spin, bouncing on the ground, and an optional
//!   flickering light. An emitter can be saved as an effect file (`.cryofx`) and played from
//!   scripts with `fx.play("effects/torch.cryofx", position)`.
//!
//! Simulated on the CPU, drawn as camera-facing sprites shaped in the shader.

use glam::{Mat4, Vec3};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// How a particle is drawn (the shader shapes the sprite).
pub const SPRITES: &[&str] = &["soft", "spark", "smoke", "star", "ring", "flame"];

pub fn sprite_index(name: &str) -> u8 {
    SPRITES.iter().position(|s| *s == name).unwrap_or(0) as u8
}

#[derive(Clone, Debug)]
pub struct Particle {
    pub pos: Vec3,
    pub vel: Vec3,
    pub age: f32,
    pub life: f32,
    pub size: (f32, f32),
    pub color: ([f32; 3], [f32; 3]),
    pub alpha: f32,
    pub gravity: f32,
    pub drag: f32,
    /// Adds light (sparks, fire) instead of covering what is behind (smoke, dust).
    pub glow: bool,
    pub sprite: u8,
    /// Stretched along its motion (sparks, rain): length per metre per second.
    pub stretch: f32,
    pub angle: f32,
    pub spin: f32,
    /// Bounces on the ground at this height (None: falls through).
    pub floor: Option<f32>,
    pub bounce: f32,
    /// The emitter that spawned this particle (0: burst).
    pub owner: u64,
    /// Whether the particle moves with its emitter.
    pub follow: bool,
    /// Stable per-particle noise seed (prevents smoke/flame strobing when particles reorder).
    pub seed: u8,
}

impl Particle {
    fn new(pos: Vec3, vel: Vec3, life: f32, size: (f32, f32), color: ([f32; 3], [f32; 3]), alpha: f32, gravity: f32, drag: f32, glow: bool) -> Particle {
        Particle { pos, vel, age: 0.0, life, size, color, alpha, gravity, drag, glow, sprite: 0, stretch: 0.0, angle: 0.0, spin: 0.0, floor: None, bounce: 0.0, owner: 0, follow: false, seed: 0 }
    }

    /// Size, colour and opacity right now.
    pub fn look(&self) -> (f32, [f32; 4]) {
        let k = (self.age / self.life).clamp(0.0, 1.0);
        let c = |i: usize| self.color.0[i] + (self.color.1[i] - self.color.0[i]) * k;
        // fade in quickly, fade out over the last part of the life
        let a = self.alpha * (k / 0.08).min(1.0) * (1.0 - k).powf(1.4);
        (self.size.0 + (self.size.1 - self.size.0) * k, [c(0), c(1), c(2), a])
    }

    /// What the renderer needs.
    pub fn sprite(&self) -> Sprite {
        let (size, color) = self.look();
        Sprite { pos: self.pos, size, color, glow: self.glow, shape: self.sprite, vel: self.vel * self.stretch, angle: self.angle, seed: self.seed }
    }
}

/// One particle as drawn: where, how big, colour and opacity, whether it adds light, its
/// shape, its stretch (a velocity: zero for round sprites), its turn and its stable seed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sprite {
    pub pos: Vec3,
    pub size: f32,
    pub color: [f32; 4],
    pub glow: bool,
    pub shape: u8,
    pub vel: Vec3,
    pub angle: f32,
    pub seed: u8,
}

const MAX: usize = 12000;

/// Names a script can pass to `fx.burst`.
pub const PRESETS: &[&str] = &["sparks", "smoke", "dust", "fire", "embers", "magic", "explosion", "blood", "heal", "shock", "splash", "snow"];

/// A particle emitter: a component of an entity, or an effect file (`.cryofx`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Emitter {
    /// Emits now (scripts: `self.emitting = false`).
    pub playing: bool,
    /// Particles a second, and how many at once when a cycle starts.
    pub rate: f32,
    pub burst: u32,
    /// Starts again after `duration` seconds; otherwise stops.
    pub looping: bool,
    pub duration: f32,
    /// Emits from a "point", inside a "sphere", a "box", along a "cone" (up the entity's Y
    /// axis) or around a "ring".
    pub shape: String,
    pub radius: f32,
    pub box_size: [f32; 3],
    pub cone: f32,
    /// Speed and life, each between a lowest and highest value.
    pub speed: [f32; 2],
    pub life: [f32; 2],
    pub size_start: f32,
    pub size_end: f32,
    pub color_start: [f32; 3],
    pub color_end: [f32; 3],
    pub alpha: f32,
    pub gravity: f32,
    pub drag: f32,
    /// Adds light (fire, magic) instead of covering (smoke, dust).
    pub glow: bool,
    /// soft, spark, smoke, star, ring, flame
    pub sprite: String,
    pub stretch: f32,
    /// Degrees a second, either way.
    pub spin: f32,
    /// Bounce on the ground at `floor` height (world metres).
    pub collide: bool,
    pub floor: f32,
    pub bounce: f32,
    /// Particles move with the entity (a torch carried around keeps its flame).
    pub follow: bool,
    /// A light at the emitter: brightness (0 for none), reach, and how much it flickers.
    pub light: f32,
    pub light_range: f32,
    pub flicker: f32,
    /// Most particles alive from this emitter.
    pub max: u32,
}

impl Default for Emitter {
    fn default() -> Self {
        effect("campfire").unwrap()
    }
}

/// The emitters in Create > Effect and `fx.play("torch", position)`.
pub const EFFECTS: &[&str] = &["torch", "campfire", "smoke", "sparks", "magic", "fireflies", "snow", "rain", "ash", "dust", "steam", "portal", "fountain"];

/// A ready emitter by name.
pub fn effect(name: &str) -> Option<Emitter> {
    let base = Emitter {
        playing: true,
        rate: 30.0,
        burst: 0,
        looping: true,
        duration: 2.0,
        shape: "point".into(),
        radius: 0.2,
        box_size: [1.0, 1.0, 1.0],
        cone: 20.0,
        speed: [0.5, 1.5],
        life: [0.6, 1.2],
        size_start: 0.3,
        size_end: 0.1,
        color_start: [1.0, 1.0, 1.0],
        color_end: [1.0, 1.0, 1.0],
        alpha: 1.0,
        gravity: 0.0,
        drag: 1.0,
        glow: false,
        sprite: "soft".into(),
        stretch: 0.0,
        spin: 0.0,
        collide: false,
        floor: 0.0,
        bounce: 0.4,
        follow: false,
        light: 0.0,
        light_range: 6.0,
        flicker: 0.0,
        max: 400,
    };
    Some(match name {
        "torch" => Emitter {
            rate: 34.0, shape: "sphere".into(), radius: 0.06, cone: 12.0, speed: [0.4, 1.0], life: [0.35, 0.7],
            size_start: 0.22, size_end: 0.06, color_start: [1.0, 0.72, 0.28], color_end: [0.85, 0.18, 0.03], gravity: 2.4, drag: 1.5,
            glow: true, sprite: "flame".into(), spin: 60.0, follow: true, light: 2.2, light_range: 7.0, flicker: 0.35, max: 120, ..base
        },
        "campfire" => Emitter {
            rate: 60.0, shape: "sphere".into(), radius: 0.3, speed: [0.6, 1.4], life: [0.5, 1.0],
            size_start: 0.5, size_end: 0.12, color_start: [1.0, 0.7, 0.25], color_end: [0.8, 0.12, 0.02], gravity: 2.6, drag: 1.4,
            glow: true, sprite: "flame".into(), spin: 45.0, light: 3.0, light_range: 10.0, flicker: 0.3, max: 300, ..base
        },
        "smoke" => Emitter {
            rate: 8.0, shape: "sphere".into(), radius: 0.3, speed: [0.3, 0.7], life: [3.0, 5.0],
            size_start: 0.5, size_end: 2.2, color_start: [0.36, 0.35, 0.36], color_end: [0.22, 0.22, 0.24], alpha: 0.45, gravity: 0.35, drag: 0.6,
            sprite: "smoke".into(), spin: 20.0, max: 80, ..base
        },
        "sparks" => Emitter {
            rate: 40.0, shape: "cone".into(), cone: 35.0, speed: [3.0, 7.0], life: [0.4, 0.9],
            size_start: 0.05, size_end: 0.02, color_start: [1.0, 0.85, 0.5], color_end: [1.0, 0.3, 0.05], gravity: -9.0, drag: 0.4,
            glow: true, sprite: "spark".into(), stretch: 0.05, collide: true, bounce: 0.35, max: 300, ..base
        },
        "magic" => Emitter {
            rate: 26.0, shape: "ring".into(), radius: 0.8, speed: [0.2, 0.6], life: [1.0, 1.8],
            size_start: 0.14, size_end: 0.02, color_start: [0.6, 0.95, 1.0], color_end: [0.3, 0.4, 1.0], gravity: 0.9, drag: 0.8,
            glow: true, sprite: "star".into(), spin: 90.0, light: 1.2, light_range: 5.0, flicker: 0.1, max: 200, ..base
        },
        "fireflies" => Emitter {
            rate: 3.0, shape: "box".into(), box_size: [8.0, 2.0, 8.0], speed: [0.1, 0.4], life: [4.0, 7.0],
            size_start: 0.07, size_end: 0.05, color_start: [0.85, 1.0, 0.45], color_end: [0.6, 0.9, 0.3], gravity: 0.0, drag: 0.2,
            glow: true, sprite: "soft".into(), max: 40, ..base
        },
        "snow" => Emitter {
            rate: 60.0, shape: "box".into(), box_size: [24.0, 0.5, 24.0], speed: [0.0, 0.2], life: [6.0, 9.0],
            size_start: 0.05, size_end: 0.05, color_start: [1.0, 1.0, 1.0], color_end: [0.9, 0.95, 1.0], alpha: 0.9, gravity: -1.0, drag: 1.5,
            sprite: "soft".into(), collide: true, bounce: 0.0, max: 900, ..base
        },
        "rain" => Emitter {
            rate: 320.0, shape: "box".into(), box_size: [24.0, 0.5, 24.0], speed: [0.0, 0.2], life: [1.2, 1.6],
            size_start: 0.025, size_end: 0.025, color_start: [0.7, 0.75, 0.85], color_end: [0.7, 0.75, 0.85], alpha: 0.5, gravity: -14.0, drag: 0.1,
            sprite: "spark".into(), stretch: 0.05, collide: true, bounce: 0.0, max: 1200, ..base
        },
        "ash" => Emitter {
            rate: 14.0, shape: "box".into(), box_size: [30.0, 8.0, 30.0], speed: [0.05, 0.3], life: [5.0, 8.0],
            size_start: 0.05, size_end: 0.03, color_start: [1.0, 0.55, 0.2], color_end: [0.35, 0.3, 0.3], alpha: 0.8, gravity: 0.15, drag: 0.4,
            glow: true, sprite: "soft".into(), spin: 0.0, max: 200, ..base
        },
        "dust" => Emitter {
            rate: 6.0, shape: "box".into(), box_size: [10.0, 3.0, 10.0], speed: [0.02, 0.12], life: [5.0, 9.0],
            size_start: 0.03, size_end: 0.03, color_start: [1.0, 0.95, 0.8], color_end: [1.0, 0.9, 0.75], alpha: 0.5, gravity: 0.0, drag: 0.1,
            glow: true, sprite: "soft".into(), max: 80, ..base
        },
        "steam" => Emitter {
            rate: 18.0, shape: "cone".into(), cone: 10.0, radius: 0.1, speed: [1.5, 2.5], life: [1.2, 2.0],
            size_start: 0.25, size_end: 1.4, color_start: [0.9, 0.92, 0.95], color_end: [0.8, 0.82, 0.86], alpha: 0.35, gravity: 0.6, drag: 1.2,
            sprite: "smoke".into(), spin: 30.0, max: 120, ..base
        },
        "portal" => Emitter {
            rate: 80.0, shape: "ring".into(), radius: 1.2, speed: [0.05, 0.2], life: [0.8, 1.4],
            size_start: 0.18, size_end: 0.02, color_start: [0.8, 0.4, 1.0], color_end: [0.25, 0.1, 0.9], gravity: 0.0, drag: 0.5,
            glow: true, sprite: "star".into(), spin: 180.0, light: 2.0, light_range: 6.0, flicker: 0.15, max: 300, ..base
        },
        "fountain" => Emitter {
            rate: 120.0, shape: "cone".into(), cone: 8.0, speed: [5.0, 6.5], life: [1.2, 1.6],
            size_start: 0.08, size_end: 0.12, color_start: [0.75, 0.88, 1.0], color_end: [0.6, 0.75, 0.95], alpha: 0.7, gravity: -9.0, drag: 0.2,
            sprite: "soft".into(), stretch: 0.03, collide: true, bounce: 0.15, max: 600, ..base
        },
        _ => return None,
    })
}

/// Reads an effect: a name from [`EFFECTS`] or a `.cryofx` file of the project.
pub fn load_effect(project_dir: &std::path::Path, what: &str) -> Result<Emitter, String> {
    if let Some(e) = effect(what) {
        return Ok(e);
    }
    let text = std::fs::read_to_string(project_dir.join(what)).map_err(|_| tr!("there is no effect `{what}` (use {} or a .cryofx file)", "não existe o efeito `{what}` (use {} ou um arquivo .cryofx)", EFFECTS.join(", ")))?;
    crate::format::read(&text, "format", crate::format::EFFECT).map_err(|e| format!("{what}: {e}"))
}

#[derive(Clone, Debug, Default)]
struct EmitState {
    /// Seconds into the current cycle, and particles owed.
    t: f32,
    owed: f32,
    started: bool,
    last: Option<Vec3>,
}

/// A light an emitter adds to the scene this frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FxLight {
    pub pos: Vec3,
    pub color: [f32; 3],
    pub range: f32,
}

pub struct Particles {
    pub list: Vec<Particle>,
    seed: u64,
    states: HashMap<u64, EmitState>,
    /// Effects started by `fx.play`: (emitter, where, seconds left, its own id).
    playing: Vec<(Emitter, Mat4, f32, u64)>,
    next_temp: u64,
    /// Lights of the emitters, from the last update.
    pub lights: Vec<FxLight>,
    time: f32,
}

impl Default for Particles {
    fn default() -> Self {
        Particles { list: vec![], seed: 0x2545F4914F6CDD1D, states: HashMap::new(), playing: vec![], next_temp: 1 << 62, lights: vec![], time: 0.0 }
    }
}

impl Particles {
    fn rand(&mut self) -> f32 {
        self.seed ^= self.seed << 13;
        self.seed ^= self.seed >> 7;
        self.seed ^= self.seed << 17;
        (self.seed >> 40) as f32 / (1u64 << 24) as f32
    }
    fn range(&mut self, r: [f32; 2]) -> f32 {
        r[0] + (r[1] - r[0]) * self.rand()
    }
    fn dir(&mut self) -> Vec3 {
        loop {
            let v = Vec3::new(self.rand() * 2.0 - 1.0, self.rand() * 2.0 - 1.0, self.rand() * 2.0 - 1.0);
            let l = v.length();
            if l > 0.05 && l <= 1.0 {
                return v / l;
            }
        }
    }

    fn make_room(&mut self, count: usize) {
        if self.list.len() + count > MAX {
            let over = self.list.len() + count - MAX;
            self.list.drain(0..over.min(self.list.len()));
        }
    }

    /// Starts `count` particles of a preset at `pos`. `tint` replaces the preset's colour;
    /// `toward` biases the motion (the normal of a surface that was hit, for example).
    pub fn burst(&mut self, pos: Vec3, preset: &str, count: u32, tint: Option<[f32; 3]>, toward: Vec3) -> Result<(), String> {
        let count = count.min(400) as usize;
        self.make_room(count);
        if preset == "explosion" {
            self.burst(pos, "fire", (count as u32 * 2 / 3).max(1), tint, toward)?;
            self.burst(pos, "sparks", (count as u32 / 2).max(1), None, toward)?;
            return self.burst(pos, "smoke", (count as u32 / 2).max(1), None, Vec3::Y);
        }
        for _ in 0..count {
            let r = self.rand();
            let d = (self.dir() + toward * 0.9).normalize_or(Vec3::Y);
            let jitter = Vec3::new(self.rand() - 0.5, self.rand() - 0.5, self.rand() - 0.5) * 0.15;
            let spin = (self.rand() - 0.5) * 3.0;
            let angle = self.rand() * 6.28;
            let mut p = match preset {
                "sparks" => Particle { sprite: 1, stretch: 0.045, ..Particle::new(pos, d * (4.0 + r * 7.0), 0.25 + r * 0.35, (0.05, 0.02), ([1.0, 0.85, 0.5], [1.0, 0.35, 0.05]), 1.0, -9.0, 1.5, true) },
                "smoke" => Particle { sprite: 2, spin, angle, ..Particle::new(pos + jitter, d * 0.6 + Vec3::Y * (0.6 + r * 0.8), 1.8 + r * 1.6, (0.35, 1.6), ([0.32, 0.32, 0.34], [0.2, 0.2, 0.22]), 0.55, 0.3, 1.2, false) },
                "dust" => Particle { sprite: 2, spin, angle, ..Particle::new(pos + jitter, Vec3::new(d.x, d.y.abs() * 0.4, d.z) * (1.0 + r * 2.0), 0.8 + r * 0.8, (0.2, 0.9), ([0.5, 0.44, 0.36], [0.4, 0.36, 0.3]), 0.45, -0.5, 2.5, false) },
                "fire" => Particle { sprite: 5, spin, angle, ..Particle::new(pos + jitter * 2.0, d * (1.5 + r * 2.5) + Vec3::Y * 1.5, 0.4 + r * 0.5, (0.4, 0.9), ([1.0, 0.75, 0.3], [0.8, 0.15, 0.03]), 0.9, 2.0, 2.0, true) },
                "embers" => Particle::new(pos + jitter, Vec3::new(d.x * 0.3, 0.8 + r * 1.2, d.z * 0.3), 1.0 + r * 1.2, (0.035, 0.015), ([1.0, 0.6, 0.2], [0.9, 0.2, 0.05]), 1.0, 0.4, 0.6, true),
                "magic" => Particle { sprite: 3, spin, angle, ..Particle::new(pos + jitter * 3.0, d * 0.8 + Vec3::Y * 0.6, 0.9 + r * 0.8, (0.12, 0.02), ([0.6, 0.95, 1.0], [0.2, 0.5, 1.0]), 1.0, 0.6, 1.0, true) },
                "blood" => Particle { floor: Some(pos.y - 1.2), bounce: 0.0, ..Particle::new(pos, d * (1.5 + r * 2.5), 0.5 + r * 0.4, (0.08, 0.05), ([0.45, 0.02, 0.02], [0.25, 0.0, 0.0]), 0.95, -9.0, 1.0, false) },
                "heal" => Particle { sprite: 3, spin, angle, ..Particle::new(pos + Vec3::new(jitter.x * 6.0, jitter.y * 2.0, jitter.z * 6.0), Vec3::Y * (0.8 + r * 0.9), 1.0 + r * 0.6, (0.14, 0.03), ([0.55, 1.0, 0.6], [0.2, 0.8, 0.35]), 1.0, 0.5, 0.8, true) },
                "shock" => Particle { sprite: 1, stretch: 0.06, ..Particle::new(pos, d * (5.0 + r * 6.0), 0.15 + r * 0.25, (0.05, 0.02), ([0.75, 0.9, 1.0], [0.3, 0.5, 1.0]), 1.0, 0.0, 3.0, true) },
                "splash" => Particle { stretch: 0.03, floor: Some(pos.y - 0.05), bounce: 0.0, ..Particle::new(pos, Vec3::new(d.x * 2.0, 2.5 + r * 2.5, d.z * 2.0), 0.5 + r * 0.4, (0.07, 0.04), ([0.75, 0.85, 1.0], [0.6, 0.7, 0.9]), 0.8, -9.0, 0.5, false) },
                "snow" => Particle::new(pos + jitter * 8.0, Vec3::new(d.x * 0.3, -0.4, d.z * 0.3), 2.0 + r * 2.0, (0.05, 0.04), ([1.0, 1.0, 1.0], [0.9, 0.95, 1.0]), 0.9, -0.6, 1.2, false),
                other => return Err(tr!("unknown effect `{other}` (use {})", "efeito desconhecido `{other}` (use {})", PRESETS.join(", "))),
            };
            if let Some(t) = tint {
                p.color = (t, [t[0] * 0.6, t[1] * 0.6, t[2] * 0.6]);
            }
            p.seed = (self.rand() * 61.0) as u8;
            self.list.push(p);
        }
        Ok(())
    }

    /// Where an emitter's shape puts a new particle and which way it goes, in the entity's space.
    fn spawn_point(&mut self, e: &Emitter) -> (Vec3, Vec3) {
        match e.shape.as_str() {
            "sphere" => {
                let d = self.dir();
                (d * e.radius * self.rand().cbrt(), d)
            }
            "box" => {
                let b = Vec3::from(e.box_size) * 0.5;
                let p = Vec3::new((self.rand() * 2.0 - 1.0) * b.x, (self.rand() * 2.0 - 1.0) * b.y, (self.rand() * 2.0 - 1.0) * b.z);
                (p, self.dir())
            }
            "cone" => {
                // up the entity's Y axis, opening by `cone` degrees
                let a = self.rand() * std::f32::consts::TAU;
                let tilt = (self.rand().sqrt() * e.cone.clamp(0.0, 89.0)).to_radians();
                let d = Vec3::new(a.cos() * tilt.sin(), tilt.cos(), a.sin() * tilt.sin());
                (Vec3::new(a.cos(), 0.0, a.sin()) * e.radius * self.rand(), d)
            }
            "ring" => {
                let a = self.rand() * std::f32::consts::TAU;
                let p = Vec3::new(a.cos(), 0.0, a.sin()) * e.radius;
                (p, (Vec3::Y * 0.8 + p.normalize_or_zero() * 0.2).normalize_or(Vec3::Y))
            }
            _ => (Vec3::ZERO, self.dir()),
        }
    }

    fn spawn(&mut self, owner: u64, e: &Emitter, world: Mat4) {
        let (local, dir) = self.spawn_point(e);
        let pos = world.transform_point3(local);
        let d = world.transform_vector3(dir).normalize_or(Vec3::Y);
        let speed = self.range(e.speed);
        let life = self.range(e.life).max(0.05);
        let spin = (self.rand() * 2.0 - 1.0) * e.spin.to_radians();
        let angle = self.rand() * std::f32::consts::TAU;
        let p = Particle {
            sprite: sprite_index(&e.sprite),
            stretch: e.stretch,
            spin,
            angle,
            floor: e.collide.then_some(e.floor),
            bounce: e.bounce,
            owner,
            follow: e.follow,
            seed: (self.rand() * 61.0) as u8,
            ..Particle::new(pos, d * speed, life, (e.size_start, e.size_end), (e.color_start, e.color_end), e.alpha, e.gravity, e.drag, e.glow)
        };
        self.list.push(p);
    }

    /// Runs one emitter for `dt` seconds (an entity's component; `id` tells it apart).
    pub fn emit(&mut self, id: u64, e: &Emitter, world: Mat4, dt: f32) {
        let here = world.w_axis.truncate();
        let mut st = self.states.remove(&id).unwrap_or_default();
        // particles that follow the entity move with it
        if let Some(last) = st.last {
            let moved = here - last;
            if moved.length_squared() > 0.0 && e.follow {
                for p in self.list.iter_mut().filter(|p| p.owner == id && p.follow) {
                    p.pos += moved;
                }
            }
        }
        st.last = Some(here);
        let alive = self.list.iter().filter(|p| p.owner == id).count();
        let room = (e.max as usize).saturating_sub(alive);
        if e.playing {
            let mut n = 0usize;
            if !st.started {
                st.started = true;
                n += e.burst as usize;
            }
            let ended = !e.looping && st.t >= e.duration.max(0.0);
            if !ended {
                st.owed += e.rate.max(0.0) * dt;
                n += st.owed as usize;
                st.owed = st.owed.fract();
            }
            st.t += dt;
            if e.looping && e.duration > 0.0 && st.t >= e.duration {
                st.t -= e.duration;
                n += e.burst as usize;
            }
            let n = n.min(room).min(600);
            self.make_room(n);
            for _ in 0..n {
                self.spawn(id, e, world);
            }
            if e.light > 0.0 {
                // flicker: two waves and a little noise
                let t = self.time * 9.0 + (id % 97) as f32;
                let wave = (t.sin() * 0.5 + (t * 2.37).sin() * 0.3 + (self.rand() - 0.5) * 0.4) * e.flicker;
                let k = e.light * (1.0 + wave).max(0.1);
                let c = e.color_start;
                self.lights.push(FxLight { pos: here + Vec3::Y * 0.2, color: [c[0] * k, c[1] * k, c[2] * k], range: e.light_range });
            }
        } else {
            st.started = false;
            st.t = 0.0;
            st.owed = 0.0;
        }
        self.states.insert(id, st);
    }

    /// `fx.play(effect, position)`: one cycle of an effect at a place.
    pub fn play(&mut self, e: Emitter, at: Mat4) {
        let id = self.next_temp;
        self.next_temp += 1;
        let secs = if e.duration > 0.0 { e.duration } else { 2.0 };
        self.playing.push((Emitter { playing: true, looping: false, ..e }, at, secs, id));
    }

    /// Runs the emitters of a scene (entities with the component, visible) and the effects
    /// started with `fx.play`, then moves every particle.
    pub fn run(&mut self, scene: &crate::scene::Scene, dt: f32) {
        self.lights.clear();
        self.time += dt;
        let mut seen = std::collections::HashSet::new();
        for ent in &scene.entities {
            if let Some(e) = &ent.emitter {
                if scene.is_visible(ent.id) {
                    let w = scene.world_matrix(ent.id);
                    // the emitter's own scale would squash its shapes: keep rotation and place
                    let (_, rot, pos) = w.to_scale_rotation_translation();
                    let w = Mat4::from_rotation_translation(rot, pos);
                    self.emit(ent.id, e, w, dt);
                    seen.insert(ent.id);
                }
            }
        }
        let mut playing = std::mem::take(&mut self.playing);
        for (e, at, left, id) in playing.iter_mut() {
            self.emit(*id, e, *at, dt);
            *left -= dt;
            seen.insert(*id);
        }
        playing.retain(|p| p.2 > 0.0);
        self.playing = playing;
        self.states.retain(|id, _| seen.contains(id));
        self.update(dt);
    }

    pub fn update(&mut self, dt: f32) {
        for p in &mut self.list {
            p.age += dt;
            p.vel.y += p.gravity * dt;
            p.vel *= (-p.drag.max(0.0) * dt).exp();
            p.pos += p.vel * dt;
            p.angle += p.spin * dt;
            if let Some(floor) = p.floor {
                if p.pos.y < floor && p.vel.y < 0.0 {
                    p.pos.y = floor;
                    if p.bounce > 0.0 {
                        p.vel.y = -p.vel.y * p.bounce;
                        p.vel.x *= 0.7;
                        p.vel.z *= 0.7;
                    } else {
                        // rain and drops end where they land; snow settles
                        p.vel = Vec3::ZERO;
                        p.gravity = 0.0;
                        p.age = p.age.max(p.life - 0.25);
                    }
                }
            }
        }
        self.list.retain(|p| p.age < p.life);
    }

    pub fn clear(&mut self) {
        self.list.clear();
        self.playing.clear();
        self.states.clear();
        self.lights.clear();
    }

    /// The particles as the renderer draws them.
    pub fn sprites(&self) -> Vec<Sprite> {
        self.list.iter().map(|p| p.sprite()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bursts_move_fade_and_end() {
        let mut fx = Particles::default();
        fx.burst(Vec3::ZERO, "sparks", 50, None, Vec3::Y).unwrap();
        fx.burst(Vec3::ZERO, "smoke", 10, Some([1.0, 0.0, 0.0]), Vec3::Y).unwrap();
        assert_eq!(fx.list.len(), 60);
        assert!(fx.burst(Vec3::ZERO, "glitter", 1, None, Vec3::Y).is_err());
        fx.update(0.1);
        assert!(fx.list.iter().filter(|p| p.glow).all(|p| p.pos.length() > 0.1), "sparks fly out");
        let smoke = fx.list.iter().find(|p| !p.glow).unwrap();
        assert!(smoke.look().1[0] > smoke.look().1[1], "tinted red");
        // sparks are drawn stretched along their motion, smoke as turning puffs
        let sp = fx.list.iter().find(|p| p.glow).unwrap().sprite();
        assert!(sp.vel.length() > 0.0 && sp.shape == 1);
        for _ in 0..40 {
            fx.update(0.1);
        }
        assert!(fx.list.is_empty(), "everything ends");
        for preset in PRESETS {
            fx.burst(Vec3::ZERO, preset, 10, None, Vec3::Y).unwrap();
        }
        fx.list.clear();
        fx.burst(Vec3::ZERO, "explosion", 30, None, Vec3::Y).unwrap();
        assert!(fx.list.len() >= 40);
        // there is a cap, so a script in a loop cannot freeze the game
        for _ in 0..100 {
            fx.burst(Vec3::ZERO, "dust", 400, None, Vec3::Y).unwrap();
        }
        assert!(fx.list.len() <= MAX);
    }

    #[test]
    fn emitters_keep_a_rate_follow_their_entity_bounce_and_light() {
        let mut fx = Particles::default();
        let torch = effect("torch").unwrap();
        let mut at = Mat4::from_translation(Vec3::new(2.0, 1.0, 0.0));
        for _ in 0..30 {
            fx.lights.clear();
            fx.emit(7, &torch, at, 1.0 / 30.0);
            fx.update(1.0 / 30.0);
        }
        // about 34 a second living about half a second
        let n = fx.list.len();
        assert!((8..=40).contains(&n), "{n} particles");
        assert_eq!(fx.lights.len(), 1, "the torch lights its surroundings");
        // carried a metre to the side, its flame goes along
        let before: Vec3 = fx.list.iter().map(|p| p.pos).sum::<Vec3>() / n as f32;
        at = Mat4::from_translation(Vec3::new(3.0, 1.0, 0.0));
        fx.emit(7, &torch, at, 0.0);
        let after: Vec3 = fx.list.iter().filter(|p| p.owner == 7).map(|p| p.pos).sum::<Vec3>() / fx.list.iter().filter(|p| p.owner == 7).count() as f32;
        assert!((after.x - before.x - 1.0).abs() < 0.2, "moved with it: {before} -> {after}");
        // stopped: no new particles, the old ones end
        let off = Emitter { playing: false, ..torch.clone() };
        for _ in 0..60 {
            fx.emit(7, &off, at, 1.0 / 30.0);
            fx.update(1.0 / 30.0);
        }
        assert!(fx.list.is_empty());
        // sparks bounce on the ground instead of falling through
        let sparks = Emitter { floor: 0.0, ..effect("sparks").unwrap() };
        let up = Mat4::from_translation(Vec3::new(0.0, 0.5, 0.0));
        for _ in 0..40 {
            fx.emit(9, &sparks, up, 1.0 / 60.0);
            fx.update(1.0 / 60.0);
        }
        assert!(fx.list.iter().all(|p| p.pos.y >= -0.001), "nothing below the floor");
        // every named effect can be made and read back from a file
        for name in EFFECTS {
            let e = effect(name).unwrap();
            let back: Emitter = serde_json::from_str(&serde_json::to_string(&e).unwrap()).unwrap();
            assert_eq!(e, back);
        }
        // a non-looping effect plays one cycle and stops
        let mut fx = Particles::default();
        fx.play(Emitter { duration: 0.5, ..effect("magic").unwrap() }, Mat4::IDENTITY);
        let scene = crate::scene::Scene::empty();
        for _ in 0..30 {
            fx.run(&scene, 1.0 / 30.0);
        }
        assert!(fx.playing.is_empty());
        for _ in 0..90 {
            fx.run(&scene, 1.0 / 30.0);
        }
        assert!(fx.list.is_empty());
    }

    #[test]
    fn non_following_emitter_respects_max_and_preserves_stable_seed() {
        let mut fx = Particles::default();
        let e = Emitter {
            follow: false,
            rate: 200.0,
            max: 12,
            life: [5.0, 5.0],
            ..effect("smoke").unwrap()
        };
        for _ in 0..20 {
            fx.emit(42, &e, Mat4::IDENTITY, 1.0 / 20.0);
            fx.update(1.0 / 20.0);
        }
        assert!(fx.list.len() <= 12, "emitter max must cap non-following particles: {}", fx.list.len());
        let first_seed = fx.list[0].seed;
        let sprites = fx.sprites();
        assert!(sprites.iter().any(|s| s.seed == first_seed));
    }
}
