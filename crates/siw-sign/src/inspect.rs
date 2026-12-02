//! Reading an IPA without signing it: its bundles, identifiers, current
//! entitlements and icon. Only Info.plists, the executables' load commands
//! and signatures, and the icon are inflated; the rest of the archive is
//! not read.

use plist::Value;
use std::collections::{HashMap, HashSet};
use std::io::{Cursor, Read};
use zip::ZipArchive;

use crate::bundle::{self, zip_err};
use crate::{codesign, der, icons, profile, BundleInfo, BundleKind, EmbeddedProfile, Error, IpaInfo};

/// The most an Info.plist may take (a guard against a hostile archive).
const MOST_INFO: u64 = 8 << 20;

pub fn inspect(ipa: &[u8]) -> Result<IpaInfo, Error> {
    let mut zip = ZipArchive::new(Cursor::new(ipa)).map_err(|e| Error::NotAnIpa(format!("not a zip archive: {e}")))?;
    let mut names: Vec<String> = Vec::with_capacity(zip.len());
    let mut sizes: HashMap<String, u64> = HashMap::new();
    for i in 0..zip.len() {
        let f = zip.by_index_raw(i).map_err(zip_err)?;
        if f.is_dir() {
            continue;
        }
        let name = f.name().map_err(zip_err)?.into_owned();
        sizes.insert(name.clone(), f.size());
        names.push(name);
    }
    let mut infos = HashMap::new();
    for name in names.iter().filter(|n| n.starts_with("Payload/") && n.ends_with("/Info.plist")) {
        if sizes[name] > MOST_INFO {
            continue;
        }
        if let Some(info) = bundle::read_info(&read(&mut zip, name)?) {
            infos.insert(name.clone(), info);
        }
    }
    let present: HashSet<&str> = names.iter().map(String::as_str).collect();
    let bundles = bundle::find_bundles(names.iter().map(String::as_str), &|p| infos.get(p).cloned(),
                                       &|p| present.contains(p))?;
    let mut out = Vec::new();
    let mut encrypted = false;
    for b in &bundles {
        let exe = format!("{}/{}", b.dir, b.executable);
        let index = zip.index_for_name(&exe).ok_or_else(|| Error::Zip(format!("{exe} missing")))?;
        let mut f = zip.by_index(index).map_err(zip_err)?;
        let len = f.size();
        // An executable that cannot be read as a Mach-O has no entitlements
        // here; signing it fails with the reason.
        let found = codesign::read_signature(&mut f, len).ok();
        encrypted |= found.as_ref().is_some_and(|f| f.encrypted);
        let entitlements = found.and_then(|f| f.signature).as_deref().and_then(codesign::entitlements_xml);
        let app_groups = entitlements.as_deref().map(app_groups).unwrap_or_default();
        let team_id = entitlements.as_deref().and_then(team_of);
        drop(f);
        let profile_name = format!("{}/embedded.mobileprovision", b.dir);
        let profile = match sizes.get(&profile_name) {
            Some(&n) if n <= MOST_INFO => embedded_profile(&read(&mut zip, &profile_name)?),
            _ => None,
        };
        out.push(BundleInfo { path: b.dir.clone(), kind: b.kind, bundle_id: b.id.clone(),
                              executable: b.executable.clone(), entitlements, app_groups, team_id, profile });
    }
    let main = &bundles[0];
    debug_assert!(main.kind == BundleKind::App && main.depth() == 1);
    let text = |k: &str| main.info.get(k).and_then(Value::as_string).unwrap_or("").to_string();
    let name = [text("CFBundleDisplayName"), text("CFBundleName"), main.executable.clone()]
        .into_iter().find(|s| !s.is_empty()).unwrap_or_default();
    let min_os = Some(text("MinimumOSVersion")).filter(|s| !s.is_empty());
    let prefix = format!("{}/", main.dir);
    let pngs: Vec<(String, u64)> = names.iter()
        .filter_map(|n| n.strip_prefix(&prefix))
        .filter(|leaf| !leaf.contains('/') && leaf.to_ascii_lowercase().ends_with(".png"))
        .map(|leaf| (leaf.to_string(), sizes[&format!("{prefix}{leaf}")]))
        .collect();
    let icon_png = match icons::pick_icon(&icons::icon_names(&main.info), &pngs) {
        Some(leaf) => icons::normal_png(&read(&mut zip, &format!("{prefix}{leaf}"))?),
        None => None,
    };
    Ok(IpaInfo {
        version: text("CFBundleVersion"),
        short_version: text("CFBundleShortVersionString"),
        name,
        min_os,
        icon_png,
        bundles: out,
        encrypted,
    })
}

fn read(zip: &mut ZipArchive<Cursor<&[u8]>>, name: &str) -> Result<Vec<u8>, Error> {
    let mut f = zip.by_name(name).map_err(zip_err)?;
    let mut data = Vec::with_capacity(f.size().min(MOST_INFO) as usize);
    f.read_to_end(&mut data).map_err(zip_err)?;
    Ok(data)
}

/// The app groups entitlements (XML) ask for.
pub fn app_groups(xml: &str) -> Vec<String> {
    bundle::read_info(xml.as_bytes())
        .and_then(|d| d.get("com.apple.security.application-groups").and_then(Value::as_array).cloned())
        .map(|list| list.iter().filter_map(Value::as_string).map(str::to_string).collect())
        .unwrap_or_default()
}

/// The team entitlements (XML) name: com.apple.developer.team-identifier,
/// else the prefix of application-identifier.
pub fn team_of(xml: &str) -> Option<String> {
    let d = bundle::read_info(xml.as_bytes())?;
    let text = |k: &str| d.get(k).and_then(Value::as_string).map(str::to_string);
    text("com.apple.developer.team-identifier")
        .or_else(|| text("application-identifier").and_then(|a| a.split_once('.').map(|(t, _)| t.to_string())))
        .filter(|t| !t.is_empty())
}

/// A provisioning profile's terms, for installing without signing again;
/// None when it can't be read.
pub fn embedded_profile(data: &[u8]) -> Option<EmbeddedProfile> {
    let d = profile::profile_plist(data).ok()?;
    let strings = |k: &str| -> Vec<String> {
        d.get(k)
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_string).map(str::to_string).collect())
            .unwrap_or_default()
    };
    let expires = d.get("ExpirationDate").and_then(Value::as_date).map(|date| {
        let t: std::time::SystemTime = date.into();
        der::rfc3339(t.duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0))
    });
    Some(EmbeddedProfile {
        name: d.get("Name").and_then(Value::as_string).map(str::to_string),
        team_ids: strings("TeamIdentifier"),
        application_identifier: d
            .get("Entitlements")
            .and_then(Value::as_dictionary)
            .and_then(|e| e.get("application-identifier"))
            .and_then(Value::as_string)
            .map(str::to_string),
        expires,
        devices: strings("ProvisionedDevices"),
        all_devices: d.get("ProvisionsAllDevices").and_then(Value::as_boolean).unwrap_or(false),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_team_of_entitlements() {
        let xml = |body: &str| format!("<?xml version=\"1.0\"?><plist version=\"1.0\"><dict>{body}</dict></plist>");
        assert_eq!(team_of(&xml("<key>com.apple.developer.team-identifier</key><string>ABCDE12345</string>\
                                 <key>application-identifier</key><string>OTHER.com.a</string>")).as_deref(),
                   Some("ABCDE12345"));
        assert_eq!(team_of(&xml("<key>application-identifier</key><string>ABCDE12345.com.a</string>")).as_deref(),
                   Some("ABCDE12345"));
        assert_eq!(team_of(&xml("<key>get-task-allow</key><true/>")), None);
    }

    #[test]
    fn an_embedded_profile_says_where_it_installs() {
        let mut p = plist::Dictionary::new();
        p.insert("Name".into(), Value::String("iOS Team Provisioning Profile: com.a".into()));
        p.insert("TeamIdentifier".into(), Value::Array(vec![Value::String("ABCDE12345".into())]));
        let mut ent = plist::Dictionary::new();
        ent.insert("application-identifier".into(), Value::String("ABCDE12345.com.a".into()));
        p.insert("Entitlements".into(), Value::Dictionary(ent));
        let date = plist::Date::from(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_763_713_800));
        p.insert("ExpirationDate".into(), Value::Date(date));
        p.insert("ProvisionedDevices".into(), Value::Array(vec![Value::String("00008110-000A1B2C3D4E5F6A".into())]));
        let xml = crate::codesign::plist_xml(&Value::Dictionary(p));
        let data = [&b"\x30\x80junk"[..], &xml, &[0, 0][..]].concat();
        let e = embedded_profile(&data).unwrap();
        assert_eq!(e.team_ids, ["ABCDE12345"]);
        assert_eq!(e.application_identifier.as_deref(), Some("ABCDE12345.com.a"));
        assert_eq!(e.expires.as_deref(), Some("2025-11-21T08:30:00Z"));
        assert_eq!(e.devices, ["00008110-000A1B2C3D4E5F6A"]);
        assert!(!e.all_devices);
        assert_eq!(embedded_profile(b"no plist here"), None);
    }
}
