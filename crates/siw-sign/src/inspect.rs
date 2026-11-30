//! Reading an IPA without signing it: its bundles, identifiers, current
//! entitlements and icon. Only Info.plists, the executables' load commands
//! and signatures, and the icon are inflated; the rest of the archive is
//! not read.

use plist::Value;
use std::collections::{HashMap, HashSet};
use std::io::{Cursor, Read};
use zip::ZipArchive;

use crate::bundle::{self, zip_err};
use crate::{codesign, icons, BundleInfo, BundleKind, Error, IpaInfo};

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
        out.push(BundleInfo { path: b.dir.clone(), kind: b.kind, bundle_id: b.id.clone(),
                              executable: b.executable.clone(), entitlements, app_groups });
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
