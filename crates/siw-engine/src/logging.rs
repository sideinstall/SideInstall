//! Routes `tracing` output to a JS function, `globalThis.__siwLog(line)`.
//!
//! Redaction rule: idevice logs a parsed pairing file at debug level,
//! private key included, so that module is capped at `info`.

use std::io::Write;

use tracing_subscriber::filter::{LevelFilter, Targets};
use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::prelude::*;
use wasm_bindgen::prelude::*;

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_namespace = globalThis, js_name = __siwLog)]
    fn js_log(line: &str);
}

pub struct LineWriter(Vec<u8>);

impl Write for LineWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Drop for LineWriter {
    fn drop(&mut self) {
        if let Ok(text) = std::str::from_utf8(&self.0) {
            let text = text.trim_end();
            if !text.is_empty() {
                js_log(text);
            }
        }
    }
}

pub struct MakeLineWriter;

impl<'a> MakeWriter<'a> for MakeLineWriter {
    type Writer = LineWriter;

    fn make_writer(&'a self) -> Self::Writer {
        LineWriter(Vec::new())
    }
}

pub fn init(verbose: bool) {
    let default = if verbose { LevelFilter::DEBUG } else { LevelFilter::INFO };
    let filter = Targets::new()
        .with_default(default)
        // Never let pairing file contents reach the log.
        .with_target("idevice::remote_pairing::rp_pairing_file", LevelFilter::INFO)
        // One line per TCP segment is too much even when verbose.
        .with_target("jktcp", LevelFilter::INFO);

    let layer = tracing_subscriber::fmt::layer()
        .with_ansi(false)
        .without_time() // SystemTime panics on wasm32-unknown-unknown
        .with_writer(MakeLineWriter);

    // A second init (page reload in the same worker) is harmless.
    let _ = tracing_subscriber::registry().with(layer.with_filter(filter)).try_init();
}
