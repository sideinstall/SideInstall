//! Timers and the clock, natively (tokio) and in the browser (setTimeout,
//! Date.now through web-time; std's clock panics on wasm32-unknown-unknown).

use std::future::Future;
use std::time::Duration;

use futures::future::{Either, select};

use crate::Error;

/// Waits `d`. Natively this needs a tokio runtime with time enabled.
pub async fn sleep(d: Duration) {
    #[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
    wasmtimer::tokio::sleep(d).await;
    #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
    tokio::time::sleep(d).await;
}

/// `fut`, or [`Error::Timeout`] when it takes longer than `d`.
pub async fn timeout<T>(d: Duration, fut: impl Future<Output = Result<T, Error>>) -> Result<T, Error> {
    let fut = std::pin::pin!(fut);
    let timer = std::pin::pin!(sleep(d));
    match select(fut, timer).await {
        Either::Left((r, _)) => r,
        Either::Right(_) => Err(Error::Timeout),
    }
}

/// Milliseconds since the Unix epoch (0 if the clock is before it).
pub fn unix_time_ms() -> u64 {
    web_time::SystemTime::now()
        .duration_since(web_time::SystemTime::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Fills `buf` from the platform's secure random source (crypto.getRandomValues
/// in the browser).
pub fn random_bytes(buf: &mut [u8]) {
    getrandom::getrandom(buf).expect("no secure random source");
}
