// Parts adapted from BariStore (MIT), src/http.rs (exchange, Body)

//! HTTP/1.1 on one connection: the request head, the answer's head, and
//! its body framed by Content-Length, chunks, or the connection closing.

use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::url::Url;
use crate::{BoxStream, Error};

const MAX_HEAD: usize = 64 * 1024;
const MAX_LINE: usize = 8 * 1024;

/// A connection and the bytes read from it but not used yet.
pub(crate) struct Conn {
    stream: BoxStream,
    pub(crate) buf: Vec<u8>,
}

impl Conn {
    pub(crate) fn new(stream: BoxStream) -> Conn {
        Conn { stream, buf: Vec::new() }
    }

    /// Reads more into `buf`; 0 at the end. A TLS peer closing without
    /// close_notify (common) counts as the end: framing decides whether
    /// that was early.
    pub(crate) async fn fill(&mut self) -> Result<usize, Error> {
        let mut chunk = [0u8; 16 * 1024];
        match self.stream.read(&mut chunk).await {
            Ok(n) => {
                self.buf.extend_from_slice(&chunk[..n]);
                Ok(n)
            }
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => Ok(0),
            Err(e) => Err(Error::Io(e)),
        }
    }

    pub(crate) async fn write_all(&mut self, data: &[u8]) -> Result<(), Error> {
        self.stream.write_all(data).await.map_err(Error::Io)?;
        self.stream.flush().await.map_err(Error::Io)
    }

    /// The next head (status line and fields).
    pub(crate) async fn read_head(&mut self) -> Result<Head, Error> {
        Ok(self.read_head_text().await?.0)
    }

    /// The next head, and its text as it came (for a trace).
    pub(crate) async fn read_head_text(&mut self) -> Result<(Head, String), Error> {
        loop {
            if let Some(p) = find(&self.buf, b"\r\n\r\n") {
                let head = parse_head(&self.buf[..p + 4])?;
                let text = String::from_utf8_lossy(&self.buf[..p]).into_owned();
                self.buf.drain(..p + 4);
                return Ok((head, text));
            }
            if self.buf.len() > MAX_HEAD {
                return Err(Error::Protocol("answer head too long".into()));
            }
            if self.fill().await? == 0 {
                return Err(Error::Protocol(if self.buf.is_empty() {
                    "the connection closed without an answer".into()
                } else {
                    "the connection closed in the middle of the answer's head".into()
                }));
            }
        }
    }

    /// One line without its CRLF (a bare LF is taken too).
    async fn read_line(&mut self) -> Result<Vec<u8>, Error> {
        loop {
            if let Some(p) = self.buf.iter().position(|&b| b == b'\n') {
                let mut line: Vec<u8> = self.buf.drain(..=p).collect();
                line.pop();
                if line.last() == Some(&b'\r') {
                    line.pop();
                }
                return Ok(line);
            }
            if self.buf.len() > MAX_LINE {
                return Err(Error::Protocol("chunk line too long".into()));
            }
            if self.fill().await? == 0 {
                return Err(Error::Protocol("the connection closed in the middle of a chunked body".into()));
            }
        }
    }
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

#[derive(Debug, Clone)]
pub(crate) struct Head {
    pub status: u16,
    pub headers: Vec<(String, String)>,
}

impl Head {
    pub(crate) fn get(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
}

pub(crate) fn parse_head(bytes: &[u8]) -> Result<Head, Error> {
    let text = String::from_utf8_lossy(bytes);
    let mut lines = text.split("\r\n");
    let first = lines.next().unwrap_or("");
    let mut parts = first.splitn(3, ' ');
    let version = parts.next().unwrap_or("");
    let status = parts.next().and_then(|c| c.parse::<u16>().ok());
    let Some(status) = status.filter(|s| (100..1000).contains(s) && version.starts_with("HTTP/1.")) else {
        return Err(Error::Protocol(format!("not an HTTP/1.1 answer: {}", first.chars().take(80).collect::<String>())));
    };
    let mut headers = Vec::new();
    for line in lines.filter(|l| !l.is_empty()) {
        match line.split_once(':') {
            Some((k, v)) => headers.push((k.trim().to_string(), v.trim().to_string())),
            None => return Err(Error::Protocol(format!("bad header line: {}", line.chars().take(80).collect::<String>()))),
        }
    }
    Ok(Head { status, headers })
}

/// The request head (and body) as sent: Host first, the caller's fields in
/// their order and spelling, then Content-Length and `Connection: close`
/// unless the caller set them. A new connection serves each request.
pub(crate) fn request_bytes(method: &str, url: &Url, headers: &[(String, String)], body: &[u8]) -> Result<Vec<u8>, Error> {
    let mut out = request_head(method, url, headers, body.len())?;
    out.extend_from_slice(body);
    Ok(out)
}

/// [`request_bytes`]' head alone, for a body of `body_len` bytes sent after it.
pub(crate) fn request_head(method: &str, url: &Url, headers: &[(String, String)], body_len: usize) -> Result<Vec<u8>, Error> {
    if method.is_empty() || !method.bytes().all(|b| b.is_ascii_uppercase()) {
        return Err(Error::Url(format!("bad method: {method}")));
    }
    let has = |name: &str| headers.iter().any(|(k, _)| k.eq_ignore_ascii_case(name));
    let mut head = format!("{method} {} HTTP/1.1\r\n", url.path);
    if !has("Host") {
        head.push_str(&format!("Host: {}\r\n", url.authority()));
    }
    if !has("Accept") {
        head.push_str("Accept: */*\r\n");
    }
    for (k, v) in headers {
        let bad = |s: &str| s.bytes().any(|b| b == b'\r' || b == b'\n' || b == 0);
        if k.is_empty() || bad(k) || bad(v) || k.contains(':') {
            return Err(Error::Url(format!("bad header field: {k}")));
        }
        if k.eq_ignore_ascii_case("Content-Length") || k.eq_ignore_ascii_case("Transfer-Encoding") {
            continue;
        }
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    if body_len > 0 || matches!(method, "POST" | "PUT" | "PATCH") {
        head.push_str(&format!("Content-Length: {body_len}\r\n"));
    }
    if !has("Connection") {
        head.push_str("Connection: close\r\n");
    }
    head.push_str("\r\n");
    Ok(head.into_bytes())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Framing {
    /// No body (HEAD, 1xx, 204, 304).
    Empty,
    Length(u64),
    Chunked,
    /// Until the connection closes.
    Close,
}

pub(crate) fn framing(method: &str, head: &Head) -> Result<Framing, Error> {
    if method == "HEAD" || head.status < 200 || head.status == 204 || head.status == 304 {
        return Ok(Framing::Empty);
    }
    if let Some(te) = head.get("Transfer-Encoding")
        && te.split(',').any(|t| t.trim().eq_ignore_ascii_case("chunked"))
    {
        return Ok(Framing::Chunked);
    }
    match head.get("Content-Length") {
        Some(v) => {
            // "5, 5" (a proxy's duplicate) is fine; differing lengths are not.
            let mut lengths = v.split(',').map(|p| p.trim().parse::<u64>());
            let first = lengths.next().and_then(Result::ok).ok_or_else(|| Error::Protocol(format!("bad Content-Length: {v}")))?;
            if lengths.any(|l| l.ok() != Some(first)) {
                return Err(Error::Protocol(format!("bad Content-Length: {v}")));
            }
            Ok(Framing::Length(first))
        }
        None => Ok(Framing::Close),
    }
}

#[derive(Debug, Clone, Copy)]
enum State {
    Length(u64),
    ChunkSize,
    ChunkData(u64),
    ChunkEnd,
    Close,
    Done,
}

/// An answer's body, read a piece at a time.
pub(crate) struct Body {
    conn: Conn,
    state: State,
}

impl Body {
    pub(crate) fn new(conn: Conn, framing: Framing) -> Body {
        let state = match framing {
            Framing::Empty => State::Done,
            Framing::Length(n) => State::Length(n),
            Framing::Chunked => State::ChunkSize,
            Framing::Close => State::Close,
        };
        Body { conn, state }
    }

    /// Takes up to `n` buffered bytes, reading when none are buffered.
    async fn take(&mut self, n: u64) -> Result<Vec<u8>, Error> {
        if self.conn.buf.is_empty() && self.conn.fill().await? == 0 {
            return Err(Error::Protocol("the connection closed before the end of the body".into()));
        }
        let k = (n.min(self.conn.buf.len() as u64)) as usize;
        Ok(self.conn.buf.drain(..k).collect())
    }

    /// The next piece of the body; None at its end.
    pub(crate) async fn next(&mut self) -> Result<Option<Vec<u8>>, Error> {
        loop {
            match self.state {
                State::Done | State::Length(0) => {
                    self.state = State::Done;
                    return Ok(None);
                }
                State::Length(rest) => {
                    let piece = self.take(rest).await?;
                    self.state = State::Length(rest - piece.len() as u64);
                    return Ok(Some(piece));
                }
                State::Close => {
                    if self.conn.buf.is_empty() && self.conn.fill().await? == 0 {
                        self.state = State::Done;
                        return Ok(None);
                    }
                    return Ok(Some(std::mem::take(&mut self.conn.buf)));
                }
                State::ChunkSize => {
                    let line = self.conn.read_line().await?;
                    let text = String::from_utf8_lossy(&line);
                    let digits = text.split(';').next().unwrap_or("").trim();
                    let size = u64::from_str_radix(digits, 16)
                        .map_err(|_| Error::Protocol(format!("bad chunk size: {}", text.chars().take(40).collect::<String>())))?;
                    if size == 0 {
                        // Trailer fields, up to an empty line.
                        while !self.conn.read_line().await?.is_empty() {}
                        self.state = State::Done;
                        return Ok(None);
                    }
                    self.state = State::ChunkData(size);
                }
                State::ChunkData(rest) => {
                    let piece = self.take(rest).await?;
                    let left = rest - piece.len() as u64;
                    self.state = if left == 0 { State::ChunkEnd } else { State::ChunkData(left) };
                    return Ok(Some(piece));
                }
                State::ChunkEnd => {
                    if !self.conn.read_line().await?.is_empty() {
                        return Err(Error::Protocol("chunk not followed by CRLF".into()));
                    }
                    self.state = State::ChunkSize;
                }
            }
        }
    }

    /// The whole body, refused past `max` bytes.
    pub(crate) async fn read_all(&mut self, max: usize) -> Result<Vec<u8>, Error> {
        if let State::Length(n) = self.state
            && n > max as u64
        {
            return Err(Error::TooLarge);
        }
        let mut out = Vec::new();
        while let Some(piece) = self.next().await? {
            if out.len() + piece.len() > max {
                return Err(Error::TooLarge);
            }
            out.extend_from_slice(&piece);
        }
        Ok(out)
    }

    /// Up to `max` bytes of the body, the rest left unread.
    pub(crate) async fn read_some(&mut self, max: usize) -> Result<Vec<u8>, Error> {
        let mut out = Vec::new();
        while out.len() < max {
            match self.next().await? {
                Some(piece) => out.extend_from_slice(&piece),
                None => break,
            }
        }
        out.truncate(max);
        Ok(out)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::pin::Pin;
    use std::rc::Rc;
    use std::task::{Context, Poll};
    use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

    /// Plays `data` back `step` bytes per read; keeps what is written.
    pub(crate) struct Mock {
        pub data: Vec<u8>,
        pub pos: usize,
        pub step: usize,
        pub written: Rc<RefCell<Vec<u8>>>,
    }

    impl Mock {
        pub(crate) fn new(data: &[u8], step: usize) -> Mock {
            Mock { data: data.to_vec(), pos: 0, step, written: Rc::default() }
        }
    }

    impl AsyncRead for Mock {
        fn poll_read(mut self: Pin<&mut Self>, _: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<std::io::Result<()>> {
            let n = self.step.min(self.data.len() - self.pos).min(buf.remaining());
            let start = self.pos;
            buf.put_slice(&self.data[start..start + n]);
            self.pos += n;
            Poll::Ready(Ok(()))
        }
    }

    impl AsyncWrite for Mock {
        fn poll_write(self: Pin<&mut Self>, _: &mut Context<'_>, buf: &[u8]) -> Poll<std::io::Result<usize>> {
            self.written.borrow_mut().extend_from_slice(buf);
            Poll::Ready(Ok(buf.len()))
        }
        fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            Poll::Ready(Ok(()))
        }
        fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            Poll::Ready(Ok(()))
        }
    }

    async fn body_of(raw: &[u8], step: usize, method: &str) -> Result<(Head, Vec<u8>), Error> {
        let mut conn = Conn::new(Box::new(Mock::new(raw, step)));
        let head = conn.read_head().await?;
        let f = framing(method, &head)?;
        let body = Body::new(conn, f).read_all(1 << 20).await?;
        Ok((head, body))
    }

    #[tokio::test]
    async fn chunked_bodies_in_any_slices() {
        let raw = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nX-A: b\r\n\r\n\
                    5;ext=1\r\nhello\r\n1\r\n \r\nA\r\n0123456789\r\n0\r\nTrailer: x\r\n\r\nGARBAGE";
        for step in [1, 2, 3, 7, 64, 4096] {
            let (head, body) = body_of(raw, step, "GET").await.unwrap();
            assert_eq!(head.status, 200);
            assert_eq!(head.get("x-a"), Some("b"));
            assert_eq!(body, b"hello 0123456789", "step {step}");
        }
    }

    #[tokio::test]
    async fn length_close_and_empty_bodies() {
        let (_, b) = body_of(b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nabcdef", 2, "GET").await.unwrap();
        assert_eq!(b, b"abc");
        let (_, b) = body_of(b"HTTP/1.0 200 OK\r\n\r\nuntil the end", 4, "GET").await.unwrap();
        assert_eq!(b, b"until the end");
        let (h, b) = body_of(b"HTTP/1.1 204 No Content\r\nContent-Length: 9\r\n\r\n", 4, "GET").await.unwrap();
        assert_eq!((h.status, b.len()), (204, 0));
        let (_, b) = body_of(b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\n", 4, "HEAD").await.unwrap();
        assert!(b.is_empty());
        assert!(matches!(body_of(b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\nshort", 4, "GET").await, Err(Error::Protocol(_))));
        assert!(matches!(body_of(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nzz\r\n", 4, "GET").await, Err(Error::Protocol(_))));
        assert!(matches!(body_of(b"HTTP/1.1 200 OK\r\nContent-Length: 1, 2\r\n\r\nab", 4, "GET").await, Err(Error::Protocol(_))));
        assert!(matches!(body_of(b"SSH-2.0-x\r\n\r\n", 4, "GET").await, Err(Error::Protocol(_))));
        assert!(matches!(body_of(b"", 4, "GET").await, Err(Error::Protocol(_))));
    }

    #[tokio::test]
    async fn size_limit() {
        let mut conn = Conn::new(Box::new(Mock::new(b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\n0123456789", 64)));
        let head = conn.read_head().await.unwrap();
        let mut body = Body::new(conn, framing("GET", &head).unwrap());
        assert!(matches!(body.read_all(9).await, Err(Error::TooLarge)));
        let mut conn = Conn::new(Box::new(Mock::new(b"HTTP/1.1 200 OK\r\n\r\n0123456789", 3)));
        let head = conn.read_head().await.unwrap();
        let mut body = Body::new(conn, framing("GET", &head).unwrap());
        assert!(matches!(body.read_all(9).await, Err(Error::TooLarge)));
    }

    #[test]
    fn request_heads() {
        let url = Url::parse("https://gsa.apple.com/grandslam/GsService2?x=1").unwrap();
        let h = vec![("Content-Type".to_string(), "text/x-xml-plist".to_string()), ("X-Mme-Client-Info".into(), "<a> <b>".into())];
        let bytes = request_bytes("POST", &url, &h, b"<plist/>").unwrap();
        assert_eq!(
            String::from_utf8(bytes).unwrap(),
            "POST /grandslam/GsService2?x=1 HTTP/1.1\r\nHost: gsa.apple.com\r\nAccept: */*\r\n\
             Content-Type: text/x-xml-plist\r\nX-Mme-Client-Info: <a> <b>\r\nContent-Length: 8\r\nConnection: close\r\n\r\n<plist/>"
        );
        let get = String::from_utf8(request_bytes("GET", &url, &[], b"").unwrap()).unwrap();
        assert!(!get.contains("Content-Length"));
        assert!(request_bytes("GET", &url, &[("X".into(), "a\r\nEvil: 1".into())], b"").is_err());
        assert!(request_bytes("get", &url, &[], b"").is_err());
    }
}
