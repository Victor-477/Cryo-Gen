//! The shadows of the sun. What is near the camera needs a fine map and what is far a wide one, so
//! a few maps share what is seen, each for a stretch of it. A map is drawn again only when what it
//! shows has changed.

use super::batch::{Groups, Run};
use super::{DrawItem, Quality, RenderFrame};
use eframe::glow::{self, HasContext};
use glam::{Mat3, Mat4, Vec3};

/// How much of a map, from its middle, is only its own: near the edge the next one takes over
/// (the shaders know it too).
const OWN: f32 = 0.88;

/// A cube lined up with the light: the part of the world that one map covers.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Area {
    /// Its middle, as the light sees it (see `axes`).
    pub middle: Vec3,
    /// Half of its side.
    pub half: f32,
}

impl Area {
    pub fn view_proj(&self, axes: &Mat3) -> Mat4 {
        Mat4::from_scale(Vec3::splat(1.0 / self.half)) * Mat4::from_translation(-self.middle) * Mat4::from_mat3(*axes)
    }

    /// Whether the shadow of something may fall inside (all that is nearer to the light counts).
    fn shaded_by(&self, center: Vec3, radius: f32) -> bool {
        let from = center - self.middle;
        let room = self.half + radius;
        from.x.abs() < room && from.y.abs() < room && from.z < room
    }
}

/// How a light that travels along `dir` sees the world: x and y across, z away from it.
pub fn axes(dir: Vec3) -> Mat3 {
    let x = dir.cross(if dir.y.abs() > 0.99 { Vec3::X } else { Vec3::Y }).normalize();
    Mat3::from_cols(x, x.cross(dir), dir).transpose()
}

/// How many maps there are (the shaders take up to four), and how many pixels their sides have.
fn maps(quality: Quality) -> (usize, i32) {
    match quality {
        Quality::Low => (3, 1024),
        Quality::Medium => (3, 2048),
        Quality::High => (4, 2048),
        Quality::Ultra => (4, 3072),
    }
}

/// The spheres that the maps must hold, near to far: together, all that is seen up to `reach`
/// metres from the camera.
fn stretches(f: &RenderFrame, reach: f32, maps: usize) -> Vec<(Vec3, f32)> {
    let inverse = f.view.inverse();
    let forward = -inverse.z_axis.truncate().normalize_or_zero();
    // how far the view opens to its corners: at one metre, or everywhere when there is no perspective
    let open = (1.0 / f.proj.x_axis.x).hypot(1.0 / f.proj.y_axis.y);
    if f.flat() {
        let around = f.pivot.unwrap_or(f.cam_pos);
        return (0..maps).map(|i| (around, open * 2.5f32.powi(i as i32))).collect();
    }
    let cos = 1.0 / (1.0 + open * open).sqrt();
    let mut start = 0.0;
    (1..=maps)
        .map(|i| {
            // between equal lengths and equal ratios: short stretches close by, long ones far away
            let part = i as f32 / maps as f32;
            let end = 0.9 * reach.powf(part) + 0.1 * (1.0 + (reach - 1.0) * part);
            // the smallest sphere around the part of the cone of view between the two distances
            let along = (end * cos).min((start + end) * 0.5 / cos);
            let radius = (end * end + along * along - 2.0 * along * end * cos).max(0.0).sqrt();
            start = end;
            (f.cam_pos + forward * along, radius)
        })
        .collect()
}

/// Where a map goes to hold a sphere. It stays where it was while that still serves; `spare` is
/// how much larger it is made, to stay longer. It moves by whole pixels, so that the edges of the
/// shadows do not swim, four at a time, which is also how the pattern of half shadows repeats.
fn settle(before: Option<Area>, middle: Vec3, radius: f32, spare: f32, size: i32) -> Area {
    let half = radius / OWN * (1.0 + spare);
    if let Some(area) = before {
        let holds = (middle - area.middle).abs().max_element() + radius <= area.half * OWN;
        if holds && (area.half / half - 1.0).abs() < 0.01 {
            return area;
        }
    }
    let step = half * 8.0 / size as f32;
    Area { middle: (middle / step).round() * step, half }
}

/// Whether what moves in a map is drawn in this frame of a running game: in the near ones always, in
/// the third every two frames, and in the last one every four. Never in both of these at once: a
/// frame that takes much longer than the ones around it is seen as a jump.
fn has_turn(map: usize, turn: usize) -> bool {
    match map {
        0 | 1 => true,
        2 => turn % 2 == 0,
        _ => turn % 4 == 1,
    }
}

/// What a map shows.
#[derive(Clone, Copy, PartialEq)]
struct Shown {
    dir: Vec3,
    area: Area,
    /// The sum of the marks of what casts shadows in it.
    casters: u64,
}

struct Maps {
    texture: glow::Texture,
    buffers: Vec<glow::Framebuffer>,
    size: i32,
}

/// The maps, and what each one shows since the last time that it was drawn.
#[derive(Default)]
pub struct Sun {
    maps: Option<Maps>,
    /// The card cannot do it: there are no shadows.
    failed: bool,
    shown: Vec<Option<Shown>>,
    turn: usize,
}

/// The shadows of a frame.
pub struct Plan {
    /// Something moved in a map that waits for its turn.
    pub waits: bool,
    pub axes: Mat3,
    pub areas: Vec<Area>,
    /// What each map must draw; `None`: it already shows what it should.
    pub draw: Vec<Option<Vec<Run>>>,
    pub reach: f32,
}

impl Sun {
    /// Decides what the maps cover in this frame, and which must be drawn.
    pub unsafe fn plan(&mut self, gl: &glow::Context, f: &RenderFrame, groups: &Groups, lists: &mut Vec<u32>) -> Option<Plan> {
        let (reach, (dir, _)) = (f.shadow?, *f.dir_lights.first()?);
        if dir.length_squared() < 0.5 {
            return None;
        }
        let (count, size) = maps(f.quality);
        self.make(gl, count, size)?;
        self.turn += 1;
        let axes = axes(dir);
        let seen: Vec<Vec3> = f.items.iter().map(|item| axes * item.center).collect();
        let (mut areas, mut draw, mut late) = (vec![], vec![], false);
        for (i, (middle, radius)) in stretches(f, reach, count).into_iter().enumerate() {
            let before = self.shown[i].filter(|s| s.dir == dir);
            // the near maps follow the camera; the far ones, with much more to draw, stay for a while
            let area = settle(before.map(|s| s.area), axes * middle, radius, if i < 2 { 0.0 } else { 0.1 }, size);
            let pixel = 2.0 * area.half / size as f32;
            let casts = |i: usize| {
                let item: &DrawItem = &f.items[i];
                item.cast_shadow && item.radius > pixel && area.shaded_by(seen[i], item.radius)
            };
            let casters = (0..f.items.len()).filter(|i| casts(*i)).fold(0u64, |sum, i| sum.wrapping_add(groups.marks[i]));
            let now = Shown { dir, area, casters };
            // while a game runs, far away what moves may wait a few frames
            let waits = f.live && !has_turn(i, self.turn) && before.is_some_and(|s| s.area == area);
            let same = before == Some(now) || waits;
            late |= waits && before != Some(now);
            draw.push((!same).then(|| groups.seen(lists, casts)));
            if !same {
                self.shown[i] = Some(now);
            }
            areas.push(area);
        }
        Some(Plan { waits: late, axes, areas, draw, reach: if f.flat() { f32::MAX } else { reach } })
    }

    pub fn texture(&self) -> Option<glow::Texture> {
        self.maps.as_ref().map(|m| m.texture)
    }

    /// Gets ready to draw one of the maps.
    pub unsafe fn begin(&self, gl: &glow::Context, map: usize) {
        let Some(maps) = &self.maps else { return };
        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(maps.buffers[map]));
        gl.viewport(0, 0, maps.size, maps.size);
        gl.disable(glow::SCISSOR_TEST);
        gl.clear(glow::DEPTH_BUFFER_BIT);
    }

    pub unsafe fn delete(&mut self, gl: &glow::Context) {
        if let Some(old) = self.maps.take() {
            old.buffers.iter().for_each(|b| gl.delete_framebuffer(*b));
            gl.delete_texture(old.texture);
        }
    }

    unsafe fn make(&mut self, gl: &glow::Context, count: usize, size: i32) -> Option<()> {
        if self.maps.as_ref().is_some_and(|m| m.size == size && m.buffers.len() == count) {
            return Some(());
        }
        if self.failed {
            return None;
        }
        self.delete(gl);
        self.shown = vec![None; count];
        self.maps = Maps::new(gl, count, size).map_err(|e| eprintln!("{}", tr!("no shadows: {e}", "sem sombras: {e}"))).ok();
        self.failed = self.maps.is_none();
        self.maps.as_ref().map(|_| ())
    }
}

impl Maps {
    unsafe fn new(gl: &glow::Context, count: usize, size: i32) -> Result<Maps, String> {
        const KIND: u32 = glow::TEXTURE_2D_ARRAY;
        let screen = gl.get_parameter_framebuffer(glow::DRAW_FRAMEBUFFER_BINDING);
        let texture = gl.create_texture()?;
        gl.bind_texture(KIND, Some(texture));
        // 16 bits tell 1/32 of a pixel apart along the light: a map covers as much that way as across
        let (format, nothing) = (glow::DEPTH_COMPONENT16 as i32, glow::PixelUnpackData::Slice(None));
        gl.tex_image_3d(KIND, 0, format, size, size, count as i32, 0, glow::DEPTH_COMPONENT, glow::UNSIGNED_SHORT, nothing);
        super::gpu::compares(gl, KIND);
        let mut buffers = vec![];
        let mut whole = true;
        for layer in 0..count {
            let buffer = gl.create_framebuffer()?;
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(buffer));
            gl.framebuffer_texture_layer(glow::FRAMEBUFFER, glow::DEPTH_ATTACHMENT, Some(texture), 0, layer as i32);
            gl.draw_buffer(glow::NONE);
            gl.read_buffer(glow::NONE);
            whole &= gl.check_framebuffer_status(glow::FRAMEBUFFER) == glow::FRAMEBUFFER_COMPLETE;
            buffers.push(buffer);
        }
        gl.bind_framebuffer(glow::FRAMEBUFFER, screen);
        gl.bind_texture(KIND, None);
        if whole {
            Ok(Maps { texture, buffers, size })
        } else {
            Err(tr!("incomplete shadow framebuffer", "framebuffer de sombras incompleto"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets::Assets;
    use crate::render::look_to;
    use crate::scene::Scene;
    use crate::viewport::perspective;
    use glam::Vec4Swizzles;

    fn frame(eye: Vec3, forward: Vec3, fov: f32, aspect: f32) -> RenderFrame {
        let proj = perspective(fov.to_radians(), aspect, 0.1, 500.0);
        RenderFrame::from_scene(&Scene::empty(), &mut Assets::new(std::env::temp_dir()), look_to(eye, forward, Vec3::Y), proj, &[])
    }

    /// Numbers from 0 to 1 that only look random.
    fn numbers(n: usize) -> impl Iterator<Item = [f32; 4]> {
        (0..n).map(|i| [0.7548777, 0.5698403, 0.3247180, 0.8191725].map(|k: f64| (i as f64 * k + 0.5).fract() as f32))
    }

    #[test]
    fn all_that_is_seen_is_inside_a_map_and_what_is_near_in_a_fine_one() {
        for (fov, aspect, reach) in [(60.0, 16.0 / 9.0, 100.0), (20.0, 1.0, 40.0), (110.0, 2.4, 300.0), (170.0, 1.0, 8.0)] {
            for [a, b, c, d] in numbers(60) {
                let dir = Vec3::new(a - 0.5, -b - 0.01, c - 0.5).normalize();
                let forward = Vec3::new(d - 0.5, a - 0.5, b - 0.5).normalize_or(Vec3::X);
                let f = frame(Vec3::new(a, b, c) * 900.0, forward, fov, aspect);
                let (axes, back) = (axes(dir), (f.proj * f.view).inverse());
                assert!((axes * dir - Vec3::Z).length() < 1e-5 && (axes.determinant().abs() - 1.0).abs() < 1e-5);
                let areas: Vec<Area> =
                    stretches(&f, reach, 4).into_iter().map(|(m, r)| settle(None, axes * m, r, 0.0, 2048)).collect();
                for [x, y, z, _] in numbers(300) {
                    // somewhere in the picture, at some distance
                    let far = back * glam::Vec4::new(x * 2.0 - 1.0, y * 2.0 - 1.0, 1.0, 1.0);
                    let distance = reach * z * z;
                    let p = f.cam_pos + (far.xyz() / far.w - f.cam_pos).normalize() * distance;
                    let inside = |area: &Area| (axes * p - area.middle).abs().max_element() < area.half * (OWN + 0.01);
                    let area = areas.iter().find(|a| inside(a)).unwrap_or_else(|| panic!("{p} at {distance} m of {reach}"));
                    let pixel = area.half / 1024.0;
                    assert!(distance > 2.0 || pixel < 0.013, "{pixel} m for a pixel of the map, {distance} m away");
                    assert!(fov > 60.0 || pixel < 0.005 + distance / 250.0, "{pixel} at {distance}");
                }
            }
        }
    }

    #[test]
    fn maps_move_by_whole_pixels_and_the_far_ones_seldom() {
        let axes = axes(Vec3::new(0.3, -1.0, 0.2).normalize());
        let mut before: Vec<Option<Area>> = vec![None; 4];
        let mut moves = [0; 4];
        for step in 0..200 {
            // a walk, looking around
            let turn = step as f32 * 0.01;
            let f = frame(Vec3::new(step as f32 * 0.07, 1.7, 3.0), Vec3::new(turn.cos(), -0.1, turn.sin()), 60.0, 16.0 / 9.0);
            for (i, (middle, radius)) in stretches(&f, 100.0, 4).into_iter().enumerate() {
                let area = settle(before[i], axes * middle, radius, if i < 2 { 0.0 } else { 0.1 }, 2048);
                if let Some(old) = before[i].filter(|old| *old != area) {
                    moves[i] += 1;
                    let pixels = (area.middle - old.middle) / (area.half / 1024.0);
                    assert!((pixels - pixels.round()).abs().max_element() < 0.05, "{pixels}");
                    assert!((area.half - old.half).abs() < 1e-3);
                }
                before[i] = Some(area);
            }
        }
        assert!(moves[0] > 150 && moves[2] < 40 && moves[3] < 40, "{moves:?}");
    }

    #[test]
    fn the_far_maps_never_share_a_frame() {
        assert!((0..40).all(|turn| (0..4).filter(|map| has_turn(*map, turn)).count() <= 3));
        assert_eq!([2, 3].map(|map| (0..40).filter(|turn| has_turn(map, *turn)).count()), [20, 10]);
    }

    #[test]
    fn views_without_perspective_have_maps_around_what_they_look_at() {
        let mut f = frame(Vec3::new(50.0, 0.0, 0.0), Vec3::NEG_X, 60.0, 1.0);
        f.proj = crate::render::ortho(8.0, 6.0, -2000.0, 2000.0);
        f.pivot = Some(Vec3::new(3.0, 1.0, 0.0));
        let found = stretches(&f, 100.0, 3);
        assert_eq!(found.iter().map(|s| s.0).collect::<Vec<_>>(), [f.pivot.unwrap(); 3]);
        assert!((found[0].1 - 10.0).abs() < 1e-3 && found[2].1 > 60.0, "{found:?}");
    }
}
