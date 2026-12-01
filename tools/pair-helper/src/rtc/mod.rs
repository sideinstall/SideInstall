//! The page's WebRTC link to the helper, straight over the LAN.
//!
//! Safari can't open a TCP connection, but it can open a WebRTC data
//! channel. The helper is an ICE-lite peer: its offer (address, port, ICE
//! ufrag and password, certificate fingerprint) travels in the QR code; the
//! page builds the offer from it, answers it, and checks in. The answer never
//! comes back and doesn't need to: an ICE-lite peer only answers checks, and
//! those are signed with our password; DTLS runs with the helper as server;
//! the data channel is pre-negotiated (id 0). On top of it runs the same link
//! as over TCP ("SIWH"…), so the rest of the helper doesn't care which it is:
//! each channel is handed over as a loopback TCP connection.
//!
//! In the QR code: `rtc=<ufrag>.<password>.<base64url SHA-256 of the cert>`,
//! next to `helper=` with the addresses (UDP on the same port as TCP).

pub mod cert;
mod dtls;
mod sctp;
mod stun;
pub mod util;

use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::net::{IpAddr, Shutdown, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::sync::Arc;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

use cert::Identity;
use util::{base64url, random_token};

/// Pages at once (each still being connected, or connected and queued).
const MAX_PEERS: usize = 8;
/// A page that checks in but never opens its channel.
const OPEN_TIMEOUT: Duration = Duration::from_secs(30);
/// Silence after which a page is gone. Browsers check in every few seconds
/// (ICE consent), also while the page plays its keep-alive in the background.
const SILENCE_TIMEOUT: Duration = Duration::from_secs(60);
const TICK: Duration = Duration::from_millis(200);

/// What goes in the QR code for the page to build our offer.
pub struct Offer {
    pub ufrag: String,
    pub pwd: String,
    pub fingerprint: [u8; 32],
}

impl Offer {
    pub fn qr_param(&self) -> String {
        format!(
            "{}.{}.{}",
            self.ufrag,
            self.pwd,
            base64url(&self.fingerprint)
        )
    }
}

/// A page connected, over TCP or WebRTC.
pub struct PageConn {
    pub stream: TcpStream,
    /// Our address the page reached.
    pub local: IpAddr,
    pub from: IpAddr,
    pub via: &'static str,
}

enum Msg {
    /// A datagram on socket `.0` from `.1`.
    Udp(usize, SocketAddr, Vec<u8>),
    /// From the session, for the page with this ufrag; `None`: it ended.
    Out(String, Option<Vec<u8>>),
}

struct Peer {
    /// Socket index and the page's address we answer to.
    path: (usize, SocketAddr),
    dtls: dtls::Dtls,
    sctp: sctp::Sctp,
    /// Our end of the session's loopback connection, once the channel is open.
    stream: Option<TcpStream>,
    born: Instant,
    seen: Instant,
}

struct Server {
    offer: Arc<Offer>,
    id: Arc<Identity>,
    sockets: Vec<UdpSocket>,
    peers: HashMap<String, Peer>,
    /// Which page each validated address belongs to.
    paths: HashMap<(usize, SocketAddr), String>,
    tx: Sender<Msg>,
    pages: Sender<PageConn>,
    loopback: TcpListener,
}

/// Listens for WebRTC pages on UDP `port` at each of `addrs`. Returns the
/// offer and the addresses it got; channels that open go to `pages`.
pub fn start(
    addrs: &[IpAddr],
    port: u16,
    pages: Sender<PageConn>,
) -> io::Result<(Offer, Vec<SocketAddr>)> {
    let mut sockets = Vec::new();
    for &a in addrs {
        match UdpSocket::bind(SocketAddr::new(a, port)) {
            Ok(s) => sockets.push(s),
            Err(e) => eprintln!("WebRTC on {a} port {port}: {e}"),
        }
    }
    if sockets.is_empty() {
        return Err(io::Error::other("no address to listen on"));
    }
    let bound = sockets.iter().filter_map(|s| s.local_addr().ok()).collect();
    let id = Identity::generate();
    let offer = Offer {
        ufrag: random_token(8),
        pwd: random_token(24),
        fingerprint: id.fingerprint,
    };
    let (tx, rx) = mpsc::channel();
    for (i, s) in sockets.iter().enumerate() {
        let (s, tx) = (s.try_clone()?, tx.clone());
        thread::spawn(move || {
            let mut buf = [0u8; 2048];
            loop {
                match s.recv_from(&mut buf) {
                    Ok((n, from)) => {
                        if tx.send(Msg::Udp(i, from, buf[..n].to_vec())).is_err() {
                            return;
                        }
                    }
                    // Windows reports an ICMP "port unreachable" for an earlier
                    // send as an error here; nothing to do but go on.
                    Err(_) => thread::sleep(Duration::from_millis(10)),
                }
            }
        });
    }
    let server = Server {
        offer: Arc::new(Offer {
            ufrag: offer.ufrag.clone(),
            pwd: offer.pwd.clone(),
            fingerprint: offer.fingerprint,
        }),
        id: Arc::new(id),
        sockets,
        peers: HashMap::new(),
        paths: HashMap::new(),
        tx,
        pages,
        loopback: TcpListener::bind("127.0.0.1:0")?,
    };
    thread::spawn(move || server.run(rx));
    Ok((offer, bound))
}

/// A connected pair of loopback TCP streams: (ours, the session's).
fn loopback_pair(listener: &TcpListener) -> io::Result<(TcpStream, TcpStream)> {
    let ours = TcpStream::connect(listener.local_addr()?)?;
    let me = ours.local_addr()?;
    loop {
        let (theirs, from) = listener.accept()?;
        if from == me {
            ours.set_nodelay(true)?;
            theirs.set_nodelay(true)?;
            return Ok((ours, theirs));
        }
        // Some other local program connected: not ours, drop it.
    }
}

impl Server {
    fn run(mut self, rx: mpsc::Receiver<Msg>) {
        let mut next_tick = Instant::now() + TICK;
        loop {
            let msg = rx.recv_timeout(next_tick.saturating_duration_since(Instant::now()));
            let now = Instant::now();
            match msg {
                Ok(Msg::Udp(i, from, data)) => self.on_datagram(i, from, &data, now),
                Ok(Msg::Out(ufrag, Some(data))) => self.send_to_page(&ufrag, &data, now),
                Ok(Msg::Out(ufrag, None)) => self.drop_peer(&ufrag),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            if now >= next_tick {
                next_tick = now + TICK;
                self.tick(now);
            }
        }
    }

    fn send(&self, (i, to): (usize, SocketAddr), data: &[u8]) {
        let _ = self.sockets[i].send_to(data, to);
    }

    fn on_datagram(&mut self, i: usize, from: SocketAddr, data: &[u8], now: Instant) {
        if stun::is_stun(data) {
            let Some(check) = stun::answer(data, &self.offer.ufrag, &self.offer.pwd, from) else {
                return;
            };
            self.send((i, from), &check.response);
            let ufrag = check.remote_ufrag;
            if !self.peers.contains_key(&ufrag) {
                if self.peers.len() >= MAX_PEERS {
                    let oldest = self
                        .peers
                        .iter()
                        .min_by_key(|(_, p)| p.seen)
                        .map(|(u, _)| u.clone());
                    if let Some(u) = oldest {
                        self.drop_peer(&u);
                    }
                }
                self.peers.insert(
                    ufrag.clone(),
                    Peer {
                        path: (i, from),
                        dtls: dtls::Dtls::new(self.id.clone()),
                        sctp: sctp::Sctp::new(),
                        stream: None,
                        born: now,
                        seen: now,
                    },
                );
            }
            let peer = self.peers.get_mut(&ufrag).unwrap();
            peer.seen = now;
            if check.nominated {
                peer.path = (i, from);
            }
            self.paths.insert((i, from), ufrag);
            return;
        }
        if !(20..=63).contains(&data[0]) {
            return;
        }
        // DTLS, only from an address that passed a check.
        let Some(ufrag) = self.paths.get(&(i, from)).cloned() else {
            return;
        };
        let Some(peer) = self.peers.get_mut(&ufrag) else {
            return;
        };
        peer.seen = now;
        peer.path = (i, from);
        let events = peer.dtls.handle(data);
        for e in events {
            match e {
                dtls::Event::Send(d) => self.send((i, from), &d),
                dtls::Event::Connected => {}
                dtls::Event::Data(packet) => {
                    let events = match self.peers.get_mut(&ufrag) {
                        Some(p) => p.sctp.handle(&packet, now),
                        None => return,
                    };
                    self.on_sctp(&ufrag, events);
                }
                dtls::Event::Closed(_) => {
                    self.drop_peer(&ufrag);
                    return;
                }
            }
        }
    }

    fn on_sctp(&mut self, ufrag: &str, events: Vec<sctp::Event>) {
        for e in events {
            let Some(peer) = self.peers.get_mut(ufrag) else {
                return;
            };
            match e {
                sctp::Event::Send(packet) => {
                    if let Some(record) = peer.dtls.send(&packet) {
                        let path = peer.path;
                        self.send(path, &record);
                    }
                }
                sctp::Event::Open => {
                    let local = self.sockets[peer.path.0]
                        .local_addr()
                        .map(|a| a.ip())
                        .unwrap_or(IpAddr::from([0, 0, 0, 0]));
                    let from = peer.path.1.ip();
                    let Ok((ours, theirs)) = loopback_pair(&self.loopback) else {
                        self.drop_peer(ufrag);
                        return;
                    };
                    if let Ok(mut reader) = ours.try_clone() {
                        let (tx, ufrag) = (self.tx.clone(), ufrag.to_string());
                        thread::spawn(move || {
                            let mut buf = vec![0u8; 16 * 1024];
                            loop {
                                match reader.read(&mut buf) {
                                    Ok(0) | Err(_) => break,
                                    Ok(n) => {
                                        let msg = Msg::Out(ufrag.clone(), Some(buf[..n].to_vec()));
                                        if tx.send(msg).is_err() {
                                            return;
                                        }
                                    }
                                }
                            }
                            let _ = tx.send(Msg::Out(ufrag, None));
                        });
                    }
                    peer.stream = Some(ours);
                    let conn = PageConn {
                        stream: theirs,
                        local,
                        from,
                        via: "WebRTC",
                    };
                    if self.pages.send(conn).is_err() {
                        self.drop_peer(ufrag);
                        return;
                    }
                }
                sctp::Event::Message(m) => {
                    let ok = match peer.stream.as_mut() {
                        Some(s) => s.write_all(&m).is_ok(),
                        None => true,
                    };
                    if !ok {
                        self.drop_peer(ufrag);
                        return;
                    }
                }
                sctp::Event::Closed(_) => {
                    self.drop_peer(ufrag);
                    return;
                }
            }
        }
    }

    fn send_to_page(&mut self, ufrag: &str, data: &[u8], now: Instant) {
        let Some(peer) = self.peers.get_mut(ufrag) else {
            return;
        };
        let events = peer.sctp.send(data, now);
        self.on_sctp(ufrag, events);
    }

    fn tick(&mut self, now: Instant) {
        let ufrags: Vec<String> = self.peers.keys().cloned().collect();
        for u in ufrags {
            let Some(peer) = self.peers.get_mut(&u) else {
                continue;
            };
            let gone = now.duration_since(peer.seen) > SILENCE_TIMEOUT
                || (peer.stream.is_none() && now.duration_since(peer.born) > OPEN_TIMEOUT);
            if gone {
                self.drop_peer(&u);
                continue;
            }
            let events = peer.sctp.tick(now);
            self.on_sctp(&u, events);
        }
    }

    /// Ends a page's connection: tells the browser, and ends the session's
    /// side so the session sees the page leave.
    fn drop_peer(&mut self, ufrag: &str) {
        let Some(mut peer) = self.peers.remove(ufrag) else {
            return;
        };
        self.paths.retain(|_, u| u != ufrag);
        if let Some(record) = peer.sctp.abort().and_then(|abort| peer.dtls.send(&abort)) {
            self.send(peer.path, &record);
        }
        if let Some(record) = peer.dtls.close_notify() {
            self.send(peer.path, &record);
        }
        if let Some(s) = peer.stream.take() {
            let _ = s.shutdown(Shutdown::Both);
        }
    }
}

#[cfg(all(test, not(windows)))]
mod tests {
    //! Against a real WebRTC stack (str0m) playing the browser.

    use super::*;
    use std::net::Ipv4Addr;
    use str0m::channel::ChannelConfig;
    use str0m::net::{Protocol, Receive};
    use str0m::{Candidate, Event, IceConnectionState, Input, Output, Rtc};

    struct Browser {
        rtc: Rtc,
        socket: UdpSocket,
        channel: str0m::channel::ChannelId,
        received: Vec<u8>,
        open: bool,
    }

    impl Browser {
        /// Connects the way the page does: our offer, a channel with id 0.
        fn new(offer: &Offer, helper: SocketAddr) -> Browser {
            let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
            socket
                .set_read_timeout(Some(Duration::from_millis(5)))
                .unwrap();
            let mut rtc = Rtc::new(Instant::now());
            let local = Candidate::host(socket.local_addr().unwrap(), "udp").unwrap();
            rtc.add_local_candidate(local);
            rtc.add_remote_candidate(Candidate::host(helper, "udp").unwrap());
            let mut api = rtc.direct_api();
            api.set_remote_ice_credentials(str0m::IceCreds {
                ufrag: offer.ufrag.clone(),
                pass: offer.pwd.clone(),
            });
            api.set_remote_fingerprint(str0m::crypto::Fingerprint {
                hash_func: "sha-256".into(),
                bytes: offer.fingerprint.to_vec(),
            });
            api.set_ice_controlling(true);
            api.start_dtls(true).unwrap();
            api.start_sctp(true);
            let channel = api.create_data_channel(ChannelConfig {
                negotiated: Some(0),
                label: "siw".into(),
                ..Default::default()
            });
            Browser {
                rtc,
                socket,
                channel,
                received: Vec::new(),
                open: false,
            }
        }

        /// Runs the stack for a while.
        fn pump(&mut self, for_: Duration) {
            let end = Instant::now() + for_;
            let mut buf = [0u8; 2048];
            while Instant::now() < end {
                loop {
                    match self.rtc.poll_output().unwrap() {
                        Output::Transmit(t) => {
                            self.socket.send_to(&t.contents, t.destination).unwrap();
                        }
                        Output::Event(Event::ChannelOpen(..)) => self.open = true,
                        Output::Event(Event::ChannelData(d)) => self.received.extend(d.data),
                        Output::Event(Event::IceConnectionStateChange(
                            IceConnectionState::Disconnected,
                        )) => panic!("ICE failed"),
                        Output::Event(_) => {}
                        Output::Timeout(_) => break,
                    }
                }
                let input = match self.socket.recv_from(&mut buf) {
                    Ok((n, from)) => {
                        let to = self.socket.local_addr().unwrap();
                        Input::Receive(
                            Instant::now(),
                            Receive::new(Protocol::Udp, from, to, &buf[..n]).unwrap(),
                        )
                    }
                    Err(_) => Input::Timeout(Instant::now()),
                };
                self.rtc.handle_input(input).unwrap();
            }
        }
    }

    #[test]
    fn a_browser_stack_connects_and_talks() {
        let (pages_tx, pages) = mpsc::channel();
        let (offer, bound) = start(&[IpAddr::V4(Ipv4Addr::LOCALHOST)], 0, pages_tx).unwrap();
        let mut b = Browser::new(&offer, bound[0]);
        let start_time = Instant::now();
        let conn = loop {
            b.pump(Duration::from_millis(20));
            if let Ok(c) = pages.try_recv() {
                break c;
            }
            assert!(start_time.elapsed() < Duration::from_secs(10), "no channel");
        };
        assert_eq!(conn.via, "WebRTC");
        assert_eq!(conn.local, IpAddr::V4(Ipv4Addr::LOCALHOST));
        while !b.open {
            b.pump(Duration::from_millis(20));
        }

        // Page → helper, more than one SCTP packet's worth.
        let big: Vec<u8> = (0..5000u32).map(|i| i as u8).collect();
        assert!(b.rtc.channel(b.channel).unwrap().write(true, &big).unwrap());
        let mut session = conn.stream;
        session
            .set_read_timeout(Some(Duration::from_millis(5)))
            .unwrap();
        let mut got = Vec::new();
        let mut buf = [0u8; 8192];
        while got.len() < big.len() {
            b.pump(Duration::from_millis(10));
            if let Ok(n) = session.read(&mut buf) {
                got.extend_from_slice(&buf[..n]);
            }
            assert!(
                start_time.elapsed() < Duration::from_secs(20),
                "page → helper stalled"
            );
        }
        assert_eq!(got, big);

        // Helper → page.
        let back: Vec<u8> = (0..7000u32).map(|i| (i * 7) as u8).collect();
        session.write_all(&back).unwrap();
        while b.received.len() < back.len() {
            b.pump(Duration::from_millis(10));
            assert!(
                start_time.elapsed() < Duration::from_secs(30),
                "helper → page stalled"
            );
        }
        assert_eq!(b.received, back);

        // The session ending closes the page's side.
        drop(session);
        b.pump(Duration::from_millis(300));
    }

    #[test]
    fn the_offer_fits_in_the_link() {
        let (tx, _rx) = mpsc::channel();
        let (offer, _) = start(&[IpAddr::V4(Ipv4Addr::LOCALHOST)], 0, tx).unwrap();
        let p = offer.qr_param();
        let parts: Vec<&str> = p.split('.').collect();
        assert_eq!(parts.len(), 3);
        assert_eq!(
            (parts[0].len(), parts[1].len(), parts[2].len()),
            (8, 24, 43)
        );
    }
}
