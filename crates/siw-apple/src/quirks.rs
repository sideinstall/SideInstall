// Adapted from BariStore (MIT), src/apple/anisette.rs, src/apple/gsa.rs and
// src/apple/portal.rs (the constants)

//! What Apple's servers insist on, in one place: Apple keeps changing these
//! (docs/code-architecture.md §8 lists October–November 2026), so a change
//! should only ever need this file.

/// macOS-library anisette servers in siboot's (SideInstaller Auto's) order,
/// then the Windows-library one (BariStore's list). Servers on Apple's
/// Android ADI library are refused: Apple turns their tokens down (-80046
/// at the token request since 2026-10-22, -22410 since 2026-11-25).
pub const ANISETTE_SERVERS: &[&str] = &[
    "https://new.ani.sidestore.io",
    "https://mac-ani.jkcoxson.com",
    "https://ani.iloader.app",
    "https://ani3.stikstore.app",
    "https://ani.jkcoxson.com",
    "https://ani2.stikstore.app",
    "https://win.ani.sidestore.io",
];

/// The user agent when a server advertises none.
pub(crate) const AKD_USER_AGENT: &str = "akd/1.0 CFNetwork/808.1.4";
/// "Mac OS X", not "macOS": since 2026-11-19 Apple answers a client info
/// with `<macOS;` with HTTP 503 (iloader #1203/#1205; checked again by
/// BariStore 2026-11-27), the same Mac as `<Mac OS X;26.6;25F84>` is taken.
/// As the 10.12 Mac the macOS-library servers advertise, Apple asks many
/// accounts for a text message and then refuses to send it (a bare 403), or
/// answers -23782 (macOS 10.13 required), so sign-in claims this Mac first.
pub(crate) const CURRENT_MAC_CLIENT_INFO: &str = "<MacBookPro18,3> <Mac OS X;26.6;25F84> <com.apple.AuthKit/1 (com.apple.akd/1.0)>";
pub(crate) const CURRENT_MAC_USER_AGENT: &str = "AuthKit/1 (Macintosh; OS X 26.6) (com.apple.akd/1.0)";
/// Stock client infos of anisette-v3-server/omnisette: every public server
/// that still hands them out runs Apple's Android library.
pub(crate) const STOCK_CLIENTS: [&str; 2] = ["<MacBookPro13,2> <macOS;13.1;22C65>", "<MacBookPro15,1> <Mac OS X;10.15.2;19C57>"];

/// GrandSlam's URL bag (fetched with the same client claim as the sign-in).
pub(crate) const URL_BAG: &str = "https://gsa.apple.com/grandslam/GsService2/lookup";
/// GrandSlam's plist requests (and answers). Apple's edge has turned away
/// some Content-Type values with an HTML 403 (2026-10-29); this one is what
/// BariStore signs in with (device-proven). Checked 2026-11-30: a POST to
/// the bag's `gsService` (no trailing slash) with it reaches GrandSlam.
pub(crate) const PLIST_TYPE: &str = "text/x-xml-plist";
pub(crate) const JSON_TYPE: &str = "application/json";
pub(crate) const XCODE_VERSION: &str = "14.2 (14C18)";
pub(crate) const XCODE_APP: &str = "com.apple.gs.xcode.auth";
/// Second-factor endpoints (JSON) not in the URL bag.
pub(crate) const AUTH: &str = "https://gsa.apple.com/auth";
pub(crate) const AUTH_PHONE: &str = "https://gsa.apple.com/auth/verify/phone";
pub(crate) const AUTH_PHONE_CODE: &str = "https://gsa.apple.com/auth/verify/phone/securitycode";

/// The URL the bag's `gsService` value is posted to. Reports (2026-11-04)
/// had Apple refusing `/grandslam/GsService2` without a trailing slash; the
/// bag still names it without one and BariStore posts there as is, which
/// worked when checked on 2026-11-30. Change here if Apple refuses it again.
pub(crate) fn gs_service(bag_value: &str) -> String {
    bag_value.to_string()
}

/// Xcode's developer services.
pub(crate) const DEV_SERVICES: &str = "https://developerservices2.apple.com/services";
pub(crate) const DEV_PROTOCOL: &str = "QH65B2";
pub(crate) const DEV_CLIENT_ID: &str = "XABBG36SBA";
/// The JSON:API Content-Type of `/services/v1/…` (Increased Memory Limit).
pub(crate) const JSON_API_TYPE: &str = "application/vnd.api+json";
/// One set of anisette headers serves the developer requests of this many
/// milliseconds (AltStore and SideStore use one per operation).
pub(crate) const PORTAL_HEADERS_MS: u64 = 30_000;
/// The Xcode token is renewed when it has less than this left.
pub(crate) const TOKEN_MARGIN_MS: u64 = 10 * 60 * 1000;
