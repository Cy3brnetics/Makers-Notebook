//! Remote endpoints for the transfer queue (§3.8.6): FTP and explicit FTPS,
//! WebDAV, S3-compatible object storage (AWS S3, MinIO, R2, …), TFTP and
//! rsync. Each supports `list`, `get` (to a local file) and `put` (from one).
//!
//! Downloads go to `<dest>.part` and are renamed into place when complete.
//! Uploads stream from disk. Passwords and secret keys are part of the
//! endpoint value; the app stores them per user, never in the project.

use crate::{hex, tftp, Progress, Result, TransferError};
use futures_util::StreamExt;
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use tokio::io::AsyncWriteExt;
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum FtpTls {
    /// Plain FTP: the password and data cross the network unencrypted.
    #[default]
    None,
    /// `AUTH TLS` on the normal port, then protected data channels.
    Explicit,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Endpoint {
    Ftp {
        host: String,
        #[serde(default)]
        port: Option<u16>,
        #[serde(default)]
        user: Option<String>,
        #[serde(default)]
        password: Option<String>,
        #[serde(default)]
        tls: FtpTls,
    },
    Webdav {
        /// Base collection URL, `https://cloud.example/remote.php/dav/files/me`.
        url: String,
        #[serde(default)]
        user: Option<String>,
        #[serde(default)]
        password: Option<String>,
    },
    S3 {
        /// `https://s3.eu-central-1.amazonaws.com` or `http://minio.local:9000`.
        endpoint: String,
        region: String,
        bucket: String,
        access_key: String,
        #[serde(default)]
        secret_key: Option<String>,
        /// `endpoint/bucket/key` instead of `bucket.endpoint/key` (MinIO usually needs this).
        #[serde(default)]
        path_style: bool,
    },
    Tftp {
        host: String,
        #[serde(default)]
        port: Option<u16>,
    },
    Rsync {
        /// `user@host:/srv/builds` (over SSH with your keys or agent) or `rsync://host/module`.
        target: String,
    },
}

impl Endpoint {
    pub fn secret(&self) -> Option<&str> {
        match self {
            Endpoint::Ftp { password, .. } | Endpoint::Webdav { password, .. } => password.as_deref(),
            Endpoint::S3 { secret_key, .. } => secret_key.as_deref(),
            _ => None,
        }
        .filter(|s| !s.is_empty())
    }

    /// A copy without the password or secret key (for showing in the UI).
    pub fn redacted(&self) -> Endpoint {
        let mut e = self.clone();
        e.set_secret(None);
        e
    }

    pub fn set_secret(&mut self, s: Option<String>) {
        match self {
            Endpoint::Ftp { password, .. } | Endpoint::Webdav { password, .. } => *password = s,
            Endpoint::S3 { secret_key, .. } => *secret_key = s,
            _ => {}
        }
    }

    pub fn validate(&self) -> Result<()> {
        let bad = |m: &str| Err(TransferError::Invalid(m.into()));
        match self {
            Endpoint::Ftp { host, .. } | Endpoint::Tftp { host, .. } if host.trim().is_empty() => bad("give a host name"),
            Endpoint::Webdav { url, .. } if !(url.starts_with("http://") || url.starts_with("https://")) => bad("the WebDAV URL must start with http:// or https://"),
            Endpoint::S3 { endpoint, .. } if !(endpoint.starts_with("http://") || endpoint.starts_with("https://")) => bad("the S3 endpoint must start with http:// or https://"),
            Endpoint::S3 { bucket, access_key, region, .. } if bucket.is_empty() || access_key.is_empty() || region.is_empty() => bad("S3 needs a bucket, region and access key"),
            Endpoint::Rsync { target } if target.trim().is_empty() || target.starts_with('-') => bad("give an rsync target such as user@host:/path"),
            _ => Ok(()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RemoteEntry {
    pub name: String,
    /// Full remote path, usable for `get`.
    pub path: String,
    pub size: Option<u64>,
    pub is_dir: bool,
}

pub fn join(dir: &str, name: &str) -> String {
    let d = dir.trim_end_matches('/');
    if d.is_empty() {
        name.trim_start_matches('/').to_string()
    } else {
        format!("{d}/{}", name.trim_start_matches('/'))
    }
}

/// The part of `path` after the last `/`.
fn base_name(path: &str) -> &str {
    path.trim_end_matches('/').rsplit('/').next().unwrap_or(path)
}

pub async fn list(client: &reqwest::Client, ep: &Endpoint, dir: &str) -> Result<Vec<RemoteEntry>> {
    ep.validate()?;
    let mut out = match ep {
        Endpoint::Ftp { .. } => {
            let ep = ep.clone();
            let dir = dir.to_string();
            tokio::task::spawn_blocking(move || ftp_list(&ep, &dir)).await.map_err(|e| TransferError::Invalid(e.to_string()))??
        }
        Endpoint::Webdav { url, user, password } => webdav_list(client, url, user.as_deref(), password.as_deref(), dir).await?,
        Endpoint::S3 { .. } => s3_list(client, ep, dir).await?,
        Endpoint::Tftp { .. } => return Err(TransferError::Invalid("TFTP cannot list directories; give a file name".into())),
        Endpoint::Rsync { target } => rsync_list(target, dir).await?,
    };
    out.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    Ok(out)
}

/// Download `path` to `dest` (through `<dest>.part`). Returns the byte count.
pub async fn get(client: &reqwest::Client, ep: &Endpoint, path: &str, dest: &Path, cancel: &CancellationToken, progress: Progress<'_>) -> Result<u64> {
    ep.validate()?;
    if let Some(d) = dest.parent() {
        tokio::fs::create_dir_all(d).await?;
    }
    let part = crate::download::part_path(dest);
    let n = match ep {
        Endpoint::Ftp { .. } => tokio::task::block_in_place(|| ftp_get(ep, path, &part, cancel, progress))?,
        Endpoint::Webdav { url, user, password } => {
            let r = auth(client.get(dav_url(url, path)), user.as_deref(), password.as_deref()).send().await?;
            stream_to(r, &part, cancel, progress).await?
        }
        Endpoint::S3 { .. } => {
            let r = s3_request(client, ep, reqwest::Method::GET, path, &[], None)?.send().await?;
            stream_to(r, &part, cancel, progress).await?
        }
        Endpoint::Tftp { host, port } => tftp::get(&tftp_addr(host, *port).await?, path, &part, cancel, progress).await?,
        Endpoint::Rsync { target } => {
            rsync_run(&[&format!("{}/{}", target.trim_end_matches('/'), path.trim_start_matches('/')), &part.to_string_lossy()], cancel, progress).await?;
            tokio::fs::metadata(&part).await?.len()
        }
    };
    tokio::fs::rename(&part, dest).await?;
    Ok(n)
}

/// Upload `src` to `path`. Returns the byte count.
pub async fn put(client: &reqwest::Client, ep: &Endpoint, src: &Path, path: &str, cancel: &CancellationToken, progress: Progress<'_>) -> Result<u64> {
    ep.validate()?;
    let size = tokio::fs::metadata(src).await?.len();
    match ep {
        Endpoint::Ftp { .. } => tokio::task::block_in_place(|| ftp_put(ep, src, path, size, cancel, progress)),
        Endpoint::Webdav { url, user, password } => {
            let (body, sent) = file_body(src, cancel).await?;
            let req = auth(client.put(dav_url(url, path)), user.as_deref(), password.as_deref()).header("content-length", size).body(body);
            let mut r = drive(req, &sent, size, cancel, progress).await?;
            if r.status().as_u16() == 409 {
                // Missing parent collections: create them, then try once more.
                let mut acc = String::new();
                for seg in path.trim_matches('/').split('/').collect::<Vec<_>>().split_last().map(|x| x.1).unwrap_or(&[]) {
                    acc = join(&acc, seg);
                    let _ = auth(client.request(reqwest::Method::from_bytes(b"MKCOL").unwrap(), dav_url(url, &acc)), user.as_deref(), password.as_deref()).send().await;
                }
                let (body, sent) = file_body(src, cancel).await?;
                let req = auth(client.put(dav_url(url, path)), user.as_deref(), password.as_deref()).header("content-length", size).body(body);
                r = drive(req, &sent, size, cancel, progress).await?;
            }
            ok_status(&r)?;
            Ok(size)
        }
        Endpoint::S3 { .. } => {
            let (body, sent) = file_body(src, cancel).await?;
            let r = drive(s3_request(client, ep, reqwest::Method::PUT, path, &[], Some(size))?.body(body), &sent, size, cancel, progress).await?;
            ok_status(&r)?;
            Ok(size)
        }
        Endpoint::Tftp { host, port } => tftp::put(&tftp_addr(host, *port).await?, src, path, cancel, progress).await,
        Endpoint::Rsync { target } => {
            rsync_run(&[&src.to_string_lossy(), &format!("{}/{}", target.trim_end_matches('/'), path.trim_start_matches('/'))], cancel, progress).await?;
            Ok(size)
        }
    }
}

fn ok_status(r: &reqwest::Response) -> Result<()> {
    if r.status().is_success() {
        Ok(())
    } else {
        Err(TransferError::Http(format!("HTTP {}", r.status())))
    }
}

async fn stream_to(r: reqwest::Response, part: &Path, cancel: &CancellationToken, progress: Progress<'_>) -> Result<u64> {
    ok_status(&r)?;
    let total = r.content_length();
    let mut f = tokio::fs::File::create(part).await?;
    let mut done = 0u64;
    let mut body = r.bytes_stream();
    progress(0, total);
    loop {
        let chunk = tokio::select! {
            _ = cancel.cancelled() => return Err(TransferError::Cancelled),
            c = body.next() => c,
        };
        let Some(chunk) = chunk else { break };
        let chunk = chunk?;
        f.write_all(&chunk).await?;
        done += chunk.len() as u64;
        progress(done, total);
    }
    f.flush().await?;
    Ok(done)
}

/// A streaming request body that counts bytes sent and stops on cancel.
async fn file_body(src: &Path, cancel: &CancellationToken) -> Result<(reqwest::Body, Arc<AtomicU64>)> {
    let f = tokio::fs::File::open(src).await?;
    let cancel = cancel.clone();
    let sent = Arc::new(AtomicU64::new(0));
    let counter = sent.clone();
    let s = tokio_util::io::ReaderStream::with_capacity(f, 64 * 1024).map(move |c| {
        if cancel.is_cancelled() {
            return Err(std::io::Error::other("cancelled"));
        }
        if let Ok(b) = &c {
            counter.fetch_add(b.len() as u64, Ordering::Relaxed);
        }
        c
    });
    Ok((reqwest::Body::wrap_stream(s), sent))
}

/// Await an upload request, reporting the byte counter every 100 ms.
async fn drive(req: reqwest::RequestBuilder, sent: &AtomicU64, size: u64, cancel: &CancellationToken, progress: Progress<'_>) -> Result<reqwest::Response> {
    let fut = req.send();
    tokio::pin!(fut);
    let mut tick = tokio::time::interval(std::time::Duration::from_millis(100));
    progress(0, Some(size));
    loop {
        tokio::select! {
            r = &mut fut => {
                if cancel.is_cancelled() {
                    return Err(TransferError::Cancelled);
                }
                let r = r?;
                progress(sent.load(Ordering::Relaxed), Some(size));
                return Ok(r);
            }
            _ = tick.tick() => progress(sent.load(Ordering::Relaxed), Some(size)),
            _ = cancel.cancelled() => return Err(TransferError::Cancelled),
        }
    }
}

fn auth(r: reqwest::RequestBuilder, user: Option<&str>, password: Option<&str>) -> reqwest::RequestBuilder {
    match user.filter(|u| !u.is_empty()) {
        Some(u) => r.basic_auth(u, password),
        None => r,
    }
}

// ------------------------------------------------------------------- FTP

type Ftp = suppaftp::RustlsFtpStream;

pub(crate) fn tls_config() -> Arc<rustls::ClientConfig> {
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    Arc::new(rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider())).with_safe_default_protocol_versions().expect("TLS versions").with_root_certificates(roots).with_no_client_auth())
}

fn ftp_err(e: suppaftp::FtpError) -> TransferError {
    TransferError::Protocol(format!("FTP: {e}"))
}

fn ftp_connect(ep: &Endpoint) -> Result<Ftp> {
    let Endpoint::Ftp { host, port, user, password, tls } = ep else { unreachable!() };
    let addr = format!("{}:{}", host.trim(), port.unwrap_or(21));
    let sock = std::net::ToSocketAddrs::to_socket_addrs(&addr)?.next().ok_or_else(|| TransferError::Invalid(format!("cannot resolve {host}")))?;
    let mut ftp = Ftp::connect_timeout(sock, std::time::Duration::from_secs(10)).map_err(ftp_err)?;
    if *tls == FtpTls::Explicit {
        ftp = ftp.into_secure(suppaftp::RustlsConnector::from(tls_config()), host.trim()).map_err(ftp_err)?;
    }
    let user = user.as_deref().filter(|u| !u.is_empty()).unwrap_or("anonymous");
    ftp.login(user, password.as_deref().unwrap_or("")).map_err(ftp_err)?;
    ftp.transfer_type(suppaftp::types::FileType::Binary).map_err(ftp_err)?;
    Ok(ftp)
}

fn ftp_list(ep: &Endpoint, dir: &str) -> Result<Vec<RemoteEntry>> {
    let mut ftp = ftp_connect(ep)?;
    let lines = ftp.list(Some(if dir.is_empty() { "." } else { dir })).map_err(ftp_err)?;
    let _ = ftp.quit();
    Ok(lines
        .iter()
        .filter_map(|l| {
            let f = suppaftp::list::File::try_from(l.as_str()).ok()?;
            let name = f.name().to_string();
            (name != "." && name != "..").then(|| RemoteEntry { path: join(dir, &name), name, size: (!f.is_directory()).then_some(f.size() as u64), is_dir: f.is_directory() })
        })
        .collect())
}

fn ftp_get(ep: &Endpoint, path: &str, part: &Path, cancel: &CancellationToken, progress: Progress<'_>) -> Result<u64> {
    let mut ftp = ftp_connect(ep)?;
    let total = ftp.size(path).ok().map(|n| n as u64);
    let mut f = std::fs::File::create(part)?;
    let mut done = 0u64;
    progress(0, total);
    let res = ftp.retr(path, |r| {
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            if cancel.is_cancelled() {
                return Err(suppaftp::FtpError::ConnectionError(std::io::Error::other("cancelled")));
            }
            let n = r.read(&mut buf).map_err(suppaftp::FtpError::ConnectionError)?;
            if n == 0 {
                return Ok(());
            }
            f.write_all(&buf[..n]).map_err(suppaftp::FtpError::ConnectionError)?;
            done += n as u64;
            progress(done, total);
        }
    });
    let _ = ftp.quit();
    if cancel.is_cancelled() {
        return Err(TransferError::Cancelled);
    }
    res.map_err(ftp_err)?;
    Ok(done)
}

struct Counting<'a, R> {
    inner: R,
    done: u64,
    total: u64,
    cancel: &'a CancellationToken,
    progress: Progress<'a>,
}

impl<R: Read> Read for Counting<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.cancel.is_cancelled() {
            return Err(std::io::Error::other("cancelled"));
        }
        let n = self.inner.read(buf)?;
        self.done += n as u64;
        (self.progress)(self.done, Some(self.total));
        Ok(n)
    }
}

fn ftp_put(ep: &Endpoint, src: &Path, path: &str, size: u64, cancel: &CancellationToken, progress: Progress<'_>) -> Result<u64> {
    let mut ftp = ftp_connect(ep)?;
    let mut r = Counting { inner: std::io::BufReader::new(std::fs::File::open(src)?), done: 0, total: size, cancel, progress };
    let res = ftp.put_file(path, &mut r);
    let _ = ftp.quit();
    if cancel.is_cancelled() {
        return Err(TransferError::Cancelled);
    }
    res.map_err(ftp_err)
}

// ---------------------------------------------------------------- WebDAV

/// Percent-encode each path segment, keeping `/`.
pub(crate) fn enc_path(p: &str) -> String {
    p.split('/').map(|s| enc(s, false)).collect::<Vec<_>>().join("/")
}

/// RFC 3986 unreserved characters stay; everything else is `%XX`.
pub(crate) fn enc(s: &str, keep_slash: bool) -> String {
    let mut o = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) || (keep_slash && b == b'/') {
            o.push(b as char);
        } else {
            o.push_str(&format!("%{b:02X}"));
        }
    }
    o
}

fn dec(s: &str) -> String {
    let b = s.as_bytes();
    let mut o = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                o.push(v);
                i += 3;
                continue;
            }
        }
        o.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&o).into_owned()
}

fn dav_url(base: &str, path: &str) -> String {
    format!("{}/{}", base.trim_end_matches('/'), enc_path(path.trim_start_matches('/')))
}

/// Elements of a tiny, namespace-agnostic XML scan: (local name, text) for
/// every leaf, plus markers for element boundaries. Enough for WebDAV
/// multistatus and S3 listings; not a general XML parser.
#[derive(Debug, PartialEq)]
pub(crate) enum Tok {
    Open(String),
    Close(String),
    Text(String),
}

pub(crate) fn xml_tokens(x: &str) -> Vec<Tok> {
    let mut out = Vec::new();
    let mut rest = x;
    while let Some(lt) = rest.find('<') {
        let text = rest[..lt].trim();
        if !text.is_empty() {
            out.push(Tok::Text(unescape(text)));
        }
        let Some(gt) = rest[lt..].find('>') else { break };
        let tag = &rest[lt + 1..lt + gt];
        rest = &rest[lt + gt + 1..];
        if tag.starts_with('?') || tag.starts_with('!') {
            continue;
        }
        let (close, body) = match tag.strip_prefix('/') {
            Some(b) => (true, b),
            None => (false, tag),
        };
        let selfclose = body.ends_with('/');
        let name = body.trim_end_matches('/').split_whitespace().next().unwrap_or("");
        let local = name.rsplit(':').next().unwrap_or(name).to_string();
        if close {
            out.push(Tok::Close(local));
        } else {
            out.push(Tok::Open(local.clone()));
            if selfclose {
                out.push(Tok::Close(local));
            }
        }
    }
    out
}

fn unescape(s: &str) -> String {
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
}

/// Parse a PROPFIND multistatus. `base_path` is the URL path of the listed
/// collection; the collection itself is skipped.
pub(crate) fn parse_propfind(xml: &str, base_path: &str, dir: &str) -> Vec<RemoteEntry> {
    let mut out = Vec::new();
    let (mut href, mut size, mut is_dir, mut cur) = (String::new(), None, false, String::new());
    for t in xml_tokens(xml) {
        match t {
            Tok::Open(n) => {
                if n == "response" {
                    href.clear();
                    size = None;
                    is_dir = false;
                }
                if n == "collection" {
                    is_dir = true;
                }
                cur = n;
            }
            Tok::Text(v) => match cur.as_str() {
                "href" => href = v,
                "getcontentlength" => size = v.parse().ok(),
                _ => {}
            },
            Tok::Close(n) if n == "response" => {
                let path = href.split("://").nth(1).map(|r| r.find('/').map(|i| &r[i..]).unwrap_or("/")).unwrap_or(&href);
                let path = dec(path);
                if path.trim_end_matches('/') == base_path.trim_end_matches('/') {
                    continue;
                }
                let name = base_name(&path).to_string();
                if !name.is_empty() {
                    out.push(RemoteEntry { path: join(dir, &name), name, size: if is_dir { None } else { size }, is_dir });
                }
            }
            Tok::Close(_) => cur.clear(),
        }
    }
    out
}

async fn webdav_list(client: &reqwest::Client, url: &str, user: Option<&str>, password: Option<&str>, dir: &str) -> Result<Vec<RemoteEntry>> {
    let mut target = dav_url(url, dir);
    if !target.ends_with('/') {
        target.push('/');
    }
    let body = r#"<?xml version="1.0"?><d:propfind xmlns:d="DAV:"><d:prop><d:resourcetype/><d:getcontentlength/></d:prop></d:propfind>"#;
    let r = auth(client.request(reqwest::Method::from_bytes(b"PROPFIND").unwrap(), &target), user, password).header("depth", "1").header("content-type", "application/xml").body(body).send().await?;
    if r.status().as_u16() != 207 {
        ok_status(&r)?;
    }
    let base_path = dec(target.split("://").nth(1).and_then(|r| r.find('/').map(|i| &r[i..])).unwrap_or("/"));
    Ok(parse_propfind(&r.text().await?, &base_path, dir))
}

// -------------------------------------------------------------------- S3

const EMPTY_SHA256: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

/// Seconds since the epoch → (`YYYYMMDD`, `YYYYMMDDTHHMMSSZ`) in UTC.
pub(crate) fn amz_dates(secs: u64) -> (String, String) {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    let date = format!("{y:04}{m:02}{d:02}");
    (date.clone(), format!("{date}T{:02}{:02}{:02}Z", rem / 3600, rem % 3600 / 60, rem % 60))
}

fn hmac(key: &[u8], data: &str) -> Vec<u8> {
    let mut m = Hmac::<Sha256>::new_from_slice(key).expect("hmac key");
    m.update(data.as_bytes());
    m.finalize().into_bytes().to_vec()
}

pub(crate) struct SigV4<'a> {
    pub method: &'a str,
    /// Already encoded path, starting with `/`.
    pub uri: &'a str,
    /// (name, value) unencoded; encoded and sorted here.
    pub query: &'a [(String, String)],
    /// (lowercase name, value), must include `host`; sorted here.
    pub headers: &'a [(String, String)],
    pub payload_hash: &'a str,
    pub region: &'a str,
    pub access_key: &'a str,
    pub secret_key: &'a str,
    pub amz_date: &'a str,
}

/// AWS Signature Version 4 `Authorization` header for service `s3`.
pub(crate) fn sigv4(s: &SigV4) -> String {
    let mut q: Vec<(String, String)> = s.query.iter().map(|(k, v)| (enc(k, false), enc(v, false))).collect();
    q.sort();
    let cq = q.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("&");
    let mut h: Vec<(String, String)> = s.headers.iter().map(|(k, v)| (k.to_ascii_lowercase(), v.trim().to_string())).collect();
    h.sort();
    let ch: String = h.iter().map(|(k, v)| format!("{k}:{v}\n")).collect();
    let signed = h.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>().join(";");
    let creq = format!("{}\n{}\n{cq}\n{ch}\n{signed}\n{}", s.method, s.uri, s.payload_hash);
    let date = &s.amz_date[..8];
    let scope = format!("{date}/{}/s3/aws4_request", s.region);
    let sts = format!("AWS4-HMAC-SHA256\n{}\n{scope}\n{}", s.amz_date, hex(&Sha256::digest(creq.as_bytes())));
    let k = hmac(format!("AWS4{}", s.secret_key).as_bytes(), date);
    let k = hmac(&k, s.region);
    let k = hmac(&k, "s3");
    let k = hmac(&k, "aws4_request");
    format!("AWS4-HMAC-SHA256 Credential={}/{scope},SignedHeaders={signed},Signature={}", s.access_key, hex(&hmac(&k, &sts)))
}

fn s3_request(client: &reqwest::Client, ep: &Endpoint, method: reqwest::Method, key: &str, query: &[(String, String)], content_length: Option<u64>) -> Result<reqwest::RequestBuilder> {
    let Endpoint::S3 { endpoint, region, bucket, access_key, secret_key, path_style } = ep else { unreachable!() };
    let u = reqwest::Url::parse(endpoint).map_err(|e| TransferError::Invalid(e.to_string()))?;
    let scheme = u.scheme();
    let mut host = u.host_str().unwrap_or("").to_string();
    if let Some(p) = u.port() {
        host = format!("{host}:{p}");
    }
    let key = key.trim_start_matches('/');
    let (host, uri) = if *path_style { (host, format!("/{}/{}", enc(bucket, false), enc_path(key))) } else { (format!("{bucket}.{host}"), format!("/{}", enc_path(key))) };
    let (_, amz_date) = amz_dates(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs());
    let payload = if method == reqwest::Method::PUT { "UNSIGNED-PAYLOAD" } else { EMPTY_SHA256 };
    let headers = vec![("host".to_string(), host.clone()), ("x-amz-content-sha256".to_string(), payload.to_string()), ("x-amz-date".to_string(), amz_date.clone())];
    let authz = sigv4(&SigV4 { method: method.as_str(), uri: &uri, query, headers: &headers, payload_hash: payload, region, access_key, secret_key: secret_key.as_deref().unwrap_or(""), amz_date: &amz_date });
    let mut url = format!("{scheme}://{host}{uri}");
    if !query.is_empty() {
        url.push('?');
        url.push_str(&query.iter().map(|(k, v)| format!("{}={}", enc(k, false), enc(v, false))).collect::<Vec<_>>().join("&"));
    }
    let mut r = client.request(method, url).header("x-amz-content-sha256", payload).header("x-amz-date", amz_date).header("authorization", authz);
    if let Some(n) = content_length {
        r = r.header("content-length", n);
    }
    Ok(r)
}

/// Parse one ListObjectsV2 page: entries, and the continuation token if truncated.
pub(crate) fn parse_s3_list(xml: &str, prefix: &str) -> (Vec<RemoteEntry>, Option<String>) {
    let mut out = Vec::new();
    let (mut key, mut size, mut cur, mut in_contents, mut in_prefixes) = (String::new(), None, String::new(), false, false);
    let (mut truncated, mut token) = (false, None);
    for t in xml_tokens(xml) {
        match t {
            Tok::Open(n) => {
                match n.as_str() {
                    "Contents" => {
                        in_contents = true;
                        key.clear();
                        size = None;
                    }
                    "CommonPrefixes" => in_prefixes = true,
                    _ => {}
                }
                cur = n;
            }
            Tok::Text(v) => match (cur.as_str(), in_contents, in_prefixes) {
                ("Key", true, _) => key = v,
                ("Size", true, _) => size = v.parse().ok(),
                ("Prefix", _, true) => {
                    let name = v.strip_prefix(prefix).unwrap_or(&v).trim_end_matches('/').to_string();
                    out.push(RemoteEntry { name, path: v.trim_end_matches('/').to_string(), size: None, is_dir: true });
                }
                ("IsTruncated", false, false) => truncated = v == "true",
                ("NextContinuationToken", false, false) => token = Some(v),
                _ => {}
            },
            Tok::Close(n) => {
                if n == "Contents" {
                    in_contents = false;
                    if key != prefix {
                        out.push(RemoteEntry { name: key.strip_prefix(prefix).unwrap_or(&key).to_string(), path: key.clone(), size, is_dir: false });
                    }
                }
                if n == "CommonPrefixes" {
                    in_prefixes = false;
                }
                cur.clear();
            }
        }
    }
    (out, if truncated { token } else { None })
}

async fn s3_list(client: &reqwest::Client, ep: &Endpoint, dir: &str) -> Result<Vec<RemoteEntry>> {
    let prefix = match dir.trim_matches('/') {
        "" => String::new(),
        d => format!("{d}/"),
    };
    let mut out = Vec::new();
    let mut token: Option<String> = None;
    for _ in 0..20 {
        let mut q = vec![("delimiter".to_string(), "/".to_string()), ("list-type".to_string(), "2".to_string()), ("prefix".to_string(), prefix.clone())];
        if let Some(t) = &token {
            q.push(("continuation-token".into(), t.clone()));
        }
        let r = s3_request(client, ep, reqwest::Method::GET, "", &q, None)?.send().await?;
        let status = r.status();
        let text = r.text().await?;
        if !status.is_success() {
            let code = xml_tokens(&text).into_iter().skip_while(|t| *t != Tok::Open("Code".into())).nth(1);
            return Err(TransferError::Http(format!("HTTP {status}{}", match code {
                Some(Tok::Text(c)) => format!(" ({c})"),
                _ => String::new(),
            })));
        }
        let (page, next) = parse_s3_list(&text, &prefix);
        out.extend(page);
        token = next;
        if token.is_none() {
            break;
        }
    }
    Ok(out)
}

// ------------------------------------------------------------------ TFTP

async fn tftp_addr(host: &str, port: Option<u16>) -> Result<std::net::SocketAddr> {
    tokio::net::lookup_host((host.trim(), port.unwrap_or(69))).await?.next().ok_or_else(|| TransferError::Invalid(format!("cannot resolve {host}")))
}

// ----------------------------------------------------------------- rsync

pub fn rsync_available() -> bool {
    std::process::Command::new("rsync").arg("--version").stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status().is_ok_and(|s| s.success())
}

/// Parse `rsync --list-only` output.
pub(crate) fn parse_rsync_list(out: &str, dir: &str) -> Vec<RemoteEntry> {
    out.lines()
        .filter_map(|l| {
            let mut it = l.split_whitespace();
            let perms = it.next()?;
            let size = it.next()?.replace([',', '.'], "").parse::<u64>().ok();
            let _date = it.next()?;
            let _time = it.next()?;
            let name = it.collect::<Vec<_>>().join(" ");
            let name = name.split(" -> ").next().unwrap_or(&name).to_string();
            if name.is_empty() || name == "." || perms.len() < 10 {
                return None;
            }
            let is_dir = perms.starts_with('d');
            Some(RemoteEntry { path: join(dir, &name), name, size: if is_dir { None } else { size }, is_dir })
        })
        .collect()
}

fn rsync_cmd() -> tokio::process::Command {
    let mut c = tokio::process::Command::new("rsync");
    // Never prompt: a password prompt would hang the queue. Keys and the agent work.
    c.env("RSYNC_RSH", "ssh -o BatchMode=yes -o ConnectTimeout=10").stdin(std::process::Stdio::null()).kill_on_drop(true);
    c
}

async fn rsync_list(target: &str, dir: &str) -> Result<Vec<RemoteEntry>> {
    let mut t = target.trim_end_matches('/').to_string();
    if !dir.is_empty() {
        t = format!("{t}/{}", dir.trim_matches('/'));
    }
    t.push('/');
    let o = rsync_cmd().arg("--list-only").arg("--").arg(&t).output().await.map_err(|e| TransferError::Invalid(format!("rsync: {e} (is rsync installed?)")))?;
    if !o.status.success() {
        return Err(TransferError::Protocol(format!("rsync: {}", String::from_utf8_lossy(&o.stderr).trim())));
    }
    Ok(parse_rsync_list(&String::from_utf8_lossy(&o.stdout), dir))
}

/// Parse a `--info=progress2` line: (bytes done, percent).
pub(crate) fn parse_rsync_progress(line: &str) -> Option<(u64, u8)> {
    let mut it = line.split_whitespace();
    let bytes = it.next()?.replace([',', '.'], "").parse().ok()?;
    let pct = it.next()?.strip_suffix('%')?.parse().ok()?;
    Some((bytes, pct))
}

async fn rsync_run(args: &[&str], cancel: &CancellationToken, progress: Progress<'_>) -> Result<()> {
    use tokio::io::AsyncReadExt;
    let mut child = rsync_cmd()
        .args(["-a", "--partial", "--info=progress2", "--no-inc-recursive", "--"])
        .args(args)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| TransferError::Invalid(format!("rsync: {e} (is rsync installed?)")))?;
    let mut out = child.stdout.take().unwrap();
    let mut err = child.stderr.take().unwrap();
    let mut buf = [0u8; 4096];
    let mut line = String::new();
    loop {
        tokio::select! {
            _ = cancel.cancelled() => {
                let _ = child.kill().await;
                return Err(TransferError::Cancelled);
            }
            n = out.read(&mut buf) => {
                let n = n?;
                if n == 0 { break; }
                for ch in String::from_utf8_lossy(&buf[..n]).chars() {
                    if ch == '\r' || ch == '\n' {
                        if let Some((done, pct)) = parse_rsync_progress(&line) {
                            let total = if pct > 0 { Some(done * 100 / u64::from(pct)) } else { None };
                            progress(done, total);
                        }
                        line.clear();
                    } else {
                        line.push(ch);
                    }
                }
            }
        }
    }
    let mut e = String::new();
    let _ = err.read_to_string(&mut e).await;
    let st = child.wait().await?;
    if !st.success() {
        return Err(TransferError::Protocol(format!("rsync: {}", e.trim())));
    }
    Ok(())
}

/// The local file name for downloading `remote` into a directory.
pub fn local_name(remote: &str) -> PathBuf {
    let n = base_name(remote);
    let clean: String = n.chars().map(|c| if c == '/' || c == '\\' || c.is_control() { '_' } else { c }).collect();
    PathBuf::from(if clean.is_empty() || clean == "." || clean == ".." { "download".to_string() } else { clean })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sigv4_matches_the_aws_example() {
        // "GET Object" example from the AWS Signature Version 4 documentation for S3.
        let headers = vec![
            ("host".to_string(), "examplebucket.s3.amazonaws.com".to_string()),
            ("range".to_string(), "bytes=0-9".to_string()),
            ("x-amz-content-sha256".to_string(), EMPTY_SHA256.to_string()),
            ("x-amz-date".to_string(), "20130524T000000Z".to_string()),
        ];
        let a = sigv4(&SigV4 {
            method: "GET",
            uri: "/test.txt",
            query: &[],
            headers: &headers,
            payload_hash: EMPTY_SHA256,
            region: "us-east-1",
            access_key: "AKIAIOSFODNN7EXAMPLE",
            secret_key: "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY",
            amz_date: "20130524T000000Z",
        });
        assert_eq!(a, "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20130524/us-east-1/s3/aws4_request,SignedHeaders=host;range;x-amz-content-sha256;x-amz-date,Signature=f0e8bdb87c964420e857bd35b5d6ed310bd44f0170aba48dd91039c6036bdb41");
    }

    #[test]
    fn dates() {
        assert_eq!(amz_dates(1_369_353_600), ("20130524".to_string(), "20130524T000000Z".to_string()));
        assert_eq!(amz_dates(951_782_400 + 3_723).1, "20000229T010203Z");
    }

    #[test]
    fn listings() {
        let x = r#"<?xml version="1.0"?><ListBucketResult><IsTruncated>true</IsTruncated><Contents><Key>fw/</Key><Size>0</Size></Contents><Contents><Key>fw/a.bin</Key><Size>12</Size></Contents><CommonPrefixes><Prefix>fw/old/</Prefix></CommonPrefixes><NextContinuationToken>tok&amp;1</NextContinuationToken></ListBucketResult>"#;
        let (e, t) = parse_s3_list(x, "fw/");
        assert_eq!(t.as_deref(), Some("tok&1"));
        assert_eq!(e, vec![RemoteEntry { name: "a.bin".into(), path: "fw/a.bin".into(), size: Some(12), is_dir: false }, RemoteEntry { name: "old".into(), path: "fw/old".into(), size: None, is_dir: true }]);

        let dav = r#"<d:multistatus xmlns:d="DAV:"><d:response><d:href>/dav/files/</d:href><d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype></d:prop></d:propstat></d:response><d:response><d:href>/dav/files/My%20board.kicad_pcb</d:href><d:propstat><d:prop><d:resourcetype/><d:getcontentlength>2048</d:getcontentlength></d:prop></d:propstat></d:response><d:response><d:href>http://h/dav/files/sub/</d:href><d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype></d:prop></d:propstat></d:response></d:multistatus>"#;
        let e = parse_propfind(dav, "/dav/files/", "");
        assert_eq!(e, vec![RemoteEntry { name: "My board.kicad_pcb".into(), path: "My board.kicad_pcb".into(), size: Some(2048), is_dir: false }, RemoteEntry { name: "sub".into(), path: "sub".into(), size: None, is_dir: true }]);

        let rs = "drwxr-xr-x          4,096 2026/11/12 10:00:00 .\n-rw-r--r--         12,345 2026/11/12 10:00:00 fw build.bin\ndrwxr-xr-x          4,096 2026/11/12 10:00:00 logs\n";
        let e = parse_rsync_list(rs, "out");
        assert_eq!(e[0], RemoteEntry { name: "fw build.bin".into(), path: "out/fw build.bin".into(), size: Some(12345), is_dir: false });
        assert!(e[1].is_dir);
        assert_eq!(parse_rsync_progress("      1,048,576  50%   10.00MB/s    0:00:01"), Some((1_048_576, 50)));
        assert_eq!(local_name("a/b/../c.txt"), PathBuf::from("c.txt"));
        assert_eq!(local_name(".."), PathBuf::from("download"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn webdav_round_trip_against_a_mock() {
        use crate::testserver::{serve, Req};
        let store = Arc::new(std::sync::Mutex::new(std::collections::HashMap::<String, Vec<u8>>::new()));
        let s2 = store.clone();
        let (url, log) = serve(Arc::new(move |r: &Req| {
            let mut st = s2.lock().unwrap();
            match r.method.as_str() {
                "PUT" if r.path.starts_with("/dav/new/") && !st.contains_key("/dav/new/") => (409, vec![], vec![]),
                "PUT" => {
                    st.insert(r.path.clone(), r.body.clone());
                    (201, vec![], vec![])
                }
                "MKCOL" => {
                    st.insert(r.path.clone() + "/", vec![]);
                    (201, vec![], vec![])
                }
                "GET" => match st.get(&r.path) {
                    Some(b) => (200, vec![], b.clone()),
                    None => (404, vec![], vec![]),
                },
                "PROPFIND" => {
                    let mut x = String::from(r#"<d:multistatus xmlns:d="DAV:"><d:response><d:href>/dav/</d:href></d:response>"#);
                    for (k, v) in st.iter().filter(|(k, _)| !k.ends_with('/')) {
                        x.push_str(&format!("<d:response><d:href>{k}</d:href><d:propstat><d:prop><d:getcontentlength>{}</d:getcontentlength></d:prop></d:propstat></d:response>", v.len()));
                    }
                    x.push_str("</d:multistatus>");
                    (207, vec![], x.into_bytes())
                }
                _ => (405, vec![], vec![]),
            }
        }))
        .await;
        let d = tempfile::tempdir().unwrap();
        let src = d.path().join("fw.bin");
        std::fs::write(&src, b"firmware bytes").unwrap();
        let ep = Endpoint::Webdav { url: format!("{url}/dav"), user: Some("me".into()), password: Some("pw".into()) };
        let c = reqwest::Client::new();
        let cancel = CancellationToken::new();
        assert_eq!(put(&c, &ep, &src, "new/fw.bin", &cancel, &|_, _| {}).await.unwrap(), 14);
        assert!(log.lock().unwrap().iter().any(|r| r.method == "MKCOL" && r.path == "/dav/new"));
        assert!(log.lock().unwrap().iter().any(|r| r.headers.contains("authorization: basic")));
        let l = list(&c, &ep, "").await.unwrap();
        assert!(l.iter().any(|e| e.name == "fw.bin" && e.size == Some(14)), "{l:?}");
        let dest = d.path().join("back.bin");
        get(&c, &ep, "new/fw.bin", &dest, &cancel, &|_, _| {}).await.unwrap();
        assert_eq!(std::fs::read(dest).unwrap(), b"firmware bytes");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn s3_requests_are_signed_and_listed() {
        use crate::testserver::{serve, Req};
        let (url, log) = serve(Arc::new(|r: &Req| {
            if !r.headers.contains("authorization: aws4-hmac-sha256 credential=ak/") {
                return (403, vec![], b"<Error><Code>AccessDenied</Code></Error>".to_vec());
            }
            match r.method.as_str() {
                "GET" if r.path.contains("list-type=2") => (200, vec![], b"<ListBucketResult><Contents><Key>builds/a.uf2</Key><Size>3</Size></Contents></ListBucketResult>".to_vec()),
                "GET" => (200, vec![], b"uf2".to_vec()),
                "PUT" => (200, vec![], vec![]),
                _ => (400, vec![], vec![]),
            }
        }))
        .await;
        let ep = Endpoint::S3 { endpoint: url, region: "us-east-1".into(), bucket: "bench".into(), access_key: "ak".into(), secret_key: Some("sk".into()), path_style: true };
        let c = reqwest::Client::new();
        let l = list(&c, &ep, "builds").await.unwrap();
        assert_eq!(l, vec![RemoteEntry { name: "a.uf2".into(), path: "builds/a.uf2".into(), size: Some(3), is_dir: false }]);
        assert!(log.lock().unwrap()[0].path.starts_with("/bench/?"), "{:?}", log.lock().unwrap()[0].path);
        let d = tempfile::tempdir().unwrap();
        let src = d.path().join("x.bin");
        std::fs::write(&src, b"abc").unwrap();
        put(&c, &ep, &src, "builds/x.bin", &CancellationToken::new(), &|_, _| {}).await.unwrap();
        let p = log.lock().unwrap().last().unwrap().clone();
        assert_eq!((p.method.as_str(), p.path.as_str(), p.body.as_slice()), ("PUT", "/bench/builds/x.bin", &b"abc"[..]));
        assert!(p.headers.contains("x-amz-content-sha256: unsigned-payload"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn rsync_local_round_trip() {
        if !rsync_available() {
            return;
        }
        let d = tempfile::tempdir().unwrap();
        let remote = d.path().join("remote");
        std::fs::create_dir_all(remote.join("logs")).unwrap();
        std::fs::write(remote.join("a.txt"), b"hello rsync").unwrap();
        let ep = Endpoint::Rsync { target: remote.to_string_lossy().into_owned() };
        let c = reqwest::Client::new();
        let l = list(&c, &ep, "").await.unwrap();
        assert_eq!(l.iter().map(|e| (e.name.as_str(), e.is_dir)).collect::<Vec<_>>(), vec![("logs", true), ("a.txt", false)]);
        let dest = d.path().join("got.txt");
        get(&c, &ep, "a.txt", &dest, &CancellationToken::new(), &|_, _| {}).await.unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), b"hello rsync");
        put(&c, &ep, &dest, "logs/up.txt", &CancellationToken::new(), &|_, _| {}).await.unwrap();
        assert_eq!(std::fs::read(remote.join("logs/up.txt")).unwrap(), b"hello rsync");
    }

    /// Scripted single-user FTP server: USER/PASS/TYPE/PASV/LIST/SIZE/RETR/STOR/QUIT.
    fn fake_ftp(root: PathBuf) -> u16 {
        use std::io::{BufRead, BufReader};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for c in l.incoming() {
                let Ok(c) = c else { break };
                let root = root.clone();
                std::thread::spawn(move || {
                    let mut w = c.try_clone().unwrap();
                    let mut r = BufReader::new(c);
                    let _ = w.write_all(b"220 fake\r\n");
                    let mut data: Option<std::net::TcpListener> = None;
                    let mut line = String::new();
                    while { line.clear(); r.read_line(&mut line).unwrap_or(0) > 0 } {
                        let (cmd, arg) = line.trim_end().split_once(' ').unwrap_or((line.trim_end(), ""));
                        let reply = match cmd.to_ascii_uppercase().as_str() {
                            "USER" => "331 pw".to_string(),
                            "PASS" if arg == "secret" => "230 ok".into(),
                            "PASS" => "530 bad".into(),
                            "TYPE" => "200 ok".into(),
                            "PASV" => {
                                let d = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
                                let p = d.local_addr().unwrap().port();
                                data = Some(d);
                                format!("227 Entering Passive Mode (127,0,0,1,{},{})", p / 256, p % 256)
                            }
                            "SIZE" => match std::fs::metadata(root.join(arg)) {
                                Ok(m) => format!("213 {}", m.len()),
                                Err(_) => "550 no".into(),
                            },
                            "LIST" | "RETR" | "STOR" => {
                                let _ = w.write_all(b"150 go\r\n");
                                let (mut ds, _) = data.take().unwrap().accept().unwrap();
                                match cmd {
                                    "LIST" => {
                                        for e in std::fs::read_dir(&root).unwrap().flatten() {
                                            let m = e.metadata().unwrap();
                                            let _ = ds.write_all(format!("{}rw-r--r-- 1 u g {} Nov 12 10:00 {}\r\n", if m.is_dir() { "d" } else { "-" }, m.len(), e.file_name().to_string_lossy()).as_bytes());
                                        }
                                    }
                                    "RETR" => {
                                        let _ = ds.write_all(&std::fs::read(root.join(arg)).unwrap());
                                    }
                                    _ => {
                                        let mut b = Vec::new();
                                        let _ = ds.read_to_end(&mut b);
                                        std::fs::write(root.join(arg), b).unwrap();
                                    }
                                }
                                drop(ds);
                                "226 done".into()
                            }
                            "QUIT" => {
                                let _ = w.write_all(b"221 bye\r\n");
                                break;
                            }
                            _ => "502 no".into(),
                        };
                        let _ = w.write_all(format!("{reply}\r\n").as_bytes());
                    }
                });
            }
        });
        port
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn ftp_list_get_put() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("srv");
        std::fs::create_dir_all(root.join("old")).unwrap();
        std::fs::write(root.join("fw.hex"), b":00000001FF\n").unwrap();
        let port = fake_ftp(root.clone());
        let ep = Endpoint::Ftp { host: "127.0.0.1".into(), port: Some(port), user: Some("me".into()), password: Some("secret".into()), tls: FtpTls::None };
        let c = reqwest::Client::new();
        let l = list(&c, &ep, "").await.unwrap();
        assert_eq!(l.iter().map(|e| (e.name.as_str(), e.is_dir)).collect::<Vec<_>>(), vec![("old", true), ("fw.hex", false)]);
        let dest = d.path().join("got.hex");
        let seen = std::sync::Mutex::new(None);
        get(&c, &ep, "fw.hex", &dest, &CancellationToken::new(), &|done, total| *seen.lock().unwrap() = Some((done, total))).await.unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), b":00000001FF\n");
        assert_eq!(*seen.lock().unwrap(), Some((12, Some(12))));
        put(&c, &ep, &dest, "up.hex", &CancellationToken::new(), &|_, _| {}).await.unwrap();
        assert_eq!(std::fs::read(root.join("up.hex")).unwrap(), b":00000001FF\n");
        let bad = Endpoint::Ftp { host: "127.0.0.1".into(), port: Some(port), user: Some("me".into()), password: Some("nope".into()), tls: FtpTls::None };
        assert!(list(&c, &bad, "").await.unwrap_err().to_string().contains("FTP"));
    }
}
