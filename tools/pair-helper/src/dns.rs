//! The pairable host's mDNS announcement: read the one the page sends, and
//! write our own with this machine's addresses.
//!
//! The page builds a complete response (PTR, SRV, TXT, an A or AAAA record:
//! crates/siw-engine/src/mdns.rs) with the address it typed. The helper
//! knows better which addresses the iPhone can reach, so it keeps the
//! service instance, the SRV target's name and the TXT records, and writes
//! the address records itself (every chosen interface's IPv4 and IPv6) with
//! the port it really listens on. Like the Swift helper, but without
//! Bonjour.

use std::net::IpAddr;

/// The only service this helper announces: what Settings › Developer Mode
/// browses for. Anything else in the page's packet is refused, so the
/// helper can't be used to announce other services on the LAN.
pub const SERVICE: &str = "_remotepairing-pairable-host._tcp.local";

const A: u16 = 1;
const PTR: u16 = 12;
const TXT: u16 = 16;
const AAAA: u16 = 28;
const SRV: u16 = 33;

/// What the helper takes from the page's announcement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Service {
    /// "<identifier>._remotepairing-pairable-host._tcp.local"
    pub instance: String,
    /// The SRV target, "siw-….local".
    pub host: String,
    /// TXT record data as sent (length-prefixed strings).
    pub txt: Vec<u8>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct ParseError(pub String);

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "announcement: {}", self.0)
    }
}

fn err<T>(m: impl Into<String>) -> Result<T, ParseError> {
    Err(ParseError(m.into()))
}

/// Reads a (possibly compressed) DNS name at `pos`; returns it and the
/// position after it in the record.
fn read_name(p: &[u8], mut pos: usize) -> Result<(String, usize), ParseError> {
    let mut labels = Vec::new();
    let mut end = None;
    for _ in 0..64 {
        let Some(&len) = p.get(pos) else {
            return err("name runs past the end");
        };
        match len {
            0 => {
                return Ok((labels.join("."), end.unwrap_or(pos + 1)));
            }
            l if l & 0xc0 == 0xc0 => {
                let Some(&low) = p.get(pos + 1) else {
                    return err("bad name pointer");
                };
                end.get_or_insert(pos + 2);
                pos = (((l & 0x3f) as usize) << 8) | low as usize;
            }
            l if l < 64 => {
                let l = l as usize;
                let Some(label) = p.get(pos + 1..pos + 1 + l) else {
                    return err("label runs past the end");
                };
                labels.push(String::from_utf8_lossy(label).into_owned());
                pos += 1 + l;
            }
            _ => return err("bad label length"),
        }
    }
    err("name too long")
}

/// Takes the service out of the page's announcement. It must announce the
/// pairable-host service and nothing else.
pub fn parse_announcement(p: &[u8]) -> Result<Service, ParseError> {
    if p.len() < 12 {
        return err("too short");
    }
    let count = |i: usize| u16::from_be_bytes([p[i], p[i + 1]]) as usize;
    if count(4) != 0 {
        return err("has questions");
    }
    let records = count(6) + count(8) + count(10);
    let mut pos = 12;
    let (mut instance, mut host, mut txt) = (None, None, None);
    for _ in 0..records {
        let (owner, next) = read_name(p, pos)?;
        let Some(head) = p.get(next..next + 10) else {
            return err("record runs past the end");
        };
        let kind = u16::from_be_bytes([head[0], head[1]]);
        let len = u16::from_be_bytes([head[8], head[9]]) as usize;
        let start = next + 10;
        let Some(rdata) = p.get(start..start + len) else {
            return err("record data runs past the end");
        };
        let owner_l = owner.to_ascii_lowercase();
        match kind {
            PTR => {
                if owner_l != SERVICE {
                    return err(format!("announces {owner}, not {SERVICE}"));
                }
                let (target, _) = read_name(p, start)?;
                instance = Some(target);
            }
            SRV => {
                if !owner_l.ends_with(&format!(".{SERVICE}")) {
                    return err(format!("SRV for {owner}"));
                }
                if rdata.len() < 7 {
                    return err("SRV too short");
                }
                let (target, _) = read_name(p, start + 6)?;
                host = Some(target);
            }
            TXT => {
                if !owner_l.ends_with(&format!(".{SERVICE}")) {
                    return err(format!("TXT for {owner}"));
                }
                txt = Some(rdata.to_vec());
            }
            A | AAAA => {}
            other => return err(format!("unexpected record type {other}")),
        }
        pos = start + len;
    }
    match (instance, host, txt) {
        (Some(instance), Some(host), Some(txt)) => Ok(Service {
            instance,
            host,
            txt,
        }),
        _ => err("missing PTR, SRV or TXT"),
    }
}

fn name(n: &str) -> Vec<u8> {
    let mut out = Vec::new();
    for label in n.trim_end_matches('.').split('.') {
        let bytes = &label.as_bytes()[..label.len().min(63)];
        out.push(bytes.len() as u8);
        out.extend_from_slice(bytes);
    }
    out.push(0);
    out
}

fn record(owner: &str, kind: u16, rdata: &[u8], ttl: u32, flush: bool) -> Vec<u8> {
    let mut out = name(owner);
    out.extend_from_slice(&kind.to_be_bytes());
    // Class IN, with the cache-flush bit on records only this host answers.
    out.extend_from_slice(&(if flush { 0x8001u16 } else { 1u16 }).to_be_bytes());
    out.extend_from_slice(&ttl.to_be_bytes());
    out.extend_from_slice(&(rdata.len() as u16).to_be_bytes());
    out.extend_from_slice(rdata);
    out
}

/// Our announcement of `service`: PTR, SRV (pointing at `port`), TXT, and
/// one A or AAAA record per address. TTL 0 makes the goodbye.
pub fn announcement(service: &Service, addresses: &[IpAddr], port: u16, ttl: u32) -> Vec<u8> {
    let mut srv = vec![0, 0, 0, 0];
    srv.extend_from_slice(&port.to_be_bytes());
    srv.extend(name(&service.host));
    let mut records = vec![
        record(SERVICE, PTR, &name(&service.instance), ttl, false),
        record(&service.instance, SRV, &srv, ttl, true),
        record(&service.instance, TXT, &service.txt, ttl, true),
    ];
    for a in addresses {
        records.push(match a {
            IpAddr::V4(v4) => record(&service.host, A, &v4.octets(), ttl, true),
            IpAddr::V6(v6) => record(&service.host, AAAA, &v6.octets(), ttl, true),
        });
    }
    // ID 0; flags: response, authoritative; no questions.
    let mut out = vec![0, 0, 0x84, 0, 0, 0];
    out.extend_from_slice(&(records.len() as u16).to_be_bytes());
    out.extend_from_slice(&[0, 0, 0, 0]);
    for r in records {
        out.extend(r);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const INSTANCE: &str =
        "0D7E8C8B-1C55-4D35-A1AF-5A1B5D1E7E21._remotepairing-pairable-host._tcp.local";

    fn page_packet() -> Vec<u8> {
        // What the page sends (the engine's layout): one A record with the typed address.
        let service = Service {
            instance: INSTANCE.into(),
            host: "siw-0123456789abcdef.local".into(),
            txt: b"\x14name=Sideinstall Web\x07flags=1".to_vec(),
        };
        announcement(&service, &["192.168.1.10".parse().unwrap()], 50890, 4500)
    }

    #[test]
    fn reads_the_page_announcement() {
        let s = parse_announcement(&page_packet()).unwrap();
        assert_eq!(s.instance, INSTANCE);
        assert_eq!(s.host, "siw-0123456789abcdef.local");
        assert_eq!(s.txt, b"\x14name=Sideinstall Web\x07flags=1");
    }

    #[test]
    fn writes_every_address_and_the_real_port() {
        let s = parse_announcement(&page_packet()).unwrap();
        let addrs: Vec<IpAddr> = vec![
            "192.168.1.10".parse().unwrap(),
            "2001:db8::10".parse().unwrap(),
        ];
        let p = announcement(&s, &addrs, 51234, 4500);
        assert_eq!(&p[6..8], &5u16.to_be_bytes(), "PTR, SRV, TXT, A, AAAA");
        // Parses back to the same service.
        assert_eq!(parse_announcement(&p).unwrap(), s);
        // The SRV carries our port.
        let port_at = p
            .windows(2)
            .position(|w| w == 51234u16.to_be_bytes())
            .is_some();
        assert!(port_at);
        // Both address records are there.
        assert!(p.windows(4).any(|w| w == [192, 168, 1, 10]));
        assert!(
            p.ends_with(
                &"2001:db8::10"
                    .parse::<std::net::Ipv6Addr>()
                    .unwrap()
                    .octets()
            )
        );
        // The goodbye has TTL 0 everywhere.
        let bye = announcement(&s, &addrs, 51234, 0);
        assert_eq!(parse_announcement(&bye).unwrap(), s);
    }

    #[test]
    fn refuses_other_services_and_junk() {
        let s = Service {
            instance: "x._airplay._tcp.local".into(),
            host: "h.local".into(),
            txt: vec![0],
        };
        let mut p = announcement(&s, &[], 7000, 120);
        // Rewrite the PTR owner to another service.
        let pos = p.windows(8).position(|w| w == b"_remotep").unwrap();
        p[pos..pos + 8].copy_from_slice(b"_printer");
        assert!(parse_announcement(&p).is_err());
        assert!(parse_announcement(&[0; 5]).is_err());
        assert!(parse_announcement(&page_packet()[..40]).is_err());
    }

    #[test]
    fn follows_compressed_names() {
        // A name pointer at the start of the packet's first name.
        let mut p = vec![0, 0, 0x84, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        p.extend(name("a.b.local"));
        p.extend_from_slice(&[0xc0, 12]);
        assert_eq!(read_name(&p, p.len() - 2).unwrap().0, "a.b.local");
    }
}
