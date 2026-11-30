// Adapted from BariStore (MIT), src/install.rs (prepare_and_sign: the
// INTERMEDIATES and ROOTS chain lookup); certificates from its assets/certs.
// https://github.com/barismd/BariStore
//
//! Apple's certificate authorities, carried in the CMS signature after the
//! leaf as codesign does: iOS checks the chain from what the signature
//! carries, so the WWDR intermediate that issued the development
//! certificate and its Apple root go with it.

use crate::der;

const INTERMEDIATES: [&[u8]; 5] = [
    include_bytes!("../assets/certs/AppleWWDRCAG3.cer"),
    include_bytes!("../assets/certs/AppleWWDRCAG4.cer"),
    include_bytes!("../assets/certs/AppleWWDRCAG5.cer"),
    include_bytes!("../assets/certs/AppleWWDRCAG6.cer"),
    include_bytes!("../assets/certs/AppleWWDRCAG2.cer"),
];
const ROOTS: [&[u8]; 2] = [
    include_bytes!("../assets/certs/AppleRootCA.cer"),
    include_bytes!("../assets/certs/AppleRootCAG3.cer"),
];

/// The intermediate that issued `leaf` and its root; empty for a
/// certificate no Apple WWDR CA issued (a test certificate: the signature is
/// then well-formed but no device trusts it).
pub fn apple_chain(leaf: &[u8]) -> Vec<Vec<u8>> {
    let Ok(leaf_info) = der::cert_info(leaf) else { return Vec::new() };
    for cert in INTERMEDIATES {
        let Ok(info) = der::cert_info(cert) else { continue };
        if info.subject != leaf_info.issuer {
            continue;
        }
        let mut chain = vec![cert.to_vec()];
        if let Some(root) = ROOTS.iter().find(|r| der::cert_info(r).is_ok_and(|ri| ri.subject == info.issuer)) {
            chain.push(root.to_vec());
        }
        return chain;
    }
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_intermediate_has_its_root() {
        for cert in INTERMEDIATES {
            let info = der::cert_info(cert).unwrap();
            assert!(ROOTS.iter().any(|r| der::cert_info(r).unwrap().subject == info.issuer));
        }
        // A leaf "issued" by G3: G3 and Apple Root CA.
        let g3 = der::cert_info(INTERMEDIATES[0]).unwrap();
        let leaf = der::seq(&[der::seq(&[der::ctx(0, &der::int(2)), der::int(7),
                                          der::seq(&[der::oid("1.2.840.113549.1.1.11"), der::null()]),
                                          g3.subject.to_vec(), der::seq(&[]), der::seq(&[]), der::seq(&[])]),
                              der::seq(&[]), der::bits(&[])]);
        let chain = apple_chain(&leaf);
        assert_eq!(chain, vec![INTERMEDIATES[0].to_vec(), ROOTS[0].to_vec()]);
        assert!(apple_chain(b"junk").is_empty());
    }
}
