//! Phase 4: the transfer hub's hard logic (spec `roadmap-detailed.md` §3.8).
//!
//! - [`download`]: HTTP(S) downloads with resume and SHA-256 verification;
//! - [`extract`]: zip / tar / tar.gz / tar.zst extraction that refuses path escapes;
//! - [`ota`]: ESP32/ESP8266 ArduinoOTA (espota) and HTTP update endpoints;
//! - [`discover`]: mDNS discovery of OTA-capable boards;
//! - [`printer`]: Moonraker, OctoPrint and Bambu Lab (MQTT) status and a print state machine;
//! - [`endpoint`]: FTP/FTPS, WebDAV, S3, TFTP and rsync list/get/put;
//! - [`tftp`]: TFTP client and server; [`mqtt`]: MQTT publish/subscribe;
//! - [`landrop`]: encrypted LAN file sharing between Maker's Notebook instances;
//! - [`slicer`]: slicer detection and G-code header summaries.
//!
//! Slicing stays in the user's slicer (§3.8.1). Nothing here starts a print
//! by itself; the one call that does (`printer::start_print`) is only made
//! after the user confirms in the UI.

pub mod discover;
pub mod download;
pub mod endpoint;
pub mod extract;
pub mod landrop;
pub mod mqtt;
pub mod ota;
pub mod printer;
pub mod share;
pub mod slicer;
pub mod tftp;

/// Progress callback: (bytes done, bytes total if known).
pub type Progress<'a> = &'a (dyn Fn(u64, Option<u64>) + Send + Sync);

#[derive(Debug, thiserror::Error)]
pub enum TransferError {
    #[error("{0}")]
    Http(String),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("checksum mismatch: expected {expected}, got {actual}")]
    Checksum { expected: String, actual: String },
    #[error("cancelled")]
    Cancelled,
    #[error("{0}")]
    Protocol(String),
    #[error("{0}")]
    Invalid(String),
}

impl From<reqwest::Error> for TransferError {
    fn from(e: reqwest::Error) -> Self {
        TransferError::Http(e.to_string())
    }
}

pub type Result<T> = std::result::Result<T, TransferError>;

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
pub(crate) mod testserver {
    //! Minimal scripted HTTP/1.1 server for tests.
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[derive(Clone, Debug)]
    pub struct Req {
        pub method: String,
        pub path: String,
        pub headers: String,
        pub body: Vec<u8>,
    }

    pub type Handler = Arc<dyn Fn(&Req) -> (u16, Vec<(String, String)>, Vec<u8>) + Send + Sync>;

    pub async fn serve(h: Handler) -> (String, Arc<Mutex<Vec<Req>>>) {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        let log = Arc::new(Mutex::new(Vec::new()));
        let log2 = log.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut s, _)) = l.accept().await else { break };
                let h = h.clone();
                let log = log2.clone();
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut tmp = [0u8; 8192];
                    let (head_end, len) = loop {
                        let n = s.read(&mut tmp).await.unwrap_or(0);
                        if n == 0 {
                            return;
                        }
                        buf.extend_from_slice(&tmp[..n]);
                        if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            let head = String::from_utf8_lossy(&buf[..p]).to_ascii_lowercase();
                            let cl = head.lines().find_map(|l| l.strip_prefix("content-length:")).and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(0);
                            break (p + 4, cl);
                        }
                    };
                    while buf.len() < head_end + len {
                        let n = s.read(&mut tmp).await.unwrap_or(0);
                        if n == 0 {
                            break;
                        }
                        buf.extend_from_slice(&tmp[..n]);
                    }
                    let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
                    let mut first = head.lines().next().unwrap_or("").split_whitespace();
                    let req = Req { method: first.next().unwrap_or("").into(), path: first.next().unwrap_or("").into(), headers: head.to_ascii_lowercase(), body: buf[head_end..].to_vec() };
                    log.lock().unwrap().push(req.clone());
                    let (status, headers, body) = h(&req);
                    let mut out = format!("HTTP/1.1 {status} X\r\nconnection: close\r\ncontent-length: {}\r\n", body.len());
                    for (k, v) in headers {
                        out.push_str(&format!("{k}: {v}\r\n"));
                    }
                    out.push_str("\r\n");
                    let _ = s.write_all(out.as_bytes()).await;
                    let _ = s.write_all(&body).await;
                    let _ = s.shutdown().await;
                });
            }
        });
        (format!("http://127.0.0.1:{port}"), log)
    }
}
