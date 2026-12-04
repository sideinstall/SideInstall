//! Which entitlements an IPA may ask for, and whether an App ID can be given
//! them: the capability that grants each one, and whether a free team can
//! turn it on.
//!
//! Free teams: Apple's "Supported capabilities (iOS)" table, "Apple
//! Developer" column (App Groups, Background Modes, Data Protection,
//! HealthKit, HomeKit, Inter-App Audio, Keychain Sharing, Maps, Wireless
//! Accessory Configuration; read 2026-12-02), plus Increased Memory Limit,
//! which the table leaves out but free teams get (GetMoreRam, isideload,
//! AltSign's ALTFreeDeveloperCanUseEntitlement). Background Modes, Keychain
//! Sharing and Maps need nothing on the App ID for a development profile.
//!
//! Feature keys are the developer services' `updateAppId` keys: App Groups
//! and Inter-App Audio as AltSign sends them; the others as fastlane's
//! spaceship (Portal::App services) names them. Apple's answer is what
//! counts: the install compares the new profile's entitlements with what the
//! IPA asked for and reports what is missing.

/// How an entitlement gets into a development profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Grant {
    /// Every development profile has it (or the signer sets it).
    Always,
    /// The install flow's own App Groups rule: the app's group IDs belong to
    /// its developer's team, so only apps that read ALTAppGroups get one.
    AppGroups,
    /// Increased Memory Limit, through the v1 bundleIds API.
    IncreasedMemory,
    /// An `updateAppId` feature. `free`: a free team can turn it on.
    Feature { key: &'static str, free: bool },
    /// Data Protection: the `dataProtection` feature, valued by the
    /// entitlement's protection class.
    DataProtection,
    /// Needs settings or a capability this app doesn't make (iCloud
    /// containers, merchant IDs, Sign in with Apple…).
    Manual,
    /// Only on Apple's approval (managed capabilities), or only Apple's own
    /// apps (private entitlements).
    Restricted,
}

/// A capability an IPA's entitlement asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Capability {
    /// Its name in Apple's capability list.
    pub name: &'static str,
    pub grant: Grant,
}

const fn cap(name: &'static str, grant: Grant) -> Capability {
    Capability { name, grant }
}

const fn feature(name: &'static str, key: &'static str, free: bool) -> Capability {
    Capability { name, grant: Grant::Feature { key, free } }
}

/// Entitlement → capability. Prefixes end with '.'.
const KNOWN: &[(&str, Capability)] = &[
    ("application-identifier", cap("App ID", Grant::Always)),
    ("com.apple.developer.team-identifier", cap("Team", Grant::Always)),
    ("get-task-allow", cap("Debugging", Grant::Always)),
    ("keychain-access-groups", cap("Keychain Sharing", Grant::Always)),
    ("beta-reports-active", cap("TestFlight", Grant::Always)),
    ("com.apple.security.application-groups", cap("App Groups", Grant::AppGroups)),
    ("com.apple.developer.kernel.increased-memory-limit", cap("Increased Memory Limit", Grant::IncreasedMemory)),
    ("inter-app-audio", feature("Inter-App Audio", "IAD53UNK2F", true)),
    ("com.apple.developer.healthkit", feature("HealthKit", "HK421J6T7P", true)),
    ("com.apple.developer.healthkit.", feature("HealthKit", "HK421J6T7P", true)),
    ("com.apple.developer.homekit", feature("HomeKit", "homeKit", true)),
    ("com.apple.external-accessory.wireless-configuration",
     feature("Wireless Accessory Configuration", "WC421J6T7P", true)),
    ("com.apple.developer.default-data-protection", cap("Data Protection", Grant::DataProtection)),
    ("com.apple.developer.networking.networkextension", feature("Network Extensions", "NWEXT04537", false)),
    ("com.apple.developer.networking.vpn.api", feature("Personal VPN", "V66P55NK2I", false)),
    ("aps-environment", feature("Push Notifications", "push", false)),
    ("com.apple.developer.aps-environment", feature("Push Notifications", "push", false)),
    ("com.apple.developer.associated-domains", feature("Associated Domains", "SKC3T5S89Y", false)),
    ("com.apple.developer.siri", feature("Siri", "SI015DKUHP", false)),
    ("com.apple.developer.networking.wifi-info", feature("Access Wi-Fi Information", "AWEQ28MY3E", false)),
    ("com.apple.developer.networking.HotspotConfiguration", feature("Hotspot", "HSC639VEI8", false)),
    ("com.apple.developer.networking.multipath", feature("Multipath", "MP49FN762P", false)),
    ("com.apple.developer.nfc.readersession.formats", feature("NFC Tag Reading", "NFCTRMAY17", false)),
    ("com.apple.developer.game-center", feature("Game Center", "gameCenter", false)),
    ("com.apple.developer.authentication-services.autofill-credential-provider",
     feature("AutoFill Credential Provider", "CPEQ28MX4E", false)),
    ("com.apple.developer.ClassKit-environment", feature("ClassKit", "PKTJAN2017", false)),
    ("com.apple.developer.icloud-", cap("iCloud", Grant::Manual)),
    ("com.apple.developer.icloud-services", cap("iCloud", Grant::Manual)),
    ("com.apple.developer.icloud-container-identifiers", cap("iCloud", Grant::Manual)),
    ("com.apple.developer.icloud-container-environment", cap("iCloud", Grant::Manual)),
    ("com.apple.developer.ubiquity-container-identifiers", cap("iCloud", Grant::Manual)),
    ("com.apple.developer.ubiquity-kvstore-identifier", cap("iCloud", Grant::Manual)),
    ("com.apple.developer.applesignin", cap("Sign in with Apple", Grant::Manual)),
    ("com.apple.developer.in-app-payments", cap("Apple Pay", Grant::Manual)),
    ("com.apple.developer.pass-type-identifiers", cap("Wallet", Grant::Manual)),
    ("com.apple.developer.kernel.extended-virtual-addressing", cap("Extended Virtual Addressing", Grant::Manual)),
    ("com.apple.developer.kernel.increased-debugging-memory-limit",
     cap("Increased Debugging Memory Limit", Grant::Manual)),
    ("com.apple.developer.usernotifications.", cap("Notifications", Grant::Manual)),
    ("com.apple.developer.weatherkit", cap("WeatherKit", Grant::Manual)),
    ("com.apple.developer.networking.multicast", cap("Multicast Networking", Grant::Restricted)),
    ("com.apple.developer.family-controls", cap("Family Controls", Grant::Restricted)),
    ("com.apple.developer.carplay-", cap("CarPlay", Grant::Restricted)),
    ("com.apple.developer.playable-content", cap("CarPlay", Grant::Restricted)),
    ("com.apple.private.", cap("Private entitlement", Grant::Restricted)),
    ("platform-application", cap("Private entitlement", Grant::Restricted)),
];

/// Capabilities often given to apps that don't ask for them (emulators,
/// JIT, LiveContainer): the install page shows them outside the fold.
pub const COMMON: &[&str] = &["Increased Memory Limit", "Extended Virtual Addressing", "Increased Debugging Memory Limit"];

/// Every capability an app could be given without asking for it, by name,
/// with the entitlement that stands for it: one per name, leaving out what
/// every profile has and the private entitlements.
pub fn catalog() -> Vec<(&'static str, &'static str)> {
    let mut out: Vec<(&'static str, &'static str)> = vec![];
    for (key, c) in KNOWN {
        if key.ends_with(['.', '-']) || c.grant == Grant::Always || c.name == "Private entitlement" {
            continue;
        }
        if !out.iter().any(|(n, _)| *n == c.name) {
            out.push((c.name, key));
        }
    }
    out
}

/// What an entitlement needs. Unknown keys: `None`.
pub fn lookup(entitlement: &str) -> Option<Capability> {
    KNOWN.iter().find(|(k, _)| *k == entitlement).or_else(|| {
        KNOWN.iter().filter(|(k, _)| k.ends_with(['.', '-'])).find(|(k, _)| entitlement.starts_with(k))
    }).map(|(_, c)| *c)
}

/// The `dataProtection` value for a protection class
/// (com.apple.developer.default-data-protection), as spaceship sends it.
pub fn data_protection_value(class: &str) -> Option<&'static str> {
    match class {
        "NSFileProtectionComplete" => Some("complete"),
        "NSFileProtectionCompleteUnlessOpen" => Some("unlessopen"),
        "NSFileProtectionCompleteUntilFirstUserAuthentication" => Some("untilfirstauth"),
        _ => None,
    }
}

/// What will become of an entitlement an IPA asks for, before anything is
/// asked of Apple.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Outlook {
    /// Nothing to do: every development profile has it.
    Kept,
    /// The install turns it on.
    Enable,
    /// A free team can't have it; a paid team would.
    NeedsPaid,
    /// Needs setup this app doesn't do.
    Manual,
    /// Apple's approval only, or Apple's own apps only.
    Restricted,
    /// App Groups an app reads from its own code: they belong to its
    /// developer's team. Only SideStore, AltStore and LiveContainer, which
    /// read ALTAppGroups, get one.
    AppGroups,
    /// Not a capability this app knows.
    Unknown,
}

pub fn outlook(entitlement: &str, free_team: bool) -> (Option<Capability>, Outlook) {
    let c = lookup(entitlement);
    let o = match c.map(|c| c.grant) {
        None => Outlook::Unknown,
        Some(Grant::Always) => Outlook::Kept,
        Some(Grant::AppGroups) => Outlook::AppGroups,
        Some(Grant::IncreasedMemory | Grant::DataProtection) => Outlook::Enable,
        Some(Grant::Feature { free, .. }) if free || !free_team => Outlook::Enable,
        Some(Grant::Feature { .. }) => Outlook::NeedsPaid,
        Some(Grant::Manual) => Outlook::Manual,
        Some(Grant::Restricted) => Outlook::Restricted,
    };
    (c, o)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entitlements_map_to_capabilities() {
        assert_eq!(lookup("inter-app-audio").unwrap().grant, Grant::Feature { key: "IAD53UNK2F", free: true });
        assert_eq!(lookup("com.apple.developer.healthkit.access").unwrap().name, "HealthKit");
        assert_eq!(lookup("com.apple.developer.icloud-services").unwrap().grant, Grant::Manual);
        assert_eq!(lookup("com.apple.private.security.no-sandbox").unwrap().grant, Grant::Restricted);
        assert_eq!(lookup("com.apple.developer.usernotifications.time-sensitive").unwrap().grant, Grant::Manual);
        assert!(lookup("com.example.unknown").is_none());
        // A prefix only matches what it starts.
        assert!(lookup("com.apple.developer.healthkitx").is_none());
    }

    #[test]
    fn free_teams_get_what_apple_lists() {
        assert_eq!(outlook("com.apple.developer.networking.networkextension", true).1, Outlook::NeedsPaid);
        assert_eq!(outlook("com.apple.developer.networking.networkextension", false).1, Outlook::Enable);
        assert_eq!(outlook("com.apple.developer.homekit", true).1, Outlook::Enable);
        assert_eq!(outlook("com.apple.developer.kernel.increased-memory-limit", true).1, Outlook::Enable);
        assert_eq!(outlook("com.apple.developer.networking.multicast", false).1, Outlook::Restricted);
        assert_eq!(outlook("com.apple.security.application-groups", true).1, Outlook::AppGroups);
        assert_eq!(outlook("get-task-allow", true).1, Outlook::Kept);
        assert_eq!(outlook("com.example.x", true).1, Outlook::Unknown);
        assert_eq!(data_protection_value("NSFileProtectionComplete"), Some("complete"));
    }

    #[test]
    fn the_catalog_has_one_entitlement_per_capability() {
        let c = catalog();
        let names: Vec<&str> = c.iter().map(|(n, _)| *n).collect();
        let mut unique = names.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), names.len());
        assert!(c.contains(&("Increased Memory Limit", "com.apple.developer.kernel.increased-memory-limit")));
        assert!(c.contains(&("HealthKit", "com.apple.developer.healthkit")));
        assert!(c.contains(&("iCloud", "com.apple.developer.icloud-services")));
        assert!(!names.contains(&"Debugging") && !names.contains(&"Private entitlement"));
        for name in COMMON {
            assert!(names.contains(name), "{name}");
        }
    }
}
