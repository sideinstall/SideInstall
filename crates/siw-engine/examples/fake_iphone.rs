//! A stand-in iPhone for testing "Get Pairing File" without a device.
//!
//! It plays the iPhone's side of device-initiated pairing (the rppairing
//! "host" role and the SRP client) against the LAN helper's device port:
//! the same conversation Settings › Developer Mode › "Pair with …" has. The
//! setup code is read from stdin, as a person would type it, or from a file
//! once it appears (for runs without a terminal).
//!
//!   cargo run -p siw-engine --example fake_iphone -- 127.0.0.1:50890
//!   cargo run -p siw-engine --example fake_iphone -- 127.0.0.1:50890 --pin-file /tmp/pin.txt
//!
//! idevice's client always asks for pair-verify in its handshake, which a
//! pairable host refuses, so the handshake is written here by hand; the rest
//! is idevice's own pair-setup.

use idevice::remote_pairing::{RemotePairingClient, RpPairingFile, RpPairingSocket};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    let addr = args.get(1).cloned().unwrap_or_else(|| "127.0.0.1:50890".into());
    let pin_file = args.iter().position(|a| a == "--pin-file").and_then(|i| args.get(i + 1)).cloned();
    let mut stream = tokio::net::TcpStream::connect(&addr).await?;
    println!("connected to {addr}");

    let body = serde_json::to_vec(&serde_json::json!({
        "message": {"plain": {"_0": {"request": {"_0": {"handshake": {"_0": {
            "hostOptions": {"attemptPairVerify": false},
            "wireProtocolVersion": 26,
        }}}}}}},
        "originatedBy": "host",
        "sequenceNumber": 0,
    }))?;
    let mut frame = b"RPPairing".to_vec();
    frame.extend_from_slice(&(body.len() as u16).to_be_bytes());
    frame.extend_from_slice(&body);
    stream.write_all(&frame).await?;

    let mut head = [0u8; 11];
    stream.read_exact(&mut head).await?;
    assert_eq!(&head[..9], b"RPPairing", "not an RPPairing answer");
    let mut reply = vec![0u8; u16::from_be_bytes([head[9], head[10]]) as usize];
    stream.read_exact(&mut reply).await?;
    let reply: serde_json::Value = serde_json::from_slice(&reply)?;
    let info = &reply["message"]["plain"]["_0"]["response"]["_1"]["handshake"]["_0"]["peerDeviceInfo"];
    println!("host answered the handshake: name {} model {}", info["name"], info["model"]);

    let mut client = RemotePairingClient::new(RpPairingSocket::new(stream), "fake-iphone");
    let mut ours = RpPairingFile::generate("fake-iphone");
    client
        .pair(&mut ours, || {
            let pin_file = pin_file.clone();
            async move {
                if let Some(path) = pin_file {
                    println!("waiting for the code in {path}");
                    loop {
                        if let Ok(text) = std::fs::read_to_string(&path) {
                            let code: String = text.chars().filter(char::is_ascii_digit).collect();
                            if code.len() == 6 {
                                return code;
                            }
                        }
                        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                    }
                }
                println!("enter the code the page shows:");
                let mut line = String::new();
                BufReader::new(tokio::io::stdin()).read_line(&mut line).await.ok();
                line.trim().replace(' ', "")
            }
        })
        .await?;
    let host = client.paired_peer_device()?;
    println!("PAIRED with host {} ({}), its identifier {}", host.name, host.model, host.account_id);
    Ok(())
}
