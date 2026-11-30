//! The page's side of "Get Pairing File", natively: for testing the mDNS
//! relays (web/… pair-helper.sh / pair-helper.swift in the website repo)
//! without a browser. Pair it with `fake_iphone` (or a real iPhone).
//!
//!   cargo run -p siw-engine --example pair_page -- 127.0.0.1:50891 192.168.1.10 [pin-file]
//!
//! The second argument is the relay's LAN address (what the page user types);
//! it goes in the announcement's A record. The code is printed, and written
//! to the pin file when one is given (fake_iphone --pin-file reads it).

use std::net::{IpAddr, Ipv4Addr};

use idevice::remote_pairing::{PairableHost, PairableHostInfo, RpPairingFile, RpPairingSocket};
use siw_engine::mdns::{Announcement, TTL};
use siw_engine::pair_host::{MODEL, hello, read_frame, unique_suffix};
use tokio::io::AsyncWriteExt;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    let relay = args.get(1).cloned().unwrap_or_else(|| "127.0.0.1:50891".into());
    let address: IpAddr = args.get(2).map(|a| a.parse()).transpose()?.unwrap_or(IpAddr::V4(Ipv4Addr::LOCALHOST));
    // Over IPv6 the page sends 0.0.0.0 as the interface, like the engine does.
    let interface = match address {
        IpAddr::V4(a) => a,
        IpAddr::V6(_) => Ipv4Addr::UNSPECIFIED,
    };
    let pin_file = args.get(3).cloned();

    let suffix = unique_suffix();
    let mut file = RpPairingFile::generate(&format!("sideinstall-web-{suffix}"));
    let mut info = PairableHostInfo::generate("Sideinstall Web", MODEL);
    info.identifier = file.identifier().to_string();
    let txt = info.mdns_txt_records(file.identifier());
    let label = format!("siw-{suffix}");
    let advert = Announcement { instance: file.identifier(), host_label: &label, address: address.into(), port: 50890, txt: &txt };

    let mut stream = tokio::net::TcpStream::connect(&relay).await?;
    stream.write_all(&hello(interface, &advert.packet(TTL), &advert.packet(0))).await?;
    let (tag, version) = read_frame(&mut stream).await.map_err(|e| e.to_string())?;
    println!("relay answered {} {version}", String::from_utf8_lossy(&tag));
    println!("announcing {} ({})", file.identifier(), txt.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(" "));
    let (tag, ip) = read_frame(&mut stream).await.map_err(|e| e.to_string())?;
    println!("relay answered {} from {ip}", String::from_utf8_lossy(&tag));

    let mut host = PairableHost::new(RpPairingSocket::new_device(stream), info);
    let result = host
        .accept(&mut file, |code| {
            println!("CODE {code}");
            if let Some(path) = &pin_file {
                let _ = std::fs::write(path, &code);
            }
            async {}
        })
        .await;
    match result {
        Ok(peer) => println!("PAIRED with {} ({}) {}", peer.name, peer.model, peer.remotepairing_udid),
        Err(e) => println!("pairing ended: {e}"),
    }
    Ok(())
}
