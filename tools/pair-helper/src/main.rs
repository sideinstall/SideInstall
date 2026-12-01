//! Sideinstall Web's pairing helper (mDNS relay), Rust version.
//!
//! Run it on a machine on the iPhone's own Wi-Fi/LAN. It does what Safari
//! can't: announces the pairable host over mDNS (so Settings › Privacy &
//! Security › Developer Mode lists "Pair with Sideinstall Web") and passes
//! the iPhone's connection to and from the page. Pairing itself (keys, the
//! code, SRP) runs in the page; this never sees the code or the keys.
//!
//! Link with the page (version 1, as the Swift helper), on the page's
//! connection to the page port (50891), over TCP or over a WebRTC data channel
//! (UDP, same port; see `rtc`):
//!   page → helper  "SIWH" | 1 | interface IPv4 (4) | u16 len | announcement | u16 len | goodbye
//!   helper → page  "SIWA" | u8 len | version       announcing
//!                  "SIWD" | u8 len | iPhone's IP   then raw bytes both ways
//!                  "SIWE" | u8 len | message       failed
//! From the page's announcement it keeps the service and TXT records and
//! writes the address records itself, with the port it really listens on for
//! the iPhone. It announces on the interface the page reached it through, or
//! on every LAN interface when that one is a tunnel (Tailscale and the like).
//! Addresses it gives out leave out link-local ones, deprecated IPv6 ones and
//! interfaces without multicast.

mod console;
mod dns;
mod net;
mod qr;
mod rtc;

use std::io::{self, Read, Write};
use std::net::{IpAddr, Ipv6Addr, Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use net::Iface;
use rtc::PageConn;

const VERSION: &str = env!("CARGO_PKG_VERSION");
const LINK_VERSION: u8 = 1;
const TTL: u32 = 75 * 60;
/// How long the page may take to send its hello.
const HELLO_TIMEOUT: Duration = Duration::from_secs(15);
/// How long to wait for the iPhone after announcing.
const DEVICE_TIMEOUT: Duration = Duration::from_secs(10 * 60);

struct Options {
    page_port: u16,
    device_port: u16,
    site: String,
}

fn usage() -> ! {
    eprintln!(
        "Sideinstall Web pairing helper {VERSION}\n\n\
         usage: pair-helper [--page-port 50891] [--device-port 50890] [--site URL]\n\n\
         --page-port     where the page connects (default 50891)\n\
         --device-port   where the iPhone connects (default 50890; 0 = any free port)\n\
         --site          the page the QR code opens (default https://sideinstall.github.io/)"
    );
    std::process::exit(2)
}

fn parse_args() -> Options {
    let mut o = Options {
        page_port: 50891,
        device_port: 50890,
        site: "https://sideinstall.github.io/".into(),
    };
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        let mut value = || args.next().unwrap_or_else(|| usage());
        match a.as_str() {
            "--page-port" => o.page_port = value().parse().unwrap_or_else(|_| usage()),
            "--site" => o.site = value(),
            "--device-port" => o.device_port = value().parse().unwrap_or_else(|_| usage()),
            "--version" | "-V" => {
                println!("pair-helper {VERSION}");
                std::process::exit(0)
            }
            _ => usage(),
        }
    }
    o
}

fn say(msg: impl AsRef<str>) {
    println!("{}", msg.as_ref());
    let _ = io::stdout().flush();
}

/// Where the page can reach this machine: the LAN interfaces' usable IPv4
/// addresses, then up to `max_v6` usable IPv6 ones, stable before temporary.
fn page_addresses(ifaces: &[Iface], max_v6: usize) -> Vec<IpAddr> {
    let lan: Vec<&Iface> = ifaces.iter().filter(|i| i.is_lan_like()).collect();
    let mut v6: Vec<(bool, Ipv6Addr)> = lan
        .iter()
        .flat_map(|i| i.usable_v6().into_iter().map(|a| (i.is_temporary(&a), a)))
        .collect();
    v6.sort_by_key(|(temporary, _)| *temporary);
    let v4 = lan.iter().flat_map(|i| i.usable_v4()).map(IpAddr::V4);
    v4.chain(v6.into_iter().take(max_v6).map(|(_, a)| IpAddr::V6(a)))
        .collect()
}

fn with_port(a: &IpAddr, port: u16) -> String {
    match a {
        IpAddr::V4(v4) => format!("{v4}:{port}"),
        IpAddr::V6(v6) => format!("[{v6}]:{port}"),
    }
}

fn frame(tag: &[u8; 4], text: &str) -> Vec<u8> {
    let bytes = &text.as_bytes()[..text.len().min(255)];
    let mut out = tag.to_vec();
    out.push(bytes.len() as u8);
    out.extend_from_slice(bytes);
    out
}

struct Hello {
    announce: Vec<u8>,
}

fn read_hello(page: &mut TcpStream) -> Result<Hello, String> {
    let mut magic = [0u8; 4];
    page.read_exact(&mut magic)
        .map_err(|e| format!("reading the hello: {e}"))?;
    if &magic != b"SIWH" {
        return Err("something that isn't the page connected".into());
    }
    let mut v = [0u8; 1];
    page.read_exact(&mut v).map_err(|e| e.to_string())?;
    if v[0] != LINK_VERSION {
        let msg = format!(
            "this helper speaks link version {LINK_VERSION}, the page {}: get the latest helper",
            v[0]
        );
        let _ = page.write_all(&frame(b"SIWE", &msg));
        return Err(msg);
    }
    let mut iface = [0u8; 4];
    page.read_exact(&mut iface).map_err(|e| e.to_string())?;
    let mut read_block = || -> Result<Vec<u8>, String> {
        let mut len = [0u8; 2];
        page.read_exact(&mut len).map_err(|e| e.to_string())?;
        let mut data = vec![0u8; u16::from_be_bytes(len) as usize];
        page.read_exact(&mut data).map_err(|e| e.to_string())?;
        Ok(data)
    };
    let announce = read_block()?;
    let _goodbye = read_block()?; // we send our own
    Ok(Hello { announce })
}

/// The interfaces to announce on for a page that reached us at `local`: that
/// address's interface, or every LAN interface when it's a tunnel.
fn choose(ifaces: &[Iface], local: IpAddr) -> Result<Vec<Iface>, String> {
    if let Some(i) = net::owner_of(ifaces, local).filter(|i| i.is_lan_like()) {
        return Ok(vec![i.clone()]);
    }
    let lan: Vec<Iface> = ifaces.iter().filter(|i| i.is_lan_like()).cloned().collect();
    if lan.is_empty() {
        return Err("this machine has no LAN interface (up, with multicast) to announce on".into());
    }
    Ok(lan)
}

/// What Ctrl+C must withdraw: the goodbye and where to send it.
type Pending = Arc<Mutex<Option<(Vec<u8>, Vec<Iface>)>>>;

fn send_all(ifaces: &[Iface], packet: &[u8]) {
    for i in ifaces {
        if let Err(e) = net::send_mdns(i, packet) {
            eprintln!("mDNS on {}: {e}", i.name);
        }
    }
}

/// Copies `from` → `to` until either ends, then ends both.
fn pipe(mut from: TcpStream, mut to: TcpStream) {
    let mut buf = [0u8; 32 * 1024];
    loop {
        match from.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                if to.write_all(&buf[..n]).is_err() {
                    break;
                }
            }
        }
    }
    let _ = from.shutdown(Shutdown::Both);
    let _ = to.shutdown(Shutdown::Both);
}

/// Waits for the iPhone on `devices`, giving up when the page hangs up.
fn wait_for_device(devices: &TcpListener, page: &TcpStream) -> Result<(TcpStream, IpAddr), String> {
    devices.set_nonblocking(true).map_err(|e| e.to_string())?;
    page.set_nonblocking(true).map_err(|e| e.to_string())?;
    let start = Instant::now();
    let result = loop {
        match devices.accept() {
            Ok((conn, from)) => break Ok((conn, net::unmap(from.ip()))),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
            Err(e) => break Err(format!("accepting the iPhone: {e}")),
        }
        // The page went away (nothing is expected from it before the iPhone).
        let mut probe = [0u8; 1];
        match page.peek(&mut probe) {
            Ok(0) => break Err("the page left".into()),
            Ok(_) => break Err("the page sent data before the iPhone connected".into()),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
            Err(e) => break Err(format!("the page's connection: {e}")),
        }
        if start.elapsed() > DEVICE_TIMEOUT {
            break Err("no iPhone connected in 10 minutes".into());
        }
        thread::sleep(Duration::from_millis(100));
    };
    let _ = page.set_nonblocking(false);
    let _ = devices.set_nonblocking(false);
    result.and_then(|(conn, ip)| {
        conn.set_nonblocking(false).map_err(|e| e.to_string())?;
        Ok((conn, ip))
    })
}

fn session(
    mut page: TcpStream,
    local: IpAddr,
    devices: &TcpListener,
    device_port: u16,
    pending: &Pending,
) -> Result<(), String> {
    page.set_read_timeout(Some(HELLO_TIMEOUT))
        .map_err(|e| e.to_string())?;
    let hello = read_hello(&mut page)?;
    page.set_read_timeout(None).map_err(|e| e.to_string())?;
    let service = match dns::parse_announcement(&hello.announce) {
        Ok(s) => s,
        Err(e) => {
            let _ = page.write_all(&frame(b"SIWE", &e.to_string()));
            return Err(e.to_string());
        }
    };
    let ifaces = net::interfaces().map_err(|e| format!("listing interfaces: {e}"))?;
    let chosen = match choose(&ifaces, local) {
        Ok(c) => c,
        Err(e) => {
            let _ = page.write_all(&frame(b"SIWE", &e));
            return Err(e);
        }
    };
    let per_iface: Vec<(String, Vec<IpAddr>)> = chosen
        .iter()
        .map(|i| (i.name.clone(), i.announce_addresses(Some(local))))
        .collect();
    let addresses: Vec<IpAddr> = per_iface.iter().flat_map(|(_, a)| a.clone()).collect();
    let announce = dns::announcement(&service, &addresses, device_port, TTL);
    let goodbye = dns::announcement(&service, &addresses, device_port, 0);
    page.write_all(&frame(b"SIWA", &format!("rust {VERSION}")))
        .map_err(|e| e.to_string())?;

    let shown: Vec<String> = per_iface
        .iter()
        .map(|(name, addrs)| {
            format!(
                "{name} ({})",
                addrs
                    .iter()
                    .map(|a| a.to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        })
        .collect();
    say(format!(
        "Announcing on {}; the iPhone connects to port {device_port}.",
        shown.join("; ")
    ));
    say("On the iPhone: Settings › Privacy & Security › Developer Mode › Pair with …");
    *pending.lock().unwrap() = Some((goodbye.clone(), chosen.clone()));
    let stop = Arc::new(AtomicBool::new(false));
    let announcer = {
        let (stop, chosen, announce) = (stop.clone(), chosen.clone(), announce.clone());
        thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                send_all(&chosen, &announce);
                send_all(&chosen, &announce);
                for _ in 0..20 {
                    if stop.load(Ordering::Relaxed) {
                        break;
                    }
                    thread::sleep(Duration::from_millis(100));
                }
            }
        })
    };

    let result = wait_for_device(devices, &page).and_then(|(iphone, ip)| {
        say(format!(
            "The iPhone connected from {ip}. Type the code the page shows."
        ));
        page.write_all(&frame(b"SIWD", &ip.to_string()))
            .map_err(|e| e.to_string())?;
        let (a, b) = (
            iphone.try_clone().map_err(|e| e.to_string())?,
            page.try_clone().map_err(|e| e.to_string())?,
        );
        let up = thread::spawn(move || pipe(a, b));
        pipe(page.try_clone().map_err(|e| e.to_string())?, iphone);
        let _ = up.join();
        Ok(())
    });

    stop.store(true, Ordering::Relaxed);
    let _ = announcer.join();
    send_all(&chosen, &goodbye);
    *pending.lock().unwrap() = None;
    result
}

fn main() {
    let opts = parse_args();
    let ifaces =
        net::interfaces().unwrap_or_else(|e| console::fail(format!("Can't list interfaces: {e}")));

    if cfg!(windows) {
        say(
            "If Windows asks whether to allow this app on networks, allow it (private networks is enough).",
        );
    }
    let pages = net::listen_patiently(opts.page_port, Duration::from_secs(60), |e| {
        say(format!(
            "Port {} is busy ({e}); trying again for a minute…",
            opts.page_port
        ))
    })
    .unwrap_or_else(|e| {
        console::fail(format!(
            "Can't listen on port {}: {e}. Is the helper already running?",
            opts.page_port
        ))
    });
    let devices = net::listen_any(opts.device_port)
        .or_else(|_| net::listen_any(0))
        .unwrap_or_else(|e| console::fail(format!("Can't listen for the iPhone: {e}")));
    let device_port = devices
        .local_addr()
        .map(|a| a.port())
        .unwrap_or(opts.device_port);

    let pending: Pending = Arc::new(Mutex::new(None));
    {
        let pending = pending.clone();
        let _ = ctrlc::set_handler(move || {
            if let Some((goodbye, ifaces)) = pending.lock().ok().and_then(|p| p.clone()) {
                send_all(&ifaces, &goodbye);
            }
            std::process::exit(0)
        });
    }

    say(format!(
        "Sideinstall Web pairing helper (Rust {VERSION}, link version {LINK_VERSION})"
    ));
    let (conns, pending_pages) = mpsc::channel::<PageConn>();
    // The QR code carries fewer IPv6 addresses, to stay small; WebRTC listens on those.
    let in_qr = page_addresses(&ifaces, 2);
    let offer = match rtc::start(&in_qr, opts.page_port, conns.clone()) {
        Ok((offer, bound)) => {
            let ips: Vec<IpAddr> = bound.iter().map(|a| a.ip()).collect();
            Some((offer, ips))
        }
        Err(e) => {
            eprintln!("No WebRTC (UDP port {}): {e}", opts.page_port);
            None
        }
    };
    let addrs = page_addresses(&ifaces, 3);
    if addrs.is_empty() {
        say(format!(
            "Enter this machine's Wi-Fi/LAN address in the page (port {}).",
            opts.page_port
        ));
    } else {
        let (v4, v6): (Vec<&IpAddr>, Vec<&IpAddr>) = addrs.iter().partition(|a| a.is_ipv4());
        if !v4.is_empty() {
            let list: Vec<String> = v4.iter().map(|a| with_port(a, opts.page_port)).collect();
            say(format!(
                "Enter this machine's address in the page: {}",
                list.join(" or ")
            ));
        }
        if !v6.is_empty() {
            let list: Vec<String> = v6.iter().map(|a| with_port(a, opts.page_port)).collect();
            say(format!("  or over IPv6: {}", list.join(" or ")));
        }
        // Scanning connects over WebRTC, straight over the LAN; typing the
        // address connects over TCP, through Tailscale or a Wisp relay.
        let link = match &offer {
            Some((offer, ips)) => {
                qr::page_link(&opts.site, ips, opts.page_port, Some(&offer.qr_param()))
            }
            None => qr::page_link(&opts.site, &in_qr, opts.page_port, None),
        };
        if let Some(code) = qr::render(&link, console::colors()) {
            say("Or scan this with the iPhone's camera: it opens the page and connects:");
            print!("{code}");
            say(link);
        }
    }
    say("Waiting for the page… (Ctrl+C to quit)");

    thread::spawn(move || {
        for conn in pages.incoming() {
            let stream = match conn {
                Ok(p) => p,
                Err(e) => {
                    eprintln!("Accepting the page: {e}");
                    continue;
                }
            };
            let addr = |a: io::Result<std::net::SocketAddr>| {
                a.map(|a| net::unmap(a.ip()))
                    .unwrap_or(IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED))
            };
            let (local, from) = (addr(stream.local_addr()), addr(stream.peer_addr()));
            let conn = PageConn {
                stream,
                local,
                from,
                via: "TCP",
            };
            if conns.send(conn).is_err() {
                return;
            }
        }
    });

    for conn in pending_pages {
        say(format!("Page connected from {} ({}).", conn.from, conn.via));
        match session(conn.stream, conn.local, &devices, device_port, &pending) {
            Ok(()) => say("Pairing connection closed. Waiting for the page again."),
            Err(e) => say(format!("Session ended: {e}. Waiting for the page again.")),
        }
    }
}
