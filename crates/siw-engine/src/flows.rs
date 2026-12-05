//! The engine's high-level flows: Apple sign-in, installing an IPA (App IDs,
//! certificate, profiles, signing, upload, install) and the profile-only
//! refresh. The naming rules and order follow BariStore's src/install.rs
//! (MIT), which is device-proven: App ID = original identifier + "." + team,
//! extensions under the app, a previous install's identifiers kept, app
//! groups only for the apps whose own code reads ALTAppGroups.
//!
//! Every function takes and returns JSON text; the web app owns all state.
//! `internet` is the dialer for Apple, anisette servers and downloads
//! (Wisp or tailscale-web), which may differ from the device's.

use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use js_sys::{Function, Promise};
use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};
use siw_apple::{AppId, AppleState, Developer, Prompter, SecondFactorAnswer, SecondFactorPrompt};
use siw_http::{BoxStream, Client, Connector, LocalFuture};
use siw_net::{DialError, Dialer, JsDialer};
use siw_sign::{BundleKind, BundleSign, Identity, SignPlan};
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::{JsFuture, future_to_promise};

use crate::device::{self, DeviceSession, emit};
use crate::entitlements;
use siw_apple::capabilities::Outlook;
use crate::step_error;

/// The machine name Apple shows next to our certificate.
const MACHINE_NAME: &str = "Sideinstall Web";
/// Feature key that turns on App Groups for an App ID.
const APP_GROUPS_FEATURE: &str = "APG3427HIY";
const INCREASED_MEMORY: &str = "com.apple.developer.kernel.increased-memory-limit";
/// The App Groups capability's name (siw_apple::capabilities), for reports
/// and the page's choices.
const APP_GROUPS: &str = "App Groups";
const APP_GROUPS_KEY: &str = "com.apple.security.application-groups";

// ---------------------------------------------------------------- transport

/// siw-http's connector over a JS dialer.
pub struct DialerConnector {
    dialer: Dialer,
}

impl Connector for DialerConnector {
    fn connect<'a>(&'a self, host: &'a str, port: u16) -> LocalFuture<'a, std::io::Result<BoxStream>> {
        Box::pin(async move {
            match self.dialer.dial_tcp(host, port).await {
                Ok(s) => Ok(Box::new(s) as BoxStream),
                Err(e) => {
                    let kind = match e {
                        DialError::Refused => std::io::ErrorKind::ConnectionRefused,
                        DialError::TimedOut => std::io::ErrorKind::TimedOut,
                        DialError::Blocked => std::io::ErrorKind::PermissionDenied,
                        _ => std::io::ErrorKind::Other,
                    };
                    Err(std::io::Error::new(kind, format!("{host}:{port}: {e}")))
                }
            }
        })
    }
}

fn http_client(dialer: JsDialer) -> Client {
    Client::new(Rc::new(DialerConnector { dialer: Dialer::new(dialer) }))
}

// ---------------------------------------------------------------- errors

fn apple_error(step: &str, e: siw_apple::Error) -> JsValue {
    use siw_apple::Error as E;
    let code = match &e {
        E::WrongPassword => "wrong_password".to_string(),
        E::TwoFactorCancelled => "cancelled".to_string(),
        E::NotSignedIn => "not_signed_in".to_string(),
        E::Anisette(_) => "anisette".to_string(),
        E::Apple { code, .. } => format!("apple_{code}"),
        E::Http(_) => "network".to_string(),
        E::Protocol(_) => "protocol".to_string(),
    };
    step_error(step, &code, e)
}

fn sign_error(step: &str, e: siw_sign::Error) -> JsValue {
    step_error(step, "failed", e)
}

fn json_error(step: &str, e: impl std::fmt::Display) -> JsValue {
    step_error(step, "bad_input", e)
}

fn parse_state(text: &str) -> Result<AppleState, JsValue> {
    if text.trim().is_empty() {
        return Ok(AppleState::default());
    }
    serde_json::from_str(text).map_err(|e| json_error("apple_state", e))
}

fn state_text(state: &AppleState) -> String {
    serde_json::to_string(state).unwrap_or_default()
}

/// Puts the latest Apple state on a failure, as `appleState`: sign-in keeps
/// new anisette identities even when it fails (a retry must not look like a
/// new Mac), and developer calls renew tokens and cache headers.
fn keep(err: JsValue, state: &AppleState) -> JsValue {
    let _ = js_sys::Reflect::set(&err, &"appleState".into(), &JsValue::from_str(&state_text(state)));
    err
}

// ---------------------------------------------------------------- sign-in

/// Asks the page through a JS function: `(promptJson) => Promise<answerJson>`.
struct JsPrompter {
    ask: Function,
}

impl Prompter for JsPrompter {
    fn second_factor<'a>(&'a self, prompt: SecondFactorPrompt) -> LocalFuture<'a, SecondFactorAnswer> {
        Box::pin(async move {
            let text = serde_json::to_string(&prompt).unwrap_or_default();
            let Ok(value) = self.ask.call1(&JsValue::NULL, &JsValue::from_str(&text)) else {
                return SecondFactorAnswer::Cancel;
            };
            let answer = match value.dyn_into::<Promise>() {
                Ok(p) => JsFuture::from(p).await.ok(),
                Err(v) => Some(v),
            };
            answer
                .and_then(|v| v.as_string())
                .and_then(|s| serde_json::from_str(&s).ok())
                .unwrap_or(SecondFactorAnswer::Cancel)
        })
    }
}

/// Signs in. Resolves `{state, account, teams}`. `ask` handles two-factor:
/// it gets a `SecondFactorPrompt` JSON and resolves a `SecondFactorAnswer`.
#[wasm_bindgen(js_name = appleSignIn)]
pub async fn apple_sign_in(
    internet: JsDialer,
    state: String,
    email: String,
    password: String,
    anisette_server: String,
    ask: Function,
) -> Result<String, JsValue> {
    let http = http_client(internet);
    let mut state = parse_state(&state)?;
    let prompter = JsPrompter { ask };
    let account = match siw_apple::sign_in(&http, &mut state, &email, &password, &anisette_server, &prompter).await {
        Ok(a) => a,
        Err(e) => return Err(keep(apple_error("sign_in", e), &state)),
    };
    let teams = match Developer::teams(&http, &mut state).await {
        Ok(t) => t,
        Err(e) => return Err(keep(apple_error("teams", e), &state)),
    };
    Ok(json!({ "state": state_text(&state), "account": account, "teams": teams }).to_string())
}

/// The account's teams. Resolves `{state, teams}`.
#[wasm_bindgen(js_name = appleTeams)]
pub async fn apple_teams(internet: JsDialer, state: String) -> Result<String, JsValue> {
    let http = http_client(internet);
    let mut state = parse_state(&state)?;
    let teams = match Developer::teams(&http, &mut state).await {
        Ok(t) => t,
        Err(e) => return Err(keep(apple_error("teams", e), &state)),
    };
    Ok(json!({ "state": state_text(&state), "teams": teams }).to_string())
}

#[wasm_bindgen(js_name = appleSignOut)]
pub fn apple_sign_out(state: String) -> Result<String, JsValue> {
    let mut state = parse_state(&state)?;
    siw_apple::sign_out(&mut state);
    Ok(state_text(&state))
}

/// The development certificates on the team. Resolves `{state, certificates}`.
#[wasm_bindgen(js_name = appleCertificates)]
pub async fn apple_certificates(internet: JsDialer, state: String, team_id: String) -> Result<String, JsValue> {
    let http = http_client(internet);
    let mut state = parse_state(&state)?;
    let certs = {
        let mut dev = Developer::new(&http, &mut state, &team_id);
        dev.certificates().await.map_err(|e| apple_error("certificates", e))
    };
    match certs {
        Ok(certs) => Ok(json!({ "state": state_text(&state), "certificates": certs }).to_string()),
        Err(e) => Err(keep(e, &state)),
    }
}

/// The identifiers of the team's App IDs (whether an IPA's own ones are the
/// team's: the install page offers keeping them). Resolves `{state, appIds}`.
#[wasm_bindgen(js_name = appleAppIds)]
pub async fn apple_app_ids(internet: JsDialer, state: String, team_id: String) -> Result<String, JsValue> {
    let http = http_client(internet);
    let mut state = parse_state(&state)?;
    let ids = {
        let mut dev = Developer::new(&http, &mut state, &team_id);
        dev.app_ids().await.map_err(|e| apple_error("app_ids", e))
    };
    match ids {
        Ok(ids) => {
            let ids: Vec<&str> = ids.iter().map(|a| a.identifier.as_str()).collect();
            Ok(json!({ "state": state_text(&state), "appIds": ids }).to_string())
        }
        Err(e) => Err(keep(e, &state)),
    }
}

#[wasm_bindgen(js_name = appleRevokeCertificate)]
pub async fn apple_revoke_certificate(internet: JsDialer, state: String, team_id: String, serial: String) -> Result<String, JsValue> {
    let http = http_client(internet);
    let mut state = parse_state(&state)?;
    let result = {
        let mut dev = Developer::new(&http, &mut state, &team_id);
        dev.revoke_certificate(&serial).await.map_err(|e| apple_error("revoke", e))
    };
    match result {
        Ok(()) => Ok(state_text(&state)),
        Err(e) => Err(keep(e, &state)),
    }
}

// ---------------------------------------------------------------- IPA

/// Reads an IPA: name, version, bundles, icon (data: URL).
#[wasm_bindgen(js_name = inspectIpa)]
pub fn inspect_ipa(ipa: &[u8]) -> Result<String, JsValue> {
    let info = siw_sign::inspect_ipa(ipa).map_err(|e| sign_error("inspect", e))?;
    let mut v = serde_json::to_value(&info).unwrap_or(Json::Null);
    if let Some(obj) = v.as_object_mut() {
        obj.insert(
            "icon".into(),
            info.icon_png
                .as_ref()
                .map(|png| Json::String(format!("data:image/png;base64,{}", B64.encode(png))))
                .unwrap_or(Json::Null),
        );
        obj.remove("icon_png");
    }
    Ok(v.to_string())
}

/// GET into memory through the internet dialer, with progress JSON
/// `{stage:"download", done, total}`.
#[wasm_bindgen(js_name = fetchBytes)]
pub async fn fetch_bytes(internet: JsDialer, url: String, on_progress: Function) -> Result<Vec<u8>, JsValue> {
    let http = http_client(internet);
    let mut out = Vec::new();
    let req = siw_http::Request { method: "GET".into(), url: url.clone(), headers: vec![], body: vec![] };
    let mut last_report = 0u64;
    let resp = http
        .download(req, &mut |chunk, done, total| {
            out.extend_from_slice(chunk);
            if done - last_report >= 512 * 1024 || Some(done) == total {
                last_report = done;
                emit(&on_progress, json!({ "stage": "download", "done": done, "total": total }));
            }
            Ok(())
        })
        .await
        .map_err(|e| step_error("download", "failed", e))?;
    if !(200..300).contains(&resp.status) {
        return Err(step_error("download", "http_status", format!("{url}: HTTP {}", resp.status)));
    }
    Ok(out)
}

/// GET text through the internet dialer (sources without CORS headers).
/// Settings › Network debug › curl: one HTTP/1.1 request through the
/// page's connection (Tailscale or a Wisp relay), with a `curl -v`-style
/// trace sent to `on_trace(kind, line)` as it happens: `*` connection steps,
/// `>` the request head, `<` each answer head. `headers` is JSON
/// `[[name, value], …]`. Resolves with `{status, headers, text, bytes}`;
/// `text` is the body as UTF-8 (invalid bytes replaced). No redirects are
/// followed; bodies over 4 MiB fail.
#[wasm_bindgen(js_name = httpDebug)]
pub async fn http_debug(
    dialer: JsDialer,
    method: String,
    url: String,
    headers: String,
    body: Vec<u8>,
    on_trace: Function,
) -> Result<String, JsValue> {
    let headers: Vec<(String, String)> =
        serde_json::from_str(&headers).map_err(|e| step_error("curl", "bad_headers", e))?;
    let http = http_client(dialer)
        .with_timeout(std::time::Duration::from_secs(30))
        .with_max_body(4 << 20);
    let req = siw_http::Request { method, url, headers, body };
    let mut trace = |kind: char, line: &str| {
        let _ = on_trace.call2(&JsValue::NULL, &JsValue::from_str(&kind.to_string()), &JsValue::from_str(line));
    };
    let resp = http.send_traced(req, &mut trace).await.map_err(|e| step_error("curl", "failed", e))?;
    Ok(json!({
        "status": resp.status,
        "headers": resp.headers,
        "text": String::from_utf8_lossy(&resp.body),
        "bytes": resp.body.len(),
    })
    .to_string())
}

/// IPA storage (WebDAV): one request through `dialer`. `headers` is JSON
/// `[[name, value], …]`. A body is written in pieces with progress JSON
/// `{stage:"store", done, total}`. Resolves with JSON `{status, headers,
/// text}`: the answer's body as UTF-8 (a PROPFIND's XML; at most 8 MiB).
#[wasm_bindgen(js_name = davSend)]
pub async fn dav_send(
    dialer: JsDialer,
    method: String,
    url: String,
    headers: String,
    body: Vec<u8>,
    on_progress: Function,
) -> Result<String, JsValue> {
    let headers: Vec<(String, String)> =
        serde_json::from_str(&headers).map_err(|e| step_error("storage", "bad_headers", e))?;
    let http = http_client(dialer).with_max_body(8 << 20);
    let req = siw_http::Request { method, url, headers, body: vec![] };
    let resp = if body.is_empty() {
        http.send(req).await
    } else {
        let mut last_report = 0u64;
        http.upload(req, &body, &mut |done, total| {
            if done - last_report >= 512 * 1024 || done == total {
                last_report = done;
                emit(&on_progress, json!({ "stage": "store", "done": done, "total": total }));
            }
        })
        .await
    }
    .map_err(|e| step_error("storage", "failed", e))?;
    Ok(json!({
        "status": resp.status,
        "headers": resp.headers,
        "text": String::from_utf8_lossy(&resp.body),
    })
    .to_string())
}

/// IPA storage (WebDAV): GET a file into memory through `dialer`, with
/// progress JSON `{stage:"download", done, total}`. Fails with kind
/// `http_status` (detail `HTTP <status>`) unless it is 2xx.
#[wasm_bindgen(js_name = davGet)]
pub async fn dav_get(dialer: JsDialer, url: String, headers: String, on_progress: Function) -> Result<Vec<u8>, JsValue> {
    let headers: Vec<(String, String)> =
        serde_json::from_str(&headers).map_err(|e| step_error("storage", "bad_headers", e))?;
    let http = http_client(dialer);
    let mut out = Vec::new();
    let req = siw_http::Request { method: "GET".into(), url, headers, body: vec![] };
    let mut last_report = 0u64;
    let resp = http
        .download(req, &mut |chunk, done, total| {
            out.extend_from_slice(chunk);
            if done - last_report >= 512 * 1024 || Some(done) == total {
                last_report = done;
                emit(&on_progress, json!({ "stage": "download", "done": done, "total": total }));
            }
            Ok(())
        })
        .await
        .map_err(|e| step_error("storage", "failed", e))?;
    if !(200..300).contains(&resp.status) {
        return Err(step_error("storage", "http_status", format!("HTTP {}", resp.status)));
    }
    Ok(out)
}

#[wasm_bindgen(js_name = fetchText)]
pub async fn fetch_text(internet: JsDialer, url: String) -> Result<String, JsValue> {
    let http = http_client(internet);
    let req = siw_http::Request {
        method: "GET".into(),
        url: url.clone(),
        headers: vec![("Accept".into(), "application/json, */*".into())],
        body: vec![],
    };
    let resp = http.send(req).await.map_err(|e| step_error("fetch", "failed", e))?;
    if !(200..300).contains(&resp.status) {
        return Err(step_error("fetch", "http_status", format!("{url}: HTTP {}", resp.status)));
    }
    String::from_utf8(resp.body).map_err(|e| step_error("fetch", "not_text", e))
}

// ---------------------------------------------------------------- install

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CertInput {
    pub p12: String,
    pub password: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallRequest {
    /// siw_apple::AppleState JSON.
    pub apple: String,
    pub team_id: String,
    pub device_udid: String,
    pub device_name: String,
    pub certificate: Option<CertInput>,
    /// Revoke this certificate first (the user picked it when Apple had no
    /// room for a new one).
    #[serde(default)]
    pub revoke_serial: Option<String>,
    /// Bundle path → identifier from the previous install of this app, so a
    /// reinstall keeps its App IDs (and its data on the device).
    #[serde(default)]
    pub previous: Option<BTreeMap<String, String>>,
    #[serde(default)]
    pub remove_extensions: bool,
    /// Extensions get no App ID of their own: they are signed with the main
    /// app's profile (SideStore's "Use Main Profile"), which saves free
    /// accounts' App IDs (10 a week).
    #[serde(default)]
    pub share_main_profile: bool,
    /// Every bundle keeps the IPA's own identifier (the developer installing
    /// their own build): App IDs the team already has are used as they are,
    /// others are registered, and Apple refuses an identifier another team
    /// owns. App groups are the ones the entitlements name.
    #[serde(default)]
    pub keep_bundle_ids: bool,
    #[serde(default)]
    pub display_name: Option<String>,
    /// The page's entitlement choices, by the bundle path of each App ID's
    /// bundle (an extension sharing the main app's profile: the main
    /// app's).
    #[serde(default)]
    pub entitlements: BTreeMap<String, entitlements::Choices>,
    /// The team is a free one: capabilities only paid teams get aren't
    /// asked for (they are reported as needing a paid account).
    #[serde(default)]
    pub free_account: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct AppIdOut {
    identifier: String,
    app_id_id: String,
    expires: Option<String>,
}

/// The installed identifier for an original one (BariStore's new_identifier).
pub fn new_identifier(original: &str, team: &str) -> String {
    if original.ends_with(&format!(".{team}")) { original.to_string() } else { format!("{original}.{team}") }
}

/// `original` + 2, 3… when an app on the device already uses the own one.
fn fresh_identifier(original: &str, team: &str, on_device: &[String]) -> String {
    let own = new_identifier(original, team);
    if !on_device.contains(&own) {
        return own;
    }
    let base = own.strip_suffix(&format!(".{team}")).unwrap_or(&own).to_string();
    (2..).map(|n| format!("{base}{n}.{team}")).find(|id| !on_device.contains(id)).unwrap_or(own)
}

/// Identifiers for the app and its extensions: kept from the previous
/// install, else under the main app's new identifier.
fn identifiers(
    bundles: &[&siw_sign::BundleInfo],
    main: &siw_sign::BundleInfo,
    main_new: &str,
    previous: Option<&BTreeMap<String, String>>,
) -> BTreeMap<String, String> {
    bundles
        .iter()
        .map(|b| {
            let id = if b.path == main.path {
                main_new.to_string()
            } else if let Some(kept) =
                previous.and_then(|p| p.get(&b.path)).filter(|id| id.starts_with(&format!("{main_new}.")))
            {
                kept.clone()
            } else if let Some(rest) = b.bundle_id.strip_prefix(&format!("{}.", main.bundle_id)) {
                format!("{main_new}.{rest}")
            } else {
                format!("{main_new}.{}", b.bundle_id.rsplit('.').next().unwrap_or("extension"))
            };
            (b.path.clone(), id)
        })
        .collect()
}

/// The app group an app's own code looks up (BariStore's group_for).
fn group_for(original_main: &str, team: &str, info: &siw_sign::IpaInfo) -> Option<String> {
    let paths: Vec<&str> = info.bundles.iter().map(|b| b.path.as_str()).collect();
    group_for_paths(original_main, team, &paths)
}

/// [`group_for`] from the bundles' paths.
pub fn group_for_paths(original_main: &str, team: &str, paths: &[&str]) -> Option<String> {
    let base = original_main.trim_end_matches(".Beta");
    let has_sidestore = paths.iter().any(|p| p.contains("SideStoreApp.framework"));
    if base == "com.kdt.livecontainer" && has_sidestore {
        return Some(format!("group.com.SideStore.SideStore.{team}"));
    }
    if base == "com.SideStore.SideStore" || base == "com.rileytestut.AltStore" || base == "com.kdt.livecontainer" {
        return Some(format!("group.{original_main}.{team}"));
    }
    None
}

/// Keeping the identifiers: each App ID (bundle path → its paths' groups)
/// gets the app groups its bundles' entitlements name, made on the team
/// when it has none by that name. Err: what Apple said last, for the report.
async fn assign_own_groups(
    dev: &mut Developer<'_>,
    app_ids: &HashMap<String, AppId>,
    asked: &BTreeMap<String, Vec<String>>,
    app_name: &str,
) -> Result<(), String> {
    let mut on_team = dev.app_groups().await.map_err(|e| e.to_string())?;
    let mut failed = None;
    for (path, wanted) in asked {
        let mut groups = vec![];
        for id in wanted {
            match on_team.iter().find(|g| &g.identifier == id) {
                Some(g) => groups.push(g.clone()),
                None => match dev.add_app_group(id, &format!("{app_name} group")).await {
                    Ok(g) => {
                        on_team.push(g.clone());
                        groups.push(g);
                    }
                    Err(e) => {
                        tracing::warn!("app group {id} refused: {e}");
                        failed = Some(e.to_string());
                    }
                },
            }
        }
        if !groups.is_empty()
            && let Err(e) = dev.assign_app_groups(&app_ids[path], &groups).await
        {
            tracing::warn!("app groups for {path} refused: {e}");
            failed = Some(e.to_string());
        }
    }
    failed.map_or(Ok(()), Err)
}

fn random_password() -> String {
    let mut bytes = [0u8; 12];
    #[cfg(target_arch = "wasm32")]
    for b in bytes.iter_mut() {
        *b = (js_sys::Math::random() * 256.0) as u8;
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let t = crate::time::now_secs().to_le_bytes();
        bytes[..8].copy_from_slice(&t);
    }
    B64.encode(bytes)
}

/// The signing identity: the stored certificate when Apple still has it,
/// else a new one. Returns the identity and the certificate record.
async fn certificate(
    dev: &mut Developer<'_>,
    stored: Option<&CertInput>,
    revoke_serial: Option<&str>,
    on_event: &Function,
) -> Result<(Identity, Json), JsValue> {
    emit(on_event, json!({ "stage": "certificate" }));
    let on_team = dev.certificates().await.map_err(|e| apple_error("certificates", e))?;
    if let Some(stored) = stored {
        let p12 = B64.decode(&stored.p12).map_err(|e| json_error("certificate", e))?;
        let identity = siw_sign::identity_from_p12(&p12, &stored.password).map_err(|e| sign_error("certificate", e))?;
        let (serial, expires) = siw_sign::certificate_info(&identity.cert_der).map_err(|e| sign_error("certificate", e))?;
        if on_team.iter().any(|c| device::same_serial(&c.serial, &serial)) {
            let record = json!({ "p12": stored.p12, "password": stored.password, "serial": serial,
                                 "expires": expires, "machineName": MACHINE_NAME, "new": false });
            return Ok((identity, record));
        }
        tracing::info!("stored certificate {serial} is no longer on the team; making a new one");
    }
    if let Some(serial) = revoke_serial {
        dev.revoke_certificate(serial).await.map_err(|e| apple_error("revoke", e))?;
    }
    let (key_der, csr_der) = siw_sign::new_key_and_csr(MACHINE_NAME).map_err(|e| sign_error("certificate", e))?;
    let cert = match dev.submit_csr(&csr_der, MACHINE_NAME).await {
        Ok(cert) => cert,
        Err(e) => {
            // Usually: no room for another development certificate. The page
            // lists them and asks which to revoke.
            let list = serde_json::to_value(&on_team).unwrap_or(Json::Null);
            let err = apple_error("certificate", e);
            let _ = js_sys::Reflect::set(&err, &"certificates".into(), &JsValue::from_str(&list.to_string()));
            return Err(err);
        }
    };
    let cert_der = match cert.der.clone() {
        Some(der) => der,
        None => dev
            .certificates()
            .await
            .map_err(|e| apple_error("certificates", e))?
            .into_iter()
            .find(|c| c.serial.eq_ignore_ascii_case(&cert.serial))
            .and_then(|c| c.der)
            .ok_or_else(|| step_error("certificate", "missing", "Apple didn't return the new certificate"))?,
    };
    let identity = Identity { cert_der, key_der };
    let password = random_password();
    let p12 = siw_sign::identity_to_p12(&identity, &password).map_err(|e| sign_error("certificate", e))?;
    let (serial, expires) = siw_sign::certificate_info(&identity.cert_der).map_err(|e| sign_error("certificate", e))?;
    let record = json!({ "p12": B64.encode(p12), "password": password, "serial": serial,
                         "expires": expires, "machineName": MACHINE_NAME, "new": true });
    Ok((identity, record))
}

fn profile_expiry(profile: &[u8]) -> Option<String> {
    device::profile_summary(profile)["expires"].as_str().map(str::to_string)
}

#[wasm_bindgen]
impl DeviceSession {
    /// Installs an IPA end to end. `request` is an `InstallRequest` (JSON).
    /// Events (JSON) on `on_event`: `{stage: "reading" | "device" |
    /// "certificate" | "app_ids" | "profiles" | "signing" | "upload" |
    /// "install", ...}`. Resolves `{apple, certificate, app}`.
    #[wasm_bindgen(js_name = installApp)]
    pub fn install_app(&self, internet: JsDialer, ipa: Vec<u8>, request: String, on_event: Function) -> Promise {
        let inner = self.inner();
        future_to_promise(async move {
            let req: InstallRequest = serde_json::from_str(&request).map_err(|e| json_error("install_request", e))?;
            let http = http_client(internet);
            let mut state = parse_state(&req.apple)?;
            let team = req.team_id.clone();
            let outcome: Result<JsValue, JsValue> = async {

            emit(&on_event, json!({ "stage": "reading" }));
            let info = siw_sign::inspect_ipa(&ipa).map_err(|e| sign_error("inspect", e))?;
            let main = info
                .bundles
                .iter()
                .find(|b| b.kind == BundleKind::App)
                .cloned()
                .ok_or_else(|| step_error("inspect", "no_app", "the IPA has no app"))?;
            let removed: Vec<String> = if req.remove_extensions {
                info.bundles.iter().filter(|b| b.kind == BundleKind::AppExtension).map(|b| b.path.clone()).collect()
            } else {
                vec![]
            };
            let mut apps: Vec<&siw_sign::BundleInfo> = info
                .bundles
                .iter()
                .filter(|b| b.kind != BundleKind::Other && !removed.contains(&b.path))
                .collect();
            apps.sort_by_key(|b| b.path.matches('/').count());

            let on_device = {
                let mut s = inner.lock().await;
                device::device_bundle_ids(&mut s).await?
            };

            let (identity, cert_record, app_ids, profiles, ids, group, own_groups, refused, wanted, off) = {
                let mut dev = Developer::new(&http, &mut state, &team);

                emit(&on_event, json!({ "stage": "device" }));
                let devices = dev.devices().await.map_err(|e| apple_error("devices", e))?;
                if !devices.iter().any(|d| d.udid.eq_ignore_ascii_case(&req.device_udid)) {
                    dev.register_device(&req.device_udid, &req.device_name)
                        .await
                        .map_err(|e| apple_error("register_device", e))?;
                }

                let (identity, cert_record) =
                    certificate(&mut dev, req.certificate.as_ref(), req.revoke_serial.as_deref(), &on_event).await?;

                emit(&on_event, json!({ "stage": "app_ids" }));
                let existing = dev.app_ids().await.map_err(|e| apple_error("app_ids", e))?;
                let keep_ids = req.keep_bundle_ids;
                let ids = if keep_ids {
                    apps.iter().map(|b| (b.path.clone(), b.bundle_id.clone())).collect()
                } else {
                    let mut main_new = req
                        .previous
                        .as_ref()
                        .and_then(|p| p.get(&main.path).cloned())
                        .unwrap_or_else(|| new_identifier(&main.bundle_id, &team));
                    if req.previous.is_none() && existing.iter().any(|a| a.identifier == main_new) {
                        main_new = fresh_identifier(&main.bundle_id, &team, &on_device);
                    }
                    identifiers(&apps, &main, &main_new, req.previous.as_ref())
                };
                // The bundles that get an App ID and a profile of their own.
                let own: Vec<&siw_sign::BundleInfo> = if req.share_main_profile {
                    vec![&main]
                } else {
                    apps.clone()
                };

                let mut app_ids: HashMap<String, AppId> = HashMap::new();
                for b in &own {
                    let new_id = &ids[&b.path];
                    let app_id = match existing.iter().find(|a| &a.identifier == new_id) {
                        Some(a) => a.clone(),
                        None => {
                            let name = if b.path == main.path { info.name.clone() } else { b.executable.clone() };
                            dev.add_app_id(new_id, &name).await.map_err(|e| {
                                let text = e.to_string();
                                if text.contains("maximum") || text.contains("9401") {
                                    step_error("app_ids", "app_id_limit", format!(
                                        "Apple has no App ID left this week for {name}. Sharing the main app's profile \
                                         with the extensions, or removing them, needs fewer. ({text})"
                                    ))
                                } else if keep_ids && text.contains("not available") {
                                    step_error("app_ids", "bundle_id_taken", format!(
                                        "Apple won't register {new_id} for this team: another team owns it. \
                                         Install it without keeping the bundle ID. ({text})"
                                    ))
                                } else {
                                    apple_error("app_ids", e)
                                }
                            })?
                        }
                    };
                    app_ids.insert(b.path.clone(), app_id);
                }

                // What each App ID's bundles ask for (extensions that share the
                // main profile: on the main App ID), with the page's choices.
                let mut wanted: BTreeMap<String, plist::Dictionary> = BTreeMap::new();
                for b in &apps {
                    let on = if app_ids.contains_key(&b.path) { &b.path } else { &main.path };
                    let target = wanted.entry(on.clone()).or_default();
                    for (k, v) in entitlements::parse(b.entitlements.as_deref()) {
                        if !target.contains_key(&k) {
                            target.insert(k, v);
                        }
                    }
                }
                let mut off: Vec<(String, String)> = vec![];
                for (path, ents) in wanted.iter_mut() {
                    if let Some(choices) = req.entitlements.get(path) {
                        for o in entitlements::apply(ents, choices) {
                            if !off.contains(&o) {
                                off.push(o);
                            }
                        }
                    }
                }
                let groups_off = |path: &str| req.entitlements.get(path).is_some_and(|c| c.drop.iter().any(|n| n == APP_GROUPS));

                // Capabilities the entitlements ask for: Increased Memory Limit
                // (another API) first, then updateAppId features, then App
                // Groups. A refusal only leaves that capability out.
                emit(&on_event, json!({ "stage": "capabilities" }));
                let mut refused: BTreeMap<String, String> = BTreeMap::new();
                for (path, ents) in &wanted {
                    if ents.contains_key(INCREASED_MEMORY)
                        && let Err(e) = dev.enable_increased_memory(&app_ids[path]).await
                    {
                        tracing::warn!("Increased Memory Limit refused: {e}");
                        refused.insert("Increased Memory Limit".into(), e.to_string());
                    }
                }
                for (path, ents) in &wanted {
                    let mut done: Vec<&str> = vec![];
                    for (key, value) in ents {
                        let (cap, o) = siw_apple::capabilities::outlook(key, req.free_account);
                        let Some((feature, v)) = entitlements::feature_for(key, value).filter(|_| o == Outlook::Enable)
                        else {
                            continue;
                        };
                        if done.contains(&feature) {
                            continue;
                        }
                        done.push(feature);
                        let app_id = app_ids[path].clone();
                        if app_id.features.get(feature) == Some(&v) {
                            continue;
                        }
                        let name = cap.map_or(key.as_str(), |c| c.name);
                        match dev.update_app_id(&app_id, json!({ feature: v })).await {
                            Ok(updated) => {
                                tracing::info!("turned on {name} for {}", app_id.identifier);
                                app_ids.insert(path.clone(), updated);
                            }
                            Err(e) => {
                                tracing::warn!("{name} refused for {}: {e}", app_id.identifier);
                                refused.insert(name.to_string(), e.to_string());
                            }
                        }
                    }
                }

                // Our group for apps that read ALTAppGroups; none when the
                // identifiers are kept (their groups are the developer's).
                let group = if keep_ids || groups_off(&main.path) { None } else { group_for(&main.bundle_id, &team, &info) };
                if let Some(group_id) = &group {
                    let groups = dev.app_groups().await.map_err(|e| apple_error("app_groups", e))?;
                    let group_obj = match groups.into_iter().find(|g| &g.identifier == group_id) {
                        Some(g) => g,
                        None => dev
                            .add_app_group(group_id, &format!("{} group", info.name))
                            .await
                            .map_err(|e| apple_error("app_groups", e))?,
                    };
                    for b in &own {
                        let app_id = app_ids[&b.path].clone();
                        let updated = dev
                            .update_app_id(&app_id, json!({ APP_GROUPS_FEATURE: true }))
                            .await
                            .map_err(|e| apple_error("app_groups", e))?;
                        dev.assign_app_groups(&updated, std::slice::from_ref(&group_obj))
                            .await
                            .map_err(|e| apple_error("app_groups", e))?;
                        // Given, whether or not the bundle names it.
                        let groups = plist::Value::Array(vec![plist::Value::String(group_id.clone())]);
                        let w = wanted.entry(b.path.clone()).or_default();
                        if !w.contains_key(APP_GROUPS_KEY) {
                            w.insert(APP_GROUPS_KEY.into(), groups);
                        }
                    }
                }
                // Keeping the identifiers: the groups the entitlements name,
                // on the App IDs whose bundles ask for them.
                let mut own_groups = false;
                if keep_ids {
                    let mut asked: BTreeMap<String, Vec<String>> = BTreeMap::new();
                    for b in &apps {
                        let on = if app_ids.contains_key(&b.path) { &b.path } else { &main.path };
                        if groups_off(on) {
                            continue;
                        }
                        let list = asked.entry(on.clone()).or_default();
                        for g in &b.app_groups {
                            if !list.contains(g) {
                                list.push(g.clone());
                            }
                        }
                    }
                    asked.retain(|_, list| !list.is_empty());
                    if !asked.is_empty() {
                        own_groups = true;
                        if let Err(why) = assign_own_groups(&mut dev, &app_ids, &asked, &info.name).await {
                            refused.insert(APP_GROUPS.into(), why);
                        }
                    }
                }

                emit(&on_event, json!({ "stage": "profiles" }));
                let mut profiles: HashMap<String, Vec<u8>> = HashMap::new();
                for b in &own {
                    let profile = dev.profile(&app_ids[&b.path]).await.map_err(|e| apple_error("profiles", e))?;
                    profiles.insert(b.path.clone(), profile.data);
                }
                (identity, cert_record, app_ids, profiles, ids, group, own_groups, refused, wanted, off)
            };

            emit(&on_event, json!({ "stage": "signing" }));
            let plan = SignPlan {
                team_id: team.clone(),
                bundles: apps
                    .iter()
                    .map(|b| BundleSign {
                        path: b.path.clone(),
                        new_bundle_id: ids[&b.path].clone(),
                        // Without a profile of its own: the main app's.
                        main_profile: !profiles.contains_key(&b.path),
                        profile: profiles.get(&b.path).unwrap_or(&profiles[&main.path]).clone(),
                        // Capabilities its App ID has that it isn't given.
                        leave_out: {
                            let owner = if profiles.contains_key(&b.path) { &b.path } else { &main.path };
                            let held = siw_sign::profile_entitlements(&profiles[owner]).unwrap_or_default();
                            entitlements::leave_out(&held, wanted.get(owner).unwrap_or(&plist::Dictionary::new()))
                        },
                        info_additions: group.as_ref().map(|g| {
                            format!(
                                "<?xml version=\"1.0\" encoding=\"UTF-8\"?><plist version=\"1.0\"><dict>\
                                 <key>ALTAppGroups</key><array><string>{g}</string></array></dict></plist>"
                            )
                        }),
                    })
                    .collect(),
                remove: removed.clone(),
                display_name: req.display_name.clone(),
            };
            let signed = siw_sign::sign_ipa(&ipa, &identity, &plan, &mut |p| {
                emit(&on_event, json!({ "stage": "signing", "done": p.done_bytes, "total": p.total_bytes }));
            })
            .map_err(|e| sign_error("signing", e))?;
            drop(ipa);

            let main_new = ids[&main.path].clone();
            {
                let mut s = inner.lock().await;
                device::upload_and_install(&mut s, signed, &main_new, &on_event).await?;
            }

            let expires = profiles.values().filter_map(|p| profile_expiry(p)).min();
            // What each App ID asked for against what its profile holds.
            let asked: Vec<(plist::Dictionary, plist::Dictionary)> = profiles
                .iter()
                .map(|(path, profile)| {
                    (wanted.get(path).cloned().unwrap_or_default(), siw_sign::profile_entitlements(profile).unwrap_or_default())
                })
                .collect();
            let capabilities =
                entitlements::report(&asked, req.free_account, &refused, group.is_some() || own_groups, &off);
            for c in capabilities.iter().filter(|c| c.outcome != "enabled") {
                tracing::info!("without {} ({}): {}", c.name, c.entitlement, c.outcome);
            }
            let app_ids_out: Vec<AppIdOut> = apps
                .iter()
                .filter_map(|b| app_ids.get(&b.path))
                .map(|a| {
                    AppIdOut { identifier: a.identifier.clone(), app_id_id: a.id.clone(), expires: a.expires.clone() }
                })
                .collect();
            let icon = info.icon_png.as_ref().map(|png| format!("data:image/png;base64,{}", B64.encode(png)));
            Ok(JsValue::from_str(
                &json!({
                    "apple": state_text(&state),
                    "certificate": cert_record,
                    "app": {
                        "bundleId": main_new,
                        "originalBundleId": main.bundle_id,
                        "name": req.display_name.clone().unwrap_or(info.name.clone()),
                        "version": info.short_version,
                        "appIds": app_ids_out,
                        "bundleIds": ids,
                        "removedExtensions": removed,
                        "sharesMainProfile": req.share_main_profile && apps.len() > 1,
                        "keepsBundleIds": req.keep_bundle_ids,
                        "capabilities": capabilities,
                        "expires": expires,
                        "certSerial": cert_record["serial"],
                        "icon": icon,
                    },
                })
                .to_string(),
            ))
            }
            .await;
            outcome.map_err(|e| keep(e, &state))
        })
    }

    /// Profile-only refresh: new profiles for the app's App IDs through
    /// misagent, nothing signed or uploaded. `request`: `{apple, teamId,
    /// certSerial, certSerials?, appIds: [{identifier}]}`; `certSerials` are
    /// other certificates it may have been signed with (an app found on the
    /// iPhone: its profile allows several), and one of them all must still be
    /// on the team. Resolves `{apple, expires}` or `{apple, needsReinstall:
    /// reason}` when the certificate or an App ID is gone.
    #[wasm_bindgen(js_name = refreshApp)]
    pub fn refresh_app(&self, internet: JsDialer, request: String, on_event: Function) -> Promise {
        let inner = self.inner();
        future_to_promise(async move {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Id {
                identifier: String,
            }
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Req {
                apple: String,
                team_id: String,
                cert_serial: String,
                #[serde(default)]
                cert_serials: Vec<String>,
                app_ids: Vec<Id>,
            }
            let req: Req = serde_json::from_str(&request).map_err(|e| json_error("refresh_request", e))?;
            let http = http_client(internet);
            let mut state = parse_state(&req.apple)?;
            let checked: Result<Result<Vec<Vec<u8>>, &'static str>, JsValue> = async {
                let mut dev = Developer::new(&http, &mut state, &req.team_id);
                emit(&on_event, json!({ "stage": "certificate" }));
                let certs = dev.certificates().await.map_err(|e| apple_error("certificates", e))?;
                let signed_with = |serial: &str| {
                    device::same_serial(serial, &req.cert_serial)
                        || req.cert_serials.iter().any(|s| device::same_serial(serial, s))
                };
                Ok(if !certs.iter().any(|c| signed_with(&c.serial)) {
                    Err("certificate")
                } else {
                    emit(&on_event, json!({ "stage": "app_ids" }));
                    let existing = dev.app_ids().await.map_err(|e| apple_error("app_ids", e))?;
                    let mut found = vec![];
                    for id in &req.app_ids {
                        match existing.iter().find(|a| a.identifier == id.identifier) {
                            Some(a) => found.push(a.clone()),
                            None => {
                                found.clear();
                                break;
                            }
                        }
                    }
                    if found.len() != req.app_ids.len() {
                        Err("app_id")
                    } else {
                        emit(&on_event, json!({ "stage": "profiles" }));
                        let mut profiles = vec![];
                        for a in &found {
                            profiles.push(dev.profile(a).await.map_err(|e| apple_error("profiles", e))?.data);
                        }
                        Ok(profiles)
                    }
                })
            }
            .await;
            let outcome = match checked {
                Ok(o) => o,
                Err(e) => return Err(keep(e, &state)),
            };
            let result = match outcome {
                Err(reason) => json!({ "apple": state_text(&state), "needsReinstall": reason }),
                Ok(profiles) => {
                    let expires = profiles.iter().filter_map(|p| profile_expiry(p)).min();
                    emit(&on_event, json!({ "stage": "install_profiles" }));
                    let mut s = inner.lock().await;
                    device::install_profiles(&mut s, profiles).await.map_err(|e| keep(e, &state))?;
                    json!({ "apple": state_text(&state), "expires": expires })
                }
            };
            Ok(JsValue::from_str(&result.to_string()))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifiers_follow_baristore() {
        assert_eq!(new_identifier("com.example.app", "ABCDE12345"), "com.example.app.ABCDE12345");
        assert_eq!(new_identifier("com.example.app.ABCDE12345", "ABCDE12345"), "com.example.app.ABCDE12345");
        let on = vec!["com.example.app.ABCDE12345".to_string()];
        assert_eq!(fresh_identifier("com.example.app", "ABCDE12345", &on), "com.example.app2.ABCDE12345");
    }
}
