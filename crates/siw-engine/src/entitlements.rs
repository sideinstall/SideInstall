//! What an IPA's entitlements ask for and what each App ID is given: before
//! installing, the page's list per App ID (`entitlementTable`): what the
//! bundles declare, what else could be added, and what this team can give;
//! the page's choices (`Choices`) then decide what is asked of Apple and
//! what the signature leaves out (`leave_out`); after, what the new
//! profiles really hold (`report`). The signature only ever carries the
//! profile's entitlements (siw-sign), so whatever a profile lacks, the app
//! goes without.

use std::collections::BTreeMap;

use plist::{Dictionary, Value};
use serde::{Deserialize, Serialize};
use siw_apple::capabilities::{self, Grant, Outlook};
use wasm_bindgen::prelude::*;

use crate::step_error;

/// A bundle's entitlements (the XML plist from its signature), or none.
pub fn parse(xml: Option<&str>) -> Dictionary {
    xml.and_then(|x| plist::from_bytes::<Value>(x.as_bytes()).ok())
        .and_then(Value::into_dictionary)
        .unwrap_or_default()
}

/// The capability an entitlement belongs to, by name (unknown keys: the
/// key itself). The install page sends choices by these names.
pub fn capability_name(key: &str) -> String {
    capabilities::lookup(key).map_or_else(|| key.to_string(), |c| c.name.to_string())
}

/// One capability in an App ID's list on the install page: one the IPA's
/// bundles ask for (`declared`), or one of the catalog it could be given.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Row {
    pub name: String,
    /// The entitlements it stands for: those the bundles name, or the one
    /// it would add.
    pub entitlements: Vec<String>,
    pub declared: bool,
    pub outlook: Outlook,
    /// This team can give it here (on by default when declared).
    pub grantable: bool,
    /// Shown outside the fold even when not declared.
    pub common: bool,
}

/// The list for one App ID, whose bundles' entitlements are `bundles` (an
/// extension sharing the main app's profile adds its own to the main
/// app's). `groups`: App Groups can be given (the app's own groups when its
/// identifiers are kept, or ours for apps that read ALTAppGroups).
pub fn table(bundles: &[Dictionary], free_team: bool, groups: bool) -> Vec<Row> {
    let mut rows: BTreeMap<String, Row> = BTreeMap::new();
    for ent in bundles {
        for key in ent.keys() {
            let (cap, o) = capabilities::outlook(key, free_team);
            let name = cap.map_or_else(|| key.clone(), |c| c.name.to_string());
            // The app's identity, which no one chooses.
            if o == Outlook::Kept && (name == "App ID" || name == "Team") {
                continue;
            }
            let row = rows.entry(name.clone()).or_insert_with(|| Row {
                grantable: match o {
                    Outlook::Kept | Outlook::Enable => true,
                    Outlook::AppGroups => groups,
                    _ => false,
                },
                common: capabilities::COMMON.contains(&name.as_str()),
                name,
                entitlements: vec![],
                declared: true,
                outlook: o,
            });
            if !row.entitlements.contains(key) {
                row.entitlements.push(key.clone());
            }
        }
    }
    for (name, key) in capabilities::catalog() {
        if rows.contains_key(name) {
            continue;
        }
        let (_, o) = capabilities::outlook(key, free_team);
        rows.insert(name.to_string(), Row {
            name: name.to_string(),
            entitlements: vec![key.to_string()],
            declared: false,
            outlook: o,
            // App Groups an app doesn't name would be groups it never reads.
            grantable: o == Outlook::Enable,
            common: capabilities::COMMON.contains(&name),
        });
    }
    rows.into_values().collect()
}

/// What the page asks of one App ID: capabilities its bundles declare to
/// leave out, and others to add. Names as [`capability_name`] gives them.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Choices {
    #[serde(default)]
    pub add: Vec<String>,
    #[serde(default)]
    pub drop: Vec<String>,
}

/// The value an added entitlement asks with. The signature takes the
/// profile's values; this one only says which feature to turn on.
fn default_value(key: &str) -> Value {
    match key {
        "com.apple.developer.default-data-protection" => Value::String("NSFileProtectionComplete".into()),
        "aps-environment" | "com.apple.developer.aps-environment" | "com.apple.developer.ClassKit-environment" => {
            Value::String("development".into())
        }
        _ => Value::Boolean(true),
    }
}

/// Applies `choices` to what an App ID's bundles ask for. Returns the
/// declared capabilities left out, (name, an entitlement of it). What every
/// profile has can't be left out.
pub fn apply(wanted: &mut Dictionary, choices: &Choices) -> Vec<(String, String)> {
    let mut off: Vec<(String, String)> = vec![];
    let gone: Vec<String> = wanted
        .keys()
        .filter(|k| capabilities::outlook(k, false).1 != Outlook::Kept)
        .filter(|k| choices.drop.contains(&capability_name(k)))
        .cloned()
        .collect();
    for key in gone {
        let name = capability_name(&key);
        if !off.iter().any(|(n, _)| *n == name) {
            off.push((name, key.clone()));
        }
        wanted.remove(&key);
    }
    for name in &choices.add {
        if wanted.keys().any(|k| capability_name(k) == *name) {
            continue;
        }
        if let Some((_, key)) = capabilities::catalog().into_iter().find(|(n, _)| n == name) {
            wanted.insert(key.into(), default_value(key));
        }
    }
    off
}

/// The profile's entitlements a bundle is signed without: capabilities its
/// App ID has (turned on for an earlier install, or by another tool) that
/// it isn't given now. What every profile has, and keys this app doesn't
/// know, stay.
pub fn leave_out(profile: &Dictionary, wanted: &Dictionary) -> Vec<String> {
    let given: Vec<String> = wanted.keys().map(|k| capability_name(k)).collect();
    profile
        .keys()
        .filter(|k| match capabilities::lookup(k) {
            None => false,
            Some(c) => c.grant != Grant::Always && !given.iter().any(|n| n == c.name),
        })
        .cloned()
        .collect()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TableAppId {
    id: String,
    entitlements: Vec<Option<String>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TableRequest {
    app_ids: Vec<TableAppId>,
    free_team: bool,
    #[serde(default)]
    keep_ids: bool,
    main_bundle_id: String,
    #[serde(default)]
    paths: Vec<String>,
}

#[derive(Serialize)]
struct TableOut {
    id: String,
    rows: Vec<Row>,
}

/// The install page's entitlement lists. `request`: `{appIds: [{id,
/// entitlements: [xml|null]}], freeTeam, keepIds, mainBundleId, paths}`
/// (`paths`: every bundle's, to tell apps that read ALTAppGroups). Resolves
/// JSON `[{id, rows: [Row]}]`.
#[wasm_bindgen(js_name = entitlementTable)]
pub fn entitlement_table(request: String) -> Result<String, JsValue> {
    let req: TableRequest =
        serde_json::from_str(&request).map_err(|e| step_error("entitlements", "bad_request", e.to_string()))?;
    let paths: Vec<&str> = req.paths.iter().map(String::as_str).collect();
    let groups = req.keep_ids || crate::flows::group_for_paths(&req.main_bundle_id, "", &paths).is_some();
    let out: Vec<TableOut> = req
        .app_ids
        .iter()
        .map(|a| {
            let bundles: Vec<Dictionary> = a.entitlements.iter().map(|x| parse(x.as_deref())).collect();
            TableOut { id: a.id.clone(), rows: table(&bundles, req.free_team, groups) }
        })
        .collect();
    Ok(serde_json::to_string(&out).unwrap_or_else(|_| "[]".into()))
}

/// One capability of an installed app as the iPhone shows it, for apps
/// without their IPA's entitlements (installed by another tool, or before
/// they were kept): what its App ID's profile allows, and what its
/// signature has.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Seen {
    pub name: String,
    pub entitlements: Vec<String>,
    /// In the profile on the iPhone; None: no profile for this App ID.
    pub allowed: Option<bool>,
    /// In the app's signature; None: the iPhone didn't say.
    pub signed: Option<bool>,
    /// Every development profile has it.
    pub kept: bool,
}

/// The capabilities named by a profile's entitlement keys and a
/// signature's, by name. The app's identity (App ID, Team) is left out.
pub fn seen(profile: Option<&[String]>, signed: Option<&[String]>) -> Vec<Seen> {
    let mut rows: BTreeMap<String, Seen> = BTreeMap::new();
    let keys = profile.into_iter().flatten().chain(signed.into_iter().flatten());
    for key in keys {
        let (cap, o) = capabilities::outlook(key, false);
        let name = cap.map_or_else(|| key.clone(), |c| c.name.to_string());
        if o == Outlook::Kept && (name == "App ID" || name == "Team") {
            continue;
        }
        let row = rows.entry(name.clone()).or_insert_with(|| Seen {
            name,
            entitlements: vec![],
            allowed: profile.map(|_| false),
            signed: signed.map(|_| false),
            kept: o == Outlook::Kept,
        });
        if !row.entitlements.contains(key) {
            row.entitlements.push(key.clone());
        }
        if profile.is_some_and(|p| p.contains(key)) {
            row.allowed = Some(true);
        }
        if signed.is_some_and(|s| s.contains(key)) {
            row.signed = Some(true);
        }
    }
    rows.into_values().collect()
}

#[derive(Deserialize)]
struct SeenAppId {
    id: String,
    profile: Option<Vec<String>>,
    signed: Option<Vec<String>>,
}

#[derive(Serialize)]
struct SeenOut {
    id: String,
    rows: Vec<Seen>,
}

/// The Apps page's view of an installed app's entitlements. `request`:
/// `[{id, profile: [key]|null, signed: [key]|null}]`. Resolves JSON
/// `[{id, rows: [Seen]}]`.
#[wasm_bindgen(js_name = entitlementView)]
pub fn entitlement_view(request: String) -> Result<String, JsValue> {
    let req: Vec<SeenAppId> =
        serde_json::from_str(&request).map_err(|e| step_error("entitlements", "bad_request", e.to_string()))?;
    let out: Vec<SeenOut> = req
        .into_iter()
        .map(|a| SeenOut { rows: seen(a.profile.as_deref(), a.signed.as_deref()), id: a.id })
        .collect();
    Ok(serde_json::to_string(&out).unwrap_or_else(|_| "[]".into()))
}

/// The `updateAppId` change that turns a capability on, if one does:
/// (feature key, value).
pub fn feature_for(key: &str, value: &Value) -> Option<(&'static str, serde_json::Value)> {
    match capabilities::lookup(key)?.grant {
        Grant::Feature { key, .. } => Some((key, serde_json::Value::Bool(true))),
        Grant::DataProtection => {
            let class = value.as_string()?;
            capabilities::data_protection_value(class).map(|v| ("dataProtection", serde_json::Value::from(v)))
        }
        _ => None,
    }
}

/// After installing: one capability the IPA asked for, and what came of it.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Granted {
    pub entitlement: String,
    pub name: String,
    /// "enabled", or why the app goes without: "off" (the page left it
    /// out), "refused" (Apple said no, `detail` says what), "needs_paid",
    /// "manual", "restricted", "app_groups", "unknown", "missing" (asked
    /// for, but the profile still lacks it).
    pub outcome: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// Compares what each App ID asked for (with the page's choices applied)
/// with the entitlements of its profile. `refused`: capability name →
/// Apple's answer when turning it on failed. `groups`: whether the app got
/// app groups (ours, or with the identifiers kept, the ones it names).
/// `off`: declared capabilities the page left out, (name, entitlement).
pub fn report(
    asked: &[(Dictionary, Dictionary)],
    free_team: bool,
    refused: &BTreeMap<String, String>,
    groups: bool,
    off: &[(String, String)],
) -> Vec<Granted> {
    let mut by_name: BTreeMap<String, Granted> = BTreeMap::new();
    for (wanted, profile) in asked {
        for key in wanted.keys() {
            let (cap, o) = capabilities::outlook(key, free_team);
            if o == Outlook::Kept {
                continue;
            }
            let name = cap.map_or_else(|| key.clone(), |c| c.name.to_string());
            let has = profile.contains_key(key);
            let (outcome, detail) = match o {
                Outlook::AppGroups if groups && has => ("enabled", None),
                Outlook::AppGroups => match refused.get(&name) {
                    Some(why) => ("refused", Some(why.clone())),
                    None => ("app_groups", None),
                },
                _ if has => ("enabled", None),
                Outlook::Enable => match refused.get(&name) {
                    Some(why) => ("refused", Some(why.clone())),
                    None => ("missing", None),
                },
                Outlook::NeedsPaid => ("needs_paid", None),
                Outlook::Manual => ("manual", None),
                Outlook::Restricted => ("restricted", None),
                Outlook::Unknown | Outlook::Kept => ("unknown", None),
            };
            let g = Granted { entitlement: key.clone(), name: name.clone(), outcome: outcome.into(), detail };
            // A capability missing for one bundle is missing.
            match by_name.get(&name) {
                Some(prev) if prev.outcome != "enabled" => {}
                _ => {
                    by_name.insert(name, g);
                }
            }
        }
    }
    for (name, key) in off {
        by_name.entry(name.clone()).or_insert_with(|| Granted {
            entitlement: key.clone(),
            name: name.clone(),
            outcome: "off".into(),
            detail: None,
        });
    }
    by_name.into_values().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ent(keys: &[(&str, Value)]) -> Dictionary {
        keys.iter().map(|(k, v)| (k.to_string(), v.clone())).collect()
    }

    #[test]
    fn the_table_lists_declared_then_the_catalog() {
        let main = ent(&[
            ("application-identifier", Value::String("OLD.com.a".into())),
            ("get-task-allow", Value::Boolean(true)),
            ("com.apple.developer.healthkit", Value::Boolean(true)),
            ("com.apple.developer.healthkit.access", Value::Array(vec![])),
            ("com.apple.developer.networking.networkextension", Value::Array(vec![])),
            ("com.example.mine", Value::Boolean(true)),
        ]);
        let ext = ent(&[("com.apple.developer.networking.multicast", Value::Boolean(true))]);
        let rows = table(&[main.clone(), ext], true, false);
        let row = |n: &str| rows.iter().find(|r| r.name == n).unwrap_or_else(|| panic!("{n}"));
        assert!(!rows.iter().any(|r| r.name == "App ID"));
        assert_eq!(row("Debugging").outlook, Outlook::Kept);
        let hk = row("HealthKit");
        assert!(hk.declared && hk.grantable);
        assert_eq!(hk.entitlements, ["com.apple.developer.healthkit", "com.apple.developer.healthkit.access"]);
        let ne = row("Network Extensions");
        assert!(ne.declared && !ne.grantable && ne.outlook == Outlook::NeedsPaid);
        assert!(row("Multicast Networking").declared && !row("Multicast Networking").grantable);
        assert_eq!(row("com.example.mine").outlook, Outlook::Unknown);
        let mem = row("Increased Memory Limit");
        assert!(!mem.declared && mem.grantable && mem.common);
        let eva = row("Extended Virtual Addressing");
        assert!(!eva.declared && !eva.grantable && eva.common);
        assert!(!row("Siri").grantable);
        assert!(!row("App Groups").grantable);
        // A paid team gets what free ones can't.
        let paid = table(&[main], false, false);
        assert!(paid.iter().any(|r| r.name == "Network Extensions" && r.grantable));
        assert!(paid.iter().any(|r| r.name == "Siri" && r.grantable && !r.declared));
    }

    #[test]
    fn app_groups_follow_who_owns_them() {
        let groups = ent(&[("com.apple.security.application-groups", Value::Array(vec![]))]);
        let row = |g| table(std::slice::from_ref(&groups), true, g).into_iter().find(|r| r.name == "App Groups").unwrap();
        assert!(row(true).grantable);
        assert!(!row(false).grantable);
    }

    #[test]
    fn choices_drop_and_add() {
        let mut wanted = ent(&[
            ("get-task-allow", Value::Boolean(true)),
            ("com.apple.developer.healthkit", Value::Boolean(true)),
            ("com.apple.developer.healthkit.access", Value::Array(vec![])),
            ("inter-app-audio", Value::Boolean(true)),
        ]);
        let choices = Choices {
            add: vec!["Increased Memory Limit".into(), "Data Protection".into(), "Inter-App Audio".into()],
            drop: vec!["HealthKit".into(), "Debugging".into()],
        };
        let off = apply(&mut wanted, &choices);
        assert_eq!(off, [("HealthKit".to_string(), "com.apple.developer.healthkit".to_string())]);
        let mut keys: Vec<&str> = wanted.keys().map(String::as_str).collect();
        keys.sort();
        assert_eq!(keys, [
            "com.apple.developer.default-data-protection",
            "com.apple.developer.kernel.increased-memory-limit",
            "get-task-allow",
            "inter-app-audio",
        ]);
        assert_eq!(
            feature_for("com.apple.developer.default-data-protection", &wanted["com.apple.developer.default-data-protection"]),
            Some(("dataProtection", serde_json::Value::from("complete")))
        );
    }

    #[test]
    fn the_signature_leaves_out_what_is_not_given() {
        let profile = ent(&[
            ("application-identifier", Value::String("T.com.a.T".into())),
            ("keychain-access-groups", Value::Array(vec![])),
            ("get-task-allow", Value::Boolean(true)),
            ("com.apple.developer.kernel.increased-memory-limit", Value::Boolean(true)),
            ("com.apple.developer.healthkit", Value::Boolean(true)),
            ("com.apple.developer.healthkit.access", Value::Array(vec![])),
            ("com.example.new-always", Value::Boolean(true)),
        ]);
        let wanted = ent(&[("com.apple.developer.healthkit", Value::Boolean(true))]);
        assert_eq!(leave_out(&profile, &wanted), ["com.apple.developer.kernel.increased-memory-limit"]);
        let none = Dictionary::new();
        assert_eq!(leave_out(&profile, &none), [
            "com.apple.developer.kernel.increased-memory-limit",
            "com.apple.developer.healthkit",
            "com.apple.developer.healthkit.access",
        ]);
    }

    #[test]
    fn the_report_compares_with_the_profile() {
        let wanted = ent(&[
            ("com.apple.developer.homekit", Value::Boolean(true)),
            ("inter-app-audio", Value::Boolean(true)),
            ("com.apple.developer.kernel.increased-memory-limit", Value::Boolean(true)),
            ("aps-environment", Value::String("development".into())),
            ("com.apple.security.application-groups", Value::Array(vec![])),
            ("get-task-allow", Value::Boolean(true)),
        ]);
        let profile = ent(&[
            ("inter-app-audio", Value::Boolean(true)),
            ("get-task-allow", Value::Boolean(true)),
        ]);
        let refused = BTreeMap::from([("Increased Memory Limit".to_string(), "no".to_string())]);
        let off = [("Siri".to_string(), "com.apple.developer.siri".to_string())];
        let r = report(&[(wanted, profile)], true, &refused, false, &off);
        let shown: Vec<(&str, &str)> = r.iter().map(|g| (g.name.as_str(), g.outcome.as_str())).collect();
        assert_eq!(shown, [
            ("App Groups", "app_groups"),
            ("HomeKit", "missing"),
            ("Increased Memory Limit", "refused"),
            ("Inter-App Audio", "enabled"),
            ("Push Notifications", "needs_paid"),
            ("Siri", "off"),
        ]);
        assert_eq!(r[2].detail.as_deref(), Some("no"));
    }

    #[test]
    fn app_groups_of_a_kept_identifier() {
        let groups = Value::Array(vec![Value::String("group.com.a".into())]);
        let wanted = ent(&[("com.apple.security.application-groups", groups.clone())]);
        let with = ent(&[("com.apple.security.application-groups", groups)]);
        let outcome = |profile: &Dictionary, refused: &BTreeMap<String, String>, groups: bool| {
            report(&[(wanted.clone(), profile.clone())], true, refused, groups, &[])[0].outcome.clone()
        };
        let none = BTreeMap::new();
        assert_eq!(outcome(&with, &none, true), "enabled");
        assert_eq!(outcome(&with, &none, false), "app_groups");
        let refused = BTreeMap::from([("App Groups".to_string(), "taken".to_string())]);
        assert_eq!(outcome(&Dictionary::new(), &refused, true), "refused");
        assert_eq!(outcome(&Dictionary::new(), &none, true), "app_groups");
    }

    #[test]
    fn an_installed_app_shows_what_its_app_id_allows_and_what_it_has() {
        let keys = |k: &[&str]| k.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let profile = keys(&[
            "application-identifier",
            "com.apple.developer.team-identifier",
            "get-task-allow",
            "keychain-access-groups",
            "com.apple.developer.kernel.increased-memory-limit",
            "com.apple.developer.healthkit",
            "com.apple.developer.healthkit.access",
        ]);
        let signed = keys(&["application-identifier", "get-task-allow", "com.apple.developer.healthkit", "com.example.mine"]);
        let rows = seen(Some(&profile), Some(&signed));
        let shown: Vec<(&str, Option<bool>, Option<bool>, bool)> =
            rows.iter().map(|r| (r.name.as_str(), r.allowed, r.signed, r.kept)).collect();
        assert_eq!(shown, [
            ("Debugging", Some(true), Some(true), true),
            ("HealthKit", Some(true), Some(true), false),
            ("Increased Memory Limit", Some(true), Some(false), false),
            ("Keychain Sharing", Some(true), Some(false), true),
            ("com.example.mine", Some(false), Some(true), false),
        ]);
        assert_eq!(rows[1].entitlements, ["com.apple.developer.healthkit", "com.apple.developer.healthkit.access"]);
        // An extension: the iPhone lists no signature for it.
        let ext = seen(Some(&profile), None);
        assert!(ext.iter().all(|r| r.allowed == Some(true) && r.signed.is_none()));
        assert!(seen(None, None).is_empty());
    }

    #[test]
    fn features_and_their_values() {
        assert_eq!(feature_for("inter-app-audio", &Value::Boolean(true)), Some(("IAD53UNK2F", serde_json::Value::Bool(true))));
        assert_eq!(
            feature_for("com.apple.developer.default-data-protection", &Value::String("NSFileProtectionComplete".into())),
            Some(("dataProtection", serde_json::Value::from("complete")))
        );
        assert_eq!(feature_for("com.apple.developer.icloud-services", &Value::Boolean(true)), None);
    }
}
