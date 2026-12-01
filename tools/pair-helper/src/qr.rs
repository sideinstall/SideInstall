//! A QR code for the terminal, so the iPhone's camera can open the page
//! with the helper's addresses filled in (IPv6 ones are long to type).

use qrcodegen::{QrCode, QrCodeEcc};

/// `text` as a QR code drawn with half blocks, two rows of modules per line.
/// With `color`, dark-on-white is set explicitly, so it reads the same on
/// dark and light terminals.
pub fn render(text: &str, color: bool) -> Option<String> {
    let qr = QrCode::encode_text(text, QrCodeEcc::Low).ok()?;
    let quiet = 2;
    let size = qr.size();
    let mut out = String::new();
    let mut y = -quiet;
    while y < size + quiet {
        if color {
            out.push_str("\x1b[30;107m");
        }
        for x in -quiet..size + quiet {
            // get_module is false (light) outside the symbol.
            out.push(match (qr.get_module(x, y), qr.get_module(x, y + 1)) {
                (true, true) => '█',
                (true, false) => '▀',
                (false, true) => '▄',
                (false, false) => ' ',
            });
        }
        if color {
            out.push_str("\x1b[0m");
        }
        out.push('\n');
        y += 2;
    }
    Some(out)
}

/// The page's address for this helper: the Devices page with pairing open
/// and the addresses to try ("helper=a,b,c"; the port only when it isn't
/// 50891, with IPv6 in brackets then), and what the page needs to connect
/// over WebRTC ("rtc=…", see `rtc::Offer`).
pub fn page_link(site: &str, addrs: &[std::net::IpAddr], port: u16, rtc: Option<&str>) -> String {
    let list: Vec<String> = addrs
        .iter()
        .map(|a| match (a, port) {
            (_, 50891) => a.to_string(),
            (std::net::IpAddr::V6(v6), _) => format!("%5B{v6}%5D:{port}"),
            (std::net::IpAddr::V4(v4), _) => format!("{v4}:{port}"),
        })
        .collect();
    let base = site.trim_end_matches('/');
    let rtc = rtc.map(|r| format!("&rtc={r}")).unwrap_or_default();
    format!("{base}/#/devices?pair&helper={}{rtc}", list.join(","))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_to_the_pairing_page() {
        let addrs = [
            "192.168.1.10".parse().unwrap(),
            "2001:db8::10".parse().unwrap(),
        ];
        assert_eq!(
            page_link("https://sideinstall.github.io/", &addrs, 50891, None),
            "https://sideinstall.github.io/#/devices?pair&helper=192.168.1.10,2001:db8::10"
        );
        assert_eq!(
            page_link("http://localhost:5173", &addrs, 50892, Some("u.p.f")),
            "http://localhost:5173/#/devices?pair&helper=192.168.1.10:50892,%5B2001:db8::10%5D:50892&rtc=u.p.f"
        );
    }

    #[test]
    fn draws_a_square_code() {
        let text = render("https://example.com/", false).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        let width = lines[0].chars().count();
        // Version 2 for this length: 25 modules plus 2 quiet on each side.
        assert_eq!(width, 29);
        assert_eq!(lines.len(), 29usize.div_ceil(2));
        assert!(lines.iter().all(|l| l.chars().count() == width));
    }

    #[test]
    fn draws_every_module_where_it_belongs() {
        let text = "https://sideinstall.github.io/#/devices?pair&helper=192.168.1.10,2001:db8::10";
        let qr = QrCode::encode_text(text, QrCodeEcc::Low).unwrap();
        let drawn = render(text, false).unwrap();
        for (row, line) in drawn.lines().enumerate() {
            for (col, ch) in line.chars().enumerate() {
                let (x, y) = (col as i32 - 2, row as i32 * 2 - 2);
                let (top, bottom) = match ch {
                    '█' => (true, true),
                    '▀' => (true, false),
                    '▄' => (false, true),
                    _ => (false, false),
                };
                assert_eq!(top, qr.get_module(x, y), "({x}, {y})");
                assert_eq!(bottom, qr.get_module(x, y + 1), "({x}, {})", y + 1);
            }
        }
    }
}
