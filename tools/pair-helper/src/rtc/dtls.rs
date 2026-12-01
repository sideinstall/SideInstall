//! A DTLS 1.2 server (RFC 6347) with just what a browser's WebRTC client
//! needs: TLS_ECDHE_ECDSA_WITH_AES_128_GCM_SHA256 on P-256, the extended
//! master secret when offered, no client certificate, no session resumption,
//! no renegotiation. The browser checks our certificate against the
//! fingerprint from the QR code; we don't ask for its certificate (we would
//! have nothing to check it against: the page's answer never comes back).
//! Who may talk to us was already settled by ICE, with the password from the
//! QR code.

use std::sync::Arc;

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes128Gcm, Nonce};
use hmac::{Hmac, Mac};
use p256::PublicKey;
use p256::ecdh::EphemeralSecret;
use p256::ecdsa::DerSignature;
use p256::ecdsa::signature::Signer;
use p256::elliptic_curve::sec1::ToEncodedPoint;
use rand_core::OsRng;
use sha2::{Digest, Sha256};

use super::cert::Identity;
use super::util::random_bytes;

const VERSION: [u8; 2] = [0xfe, 0xfd];
const CHANGE_CIPHER_SPEC: u8 = 20;
const ALERT: u8 = 21;
const HANDSHAKE: u8 = 22;
const APPLICATION_DATA: u8 = 23;

const CLIENT_HELLO: u8 = 1;
const SERVER_HELLO: u8 = 2;
const CERTIFICATE: u8 = 11;
const SERVER_KEY_EXCHANGE: u8 = 12;
const SERVER_HELLO_DONE: u8 = 14;
const CLIENT_KEY_EXCHANGE: u8 = 16;
const FINISHED: u8 = 20;

/// TLS_ECDHE_ECDSA_WITH_AES_128_GCM_SHA256
const SUITE: [u8; 2] = [0xc0, 0x2b];
const SECP256R1: u16 = 23;
const EXTENDED_MASTER_SECRET: u16 = 0x0017;
const RENEGOTIATION_INFO: u16 = 0xff01;
const EC_POINT_FORMATS: u16 = 0x000b;
const USE_SRTP: u16 = 0x000e;

#[derive(Debug, PartialEq)]
pub enum Event {
    /// A datagram for the browser.
    Send(Vec<u8>),
    /// The handshake finished.
    Connected,
    /// Application data (SCTP packets).
    Data(Vec<u8>),
    Closed(String),
}

#[derive(PartialEq)]
enum Stage {
    Hello,
    KeyExchange,
    Finished,
    Connected,
    Closed,
}

struct Keys {
    client: Aes128Gcm,
    server: Aes128Gcm,
    client_iv: [u8; 4],
    server_iv: [u8; 4],
}

/// A client handshake message arriving in fragments.
struct Partial {
    kind: u8,
    seq: u16,
    body: Vec<u8>,
    have: Vec<bool>,
}

pub struct Dtls {
    id: Arc<Identity>,
    stage: Stage,
    client_random: [u8; 32],
    server_random: [u8; 32],
    /// Every handshake message so far, as if sent unfragmented (RFC 6347 §4.2.6).
    transcript: Vec<u8>,
    secret: Option<EphemeralSecret>,
    extended_master_secret: bool,
    master: [u8; 48],
    keys: Option<Keys>,
    /// Our next record sequence numbers in epochs 0 and 1.
    seq: [u64; 2],
    /// The client's next handshake message_seq; ours.
    client_seq: u16,
    server_seq: u16,
    partial: Option<Partial>,
    /// Our last flight, sent again when the client repeats its own.
    flight: Vec<u8>,
}

fn u16_at(b: &[u8], i: usize) -> Option<u16> {
    Some(u16::from_be_bytes([*b.get(i)?, *b.get(i + 1)?]))
}

fn u24_at(b: &[u8], i: usize) -> Option<usize> {
    Some((*b.get(i)? as usize) << 16 | (*b.get(i + 1)? as usize) << 8 | *b.get(i + 2)? as usize)
}

fn u24(n: usize) -> [u8; 3] {
    [(n >> 16) as u8, (n >> 8) as u8, n as u8]
}

/// The TLS 1.2 PRF with SHA-256 (RFC 5246 §5).
fn prf(secret: &[u8], label: &[u8], seed: &[u8], out: &mut [u8]) {
    let hmac = |parts: &[&[u8]]| {
        let mut m = <Hmac<Sha256> as Mac>::new_from_slice(secret).expect("HMAC takes any key");
        for p in parts {
            m.update(p);
        }
        m.finalize().into_bytes()
    };
    let mut a = hmac(&[label, seed]);
    for chunk in out.chunks_mut(32) {
        let block = hmac(&[&a, label, seed]);
        chunk.copy_from_slice(&block[..chunk.len()]);
        a = hmac(&[&a]);
    }
}

struct ClientHello {
    random: [u8; 32],
    extended_master_secret: bool,
    srtp_profile: Option<[u8; 2]>,
}

fn parse_client_hello(b: &[u8]) -> Result<ClientHello, &'static str> {
    let bad = "malformed ClientHello";
    let random: [u8; 32] = b.get(2..34).ok_or(bad)?.try_into().unwrap();
    let mut pos = 34;
    pos += 1 + *b.get(pos).ok_or(bad)? as usize; // session id
    pos += 1 + *b.get(pos).ok_or(bad)? as usize; // cookie
    let n = u16_at(b, pos).ok_or(bad)? as usize;
    let suites = b.get(pos + 2..pos + 2 + n).ok_or(bad)?;
    if !suites.chunks(2).any(|s| s == SUITE) {
        return Err("the browser offered no cipher suite this helper has");
    }
    pos += 2 + n;
    pos += 1 + *b.get(pos).ok_or(bad)? as usize; // compression methods
    let mut hello = ClientHello {
        random,
        extended_master_secret: false,
        srtp_profile: None,
    };
    let Some(n) = u16_at(b, pos) else {
        return Ok(hello); // no extensions
    };
    let mut ext = b.get(pos + 2..pos + 2 + n as usize).ok_or(bad)?;
    while ext.len() >= 4 {
        let kind = u16_at(ext, 0).unwrap();
        let len = u16_at(ext, 2).unwrap() as usize;
        let data = ext.get(4..4 + len).ok_or(bad)?;
        match kind {
            EXTENDED_MASTER_SECRET => hello.extended_master_secret = true,
            USE_SRTP => {
                // We carry no media, but answering keeps every browser happy.
                hello.srtp_profile = data.get(2..4).map(|p| [p[0], p[1]]);
            }
            _ => {}
        }
        ext = &ext[4 + len..];
    }
    Ok(hello)
}

impl Dtls {
    pub fn new(id: Arc<Identity>) -> Dtls {
        Dtls {
            id,
            stage: Stage::Hello,
            client_random: [0; 32],
            server_random: random_bytes(),
            transcript: Vec::new(),
            secret: None,
            extended_master_secret: false,
            master: [0; 48],
            keys: None,
            seq: [0, 0],
            client_seq: 0,
            server_seq: 0,
            partial: None,
            flight: Vec::new(),
        }
    }

    /// Handles one datagram from the browser.
    pub fn handle(&mut self, d: &[u8]) -> Vec<Event> {
        let mut events = Vec::new();
        let mut repeat_flight = false;
        let mut pos = 0;
        while pos + 13 <= d.len() && self.stage != Stage::Closed {
            let kind = d[pos];
            let epoch = u16_at(d, pos + 3).unwrap();
            let seq8: [u8; 8] = d[pos + 3..pos + 11].try_into().unwrap();
            let len = u16_at(d, pos + 11).unwrap() as usize;
            let Some(body) = d.get(pos + 13..pos + 13 + len) else {
                break;
            };
            pos += 13 + len;
            let plain = match epoch {
                0 => body.to_vec(),
                1 => match self.open(kind, &seq8, body) {
                    Some(p) => p,
                    None => continue, // not ours, or damaged: drop it (RFC 6347 §4.1.2.7)
                },
                _ => continue,
            };
            match kind {
                HANDSHAKE => self.on_handshake(&plain, &mut events, &mut repeat_flight),
                ALERT => {
                    if plain.len() >= 2 && (plain[0] == 2 || plain[1] == 0) {
                        self.close(
                            &mut events,
                            format!("the browser ended DTLS (alert {})", plain[1]),
                        );
                    }
                }
                APPLICATION_DATA if epoch == 1 && self.stage == Stage::Connected => {
                    events.push(Event::Data(plain));
                }
                _ => {} // ChangeCipherSpec: the Finished that follows says it all
            }
        }
        if repeat_flight && !self.flight.is_empty() && self.stage != Stage::Closed {
            events.push(Event::Send(self.flight.clone()));
        }
        events
    }

    fn close(&mut self, events: &mut Vec<Event>, why: String) {
        self.stage = Stage::Closed;
        events.push(Event::Closed(why));
    }

    fn fail(&mut self, events: &mut Vec<Event>, alert: u8, why: &str) {
        let record = if self.keys.is_some() {
            self.seal(ALERT, &[2, alert])
        } else {
            self.plain_record(ALERT, &[2, alert])
        };
        events.push(Event::Send(record));
        self.close(events, why.to_string());
    }

    fn on_handshake(&mut self, mut r: &[u8], events: &mut Vec<Event>, repeat: &mut bool) {
        while r.len() >= 12 && self.stage != Stage::Closed {
            let kind = r[0];
            let total = u24_at(r, 1).unwrap();
            let seq = u16_at(r, 4).unwrap();
            let offset = u24_at(r, 6).unwrap();
            let len = u24_at(r, 9).unwrap();
            let Some(fragment) = r.get(12..12 + len) else {
                return;
            };
            r = &r[12 + len..];
            if seq < self.client_seq {
                // The client didn't hear our answer to its last flight.
                if kind == CLIENT_HELLO || kind == FINISHED {
                    *repeat = true;
                }
                continue;
            }
            if seq > self.client_seq || offset + len > total || total > 16 * 1024 {
                continue; // it will come again, in order
            }
            let complete = if offset == 0 && len == total {
                Some(fragment.to_vec())
            } else {
                let p = self.partial.get_or_insert_with(|| Partial {
                    kind,
                    seq,
                    body: vec![0; total],
                    have: vec![false; total],
                });
                if p.kind != kind || p.seq != seq || p.body.len() != total {
                    continue;
                }
                p.body[offset..offset + len].copy_from_slice(fragment);
                p.have[offset..offset + len].fill(true);
                if p.have.iter().all(|&h| h) {
                    self.partial.take().map(|p| p.body)
                } else {
                    None
                }
            };
            if let Some(body) = complete {
                self.client_seq += 1;
                self.on_message(kind, seq, &body, events);
            }
        }
    }

    /// A handshake message as the transcript has it: header with the whole
    /// message as one fragment.
    fn message(kind: u8, seq: u16, body: &[u8]) -> Vec<u8> {
        let mut m = vec![kind];
        m.extend_from_slice(&u24(body.len()));
        m.extend_from_slice(&seq.to_be_bytes());
        m.extend_from_slice(&[0, 0, 0]);
        m.extend_from_slice(&u24(body.len()));
        m.extend_from_slice(body);
        m
    }

    fn on_message(&mut self, kind: u8, seq: u16, body: &[u8], events: &mut Vec<Event>) {
        let message = Self::message(kind, seq, body);
        match (&self.stage, kind) {
            (Stage::Hello, CLIENT_HELLO) => match parse_client_hello(body) {
                Ok(hello) => {
                    self.transcript.extend_from_slice(&message);
                    self.server_flight(&hello);
                    events.push(Event::Send(self.flight.clone()));
                    self.stage = Stage::KeyExchange;
                }
                Err(why) => self.fail(events, 40, why), // handshake_failure
            },
            (Stage::KeyExchange, CLIENT_KEY_EXCHANGE) => {
                self.transcript.extend_from_slice(&message);
                if let Err(why) = self.derive_keys(body) {
                    self.fail(events, 47, why); // illegal_parameter
                    return;
                }
                self.stage = Stage::Finished;
            }
            (Stage::Finished, FINISHED) => {
                let mut expected = [0u8; 12];
                let hash = Sha256::digest(&self.transcript);
                prf(&self.master, b"client finished", &hash, &mut expected);
                if body != expected {
                    self.fail(events, 51, "the browser's Finished didn't match"); // decrypt_error
                    return;
                }
                self.transcript.extend_from_slice(&message);
                let hash = Sha256::digest(&self.transcript);
                let mut verify = [0u8; 12];
                prf(&self.master, b"server finished", &hash, &mut verify);
                let finished = Self::message(FINISHED, self.server_seq, &verify);
                self.server_seq += 1;
                let mut flight = self.plain_record(CHANGE_CIPHER_SPEC, &[1]);
                flight.extend(self.seal(HANDSHAKE, &finished));
                self.flight = flight;
                events.push(Event::Send(self.flight.clone()));
                self.stage = Stage::Connected;
                events.push(Event::Connected);
            }
            _ => self.fail(events, 10, "unexpected DTLS handshake message"), // unexpected_message
        }
    }

    fn server_flight(&mut self, hello: &ClientHello) {
        self.client_random = hello.random;
        self.extended_master_secret = hello.extended_master_secret;

        let mut ext = Vec::new();
        let mut add = |kind: u16, data: &[u8]| {
            ext.extend_from_slice(&kind.to_be_bytes());
            ext.extend_from_slice(&(data.len() as u16).to_be_bytes());
            ext.extend_from_slice(data);
        };
        add(RENEGOTIATION_INFO, &[0]);
        if hello.extended_master_secret {
            add(EXTENDED_MASTER_SECRET, &[]);
        }
        add(EC_POINT_FORMATS, &[1, 0]);
        if let Some(p) = hello.srtp_profile {
            add(USE_SRTP, &[0, 2, p[0], p[1], 0]);
        }
        let mut server_hello = VERSION.to_vec();
        server_hello.extend_from_slice(&self.server_random);
        server_hello.push(0); // no session id: no resumption
        server_hello.extend_from_slice(&SUITE);
        server_hello.push(0); // no compression
        server_hello.extend_from_slice(&(ext.len() as u16).to_be_bytes());
        server_hello.extend_from_slice(&ext);

        let cert = &self.id.cert;
        let mut certificate = u24(cert.len() + 3).to_vec();
        certificate.extend_from_slice(&u24(cert.len()));
        certificate.extend_from_slice(cert);

        let secret = EphemeralSecret::random(&mut OsRng);
        let point = secret.public_key().to_encoded_point(false);
        self.secret = Some(secret);
        let mut params = vec![3]; // named_curve
        params.extend_from_slice(&SECP256R1.to_be_bytes());
        params.push(point.len() as u8);
        params.extend_from_slice(point.as_bytes());
        let signed = [&self.client_random[..], &self.server_random, &params].concat();
        let signature: DerSignature = self.id.key.sign(&signed);
        let mut key_exchange = params;
        key_exchange.extend_from_slice(&[4, 3]); // ecdsa_secp256r1_sha256
        key_exchange.extend_from_slice(&(signature.as_bytes().len() as u16).to_be_bytes());
        key_exchange.extend_from_slice(signature.as_bytes());

        let mut flight = Vec::new();
        for (kind, body) in [
            (SERVER_HELLO, server_hello),
            (CERTIFICATE, certificate),
            (SERVER_KEY_EXCHANGE, key_exchange),
            (SERVER_HELLO_DONE, Vec::new()),
        ] {
            let m = Self::message(kind, self.server_seq, &body);
            self.server_seq += 1;
            self.transcript.extend_from_slice(&m);
            flight.extend(self.plain_record(HANDSHAKE, &m));
        }
        self.flight = flight;
    }

    fn derive_keys(&mut self, body: &[u8]) -> Result<(), &'static str> {
        let n = *body.first().ok_or("empty ClientKeyExchange")? as usize;
        let point = body.get(1..1 + n).ok_or("short ClientKeyExchange")?;
        let theirs = PublicKey::from_sec1_bytes(point).map_err(|_| "bad ECDH public key")?;
        let secret = self.secret.take().ok_or("no ECDH secret")?;
        let shared = secret.diffie_hellman(&theirs);
        let premaster = shared.raw_secret_bytes();
        if self.extended_master_secret {
            let hash = Sha256::digest(&self.transcript);
            prf(
                premaster,
                b"extended master secret",
                &hash,
                &mut self.master,
            );
        } else {
            let seed = [self.client_random, self.server_random].concat();
            prf(premaster, b"master secret", &seed, &mut self.master);
        }
        let mut block = [0u8; 40];
        let seed = [self.server_random, self.client_random].concat();
        prf(&self.master, b"key expansion", &seed, &mut block);
        self.keys = Some(Keys {
            client: Aes128Gcm::new_from_slice(&block[0..16]).unwrap(),
            server: Aes128Gcm::new_from_slice(&block[16..32]).unwrap(),
            client_iv: block[32..36].try_into().unwrap(),
            server_iv: block[36..40].try_into().unwrap(),
        });
        Ok(())
    }

    fn header(kind: u8, seq8: &[u8; 8], len: usize) -> Vec<u8> {
        let mut h = vec![kind];
        h.extend_from_slice(&VERSION);
        h.extend_from_slice(seq8);
        h.extend_from_slice(&(len as u16).to_be_bytes());
        h
    }

    fn next_seq8(&mut self, epoch: usize) -> [u8; 8] {
        let n = self.seq[epoch];
        self.seq[epoch] += 1;
        let mut s = n.to_be_bytes();
        s[0..2].copy_from_slice(&(epoch as u16).to_be_bytes());
        s
    }

    fn plain_record(&mut self, kind: u8, body: &[u8]) -> Vec<u8> {
        let seq8 = self.next_seq8(0);
        let mut r = Self::header(kind, &seq8, body.len());
        r.extend_from_slice(body);
        r
    }

    /// An epoch 1 record: AES-128-GCM, the record's epoch and sequence number
    /// as the explicit nonce (RFC 5288).
    fn seal(&mut self, kind: u8, plain: &[u8]) -> Vec<u8> {
        let seq8 = self.next_seq8(1);
        let keys = self.keys.as_ref().expect("keys before epoch 1");
        let nonce = [&keys.server_iv[..], &seq8].concat();
        let aad = [
            &seq8[..],
            &[kind],
            &VERSION,
            &(plain.len() as u16).to_be_bytes(),
        ]
        .concat();
        let sealed = keys
            .server
            .encrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: plain,
                    aad: &aad,
                },
            )
            .expect("AES-GCM seals any length we send");
        let mut r = Self::header(kind, &seq8, 8 + sealed.len());
        r.extend_from_slice(&seq8);
        r.extend_from_slice(&sealed);
        r
    }

    fn open(&self, kind: u8, seq8: &[u8; 8], body: &[u8]) -> Option<Vec<u8>> {
        let keys = self.keys.as_ref()?;
        if body.len() < 8 + 16 {
            return None;
        }
        let nonce = [&keys.client_iv[..], &body[..8]].concat();
        let len = (body.len() - 8 - 16) as u16;
        let aad = [&seq8[..], &[kind], &VERSION, &len.to_be_bytes()].concat();
        keys.client
            .decrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: &body[8..],
                    aad: &aad,
                },
            )
            .ok()
    }

    /// Wraps application data (SCTP packets) for the browser.
    pub fn send(&mut self, data: &[u8]) -> Option<Vec<u8>> {
        (self.stage == Stage::Connected).then(|| self.seal(APPLICATION_DATA, data))
    }

    /// A close_notify alert, when connected.
    pub fn close_notify(&mut self) -> Option<Vec<u8>> {
        let record = (self.stage == Stage::Connected).then(|| self.seal(ALERT, &[1, 0]));
        self.stage = Stage::Closed;
        record
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prf_matches_a_known_vector() {
        // From the TLS 1.2 PRF test vectors (SHA-256), first 32 bytes.
        let secret = [
            0x9b, 0xbe, 0x43, 0x6b, 0xa9, 0x40, 0xf0, 0x17, 0xb1, 0x76, 0x52, 0x84, 0x9a, 0x71,
            0xdb, 0x35,
        ];
        let seed = [
            0xa0, 0xba, 0x9f, 0x93, 0x6c, 0xda, 0x31, 0x18, 0x27, 0xa6, 0xf7, 0x96, 0xff, 0xd5,
            0x19, 0x8c,
        ];
        let mut out = [0u8; 32];
        prf(&secret, b"test label", &seed, &mut out);
        assert_eq!(
            out,
            [
                0xe3, 0xf2, 0x29, 0xba, 0x72, 0x7b, 0xe1, 0x7b, 0x8d, 0x12, 0x26, 0x20, 0x55, 0x7c,
                0xd4, 0x53, 0xc2, 0xaa, 0xb2, 0x1d, 0x07, 0xc3, 0xd4, 0x95, 0x32, 0x9b, 0x52, 0xd4,
                0xe6, 0x1e, 0xdb, 0x5a
            ]
        );
    }

    #[test]
    fn refuses_a_hello_without_our_cipher_suite() {
        let mut d = Dtls::new(Arc::new(Identity::generate()));
        let mut body = VERSION.to_vec();
        body.extend_from_slice(&[7; 32]);
        body.extend_from_slice(&[0, 0, 0, 2, 0x00, 0x2f, 1, 0]); // only RSA AES128-SHA
        let m = Dtls::message(CLIENT_HELLO, 0, &body);
        let mut record = Dtls::header(HANDSHAKE, &[0; 8], m.len());
        record.extend_from_slice(&m);
        let events = d.handle(&record);
        assert!(matches!(events.last(), Some(Event::Closed(_))));
    }
}
