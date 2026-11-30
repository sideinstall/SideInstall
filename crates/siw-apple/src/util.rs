// Parts adapted from BariStore (MIT), src/apple/gsa.rs (bare_plist) and src/pairing/record.rs (plist_xml)

//! Small helpers: encodings, PBKDF2, plist and JSON conversions.

use base64::{Engine, engine::general_purpose::STANDARD as B64};
use hmac::{Hmac, Mac};
use plist::{Dictionary, Value};
use sha2::Sha256;

pub(crate) fn b64(data: &[u8]) -> String {
    B64.encode(data)
}

pub(crate) fn unb64(text: &str) -> Option<Vec<u8>> {
    B64.decode(text.trim()).ok()
}

pub(crate) fn hex(data: &[u8]) -> String {
    data.iter().map(|b| format!("{b:02x}")).collect()
}

pub(crate) fn random<const N: usize>() -> [u8; N] {
    let mut out = [0u8; N];
    siw_http::random_bytes(&mut out);
    out
}

/// A UUID string (8-4-4-4-12, upper case) of 16 bytes.
pub(crate) fn uuid_of(bytes: &[u8; 16]) -> String {
    let h = hex(bytes).to_uppercase();
    format!("{}-{}-{}-{}-{}", &h[..8], &h[8..12], &h[12..16], &h[16..20], &h[20..])
}

/// A random (version 4) UUID, upper case, as Xcode sends them.
pub(crate) fn uuid_v4() -> String {
    let mut b: [u8; 16] = random();
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    uuid_of(&b)
}

pub(crate) fn hmac_sha256(key: &[u8], parts: &[&[u8]]) -> Vec<u8> {
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(key).expect("HMAC takes any key");
    for p in parts {
        mac.update(p);
    }
    mac.finalize().into_bytes().to_vec()
}

/// PBKDF2-HMAC-SHA256 (RFC 8018).
pub(crate) fn pbkdf2_sha256(password: &[u8], salt: &[u8], iterations: u32, out: &mut [u8]) {
    let keyed = <Hmac<Sha256> as Mac>::new_from_slice(password).expect("HMAC takes any key");
    for (i, block) in out.chunks_mut(32).enumerate() {
        let mut mac = keyed.clone();
        mac.update(salt);
        mac.update(&(i as u32 + 1).to_be_bytes());
        let mut u = mac.finalize().into_bytes();
        let mut t = u;
        for _ in 1..iterations {
            let mut mac = keyed.clone();
            mac.update(&u);
            u = mac.finalize().into_bytes();
            t.iter_mut().zip(u.iter()).for_each(|(a, b)| *a ^= b);
        }
        block.copy_from_slice(&t[..block.len()]);
    }
}

pub(crate) fn plist_xml(d: &Dictionary) -> Vec<u8> {
    let mut out = Vec::new();
    plist::to_writer_xml(&mut out, &Value::Dictionary(d.clone())).expect("plist to memory");
    out
}

/// A plist dictionary, also when Apple sends a bare `<dict>` without the
/// `<plist>` root.
pub(crate) fn bare_plist(data: &[u8]) -> Option<Dictionary> {
    let trimmed = std::str::from_utf8(data).ok()?.trim();
    if trimmed.starts_with("<dict") {
        plist::from_bytes(format!("<plist version=\"1.0\">{trimmed}</plist>").as_bytes()).ok()
    } else {
        plist::from_bytes(data).ok()
    }
}

pub(crate) fn dict(pairs: Vec<(&str, Value)>) -> Dictionary {
    let mut d = Dictionary::new();
    for (k, v) in pairs {
        d.insert(k.into(), v);
    }
    d
}

pub(crate) fn s(d: &Dictionary, k: &str) -> String {
    d.get(k).and_then(Value::as_string).unwrap_or("").to_string()
}

pub(crate) fn list<'d>(d: &'d Dictionary, k: &str) -> Vec<&'d Dictionary> {
    d.get(k).and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_dictionary).collect()).unwrap_or_default()
}

/// A plist date (or a date string) as RFC 3339 ("2026-12-07T10:00:00Z").
pub(crate) fn date(d: &Dictionary, k: &str) -> Option<String> {
    match d.get(k)? {
        Value::Date(t) => Some(t.to_xml_format()),
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        _ => None,
    }
}

pub(crate) fn plist_to_json(v: &Value) -> serde_json::Value {
    use serde_json::Value as J;
    match v {
        Value::Boolean(b) => J::Bool(*b),
        Value::String(s) => J::String(s.clone()),
        Value::Integer(i) => i
            .as_signed()
            .map(J::from)
            .or_else(|| i.as_unsigned().map(J::from))
            .unwrap_or(J::Null),
        Value::Real(r) => serde_json::Number::from_f64(*r).map(J::Number).unwrap_or(J::Null),
        Value::Data(d) => J::String(b64(d)),
        Value::Date(t) => J::String(t.to_xml_format()),
        Value::Array(a) => J::Array(a.iter().map(plist_to_json).collect()),
        Value::Dictionary(d) => J::Object(d.iter().map(|(k, v)| (k.clone(), plist_to_json(v))).collect()),
        _ => J::Null,
    }
}

pub(crate) fn json_to_plist(v: &serde_json::Value) -> Option<Value> {
    use serde_json::Value as J;
    Some(match v {
        J::Null => return None,
        J::Bool(b) => Value::Boolean(*b),
        J::String(s) => Value::String(s.clone()),
        J::Number(n) => match (n.as_i64(), n.as_u64()) {
            (Some(i), _) => Value::Integer(i.into()),
            (_, Some(u)) => Value::Integer(u.into()),
            _ => Value::Real(n.as_f64()?),
        },
        J::Array(a) => Value::Array(a.iter().filter_map(json_to_plist).collect()),
        J::Object(o) => Value::Dictionary(o.iter().filter_map(|(k, v)| Some((k.clone(), json_to_plist(v)?))).collect()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pbkdf2_known_answers() {
        // RFC 7914 §11 (PBKDF2-HMAC-SHA256), checked against Python's hashlib.
        let mut out = [0u8; 64];
        pbkdf2_sha256(b"passwd", b"salt", 1, &mut out);
        assert_eq!(
            hex(&out),
            "55ac046e56e3089fec1691c22544b605f94185216dde0465e68b9d57c20dacbc\
             49ca9cccf179b645991664b39d77ef317c71b845b1e30bd509112041d3a19783"
        );
        let mut out = [0u8; 32];
        pbkdf2_sha256(b"Password", b"NaCl", 4096, &mut out);
        assert_eq!(hex(&out), PBKDF2_4096);
    }

    /// hashlib.pbkdf2_hmac("sha256", b"Password", b"NaCl", 4096).hex()
    const PBKDF2_4096: &str = "438b6f1df76520b1c9989ddf976545b40f1ab4d9da723a81aa5083108b0da61f";

    #[test]
    fn uuids() {
        let u = uuid_v4();
        assert_eq!(u.len(), 36);
        assert_eq!(&u[14..15], "4");
        assert_eq!(uuid_of(&[0xab; 16]), "ABABABAB-ABAB-ABAB-ABAB-ABABABABABAB");
    }

    #[test]
    fn bare_dicts_and_conversions() {
        let d = bare_plist(b"  <dict><key>adsid</key><string>000123</string></dict>\n").unwrap();
        assert_eq!(s(&d, "adsid"), "000123");
        let json = serde_json::json!({"APG3427HIY": true, "n": 3, "list": ["a"], "skip": null});
        let p = json_to_plist(&json).unwrap();
        let back = plist_to_json(&p);
        assert_eq!(back, serde_json::json!({"APG3427HIY": true, "n": 3, "list": ["a"]}));
    }
}
