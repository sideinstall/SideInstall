//! The time the CMS signature says it was made at. `SystemTime::now`
//! panics in wasm32-unknown-unknown, so there the browser's clock is read.

/// Unix seconds now.
#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
pub fn now() -> u64 {
    (js_sys::Date::now() / 1000.0) as u64
}

/// Unix seconds now.
#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
pub fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}
