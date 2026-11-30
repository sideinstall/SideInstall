//! End-to-end over the real network (TLS + HTTP/1.1 + WebSocket through
//! siw-http, TCP from tokio). Ignored by default:
//! `cargo test -p siw-http --test live -- --ignored --nocapture`

use std::rc::Rc;

use siw_http::{BoxStream, Client, Connector, LocalFuture, Request};

/// Plain TCP from tokio: what Wisp or tailscale-web provide in the browser.
struct Tcp;

impl Connector for Tcp {
    fn connect<'a>(&'a self, host: &'a str, port: u16) -> LocalFuture<'a, std::io::Result<BoxStream>> {
        Box::pin(async move {
            let s = tokio::net::TcpStream::connect((host, port)).await?;
            s.set_nodelay(true)?;
            Ok(Box::new(s) as BoxStream)
        })
    }
}

/// What BariStore sends GrandSlam (claiming a current Mac, spelt "Mac OS X").
fn gsa_headers(req: Request) -> Request {
    req.header("Content-Type", "text/x-xml-plist")
        .header("Accept", "text/x-xml-plist")
        .header("X-Mme-Client-Info", "<MacBookPro18,3> <Mac OS X;26.6;25F84> <com.apple.AuthKit/1 (com.apple.akd/1.0)>")
        .header("User-Agent", "AuthKit/1 (Macintosh; OS X 26.6) (com.apple.akd/1.0)")
        .header("X-Xcode-Version", "14.2 (14C18)")
        .header("X-Apple-App-Info", "com.apple.gs.xcode.auth")
}

#[tokio::test]
#[ignore = "network"]
async fn anisette_client_info() {
    let client = Client::new(Rc::new(Tcp));
    let r = client.send(Request::get("https://new.ani.sidestore.io/v3/client_info")).await.unwrap();
    println!("client_info: HTTP {} {}", r.status, r.text());
    assert_eq!(r.status, 200);
    assert!(r.text().contains("client_info"));
}

#[tokio::test]
#[ignore = "network"]
async fn grandslam_url_bag() {
    let client = Client::new(Rc::new(Tcp));
    let r = client.send(gsa_headers(Request::get("https://gsa.apple.com/grandslam/GsService2/lookup"))).await.unwrap();
    let text = r.text();
    println!("lookup: HTTP {}, {} bytes", r.status, r.body.len());
    for key in ["gsService", "midStartProvisioning", "midFinishProvisioning", "trustedDeviceSecondaryAuth", "validateCode"] {
        let at = text.find(&format!("<key>{key}</key>")).unwrap_or_else(|| panic!("no {key} in the URL bag"));
        println!("  {}", text[at..].lines().take(2).collect::<Vec<_>>().join(" ").trim());
    }
    assert_eq!(r.status, 200);
}

/// The other Apple hosts: the TLS chain verifies (the status does not matter).
#[tokio::test]
#[ignore = "network"]
async fn apple_hosts_verify() {
    let client = Client::new(Rc::new(Tcp));
    for url in [
        "https://gsas.apple.com/",
        "https://developerservices2.apple.com/services/QH65B2/listTeams.action?clientId=XABBG36SBA",
    ] {
        let r = client.send(Request::get(url)).await.unwrap_or_else(|e| panic!("{url}: {e}"));
        println!("{url}: HTTP {}", r.status);
    }
}

/// wss:// through our TLS: the anisette provisioning socket greets us with
/// GiveIdentifier (closed right after; nothing reaches Apple).
#[tokio::test]
#[ignore = "network"]
async fn anisette_provisioning_socket() {
    let client = Client::new(Rc::new(Tcp));
    let mut ws = client.websocket("wss://new.ani.sidestore.io/v3/provisioning_session", &[]).await.unwrap();
    let first = ws.next_text().await.unwrap();
    println!("provisioning_session: {first:?}");
    ws.close().await;
    assert!(first.unwrap_or_default().contains("GiveIdentifier"));
}

/// Chunked answers and redirects from a public server.
#[tokio::test]
#[ignore = "network"]
async fn download_with_redirect() {
    let client = Client::new(Rc::new(Tcp));
    let mut total = 0u64;
    let r = client
        .download(Request::get("http://github.com/sideinstall"), &mut |p, n, t| {
            total = n;
            let _ = (p, t);
            Ok(())
        })
        .await
        .unwrap();
    println!("download: HTTP {}, {total} bytes", r.status);
    assert!(total > 0 || r.status != 200);
}
