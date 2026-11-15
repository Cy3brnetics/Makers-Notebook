//! Wireless firmware upload to microcontrollers (§3.8.2).
//!
//! - **ArduinoOTA (espota)** for ESP32 (UDP 3232) and ESP8266 (UDP 8266):
//!   a UDP invitation `0 <tcp port> <size> <md5>`, optional MD5 challenge
//!   (`AUTH <nonce>` → `200 <cnonce> <md5(md5(pw):nonce:cnonce)>`), then the
//!   board connects back over TCP and receives the image; it acknowledges
//!   each chunk and ends with `OK`.
//! - **HTTP update pages**: the `WebUpdate`/`HTTPUpdateServer` sketches
//!   (multipart POST to `/update`) and ElegantOTA v3 (`/ota/start` then
//!   `/ota/upload`). Pico W and STM32 HTTP bootloaders that accept a
//!   multipart POST use the same path with a custom URL.

use crate::{hex, Progress, Result, TransferError};
use md5::{Digest, Md5};
use serde::{Deserialize, Serialize};
use std::net::SocketAddr;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, UdpSocket};
use tokio_util::sync::CancellationToken;

pub const ESP32_PORT: u16 = 3232;
pub const ESP8266_PORT: u16 = 8266;
const CHUNK: usize = 1460;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Target {
    /// Application firmware.
    Flash,
    /// File system image (SPIFFS / LittleFS).
    Filesystem,
}

fn md5_hex(b: &[u8]) -> String {
    hex(&Md5::digest(b))
}

async fn recv_text(sock: &UdpSocket, timeout: Duration) -> Result<String> {
    let mut buf = [0u8; 128];
    let (n, _) = tokio::time::timeout(timeout, sock.recv_from(&mut buf)).await.map_err(|_| TransferError::Protocol("the board did not answer the OTA invitation (is it on, on this network, and running ArduinoOTA?)".into()))??;
    Ok(String::from_utf8_lossy(&buf[..n]).trim().to_string())
}

/// Upload `image` to an ArduinoOTA board at `addr` (e.g. `192.168.1.40:3232`).
pub async fn espota(addr: SocketAddr, image: &[u8], target: Target, password: Option<&str>, cancel: &CancellationToken, progress: Progress<'_>) -> Result<()> {
    if image.is_empty() {
        return Err(TransferError::Invalid("the firmware image is empty".into()));
    }
    let listener = TcpListener::bind(("0.0.0.0", 0)).await?;
    let tcp_port = listener.local_addr()?.port();
    let udp = UdpSocket::bind(("0.0.0.0", 0)).await?;
    udp.connect(addr).await?;
    let md5 = md5_hex(image);
    let cmd = match target {
        Target::Flash => 0,
        Target::Filesystem => 100,
    };
    let invite = format!("{cmd} {tcp_port} {} {md5}\n", image.len());
    let mut reply = String::new();
    for _ in 0..3 {
        udp.send(invite.as_bytes()).await?;
        match recv_text(&udp, Duration::from_secs(3)).await {
            Ok(r) => {
                reply = r;
                break;
            }
            Err(e) if reply.is_empty() => {
                if cancel.is_cancelled() {
                    return Err(TransferError::Cancelled);
                }
                let _ = e;
            }
            Err(e) => return Err(e),
        }
    }
    if reply.is_empty() {
        return Err(TransferError::Protocol("the board did not answer the OTA invitation (is it on, on this network, and running ArduinoOTA?)".into()));
    }
    if let Some(nonce) = reply.strip_prefix("AUTH ") {
        let pw = password.ok_or_else(|| TransferError::Protocol("the board asks for an OTA password".into()))?;
        let cnonce = md5_hex(format!("{}{}{}{}", image.len(), md5, nonce, tcp_port).as_bytes());
        let result = md5_hex(format!("{}:{}:{}", md5_hex(pw.as_bytes()), nonce.trim(), cnonce).as_bytes());
        udp.send(format!("200 {cnonce} {result}\n").as_bytes()).await?;
        let r = recv_text(&udp, Duration::from_secs(10)).await?;
        if r != "OK" {
            return Err(TransferError::Protocol("wrong OTA password".into()));
        }
    } else if reply != "OK" {
        return Err(TransferError::Protocol(format!("unexpected reply to the OTA invitation: {reply}")));
    }
    let (mut conn, _) = tokio::select! {
        r = tokio::time::timeout(Duration::from_secs(15), listener.accept()) => r.map_err(|_| TransferError::Protocol("the board accepted the invitation but did not connect back (a firewall may block incoming TCP)".into()))??,
        _ = cancel.cancelled() => return Err(TransferError::Cancelled),
    };
    let total = image.len() as u64;
    let mut sent = 0u64;
    let mut ack = [0u8; 32];
    for chunk in image.chunks(CHUNK) {
        if cancel.is_cancelled() {
            return Err(TransferError::Cancelled);
        }
        conn.write_all(chunk).await?;
        sent += chunk.len() as u64;
        progress(sent, Some(total));
        // The board acknowledges each chunk with the number of bytes received.
        let n = tokio::time::timeout(Duration::from_secs(10), conn.read(&mut ack)).await.map_err(|_| TransferError::Protocol("the board stopped acknowledging".into()))??;
        if n == 0 {
            return Err(TransferError::Protocol("the board closed the connection during the upload".into()));
        }
        if ack[..n].contains(&b'E') {
            return Err(TransferError::Protocol(format!("the board reported an error: {}", String::from_utf8_lossy(&ack[..n]).trim())));
        }
        if ack[..n].windows(2).any(|w| w == b"OK") {
            return if sent == total { Ok(()) } else { Err(TransferError::Protocol("the board ended the upload early".into())) };
        }
    }
    // Wait for the final OK (the board verifies the MD5 first).
    let mut tail = Vec::new();
    loop {
        let n = tokio::time::timeout(Duration::from_secs(60), conn.read(&mut ack)).await.map_err(|_| TransferError::Protocol("no final OK from the board".into()))??;
        if n == 0 {
            return Err(TransferError::Protocol(format!("the board closed the connection without OK ({})", String::from_utf8_lossy(&tail).trim())));
        }
        tail.extend_from_slice(&ack[..n]);
        if tail.windows(2).any(|w| w == b"OK") {
            return Ok(());
        }
        if tail.contains(&b'E') {
            return Err(TransferError::Protocol(format!("the board rejected the image: {}", String::from_utf8_lossy(&tail).trim())));
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HttpFlavor {
    /// `POST <url>` multipart (`WebUpdate`, `ESP8266HTTPUpdateServer`, custom bootloaders).
    Multipart,
    /// ElegantOTA v3: `GET /ota/start?mode=fr&hash=<md5>` then `POST /ota/upload`.
    ElegantOta,
}

fn multipart(field: &str, file_name: &str, data: &[u8]) -> (String, Vec<u8>) {
    let boundary = format!("----makersnotebook{}", md5_hex(data).get(..16).unwrap_or("0"));
    let mut body = Vec::with_capacity(data.len() + 256);
    body.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{field}\"; filename=\"{file_name}\"\r\nContent-Type: application/octet-stream\r\n\r\n").as_bytes());
    body.extend_from_slice(data);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    (format!("multipart/form-data; boundary={boundary}"), body)
}

/// Upload over an HTTP update page. `base` is `http://<board>` (ElegantOTA)
/// or the full update URL (multipart).
pub async fn http_update(client: &reqwest::Client, flavor: HttpFlavor, base: &str, image: &[u8], target: Target, auth: Option<(&str, &str)>, cancel: &CancellationToken) -> Result<String> {
    let with_auth = |r: reqwest::RequestBuilder| match auth {
        Some((u, p)) => r.basic_auth(u, Some(p)),
        None => r,
    };
    let send = |r: reqwest::RequestBuilder| async move {
        tokio::select! {
            r = r.send() => Ok(r?),
            _ = cancel.cancelled() => Err(TransferError::Cancelled),
        }
    };
    let (url, field) = match flavor {
        HttpFlavor::Multipart => (base.to_string(), "update"),
        HttpFlavor::ElegantOta => {
            let mode = if target == Target::Flash { "fr" } else { "fs" };
            let start = format!("{}/ota/start?mode={mode}&hash={}", base.trim_end_matches('/'), md5_hex(image));
            let r = send(with_auth(client.get(&start))).await?;
            if !r.status().is_success() {
                return Err(TransferError::Http(format!("ElegantOTA refused to start: HTTP {}", r.status())));
            }
            (format!("{}/ota/upload", base.trim_end_matches('/')), "file")
        }
    };
    let (ctype, body) = multipart(field, "firmware.bin", image);
    let r = send(with_auth(client.post(&url).header("content-type", ctype).body(body).timeout(Duration::from_secs(300)))).await?;
    let status = r.status();
    let text = r.text().await.unwrap_or_default();
    if !status.is_success() || text.to_lowercase().contains("fail") {
        return Err(TransferError::Http(format!("update failed: HTTP {status} {}", text.chars().take(200).collect::<String>())));
    }
    Ok(text.chars().take(200).collect())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::testserver::{serve, Req};
    use std::sync::{Arc, Mutex};

    /// A fake ArduinoOTA board. Returns its UDP address and what it received.
    pub async fn fake_board(password: Option<&'static str>) -> (SocketAddr, Arc<Mutex<Vec<u8>>>) {
        let udp = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let addr = udp.local_addr().unwrap();
        let got = Arc::new(Mutex::new(Vec::new()));
        let got2 = got.clone();
        tokio::spawn(async move {
            let mut buf = [0u8; 256];
            let (n, from) = udp.recv_from(&mut buf).await.unwrap();
            let inv = String::from_utf8_lossy(&buf[..n]).to_string();
            let parts: Vec<&str> = inv.split_whitespace().collect();
            let (port, size, md5): (u16, usize, String) = (parts[1].parse().unwrap(), parts[2].parse().unwrap(), parts[3].into());
            if let Some(pw) = password {
                udp.send_to(b"AUTH 0123abcd", from).await.unwrap();
                let (n, from) = udp.recv_from(&mut buf).await.unwrap();
                let a = String::from_utf8_lossy(&buf[..n]).to_string();
                let p: Vec<&str> = a.split_whitespace().collect();
                let want = md5_hex(format!("{}:0123abcd:{}", md5_hex(pw.as_bytes()), p[1]).as_bytes());
                if p[2] != want {
                    udp.send_to(b"Authentication Failed", from).await.unwrap();
                    return;
                }
                udp.send_to(b"OK", from).await.unwrap();
            } else {
                udp.send_to(b"OK", from).await.unwrap();
            }
            let mut s = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
            let mut data = Vec::new();
            let mut b = vec![0u8; 4096];
            while data.len() < size {
                let n = s.read(&mut b).await.unwrap();
                if n == 0 {
                    return;
                }
                data.extend_from_slice(&b[..n]);
                s.write_all(n.to_string().as_bytes()).await.unwrap();
            }
            if md5_hex(&data) == md5 {
                s.write_all(b"OK").await.unwrap();
            } else {
                s.write_all(b"E").await.unwrap();
            }
            *got2.lock().unwrap() = data;
        });
        (addr, got)
    }

    fn image() -> Vec<u8> {
        (0..10_000u32).map(|i| (i % 256) as u8).collect()
    }

    #[tokio::test]
    async fn espota_uploads_with_and_without_password() {
        let tok = CancellationToken::new();
        let (addr, got) = fake_board(None).await;
        let last = Mutex::new(0);
        espota(addr, &image(), Target::Flash, None, &tok, &|d, _| *last.lock().unwrap() = d).await.unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(*got.lock().unwrap(), image());
        assert_eq!(*last.lock().unwrap(), 10_000);

        let (addr, got) = fake_board(Some("s3cret")).await;
        espota(addr, &image(), Target::Flash, Some("s3cret"), &tok, &|_, _| {}).await.unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(got.lock().unwrap().len(), 10_000);

        let (addr, _) = fake_board(Some("s3cret")).await;
        assert!(espota(addr, &image(), Target::Flash, Some("wrong"), &tok, &|_, _| {}).await.unwrap_err().to_string().contains("password"));
        let (addr, _) = fake_board(Some("s3cret")).await;
        assert!(espota(addr, &image(), Target::Flash, None, &tok, &|_, _| {}).await.unwrap_err().to_string().contains("password"));
    }

    #[tokio::test]
    async fn espota_reports_a_silent_board() {
        let udp = UdpSocket::bind("127.0.0.1:0").await.unwrap(); // never answers
        let tok = CancellationToken::new();
        let e = espota(udp.local_addr().unwrap(), &image(), Target::Flash, None, &tok, &|_, _| {}).await.unwrap_err();
        assert!(e.to_string().contains("did not answer"), "{e}");
    }

    #[tokio::test]
    async fn http_update_flavors() {
        let h: crate::testserver::Handler = Arc::new(|r: &Req| match (r.method.as_str(), r.path.split('?').next().unwrap()) {
            ("GET", "/ota/start") => (200, vec![], b"OK".to_vec()),
            ("POST", "/ota/upload") | ("POST", "/update") => (200, vec![], b"OK".to_vec()),
            ("POST", "/bad") => (200, vec![], b"Update FAIL".to_vec()),
            _ => (404, vec![], vec![]),
        });
        let (base, log) = serve(h).await;
        let c = reqwest::Client::new();
        let tok = CancellationToken::new();
        http_update(&c, HttpFlavor::ElegantOta, &base, &image(), Target::Flash, Some(("admin", "pw")), &tok).await.unwrap();
        {
            let l = log.lock().unwrap();
            assert!(l[0].path.starts_with("/ota/start?mode=fr&hash=") && l[0].path.ends_with(&md5_hex(&image())));
            assert!(l[1].headers.contains("authorization: basic"));
            let body = String::from_utf8_lossy(&l[1].body);
            assert!(body.contains("name=\"file\"; filename=\"firmware.bin\""));
            assert!(l[1].body.windows(image().len()).any(|w| w == image()), "the image is in the body unchanged");
        }
        http_update(&c, HttpFlavor::Multipart, &format!("{base}/update"), &image(), Target::Flash, None, &tok).await.unwrap();
        assert!(http_update(&c, HttpFlavor::Multipart, &format!("{base}/bad"), &image(), Target::Flash, None, &tok).await.unwrap_err().to_string().contains("FAIL"));
        assert!(http_update(&c, HttpFlavor::Multipart, &format!("{base}/nope"), &image(), Target::Flash, None, &tok).await.is_err());
    }
}
