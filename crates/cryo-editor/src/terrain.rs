//! Terrain: ground with hills and valleys, made from a height map (a grayscale image).
//!
//! A terrain is a small text file with the `.terrain` extension, used as an entity's model:
//!
//! ```text
//! heightmap = valley.png      # grayscale, 8 or 16 bits; white is high
//! size = 200 200              # width (X) and depth (Z) in metres, centred on the entity
//! height = 30                 # metres between black and white
//! base = -1                   # height of black
//! texture = tex_grass.jpg     # ground texture, repeated every `tile` metres
//! tile = 6
//! steep_texture = tex_cliff.jpg   # used where the slope is steeper than `steep` (optional)
//! steep_tile = 10
//! steep = 0.82                # 1 = flat, 0.7 is about 45 degrees
//! color = 1 1 1
//! roughness = 0.9
//!
//! layer = dirt                # painted over it: a ready ground (`ground::READY`) or a picture
//! layer_tile = 4
//! layer_color = 1 1 1
//! layer_roughness = 0.9
//! paint = valley_paint.png    # where: a square for each layer, one under the other
//! paint_squares = 1
//!
//! plant = pine                # grows on it: a ready plant (`plants::READY`) or a model
//! plant_density = 0.02        # in each square metre
//! plant_size = 0.8 1.3        # and so on: see `Plant`
//! planted = valley_plants.png
//! planted_squares = 1
//! ```
//!
//! With a Mesh collider the terrain collides as a height field: fast, whatever its size, and
//! rays (`scene.raycast`) hit it too.
//!
//! Over the ground go up to eight **layers** (paths, sand, snow) and up to eight kinds of
//! **plants** (see `plants.rs`), each where a picture says. The editor sculpts and paints all of it
//! with a brush (see `terrain_mode.rs`), and writes these same files.

use crate::assets::{load_texture, next_id, Blend, LayerLook, Layers, Material, SubMesh, TextureData};
use crate::plants::{Sowing, Trunks};
use glam::{Vec2, Vec3};
use std::path::Path;
use std::sync::Arc;

/// Heights on a regular grid, in the terrain's own space (centred on the origin).
#[derive(Clone, Debug, PartialEq)]
pub struct Heightfield {
    pub cols: usize,
    pub rows: usize,
    pub size: Vec2,
    pub heights: Vec<f32>,
    /// The trunks of what grows on it.
    pub trunks: Trunks,
}

impl Heightfield {
    fn at(&self, c: usize, r: usize) -> f32 {
        self.heights[r.min(self.rows - 1) * self.cols + c.min(self.cols - 1)]
    }

    fn grid(&self, x: f32, z: f32) -> (f32, f32) {
        let gx = (x / self.size.x + 0.5) * (self.cols - 1) as f32;
        let gz = (z / self.size.y + 0.5) * (self.rows - 1) as f32;
        (gx, gz)
    }

    /// Whether (x, z) lies over the terrain.
    pub fn covers(&self, x: f32, z: f32) -> bool {
        x.abs() <= self.size.x * 0.5 && z.abs() <= self.size.y * 0.5
    }

    /// Ground height at (x, z), following the same two triangles per cell as the mesh.
    pub fn height(&self, x: f32, z: f32) -> f32 {
        let (gx, gz) = self.grid(x, z);
        let gx = gx.clamp(0.0, (self.cols - 1) as f32 - 1e-4);
        let gz = gz.clamp(0.0, (self.rows - 1) as f32 - 1e-4);
        let (c, r) = (gx.floor() as usize, gz.floor() as usize);
        let (fx, fz) = (gx - c as f32, gz - r as f32);
        let (h00, h10, h01, h11) = (self.at(c, r), self.at(c + 1, r), self.at(c, r + 1), self.at(c + 1, r + 1));
        if fx + fz <= 1.0 {
            h00 + (h10 - h00) * fx + (h01 - h00) * fz
        } else {
            h11 + (h01 - h11) * (1.0 - fx) + (h10 - h11) * (1.0 - fz)
        }
    }

    /// Upward surface normal at (x, z).
    pub fn normal(&self, x: f32, z: f32) -> Vec3 {
        let dx = self.size.x / (self.cols - 1) as f32;
        let dz = self.size.y / (self.rows - 1) as f32;
        let hx = self.size.x * 0.5;
        let hz = self.size.y * 0.5;
        let x0 = (x - dx * 0.5).clamp(-hx, hx);
        let x1 = (x + dx * 0.5).clamp(-hx, hx);
        let z0 = (z - dz * 0.5).clamp(-hz, hz);
        let z1 = (z + dz * 0.5).clamp(-hz, hz);
        let sx = (self.height(x1, z) - self.height(x0, z)) / (x1 - x0).max(1e-5);
        let sz = (self.height(x, z1) - self.height(x, z0)) / (z1 - z0).max(1e-5);
        Vec3::new(-sx, 1.0, -sz).normalize()
    }

    /// First hit of a ray (in the terrain's space) with the ground, as a distance along `dir`.
    pub fn raycast(&self, origin: Vec3, dir: Vec3, max: f32) -> Option<f32> {
        let cell = (self.size.x / (self.cols - 1) as f32).min(self.size.y / (self.rows - 1) as f32);
        let step = (cell * 0.5).max(0.05);
        let above = |t: f32| {
            let p = origin + dir * t;
            p.y - self.height(p.x, p.z)
        };
        let mut t = 0.0;
        let mut prev = if self.covers(origin.x, origin.z) {
            let d = above(0.0);
            if d < 0.0 {
                return None; // starts underground
            }
            d
        } else {
            f32::INFINITY
        };
        while t < max {
            let next = (t + step).min(max);
            let p = origin + dir * next;
            let d = if self.covers(p.x, p.z) { above(next) } else { f32::INFINITY };
            if d <= 0.0 && prev > 0.0 && prev.is_finite() {
                let (mut lo, mut hi) = (t, next);
                for _ in 0..20 {
                    let m = (lo + hi) * 0.5;
                    if above(m) > 0.0 { lo = m } else { hi = m }
                }
                return Some(hi);
            }
            prev = d;
            t = next;
        }
        None
    }
}

/// The most layers that can be painted over the ground, and the most kinds of plants.
pub const MOST: usize = 8;

/// What a `.terrain` file says.
#[derive(Clone, Debug, PartialEq)]
pub struct Recipe {
    pub heightmap: String,
    pub size: Vec2,
    /// Metres between black and white, and the height of black.
    pub height: f32,
    pub base: f32,
    pub texture: String,
    pub tile: f32,
    pub steep_texture: String,
    pub steep_tile: f32,
    pub steep: f32,
    pub color: [f32; 3],
    pub rough: f32,
    /// What is painted over the ground, and the picture that says where: a square for each, one
    /// under the other.
    pub layers: Vec<Layer>,
    pub paint: String,
    pub paint_squares: usize,
    /// What grows on it, and the same kind of picture.
    pub plants: Vec<Plant>,
    pub planted: String,
    pub planted_squares: usize,
}

/// Something painted over the ground: a path, sand, snow.
#[derive(Clone, Debug, PartialEq)]
pub struct Layer {
    /// One of `ground::READY`, a picture, or nothing: only the colour.
    pub texture: String,
    pub tile: f32,
    pub color: [f32; 3],
    pub rough: f32,
}

/// Something that grows on a terrain.
#[derive(Clone, Debug, PartialEq)]
pub struct Plant {
    /// One of `plants::READY`, or a model.
    pub model: String,
    /// How many there are in a square metre where the most were painted.
    pub density: f32,
    /// From how small to how large.
    pub size: [f32; 2],
    pub color: [f32; 3],
    /// How far away it is still drawn.
    pub distance: f32,
    pub shadow: bool,
    /// The trunk that nothing goes through: how thick (its radius) and how tall. 0: there is none.
    pub trunk: [f32; 2],
}

impl Default for Recipe {
    fn default() -> Self {
        Recipe {
            heightmap: String::new(),
            size: Vec2::splat(100.0),
            height: 10.0,
            base: 0.0,
            texture: String::new(),
            tile: 5.0,
            steep_texture: String::new(),
            steep_tile: 8.0,
            steep: 0.8,
            color: [1.0; 3],
            rough: 0.9,
            layers: vec![],
            paint: String::new(),
            paint_squares: 0,
            plants: vec![],
            planted: String::new(),
            planted_squares: 0,
        }
    }
}

impl Layer {
    pub fn new(texture: &str) -> Layer {
        Layer { texture: texture.to_string(), tile: 4.0, color: [1.0; 3], rough: 0.9 }
    }
}

fn number(v: f32) -> String {
    format!("{}", (v as f64 * 1e4).round() / 1e4)
}

fn numbers(all: &[f32]) -> String {
    all.iter().map(|v| number(*v)).collect::<Vec<_>>().join(" ")
}

/// Written before what the editor adds to a file, which it writes again every time.
const PAINTED: &str = "# painted in the editor (white is where it shows): a square for each layer, one under the other";
const PLANTED: &str = "# what grows: how many in a square metre, how large, how far it is seen, and its trunk (radius, height)";

/// The key and the value of a line, without its comment.
fn entry(line: &str) -> Option<(&str, &str)> {
    let (key, value) = line.split('#').next()?.split_once('=')?;
    Some((key.trim(), value.trim()))
}

fn is_list(key: &str) -> bool {
    ["layer", "paint", "plant"].iter().any(|k| key.starts_with(k))
}

impl Recipe {
    pub fn read(src: &str) -> Recipe {
        let mut r = Recipe::default();
        for (key, value) in src.lines().filter_map(entry) {
            let nums: Vec<f32> = value.split_whitespace().filter_map(|n| n.parse().ok()).filter(|n: &f32| n.is_finite()).collect();
            let first = |other: f32| nums.first().copied().unwrap_or(other);
            let two = |other: [f32; 2]| [first(other[0]), nums.get(1).copied().unwrap_or(other[1])];
            let three = |other: [f32; 3]| if nums.len() >= 3 { [nums[0], nums[1], nums[2]] } else { other };
            match key {
                "heightmap" => r.heightmap = value.to_string(),
                "size" => r.size = Vec2::new(first(r.size.x), nums.get(1).copied().unwrap_or(first(r.size.y))).max(Vec2::splat(0.1)),
                "height" => r.height = first(r.height),
                "base" => r.base = first(r.base),
                "texture" => r.texture = value.to_string(),
                "tile" => r.tile = first(r.tile).max(0.01),
                "steep_texture" => r.steep_texture = value.to_string(),
                "steep_tile" => r.steep_tile = first(r.steep_tile).max(0.01),
                "steep" => r.steep = first(r.steep),
                "color" => r.color = three(r.color),
                "roughness" => r.rough = first(r.rough).clamp(0.02, 1.0),
                "layer" if r.layers.len() < MOST => r.layers.push(Layer::new(value)),
                "paint" => r.paint = value.to_string(),
                "paint_squares" => r.paint_squares = first(0.0) as usize,
                "plant" if r.plants.len() < MOST => r.plants.push(crate::plants::usual(value)),
                "planted" => r.planted = value.to_string(),
                "planted_squares" => r.planted_squares = first(0.0) as usize,
                _ => {
                    if let Some(l) = r.layers.last_mut() {
                        match key {
                            "layer_tile" => l.tile = first(l.tile).max(0.01),
                            "layer_color" => l.color = three(l.color),
                            "layer_roughness" => l.rough = first(l.rough).clamp(0.02, 1.0),
                            _ => {}
                        }
                    }
                    if let Some(p) = r.plants.last_mut() {
                        match key {
                            "plant_density" => p.density = first(p.density).clamp(0.0, crate::plants::THICKEST),
                            "plant_size" => p.size = two(p.size).map(|v| v.clamp(0.01, 100.0)),
                            "plant_color" => p.color = three(p.color),
                            "plant_distance" => p.distance = first(p.distance).clamp(1.0, 5000.0),
                            "plant_shadow" => p.shadow = value == "yes" || first(0.0) > 0.0,
                            "plant_trunk" => p.trunk = two(p.trunk).map(|v| v.clamp(0.0, 100.0)),
                            _ => {}
                        }
                    }
                }
            }
        }
        r
    }

    fn singles(&self) -> [(&'static str, String); 11] {
        [
            ("heightmap", self.heightmap.clone()),
            ("size", numbers(&self.size.to_array())),
            ("height", number(self.height)),
            ("base", number(self.base)),
            ("texture", self.texture.clone()),
            ("tile", number(self.tile)),
            ("steep_texture", self.steep_texture.clone()),
            ("steep_tile", number(self.steep_tile)),
            ("steep", number(self.steep)),
            ("color", numbers(&self.color)),
            ("roughness", number(self.rough)),
        ]
    }

    /// The text of the file, saying what this says. Of the one it had, the lines about what did
    /// not change stay as someone wrote them, and so do the comments.
    pub fn write(&self, old: &str) -> String {
        let (now, was, usual) = (self.singles(), Recipe::read(old).singles(), Recipe::default().singles());
        let mut out: Vec<String> = vec![];
        let mut said = vec![];
        for line in old.lines().filter(|l| ![PAINTED, PLANTED].contains(&l.trim())) {
            let Some((key, _)) = entry(line) else {
                out.push(line.to_string());
                continue;
            };
            if is_list(key) {
                continue;
            }
            match now.iter().position(|(k, _)| *k == key) {
                Some(i) => {
                    said.push(i);
                    let comment = line.split_once('#').map(|(_, c)| format!("  #{c}")).unwrap_or_default();
                    out.push(if now[i] == was[i] { line.to_string() } else { format!("{key} = {}{comment}", now[i].1) });
                }
                None => out.push(line.to_string()),
            }
        }
        while out.last().is_some_and(|l| l.trim().is_empty()) {
            out.pop();
        }
        for (i, (key, value)) in now.iter().enumerate() {
            if !said.contains(&i) && now[i] != usual[i] {
                out.push(format!("{key} = {value}"));
            }
        }
        if !self.layers.is_empty() {
            out.extend([String::new(), PAINTED.to_string(), format!("paint = {}", self.paint), format!("paint_squares = {}", self.paint_squares)]);
        }
        for l in &self.layers {
            out.push(format!("layer = {}", l.texture));
            out.push(format!("layer_tile = {}", number(l.tile)));
            out.push(format!("layer_color = {}", numbers(&l.color)));
            out.push(format!("layer_roughness = {}", number(l.rough)));
        }
        if !self.plants.is_empty() {
            out.extend([String::new(), PLANTED.to_string(), format!("planted = {}", self.planted), format!("planted_squares = {}", self.planted_squares)]);
        }
        for p in &self.plants {
            out.push(format!("plant = {}", p.model));
            out.push(format!("plant_density = {}", number(p.density)));
            out.push(format!("plant_size = {}", numbers(&p.size)));
            out.push(format!("plant_color = {}", numbers(&p.color)));
            out.push(format!("plant_distance = {}", number(p.distance)));
            out.push(format!("plant_shadow = {}", if p.shadow { "yes" } else { "no" }));
            out.push(format!("plant_trunk = {}", numbers(&p.trunk)));
        }
        out.join("\n") + "\n"
    }
}

/// Part of a grid: its first and last columns, and its first and last rows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Patch {
    pub cols: [usize; 2],
    pub rows: [usize; 2],
}

impl Patch {
    /// What a circle touches of a grid with a place at each edge, or `None` if it is all outside.
    fn around(at: Vec2, radius: f32, size: Vec2, [cols, rows]: [usize; 2]) -> Option<Patch> {
        let along = |at: f32, size: f32, count: usize| {
            let place = |v: f32| (v / size + 0.5) * (count - 1) as f32;
            let (lo, hi) = (place(at - radius).ceil().max(0.0), place(at + radius).floor().min((count - 1) as f32));
            (lo <= hi).then_some([lo as usize, hi as usize])
        };
        Some(Patch { cols: along(at.x, size.x, cols)?, rows: along(at.y, size.y, rows)? })
    }

    fn places(self) -> impl Iterator<Item = (usize, usize)> {
        (self.rows[0]..=self.rows[1]).flat_map(move |r| (self.cols[0]..=self.cols[1]).map(move |c| (c, r)))
    }

    pub fn join(self, other: Patch) -> Patch {
        let wide = |a: [usize; 2], b: [usize; 2]| [a[0].min(b[0]), a[1].max(b[1])];
        Patch { cols: wide(self.cols, other.cols), rows: wide(self.rows, other.rows) }
    }
}

/// How much there is of each of a few things at each place of a terrain, from 0 to 255.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Map {
    pub cols: usize,
    pub rows: usize,
    /// One for each thing (shared until it changes: undoing keeps many of them).
    pub levels: Vec<Arc<Vec<u8>>>,
}

impl Map {
    /// An empty map with a place every `step` metres or so.
    pub fn new(size: Vec2, step: f32, most: u32, count: usize) -> Map {
        let side = |metres: f32| ((metres / step) as u32).next_power_of_two().clamp(64, most) as usize;
        let mut map = Map { cols: side(size.x), rows: side(size.y), levels: vec![] };
        (0..count).for_each(|_| map.add());
        map
    }

    pub fn add(&mut self) {
        self.levels.push(Arc::new(vec![0; self.cols * self.rows]));
    }

    fn read(path: &Path, squares: usize, count: usize) -> Result<Map, String> {
        let img = image::open(path).map_err(|e| tr!("could not read {} ({e})", "não foi possível ler {} ({e})", path.display()))?.to_luma8();
        let (cols, rows) = (img.width() as usize, img.height() as usize / squares.max(1));
        if cols < 2 || rows < 2 {
            return Err(tr!("{} is too small", "{} é pequena demais", path.display()));
        }
        let mut map = Map { cols, rows, levels: img.as_raw().chunks_exact(cols * rows).take(squares.min(count)).map(|l| Arc::new(l.to_vec())).collect() };
        while map.levels.len() < count {
            map.add();
        }
        Ok(map)
    }

    /// The picture: a square for each thing, one under the other.
    fn picture(&self) -> Option<image::GrayImage> {
        let all = self.levels.iter().flat_map(|l| l.iter().copied()).collect();
        image::GrayImage::from_raw(self.cols as u32, (self.rows * self.levels.len()) as u32, all)
    }

    /// How much there is of something, from 0 to 1. `u`, `v`: from 0 to 1 across the terrain.
    pub fn at(&self, which: usize, u: f32, v: f32) -> f32 {
        let Some(level) = self.levels.get(which) else { return 0.0 };
        let (x, y) = (u.clamp(0.0, 1.0) * (self.cols - 1) as f32, v.clamp(0.0, 1.0) * (self.rows - 1) as f32);
        let (c, r) = ((x as usize).min(self.cols - 2), (y as usize).min(self.rows - 2));
        let (fx, fy) = (x - c as f32, y - r as f32);
        let l = |c: usize, r: usize| level[r * self.cols + c] as f32 / 255.0;
        (l(c, r) * (1.0 - fx) + l(c + 1, r) * fx) * (1.0 - fy) + (l(c, r + 1) * (1.0 - fx) + l(c + 1, r + 1) * fx) * fy
    }
}

/// A round brush, in metres.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Brush {
    pub radius: f32,
    /// How much it does in a second, from 0 to 1.
    pub strength: f32,
    /// How much of the radius it takes to go away towards its edge.
    pub soft: f32,
}

impl Brush {
    /// How much of the brush there is so far from its middle.
    pub fn at(&self, away: f32) -> f32 {
        let edge = (self.radius * self.soft).max(1e-4);
        let left = ((self.radius - away) / edge).clamp(0.0, 1.0);
        left * left * (3.0 - 2.0 * left)
    }
}

/// What a brush does to the heights.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Sculpt {
    Raise,
    Lower,
    Smooth,
    /// Takes everything to one height.
    Flatten(f32),
}

impl Heightfield {
    fn place(&self, c: usize, r: usize) -> Vec2 {
        Vec2::new(c as f32 / (self.cols - 1) as f32 - 0.5, r as f32 / (self.rows - 1) as f32 - 0.5) * self.size
    }

    /// Moves the ground under a brush for some time. Returns what changed.
    pub fn sculpt(&mut self, at: Vec2, brush: &Brush, how: Sculpt, seconds: f32) -> Option<Patch> {
        let patch = Patch::around(at, brush.radius, self.size, [self.cols, self.rows])?;
        // (each place looks at the ones around it as they were)
        let before = matches!(how, Sculpt::Smooth).then(|| self.heights.clone());
        // the larger the brush, the faster: a hill takes as long as a mound
        let metres = brush.strength * seconds * (brush.radius * 1.2).max(1.0);
        let share = 1.0 - (-brush.strength * seconds * 10.0).exp();
        for (c, r) in patch.places() {
            let k = brush.at(self.place(c, r).distance(at));
            let h = self.heights[r * self.cols + c];
            let to = match how {
                Sculpt::Raise => h + metres * k,
                Sculpt::Lower => h - metres * k,
                Sculpt::Flatten(to) => h + (to - h) * share * k,
                Sculpt::Smooth => {
                    let was = before.as_ref().unwrap();
                    let (mut sum, mut n) = (0.0, 0.0);
                    for (c, r) in Patch::near(c, r, 2, [self.cols, self.rows]).places() {
                        sum += was[r * self.cols + c];
                        n += 1.0;
                    }
                    h + (sum / n - h) * share * k
                }
            };
            self.heights[r * self.cols + c] = to;
        }
        Some(patch)
    }
}

impl Patch {
    fn near(c: usize, r: usize, by: usize, [cols, rows]: [usize; 2]) -> Patch {
        Patch { cols: [c.saturating_sub(by), (c + by).min(cols - 1)], rows: [r.saturating_sub(by), (r + by).min(rows - 1)] }
    }

    fn wider(self, by: usize, count: [usize; 2]) -> Patch {
        Patch::near(self.cols[0], self.rows[0], by, count).join(Patch::near(self.cols[1], self.rows[1], by, count))
    }
}

/// A stroke of a brush over a map: how much of each place it covered so far. (Adding little by
/// little to numbers without decimals would lose what each moment adds.)
pub struct Stroke {
    before: Map,
    covered: Vec<f32>,
}

impl Stroke {
    pub fn new(map: &Map) -> Stroke {
        Stroke { before: map.clone(), covered: vec![0.0; map.cols * map.rows] }
    }

    /// Goes on for some time at a place. `which`: what is painted, or (`erase`) taken away. Without
    /// it, all of them are taken away.
    /// `alone`: where it goes, there is less of the others. Returns what changed.
    pub fn go(&mut self, map: &mut Map, size: Vec2, at: Vec2, brush: &Brush, seconds: f32, which: Option<usize>, erase: bool, alone: bool) -> Option<Patch> {
        let patch = Patch::around(at, brush.radius, size, [map.cols, map.rows])?;
        for (c, r) in patch.places() {
            let place = Vec2::new(c as f32 / (map.cols - 1) as f32 - 0.5, r as f32 / (map.rows - 1) as f32 - 0.5) * size;
            let k = brush.at(place.distance(at));
            let covered = &mut self.covered[r * map.cols + c];
            // at full strength, a touch is enough
            *covered += (1.0 - *covered) * (1.0 - (-brush.strength * brush.strength * seconds * 40.0 * k).exp()).min(k);
        }
        for (i, was) in self.before.levels.iter().enumerate() {
            let mine = which == Some(i);
            if !mine && (erase || !alone) && which.is_some() {
                continue;
            }
            let to = if mine && !erase { 255.0 } else { 0.0 };
            for (c, r) in patch.places() {
                let p = r * map.cols + c;
                let now = (was[p] as f32 + (to - was[p] as f32) * self.covered[p]).round() as u8;
                if map.levels[i][p] != now {
                    Arc::make_mut(&mut map.levels[i])[p] = now;
                }
            }
        }
        Some(patch)
    }
}

/// A terrain as it is in its files: all that the brushes change. Copies are cheap: they share what
/// is the same.
#[derive(Clone)]
pub struct Ground {
    pub recipe: Recipe,
    pub field: Arc<Heightfield>,
    pub paint: Map,
    pub planted: Map,
}

/// Pictures already read, by the name in the file: the ground and its relief.
pub type Pictures = std::collections::HashMap<String, TexturePair>;
pub type TexturePair = (Option<Arc<TextureData>>, Option<Arc<TextureData>>);

fn texture_pair(dir: &Path, file: &str) -> TexturePair {
    if file.is_empty() {
        return (None, None);
    }
    if let Some((picture, relief)) = crate::ground::paint(file) {
        return (Some(Arc::new(picture)), Some(Arc::new(relief)));
    }
    let tex = load_texture(&dir.join(file)).ok().map(Arc::new);
    let normal = file.rsplit_once('.').and_then(|(s, e)| {
        [e, "png", "jpg", "jpeg", "dds", "ktx2"]
            .into_iter()
            .find_map(|ext| load_texture(&dir.join(format!("{s}_n.{ext}"))).ok().map(Arc::new))
    });
    (tex, normal)
}

/// Reads a `.terrain` file: the height field, the meshes that draw it, and what grows on it.
pub fn load(path: &Path) -> Result<(Heightfield, Vec<SubMesh>, Option<Arc<Sowing>>), String> {
    let ground = Ground::open(path)?;
    let dir = path.parent().unwrap_or(Path::new("."));
    let sowing = ground.sow();
    let trunks = Trunks::new(&ground.recipe.plants, &sowing);
    let subs = vec![ground.mesh(dir, &mut Pictures::default())];
    let field = Arc::try_unwrap(ground.field).unwrap_or_else(|f| (*f).clone());
    Ok((Heightfield { trunks, ..field }, subs, (!sowing.cells.is_empty()).then(|| Arc::new(sowing))))
}

/// Only the height field (for collisions; no textures, no mesh).
pub fn load_field(path: &Path) -> Result<Heightfield, String> {
    let ground = Ground::open(path)?;
    let trunks = Trunks::new(&ground.recipe.plants, &ground.sow());
    Ok(Heightfield { trunks, ..(*ground.field).clone() })
}

/// At most 513 samples a side keep the mesh drawable (about half a million triangles).
fn step_of(gray: &Gray) -> usize {
    (gray.width().max(gray.height()) as usize).saturating_sub(1).div_ceil(512).max(1)
}

type Gray = image::ImageBuffer<image::Luma<u16>, Vec<u16>>;

fn read_heights(path: &Path) -> Result<Gray, String> {
    let img = image::open(path).map_err(|e| tr!("could not read the heightmap ({e})", "não foi possível ler o mapa de alturas ({e})"))?;
    Ok(img.to_luma16())
}

impl Ground {
    pub fn open(path: &Path) -> Result<Ground, String> {
        let src = std::fs::read_to_string(path).map_err(|e| tr!("could not read ({e})", "não foi possível ler ({e})"))?;
        let dir = path.parent().unwrap_or(Path::new("."));
        let recipe = Recipe::read(&src);
        if recipe.heightmap.is_empty() {
            return Err(tr!("the terrain names no heightmap", "o terreno não diz qual é o mapa de alturas"));
        }
        let gray = read_heights(&dir.join(&recipe.heightmap))?;
        let step = step_of(&gray);
        let cols = (gray.width() as usize - 1) / step + 1;
        let rows = (gray.height() as usize - 1) / step + 1;
        if cols < 2 || rows < 2 {
            return Err(tr!("the heightmap is too small", "o mapa de alturas é pequeno demais"));
        }
        let mut heights = Vec::with_capacity(cols * rows);
        for r in 0..rows {
            for c in 0..cols {
                let v = gray.get_pixel((c * step) as u32, (r * step) as u32).0[0] as f32 / 65535.0;
                heights.push(recipe.base + v * recipe.height);
            }
        }
        let field = Arc::new(Heightfield { cols, rows, size: recipe.size, heights, trunks: Trunks::default() });
        let map = |file: &str, squares, count, empty: fn(Vec2, usize) -> Map| match file {
            "" => Ok(empty(recipe.size, count)),
            file if count > 0 => Map::read(&dir.join(file), squares, count),
            _ => Ok(empty(recipe.size, 0)),
        };
        let paint = map(&recipe.paint, recipe.paint_squares, recipe.layers.len(), Ground::no_paint)?;
        let planted = map(&recipe.planted, recipe.planted_squares, recipe.plants.len(), Ground::no_plants)?;
        Ok(Ground { recipe, field, paint, planted })
    }

    fn no_paint(size: Vec2, count: usize) -> Map {
        Map::new(size, 0.4, 1024, count)
    }

    fn no_plants(size: Vec2, count: usize) -> Map {
        Map::new(size, 0.8, 512, count)
    }

    /// Adds something to paint with, or to plant. Returns which one it is.
    pub fn add_layer(&mut self, layer: Layer) -> Option<usize> {
        if self.recipe.layers.len() >= MOST {
            return None;
        }
        self.recipe.layers.push(layer);
        self.paint.add();
        Some(self.recipe.layers.len() - 1)
    }

    pub fn add_plant(&mut self, plant: Plant) -> Option<usize> {
        if self.recipe.plants.len() >= MOST {
            return None;
        }
        self.recipe.plants.push(plant);
        self.planted.add();
        Some(self.recipe.plants.len() - 1)
    }

    pub fn remove_layer(&mut self, i: usize) {
        self.recipe.layers.remove(i);
        self.paint.levels.remove(i);
    }

    pub fn remove_plant(&mut self, i: usize) {
        self.recipe.plants.remove(i);
        self.planted.levels.remove(i);
    }

    pub fn sow(&self) -> Sowing {
        Sowing::new(&self.recipe.plants, &self.field, &self.planted)
    }

    /// Writes the files of the terrain. `was`: how it was when they were read, to leave alone the
    /// ones of what did not change.
    pub fn save(&mut self, path: &Path, was: Option<&Ground>) -> Result<(), String> {
        let dir = path.parent().unwrap_or(Path::new("."));
        let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("terrain").to_string();
        let write = |file: &str, picture: image::DynamicImage| {
            let mut bytes = std::io::Cursor::new(vec![]);
            picture.write_to(&mut bytes, image::ImageFormat::Png).map_err(|e| format!("{file}: {e}"))?;
            crate::project::write_atomic(&dir.join(file), bytes.into_inner()).map_err(|e| format!("{file}: {e}"))
        };
        if was.is_none_or(|w| !Arc::ptr_eq(&w.field, &self.field) && w.field.heights != self.field.heights) {
            let picture = self.heightmap(dir, was)?;
            // (what cannot keep fine heights gives its place to a picture that can)
            if !self.recipe.heightmap.to_lowercase().ends_with(".png") {
                self.recipe.heightmap = format!("{stem}_height.png");
            }
            write(&self.recipe.heightmap, image::DynamicImage::ImageLuma16(picture))?;
        }
        let same = |a: &Map, b: &Map| a.levels.len() == b.levels.len() && a.levels.iter().zip(&b.levels).all(|(a, b)| Arc::ptr_eq(a, b) || a == b);
        for (map, had, file, squares, name) in [
            (&self.paint, was.map(|w| &w.paint), &mut self.recipe.paint, &mut self.recipe.paint_squares, "paint"),
            (&self.planted, was.map(|w| &w.planted), &mut self.recipe.planted, &mut self.recipe.planted_squares, "plants"),
        ] {
            *squares = map.levels.len();
            if map.levels.is_empty() || (!file.is_empty() && had.is_some_and(|had| same(map, had))) {
                continue;
            }
            if file.is_empty() {
                *file = format!("{stem}_{name}.png");
            }
            if let Some(picture) = map.picture() {
                write(file, image::DynamicImage::ImageLuma8(picture))?;
            }
        }
        let old = std::fs::read_to_string(path).unwrap_or_default();
        crate::project::write_atomic(path, self.recipe.write(&old)).map_err(|e| e.to_string())
    }

    /// Whether nothing was done to it since it was the other one.
    pub fn same(&self, other: &Ground) -> bool {
        let map = |a: &Map, b: &Map| a.levels.len() == b.levels.len() && a.levels.iter().zip(&b.levels).all(|(a, b)| Arc::ptr_eq(a, b));
        Arc::ptr_eq(&self.field, &other.field) && map(&self.paint, &other.paint) && map(&self.planted, &other.planted) && self.recipe == other.recipe
    }

    /// The heights as a picture. The file may have more places than the terrain uses: they move as
    /// much as what is around them did.
    fn heightmap(&mut self, dir: &Path, was: Option<&Ground>) -> Result<Gray, String> {
        let f = self.field.clone();
        let old = was.and_then(|w| Some((w, read_heights(&dir.join(&w.recipe.heightmap)).ok()?)));
        let finer = old.filter(|(w, gray)| step_of(gray) > 1 && w.field.heights.len() == f.heights.len());
        let (cols, rows, heights) = match finer {
            Some((w, gray)) => {
                let step = step_of(&gray) as f32;
                let change = Heightfield { heights: f.heights.iter().zip(&w.field.heights).map(|(a, b)| a - b).collect(), ..(*f).clone() };
                let at = |x: u32, y: u32| (change.place(0, 0) + Vec2::new(x as f32, y as f32) / step * change.size / Vec2::new((f.cols - 1) as f32, (f.rows - 1) as f32)).to_array();
                let old = |p: &image::Luma<u16>| w.recipe.base + p.0[0] as f32 / 65535.0 * w.recipe.height;
                let all = gray.enumerate_pixels().map(|(x, y, p)| old(p) + { let [x, z] = at(x, y); change.height(x, z) }).collect();
                (gray.width(), gray.height(), all)
            }
            None => (f.cols as u32, f.rows as u32, f.heights.clone()),
        };
        let (lo, hi) = heights.iter().fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), h| (lo.min(*h), hi.max(*h)));
        // black and white only move when something goes past them
        let r = &mut self.recipe;
        let (mut black, mut white) = (r.base.min(r.base + r.height), r.base.max(r.base + r.height));
        if lo < black - 1e-3 {
            black = lo.floor();
        }
        if hi > white + 1e-3 {
            white = hi.ceil();
        }
        if (black, white) != (r.base.min(r.base + r.height), r.base.max(r.base + r.height)) || r.height <= 0.0 {
            (r.base, r.height) = (black, (white - black).max(0.01));
        }
        let level = |h: f32| ((h - r.base) / r.height * 65535.0).round().clamp(0.0, 65535.0) as u16;
        Ok(Gray::from_raw(cols, rows, heights.into_iter().map(level).collect()).unwrap())
    }

    /// One mesh. Where the ground is steep the shader mixes in the second texture (when given), and
    /// over both goes what is painted.
    pub fn mesh(&self, dir: &Path, pictures: &mut Pictures) -> SubMesh {
        let f = &self.field;
        let mut vertices = Vec::with_capacity(f.cols * f.rows * 8);
        for (c, r) in (Patch { cols: [0, f.cols - 1], rows: [0, f.rows - 1] }).places() {
            vertices.extend_from_slice(&corner(f, c, r, self.recipe.tile));
        }
        let mut indices = Vec::with_capacity((f.cols - 1) * (f.rows - 1) * 6);
        for r in 0..f.rows - 1 {
            for c in 0..f.cols - 1 {
                let i = |c: usize, r: usize| (r * f.cols + c) as u32;
                indices.extend_from_slice(&[i(c, r), i(c, r + 1), i(c + 1, r), i(c + 1, r + 1), i(c + 1, r), i(c, r + 1)]);
            }
        }
        SubMesh { vertices, indices, skin: None, bends: vec![], material: self.material(dir, pictures) }
    }

    /// Brings a part of a mesh in line with the heights.
    pub fn remesh(&self, vertices: &mut [f32], patch: Patch) {
        let f = &self.field;
        for (c, r) in patch.wider(1, [f.cols, f.rows]).places() {
            vertices[(r * f.cols + c) * 8..][..8].copy_from_slice(&corner(f, c, r, self.recipe.tile));
        }
    }

    pub fn material(&self, dir: &Path, pictures: &mut Pictures) -> Material {
        let r = &self.recipe;
        let mut picture = |file: &str| pictures.entry(file.to_string()).or_insert_with(|| texture_pair(dir, file)).clone();
        let (texture, normal) = picture(&r.texture);
        let (steep_texture, steep_normal) = picture(&r.steep_texture);
        let blend = steep_texture.map(|t| Arc::new(Blend { texture: Some(t), normal: steep_normal, steep: r.steep, uv_scale: r.tile / r.steep_tile }));
        let looks: Vec<LayerLook> = r
            .layers
            .iter()
            .map(|l| {
                let (texture, relief) = picture(&l.texture);
                LayerLook { texture, relief, color: l.color, rough: l.rough, uv_scale: r.tile / l.tile }
            })
            .collect();
        let across = Vec2::splat(r.tile) / self.field.size;
        let layers = (!looks.is_empty()).then(|| Arc::new(Layers { id: next_id(), version: 0, looks, map: self.paint.clone(), across: across.to_array() }));
        Material { color: r.color, texture, normal, rough: r.rough, blend, layers, ..Default::default() }
    }
}

fn corner(f: &Heightfield, c: usize, r: usize, tile: f32) -> [f32; 8] {
    let (at, h) = (f.place(c, r), f.at(c, r));
    let n = f.normal(at.x, at.y);
    [at.x, h, at.y, n.x, n.y, n.z, at.x / tile, at.y / tile]
}

/// A starting terrain for a new project: rolling hills around a flat middle.
pub fn write_default(dir: &Path, name: &str) -> Result<String, String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let n = 257u32;
    let img = image::ImageBuffer::from_fn(n, n, |x, y| {
        let (u, v) = (x as f32 / (n - 1) as f32 - 0.5, y as f32 / (n - 1) as f32 - 0.5);
        let r = (u * u + v * v).sqrt();
        let hills = ((u * 9.0).sin() * (v * 7.0).cos() * 0.5 + 0.5) * 0.35 + ((u * 23.0 + 1.3).sin() * (v * 19.0 + 0.7).sin()) * 0.06;
        let rim = ((r - 0.18) / 0.3).clamp(0.0, 1.0);
        let h = (hills + 0.06) * rim * rim * (3.0 - 2.0 * rim);
        image::Luma([(h.clamp(0.0, 1.0) * 65535.0) as u16])
    });
    let png = format!("{name}_height.png");
    img.save(dir.join(&png)).map_err(|e| e.to_string())?;
    let file = format!("{name}.terrain");
    std::fs::write(
        dir.join(&file),
        format!(
            "# Cryo terrain: sculpt and paint it in the editor (Edit terrain, in the Inspector), or change the numbers here.\n# Ready grounds: {}. Any picture of this folder works too.\nheightmap = {png}\nsize = 160 160\nheight = 24\nbase = 0\ntexture = grass\ntile = 4\nsteep_texture = rock\nsteep_tile = 7\nsteep = 0.8\ncolor = 1 1 1\nroughness = 0.95\n",
            crate::ground::READY.join(", ")
        ),
    )
    .map_err(|e| e.to_string())?;
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("cryo_terrain_{name}_{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn heights_normals_rays_and_the_default_terrain() {
        let d = tmp("t");
        // a ramp: height grows with x from 0 to 10 over 20 m
        let img = image::ImageBuffer::from_fn(65, 65, |x, _| image::Luma([(x as f32 / 64.0 * 65535.0) as u16]));
        img.save(d.join("ramp.png")).unwrap();
        std::fs::write(d.join("ramp.terrain"), "heightmap = ramp.png\nsize = 20 20\nheight = 10\n").unwrap();
        let (f, subs, _) = load(&d.join("ramp.terrain")).unwrap();
        assert!((f.height(-10.0, 0.0) - 0.0).abs() < 1e-3);
        assert!((f.height(0.0, 3.0) - 5.0).abs() < 1e-2);
        assert!((f.height(10.0, -5.0) - 10.0).abs() < 1e-2);
        let n = f.normal(0.0, 0.0);
        assert!(n.x < -0.4 && n.y > 0.85, "{n:?}");
        // a ray straight down from 20 m lands on the slope
        let t = f.raycast(Vec3::new(4.0, 20.0, 0.0), -Vec3::Y, 50.0).unwrap();
        assert!((20.0 - t - 7.0).abs() < 0.02, "{t}");
        // a ray along the slope, above it, never lands
        assert!(f.raycast(Vec3::new(-10.0, 1.0, 0.0), Vec3::new(1.0, 0.5, 0.0).normalize(), 30.0).is_none());
        let tris: usize = subs.iter().map(|s| s.indices.len() / 3).sum();
        assert_eq!(tris, 64 * 64 * 2);

        let file = write_default(&d, "hills").unwrap();
        let (f, ..) = load(&d.join(file)).unwrap();
        assert!(f.height(0.0, 0.0).abs() < 0.05, "flat in the middle");
        assert!(f.heights.iter().cloned().fold(0.0f32, f32::max) > 3.0, "hills at the edges");
        std::fs::remove_dir_all(d).ok();
    }

    #[test]
    fn edge_normals_and_outside_origin_raycast() {
        // Uniform linear slope y = x * 0.5 across 16x16 terrain of size 16 (-8..8)
        let n = 16usize;
        let mut h = vec![0.0f32; n * n];
        for z in 0..n {
            for x in 0..n {
                let wx = -8.0 + (x as f32 / (n - 1) as f32) * 16.0;
                h[z * n + x] = wx * 0.5 + 4.0;
            }
        }
        let f = Heightfield { cols: n, rows: n, size: glam::Vec2::new(16.0, 16.0), heights: h, trunks: Default::default() };
        let mid_n = f.normal(0.0, 0.0);
        let edge_n = f.normal(-8.0, 0.0);
        assert!((mid_n - edge_n).length() < 0.02, "edge normal must match slope: mid={mid_n}, edge={edge_n}");

        // Ray starting OUTSIDE the horizontal terrain bounds (x = -12) aimed down into the terrain must hit!
        let dir = Vec3::new(1.0, -0.5, 0.0).normalize();
        let hit = f.raycast(Vec3::new(-12.0, 6.0, 0.0), dir, 30.0);
        assert!(hit.is_some(), "ray starting outside terrain XZ bounds must still hit");
    }

    fn flat(d: &Path) -> std::path::PathBuf {
        let img = image::ImageBuffer::from_fn(65, 65, |_, _| image::Luma([0u16]));
        img.save(d.join("flat.png")).unwrap();
        let file = d.join("flat.terrain");
        std::fs::write(&file, "# my own words\nheightmap = flat.png  # made by hand\nsize = 64 64\nheight = 10\ntexture =\ncolor = 0.2 0.6 0.2\n").unwrap();
        file
    }

    const SOFT: Brush = Brush { radius: 6.0, strength: 0.5, soft: 0.5 };

    #[test]
    fn what_the_brushes_did_is_the_same_after_reading_the_files_again() {
        let d = tmp("saved");
        let file = flat(&d);
        let was = Ground::open(&file).unwrap();
        let mut g = was.clone();
        let size = g.field.size;
        // a hill taller than the file could hold, and a hole below its black
        for _ in 0..80 {
            Arc::make_mut(&mut g.field).sculpt(Vec2::new(10.0, 0.0), &SOFT, Sculpt::Raise, 0.1);
            Arc::make_mut(&mut g.field).sculpt(Vec2::new(-10.0, 0.0), &SOFT, Sculpt::Lower, 0.02);
        }
        assert!(g.field.height(10.0, 0.0) > 12.0 && g.field.height(-10.0, 0.0) < -2.0);
        assert_eq!((g.field.height(10.0, 9.0), was.field.height(10.0, 0.0)), (0.0, 0.0), "only under the brush, and only in this copy");
        for (i, x) in [(0, -10.0), (1, 10.0)] {
            assert_eq!(g.add_layer(Layer { rough: 0.5, ..Layer::new(["dirt", "stone wall.png"][i]) }), Some(i));
            Stroke::new(&g.paint).go(&mut g.paint, size, Vec2::new(x, 0.0), &SOFT, 1.0, Some(i), false, true);
        }
        g.add_plant(crate::plants::usual("pine"));
        g.recipe.plants[0].density = 0.25;
        Stroke::new(&g.planted).go(&mut g.planted, size, Vec2::new(0.0, 20.0), &SOFT, 1.0, Some(0), false, false);
        g.save(&file, Some(&was)).unwrap();
        let again = Ground::open(&file).unwrap();
        assert_eq!((&again.recipe, &again.paint, &again.planted), (&g.recipe, &g.paint, &g.planted));
        let most = again.field.heights.iter().zip(&g.field.heights).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
        assert!(most < 0.001, "{most}");
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.starts_with("# my own words\nheightmap = flat.png  # made by hand\nsize = 64 64\n") && text.contains("layer = stone wall.png\n"), "{text}");
        // saving what did not change writes the same, and touches no picture
        let stamp = |f: &str| std::fs::metadata(d.join(f)).unwrap().modified().unwrap();
        let before = [stamp("flat.png"), stamp("flat_paint.png"), stamp("flat_plants.png")];
        again.clone().save(&file, Some(&again)).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
        assert_eq!([stamp("flat.png"), stamp("flat_paint.png"), stamp("flat_plants.png")], before);
        // a layer that goes away takes only what was painted of it
        let mut less = again.clone();
        less.remove_layer(0);
        less.save(&file, Some(&again)).unwrap();
        let less = Ground::open(&file).unwrap();
        assert_eq!((less.recipe.layers.len(), &less.paint.levels[0]), (1, &again.paint.levels[1]));
        std::fs::remove_dir_all(d).ok();
    }

    #[test]
    fn a_finer_heightmap_keeps_its_detail_when_the_ground_is_sculpted() {
        let d = tmp("fine");
        // twice as many places as a terrain uses, with bumps between them
        let bump = |x: u32| if x % 2 == 1 { 20000u16 } else { 10000 };
        image::ImageBuffer::from_fn(1025, 1025, |x, _| image::Luma([bump(x)])).save(d.join("fine.png")).unwrap();
        let file = d.join("fine.terrain");
        std::fs::write(&file, "heightmap = fine.png\nsize = 100 100\nheight = 50\n").unwrap();
        let was = Ground::open(&file).unwrap();
        assert_eq!(was.field.cols, 513);
        let side = |n| step_of(&Gray::new(n, n));
        assert_eq!([2, 512, 513, 514, 1025, 1026].map(side), [1, 1, 1, 2, 2, 3]);
        let mut g = was.clone();
        Arc::make_mut(&mut g.field).sculpt(Vec2::ZERO, &SOFT, Sculpt::Raise, 0.5);
        g.save(&file, Some(&was)).unwrap();
        let now = image::open(d.join("fine.png")).unwrap().to_luma16();
        assert_eq!(now.dimensions(), (1025, 1025));
        assert!((0..40).all(|x| now.get_pixel(x, 5).0[0].abs_diff(bump(x)) <= 1), "far from the brush it is as it was");
        let (a, b) = (now.get_pixel(512, 512).0[0], now.get_pixel(513, 512).0[0]);
        assert!(a > 11000 && b > a + 9000, "and under it the bumps go up with the ground: {a} {b}");
        std::fs::remove_dir_all(d).ok();
    }

    #[test]
    fn a_brush_smooths_and_flattens() {
        let mut f = Heightfield { cols: 65, rows: 65, size: Vec2::splat(64.0), heights: vec![0.0; 65 * 65], trunks: Default::default() };
        f.heights[32 * 65 + 32] = 5.0;
        let brush = Brush { radius: 8.0, strength: 1.0, soft: 0.2 };
        for _ in 0..30 {
            f.sculpt(Vec2::ZERO, &brush, Sculpt::Smooth, 0.05);
        }
        assert!(f.height(0.0, 0.0) < 0.6 && f.height(3.0, 0.0) > 0.0, "{}", f.height(0.0, 0.0));
        for _ in 0..60 {
            f.sculpt(Vec2::ZERO, &brush, Sculpt::Flatten(2.0), 0.05);
        }
        assert!((f.height(4.0, 1.0) - 2.0).abs() < 0.01 && f.height(9.0, 0.0) < 1e-3);
        assert!(f.sculpt(Vec2::splat(500.0), &brush, Sculpt::Raise, 1.0).is_none(), "far from the terrain there is nothing to do");
    }

    #[test]
    fn a_layer_takes_the_place_of_the_others_little_by_little() {
        let (size, brush) = (Vec2::splat(64.0), Brush { radius: 5.0, strength: 0.3, soft: 0.0 });
        let mut map = Map::new(size, 0.5, 1024, 2);
        let middle = |m: &Map| [m.at(0, 0.5, 0.5), m.at(1, 0.5, 0.5)];
        let mut stroke = Stroke::new(&map);
        let mut last = 0.0;
        for _ in 0..8 {
            stroke.go(&mut map, size, Vec2::ZERO, &brush, 0.016, Some(0), false, true);
            assert!(middle(&map)[0] > last, "each moment adds something");
            last = middle(&map)[0];
        }
        assert!(last > 0.2 && last < 0.8, "{last}");
        let full = Brush { strength: 1.0, ..brush };
        Stroke::new(&map).go(&mut map, size, Vec2::ZERO, &full, 1.0, Some(0), false, true);
        assert_eq!(middle(&map), [1.0, 0.0]);
        let mut stroke = Stroke::new(&map);
        for _ in 0..10 {
            stroke.go(&mut map, size, Vec2::ZERO, &brush, 0.016, Some(1), false, true);
        }
        let [a, b] = middle(&map);
        assert!(b > 0.2 && (a + b - 1.0).abs() < 0.01, "together they are still all of the ground: {a} {b}");
        // erasing one leaves the other as it is, and the ground under them takes both away
        Stroke::new(&map).go(&mut map, size, Vec2::ZERO, &full, 1.0, Some(1), true, true);
        assert_eq!(middle(&map), [a, 0.0]);
        Stroke::new(&map).go(&mut map, size, Vec2::ZERO, &full, 1.0, None, false, true);
        assert_eq!(middle(&map), [0.0, 0.0]);
    }
}
