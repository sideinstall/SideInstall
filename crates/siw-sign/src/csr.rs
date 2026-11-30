// Adapted from BariStore (MIT), src/apple/portal.rs (load_or_create_key, build_csr)
// https://github.com/barismd/BariStore
//
//! The signing key and the certificate request Apple's developer services
//! answer with a development certificate.

use rsa::pkcs1::EncodeRsaPublicKey;
use rsa::pkcs8::EncodePrivateKey;
use rsa::{Pkcs1v15Sign, RsaPrivateKey};
use sha2::{Digest, Sha256};

use crate::der;

/// A new RSA-2048 key. Seconds of work in WebAssembly.
pub fn new_key() -> Result<RsaPrivateKey, String> {
    RsaPrivateKey::new(&mut rand_core::OsRng, 2048).map_err(|e| e.to_string())
}

pub fn pkcs8(key: &RsaPrivateKey) -> Result<Vec<u8>, String> {
    Ok(key.to_pkcs8_der().map_err(|e| e.to_string())?.as_bytes().to_vec())
}

/// SubjectPublicKeyInfo (rsaEncryption) of `key`.
pub fn spki(key: &RsaPrivateKey) -> Result<Vec<u8>, String> {
    let public = key.to_public_key().to_pkcs1_der().map_err(|e| e.to_string())?;
    Ok(der::seq(&[der::seq(&[der::oid("1.2.840.113549.1.1.1"), der::null()]), der::bits(public.as_bytes())]))
}

/// PKCS#10 request (DER), subject C/O/CN as Xcode's, signed with SHA-256.
pub fn csr(key: &RsaPrivateKey, common_name: &str) -> Result<Vec<u8>, String> {
    let rdn = |o: &str, v: Vec<u8>| der::set(&[der::seq(&[der::oid(o), v])]);
    let subject = der::seq(&[
        rdn("2.5.4.6", der::printable("US")),
        rdn("2.5.4.10", der::utf8(common_name)),
        rdn("2.5.4.3", der::utf8(common_name)),
    ]);
    let info = der::seq(&[der::int(0), subject, spki(key)?, der::ctx(0, &[])]);
    let digest = Sha256::digest(&info);
    let signature = key.sign(Pkcs1v15Sign::new::<Sha256>(), &digest).map_err(|e| e.to_string())?;
    Ok(der::seq(&[info, der::seq(&[der::oid("1.2.840.113549.1.1.11"), der::null()]), der::bits(&signature)]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rsa::pkcs8::DecodePublicKey;

    /// The request parses, names its subject, and its signature verifies
    /// with the key it carries.
    #[test]
    fn csr_verifies() {
        let key = crate::testutil::key();
        let csr = csr(&key, "Sideinstall").unwrap();
        let (outer, rest) = der::read(&csr).unwrap();
        assert!(rest.is_empty());
        let parts = der::children(outer.content).unwrap();
        assert_eq!(parts.len(), 3);
        let info = der::children(parts[0].content).unwrap();
        assert_eq!(der::name_value(info[1].raw, "2.5.4.3").as_deref(), Some("Sideinstall"));
        let public = rsa::RsaPublicKey::from_public_key_der(info[2].raw).unwrap();
        assert_eq!(public, key.to_public_key());
        let sig = &parts[2].content[1..];
        public.verify(Pkcs1v15Sign::new::<Sha256>(), &Sha256::digest(parts[0].raw), sig).unwrap();
    }

    /// OpenSSL agrees, where it is installed.
    #[test]
    fn csr_verifies_with_openssl() {
        let key = crate::testutil::key();
        let dir = crate::testutil::scratch("csr");
        let path = dir.join("csr.der");
        std::fs::write(&path, csr(&key, "Sideinstall").unwrap()).unwrap();
        let Ok(out) = std::process::Command::new("openssl")
            .args(["req", "-inform", "DER", "-in", path.to_str().unwrap(), "-noout", "-verify", "-subject"])
            .output() else { return eprintln!("openssl not installed: skipped") };
        let text = String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(text.contains("verify OK") || text.contains("verify OK"), "{text}");
        assert!(text.contains("Sideinstall"), "{text}");
    }
}
