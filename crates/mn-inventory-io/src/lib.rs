//! Phase 9 inventory integrations (§3.15). The stockroom itself is
//! `mn-inventory`; this crate talks to the outside world:
//!
//! - [`barcode`]: DataMatrix / QR / 1D decoding from images and webcam frames;
//! - [`sourcing`]: Mouser and Octopart (Nexar) stock and price lookups;
//! - [`spoolman`]: Spoolman spool import and usage sync;
//! - [`inventree`]: InvenTree part and stock sync;
//! - [`partkeepr`]: PartKeepr CSV export import;
//! - [`wled`]: pick-to-light through WLED controllers;
//! - [`scale`]: USB/serial counting scales;
//! - [`nfc`]: NFC/RFID tag UIDs through PC/SC readers.
//!
//! Every network call and device access starts from a user action.

pub mod barcode;
pub mod inventree;
pub mod nfc;
pub mod partkeepr;
pub mod scale;
pub mod sourcing;
pub mod spoolman;
pub mod wled;

#[cfg(test)]
pub(crate) mod testserver {
    //! Scripted HTTP/1.1 server for tests: (status, JSON body) per request.
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[derive(Clone, Debug)]
    pub struct Req {
        pub method: String,
        pub path: String,
        pub headers: String,
        pub body: Vec<u8>,
    }

    pub type Handler = Arc<dyn Fn(&Req) -> (u16, String) + Send + Sync>;

    pub static LOG: Mutex<Vec<Req>> = Mutex::new(Vec::new());

    pub async fn serve(h: Handler) -> String {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = l.accept().await {
                let h = h.clone();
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
                    LOG.lock().unwrap().push(req.clone());
                    let (status, body) = h(&req);
                    let out = format!("HTTP/1.1 {status} X\r\nconnection: close\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}", body.len());
                    let _ = s.write_all(out.as_bytes()).await;
                    let _ = s.shutdown().await;
                });
            }
        });
        format!("http://127.0.0.1:{port}")
    }
}
pub mod erp;
