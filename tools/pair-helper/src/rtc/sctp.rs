//! The server side of an SCTP association (RFC 9260) over DTLS, with the one
//! data channel the page opens: negotiated, id 0, reliable and ordered, so
//! there is no DCEP and every message is delivered in TSN order. Enough of
//! SCTP for that and no more: the browser starts the association; we answer,
//! acknowledge what it sends, and resend what it hasn't acknowledged.

use std::collections::{BTreeMap, VecDeque};
use std::time::{Duration, Instant};

use super::util::{after, crc32c, random_bytes, random_u32};

const DATA: u8 = 0;
const INIT: u8 = 1;
const INIT_ACK: u8 = 2;
const SACK: u8 = 3;
const HEARTBEAT: u8 = 4;
const HEARTBEAT_ACK: u8 = 5;
const ABORT: u8 = 6;
const SHUTDOWN: u8 = 7;
const SHUTDOWN_ACK: u8 = 8;
const COOKIE_ECHO: u8 = 10;
const COOKIE_ACK: u8 = 11;
const SHUTDOWN_COMPLETE: u8 = 14;
const RE_CONFIG: u8 = 130;
const FORWARD_TSN: u8 = 192;

const STATE_COOKIE: u16 = 7;
/// WebRTC binary message; 57 and 56 are empty binary and string messages,
/// sent as one ignored byte.
const PPID_BINARY: u32 = 53;
const PPID_EMPTY: [u32; 2] = [56, 57];

/// Fits a DATA chunk, SCTP's header and DTLS's overhead in an IPv6 packet.
const MAX_PAYLOAD: usize = 1100;
const OUR_WINDOW: u32 = 1 << 20;
const RTO: Duration = Duration::from_secs(1);
const MAX_TRIES: u32 = 10;

#[derive(Debug, PartialEq)]
pub enum Event {
    /// A packet for DTLS to carry.
    Send(Vec<u8>),
    /// The channel is up.
    Open,
    /// A message on the channel.
    Message(Vec<u8>),
    Closed(String),
}

#[derive(PartialEq)]
enum State {
    Listen,
    Established,
    Closed,
}

struct Outstanding {
    tsn: u32,
    chunk: Vec<u8>,
    sent: Instant,
    tries: u32,
}

pub struct Sctp {
    state: State,
    ports: [u8; 4],
    my_tag: u32,
    peer_tag: u32,
    cookie: [u8; 16],
    init_ack: Vec<u8>,
    next_tsn: u32,
    ssn: u16,
    /// The last TSN received in order; what's after it, out of order.
    peer_cum: u32,
    early: BTreeMap<u32, (u8, u32, Vec<u8>)>,
    message: Vec<u8>,
    peer_window: u32,
    unacked: VecDeque<Outstanding>,
    queued: VecDeque<(u32, Vec<u8>)>,
}

fn chunk(kind: u8, flags: u8, value: &[u8]) -> Vec<u8> {
    let mut c = vec![kind, flags];
    c.extend_from_slice(&((4 + value.len()) as u16).to_be_bytes());
    c.extend_from_slice(value);
    c.resize(c.len().div_ceil(4) * 4, 0);
    c
}

fn u32_at(b: &[u8], i: usize) -> u32 {
    u32::from_be_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]])
}

impl Sctp {
    pub fn new() -> Sctp {
        Sctp {
            state: State::Listen,
            ports: [0x13, 0x88, 0x13, 0x88], // 5000 → 5000 until the INIT says
            my_tag: 0,
            peer_tag: 0,
            cookie: [0; 16],
            init_ack: Vec::new(),
            next_tsn: 0,
            ssn: 0,
            peer_cum: 0,
            early: BTreeMap::new(),
            message: Vec::new(),
            peer_window: 0,
            unacked: VecDeque::new(),
            queued: VecDeque::new(),
        }
    }

    fn packet(&self, chunks: &[u8]) -> Vec<u8> {
        let mut p = self.ports.to_vec();
        p.extend_from_slice(&self.peer_tag.to_be_bytes());
        p.extend_from_slice(&[0; 4]);
        p.extend_from_slice(chunks);
        let sum = crc32c(&p);
        // SCTP stores its CRC32c least significant byte first (RFC 9260 App. A).
        p[8..12].copy_from_slice(&sum.to_le_bytes());
        p
    }

    /// Handles one SCTP packet from the browser.
    pub fn handle(&mut self, p: &[u8], now: Instant) -> Vec<Event> {
        let mut events = Vec::new();
        if p.len() < 16 || self.state == State::Closed {
            return events;
        }
        let mut copy = p.to_vec();
        copy[8..12].fill(0);
        if crc32c(&copy).to_le_bytes() != p[8..12] {
            return events;
        }
        let tag = u32_at(p, 4);
        let mut replies = Vec::new();
        let mut got_data = false;
        let mut pos = 12;
        while pos + 4 <= p.len() {
            let kind = p[pos];
            let flags = p[pos + 1];
            let len = u16::from_be_bytes([p[pos + 2], p[pos + 3]]) as usize;
            if len < 4 || pos + len > p.len() {
                break;
            }
            let value = &p[pos + 4..pos + len];
            pos += len.div_ceil(4) * 4;
            if kind == INIT {
                if tag == 0 {
                    self.on_init(p, value, &mut events);
                }
                return events; // INIT comes alone
            }
            if tag != self.my_tag || self.my_tag == 0 {
                return events;
            }
            match kind {
                COOKIE_ECHO if value == self.cookie => {
                    replies.extend(chunk(COOKIE_ACK, 0, &[]));
                    if self.state == State::Listen {
                        self.state = State::Established;
                        events.push(Event::Open);
                    }
                }
                DATA if self.state == State::Established && value.len() > 12 => {
                    got_data = true;
                    let tsn = u32_at(value, 0);
                    let ppid = u32_at(value, 8);
                    self.on_data(flags, tsn, ppid, &value[12..], &mut events);
                }
                SACK if value.len() >= 12 => {
                    let cum = u32_at(value, 0);
                    self.peer_window = u32_at(value, 4);
                    while let Some(o) = self.unacked.front() {
                        if after(o.tsn, cum) {
                            break;
                        }
                        self.unacked.pop_front();
                    }
                }
                HEARTBEAT => replies.extend(chunk(HEARTBEAT_ACK, 0, value)),
                FORWARD_TSN if value.len() >= 4 => {
                    let cum = u32_at(value, 0);
                    if after(cum, self.peer_cum) {
                        self.peer_cum = cum;
                        self.early.retain(|&tsn, _| after(tsn, cum));
                        self.message.clear();
                        self.deliver(&mut events);
                    }
                    got_data = true;
                }
                ABORT => {
                    self.state = State::Closed;
                    events.push(Event::Closed("the browser aborted the association".into()));
                    return events;
                }
                SHUTDOWN => {
                    events.push(Event::Send(self.packet(&chunk(SHUTDOWN_ACK, 0, &[]))));
                    self.state = State::Closed;
                    events.push(Event::Closed("the page closed the connection".into()));
                    return events;
                }
                SHUTDOWN_COMPLETE => {
                    self.state = State::Closed;
                    events.push(Event::Closed("the page closed the connection".into()));
                    return events;
                }
                RE_CONFIG => {
                    // A stream reset: the page closed its channel.
                    self.state = State::Closed;
                    events.push(Event::Closed("the page closed the channel".into()));
                    return events;
                }
                _ => {} // ERROR, COOKIE_ACK, anything else: nothing to do
            }
        }
        if got_data {
            replies.extend(self.sack());
        }
        if !replies.is_empty() {
            events.push(Event::Send(self.packet(&replies)));
        }
        events.extend(self.flush(now));
        events
    }

    fn on_init(&mut self, p: &[u8], v: &[u8], events: &mut Vec<Event>) {
        if v.len() < 16 {
            return;
        }
        let initiate_tag = u32_at(v, 0);
        if initiate_tag == 0 {
            return;
        }
        if self.state == State::Listen && initiate_tag == self.peer_tag && !self.init_ack.is_empty()
        {
            // The browser didn't hear us: same answer.
            events.push(Event::Send(self.init_ack.clone()));
            return;
        }
        if self.state != State::Listen {
            return; // no restarts: the page connects again instead
        }
        self.ports = [p[2], p[3], p[0], p[1]];
        self.peer_tag = initiate_tag;
        self.peer_window = u32_at(v, 4);
        self.peer_cum = u32_at(v, 12).wrapping_sub(1);
        self.my_tag = loop {
            let t = random_u32();
            if t != 0 {
                break t;
            }
        };
        self.next_tsn = random_u32();
        self.cookie = random_bytes();

        let mut value = self.my_tag.to_be_bytes().to_vec();
        value.extend_from_slice(&OUR_WINDOW.to_be_bytes());
        value.extend_from_slice(&u16::MAX.to_be_bytes()); // outbound streams
        value.extend_from_slice(&u16::MAX.to_be_bytes()); // inbound streams
        value.extend_from_slice(&self.next_tsn.to_be_bytes());
        value.extend_from_slice(&STATE_COOKIE.to_be_bytes());
        value.extend_from_slice(&(4 + self.cookie.len() as u16).to_be_bytes());
        value.extend_from_slice(&self.cookie);
        self.init_ack = self.packet(&chunk(INIT_ACK, 0, &value));
        events.push(Event::Send(self.init_ack.clone()));
    }

    fn on_data(&mut self, flags: u8, tsn: u32, ppid: u32, data: &[u8], events: &mut Vec<Event>) {
        if !after(tsn, self.peer_cum) || self.early.len() > 4096 {
            return; // already have it, or too far ahead
        }
        self.early.insert(tsn, (flags, ppid, data.to_vec()));
        self.deliver(events);
    }

    fn deliver(&mut self, events: &mut Vec<Event>) {
        while let Some((flags, ppid, data)) = self.early.remove(&self.peer_cum.wrapping_add(1)) {
            self.peer_cum = self.peer_cum.wrapping_add(1);
            if flags & 2 != 0 {
                self.message.clear(); // B: a message begins
            }
            if !PPID_EMPTY.contains(&ppid) {
                self.message.extend_from_slice(&data);
            }
            if flags & 1 != 0 {
                events.push(Event::Message(std::mem::take(&mut self.message))); // E
            }
        }
    }

    fn sack(&self) -> Vec<u8> {
        // Gap blocks for what arrived early, as offsets from the cumulative TSN.
        let mut gaps: Vec<(u16, u16)> = Vec::new();
        for &tsn in self.early.keys() {
            let off = tsn.wrapping_sub(self.peer_cum);
            if off > u16::MAX as u32 {
                continue;
            }
            let off = off as u16;
            match gaps.last_mut() {
                Some((_, end)) if *end + 1 == off => *end = off,
                _ => gaps.push((off, off)),
            }
        }
        let mut v = self.peer_cum.to_be_bytes().to_vec();
        v.extend_from_slice(&OUR_WINDOW.to_be_bytes());
        v.extend_from_slice(&(gaps.len() as u16).to_be_bytes());
        v.extend_from_slice(&0u16.to_be_bytes());
        for (start, end) in gaps {
            v.extend_from_slice(&start.to_be_bytes());
            v.extend_from_slice(&end.to_be_bytes());
        }
        chunk(SACK, 0, &v)
    }

    /// Queues bytes for the page, as messages of at most `MAX_PAYLOAD`.
    pub fn send(&mut self, data: &[u8], now: Instant) -> Vec<Event> {
        if self.state != State::Established {
            return Vec::new();
        }
        for piece in data.chunks(MAX_PAYLOAD) {
            let mut v = self.next_tsn.to_be_bytes().to_vec();
            v.extend_from_slice(&0u16.to_be_bytes()); // stream 0
            v.extend_from_slice(&self.ssn.to_be_bytes());
            v.extend_from_slice(&PPID_BINARY.to_be_bytes());
            v.extend_from_slice(piece);
            self.queued
                .push_back((self.next_tsn, chunk(DATA, 0b11, &v))); // B and E
            self.next_tsn = self.next_tsn.wrapping_add(1);
            self.ssn = self.ssn.wrapping_add(1);
        }
        self.flush(now)
    }

    /// Sends what's queued, as far as the browser's window allows.
    fn flush(&mut self, now: Instant) -> Vec<Event> {
        let mut events = Vec::new();
        let in_flight = |u: &VecDeque<Outstanding>| u.iter().map(|o| o.chunk.len()).sum::<usize>();
        while let Some((tsn, c)) = self.queued.front() {
            if !self.unacked.is_empty()
                && in_flight(&self.unacked) + c.len() > self.peer_window as usize
            {
                break;
            }
            events.push(Event::Send(self.packet(c)));
            self.unacked.push_back(Outstanding {
                tsn: *tsn,
                chunk: c.clone(),
                sent: now,
                tries: 1,
            });
            self.queued.pop_front();
        }
        events
    }

    /// Resends what the browser hasn't acknowledged in time.
    pub fn tick(&mut self, now: Instant) -> Vec<Event> {
        let mut events = Vec::new();
        if self.state != State::Established {
            return events;
        }
        let mut resend = Vec::new();
        for o in self.unacked.iter_mut() {
            let wait = RTO * (1 << o.tries.min(4));
            if now.duration_since(o.sent) >= wait / 2 {
                o.sent = now;
                o.tries += 1;
                resend.push((o.tries, o.chunk.clone()));
            }
        }
        for (tries, c) in resend {
            if tries > MAX_TRIES {
                self.state = State::Closed;
                events.push(Event::Closed("the page stopped acknowledging".into()));
                return events;
            }
            events.push(Event::Send(self.packet(&c)));
        }
        events
    }

    /// An ABORT, for when we end the session.
    pub fn abort(&mut self) -> Option<Vec<u8>> {
        let was = std::mem::replace(&mut self.state, State::Closed);
        (was == State::Established).then(|| self.packet(&chunk(ABORT, 0, &[])))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A packet from the browser's side.
    fn from_browser(tag: u32, chunks: &[u8]) -> Vec<u8> {
        let mut p = vec![0x13, 0x88, 0x13, 0x88];
        p.extend_from_slice(&tag.to_be_bytes());
        p.extend_from_slice(&[0; 4]);
        p.extend_from_slice(chunks);
        let sum = crc32c(&p);
        p[8..12].copy_from_slice(&sum.to_le_bytes());
        p
    }

    fn sent(events: &[Event]) -> Vec<&Vec<u8>> {
        events
            .iter()
            .filter_map(|e| match e {
                Event::Send(p) => Some(p),
                _ => None,
            })
            .collect()
    }

    /// Runs the handshake; returns the association and our tag.
    fn established() -> (Sctp, u32) {
        let mut s = Sctp::new();
        let now = Instant::now();
        let mut init = 0xabcdu32.to_be_bytes().to_vec(); // initiate tag
        init.extend_from_slice(&(1u32 << 17).to_be_bytes());
        init.extend_from_slice(&[0xff, 0xff, 0xff, 0xff]);
        init.extend_from_slice(&1000u32.to_be_bytes()); // initial TSN
        let events = s.handle(&from_browser(0, &chunk(INIT, 0, &init)), now);
        let ack = sent(&events)[0].clone();
        assert_eq!(u32_at(&ack, 4), 0xabcd);
        assert_eq!(ack[12], INIT_ACK);
        let my_tag = u32_at(&ack, 16);
        let cookie = &ack[16 + 16 + 4..16 + 16 + 4 + 16];
        let events = s.handle(&from_browser(my_tag, &chunk(COOKIE_ECHO, 0, cookie)), now);
        assert!(events.contains(&Event::Open));
        assert_eq!(sent(&events)[0][12], COOKIE_ACK);
        (s, my_tag)
    }

    fn data(tsn: u32, flags: u8, payload: &[u8]) -> Vec<u8> {
        let mut v = tsn.to_be_bytes().to_vec();
        v.extend_from_slice(&[0, 0, 0, 0]);
        v.extend_from_slice(&PPID_BINARY.to_be_bytes());
        v.extend_from_slice(payload);
        chunk(DATA, flags, &v)
    }

    #[test]
    fn reassembles_messages_in_order() {
        let (mut s, tag) = established();
        let now = Instant::now();
        // The middle fragment arrives last.
        let e1 = s.handle(&from_browser(tag, &data(1000, 0b10, b"he")), now);
        assert!(!e1.iter().any(|e| matches!(e, Event::Message(_))));
        let e2 = s.handle(&from_browser(tag, &data(1002, 0b01, b"lo")), now);
        // The SACK reports the gap: cumulative 1000, block 2–2.
        let sack = sent(&e2)[0];
        assert_eq!(sack[12], SACK);
        assert_eq!(u32_at(sack, 16), 1000);
        assert_eq!(&sack[24..26], &[0, 1]);
        assert_eq!(&sack[28..32], &[0, 2, 0, 2]);
        let e3 = s.handle(&from_browser(tag, &data(1001, 0, b"l")), now);
        assert!(e3.contains(&Event::Message(b"hello".to_vec())));
        // Duplicates are acknowledged, not delivered twice.
        let e4 = s.handle(&from_browser(tag, &data(1001, 0, b"l")), now);
        assert!(!e4.iter().any(|e| matches!(e, Event::Message(_))));
    }

    #[test]
    fn resends_until_acknowledged() {
        let (mut s, tag) = established();
        let t0 = Instant::now();
        let out = s.send(&vec![7u8; 2500], t0);
        assert_eq!(sent(&out).len(), 3); // 1100 + 1100 + 300
        let first_tsn = u32_at(sent(&out)[0], 16);
        assert!(s.tick(t0 + Duration::from_millis(100)).is_empty());
        assert_eq!(sent(&s.tick(t0 + RTO * 2)).len(), 3);
        // Acknowledge all three.
        let mut sack = (first_tsn + 2).to_be_bytes().to_vec();
        sack.extend_from_slice(&(1u32 << 17).to_be_bytes());
        sack.extend_from_slice(&[0, 0, 0, 0]);
        s.handle(&from_browser(tag, &chunk(SACK, 0, &sack)), t0);
        assert!(s.tick(t0 + RTO * 10).is_empty());
    }

    #[test]
    fn rejects_bad_checksums_and_tags() {
        let (mut s, tag) = established();
        let now = Instant::now();
        let mut p = from_browser(tag, &data(1000, 0b11, b"x"));
        p[20] ^= 1;
        assert!(s.handle(&p, now).is_empty());
        assert!(
            s.handle(&from_browser(tag ^ 1, &data(1000, 0b11, b"x")), now)
                .is_empty()
        );
    }
}
