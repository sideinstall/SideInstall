//! siw-http: a small HTTP/1.1 client, with TLS done here, over connections
//! the caller provides.
//!
//! In the browser there is no raw TCP: the engine hands us a [`Connector`]
//! backed by Wisp or tailscale-web, and every TLS session is ours (rustls),
//! so no relay ever sees plaintext (docs/architecture.md §2.3). Used for
//! Apple's GrandSlam and developer services, anisette servers, and IPA and
//! source downloads.
//!
//! Every request gets a fresh connection and says `Connection: close`
//! (GrandSlam answers reused connections with 5xx). No compression is asked
//! for, but a gzip or deflate `Content-Encoding` is undone anyway (Apple's
//! developer services compress unasked); downloads stream as sent. Requests
//! are HTTP/1.1 only (ALPN
//! `http/1.1`). Roots: Mozilla's (webpki-roots) plus Apple Root CA and
//! Apple Root CA - G3 (see `tls.rs`).

mod coding;
mod h1;
mod time;
mod tls;
mod url;
mod ws;

use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncWrite};

pub use coding::gunzip;
pub use time::{random_bytes, sleep, timeout, unix_time_ms};
pub use url::Url;
pub use ws::{Message, WebSocket};

/// A byte stream: TCP from the connector, or TLS over it.
pub trait Stream: AsyncRead + AsyncWrite + Unpin {}
impl<T: AsyncRead + AsyncWrite + Unpin> Stream for T {}

pub type BoxStream = Box<dyn Stream>;
pub type LocalFuture<'a, T> = Pin<Box<dyn Future<Output = T> + 'a>>;

/// Opens TCP connections (no TLS). Single-threaded: nothing needs `Send`.
pub trait Connector {
    fn connect<'a>(&'a self, host: &'a str, port: u16) -> LocalFuture<'a, std::io::Result<BoxStream>>;
}

#[derive(Debug, Clone)]
pub struct Request {
    pub method: String,
    /// Absolute http:// or https:// URL.
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Request {
    pub fn new(method: &str, url: impl Into<String>) -> Request {
        Request { method: method.to_string(), url: url.into(), headers: Vec::new(), body: Vec::new() }
    }

    pub fn get(url: impl Into<String>) -> Request {
        Request::new("GET", url)
    }

    pub fn post(url: impl Into<String>, body: impl Into<Vec<u8>>) -> Request {
        Request::new("POST", url).body(body)
    }

    /// Adds a field (kept in order, spelt as given).
    pub fn header(mut self, name: impl Into<String>, value: impl Into<String>) -> Request {
        self.headers.push((name.into(), value.into()));
        self
    }

    pub fn headers<K: Into<String>, V: Into<String>>(mut self, fields: impl IntoIterator<Item = (K, V)>) -> Request {
        self.headers.extend(fields.into_iter().map(|(k, v)| (k.into(), v.into())));
        self
    }

    pub fn body(mut self, body: impl Into<Vec<u8>>) -> Request {
        self.body = body.into();
        self
    }
}

#[derive(Debug, Clone)]
pub struct Response {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Response {
    /// First header with this name, case-insensitively.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }

    pub fn is_success(&self) -> bool {
        (200..300).contains(&self.status)
    }

    /// The body as text (invalid UTF-8 replaced).
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

#[derive(Debug)]
pub enum Error {
    /// Bad URL, or a scheme other than http/https.
    Url(String),
    /// The connector failed (refused, blocked by the relay, …).
    Connect(std::io::Error),
    Tls(String),
    Io(std::io::Error),
    /// The server's answer isn't valid HTTP/1.1.
    Protocol(String),
    Timeout,
    TooLarge,
    /// The caller's sink asked to stop.
    Cancelled,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Url(m) => write!(f, "bad request: {m}"),
            Error::Connect(e) => write!(f, "cannot connect: {e}"),
            Error::Tls(m) => write!(f, "TLS: {m}"),
            Error::Io(e) => write!(f, "connection: {e}"),
            Error::Protocol(m) => write!(f, "bad answer: {m}"),
            Error::Timeout => write!(f, "no answer in time"),
            Error::TooLarge => write!(f, "answer too large"),
            Error::Cancelled => write!(f, "cancelled"),
        }
    }
}

impl std::error::Error for Error {}

/// How long one request (connect, TLS, request, whole answer) may take by
/// default; for downloads, how long the connection may stay silent.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(60);
/// The biggest body [`Client::send`] reads by default.
pub const DEFAULT_MAX_BODY: usize = 32 * 1024 * 1024;
const MAX_REDIRECTS: usize = 5;
/// What [`Client::download`] keeps of a non-2xx answer's body.
const ERROR_BODY: usize = 64 * 1024;

/// The pieces [`Client::upload`] writes a body in.
const UPLOAD_PIECE: usize = 256 * 1024;

pub struct Client {
    connector: Rc<dyn Connector>,
    timeout: Duration,
    max_body: usize,
}

impl Client {
    pub fn new(connector: Rc<dyn Connector>) -> Self {
        Client { connector, timeout: DEFAULT_TIMEOUT, max_body: DEFAULT_MAX_BODY }
    }

    /// The time limit of [`send`](Self::send) (whole request), and of each
    /// wait in [`download`](Self::download) and [`websocket`](Self::websocket).
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// The biggest body [`send`](Self::send) accepts ([`Error::TooLarge`] past it).
    pub fn with_max_body(mut self, max: usize) -> Self {
        self.max_body = max;
        self
    }

    /// A TCP connection to `url`'s host, with TLS for https/wss.
    async fn open(&self, url: &Url) -> Result<h1::Conn, Error> {
        let tcp = self.connector.connect(&url.host, url.port).await.map_err(Error::Connect)?;
        let stream = if url.tls { tls::connect(&url.host, tcp).await? } else { tcp };
        Ok(h1::Conn::new(stream))
    }

    /// Sends `req` on a new connection and reads the answer's head.
    async fn start(&self, req: &Request, url: &Url) -> Result<(h1::Head, h1::Body), Error> {
        let bytes = h1::request_bytes(&req.method, url, &req.headers, &req.body)?;
        let mut conn = self.open(url).await?;
        conn.write_all(&bytes).await?;
        let mut head = conn.read_head().await?;
        // Interim answers (100 Continue, 103 Early Hints) come before the real one.
        while (100..200).contains(&head.status) && head.status != 101 {
            head = conn.read_head().await?;
        }
        let framing = h1::framing(&req.method, &head)?;
        Ok((head, h1::Body::new(conn, framing)))
    }

    /// One request, whole body in memory. A fresh connection each time
    /// (GrandSlam answers reused connections with 5xx). No redirects are
    /// followed. Fails with [`Error::TooLarge`] past the body limit.
    pub async fn send(&self, req: Request) -> Result<Response, Error> {
        time::timeout(self.timeout, async {
            let url = Url::parse(&req.url)?;
            let (head, mut body) = self.start(&req, &url).await?;
            let body = body.read_all(self.max_body).await?;
            let (body, _) = coding::decode(&head.headers, body, self.max_body)?;
            Ok(Response { status: head.status, headers: head.headers, body })
        })
        .await
    }

    /// [`send`](Self::send), reporting each step the way `curl -v` does:
    /// `'*'` for connection steps, `'>'` for the request head as sent, `'<'`
    /// for each answer head. For network debugging.
    pub async fn send_traced(&self, req: Request, trace: &mut dyn FnMut(char, &str)) -> Result<Response, Error> {
        let started = time::unix_time_ms();
        let since = || time::unix_time_ms().saturating_sub(started);
        time::timeout(self.timeout, async {
            let url = Url::parse(&req.url)?;
            let bytes = h1::request_bytes(&req.method, &url, &req.headers, &req.body)?;
            trace('*', &format!("Connecting to {}:{}", url.host, url.port));
            let tcp = self.connector.connect(&url.host, url.port).await.map_err(Error::Connect)?;
            trace('*', &format!("Connected ({} ms)", since()));
            let stream = if url.tls {
                let (stream, info) = tls::connect_with_info(&url.host, tcp).await?;
                trace('*', &format!("{} handshake done ({} ms), cipher {}", info.version, since(), info.cipher));
                let alpn = info.alpn.map(|p| format!(", ALPN {p}")).unwrap_or_default();
                trace('*', &format!("Certificate for {} verified ({} sent){alpn}", url.host, info.chain));
                stream
            } else {
                tcp
            };
            let mut conn = h1::Conn::new(stream);
            let head = String::from_utf8_lossy(&bytes[..bytes.len() - req.body.len()]).into_owned();
            for line in head.split("\r\n").filter(|l| !l.is_empty()) {
                trace('>', line);
            }
            if !req.body.is_empty() {
                trace('*', &format!("Sending {} bytes of body", req.body.len()));
            }
            conn.write_all(&bytes).await?;
            let (mut head, mut text) = conn.read_head_text().await?;
            loop {
                for line in text.split("\r\n").filter(|l| !l.is_empty()) {
                    trace('<', line);
                }
                if !(100..200).contains(&head.status) || head.status == 101 {
                    break;
                }
                (head, text) = conn.read_head_text().await?;
            }
            let framing = h1::framing(&req.method, &head)?;
            let body = h1::Body::new(conn, framing).read_all(self.max_body).await?;
            trace('*', &format!("Received {} bytes of body ({} ms in all)", body.len(), since()));
            let sent = body.len();
            let (body, undone) = coding::decode(&head.headers, body, self.max_body)?;
            if let Some(c) = undone {
                trace('*', &format!("Decoded the {c} body: {sent} → {} bytes", body.len()));
            }
            Ok(Response { status: head.status, headers: head.headers, body })
        })
        .await
    }

    /// Sends `req` with `body` (in place of `req.body`) written in pieces,
    /// `progress(sent, total)` after each, and reads the answer whole (up
    /// to the body limit). The timeout applies to each piece and to the
    /// answer, not to the whole upload, so a big body over a slow link
    /// still goes. A fresh connection; no redirects are followed.
    pub async fn upload(&self, req: Request, body: &[u8], progress: &mut dyn FnMut(u64, u64)) -> Result<Response, Error> {
        let url = Url::parse(&req.url)?;
        let head = h1::request_head(&req.method, &url, &req.headers, body.len())?;
        let mut conn = time::timeout(self.timeout, self.open(&url)).await?;
        time::timeout(self.timeout, conn.write_all(&head)).await?;
        let total = body.len() as u64;
        let mut sent = 0u64;
        for piece in body.chunks(UPLOAD_PIECE) {
            time::timeout(self.timeout, conn.write_all(piece)).await?;
            sent += piece.len() as u64;
            progress(sent, total);
        }
        time::timeout(self.timeout, async {
            let mut head = conn.read_head().await?;
            while (100..200).contains(&head.status) && head.status != 101 {
                head = conn.read_head().await?;
            }
            let framing = h1::framing(&req.method, &head)?;
            let body = h1::Body::new(conn, framing).read_all(self.max_body).await?;
            let (body, _) = coding::decode(&head.headers, body, self.max_body)?;
            Ok(Response { status: head.status, headers: head.headers, body })
        })
        .await
    }

    /// Streams a GET's body to `sink`, following up to 5 redirects. `sink`
    /// gets each chunk plus (received, total if known). Returns the status
    /// and headers of the final response.
    ///
    /// Only a 2xx body goes to `sink` (the returned body is then empty);
    /// any other final answer comes back with up to 64 KiB of its body and
    /// `sink` is never called. An error from `sink` (say
    /// [`Error::Cancelled`]) stops the download and is returned.
    #[allow(clippy::type_complexity)]
    pub async fn download(
        &self,
        req: Request,
        sink: &mut dyn FnMut(&[u8], u64, Option<u64>) -> Result<(), Error>,
    ) -> Result<Response, Error> {
        let mut req = req;
        let mut url = Url::parse(&req.url)?;
        for hop in 0..=MAX_REDIRECTS {
            let (head, mut body) = time::timeout(self.timeout, self.start(&req, &url)).await?;
            let location = head.get("Location").map(str::to_string);
            if let (true, Some(location)) = (matches!(head.status, 301 | 302 | 303 | 307 | 308), location) {
                if hop == MAX_REDIRECTS {
                    return Err(Error::Protocol(format!("{}: too many redirects", url.origin())));
                }
                let next = url.join(&location)?;
                if head.status == 303 || (matches!(head.status, 301 | 302) && req.method == "POST") {
                    req.method = "GET".into();
                    req.body.clear();
                    req.headers.retain(|(k, _)| !k.eq_ignore_ascii_case("Content-Type"));
                }
                if next.host != url.host {
                    req.headers.retain(|(k, _)| !k.eq_ignore_ascii_case("Authorization") && !k.eq_ignore_ascii_case("Cookie"));
                }
                tracing::debug!("siw-http: {} redirects to {}", url.origin(), next.origin());
                req.url = next.to_string();
                url = next;
                continue;
            }
            let mut response = Response { status: head.status, headers: head.headers, body: Vec::new() };
            if !response.is_success() {
                response.body = time::timeout(self.timeout, body.read_some(ERROR_BODY)).await?;
                return Ok(response);
            }
            let total = match h1::framing(&req.method, &h1::Head { status: response.status, headers: response.headers.clone() })? {
                h1::Framing::Length(n) => Some(n),
                h1::Framing::Empty => Some(0),
                _ => None,
            };
            let mut received = 0u64;
            while let Some(piece) = time::timeout(self.timeout, body.next()).await? {
                received += piece.len() as u64;
                sink(&piece, received, total)?;
            }
            return Ok(response);
        }
        unreachable!("the loop returns by its last hop")
    }

    /// Opens a WebSocket (`wss://` with our TLS, `ws://` plain) with extra
    /// handshake fields.
    pub async fn websocket(&self, url: &str, headers: &[(String, String)]) -> Result<WebSocket, Error> {
        time::timeout(self.timeout, async {
            let url = Url::parse(url)?;
            let conn = self.open(&url).await?;
            WebSocket::handshake(conn, &url, headers).await
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::h1::tests::Mock;
    use std::cell::RefCell;
    use std::collections::HashMap;

    /// Answers each connection to a host with its canned bytes; records what
    /// was sent to each.
    type Written = Rc<RefCell<Vec<u8>>>;

    #[derive(Default)]
    struct Canned {
        answers: HashMap<String, Vec<u8>>,
        sent: RefCell<Vec<(String, Written)>>,
    }

    impl Connector for Canned {
        fn connect<'a>(&'a self, host: &'a str, port: u16) -> LocalFuture<'a, std::io::Result<BoxStream>> {
            Box::pin(async move {
                let key = format!("{host}:{port}");
                let data = self.answers.get(&key).ok_or_else(|| std::io::Error::other("refused"))?;
                let mock = Mock::new(data, 5);
                self.sent.borrow_mut().push((key, mock.written.clone()));
                Ok(Box::new(mock) as BoxStream)
            })
        }
    }

    fn canned(list: &[(&str, &str)]) -> Rc<Canned> {
        Rc::new(Canned {
            answers: list.iter().map(|(k, v)| (k.to_string(), v.as_bytes().to_vec())).collect(),
            ..Default::default()
        })
    }

    #[tokio::test]
    async fn send_undoes_gzip_in_chunks() {
        use std::io::Write;
        let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        e.write_all(b"<plist><dict/></plist>").unwrap();
        let gz = e.finish().unwrap();
        let (a, b) = gz.split_at(gz.len() / 2);
        let mut raw = b"HTTP/1.1 200 OK\r\nContent-Type: text/x-xml-plist\r\nContent-Encoding: gzip\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec();
        for part in [a, b] {
            raw.extend(format!("{:x}\r\n", part.len()).bytes());
            raw.extend_from_slice(part);
            raw.extend_from_slice(b"\r\n");
        }
        raw.extend_from_slice(b"0\r\n\r\n");
        let c = Rc::new(Canned { answers: [("a.test:80".to_string(), raw)].into(), ..Default::default() });
        let r = Client::new(c).send(Request::post("http://a.test/listTeams.action", b"<plist/>".to_vec())).await.unwrap();
        assert_eq!(r.text(), "<plist><dict/></plist>");
    }

    #[tokio::test]
    async fn send_plain_http() {
        let c = canned(&[("a.test:80", "HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 201 Created\r\nX-Y: z\r\nContent-Length: 2\r\n\r\nok")]);
        let client = Client::new(c.clone());
        let r = client.send(Request::post("http://a.test/p?q", b"{}".to_vec()).header("Content-Type", "application/json")).await.unwrap();
        assert_eq!((r.status, r.header("x-y"), r.text().as_str()), (201, Some("z"), "ok"));
        let sent = String::from_utf8(c.sent.borrow()[0].1.borrow().clone()).unwrap();
        assert!(sent.starts_with("POST /p?q HTTP/1.1\r\nHost: a.test\r\n"), "{sent}");
        assert!(sent.ends_with("Content-Length: 2\r\nConnection: close\r\n\r\n{}"), "{sent}");
        let small = Client::new(c.clone()).with_max_body(1);
        assert!(matches!(small.send(Request::get("http://a.test/")).await, Err(Error::TooLarge)));
        assert!(matches!(client.send(Request::get("http://b.test/")).await, Err(Error::Connect(_))));
        assert!(matches!(client.send(Request::get("gopher://b.test/")).await, Err(Error::Url(_))));
    }

    #[tokio::test]
    async fn upload_writes_the_body_in_pieces() {
        let c = canned(&[("a.test:80", "HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 201 Created\r\nContent-Length: 0\r\n\r\n")]);
        let body = vec![7u8; UPLOAD_PIECE * 2 + 5];
        let mut steps = vec![];
        let r = Client::new(c.clone())
            .upload(Request::new("PUT", "http://a.test/IPAs/A%20B.ipa"), &body, &mut |sent, total| steps.push((sent, total)))
            .await
            .unwrap();
        assert_eq!(r.status, 201);
        let total = body.len() as u64;
        assert_eq!(steps, [(UPLOAD_PIECE as u64, total), (2 * UPLOAD_PIECE as u64, total), (total, total)]);
        let sent = c.sent.borrow()[0].1.borrow().clone();
        let head = format!("PUT /IPAs/A%20B.ipa HTTP/1.1\r\nHost: a.test\r\nAccept: */*\r\nContent-Length: {total}\r\nConnection: close\r\n\r\n");
        assert_eq!(&sent[..head.len()], head.as_bytes());
        assert_eq!(&sent[head.len()..], &body[..]);
    }

    #[tokio::test]
    async fn send_traced_reports_each_step() {
        let c = canned(&[("a.test:80", "HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nhi")]);
        let client = Client::new(c.clone());
        let mut lines = Vec::new();
        let r = client
            .send_traced(Request::post("http://a.test/x", b"{}".to_vec()), &mut |k, l| lines.push(format!("{k} {l}")))
            .await
            .unwrap();
        assert_eq!((r.status, r.text().as_str()), (200, "hi"));
        let lines: Vec<&str> = lines.iter().map(|l| l.split(" (").next().unwrap()).collect();
        assert_eq!(
            lines,
            [
                "* Connecting to a.test:80",
                "* Connected",
                "> POST /x HTTP/1.1",
                "> Host: a.test",
                "> Accept: */*",
                "> Content-Length: 2",
                "> Connection: close",
                "* Sending 2 bytes of body",
                "< HTTP/1.1 100 Continue",
                "< HTTP/1.1 200 OK",
                "< Content-Length: 2",
                "* Received 2 bytes of body",
            ]
        );
        let mut failed = Vec::new();
        let e = client.send_traced(Request::get("http://b.test/"), &mut |k, l| failed.push(format!("{k} {l}"))).await;
        assert!(matches!(e, Err(Error::Connect(_))));
        assert_eq!(failed, ["* Connecting to b.test:80"]);
    }

    #[tokio::test]
    async fn download_follows_redirects_and_streams() {
        let c = canned(&[
            ("a.test:80", "HTTP/1.1 302 Found\r\nLocation: http://b.test:8080/file\r\nContent-Length: 0\r\n\r\n"),
            ("b.test:8080", "HTTP/1.1 301 Moved\r\nLocation: /real\r\n\r\n"),
            ("d.test:80", "HTTP/1.1 404 Not Found\r\nTransfer-Encoding: chunked\r\n\r\n4\r\nnope\r\n0\r\n\r\n"),
        ]);
        let client = Client::new(c.clone());
        // b.test answers /real with the same 301 forever: too many redirects.
        let mut got = Vec::new();
        let r = client
            .download(Request::get("http://a.test/x").header("Authorization", "secret"), &mut |p, n, t| {
                got.push((p.to_vec(), n, t));
                Ok(())
            })
            .await;
        assert!(matches!(r, Err(Error::Protocol(ref m)) if m.contains("too many redirects")), "{r:?}");
        assert_eq!(c.sent.borrow().len(), 6);
        let second = String::from_utf8(c.sent.borrow()[1].1.borrow().clone()).unwrap();
        assert!(second.starts_with("GET /file HTTP/1.1\r\nHost: b.test:8080\r\n") && !second.contains("secret"), "{second}");
        assert!(got.is_empty());

        let r = client.download(Request::get("http://d.test/"), &mut |_, _, _| panic!("no sink for a 404")).await.unwrap();
        assert_eq!((r.status, r.body.as_slice()), (404, &b"nope"[..]));
    }

    #[tokio::test]
    async fn download_reports_progress_and_stops() {
        let c = canned(&[("f.test:80", "HTTP/1.1 200 OK\r\nContent-Length: 12\r\n\r\nhello world!")]);
        let client = Client::new(c);
        let mut got = Vec::new();
        let mut last = (0, None);
        let r = client
            .download(Request::get("http://f.test/ipa"), &mut |p, n, t| {
                got.extend_from_slice(p);
                last = (n, t);
                Ok(())
            })
            .await
            .unwrap();
        assert_eq!((r.status, got.as_slice(), last), (200, &b"hello world!"[..], (12, Some(12))));
        let r = client.download(Request::get("http://f.test/ipa"), &mut |_, _, _| Err(Error::Cancelled)).await;
        assert!(matches!(r, Err(Error::Cancelled)));
    }
}
