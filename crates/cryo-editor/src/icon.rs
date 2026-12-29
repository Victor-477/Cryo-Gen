//! Icons: Cryo's own, drawn here, and the picture of a game made into what each system wants
//! for its window and its program.

use eframe::egui;
use image::{imageops, RgbaImage};
use std::path::Path;

/// The snowflake of the Cryo Engine.
pub fn cryo() -> RgbaImage {
    const SIZE: u32 = 256;
    // distance from a point to a segment
    let line = |p: (f32, f32), a: (f32, f32), b: (f32, f32)| {
        let (d, q) = ((b.0 - a.0, b.1 - a.1), (p.0 - a.0, p.1 - a.1));
        let t = ((q.0 * d.0 + q.1 * d.1) / (d.0 * d.0 + d.1 * d.1)).clamp(0.0, 1.0);
        ((q.0 - d.0 * t).powi(2) + (q.1 - d.1 * t).powi(2)).sqrt()
    };
    let colour = |x: f32, y: f32| -> [f32; 4] {
        // a square with round corners
        let (cx, cy) = ((x.abs() - 0.72).max(0.0), (y.abs() - 0.72).max(0.0));
        if (cx * cx + cy * cy).sqrt() > 0.24 {
            return [0.0; 4];
        }
        // one arm, repeated six times by folding the angle
        let sixth = std::f32::consts::FRAC_PI_3;
        let angle = (y.atan2(x) + sixth / 2.0).rem_euclid(sixth) - sixth / 2.0;
        let r = (x * x + y * y).sqrt();
        let p = (r * angle.cos(), (r * angle.sin()).abs());
        let d = [(0.0, 0.0, 0.72), (0.34, 0.24, 0.0), (0.54, 0.16, 0.0)]
            .iter()
            .map(|&(at, branch, arm): &(f32, f32, f32)| {
                let to = if arm > 0.0 { (arm, 0.0) } else { (at + branch * sixth.cos(), branch * sixth.sin()) };
                line(p, (at, 0.0), to)
            })
            .fold(f32::MAX, f32::min);
        let down = (y + 1.0) / 2.0;
        if d < 0.042 {
            [0.93 - 0.32 * r, 0.98 - 0.12 * r, 1.0, 1.0]
        } else {
            [0.10 - 0.05 * down, 0.22 - 0.12 * down, 0.42 - 0.20 * down, 1.0]
        }
    };
    RgbaImage::from_fn(SIZE, SIZE, |px, py| {
        // the mean of 3 x 3 points smooths the edges
        let mut sum = [0.0f32; 4];
        for i in 0..9 {
            let at = |p: u32, sub: i32| (p as f32 + (sub as f32 + 0.5) / 3.0) / SIZE as f32 * 2.0 - 1.0;
            let c = colour(at(px, i % 3), at(py, i / 3));
            for k in 0..3 {
                sum[k] += c[k] * c[3];
            }
            sum[3] += c[3];
        }
        let a = sum[3].max(1e-6);
        let byte = |v: f32| (v * 255.0).round().clamp(0.0, 255.0) as u8;
        image::Rgba([byte(sum[0] / a), byte(sum[1] / a), byte(sum[2] / a), byte(sum[3] / 9.0)])
    })
}

/// A picture as an icon: square, with nothing cut.
pub fn load(path: &Path) -> Result<RgbaImage, String> {
    let picture = image::open(path).map_err(|e| format!("{}: {e}", path.display()))?.to_rgba8();
    let side = picture.width().max(picture.height()).max(1);
    let mut square = RgbaImage::new(side, side);
    let (x, y) = ((side - picture.width()) / 2, (side - picture.height()) / 2);
    imageops::replace(&mut square, &picture, x as i64, y as i64);
    Ok(square)
}

/// Another size. Colours are weighed by how opaque they are: a transparent margin, whatever
/// colour it hides, leaves no dark edge.
fn sized(icon: &RgbaImage, side: u32) -> RgbaImage {
    let mut solid: image::Rgba32FImage = image::ImageBuffer::from_fn(icon.width(), icon.height(), |x, y| {
        let p = icon.get_pixel(x, y).0.map(|v| v as f32 / 255.0);
        image::Rgba([p[0] * p[3], p[1] * p[3], p[2] * p[3], p[3]])
    });
    if icon.width() != side {
        solid = imageops::resize(&solid, side, side, imageops::FilterType::Triangle);
    }
    RgbaImage::from_fn(side, side, |x, y| {
        let p = solid.get_pixel(x, y).0;
        let a = p[3].max(1e-6);
        let byte = |v: f32| (v * 255.0).round().clamp(0.0, 255.0) as u8;
        image::Rgba([byte(p[0] / a), byte(p[1] / a), byte(p[2] / a), byte(p[3])])
    })
}

pub fn png(icon: &RgbaImage) -> Vec<u8> {
    let mut out = std::io::Cursor::new(vec![]);
    icon.write_to(&mut out, image::ImageFormat::Png).ok();
    out.into_inner()
}

/// The icon of a window.
pub fn window(icon: &RgbaImage) -> egui::IconData {
    let small = sized(icon, 128);
    egui::IconData { width: small.width(), height: small.height(), rgba: small.into_raw() }
}

/// An `.ico` file: what Windows programs carry.
pub fn ico(icon: &RgbaImage) -> Vec<u8> {
    // (inside a program each picture, and the list of them, starts where the one before ends:
    // with seven sizes and whole blocks of 8 bytes all of them are aligned)
    let sizes = [256u32, 128, 64, 48, 32, 24, 16];
    let pictures: Vec<Vec<u8>> = sizes
        .iter()
        .map(|&side| {
            let small = sized(icon, side);
            if side == 256 {
                let mut out = png(&small);
                out.resize(out.len().next_multiple_of(8), 0); // (after the end of the picture)
                return out;
            }
            // the small ones as bitmaps, bottom row first, which every part of Windows reads;
            // the mask after it (all zeros) is not used with 32 bits a pixel
            let mut out = vec![];
            out.extend(40u32.to_le_bytes());
            out.extend(side.to_le_bytes());
            out.extend((side * 2).to_le_bytes());
            out.extend(1u16.to_le_bytes());
            out.extend(32u16.to_le_bytes());
            out.extend([0u8; 24]);
            for y in (0..side).rev() {
                for x in 0..side {
                    let [r, g, b, a] = small.get_pixel(x, y).0;
                    out.extend([b, g, r, a]);
                }
            }
            out.extend(vec![0u8; (side.div_ceil(32) * 4 * side) as usize]);
            out
        })
        .collect();
    let mut out = vec![0, 0, 1, 0];
    out.extend((sizes.len() as u16).to_le_bytes());
    let mut at = 6 + 16 * sizes.len() as u32;
    for (side, data) in sizes.iter().zip(&pictures) {
        // (256 is written as 0)
        out.extend([*side as u8, *side as u8, 0, 0, 1, 0, 32, 0]);
        out.extend((data.len() as u32).to_le_bytes());
        out.extend(at.to_le_bytes());
        at += data.len() as u32;
    }
    out.extend(pictures.concat());
    out
}

/// An `.icns` file: what macOS apps carry.
pub fn icns(icon: &RgbaImage) -> Vec<u8> {
    let mut parts = vec![];
    for (name, side) in [(b"ic07", 128), (b"ic08", 256), (b"ic09", 512), (b"ic11", 32), (b"ic12", 64)] {
        let data = png(&sized(icon, side));
        parts.extend(name);
        parts.extend((data.len() as u32 + 8).to_be_bytes());
        parts.extend(data);
    }
    let mut out = b"icns".to_vec();
    out.extend((parts.len() as u32 + 8).to_be_bytes());
    out.extend(parts);
    out
}

/// The picture at the side of the last page of the Windows installer, as a bitmap: the icon over
/// the dark blue of the engine.
pub fn setup_picture(icon: &RgbaImage) -> Vec<u8> {
    let (w, h) = (164u32, 314u32);
    let mut picture = RgbaImage::from_fn(w, h, |_, y| {
        let t = y as f32 / h as f32;
        let mix = |a: f32, b: f32| (a + (b - a) * t) as u8;
        image::Rgba([mix(24.0, 8.0), mix(54.0, 14.0), mix(104.0, 34.0), 255])
    });
    imageops::overlay(&mut picture, &sized(icon, 112), 26, 60);
    // three bytes a pixel, bottom row first, each row made up to a multiple of four
    let row = (w * 3).next_multiple_of(4);
    let mut out = b"BM".to_vec();
    for n in [54 + row * h, 0, 54, 40, w, h, 1 | 24 << 16, 0, row * h, 2835, 2835, 0, 0] {
        out.extend(n.to_le_bytes());
    }
    for y in (0..h).rev() {
        for x in 0..w {
            let [r, g, b, _] = picture.get_pixel(x, y).0;
            out.extend([b, g, r]);
        }
        out.extend(vec![0; (row - w * 3) as usize]);
    }
    out
}

/// The numbers of a version, as Windows keeps them: "1.2-beta" is 1.2.0.0.
fn numbers(version: &str) -> [u16; 4] {
    let mut out = [0; 4];
    let parts = version.trim_start_matches(['v', 'V']).split(|c: char| !c.is_ascii_digit()).filter(|p| !p.is_empty());
    for (n, part) in out.iter_mut().zip(parts) {
        *n = part.parse().unwrap_or(u16::MAX);
    }
    out
}

/// A Windows program with another icon, and the details its Properties show.
pub fn brand_exe(exe: Vec<u8>, icon: &RgbaImage, title: &str, version: &str, author: &str) -> Result<Vec<u8>, String> {
    use editpe::constants::{RT_GROUP_ICON, RT_ICON};
    use editpe::types::VersionU32;
    use editpe::ResourceEntryName;
    let mut program = editpe::Image::parse(exe).map_err(|e| e.to_string())?;
    let mut res = program.resource_directory().cloned().unwrap_or_default();
    // the engine's own icons go
    for kind in [RT_ICON, RT_GROUP_ICON] {
        res.root_mut().remove(ResourceEntryName::ID(kind as u32));
    }
    res.set_main_icon(ico(icon)).map_err(|e| e.to_string())?;
    // known by a number instead of a name: names are written before the data and would leave all
    // of it out of alignment
    if let Some(group) = res.root_mut().get_mut(ResourceEntryName::ID(RT_GROUP_ICON as u32)).and_then(|g| g.as_table_mut()) {
        if let Some(main) = group.remove(ResourceEntryName::from_string("MAINICON")) {
            group.insert(ResourceEntryName::ID(1), main);
        }
    }
    let n = numbers(version);
    let version = if version.trim().is_empty() { "1.0" } else { version.trim() };
    // (each part of a version is half of a number)
    let v = VersionU32 { major: (n[0] as u32) << 16 | n[1] as u32, minor: (n[2] as u32) << 16 | n[3] as u32 };
    let mut info = editpe::VersionInfo::default();
    info.info.file_version = v;
    info.info.product_version = v;
    let mut table = editpe::VersionStringTable { key: "040904b0".into(), ..Default::default() };
    for (key, value) in [("FileDescription", title), ("ProductName", title), ("FileVersion", version), ("ProductVersion", version), ("CompanyName", author)] {
        if !value.is_empty() {
            table.strings.insert(key.into(), value.into());
        }
    }
    info.strings.push(table);
    // language (US English) and character set (Unicode) of the table above
    info.vars.push(editpe::types::VersionU16 { major: 0x0409, minor: 0x04b0 });
    res.set_version_info(&info).map_err(|e| e.to_string())?;
    program.set_resource_directory(res).map_err(|e| e.to_string())?;
    Ok(program.data().to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icons_are_square_and_keep_the_picture() {
        let dir = std::env::temp_dir().join(format!("cryo_icon_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // a wide red picture
        RgbaImage::from_pixel(300, 100, image::Rgba([200, 10, 10, 255])).save(dir.join("wide.png")).unwrap();
        let icon = load(&dir.join("wide.png")).unwrap();
        assert_eq!(icon.dimensions(), (300, 300));
        let w = window(&icon);
        let at = |x: usize, y: usize| &w.rgba[(y * 128 + x) * 4..][..4];
        assert_eq!((at(64, 64), at(64, 5)[3]), (&[200, 10, 10, 255][..], 0));
        // the edge fades, but not to black
        let edge = (0..128).map(|y| at(64, y)).find(|p| p[3] > 0 && p[3] < 255);
        assert!(edge.map(|p| p[0] > 190).unwrap_or(true), "{edge:?}");
        assert!(load(&dir.join("none.png")).is_err());
        // Cryo's own: transparent corners, the snowflake in the middle
        let c = cryo();
        assert!(c.get_pixel(0, 0).0[3] == 0 && c.get_pixel(128, 128).0[0] > 200 && c.get_pixel(128, 250).0[0] < 60);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn icon_files_are_as_windows_and_macos_expect() {
        let icon = cryo();
        let file = ico(&icon);
        let word = |at: usize| u32::from_le_bytes(file[at..at + 4].try_into().unwrap()) as usize;
        assert_eq!(&file[..6], &[0, 0, 1, 0, 7, 0]);
        for i in 0..7 {
            let (size, at) = (word(6 + i * 16 + 8), word(6 + i * 16 + 12));
            assert!(at + size <= file.len() && size % 8 == 0);
            if i == 0 {
                assert_eq!(&file[at + 1..at + 4], b"PNG");
            } else {
                let side = file[6 + i * 16] as usize;
                assert_eq!((word(at), word(at + 4), word(at + 8)), (40, side, side * 2));
                assert_eq!(size, 40 + side * side * 4 + side.div_ceil(32) * 4 * side);
            }
            if i == 6 {
                assert_eq!(at + size, file.len());
            }
        }
        let mac = icns(&icon);
        assert_eq!((&mac[..4], u32::from_be_bytes(mac[4..8].try_into().unwrap()) as usize), (&b"icns"[..], mac.len()));
    }

    #[test]
    fn versions_become_numbers() {
        assert_eq!(numbers("1.2-beta"), [1, 2, 0, 0]);
        assert_eq!(numbers("v0.26.1.99999"), [0, 26, 1, u16::MAX]);
        assert_eq!(numbers(""), [0; 4]);
    }
}
