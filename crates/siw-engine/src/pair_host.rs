//! Getting a pairing file: the page's side of docs/architecture.md section 5.4.
//!
//! The iPhone (Settings › Privacy & Security › Developer Mode › "Pair with …")
//! connects to a pairable host it found over mDNS. Safari can neither send
//! that mDNS nor accept the connection, so a LAN helper
//! (web/public/pair-helper.py) does just those two things. The page dials
//! the helper and hands it the announcement. When the iPhone connects, the
//! helper splices that connection onto the page's. Everything else
//! (identity, setup code, SRP pair-setup) runs here, through idevice's
//! `PairableHost` responder.
//!
//! Helper link, on the page's TCP connection to the helper:
//!
//! ```text
//! page → helper   "SIWH" | version u8 = 1 | interface IPv4 (4 bytes)
//!                 | u16 BE length | announcement | u16 BE length | goodbye
//! helper → page   "SIWA" | u8 length | helper version      advertising now
//!                 "SIWD" | u8 length | iPhone IPv4 text    then raw bytes
//!                 "SIWE" | u8 length | message             helper failed
//! ```

use std::net::Ipv4Addr;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use idevice::IdeviceError;
use idevice::remote_pairing::errors::RemotePairingError;
use idevice::remote_pairing::{PairableHost, PairableHostInfo, RpPairingFile, RpPairingSocket};
use serde_json::json;
use siw_net::{Dialer, JsDialer};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use wasm_bindgen::prelude::*;

use crate::mdns::{Announcement, TTL};
use crate::{dial, step_error};

#[cfg(not(target_arch = "wasm32"))]
use tokio::time::timeout;
#[cfg(target_arch = "wasm32")]
use wasmtimer::tokio::timeout;

pub const LINK_VERSION: u8 = 1;
/// The model the iPhone shows for this host. A Mac identifier, as idevice and
/// BariStore use: iOS treats the pairable host as a computer.
pub const MODEL: &str = "Mac17,7";

const HELPER_REPLY_SECS: u64 = 10;
/// From advertising until the iPhone connects: the user walks to Settings.
const WAIT_DEVICE_SECS: u64 = 10 * 60;
/// From the connection until pairing ends: passcode, then the code.
const PAIR_SECS: u64 = 5 * 60;

/// A non-secret, unique suffix for this pairing's identifier and host label.
pub fn unique_suffix() -> String {
    #[cfg(target_arch = "wasm32")]
    {
        let part = || (js_sys::Math::random() * 4_294_967_296.0) as u32;
        format!("{:08x}{:08x}", part(), part())
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        format!("{:016x}", nanos as u64)
    }
}

fn emit(on_event: &js_sys::Function, event: serde_json::Value) {
    let _ = on_event.call1(&JsValue::NULL, &JsValue::from_str(&event.to_string()));
}

/// The bytes the page sends right after connecting to the helper.
pub fn hello(interface: Ipv4Addr, announce: &[u8], goodbye: &[u8]) -> Vec<u8> {
    let mut out = b"SIWH".to_vec();
    out.push(LINK_VERSION);
    out.extend_from_slice(&interface.octets());
    for packet in [announce, goodbye] {
        out.extend_from_slice(&(packet.len() as u16).to_be_bytes());
        out.extend_from_slice(packet);
    }
    out
}

#[derive(Debug)]
pub enum LinkError {
    NotHelper,
    Helper(String),
    Io(std::io::Error),
}

impl std::fmt::Display for LinkError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LinkError::NotHelper => f.write_str("this port doesn't answer like the Sideinstall Web helper"),
            LinkError::Helper(m) => write!(f, "helper: {m}"),
            LinkError::Io(e) => write!(f, "connection to the helper broke: {e}"),
        }
    }
}

/// Reads one helper frame: 4-byte tag, u8 length, text.
pub async fn read_frame<S: tokio::io::AsyncRead + Unpin>(stream: &mut S) -> Result<([u8; 4], String), LinkError> {
    let mut tag = [0u8; 4];
    stream.read_exact(&mut tag).await.map_err(LinkError::Io)?;
    if !matches!(&tag, b"SIWA" | b"SIWD" | b"SIWE") {
        return Err(LinkError::NotHelper);
    }
    let len = stream.read_u8().await.map_err(LinkError::Io)? as usize;
    let mut text = vec![0u8; len];
    stream.read_exact(&mut text).await.map_err(LinkError::Io)?;
    let text = String::from_utf8_lossy(&text).into_owned();
    if &tag == b"SIWE" {
        return Err(LinkError::Helper(text));
    }
    Ok((tag, text))
}

fn link_error(step_name: &str, e: LinkError) -> JsValue {
    let code = match e {
        LinkError::NotHelper => "not_helper",
        LinkError::Helper(_) => "helper_error",
        LinkError::Io(_) => "connection_lost",
    };
    step_error(step_name, code, e)
}

fn pair_error(e: IdeviceError) -> JsValue {
    let code = match &e {
        IdeviceError::RemotePairing(RemotePairingError::SrpAuthFailed) => "wrong_code",
        IdeviceError::RemotePairing(RemotePairingError::PairingRejected(_)) => "rejected",
        _ if e.to_string().contains("device returned pairing error") => "rejected",
        _ => "failed",
    };
    step_error("pair", code, e)
}

/// Pairs one iPhone through a LAN helper. `on_event` gets JSON text:
/// `{"stage":"advertising"}`, `{"stage":"device_connected","deviceIp":…}`,
/// `{"stage":"code","code":"123456"}`, `{"stage":"paired"}`.
/// Resolves with JSON text holding the new pairing file (base64; it holds
/// the private key) and what the iPhone said about itself.
#[wasm_bindgen(js_name = pairViaHelper)]
pub async fn pair_via_helper(
    dialer: JsDialer,
    helper_host: String,
    helper_port: u16,
    device_port: u16,
    host_name: String,
    on_event: js_sys::Function,
) -> Result<String, JsValue> {
    let dialer = Dialer::new(dialer);
    let address: std::net::IpAddr = helper_host
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .parse()
        .map_err(|_| step_error("helper_address", "not_ip", "the helper address must be an IPv4 or IPv6 address"))?;
    // The interface the helper sends the announcement on. Reached over
    // IPv6, the page doesn't know the helper's IPv4: 0.0.0.0 lets it use its
    // default interface (the announcement then carries an AAAA record).
    let interface = match address {
        std::net::IpAddr::V4(a) => a,
        std::net::IpAddr::V6(_) => Ipv4Addr::UNSPECIFIED,
    };

    // A fresh host identity for this pairing. The identifier is a UUID made
    // from a unique name, so two pairings never share one on an iPhone.
    let suffix = unique_suffix();
    let mut pairing_file = RpPairingFile::generate(&format!("sideinstall-web-{suffix}"));
    let mut host_info = PairableHostInfo::generate(host_name.clone(), MODEL);
    host_info.identifier = pairing_file.identifier().to_string();
    let txt = host_info.mdns_txt_records(pairing_file.identifier());
    let host_label = format!("siw-{suffix}");
    let announcement = Announcement {
        instance: pairing_file.identifier(),
        host_label: &host_label,
        address,
        port: device_port,
        txt: &txt,
    };
    let announce = announcement.packet(TTL);
    let goodbye = announcement.packet(0);

    tracing::info!("dialing the helper at {helper_host}:{helper_port}");
    let mut stream = dial(&dialer, "dial_helper", &helper_host, helper_port).await?;
    stream
        .write_all(&hello(interface, &announce, &goodbye))
        .await
        .map_err(|e| link_error("helper", LinkError::Io(e)))?;

    let (tag, helper_version) = match timeout(Duration::from_secs(HELPER_REPLY_SECS), read_frame(&mut stream)).await {
        Ok(Ok(frame)) => frame,
        Ok(Err(e)) => return Err(link_error("helper", e)),
        Err(_) => return Err(step_error("helper", "not_helper", "no answer from the helper")),
    };
    if &tag != b"SIWA" {
        return Err(link_error("helper", LinkError::NotHelper));
    }
    tracing::info!("helper {helper_version} is advertising {host_name}");
    emit(&on_event, json!({ "stage": "advertising", "helper": helper_version, "hostName": host_name }));

    let device_ip = match timeout(Duration::from_secs(WAIT_DEVICE_SECS), read_frame(&mut stream)).await {
        Ok(Ok((tag, ip))) if &tag == b"SIWD" => ip,
        Ok(Ok(_)) => return Err(link_error("wait_device", LinkError::NotHelper)),
        Ok(Err(e)) => return Err(link_error("wait_device", e)),
        Err(_) => {
            return Err(step_error("wait_device", "timeout", format!(
                "the iPhone didn't connect within {} minutes", WAIT_DEVICE_SECS / 60
            )));
        }
    };
    tracing::info!("the iPhone connected from {device_ip}");
    emit(&on_event, json!({ "stage": "device_connected", "deviceIp": device_ip }));

    let mut host = PairableHost::new(RpPairingSocket::new_device(stream), host_info.clone());
    let events = on_event.clone();
    let accepted = timeout(
        Duration::from_secs(PAIR_SECS),
        host.accept(&mut pairing_file, move |code| {
            emit(&events, json!({ "stage": "code", "code": code }));
            async {}
        }),
    )
    .await;
    let peer = match accepted {
        Ok(Ok(peer)) => peer,
        Ok(Err(e)) => return Err(pair_error(e)),
        Err(_) => return Err(step_error("pair", "timeout", "pairing didn't finish within 5 minutes")),
    };
    tracing::info!("paired with {} ({})", peer.name, peer.model);
    emit(&on_event, json!({ "stage": "paired" }));

    Ok(json!({
        "pairingFile": B64.encode(pairing_file.to_bytes()),
        "identifier": pairing_file.identifier(),
        "hostName": host_name,
        "hostAltIrk": B64.encode(host_info.alt_irk),
        "deviceIp": device_ip,
        "device": {
            "name": peer.name,
            "model": peer.model,
            "udid": peer.remotepairing_udid,
        },
    })
    .to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hello_layout() {
        let h = hello(Ipv4Addr::new(192, 168, 68, 67), &[1, 2, 3], &[9]);
        assert_eq!(&h[..4], b"SIWH");
        assert_eq!(h[4], LINK_VERSION);
        assert_eq!(&h[5..9], &[192, 168, 68, 67]);
        assert_eq!(&h[9..11], &[0, 3]);
        assert_eq!(&h[11..14], &[1, 2, 3]);
        assert_eq!(&h[14..16], &[0, 1]);
        assert_eq!(h[16], 9);
        assert_eq!(h.len(), 17);
    }

    #[test]
    fn identifiers_differ_between_pairings() {
        let a = RpPairingFile::generate(&format!("sideinstall-web-{}", unique_suffix()));
        std::thread::sleep(Duration::from_millis(2));
        let b = RpPairingFile::generate(&format!("sideinstall-web-{}", unique_suffix()));
        assert_ne!(a.identifier(), b.identifier());
    }
}
