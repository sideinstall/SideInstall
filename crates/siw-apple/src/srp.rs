// Adapted from BariStore (MIT), src/srp.rs (client side and its tests)

//! SRP-6a client for Apple's GrandSlam sign-in (RFC 5054 2048-bit group,
//! SHA-256).
//!
//! Conventions (as Apple and the RustCrypto `srp` crate use them):
//! k = H(N | PAD(g)), u = H(PAD(A) | PAD(B)), K = H(S),
//! M1 = H(H(N) xor H(PAD(g)) | H(I) | s | A | B | K), M2 = H(A | M1 | K),
//! numbers hashed as minimal big-endian bytes unless padded (PAD = |N| bytes).
//! M1 hashes PAD(g) (srp 0.7.0-rc.3 `compute_m1_rfc5054(g_no_pad = false)`,
//! which isideload signs in with); H(g) there makes Apple answer -22406
//! "enter the correct password" for a right password (seen on device
//! 2026-11-21). GrandSlam leaves the user out of x: x = H(s | H(":" P)).

use num_bigint::BigUint;
use sha2::{Digest, Sha256};

fn digest(parts: &[&[u8]]) -> Vec<u8> {
    let mut h = Sha256::new();
    for p in parts {
        h.update(p);
    }
    h.finalize().to_vec()
}

pub struct Group {
    pub n: BigUint,
    pub g: BigUint,
}

const N_2048: &str = "AC6BDB41324A9A9BF166DE5E1389582FAF72B6651987EE07FC3192943DB56050\
A37329CBB4A099ED8193E0757767A13DD52312AB4B03310DCD7F48A9DA04FD50\
E8083969EDB767B0CF6095179A163AB3661A05FBD5FAAAE82918A9962F0B93B8\
55F97993EC975EEAA80D740ADBF4FF747359D041D5C33EA71D281E446B14773B\
CA97B43A23FB801676BD207A436C6481F1D2B9078717461A5B9D32E688F87748\
544523B524B0D57D5EA77A2775D2ECFA032CFBDBF52FB3786160279004E57AE6\
AF874E7303CE53299CCC041C7BC308D82A5698F3A8D0C38271AE35F8E9DBFBB6\
94B5C803D89F7AE435DE236D525F54759B65E372FCD68EF20FA7111F9E4AFF73";

impl Group {
    pub fn rfc5054_2048() -> Self {
        Group { n: BigUint::parse_bytes(N_2048.as_bytes(), 16).unwrap(), g: 2u32.into() }
    }

    pub fn len(&self) -> usize {
        self.n.bits().div_ceil(8) as usize
    }

    fn pad(&self, v: &BigUint) -> Vec<u8> {
        let raw = v.to_bytes_be();
        let mut out = vec![0u8; self.len().saturating_sub(raw.len())];
        out.extend_from_slice(&raw);
        out
    }

    fn hn(&self, parts: &[&[u8]]) -> BigUint {
        BigUint::from_bytes_be(&digest(parts))
    }

    fn k(&self) -> BigUint {
        self.hn(&[&self.n.to_bytes_be(), &self.pad(&self.g)])
    }

    fn u(&self, a: &BigUint, b: &BigUint) -> BigUint {
        self.hn(&[&self.pad(a), &self.pad(b)])
    }

    /// `b` as the peer sent it (srp 0.7 hashes B's bytes as received).
    fn m1(&self, user: &[u8], salt: &[u8], a: &BigUint, b: &[u8], key: &[u8]) -> Vec<u8> {
        let hn = digest(&[&self.n.to_bytes_be()]);
        let hg = digest(&[&self.pad(&self.g)]);
        let xor: Vec<u8> = hn.iter().zip(hg.iter()).map(|(x, y)| x ^ y).collect();
        let hi = digest(&[user]);
        digest(&[&xor, &hi, salt, &a.to_bytes_be(), b, key])
    }

    fn m2(&self, a: &BigUint, m1: &[u8], key: &[u8]) -> Vec<u8> {
        digest(&[&a.to_bytes_be(), m1, key])
    }
}

/// Constant-time byte comparison.
pub fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// x = H(s | H(":" P)); GrandSlam leaves the user out of x.
pub fn x_without_user(group: &Group, salt: &[u8], password: &[u8]) -> BigUint {
    let inner = digest(&[b":", password]);
    group.hn(&[salt, &inner])
}

pub struct Client<'g> {
    group: &'g Group,
    a: BigUint,
    big_a: BigUint,
}

pub struct ClientSession {
    /// The premaster secret S (minimal bytes): GrandSlam derives the key of
    /// its encrypted session data from S itself (isideload `usr.key()`).
    pub premaster: Vec<u8>,
    pub proof: Vec<u8>,
    expected_server_proof: Vec<u8>,
}

impl ClientSession {
    pub fn verify_server(&self, proof: &[u8]) -> bool {
        same(&self.expected_server_proof, proof)
    }
}

impl<'g> Client<'g> {
    pub fn new(group: &'g Group) -> Self {
        // A full-width A makes padded and unpadded hashing agree.
        loop {
            let mut secret = [0u8; 32];
            siw_http::random_bytes(&mut secret);
            let a = BigUint::from_bytes_be(&secret);
            let big_a = group.g.modpow(&a, &group.n);
            if big_a.to_bytes_be().len() == group.len() {
                return Client { group, a, big_a };
            }
        }
    }

    #[cfg(test)]
    fn with_secret(group: &'g Group, a: BigUint) -> Self {
        let big_a = group.g.modpow(&a, &group.n);
        Client { group, a, big_a }
    }

    pub fn public(&self) -> Vec<u8> {
        self.big_a.to_bytes_be()
    }

    /// `x` from [`x_without_user`].
    pub fn process(&self, user: &[u8], salt: &[u8], server_public: &[u8], x: &BigUint) -> Result<ClientSession, String> {
        let g = self.group;
        let big_b = BigUint::from_bytes_be(server_public);
        if (&big_b % &g.n) == BigUint::from(0u32) {
            return Err("invalid SRP server public value".into());
        }
        let u = g.u(&self.big_a, &big_b);
        let kv = (g.k() * g.g.modpow(x, &g.n)) % &g.n;
        let base = ((&big_b + &g.n) - kv) % &g.n;
        let s = base.modpow(&(&self.a + &u * x), &g.n);
        let premaster = s.to_bytes_be();
        let key = digest(&[&premaster]);
        let proof = g.m1(user, salt, &self.big_a, server_public, &key);
        let expected_server_proof = g.m2(&self.big_a, &proof, &key);
        Ok(ClientSession { premaster, proof, expected_server_proof })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
    }

    fn to_hex(b: &[u8]) -> String {
        b.iter().map(|x| format!("{x:02x}")).collect()
    }

    /// The server's side, as GrandSlam computes it (test only).
    struct Server<'g> {
        group: &'g Group,
        user: Vec<u8>,
        salt: Vec<u8>,
        v: BigUint,
        b: BigUint,
        big_b: BigUint,
    }

    impl<'g> Server<'g> {
        fn new(group: &'g Group, user: &[u8], salt: &[u8], x: &BigUint) -> Self {
            let v = group.g.modpow(x, &group.n);
            let b = BigUint::from_bytes_be(&[0x5a; 32]);
            let big_b = (group.k() * &v + group.g.modpow(&b, &group.n)) % &group.n;
            Server { group, user: user.to_vec(), salt: salt.to_vec(), v, b, big_b }
        }

        /// (client proof, server proof, K) for the client's A.
        fn process(&self, client_public: &[u8]) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
            let g = self.group;
            let a = BigUint::from_bytes_be(client_public);
            let u = g.u(&a, &self.big_b);
            let s = (&a * self.v.modpow(&u, &g.n)).modpow(&self.b, &g.n);
            let key = digest(&[&s.to_bytes_be()]);
            let m1 = g.m1(&self.user, &self.salt, &a, &self.big_b.to_bytes_be(), &key);
            let m2 = g.m2(&a, &m1, &key);
            (m1, m2, key)
        }
    }

    #[test]
    fn grandslam_shape_agrees() {
        let group = Group::rfc5054_2048();
        let salt = [3u8; 16];
        let x = x_without_user(&group, &salt, b"derived-password-key");
        let server = Server::new(&group, b"user@example.com", &salt, &x);
        let client = Client::new(&group);
        assert_eq!(client.public().len(), 256);
        let c = client.process(b"user@example.com", &salt, &server.big_b.to_bytes_be(), &x).unwrap();
        let (m1, m2, key) = server.process(&client.public());
        assert!(same(&c.proof, &m1));
        assert!(c.verify_server(&m2));
        assert_eq!(digest(&[&c.premaster]), key);
    }

    #[test]
    fn wrong_password_is_detected() {
        let group = Group::rfc5054_2048();
        let salt = [1u8; 16];
        let good = x_without_user(&group, &salt, b"right");
        let bad = x_without_user(&group, &salt, b"wrong");
        let server = Server::new(&group, b"u", &salt, &good);
        let client = Client::new(&group);
        let c = client.process(b"u", &salt, &server.big_b.to_bytes_be(), &bad).unwrap();
        let (m1, m2, _) = server.process(&client.public());
        assert!(!same(&c.proof, &m1));
        assert!(!c.verify_server(&m2));
        assert!(client.process(b"u", &salt, &group.n.to_bytes_be(), &good).is_err());
    }

    #[test]
    fn grandslam_client_matches_the_python_sign_in() {
        // Vector from BariStore's earlier Python sign-in (device-proven, a
        // port of what isideload gets from srp 0.7.0-rc.3): a = 07…07,
        // b = 05…05, salt 00..0f, password key 42…42.
        let group = Group::rfc5054_2048();
        let client = Client::with_secret(&group, BigUint::from_bytes_be(&[7u8; 32]));
        let b_pub = hex(concat!(
            "5ed0b35d53a999d45bc4972fbcc70eed825fe30c1e47242189c5f40e2f17dbc7",
            "45024eb2e6bd76dddf10fd7a6e20395bb9a4e596700adb971b33fb1ae9beb849",
            "0d7124c481340eedd6737e1e74b1ab2b119c556dfc43bd482f9734b9c2a7621f",
            "92144a175ca321a54fd09b1b93bb89b64f255473f0209d83d6e1522138db5651",
            "13c1db3118d93f969e094e9012ee39352d354e30acd3d8e109f9b03d8424cd10",
            "4634d62e0f64c836581996adb663cbf61810e2e52879cc890657275663abc86c",
            "3559d348b95e65b06b208b0d836ca28e96c9ea35fde48b5ffdf42d9465db7f4f",
            "333762e12e44ff6c23964572dd7553a08a952723d2599c3a644e8a69e323e369",
        ));
        let salt: Vec<u8> = (0u8..16).collect();
        let x = x_without_user(&group, &salt, &[0x42u8; 32]);
        let session = client.process(b"someone@icloud.com", &salt, &b_pub, &x).unwrap();
        assert_eq!(to_hex(&session.proof), "e3093018ead5d2d94060f8234b5c54f40b0749f95dc0419099096f2e8b468adc");
        assert_eq!(to_hex(&session.premaster[..32]), "3f705becd05cbdbbc79b819dbd36ace57cab341e77bcc0fcc4699ea5a722b285");
    }
}
