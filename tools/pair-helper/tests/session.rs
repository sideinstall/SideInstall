//! The whole link on loopback, against the built binary: the page's hello,
//! "SIWA", the iPhone connecting, "SIWD", then bytes both ways. CI runs it
//! on Linux, macOS and Windows.

#[allow(dead_code)]
#[path = "../src/dns.rs"]
mod dns;

use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::process::{Child, Command};
use std::time::{Duration, Instant};

struct Helper(Child);

impl Drop for Helper {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn free_port() -> u16 {
    TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn connect(port: u16) -> TcpStream {
    let start = Instant::now();
    loop {
        match TcpStream::connect((Ipv4Addr::LOCALHOST, port)) {
            Ok(s) => {
                s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
                return s;
            }
            Err(e) if start.elapsed() < Duration::from_secs(15) => {
                let _ = e;
                std::thread::sleep(Duration::from_millis(200));
            }
            Err(e) => panic!("the helper never listened on {port}: {e}"),
        }
    }
}

fn read_frame(s: &mut TcpStream) -> (String, String) {
    let mut head = [0u8; 5];
    s.read_exact(&mut head).unwrap();
    let mut text = vec![0u8; head[4] as usize];
    s.read_exact(&mut text).unwrap();
    (
        String::from_utf8_lossy(&head[..4]).into(),
        String::from_utf8_lossy(&text).into(),
    )
}

#[test]
fn page_helper_iphone() {
    let (page_port, device_port) = (free_port(), free_port());
    let _helper = Helper(
        Command::new(env!("CARGO_BIN_EXE_pair-helper"))
            .args([
                "--page-port",
                &page_port.to_string(),
                "--device-port",
                &device_port.to_string(),
            ])
            .spawn()
            .unwrap(),
    );

    // The page: hello with an announcement like the engine's.
    let mut page = connect(page_port);
    let service = dns::Service {
        instance: format!("0D7E8C8B-1C55-4D35-A1AF-5A1B5D1E7E21.{}", dns::SERVICE),
        host: "siw-test.local".into(),
        txt: b"\x0fname=Test Page".to_vec(),
    };
    let lo = [Ipv4Addr::LOCALHOST.into()];
    let announce = dns::announcement(&service, &lo, 50890, 120);
    let goodbye = dns::announcement(&service, &lo, 50890, 0);
    let mut hello = b"SIWH\x01\x7f\x00\x00\x01".to_vec();
    for block in [&announce, &goodbye] {
        hello.extend_from_slice(&(block.len() as u16).to_be_bytes());
        hello.extend_from_slice(block);
    }
    page.write_all(&hello).unwrap();
    let (tag, version) = read_frame(&mut page);
    assert_eq!(tag, "SIWA", "helper said: {version}");
    assert!(version.starts_with("rust "));

    // The iPhone connects; the page hears where from.
    let mut iphone = connect(device_port);
    let (tag, ip) = read_frame(&mut page);
    assert_eq!((tag.as_str(), ip.as_str()), ("SIWD", "127.0.0.1"));

    // Then it's a plain pipe, both ways.
    iphone.write_all(b"from the iPhone").unwrap();
    let mut got = [0u8; 15];
    page.read_exact(&mut got).unwrap();
    assert_eq!(&got, b"from the iPhone");
    page.write_all(b"from the page").unwrap();
    let mut got = [0u8; 13];
    iphone.read_exact(&mut got).unwrap();
    assert_eq!(&got, b"from the page");
}
