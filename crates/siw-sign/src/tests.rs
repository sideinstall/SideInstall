//! Whole-IPA tests through the public API: a synthetic app signed, read
//! back and signed again (anywhere), and on a Mac with Xcode, real arm64
//! binaries signed and checked with Apple's codesign.

use plist::{Dictionary, Value};
use sha2::{Digest, Sha256};
use std::io::Cursor;
use zip::ZipArchive;

use crate::bundle::tests::{assert_pages, fat, info, read_back, zip_of};
use crate::codesign::tests::macho;
use crate::{codesign, icons, inspect_ipa, sign_ipa, BundleKind, BundleSign, Identity, SignPlan, SignProgress};

const TEAM: &str = "TEAMID1234";

pub fn identity() -> Identity {
    let (cert, key) = crate::testutil::self_signed("Apple Development: Test (ABCDE12345)", TEAM);
    Identity { cert_der: cert, key_der: crate::csr::pkcs8(&key).unwrap() }
}

fn icons_info() -> Value {
    let mut primary = Dictionary::new();
    primary.insert("CFBundleIconFiles".into(), Value::Array(vec![Value::String("AppIcon60x60".into())]));
    primary.insert("CFBundleIconName".into(), Value::String("AppIcon".into()));
    let mut icons = Dictionary::new();
    icons.insert("CFBundlePrimaryIcon".into(), Value::Dictionary(primary));
    Value::Dictionary(icons)
}

fn entitlements_with_groups(groups: &[&str]) -> String {
    let mut d = Dictionary::new();
    d.insert("application-identifier".into(), Value::String("OLDTEAM.com.a".into()));
    d.insert("com.apple.security.application-groups".into(),
             Value::Array(groups.iter().map(|g| Value::String((*g).into())).collect()));
    String::from_utf8(codesign::plist_xml(&Value::Dictionary(d))).unwrap()
}

/// A synthetic app: an executable (signed once already, with app group
/// entitlements), a resource, localized files, a thin and a fat dylib, a
/// framework, two extensions (one to remove), a CgBI icon, a symlink.
fn synthetic_ipa(id: &Identity) -> Vec<u8> {
    let key = <rsa::RsaPrivateKey as rsa::pkcs8::DecodePrivateKey>::from_pkcs8_der(&id.key_der).unwrap();
    let signer = codesign::Identity { leaf: id.cert_der.clone(), chain: vec![], key, team: "OLDTEAM".into(),
                                      common_name: "Old".into(), signing_time: 1_700_000_000 };
    let old_ent: Dictionary = plist::from_bytes(entitlements_with_groups(&["group.com.a"]).as_bytes()).unwrap();
    let target = codesign::Target { identifier: "com.a", entitlements: Some(&old_ent), info_plist: None,
                                    code_resources: None };
    let (signed_main, _) = codesign::sign_macho(&macho(0xC000), &target, &signer, &mut |_| {}).unwrap();
    let icon = icons::tests::crush(&icons::tests::pattern(120, 120));
    let mut files: Vec<(&str, Vec<u8>, u32)> = vec![
        ("Payload/A.app/Info.plist", info("com.a", "A", &[
            ("CFBundleIcons", icons_info()), ("CFBundleName", Value::String("Alpha".into())),
            ("CFBundleShortVersionString", Value::String("1.2".into())),
            ("CFBundleVersion", Value::String("42".into())), ("MinimumOSVersion", Value::String("15.0".into())),
            ("BGTaskSchedulerPermittedIdentifiers", Value::Array(vec![Value::String("com.a.refresh".into())])),
        ]), 0o644),
        ("Payload/A.app/A", signed_main, 0o755),
        ("Payload/A.app/res.txt", b"resource".repeat(5000), 0o644),
        ("Payload/A.app/en.lproj/Localizable.strings", b"\"a\" = \"b\";".to_vec(), 0o644),
        ("Payload/A.app/Base.lproj/Main.storyboardc", b"storyboard".to_vec(), 0o644),
        ("Payload/A.app/AppIcon60x60@2x.png", icon, 0o644),
        ("Payload/A.app/Frameworks/libx.dylib", macho(0xC000), 0o755),
        ("Payload/A.app/Frameworks/libfat.dylib", fat(macho(0x8000)), 0o755),
        ("Payload/A.app/Frameworks/F.framework/Info.plist", info("com.f", "F", &[]), 0o644),
        ("Payload/A.app/Frameworks/F.framework/F", macho(0x8000), 0o755),
        ("Payload/A.app/PlugIns/W.appex/Info.plist", info("com.a.w", "W", &[]), 0o644),
        ("Payload/A.app/PlugIns/W.appex/W", macho(0x8000), 0o755),
        ("Payload/A.app/PlugIns/R.appex/Info.plist", info("com.a.r", "R", &[]), 0o644),
        ("Payload/A.app/PlugIns/R.appex/R", macho(0x8000), 0o755),
        ("iTunesMetadata.plist", b"<plist/>".to_vec(), 0o644),
    ];
    files.sort_by_key(|f| f.0 != "iTunesMetadata.plist");
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, data, mode) in &files {
        zip.start_file(*name, zip::write::SimpleFileOptions::default().unix_permissions(*mode)).unwrap();
        std::io::Write::write_all(&mut zip, data).unwrap();
    }
    zip.add_symlink("Payload/A.app/Current", "res.txt", zip::write::SimpleFileOptions::default()).unwrap();
    zip.finish().unwrap().into_inner()
}

fn plan(id: &Identity) -> SignPlan {
    let groups = Value::Array(vec![Value::String("group.com.a.TEAMID1234".into())]);
    let profile = |app_id: &str, extra: &[(&str, Value)]| crate::testutil::profile(TEAM, app_id, &id.cert_der, extra);
    SignPlan {
        team_id: TEAM.into(),
        bundles: vec![
            BundleSign {
                path: "Payload/A.app".into(),
                new_bundle_id: "com.a.TEAMID1234".into(),
                profile: profile("com.a.TEAMID1234", &[("com.apple.security.application-groups", groups)]),
                info_additions: Some(
                    "<?xml version=\"1.0\" encoding=\"UTF-8\"?><plist version=\"1.0\"><dict><key>ALTAppGroups</key>\
                     <array><string>group.com.a.TEAMID1234</string></array></dict></plist>".into()),
                main_profile: false, leave_out: vec![],
            },
            BundleSign {
                path: "Payload/A.app/PlugIns/W.appex".into(),
                new_bundle_id: "com.a.TEAMID1234.w".into(),
                profile: profile("com.a.TEAMID1234.w", &[]),
                info_additions: None,
                main_profile: false, leave_out: vec![],
            },
        ],
        remove: vec!["Payload/A.app/PlugIns/R.appex".into()],
        display_name: Some("Alpha Signed".into()),
    }
}

/// The signature (arm64 slice) of an executable in a signed IPA.
fn signature(archive: &[u8], name: &str) -> Vec<u8> {
    let (data, _) = read_back(archive, name);
    codesign::signature_of(codesign::preferred_slice(&data).unwrap()).unwrap().to_vec()
}

#[test]
fn inspects_an_ipa() {
    let id = identity();
    let info = inspect_ipa(&synthetic_ipa(&id)).unwrap();
    assert_eq!((info.name.as_str(), info.version.as_str(), info.short_version.as_str()), ("Alpha", "42", "1.2"));
    assert_eq!(info.min_os.as_deref(), Some("15.0"));
    assert!(!info.encrypted);
    let bundles: Vec<(&str, BundleKind, &str)> =
        info.bundles.iter().map(|b| (b.path.as_str(), b.kind, b.bundle_id.as_str())).collect();
    assert_eq!(bundles, [
        ("Payload/A.app", BundleKind::App, "com.a"),
        ("Payload/A.app/Frameworks/F.framework", BundleKind::Other, "com.f"),
        ("Payload/A.app/PlugIns/R.appex", BundleKind::AppExtension, "com.a.r"),
        ("Payload/A.app/PlugIns/W.appex", BundleKind::AppExtension, "com.a.w"),
    ]);
    assert_eq!(info.bundles[0].app_groups, ["group.com.a"]);
    assert!(info.bundles[0].entitlements.as_deref().unwrap().contains("OLDTEAM.com.a"));
    assert_eq!(info.bundles[3].entitlements, None);
    assert_eq!(info.bundles[0].team_id.as_deref(), Some("OLDTEAM"));
    assert_eq!(info.bundles[3].team_id, None);
    assert!(info.bundles.iter().all(|b| b.profile.is_none()));
    let png = info.icon_png.unwrap();
    assert_eq!(icons::tests::decode_plain(&png).pixels, icons::tests::pattern(120, 120).pixels);
    assert!(matches!(inspect_ipa(b"not a zip"), Err(crate::Error::NotAnIpa(_))));
    let no_app = zip_of(&[("Payload/readme.txt", b"x".to_vec(), 0o644)]);
    assert!(matches!(inspect_ipa(&no_app), Err(crate::Error::NotAnIpa(_))));
}

#[test]
fn signs_and_packs_an_app() {
    let id = identity();
    let input = synthetic_ipa(&id);
    let plan = plan(&id);
    let mut reports: Vec<SignProgress> = Vec::new();
    let out = sign_ipa(&input, &id, &plan, &mut |p| reports.push(p)).unwrap();
    // Progress: steady, ending at its total.
    let last = reports.last().unwrap();
    assert_eq!(last.done_bytes, last.total_bytes);
    assert!(reports.windows(2).all(|w| w[0].done_bytes <= w[1].done_bytes && w[0].total_bytes == w[1].total_bytes));

    let mut back = ZipArchive::new(Cursor::new(&out[..])).unwrap();
    let names: Vec<String> = back.file_names().map(|n| n.unwrap().into_owned()).collect();
    assert!(!names.iter().any(|n| n.contains("R.appex")), "removed extension");
    for n in ["Payload/A.app/embedded.mobileprovision", "Payload/A.app/PlugIns/W.appex/embedded.mobileprovision",
              "Payload/A.app/_CodeSignature/CodeResources", "Payload/A.app/PlugIns/W.appex/_CodeSignature/CodeResources",
              "Payload/A.app/Frameworks/F.framework/_CodeSignature/CodeResources", "iTunesMetadata.plist"] {
        assert!(names.iter().any(|x| x == n), "{n} missing");
    }
    assert!(!names.iter().any(|n| n == "Payload/A.app/Frameworks/F.framework/embedded.mobileprovision"));
    // The symlink stays one.
    let link = back.by_name("Payload/A.app/Current").unwrap();
    assert!(link.is_symlink());
    drop(link);

    for name in ["Payload/A.app/A", "Payload/A.app/Frameworks/libx.dylib", "Payload/A.app/Frameworks/libfat.dylib",
                 "Payload/A.app/Frameworks/F.framework/F", "Payload/A.app/PlugIns/W.appex/W"] {
        let (data, mode) = read_back(&out, name);
        assert_eq!(mode, 0o755, "{name}");
        assert_pages(&data, name);
    }
    let info: Dictionary = plist::from_bytes(&read_back(&out, "Payload/A.app/Info.plist").0).unwrap();
    assert_eq!(info["CFBundleIdentifier"].as_string(), Some("com.a.TEAMID1234"));
    assert_eq!(info["CFBundleDisplayName"].as_string(), Some("Alpha Signed"));
    assert_eq!(info["ALTAppGroups"].as_array().unwrap()[0].as_string(), Some("group.com.a.TEAMID1234"));
    assert_eq!(info["BGTaskSchedulerPermittedIdentifiers"].as_array().unwrap()[0].as_string(),
               Some("com.a.TEAMID1234.refresh"));
    let ext: Dictionary = plist::from_bytes(&read_back(&out, "Payload/A.app/PlugIns/W.appex/Info.plist").0).unwrap();
    assert_eq!(ext["CFBundleIdentifier"].as_string(), Some("com.a.TEAMID1234.w"));
    assert!(ext.get("CFBundleDisplayName").is_none());

    // Entitlements: the profile's, for the new identifier and team.
    let sb = signature(&out, "Payload/A.app/A");
    let ent: Dictionary = plist::from_bytes(codesign::entitlements_xml(&sb).unwrap().as_bytes()).unwrap();
    assert_eq!(ent["application-identifier"].as_string(), Some("TEAMID1234.com.a.TEAMID1234"));
    assert_eq!(ent["com.apple.developer.team-identifier"].as_string(), Some(TEAM));
    assert_eq!(ent["com.apple.security.application-groups"].as_array().unwrap()[0].as_string(),
               Some("group.com.a.TEAMID1234"));
    assert!(codesign::blob_in(&signature(&out, "Payload/A.app/Frameworks/F.framework/F"), 5).is_none(),
            "frameworks get no entitlements");

    // The seal: every file's digests, nested bundles' files too; the
    // executable, Info.plist (v2) and _CodeSignature out; .lproj optional.
    let resources: Dictionary = plist::from_bytes(&read_back(&out, "Payload/A.app/_CodeSignature/CodeResources").0).unwrap();
    let files2 = resources["files2"].as_dictionary().unwrap();
    let hash2 = |name: &str| files2[name].as_dictionary().unwrap()["hash2"].as_data().unwrap().to_vec();
    for rel in ["res.txt", "Frameworks/libx.dylib", "Frameworks/libfat.dylib", "Frameworks/F.framework/F",
                "Frameworks/F.framework/Info.plist", "Frameworks/F.framework/_CodeSignature/CodeResources",
                "PlugIns/W.appex/W", "PlugIns/W.appex/embedded.mobileprovision", "PlugIns/W.appex/Info.plist",
                "embedded.mobileprovision", "AppIcon60x60@2x.png"] {
        assert_eq!(hash2(rel), Sha256::digest(read_back(&out, &format!("Payload/A.app/{rel}")).0).to_vec(), "{rel}");
    }
    for absent in ["A", "Info.plist", "_CodeSignature/CodeResources"] {
        assert!(!files2.contains_key(absent), "{absent} in files2");
    }
    assert!(resources["files"].as_dictionary().unwrap().contains_key("Info.plist"));
    assert_eq!(files2["en.lproj/Localizable.strings"].as_dictionary().unwrap()["optional"].as_boolean(), Some(true));
    assert!(files2["Base.lproj/Main.storyboardc"].as_dictionary().unwrap().get("optional").is_none());
    assert_eq!(files2["Current"].as_dictionary().unwrap()["symlink"].as_string(), Some("res.txt"));
    // The executable's special slots are the final Info.plist's and seal's.
    let cd = codesign::blob_in(&sb, codesign::SLOT_ALTERNATE_CODEDIRECTORY).unwrap();
    assert_eq!(codesign::special_slot(cd, 1).unwrap(), &Sha256::digest(read_back(&out, "Payload/A.app/Info.plist").0)[..]);

    // Unchanged files went over still compressed, byte for byte.
    let mut before = ZipArchive::new(Cursor::new(&input[..])).unwrap();
    let raw = |z: &mut ZipArchive<Cursor<&[u8]>>, n: &str| {
        let i = z.index_for_name(n).unwrap();
        let f = z.by_index_raw(i).unwrap();
        (f.compressed_size(), f.crc32())
    };
    assert_eq!(raw(&mut before, "Payload/A.app/res.txt"), raw(&mut back, "Payload/A.app/res.txt"));

    // Read back: the new identifiers and entitlements.
    let again = inspect_ipa(&out).unwrap();
    assert_eq!(again.bundles.len(), 3);
    assert_eq!(again.bundles[0].bundle_id, "com.a.TEAMID1234");
    assert_eq!(again.bundles[0].app_groups, ["group.com.a.TEAMID1234"]);
    assert_eq!(again.bundles[2].bundle_id, "com.a.TEAMID1234.w");
    assert_eq!(again.bundles[0].team_id.as_deref(), Some(TEAM));
    let p = again.bundles[2].profile.as_ref().expect("the embedded profile");
    assert_eq!(p.team_ids, [TEAM]);
    assert_eq!(p.application_identifier.as_deref(), Some("TEAMID1234.com.a.TEAMID1234.w"));
    assert_eq!(again.name, "Alpha Signed");
    assert!(again.icon_png.is_some());

    // Signed again (its binaries carry a signature to replace).
    let mut plan2 = plan.clone();
    plan2.remove.clear();
    let twice = sign_ipa(&out, &id, &plan2, &mut |_| {}).unwrap();
    for name in ["Payload/A.app/A", "Payload/A.app/Frameworks/libfat.dylib", "Payload/A.app/PlugIns/W.appex/W"] {
        let (a, b) = (read_back(&out, name).0, read_back(&twice, name).0);
        assert_eq!(a.len(), b.len(), "{name}: same size signed twice");
        assert_pages(&b, name);
    }
}

#[test]
fn plans_that_do_not_fit_are_refused() {
    let id = identity();
    let input = synthetic_ipa(&id);
    let good = plan(&id);
    let refused = |p: SignPlan| match sign_ipa(&input, &id, &p, &mut |_| {}) {
        Err(crate::Error::Profile(m)) => m,
        other => panic!("{other:?}"),
    };
    let mut p = good.clone();
    p.remove.clear();
    assert!(refused(p).contains("R.appex"), "an extension with no profile");
    let mut p = good.clone();
    p.bundles[1].new_bundle_id = "com.other".into();
    assert!(refused(p).contains("not com.other"), "profile for another identifier");
    let mut p = good.clone();
    p.remove = vec!["Payload/A.app".into()];
    assert!(refused(p).contains("cannot be removed"));
    let mut p = good.clone();
    p.bundles.push(BundleSign { path: "Payload/A.app/Frameworks/F.framework".into(), new_bundle_id: "com.f".into(),
                                profile: crate::testutil::profile(TEAM, "com.f", &id.cert_der, &[]), info_additions: None, main_profile: false, leave_out: vec![] });
    assert!(refused(p).contains("takes no profile"));
    let mut p = good.clone();
    p.bundles[1].new_bundle_id = "com.elsewhere.w".into();
    p.bundles[1].profile = crate::testutil::profile(TEAM, "com.elsewhere.w", &id.cert_der, &[]);
    assert!(refused(p).contains("must be under com.a.TEAMID1234"));
    let mut p = good.clone();
    p.bundles.push(BundleSign { path: "Payload/A.app/PlugIns/Nope.appex".into(), new_bundle_id: "com.a.TEAMID1234.n".into(),
                                profile: crate::testutil::profile(TEAM, "com.a.TEAMID1234.n", &id.cert_der, &[]),
                                info_additions: None, main_profile: false, leave_out: vec![] });
    assert!(refused(p).contains("not a bundle in the IPA"));
    let mut p = good;
    p.bundles[0].info_additions = Some("not a plist".into());
    assert!(matches!(sign_ipa(&input, &id, &p, &mut |_| {}), Err(crate::Error::Plist(_))));
}

/// SideStore's "Use Main Profile": the extension has no App ID of its own.
/// It keeps its own new identifier in Info.plist and is signed with the
/// main app's profile and entitlements.
#[test]
fn an_extension_can_use_the_main_profile() {
    let id = identity();
    let input = synthetic_ipa(&id);
    let mut p = plan(&id);
    p.bundles[1].profile = p.bundles[0].profile.clone();
    let refused = sign_ipa(&input, &id, &p, &mut |_| {}).unwrap_err().to_string();
    assert!(refused.contains("not com.a.TEAMID1234.w"), "{refused}");
    p.bundles[1].main_profile = true;
    let out = sign_ipa(&input, &id, &p, &mut |_| {}).unwrap();
    let ext: Dictionary = plist::from_bytes(&read_back(&out, "Payload/A.app/PlugIns/W.appex/Info.plist").0).unwrap();
    assert_eq!(ext["CFBundleIdentifier"].as_string(), Some("com.a.TEAMID1234.w"));
    assert_eq!(read_back(&out, "Payload/A.app/PlugIns/W.appex/embedded.mobileprovision").0, p.bundles[0].profile);
    let sb = signature(&out, "Payload/A.app/PlugIns/W.appex/W");
    let ent: Dictionary = plist::from_bytes(codesign::entitlements_xml(&sb).unwrap().as_bytes()).unwrap();
    assert_eq!(ent["application-identifier"].as_string(), Some("TEAMID1234.com.a.TEAMID1234"));
    assert_eq!(ent["com.apple.security.application-groups"].as_array().unwrap()[0].as_string(),
               Some("group.com.a.TEAMID1234"));
}

/// Capabilities the profile has that the app isn't given stay out of the
/// signature; its identifiers never do.
#[test]
fn the_signature_can_leave_profile_entitlements_out() {
    let id = identity();
    let input = synthetic_ipa(&id);
    let mut p = plan(&id);
    p.bundles[0].leave_out = vec!["com.apple.security.application-groups".into(), "application-identifier".into()];
    let out = sign_ipa(&input, &id, &p, &mut |_| {}).unwrap();
    let sb = signature(&out, "Payload/A.app/A");
    let ent: Dictionary = plist::from_bytes(codesign::entitlements_xml(&sb).unwrap().as_bytes()).unwrap();
    assert!(!ent.contains_key("com.apple.security.application-groups"));
    assert_eq!(ent["application-identifier"].as_string(), Some("TEAMID1234.com.a.TEAMID1234"));
}

/// An App Store IPA never decrypted: inspect says so, signing refuses it.
#[test]
fn encrypted_apps_are_reported_and_refused() {
    let id = identity();
    let input = zip_of(&[
        ("Payload/E.app/Info.plist", info("com.e", "E", &[]), 0o644),
        ("Payload/E.app/E", crate::codesign::tests::encrypted_macho(), 0o755),
    ]);
    assert!(inspect_ipa(&input).unwrap().encrypted);
    let plan = SignPlan {
        team_id: TEAM.into(),
        bundles: vec![BundleSign { path: "Payload/E.app".into(), new_bundle_id: "com.e".into(),
                                   profile: crate::testutil::profile(TEAM, "com.e", &id.cert_der, &[]),
                                   info_additions: None, main_profile: false, leave_out: vec![] }],
        remove: vec![],
        display_name: None,
    };
    match sign_ipa(&input, &id, &plan, &mut |_| {}) {
        Err(crate::Error::MachO(m)) => assert!(m.contains("encrypted"), "{m}"),
        other => panic!("{other:?}"),
    }
    assert!(!inspect_ipa(&synthetic_ipa(&id)).unwrap().encrypted);
}

#[test]
fn keys_certificates_and_p12() {
    let id = identity();
    let (serial, expiry) = crate::certificate_info(&id.cert_der).unwrap();
    assert_eq!(serial, "1F2E3D4C5B6A7988");
    assert_eq!(expiry, "2033-05-18T03:33:20Z");
    let p12 = crate::identity_to_p12(&id, "secret").unwrap();
    let back = crate::identity_from_p12(&p12, "secret").unwrap();
    assert_eq!((back.cert_der, back.key_der), (id.cert_der.clone(), id.key_der.clone()));
    assert!(matches!(crate::identity_from_p12(&p12, "nope"), Err(crate::Error::Crypto(m)) if m == "Wrong password."));
    let other = Identity { cert_der: id.cert_der.clone(), key_der: vec![1, 2, 3] };
    assert!(crate::identity_to_p12(&other, "x").is_err());
}

#[test]
fn new_key_and_csr_match() {
    let (key, csr) = crate::new_key_and_csr("Sideinstall").unwrap();
    let key = <rsa::RsaPrivateKey as rsa::pkcs8::DecodePrivateKey>::from_pkcs8_der(&key).unwrap();
    let spki = crate::csr::spki(&key).unwrap();
    assert!(csr.windows(spki.len()).any(|w| w == spki.as_slice()));
}

/// On a Mac with Xcode: real arm64 binaries (an app, an extension, a
/// framework, a fat dylib) built with the iOS SDK, packed, signed, unpacked
/// and checked with Apple's codesign. Skipped elsewhere.
#[cfg(target_os = "macos")]
#[test]
fn apples_codesign_accepts_the_signature() {
    use std::process::Command;
    let dir = crate::testutil::scratch("e2e");
    let src = dir.join("main.c");
    std::fs::write(&src, "#include <stdio.h>\nint helper(void);\nint main(void) { printf(\"hi %d\\n\", helper()); return 0; }\n\
                          int helper(void) { return 42; }\n").unwrap();
    let lib = dir.join("lib.c");
    std::fs::write(&lib, "int lib_value(void) { return 7; }\n").unwrap();
    let build = |args: &[&str]| Command::new("xcrun").args(["-sdk", "iphoneos", "clang"]).args(args).current_dir(&dir)
        .output().ok().filter(|o| o.status.success());
    let built = build(&["-arch", "arm64", "-miphoneos-version-min=15.0", "-o", "main", "main.c"]).is_some()
        && build(&["-arch", "arm64", "-miphoneos-version-min=15.0", "-dynamiclib", "-install_name",
                   "@rpath/F.framework/F", "-o", "F", "lib.c"]).is_some()
        && build(&["-arch", "arm64", "-arch", "arm64e", "-miphoneos-version-min=15.0", "-dynamiclib", "-o",
                   "libfat.dylib", "lib.c"]).is_some();
    if !built {
        let _ = std::fs::remove_dir_all(&dir);
        return eprintln!("Xcode's iOS SDK not available: skipped");
    }
    let read = |n: &str| std::fs::read(dir.join(n)).unwrap();
    let id = identity();
    let input = zip_of(&[
        ("Payload/T.app/Info.plist", info("com.example.t", "T", &[
            ("CFBundleName", Value::String("T".into())), ("CFBundlePackageType", Value::String("APPL".into())),
            ("CFBundleShortVersionString", Value::String("1.0".into())), ("CFBundleVersion", Value::String("1".into())),
            ("MinimumOSVersion", Value::String("15.0".into())),
        ]), 0o644),
        ("Payload/T.app/T", read("main"), 0o755),
        ("Payload/T.app/res.txt", b"hello".to_vec(), 0o644),
        ("Payload/T.app/Frameworks/F.framework/Info.plist", info("com.example.f", "F", &[
            ("CFBundlePackageType", Value::String("FMWK".into()))]), 0o644),
        ("Payload/T.app/Frameworks/F.framework/F", read("F"), 0o755),
        ("Payload/T.app/Frameworks/libfat.dylib", read("libfat.dylib"), 0o755),
        ("Payload/T.app/PlugIns/E.appex/Info.plist", info("com.example.t.e", "E", &[
            ("CFBundlePackageType", Value::String("XPC!".into()))]), 0o644),
        ("Payload/T.app/PlugIns/E.appex/E", read("main"), 0o755),
    ]);
    let profile = |app_id: &str| crate::testutil::profile(TEAM, app_id, &id.cert_der, &[]);
    let plan = SignPlan {
        team_id: TEAM.into(),
        bundles: vec![
            BundleSign { path: "Payload/T.app".into(), new_bundle_id: "com.example.t.TEAMID1234".into(),
                         profile: profile("com.example.t.TEAMID1234"), info_additions: None, main_profile: false, leave_out: vec![] },
            BundleSign { path: "Payload/T.app/PlugIns/E.appex".into(), new_bundle_id: "com.example.t.TEAMID1234.e".into(),
                         profile: profile("com.example.t.TEAMID1234.e"), info_additions: None, main_profile: false, leave_out: vec![] },
        ],
        remove: vec![],
        display_name: None,
    };
    // SIW_SIGN_DUMP_DIR: keep the inputs, to sign them again elsewhere (the
    // WebAssembly build in Node, say).
    if let Some(dump) = std::env::var_os("SIW_SIGN_DUMP_DIR") {
        let dump = std::path::PathBuf::from(dump);
        std::fs::create_dir_all(&dump).unwrap();
        std::fs::write(dump.join("input.ipa"), &input).unwrap();
        std::fs::write(dump.join("identity.json"), serde_json::to_vec(&id).unwrap()).unwrap();
        std::fs::write(dump.join("plan.json"), serde_json::to_vec(&plan).unwrap()).unwrap();
    }
    let out = sign_ipa(&input, &id, &plan, &mut |_| {}).unwrap();
    assert_eq!(inspect_ipa(&out).unwrap().bundles[0].bundle_id, "com.example.t.TEAMID1234");
    let ipa = dir.join("signed.ipa");
    std::fs::write(&ipa, &out).unwrap();
    let unpacked = dir.join("unpacked");
    assert!(Command::new("ditto").args(["-x", "-k"]).arg(&ipa).arg(&unpacked).status().unwrap().success());
    let app = unpacked.join("Payload/T.app");
    let codesign = |args: &[&str], path: &std::path::Path| {
        let o = Command::new("codesign").args(args).arg(path).output().unwrap();
        (o.status.success(), String::from_utf8_lossy(&o.stdout).to_string() + &String::from_utf8_lossy(&o.stderr))
    };
    for path in [app.clone(), app.join("PlugIns/E.appex"), app.join("Frameworks/F.framework"),
                 app.join("Frameworks/libfat.dylib")] {
        let (ok, text) = codesign(&["-d", "-vvvv"], &path);
        eprintln!("--- codesign -dvvvv {}\n{text}", path.display());
        assert!(ok, "{text}");
        assert!(text.contains("Page size=16384"), "{text}");
        assert!(text.contains("TeamIdentifier=TEAMID1234"), "{text}");
        assert!(text.contains("CandidateCDHash sha1=") && text.contains("CandidateCDHash sha256="), "{text}");
        assert!(text.contains("Authority=Apple Development: Test (ABCDE12345)"), "{text}");
        if path == app {
            assert!(text.contains("Identifier=com.example.t.TEAMID1234"), "{text}");
            assert!(text.contains("Sealed Resources version=2"), "{text}");
        }
        assert!(text.contains("Hash choices=sha1,sha256"), "{text}");
        // Structure, CMS, page hashes and seal are valid ("valid on disk");
        // only the designated requirement (anchor apple generic) fails for
        // a self-signed certificate.
        let (_, text) = codesign(&["--verify", "--deep", "--strict", "-vvvv"], &path);
        eprintln!("--- codesign --verify {}\n{text}", path.display());
        assert!(text.contains("valid on disk"), "{text}");
        assert!(!text.contains("modified") && !text.contains("invalid") && !text.contains("missing")
                    && !text.contains("not signed"), "{text}");
    }
    let (_, text) = codesign(&["-d", "--entitlements", "-", "--xml"], &app);
    assert!(text.contains("TEAMID1234.com.example.t.TEAMID1234") && text.contains("get-task-allow"), "{text}");
    // A changed resource or code page is caught: codesign checks hashes and
    // is not stopped by the trust failure first.
    let res = std::fs::read(app.join("res.txt")).unwrap();
    std::fs::write(app.join("res.txt"), b"changed").unwrap();
    let (_, text) = codesign(&["--verify", "--strict", "-vvvv"], &app);
    eprintln!("--- after changing a resource\n{text}");
    assert!(text.contains("sealed resource is missing or invalid"), "{text}");
    std::fs::write(app.join("res.txt"), res).unwrap();
    let mut exe = std::fs::read(app.join("T")).unwrap();
    exe[0x4000 + 100] ^= 0xFF;
    std::fs::write(app.join("T"), exe).unwrap();
    let (_, text) = codesign(&["--verify", "--strict", "-vvvv"], &app);
    eprintln!("--- after changing a code page\n{text}");
    assert!(text.contains("invalid signature") || text.contains("modified"), "{text}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A big app (a 96 MiB executable, a 32 MiB framework, 128 MiB of
/// resources), signed natively and timed. Ignored by default:
/// `cargo test --release -p siw-sign -- --ignored big_ipa --nocapture`.
/// SIW_SIGN_DUMP_DIR keeps the inputs (for the WebAssembly build).
#[test]
#[ignore]
fn big_ipa() {
    let id = identity();
    let mut res = vec![0u8; 128 << 20];
    let mut x = 0x9E37_79B9u32;
    for (i, b) in res.iter_mut().enumerate() {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        *b = if i % 3 == 0 { x as u8 } else { (i / 4096) as u8 };
    }
    let started = std::time::Instant::now();
    let input = zip_of(&[
        ("Payload/B.app/Info.plist", info("com.big", "B", &[]), 0o644),
        ("Payload/B.app/B", macho(96 << 20), 0o755),
        ("Payload/B.app/Frameworks/F.framework/Info.plist", info("com.big.f", "F", &[]), 0o644),
        ("Payload/B.app/Frameworks/F.framework/F", macho(32 << 20), 0o755),
        ("Payload/B.app/assets.bin", res, 0o644),
    ]);
    eprintln!("input: {} MiB compressed, made in {:?}", input.len() >> 20, started.elapsed());
    let plan = SignPlan {
        team_id: TEAM.into(),
        bundles: vec![BundleSign { path: "Payload/B.app".into(), new_bundle_id: "com.big.T".into(),
                                   profile: crate::testutil::profile(TEAM, "com.big.T", &id.cert_der, &[]),
                                   info_additions: None, main_profile: false, leave_out: vec![] }],
        remove: vec![],
        display_name: None,
    };
    if let Some(dump) = std::env::var_os("SIW_SIGN_DUMP_DIR") {
        let dump = std::path::PathBuf::from(dump);
        std::fs::create_dir_all(&dump).unwrap();
        std::fs::write(dump.join("input.ipa"), &input).unwrap();
        std::fs::write(dump.join("identity.json"), serde_json::to_vec(&id).unwrap()).unwrap();
        std::fs::write(dump.join("plan.json"), serde_json::to_vec(&plan).unwrap()).unwrap();
    }
    let started = std::time::Instant::now();
    let mut reports = 0;
    let out = sign_ipa(&input, &id, &plan, &mut |_| reports += 1).unwrap();
    eprintln!("signed: {} MiB in {:?}, {reports} progress reports", out.len() >> 20, started.elapsed());
    assert_pages(&read_back(&out, "Payload/B.app/B").0, "B");
}
