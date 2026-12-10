//! Integration tier: the transfer engine against real servers from
//! `tests/integration/compose.yaml` (SeaweedFS S3, rclone WebDAV, vsftpd FTP,
//! Mosquitto MQTT). Run with `tests/integration/run.sh`, or:
//!   MN_IT=1 cargo test -p mn-transfer --test it_services -- --ignored
use mn_transfer::endpoint::{self, Endpoint, FtpTls};
use mn_transfer::mqtt::{self, Broker};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

fn on() -> bool {
    std::env::var("MN_IT").is_ok()
}

fn noop(_: u64, _: Option<u64>) {}

/// Put a file, list it back, download it, compare.
async fn round_trip(ep: &Endpoint, dir: &str) {
    let client = reqwest::Client::new();
    let t = tempfile::tempdir().unwrap();
    let body: Vec<u8> = (0..300_000u32).map(|i| (i * 31 % 251) as u8).collect();
    let src = t.path().join("firmware.bin");
    std::fs::write(&src, &body).unwrap();
    let remote = endpoint::join(dir, "firmware.bin");
    let cancel = CancellationToken::new();
    let n = endpoint::put(&client, ep, &src, &remote, &cancel, &noop).await.expect("put");
    assert_eq!(n, body.len() as u64);
    let listed = endpoint::list(&client, ep, dir).await.expect("list");
    let e = listed.iter().find(|e| e.name == "firmware.bin").unwrap_or_else(|| panic!("not listed: {listed:?}"));
    assert_eq!(e.size, Some(body.len() as u64), "{e:?}");
    let dest = t.path().join("back.bin");
    endpoint::get(&client, ep, &e.path, &dest, &cancel, &noop).await.expect("get");
    assert_eq!(std::fs::read(&dest).unwrap(), body, "downloaded bytes differ");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs tests/integration services (MN_IT=1)"]
async fn s3_seaweedfs() {
    if !on() {
        return;
    }
    let ep = Endpoint::S3 { endpoint: "http://127.0.0.1:18333".into(), region: "us-east-1".into(), bucket: "mn-it".into(), access_key: "mnadmin".into(), secret_key: Some("mnadmin-secret".into()), path_style: true };
    round_trip(&ep, "builds/2026").await;
    // A wrong secret must be refused by the server (signatures are checked).
    let bad = Endpoint::S3 { endpoint: "http://127.0.0.1:18333".into(), region: "us-east-1".into(), bucket: "mn-it".into(), access_key: "mnadmin".into(), secret_key: Some("wrong".into()), path_style: true };
    assert!(endpoint::list(&reqwest::Client::new(), &bad, "builds").await.is_err(), "bad signature accepted");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs tests/integration services (MN_IT=1)"]
async fn webdav_rclone() {
    if !on() {
        return;
    }
    let ep = Endpoint::Webdav { url: "http://127.0.0.1:18080/".into(), user: Some("mn".into()), password: Some("mnpass".into()) };
    round_trip(&ep, "").await;
    let bad = Endpoint::Webdav { url: "http://127.0.0.1:18080/".into(), user: Some("mn".into()), password: Some("nope".into()) };
    assert!(endpoint::list(&reqwest::Client::new(), &bad, "").await.is_err());
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs tests/integration services (MN_IT=1)"]
async fn ftp_vsftpd() {
    if !on() {
        return;
    }
    let ep = Endpoint::Ftp { host: "127.0.0.1".into(), port: Some(18021), user: Some("mn".into()), password: Some("mnpass".into()), tls: FtpTls::None };
    round_trip(&ep, "").await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs tests/integration services (MN_IT=1)"]
async fn mqtt_mosquitto() {
    if !on() {
        return;
    }
    let b = Broker { host: "127.0.0.1".into(), port: Some(18830), tls: false, user: None, password: None };
    let got = Arc::new(Mutex::new(Vec::new()));
    let cancel = CancellationToken::new();
    let (g2, c2, b2) = (got.clone(), cancel.clone(), b.clone());
    let sub = tokio::spawn(async move { mqtt::subscribe(&b2, &["bench/#".to_string()], &c2, move |m| g2.lock().unwrap().push(m)).await });
    tokio::time::sleep(Duration::from_millis(500)).await;
    mqtt::publish(&b, "bench/psu/voltage", b"5.02", 1, false).await.expect("publish");
    mqtt::publish(&b, "bench/retained", b"hello", 1, true).await.expect("publish retained");
    for _ in 0..40 {
        if got.lock().unwrap().len() >= 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    cancel.cancel();
    sub.await.unwrap().expect("subscribe ran");
    {
        let got = got.lock().unwrap();
        assert!(got.iter().any(|m| m.topic == "bench/psu/voltage" && m.payload == "5.02"), "{got:?}");
    }
    // A new subscriber gets the retained message.
    let late = Arc::new(Mutex::new(Vec::new()));
    let cancel = CancellationToken::new();
    let (l2, c2) = (late.clone(), cancel.clone());
    let sub = tokio::spawn(async move { mqtt::subscribe(&b, &["bench/retained".to_string()], &c2, move |m| l2.lock().unwrap().push(m)).await });
    tokio::time::sleep(Duration::from_millis(800)).await;
    cancel.cancel();
    sub.await.unwrap().unwrap();
    assert!(late.lock().unwrap().iter().any(|m| m.retained && m.payload == "hello"));
}
