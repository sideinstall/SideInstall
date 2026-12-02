//! What an IPA's entitlements ask for: before installing, what this team
//! could give it (`entitlementOutlook`); after, what the new profiles really
//! hold (`report`). The signature only ever carries the profile's
//! entitlements (siw-sign), so whatever a profile lacks, the app goes
//! without.

use std::collections::BTreeMap;

use plist::{Dictionary, Value};
use serde::Serialize;
use siw_apple::capabilities::{self, Grant, Outlook};
use wasm_bindgen::prelude::*;

use crate::step_error;

/// A bundle's entitlements (the XML plist from its signature), or none.
pub fn parse(xml: Option<&str>) -> Dictionary {
    xml.and_then(|x| plist::from_bytes::<Value>(x.as_bytes()).ok())
        .and_then(Value::into_dictionary)
        .unwrap_or_default()
}

/// One capability an IPA asks for, before installing.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Wish {
    pub entitlement: String,
    pub name: String,
    pub outlook: Outlook,
}

/// What every bundle's entitlements ask for, one entry per capability, the
/// ones every profile has left out.
pub fn outlook(bundles: &[Dictionary], free_team: bool) -> Vec<Wish> {
    let mut by_name: BTreeMap<String, Wish> = BTreeMap::new();
    for ent in bundles {
        for key in ent.keys() {
            let (cap, o) = capabilities::outlook(key, free_team);
            if o == Outlook::Kept {
                continue;
            }
            let name = cap.map_or_else(|| key.clone(), |c| c.name.to_string());
            by_name.entry(name.clone()).or_insert(Wish { entitlement: key.clone(), name, outlook: o });
        }
    }
    by_name.into_values().collect()
}

/// Before installing: `entitlements` is a JSON array with each bundle's
/// entitlements XML (or null), as `inspectIpa` gives them. Resolves JSON:
/// `[{entitlement, name, outlook}]`.
#[wasm_bindgen(js_name = entitlementOutlook)]
pub fn entitlement_outlook(entitlements: String, free_team: bool) -> Result<String, JsValue> {
    let xmls: Vec<Option<String>> = serde_json::from_str(&entitlements)
        .map_err(|e| step_error("entitlements", "bad_request", e.to_string()))?;
    let bundles: Vec<Dictionary> = xmls.iter().map(|x| parse(x.as_deref())).collect();
    Ok(serde_json::to_string(&outlook(&bundles, free_team)).unwrap_or_else(|_| "[]".into()))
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
    /// "enabled", or why the app goes without: "refused" (Apple said no,
    /// `detail` says what), "needs_paid", "manual", "restricted",
    /// "app_groups", "unknown", "missing" (asked for, but the profile
    /// still lacks it).
    pub outcome: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// Compares what each bundle asked for with the entitlements of the profile
/// it is signed with. `refused`: capability name → Apple's answer when
/// turning it on failed. `groups`: whether the app got app groups (ours, or
/// with the identifiers kept, the ones it names).
pub fn report(
    asked: &[(Dictionary, Dictionary)],
    free_team: bool,
    refused: &BTreeMap<String, String>,
    groups: bool,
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
    by_name.into_values().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ent(keys: &[(&str, Value)]) -> Dictionary {
        keys.iter().map(|(k, v)| (k.to_string(), v.clone())).collect()
    }

    #[test]
    fn the_outlook_names_each_capability_once() {
        let main = ent(&[
            ("application-identifier", Value::String("OLD.com.a".into())),
            ("com.apple.developer.healthkit", Value::Boolean(true)),
            ("com.apple.developer.healthkit.access", Value::Array(vec![])),
            ("com.apple.developer.networking.networkextension", Value::Array(vec![])),
        ]);
        let ext = ent(&[("com.apple.developer.networking.multicast", Value::Boolean(true))]);
        let free = outlook(&[main.clone(), ext.clone()], true);
        let shown: Vec<(&str, Outlook)> = free.iter().map(|w| (w.name.as_str(), w.outlook)).collect();
        assert_eq!(shown, [
            ("HealthKit", Outlook::Enable),
            ("Multicast Networking", Outlook::Restricted),
            ("Network Extensions", Outlook::NeedsPaid),
        ]);
        let paid = outlook(&[main], false);
        assert!(paid.iter().any(|w| w.name == "Network Extensions" && w.outlook == Outlook::Enable));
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
        let r = report(&[(wanted, profile)], true, &refused, false);
        let shown: Vec<(&str, &str)> = r.iter().map(|g| (g.name.as_str(), g.outcome.as_str())).collect();
        assert_eq!(shown, [
            ("App Groups", "app_groups"),
            ("HomeKit", "missing"),
            ("Increased Memory Limit", "refused"),
            ("Inter-App Audio", "enabled"),
            ("Push Notifications", "needs_paid"),
        ]);
        assert_eq!(r[2].detail.as_deref(), Some("no"));
    }

    #[test]
    fn app_groups_of_a_kept_identifier() {
        let groups = Value::Array(vec![Value::String("group.com.a".into())]);
        let wanted = ent(&[("com.apple.security.application-groups", groups.clone())]);
        let with = ent(&[("com.apple.security.application-groups", groups)]);
        let outcome = |profile: &Dictionary, refused: &BTreeMap<String, String>, groups: bool| {
            report(&[(wanted.clone(), profile.clone())], true, refused, groups)[0].outcome.clone()
        };
        let none = BTreeMap::new();
        assert_eq!(outcome(&with, &none, true), "enabled");
        assert_eq!(outcome(&with, &none, false), "app_groups");
        let refused = BTreeMap::from([("App Groups".to_string(), "taken".to_string())]);
        assert_eq!(outcome(&Dictionary::new(), &refused, true), "refused");
        assert_eq!(outcome(&Dictionary::new(), &none, true), "app_groups");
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
