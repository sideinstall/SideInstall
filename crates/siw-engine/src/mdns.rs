//! The pairable host's mDNS announcement, as raw bytes.
//!
//! Safari can't send multicast, so the page builds the whole response packet
//! and the LAN helper only sends it to 224.0.0.251:5353 (docs/architecture.md
//! section 5.4). Everything in it is public: the service instance, TXT
//! records (identifier, authTag, name…), the helper's address and port.
//!
//! The record layout follows BariStore's `src/mdns.rs` (MIT, device-proven
//! on iOS 27): PTR, SRV, TXT and one address record (A, or AAAA when the
//! helper is reached over IPv6) in a single response, with the
//! cache-flush bit on the records only this host answers. Apple's
//! mDNSResponder takes unsolicited multicast responses into its cache
//! whatever the source port, which is what lets a plain script send them.

/// The service Settings browses for (idevice's `PAIRABLE_HOST_SERVICE_TYPE`
/// without the trailing dot).
pub const SERVICE: &str = "_remotepairing-pairable-host._tcp.local";

/// Long enough for the entry to stay in Settings while the user gets there;
/// the goodbye (TTL 0) withdraws it.
pub const TTL: u32 = 75 * 60;

const A: u16 = 1;
const AAAA: u16 = 28;
const PTR: u16 = 12;
const TXT: u16 = 16;
const SRV: u16 = 33;

pub struct Announcement<'a> {
    /// Service instance label: the host's RPPairing identifier.
    pub instance: &'a str,
    /// Host label the SRV record points at (`<label>.local`).
    pub host_label: &'a str,
    /// The helper's address, where the iPhone connects: an A record for
    /// IPv4, AAAA for IPv6.
    pub address: std::net::IpAddr,
    /// The helper's port for the iPhone.
    pub port: u16,
    pub txt: &'a [(String, String)],
}

fn name(n: &str) -> Vec<u8> {
    let mut out = Vec::new();
    for label in n.trim_end_matches('.').split('.') {
        let label = &label.as_bytes()[..label.len().min(63)];
        out.push(label.len() as u8);
        out.extend_from_slice(label);
    }
    out.push(0);
    out
}

fn record(owner: &str, kind: u16, rdata: &[u8], ttl: u32, unique: bool) -> Vec<u8> {
    let mut out = name(owner);
    out.extend_from_slice(&kind.to_be_bytes());
    // Class IN, with the cache-flush bit on records only this host answers.
    out.extend_from_slice(&(1u16 | if unique { 0x8000 } else { 0 }).to_be_bytes());
    out.extend_from_slice(&ttl.to_be_bytes());
    out.extend_from_slice(&(rdata.len() as u16).to_be_bytes());
    out.extend_from_slice(rdata);
    out
}

impl Announcement<'_> {
    /// One mDNS response with PTR, SRV, TXT and A (or AAAA). TTL 0 makes the goodbye.
    pub fn packet(&self, ttl: u32) -> Vec<u8> {
        let service = SERVICE;
        let full = format!("{}.{service}", self.instance);
        let host = format!("{}.local", self.host_label);

        let mut srv = vec![0, 0, 0, 0]; // priority, weight
        srv.extend_from_slice(&self.port.to_be_bytes());
        srv.extend(name(&host));

        let mut txt = Vec::new();
        for (k, v) in self.txt {
            let entry = format!("{k}={v}");
            let bytes = &entry.as_bytes()[..entry.len().min(255)];
            txt.push(bytes.len() as u8);
            txt.extend_from_slice(bytes);
        }

        let records = [
            record(service, PTR, &name(&full), ttl, false),
            record(&full, SRV, &srv, ttl, true),
            record(&full, TXT, &txt, ttl, true),
            match self.address {
                std::net::IpAddr::V4(a) => record(&host, A, &a.octets(), ttl, true),
                std::net::IpAddr::V6(a) => record(&host, AAAA, &a.octets(), ttl, true),
            },
        ];
        // ID 0; flags: response, authoritative; no questions; 4 answers.
        let mut out = vec![0, 0, 0x84, 0, 0, 0];
        out.extend_from_slice(&(records.len() as u16).to_be_bytes());
        out.extend_from_slice(&[0, 0, 0, 0]);
        for r in records {
            out.extend(r);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(txt: &[(String, String)]) -> Announcement<'_> {
        Announcement {
            instance: "0D7E8C8B-1C55-4D35-A1AF-5A1B5D1E7E21",
            host_label: "siw-0123456789abcdef",
            address: std::net::IpAddr::V4([192, 168, 1, 10].into()),
            port: 50890,
            txt,
        }
    }

    /// Reads one (uncompressed) DNS name starting at `pos`.
    fn read_name(b: &[u8], mut pos: usize) -> (String, usize) {
        let mut labels = Vec::new();
        loop {
            let len = b[pos] as usize;
            pos += 1;
            if len == 0 {
                break;
            }
            labels.push(String::from_utf8(b[pos..pos + len].to_vec()).unwrap());
            pos += len;
        }
        (labels.join("."), pos)
    }

    #[test]
    fn packet_has_the_four_records() {
        let txt = vec![("name".to_string(), "Sideinstall Web".to_string()), ("flags".into(), "1".into())];
        let p = sample(&txt).packet(TTL);
        assert_eq!(&p[..12], &[0, 0, 0x84, 0, 0, 0, 0, 4, 0, 0, 0, 0]);

        let mut pos = 12;
        let mut seen = Vec::new();
        for _ in 0..4 {
            let (owner, next) = read_name(&p, pos);
            let kind = u16::from_be_bytes([p[next], p[next + 1]]);
            let class = u16::from_be_bytes([p[next + 2], p[next + 3]]);
            let ttl = u32::from_be_bytes(p[next + 4..next + 8].try_into().unwrap());
            let len = u16::from_be_bytes([p[next + 8], p[next + 9]]) as usize;
            let rdata = &p[next + 10..next + 10 + len];
            assert_eq!(ttl, TTL);
            seen.push((owner, kind, class, rdata.to_vec()));
            pos = next + 10 + len;
        }
        assert_eq!(pos, p.len());

        let full = "0D7E8C8B-1C55-4D35-A1AF-5A1B5D1E7E21._remotepairing-pairable-host._tcp.local";
        assert_eq!(seen[0].0, "_remotepairing-pairable-host._tcp.local");
        assert_eq!((seen[0].1, seen[0].2), (PTR, 1));
        assert_eq!(read_name(&seen[0].3, 0).0, full);

        assert_eq!((seen[1].0.as_str(), seen[1].1, seen[1].2), (full, SRV, 0x8001));
        assert_eq!(&seen[1].3[4..6], &50890u16.to_be_bytes());
        assert_eq!(read_name(&seen[1].3, 6).0, "siw-0123456789abcdef.local");

        assert_eq!((seen[2].1, seen[2].3[0] as usize), (TXT, "name=Sideinstall Web".len()));
        assert_eq!(&seen[2].3[1..21], b"name=Sideinstall Web");

        assert_eq!((seen[3].0.as_str(), seen[3].1), ("siw-0123456789abcdef.local", A));
        assert_eq!(seen[3].3, vec![192, 168, 1, 10]);
    }

    #[test]
    fn ipv6_helper_gets_an_aaaa_record() {
        let mut a = sample(&[]);
        a.address = "2001:db8::66".parse().unwrap();
        let p = a.packet(TTL);
        // The address record comes last: its type, then 16 bytes of address at the end.
        let rdata = &p[p.len() - 16..];
        assert_eq!(rdata, &"2001:db8::66".parse::<std::net::Ipv6Addr>().unwrap().octets());
        let kind = &p[p.len() - 16 - 10..p.len() - 16 - 8];
        assert_eq!(kind, &AAAA.to_be_bytes());
    }

    #[test]
    fn goodbye_has_ttl_zero() {
        let p = sample(&[]).packet(0);
        let (_, next) = read_name(&p, 12);
        assert_eq!(&p[next + 4..next + 8], &[0, 0, 0, 0]);
    }
}
