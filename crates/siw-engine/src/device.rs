//! A session with one iPhone, and the services installs use: pair-verify,
//! the TLS-PSK tunnel, RSD, then AFC (upload), installation_proxy (install,
//! app list) and misagent (provisioning profiles). docs/architecture.md §5.
//!
//! The web app keeps one `DeviceSession` per iPhone while it's reachable and
//! opens a new one when a call fails with a connection error.

use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use futures::lock::Mutex;
use idevice::RsdService;
use idevice::provider::RsdProvider;
use idevice::afc::AfcClient;
use idevice::afc::opcode::AfcFopenMode;
use idevice::installation_proxy::InstallationProxyClient;
use idevice::misagent::MisagentClient;
use idevice::remote_pairing::{RemotePairingClient, RpPairingFile, RpPairingSocket, connect_tls_psk_tunnel_native};
use idevice::rsd::RsdHandshake;
use idevice::tcp::adapter::Adapter;
use idevice::tcp::handle::AdapterHandle;
use js_sys::{Function, Promise};
use serde_json::{Value as Json, json};
use siw_net::{DialError, Dialer, JsDialer};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::future_to_promise;

use crate::{SENDING_HOST, dial, step, step_error};

#[cfg(not(target_arch = "wasm32"))]
use tokio::time::timeout;
#[cfg(target_arch = "wasm32")]
use wasmtimer::tokio::timeout;

const HANDSHAKE_SECS: u64 = 10;
const VERIFY_SECS: u64 = 15;
const LISTENER_SECS: u64 = 10;
const TUNNEL_SECS: u64 = 15;
const RSD_SECS: u64 = 15;
const SERVICE_SECS: u64 = 20;
/// installation_proxy can take minutes for a big app.
const INSTALL_SECS: u64 = 15 * 60;
/// AFC write size (BariStore uploads 1 MiB at a time).
const UPLOAD_CHUNK: usize = 1024 * 1024;
const STAGING_DIR: &str = "/PublicStaging";

/// RemotePairing's usual port; iOS hands ports out upward from here.
pub const PAIRING_PORT: u16 = 49152;
/// lockdownd; never the pairing service.
const LOCKDOWN_PORT: u16 = 62078;
const PROBE_PARALLEL: usize = 32;
const PROBE_DIAL_SECS: u64 = 2;
const PROBE_ANSWER_SECS: u64 = 3;
/// Stop scanning after this many ports in a row neither refuse nor answer.
const PROBE_MAX_SILENT: usize = 64;

pub(crate) struct Inner {
    handle: AdapterHandle,
    rsd: RsdHandshake,
}

/// An open tunnel to one iPhone. All methods return Promises.
#[wasm_bindgen]
pub struct DeviceSession {
    inner: Rc<Mutex<Inner>>,
    info: String,
}

fn promise<F>(fut: F) -> Promise
where
    F: std::future::Future<Output = Result<JsValue, JsValue>> + 'static,
{
    future_to_promise(fut)
}

pub(crate) fn emit(f: &Function, value: Json) {
    let _ = f.call1(&JsValue::NULL, &JsValue::from_str(&value.to_string()));
}

fn prop_text(rsd: &RsdHandshake, key: &str) -> Option<String> {
    rsd.properties.get(key).and_then(|v| v.as_string()).map(str::to_string)
}

/// Opens a session: pair-verify with `pairing_file`, the tunnel, RSD.
#[wasm_bindgen(js_name = openDeviceSession)]
pub async fn open_device_session(
    dialer: JsDialer,
    host: String,
    port: u16,
    pairing_file: Vec<u8>,
) -> Result<DeviceSession, JsValue> {
    let dialer = Dialer::new(dialer);
    let mut rp_file =
        RpPairingFile::from_bytes(&pairing_file).map_err(|e| step_error("pairing_file", "invalid", e))?;

    let stream = dial(&dialer, "dial_pairing", &host, port).await?;
    let mut client = RemotePairingClient::new(RpPairingSocket::new(stream), SENDING_HOST);
    step("handshake", "not_pairing_port", HANDSHAKE_SECS, client.attempt_pair_verify()).await?;
    step("pair_verify", "verify_failed", VERIFY_SECS, client.validate_pairing(&mut rp_file)).await?;
    let tunnel_port = step("create_listener", "failed", LISTENER_SECS, client.create_tcp_listener()).await?;
    let tunnel_stream = dial(&dialer, "dial_tunnel", &host, tunnel_port).await?;
    let tunnel = step(
        "tunnel",
        "failed",
        TUNNEL_SECS,
        connect_tls_psk_tunnel_native(tunnel_stream, client.encryption_key()),
    )
    .await?;
    let info = tunnel.info.clone();
    let our_ip = info.client_address.parse().map_err(|e| step_error("tunnel", "bad_address", e))?;
    let their_ip = info.server_address.parse().map_err(|e| step_error("tunnel", "bad_address", e))?;
    let mut adapter = Adapter::new(Box::new(tunnel.into_inner()), our_ip, their_ip);
    adapter.set_mss((info.mtu as usize).saturating_sub(60));
    let mut handle = adapter.to_async_handle();

    let rsd_stream = step("rsd_connect", "failed", RSD_SECS, handle.connect_to_service_port(info.server_rsd_port)).await?;
    let rsd = step("rsd_handshake", "failed", RSD_SECS, RsdHandshake::new(rsd_stream)).await?;

    let mut services: Vec<&String> = rsd.services.keys().collect();
    services.sort();
    let summary = json!({
        "host": host,
        "port": port,
        "udid": prop_text(&rsd, "UniqueDeviceID"),
        "productType": prop_text(&rsd, "ProductType"),
        "osVersion": prop_text(&rsd, "OSVersion"),
        "buildVersion": prop_text(&rsd, "BuildVersion"),
        "deviceClass": prop_text(&rsd, "DeviceClass"),
        "tunnel": {
            "clientAddress": info.client_address,
            "serverAddress": info.server_address,
            "mtu": info.mtu,
            "rsdPort": info.server_rsd_port,
        },
        "rsdUuid": rsd.uuid,
        "serviceCount": services.len(),
        "services": services,
    })
    .to_string();
    tracing::info!("device session open: {} services", rsd.services.len());
    Ok(DeviceSession { inner: Rc::new(Mutex::new(Inner { handle, rsd })), info: summary })
}

impl Inner {
    async fn afc(&mut self) -> Result<AfcClient, JsValue> {
        step("afc", "failed", SERVICE_SECS, AfcClient::connect_rsd(&mut self.handle, &mut self.rsd)).await
    }
    async fn installation_proxy(&mut self) -> Result<InstallationProxyClient, JsValue> {
        step(
            "installation_proxy",
            "failed",
            SERVICE_SECS,
            InstallationProxyClient::connect_rsd(&mut self.handle, &mut self.rsd),
        )
        .await
    }
    async fn misagent(&mut self) -> Result<MisagentClient, JsValue> {
        step("misagent", "failed", SERVICE_SECS, MisagentClient::connect_rsd(&mut self.handle, &mut self.rsd)).await
    }
}

fn plist_text(v: &plist::Value, key: &str) -> Option<String> {
    v.as_dictionary().and_then(|d| d.get(key)).and_then(|x| x.as_string()).map(str::to_string)
}

/// The plist inside a .mobileprovision (CMS-signed): its XML part.
pub fn profile_plist(profile: &[u8]) -> Option<plist::Dictionary> {
    let start = profile.windows(5).position(|w| w == b"<?xml")?;
    let end = profile.windows(8).rposition(|w| w == b"</plist>")? + 8;
    plist::from_bytes::<plist::Value>(&profile[start..end]).ok()?.into_dictionary()
}

fn date_text(v: Option<&plist::Value>) -> Option<String> {
    v.and_then(|d| d.as_date()).map(|d| {
        let t: std::time::SystemTime = d.into();
        let secs = t.duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        crate::time::rfc3339(secs)
    })
}

/// What the app list shows of a .mobileprovision.
pub fn profile_summary(profile: &[u8]) -> Json {
    let Some(d) = profile_plist(profile) else {
        return json!({ "valid": false });
    };
    let ents = d.get("Entitlements").and_then(|e| e.as_dictionary());
    json!({
        "valid": true,
        "uuid": d.get("UUID").and_then(|v| v.as_string()),
        "name": d.get("Name").and_then(|v| v.as_string()),
        "appIdName": d.get("AppIDName").and_then(|v| v.as_string()),
        "teamIds": d.get("TeamIdentifier").and_then(|v| v.as_array())
            .map(|a| a.iter().filter_map(|x| x.as_string()).collect::<Vec<_>>()),
        "teamName": d.get("TeamName").and_then(|v| v.as_string()),
        "applicationIdentifier": ents.and_then(|e| e.get("application-identifier")).and_then(|v| v.as_string()),
        "created": date_text(d.get("CreationDate")),
        "expires": date_text(d.get("ExpirationDate")),
        "certSerials": certificate_serials(&d),
    })
}

/// Serials (hex, as Apple's certificate list shows them) of the development
/// certificates a profile allows: the app it's for was signed with one of them.
fn certificate_serials(d: &plist::Dictionary) -> Vec<String> {
    d.get("DeveloperCertificates")
        .and_then(|v| v.as_array())
        .map(|certs| {
            certs
                .iter()
                .filter_map(|c| c.as_data())
                .filter_map(|der| siw_sign::certificate_info(der).ok())
                .map(|(serial, _)| serial)
                .collect()
        })
        .unwrap_or_default()
}

/// Whether two certificate serials (hex) are the same number: Apple's list
/// and the certificate itself may differ in case and leading zeros.
pub fn same_serial(a: &str, b: &str) -> bool {
    let trim = |s: &str| s.trim().trim_start_matches('0').to_ascii_uppercase();
    !a.trim().is_empty() && trim(a) == trim(b)
}

#[wasm_bindgen]
impl DeviceSession {
    /// JSON: udid, productType, osVersion, tunnel, services.
    #[wasm_bindgen(getter)]
    pub fn info(&self) -> String {
        self.info.clone()
    }

    /// User apps as JSON: [{bundleId, name, version, build, path, signer}].
    #[wasm_bindgen(js_name = listApps)]
    pub fn list_apps(&self) -> Promise {
        let inner = self.inner.clone();
        promise(async move {
            let mut s = inner.lock().await;
            let mut ip = s.installation_proxy().await?;
            let apps: HashMap<String, plist::Value> =
                step("list_apps", "failed", SERVICE_SECS, ip.get_apps(Some("User"), None)).await?;
            let mut out: Vec<Json> = apps
                .iter()
                .map(|(id, v)| {
                    json!({
                        "bundleId": id,
                        "name": plist_text(v, "CFBundleDisplayName").or_else(|| plist_text(v, "CFBundleName")),
                        "version": plist_text(v, "CFBundleShortVersionString"),
                        "build": plist_text(v, "CFBundleVersion"),
                        "path": plist_text(v, "Path"),
                        "signer": plist_text(v, "SignerIdentity"),
                    })
                })
                .collect();
            out.sort_by(|a, b| a["bundleId"].as_str().cmp(&b["bundleId"].as_str()));
            Ok(JsValue::from_str(&Json::Array(out).to_string()))
        })
    }

    /// Uploads `ipa` to /PublicStaging and installs it (over an existing
    /// install, keeping its data). `on_progress` gets JSON
    /// `{stage:"upload"|"install", done, total}` / `{stage:"install", percent}`.
    pub fn install(&self, ipa: Vec<u8>, name: String, on_progress: Function) -> Promise {
        let inner = self.inner.clone();
        promise(async move {
            let mut s = inner.lock().await;
            upload_and_install(&mut s, ipa, &name, &on_progress).await?;
            Ok(JsValue::NULL)
        })
    }

    /// Installs .mobileprovision files (a profile-only refresh).
    #[wasm_bindgen(js_name = installProfiles)]
    pub fn install_profiles(&self, profiles: js_sys::Array) -> Promise {
        let inner = self.inner.clone();
        let profiles: Vec<Vec<u8>> = profiles.iter().map(|p| js_sys::Uint8Array::new(&p).to_vec()).collect();
        promise(async move {
            let mut s = inner.lock().await;
            let mut mis = s.misagent().await?;
            for p in profiles {
                step("install_profile", "failed", SERVICE_SECS, mis.install(p)).await?;
            }
            Ok(JsValue::NULL)
        })
    }

    /// Installed profiles as JSON (see `profile_summary`).
    #[wasm_bindgen(js_name = listProfiles)]
    pub fn list_profiles(&self) -> Promise {
        let inner = self.inner.clone();
        promise(async move {
            let mut s = inner.lock().await;
            let mut mis = s.misagent().await?;
            let all = step("list_profiles", "failed", SERVICE_SECS, mis.copy_all()).await?;
            let out: Vec<Json> = all.iter().map(|p| profile_summary(p)).collect();
            Ok(JsValue::from_str(&Json::Array(out).to_string()))
        })
    }

    #[wasm_bindgen(js_name = removeProfile)]
    pub fn remove_profile(&self, uuid: String) -> Promise {
        let inner = self.inner.clone();
        promise(async move {
            let mut s = inner.lock().await;
            let mut mis = s.misagent().await?;
            step("remove_profile", "failed", SERVICE_SECS, mis.remove(&uuid)).await?;
            Ok(JsValue::NULL)
        })
    }
}

impl DeviceSession {
    /// The session's lock, for engine flows that need several services.
    pub(crate) fn inner(&self) -> Rc<Mutex<Inner>> {
        self.inner.clone()
    }
}

/// AFC upload to /PublicStaging, then installation_proxy (over an existing
/// install, keeping its data). Progress JSON: `{stage:"upload", done, total}`
/// then `{stage:"install", percent}`.
pub(crate) async fn upload_and_install(s: &mut Inner, ipa: Vec<u8>, name: &str, on_progress: &Function) -> Result<(), JsValue> {
    let safe: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '-' { c } else { '_' })
        .collect();
    let path = format!("{STAGING_DIR}/{safe}.ipa");

    let mut afc = s.afc().await?;
    let _ = afc.mk_dir(STAGING_DIR).await;
    let mut file = step("upload", "failed", SERVICE_SECS, afc.open_owned(path.clone(), AfcFopenMode::WrOnly)).await?;
    let total = ipa.len() as u64;
    let mut done = 0u64;
    for chunk in ipa.chunks(UPLOAD_CHUNK) {
        step("upload", "failed", SERVICE_SECS, file.write_entire(chunk)).await?;
        done += chunk.len() as u64;
        emit(on_progress, json!({ "stage": "upload", "done": done, "total": total }));
    }
    let mut afc = step("upload", "failed", SERVICE_SECS, file.close()).await?;
    drop(ipa);

    let mut ip = s.installation_proxy().await?;
    let progress = on_progress.clone();
    let result = timeout(
        Duration::from_secs(INSTALL_SECS),
        ip.install_with_callback(
            path.clone(),
            None,
            move |(percent, _): (u64, ())| {
                emit(&progress, json!({ "stage": "install", "percent": percent }));
                async {}
            },
            (),
        ),
    )
    .await;
    let _ = afc.remove(path).await;
    match result {
        Ok(Ok(())) => Ok(()),
        Ok(Err(e)) => Err(step_error("install", "failed", e)),
        Err(_) => Err(step_error("install", "timeout", "install didn't finish in time")),
    }
}

/// Bundle ids of the user apps on the device.
pub(crate) async fn device_bundle_ids(s: &mut Inner) -> Result<Vec<String>, JsValue> {
    let mut ip = s.installation_proxy().await?;
    let apps: HashMap<String, plist::Value> =
        step("list_apps", "failed", SERVICE_SECS, ip.get_apps(Some("User"), None)).await?;
    Ok(apps.into_keys().collect())
}

pub(crate) async fn install_profiles(s: &mut Inner, profiles: Vec<Vec<u8>>) -> Result<(), JsValue> {
    let mut mis = s.misagent().await?;
    for p in profiles {
        step("install_profile", "failed", SERVICE_SECS, mis.install(p)).await?;
    }
    Ok(())
}

/// What a knock on one port found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Knock {
    Answered,
    Refused,
    Silent,
}

async fn knock(dialer: &Dialer, host: &str, port: u16) -> Knock {
    let mut s = match timeout(Duration::from_secs(PROBE_DIAL_SECS), dialer.dial_tcp(host, port)).await {
        Ok(Ok(s)) => s,
        Ok(Err(DialError::Refused)) => return Knock::Refused,
        _ => return Knock::Silent,
    };
    let body = json!({"message": {"plain": {"_0": {"request": {"_0": {"handshake": {"_0": {
        "hostOptions": {"attemptPairVerify": true},
        "wireProtocolVersion": 19}}}}}}},
        "originatedBy": "host", "sequenceNumber": 0})
    .to_string();
    let mut frame = b"RPPairing".to_vec();
    frame.extend_from_slice(&(body.len() as u16).to_be_bytes());
    frame.extend_from_slice(body.as_bytes());
    if s.write_all(&frame).await.is_err() {
        return Knock::Refused;
    }
    let mut magic = [0u8; 9];
    match timeout(Duration::from_secs(PROBE_ANSWER_SECS), s.read_exact(&mut magic)).await {
        Ok(Ok(_)) if &magic == b"RPPairing" => Knock::Answered,
        Ok(_) => Knock::Refused,
        Err(_) => Knock::Silent,
    }
}

/// Finds the RemotePairing port: the hint, 49152, then upward (iOS gives
/// ports out in order), 32 at a time, stopping after a long silent run
/// (siboot's parameters; docs/architecture.md §5.2).
#[wasm_bindgen(js_name = findPairingPort)]
pub async fn find_pairing_port(dialer: JsDialer, host: String, hint: u16, on_progress: Function) -> Result<u16, JsValue> {
    let dialer = Dialer::new(dialer);
    let mut first = vec![];
    if hint != 0 {
        first.push(hint);
    }
    if hint != PAIRING_PORT {
        first.push(PAIRING_PORT);
    }
    for port in &first {
        match knock(&dialer, &host, *port).await {
            Knock::Answered => return Ok(*port),
            Knock::Silent if *port == PAIRING_PORT => {
                return Err(step_error("find_port", "no_answer", format!(
                    "{host} doesn't answer: is the iPhone on Wi-Fi, unlocked, with Developer Mode on?"
                )));
            }
            _ => {}
        }
    }
    let ports: Vec<u16> = (PAIRING_PORT + 1..=u16::MAX).filter(|p| *p != LOCKDOWN_PORT && !first.contains(p)).collect();
    let mut silent_run = 0usize;
    for batch in ports.chunks(PROBE_PARALLEL) {
        emit(&on_progress, json!({ "stage": "scan", "port": batch[0] }));
        let results = futures::future::join_all(batch.iter().map(|p| knock(&dialer, &host, *p))).await;
        for (port, r) in batch.iter().zip(results) {
            match r {
                Knock::Answered => return Ok(*port),
                Knock::Refused => silent_run = 0,
                Knock::Silent => silent_run += 1,
            }
        }
        if silent_run >= PROBE_MAX_SILENT {
            break;
        }
    }
    Err(step_error("find_port", "not_found", format!("no RemotePairing service found on {host}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serials_compare_as_numbers() {
        assert!(same_serial("0A1B", "a1b"));
        assert!(same_serial("7F00", "7f00"));
        assert!(!same_serial("7F00", "7F01"));
        assert!(!same_serial("", ""));
    }

    #[test]
    fn profile_summary_lists_its_certificates() {
        let der = include_bytes!("../../siw-sign/assets/certs/AppleWWDRCAG3.cer").to_vec();
        let (serial, _) = siw_sign::certificate_info(&der).unwrap();
        let mut d = plist::Dictionary::new();
        d.insert("UUID".into(), "u-1".into());
        d.insert("TeamName".into(), "Team".into());
        d.insert("TeamIdentifier".into(), plist::Value::Array(vec!["ABCDE12345".into()]));
        d.insert("DeveloperCertificates".into(), plist::Value::Array(vec![plist::Value::Data(der), plist::Value::Data(vec![1, 2])]));
        let mut ents = plist::Dictionary::new();
        ents.insert("application-identifier".into(), "ABCDE12345.com.example.app.ABCDE12345".into());
        d.insert("Entitlements".into(), plist::Value::Dictionary(ents));
        let mut xml = vec![];
        plist::to_writer_xml(&mut xml, &plist::Value::Dictionary(d)).unwrap();
        // As misagent hands it over: the XML inside a CMS envelope.
        let profile = [b"\x30\x80junk".as_slice(), &xml, b"\x00\x00tail"].concat();
        let s = profile_summary(&profile);
        assert_eq!(s["valid"], true);
        assert_eq!(s["teamName"], "Team");
        assert_eq!(s["applicationIdentifier"], "ABCDE12345.com.example.app.ABCDE12345");
        assert_eq!(s["certSerials"], json!([serial]));
    }
}
