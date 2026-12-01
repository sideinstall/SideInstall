// Adapted from BariStore (MIT), src/apple/portal.rs

//! Developer services (developerservices2.apple.com, protocol QH65B2) as
//! Xcode uses them: teams, devices, development certificates, App IDs, app
//! groups, profiles, and the v1 bundleIds PATCH that adds Increased Memory
//! Limit. Requests carry the Xcode token from GrandSlam and anisette
//! headers, one set reused for 30 s.

use plist::{Dictionary, Value};
use siw_http::{Client, Request};

use crate::anisette::{Anisette, ClientInfo, Headers};
use crate::gsa::{Conn, GrandSlam, LoginError, app_token};
use crate::quirks::{self, DEV_CLIENT_ID, DEV_PROTOCOL, DEV_SERVICES, JSON_API_TYPE};
use crate::state::{Recent, Stored};
use crate::util::{date, dict, json_to_plist, list, plist_to_json, plist_xml, s, uuid_v4};
use crate::{AppGroup, AppId, AppleState, Certificate, Device, Error, Profile, Team};

/// submitDevelopmentCSR's code when the team has no room for another
/// development certificate (a free team has room for one; nothing is
/// revoked here: the caller asks the user).
pub const CERTS_FULL: i64 = 7460;
/// resultCode of an expired or revoked Xcode session ("Your session has
/// expired. Please log in.", as AltSign reads it).
const SESSION_EXPIRED: i64 = 1100;

/// Whether listTeams describes a free team, as AltSign reads it: a company
/// is paid; an individual is free when its only membership is the free one
/// (no memberships at all: treated as free, the stricter case).
fn is_free(t: &Dictionary) -> bool {
    if s(t, "type") == "Company/Organization" || s(t, "type") == "In-House" {
        return false;
    }
    let names: Vec<String> = list(t, "memberships").iter().map(|m| s(m, "name").to_lowercase()).collect();
    names.is_empty() || (names.len() == 1 && names[0].contains("free"))
}

pub(crate) fn to_team(t: &Dictionary) -> Team {
    Team { id: s(t, "teamId"), name: s(t, "name"), kind: s(t, "type"), free: is_free(t) }
}

pub(crate) fn to_device(d: &Dictionary) -> Device {
    Device { id: s(d, "deviceId"), udid: s(d, "deviceNumber"), name: s(d, "name") }
}

pub(crate) fn to_certificate(c: &Dictionary) -> Certificate {
    let serial = Some(s(c, "serialNumber")).filter(|v| !v.is_empty()).unwrap_or_else(|| s(c, "serialNum"));
    let machine_name = s(c, "machineName");
    let name = [s(c, "name"), machine_name.clone()].into_iter().find(|n| !n.is_empty()).unwrap_or_default();
    Certificate {
        id: s(c, "certificateId"),
        serial,
        name,
        machine_name,
        machine_id: s(c, "machineId"),
        der: c.get("certContent").and_then(Value::as_data).map(<[u8]>::to_vec),
        expires: date(c, "expirationDate"),
    }
}

pub(crate) fn to_app_id(d: &Dictionary) -> AppId {
    AppId {
        id: s(d, "appIdId"),
        identifier: s(d, "identifier"),
        name: s(d, "name"),
        expires: date(d, "expirationDate"),
        features: d.get("features").map(plist_to_json).unwrap_or_else(|| serde_json::json!({})),
    }
}

pub(crate) fn to_group(g: &Dictionary) -> AppGroup {
    AppGroup { id: s(g, "applicationGroup"), identifier: s(g, "identifier"), name: s(g, "name") }
}

pub(crate) fn to_profile(p: &Dictionary) -> Option<Profile> {
    Some(Profile {
        id: s(p, "provisioningProfileId"),
        name: s(p, "name"),
        data: p.get("encodedProfile").and_then(Value::as_data)?.to_vec(),
        expires: date(p, "dateExpire"),
    })
}

/// Apple accepts letters, digits and spaces in App ID and group names.
pub(crate) fn clean_name(name: &str) -> String {
    let cleaned: String = name.chars().map(|c| if c.is_ascii_alphanumeric() || c == ' ' { c } else { ' ' }).collect();
    let trimmed = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    if trimmed.is_empty() { "SideInstall App".into() } else { trimmed.chars().take(60).collect() }
}

/// The DER of one TLV at the start of `der`: (tag, header length, content length).
fn tlv(der: &[u8]) -> Option<(u8, usize, usize)> {
    let tag = *der.first()?;
    let first = *der.get(1)? as usize;
    if first < 0x80 {
        return Some((tag, 2, first));
    }
    let n = first & 0x7f;
    if n == 0 || n > 4 {
        return None;
    }
    let len = der.get(2..2 + n)?.iter().fold(0usize, |acc, b| (acc << 8) | *b as usize);
    Some((tag, 2 + n, len))
}

/// The public key (subjectPublicKey's bits) of a PKCS#10 request: what the
/// certificate Apple issues for it carries too.
pub(crate) fn csr_public_key(csr: &[u8]) -> Option<&[u8]> {
    let (_, h, _) = tlv(csr)?; // CertificationRequest
    let info = &csr[h..];
    let (_, h, _) = tlv(info)?; // CertificationRequestInfo
    let mut at = &info[h..];
    for _ in 0..2 {
        // version, subject
        let (_, h, l) = tlv(at)?;
        at = at.get(h + l..)?;
    }
    let (tag, h, l) = tlv(at)?; // SubjectPublicKeyInfo
    if tag != 0x30 {
        return None;
    }
    let mut spki = at.get(h..h + l)?;
    let (_, h, l) = tlv(spki)?; // AlgorithmIdentifier
    spki = spki.get(h + l..)?;
    let (tag, h, l) = tlv(spki)?; // BIT STRING
    if tag != 0x03 || l < 2 {
        return None;
    }
    spki.get(h + 1..h + l)
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && hay.windows(needle.len()).any(|w| w == needle)
}

/// Developer-services headers: the Xcode token (renewed when it has less
/// than 10 minutes left) and anisette headers (one set for 30 s).
async fn portal_headers(http: &Client, state: &mut AppleState) -> Result<Vec<(String, String)>, Error> {
    let mut stored = Stored::load(state);
    let (Some(mut session), Some(route)) = (stored.session.clone(), stored.route.clone()) else {
        return Err(Error::NotSignedIn);
    };
    let info = ClientInfo { client_info: route.client_info.clone(), user_agent: route.user_agent.clone() };
    let anisette = Anisette::for_info(&route.server, info.clone(), &stored);
    let mut conn = Conn { gs: GrandSlam::new(http, info), anisette };
    let now = siw_http::unix_time_ms();
    let mut changed = false;
    let renewed = if session.xcode_expiry_ms <= now + quirks::TOKEN_MARGIN_MS {
        tracing::info!("apple: renewing the Xcode token");
        let result = app_token(&mut conn, &mut session).await;
        if let Some(identity) = conn.anisette.identity().filter(|_| conn.anisette.changed) {
            stored.put_identity(identity);
            stored.save(state);
        }
        result.map_err(|e| match e {
            // GrandSlam no longer takes the session's tokens: sign in again.
            LoginError::WrongPassword(_) | LoginError::IdentityRefused { .. } | LoginError::Other(Error::Apple { .. }) => Error::NotSignedIn,
            e => e.into(),
        })?;
        stored.session = Some(session.clone());
        changed = true;
        true
    } else {
        false
    };
    let recent = stored.recent.as_ref().filter(|r| {
        !renewed
            && r.server == route.server
            && r.client_info == route.client_info
            && r.at_ms <= now
            && now - r.at_ms < quirks::PORTAL_HEADERS_MS
    });
    let a = match recent {
        Some(r) => Headers { machine_id: r.machine_id.clone(), otp: r.otp.clone(), routing_info: r.routing_info.clone(), device_id: r.device_id.clone() },
        None => {
            let a = conn.headers().await?;
            stored.recent = Some(Recent {
                at_ms: now,
                server: route.server.clone(),
                client_info: route.client_info.clone(),
                machine_id: a.machine_id.clone(),
                otp: a.otp.clone(),
                routing_info: a.routing_info.clone(),
                device_id: a.device_id.clone(),
            });
            changed = true;
            a
        }
    };
    if conn.anisette.changed
        && let Some(identity) = conn.anisette.identity()
    {
        stored.put_identity(identity);
        changed = true;
    }
    if changed {
        stored.save(state);
    }
    let mut h = conn.gs.base_headers(false);
    h.extend(a.pairs().into_iter().map(|(k, v)| (k.to_string(), v)));
    h.push(("X-Apple-GS-Token".into(), session.xcode_token.clone()));
    h.push(("X-Apple-I-Identity-Id".into(), session.adsid.clone()));
    Ok(h)
}

/// A developer-services answer: its plist, or Apple's resultCode and words.
pub(crate) fn read_reply(status: u16, body: &[u8]) -> Result<Dictionary, Error> {
    // Signed in, Apple gzips answers unasked; siw-http undoes a labeled
    // Content-Encoding, this catches an unlabeled one.
    let unzipped;
    let body = if body.starts_with(&[0x1f, 0x8b]) {
        unzipped = siw_http::gunzip(body, siw_http::DEFAULT_MAX_BODY)
            .map_err(|e| Error::Protocol(format!("developer services answered HTTP {status}, gzip that doesn't open: {e}")))?;
        &unzipped[..]
    } else {
        body
    };
    let reply: Dictionary = match plist::from_bytes(body) {
        Ok(d) => d,
        Err(_) if status == 401 || status == 403 => return Err(Error::NotSignedIn),
        Err(_) => return Err(Error::Protocol(format!("developer services answered HTTP {status}: {}", describe(body)))),
    };
    let code = reply.get("resultCode").and_then(Value::as_signed_integer).unwrap_or(0);
    if code == 0 {
        return Ok(reply);
    }
    let message = reply.get("userString").or(reply.get("resultString")).and_then(Value::as_string).unwrap_or("refused").to_string();
    if code == SESSION_EXPIRED {
        tracing::info!("apple: developer services: {code} {message}");
        return Err(Error::NotSignedIn);
    }
    Err(Error::Apple { code, message })
}

/// An unreadable answer for an error message: its start as text, or as hex
/// when it isn't text.
fn describe(body: &[u8]) -> String {
    let head = &body[..body.len().min(160)];
    if head.iter().all(|&b| b.is_ascii_graphic() || b.is_ascii_whitespace()) {
        return String::from_utf8_lossy(head).into_owned();
    }
    let hex: Vec<String> = body.iter().take(16).map(|b| format!("{b:02x}")).collect();
    format!("{} bytes that aren't a plist, starting {}", body.len(), hex.join(" "))
}

impl crate::Developer<'_> {
    /// One QH65B2 request (`ios/` endpoints but listTeams).
    pub(crate) async fn call(&mut self, endpoint: &str, with_team: bool, mut body: Dictionary) -> Result<Dictionary, Error> {
        let platform = if endpoint == "listTeams" { "" } else { "ios/" };
        let url = format!("{DEV_SERVICES}/{DEV_PROTOCOL}/{platform}{endpoint}.action?clientId={DEV_CLIENT_ID}");
        body.insert("clientId".into(), Value::String(DEV_CLIENT_ID.into()));
        body.insert("protocolVersion".into(), Value::String(DEV_PROTOCOL.into()));
        body.insert("requestId".into(), Value::String(uuid_v4()));
        body.insert("userLocale".into(), Value::Array(vec![Value::String("en_US".into())]));
        if with_team {
            body.insert("teamId".into(), Value::String(self.team_id.clone()));
        }
        let headers = portal_headers(self.http, self.state).await?;
        let resp = self.http.send(Request::post(url, plist_xml(&body)).headers(headers)).await?;
        read_reply(resp.status, &resp.body).inspect_err(|e| tracing::info!("apple: {endpoint}: {e}"))
    }

    pub(crate) async fn list_teams(&mut self) -> Result<Vec<Team>, Error> {
        let r = self.call("listTeams", false, Dictionary::new()).await?;
        Ok(list(&r, "teams").into_iter().map(to_team).collect())
    }

    pub(crate) async fn list_devices(&mut self) -> Result<Vec<Device>, Error> {
        let r = self.call("listDevices", true, Dictionary::new()).await?;
        Ok(list(&r, "devices").into_iter().map(to_device).collect())
    }

    /// The team's device with this UDID, registered when missing.
    pub(crate) async fn ensure_device(&mut self, udid: &str, name: &str) -> Result<Device, Error> {
        let norm = |u: &str| u.replace('-', "").to_lowercase();
        if let Some(d) = self.list_devices().await?.into_iter().find(|d| norm(&d.udid) == norm(udid)) {
            return Ok(d);
        }
        let body = dict(vec![("deviceNumber", Value::String(udid.into())), ("name", Value::String(name.into()))]);
        let r = self.call("addDevice", true, body).await?;
        match r.get("device").and_then(Value::as_dictionary) {
            Some(d) => Ok(to_device(d)),
            None => Ok(Device { id: String::new(), udid: udid.into(), name: name.into() }),
        }
    }

    pub(crate) async fn list_certificates(&mut self) -> Result<Vec<Certificate>, Error> {
        let r = self.call("listAllDevelopmentCerts", true, Dictionary::new()).await?;
        Ok(list(&r, "certificates").into_iter().map(to_certificate).collect())
    }

    /// submitDevelopmentCSR, then the new certificate as the team lists it
    /// (matched by request id, serial, or the CSR's public key).
    pub(crate) async fn submit(&mut self, csr_der: &[u8], machine_name: &str) -> Result<Certificate, Error> {
        let machine_id = uuid_v4();
        let body = dict(vec![
            ("csrContent", Value::String(csr_pem(csr_der))),
            ("machineName", Value::String(machine_name.into())),
            ("machineId", Value::String(machine_id.clone())),
        ]);
        let submitted = self.call("submitDevelopmentCSR", true, body).await?;
        let request = submitted.get("certRequest").and_then(Value::as_dictionary).cloned().unwrap_or_default();
        let (request_id, serial) = (s(&request, "certRequestId"), s(&request, "serialNum"));
        let key = csr_public_key(csr_der);
        for mut c in self.list_certificates().await? {
            let by_id = !request_id.is_empty() && c.id == request_id;
            let by_serial = !serial.is_empty() && c.serial.eq_ignore_ascii_case(&serial);
            let by_key = matches!((&c.der, key), (Some(der), Some(k)) if contains(der, k));
            if by_id || by_serial || by_key {
                if c.machine_id.is_empty() {
                    c.machine_id = machine_id;
                }
                tracing::info!("apple: new certificate {}", c.serial);
                return Ok(c);
            }
        }
        // Not listed yet: what the submission said.
        let mut c = to_certificate(&request);
        if c.machine_name.is_empty() {
            c.machine_name = machine_name.into();
        }
        if c.machine_id.is_empty() {
            c.machine_id = machine_id;
        }
        if c.serial.is_empty() {
            return Err(Error::Protocol("Apple issued a certificate but does not list it yet; try again in a minute".into()));
        }
        Ok(c)
    }

    pub(crate) async fn revoke(&mut self, serial: &str) -> Result<(), Error> {
        let body = dict(vec![("serialNumber", Value::String(serial.into()))]);
        self.call("revokeDevelopmentCert", true, body).await.map(|_| ())
    }

    pub(crate) async fn list_app_ids(&mut self) -> Result<Vec<AppId>, Error> {
        let r = self.call("listAppIds", true, Dictionary::new()).await?;
        Ok(list(&r, "appIds").into_iter().map(to_app_id).collect())
    }

    pub(crate) async fn add_app(&mut self, identifier: &str, name: &str) -> Result<AppId, Error> {
        let body = dict(vec![("identifier", Value::String(identifier.into())), ("name", Value::String(clean_name(name)))]);
        let r = self.call("addAppId", true, body).await?;
        r.get("appId").and_then(Value::as_dictionary).map(to_app_id).ok_or_else(|| Error::Protocol("addAppId answered without an App ID".into()))
    }

    pub(crate) async fn update_features(&mut self, app: &AppId, features: &serde_json::Value) -> Result<AppId, Error> {
        let mut body = match json_to_plist(features) {
            Some(Value::Dictionary(d)) => d,
            _ => return Err(Error::Protocol("features must be a JSON object".into())),
        };
        body.insert("appIdId".into(), Value::String(app.id.clone()));
        let r = self.call("updateAppId", true, body).await?;
        Ok(r.get("appId").and_then(Value::as_dictionary).map(to_app_id).unwrap_or_else(|| app.clone()))
    }

    /// Increased Memory Limit on an App ID (works on free teams, as GetMoreRam
    /// and isideload show). Needs a new profile and a reinstall to apply.
    pub(crate) async fn increased_memory(&mut self, app: &AppId) -> Result<(), Error> {
        let team = self.team_id.clone();
        let body = serde_json::json!({"data": {
            "type": "bundleIds", "id": app.id,
            "attributes": {"hasExclusiveManagedCapabilities": false, "teamId": team, "bundleType": "bundle",
                           "identifier": app.identifier, "seedId": team, "name": app.name},
            "relationships": {"bundleIdCapabilities": {"data": [{
                "type": "bundleIdCapabilities",
                "attributes": {"settings": [], "enabled": true},
                "relationships": {"capability": {"data": {"id": "INCREASED_MEMORY_LIMIT", "type": "capabilities"}}}
            }]}}
        }});
        let mut h = portal_headers(self.http, self.state).await?;
        h.retain(|(k, _)| !k.eq_ignore_ascii_case("Content-Type") && !k.eq_ignore_ascii_case("Accept"));
        h.push(("Content-Type".into(), JSON_API_TYPE.into()));
        h.push(("Accept".into(), JSON_API_TYPE.into()));
        let url = format!("{DEV_SERVICES}/v1/bundleIds/{}", app.id);
        let resp = self.http.send(Request::new("PATCH", url).headers(h).body(body.to_string())).await?;
        if resp.is_success() {
            return Ok(());
        }
        if resp.status == 401 {
            return Err(Error::NotSignedIn);
        }
        let reply: serde_json::Value = serde_json::from_slice(&resp.body).unwrap_or_default();
        let detail = reply["errors"][0]["detail"].as_str().map(str::to_string).unwrap_or_else(|| resp.text().chars().take(200).collect());
        Err(Error::Protocol(format!("Apple refused Increased Memory Limit (HTTP {}): {detail}", resp.status)))
    }

    pub(crate) async fn list_groups(&mut self) -> Result<Vec<AppGroup>, Error> {
        let r = self.call("listApplicationGroups", true, Dictionary::new()).await?;
        Ok(list(&r, "applicationGroupList").into_iter().map(to_group).collect())
    }

    pub(crate) async fn add_group(&mut self, identifier: &str, name: &str) -> Result<AppGroup, Error> {
        let body = dict(vec![("identifier", Value::String(identifier.into())), ("name", Value::String(clean_name(name)))]);
        let r = self.call("addApplicationGroup", true, body).await?;
        r.get("applicationGroup")
            .and_then(Value::as_dictionary)
            .map(to_group)
            .ok_or_else(|| Error::Protocol("addApplicationGroup answered without a group".into()))
    }

    /// Enables App Groups on the App ID when it is off, then assigns the
    /// groups (one id as a string, as BariStore sends it; several as an
    /// array, as AltSign does).
    pub(crate) async fn assign_groups(&mut self, app: &AppId, groups: &[AppGroup]) -> Result<(), Error> {
        if groups.is_empty() {
            return Ok(());
        }
        if app.features.get("APG3427HIY").and_then(serde_json::Value::as_bool) != Some(true) {
            self.update_features(app, &serde_json::json!({"APG3427HIY": true})).await?;
        }
        let ids: Vec<Value> = groups.iter().map(|g| Value::String(g.id.clone())).collect();
        let value = if ids.len() == 1 { ids.into_iter().next().unwrap() } else { Value::Array(ids) };
        let body = dict(vec![("appIdId", Value::String(app.id.clone())), ("applicationGroups", value)]);
        self.call("assignApplicationGroupToAppId", true, body).await.map(|_| ())
    }

    pub(crate) async fn team_profile(&mut self, app: &AppId) -> Result<Profile, Error> {
        let body = dict(vec![("appIdId", Value::String(app.id.clone()))]);
        let r = self.call("downloadTeamProvisioningProfile", true, body).await?;
        r.get("provisioningProfile")
            .and_then(Value::as_dictionary)
            .and_then(to_profile)
            .ok_or_else(|| Error::Protocol("Apple sent no provisioning profile".into()))
    }
}

/// PEM of a DER CSR, as Xcode submits it.
pub(crate) fn csr_pem(der: &[u8]) -> String {
    let b64 = crate::util::b64(der);
    let lines: Vec<&str> = b64.as_bytes().chunks(64).map(|c| std::str::from_utf8(c).unwrap()).collect();
    format!("-----BEGIN CERTIFICATE REQUEST-----\n{}\n-----END CERTIFICATE REQUEST-----\n", lines.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn free_and_paid_teams() {
        let team = |kind: &str, memberships: &[&str]| {
            dict(vec![
                ("type", Value::String(kind.into())),
                (
                    "memberships",
                    Value::Array(memberships.iter().map(|n| Value::Dictionary(dict(vec![("name", Value::String((*n).into()))]))).collect()),
                ),
            ])
        };
        assert!(is_free(&team("Individual", &["Xcode Free Provisioning Program"])));
        assert!(is_free(&team("Individual", &[])));
        assert!(!is_free(&team("Individual", &["Apple Developer Program"])));
        assert!(!is_free(&team("Individual", &["Apple Developer Program", "Xcode Free Provisioning Program"])));
        assert!(!is_free(&team("Company/Organization", &[])));
    }

    #[test]
    fn names_are_cleaned() {
        assert_eq!(clean_name("LiveContainer+SideStore"), "LiveContainer SideStore");
        assert_eq!(clean_name("!!!"), "SideInstall App");
    }

    /// Answers shaped as the developer services send them.
    #[test]
    fn replies_are_read() {
        let xml = br#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>resultCode</key><integer>0</integer>
<key>appIds</key><array><dict>
  <key>appIdId</key><string>ABCDE12345</string>
  <key>identifier</key><string>com.example.app.TEAMID</string>
  <key>name</key><string>Example</string>
  <key>expirationDate</key><date>2026-12-07T10:00:00Z</date>
  <key>features</key><dict><key>APG3427HIY</key><true/><key>dataProtection</key><string>complete</string></dict>
</dict></array>
<key>provisioningProfile</key><dict>
  <key>provisioningProfileId</key><string>PP1</string><key>name</key><string>iOS Team Provisioning Profile</string>
  <key>encodedProfile</key><data>AQID</data><key>dateExpire</key><date>2026-12-07T10:00:00Z</date>
</dict>
<key>certificates</key><array><dict>
  <key>certificateId</key><string>C1</string><key>serialNumber</key><string>7A1B</string>
  <key>machineName</key><string>SideInstall</string><key>machineId</key><string>M-1</string>
  <key>certContent</key><data>MAA=</data><key>expirationDate</key><date>2027-11-30T00:00:00Z</date>
</dict></array>
</dict></plist>"#;
        let r = read_reply(200, xml).unwrap();
        let app = to_app_id(list(&r, "appIds")[0]);
        assert_eq!((app.id.as_str(), app.expires.as_deref()), ("ABCDE12345", Some("2026-12-07T10:00:00Z")));
        assert_eq!(app.features["APG3427HIY"], serde_json::Value::Bool(true));
        let profile = to_profile(r.get("provisioningProfile").and_then(Value::as_dictionary).unwrap()).unwrap();
        assert_eq!((profile.id.as_str(), profile.data.as_slice()), ("PP1", &[1u8, 2, 3][..]));
        let cert = to_certificate(list(&r, "certificates")[0]);
        assert_eq!((cert.serial.as_str(), cert.machine_id.as_str(), cert.name.as_str()), ("7A1B", "M-1", "SideInstall"));
        assert_eq!(cert.der.as_deref(), Some(&[0x30u8, 0][..]));

        let refused = br#"<plist version="1.0"><dict><key>resultCode</key><integer>7460</integer>
            <key>userString</key><string>You already have a current iOS Development certificate</string></dict></plist>"#;
        assert!(matches!(read_reply(200, refused), Err(Error::Apple { code: CERTS_FULL, .. })));
        let expired = br#"<plist version="1.0"><dict><key>resultCode</key><integer>1100</integer></dict></plist>"#;
        assert!(matches!(read_reply(200, expired), Err(Error::NotSignedIn)));
        assert!(matches!(read_reply(401, b"Unauthorized"), Err(Error::NotSignedIn)));
        assert!(matches!(read_reply(502, b"<html>"), Err(Error::Protocol(_))));
        // Gzipped, unlabeled: read all the same.
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        std::io::Write::write_all(&mut gz, xml).unwrap();
        assert!(read_reply(200, &gz.finish().unwrap()).is_ok());
        // Binary that isn't a plist: described, not dumped.
        match read_reply(200, &[0x9c, 0x00, 0xff, 0x41]) {
            Err(Error::Protocol(m)) => assert!(m.ends_with("4 bytes that aren't a plist, starting 9c 00 ff 41"), "{m}"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn csr_key_is_found() {
        // A CertificationRequest skeleton: version, empty subject, an RSA
        // SPKI with a 4-byte key, attributes; signature parts after.
        let key = [0x30, 0x02, 0x05, 0x00];
        let mut spki = vec![0x30, 0x0d, 0x06, 0x09, 0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x01, 0x05, 0x00];
        spki.extend_from_slice(&[0x03, 0x05, 0x00]);
        spki.extend_from_slice(&key);
        let mut info = vec![0x02, 0x01, 0x00, 0x30, 0x00, 0x30, spki.len() as u8];
        info.extend_from_slice(&spki);
        info.extend_from_slice(&[0xa0, 0x00]);
        let mut csr = vec![0x30, info.len() as u8 + 2];
        csr.extend_from_slice(&[0x30, info.len() as u8]);
        csr.extend_from_slice(&info);
        csr[1] = (csr.len() - 2) as u8;
        assert_eq!(csr_public_key(&csr), Some(&key[..]));
        assert!(csr_pem(&csr).starts_with("-----BEGIN CERTIFICATE REQUEST-----\n"));
        assert!(csr_public_key(&[0x30, 0x81]).is_none());
    }
}
