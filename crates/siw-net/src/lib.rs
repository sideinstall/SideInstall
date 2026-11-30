//! Network glue between JavaScript connections and idevice.
//!
//! idevice wants `ReadWrite` streams, which must be `Send + Sync`. JS objects
//! are neither, so each JS connection is bridged through a `tokio::io::duplex`
//! pair: idevice gets one end, and two local tasks shuttle bytes between the
//! other end and the JS socket.

use std::rc::Rc;

use js_sys::Uint8Array;
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::spawn_local;

/// Buffer size of each duplex pipe.
const PIPE_CAPACITY: usize = 256 * 1024;
/// Largest chunk handed to JS in one `write` call.
const WRITE_CHUNK: usize = 64 * 1024;

#[wasm_bindgen(typescript_custom_section)]
const TS_TYPES: &'static str = r#"
/** One TCP connection provided by JavaScript. */
export interface JsSocket {
  /** Resolves with the next chunk, or `undefined` at end of stream. */
  read(): Promise<Uint8Array | undefined>;
  write(chunk: Uint8Array): Promise<void>;
  close(): void;
}

/**
 * Opens TCP connections. Rejects with an Error whose `code` is one of
 * "refused", "timeout", "blocked", "throttled", "unreachable" or "transport".
 */
export interface JsDialer {
  dial(host: string, port: number): Promise<JsSocket>;
}
"#;

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(typescript_type = "JsSocket")]
    pub type JsSocket;

    #[wasm_bindgen(method, catch)]
    async fn read(this: &JsSocket) -> Result<JsValue, JsValue>;

    #[wasm_bindgen(method, catch)]
    async fn write(this: &JsSocket, chunk: Uint8Array) -> Result<JsValue, JsValue>;

    #[wasm_bindgen(method)]
    fn close(this: &JsSocket);

    #[wasm_bindgen(typescript_type = "JsDialer")]
    pub type JsDialer;

    #[wasm_bindgen(method, catch)]
    async fn dial(this: &JsDialer, host: &str, port: u16) -> Result<JsValue, JsValue>;
}

/// Why a dial failed. Mirrors Wisp's CLOSE reasons where they overlap.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DialError {
    Refused,
    TimedOut,
    Blocked,
    Throttled,
    Unreachable,
    Transport(String),
}

impl DialError {
    pub fn code(&self) -> &'static str {
        match self {
            DialError::Refused => "refused",
            DialError::TimedOut => "timeout",
            DialError::Blocked => "blocked",
            DialError::Throttled => "throttled",
            DialError::Unreachable => "unreachable",
            DialError::Transport(_) => "transport",
        }
    }

    fn from_js(err: JsValue) -> Self {
        let code = js_sys::Reflect::get(&err, &JsValue::from_str("code"))
            .ok()
            .and_then(|v| v.as_string());
        match code.as_deref() {
            Some("refused") => DialError::Refused,
            Some("timeout") => DialError::TimedOut,
            Some("blocked") => DialError::Blocked,
            Some("throttled") => DialError::Throttled,
            Some("unreachable") => DialError::Unreachable,
            _ => DialError::Transport(js_error_message(&err)),
        }
    }
}

impl std::fmt::Display for DialError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DialError::Transport(msg) => write!(f, "transport error: {msg}"),
            other => f.write_str(other.code()),
        }
    }
}

impl std::error::Error for DialError {}

/// Best-effort text for a thrown JS value.
pub fn js_error_message(err: &JsValue) -> String {
    if let Some(e) = err.dyn_ref::<js_sys::Error>() {
        return String::from(e.message());
    }
    err.as_string().unwrap_or_else(|| format!("{err:?}"))
}

/// Opens TCP connections through a JS dialer.
pub struct Dialer {
    js: JsDialer,
}

impl Dialer {
    pub fn new(js: JsDialer) -> Self {
        Self { js }
    }

    pub async fn dial_tcp(&self, host: &str, port: u16) -> Result<DuplexStream, DialError> {
        let socket = self.js.dial(host, port).await.map_err(DialError::from_js)?;
        Ok(bridge(socket.unchecked_into()))
    }
}

/// Bridges a JS socket to a `DuplexStream` that idevice can use.
///
/// Dropping the returned stream closes the JS socket; the JS side ending its
/// stream shows up as end-of-file.
pub fn bridge(socket: JsSocket) -> DuplexStream {
    let (ours, theirs) = tokio::io::duplex(PIPE_CAPACITY);
    let (mut from_rust, mut to_rust) = tokio::io::split(theirs);
    let socket = Rc::new(socket);

    // JS -> Rust
    let reader = socket.clone();
    spawn_local(async move {
        loop {
            match reader.read().await {
                Ok(value) if value.is_undefined() || value.is_null() => break,
                Ok(value) => {
                    let chunk = Uint8Array::new(&value).to_vec();
                    if to_rust.write_all(&chunk).await.is_err() {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
        let _ = to_rust.shutdown().await;
    });

    // Rust -> JS
    spawn_local(async move {
        let mut buf = vec![0u8; WRITE_CHUNK];
        loop {
            match from_rust.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    let chunk = Uint8Array::from(&buf[..n]);
                    if socket.write(chunk).await.is_err() {
                        break;
                    }
                }
            }
        }
        socket.close();
    });

    ours
}
