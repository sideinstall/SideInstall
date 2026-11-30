// Adapted from BariStore (MIT), src/apple/anisette.rs

//! Anisette v3: device-identity headers minted by a remote server that runs
//! Apple's ADI. The server never sees the Apple ID or password: it gets a
//! random keychain identifier and relays Apple's provisioning blobs (we
//! post them to Apple ourselves, over our own TLS).
//!
//! What Apple accepts changed in October/November 2026 (SideInstaller's
//! `client_info_to_use`, siboot 0.20): servers on Apple's Android ADI library
//! lead to -80046 at the token request, so only macOS- and Windows-library
//! servers are used; the Mac older than 10.13 the macOS-library servers name
//! is answered with -23782/-22406 for some accounts and refused the text
//! message for others, so sign-in reports a current Mac first. An identity
//! is provisioned under the client info it signs in with, so each (server,
//! client info) pair keeps its own identity (in `AppleState`).

use std::time::Duration;

use plist::Value;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use siw_http::{Client, Request};

use crate::Error;
use crate::gsa::GrandSlam;
use crate::quirks::{AKD_USER_AGENT, CURRENT_MAC_CLIENT_INFO, CURRENT_MAC_USER_AGENT, STOCK_CLIENTS};
use crate::state::{Identity, Stored};
use crate::util::{b64, dict, hex, random, unb64};

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub(crate) struct ClientInfo {
    pub client_info: String,
    #[serde(default)]
    pub user_agent: String,
}

/// Whether a server advertising `info` runs Apple's Android ADI library.
pub(crate) fn android_adi(info: &ClientInfo) -> bool {
    let c = info.client_info.trim();
    STOCK_CLIENTS.iter().any(|s| c.starts_with(s)) || c.contains("<Android;")
}

/// The macOS version a client info names, as (major, minor).
fn mac_version(client: &str) -> Option<(u32, u32)> {
    let rest = ["<macOS;", "<Mac OS X;"].iter().find_map(|m| client.split_once(m).map(|(_, r)| r))?;
    let mut parts = rest.split([';', '>']).next()?.trim().split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next().and_then(|p| p.parse().ok()).unwrap_or(0);
    Some((major, minor))
}

/// Which client GrandSlam is told it is talking to. Apple's front end has
/// answered one or another with HTTP 503 at different times (Android since
/// 2026-10-15, Xcode since September), so sign-in rotates through them; a
/// 503 comes before the password is checked.
///
/// Checked live by BariStore on 2026-11-27 with a made-up account through
/// the macOS-library servers: Apple answers -20970 ("account information
/// entered incorrectly": it took the client and identity) both as advertised
/// (`<MacBookPro13,3> <Mac OS X;10.12.6>`) and as the current Mac; the
/// current Mac spelt `<macOS;` gets HTTP 503; a Windows PC claimed on them
/// fails provisioning. The current Mac comes first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Claim {
    /// A current Mac, as SideStore and SideInstaller report.
    CurrentMac,
    /// Exactly what the server advertises.
    Advertised,
}

impl Claim {
    pub const ALL: [Claim; 2] = [Claim::CurrentMac, Claim::Advertised];

    pub fn name(self) -> &'static str {
        match self {
            Claim::Advertised => "advertised",
            Claim::CurrentMac => "current-mac",
        }
    }

    pub fn from_name(name: &str) -> Option<Claim> {
        Claim::ALL.into_iter().find(|c| c.name() == name)
    }

    /// The client info this claim makes for a server advertising `advertised`.
    pub fn info(self, advertised: &ClientInfo) -> ClientInfo {
        match self {
            Claim::Advertised => {
                let ua = advertised.user_agent.trim();
                ClientInfo {
                    client_info: advertised.client_info.trim().into(),
                    user_agent: if ua.is_empty() { AKD_USER_AGENT } else { ua }.into(),
                }
            }
            Claim::CurrentMac => ClientInfo { client_info: CURRENT_MAC_CLIENT_INFO.into(), user_agent: CURRENT_MAC_USER_AGENT.into() },
        }
    }
}

/// One anisette identity: a server, the client info it signs in as, and
/// the keychain identifier with its provisioning data.
#[derive(Clone)]
pub(crate) struct Anisette {
    pub server: String,
    pub info: ClientInfo,
    keychain_id: [u8; 16],
    adi_pb: Option<Vec<u8>>,
    /// Provisioned or forgotten since loaded: to be saved.
    pub changed: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct Headers {
    pub machine_id: String,
    pub otp: String,
    pub routing_info: String,
    pub device_id: String,
}

impl Anisette {
    /// What `server` advertises (/v3/client_info). Servers on Apple's
    /// Android library are refused: Apple turns down their token (-80046).
    pub async fn advertised(http: &Client, server: &str) -> Result<ClientInfo, Error> {
        let r = http
            .send(Request::get(format!("{server}/v3/client_info")))
            .await
            .map_err(|e| Error::Anisette(format!("{server}: {e}")))?;
        if !r.is_success() {
            return Err(Error::Anisette(format!("{server}: HTTP {} for /v3/client_info", r.status)));
        }
        let advertised: ClientInfo =
            serde_json::from_slice(&r.body).map_err(|e| Error::Anisette(format!("{server}: bad client_info: {e}")))?;
        if android_adi(&advertised) || advertised.client_info.trim().is_empty() {
            return Err(Error::Anisette(format!("{server} runs Apple's Android ADI library, which Apple refuses (-80046)")));
        }
        Ok(advertised)
    }

    /// The anisette identity for `server` signing in as `claim`; None when
    /// the claim does not fit: only a server naming a Mac can claim another.
    pub fn new(server: &str, advertised: &ClientInfo, claim: Claim, stored: &Stored) -> Option<Anisette> {
        if claim == Claim::CurrentMac && mac_version(&advertised.client_info).is_none() {
            return None;
        }
        Some(Anisette::for_info(server, claim.info(advertised), stored))
    }

    /// The saved identity for (`server`, `info`), or a new random one.
    pub fn for_info(server: &str, info: ClientInfo, stored: &Stored) -> Anisette {
        let mut a = Anisette { server: server.into(), info, keychain_id: random(), adi_pb: None, changed: false };
        if let Some(saved) = stored.identity(server, &a.info.client_info) {
            let id = unb64(&saved.keychain_id).and_then(|v| <[u8; 16]>::try_from(v).ok());
            let pb = saved.adi_pb.as_deref().and_then(unb64);
            if let (Some(id), Some(pb)) = (id, pb) {
                a.keychain_id = id;
                a.adi_pb = Some(pb);
            }
        }
        a
    }

    /// What `AppleState` keeps of it (nothing worth keeping before provisioning).
    pub fn identity(&self) -> Option<Identity> {
        Some(Identity {
            server: self.server.clone(),
            client_info: self.info.client_info.clone(),
            keychain_id: b64(&self.keychain_id),
            adi_pb: Some(b64(self.adi_pb.as_ref()?)),
        })
    }

    /// Lower-case UUID of the keychain identifier (X-Mme-Device-Id), as BariStore sends it.
    pub fn device_id(&self) -> String {
        crate::util::uuid_of(&self.keychain_id).to_lowercase()
    }

    fn local_user(&self) -> String {
        hex(&Sha256::digest(self.keychain_id))
    }

    pub fn forget(&mut self) {
        self.keychain_id = random();
        self.adi_pb = None;
        self.changed = true;
    }

    /// Fresh headers, provisioning first when needed. With `sim`, the server
    /// first applies the resync data GrandSlam sent with an hsc 434.
    pub async fn headers(&mut self, gs: &GrandSlam<'_>, sim: Option<&str>) -> Result<Headers, Error> {
        for _ in 0..3 {
            if self.adi_pb.is_none() {
                self.provision(gs).await?;
            }
            let mut body = serde_json::json!({
                "identifier": b64(&self.keychain_id),
                "adi_pb": b64(self.adi_pb.as_deref().unwrap_or_default()),
            });
            if let Some(sim) = sim {
                body["sim"] = sim.into();
                body["device_id"] = self.device_id().into();
                body["md_lu"] = self.local_user().into();
            }
            let reply = self.get_headers(gs.http, &body).await?;
            let text = |k: &str| reply.get(k).and_then(|v| v.as_str()).map(str::to_string);
            match text("result").as_deref() {
                Some("Headers") => {
                    return Ok(Headers {
                        machine_id: text("X-Apple-I-MD-M").unwrap_or_default(),
                        otp: text("X-Apple-I-MD").unwrap_or_default(),
                        routing_info: text("X-Apple-I-MD-RINFO").unwrap_or_else(|| "17106176".into()),
                        device_id: self.device_id(),
                    });
                }
                _ => {
                    let message = text("message").unwrap_or_else(|| reply.to_string());
                    tracing::warn!("anisette: {} get_headers: {message}", self.server);
                    // The server no longer knows this identity: provision anew.
                    if message.contains("-45061") {
                        self.forget();
                        continue;
                    }
                    return Err(Error::Anisette(format!("{}: {message}", self.server)));
                }
            }
        }
        Err(Error::Anisette(format!("{}: provisioning kept failing", self.server)))
    }

    /// POST /v3/get_headers; a 5xx is asked again twice (servers have
    /// answered one request in three with 502 at times).
    async fn get_headers(&self, http: &Client, body: &serde_json::Value) -> Result<serde_json::Value, Error> {
        let fail = |e: String| Error::Anisette(format!("{}: {e}", self.server));
        let mut asked = 0;
        loop {
            asked += 1;
            let req = Request::post(format!("{}/v3/get_headers", self.server), body.to_string())
                .header("Content-Type", crate::quirks::JSON_TYPE);
            let r = http.send(req).await.map_err(|e| fail(e.to_string()))?;
            if r.status >= 500 && asked < 3 {
                tracing::info!("anisette: {} answered {}; asking again", self.server, r.status);
                siw_http::sleep(Duration::from_secs(1)).await;
                continue;
            }
            if !r.is_success() {
                return Err(fail(format!("HTTP {} for /v3/get_headers", r.status)));
            }
            return serde_json::from_slice(&r.body).map_err(|e| fail(format!("bad get_headers answer: {e}")));
        }
    }

    /// Provisioning over the server's WebSocket; Apple's half
    /// (midStartProvisioning / midFinishProvisioning) is posted by us, with
    /// the client info this identity signs in as.
    async fn provision(&mut self, gs: &GrandSlam<'_>) -> Result<(), Error> {
        let start = gs.url("midStartProvisioning").await?;
        let finish = gs.url("midFinishProvisioning").await?;
        // https -> wss; a custom server on the local network may be http -> ws.
        let ws_url = format!("ws{}/v3/provisioning_session", self.server.trim_start_matches("http"));
        let fail = |e: String| Error::Anisette(format!("{}: provisioning: {e}", self.server));
        let mut ws = gs.http.websocket(&ws_url, &[]).await.map_err(|e| fail(e.to_string()))?;
        let extra = vec![("X-Apple-I-MD-LU".to_string(), self.local_user()), ("X-Mme-Device-Id".to_string(), self.device_id())];
        let result = async {
            loop {
                let text = siw_http::timeout(Duration::from_secs(30), ws.next_text())
                    .await
                    .map_err(|e| fail(e.to_string()))?
                    .ok_or_else(|| fail("the socket closed".into()))?;
                let m: serde_json::Value = serde_json::from_str(&text).map_err(|e| fail(e.to_string()))?;
                let field = |k: &str| m.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
                let reply = match field("result").as_str() {
                    "GiveIdentifier" => serde_json::json!({"identifier": b64(&self.keychain_id)}),
                    "GiveStartProvisioningData" => {
                        let body = dict(vec![("Header", Value::Dictionary(Default::default())), ("Request", Value::Dictionary(Default::default()))]);
                        let r = gs.plist_post(&start, &body, &extra).await.map_err(|e| fail(Error::from(e).to_string()))?;
                        serde_json::json!({"spim": r.get("spim").and_then(Value::as_string).unwrap_or("")})
                    }
                    "GiveEndProvisioningData" => {
                        let request = dict(vec![("cpim", Value::String(field("cpim")))]);
                        let body = dict(vec![("Header", Value::Dictionary(Default::default())), ("Request", Value::Dictionary(request))]);
                        let r = gs.plist_post(&finish, &body, &extra).await.map_err(|e| fail(Error::from(e).to_string()))?;
                        let s = |k: &str| r.get(k).and_then(Value::as_string).unwrap_or("").to_string();
                        serde_json::json!({"ptm": s("ptm"), "tk": s("tk")})
                    }
                    "ProvisioningSuccess" => {
                        let pb = unb64(&field("adi_pb")).ok_or_else(|| fail("bad adi_pb".into()))?;
                        return Ok(pb);
                    }
                    other => return Err(fail(format!("{other} {}", field("message")))),
                };
                ws.send_text(&reply.to_string()).await.map_err(|e| fail(e.to_string()))?;
            }
        }
        .await;
        ws.close().await;
        self.adi_pb = Some(result?);
        self.changed = true;
        tracing::info!("anisette: provisioned with {} as {}", self.server, self.info.client_info);
        Ok(())
    }
}

impl Headers {
    /// The cpd ("client provided data") dictionary GrandSlam requests carry.
    pub fn cpd(&self) -> plist::Dictionary {
        let mut d = plist::Dictionary::new();
        for (k, v) in [("bootstrap", "true"), ("icscrec", "true"), ("loc", "en_US"), ("pbe", "false"), ("prkgen", "true"), ("svct", "iCloud")] {
            d.insert(k.into(), Value::String(v.into()));
        }
        for (k, v) in self.pairs() {
            d.insert(k.into(), Value::String(v));
        }
        d
    }

    pub fn pairs(&self) -> Vec<(&'static str, String)> {
        vec![
            ("X-Mme-Device-Id", self.device_id.clone()),
            ("X-Apple-I-MD", self.otp.clone()),
            ("X-Apple-I-MD-M", self.machine_id.clone()),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(c: &str, ua: &str) -> ClientInfo {
        ClientInfo { client_info: c.into(), user_agent: ua.into() }
    }

    const OLD_MAC: &str = "<MacBookPro13,3> <Mac OS X;10.12.6;16G29> <com.apple.AuthKit/1 (com.apple.akd/1.0)>";

    #[test]
    fn claims_on_a_macos_library_server() {
        let adv = info(OLD_MAC, "akd/1.0 CFNetwork/811.5.4 Darwin/16.7.0");
        assert_eq!(Claim::Advertised.info(&adv), adv);
        assert_eq!(Claim::CurrentMac.info(&adv).client_info, CURRENT_MAC_CLIENT_INFO);
        assert!(CURRENT_MAC_CLIENT_INFO.contains("<Mac OS X;"), "Apple answers 503 to <macOS;");
        for c in Claim::ALL {
            assert!(Anisette::new("https://example.invalid", &adv, c, &Stored::default()).is_some());
            assert_eq!(Claim::from_name(c.name()), Some(c));
        }
        assert_eq!(Claim::Advertised.info(&info(OLD_MAC, " ")).user_agent, AKD_USER_AGENT);
    }

    #[test]
    fn a_windows_server_is_only_itself() {
        let adv = info("<PC> <Windows;6.2(0,0);9200> <com.apple.AuthKit/1 (com.apple.iTunes/12.12.4.1)>", "akd/1.0 CFNetwork/808.1.4");
        assert!(Anisette::new("https://example.invalid", &adv, Claim::Advertised, &Stored::default()).is_some());
        assert!(Anisette::new("https://example.invalid", &adv, Claim::CurrentMac, &Stored::default()).is_none());
    }

    #[test]
    fn android_library_is_recognised() {
        assert!(android_adi(&info("<MacBookPro13,2> <macOS;13.1;22C65> <com.apple.AuthKit/1 (com.apple.dt.Xcode/3594.4.19)>", "")));
        assert!(android_adi(&info("<Pixel 6> <Android;12;0> <com.apple.AuthKit/1 (com.apple.akd/1.0)>", "")));
        assert!(!android_adi(&info(OLD_MAC, "")));
    }

    #[test]
    fn identities_are_kept_per_server_and_client_info() {
        let mut stored = Stored::default();
        let adv = info(OLD_MAC, "");
        let mut a = Anisette::new("https://s1", &adv, Claim::CurrentMac, &stored).unwrap();
        assert!(a.identity().is_none(), "nothing to keep before provisioning");
        a.adi_pb = Some(vec![1, 2, 3]);
        stored.put_identity(a.identity().unwrap());
        let again = Anisette::new("https://s1", &adv, Claim::CurrentMac, &stored).unwrap();
        assert_eq!((again.keychain_id, again.adi_pb.clone()), (a.keychain_id, Some(vec![1, 2, 3])));
        assert_eq!(again.device_id(), a.device_id());
        let other_claim = Anisette::new("https://s1", &adv, Claim::Advertised, &stored).unwrap();
        assert!(other_claim.adi_pb.is_none() && other_claim.keychain_id != a.keychain_id);
        let other_server = Anisette::new("https://s2", &adv, Claim::CurrentMac, &stored).unwrap();
        assert!(other_server.adi_pb.is_none());
        let h = Headers { machine_id: "M".into(), otp: "O".into(), routing_info: "R".into(), device_id: a.device_id() };
        let cpd = h.cpd();
        assert_eq!(cpd.get("X-Apple-I-MD").and_then(Value::as_string), Some("O"));
        assert_eq!(cpd.get("svct").and_then(Value::as_string), Some("iCloud"));
        assert_eq!(a.device_id().len(), 36);
        assert_eq!(a.device_id(), a.device_id().to_lowercase());
    }
}
