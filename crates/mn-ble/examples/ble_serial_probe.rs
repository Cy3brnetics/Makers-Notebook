//! Probe a BLE "serial" radio (FFE0/FFE1) with read-only commands:
//!   cargo run -p mn-ble --example ble_serial_probe -- 70:19:88:E7:47:70
//! Sends the program-mode greeting, `F` (identify) and `M` (model) and prints
//! every notification. Never sends a write-to-memory command.
use btleplug::api::{Central, Manager as _, Peripheral as _, ScanFilter, WriteType};
use btleplug::platform::Manager;
use futures_util::StreamExt;
use std::time::Duration;
use uuid::Uuid;

#[tokio::main]
async fn main() {
    let addr = std::env::args().nth(1).expect("address").to_uppercase();
    let adapter = Manager::new().await.unwrap().adapters().await.unwrap().into_iter().next().expect("adapter");
    adapter.start_scan(ScanFilter::default()).await.unwrap();
    let mut dev = None;
    for _ in 0..30 {
        for p in adapter.peripherals().await.unwrap() {
            if p.address().to_string().to_uppercase() == addr {
                dev = Some(p);
            }
        }
        if dev.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    let p = dev.expect("radio not found (is Bluetooth on in its menu?)");
    p.connect().await.expect("connect");
    p.discover_services().await.unwrap();
    for c in p.characteristics() {
        let val = if c.properties.contains(btleplug::api::CharPropFlags::READ) { p.read(&c).await.ok() } else { None };
        println!("char {} props {:?} {}", c.uuid, c.properties, val.map(|v| format!("= {:02x?} {:?}", v, String::from_utf8_lossy(&v))).unwrap_or_default());
    }
    if std::env::args().nth(2).as_deref() == Some("info") {
        let _ = p.disconnect().await;
        return;
    }
    let ffe1 = Uuid::parse_str("0000ffe1-0000-1000-8000-00805f9b34fb").unwrap();
    let chars = p.characteristics();
    let notify = chars.iter().find(|c| c.uuid == ffe1).expect("ffe1").clone();
    p.subscribe(&notify).await.expect("subscribe");
    let mut stream = p.notifications().await.unwrap();
    let rx = tokio::spawn(async move {
        while let Some(n) = stream.next().await {
            println!("  << {} {:02x?} {:?}", n.uuid, n.value, String::from_utf8_lossy(&n.value));
        }
    });
    let c = chars.iter().find(|c| c.uuid == ffe1).unwrap().clone();
    let variants: Vec<(&str, Vec<Vec<u8>>)> = vec![
        ("COLORPRO whole", vec![b"PROGRAMCOLORPROU".to_vec()]),
        ("BFNORMAL whole", vec![b"PROGRAMBFNORMALU".to_vec()]),
        ("COLORPRO byte by byte", b"PROGRAMCOLORPROU".iter().map(|b| vec![*b]).collect()),
        ("COLORPRO + CRLF", vec![b"PROGRAMCOLORPROU\r\n".to_vec()]),
        ("uv5r magic", vec![vec![0x50, 0xBB, 0xFF, 0x20, 0x12, 0x07, 0x25]]),
    ];
    for (label, parts) in variants {
        println!(">> {label}");
        for part in parts {
            if let Err(e) = p.write(&c, &part, WriteType::WithoutResponse).await {
                println!("   write failed: {e}");
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
        tokio::time::sleep(Duration::from_millis(2500)).await;
        let _ = p.write(&c, b"E", WriteType::WithoutResponse).await;
        tokio::time::sleep(Duration::from_millis(1500)).await;
    }
    rx.abort();
    let _ = p.disconnect().await;
}
