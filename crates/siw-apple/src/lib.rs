//! siw-apple: Apple ID sign-in (GrandSlam, two-factor, anisette v3) and the
//! free developer services (teams, devices, certificates, App IDs, app
//! groups, provisioning profiles), as Xcode uses them.
//!
//! Ported from BariStore (MIT, https://github.com/barismd/BariStore,
//! src/apple/*, src/srp.rs, device-proven against Apple's October–November
//! 2026 changes); see THIRD_PARTY_NOTICES.md. All network traffic goes
//! through `siw_http::Client`. What Apple insists on (client claims,
//! Content-Types, endpoints) is in `quirks.rs`.
//!
//! Everything that must survive a reload is in [`AppleState`] (serde JSON),
//! which the web app keeps in its encrypted vault. Nothing here persists by
//! itself. Functions that change it take `&mut AppleState`: save it after
//! each call (anisette identities are kept even when sign-in fails, so
//! Apple does not see a new machine on the next try).

mod anisette;
pub mod capabilities;
mod developer;
mod gsa;
mod quirks;
mod srp;
mod state;
mod util;

use serde::{Deserialize, Serialize};
use siw_http::{Client, LocalFuture};

pub use developer::CERTS_FULL;
pub use quirks::ANISETTE_SERVERS;

/// What survives between sessions: anisette identities (one per server and
/// client-info claim, as BariStore keeps them) and the signed-in session.
/// Secret: the web app stores it encrypted.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AppleState {
    /// Opaque to the web app; the layout is this crate's business.
    #[serde(default)]
    pub data: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Account {
    pub email: String,
    pub first_name: String,
    pub last_name: String,
    /// Apple's DSID (spd `DsPrsId`), else the alternate DSID (adsid).
    pub dsid: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrustedNumber {
    pub id: u64,
    /// As Apple shows it, e.g. "+1 (•••) •••-••12".
    pub display: String,
    /// A landline (Apple's pushMode "voice"): offer a call, not a text.
    #[serde(default)]
    pub calls_only: bool,
}

/// What sign-in needs from the user mid-way.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SecondFactorPrompt {
    /// A code was pushed to trusted devices; SMS numbers are offered too.
    TrustedDevice { numbers: Vec<TrustedNumber> },
    /// A code was sent by SMS (or call) to this number.
    Sms { number: TrustedNumber },
    /// The last code was wrong; ask again.
    WrongCode,
    /// Apple is calling this number to read a code out.
    Voice { number: TrustedNumber },
    /// Apple refused to send a code the way the user chose (`message` says
    /// why): offer the other ways (`devices`: the trusted devices too). A
    /// code that already arrived may still be entered.
    NotSent { message: String, numbers: Vec<TrustedNumber>, devices: bool },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SecondFactorAnswer {
    Code { code: String },
    /// Send the code by SMS to this number instead.
    UseSms { number_id: u64 },
    Cancel,
    /// Have Apple call this number instead.
    UseVoice { number_id: u64 },
    /// Send the code to the trusted devices instead.
    UseDevices,
    /// Send the code the same way again.
    Resend,
}

/// Asks the user (through the web page) during sign-in.
pub trait Prompter {
    fn second_factor<'a>(&'a self, prompt: SecondFactorPrompt) -> LocalFuture<'a, SecondFactorAnswer>;
}

#[derive(Debug)]
pub enum Error {
    Http(siw_http::Error),
    /// The anisette server failed or serves an unusable library.
    Anisette(String),
    /// Apple's error code and message (e.g. -20101 wrong password), or one
    /// of [`codes`].
    Apple { code: i64, message: String },
    WrongPassword,
    TwoFactorCancelled,
    /// Signed out or the token expired: sign in again.
    NotSignedIn,
    Protocol(String),
}

/// Codes in [`Error::Apple`] beyond Apple's own (negative) error numbers:
/// sign-in outcomes the page explains differently.
pub mod codes {
    /// Apple's front end answered HTTP 503 for every client claim tried: it
    /// refuses the clients we can claim to be (try later, or update).
    pub const SERVICE_REFUSED: i64 = 503;
    /// HTTP 429: Apple is throttling sign-ins for this account or network.
    pub const RATE_LIMITED: i64 = 429;
    /// Apple asked for a verification code but would not send one, whichever
    /// client was claimed (no trusted number or device, or a refused SMS;
    /// Apple's own reason is in the message).
    pub const NO_CODE: i64 = 1;
    /// Apple's own: the account is locked (iforgot.apple.com).
    pub const LOCKED: i64 = -20209;
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Http(e) => write!(f, "{e}"),
            Error::Anisette(m) => write!(f, "anisette: {m}"),
            Error::Apple { code, message } if [codes::SERVICE_REFUSED, codes::RATE_LIMITED, codes::NO_CODE].contains(code) => {
                write!(f, "{message}")
            }
            Error::Apple { code, message } => write!(f, "{message} (Apple code {code})"),
            Error::WrongPassword => write!(
                f,
                "Apple rejected the email or password. If you are sure they are right, Apple may be limiting sign-ins: wait a while"
            ),
            Error::TwoFactorCancelled => write!(f, "sign-in cancelled"),
            Error::NotSignedIn => write!(f, "not signed in to Apple (or the session expired)"),
            Error::Protocol(m) => write!(f, "{m}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<siw_http::Error> for Error {
    fn from(e: siw_http::Error) -> Error {
        Error::Http(e)
    }
}

/// Signs in and stores the session in `state`. `anisette_server` is the v3
/// server URL from Settings (e.g. https://new.ani.sidestore.io); an empty
/// one tries the server that signed in last, then [`ANISETTE_SERVERS`].
/// Each server is tried claiming a current Mac, then what it advertises.
/// `state` gains anisette identities even when this fails: save it anyway.
pub async fn sign_in(
    http: &Client,
    state: &mut AppleState,
    email: &str,
    password: &str,
    anisette_server: &str,
    prompter: &dyn Prompter,
) -> Result<Account, Error> {
    let mut stored = state::Stored::load(state);
    let result = gsa::login(http, &mut stored, email, password, anisette_server, prompter).await;
    if let Ok((route, session)) = &result {
        stored.route = Some(route.clone());
        stored.session = Some(session.clone());
        stored.recent = None;
    }
    stored.save(state);
    let (_, session) = result?;
    Ok(account_of(&session))
}

/// Forgets the session; anisette identities stay (a new one would look like
/// a new Mac to Apple and ask for two-factor again).
pub fn sign_out(state: &mut AppleState) {
    let mut stored = state::Stored::load(state);
    stored.session = None;
    stored.recent = None;
    stored.save(state);
}

/// The signed-in account, if any (no network).
pub fn account(state: &AppleState) -> Option<Account> {
    state::Stored::load(state).session.as_ref().map(account_of)
}

fn account_of(s: &state::Session) -> Account {
    Account { email: s.email.clone(), first_name: s.first_name.clone(), last_name: s.last_name.clone(), dsid: s.dsid.clone() }
}

/// Checks an anisette server for Settings: its advertised client info, or
/// why it cannot be used (unreachable, or Apple's Android library, which
/// Apple refuses).
pub async fn check_anisette_server(http: &Client, server: &str) -> Result<String, Error> {
    let server = server.trim().trim_end_matches('/');
    Ok(anisette::Anisette::advertised(http, server).await?.client_info)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Team {
    pub id: String,
    pub name: String,
    /// "Individual", "Company", or Apple's other values.
    pub kind: String,
    /// A free (personal team) account: 7-day profiles, 3 apps, 10 App IDs.
    pub free: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Device {
    pub id: String,
    pub udid: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Certificate {
    pub id: String,
    pub serial: String,
    pub name: String,
    pub machine_name: String,
    /// The machineId sent with the CSR (AltStore-family apps use it as the
    /// password of ALTCertificate.p12).
    #[serde(default)]
    pub machine_id: String,
    /// DER, when Apple returns it.
    pub der: Option<Vec<u8>>,
    /// RFC 3339.
    pub expires: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppId {
    pub id: String,
    pub identifier: String,
    pub name: String,
    /// RFC 3339; free accounts' App IDs expire after 7 days.
    pub expires: Option<String>,
    pub features: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppGroup {
    pub id: String,
    pub identifier: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Profile {
    pub id: String,
    pub name: String,
    /// The .mobileprovision file.
    pub data: Vec<u8>,
    pub expires: Option<String>,
}

/// The developer-services session for one team. Uses the Xcode token in
/// `state` and the anisette headers it needs (refreshed as BariStore does:
/// the token when it has under 10 minutes left, one set of anisette headers
/// per 30 s). Errors with [`Error::NotSignedIn`] when the session is gone.
pub struct Developer<'a> {
    pub http: &'a Client,
    pub state: &'a mut AppleState,
    pub team_id: String,
}

impl<'a> Developer<'a> {
    pub async fn teams(http: &Client, state: &mut AppleState) -> Result<Vec<Team>, Error> {
        Developer::new(http, state, "").list_teams().await
    }
    pub fn new(http: &'a Client, state: &'a mut AppleState, team_id: &str) -> Self {
        Developer { http, state, team_id: team_id.to_string() }
    }
    pub async fn devices(&mut self) -> Result<Vec<Device>, Error> {
        self.list_devices().await
    }
    /// The team's device with this UDID; registered first when missing.
    pub async fn register_device(&mut self, udid: &str, name: &str) -> Result<Device, Error> {
        self.ensure_device(udid, name).await
    }
    pub async fn certificates(&mut self) -> Result<Vec<Certificate>, Error> {
        self.list_certificates().await
    }
    /// Submits a CSR (DER); returns the new development certificate. A team
    /// without room answers [`Error::Apple`] with code [`CERTS_FULL`]:
    /// nothing is revoked here (it may be another device's certificate).
    pub async fn submit_csr(&mut self, csr_der: &[u8], machine_name: &str) -> Result<Certificate, Error> {
        self.submit(csr_der, machine_name).await
    }
    pub async fn revoke_certificate(&mut self, serial: &str) -> Result<(), Error> {
        self.revoke(serial).await
    }
    pub async fn app_ids(&mut self) -> Result<Vec<AppId>, Error> {
        self.list_app_ids().await
    }
    /// `name` is cleaned to letters, digits and spaces (Apple's rule).
    pub async fn add_app_id(&mut self, identifier: &str, name: &str) -> Result<AppId, Error> {
        self.add_app(identifier, name).await
    }
    /// Turns on features (Apple's keys, e.g. "APG3427HIY" app groups).
    pub async fn update_app_id(&mut self, app_id: &AppId, features: serde_json::Value) -> Result<AppId, Error> {
        self.update_features(app_id, &features).await
    }
    /// Increased Memory Limit, through the v1 bundleIds API.
    pub async fn enable_increased_memory(&mut self, app_id: &AppId) -> Result<(), Error> {
        self.increased_memory(app_id).await
    }
    pub async fn app_groups(&mut self) -> Result<Vec<AppGroup>, Error> {
        self.list_groups().await
    }
    pub async fn add_app_group(&mut self, identifier: &str, name: &str) -> Result<AppGroup, Error> {
        self.add_group(identifier, name).await
    }
    /// Turns App Groups on for the App ID if needed, then assigns `groups`.
    pub async fn assign_app_groups(&mut self, app_id: &AppId, groups: &[AppGroup]) -> Result<(), Error> {
        self.assign_groups(app_id, groups).await
    }
    /// The team's development profile for this App ID (made if needed).
    pub async fn profile(&mut self, app_id: &AppId) -> Result<Profile, Error> {
        self.team_profile(app_id).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_round_trips() {
        let mut state = AppleState::default();
        assert!(account(&state).is_none());
        let mut stored = state::Stored::load(&state);
        stored.session = Some(state::Session {
            email: "a@b.c".into(),
            adsid: "000-1".into(),
            dsid: "123".into(),
            idms_token: "t".into(),
            sk: util::b64(&[1; 32]),
            c: util::b64(&[2; 8]),
            first_name: "Ada".into(),
            last_name: "L".into(),
            xcode_token: "x".into(),
            xcode_expiry_ms: 1,
        });
        stored.put_identity(state::Identity {
            server: "https://s".into(),
            client_info: "ci".into(),
            keychain_id: util::b64(&[3; 16]),
            adi_pb: Some(util::b64(&[4; 4])),
        });
        stored.save(&mut state);
        let json = serde_json::to_string(&state).unwrap();
        let back: AppleState = serde_json::from_str(&json).unwrap();
        let a = account(&back).unwrap();
        assert_eq!((a.email.as_str(), a.first_name.as_str(), a.dsid.as_str()), ("a@b.c", "Ada", "123"));
        let mut back = back;
        sign_out(&mut back);
        assert!(account(&back).is_none());
        assert_eq!(state::Stored::load(&back).identities.len(), 1, "sign-out keeps the anisette identity");
        // Garbage in the vault: start afresh, do not panic.
        assert!(account(&AppleState { data: serde_json::json!({"session": 5}) }).is_none());
    }

    #[test]
    fn prompts_serialize_for_the_page() {
        let p = SecondFactorPrompt::Sms { number: TrustedNumber { id: 2, display: "+1 •••12".into(), calls_only: false } };
        assert_eq!(serde_json::to_value(&p).unwrap()["kind"], "sms");
        let a: SecondFactorAnswer = serde_json::from_str(r#"{"kind":"use_sms","number_id":2}"#).unwrap();
        assert!(matches!(a, SecondFactorAnswer::UseSms { number_id: 2 }));
        let a: SecondFactorAnswer = serde_json::from_str(r#"{"kind":"use_devices"}"#).unwrap();
        assert!(matches!(a, SecondFactorAnswer::UseDevices));
        let n: TrustedNumber = serde_json::from_str(r#"{"id":1,"display":"x"}"#).unwrap();
        assert!(!n.calls_only);
    }
}
