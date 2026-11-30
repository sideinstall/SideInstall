//! Interfaces, multicast and listeners.

use std::collections::BTreeMap;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV4, SocketAddrV6, TcpListener};
use std::time::{Duration, Instant};

use socket2::{Domain, Protocol, Socket, Type};

const MDNS_V4: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 251);
const MDNS_V6: Ipv6Addr = Ipv6Addr::new(0xff02, 0, 0, 0, 0, 0, 0, 0xfb);
const MDNS_PORT: u16 = 5353;

/// One network interface and its addresses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Iface {
    pub name: String,
    pub index: u32,
    pub v4: Vec<Ipv4Addr>,
    pub v6: Vec<Ipv6Addr>,
}

impl Iface {
    /// Tunnels, loopback and virtual bridges: not the iPhone's Wi-Fi. They
    /// are left out unless asked for by name.
    pub fn is_lan_like(&self) -> bool {
        const NOT_LAN: &[&str] = &[
            "lo",
            "utun",
            "tun",
            "tap",
            "tailscale",
            "wg",
            "zt",
            "docker",
            "br-",
            "veth",
            "virbr",
            "awdl",
            "llw",
            "anpi",
            "bridge",
            "gif",
            "stf",
            "ipsec",
            "ppp",
        ];
        let lower = self.name.to_ascii_lowercase();
        !NOT_LAN.iter().any(|p| lower.starts_with(p))
            && (!self.v4.is_empty() || self.v6.iter().any(is_global_v6))
    }

    /// The addresses to put in the announcement: IPv4 (not link-local), and
    /// up to `MAX_V6` global or unique-local IPv6 ones (macOS and others keep
    /// several temporary addresses). `reached` is the address the page
    /// connected to: known to work, so it goes first.
    pub fn announce_addresses(&self, reached: Option<IpAddr>) -> Vec<IpAddr> {
        const MAX_V6: usize = 2;
        let mut out: Vec<IpAddr> = self
            .v4
            .iter()
            .filter(|a| !a.is_link_local())
            .map(|a| IpAddr::V4(*a))
            .collect();
        let mut v6: Vec<Ipv6Addr> = vec![];
        if let Some(IpAddr::V6(r)) = reached.map(unmap)
            && self.v6.contains(&r)
            && is_global_v6(&r)
        {
            v6.push(r);
        }
        for a in self.v6.iter().filter(|a| is_global_v6(a)) {
            if v6.len() < MAX_V6 && !v6.contains(a) {
                v6.push(*a);
            }
        }
        out.extend(v6.into_iter().map(IpAddr::V6));
        out
    }
}

/// Not loopback or link-local (fe80::/10): global or unique-local.
pub fn is_global_v6(a: &Ipv6Addr) -> bool {
    !a.is_loopback() && !a.is_unspecified() && (a.segments()[0] & 0xffc0) != 0xfe80
}

/// The machine's interfaces with addresses, by name.
pub fn interfaces() -> io::Result<Vec<Iface>> {
    let mut by_name: BTreeMap<String, Iface> = BTreeMap::new();
    for i in if_addrs::get_if_addrs()? {
        let entry = by_name.entry(i.name.clone()).or_insert_with(|| Iface {
            index: i.index.unwrap_or(0),
            name: i.name.clone(),
            v4: vec![],
            v6: vec![],
        });
        match i.ip() {
            IpAddr::V4(a) if !a.is_loopback() => entry.v4.push(a),
            IpAddr::V6(a) if !a.is_loopback() => entry.v6.push(a),
            _ => {}
        }
    }
    Ok(by_name
        .into_values()
        .filter(|i| !i.v4.is_empty() || !i.v6.is_empty())
        .collect())
}

/// The interface that owns `addr` (an IPv4-mapped IPv6 address counts as IPv4).
pub fn owner_of(ifaces: &[Iface], addr: IpAddr) -> Option<&Iface> {
    let addr = unmap(addr);
    ifaces.iter().find(|i| match addr {
        IpAddr::V4(a) => i.v4.contains(&a),
        IpAddr::V6(a) => i.v6.contains(&a),
    })
}

/// ::ffff:a.b.c.d → a.b.c.d (what a dual-stack listener reports for IPv4).
pub fn unmap(addr: IpAddr) -> IpAddr {
    match addr {
        IpAddr::V6(a) => a.to_ipv4_mapped().map(IpAddr::V4).unwrap_or(addr),
        v4 => v4,
    }
}

/// Sends `packet` to the mDNS groups on one interface: 224.0.0.251 from its
/// first IPv4, ff02::fb by its index. Hop limit 255, as mDNS requires.
pub fn send_mdns(iface: &Iface, packet: &[u8]) -> io::Result<()> {
    let mut sent = false;
    let mut last_err = None;
    if let Some(v4) = iface.v4.first() {
        let r = (|| {
            let s = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
            s.set_multicast_if_v4(v4)?;
            s.set_multicast_ttl_v4(255)?;
            s.set_multicast_loop_v4(true)?;
            s.send_to(
                packet,
                &SocketAddr::V4(SocketAddrV4::new(MDNS_V4, MDNS_PORT)).into(),
            )
        })();
        match r {
            Ok(_) => sent = true,
            Err(e) => last_err = Some(e),
        }
    }
    if iface.index != 0 && !iface.v6.is_empty() {
        let r = (|| {
            let s = Socket::new(Domain::IPV6, Type::DGRAM, Some(Protocol::UDP))?;
            s.set_multicast_if_v6(iface.index)?;
            s.set_multicast_hops_v6(255)?;
            s.set_multicast_loop_v6(true)?;
            s.send_to(
                packet,
                &SocketAddr::V6(SocketAddrV6::new(MDNS_V6, MDNS_PORT, 0, iface.index)).into(),
            )
        })();
        match r {
            Ok(_) => sent = true,
            Err(e) => last_err = Some(e),
        }
    }
    match (sent, last_err) {
        (true, _) => Ok(()),
        (false, Some(e)) => Err(e),
        (false, None) => Err(io::Error::other("no IPv4 address and no interface index")),
    }
}

/// A TCP listener on every address: IPv6 with IPv4-mapped addresses when the
/// machine has IPv6, else IPv4 only. Port 0 picks one.
pub fn listen_any(port: u16) -> io::Result<TcpListener> {
    let dual = (|| {
        let s = Socket::new(Domain::IPV6, Type::STREAM, Some(Protocol::TCP))?;
        s.set_only_v6(false)?;
        s.set_reuse_address(true)?;
        s.bind(&SocketAddr::V6(SocketAddrV6::new(Ipv6Addr::UNSPECIFIED, port, 0, 0)).into())?;
        s.listen(16)?;
        Ok::<_, io::Error>(s)
    })();
    let s = match dual {
        Ok(s) => s,
        Err(e) if e.kind() == io::ErrorKind::AddrInUse => return Err(e),
        Err(_) => {
            let s = Socket::new(Domain::IPV4, Type::STREAM, Some(Protocol::TCP))?;
            s.set_reuse_address(true)?;
            s.bind(&SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, port)).into())?;
            s.listen(16)?;
            s
        }
    };
    Ok(s.into())
}

/// `listen_any`, retrying for `patience` while the port is still taken (a
/// run that just ended leaves it in TIME_WAIT for a while).
pub fn listen_patiently(
    port: u16,
    patience: Duration,
    mut on_wait: impl FnMut(&io::Error),
) -> io::Result<TcpListener> {
    let start = Instant::now();
    let mut told = false;
    loop {
        match listen_any(port) {
            Ok(l) => return Ok(l),
            Err(e) if e.kind() == io::ErrorKind::AddrInUse && start.elapsed() < patience => {
                if !told {
                    on_wait(&e);
                    told = true;
                }
                std::thread::sleep(Duration::from_secs(2));
            }
            Err(e) => return Err(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn iface(name: &str, v4: &[&str], v6: &[&str]) -> Iface {
        Iface {
            name: name.into(),
            index: 3,
            v4: v4.iter().map(|a| a.parse().unwrap()).collect(),
            v6: v6.iter().map(|a| a.parse().unwrap()).collect(),
        }
    }

    #[test]
    fn lan_like_leaves_out_tunnels() {
        assert!(iface("en0", &["192.168.1.10"], &[]).is_lan_like());
        assert!(iface("eth0", &[], &["2001:db8::10"]).is_lan_like());
        assert!(!iface("eth1", &[], &["fe80::1"]).is_lan_like());
        assert!(!iface("tailscale0", &["100.100.1.1"], &[]).is_lan_like());
        assert!(!iface("utun4", &["100.100.1.1"], &[]).is_lan_like());
        assert!(!iface("docker0", &["172.17.0.1"], &[]).is_lan_like());
    }

    #[test]
    fn announces_usable_addresses_only() {
        let i = iface(
            "en0",
            &["192.168.1.10", "169.254.3.4"],
            &["fe80::1", "2001:db8::10", "fd00::5", "2001:db8::77"],
        );
        let got: Vec<String> = i
            .announce_addresses(None)
            .iter()
            .map(|a| a.to_string())
            .collect();
        assert_eq!(got, ["192.168.1.10", "2001:db8::10", "fd00::5"]);
        // The address the page reached comes first and is always kept.
        let got: Vec<String> = i
            .announce_addresses(Some("2001:db8::77".parse().unwrap()))
            .iter()
            .map(|a| a.to_string())
            .collect();
        assert_eq!(got, ["192.168.1.10", "2001:db8::77", "2001:db8::10"]);
    }

    #[test]
    fn finds_the_owner_of_mapped_addresses() {
        let list = vec![
            iface("en0", &["192.168.1.10"], &["2001:db8::10"]),
            iface("en1", &["10.0.0.2"], &[]),
        ];
        assert_eq!(
            owner_of(&list, "::ffff:10.0.0.2".parse().unwrap())
                .unwrap()
                .name,
            "en1"
        );
        assert_eq!(
            owner_of(&list, "2001:db8::10".parse().unwrap())
                .unwrap()
                .name,
            "en0"
        );
        assert!(owner_of(&list, "192.0.2.1".parse().unwrap()).is_none());
        assert_eq!(
            unmap("::ffff:192.168.1.9".parse().unwrap()).to_string(),
            "192.168.1.9"
        );
    }

    #[test]
    fn listens_on_a_free_port() {
        let l = listen_any(0).unwrap();
        assert_ne!(l.local_addr().unwrap().port(), 0);
    }
}
