//! siw-engine: the Rust core that runs inside the engine Worker.
//!
//! Spike S1 lives here for now: pair-verify with an existing RPPairing file,
//! open the TLS-PSK tunnel, and read the RSD service list. S1 never pairs: a
//! failed verify is reported, not followed by pair-setup. Getting a pairing
//! file is its own flow, in `pair_host` (the iPhone dials us).

mod device;
mod entitlements;
#[cfg(feature = "flows")]
mod flows;
mod logging;
pub mod mdns;
pub mod pair_host;
pub mod pairing_file;
mod qr;
mod time;

use std::future::Future;
use std::time::Duration;

use idevice::provider::RsdProvider;
use idevice::remote_pairing::{
    RemotePairingClient, RpPairingFile, RpPairingSocket, connect_tls_psk_tunnel_native,
};
use idevice::rsd::RsdHandshake;
use idevice::tcp::adapter::Adapter;
use serde_json::json;
use siw_net::{DialError, Dialer, JsDialer};
use wasm_bindgen::prelude::*;

#[cfg(not(target_arch = "wasm32"))]
use tokio::time::timeout;
#[cfg(target_arch = "wasm32")]
use wasmtimer::tokio::timeout;

/// Name this host gives the iPhone during pair-verify.
const SENDING_HOST: &str = "Sideinstall-Web";

// Step time limits. idevice itself waits forever, so a port that takes the
// connection without answering would hang the whole flow without these.
const DIAL_SECS: u64 = 12;
const HANDSHAKE_SECS: u64 = 10;
const VERIFY_SECS: u64 = 15;
const LISTENER_SECS: u64 = 10;
const TUNNEL_SECS: u64 = 15;
const RSD_SECS: u64 = 15;

#[wasm_bindgen(start)]
fn start() {
    console_error_panic_hook::set_once();
}

/// Call once from the worker after defining `globalThis.__siwLog`.
#[wasm_bindgen(js_name = initLogging)]
pub fn init_logging(verbose: bool) {
    logging::init(verbose);
}

#[wasm_bindgen]
pub fn version() -> String {
    env!("CARGO_PKG_VERSION").to_string()
}

/// Describes a pairing file without revealing its keys. Returns JSON text.
#[wasm_bindgen(js_name = inspectPairingFile)]
pub fn inspect_pairing_file(bytes: &[u8]) -> String {
    pairing_file::summarize(bytes).to_string()
}

/// A throwaway RPPairing identity no iPhone trusts. For exercising the
/// transport and error paths without a real pairing file; pair-verify fails.
#[wasm_bindgen(js_name = generateTestPairingFile)]
pub fn generate_test_pairing_file() -> Vec<u8> {
    RpPairingFile::generate("siw-test").to_bytes()
}

/// A failure tagged with the step it happened in, for the UI's advice table.
fn step_error(step: &str, code: &str, detail: impl std::fmt::Display) -> JsValue {
    // The step travels as its own field; the UI shows it next to the message.
    let err = js_sys::Error::new(&detail.to_string());
    let _ = js_sys::Reflect::set(&err, &"step".into(), &step.into());
    let _ = js_sys::Reflect::set(&err, &"code".into(), &code.into());
    err.into()
}

/// Runs one step with a time limit, tagging any failure with the step name.
async fn step<T, E: std::fmt::Display>(
    name: &str,
    code: &str,
    secs: u64,
    fut: impl Future<Output = Result<T, E>>,
) -> Result<T, JsValue> {
    match timeout(Duration::from_secs(secs), fut).await {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(e)) => Err(step_error(name, code, e)),
        Err(_) => Err(step_error(name, "timeout", format!("no answer within {secs} s"))),
    }
}

async fn dial(dialer: &Dialer, name: &str, host: &str, port: u16) -> Result<tokio::io::DuplexStream, JsValue> {
    match timeout(Duration::from_secs(DIAL_SECS), dialer.dial_tcp(host, port)).await {
        Ok(Ok(stream)) => Ok(stream),
        Ok(Err(e)) => Err(dial_error(name, e)),
        Err(_) => Err(step_error(name, "timeout", format!("no answer within {DIAL_SECS} s"))),
    }
}

fn dial_error(step: &str, err: DialError) -> JsValue {
    step_error(step, err.code(), err)
}

/// Spike S1. Resolves with JSON text describing the tunnel and RSD services.
#[wasm_bindgen(js_name = s1Connect)]
pub async fn s1_connect(
    dialer: JsDialer,
    host: String,
    port: u16,
    pairing_file: Vec<u8>,
) -> Result<String, JsValue> {
    let dialer = Dialer::new(dialer);

    let mut rp_file = RpPairingFile::from_bytes(&pairing_file)
        .map_err(|e| step_error("pairing_file", "invalid", e))?;
    tracing::info!("pairing file parsed, host identifier {}", rp_file.identifier());

    tracing::info!("dialing pairing port {host}:{port}");
    let stream = dial(&dialer, "dial_pairing", &host, port).await?;

    let mut client = RemotePairingClient::new(RpPairingSocket::new(stream), SENDING_HOST);
    step("handshake", "not_pairing_port", HANDSHAKE_SECS, client.attempt_pair_verify()).await?;
    tracing::info!("RPPairing handshake answered");

    step("pair_verify", "verify_failed", VERIFY_SECS, client.validate_pairing(&mut rp_file)).await?;
    tracing::info!("pair-verify succeeded");

    let tunnel_port =
        step("create_listener", "failed", LISTENER_SECS, client.create_tcp_listener()).await?;
    tracing::info!("device opened tunnel listener on port {tunnel_port}");

    let tunnel_stream = dial(&dialer, "dial_tunnel", &host, tunnel_port).await?;
    let tunnel = step(
        "tunnel",
        "failed",
        TUNNEL_SECS,
        connect_tls_psk_tunnel_native(tunnel_stream, client.encryption_key()),
    )
    .await?;
    let info = tunnel.info.clone();
    tracing::info!(
        "tunnel up: client {} server {} mtu {} rsd port {}",
        info.client_address,
        info.server_address,
        info.mtu,
        info.server_rsd_port
    );

    let our_ip = info
        .client_address
        .parse()
        .map_err(|e| step_error("tunnel", "bad_address", e))?;
    let their_ip = info
        .server_address
        .parse()
        .map_err(|e| step_error("tunnel", "bad_address", e))?;
    let mut adapter = Adapter::new(Box::new(tunnel.into_inner()), our_ip, their_ip);
    adapter.set_mss((info.mtu as usize).saturating_sub(60));
    let mut handle = adapter.to_async_handle();

    let rsd_stream = step(
        "rsd_connect",
        "failed",
        RSD_SECS,
        handle.connect_to_service_port(info.server_rsd_port),
    )
    .await?;
    let rsd = step("rsd_handshake", "failed", RSD_SECS, RsdHandshake::new(rsd_stream)).await?;

    let mut services: Vec<&String> = rsd.services.keys().collect();
    services.sort();
    tracing::info!("RSD listed {} services", services.len());

    Ok(json!({
        "tunnel": {
            "clientAddress": info.client_address,
            "serverAddress": info.server_address,
            "mtu": info.mtu,
            "rsdPort": info.server_rsd_port,
        },
        "rsd": {
            "uuid": rsd.uuid,
            "protocolVersion": rsd.protocol_version,
            "serviceCount": services.len(),
            "services": services,
        },
    })
    .to_string())
}
