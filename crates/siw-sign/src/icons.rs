// Adapted from BariStore (MIT), src/icons.rs (crushed, uncrush) and
// src/sign/bundle.rs (icon)
// https://github.com/barismd/BariStore
//
//! The app's icon, as a PNG any browser shows. Xcode stores the icons in an
//! app as Apple "CgBI" PNGs (see `uncrush`), which only Apple's decoder
//! reads; those are decoded here and written again as a plain RGBA PNG (a
//! small encoder of its own, so the WebAssembly build carries no image
//! library).

use plist::{Dictionary, Value};
use std::io::{Read, Write};

/// Whether PNG bytes are Apple's "CgBI" variant (see `uncrush`).
pub fn crushed(bytes: &[u8]) -> bool {
    bytes.len() > 16 && bytes.starts_with(b"\x89PNG") && &bytes[12..16] == b"CgBI"
}

/// An image: width, height, RGBA pixels (straight alpha).
pub struct Rgba {
    pub width: usize,
    pub height: usize,
    pub pixels: Vec<u8>,
}

/// Apple's "CgBI" PNG, as Xcode stores the icons in an app: a CgBI chunk
/// first, the image data deflated without zlib's wrapper, pixels as BGRA
/// with premultiplied alpha. 8-bit, not interlaced, RGB or RGBA (what Xcode
/// writes).
pub fn uncrush(png: &[u8]) -> Option<Rgba> {
    let (mut at, mut width, mut height, mut channels) = (8, 0usize, 0usize, 0usize);
    let mut deflated = Vec::new();
    while at + 8 <= png.len() {
        let len = u32::from_be_bytes(png[at..at + 4].try_into().ok()?) as usize;
        let body = png.get(at + 8..at + 8 + len)?;
        match &png[at + 4..at + 8] {
            b"IHDR" if len == 13 => {
                width = u32::from_be_bytes(body[0..4].try_into().ok()?) as usize;
                height = u32::from_be_bytes(body[4..8].try_into().ok()?) as usize;
                if body[8] != 8 || body[12] != 0 {
                    return None;
                }
                channels = match body[9] { 6 => 4, 2 => 3, _ => return None };
            }
            b"IDAT" => deflated.extend_from_slice(body),
            b"IEND" => break,
            _ => {}
        }
        at += 12 + len;
    }
    if width == 0 || height == 0 || width > 2048 || height > 2048 {
        return None;
    }
    let stride = width * channels;
    let mut filtered = Vec::new();
    flate2::read::DeflateDecoder::new(&deflated[..]).take(((stride + 1) * height) as u64)
        .read_to_end(&mut filtered).ok()?;
    if filtered.len() != (stride + 1) * height {
        return None;
    }
    let mut pixels = vec![0u8; stride * height];
    for y in 0..height {
        let line = &filtered[y * (stride + 1)..(y + 1) * (stride + 1)];
        let (above, row) = pixels.split_at_mut(y * stride);
        let up = &above[above.len().saturating_sub(stride)..];
        for x in 0..stride {
            let a = if x >= channels { row[x - channels] } else { 0 };
            let (b, c) = if y > 0 { (up[x], if x >= channels { up[x - channels] } else { 0 }) } else { (0, 0) };
            row[x] = line[1 + x].wrapping_add(predict(line[0], a, b, c)?);
        }
    }
    let mut rgba = Vec::with_capacity(width * height * 4);
    for p in pixels.chunks_exact(channels) {
        let alpha = if channels == 4 { p[3] } else { 255 };
        let straight = |v: u8| match alpha {
            0 => 0,
            a => ((u32::from(v) * 255 + u32::from(a) / 2) / u32::from(a)).min(255) as u8,
        };
        rgba.extend_from_slice(&[straight(p[2]), straight(p[1]), straight(p[0]), alpha]);
    }
    Some(Rgba { width, height, pixels: rgba })
}

/// PNG filter prediction (a left, b up, c up-left).
fn predict(filter: u8, a: u8, b: u8, c: u8) -> Option<u8> {
    Some(match filter {
        0 => 0,
        1 => a,
        2 => b,
        3 => ((u16::from(a) + u16::from(b)) / 2) as u8,
        4 => {
            let p = i16::from(a) + i16::from(b) - i16::from(c);
            let (pa, pb, pc) = ((p - i16::from(a)).abs(), (p - i16::from(b)).abs(), (p - i16::from(c)).abs());
            if pa <= pb && pa <= pc { a } else if pb <= pc { b } else { c }
        }
        _ => return None,
    })
}

fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], body: &[u8]) {
    out.extend_from_slice(&(body.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(body);
    let mut crc = crc32fast::Hasher::new();
    crc.update(kind);
    crc.update(body);
    out.extend_from_slice(&crc.finalize().to_be_bytes());
}

/// A plain 8-bit RGBA PNG; each row filtered the way that leaves the
/// smallest sum (the usual heuristic).
pub fn encode_png(img: &Rgba) -> Vec<u8> {
    let stride = img.width * 4;
    let mut filtered = Vec::with_capacity((stride + 1) * img.height);
    let mut candidate = vec![0u8; stride];
    let mut best = vec![0u8; stride];
    for y in 0..img.height {
        let row = &img.pixels[y * stride..(y + 1) * stride];
        let up = (y > 0).then(|| &img.pixels[(y - 1) * stride..y * stride]);
        let mut best_filter = 0;
        let mut best_sum = u64::MAX;
        for filter in 0..5u8 {
            for x in 0..stride {
                let a = if x >= 4 { row[x - 4] } else { 0 };
                let b = up.map_or(0, |u| u[x]);
                let c = if x >= 4 { up.map_or(0, |u| u[x - 4]) } else { 0 };
                candidate[x] = row[x].wrapping_sub(predict(filter, a, b, c).unwrap_or(0));
            }
            let sum = candidate.iter().map(|v| u64::from((*v as i8).unsigned_abs())).sum();
            if sum < best_sum {
                best_sum = sum;
                best_filter = filter;
                best.copy_from_slice(&candidate);
            }
        }
        filtered.push(best_filter);
        filtered.extend_from_slice(&best);
    }
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    z.write_all(&filtered).expect("deflate to memory");
    let idat = z.finish().expect("deflate to memory");
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&(img.width as u32).to_be_bytes());
    ihdr.extend_from_slice(&(img.height as u32).to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
    chunk(&mut out, b"IHDR", &ihdr);
    chunk(&mut out, b"IDAT", &idat);
    chunk(&mut out, b"IEND", &[]);
    out
}

/// An icon file's bytes as a PNG a browser shows: a CgBI one converted, a
/// plain one as it is; None for anything else.
pub fn normal_png(bytes: &[u8]) -> Option<Vec<u8>> {
    if crushed(bytes) {
        return uncrush(bytes).map(|img| encode_png(&img));
    }
    bytes.starts_with(b"\x89PNG\r\n\x1a\n").then(|| bytes.to_vec())
}

/// The names Info.plist gives the app's icons (CFBundleIcons, also ~ipad,
/// CFBundleIconFiles, CFBundleIconFile), without ".png".
pub fn icon_names(info: &Dictionary) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    let mut add = |v: Option<&Value>| match v {
        Some(Value::String(s)) => names.push(s.trim_end_matches(".png").to_string()),
        Some(Value::Array(list)) => names.extend(list.iter().filter_map(Value::as_string)
            .map(|s| s.trim_end_matches(".png").to_string())),
        _ => {}
    };
    for key in ["CFBundleIcons", "CFBundleIcons~ipad"] {
        let primary = info.get(key).and_then(Value::as_dictionary).and_then(|d| d.get("CFBundlePrimaryIcon"))
            .and_then(Value::as_dictionary);
        add(primary.and_then(|p| p.get("CFBundleIconFiles")));
        add(primary.and_then(|p| p.get("CFBundleIconName")));
    }
    add(info.get("CFBundleIconFiles"));
    add(info.get("CFBundleIconFile"));
    names.retain(|n| !n.is_empty());
    names
}

/// Which of the app's PNG files (name directly in the app, uncompressed
/// size) is its icon: the biggest one Info.plist names, else the biggest
/// called AppIcon… or Icon…; at most 2 MB. Apps whose icon is only in
/// Assets.car have none.
pub fn pick_icon<'a>(names: &[String], pngs: &'a [(String, u64)]) -> Option<&'a str> {
    let named = |p: &&(String, u64)| names.iter().any(|base| p.0.starts_with(base.as_str()));
    let guessed = |p: &&(String, u64)| p.0.starts_with("AppIcon") || p.0.starts_with("Icon");
    pngs.iter().filter(named).filter(|p| p.1 <= 2 << 20).max_by_key(|p| p.1)
        .or_else(|| pngs.iter().filter(guessed).filter(|p| p.1 <= 2 << 20).max_by_key(|p| p.1))
        .map(|p| p.0.as_str())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A plain PNG's pixels, read back with a small decoder of the same
    /// shape as `uncrush` (zlib, RGBA, any filter).
    pub fn decode_plain(png: &[u8]) -> Rgba {
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
        let (mut at, mut ihdr, mut zlib) = (8, Vec::new(), Vec::new());
        while at < png.len() {
            let len = u32::from_be_bytes(png[at..at + 4].try_into().unwrap()) as usize;
            let mut crc = crc32fast::Hasher::new();
            crc.update(&png[at + 4..at + 8 + len]);
            assert_eq!(crc.finalize().to_be_bytes(), png[at + 8 + len..at + 12 + len], "chunk CRC");
            match &png[at + 4..at + 8] {
                b"IHDR" => ihdr = png[at + 8..at + 8 + len].to_vec(),
                b"IDAT" => zlib.extend_from_slice(&png[at + 8..at + 8 + len]),
                _ => {}
            }
            at += 12 + len;
        }
        assert_eq!(&ihdr[8..], &[8, 6, 0, 0, 0]);
        let mut raw = Vec::new();
        flate2::read::ZlibDecoder::new(&zlib[..]).read_to_end(&mut raw).unwrap();
        let width = u32::from_be_bytes(ihdr[0..4].try_into().unwrap()) as usize;
        let height = u32::from_be_bytes(ihdr[4..8].try_into().unwrap()) as usize;
        let stride = width * 4;
        let mut pixels = vec![0u8; stride * height];
        for y in 0..height {
            let line = &raw[y * (stride + 1)..(y + 1) * (stride + 1)];
            let (above, row) = pixels.split_at_mut(y * stride);
            let up = &above[above.len().saturating_sub(stride)..];
            for x in 0..stride {
                let a = if x >= 4 { row[x - 4] } else { 0 };
                let (b, c) = if y > 0 { (up[x], if x >= 4 { up[x - 4] } else { 0 }) } else { (0, 0) };
                row[x] = line[1 + x].wrapping_add(predict(line[0], a, b, c).unwrap());
            }
        }
        Rgba { width, height, pixels }
    }

    /// An Xcode-style CgBI PNG of `img`: rows filtered (Sub), BGRA with
    /// premultiplied alpha, deflated without zlib's wrapper, behind a CgBI
    /// chunk.
    pub fn crush(img: &Rgba) -> Vec<u8> {
        let stride = img.width * 4;
        let mut rows = Vec::new();
        for y in 0..img.height {
            let src = &img.pixels[y * stride..(y + 1) * stride];
            let mut bgra = Vec::with_capacity(stride);
            for p in src.as_chunks::<4>().0 {
                let pm = |v: u8| ((u32::from(v) * u32::from(p[3]) + 127) / 255) as u8;
                bgra.extend_from_slice(&[pm(p[2]), pm(p[1]), pm(p[0]), p[3]]);
            }
            rows.push(1);
            for x in 0..stride {
                rows.push(bgra[x].wrapping_sub(if x >= 4 { bgra[x - 4] } else { 0 }));
            }
        }
        let mut raw = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
        raw.write_all(&rows).unwrap();
        let raw = raw.finish().unwrap();
        let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
        chunk(&mut out, b"CgBI", &[0x50, 0, 0x20, 2]);
        let mut ihdr = Vec::new();
        ihdr.extend_from_slice(&(img.width as u32).to_be_bytes());
        ihdr.extend_from_slice(&(img.height as u32).to_be_bytes());
        ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
        chunk(&mut out, b"IHDR", &ihdr);
        chunk(&mut out, b"IDAT", &raw);
        chunk(&mut out, b"IEND", &[]);
        out
    }

    pub fn pattern(w: usize, h: usize) -> Rgba {
        let mut pixels = Vec::new();
        for y in 0..h {
            for x in 0..w {
                pixels.extend_from_slice(&[(x * 7 % 256) as u8, (y * 3 % 256) as u8, ((x ^ y) % 256) as u8, 255]);
            }
        }
        Rgba { width: w, height: h, pixels }
    }

    #[test]
    fn apple_crushed_icons_become_plain_pngs() {
        let img = pattern(180, 180);
        let crushed_png = crush(&img);
        assert!(crushed(&crushed_png));
        let back = uncrush(&crushed_png).unwrap();
        assert_eq!((back.width, back.height), (180, 180));
        assert_eq!(back.pixels, img.pixels);
        let png = normal_png(&crushed_png).unwrap();
        assert!(!crushed(&png));
        assert_eq!(decode_plain(&png).pixels, img.pixels);
        // Premultiplied alpha comes back straight (within rounding).
        let half = Rgba { width: 4, height: 1, pixels: [100u8, 50, 200, 128].repeat(4) };
        let back = uncrush(&crush(&half)).unwrap();
        for (a, b) in back.pixels.iter().zip(&half.pixels) {
            assert!(a.abs_diff(*b) <= 2, "{a} vs {b}");
        }
        // A plain PNG stays as it is; anything else is no icon.
        assert_eq!(normal_png(&png).unwrap(), png);
        assert!(normal_png(b"GIF89a").is_none());
    }

    /// macOS's own decoder reads what `encode_png` writes, where there is one.
    #[test]
    fn sips_reads_our_png() {
        let dir = crate::testutil::scratch("png");
        let path = dir.join("icon.png");
        std::fs::write(&path, encode_png(&pattern(60, 40))).unwrap();
        let Ok(out) = std::process::Command::new("sips").args(["-g", "pixelWidth", "-g", "pixelHeight"]).arg(&path).output()
            else { return eprintln!("sips not available: skipped") };
        let text = String::from_utf8_lossy(&out.stdout);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(text.contains("pixelWidth: 60") && text.contains("pixelHeight: 40"), "{text}");
    }

    #[test]
    fn icons_are_picked_by_name_then_guessed() {
        let mut info = Dictionary::new();
        let mut primary = Dictionary::new();
        primary.insert("CFBundleIconFiles".into(), Value::Array(vec![Value::String("AppIcon60x60".into())]));
        let mut icons = Dictionary::new();
        icons.insert("CFBundlePrimaryIcon".into(), Value::Dictionary(primary));
        info.insert("CFBundleIcons".into(), Value::Dictionary(icons));
        let names = icon_names(&info);
        let pngs = vec![("AppIcon60x60@2x.png".to_string(), 9000), ("AppIcon60x60@3x.png".to_string(), 15000),
                        ("Other.png".to_string(), 90000), ("AppIcon76x76@2x~ipad.png".to_string(), 20000)];
        assert_eq!(pick_icon(&names, &pngs), Some("AppIcon60x60@3x.png"));
        assert_eq!(pick_icon(&[], &pngs), Some("AppIcon76x76@2x~ipad.png"));
        assert_eq!(pick_icon(&[], &pngs[2..3]), None);
    }
}
