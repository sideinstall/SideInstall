//! The helper's DTLS identity: a fresh P-256 key and a self-signed
//! certificate. Browsers don't check names or dates on WebRTC certificates,
//! only that the certificate's SHA-256 matches the fingerprint in the offer,
//! which the page gets from the QR code.

use p256::ecdsa::{DerSignature, SigningKey, signature::Signer};
use rand_core::OsRng;
use sha2::{Digest, Sha256};

use super::util::random_bytes;

pub struct Identity {
    pub key: SigningKey,
    /// The certificate, DER.
    pub cert: Vec<u8>,
    /// SHA-256 of `cert`.
    pub fingerprint: [u8; 32],
}

impl Identity {
    pub fn generate() -> Identity {
        let key = SigningKey::random(&mut OsRng);
        let cert = self_signed(&key);
        let fingerprint = Sha256::digest(&cert).into();
        Identity {
            key,
            cert,
            fingerprint,
        }
    }
}

fn der(tag: u8, content: &[u8]) -> Vec<u8> {
    let mut out = vec![tag];
    let n = content.len();
    if n < 0x80 {
        out.push(n as u8);
    } else if n < 0x100 {
        out.extend_from_slice(&[0x81, n as u8]);
    } else {
        out.extend_from_slice(&[0x82, (n >> 8) as u8, n as u8]);
    }
    out.extend_from_slice(content);
    out
}

fn seq(parts: &[&[u8]]) -> Vec<u8> {
    der(0x30, &parts.concat())
}

const ECDSA_WITH_SHA256: &[u8] = &[0x06, 0x08, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x04, 0x03, 0x02];
const EC_PUBLIC_KEY: &[u8] = &[0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01];
const PRIME256V1: &[u8] = &[0x06, 0x08, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07];
const COMMON_NAME: &[u8] = &[0x06, 0x03, 0x55, 0x04, 0x03];

fn self_signed(key: &SigningKey) -> Vec<u8> {
    let algorithm = seq(&[ECDSA_WITH_SHA256]);
    let name = seq(&[&der(
        0x31,
        &seq(&[COMMON_NAME, &der(0x0c, b"Sideinstall Web pairing helper")]),
    )]);
    let mut serial = random_bytes::<8>();
    serial[0] &= 0x7f; // positive
    serial[0] |= 0x01; // and no leading zero byte
    let validity = seq(&[&der(0x17, b"250101000000Z"), &der(0x17, b"491231235959Z")]);
    let point = key.verifying_key().to_encoded_point(false);
    let mut bits = vec![0];
    bits.extend_from_slice(point.as_bytes());
    let public_key = seq(&[&seq(&[EC_PUBLIC_KEY, PRIME256V1]), &der(0x03, &bits)]);
    let tbs = seq(&[
        &der(0xa0, &der(0x02, &[2])), // v3
        &der(0x02, &serial),
        &algorithm,
        &name,
        &validity,
        &name,
        &public_key,
    ]);
    let signature: DerSignature = key.sign(&tbs);
    let mut sig_bits = vec![0];
    sig_bits.extend_from_slice(signature.as_bytes());
    seq(&[&tbs, &algorithm, &der(0x03, &sig_bits)])
}

#[cfg(test)]
mod tests {
    use super::*;
    use p256::ecdsa::{VerifyingKey, signature::Verifier};

    /// Reads one DER element: (tag, content, rest).
    fn read(d: &[u8]) -> (u8, &[u8], &[u8]) {
        let (len, start) = match d[1] {
            n if n < 0x80 => (n as usize, 2),
            0x81 => (d[2] as usize, 3),
            _ => (((d[2] as usize) << 8) | d[3] as usize, 4),
        };
        (d[0], &d[start..start + len], &d[start + len..])
    }

    #[test]
    fn makes_a_certificate_signed_by_its_own_key() {
        let id = Identity::generate();
        let (tag, cert, rest) = read(&id.cert);
        assert_eq!((tag, rest.len()), (0x30, 0));
        let (_, _, after_tbs) = read(cert);
        let tbs_der = &cert[..cert.len() - after_tbs.len()];
        let (_, alg, after_alg) = read(after_tbs);
        assert_eq!(alg, ECDSA_WITH_SHA256);
        let (tag, bits, _) = read(after_alg);
        assert_eq!((tag, bits[0]), (0x03, 0));
        let sig = p256::ecdsa::DerSignature::try_from(&bits[1..]).unwrap();
        let verifying = VerifyingKey::from(&id.key);
        verifying.verify(tbs_der, &sig).expect("self-signed");
        assert_eq!(id.fingerprint, <[u8; 32]>::from(Sha256::digest(&id.cert)));
    }
}
