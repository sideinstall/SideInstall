//! Reads a QR code from a camera frame, for the page's scanner
//! (web/src/app/QrScanner.svelte) when the browser has no BarcodeDetector:
//! the pairing helper's QR code holds the link the page connects with.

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
    fn reads_the_helpers_link_either_way_round() {
        let link = "https://sideinstall.github.io/#/devices?pair&helper=192.168.1.10,2001:db8::10&rtc=abcdefgh.abcdefghijklmnopqrstuvwx.0123456789abcdefghijklmnopqrstuvwxyzABCDEFG";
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
}
