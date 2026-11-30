// Adapted from BariStore (MIT), src/apple/gsa.rs

//! GrandSlam (gsa.apple.com): URL bag, SRP-6a sign-in (s2k / s2k_fo),
//! trusted-device and SMS/voice two-factor codes, and the Xcode app token
//! used by the developer services. The password never leaves this device:
//! it only feeds PBKDF2 and the SRP proof. Request shapes follow
//! nab138/isideload (MIT), as BariStore's do.

use std::cell::RefCell;
use std::time::Duration;

use aes::cipher::{BlockDecryptMut, KeyIvInit, block_padding::Pkcs7};
use aes_gcm::aead::{Aead, KeyInit, Payload, generic_array::GenericArray, generic_array::typenum::U16};
use plist::{Dictionary, Value};
use sha2::{Digest, Sha256};
use siw_http::{Client, Request, Response};

use crate::anisette::{Anisette, Claim, ClientInfo, Headers};
use crate::quirks::{self, ANISETTE_SERVERS, JSON_TYPE, PLIST_TYPE};
use crate::state::{Route, Session, Stored};
use crate::util::{b64, bare_plist, dict, hex, hmac_sha256, pbkdf2_sha256, plist_xml, s, unb64};
use crate::{Error, Prompter, SecondFactorAnswer, SecondFactorPrompt, TrustedNumber, srp};

/// Why one sign-in attempt failed, and so what to try next.
#[derive(Debug)]
pub(crate) enum LoginError {
    /// -20101 / -20970 / -22406, with Apple's own words. -22406 can also mean
    /// Apple is throttling, or did not believe the anisette identity.
    WrongPassword(String),
    /// Apple refused this anisette identity (-80045/-80046/-23782/-22410):
    /// try another server or claim.
    IdentityRefused { code: i64, message: String },
    /// Apple's front end answered HTTP 503: it refuses the client claimed.
    ServiceRefused(String),
    /// Apple asked for a text-message code and refused to send one (a bare
    /// 403, or its own words): another client may get one.
    NoCode(String),
    /// Retrying cannot help now (429, locked account).
    Stop(Error),
    Cancelled,
    Other(Error),
}

impl From<LoginError> for Error {
    fn from(e: LoginError) -> Error {
        match e {
            LoginError::WrongPassword(why) => {
                tracing::info!("apple: credentials refused: {why}");
                Error::WrongPassword
            }
            LoginError::IdentityRefused { code, message } => Error::Apple { code, message },
            LoginError::ServiceRefused(why) => Error::Apple {
                code: crate::codes::SERVICE_REFUSED,
                message: format!("Apple's sign-in server refused every client we can claim to be ({why}). Try again later"),
            },
            LoginError::NoCode(why) => Error::Apple {
                code: crate::codes::NO_CODE,
                message: format!(
                    "Apple asked for a verification code but would not send one ({why}). If this Apple ID has no trusted \
                     phone number or Apple device, add one at account.apple.com (Sign-In and Security), or sign in with it \
                     once on an iPhone, iPad or Mac; else wait a while and try again"
                ),
            },
            LoginError::Stop(e) | LoginError::Other(e) => e,
            LoginError::Cancelled => Error::TwoFactorCancelled,
        }
    }
}

fn other(e: impl Into<Error>) -> LoginError {
    LoginError::Other(e.into())
}

/// A non-2xx answer from GrandSlam without a Status plist, or another failure.
#[derive(Debug)]
pub(crate) enum PostError {
    Status(u16, String),
    Other(Error),
}

impl From<PostError> for Error {
    fn from(e: PostError) -> Error {
        match e {
            PostError::Status(status, text) => Error::Protocol(format!("HTTP {status} from Apple: {text}")),
            PostError::Other(e) => e,
        }
    }
}

/// HTTP failures from gsa.apple.com: a 503 is Apple refusing the request
/// before it reads the anisette data, and a 429 left after the retries is
/// throttling, so no other server would do better.
fn gsa_failure(e: PostError) -> LoginError {
    match e {
        PostError::Status(503, _) => LoginError::ServiceRefused("HTTP 503".into()),
        PostError::Status(429, _) => LoginError::Stop(Error::Apple {
            code: crate::codes::RATE_LIMITED,
            message: "Apple is limiting sign-ins for this account or network. Wait a while: every attempt can extend the wait".into(),
        }),
        e => LoginError::Other(e.into()),
    }
}

/// GrandSlam as one client claim sees it: its headers and URL bag.
pub(crate) struct GrandSlam<'h> {
    pub http: &'h Client,
    pub info: ClientInfo,
    bag: RefCell<Option<Dictionary>>,
}

impl<'h> GrandSlam<'h> {
    /// The URL bag is fetched when first needed.
    pub fn new(http: &'h Client, info: ClientInfo) -> GrandSlam<'h> {
        GrandSlam { http, info, bag: RefCell::new(None) }
    }

    /// With the URL bag fetched now (as the claim that signs in).
    pub async fn connect(http: &'h Client, info: ClientInfo) -> Result<GrandSlam<'h>, Error> {
        let gs = GrandSlam::new(http, info);
        gs.url("gsService").await?;
        Ok(gs)
    }

    pub fn base_headers(&self, json: bool) -> Vec<(String, String)> {
        let kind = if json { JSON_TYPE } else { PLIST_TYPE };
        vec![
            ("Content-Type".into(), kind.into()),
            ("Accept".into(), kind.into()),
            ("X-Mme-Client-Info".into(), self.info.client_info.clone()),
            ("User-Agent".into(), self.info.user_agent.clone()),
            ("X-Xcode-Version".into(), quirks::XCODE_VERSION.into()),
            ("X-Apple-App-Info".into(), quirks::XCODE_APP.into()),
        ]
    }

    pub async fn url(&self, key: &str) -> Result<String, Error> {
        if self.bag.borrow().is_none() {
            let r = self
                .http
                .send(Request::get(quirks::URL_BAG).headers(self.base_headers(false)))
                .await
                .map_err(|e| Error::Protocol(format!("gsa.apple.com: {e}")))?;
            if !r.is_success() {
                return Err(Error::Protocol(format!("gsa.apple.com: HTTP {} for the URL bag", r.status)));
            }
            let bag: Dictionary = plist::from_bytes(&r.body).map_err(|e| Error::Protocol(format!("URL bag: {e}")))?;
            let urls = bag.get("urls").and_then(Value::as_dictionary).cloned().ok_or_else(|| Error::Protocol("URL bag without urls".into()))?;
            *self.bag.borrow_mut() = Some(urls);
        }
        let bag = self.bag.borrow();
        let value = bag.as_ref().and_then(|b| b.get(key)).and_then(Value::as_string);
        let value = value.ok_or_else(|| Error::Protocol(format!("Apple's URL bag has no {key}")))?;
        Ok(if key == "gsService" { quirks::gs_service(value) } else { value.to_string() })
    }

    /// POSTs a plist; the answer's `Response` dictionary (or the whole one).
    pub async fn plist_post(&self, url: &str, body: &Dictionary, extra: &[(String, String)]) -> Result<Dictionary, PostError> {
        let req = Request::post(url, plist_xml(body)).headers(self.base_headers(false)).headers(extra.iter().cloned());
        // A 429 is often momentary (iloader 2.3.4): ask again after 2 s and 5 s.
        let mut delays = [2u64, 5].into_iter();
        let resp = loop {
            let resp = self.http.send(req.clone()).await.map_err(|e| PostError::Other(e.into()))?;
            match delays.next() {
                Some(d) if resp.status == 429 => {
                    tracing::info!("gsa: 429 from Apple; asking again in {d} s");
                    siw_http::sleep(Duration::from_secs(d)).await;
                }
                _ => break resp,
            }
        };
        let snippet = |r: &Response| r.text().chars().take(200).collect::<String>();
        if !resp.is_success() {
            // GrandSlam explains some refusals (401) in a plist with a Status.
            if let Some(r) = plist::from_bytes::<Dictionary>(&resp.body)
                .ok()
                .and_then(|d| d.get("Response").and_then(Value::as_dictionary).cloned())
                .filter(|r| r.contains_key("Status"))
            {
                tracing::info!("gsa: HTTP {} with a Status", resp.status);
                return Ok(r);
            }
            return Err(PostError::Status(resp.status, snippet(&resp)));
        }
        let d: Dictionary = plist::from_bytes(&resp.body)
            .map_err(|_| PostError::Other(Error::Protocol(format!("Apple answered with something that is not a plist: {}", snippet(&resp)))))?;
        Ok(d.get("Response").and_then(Value::as_dictionary).cloned().unwrap_or(d))
    }
}

/// GrandSlam plus the anisette identity requests are made with.
pub(crate) struct Conn<'h> {
    pub gs: GrandSlam<'h>,
    pub anisette: Anisette,
}

impl Conn<'_> {
    pub async fn headers(&mut self) -> Result<Headers, Error> {
        self.anisette.headers(&self.gs, None).await
    }

    async fn resync(&mut self, sim: &str) -> Result<Headers, Error> {
        self.anisette.headers(&self.gs, Some(sim)).await
    }

    async fn send(&self, req: Request) -> Result<Response, LoginError> {
        self.gs.http.send(req).await.map_err(other)
    }
}

/// A Status (`ec`, `em`) whether nested under "Status" or at the top.
fn status_of(response: &Dictionary) -> &Dictionary {
    response.get("Status").and_then(Value::as_dictionary).unwrap_or(response)
}

pub(crate) fn check(response: &Dictionary) -> Result<(), LoginError> {
    let status = status_of(response);
    let code = status.get("ec").and_then(Value::as_signed_integer).unwrap_or(0);
    if code == 0 {
        return Ok(());
    }
    let message = s(status, "em");
    let what = format!("{code} {message}");
    tracing::info!("gsa: Apple answered {what}");
    Err(match code {
        -20101 | -20970 | -22406 => LoginError::WrongPassword(what),
        // -22410: an identity provisioned under another client info (iloader #1304).
        -80045 | -80046 | -23782 | -22410 => LoginError::IdentityRefused { code, message },
        -20209 => LoginError::Stop(Error::Apple {
            code,
            message: format!("Apple locked this Apple Account for security reasons ({message}); unlock it at iforgot.apple.com"),
        }),
        _ => LoginError::Other(Error::Apple { code, message }),
    })
}

/// The resync data (base64) of a response whose Status asks for an anisette
/// resync (hsc 434).
fn resync_sim(response: &Dictionary) -> Option<String> {
    let status = response.get("Status")?.as_dictionary()?;
    if status.get("hsc").and_then(Value::as_signed_integer) != Some(434) {
        return None;
    }
    match status.get("X-Apple-I-MD-DATA")? {
        Value::String(s) => Some(s.clone()),
        Value::Data(d) => Some(b64(d)),
        _ => None,
    }
}

pub(crate) fn request_body(request: Dictionary) -> Dictionary {
    let header = dict(vec![("Version", Value::String("1.0.1".into()))]);
    dict(vec![("Header", Value::Dictionary(header)), ("Request", Value::Dictionary(request))])
}

pub(crate) fn init_request(a_pub: &[u8], cpd: Dictionary, email: &str) -> Dictionary {
    request_body(dict(vec![
        ("A2k", Value::Data(a_pub.to_vec())),
        ("cpd", Value::Dictionary(cpd)),
        ("o", Value::String("init".into())),
        ("ps", Value::Array(vec![Value::String("s2k".into()), Value::String("s2k_fo".into())])),
        ("u", Value::String(email.into())),
    ]))
}

/// The SRP password key: PBKDF2 over SHA-256(password), hex for s2k_fo.
pub(crate) fn password_key(password: &str, protocol: &str, salt: &[u8], iterations: u32) -> [u8; 32] {
    let digest = Sha256::digest(password.as_bytes());
    let input: Vec<u8> = if protocol == "s2k_fo" { hex(&digest).into_bytes() } else { digest.to_vec() };
    let mut derived = [0u8; 32];
    pbkdf2_sha256(&input, salt, iterations, &mut derived);
    derived
}

/// The session data (spd), AES-256-CBC with a key and IV from HMACs of the
/// SRP premaster secret. isideload keys it on S, pysrp-based clients on
/// H(S); whichever opens it is taken (as BariStore's Python sign-in did).
pub(crate) fn open_spd(premaster: &[u8], sealed: &[u8]) -> Option<Dictionary> {
    let hashed = Sha256::digest(premaster).to_vec();
    [premaster, hashed.as_slice()].into_iter().find_map(|base| {
        let key = hmac_sha256(base, &[b"extra data key:"]);
        let iv = hmac_sha256(base, &[b"extra data iv:"]);
        let raw = cbc::Decryptor::<aes::Aes256>::new_from_slices(&key, &iv[..16]).ok()?.decrypt_padded_vec_mut::<Pkcs7>(sealed).ok()?;
        bare_plist(&raw)
    })
}

/// The app token's sealed form: "XYZ", a 16-byte IV, AES-256-GCM (16-byte
/// nonce) ciphertext and tag, "XYZ" as associated data; key = sk.
pub(crate) fn open_app_token(sk: &[u8], sealed: &[u8]) -> Result<Dictionary, Error> {
    if sealed.len() < 35 || &sealed[..3] != b"XYZ" {
        return Err(Error::Protocol("unknown app token format".into()));
    }
    type Gcm16 = aes_gcm::AesGcm<aes::Aes256, U16>;
    let cipher = Gcm16::new_from_slice(sk).map_err(|_| Error::Protocol("bad session key".into()))?;
    let opened = cipher
        .decrypt(GenericArray::from_slice(&sealed[3..19]), Payload { msg: &sealed[19..], aad: &sealed[..3] })
        .map_err(|_| Error::Protocol("cannot decrypt the app token".into()))?;
    bare_plist(&opened).ok_or_else(|| Error::Protocol("the app token is not a plist".into()))
}

enum Stage {
    LoggedIn(Dictionary),
    /// Trusted-device code; `sent` when Apple already pushed one (hsc 409
    /// without `au`), so none is requested again.
    TrustedDevice { spd: Dictionary, sent: bool },
    Sms(Dictionary),
}

async fn srp_login(conn: &mut Conn<'_>, email: &str, password: &str) -> Result<Stage, LoginError> {
    let url = conn.gs.url("gsService").await.map_err(other)?;
    let mut headers = conn.headers().await.map_err(other)?;
    let group = srp::Group::rfc5054_2048();
    let client = srp::Client::new(&group);

    let mut r1 = conn.gs.plist_post(&url, &init_request(&client.public(), headers.cpd(), email), &[]).await.map_err(gsa_failure)?;
    // Windows-library servers get hsc 434 (-22421) on a machine's first
    // sign-in, with resync data for ADI; once applied, the same request works.
    if let Some(sim) = resync_sim(&r1) {
        tracing::info!("gsa: Apple asked for an anisette resync (hsc 434)");
        headers = conn.resync(&sim).await.map_err(other)?;
        r1 = conn.gs.plist_post(&url, &init_request(&client.public(), headers.cpd(), email), &[]).await.map_err(gsa_failure)?;
    }
    check(&r1)?;
    let data = |d: &Dictionary, k: &str| {
        d.get(k).and_then(Value::as_data).map(<[u8]>::to_vec).ok_or_else(|| other(Error::Protocol(format!("Apple's answer lacks {k}"))))
    };
    let salt = data(&r1, "s")?;
    let b_pub = data(&r1, "B")?;
    let iterations = r1.get("i").and_then(Value::as_signed_integer).ok_or_else(|| other(Error::Protocol("no iteration count".into())))?;
    let c = r1.get("c").and_then(Value::as_string).ok_or_else(|| other(Error::Protocol("no c".into())))?.to_string();
    let protocol = r1.get("sp").and_then(Value::as_string).unwrap_or("s2k").to_string();
    if protocol != "s2k" && protocol != "s2k_fo" {
        return Err(other(Error::Protocol(format!("Apple asked for an unsupported protocol: {protocol}"))));
    }
    if !(1..=10_000_000).contains(&iterations) {
        return Err(other(Error::Protocol(format!("odd iteration count {iterations}"))));
    }
    let derived = password_key(password, &protocol, &salt, iterations as u32);
    let x = srp::x_without_user(&group, &salt, &derived);
    let session = client.process(email.as_bytes(), &salt, &b_pub, &x).map_err(|e| other(Error::Protocol(e)))?;

    let complete = request_body(dict(vec![
        ("M1", Value::Data(session.proof.clone())),
        ("c", Value::String(c)),
        ("cpd", Value::Dictionary(headers.cpd())),
        ("o", Value::String("complete".into())),
        ("u", Value::String(email.into())),
    ]));
    let r2 = conn.gs.plist_post(&url, &complete, &[]).await.map_err(gsa_failure)?;
    check(&r2)?;
    if !session.verify_server(&data(&r2, "M2")?) {
        return Err(other(Error::Protocol("Apple's server proof did not verify".into())));
    }
    let spd = open_spd(&session.premaster, &data(&r2, "spd")?).ok_or_else(|| other(Error::Protocol("cannot decrypt Apple's session data".into())))?;
    let status = r2.get("Status").and_then(Value::as_dictionary).cloned().unwrap_or_default();
    match status.get("au").and_then(Value::as_string) {
        Some("trustedDeviceSecondaryAuth") => {
            tracing::info!("gsa: Apple asks for a code from the trusted devices");
            return Ok(Stage::TrustedDevice { spd, sent: false });
        }
        Some("secondaryAuth") => {
            tracing::info!("gsa: Apple asks for a code by phone");
            return Ok(Stage::Sms(spd));
        }
        // No second factor set up on the account: nothing more to do;
        // `au=repair` wins over `hsc==409` (SideStore/isideload), even when
        // Apple sends no `noTrustedDevices` and lists no trusted number.
        Some("repair") => {
            tracing::info!("gsa: no second factor on this Apple ID (repair)");
            return Ok(Stage::LoggedIn(spd));
        }
        None => {}
        Some(step) => tracing::info!("gsa: unknown extra step {step}; continuing"),
    }
    if status.get("hsc").and_then(Value::as_signed_integer) == Some(409) {
        tracing::info!("gsa: Apple sent a code to the trusted devices (hsc 409)");
        return Ok(Stage::TrustedDevice { spd, sent: true });
    }
    Ok(Stage::LoggedIn(spd))
}

async fn second_factor_headers(conn: &mut Conn<'_>, spd: &Dictionary, json: bool) -> Result<Vec<(String, String)>, LoginError> {
    let a = conn.headers().await.map_err(other)?;
    let mut h = conn.gs.base_headers(json);
    h.extend(a.pairs().into_iter().map(|(k, v)| (k.to_string(), v)));
    h.push(("X-Apple-Identity-Token".into(), b64(format!("{}:{}", s(spd, "adsid"), s(spd, "GsIdmsToken")).as_bytes())));
    h.push(("X-Apple-I-MD-RINFO".into(), a.routing_info));
    Ok(h)
}

/// Where a second-factor code goes: the trusted devices, or a trusted
/// number, texted or called.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Way {
    Devices,
    Phone { id: u64, call: bool },
}

/// The account's ways to get a code, from GET /auth: its trusted numbers,
/// and whether Apple says it has no trusted devices.
#[derive(Debug, Default, PartialEq)]
struct Ways {
    numbers: Vec<TrustedNumber>,
    no_devices: bool,
}

fn ways_of(reply: &serde_json::Value) -> Ways {
    let numbers = reply
        .get("trustedPhoneNumbers")
        .and_then(|n| n.as_array())
        .map(|list| {
            list.iter()
                .filter_map(|n| {
                    Some(TrustedNumber {
                        id: n.get("id")?.as_u64()?,
                        display: n.get("numberWithDialCode").and_then(|v| v.as_str()).unwrap_or("your trusted number").to_string(),
                        calls_only: n.get("pushMode").and_then(|m| m.as_str()) == Some("voice"),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Ways { numbers, no_devices: reply.get("noTrustedDevices").and_then(|v| v.as_bool()).unwrap_or(false) }
}

fn json_of(r: &Response) -> serde_json::Value {
    serde_json::from_slice(&r.body).unwrap_or_default()
}

async fn account_ways(conn: &mut Conn<'_>, spd: &Dictionary) -> Result<Ways, LoginError> {
    let h = second_factor_headers(conn, spd, true).await?;
    let resp = conn.send(Request::get(quirks::AUTH).headers(h)).await?;
    let reply = json_of(&resp);
    let ways = ways_of(&reply);
    tracing::info!(
        "gsa: the account's ways ({}): {} trusted number(s), trusted devices {}, type {}",
        resp.status,
        ways.numbers.len(),
        if ways.no_devices { "none" } else { "maybe" },
        reply.get("authenticationType").and_then(|v| v.as_str()).unwrap_or("?")
    );
    Ok(ways)
}

/// Apple's first `serviceErrors` entry of a JSON answer: its code and words.
fn service_error(reply: &serde_json::Value) -> Option<(String, String)> {
    let e = reply.get("serviceErrors")?.as_array()?.first()?;
    let text = |k: &str| e.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
    let words: Vec<String> = [text("title"), text("message")].into_iter().filter(|t| !t.is_empty()).collect();
    Some((text("code"), words.join(": ")))
}

/// Asks Apple to send a code `way`: None when one is on its way (or the
/// last one still holds), else why Apple would not. The devices' request may
/// be turned away (a bare 403) with a code pushed all the same. A number:
/// PUT /auth/verify/phone, "sms" or "voice" (a call reads the code out); a
/// 412 names the number Apple has when ours is not it (its id is not always
/// 1, xtool #424); -22979/-22981 (codes sent recently) leave the last one
/// valid; a bare 403 (Apple refusing the old Mac's client since October
/// 2026) or e.g. -28248 is a refusal.
async fn send_code(conn: &mut Conn<'_>, spd: &Dictionary, way: &mut Way) -> Result<Option<String>, LoginError> {
    let Way::Phone { mut id, call } = *way else {
        let url = conn.gs.url("trustedDeviceSecondaryAuth").await.map_err(other)?;
        let h = second_factor_headers(conn, spd, false).await?;
        let status = conn.send(Request::get(url).headers(h)).await?.status;
        tracing::info!("gsa: code to the trusted devices requested ({status})");
        return Ok(None);
    };
    let mode = if call { "voice" } else { "sms" };
    for retried in [false, true] {
        let body = serde_json::json!({"phoneNumber": {"id": id}, "mode": mode});
        let h = second_factor_headers(conn, spd, true).await?;
        let resp = conn.send(Request::new("PUT", quirks::AUTH_PHONE).headers(h).body(body.to_string())).await?;
        let reply = json_of(&resp);
        let error = service_error(&reply);
        tracing::info!(
            "gsa: code by {mode} to number {id} requested ({}){}",
            resp.status,
            error.as_ref().map(|(code, words)| format!(": {code} {words}")).unwrap_or_default()
        );
        *way = Way::Phone { id, call };
        if resp.is_success() {
            return Ok(None);
        }
        if resp.status == 412 {
            match ways_of(&reply).numbers.first().map(|n| n.id) {
                Some(theirs) if theirs != id && !retried => {
                    id = theirs;
                    continue;
                }
                _ => return Ok(None),
            }
        }
        return Ok(match error {
            Some((code, _)) if code == "-22979" || code == "-22981" => None,
            Some((code, words)) => Some(format!("{code} {words}")),
            None => Some(format!("HTTP {}", resp.status)),
        });
    }
    Ok(None)
}

/// Whether Apple takes `code` for `way` (Ok(false): a wrong code, -21669).
async fn check_code(conn: &mut Conn<'_>, spd: &Dictionary, way: Way, code: &str) -> Result<bool, LoginError> {
    let Way::Phone { id, call } = way else {
        let url = conn.gs.url("validateCode").await.map_err(other)?;
        let h = second_factor_headers(conn, spd, false).await?;
        let resp = conn.send(Request::get(url).headers(h).header("security-code", code)).await?;
        let reply: Dictionary = plist::from_bytes(&resp.body).unwrap_or_default();
        let reply = reply.get("Response").and_then(Value::as_dictionary).cloned().unwrap_or(reply);
        return match check(&reply) {
            Ok(()) if resp.is_success() || reply.contains_key("ec") || reply.contains_key("Status") => Ok(true),
            Ok(()) => Err(other(Error::Protocol(format!("HTTP {} checking the code", resp.status)))),
            Err(LoginError::Other(Error::Apple { code: -21669, .. })) => Ok(false),
            Err(e) => Err(e),
        };
    };
    let mode = if call { "voice" } else { "sms" };
    let body = serde_json::json!({"securityCode": {"code": code}, "phoneNumber": {"id": id}, "mode": mode});
    let h = second_factor_headers(conn, spd, true).await?;
    let resp = conn.send(Request::post(quirks::AUTH_PHONE_CODE, body.to_string()).headers(h)).await?;
    if resp.is_success() {
        return Ok(true);
    }
    match service_error(&json_of(&resp)) {
        Some((code, words)) if code != "-21669" => Err(LoginError::Other(Error::Apple {
            code: code.parse().unwrap_or(0),
            message: format!("Apple refused the code: {words}"),
        })),
        _ => Ok(false),
    }
}

/// Something to tell the user with the next prompt.
#[derive(Debug, Clone, PartialEq)]
enum Hint {
    WrongCode,
    NotSent(String),
}

/// What the user is asked for `way`: the code, or another way.
fn prompt(way: Way, ways: &Ways, hint: Option<Hint>) -> SecondFactorPrompt {
    let number = |id: u64| {
        ways.numbers
            .iter()
            .find(|n| n.id == id)
            .cloned()
            .unwrap_or_else(|| TrustedNumber { id, display: "your trusted number".into(), calls_only: false })
    };
    match hint {
        Some(Hint::WrongCode) => SecondFactorPrompt::WrongCode,
        Some(Hint::NotSent(why)) => SecondFactorPrompt::NotSent {
            message: format!("Apple did not send the code that way ({why}). Choose another."),
            numbers: ways.numbers.clone(),
            devices: !ways.no_devices,
        },
        None => match way {
            Way::Devices => SecondFactorPrompt::TrustedDevice { numbers: ways.numbers.clone() },
            Way::Phone { id, call: false } => SecondFactorPrompt::Sms { number: number(id) },
            Way::Phone { id, call: true } => SecondFactorPrompt::Voice { number: number(id) },
        },
    }
}

/// The second factor: a code from the trusted devices or a trusted number,
/// with the other ways on offer, as SideStore and siboot offer them: each
/// number texted or called, the devices, the same again. Apple refusing to
/// send the code the way it asked for, or an account with nowhere to send
/// one (no trusted number or device: an Apple ID made without a phone), is
/// NoCode at once, so the other client is tried: Apple may not ask that one
/// for a code.
async fn second_factor(conn: &mut Conn<'_>, spd: &Dictionary, by_phone: bool, sent: bool, prompter: &dyn Prompter) -> Result<(), LoginError> {
    let ways = account_ways(conn, spd).await?;
    if ways.numbers.is_empty() && ways.no_devices {
        return Err(LoginError::NoCode("this Apple ID has no trusted phone number or Apple device".into()));
    }
    // `secondaryAuth` names no number: the first that takes texts (Apple's id 1 when /auth lists none).
    let mut way = if by_phone {
        ways.numbers
            .iter()
            .find(|n| !n.calls_only)
            .or(ways.numbers.first())
            .map_or(Way::Phone { id: 1, call: false }, |n| Way::Phone { id: n.id, call: n.calls_only })
    } else {
        Way::Devices
    };
    let (mut send, mut chosen, mut hint) = (!sent, false, None);
    for _ in 0..12 {
        if send {
            if let Some(why) = send_code(conn, spd, &mut way).await? {
                if !chosen {
                    return Err(LoginError::NoCode(why));
                }
                hint = Some(Hint::NotSent(why));
            }
            send = false;
        }
        match prompter.second_factor(prompt(way, &ways, hint.take())).await {
            SecondFactorAnswer::Cancel => return Err(LoginError::Cancelled),
            SecondFactorAnswer::UseSms { number_id } => (way, send, chosen) = (Way::Phone { id: number_id, call: false }, true, true),
            SecondFactorAnswer::UseVoice { number_id } => (way, send, chosen) = (Way::Phone { id: number_id, call: true }, true, true),
            SecondFactorAnswer::UseDevices => (way, send, chosen) = (Way::Devices, true, true),
            SecondFactorAnswer::Resend => (send, chosen) = (true, true),
            SecondFactorAnswer::Code { code } => {
                let code: String = code.chars().filter(char::is_ascii_digit).collect();
                if code.len() == 6 && check_code(conn, spd, way, &code).await? {
                    return Ok(());
                }
                hint = Some(Hint::WrongCode);
            }
        }
    }
    Err(other(Error::Protocol("too many tries for the verification code".into())))
}

/// Fetches the Xcode app token (`com.apple.gs.xcode.auth`) into `session`.
pub(crate) async fn app_token(conn: &mut Conn<'_>, session: &mut Session) -> Result<(), LoginError> {
    let app = quirks::XCODE_APP;
    let sk = unb64(&session.sk).unwrap_or_default();
    let c = unb64(&session.c).unwrap_or_default();
    if sk.is_empty() {
        return Err(LoginError::Stop(Error::NotSignedIn));
    }
    let headers = conn.headers().await.map_err(other)?;
    let checksum = hmac_sha256(&sk, &[b"apptokens", session.adsid.as_bytes(), app.as_bytes()]);
    let request = dict(vec![
        ("app", Value::Array(vec![Value::String(app.into())])),
        ("c", Value::Data(c)),
        ("checksum", Value::Data(checksum)),
        ("cpd", Value::Dictionary(headers.cpd())),
        ("o", Value::String("apptokens".into())),
        ("u", Value::String(session.adsid.clone())),
        ("t", Value::String(session.idms_token.clone())),
    ]);
    let url = conn.gs.url("gsService").await.map_err(other)?;
    let reply = conn.gs.plist_post(&url, &request_body(request), &[]).await.map_err(gsa_failure)?;
    check(&reply)?;
    let sealed = reply.get("et").and_then(Value::as_data).ok_or_else(|| other(Error::Protocol("no encrypted token".into())))?;
    let token = open_app_token(&sk, sealed).map_err(other)?;
    if token.get("status-code").and_then(Value::as_signed_integer) != Some(200) {
        return Err(other(Error::Protocol(format!(
            "app token refused (status {})",
            token.get("status-code").and_then(Value::as_signed_integer).unwrap_or(0)
        ))));
    }
    let entry = token
        .get("t")
        .and_then(Value::as_dictionary)
        .and_then(|t| t.get(app))
        .and_then(Value::as_dictionary)
        .ok_or_else(|| other(Error::Protocol("no xcode token".into())))?;
    session.xcode_token = s(entry, "token");
    session.xcode_expiry_ms = entry.get("expiry").and_then(Value::as_unsigned_integer).unwrap_or(0);
    Ok(())
}

/// Full sign-in through one anisette identity.
async fn login_on(conn: &mut Conn<'_>, email: &str, password: &str, prompter: &dyn Prompter) -> Result<Session, LoginError> {
    let mut stage = srp_login(conn, email, password).await?;
    for _ in 0..2 {
        match stage {
            Stage::LoggedIn(_) => break,
            Stage::TrustedDevice { ref spd, sent } => second_factor(conn, spd, false, sent, prompter).await?,
            Stage::Sms(ref spd) => second_factor(conn, spd, true, false, prompter).await?,
        }
        stage = srp_login(conn, email, password).await?;
    }
    let Stage::LoggedIn(spd) = stage else {
        return Err(other(Error::Protocol("Apple kept asking for a second factor".into())));
    };
    let data = |k: &str| spd.get(k).and_then(Value::as_data).map(b64).unwrap_or_default();
    let dsid = match spd.get("DsPrsId") {
        Some(Value::Integer(i)) => i.to_string(),
        Some(Value::String(v)) => v.clone(),
        _ => s(&spd, "adsid"),
    };
    let mut session = Session {
        email: email.to_string(),
        adsid: s(&spd, "adsid"),
        dsid,
        idms_token: s(&spd, "GsIdmsToken"),
        sk: data("sk"),
        c: data("c"),
        first_name: s(&spd, "fn"),
        last_name: s(&spd, "ln"),
        xcode_token: String::new(),
        xcode_expiry_ms: 0,
    };
    app_token(conn, &mut session).await?;
    Ok(session)
}

/// The servers to try: the one chosen in Settings alone; else (empty
/// setting) the server that signed in last, then BariStore's list.
fn candidate_servers(setting: &str, saved: Option<&Route>) -> Vec<String> {
    let chosen = setting.trim().trim_end_matches('/');
    if !chosen.is_empty() {
        return vec![chosen.to_string()];
    }
    let mut list: Vec<String> = saved.map(|r| r.server.clone()).into_iter().collect();
    for s in ANISETTE_SERVERS {
        if !list.iter().any(|l| l == s) {
            list.push(s.to_string());
        }
    }
    list
}

/// Signs in through every server and claim in turn until one works.
///
/// * HTTP 503 from Apple, or -80045/-80046/-23782/-22410: Apple refused that
///   client or identity before looking at the password; the next claim or
///   server is tried. A claim refused with 503 on two servers is skipped
///   after that (SideInstaller's AppleRefusals).
/// * No text message (NoCode): the other claim is tried; that claim is not
///   tried again on other servers (Apple decides it by the client).
/// * -20101/-20970/-22406 (credentials) stop at once: more attempts with
///   the same password risk a lock.
/// * 429 and a locked account stop at once.
///
/// Anisette identities are kept in `stored` as soon as they are
/// provisioned (a refused one is dropped).
pub(crate) async fn login(
    http: &Client,
    stored: &mut Stored,
    email: &str,
    password: &str,
    server_setting: &str,
    prompter: &dyn Prompter,
) -> Result<(Route, Session), Error> {
    let email = email.trim().to_lowercase();
    if email.is_empty() || password.is_empty() {
        return Err(Error::WrongPassword);
    }
    let mut last = LoginError::Other(Error::Anisette("no anisette server answered".into()));
    let (mut refused, mut no_code): (Vec<Claim>, Vec<Claim>) = (Vec::new(), Vec::new());
    let mut attempts = 0;
    let saved = stored.route.clone();
    for server in candidate_servers(server_setting, saved.as_ref()) {
        if !server.starts_with("https://") && !server.starts_with("http://") {
            last = LoginError::Other(Error::Anisette(format!("not an anisette server address: {server}")));
            continue;
        }
        let advertised = match Anisette::advertised(http, &server).await {
            Ok(a) => a,
            Err(e) => {
                tracing::warn!("gsa: {e}");
                last = LoginError::Other(e);
                continue;
            }
        };
        let mut claims = Claim::ALL.to_vec();
        if let Some(c) = saved.as_ref().filter(|r| r.server == server).and_then(|r| Claim::from_name(&r.claim)) {
            claims.retain(|x| *x != c);
            claims.insert(0, c);
        }
        for claim in claims {
            if refused.iter().filter(|c| **c == claim).count() >= 2 || no_code.contains(&claim) {
                continue;
            }
            let Some(anisette) = Anisette::new(&server, &advertised, claim, stored) else {
                continue;
            };
            let gs = match GrandSlam::connect(http, anisette.info.clone()).await {
                Ok(gs) => gs,
                Err(e) => {
                    tracing::warn!("gsa: {e}");
                    last = LoginError::Other(e);
                    continue;
                }
            };
            attempts += 1;
            let host = server.trim_start_matches("https://");
            tracing::info!("gsa: attempt {attempts}: {host} as {} ({})", claim.name(), gs.info.client_info);
            let mut conn = Conn { gs, anisette };
            let result = login_on(&mut conn, &email, password, prompter).await;
            if let Err(LoginError::IdentityRefused { .. }) = result {
                stored.forget_identity(&server, &conn.anisette.info.client_info);
            } else if let Some(identity) = conn.anisette.identity() {
                stored.put_identity(identity);
            }
            match result {
                Ok(session) => {
                    let route = Route {
                        server: server.clone(),
                        claim: claim.name().into(),
                        client_info: conn.gs.info.client_info.clone(),
                        user_agent: conn.gs.info.user_agent.clone(),
                    };
                    return Ok((route, session));
                }
                Err(LoginError::ServiceRefused(why)) => {
                    tracing::warn!("gsa: {host} as {}: {why}", claim.name());
                    refused.push(claim);
                    last = LoginError::ServiceRefused(why);
                }
                Err(LoginError::NoCode(why)) => {
                    tracing::warn!("gsa: {host} as {}: Apple sent no code ({why})", claim.name());
                    no_code.push(claim);
                    last = LoginError::NoCode(why);
                }
                Err(LoginError::IdentityRefused { code, message }) => {
                    tracing::warn!("gsa: {host} as {}: identity refused ({code} {message})", claim.name());
                    last = LoginError::IdentityRefused { code, message };
                }
                Err(e @ (LoginError::WrongPassword(_) | LoginError::Stop(_) | LoginError::Cancelled)) => return Err(e.into()),
                Err(LoginError::Other(e)) => {
                    tracing::warn!("gsa: {host} as {}: {e}", claim.name());
                    last = LoginError::Other(e);
                }
            }
        }
    }
    Err(last.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unhex(s: &str) -> Vec<u8> {
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
    }

    /// The account's ways and Apple's own words, from the JSON answers of
    /// /auth and /auth/verify/phone (bodies as xtool #424 and iloader #814
    /// show them); the prompts built from them.
    #[test]
    fn second_factor_ways() {
        let listed = serde_json::json!({"trustedPhoneNumbers": [
            {"id": 3, "pushMode": "voice", "numberWithDialCode": "+90 (•••) •••-••12"},
            {"id": 2, "pushMode": "sms", "nonFTEU": true}], "authenticationType": "hsa2"});
        let ways = ways_of(&listed);
        assert_eq!(
            ways.numbers,
            vec![
                TrustedNumber { id: 3, display: "+90 (•••) •••-••12".into(), calls_only: true },
                TrustedNumber { id: 2, display: "your trusted number".into(), calls_only: false }
            ]
        );
        assert!(!ways.no_devices);
        assert_eq!(ways_of(&serde_json::json!({"noTrustedDevices": true})), Ways { numbers: vec![], no_devices: true });
        assert!(matches!(prompt(Way::Phone { id: 2, call: false }, &ways, None), SecondFactorPrompt::Sms { number } if number.id == 2));
        assert!(matches!(prompt(Way::Phone { id: 3, call: true }, &ways, None), SecondFactorPrompt::Voice { number } if number.calls_only));
        assert!(matches!(prompt(Way::Devices, &ways, None), SecondFactorPrompt::TrustedDevice { numbers } if numbers.len() == 2));
        assert!(matches!(prompt(Way::Devices, &ways, Some(Hint::WrongCode)), SecondFactorPrompt::WrongCode));
        assert!(matches!(prompt(Way::Phone { id: 9, call: false }, &ways, None),
            SecondFactorPrompt::Sms { number } if number.display == "your trusted number"));
        let refused = serde_json::json!({"serviceErrors": [{"code": "-28248", "title": "Verification Failed",
            "message": "Verification codes can't be sent to this phone number at this time."}]});
        assert_eq!(
            service_error(&refused),
            Some(("-28248".into(), "Verification Failed: Verification codes can't be sent to this phone number at this time.".into()))
        );
        assert_eq!(service_error(&serde_json::Value::Null), None);
        let SecondFactorPrompt::NotSent { message, devices, .. } = prompt(Way::Devices, &ways, Some(Hint::NotSent("-28248 x".into()))) else {
            panic!()
        };
        assert!(message.contains("-28248") && devices);
    }

    #[test]
    fn apple_status_codes() {
        let status = |ec: i64, extra: Vec<(&str, Value)>| {
            let mut s = dict(vec![("ec", Value::Integer(ec.into())), ("em", Value::String("words".into()))]);
            for (k, v) in extra {
                s.insert(k.into(), v);
            }
            dict(vec![("Status", Value::Dictionary(s))])
        };
        assert!(check(&status(0, vec![])).is_ok());
        assert!(matches!(check(&status(-20101, vec![])), Err(LoginError::WrongPassword(_))));
        assert!(matches!(check(&status(-22406, vec![])), Err(LoginError::WrongPassword(_))));
        assert!(matches!(check(&status(-80046, vec![])), Err(LoginError::IdentityRefused { code: -80046, .. })));
        assert!(matches!(check(&status(-22410, vec![])), Err(LoginError::IdentityRefused { .. })));
        assert!(matches!(check(&status(-20209, vec![])), Err(LoginError::Stop(Error::Apple { code: -20209, .. }))));
        assert!(matches!(check(&status(-29004, vec![])), Err(LoginError::Other(Error::Apple { code: -29004, .. }))));
        // validate answers carry ec at the top.
        let top = dict(vec![("ec", Value::Integer((-21669).into()))]);
        assert!(matches!(check(&top), Err(LoginError::Other(Error::Apple { code: -21669, .. }))));
        let sim = status(-22421, vec![("hsc", Value::Integer(434.into())), ("X-Apple-I-MD-DATA", Value::String("c2lt".into()))]);
        assert_eq!(resync_sim(&sim).as_deref(), Some("c2lt"));
        assert_eq!(resync_sim(&status(-22421, vec![("hsc", Value::Integer(409.into()))])), None);
        assert!(matches!(gsa_failure(PostError::Status(503, String::new())), LoginError::ServiceRefused(_)));
        assert!(matches!(gsa_failure(PostError::Status(429, String::new())), LoginError::Stop(Error::Apple { code: 429, .. })));
        assert!(matches!(gsa_failure(PostError::Status(500, String::new())), LoginError::Other(_)));
    }

    #[test]
    fn init_body_shape() {
        let cpd = Headers { machine_id: "M".into(), otp: "O".into(), routing_info: "17106176".into(), device_id: "d".into() }.cpd();
        let xml = String::from_utf8(plist_xml(&init_request(&[1, 2, 3], cpd, "a@b.c"))).unwrap();
        let back: Dictionary = plist::from_bytes(xml.as_bytes()).unwrap();
        let header = back.get("Header").and_then(Value::as_dictionary).unwrap();
        assert_eq!(s(header, "Version"), "1.0.1");
        let req = back.get("Request").and_then(Value::as_dictionary).unwrap();
        assert_eq!((s(req, "o").as_str(), s(req, "u").as_str()), ("init", "a@b.c"));
        assert_eq!(req.get("A2k").and_then(Value::as_data), Some(&[1u8, 2, 3][..]));
        let ps: Vec<&str> = req.get("ps").and_then(Value::as_array).unwrap().iter().filter_map(Value::as_string).collect();
        assert_eq!(ps, ["s2k", "s2k_fo"]);
        let cpd = req.get("cpd").and_then(Value::as_dictionary).unwrap();
        assert_eq!((s(cpd, "X-Apple-I-MD-M").as_str(), s(cpd, "bootstrap").as_str()), ("M", "true"));
        assert!(xml.starts_with("<?xml"));
    }

    #[test]
    fn password_keys() {
        // Python: hashlib.pbkdf2_hmac("sha256", hashlib.sha256(b"pw").digest(), bytes(range(16)), 1000).hex()
        // and the same over the hex digest (s2k_fo).
        let salt: Vec<u8> = (0u8..16).collect();
        assert_eq!(hex(&password_key("pw", "s2k", &salt, 1000)), S2K);
        assert_eq!(hex(&password_key("pw", "s2k_fo", &salt, 1000)), S2K_FO);
    }

    const S2K: &str = "22df503492b1f6c301e2b44466700aa672a73f5aedfa3b19a44aad273ddcaa5f";
    const S2K_FO: &str = "2aaffb06dc8a07d7f20508a228b0f2d772986d29f92a6d0915385a7a9b893092";

    /// spd sealed by OpenSSL (`openssl enc -aes-256-cbc`) with the key and IV
    /// derived from S and from H(S) by Python's hmac: both open.
    #[test]
    fn spd_opens_with_s_or_h_s() {
        let premaster = unhex(SPD_PREMASTER);
        let spd = open_spd(&premaster, &unhex(SPD_SEALED_S)).expect("keyed on S");
        assert_eq!((s(&spd, "adsid").as_str(), s(&spd, "GsIdmsToken").as_str()), ("000123-45-abc", "tok"));
        let spd = open_spd(&premaster, &unhex(SPD_SEALED_HS)).expect("keyed on H(S)");
        assert_eq!(s(&spd, "fn"), "Ada");
        assert!(open_spd(b"wrong", &unhex(SPD_SEALED_S)).is_none());
    }

    const SPD_PREMASTER: &str = "030a11181f262d343b424950575e656c737a81888f969da4abb2b9c0c7ced5dce3eaf1f8ff060d141b222930373e454c535a61686f767d848b9299a0a7aeb5bcc3cad1d8dfe6edf4fb020910171e252c333a41484f565d646b727980878e959ca3aab1b8bfc6cdd4dbe2e9f0f7fe050c131a21282f363d444b525960676e757c838a91989fa6adb4bbc2c9d0d7dee5ecf3fa01080f161d242b323940474e555c636a71787f868d949ba2a9b0b7bec5ccd3dae1e8eff6fd040b121920272e353c434a51585f666d747b828990979ea5acb3bac1c8cfd6dde4ebf2f900070e151c232a31383f464d545b626970777e858c939aa1a8afb6bdc4cbd2d9e0e7eef5fc";
    const SPD_SEALED_S: &str = "c44e7c9699ac1498e2357497dd963479775ab50d908c1901357539494367ee850f0e2432e74d441b98540ec6b371770db0c04f95532f056b3e098f3f5cb8093945779001620866d714effd4367935b0b22f0d4e0b8b3e9fd3c4402c09e117a0d592b86771cd4da8d7a6cd15b2bdf2d39";
    const SPD_SEALED_HS: &str = "8dea7c5b3f006a70287ad7865ef31283559441d5eb60490629dbfb2b84b6c2ed0e77ea75fbc7779e8329558702b586991a7f7f8eaa73020a5758aa6e455e5c3db987c60a85f0403006553d208972352afaf7dd5b072b7e3696b50fe0ab59e25e348adf6be2b6445e4650358e0e0da9b2a71ff4d40c4b0531054db7388f08873f";

    #[test]
    fn app_token_opens() {
        type Gcm16 = aes_gcm::AesGcm<aes::Aes256, U16>;
        let sk = [7u8; 32];
        let iv = [9u8; 16];
        let token = b"<dict><key>status-code</key><integer>200</integer><key>t</key><dict><key>com.apple.gs.xcode.auth</key>\
                      <dict><key>token</key><string>XT</string><key>expiry</key><integer>1790000000000</integer></dict></dict></dict>";
        let sealed = Gcm16::new_from_slice(&sk).unwrap().encrypt(GenericArray::from_slice(&iv), Payload { msg: token, aad: b"XYZ" }).unwrap();
        let mut blob = b"XYZ".to_vec();
        blob.extend_from_slice(&iv);
        blob.extend_from_slice(&sealed);
        let d = open_app_token(&sk, &blob).unwrap();
        assert_eq!(d.get("status-code").and_then(Value::as_signed_integer), Some(200));
        assert!(open_app_token(&[8u8; 32], &blob).is_err());
        assert!(open_app_token(&sk, b"ABC0123456789012345678901234567890123").is_err());
    }

    #[test]
    fn servers_to_try() {
        assert_eq!(candidate_servers(" https://my.ani/ ", None), vec!["https://my.ani".to_string()]);
        let saved = Route { server: "https://ani.iloader.app".into(), claim: "advertised".into(), client_info: String::new(), user_agent: String::new() };
        let list = candidate_servers("", Some(&saved));
        assert_eq!(list[0], "https://ani.iloader.app");
        assert_eq!(list.len(), ANISETTE_SERVERS.len());
    }
}
