//! Fetching: the reader's page fetch and resumable file downloads. Every
//! redirect hop is resolved again, so a redirect cannot escape the route rules.

use futures_util::StreamExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::io::AsyncWriteExt;
use url::Url;

pub const MAX_REDIRECTS: usize = 5;

/// A file name for a download: Content-Disposition, else the URL's last segment, made safe.
pub fn filename_for(url: &Url, disposition: Option<&str>) -> String {
    let from_header = disposition.and_then(|d| {
        let lower = d.to_ascii_lowercase();
        let i = lower.find("filename*=").map(|i| (i, true)).or_else(|| lower.find("filename=").map(|i| (i, false)))?;
        let v = &d[i.0 + if i.1 { 10 } else { 9 }..];
        let v = v.split(';').next().unwrap_or("").trim().trim_matches('"');
        let v = if i.1 { v.rsplit("''").next().unwrap_or(v) } else { v };
        Some(url::form_urlencoded::parse(format!("x={v}").as_bytes()).next().map(|(_, s)| s.into_owned()).unwrap_or_else(|| v.to_string()))
    });
    let from_url = url.path_segments().and_then(|mut s| s.next_back().map(str::to_string)).filter(|s| !s.is_empty()).map(|s| {
        url::form_urlencoded::parse(format!("x={s}").as_bytes()).next().map(|(_, v)| v.into_owned()).unwrap_or(s)
    });
    let raw = from_header.or(from_url).unwrap_or_else(|| "download".into());
    let mut name: String = raw.chars().map(|c| if c.is_control() || "/\\:*?\"<>|".contains(c) { '_' } else { c }).collect();
    name = name.trim_matches(|c: char| c == '.' || c.is_whitespace()).to_string();
    if name.is_empty() {
        name = "download".into();
    }
    name.chars().take(180).collect()
}

/// An error with its causes ("error sending request: … : Connection refused"), minus repeats.
pub fn error_chain(e: &dyn std::error::Error) -> String {
    let mut parts = vec![e.to_string()];
    let mut cur = e.source();
    while let Some(c) = cur {
        let t = c.to_string();
        if !parts.iter().any(|p| p.contains(&t)) {
            parts.push(t);
        }
        cur = c.source();
    }
    // reqwest's top line repeats the URL the caller already shows.
    parts[0] = parts[0].split(" for url (").next().unwrap_or(&parts[0]).to_string();
    parts.join(": ")
}

/// Follow redirects, resolving a client for every hop.
pub async fn send<F>(url: &Url, resolve: &F, range_from: u64) -> Result<(Url, reqwest::Response), String>
where
    F: Fn(&Url) -> Result<reqwest::Client, String>,
{
    let mut cur = url.clone();
    for _ in 0..=MAX_REDIRECTS {
        let c = resolve(&cur)?;
        let mut req = c.get(cur.clone());
        if range_from > 0 {
            req = req.header("Range", format!("bytes={range_from}-"));
        }
        let resp = req.send().await.map_err(|e| format!("{cur}: {}", error_chain(&e)))?;
        if resp.status().is_redirection() {
            let loc = resp.headers().get("location").and_then(|v| v.to_str().ok()).ok_or("redirect without a Location")?;
            cur = cur.join(loc).map_err(|e| e.to_string())?;
            continue;
        }
        return Ok((cur, resp));
    }
    Err(format!("more than {MAX_REDIRECTS} redirects"))
}

/// A page for the reader: final URL, content type, body (at most `max` bytes).
pub async fn fetch_text<F>(url: &Url, resolve: &F, max: usize) -> Result<(Url, String, String), String>
where
    F: Fn(&Url) -> Result<reqwest::Client, String>,
{
    let (final_url, resp) = send(url, resolve, 0).await?;
    if !resp.status().is_success() {
        return Err(format!("{final_url}: HTTP {}", resp.status()));
    }
    let ctype = resp.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
    let mut body = Vec::new();
    let mut stream = resp.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| e.to_string())?;
        body.extend_from_slice(&chunk);
        if body.len() > max {
            body.truncate(max);
            break;
        }
    }
    Ok((final_url, ctype.clone(), decode_body(&body, &ctype)))
}

/// Bytes to text: UTF-8, or windows-1252 (a superset of ISO-8859-1, which
/// browsers treat the same) when the header or a `<meta>` says so and the
/// bytes are not valid UTF-8. Anything else is read as UTF-8, lossily.
pub fn decode_body(body: &[u8], content_type: &str) -> String {
    if let Ok(s) = std::str::from_utf8(body) {
        return s.to_string();
    }
    let head = String::from_utf8_lossy(&body[..body.len().min(4096)]).to_ascii_lowercase();
    let declared = content_type.to_ascii_lowercase().split("charset=").nth(1).map(|c| c.trim_matches(['"', '\'', ' ', ';']).to_string()).or_else(|| head.split("charset=").nth(1).map(|c| c.trim_start_matches(['"', '\'']).chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').collect()));
    let latin = declared.as_deref().is_some_and(|c| matches!(c, "iso-8859-1" | "iso8859-1" | "latin1" | "latin-1" | "windows-1252" | "cp1252" | "us-ascii" | "ascii" | "iso-8859-15"));
    if !latin {
        return String::from_utf8_lossy(body).into_owned();
    }
    const HIGH: [char; 32] = ['€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž', '\u{8f}', '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9d}', 'ž', 'Ÿ'];
    body.iter().map(|&b| if (0x80..0xa0).contains(&b) { HIGH[(b - 0x80) as usize] } else { b as char }).collect()
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct Progress {
    pub done: u64,
    pub total: Option<u64>,
    pub file: String,
}

/// Download into `dir` with `.part` resume; returns the final path.
pub async fn download<F, P>(url: &Url, dir: &Path, resolve: &F, cancel: &AtomicBool, on_progress: P) -> Result<PathBuf, String>
where
    F: Fn(&Url) -> Result<reqwest::Client, String>,
    P: Fn(Progress),
{
    tokio::fs::create_dir_all(dir).await.map_err(|e| e.to_string())?;
    // First request: learn the name (and size) without assuming a partial file.
    let (final_url, resp) = send(url, resolve, 0).await?;
    if !resp.status().is_success() {
        return Err(format!("{final_url}: HTTP {}", resp.status()));
    }
    let name = filename_for(&final_url, resp.headers().get("content-disposition").and_then(|v| v.to_str().ok()));
    let dest = dir.join(&name);
    let part = dir.join(format!("{name}.part"));
    let have = tokio::fs::metadata(&part).await.map(|m| m.len()).unwrap_or(0);
    let (resp, mut done, append) = if have > 0 && resp.headers().get("accept-ranges").and_then(|v| v.to_str().ok()) == Some("bytes") {
        drop(resp);
        let (_, r2) = send(&final_url, resolve, have).await?;
        if r2.status().as_u16() == 206 {
            (r2, have, true)
        } else {
            (r2, 0, false)
        }
    } else {
        (resp, 0, false)
    };
    let total = resp.content_length().map(|n| n + done);
    let mut f = if append {
        tokio::fs::OpenOptions::new().append(true).open(&part).await
    } else {
        tokio::fs::File::create(&part).await
    }
    .map_err(|e| format!("{}: {e}", part.display()))?;
    let mut stream = resp.bytes_stream();
    let mut last = std::time::Instant::now();
    on_progress(Progress { done, total, file: name.clone() });
    while let Some(chunk) = stream.next().await {
        if cancel.load(Ordering::SeqCst) {
            f.flush().await.ok();
            return Err("cancelled (the partial file is kept and resumes next time)".into());
        }
        let chunk = chunk.map_err(|e| e.to_string())?;
        f.write_all(&chunk).await.map_err(|e| e.to_string())?;
        done += chunk.len() as u64;
        if last.elapsed().as_millis() > 250 {
            last = std::time::Instant::now();
            on_progress(Progress { done, total, file: name.clone() });
        }
    }
    f.flush().await.map_err(|e| e.to_string())?;
    drop(f);
    tokio::fs::rename(&part, &dest).await.map_err(|e| e.to_string())?;
    on_progress(Progress { done, total: Some(done), file: name });
    Ok(dest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_latin1_and_1252() {
        assert_eq!(decode_body("café".as_bytes(), "text/html; charset=iso-8859-1"), "café");
        assert_eq!(decode_body(b"caf\xe9 \x93q\x94", "text/html; charset=windows-1252"), "café “q”");
        assert_eq!(decode_body(b"<meta charset=\"ISO-8859-1\">caf\xe9", "text/html"), "<meta charset=\"ISO-8859-1\">café");
        assert_eq!(decode_body(b"caf\xe9", "text/html"), "caf\u{FFFD}");
    }

    #[test]
    fn names() {
        let u = Url::parse("https://example.com/dl/my%20file.tar.gz?x=1").unwrap();
        assert_eq!(filename_for(&u, None), "my file.tar.gz");
        assert_eq!(filename_for(&u, Some("attachment; filename=\"../../etc/passwd\"")), "_.._etc_passwd");
        assert_eq!(filename_for(&u, Some("attachment; filename*=UTF-8''caf%C3%A9.pdf")), "café.pdf");
        assert_eq!(filename_for(&Url::parse("https://example.com/").unwrap(), None), "download");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn downloads_follow_redirects_through_the_resolver() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move {
            loop {
                let (mut s, _) = l.accept().await.unwrap();
                let mut buf = [0u8; 2048];
                let n = s.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let resp = if req.starts_with("GET /start") {
                    "HTTP/1.1 302 Found\r\nLocation: /file.bin\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string()
                } else {
                    "HTTP/1.1 200 OK\r\nContent-Length: 11\r\nConnection: close\r\n\r\nhello world".to_string()
                };
                let _ = s.write_all(resp.as_bytes()).await;
            }
        });
        let dir = tempfile::tempdir().unwrap();
        let hops = std::sync::Mutex::new(Vec::new());
        let resolve = |u: &Url| {
            hops.lock().unwrap().push(u.path().to_string());
            crate::route::client(&crate::route::Resolved::Direct, std::time::Duration::from_secs(5))
        };
        let url = Url::parse(&format!("http://127.0.0.1:{port}/start")).unwrap();
        let path = download(&url, dir.path(), &resolve, &AtomicBool::new(false), |_| {}).await.unwrap();
        assert_eq!(path.file_name().unwrap(), "file.bin");
        assert_eq!(std::fs::read_to_string(path).unwrap(), "hello world");
        assert_eq!(hops.lock().unwrap().as_slice(), ["/start", "/file.bin"]);
    }
}
