//! Test helpers: a key made once per test run, self-signed certificates,
//! test profiles, a CMS checker, and scratch directories.

use plist::{Dictionary, Value};
use rsa::pkcs8::DecodePublicKey;
use rsa::{Pkcs1v15Sign, RsaPrivateKey, RsaPublicKey};
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use std::sync::OnceLock;

use crate::der;

/// One RSA-2048 key for every test (making one takes seconds in a debug
/// build).
pub fn key() -> RsaPrivateKey {
    static KEY: OnceLock<RsaPrivateKey> = OnceLock::new();
    KEY.get_or_init(|| crate::csr::new_key().unwrap()).clone()
}

/// A self-signed code-signing certificate (DER) for `key()`, subject CN and
/// OU (the team, as Apple's certificates have it).
pub fn self_signed(common_name: &str, team: &str) -> (Vec<u8>, RsaPrivateKey) {
    let key = key();
    let rdn = |o: &str, v: Vec<u8>| der::set(&[der::seq(&[der::oid(o), v])]);
    let name = der::seq(&[
        rdn("0.9.2342.19200300.100.1.1", der::utf8(team)),
        rdn("2.5.4.3", der::utf8(common_name)),
        rdn("2.5.4.11", der::utf8(team)),
        rdn("2.5.4.10", der::utf8("Sideinstall Test")),
        rdn("2.5.4.6", der::printable("US")),
    ]);
    let alg = der::seq(&[der::oid("1.2.840.113549.1.1.11"), der::null()]);
    let extension = |oid: &str, critical: bool, value: Vec<u8>| {
        let mut parts = vec![der::oid(oid)];
        if critical {
            parts.push(der::tlv(0x01, &[0xFF]));
        }
        parts.push(der::octets(&value));
        der::seq(&parts)
    };
    let extensions = der::seq(&[
        extension("2.5.29.19", true, der::seq(&[])),
        extension("2.5.29.15", true, der::tlv(0x03, &[0x07, 0x80])),
        extension("2.5.29.37", true, der::seq(&[der::oid("1.3.6.1.5.5.7.3.3")])),
    ]);
    let tbs = der::seq(&[
        der::ctx(0, &der::int(2)),
        der::int_bytes(&[0x1F, 0x2E, 0x3D, 0x4C, 0x5B, 0x6A, 0x79, 0x88]),
        alg.clone(),
        name.clone(),
        der::seq(&[der::utc_time(1_700_000_000), der::utc_time(2_000_000_000)]),
        name,
        crate::csr::spki(&key).unwrap(),
        der::ctx(3, &extensions),
    ]);
    let sig = key.sign(Pkcs1v15Sign::new::<Sha256>(), &Sha256::digest(&tbs)).unwrap();
    (der::seq(&[tbs, alg, der::bits(&sig)]), key)
}

/// A .mobileprovision as Apple's are laid out: a plist inside CMS (here a
/// stand-in wrapper: only the plist is read).
pub fn profile(team: &str, app_id: &str, cert: &[u8], extra: &[(&str, Value)]) -> Vec<u8> {
    let mut ent = Dictionary::new();
    ent.insert("application-identifier".into(), Value::String(format!("{team}.{app_id}")));
    ent.insert("com.apple.developer.team-identifier".into(), Value::String(team.into()));
    ent.insert("get-task-allow".into(), Value::Boolean(true));
    ent.insert("keychain-access-groups".into(), Value::Array(vec![Value::String(format!("{team}.*"))]));
    for (k, v) in extra {
        ent.insert((*k).into(), v.clone());
    }
    let mut p = Dictionary::new();
    p.insert("AppIDName".into(), Value::String("Test".into()));
    p.insert("ApplicationIdentifierPrefix".into(), Value::Array(vec![Value::String(team.into())]));
    p.insert("DeveloperCertificates".into(), Value::Array(vec![Value::Data(cert.to_vec())]));
    p.insert("Entitlements".into(), Value::Dictionary(ent));
    p.insert("TeamIdentifier".into(), Value::Array(vec![Value::String(team.into())]));
    p.insert("Name".into(), Value::String(format!("Test {app_id}")));
    let xml = crate::codesign::plist_xml(&Value::Dictionary(p));
    [&b"\x30\x80\x06\x09\x2a\x86\x48\x86\xf7\x0d\x01\x07\x02\xa0\x80"[..], &xml, &[0, 0, 0, 0]].concat()
}

/// Checks a detached CMS SignedData over `content`: its message digest, its
/// signature by the certificate it names, and Apple's cdhashes plist.
pub fn verify_cms(cms: &[u8], content: &[u8]) {
    let (info, _) = der::read(cms).unwrap();
    let info = der::children(info.content).unwrap();
    assert_eq!(info[0].raw, der::oid("1.2.840.113549.1.7.2").as_slice());
    let (signed_data, _) = der::read(info[1].content).unwrap();
    let parts = der::children(signed_data.content).unwrap();
    let certs = der::children(parts[3].content).unwrap();
    let signer = der::children(der::children(parts[4].content).unwrap()[0].content).unwrap();
    let issuer_serial = der::children(signer[1].content).unwrap();
    let cert = certs.iter().find(|c| {
        let i = der::cert_info(c.raw).unwrap();
        i.serial == issuer_serial[1].raw && i.issuer == issuer_serial[0].raw
    }).expect("the signer's certificate is in the CMS");
    let attrs = &signer[3];
    assert_eq!(attrs.tag, 0xA0);
    let mut digest_ok = false;
    let mut cdhashes = false;
    for attr in der::children(attrs.content).unwrap() {
        let a = der::children(attr.content).unwrap();
        let value = der::children(a[1].content).unwrap();
        if a[0].raw == der::oid("1.2.840.113549.1.9.4").as_slice() {
            assert_eq!(value[0].content, &Sha256::digest(content)[..], "messageDigest");
            digest_ok = true;
        }
        if a[0].raw == der::oid("1.2.840.113635.100.9.1").as_slice() {
            let plist: Dictionary = plist::from_bytes(value[0].content).unwrap();
            let list = plist["cdhashes"].as_array().unwrap();
            assert_eq!(list[0].as_data().unwrap(), &sha1::Sha1::digest(content)[..20]);
            cdhashes = true;
        }
    }
    assert!(digest_ok && cdhashes);
    let signed = der::tlv(0x31, attrs.content);
    let public = RsaPublicKey::from_public_key_der(der::cert_info(cert.raw).unwrap().spki).unwrap();
    public.verify(Pkcs1v15Sign::new::<Sha256>(), &Sha256::digest(&signed), signer[5].content)
        .expect("CMS signature verifies");
}

/// A fresh directory for a test's files.
pub fn scratch(name: &str) -> PathBuf {
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("siw-sign-{}-{name}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}
