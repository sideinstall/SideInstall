//! Recognizes pairing files without exposing their secrets.

use plist::{Dictionary, Value};
use serde_json::{Value as Json, json};

/// What kind of pairing file the bytes hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PairingKind {
    /// RPPairing record (idevice_pair, iLoader, SideStore, the stage 1 tool).
    RpPairing,
    /// RPPairing and lockdown keys in one dictionary (iLoader's export).
    Composite,
    /// Lockdown only. Unusable over VPN or loopback since iOS 26.4.
    LockdownOnly,
    /// pymobiledevice3 `remote pair`: no `identifier`, so idevice can't use it.
    PyMobileDevice3,
    Unknown,
}

impl PairingKind {
    pub fn code(self) -> &'static str {
        match self {
            PairingKind::RpPairing => "rppairing",
            PairingKind::Composite => "composite",
            PairingKind::LockdownOnly => "lockdown_only",
            PairingKind::PyMobileDevice3 => "pymobiledevice3",
            PairingKind::Unknown => "unknown",
        }
    }

    pub fn usable(self) -> bool {
        matches!(self, PairingKind::RpPairing | PairingKind::Composite)
    }
}

fn has_data(dict: &Dictionary, key: &str, len: usize) -> bool {
    matches!(dict.get(key), Some(Value::Data(d)) if d.len() == len)
}

pub fn classify(dict: &Dictionary) -> PairingKind {
    let rp = has_data(dict, "public_key", 32) && has_data(dict, "private_key", 32);
    let identifier = matches!(dict.get("identifier"), Some(Value::String(_)));
    let lockdown = dict.contains_key("HostCertificate") || dict.contains_key("RootPrivateKey");

    match (rp, identifier, lockdown) {
        (true, true, true) => PairingKind::Composite,
        (true, true, false) => PairingKind::RpPairing,
        (true, false, _) if dict.contains_key("remote_unlock_host_key") => {
            PairingKind::PyMobileDevice3
        }
        (false, _, true) => PairingKind::LockdownOnly,
        _ => PairingKind::Unknown,
    }
}

/// A summary that is safe to show and log: no key material.
pub fn summarize(bytes: &[u8]) -> Json {
    let dict: Dictionary = match plist::from_bytes(bytes) {
        Ok(d) => d,
        Err(e) => {
            return json!({ "kind": "unreadable", "usable": false, "error": e.to_string() });
        }
    };
    let kind = classify(&dict);
    json!({
        "kind": kind.code(),
        "usable": kind.usable(),
        "identifier": dict.get("identifier").and_then(|v| v.as_string()),
        "hasAltIrk": dict.contains_key("alt_irk"),
        "udid": dict.get("UDID").and_then(|v| v.as_string()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dict(entries: &[(&str, Value)]) -> Dictionary {
        let mut d = Dictionary::new();
        for (k, v) in entries {
            d.insert((*k).to_string(), v.clone());
        }
        d
    }

    #[test]
    fn classifies_known_shapes() {
        let key = Value::Data(vec![0u8; 32]);
        let id = Value::String("host-id".into());
        let rp = dict(&[("public_key", key.clone()), ("private_key", key.clone()), ("identifier", id.clone())]);
        assert_eq!(classify(&rp), PairingKind::RpPairing);

        let mut composite = rp.clone();
        composite.insert("HostCertificate".into(), Value::Data(vec![1]));
        assert_eq!(classify(&composite), PairingKind::Composite);

        let pmd3 = dict(&[
            ("public_key", key.clone()),
            ("private_key", key.clone()),
            ("remote_unlock_host_key", Value::String("x".into())),
        ]);
        assert_eq!(classify(&pmd3), PairingKind::PyMobileDevice3);

        let lockdown = dict(&[("HostCertificate", Value::Data(vec![1])), ("HostID", id)]);
        assert_eq!(classify(&lockdown), PairingKind::LockdownOnly);
    }
}
