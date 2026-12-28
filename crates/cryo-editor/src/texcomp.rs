//! Compressed textures: pictures kept on the graphics card in block formats (BC1, BC3, BC4,
//! BC5, BC7, also called DXT / S3TC / RGTC / BPTC), 4 to 8 times smaller than plain pixels, so
//! more and bigger textures fit and draw faster.
//!
//! Two ways in:
//! - `.dds` and `.ktx2` files already compressed by a texture tool load as they are;
//! - plain `.png` / `.jpg` textures are compressed by the engine when first drawn (colour
//!   to BC1, or BC3 when it has see-through parts; normal maps to BC5) and the result is kept
//!   in a cache folder, so it is done once per picture.

use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Bc {
    /// Colour, no or 1-bit transparency: 8 bytes per 4x4 pixels.
    Bc1,
    /// Colour with smooth transparency: 16 bytes per 4x4.
    Bc3,
    /// One channel (masks, heights): 8 bytes per 4x4.
    Bc4,
    /// Two channels (normal maps): 16 bytes per 4x4.
    Bc5,
    /// High quality colour and transparency: 16 bytes per 4x4 (needs a newer graphics card).
    Bc7,
}

impl Bc {
    pub fn block_bytes(self) -> usize {
        match self {
            Bc::Bc1 | Bc::Bc4 => 8,
            _ => 16,
        }
    }
    /// The OpenGL internal format.
    pub fn gl_format(self) -> u32 {
        match self {
            Bc::Bc1 => 0x83F1, // COMPRESSED_RGBA_S3TC_DXT1_EXT
            Bc::Bc3 => 0x83F3, // COMPRESSED_RGBA_S3TC_DXT5_EXT
            Bc::Bc4 => 0x8DBB, // COMPRESSED_RED_RGTC1
            Bc::Bc5 => 0x8DBD, // COMPRESSED_RG_RGTC2
            Bc::Bc7 => 0x8E8C, // COMPRESSED_RGBA_BPTC_UNORM
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Bc::Bc1 => "BC1",
            Bc::Bc3 => "BC3",
            Bc::Bc4 => "BC4",
            Bc::Bc5 => "BC5",
            Bc::Bc7 => "BC7",
        }
    }
    fn code(self) -> u8 {
        match self {
            Bc::Bc1 => 1,
            Bc::Bc3 => 3,
            Bc::Bc4 => 4,
            Bc::Bc5 => 5,
            Bc::Bc7 => 7,
        }
    }
    fn from_code(c: u8) -> Option<Bc> {
        Some(match c {
            1 => Bc::Bc1,
            3 => Bc::Bc3,
            4 => Bc::Bc4,
            5 => Bc::Bc5,
            7 => Bc::Bc7,
            _ => return None,
        })
    }
    /// Bytes of one mip level.
    pub fn level_size(self, w: u32, h: u32) -> usize {
        (w.max(1).div_ceil(4) * h.max(1).div_ceil(4)) as usize * self.block_bytes()
    }
}

/// A texture in a block format, every mip level from the full size down to 1x1.
pub struct GpuTexture {
    pub format: Bc,
    pub levels: Vec<(u32, u32, Vec<u8>)>,
}

impl GpuTexture {
    pub fn bytes(&self) -> usize {
        self.levels.iter().map(|l| l.2.len()).sum()
    }
}

/// What a texture is used for, which decides its format and how its smaller versions are made.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Kind {
    Color,
    Normal,
    /// The colour of something solid, with holes where it is clear. The smaller versions say how
    /// much of each pixel is not a hole.
    Holes,
    /// The colour of something see-through, with parts clearer than others.
    Clear,
}

impl Kind {
    /// The same use, without what a picture does not need: one that is not clear anywhere is only
    /// a colour.
    pub fn of(self, rgba: &[u8]) -> Kind {
        let under = match self {
            Kind::Holes => HOLE,
            Kind::Clear => 255.0,
            _ => return self,
        };
        if rgba.chunks_exact(4).any(|p| (p[3] as f32) < under) { self } else { Kind::Color }
    }
}

/// A picture compressed ahead of time.
pub struct Ready {
    /// What it was asked for, and what it turned out to be (see `Kind::of`).
    pub asked: Kind,
    pub kind: Kind,
    pub packed: std::sync::Arc<GpuTexture>,
}

/// Compresses a picture before the card asks for it: that takes time, and other threads have it.
pub fn make_ready(t: &crate::assets::TextureData, asked: Kind) {
    let whole = t.width > 0 && t.rgba.len() == t.width as usize * t.height as usize * 4;
    if t.gpu.is_some() || !enabled() || !whole || !is_worth(t.width, t.height) {
        return;
    }
    let kind = asked.of(&t.rgba);
    let packed = std::sync::Arc::new(compressed_for(&t.rgba, t.width, t.height, kind));
    if let Ok(mut ready) = t.ready.lock() {
        *ready = Some(Ready { asked, kind, packed });
    }
}

/// Whether a picture is large enough for compressing it to matter.
pub fn is_worth(w: u32, h: u32) -> bool {
    w.min(h) >= 64
}

/// Formats the graphics card can draw directly.
#[derive(Clone, Copy, Default)]
pub struct Support {
    pub s3tc: bool,
    pub rgtc: bool,
    pub bptc: bool,
}

impl Support {
    pub fn has(&self, f: Bc) -> bool {
        match f {
            Bc::Bc1 | Bc::Bc3 => self.s3tc,
            Bc::Bc4 | Bc::Bc5 => self.rgtc,
            Bc::Bc7 => self.bptc,
        }
    }
}

static CACHE: std::sync::Mutex<Option<PathBuf>> = std::sync::Mutex::new(None);

/// The folder compressed copies are kept in: `.cryo/textures` inside the project (left out
/// of exported games, which keep theirs in the player's settings folder).
pub fn set_cache_dir(dir: PathBuf) {
    if let Ok(mut c) = CACHE.lock() {
        *c = Some(dir);
    }
}

fn cache_dir() -> Option<PathBuf> {
    CACHE.lock().ok()?.clone()
}

/// Whether plain textures get compressed (on unless `CRYO_TEX_COMPRESS=0`).
pub fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("CRYO_TEX_COMPRESS").map(|v| v != "0").unwrap_or(true))
}

/// Alpha (0 to 255) under which a picture opens holes in something solid: 0.3 in the shaders.
pub const HOLE: f32 = 0.3 * 255.0;

/// A picture and its smaller versions, each made of the averages of 2x2 pixels of the one before.
pub fn mip_chain(rgba: &[u8], w: u32, h: u32, kind: Kind) -> Vec<(u32, u32, Vec<u8>)> {
    let airy = matches!(kind, Kind::Holes | Kind::Clear);
    let mut picture = rgba.to_vec();
    // how much there is of each pixel
    let first: Vec<u8> = match kind {
        Kind::Holes => covered(&mut picture, w as usize, h as usize),
        _ => rgba.chunks_exact(4).map(|p| p[3]).collect(),
    };
    let mut out = vec![(w, h, picture)];
    let (mut cw, mut ch) = (w, h);
    while cw > 1 || ch > 1 {
        let (nw, nh) = ((cw / 2).max(1), (ch / 2).max(1));
        let src = &out.last().unwrap().2;
        let mut dst = Vec::with_capacity((nw * nh * 4) as usize);
        for i in 0..nw * nh {
            let (x, y) = (i % nw * 2, i / nw * 2);
            let (mut rgb, mut shares, mut alpha) = ([0; 3], 0, 0);
            for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let i = ((y + dy).min(ch - 1) * cw + (x + dx).min(cw - 1)) as usize;
                let a = if out.len() == 1 { first[i] } else { src[i * 4 + 3] } as u32;
                // what is not seen does not mix with the rest: many programs save it black
                let share = if airy { a * 64 + 1 } else { 1 };
                (0..3).for_each(|c| rgb[c] += src[i * 4 + c] as u32 * share);
                (shares, alpha) = (shares + share, alpha + a);
            }
            dst.extend(rgb.map(|c| ((c + shares / 2) / shares) as u8));
            dst.push(((alpha + 2) / 4) as u8);
        }
        out.push((nw, nh, dst));
        (cw, ch) = (nw, nh);
    }
    if airy {
        spread(&mut out, kind);
    }
    out
}

/// How much of each pixel is not a hole (0 to 255), with the picture as the graphics card smooths
/// it when it is seen from near. The holes beside something get its colour.
fn covered(rgba: &mut [u8], w: usize, h: usize) -> Vec<u8> {
    let mut out = vec![0; w * h];
    for (i, part) in out.iter_mut().enumerate() {
        let (x, y) = (i % w, i / w);
        let places = [y + h - 1, y, y + 1].map(|y| [x + w - 1, x, x + 1].map(|x| (y % h * w + x % w) * 4));
        let around = places.map(|row| row.map(|p| rgba[p + 3] as f32));
        let solid: Vec<usize> = places.into_iter().flatten().filter(|p| rgba[p + 3] as f32 >= HOLE).collect();
        if solid.len() == 9 {
            *part = 255;
        }
        if solid.is_empty() || solid.len() == 9 {
            continue;
        }
        // 16 places in the pixel, each between four of the pixels around
        let over = |k: usize| {
            let (dx, dy) = ((k % 4) as f32 * 0.25 - 0.375, (k / 4) as f32 * 0.25 - 0.375);
            let row = |r: [f32; 3]| r[1] + (if dx < 0.0 { r[0] } else { r[2] } - r[1]) * dx.abs();
            let (here, next) = (row(around[1]), row(around[if dy < 0.0 { 0 } else { 2 }]));
            here + (next - here) * dy.abs() >= HOLE
        };
        *part = ((0..16).filter(|k| over(*k)).count() * 255 / 16) as u8;
        if around[1][1] < HOLE {
            for c in 0..3 {
                rgba[i * 4 + c] = (solid.iter().map(|p| rgba[p + c] as usize).sum::<usize>() / solid.len()) as u8;
            }
        }
    }
    out
}

/// Gives what is clear the colour of what is around it, taken from the smaller versions: it is not
/// seen, but the card mixes it into the edges.
fn spread(levels: &mut [(u32, u32, Vec<u8>)], kind: Kind) {
    for i in (0..levels.len() - 1).rev() {
        let (big, small) = levels.split_at_mut(i + 1);
        let ((w, _, px), (sw, sh, less)) = (&mut big[i], &small[0]);
        let unseen = if i == 0 && kind == Kind::Holes { HOLE } else { 8.0 };
        for (j, p) in px.chunks_exact_mut(4).enumerate() {
            if (p[3] as f32) < unseen {
                let (x, y) = ((j as u32 % *w / 2).min(*sw - 1), (j as u32 / *w / 2).min(*sh - 1));
                let k = (y * *sw + x) as usize * 4;
                p[..3].copy_from_slice(&less[k..k + 3]);
            }
        }
    }
}

/// Picks the format for a picture: BC5 for normal maps, BC3 when any pixel is see-through,
/// otherwise BC1.
pub fn format_for(rgba: &[u8], kind: Kind) -> Bc {
    if kind == Kind::Normal {
        return Bc::Bc5;
    }
    if rgba.chunks_exact(4).any(|p| p[3] < 250) {
        Bc::Bc3
    } else {
        Bc::Bc1
    }
}

/// Compresses every mip level (fast fit: good enough for textures, quick enough to do on load).
pub fn compress(rgba: &[u8], w: u32, h: u32, kind: Kind, format: Bc) -> GpuTexture {
    let tf = match format {
        Bc::Bc1 => texpresso::Format::Bc1,
        Bc::Bc3 => texpresso::Format::Bc3,
        Bc::Bc4 => texpresso::Format::Bc4,
        Bc::Bc5 => texpresso::Format::Bc5,
        // the engine does not write BC7 itself (only loads it): BC3 instead
        Bc::Bc7 => texpresso::Format::Bc3,
    };
    let format = if format == Bc::Bc7 { Bc::Bc3 } else { format };
    let params = texpresso::Params { algorithm: texpresso::Algorithm::RangeFit, ..Default::default() };
    let levels = mip_chain(rgba, w, h, kind)
        .into_iter()
        .map(|(lw, lh, px)| {
            let mut out = vec![0u8; tf.compressed_size(lw as usize, lh as usize)];
            tf.compress(&px, lw as usize, lh as usize, params, &mut out);
            (lw, lh, out)
        })
        .collect();
    GpuTexture { format, levels }
}

/// The compressed form of a plain picture, from the cache when it was done before.
pub fn compressed_for(rgba: &[u8], w: u32, h: u32, kind: Kind) -> GpuTexture {
    compressed_as(rgba, w, h, kind, format_for(rgba, kind))
}

/// The same, in a format that is not the usual one for what it is.
pub fn compressed_as(rgba: &[u8], w: u32, h: u32, kind: Kind, format: Bc) -> GpuTexture {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    (w, h, kind, 2u8).hash(&mut hasher);
    if format != format_for(rgba, kind) {
        format.code().hash(&mut hasher);
    }
    rgba.hash(&mut hasher);
    let key = format!("{:016x}.bct", hasher.finish());
    let file = cache_dir().map(|d| d.join(&key));
    if let Some(f) = &file {
        if let Some(t) = read_cache(f) {
            return t;
        }
    }
    let t = compress(rgba, w, h, kind, format);
    if let Some(f) = &file {
        if let Some(dir) = f.parent() {
            std::fs::create_dir_all(dir).ok();
        }
        write_cache(f, &t).ok();
    }
    t
}

fn write_cache(path: &Path, t: &GpuTexture) -> std::io::Result<()> {
    let mut out = Vec::with_capacity(t.bytes() + 64);
    out.extend_from_slice(b"CBCT");
    out.push(t.format.code());
    out.extend_from_slice(&(t.levels.len() as u32).to_le_bytes());
    for (w, h, d) in &t.levels {
        out.extend_from_slice(&w.to_le_bytes());
        out.extend_from_slice(&h.to_le_bytes());
        out.extend_from_slice(&(d.len() as u32).to_le_bytes());
        out.extend_from_slice(d);
    }
    // written beside and renamed, so a game closed half-way never leaves a broken file
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, out)?;
    std::fs::rename(tmp, path)
}

fn read_cache(path: &Path) -> Option<GpuTexture> {
    let b = std::fs::read(path).ok()?;
    if b.len() < 9 || &b[..4] != b"CBCT" {
        return None;
    }
    let format = Bc::from_code(b[4])?;
    let n = u32::from_le_bytes(b[5..9].try_into().ok()?) as usize;
    let mut at = 9;
    let mut levels = vec![];
    for _ in 0..n.min(20) {
        let rd = |at: usize| -> Option<u32> { Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?)) };
        let (w, h, len) = (rd(at)?, rd(at + 4)?, rd(at + 8)? as usize);
        at += 12;
        if len != format.level_size(w, h) {
            return None;
        }
        levels.push((w, h, b.get(at..at + len)?.to_vec()));
        at += len;
    }
    (!levels.is_empty()).then_some(GpuTexture { format, levels })
}

/// Plain pixels of a block-compressed level (for pictures shown by the editor, and for graphics
/// cards without that format).
pub fn decode(format: Bc, data: &[u8], w: u32, h: u32) -> Result<Vec<u8>, String> {
    let (wu, hu) = (w as usize, h as usize);
    let mut px = vec![0u32; wu * hu];
    let r = match format {
        Bc::Bc1 => texture2ddecoder::decode_bc1(data, wu, hu, &mut px),
        Bc::Bc3 => texture2ddecoder::decode_bc3(data, wu, hu, &mut px),
        Bc::Bc4 => texture2ddecoder::decode_bc4(data, wu, hu, &mut px),
        Bc::Bc5 => texture2ddecoder::decode_bc5(data, wu, hu, &mut px),
        Bc::Bc7 => texture2ddecoder::decode_bc7(data, wu, hu, &mut px),
    };
    r.map_err(|e| e.to_string())?;
    // the decoder gives B, G, R, A in each little-endian word
    let mut out = Vec::with_capacity(wu * hu * 4);
    for p in px {
        let [b, g, r, a] = p.to_le_bytes();
        out.extend_from_slice(&[r, g, b, a]);
    }
    if format == Bc::Bc4 {
        for p in out.chunks_exact_mut(4) {
            p[1] = p[0];
            p[2] = p[0];
        }
    }
    Ok(out)
}

/// Splits a run of mip levels laid out one after another.
fn split_levels(format: Bc, data: &[u8], w: u32, h: u32, count: u32) -> Vec<(u32, u32, Vec<u8>)> {
    let mut out = vec![];
    let (mut lw, mut lh, mut at) = (w, h, 0usize);
    for _ in 0..count.max(1) {
        let size = format.level_size(lw, lh);
        let Some(d) = data.get(at..at + size) else { break };
        out.push((lw, lh, d.to_vec()));
        at += size;
        if lw == 1 && lh == 1 {
            break;
        }
        lw = (lw / 2).max(1);
        lh = (lh / 2).max(1);
    }
    out
}

/// A `.dds` file: BC1/DXT1, BC3/DXT5, BC4, BC5 or BC7, with its mip levels.
pub fn load_dds(bytes: &[u8]) -> Result<GpuTexture, String> {
    let dds = ddsfile::Dds::read(std::io::Cursor::new(bytes)).map_err(|e| tr!("invalid DDS ({e})", "DDS inválido ({e})"))?;
    use ddsfile::{D3DFormat, DxgiFormat};
    let format = if let Some(f) = dds.get_dxgi_format() {
        match f {
            DxgiFormat::BC1_Typeless | DxgiFormat::BC1_UNorm | DxgiFormat::BC1_UNorm_sRGB => Bc::Bc1,
            DxgiFormat::BC3_Typeless | DxgiFormat::BC3_UNorm | DxgiFormat::BC3_UNorm_sRGB => Bc::Bc3,
            DxgiFormat::BC4_Typeless | DxgiFormat::BC4_UNorm => Bc::Bc4,
            DxgiFormat::BC5_Typeless | DxgiFormat::BC5_UNorm => Bc::Bc5,
            DxgiFormat::BC7_Typeless | DxgiFormat::BC7_UNorm | DxgiFormat::BC7_UNorm_sRGB => Bc::Bc7,
            other => return Err(tr!("DDS format {other:?} is not supported (use BC1, BC3, BC4, BC5 or BC7)", "o formato DDS {other:?} não é aceito (use BC1, BC3, BC4, BC5 ou BC7)")),
        }
    } else {
        match dds.get_d3d_format() {
            Some(D3DFormat::DXT1) => Bc::Bc1,
            Some(D3DFormat::DXT5) => Bc::Bc3,
            _ => {
                let cc = dds.header.spf.fourcc.as_ref().map(|f| f.0).unwrap_or(0);
                match &cc.to_le_bytes() {
                    b"ATI1" | b"BC4U" => Bc::Bc4,
                    b"ATI2" | b"BC5U" => Bc::Bc5,
                    _ => return Err(tr!("this DDS is not block-compressed (use BC1, BC3, BC4, BC5 or BC7)", "este DDS não é comprimido em blocos (use BC1, BC3, BC4, BC5 ou BC7)")),
                }
            }
        }
    };
    let data = dds.get_data(0).map_err(|e| tr!("invalid DDS ({e})", "DDS inválido ({e})"))?;
    let levels = split_levels(format, data, dds.get_width(), dds.get_height(), dds.get_num_mipmap_levels());
    if levels.is_empty() {
        return Err(tr!("the DDS file is cut short", "o arquivo DDS está incompleto"));
    }
    Ok(GpuTexture { format, levels })
}

/// A `.ktx2` file in a BC format, plain or Zstandard-compressed. (Basis Universal files need
/// transcoding, which is not supported: save them as BC7 or BC3 in the texture tool.)
pub fn load_ktx2(bytes: &[u8]) -> Result<GpuTexture, String> {
    let r = ktx2::Reader::new(bytes).map_err(|e| tr!("invalid KTX2 ({e:?})", "KTX2 inválido ({e:?})"))?;
    let h = r.header();
    let Some(vk) = h.format else {
        return Err(tr!("Basis Universal KTX2 files are not supported yet: export the texture as BC7, BC3 or BC1", "arquivos KTX2 com Basis Universal ainda não são aceitos: exporte a textura como BC7, BC3 ou BC1"));
    };
    use ktx2::Format as F;
    let format = match vk {
        F::BC1_RGB_UNORM_BLOCK | F::BC1_RGB_SRGB_BLOCK | F::BC1_RGBA_UNORM_BLOCK | F::BC1_RGBA_SRGB_BLOCK => Bc::Bc1,
        F::BC3_UNORM_BLOCK | F::BC3_SRGB_BLOCK => Bc::Bc3,
        F::BC4_UNORM_BLOCK => Bc::Bc4,
        F::BC5_UNORM_BLOCK => Bc::Bc5,
        F::BC7_UNORM_BLOCK | F::BC7_SRGB_BLOCK => Bc::Bc7,
        other => return Err(tr!("KTX2 format {} is not supported (use BC1, BC3, BC4, BC5 or BC7)", "o formato KTX2 {} não é aceito (use BC1, BC3, BC4, BC5 ou BC7)", other.value())),
    };
    let zstd = match h.supercompression_scheme {
        None => false,
        Some(s) if s == ktx2::SupercompressionScheme::Zstandard => true,
        Some(_) => return Err(tr!("only plain or Zstandard KTX2 files are supported", "só são aceitos arquivos KTX2 sem compressão extra ou com Zstandard")),
    };
    let (mut w, mut hgt) = (h.pixel_width.max(1), h.pixel_height.max(1));
    let mut levels = vec![];
    for level in r.levels() {
        let data = if zstd {
            use std::io::Read;
            let mut dec = ruzstd::decoding::StreamingDecoder::new(level.data).map_err(|e| tr!("invalid KTX2 data ({e})", "dados inválidos no KTX2 ({e})"))?;
            let mut out = vec![];
            dec.read_to_end(&mut out).map_err(|e| tr!("invalid KTX2 data ({e})", "dados inválidos no KTX2 ({e})"))?;
            out
        } else {
            level.data.to_vec()
        };
        let size = format.level_size(w, hgt);
        if data.len() < size {
            return Err(tr!("the KTX2 file is cut short", "o arquivo KTX2 está incompleto"));
        }
        levels.push((w, hgt, data[..size].to_vec()));
        w = (w / 2).max(1);
        hgt = (hgt / 2).max(1);
    }
    if levels.is_empty() {
        return Err(tr!("the KTX2 file has no pictures", "o arquivo KTX2 não tem imagens"));
    }
    Ok(GpuTexture { format, levels })
}

/// Writes a `.dds` (used by the tests and by "Compress to .dds" in the editor).
pub fn write_dds(t: &GpuTexture) -> Result<Vec<u8>, String> {
    use ddsfile::{AlphaMode, D3D10ResourceDimension, Dds, DxgiFormat, NewDxgiParams};
    let (w, h, _) = t.levels[0];
    let format = match t.format {
        Bc::Bc1 => DxgiFormat::BC1_UNorm,
        Bc::Bc3 => DxgiFormat::BC3_UNorm,
        Bc::Bc4 => DxgiFormat::BC4_UNorm,
        Bc::Bc5 => DxgiFormat::BC5_UNorm,
        Bc::Bc7 => DxgiFormat::BC7_UNorm,
    };
    let mut dds = Dds::new_dxgi(NewDxgiParams {
        height: h,
        width: w,
        depth: None,
        format,
        mipmap_levels: Some(t.levels.len() as u32),
        array_layers: None,
        caps2: None,
        is_cubemap: false,
        resource_dimension: D3D10ResourceDimension::Texture2D,
        alpha_mode: AlphaMode::Unknown,
    })
    .map_err(|e| e.to_string())?;
    let all: Vec<u8> = t.levels.iter().flat_map(|l| l.2.iter().copied()).collect();
    let data = dds.get_mut_data(0).map_err(|e| e.to_string())?;
    if data.len() != all.len() {
        return Err(tr!("the DDS has another size ({} instead of {})", "o DDS ficou com outro tamanho ({} em vez de {})", data.len(), all.len()));
    }
    data.copy_from_slice(&all);
    let mut out = vec![];
    dds.write(&mut out).map_err(|e| e.to_string())?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(w: u32, h: u32, alpha: bool) -> Vec<u8> {
        let mut v = vec![];
        for y in 0..h {
            for x in 0..w {
                let a = if alpha && x < w / 2 { 60 } else { 255 };
                v.extend_from_slice(&[(x * 255 / w) as u8, (y * 255 / h) as u8, 90, a]);
            }
        }
        v
    }

    #[test]
    fn textures_compress_with_mips_and_round_trip_through_dds_and_the_cache() {
        let (w, h) = (64, 32);
        let px = picture(w, h, false);
        assert_eq!(format_for(&px, Kind::Color), Bc::Bc1);
        assert_eq!(format_for(&picture(w, h, true), Kind::Color), Bc::Bc3);
        assert_eq!(format_for(&px, Kind::Normal), Bc::Bc5);
        let t = compress(&px, w, h, Kind::Color, Bc::Bc1);
        assert_eq!(t.levels.len(), 7, "64x32 down to 1x1");
        assert_eq!(t.levels[0].2.len(), 16 * 8 * 8, "8 bytes per 4x4 block");
        assert_eq!(t.levels[0].2.len() * 8, px.len(), "BC1 is 8x smaller than plain pixels");
        // decoding gives the picture back, roughly
        let back = decode(Bc::Bc1, &t.levels[0].2, w, h).unwrap();
        let err: f32 = px.iter().zip(&back).map(|(a, b)| (*a as f32 - *b as f32).abs()).sum::<f32>() / px.len() as f32;
        assert!(err < 6.0, "average error {err}");
        // .dds round trip
        let dds = write_dds(&t).unwrap();
        let again = load_dds(&dds).unwrap();
        assert_eq!(again.format, Bc::Bc1);
        assert_eq!(again.levels.len(), t.levels.len());
        assert_eq!(again.levels[0].2, t.levels[0].2);
        // cache file round trip
        let dir = std::env::temp_dir().join(format!("cryo_texcache_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("x.bct");
        write_cache(&f, &t).unwrap();
        let c = read_cache(&f).unwrap();
        assert_eq!(c.levels[3].2, t.levels[3].2);
        // a .dds in a project loads with its blocks for the card and plain pixels for the editor
        let file = dir.join("wall.dds");
        std::fs::write(&file, &dds).unwrap();
        let tex = crate::assets::load_texture(&file).unwrap();
        assert_eq!((tex.width, tex.height, tex.rgba.len()), (w, h, (w * h * 4) as usize));
        assert_eq!(tex.gpu.as_ref().unwrap().levels.len(), 7);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn smaller_versions_of_a_net_are_as_dense_and_as_bright_as_it() {
        // wires two pixels wide at every sixteen, and black where there are none
        let (side, wire) = (64, [200, 180, 160]);
        let there = |i: u32| i % side % 16 < 2 || i / side % 16 < 2;
        let px: Vec<u8> = (0..side * side).flat_map(|i| if there(i) { [wire[0], wire[1], wire[2], 255] } else { [0; 4] }).collect();
        // (cut where the card's smoothing falls under 0.3, holes are a little smaller)
        for (kind, dense) in [(Kind::Clear, 0.234), (Kind::Holes, 0.278)] {
            let levels = mip_chain(&px, side, side, kind);
            assert_eq!(levels.len(), 7);
            for (w, h, level) in &levels[1..] {
                let seen = level.chunks_exact(4).map(|p| p[3] as f32 / 255.0).sum::<f32>() / (w * h) as f32;
                assert!((seen - dense).abs() < 0.02, "{kind:?} {w}: {seen}");
            }
            for (w, _, level) in &levels {
                let dark = level.chunks_exact(4).find(|p| (0..3).any(|c| p[c].abs_diff(wire[c]) > 2));
                assert_eq!(dark, None, "{kind:?} {w}: the black of the holes is mixed in");
            }
            let same = levels[0].2.chunks_exact(4).zip(px.chunks_exact(4)).all(|(a, b)| a[3] == b[3]);
            assert!(same, "what is a hole from near stays one");
        }
    }

    /// A minimal `.ktx2` holding one BC1 level, plain or Zstandard-compressed.
    fn ktx2_file(level: &[u8], w: u32, h: u32, zstd: bool) -> Vec<u8> {
        let data = if zstd { ruzstd::encoding::compress_to_vec(level, ruzstd::encoding::CompressionLevel::Fastest) } else { level.to_vec() };
        let mut f = vec![0xAB, b'K', b'T', b'X', b' ', b'2', b'0', 0xBB, b'\r', b'\n', 0x1A, b'\n'];
        for v in [133u32, 1, w, h, 0, 0, 1, 1, if zstd { 2 } else { 0 }] {
            f.extend_from_slice(&v.to_le_bytes());
        }
        // an empty data format descriptor right after the level index; no key/values
        for v in [104u32, 4, 0, 0] {
            f.extend_from_slice(&v.to_le_bytes());
        }
        f.extend_from_slice(&0u64.to_le_bytes());
        f.extend_from_slice(&0u64.to_le_bytes());
        // the level starts at 112 (aligned to 8 bytes)
        for v in [112u64, data.len() as u64, level.len() as u64] {
            f.extend_from_slice(&v.to_le_bytes());
        }
        f.extend_from_slice(&4u32.to_le_bytes());
        f.extend_from_slice(&[0; 4]);
        f.extend_from_slice(&data);
        f
    }

    #[test]
    fn ktx2_files_load_plain_and_zstd() {
        let (w, h) = (16, 16);
        let t = compress(&picture(w, h, false), w, h, Kind::Color, Bc::Bc1);
        for zstd in [false, true] {
            let k = load_ktx2(&ktx2_file(&t.levels[0].2, w, h, zstd)).unwrap_or_else(|e| panic!("zstd {zstd}: {e}"));
            assert_eq!(k.format, Bc::Bc1);
            assert_eq!(k.levels[0].2, t.levels[0].2, "same blocks (zstd {zstd})");
        }
    }
}