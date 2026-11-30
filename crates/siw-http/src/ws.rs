// Adapted from BariStore (MIT), src/http.rs (websocket)

//! A minimal WebSocket client (RFC 6455) over our own TCP/TLS: what anisette
//! v3 provisioning (`/v3/provisioning_session`) needs. Text and binary
//! messages, fragmented messages, pings answered, close echoed.

use base64::{Engine, engine::general_purpose::STANDARD as B64};
use sha1::{Digest, Sha1};

use crate::Error;
use crate::h1::{Conn, Head};
use crate::time::random_bytes;
use crate::url::Url;

const GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
/// Anisette messages are a few KB; refuse anything absurd.
const MAX_MESSAGE: u64 = 16 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Message {
    Text(String),
    Binary(Vec<u8>),
}

pub struct WebSocket {
    conn: Conn,
    closed: bool,
}

/// Sec-WebSocket-Accept for `key`.
pub(crate) fn accept_key(key: &str) -> String {
    B64.encode(Sha1::digest(format!("{key}{GUID}").as_bytes()))
}

/// One frame from the client: always masked.
pub(crate) fn encode_frame(opcode: u8, payload: &[u8], mask: [u8; 4]) -> Vec<u8> {
    let mut f = Vec::with_capacity(payload.len() + 14);
    f.push(0x80 | opcode);
    match payload.len() {
        n if n < 126 => f.push(0x80 | n as u8),
        n if n < 65536 => {
            f.push(0x80 | 126);
            f.extend_from_slice(&(n as u16).to_be_bytes());
        }
        n => {
            f.push(0x80 | 127);
            f.extend_from_slice(&(n as u64).to_be_bytes());
        }
    }
    f.extend_from_slice(&mask);
    f.extend(payload.iter().enumerate().map(|(i, b)| b ^ mask[i % 4]));
    f
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Frame {
    pub fin: bool,
    pub opcode: u8,
    pub payload: Vec<u8>,
}

/// A whole frame at the start of `buf` and its length, or None when more
/// bytes are needed.
pub(crate) fn decode_frame(buf: &[u8]) -> Result<Option<(Frame, usize)>, Error> {
    if buf.len() < 2 {
        return Ok(None);
    }
    let (b0, b1) = (buf[0], buf[1]);
    if b0 & 0x70 != 0 {
        return Err(Error::Protocol("WebSocket frame with reserved bits".into()));
    }
    let (mut len, mut at) = ((b1 & 0x7f) as u64, 2usize);
    if len == 126 {
        if buf.len() < 4 {
            return Ok(None);
        }
        len = u16::from_be_bytes([buf[2], buf[3]]) as u64;
        at = 4;
    } else if len == 127 {
        if buf.len() < 10 {
            return Ok(None);
        }
        len = u64::from_be_bytes(buf[2..10].try_into().unwrap());
        at = 10;
    }
    if len > MAX_MESSAGE {
        return Err(Error::TooLarge);
    }
    let masked = b1 & 0x80 != 0;
    let mask_at = at;
    if masked {
        at += 4;
    }
    let end = at + len as usize;
    if buf.len() < end {
        return Ok(None);
    }
    let mut payload = buf[at..end].to_vec();
    if masked {
        let mask: [u8; 4] = buf[mask_at..mask_at + 4].try_into().unwrap();
        payload.iter_mut().enumerate().for_each(|(i, b)| *b ^= mask[i % 4]);
    }
    Ok(Some((Frame { fin: b0 & 0x80 != 0, opcode: b0 & 0x0f, payload }, end)))
}

impl WebSocket {
    /// The opening handshake on a fresh connection to `url`.
    pub(crate) async fn handshake(mut conn: Conn, url: &Url, extra: &[(String, String)]) -> Result<WebSocket, Error> {
        let mut nonce = [0u8; 16];
        random_bytes(&mut nonce);
        let key = B64.encode(nonce);
        let mut request = format!(
            "GET {} HTTP/1.1\r\nHost: {}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
             Sec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n",
            url.path,
            url.authority()
        );
        for (k, v) in extra {
            if k.bytes().chain(v.bytes()).any(|b| b == b'\r' || b == b'\n') {
                return Err(Error::Url(format!("bad header field: {k}")));
            }
            request.push_str(&format!("{k}: {v}\r\n"));
        }
        request.push_str("\r\n");
        conn.write_all(request.as_bytes()).await?;
        let head: Head = conn.read_head().await?;
        if head.status != 101 {
            return Err(Error::Protocol(format!("{}: no WebSocket (HTTP {})", url.origin(), head.status)));
        }
        if head.get("Sec-WebSocket-Accept").map(str::trim) != Some(accept_key(&key).as_str()) {
            return Err(Error::Protocol(format!("{}: the WebSocket answer has a wrong accept key", url.origin())));
        }
        Ok(WebSocket { conn, closed: false })
    }

    async fn frame(&mut self, opcode: u8, payload: &[u8]) -> Result<(), Error> {
        let mut mask = [0u8; 4];
        random_bytes(&mut mask);
        self.conn.write_all(&encode_frame(opcode, payload, mask)).await
    }

    pub async fn send_text(&mut self, text: &str) -> Result<(), Error> {
        self.frame(0x1, text.as_bytes()).await
    }

    pub async fn send_binary(&mut self, data: &[u8]) -> Result<(), Error> {
        self.frame(0x2, data).await
    }

    /// Sends a close frame (once); errors are ignored, the socket is done.
    pub async fn close(&mut self) {
        if !self.closed {
            self.closed = true;
            let _ = self.frame(0x8, &1000u16.to_be_bytes()).await;
        }
    }

    /// The next message; None once the server closed. Pings are answered.
    pub async fn next_message(&mut self) -> Result<Option<Message>, Error> {
        let mut message: Vec<u8> = Vec::new();
        let mut kind = None;
        loop {
            let Some((frame, used)) = decode_frame(&self.conn.buf)? else {
                if self.conn.fill().await? == 0 {
                    return if self.closed { Ok(None) } else { Err(Error::Protocol("the WebSocket closed without a close frame".into())) };
                }
                continue;
            };
            self.conn.buf.drain(..used);
            match frame.opcode {
                0x8 => {
                    if !self.closed {
                        self.closed = true;
                        let _ = self.frame(0x8, frame.payload.get(..2).unwrap_or(&[])).await;
                    }
                    return Ok(None);
                }
                0x9 => self.frame(0xA, &frame.payload).await?,
                0xA => {}
                0x0..=0x2 => {
                    if frame.opcode != 0 {
                        kind = Some(frame.opcode);
                    }
                    if message.len() as u64 + frame.payload.len() as u64 > MAX_MESSAGE {
                        return Err(Error::TooLarge);
                    }
                    message.extend_from_slice(&frame.payload);
                    if frame.fin {
                        return Ok(Some(match kind {
                            Some(0x2) => Message::Binary(message),
                            _ => Message::Text(String::from_utf8_lossy(&message).into_owned()),
                        }));
                    }
                }
                other => return Err(Error::Protocol(format!("unknown WebSocket opcode {other}"))),
            }
        }
    }

    /// The next message as text (binary ones read as UTF-8); None once closed.
    pub async fn next_text(&mut self) -> Result<Option<String>, Error> {
        Ok(self.next_message().await?.map(|m| match m {
            Message::Text(t) => t,
            Message::Binary(b) => String::from_utf8_lossy(&b).into_owned(),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::h1::tests::Mock;

    #[test]
    fn accept_key_rfc6455() {
        // RFC 6455 §1.3's example.
        assert_eq!(accept_key("dGhlIHNhbXBsZSBub25jZQ=="), "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=");
    }

    #[test]
    fn frames_round_trip() {
        for len in [0usize, 5, 125, 126, 65535, 65536, 70000] {
            let payload: Vec<u8> = (0..len).map(|i| (i % 251) as u8).collect();
            let f = encode_frame(0x1, &payload, [1, 2, 3, 4]);
            assert!(f[1] & 0x80 != 0, "client frames are masked");
            let (frame, used) = decode_frame(&f).unwrap().unwrap();
            assert_eq!((frame.fin, frame.opcode, used), (true, 1, f.len()));
            assert_eq!(frame.payload, payload);
            assert!(decode_frame(&f[..f.len() - 1]).unwrap().is_none());
        }
        // An unmasked server frame.
        let (frame, used) = decode_frame(b"\x81\x05hello+").unwrap().unwrap();
        assert_eq!((frame.payload.as_slice(), used), (&b"hello"[..], 7));
        assert!(decode_frame(b"\xC1\x00").is_err(), "reserved bits");
    }

    #[tokio::test]
    async fn handshake_and_messages() {
        // The server's side of a session: 101, a ping, a fragmented text
        // message, a binary one, then close.
        let mut wire = Vec::new();
        wire.extend_from_slice(b"\x89\x02hi");
        wire.extend_from_slice(b"\x01\x03{\"r");
        wire.extend_from_slice(b"\x80\x03\":1");
        wire.extend_from_slice(b"\x80\x01}"); // continuation after fin: a new message
        wire.extend_from_slice(b"\x82\x02\x00\x01");
        wire.extend_from_slice(b"\x88\x02\x03\xe8");
        let mock = Mock::new(&wire, 3);
        let written = mock.written.clone();
        let mut ws = WebSocket { conn: Conn::new(Box::new(mock)), closed: false };
        assert_eq!(ws.next_text().await.unwrap().as_deref(), Some("{\"r\":1"));
        assert_eq!(ws.next_message().await.unwrap(), Some(Message::Text("}".into())));
        assert_eq!(ws.next_message().await.unwrap(), Some(Message::Binary(vec![0, 1])));
        assert_eq!(ws.next_message().await.unwrap(), None);
        let out = written.borrow().clone();
        let (pong, used) = decode_frame(&out).unwrap().unwrap();
        assert_eq!((pong.opcode, pong.payload.as_slice()), (0xA, &b"hi"[..]));
        let (close, _) = decode_frame(&out[used..]).unwrap().unwrap();
        assert_eq!((close.opcode, close.payload.as_slice()), (0x8, &[0x03, 0xe8][..]));
    }

    #[tokio::test]
    async fn handshake_checks_the_accept_key() {
        let url = Url::parse("wss://ani.example/v3/provisioning_session").unwrap();
        let mock = Mock::new(b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nSec-WebSocket-Accept: nope\r\n\r\n", 64);
        let written = mock.written.clone();
        let r = WebSocket::handshake(Conn::new(Box::new(mock)), &url, &[("User-Agent".into(), "x".into())]).await;
        assert!(matches!(r, Err(Error::Protocol(_))));
        let sent = String::from_utf8(written.borrow().clone()).unwrap();
        assert!(sent.starts_with("GET /v3/provisioning_session HTTP/1.1\r\nHost: ani.example\r\nUpgrade: websocket\r\n"));
        assert!(sent.contains("Sec-WebSocket-Version: 13\r\n") && sent.contains("User-Agent: x\r\n"));
    }
}
