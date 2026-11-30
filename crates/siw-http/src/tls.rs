//! TLS done here (rustls with the RustCrypto provider), so whatever carries
//! the TCP bytes (a Wisp relay, tailscale-web) only ever sees ciphertext.
//!
//! Trust: the Mozilla roots (webpki-roots) plus Apple's own roots, which
//! some Apple hosts chain to and Mozilla does not carry: gsa.apple.com and
//! gsas.apple.com chain to "Apple Root CA" through "Apple Server
//! Authentication CA" (checked 2026-11-30). The certificates are the ones
//! BariStore (MIT) ships in assets/certs.

use std::sync::{Arc, OnceLock};

use rustls::{ClientConfig, RootCertStore};
use rustls_pki_types::{CertificateDer, ServerName};

use crate::{BoxStream, Error};

/// Apple Root CA (RSA, 2006–2035), SHA-256
/// B0:B1:73:0E:CB:C7:FF:45:05:14:2C:49:F1:29:5E:6E:DA:6B:CA:ED:7E:2C:68:C5:BE:91:B5:A1:10:01:F0:24.
const APPLE_ROOT_CA: &[u8] = include_bytes!("../certs/AppleRootCA.cer");
/// Apple Root CA - G3 (ECDSA P-384, 2014–2039), SHA-256
/// 63:34:3A:BF:B8:9A:6A:03:EB:B5:7E:9B:3F:5F:A7:BE:7C:4F:5C:75:6F:30:17:B3:A8:C4:88:C3:65:3E:91:79.
const APPLE_ROOT_CA_G3: &[u8] = include_bytes!("../certs/AppleRootCAG3.cer");

/// The shared client configuration (built once: parsing the roots is not free).
pub(crate) fn config() -> Arc<ClientConfig> {
    static CONFIG: OnceLock<Arc<ClientConfig>> = OnceLock::new();
    CONFIG.get_or_init(build).clone()
}

fn build() -> Arc<ClientConfig> {
    let mut roots = RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
    for der in [APPLE_ROOT_CA, APPLE_ROOT_CA_G3] {
        roots.add(CertificateDer::from(der)).expect("Apple root certificate");
    }
    let mut config = ClientConfig::builder_with_provider(Arc::new(rustls_rustcrypto::provider()))
        .with_safe_default_protocol_versions()
        .expect("TLS 1.2 and 1.3 with the RustCrypto provider")
        .with_root_certificates(roots)
        .with_no_client_auth();
    // Only HTTP/1.1 is spoken here (also on WebSocket upgrades).
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Arc::new(config)
}

/// TLS to `host` over `tcp`; the certificate is checked against the roots above.
pub(crate) async fn connect(host: &str, tcp: BoxStream) -> Result<BoxStream, Error> {
    Ok(connect_with_info(host, tcp).await?.0)
}

/// What a TLS handshake settled on, for a debug trace.
pub(crate) struct TlsInfo {
    /// "TLS 1.3".
    pub version: String,
    /// "TLS13_AES_128_GCM_SHA256".
    pub cipher: String,
    pub alpn: Option<String>,
    /// Certificates the server sent, leaf first.
    pub chain: usize,
}

/// [`connect`], also saying what the handshake settled on.
pub(crate) async fn connect_with_info(host: &str, tcp: BoxStream) -> Result<(BoxStream, TlsInfo), Error> {
    let name = ServerName::try_from(host.to_string()).map_err(|_| Error::Url(format!("not a TLS server name: {host}")))?;
    let tls = tokio_rustls::TlsConnector::from(config())
        .connect(name, tcp)
        .await
        .map_err(|e| Error::Tls(format!("{host}: {e}")))?;
    let (_, session) = tls.get_ref();
    let info = TlsInfo {
        version: session
            .protocol_version()
            .map(|v| format!("{v:?}").replace("TLSv1_", "TLS 1."))
            .unwrap_or_else(|| "TLS".into()),
        cipher: session.negotiated_cipher_suite().map(|c| format!("{:?}", c.suite())).unwrap_or_default(),
        alpn: session.alpn_protocol().map(|p| String::from_utf8_lossy(p).into_owned()),
        chain: session.peer_certificates().map_or(0, |c| c.len()),
    };
    Ok((Box::new(tls), info))
}

#[cfg(test)]
mod tests {
    #[test]
    fn roots_load() {
        let c = super::config();
        assert_eq!(c.alpn_protocols, vec![b"http/1.1".to_vec()]);
    }
}
