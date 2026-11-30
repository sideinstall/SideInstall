//! Interfaces, multicast and listeners.

use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV4, SocketAddrV6, TcpListener};
use std::time::{Duration, Instant};

use socket2::{Domain, Protocol, Socket, Type};

const MDNS_V4: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 251);
const MDNS_V6: Ipv6Addr = Ipv6Addr::new(0xff02, 0, 0, 0, 0, 0, 0, 0xfb);
const MDNS_PORT: u16 = 5353;

/// What the system says about one IPv6 address.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct V6Flags {
    /// Past its preferred lifetime: kept for existing connections only.
    pub deprecated: bool,
    /// A privacy address that rotates (RFC 8981).
    pub temporary: bool,
    /// Tentative, duplicated or detached: not usable yet, or not at all.
    pub not_ready: bool,
}

/// One network interface and its addresses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Iface {
    pub name: String,
    pub index: u32,
    pub up: bool,
    pub multicast: bool,
    /// Loopback, a tunnel or a virtual bridge (Tailscale, Docker, Hyper-V…).
    pub virt: bool,
    pub v4: Vec<Ipv4Addr>,
    pub v6: Vec<(Ipv6Addr, V6Flags)>,
}

/// Interface names that aren't the iPhone's Wi-Fi on Linux and macOS.
#[cfg_attr(windows, allow(dead_code))]
pub fn looks_virtual(name: &str) -> bool {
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
    let lower = name.to_ascii_lowercase();
    NOT_LAN.iter().any(|p| lower.starts_with(p))
}

impl Iface {
    /// Up, does multicast, and isn't loopback, a tunnel or a virtual bridge:
    /// could be the iPhone's Wi-Fi.
    pub fn is_lan_like(&self) -> bool {
        self.up
            && self.multicast
            && !self.virt
            && (!self.usable_v4().is_empty() || !self.usable_v6().is_empty())
    }

    /// IPv4 addresses to give out: not link-local (169.254.0.0/16).
    pub fn usable_v4(&self) -> Vec<Ipv4Addr> {
        self.v4
            .iter()
            .filter(|a| !a.is_link_local() && !a.is_unspecified())
            .copied()
            .collect()
    }

    /// IPv6 addresses to give out: global or unique-local, not deprecated
    /// and not tentative or duplicated; stable ones before temporary ones.
    pub fn usable_v6(&self) -> Vec<Ipv6Addr> {
        let mut ok: Vec<&(Ipv6Addr, V6Flags)> = self
            .v6
            .iter()
            .filter(|(a, f)| is_global_v6(a) && !f.deprecated && !f.not_ready)
            .collect();
        ok.sort_by_key(|(_, f)| f.temporary);
        ok.into_iter().map(|(a, _)| *a).collect()
    }

    /// A temporary (privacy) address of this interface.
    pub fn is_temporary(&self, a: &Ipv6Addr) -> bool {
        self.v6.iter().any(|(b, f)| b == a && f.temporary)
    }

    /// The addresses to put in the announcement: the usable IPv4 ones and up
    /// to `MAX_V6` usable IPv6 ones. `reached` is the address the page
    /// connected to: known to work, so it goes first when it's usable.
    pub fn announce_addresses(&self, reached: Option<IpAddr>) -> Vec<IpAddr> {
        const MAX_V6: usize = 2;
        let mut out: Vec<IpAddr> = self.usable_v4().into_iter().map(IpAddr::V4).collect();
        let usable = self.usable_v6();
        let mut v6: Vec<Ipv6Addr> = vec![];
        if let Some(IpAddr::V6(r)) = reached.map(unmap)
            && usable.contains(&r)
        {
            v6.push(r);
        }
        for a in usable {
            if v6.len() < MAX_V6 && !v6.contains(&a) {
                v6.push(a);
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

/// The machine's interfaces with addresses, by name, with their flags
/// (getifaddrs) and their IPv6 addresses' state (Linux: /proc/net/if_inet6;
/// macOS: SIOCGIFAFLAG_IN6).
#[cfg(unix)]
pub fn interfaces() -> io::Result<Vec<Iface>> {
    let v6_state = V6State::new();
    let mut by_name: std::collections::BTreeMap<String, Iface> = Default::default();
    let mut head: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: getifaddrs fills `head` with a list we free below.
    if unsafe { libc::getifaddrs(&mut head) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let mut cur = head;
    while !cur.is_null() {
        // SAFETY: a node of the list getifaddrs returned, freed only after the loop.
        let ifa = unsafe { &*cur };
        cur = ifa.ifa_next;
        if ifa.ifa_addr.is_null() || ifa.ifa_name.is_null() {
            continue;
        }
        // SAFETY: a NUL-terminated name from getifaddrs.
        let cname = unsafe { std::ffi::CStr::from_ptr(ifa.ifa_name) };
        let name = cname.to_string_lossy().into_owned();
        let flags = ifa.ifa_flags as libc::c_int;
        let entry = by_name.entry(name.clone()).or_insert_with(|| Iface {
            // SAFETY: the same NUL-terminated name.
            index: unsafe { libc::if_nametoindex(cname.as_ptr()) },
            name: name.clone(),
            up: false,
            multicast: false,
            virt: looks_virtual(&name),
            v4: vec![],
            v6: vec![],
        });
        entry.up |= flags & libc::IFF_UP != 0;
        entry.multicast |= flags & libc::IFF_MULTICAST != 0;
        // SAFETY: ifa_addr is non-null and its family says which sockaddr it is.
        match unsafe { (*ifa.ifa_addr).sa_family } as libc::c_int {
            libc::AF_INET => {
                let sin = unsafe { &*(ifa.ifa_addr as *const libc::sockaddr_in) };
                let a = Ipv4Addr::from(u32::from_be(sin.sin_addr.s_addr));
                if !a.is_loopback() {
                    entry.v4.push(a);
                }
            }
            libc::AF_INET6 => {
                let sin6 = unsafe { &*(ifa.ifa_addr as *const libc::sockaddr_in6) };
                let a = Ipv6Addr::from(sin6.sin6_addr.s6_addr);
                if !a.is_loopback() {
                    entry.v6.push((a, v6_state.flags(&name, sin6)));
                }
            }
            _ => {}
        }
    }
    // SAFETY: the list from getifaddrs, no longer used.
    unsafe { libc::freeifaddrs(head) };
    Ok(by_name
        .into_values()
        .filter(|i| !i.v4.is_empty() || !i.v6.is_empty())
        .collect())
}

/// Linux (and Android): the flags column of /proc/net/if_inet6. Empty when
/// it can't be read; then no address counts as deprecated.
#[cfg(all(unix, not(target_vendor = "apple")))]
struct V6State(std::collections::HashMap<(String, Ipv6Addr), u8>);

#[cfg(all(unix, not(target_vendor = "apple")))]
impl V6State {
    fn new() -> Self {
        let text = std::fs::read_to_string("/proc/net/if_inet6").unwrap_or_default();
        V6State(
            parse_if_inet6(&text)
                .into_iter()
                .map(|(name, a, f)| ((name, a), f))
                .collect(),
        )
    }

    fn flags(&self, name: &str, sin6: &libc::sockaddr_in6) -> V6Flags {
        let a = Ipv6Addr::from(sin6.sin6_addr.s6_addr);
        let f = self.0.get(&(name.to_string(), a)).copied().unwrap_or(0);
        // include/uapi/linux/if_addr.h
        const TEMPORARY: u8 = 0x01;
        const DADFAILED: u8 = 0x08;
        const DEPRECATED: u8 = 0x20;
        const TENTATIVE: u8 = 0x40;
        V6Flags {
            deprecated: f & DEPRECATED != 0,
            temporary: f & TEMPORARY != 0,
            not_ready: f & (DADFAILED | TENTATIVE) != 0,
        }
    }
}

/// macOS: asks the kernel about each address (SIOCGIFAFLAG_IN6).
#[cfg(target_vendor = "apple")]
struct V6State(Option<Socket>);

#[cfg(target_vendor = "apple")]
impl V6State {
    fn new() -> Self {
        V6State(Socket::new(Domain::IPV6, Type::DGRAM, None).ok())
    }

    fn flags(&self, name: &str, sin6: &libc::sockaddr_in6) -> V6Flags {
        use std::os::fd::AsRawFd;
        let Some(sock) = &self.0 else {
            return V6Flags::default();
        };
        // SAFETY: in6_ifreq is plain data; all zeroes is a valid value.
        let mut req: libc::in6_ifreq = unsafe { std::mem::zeroed() };
        for (dst, src) in req
            .ifr_name
            .iter_mut()
            .zip(name.bytes().take(libc::IFNAMSIZ - 1))
        {
            *dst = src as libc::c_char;
        }
        req.ifr_ifru.ifru_addr = *sin6;
        // SAFETY: SIOCGIFAFLAG_IN6 reads and writes an in6_ifreq.
        if unsafe { libc::ioctl(sock.as_raw_fd(), libc::SIOCGIFAFLAG_IN6, &mut req) } < 0 {
            return V6Flags::default();
        }
        // SAFETY: the kernel filled in the flags member.
        let f = unsafe { req.ifr_ifru.ifru_flags6 };
        V6Flags {
            deprecated: f & libc::IN6_IFF_DEPRECATED != 0,
            temporary: f & libc::IN6_IFF_TEMPORARY != 0,
            not_ready: f
                & (libc::IN6_IFF_TENTATIVE | libc::IN6_IFF_DUPLICATED | libc::IN6_IFF_DETACHED)
                != 0,
        }
    }
}

/// Windows: GetAdaptersAddresses, which also gives each address's state.
/// Names are the ones in Settings ("Wi-Fi", "Ethernet").
#[cfg(windows)]
pub fn interfaces() -> io::Result<Vec<Iface>> {
    use windows_sys::Win32::Foundation::{ERROR_BUFFER_OVERFLOW, NO_ERROR};
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER, GAA_FLAG_SKIP_MULTICAST,
        GetAdaptersAddresses, IF_TYPE_PPP, IF_TYPE_SOFTWARE_LOOPBACK, IF_TYPE_TUNNEL,
        IP_ADAPTER_ADDRESSES_LH, IP_ADAPTER_NO_MULTICAST,
    };
    use windows_sys::Win32::NetworkManagement::Ndis::IfOperStatusUp;
    use windows_sys::Win32::Networking::WinSock::{
        AF_INET, AF_INET6, AF_UNSPEC, IpDadStateDeprecated, IpDadStatePreferred, SOCKADDR_IN,
        SOCKADDR_IN6,
    };

    let flags = GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER;
    let mut size: u32 = 16 * 1024;
    // u64s, so the list is aligned for the structs in it.
    let mut buf: Vec<u64>;
    let mut tries = 0;
    loop {
        buf = vec![0u64; (size as usize).div_ceil(8)];
        // SAFETY: buf holds `size` bytes; the call fills it or says how many it needs.
        let r = unsafe {
            GetAdaptersAddresses(
                AF_UNSPEC as u32,
                flags,
                std::ptr::null(),
                buf.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>(),
                &mut size,
            )
        };
        tries += 1;
        match r {
            NO_ERROR => break,
            ERROR_BUFFER_OVERFLOW if tries < 5 => continue,
            e => return Err(io::Error::from_raw_os_error(e as i32)),
        }
    }

    let mut out = vec![];
    let mut cur = buf.as_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
    while !cur.is_null() {
        // SAFETY: a node of the list GetAdaptersAddresses wrote into buf, which outlives the loop.
        let a = unsafe { &*cur };
        cur = a.Next;
        let name = wide(a.FriendlyName);
        let description = wide(a.Description);
        // SAFETY: plain integers in unions that are always filled in.
        let (if_index, adapter_flags) =
            unsafe { (a.Anonymous1.Anonymous.IfIndex, a.Anonymous2.Flags) };
        let mut iface = Iface {
            index: if a.Ipv6IfIndex != 0 {
                a.Ipv6IfIndex
            } else {
                if_index
            },
            up: a.OperStatus == IfOperStatusUp,
            multicast: adapter_flags & IP_ADAPTER_NO_MULTICAST == 0,
            virt: matches!(
                a.IfType,
                IF_TYPE_SOFTWARE_LOOPBACK | IF_TYPE_TUNNEL | IF_TYPE_PPP
            ) || windows_virtual(&name, &description),
            name,
            v4: vec![],
            v6: vec![],
        };
        let mut ua = a.FirstUnicastAddress;
        while !ua.is_null() {
            // SAFETY: a node of the adapter's address list, in buf.
            let u = unsafe { &*ua };
            ua = u.Next;
            let sa = u.Address.lpSockaddr;
            if sa.is_null() {
                continue;
            }
            // SAFETY: the family says which sockaddr it is.
            match unsafe { (*sa).sa_family } {
                AF_INET => {
                    let sin = unsafe { &*sa.cast::<SOCKADDR_IN>() };
                    let ip = Ipv4Addr::from(u32::from_be(unsafe { sin.sin_addr.S_un.S_addr }));
                    if !ip.is_loopback() {
                        iface.v4.push(ip);
                    }
                }
                AF_INET6 => {
                    let sin6 = unsafe { &*sa.cast::<SOCKADDR_IN6>() };
                    let ip = Ipv6Addr::from(unsafe { sin6.sin6_addr.u.Byte });
                    if !ip.is_loopback() {
                        // Windows gives temporary and stable addresses the same
                        // suffix origin (random), so it can't tell them apart here.
                        let state = V6Flags {
                            deprecated: u.DadState == IpDadStateDeprecated,
                            temporary: false,
                            not_ready: u.DadState != IpDadStatePreferred
                                && u.DadState != IpDadStateDeprecated,
                        };
                        iface.v6.push((ip, state));
                    }
                }
                _ => {}
            }
        }
        if !iface.v4.is_empty() || !iface.v6.is_empty() {
            out.push(iface);
        }
    }
    Ok(out)
}

/// A NUL-terminated UTF-16 string from Windows.
#[cfg(windows)]
fn wide(p: *const u16) -> String {
    if p.is_null() {
        return String::new();
    }
    // SAFETY: Windows hands out NUL-terminated strings here.
    let len = (0..).take_while(|&i| unsafe { *p.add(i) } != 0).count();
    String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(p, len) })
}

/// The host side of Hyper-V and WSL (vEthernet), VirtualBox, VMware, VPNs
/// and the like. Not "Hyper-V" alone: a Windows VM's own adapter is a
/// "Microsoft Hyper-V Network Adapter", and that one is its LAN.
#[cfg_attr(not(windows), allow(dead_code))]
fn windows_virtual(name: &str, description: &str) -> bool {
    const MARKS: &[&str] = &[
        "vethernet",
        "virtual",
        "vmware",
        "tailscale",
        "wireguard",
        "zerotier",
        "wintun",
        "tap-windows",
        "openvpn",
        "bluetooth",
        "loopback",
        "teredo",
        "isatap",
    ];
    let text = format!("{name} {description}").to_lowercase();
    MARKS.iter().any(|m| text.contains(m))
}

/// /proc/net/if_inet6 lines: "20010db8…0001 02 40 00 80     eth0"
/// (address, index, prefix length, scope, flags, name), all hex.
#[cfg_attr(not(all(unix, not(target_vendor = "apple"))), allow(dead_code))]
fn parse_if_inet6(text: &str) -> Vec<(String, Ipv6Addr, u8)> {
    text.lines()
        .filter_map(|line| {
            let f: Vec<&str> = line.split_whitespace().collect();
            if f.len() < 6 || f[0].len() != 32 {
                return None;
            }
            let addr = u128::from_str_radix(f[0], 16).ok()?;
            let flags = u8::from_str_radix(f[4], 16).ok()?;
            Some((f[5].to_string(), Ipv6Addr::from(addr), flags))
        })
        .collect()
}

/// The interface that owns `addr` (an IPv4-mapped IPv6 address counts as IPv4).
pub fn owner_of(ifaces: &[Iface], addr: IpAddr) -> Option<&Iface> {
    let addr = unmap(addr);
    ifaces.iter().find(|i| match addr {
        IpAddr::V4(a) => i.v4.contains(&a),
        IpAddr::V6(a) => i.v6.iter().any(|(b, _)| *b == a),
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
    if let Some(v4) = iface.usable_v4().first().or(iface.v4.first()) {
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
        reuse(&s)?;
        s.bind(&SocketAddr::V6(SocketAddrV6::new(Ipv6Addr::UNSPECIFIED, port, 0, 0)).into())?;
        s.listen(16)?;
        Ok::<_, io::Error>(s)
    })();
    let s = match dual {
        Ok(s) => s,
        Err(e) if e.kind() == io::ErrorKind::AddrInUse => return Err(e),
        Err(_) => {
            let s = Socket::new(Domain::IPV4, Type::STREAM, Some(Protocol::TCP))?;
            reuse(&s)?;
            s.bind(&SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, port)).into())?;
            s.listen(16)?;
            s
        }
    };
    Ok(s.into())
}

/// Lets a new run listen while the last one's connections are in TIME_WAIT.
/// Not on Windows: there SO_REUSEADDR would let two helpers share the port.
fn reuse(s: &Socket) -> io::Result<()> {
    if cfg!(windows) {
        Ok(())
    } else {
        s.set_reuse_address(true)
    }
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

    fn iface(name: &str, v4: &[&str], v6: &[(&str, V6Flags)]) -> Iface {
        Iface {
            name: name.into(),
            index: 3,
            up: true,
            multicast: true,
            virt: looks_virtual(name),
            v4: v4.iter().map(|a| a.parse().unwrap()).collect(),
            v6: v6.iter().map(|(a, f)| (a.parse().unwrap(), *f)).collect(),
        }
    }

    const OK: V6Flags = V6Flags {
        deprecated: false,
        temporary: false,
        not_ready: false,
    };
    const TEMP: V6Flags = V6Flags {
        temporary: true,
        ..OK
    };
    const OLD: V6Flags = V6Flags {
        deprecated: true,
        ..OK
    };

    #[test]
    fn lan_like_leaves_out_tunnels_and_non_multicast() {
        assert!(iface("en0", &["192.168.1.10"], &[]).is_lan_like());
        assert!(iface("eth0", &[], &[("2001:db8::10", OK)]).is_lan_like());
        assert!(!iface("eth1", &[], &[("fe80::1", OK)]).is_lan_like());
        assert!(!iface("eth1", &["169.254.3.4"], &[("2001:db8::10", OLD)]).is_lan_like());
        assert!(!iface("tailscale0", &["100.100.1.1"], &[]).is_lan_like());
        assert!(!iface("utun4", &["100.100.1.1"], &[]).is_lan_like());
        assert!(!iface("docker0", &["172.17.0.1"], &[]).is_lan_like());
        let mut no_mc = iface("eth2", &["10.0.0.2"], &[]);
        no_mc.multicast = false;
        assert!(!no_mc.is_lan_like());
        let mut down = iface("eth3", &["10.0.0.3"], &[]);
        down.up = false;
        assert!(!down.is_lan_like());
    }

    #[test]
    fn announces_usable_addresses_only() {
        let i = iface(
            "en0",
            &["192.168.1.10", "169.254.3.4"],
            &[
                ("fe80::1", OK),
                ("2001:db8::99", TEMP),
                ("2001:db8::10", OLD),
                ("fd00::5", OK),
                ("2001:db8::77", OK),
            ],
        );
        let got: Vec<String> = i
            .announce_addresses(None)
            .iter()
            .map(|a| a.to_string())
            .collect();
        // Link-local and deprecated left out; stable before temporary.
        assert_eq!(got, ["192.168.1.10", "fd00::5", "2001:db8::77"]);
        // The address the page reached comes first.
        let got: Vec<String> = i
            .announce_addresses(Some("2001:db8::99".parse().unwrap()))
            .iter()
            .map(|a| a.to_string())
            .collect();
        assert_eq!(got, ["192.168.1.10", "2001:db8::99", "fd00::5"]);
        // Unless it's deprecated.
        let got: Vec<String> = i
            .announce_addresses(Some("2001:db8::10".parse().unwrap()))
            .iter()
            .map(|a| a.to_string())
            .collect();
        assert_eq!(got, ["192.168.1.10", "fd00::5", "2001:db8::77"]);
    }

    #[test]
    fn finds_the_owner_of_mapped_addresses() {
        let list = vec![
            iface("en0", &["192.168.1.10"], &[("2001:db8::10", OLD)]),
            iface("en1", &["10.0.0.2"], &[]),
        ];
        assert_eq!(
            owner_of(&list, "::ffff:10.0.0.2".parse().unwrap())
                .unwrap()
                .name,
            "en1"
        );
        // A deprecated address still names its interface.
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
    fn spots_virtual_windows_adapters() {
        assert!(windows_virtual(
            "vEthernet (WSL)",
            "Hyper-V Virtual Ethernet Adapter"
        ));
        assert!(windows_virtual("Tailscale", "Tailscale Tunnel"));
        assert!(windows_virtual(
            "Ethernet 3",
            "VirtualBox Host-Only Ethernet Adapter"
        ));
        assert!(!windows_virtual("Wi-Fi", "Intel(R) Wi-Fi 6 AX201 160MHz"));
        assert!(!windows_virtual(
            "Ethernet",
            "Microsoft Hyper-V Network Adapter"
        ));
        assert!(!windows_virtual(
            "Ethernet",
            "Realtek PCIe GbE Family Controller"
        ));
        // On Windows a real adapter may be called "Local Area Connection":
        // the Unix name rules don't apply there.
        assert!(looks_virtual("Local Area Connection"));
    }

    #[test]
    fn reads_proc_if_inet6() {
        let text = "20010db8000000000000000000000010 02 40 00 20     eth0\n\
                    fe800000000000000000000000000001 02 40 20 80     eth0\n\
                    00000000000000000000000000000001 01 80 10 80       lo\n\
                    junk\n";
        let got = parse_if_inet6(text);
        assert_eq!(got.len(), 3);
        assert_eq!(
            got[0],
            ("eth0".into(), "2001:db8::10".parse().unwrap(), 0x20)
        );
        assert_eq!(got[2].0, "lo");
    }

    #[test]
    fn lists_this_machines_interfaces() {
        let list = interfaces().unwrap();
        assert!(list.iter().all(|i| !i.name.is_empty()));
    }

    #[test]
    fn listens_on_a_free_port() {
        let l = listen_any(0).unwrap();
        assert_ne!(l.local_addr().unwrap().port(), 0);
    }
}
