//! ICE-lite: answers the page's STUN connectivity checks (RFC 8445 §2.5).
//!
//! The helper never sends checks of its own, so it needs nothing from the
//! page's answer: a check carries `USERNAME = <our ufrag>:<page's ufrag>` and
//! is signed with our password, and so is our response.

use std::net::SocketAddr;

use hmac::{Hmac, Mac};
use sha1::Sha1;

use super::util::crc32;

const MAGIC: [u8; 4] = [0x21, 0x12, 0xA4, 0x42];
const BINDING_REQUEST: u16 = 0x0001;
const BINDING_SUCCESS: u16 = 0x0101;
const USERNAME: u16 = 0x0006;
const MESSAGE_INTEGRITY: u16 = 0x0008;
const XOR_MAPPED_ADDRESS: u16 = 0x0020;
const USE_CANDIDATE: u16 = 0x0025;
const FINGERPRINT: u16 = 0x8028;
const FINGERPRINT_XOR: u32 = 0x5354_554e;

/// RFC 7983: STUN starts with 0–3; DTLS with 20–63.
pub fn is_stun(p: &[u8]) -> bool {
    p.len() >= 20 && p[0] < 4 && p[4..8] == MAGIC
}

/// A check that passed.
pub struct Check {
    /// The page's ufrag: which page this is, whichever address it uses.
    pub remote_ufrag: String,
    /// The page picked this pair (USE-CANDIDATE).
    pub nominated: bool,
    pub response: Vec<u8>,
}

fn hmac_sha1(key: &[u8], data: &[u8]) -> Hmac<Sha1> {
    let mut mac = Hmac::<Sha1>::new_from_slice(key).expect("HMAC takes any key");
    mac.update(data);
    mac
}

/// Checks a binding request against our credentials and builds the answer.
/// Anything else (wrong ufrag, bad signature, not a request) gets `None`.
pub fn answer(p: &[u8], ufrag: &str, pwd: &str, from: SocketAddr) -> Option<Check> {
    if !is_stun(p) || u16::from_be_bytes([p[0], p[1]]) != BINDING_REQUEST {
        return None;
    }
    let len = u16::from_be_bytes([p[2], p[3]]) as usize;
    if !len.is_multiple_of(4) || 20 + len > p.len() {
        return None;
    }
    let p = &p[..20 + len];
    let (mut username, mut integrity, mut nominated) = (None, None, false);
    let mut pos = 20;
    while pos + 4 <= p.len() {
        let kind = u16::from_be_bytes([p[pos], p[pos + 1]]);
        let alen = u16::from_be_bytes([p[pos + 2], p[pos + 3]]) as usize;
        let value = p.get(pos + 4..pos + 4 + alen)?;
        match kind {
            USERNAME => username = std::str::from_utf8(value).ok(),
            USE_CANDIDATE => nominated = true,
            MESSAGE_INTEGRITY => {
                // Everything after it (FINGERPRINT) isn't covered: stop here.
                integrity = Some((pos, value));
                break;
            }
            _ => {}
        }
        pos += 4 + alen.div_ceil(4) * 4;
    }
    let (ours, theirs) = username?.split_once(':')?;
    let (at, mac) = integrity?;
    if ours != ufrag || theirs.is_empty() || mac.len() != 20 {
        return None;
    }
    // The signature covers the message up to it, with the length counting it.
    let mut signed = p[..at].to_vec();
    signed[2..4].copy_from_slice(&((at - 20 + 24) as u16).to_be_bytes());
    hmac_sha1(pwd.as_bytes(), &signed).verify_slice(mac).ok()?;

    Some(Check {
        remote_ufrag: theirs.to_string(),
        nominated,
        response: success(&p[8..20], from, pwd),
    })
}

fn attribute(out: &mut Vec<u8>, kind: u16, value: &[u8]) {
    out.extend_from_slice(&kind.to_be_bytes());
    out.extend_from_slice(&(value.len() as u16).to_be_bytes());
    out.extend_from_slice(value);
    out.resize(out.len().div_ceil(4) * 4, 0);
}

fn set_length(m: &mut [u8], extra: usize) {
    let len = (m.len() - 20 + extra) as u16;
    m[2..4].copy_from_slice(&len.to_be_bytes());
}

/// A binding success response telling the page the address we saw.
fn success(transaction: &[u8], from: SocketAddr, pwd: &str) -> Vec<u8> {
    let mut m = Vec::with_capacity(80);
    m.extend_from_slice(&BINDING_SUCCESS.to_be_bytes());
    m.extend_from_slice(&[0, 0]);
    m.extend_from_slice(&MAGIC);
    m.extend_from_slice(transaction);

    let mut xored = vec![0];
    let port = from.port() ^ u16::from_be_bytes([MAGIC[0], MAGIC[1]]);
    let key: Vec<u8> = MAGIC.iter().chain(transaction).copied().collect();
    match from {
        SocketAddr::V4(a) => {
            xored.push(1);
            xored.extend_from_slice(&port.to_be_bytes());
            xored.extend(a.ip().octets().iter().zip(&key).map(|(b, k)| b ^ k));
        }
        SocketAddr::V6(a) => {
            xored.push(2);
            xored.extend_from_slice(&port.to_be_bytes());
            xored.extend(a.ip().octets().iter().zip(&key).map(|(b, k)| b ^ k));
        }
    }
    attribute(&mut m, XOR_MAPPED_ADDRESS, &xored);

    set_length(&mut m, 24);
    let mac = hmac_sha1(pwd.as_bytes(), &m).finalize().into_bytes();
    attribute(&mut m, MESSAGE_INTEGRITY, &mac);

    set_length(&mut m, 8);
    let crc = crc32(&m) ^ FINGERPRINT_XOR;
    attribute(&mut m, FINGERPRINT, &crc.to_be_bytes());
    m
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A binding request as a browser sends it.
    pub fn request(username: &str, pwd: &str, nominate: bool) -> Vec<u8> {
        let mut m = Vec::new();
        m.extend_from_slice(&BINDING_REQUEST.to_be_bytes());
        m.extend_from_slice(&[0, 0]);
        m.extend_from_slice(&MAGIC);
        m.extend_from_slice(b"transaction1");
        attribute(&mut m, USERNAME, username.as_bytes());
        attribute(&mut m, 0x0024, &[0x6e, 0, 0x1e, 0xff]); // PRIORITY
        attribute(&mut m, 0x802A, &[1; 8]); // ICE-CONTROLLING
        if nominate {
            attribute(&mut m, USE_CANDIDATE, &[]);
        }
        set_length(&mut m, 24);
        let mac = hmac_sha1(pwd.as_bytes(), &m).finalize().into_bytes();
        attribute(&mut m, MESSAGE_INTEGRITY, &mac);
        set_length(&mut m, 8);
        let crc = crc32(&m) ^ FINGERPRINT_XOR;
        attribute(&mut m, FINGERPRINT, &crc.to_be_bytes());
        m
    }

    #[test]
    fn answers_checks_signed_with_our_password() {
        let from: SocketAddr = "192.0.2.7:61000".parse().unwrap();
        let check = answer(
            &request("helper:page", "secret", true),
            "helper",
            "secret",
            from,
        )
        .expect("a valid check");
        assert_eq!(check.remote_ufrag, "page");
        assert!(check.nominated);
        let r = &check.response;
        assert_eq!(&r[0..2], &BINDING_SUCCESS.to_be_bytes());
        assert_eq!(&r[8..20], b"transaction1");
        assert_eq!(u16::from_be_bytes([r[2], r[3]]) as usize, r.len() - 20);
        // XOR-MAPPED-ADDRESS decodes back to where the check came from.
        assert_eq!(&r[20..22], &XOR_MAPPED_ADDRESS.to_be_bytes());
        let port = u16::from_be_bytes([r[26], r[27]]) ^ 0x2112;
        let ip: Vec<u8> = r[28..32].iter().zip(MAGIC).map(|(b, k)| b ^ k).collect();
        assert_eq!(port, 61000);
        assert_eq!(ip, [192, 0, 2, 7]);
        // The fingerprint checks out.
        let n = r.len();
        let crc = u32::from_be_bytes([r[n - 4], r[n - 3], r[n - 2], r[n - 1]]);
        let mut covered = r[..n - 8].to_vec();
        covered[2..4].copy_from_slice(&((n - 20) as u16).to_be_bytes());
        assert_eq!(crc, crc32(&covered) ^ FINGERPRINT_XOR);
    }

    #[test]
    fn answers_over_ipv6() {
        let from: SocketAddr = "[2001:db8::7]:61000".parse().unwrap();
        let check = answer(
            &request("helper:page", "secret", false),
            "helper",
            "secret",
            from,
        )
        .expect("a valid check");
        assert!(!check.nominated);
        assert_eq!(check.response[25], 2);
    }

    #[test]
    fn ignores_checks_for_others() {
        let from: SocketAddr = "192.0.2.7:61000".parse().unwrap();
        assert!(
            answer(
                &request("other:page", "secret", false),
                "helper",
                "secret",
                from
            )
            .is_none()
        );
        assert!(
            answer(
                &request("helper:page", "guess", false),
                "helper",
                "secret",
                from
            )
            .is_none()
        );
        let mut tampered = request("helper:page", "secret", false);
        tampered[44] ^= 1;
        assert!(answer(&tampered, "helper", "secret", from).is_none());
        assert!(
            answer(
                b"not stun at all, just some bytes",
                "helper",
                "secret",
                from
            )
            .is_none()
        );
    }
}
