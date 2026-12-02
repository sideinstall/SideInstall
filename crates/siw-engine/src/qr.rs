//! QR codes: reads one from a camera frame, for the page's scanner
//! (web/src/app/QrScanner.svelte) when the browser has no BarcodeDetector
//! (a relay's QR code holds the link the page connects with); and makes one
//! as SVG, for text the page shows for another device to scan (a WebRTC
//! answer for a relay behind a firewall).

use wasm_bindgen::prelude::*;

/// The text of a QR code in a greyscale frame (`luma`: one byte per pixel,
/// row by row), or none. Tries the picture as it is, then inverted: a
/// terminal with a dark background prints light modules on dark.
#[wasm_bindgen(js_name = decodeQr)]
pub fn decode_qr(width: u32, height: u32, luma: &[u8]) -> Option<String> {
    let (w, h) = (width as usize, height as usize);
    if w == 0 || h == 0 || luma.len() < w * h {
        return None;
    }
    for invert in [false, true] {
        let mut image = rqrr::PreparedImage::prepare_from_greyscale(w, h, |x, y| {
            let v = luma[y * w + x];
            if invert { 255 - v } else { v }
        });
        for grid in image.detect_grids() {
            if let Ok((_, text)) = grid.decode() {
                return Some(text);
            }
        }
    }
    None
}

/// `text` as an SVG QR code (medium error correction, a 4-module quiet
/// zone): one path of unit squares in a viewBox the size of the code. None
/// when it doesn't fit in a QR code.
#[wasm_bindgen(js_name = encodeQr)]
pub fn encode_qr(text: &str) -> Option<String> {
    let qr = qrcodegen::QrCode::encode_text(text, qrcodegen::QrCodeEcc::Medium).ok()?;
    let border = 4;
    let size = qr.size() + border * 2;
    let mut path = String::new();
    for y in 0..qr.size() {
        for x in 0..qr.size() {
            if qr.get_module(x, y) {
                path.push_str(&format!("M{},{}h1v1h-1z", x + border, y + border));
            }
        }
    }
    Some(format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {size} {size}\" shape-rendering=\"crispEdges\">\
         <rect width=\"100%\" height=\"100%\" fill=\"#fff\"/><path d=\"{path}\" fill=\"#000\"/></svg>"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use qrcodegen::{QrCode, QrCodeEcc};

    /// A QR code as a camera might see it: `scale` pixels a module, a quiet
    /// zone, dark on light (or light on dark).
    fn picture(text: &str, scale: usize, inverted: bool) -> (usize, Vec<u8>) {
        let qr = QrCode::encode_text(text, QrCodeEcc::Low).unwrap();
        let side = (qr.size() as usize + 8) * scale;
        let mut luma = vec![0u8; side * side];
        for y in 0..side {
            for x in 0..side {
                let (mx, my) = ((x / scale) as i32 - 4, (y / scale) as i32 - 4);
                let dark = qr.get_module(mx, my);
                luma[y * side + x] = if dark != inverted { 20 } else { 235 };
            }
        }
        (side, luma)
    }

    #[test]
    fn reads_a_relays_link_either_way_round() {
        let link = "https://sideinstall.github.io/#/devices?pair&relay=192.0.2.10:50891,[2001:db8::10]:50891&rtc=abcdefgh.abcdefghijklmnopqrstuvwx.0123456789abcdefghijklmnopqrstuvwxyzABCDEFG";
        for inverted in [false, true] {
            let (side, luma) = picture(link, 4, inverted);
            assert_eq!(decode_qr(side as u32, side as u32, &luma).as_deref(), Some(link), "inverted: {inverted}");
        }
    }

    #[test]
    fn finds_nothing_in_noise_or_a_short_buffer() {
        let noise: Vec<u8> = (0..200 * 200).map(|i| ((i * 7919) % 251) as u8).collect();
        assert_eq!(decode_qr(200, 200, &noise), None);
        assert_eq!(decode_qr(200, 200, &noise[..100]), None);
        assert_eq!(decode_qr(0, 0, &[]), None);
    }

    #[test]
    fn makes_an_svg_it_can_read_back() {
        let text = "siw-answer:1.abcd.0123456789abcdefghijklmn.AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8.192.0.2.20:54321";
        let svg = encode_qr(text).unwrap();
        assert!(svg.starts_with("<svg") && svg.contains("viewBox=\"0 0 ") && svg.contains("<path d=\"M"));
        // The same modules, drawn as a camera picture, decode to the text.
        let (side, luma) = picture(text, 4, false);
        assert_eq!(decode_qr(side as u32, side as u32, &luma).as_deref(), Some(text));
        assert!(encode_qr(&"x".repeat(8000)).is_none());
    }
}
