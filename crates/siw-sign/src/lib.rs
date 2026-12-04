//! siw-sign: reads and re-signs IPAs for a development certificate, and
//! makes the key and CSR for one.
//!
//! Ported from BariStore (MIT, https://github.com/barismd/BariStore,
//! src/sign/*, src/der.rs, src/icons.rs, device-proven on iOS 27); see
//! THIRD_PARTY_NOTICES.md. Pure Rust, no I/O: runs in the engine's WASM.
//!
//! The public API below is the contract the engine codes against.

use rsa::pkcs1::EncodeRsaPublicKey;
use rsa::pkcs8::DecodePrivateKey;
use rsa::RsaPrivateKey;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

mod bundle;
mod chain;
mod clock;
mod codesign;
mod csr;
mod der;
mod icons;
mod inspect;
mod p12;
mod profile;
#[cfg(test)]
mod testutil;
#[cfg(test)]
mod tests;

#[derive(Debug)]
pub enum Error {
    Zip(String),
    /// Not an IPA: no Payload/*.app with an Info.plist.
    NotAnIpa(String),
    Plist(String),
    MachO(String),
    Crypto(String),
    Profile(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}

impl std::error::Error for Error {}

/// A development certificate and its private key.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Identity {
    pub cert_der: Vec<u8>,
    /// PKCS#8 DER.
    pub key_der: Vec<u8>,
}

/// A new RSA-2048 key (PKCS#8 DER) and a CSR (DER) for it.
pub fn new_key_and_csr(common_name: &str) -> Result<(Vec<u8>, Vec<u8>), Error> {
    let key = csr::new_key().map_err(Error::Crypto)?;
    Ok((csr::pkcs8(&key).map_err(Error::Crypto)?, csr::csr(&key, common_name).map_err(Error::Crypto)?))
}

fn identity_key(identity: &Identity) -> Result<RsaPrivateKey, Error> {
    let key = RsaPrivateKey::from_pkcs8_der(&identity.key_der)
        .map_err(|e| Error::Crypto(format!("the key is not an RSA PKCS#8 key: {e}")))?;
    let info = der::cert_info(&identity.cert_der).map_err(|e| Error::Crypto(format!("the certificate: {e}")))?;
    let public = key.to_public_key().to_pkcs1_der().map_err(|e| Error::Crypto(e.to_string()))?;
    if !info.spki.windows(public.as_bytes().len()).any(|w| w == public.as_bytes()) {
        return Err(Error::Crypto("the key is not the certificate's".into()));
    }
    Ok(key)
}

fn common_name(cert_der: &[u8]) -> Option<String> {
    der::cert_info(cert_der).ok().and_then(|i| der::name_value(i.subject, "2.5.4.3"))
}

/// PKCS#12, as SideStore, AltStore and LiveContainer import it: PBES2
/// (PBKDF2-HMAC-SHA256, AES-256-CBC) key bag, HMAC-SHA256 MAC, named after
/// the certificate's common name.
pub fn identity_to_p12(identity: &Identity, password: &str) -> Result<Vec<u8>, Error> {
    let key = identity_key(identity)?;
    let name = common_name(&identity.cert_der).unwrap_or_else(|| "Sideinstall".into());
    p12::pkcs12(&identity.cert_der, &key, password, &name).map_err(Error::Crypto)
}

/// Reads a .p12 (PBES2 with AES, or the older SHA-1/3DES/RC2 schemes);
/// a wrong password is `Error::Crypto("Wrong password.")`.
pub fn identity_from_p12(p12: &[u8], password: &str) -> Result<Identity, Error> {
    let (cert_der, key) = p12::open(p12, password).map_err(Error::Crypto)?;
    Ok(Identity { cert_der, key_der: csr::pkcs8(&key).map_err(Error::Crypto)? })
}

/// The certificate's serial (hex, as Apple's API shows it) and expiry (RFC 3339).
pub fn certificate_info(cert_der: &[u8]) -> Result<(String, String), Error> {
    let info = der::cert_info(cert_der).map_err(Error::Crypto)?;
    if info.not_after == 0 {
        return Err(Error::Crypto("the certificate's expiry cannot be read".into()));
    }
    Ok((der::integer_hex(info.serial).map_err(Error::Crypto)?, der::rfc3339(info.not_after)))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BundleKind {
    App,
    AppExtension,
    /// Frameworks and other signed code; never get their own App ID.
    Other,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BundleInfo {
    /// Path in the zip, e.g. "Payload/Foo.app/PlugIns/Share.appex".
    pub path: String,
    pub kind: BundleKind,
    pub bundle_id: String,
    pub executable: String,
    /// Entitlements in the current signature (XML plist text), if any.
    pub entitlements: Option<String>,
    /// App group identifiers those entitlements ask for.
    pub app_groups: Vec<String>,
    /// The team the current signature's entitlements name
    /// (com.apple.developer.team-identifier, else application-identifier's
    /// prefix), if any.
    #[serde(default)]
    pub team_id: Option<String>,
    /// Its embedded.mobileprovision, as far as installing the IPA unchanged
    /// goes; none when it has none.
    #[serde(default)]
    pub profile: Option<EmbeddedProfile>,
}

/// What an IPA's own provisioning profile allows: whether the IPA installs
/// on a device without being signed again (a development, ad hoc or
/// enterprise build).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EmbeddedProfile {
    pub name: Option<String>,
    pub team_ids: Vec<String>,
    /// "TEAMID.com.example.app", or a wildcard ("TEAMID.*").
    pub application_identifier: Option<String>,
    /// RFC 3339.
    pub expires: Option<String>,
    /// UDIDs (ProvisionedDevices).
    pub devices: Vec<String>,
    /// ProvisionsAllDevices: an enterprise profile.
    pub all_devices: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IpaInfo {
    pub name: String,
    pub version: String,
    pub short_version: String,
    pub min_os: Option<String>,
    /// The largest app icon, as a normal PNG (CgBI converted), if found.
    pub icon_png: Option<Vec<u8>>,
    /// Main app first, then extensions and other signed bundles, deepest
    /// last.
    pub bundles: Vec<BundleInfo>,
    /// A bundle's executable is FairPlay-encrypted (an App Store IPA never
    /// decrypted): `sign_ipa` refuses it, as no signature makes it run.
    #[serde(default)]
    pub encrypted: bool,
}

pub fn inspect_ipa(ipa: &[u8]) -> Result<IpaInfo, Error> {
    inspect::inspect(ipa)
}

/// The entitlements a provisioning profile grants (its Entitlements
/// dictionary; empty when it has none).
pub fn profile_entitlements(profile: &[u8]) -> Result<plist::Dictionary, Error> {
    let p = profile::profile_plist(profile).map_err(Error::Profile)?;
    Ok(p.get("Entitlements").and_then(plist::Value::as_dictionary).cloned().unwrap_or_default())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BundleSign {
    /// As in [`BundleInfo::path`].
    pub path: String,
    pub new_bundle_id: String,
    /// The .mobileprovision to embed; its entitlements (team, application
    /// identifier, groups, get-task-allow…) become the signature's, with
    /// application-identifier set to "{team}.{new_bundle_id}" and
    /// com.apple.developer.team-identifier to the team.
    pub profile: Vec<u8>,
    /// Keys to merge into this bundle's Info.plist (XML plist text of a
    /// dictionary), e.g. ALTAppGroups for SideStore/AltStore/LiveContainer.
    #[serde(default)]
    pub info_additions: Option<String>,
    /// `profile` is the main app's, not one for this bundle (an extension
    /// without an App ID of its own, as SideStore's "Use Main Profile"):
    /// the bundle keeps `new_bundle_id` but is signed with that profile's
    /// entitlements as they are, application-identifier included.
    #[serde(default)]
    pub main_profile: bool,
    /// Entitlements of the profile to sign without (capabilities its App
    /// ID has that the app isn't given). The application and team
    /// identifiers always stay.
    #[serde(default)]
    pub leave_out: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SignPlan {
    pub team_id: String,
    /// Every App and AppExtension bundle that stays. `Other` bundles are
    /// signed with the main app's settings and need no entry.
    pub bundles: Vec<BundleSign>,
    /// Bundle paths to leave out (extensions the user removed).
    pub remove: Vec<String>,
    /// Replaces CFBundleDisplayName of the main app, if set.
    pub display_name: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct SignProgress {
    pub done_bytes: u64,
    pub total_bytes: u64,
}

/// Signs `ipa` per `plan` and returns the new IPA. Files that don't change
/// are copied over still compressed. `progress` is called every MiB or so
/// and once at the end with `done_bytes == total_bytes`.
pub fn sign_ipa(
    ipa: &[u8],
    identity: &Identity,
    plan: &SignPlan,
    progress: &mut dyn FnMut(SignProgress),
) -> Result<Vec<u8>, Error> {
    let key = identity_key(identity)?;
    let leaf = identity.cert_der.clone();
    let info = der::cert_info(&leaf).map_err(Error::Crypto)?;
    let team = Some(plan.team_id.clone()).filter(|t| !t.is_empty())
        .or_else(|| der::name_value(info.subject, "2.5.4.11"))
        .ok_or_else(|| Error::Profile("no team identifier".into()))?;
    let signer = codesign::Identity {
        chain: chain::apple_chain(&leaf),
        common_name: der::name_value(info.subject, "2.5.4.3").unwrap_or_default(),
        leaf,
        key,
        team: team.clone(),
        signing_time: clock::now(),
    };
    for r in &plan.remove {
        if r.trim_end_matches('/').matches('/').count() < 2 {
            return Err(Error::Profile(format!("{r} cannot be removed: only bundles inside the app can")));
        }
    }
    let remove: Vec<String> = plan.remove.iter().map(|r| r.trim_end_matches('/').to_string()).collect();
    // The profiles first: a profile that does not fit fails before the
    // IPA is read.
    let mut signings = HashMap::new();
    for entry in &plan.bundles {
        let path = entry.path.trim_end_matches('/').to_string();
        if remove.iter().any(|r| bundle::within(&path, r)) {
            continue;
        }
        let p = profile::profile_plist(&entry.profile).map_err(|e| Error::Profile(format!("{path}: {e}")))?;
        let mut entitlements = if entry.main_profile {
            profile::shared_entitlements(&p, &team, &identity.cert_der)
        } else {
            profile::entitlements(&p, &team, &entry.new_bundle_id, &identity.cert_der)
        }
        .map_err(|e| Error::Profile(format!("{path}: {e}")))?;
        for key in &entry.leave_out {
            if key != "application-identifier" && key != "com.apple.developer.team-identifier" {
                entitlements.remove(key);
            }
        }
        let info_additions = match entry.info_additions.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(xml) => Some(bundle::read_info(xml.as_bytes())
                .ok_or_else(|| Error::Plist(format!("{path}: info_additions is not a plist dictionary")))?),
            None => None,
        };
        let signing = bundle::Signing { new_id: entry.new_bundle_id.clone(), profile: entry.profile.clone(),
                                        entitlements, info_additions };
        if signings.insert(path.clone(), signing).is_some() {
            return Err(Error::Profile(format!("the plan names {path} twice")));
        }
    }
    let (source, total) = bundle::Ipa::open(ipa)?;
    let mut progress = bundle::Progress::new(total, progress);
    let read = bundle::Ipa::read(source, &remove, &mut progress)?;
    let bundles = read.bundles()?;
    let main_id = signings.get(&bundles[0].dir).map(|s| s.new_id.clone());
    for b in &bundles {
        match (b.kind, signings.get(&b.dir)) {
            (BundleKind::Other, None) => {}
            (BundleKind::Other, Some(_)) => {
                return Err(Error::Profile(format!("{} is not an app or extension: it takes no profile", b.dir)));
            }
            (_, None) => return Err(Error::Profile(format!("the plan has no profile for {} ({})", b.dir, b.id))),
            // iOS refuses an extension (or watch app) whose identifier is not
            // under its app's.
            (_, Some(s)) => if b.depth() > 1 && main_id.as_ref().is_some_and(|m| !s.new_id.starts_with(&format!("{m}."))) {
                return Err(Error::Profile(format!("{} must be under {} for {}", s.new_id, main_id.unwrap_or_default(),
                                                  b.dir)));
            }
        }
    }
    if let Some(path) = signings.keys().find(|p| !bundles.iter().any(|b| &b.dir == *p)) {
        return Err(Error::Profile(format!("{path} is not a bundle in the IPA")));
    }
    let plan = bundle::Plan { identity: signer, bundles: signings, display_name: plan.display_name.as_deref() };
    // Signed binaries are deflated at level 1 (the originals often at 9):
    // room for an IPA a little bigger, so the buffer is not reallocated
    // (which would briefly need twice its size).
    bundle::sign(read, &plan, &mut progress, ipa.len() + ipa.len() / 8 + (4 << 20))
}
