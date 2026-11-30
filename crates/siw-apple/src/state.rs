// Adapted from BariStore (MIT), src/apple/gsa.rs (Account save/load) and src/apple/anisette.rs (identity files)

//! The layout of `AppleState.data` (BariStore keeps the same things in
//! files: anisette-*.plist, anisette-server, account.plist). Binary values
//! are base64. Version 1.

use serde::{Deserialize, Serialize};

use crate::AppleState;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(crate) struct Stored {
    #[serde(default)]
    pub version: u32,
    /// One anisette identity per (server, client info signed in as).
    #[serde(default)]
    pub identities: Vec<Identity>,
    /// The server and claim the last sign-in went through: the session's
    /// tokens belong to that identity.
    #[serde(default)]
    pub route: Option<Route>,
    #[serde(default)]
    pub session: Option<Session>,
    /// The developer services' last anisette headers, reused for 30 s.
    #[serde(default)]
    pub recent: Option<Recent>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Identity {
    pub server: String,
    pub client_info: String,
    /// 16 random bytes: the keychain identifier the anisette server knows.
    pub keychain_id: String,
    /// What provisioning returned; absent until then.
    #[serde(default)]
    pub adi_pb: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Route {
    pub server: String,
    /// "current-mac" or "advertised".
    pub claim: String,
    pub client_info: String,
    pub user_agent: String,
}

/// A signed-in account (no password).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Session {
    pub email: String,
    pub adsid: String,
    #[serde(default)]
    pub dsid: String,
    pub idms_token: String,
    /// spd's `sk` and `c`, for app tokens.
    pub sk: String,
    pub c: String,
    #[serde(default)]
    pub first_name: String,
    #[serde(default)]
    pub last_name: String,
    #[serde(default)]
    pub xcode_token: String,
    /// Unix milliseconds.
    #[serde(default)]
    pub xcode_expiry_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Recent {
    pub at_ms: u64,
    pub server: String,
    pub client_info: String,
    pub machine_id: String,
    pub otp: String,
    pub routing_info: String,
    pub device_id: String,
}

impl Stored {
    pub(crate) fn load(state: &AppleState) -> Stored {
        if state.data.is_null() {
            return Stored::default();
        }
        serde_json::from_value(state.data.clone()).unwrap_or_else(|e| {
            tracing::warn!("apple: unreadable saved state ({e}); starting afresh");
            Stored::default()
        })
    }

    pub(crate) fn save(&self, state: &mut AppleState) {
        let mut copy = self.clone();
        copy.version = 1;
        state.data = serde_json::to_value(copy).expect("state to JSON");
    }

    pub(crate) fn identity(&self, server: &str, client_info: &str) -> Option<&Identity> {
        self.identities.iter().find(|i| i.server == server && i.client_info == client_info)
    }

    pub(crate) fn put_identity(&mut self, identity: Identity) {
        self.forget_identity(&identity.server, &identity.client_info);
        self.identities.push(identity);
    }

    pub(crate) fn forget_identity(&mut self, server: &str, client_info: &str) {
        self.identities.retain(|i| !(i.server == server && i.client_info == client_info));
    }
}
