// Adapted from BariStore (MIT), src/sign/bundle.rs (profile_plist) and
// src/install.rs (prepare_and_sign: entitlements from the profile)
// https://github.com/barismd/BariStore
//
//! Provisioning profiles: the plist inside the CMS, and the entitlements a
//! bundle is signed with.

use plist::{Dictionary, Value};

/// The plist inside a .mobileprovision (CMS-wrapped).
pub fn profile_plist(profile: &[u8]) -> Result<Dictionary, String> {
    let start = profile.windows(5).position(|w| w == b"<?xml").ok_or("the profile has no plist")?;
    let end = profile.windows(8).rposition(|w| w == b"</plist>").ok_or("the profile has no plist end")? + 8;
    if end <= start {
        return Err("the profile has no plist".into());
    }
    plist::from_bytes::<Value>(&profile[start..end]).map_err(|e| format!("the profile's plist: {e}"))?
        .into_dictionary().ok_or_else(|| "the profile's plist is not a dictionary".into())
}

/// Whether an App ID pattern from a profile ("com.x.app", "com.x.*", "*")
/// covers `bundle_id`.
fn covers(pattern: &str, bundle_id: &str) -> bool {
    match pattern.strip_suffix('*') {
        Some(prefix) => bundle_id.starts_with(prefix),
        None => pattern == bundle_id,
    }
}

/// The entitlements `bundle_id` is signed with: the profile's, with
/// application-identifier "{team}.{bundle_id}" and the team identifier set,
/// as BariStore (and AltStore) sign. Checks the profile is for this bundle
/// identifier, team and certificate first: a mismatch would only show on
/// the device, as "unable to install".
pub fn entitlements(profile: &Dictionary, team: &str, bundle_id: &str, cert_der: &[u8]) -> Result<Dictionary, String> {
    let (name, mut ent) = checked(profile, team, cert_der)?;
    if let Some(app_id) = ent.get("application-identifier").and_then(Value::as_string) {
        let pattern = app_id.split_once('.').map_or(app_id, |(_, rest)| rest);
        if !covers(pattern, bundle_id) {
            return Err(format!("{name} is for {app_id}, not {bundle_id}"));
        }
    }
    ent.insert("application-identifier".into(), Value::String(format!("{team}.{bundle_id}")));
    ent.insert("com.apple.developer.team-identifier".into(), Value::String(team.into()));
    Ok(ent)
}

/// The entitlements of an extension signed with the main app's profile
/// (SideStore's "Use Main Profile", AltSign's signer): the profile's as
/// they are, so application-identifier stays the main app's, the one the
/// embedded profile is for. The extension's own bundle identifier is only
/// in its Info.plist.
pub fn shared_entitlements(profile: &Dictionary, team: &str, cert_der: &[u8]) -> Result<Dictionary, String> {
    let (name, mut ent) = checked(profile, team, cert_der)?;
    match ent.get("application-identifier").and_then(Value::as_string) {
        Some(app_id) if app_id.starts_with(&format!("{team}.")) && !app_id.ends_with('*') => {}
        Some(app_id) => return Err(format!("{name} is for {app_id}, not one app of {team}")),
        None => return Err(format!("{name} has no application-identifier")),
    }
    ent.insert("com.apple.developer.team-identifier".into(), Value::String(team.into()));
    Ok(ent)
}

/// The profile's name and entitlements, once it is checked to be for this
/// team and certificate.
fn checked(profile: &Dictionary, team: &str, cert_der: &[u8]) -> Result<(String, Dictionary), String> {
    let name = profile.get("Name").and_then(Value::as_string).unwrap_or("the profile").to_string();
    let ent = profile.get("Entitlements").and_then(Value::as_dictionary).cloned()
        .ok_or_else(|| format!("{name} has no entitlements"))?;
    if let Some(teams) = profile.get("TeamIdentifier").and_then(Value::as_array)
        && !teams.is_empty() && !teams.iter().any(|t| t.as_string() == Some(team))
    {
        return Err(format!("{name} belongs to another team than {team}"));
    }
    if let Some(certs) = profile.get("DeveloperCertificates").and_then(Value::as_array)
        && !certs.is_empty() && !certs.iter().any(|c| c.as_data() == Some(cert_der))
    {
        return Err(format!("{name} does not list the signing certificate"));
    }
    Ok((name, ent))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entitlements_come_from_the_profile() {
        let cert = b"cert".to_vec();
        let groups = Value::Array(vec![Value::String("group.com.a.TEAM".into())]);
        let p = profile_plist(&crate::testutil::profile("TEAM", "com.a.TEAM", &cert,
                                                         &[("com.apple.security.application-groups", groups.clone())]))
            .unwrap();
        let ent = entitlements(&p, "TEAM", "com.a.TEAM", &cert).unwrap();
        assert_eq!(ent["application-identifier"].as_string(), Some("TEAM.com.a.TEAM"));
        assert_eq!(ent["com.apple.developer.team-identifier"].as_string(), Some("TEAM"));
        assert_eq!(ent["com.apple.security.application-groups"], groups);
        assert_eq!(ent["get-task-allow"].as_boolean(), Some(true));
        assert!(entitlements(&p, "TEAM", "com.b", &cert).unwrap_err().contains("not com.b"));
        assert!(entitlements(&p, "OTHER", "com.a.TEAM", &cert).unwrap_err().contains("another team"));
        assert!(entitlements(&p, "TEAM", "com.a.TEAM", b"other").unwrap_err().contains("certificate"));
        // A wildcard profile covers what it names.
        let w = profile_plist(&crate::testutil::profile("TEAM", "com.a.*", &cert, &[])).unwrap();
        assert_eq!(entitlements(&w, "TEAM", "com.a.b.c", &cert).unwrap()["application-identifier"].as_string(),
                   Some("TEAM.com.a.b.c"));
        assert!(entitlements(&w, "TEAM", "com.b", &cert).is_err());
        assert!(profile_plist(b"no plist").is_err());
    }

    #[test]
    fn an_extension_keeps_the_main_profiles_identifier() {
        let cert = b"cert".to_vec();
        let p = profile_plist(&crate::testutil::profile("TEAM", "com.a.TEAM", &cert, &[])).unwrap();
        let ent = shared_entitlements(&p, "TEAM", &cert).unwrap();
        assert_eq!(ent["application-identifier"].as_string(), Some("TEAM.com.a.TEAM"));
        assert_eq!(ent["com.apple.developer.team-identifier"].as_string(), Some("TEAM"));
        assert!(shared_entitlements(&p, "OTHER", &cert).unwrap_err().contains("another team"));
        assert!(shared_entitlements(&p, "TEAM", b"other").unwrap_err().contains("certificate"));
        // A wildcard profile is no one app's.
        let w = profile_plist(&crate::testutil::profile("TEAM", "com.a.*", &cert, &[])).unwrap();
        assert!(shared_entitlements(&w, "TEAM", &cert).is_err());
    }
}
