//! TFTP (RFC 1350, octet mode, 512-byte blocks) client and server for
//! network boot and bootloader recovery (§3.8.6).
//!
//! The server serves one directory. It is read-only unless uploads are
//! enabled, refuses absolute paths and `..`, and never overwrites a file.
//! TFTP has no authentication or encryption: run it only on a trusted
//! network, and only while you need it.

use crate::{Progress, Result, TransferError};
use std::net::SocketAddr;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;
use tokio::net::UdpSocket;
use tokio_util::sync::CancellationToken;

const BLOCK: usize = 512;
const TIMEOUT: Duration = Duration::from_secs(2);
const RETRIES: u32 = 5;

const RRQ: u16 = 1;
const WRQ: u16 = 2;
const DATA: u16 = 3;
const ACK: u16 = 4;
const ERROR: u16 = 5;

fn request(op: u16, file: &str) -> Vec<u8> {
    let mut v = op.to_be_bytes().to_vec();
    v.extend(file.as_bytes());
    v.push(0);
    v.extend(b"octet\0");
    v
}

fn ack(block: u16) -> [u8; 4] {
    let b = block.to_be_bytes();
    [0, ACK as u8, b[0], b[1]]
}

fn data(block: u16, payload: &[u8]) -> Vec<u8> {
    let mut v = vec![0, DATA as u8];
    v.extend(block.to_be_bytes());
    v.extend(payload);
    v
}

fn error(code: u16, msg: &str) -> Vec<u8> {
    let mut v = vec![0, ERROR as u8];
    v.extend(code.to_be_bytes());
    v.extend(msg.as_bytes());
    v.push(0);
    v
}

fn op(p: &[u8]) -> u16 {
    if p.len() < 2 {
        0
    } else {
        u16::from_be_bytes([p[0], p[1]])
    }
}

fn num(p: &[u8]) -> u16 {
    if p.len() < 4 {
        0
    } else {
        u16::from_be_bytes([p[2], p[3]])
    }
}

fn err_text(p: &[u8]) -> String {
    format!("TFTP error {}: {}", num(p), String::from_utf8_lossy(p.get(4..).unwrap_or(&[])).trim_end_matches('\0'))
}

async fn bind_for(peer: &SocketAddr) -> Result<UdpSocket> {
    Ok(UdpSocket::bind(if peer.is_ipv4() { "0.0.0.0:0" } else { "[::]:0" }).await?)
}

/// Receive with a timeout from the transfer's peer, ignoring other senders.
async fn recv_from_peer(s: &UdpSocket, buf: &mut [u8], peer: &mut Option<SocketAddr>, server: &SocketAddr, cancel: &CancellationToken) -> Result<Option<usize>> {
    let deadline = tokio::time::Instant::now() + TIMEOUT;
    loop {
        let r = tokio::select! {
            _ = cancel.cancelled() => return Err(TransferError::Cancelled),
            r = tokio::time::timeout_at(deadline, s.recv_from(buf)) => r,
        };
        let Ok(r) = r else { return Ok(None) };
        let (n, from) = r?;
        match peer {
            Some(p) if *p != from => continue,
            None if from.ip() != server.ip() => continue,
            None => *peer = Some(from),
            _ => {}
        }
        return Ok(Some(n));
    }
}

/// Download `file` from a TFTP server into `dest`.
pub async fn get(server: &SocketAddr, file: &str, dest: &Path, cancel: &CancellationToken, progress: Progress<'_>) -> Result<u64> {
    let s = bind_for(server).await?;
    let req = request(RRQ, file);
    let mut out = tokio::fs::File::create(dest).await?;
    let mut peer: Option<SocketAddr> = None;
    let mut expect: u16 = 1;
    let mut last: Vec<u8> = req.clone();
    let mut done = 0u64;
    let mut buf = vec![0u8; BLOCK + 4];
    s.send_to(&req, server).await?;
    let mut tries = 0;
    loop {
        let Some(n) = recv_from_peer(&s, &mut buf, &mut peer, server, cancel).await? else {
            tries += 1;
            if tries > RETRIES {
                return Err(TransferError::Protocol("TFTP: no reply from the server".into()));
            }
            s.send_to(&last, peer.as_ref().unwrap_or(server)).await?;
            continue;
        };
        tries = 0;
        let p = &buf[..n];
        match op(p) {
            DATA if num(p) == expect => {
                let payload = &p[4..];
                tokio::io::AsyncWriteExt::write_all(&mut out, payload).await?;
                done += payload.len() as u64;
                progress(done, None);
                last = ack(expect).to_vec();
                s.send_to(&last, peer.unwrap()).await?;
                if payload.len() < BLOCK {
                    tokio::io::AsyncWriteExt::flush(&mut out).await?;
                    progress(done, Some(done));
                    return Ok(done);
                }
                expect = expect.wrapping_add(1);
            }
            // Duplicate of the previous block: our ACK was lost.
            DATA => s.send_to(&last, peer.unwrap()).await.map(|_| ())?,
            ERROR => return Err(TransferError::Protocol(err_text(p))),
            _ => {}
        }
    }
}

/// Upload `src` to a TFTP server as `file`.
pub async fn put(server: &SocketAddr, src: &Path, file: &str, cancel: &CancellationToken, progress: Progress<'_>) -> Result<u64> {
    let body = tokio::fs::read(src).await?;
    let total = body.len() as u64;
    let s = bind_for(server).await?;
    let req = request(WRQ, file);
    s.send_to(&req, server).await?;
    let mut peer: Option<SocketAddr> = None;
    let mut buf = vec![0u8; BLOCK + 4];
    let mut block: u16 = 0;
    let mut offset = 0usize;
    let mut last = req;
    let mut tries = 0;
    progress(0, Some(total));
    loop {
        let Some(n) = recv_from_peer(&s, &mut buf, &mut peer, server, cancel).await? else {
            tries += 1;
            if tries > RETRIES {
                return Err(TransferError::Protocol("TFTP: no reply from the server".into()));
            }
            s.send_to(&last, peer.as_ref().unwrap_or(server)).await?;
            continue;
        };
        tries = 0;
        let p = &buf[..n];
        match op(p) {
            ACK if num(p) == block => {
                if block > 0 || offset > 0 {
                    progress(offset as u64, Some(total));
                }
                // The final block (shorter than 512, possibly empty) was acknowledged.
                if block > 0 && last.len() - 4 < BLOCK {
                    return Ok(total);
                }
                let end = (offset + BLOCK).min(body.len());
                block = block.wrapping_add(1);
                last = data(block, &body[offset..end]);
                offset = end;
                s.send_to(&last, peer.unwrap()).await?;
            }
            ERROR => return Err(TransferError::Protocol(err_text(p))),
            _ => {}
        }
    }
}

/// Resolve a requested name inside `root`, refusing escapes.
pub fn safe_path(root: &Path, name: &str) -> Option<PathBuf> {
    let rel = Path::new(name.trim_start_matches('/'));
    if rel.as_os_str().is_empty() || rel.components().any(|c| !matches!(c, Component::Normal(_))) {
        return None;
    }
    Some(root.join(rel))
}

fn parse_request(p: &[u8]) -> Option<(u16, String, String)> {
    let o = op(p);
    if o != RRQ && o != WRQ {
        return None;
    }
    let mut parts = p[2..].split(|b| *b == 0);
    let file = String::from_utf8(parts.next()?.to_vec()).ok()?;
    let mode = String::from_utf8(parts.next()?.to_vec()).ok()?.to_ascii_lowercase();
    Some((o, file, mode))
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct ServerEvent {
    pub peer: String,
    pub file: String,
    /// `read` or `write`
    pub direction: &'static str,
    pub ok: bool,
    pub bytes: u64,
    pub error: Option<String>,
}

/// Serve `root` on `bind` until cancelled. `on_event` is told about every transfer.
pub async fn serve(bind: SocketAddr, root: PathBuf, allow_write: bool, cancel: CancellationToken, on_event: impl Fn(ServerEvent) + Send + Sync + 'static) -> Result<SocketAddr> {
    let s = UdpSocket::bind(bind).await?;
    let addr = s.local_addr()?;
    let on_event = std::sync::Arc::new(on_event);
    tokio::spawn(async move {
        let mut buf = vec![0u8; 1024];
        loop {
            let r = tokio::select! {
                _ = cancel.cancelled() => break,
                r = s.recv_from(&mut buf) => r,
            };
            let Ok((n, peer)) = r else { continue };
            let Some((o, file, mode)) = parse_request(&buf[..n]) else { continue };
            let root = root.clone();
            let ev = on_event.clone();
            let cancel = cancel.clone();
            tokio::spawn(async move {
                let Ok(sock) = bind_for(&peer).await else { return };
                let direction = if o == RRQ { "read" } else { "write" };
                let res = if mode != "octet" {
                    Err("only octet mode is supported".to_string())
                } else {
                    match safe_path(&root, &file) {
                        None => Err("access violation".to_string()),
                        Some(path) if o == RRQ => serve_read(&sock, peer, &path, &cancel).await,
                        Some(_) if !allow_write => Err("uploads are disabled".to_string()),
                        Some(path) => serve_write(&sock, peer, &path, &cancel).await,
                    }
                };
                if let Err(e) = &res {
                    let _ = sock.send_to(&error(2, e), peer).await;
                }
                ev(ServerEvent { peer: peer.to_string(), file, direction, ok: res.is_ok(), bytes: *res.as_ref().unwrap_or(&0), error: res.err() });
            });
        }
    });
    Ok(addr)
}

async fn exchange(sock: &UdpSocket, peer: SocketAddr, pkt: &[u8], want_op: u16, want_num: u16, cancel: &CancellationToken) -> std::result::Result<Vec<u8>, String> {
    let mut buf = vec![0u8; BLOCK + 4];
    for _ in 0..=RETRIES {
        if !pkt.is_empty() {
            sock.send_to(pkt, peer).await.map_err(|e| e.to_string())?;
        }
        let deadline = tokio::time::Instant::now() + TIMEOUT;
        loop {
            let r = tokio::select! {
                _ = cancel.cancelled() => return Err("server stopped".into()),
                r = tokio::time::timeout_at(deadline, sock.recv_from(&mut buf)) => r,
            };
            let Ok(Ok((n, from))) = r else { break };
            if from != peer {
                continue;
            }
            let p = &buf[..n];
            if op(p) == ERROR {
                return Err(err_text(p));
            }
            if op(p) == want_op && num(p) == want_num {
                return Ok(p.to_vec());
            }
        }
    }
    Err("timed out".into())
}

async fn serve_read(sock: &UdpSocket, peer: SocketAddr, path: &Path, cancel: &CancellationToken) -> std::result::Result<u64, String> {
    let body = tokio::fs::read(path).await.map_err(|_| "file not found".to_string())?;
    let mut block: u16 = 1;
    let mut off = 0usize;
    loop {
        let end = (off + BLOCK).min(body.len());
        exchange(sock, peer, &data(block, &body[off..end]), ACK, block, cancel).await?;
        if end - off < BLOCK {
            return Ok(body.len() as u64);
        }
        off = end;
        block = block.wrapping_add(1);
    }
}

async fn serve_write(sock: &UdpSocket, peer: SocketAddr, path: &Path, cancel: &CancellationToken) -> std::result::Result<u64, String> {
    if path.exists() {
        return Err("file already exists".into());
    }
    if let Some(d) = path.parent() {
        tokio::fs::create_dir_all(d).await.map_err(|e| e.to_string())?;
    }
    let mut out = Vec::new();
    let mut block: u16 = 0;
    let mut reply = ack(0).to_vec();
    loop {
        let next = block.wrapping_add(1);
        let p = exchange(sock, peer, &reply, DATA, next, cancel).await?;
        out.extend_from_slice(&p[4..]);
        if out.len() > 512 * 1024 * 1024 {
            return Err("upload too large".into());
        }
        block = next;
        reply = ack(block).to_vec();
        if p.len() - 4 < BLOCK {
            sock.send_to(&reply, peer).await.map_err(|e| e.to_string())?;
            let part = crate::download::part_path(path);
            tokio::fs::write(&part, &out).await.map_err(|e| e.to_string())?;
            tokio::fs::rename(&part, path).await.map_err(|e| e.to_string())?;
            return Ok(out.len() as u64);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(flavor = "multi_thread")]
    async fn client_and_server_round_trip() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("srv");
        std::fs::create_dir_all(&root).unwrap();
        // 1536 bytes: exactly three blocks, so an empty final block is needed.
        let img: Vec<u8> = (0..1536u32).map(|i| (i * 7) as u8).collect();
        std::fs::write(root.join("boot.img"), &img).unwrap();
        let events = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let ev2 = events.clone();
        let cancel = CancellationToken::new();
        let addr = serve("127.0.0.1:0".parse().unwrap(), root.clone(), true, cancel.clone(), move |e| ev2.lock().unwrap().push(e)).await.unwrap();

        let got = d.path().join("got.img");
        let n = get(&addr, "boot.img", &got, &cancel, &|_, _| {}).await.unwrap();
        assert_eq!(n, 1536);
        assert_eq!(std::fs::read(&got).unwrap(), img);

        let src = d.path().join("log.txt");
        std::fs::write(&src, vec![b'x'; 700]).unwrap();
        assert_eq!(put(&addr, &src, "up/log.txt", &cancel, &|_, _| {}).await.unwrap(), 700);
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(std::fs::read(root.join("up/log.txt")).unwrap().len(), 700);

        let e = get(&addr, "../etc/passwd", &d.path().join("x"), &cancel, &|_, _| {}).await.unwrap_err();
        assert!(e.to_string().contains("access violation"), "{e}");
        let e = put(&addr, &src, "up/log.txt", &cancel, &|_, _| {}).await.unwrap_err();
        assert!(e.to_string().contains("already exists"), "{e}");
        tokio::time::sleep(Duration::from_millis(100)).await;
        let ev = events.lock().unwrap();
        assert!(ev.iter().any(|e| e.direction == "read" && e.ok && e.bytes == 1536));
        assert!(ev.iter().any(|e| e.direction == "write" && !e.ok));
        cancel.cancel();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn read_only_server_refuses_uploads() {
        let d = tempfile::tempdir().unwrap();
        let cancel = CancellationToken::new();
        let addr = serve("127.0.0.1:0".parse().unwrap(), d.path().to_path_buf(), false, cancel.clone(), |_| {}).await.unwrap();
        let src = d.path().join("a");
        std::fs::write(&src, b"a").unwrap();
        let e = put(&addr, &src, "b", &cancel, &|_, _| {}).await.unwrap_err();
        assert!(e.to_string().contains("uploads are disabled"), "{e}");
        assert!(safe_path(d.path(), "/x/../y").is_none());
        assert_eq!(safe_path(d.path(), "/pxelinux.0"), Some(d.path().join("pxelinux.0")));
    }
}
