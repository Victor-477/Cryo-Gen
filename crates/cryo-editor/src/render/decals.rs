//! Decals: pictures projected onto what is drawn. They are painted as part of the surfaces, by the
//! program of the meshes, which finds the ones of each point the way it finds its lamps (see
//! `cells.rs`). Here are the numbers that tell the shaders about them, and their pictures.

use super::{size_on_screen, DrawItem, RenderFrame, Sides};
use crate::assets::{Assets, TextureData};
use crate::decal::Decal;
use crate::texcomp::{self, Bc, Kind, Support};
use eframe::glow::{self, HasContext};
use glam::{Mat4, Vec3};
use std::sync::Arc;

/// The most decals in a view: past that, the smallest ones are left out.
const MOST: usize = 1024;

/// A decal and where it is.
pub struct Painted {
    pub look: Decal,
    /// From its box to the world. The box has sides of 1 around its middle, and the picture is
    /// upright in it, seen from +Z.
    pub place: Mat4,
    pub picture: Option<Arc<TextureData>>,
    pub relief: Option<Arc<TextureData>>,
    /// The only thing that gets it, if not everything.
    pub only: Option<u64>,
}

impl Painted {
    pub fn new(assets: &mut Assets, look: Decal, place: Mat4) -> Painted {
        let (picture, relief) = assets.decal(&look.picture);
        Painted { look, place, picture, relief, only: None }
    }

    /// A sphere around its box.
    pub fn ball(&self) -> (Vec3, f32) {
        let [x, y, z] = [self.place.x_axis, self.place.y_axis, self.place.z_axis].map(|a| a.truncate());
        let corners = [x + y + z, x + y - z, x - y + z, x - y - z];
        (self.place.w_axis.truncate(), corners.iter().map(|c| c.length()).fold(0.0, f32::max) * 0.5)
    }

    /// Whether there is something to see: not with a picture that could not be read.
    fn shows(&self) -> bool {
        let ready = self.look.picture.is_empty() || self.picture.is_some();
        ready && self.look.opacity > 0.002 && crate::scene::inverse_of(self.place).is_some()
    }
}

impl RenderFrame {
    /// Adds decals, over the ones that are already there.
    pub fn add_decals(&mut self, more: impl IntoIterator<Item = Painted>) {
        let sides = Sides::new(&(self.proj * self.view));
        let (proj, eye) = (self.proj, self.cam_pos);
        self.decals.extend(more.into_iter().filter(|d| {
            let (center, radius) = d.ball();
            d.shows() && sides.hold(center, radius) && size_on_screen(&proj, eye, center, radius) > 0.0015
        }));
    }
}

/// The decals of a frame that are drawn, the newest first.
pub fn shown(f: &RenderFrame) -> Vec<&Painted> {
    let mut all: Vec<(usize, &Painted)> = f.decals.iter().enumerate().collect();
    if all.len() > MOST {
        let size = |d: &Painted| {
            let (center, radius) = d.ball();
            size_on_screen(&f.proj, f.cam_pos, center, radius)
        };
        all.sort_by(|a, b| size(b.1).total_cmp(&size(a.1)));
        all.truncate(MOST);
        all.sort_by_key(|(i, _)| *i);
    }
    all.into_iter().rev().map(|(_, d)| d).collect()
}

/// The numbers that the shaders read about each decal, in groups of four (see `paint_marks` there).
pub fn describe(shown: &[&Painted], items: &[DrawItem], pile: &Pile, out: &mut Vec<[f32; 4]>) {
    for d in shown {
        let (center, radius) = d.ball();
        let to_box = d.place.inverse().transpose();
        let [x, y, z] = [to_box.x_axis, to_box.y_axis, to_box.z_axis].map(|row| row.truncate());
        // -1: it has no picture, only a colour
        let layer = |t: &Option<Arc<TextureData>>, relief| t.as_ref().map_or(Some(-1.0), |t| pile.layer(t, relief).map(|l| l as f32));
        let picture = layer(&d.picture, false);
        // which copy gets it (see `batch::describe`); 0: all of them
        let only = d.only.map_or(Some(0), |id| items.iter().position(|item| item.id == id).map(|i| i + 1));
        let opacity = if picture.is_some() && only.is_some() { d.look.opacity.min(1.0) } else { 0.0 };
        let [r, g, b] = d.look.color;
        out.push(center.extend(radius).to_array());
        out.push(x.extend(picture.unwrap_or(-1.0)).to_array());
        out.push(y.extend(layer(&d.relief, true).unwrap_or(-1.0)).to_array());
        out.push(z.extend(only.unwrap_or(0) as f32).to_array());
        out.push([r, g, b, opacity]);
        out.push([(1.0 - d.look.shininess * 0.9).clamp(0.08, 1.0), d.look.glow.max(0.0), 0.0, 0.0]);
    }
}

/// The pictures of the decals, piled up in one texture with a layer for each: a shader cannot choose
/// a texture by its number, but it can choose a layer. All of them have the same size there.
#[derive(Default)]
pub struct Pile {
    texture: Option<glow::Texture>,
    /// Pixels on each side of the layers.
    side: u32,
    /// The side of the largest picture there was.
    largest: u32,
    layers: Vec<Option<Layer>>,
    frame: u64,
    /// Past their edges the pictures begin again.
    repeats: bool,
    /// The card did not take them in blocks.
    plain: bool,
    /// Memory it takes: as plain pixels, and compressed.
    pub bytes: (usize, usize),
}

/// What is in a layer.
struct Layer {
    /// A picture, and whether it is there as a relief.
    holds: (u64, bool),
    /// When it was last used.
    used: u64,
}

/// Fewest and most layers of a pile. (Any card has room for 256.)
const LAYERS: (usize, usize) = (4, 256);
/// The most memory that a pile takes.
const ROOM: usize = 64 << 20;
/// A layer that no picture used for so many frames can be given to another one.
const OLD: u64 = 600;

impl Pile {
    /// One whose pictures begin again past their edges.
    pub fn repeating() -> Pile {
        Pile { repeats: true, ..Default::default() }
    }

    pub fn texture(&self) -> Option<glow::Texture> {
        self.texture
    }

    /// Which layer has a picture.
    pub fn layer(&self, t: &TextureData, relief: bool) -> Option<usize> {
        self.layers.iter().position(|l| l.as_ref().is_some_and(|l| l.holds == (t.id, relief)))
    }

    /// Makes sure that these pictures are there, each a picture or a relief.
    pub unsafe fn keep<'a>(&mut self, gl: &glow::Context, pictures: impl Iterator<Item = (&'a Option<Arc<TextureData>>, bool)>, support: Support, anisotropy: f32) {
        self.frame += 1;
        let mut wanted: Vec<(&TextureData, bool)> = vec![];
        for (t, relief) in pictures {
            if let Some(t) = t.as_deref().filter(|t| t.width > 0 && t.rgba.len() == (t.width * t.height * 4) as usize) {
                if !wanted.iter().any(|(w, r)| (w.id, *r) == (t.id, relief)) {
                    wanted.push((t, relief));
                    self.largest = self.largest.max(t.width).max(t.height);
                }
            }
        }
        for (t, relief) in &wanted {
            if let Some(i) = self.layer(t, *relief) {
                self.layers[i].as_mut().unwrap().used = self.frame;
            }
        }
        if wanted.iter().all(|(t, relief)| self.layer(t, *relief).is_some()) {
            return;
        }
        let now = self.frame;
        let recent = |l: &Option<Layer>| l.as_ref().is_some_and(|l| now - l.used <= OLD);
        // the ones of other views are not known here, but they will be asked for again
        let others = self.layers.iter().filter(|l| recent(l) && l.as_ref().is_some_and(|l| l.used != now)).count();
        let count = (wanted.len() + others).next_power_of_two().clamp(LAYERS.0, LAYERS.1);
        let packed = support.s3tc && texcomp::enabled() && !self.plain;
        if count > self.layers.len() || side_for(self.layers.len(), self.largest, packed) > self.side {
            self.make(gl, count, packed, anisotropy);
            if packed && gl.get_error() != glow::NO_ERROR {
                self.plain = true;
                self.make(gl, count, false, anisotropy);
            }
        }
        let Some(texture) = self.texture else { return };
        gl.bind_texture(glow::TEXTURE_2D_ARRAY, Some(texture));
        gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);
        for (t, relief) in wanted {
            if self.layer(t, relief).is_some() {
                continue;
            }
            let Some(free) = self.layers.iter().position(|l| !recent(l)) else { break };
            self.send(gl, free, t, relief);
            self.layers[free] = Some(Layer { holds: (t.id, relief), used: now });
        }
        gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 4);
        gl.bind_texture(glow::TEXTURE_2D_ARRAY, None);
    }

    /// Makes an empty pile in the place of the one there was.
    unsafe fn make(&mut self, gl: &glow::Context, count: usize, packed: bool, anisotropy: f32) {
        if let Some(old) = self.texture.take() {
            gl.delete_texture(old);
        }
        (self.layers, self.bytes) = (vec![], (0, 0));
        let Ok(texture) = gl.create_texture() else { return };
        while gl.get_error() != glow::NO_ERROR {}
        self.side = side_for(count, self.largest, packed);
        gl.bind_texture(glow::TEXTURE_2D_ARRAY, Some(texture));
        let levels = self.side.ilog2() + 1;
        for level in 0..levels {
            let (level, side) = (level as i32, (self.side >> level) as i32);
            if packed {
                let empty = vec![0u8; Bc::Bc3.level_size(side as u32, side as u32) * count];
                let format = Bc::Bc3.gl_format() as i32;
                gl.compressed_tex_image_3d(glow::TEXTURE_2D_ARRAY, level, format, side, side, count as i32, 0, empty.len() as i32, &empty);
                self.bytes.1 += empty.len();
            } else {
                let nothing = glow::PixelUnpackData::Slice(None);
                gl.tex_image_3d(glow::TEXTURE_2D_ARRAY, level, glow::RGBA8 as i32, side, side, count as i32, 0, glow::RGBA, glow::UNSIGNED_BYTE, nothing);
                self.bytes.0 += (side * side * 4) as usize * count;
            }
        }
        let past = if self.repeats { glow::REPEAT } else { glow::CLAMP_TO_EDGE };
        for (what, how) in [
            (glow::TEXTURE_MIN_FILTER, glow::LINEAR_MIPMAP_LINEAR as i32),
            (glow::TEXTURE_MAG_FILTER, glow::LINEAR as i32),
            (glow::TEXTURE_WRAP_S, past as i32),
            (glow::TEXTURE_WRAP_T, past as i32),
            (glow::TEXTURE_MAX_LEVEL, levels as i32 - 1),
        ] {
            gl.tex_parameter_i32(glow::TEXTURE_2D_ARRAY, what, how);
        }
        if anisotropy > 1.0 {
            gl.tex_parameter_f32(glow::TEXTURE_2D_ARRAY, 0x84FE, anisotropy);
        }
        self.layers = (0..count).map(|_| None).collect();
        self.texture = Some(texture);
    }

    unsafe fn send(&self, gl: &glow::Context, layer: usize, t: &TextureData, relief: bool) {
        let pixels = square(t, relief, self.side);
        let kind = if relief { Kind::Normal } else { Kind::Clear };
        let layer = layer as i32;
        if self.bytes.1 > 0 {
            let packed = texcomp::compressed_as(&pixels, self.side, self.side, kind, Bc::Bc3);
            for (level, (w, h, data)) in packed.levels.iter().enumerate() {
                let data = glow::CompressedPixelUnpackData::Slice(data);
                gl.compressed_tex_sub_image_3d(glow::TEXTURE_2D_ARRAY, level as i32, 0, 0, layer, *w as i32, *h as i32, 1, Bc::Bc3.gl_format(), data);
            }
        } else {
            for (level, (w, h, data)) in texcomp::mip_chain(&pixels, self.side, self.side, kind).iter().enumerate() {
                let data = glow::PixelUnpackData::Slice(Some(data));
                gl.tex_sub_image_3d(glow::TEXTURE_2D_ARRAY, level as i32, 0, 0, layer, *w as i32, *h as i32, 1, glow::RGBA, glow::UNSIGNED_BYTE, data);
            }
        }
    }
}

/// The side of the layers of a pile: the one of the largest picture, if so many fit in `ROOM`.
fn side_for(count: usize, largest: u32, packed: bool) -> u32 {
    let mut side = largest.next_power_of_two().clamp(64, 2048);
    // (the smaller versions take a third more)
    while side > 64 && (side * side) as usize * if packed { 1 } else { 4 } * count * 4 / 3 > ROOM {
        side /= 2;
    }
    side
}

/// The pixels of a picture as they go in a layer: a square. Of a relief, how much it leans to the
/// right goes where the transparency would be, and how much it leans up in the colours: blocks
/// keep these two apart.
fn square(t: &TextureData, relief: bool, side: u32) -> Vec<u8> {
    let (mut w, mut h) = (t.width, t.height);
    let mut pixels = t.rgba.clone();
    if relief {
        for p in pixels.chunks_exact_mut(4) {
            let up = if t.green_down { 255 - p[1] } else { p[1] };
            p.copy_from_slice(&[up, up, up, p[0]]);
        }
    }
    if w > side && h > side {
        let kind = if relief { Kind::Normal } else { Kind::Clear };
        let smaller = texcomp::mip_chain(&pixels, w, h, kind).into_iter().take_while(|(w, h, _)| *w >= side && *h >= side);
        (w, h, pixels) = smaller.last().unwrap();
    }
    if (w, h) == (side, side) {
        return pixels;
    }
    // what is clear has no say in the colours around it (and no number goes over 1 here)
    let weight = |a: f32| if relief { 1.0 } else { a * 0.999 + 0.001 };
    let picture = image::Rgba32FImage::from_fn(w, h, |x, y| {
        let p: [f32; 4] = std::array::from_fn(|c| pixels[((y * w + x) * 4) as usize + c] as f32 / 255.0);
        let k = weight(p[3]);
        image::Rgba([p[0] * k, p[1] * k, p[2] * k, p[3]])
    });
    let stretched = image::imageops::resize(&picture, side, side, image::imageops::FilterType::Triangle);
    let byte = |v: f32| (v * 255.0).round().clamp(0.0, 255.0) as u8;
    stretched.pixels().flat_map(|p| [byte(p[0] / weight(p[3])), byte(p[1] / weight(p[3])), byte(p[2] / weight(p[3])), byte(p[3])]).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn piles_stay_small_with_many_pictures() {
        assert_eq!(side_for(4, 1000, true), 1024);
        assert_eq!(side_for(4, 4096, true), 2048);
        assert_eq!(side_for(16, 4096, true), 1024);
        assert_eq!(side_for(256, 4096, true), 256);
        assert_eq!(side_for(4, 4096, false), 1024);
        assert_eq!(side_for(4, 10, false), 64);
    }

    #[test]
    fn a_picture_keeps_its_colours_when_it_is_stretched() {
        // a red half beside a clear one that some program saved in green
        let rgba = (0..100 * 40).flat_map(|i| if i % 100 < 50 { [200, 0, 0, 255] } else { [0, 255, 0, 0] }).collect();
        let t = TextureData::new(100, 40, rgba);
        let px = square(&t, false, 128);
        assert_eq!(px.len(), 128 * 128 * 4);
        let at = |x: usize, y: usize| &px[(y * 128 + x) * 4..][..4];
        assert_eq!((at(10, 64), at(120, 64)[3]), (&[200, 0, 0, 255][..], 0));
        for x in 0..128 {
            assert!(at(x, 30)[3] < 8 || at(x, 30)[1] < 8, "green shows at {x}: {:?}", at(x, 30));
        }
        // the same when it gets smaller
        let px = square(&t, false, 32);
        assert!(px.chunks_exact(4).all(|p| p[3] < 8 || p[1] < 40), "{:?}", px.chunks_exact(4).find(|p| p[3] >= 8 && p[1] >= 40));
    }

    #[test]
    fn a_relief_is_kept_whichever_way_its_green_goes() {
        let t = |up: u8, green_down| TextureData { green_down, ..TextureData::new(64, 64, [70, up, 220, 255].repeat(64 * 64)) };
        let kept = square(&t(200, false), true, 64);
        assert_eq!(&kept[..4], &[200, 200, 200, 70]);
        assert_eq!(kept, square(&t(55, true), true, 64));
    }
}
