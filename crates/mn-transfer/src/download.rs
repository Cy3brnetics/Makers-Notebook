//! HTTP(S) downloads with resume and SHA-256 verification (§3.8.4).
//!
//! Data goes to `<dest>.part`; an interrupted download resumes with a
//! `Range` request when the server supports it (and restarts when it does
//! not). The checksum covers the whole file, so a resumed download is
//! verified exactly like a fresh one. Each download uses one HTTP stream;
//! there is no splitting of a file into parallel ranged segments.

use crate::{hex, Progress, Result, TransferError};
use futures_util::StreamExt;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Downloaded {
    pub path: PathBuf,
    pub bytes: u64,
    pub sha256: String,
    /// Bytes reused from an earlier partial download.
    pub resumed_from: u64,
}

pub fn part_path(dest: &Path) -> PathBuf {
    let mut s = dest.as_os_str().to_owned();
    s.push(".part");
    PathBuf::from(s)
}

/// `ipfs://<cid>/path` -> a public gateway URL. Other URLs are returned unchanged.
pub fn resolve_url(url: &str, ipfs_gateway: &str) -> String {
    match url.strip_prefix("ipfs://") {
        Some(rest) => format!("{}/ipfs/{rest}", ipfs_gateway.trim_end_matches('/')),
        None => url.to_string(),
    }
}

async fn sha256_file(p: &Path) -> Result<String> {
    let mut f = tokio::fs::File::open(p).await?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = f.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(hex(&h.finalize()))
}

/// Download `url` to `dest`. `expected_sha256` (hex) is checked before the
/// file is moved into place; on mismatch the partial file is deleted.
pub async fn download(client: &reqwest::Client, url: &str, dest: &Path, expected_sha256: Option<&str>, cancel: &CancellationToken, progress: Progress<'_>) -> Result<Downloaded> {
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err(TransferError::Invalid(format!("unsupported URL '{url}' (http, https or ipfs)")));
    }
    if let Some(d) = dest.parent() {
        tokio::fs::create_dir_all(d).await?;
    }
    let part = part_path(dest);
    let mut have = tokio::fs::metadata(&part).await.map(|m| m.len()).unwrap_or(0);
    let mut req = client.get(url);
    if have > 0 {
        req = req.header(reqwest::header::RANGE, format!("bytes={have}-"));
    }
    let resp = tokio::select! {
        r = req.send() => r?,
        _ = cancel.cancelled() => return Err(TransferError::Cancelled),
    };
    let status = resp.status();
    let resumed = have > 0 && status.as_u16() == 206;
    if status.as_u16() == 416 && have > 0 {
        // The part file is already complete (or larger than the remote file): verify it as is.
    } else if !status.is_success() {
        return Err(TransferError::Http(format!("HTTP {status} for {url}")));
    }
    if !resumed && status.as_u16() != 416 {
        have = 0; // server ignored the range: start over
    }
    let total = if status.as_u16() == 416 { Some(have) } else { resp.content_length().map(|n| n + have) };
    let mut file = tokio::fs::OpenOptions::new().create(true).write(true).append(resumed).truncate(!resumed && status.as_u16() != 416).open(&part).await?;
    let mut done = have;
    progress(done, total);
    if status.as_u16() != 416 {
        let mut stream = resp.bytes_stream();
        loop {
            let chunk = tokio::select! {
                c = stream.next() => c,
                _ = cancel.cancelled() => {
                    file.flush().await?;
                    return Err(TransferError::Cancelled);
                }
            };
            let Some(chunk) = chunk else { break };
            let chunk = chunk?;
            file.write_all(&chunk).await?;
            done += chunk.len() as u64;
            progress(done, total);
        }
    }
    file.flush().await?;
    file.sync_all().await?;
    drop(file);
    if let Some(t) = total {
        if done < t {
            return Err(TransferError::Http(format!("connection closed at {done} of {t} bytes; retry to resume")));
        }
    }
    let sha = sha256_file(&part).await?;
    if let Some(exp) = expected_sha256 {
        let exp = exp.trim().to_lowercase();
        if exp != sha {
            let _ = tokio::fs::remove_file(&part).await;
            return Err(TransferError::Checksum { expected: exp, actual: sha });
        }
    }
    tokio::fs::rename(&part, dest).await?;
    Ok(Downloaded { path: dest.to_path_buf(), bytes: done, sha256: sha, resumed_from: if resumed { have } else { 0 } })
}

/// Find the checksum for `file_name` in a `sha256sum`-style list
/// (`<hex>  <name>` per line), as published next to most releases.
pub fn checksum_for(list: &str, file_name: &str) -> Option<String> {
    list.lines().find_map(|l| {
        let mut it = l.split_whitespace();
        let (h, n) = (it.next()?, it.next()?);
        (n.trim_start_matches('*') == file_name && h.len() == 64 && h.chars().all(|c| c.is_ascii_hexdigit())).then(|| h.to_lowercase())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testserver::{serve, Req};
    use std::sync::Arc;

    fn data() -> Vec<u8> {
        (0..200_000u32).map(|i| (i * 7 % 251) as u8).collect()
    }

    fn handler(supports_range: bool) -> crate::testserver::Handler {
        let d = data();
        Arc::new(move |r: &Req| {
            let range = r.headers.lines().find_map(|l| l.strip_prefix("range: bytes=")).and_then(|v| v.trim_end_matches('-').parse::<usize>().ok());
            match range {
                Some(from) if supports_range && from >= d.len() => (416, vec![], vec![]),
                Some(from) if supports_range => (206, vec![("content-range".into(), format!("bytes {from}-{}/{}", d.len() - 1, d.len()))], d[from..].to_vec()),
                _ => (200, vec![], d.clone()),
            }
        })
    }

    fn sha(b: &[u8]) -> String {
        hex(&Sha256::digest(b))
    }

    #[tokio::test]
    async fn downloads_verifies_and_resumes() {
        let (base, log) = serve(handler(true)).await;
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("sub/fw.bin");
        let c = reqwest::Client::new();
        let tok = CancellationToken::new();
        // A partial file from an earlier attempt.
        tokio::fs::create_dir_all(dest.parent().unwrap()).await.unwrap();
        tokio::fs::write(part_path(&dest), &data()[..50_000]).await.unwrap();
        let seen = std::sync::Mutex::new(Vec::new());
        let d = download(&c, &format!("{base}/fw.bin"), &dest, Some(&sha(&data())), &tok, &|a, b| seen.lock().unwrap().push((a, b))).await.unwrap();
        assert_eq!((d.bytes, d.resumed_from), (200_000, 50_000));
        assert_eq!(tokio::fs::read(&dest).await.unwrap(), data());
        assert!(!part_path(&dest).exists());
        assert!(log.lock().unwrap()[0].headers.contains("range: bytes=50000-"));
        assert_eq!(seen.lock().unwrap().last().unwrap(), &(200_000, Some(200_000)));
    }

    #[tokio::test]
    async fn server_without_range_restarts_and_bad_checksum_is_removed() {
        let (base, _) = serve(handler(false)).await;
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("fw.bin");
        tokio::fs::write(part_path(&dest), b"stale junk").await.unwrap();
        let c = reqwest::Client::new();
        let tok = CancellationToken::new();
        let d = download(&c, &format!("{base}/x"), &dest, None, &tok, &|_, _| {}).await.unwrap();
        assert_eq!((d.bytes, d.resumed_from), (200_000, 0));
        assert_eq!(tokio::fs::read(&dest).await.unwrap(), data());
        let e = download(&c, &format!("{base}/x"), &dir.path().join("b.bin"), Some(&"0".repeat(64)), &tok, &|_, _| {}).await.unwrap_err();
        assert!(matches!(e, TransferError::Checksum { .. }));
        assert!(!part_path(&dir.path().join("b.bin")).exists() && !dir.path().join("b.bin").exists());
    }

    #[tokio::test]
    async fn errors_and_cancel() {
        let (base, _) = serve(Arc::new(|_: &Req| (404, vec![], b"nope".to_vec()))).await;
        let dir = tempfile::tempdir().unwrap();
        let c = reqwest::Client::new();
        let tok = CancellationToken::new();
        assert!(download(&c, &format!("{base}/x"), &dir.path().join("a"), None, &tok, &|_, _| {}).await.unwrap_err().to_string().contains("404"));
        assert!(download(&c, "ftp://x", &dir.path().join("a"), None, &tok, &|_, _| {}).await.is_err());
        tok.cancel();
        assert!(matches!(download(&c, &format!("{base}/x"), &dir.path().join("a"), None, &tok, &|_, _| {}).await.unwrap_err(), TransferError::Cancelled));
    }

    #[test]
    fn helpers() {
        let list = "aaaa  other\n".to_string() + &"ab".repeat(32) + "  arduino-cli_1.1.1_Linux_64bit.tar.gz\n";
        assert_eq!(checksum_for(&list, "arduino-cli_1.1.1_Linux_64bit.tar.gz"), Some("ab".repeat(32)));
        assert_eq!(checksum_for(&list, "missing"), None);
        assert_eq!(resolve_url("ipfs://bafy/x.stl", "https://ipfs.io/"), "https://ipfs.io/ipfs/bafy/x.stl");
        assert_eq!(resolve_url("https://a/b", "g"), "https://a/b");
    }
}
