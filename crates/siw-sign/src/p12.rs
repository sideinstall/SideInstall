// Adapted from BariStore (MIT), src/sign/p12.rs
// https://github.com/barismd/BariStore
//
//! PKCS#12 (RFC 7292) for the development certificate and its key, as
//! SideStore, AltStore and LiveContainer import them. Written with the key
//! bag in PBES2 (PBKDF2-HMAC-SHA256, AES-256-CBC) and the MAC HMAC-SHA256,
//! as OpenSSL 3 and Apple's Security framework write them (BariStore's
//! format, checked with OpenSSL 1.1.1 and 3 there; LiveContainer's ZSign
//! opens it with OpenSSL 3's PKCS12_parse).
//!
//! Read: PBES2 (PBKDF2-HMAC-SHA1/SHA-256, AES-128/192/256-CBC) as BariStore
//! read it, and, added here, the older PKCS#12 PBE schemes OpenSSL 1.1 and
//! AltSign-based exports use (SHA-1 with 3DES, RC2-40/128), with the MAC
//! checked so a wrong password is told apart from a damaged file.

use aes::cipher::{block_padding::Pkcs7, BlockDecryptMut, BlockEncryptMut, InnerIvInit, KeyIvInit};
use hmac::{Hmac, Mac};
use rand_core::RngCore;
use rsa::pkcs1::EncodeRsaPublicKey;
use rsa::pkcs8::{DecodePrivateKey, EncodePrivateKey};
use rsa::RsaPrivateKey;
use sha1::Sha1;
use sha2::{Digest, Sha256};

use crate::codesign::HashType;
use crate::der;

const ITERATIONS: u64 = 2048;
const DATA: &str = "1.2.840.113549.1.7.1";
pub const WRONG_PASSWORD: &str = "Wrong password.";

fn bmp(s: &str) -> Vec<u8> {
    s.encode_utf16().flat_map(u16::to_be_bytes).collect()
}

/// The password as the PKCS#12 key derivation takes it: BMPString with a
/// terminating zero.
fn bmp_password(s: &str) -> Vec<u8> {
    let mut pw = bmp(s);
    pw.extend_from_slice(&[0, 0]);
    pw
}

/// RFC 7292 appendix B.2 key derivation (v = 64 for SHA-1 and SHA-256).
fn pkcs12_kdf(hash: HashType, password: &[u8], salt: &[u8], id: u8, iterations: u64, n: usize) -> Vec<u8> {
    const V: usize = 64;
    let u = hash.size();
    let fill = |src: &[u8]| -> Vec<u8> {
        if src.is_empty() {
            return Vec::new();
        }
        let len = V * src.len().div_ceil(V);
        src.iter().copied().cycle().take(len).collect()
    };
    let mut i: Vec<u8> = [fill(salt), fill(password)].concat();
    let mut out = Vec::new();
    while out.len() < n {
        let mut a = hash.digest(&[&[id; V][..], &i].concat());
        for _ in 1..iterations {
            a = hash.digest(&a);
        }
        let b: Vec<u8> = a.iter().copied().cycle().take(V).collect();
        for block in i.chunks_mut(V) {
            let mut carry = 1u16;
            for k in (0..V).rev() {
                let sum = block[k] as u16 + b[k] as u16 + carry;
                block[k] = sum as u8;
                carry = sum >> 8;
            }
        }
        out.extend_from_slice(&a[..u.min(n - out.len())]);
    }
    out
}

fn random<const N: usize>() -> [u8; N] {
    let mut out = [0u8; N];
    rand_core::OsRng.fill_bytes(&mut out);
    out
}

fn content_info_data(content: &[u8]) -> Vec<u8> {
    der::seq(&[der::oid(DATA), der::ctx(0, &der::octets(content))])
}

fn attributes(local_key_id: &[u8], name: &str) -> Vec<u8> {
    der::set(&[
        der::seq(&[der::oid("1.2.840.113549.1.9.20"), der::set(&[der::tlv(0x1E, &bmp(name))])]),
        der::seq(&[der::oid("1.2.840.113549.1.9.21"), der::set(&[der::octets(local_key_id)])]),
    ])
}

/// The certificate and its key as a .p12 protected by `password`, named
/// `name` (friendlyName).
pub fn pkcs12(cert: &[u8], key: &RsaPrivateKey, password: &str, name: &str) -> Result<Vec<u8>, String> {
    let pkcs8 = key.to_pkcs8_der().map_err(|e| e.to_string())?;
    let local_key_id = Sha1::digest(cert).to_vec();
    let attrs = attributes(&local_key_id, name);

    let cert_bag = der::seq(&[
        der::oid("1.2.840.113549.1.12.10.1.3"),
        der::ctx(0, &der::seq(&[der::oid("1.2.840.113549.1.9.22.1"), der::ctx(0, &der::octets(cert))])),
        attrs.clone(),
    ]);

    let salt: [u8; 16] = random();
    let iv: [u8; 16] = random();
    let mut aes_key = [0u8; 32];
    pbkdf2::pbkdf2::<Hmac<Sha256>>(password.as_bytes(), &salt, ITERATIONS as u32, &mut aes_key)
        .map_err(|e| e.to_string())?;
    let sealed = cbc::Encryptor::<aes::Aes256>::new(&aes_key.into(), &iv.into())
        .encrypt_padded_vec_mut::<Pkcs7>(pkcs8.as_bytes());
    let pbes2 = der::seq(&[
        der::oid("1.2.840.113549.1.5.13"),
        der::seq(&[
            der::seq(&[
                der::oid("1.2.840.113549.1.5.12"),
                der::seq(&[der::octets(&salt), der::int(ITERATIONS),
                           der::seq(&[der::oid("1.2.840.113549.2.9"), der::null()])]),
            ]),
            der::seq(&[der::oid("2.16.840.1.101.3.4.1.42"), der::octets(&iv)]),
        ]),
    ]);
    let key_bag = der::seq(&[
        der::oid("1.2.840.113549.1.12.10.1.2"),
        der::ctx(0, &der::seq(&[pbes2, der::octets(&sealed)])),
        attrs,
    ]);

    let auth_safe = der::seq(&[
        content_info_data(&der::seq(&[cert_bag])),
        content_info_data(&der::seq(&[key_bag])),
    ]);
    let mac_salt: [u8; 16] = random();
    let mac_key = pkcs12_kdf(HashType::Sha256, &bmp_password(password), &mac_salt, 3, ITERATIONS, 32);
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(&mac_key).map_err(|e| e.to_string())?;
    mac.update(&auth_safe);
    let digest = mac.finalize().into_bytes();
    let mac_data = der::seq(&[
        der::seq(&[der::seq(&[der::oid("2.16.840.1.101.3.4.2.1"), der::null()]), der::octets(&digest)]),
        der::octets(&mac_salt),
        der::int(ITERATIONS),
    ]);
    Ok(der::seq(&[der::int(3), content_info_data(&auth_safe), mac_data]))
}

const ENCRYPTED_DATA: &str = "1.2.840.113549.1.7.6";
const KEY_BAG: &str = "1.2.840.113549.1.12.10.1.1";
const SHROUDED_KEY_BAG: &str = "1.2.840.113549.1.12.10.1.2";
const CERT_BAG: &str = "1.2.840.113549.1.12.10.1.3";
const UNREADABLE: &str = "not a .p12 file that can be read";
const OLD_ENCRYPTION: &str = "This .p12 uses an encryption that cannot be opened here (RC4 or unknown). \
    Export it again with AES or 3DES.";

fn is(t: &der::Tlv, dotted: &str) -> bool {
    t.raw == der::oid(dotted).as_slice()
}

/// The parts of a SEQUENCE (or of an explicit [n] wrapper).
fn parts<'a>(t: &der::Tlv<'a>) -> Result<Vec<der::Tlv<'a>>, String> {
    if t.tag & 0x20 == 0 {
        return Err(UNREADABLE.into());
    }
    der::children(t.content)
}

fn first(content: &[u8]) -> Result<der::Tlv<'_>, String> {
    der::read(content).map(|(t, _)| t)
}

fn small_int(t: &der::Tlv) -> Option<u32> {
    (t.tag == 0x02 && !t.content.is_empty() && t.content.len() <= 4)
        .then(|| t.content.iter().fold(0u32, |n, b| (n << 8) | u32::from(*b)))
}

/// The password, both as PBES2 takes it (UTF-8) and as the PKCS#12 KDF
/// does (BMPString; an empty one is tried with and without its terminator,
/// as OpenSSL does).
struct Password<'a> {
    utf8: &'a str,
    bmp: Vec<u8>,
}

/// PBES2: PBKDF2 (HMAC-SHA1 or -SHA256) and AES-128/192/256-CBC.
fn decrypt_pbes2(alg: &[der::Tlv], data: &[u8], password: &Password) -> Result<Vec<u8>, String> {
    let scheme = parts(alg.get(1).ok_or(OLD_ENCRYPTION)?)?;
    let (kdf, enc) = (parts(scheme.first().ok_or(OLD_ENCRYPTION)?)?, parts(scheme.get(1).ok_or(OLD_ENCRYPTION)?)?);
    if kdf.len() < 2 || !is(&kdf[0], "1.2.840.113549.1.5.12") || enc.len() < 2 {
        return Err(OLD_ENCRYPTION.into());
    }
    let params = parts(&kdf[1])?;
    let salt = params.first().filter(|t| t.tag == 0x04).ok_or(OLD_ENCRYPTION)?.content;
    let iterations = params.get(1).and_then(small_int).ok_or(OLD_ENCRYPTION)?;
    if iterations == 0 || iterations > 1 << 24 {
        return Err(OLD_ENCRYPTION.into());
    }
    let sha256 = match params.iter().find(|t| t.tag == 0x30).map(parts).transpose()?.as_deref() {
        None => false,
        Some([prf, ..]) if is(prf, "1.2.840.113549.2.7") => false,
        Some([prf, ..]) if is(prf, "1.2.840.113549.2.9") => true,
        _ => return Err(OLD_ENCRYPTION.into()),
    };
    let size = [("2.16.840.1.101.3.4.1.2", 16), ("2.16.840.1.101.3.4.1.22", 24), ("2.16.840.1.101.3.4.1.42", 32)]
        .iter().find(|(oid, _)| is(&enc[0], oid)).map(|(_, n)| *n).ok_or(OLD_ENCRYPTION)?;
    let iv: [u8; 16] = enc[1].content.try_into().map_err(|_| OLD_ENCRYPTION)?;
    let mut key = vec![0u8; size];
    let derived = if sha256 {
        pbkdf2::pbkdf2::<Hmac<Sha256>>(password.utf8.as_bytes(), salt, iterations, &mut key)
    } else {
        pbkdf2::pbkdf2::<Hmac<Sha1>>(password.utf8.as_bytes(), salt, iterations, &mut key)
    };
    derived.map_err(|e| e.to_string())?;
    let opened = match size {
        16 => cbc::Decryptor::<aes::Aes128>::new_from_slices(&key, &iv).map_err(|e| e.to_string())?
            .decrypt_padded_vec_mut::<Pkcs7>(data),
        24 => cbc::Decryptor::<aes::Aes192>::new_from_slices(&key, &iv).map_err(|e| e.to_string())?
            .decrypt_padded_vec_mut::<Pkcs7>(data),
        _ => cbc::Decryptor::<aes::Aes256>::new_from_slices(&key, &iv).map_err(|e| e.to_string())?
            .decrypt_padded_vec_mut::<Pkcs7>(data),
    };
    opened.map_err(|_| WRONG_PASSWORD.to_string())
}

/// PKCS#12 PBE (RFC 7292 appendix C): SHA-1 key derivation with 3DES or
/// RC2, as OpenSSL 1.1 writes .p12 files by default.
fn decrypt_pkcs12_pbe(alg: &[der::Tlv], data: &[u8], password: &Password) -> Result<Vec<u8>, String> {
    #[derive(Clone, Copy)]
    enum Cipher {
        Tdes3,
        Tdes2,
        Rc2(usize),
    }
    let (cipher, key_len) = [("1.2.840.113549.1.12.1.3", Cipher::Tdes3, 24), ("1.2.840.113549.1.12.1.4", Cipher::Tdes2, 16),
                             ("1.2.840.113549.1.12.1.5", Cipher::Rc2(128), 16), ("1.2.840.113549.1.12.1.6", Cipher::Rc2(40), 5)]
        .iter().find(|(oid, _, _)| is(&alg[0], oid)).map(|(_, c, n)| (*c, *n)).ok_or(OLD_ENCRYPTION)?;
    let params = parts(alg.get(1).ok_or(OLD_ENCRYPTION)?)?;
    let salt = params.first().filter(|t| t.tag == 0x04).ok_or(OLD_ENCRYPTION)?.content;
    let iterations = params.get(1).and_then(small_int).ok_or(OLD_ENCRYPTION)?;
    if iterations == 0 || iterations > 1 << 24 {
        return Err(OLD_ENCRYPTION.into());
    }
    let key = pkcs12_kdf(HashType::Sha1, &password.bmp, salt, 1, iterations.into(), key_len);
    let iv = pkcs12_kdf(HashType::Sha1, &password.bmp, salt, 2, iterations.into(), 8);
    let opened = match cipher {
        Cipher::Tdes3 => cbc::Decryptor::<des::TdesEde3>::new_from_slices(&key, &iv).map_err(|e| e.to_string())?
            .decrypt_padded_vec_mut::<Pkcs7>(data),
        Cipher::Tdes2 => cbc::Decryptor::<des::TdesEde2>::new_from_slices(&key, &iv).map_err(|e| e.to_string())?
            .decrypt_padded_vec_mut::<Pkcs7>(data),
        Cipher::Rc2(bits) => cbc::Decryptor::<rc2::Rc2>::inner_iv_slice_init(rc2::Rc2::new_with_eff_key_len(&key, bits), &iv)
            .map_err(|e| e.to_string())?
            .decrypt_padded_vec_mut::<Pkcs7>(data),
    };
    opened.map_err(|_| WRONG_PASSWORD.to_string())
}

fn decrypt(alg: &der::Tlv, data: &[u8], password: &Password) -> Result<Vec<u8>, String> {
    let alg = parts(alg)?;
    match alg.first() {
        Some(oid) if is(oid, "1.2.840.113549.1.5.13") => decrypt_pbes2(&alg, data, password),
        Some(_) => decrypt_pkcs12_pbe(&alg, data, password),
        None => Err(OLD_ENCRYPTION.into()),
    }
}

/// The content of a ContentInfo of type data: [0] { OCTET STRING }.
fn data_content<'a>(info: &[der::Tlv<'a>]) -> Result<&'a [u8], String> {
    match info {
        [kind, wrapped, ..] if is(kind, DATA) && wrapped.tag == 0xA0 => {
            let octets = first(wrapped.content)?;
            if octets.tag != 0x04 {
                return Err(UNREADABLE.into());
            }
            Ok(octets.content)
        }
        _ => Err(UNREADABLE.into()),
    }
}

/// Whether the MAC (if the file has one with SHA-1 or SHA-256) matches
/// with this form of the password; None when it cannot be checked.
fn mac_matches(mac_data: &der::Tlv, auth_safe: &[u8], password_bmp: &[u8]) -> Result<Option<bool>, String> {
    let m = parts(mac_data)?;
    let digest_info = parts(m.first().ok_or(UNREADABLE)?)?;
    let alg = parts(digest_info.first().ok_or(UNREADABLE)?)?;
    let expected = digest_info.get(1).filter(|t| t.tag == 0x04).ok_or(UNREADABLE)?.content;
    let salt = m.get(1).filter(|t| t.tag == 0x04).ok_or(UNREADABLE)?.content;
    let iterations = m.get(2).map(|t| small_int(t).ok_or(UNREADABLE)).transpose()?.unwrap_or(1);
    if iterations == 0 || iterations > 1 << 24 {
        return Err(UNREADABLE.into());
    }
    let hash = match alg.first() {
        Some(o) if is(o, "1.3.14.3.2.26") => HashType::Sha1,
        Some(o) if is(o, "2.16.840.1.101.3.4.2.1") => HashType::Sha256,
        _ => return Ok(None),
    };
    let key = pkcs12_kdf(hash, password_bmp, salt, 3, iterations.into(), hash.size());
    let ok = match hash {
        HashType::Sha1 => {
            let mut mac = <Hmac<Sha1> as Mac>::new_from_slice(&key).map_err(|e| e.to_string())?;
            mac.update(auth_safe);
            mac.verify_slice(expected).is_ok()
        }
        HashType::Sha256 => {
            let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(&key).map_err(|e| e.to_string())?;
            mac.update(auth_safe);
            mac.verify_slice(expected).is_ok()
        }
    };
    Ok(Some(ok))
}

/// The certificate (DER) and RSA key a .p12 holds.
pub fn open(p12: &[u8], password: &str) -> Result<(Vec<u8>, RsaPrivateKey), String> {
    let pfx = parts(&first(p12)?)?;
    let auth_safe = data_content(&parts(pfx.get(1).ok_or(UNREADABLE)?)?)?;
    // The password's BMP form: the one the MAC takes (OpenSSL tries an empty
    // password with and without its terminator).
    let mut forms = vec![bmp_password(password)];
    if password.is_empty() {
        forms.push(Vec::new());
    }
    let mut bmp = forms[0].clone();
    if let Some(mac_data) = pfx.get(2) {
        let mut matched = None;
        for form in &forms {
            match mac_matches(mac_data, auth_safe, form)? {
                Some(true) => {
                    matched = Some(form.clone());
                    break;
                }
                Some(false) => {}
                None => {
                    matched = Some(form.clone());
                    break;
                }
            }
        }
        bmp = matched.ok_or(WRONG_PASSWORD)?;
    }
    let password = Password { utf8: password, bmp };
    let (mut certs, mut keys) = (Vec::new(), Vec::new());
    for info in parts(&first(auth_safe)?)? {
        let info = parts(&info)?;
        let bags = if info.first().is_some_and(|k| is(k, ENCRYPTED_DATA)) {
            // [0] { EncryptedData { version, { type, algorithm, [0] IMPLICIT content } } }
            let encrypted = parts(&first(info.get(1).ok_or(UNREADABLE)?.content)?)?;
            let content = parts(encrypted.get(1).ok_or(UNREADABLE)?)?;
            let sealed = content.get(2).filter(|t| t.tag == 0x80).ok_or(UNREADABLE)?;
            decrypt(content.get(1).ok_or(UNREADABLE)?, sealed.content, &password)?
        } else {
            data_content(&info)?.to_vec()
        };
        for bag in parts(&first(&bags)?)? {
            let bag = parts(&bag)?;
            let (Some(kind), Some(value)) = (bag.first(), bag.get(1)) else { continue };
            let value = first(value.content)?;
            if is(kind, CERT_BAG) {
                let cert = parts(&value)?;
                if let Some(wrapped) = cert.get(1) {
                    certs.push(first(wrapped.content)?.content.to_vec());
                }
            } else if is(kind, KEY_BAG) {
                keys.push(value.raw.to_vec());
            } else if is(kind, SHROUDED_KEY_BAG) {
                let shrouded = parts(&value)?;
                let sealed = shrouded.get(1).ok_or(UNREADABLE)?;
                keys.push(decrypt(&shrouded[0], sealed.content, &password)?);
            }
        }
    }
    let key = keys.first().ok_or("The .p12 holds no private key.")?;
    let key = RsaPrivateKey::from_pkcs8_der(key).map_err(|_| "Wrong password, or not an RSA key.".to_string())?;
    let public = key.to_public_key().to_pkcs1_der().map_err(|e| e.to_string())?;
    let cert = certs.into_iter().find(|c| der::cert_info(c)
        .is_ok_and(|i| i.spki.windows(public.as_bytes().len()).any(|w| w == public.as_bytes())))
        .ok_or("The .p12 holds no certificate for its key.")?;
    Ok((cert, key))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn openssl(args: &[&str]) -> Option<std::process::Output> {
        std::process::Command::new("openssl").args(args).output().ok()
    }

    /// Ours opens with its password only.
    #[test]
    fn round_trip() {
        let (cert, key) = crate::testutil::self_signed("Apple Development: Test", "TEAMID1234");
        let ours = pkcs12(&cert, &key, "pw-1", "Sideinstall").unwrap();
        let (c, k) = open(&ours, "pw-1").unwrap();
        assert_eq!((c, k), (cert.clone(), key.clone()));
        assert_eq!(open(&ours, "pw-2").unwrap_err(), WRONG_PASSWORD);
        let empty = pkcs12(&cert, &key, "", "Sideinstall").unwrap();
        assert_eq!(open(&empty, "").unwrap().0, cert);
        assert!(open(b"not a p12", "x").is_err());
    }

    /// The legacy key derivation against RFC 7292's well-known vectors
    /// (OpenSSL's test: password "smeg", SHA-1).
    #[test]
    fn pkcs12_kdf_vectors() {
        let salt = [0x0A, 0x58, 0xCF, 0x64, 0x53, 0x0D, 0x82, 0x3F];
        let key = pkcs12_kdf(HashType::Sha1, &bmp_password("smeg"), &salt, 1, 1, 24);
        assert_eq!(key, [0x8A, 0xAA, 0xE6, 0x29, 0x7B, 0x6C, 0xB0, 0x46, 0x42, 0xAB, 0x5B, 0x07, 0x78, 0x51, 0x28, 0x4E,
                         0xB7, 0x12, 0x8F, 0x1A, 0x2A, 0x7F, 0xBC, 0xA3]);
        let iv = pkcs12_kdf(HashType::Sha1, &bmp_password("smeg"), &salt, 2, 1, 8);
        assert_eq!(iv, [0x79, 0x99, 0x3D, 0xFE, 0x04, 0x8D, 0x3B, 0x76]);
    }

    /// OpenSSL reads ours, and we read OpenSSL's: its current default
    /// (AES-256, the certificate bag encrypted too) and the legacy one
    /// (3DES key, RC2-40 or 3DES certificates, SHA-1 MAC) where it can
    /// still write it. Skipped without an openssl binary.
    #[test]
    fn openssl_interop() {
        let Some(version) = openssl(&["version"]) else { return eprintln!("openssl not installed: skipped") };
        let version = String::from_utf8_lossy(&version.stdout).to_string();
        let (cert, key) = crate::testutil::self_signed("Apple Development: Test", "TEAMID1234");
        let dir = crate::testutil::scratch("p12");
        let (cert_path, key_path) = (dir.join("c.der"), dir.join("k.der"));
        std::fs::write(&cert_path, &cert).unwrap();
        std::fs::write(&key_path, crate::csr::pkcs8(&key).unwrap()).unwrap();
        let p = |name: &str| dir.join(name).to_str().unwrap().to_string();
        let ours = p("ours.p12");
        std::fs::write(&ours, pkcs12(&cert, &key, "A1B2-MACHINE", "Sideinstall").unwrap()).unwrap();
        let out = openssl(&["pkcs12", "-in", &ours, "-passin", "pass:A1B2-MACHINE", "-nodes"]).unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success(), "{version}: {}", String::from_utf8_lossy(&out.stderr));
        assert!(text.contains("BEGIN CERTIFICATE") && text.contains("PRIVATE KEY"), "{text}");
        assert!(!openssl(&["pkcs12", "-in", &ours, "-passin", "pass:wrong", "-nodes"]).unwrap().status.success());
        // PEM inputs for openssl pkcs12 -export.
        let (cert_pem, key_pem) = (p("c.pem"), p("k.pem"));
        assert!(openssl(&["x509", "-inform", "DER", "-in", cert_path.to_str().unwrap(), "-out", &cert_pem]).unwrap()
            .status.success());
        assert!(openssl(&["pkey", "-inform", "DER", "-in", key_path.to_str().unwrap(), "-out", &key_pem]).unwrap()
            .status.success());
        let variants: [(&str, &[&str]); 3] = [
            ("default", &[]),
            ("3des", &["-keypbe", "PBE-SHA1-3DES", "-certpbe", "PBE-SHA1-3DES", "-macalg", "sha1"]),
            ("rc2", &["-keypbe", "PBE-SHA1-3DES", "-certpbe", "PBE-SHA1-RC2-40", "-macalg", "sha1", "-legacy"]),
        ];
        let mut opened = 0;
        for (name, extra) in variants {
            let file = p(&format!("{name}.p12"));
            let mut args = vec!["pkcs12", "-export", "-inkey", &key_pem, "-in", &cert_pem, "-passout", "pass:secret",
                                "-out", &file];
            args.extend_from_slice(extra);
            let out = openssl(&args).unwrap();
            if !out.status.success() {
                eprintln!("{version}: openssl cannot write the {name} variant: {}", String::from_utf8_lossy(&out.stderr));
                continue;
            }
            let bytes = std::fs::read(&file).unwrap();
            assert_eq!(open(&bytes, "secret").unwrap(), (cert.clone(), key.clone()), "{name}");
            assert_eq!(open(&bytes, "wrong").unwrap_err(), WRONG_PASSWORD, "{name}");
            opened += 1;
        }
        let _ = std::fs::remove_dir_all(&dir);
        assert!(opened >= 2, "{version}: only {opened} variants");
    }
}
