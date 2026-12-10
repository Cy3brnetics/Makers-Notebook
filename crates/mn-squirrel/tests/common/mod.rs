//! A fake Docker Engine for acceptance tests: a tiny HTTP/1.1 server on a
//! unix socket in a temp dir. Each test gives a handler that maps a request
//! to a scripted reply (JSON, chunked stream, raw bytes, a hijacked echo
//! stream, or a hang). Every request is recorded for assertions.
#![allow(dead_code)]

pub mod fixtures;

use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{UnixListener, UnixStream};

#[derive(Debug, Clone)]
pub struct Req {
    pub method: String,
    /// Path and query exactly as sent.
    pub target: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Req {
    /// The path without the query and without a `/v1.NN` prefix.
    pub fn route(&self) -> String {
        let path = self.target.split('?').next().unwrap_or("");
        let rest = path.strip_prefix("/v").and_then(|r| {
            let end = r.find('/')?;
            let ver = &r[..end];
            ver.split('.').all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit())).then(|| &r[end..])
        });
        rest.unwrap_or(path).to_string()
    }

    /// The `/v1.NN` prefix, if any.
    pub fn version(&self) -> Option<String> {
        let path = self.target.split('?').next().unwrap_or("");
        let r = path.strip_prefix("/v")?;
        let end = r.find('/')?;
        Some(r[..end].to_string())
    }

    pub fn query(&self, key: &str) -> Option<String> {
        let q = self.target.split_once('?')?.1;
        q.split('&').find_map(|kv| {
            let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
            (k == key).then(|| percent_decode(v))
        })
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }

    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }
}

pub fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(if b[i] == b'+' { b' ' } else { b[i] });
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub enum Reply {
    Json(u16, Value),
    Bytes(u16, &'static str, Vec<u8>),
    /// Chunked transfer: each element is one chunk, written with a short pause.
    Chunked(u16, &'static str, Vec<Vec<u8>>),
    /// Exact bytes of the whole response.
    Raw(Vec<u8>),
    /// `101 UPGRADED`, then echo everything upper-cased until EOF.
    Hijack,
    /// Read the request and never answer.
    Hang,
    /// Status with headers only (HEAD replies), e.g. a path-stat header.
    Head(u16, Vec<(String, String)>),
}

pub fn json_ok(v: Value) -> Reply {
    Reply::Json(200, v)
}

pub fn not_found(msg: &str) -> Reply {
    Reply::Json(404, json!({ "message": msg }))
}

pub type Handler = Arc<dyn Fn(&Req) -> Reply + Send + Sync>;

pub struct FakeEngine {
    pub socket: PathBuf,
    pub log: Arc<Mutex<Vec<Req>>>,
    _dir: tempfile::TempDir,
}

impl FakeEngine {
    pub async fn start(handler: impl Fn(&Req) -> Reply + Send + Sync + 'static) -> FakeEngine {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("docker.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let log = Arc::new(Mutex::new(Vec::new()));
        let handler: Handler = Arc::new(handler);
        let l2 = log.clone();
        tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else { break };
                let h = handler.clone();
                let log = l2.clone();
                tokio::spawn(async move {
                    let _ = serve(stream, h, log).await;
                });
            }
        });
        FakeEngine { socket, log, _dir: dir }
    }

    pub fn requests(&self) -> Vec<Req> {
        self.log.lock().unwrap().clone()
    }

    /// Requests to `route` (method, route) in order.
    pub fn calls(&self, method: &str, route: &str) -> Vec<Req> {
        self.requests().into_iter().filter(|r| r.method == method && r.route() == route).collect()
    }
}

async fn read_request(stream: &mut UnixStream) -> std::io::Result<Option<(Req, Vec<u8>)>> {
    let mut buf = Vec::new();
    let mut tmp = [0u8; 4096];
    let head_end = loop {
        if let Some(p) = find(&buf, b"\r\n\r\n") {
            break p;
        }
        let n = stream.read(&mut tmp).await?;
        if n == 0 {
            return Ok(None);
        }
        buf.extend_from_slice(&tmp[..n]);
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).into_owned();
    let mut rest = buf[head_end + 4..].to_vec();
    let mut lines = head.split("\r\n");
    let first = lines.next().unwrap_or("");
    let mut parts = first.split(' ');
    let method = parts.next().unwrap_or("").to_string();
    let target = parts.next().unwrap_or("").to_string();
    let headers: Vec<(String, String)> = lines.filter_map(|l| l.split_once(':').map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))).collect();
    let get = |n: &str| headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(n)).map(|(_, v)| v.clone());
    let mut body = Vec::new();
    if let Some(len) = get("content-length").and_then(|v| v.parse::<usize>().ok()) {
        while rest.len() < len {
            let n = stream.read(&mut tmp).await?;
            if n == 0 {
                break;
            }
            rest.extend_from_slice(&tmp[..n]);
        }
        body = rest[..len.min(rest.len())].to_vec();
        rest = rest[len.min(rest.len())..].to_vec();
    } else if get("transfer-encoding").is_some_and(|v| v.eq_ignore_ascii_case("chunked")) {
        // Decode the chunked request body.
        loop {
            let line_end = loop {
                if let Some(p) = find(&rest, b"\r\n") {
                    break p;
                }
                let n = stream.read(&mut tmp).await?;
                if n == 0 {
                    return Ok(Some((Req { method, target, headers, body }, Vec::new())));
                }
                rest.extend_from_slice(&tmp[..n]);
            };
            let size_line = String::from_utf8_lossy(&rest[..line_end]).into_owned();
            let size = usize::from_str_radix(size_line.split(';').next().unwrap_or("0").trim(), 16).unwrap_or(0);
            rest.drain(..line_end + 2);
            while rest.len() < size + 2 {
                let n = stream.read(&mut tmp).await?;
                if n == 0 {
                    break;
                }
                rest.extend_from_slice(&tmp[..n]);
            }
            if size == 0 {
                rest.drain(..2.min(rest.len()));
                break;
            }
            body.extend_from_slice(&rest[..size]);
            rest.drain(..size + 2);
        }
    }
    Ok(Some((Req { method, target, headers, body }, rest)))
}

fn find(h: &[u8], n: &[u8]) -> Option<usize> {
    h.windows(n.len()).position(|w| w == n)
}

async fn serve(mut stream: UnixStream, h: Handler, log: Arc<Mutex<Vec<Req>>>) -> std::io::Result<()> {
    let Some((req, leftover)) = read_request(&mut stream).await? else { return Ok(()) };
    log.lock().unwrap().push(req.clone());
    let reply = h(&req);
    match reply {
        Reply::Json(status, v) => {
            let body = serde_json::to_vec(&v).unwrap();
            let head = format!("HTTP/1.1 {status} {}\r\nContent-Type: application/json\r\nApi-Version: 1.47\r\nContent-Length: {}\r\n\r\n", reason(status), body.len());
            stream.write_all(head.as_bytes()).await?;
            stream.write_all(&body).await?;
        }
        Reply::Bytes(status, ct, body) => {
            let head = format!("HTTP/1.1 {status} {}\r\nContent-Type: {ct}\r\nContent-Length: {}\r\n\r\n", reason(status), body.len());
            stream.write_all(head.as_bytes()).await?;
            stream.write_all(&body).await?;
        }
        Reply::Chunked(status, ct, chunks) => {
            let head = format!("HTTP/1.1 {status} {}\r\nContent-Type: {ct}\r\nTransfer-Encoding: chunked\r\n\r\n", reason(status));
            stream.write_all(head.as_bytes()).await?;
            for c in chunks {
                if c.is_empty() {
                    continue;
                }
                stream.write_all(format!("{:x}\r\n", c.len()).as_bytes()).await?;
                stream.write_all(&c).await?;
                stream.write_all(b"\r\n").await?;
                stream.flush().await?;
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            stream.write_all(b"0\r\n\r\n").await?;
        }
        Reply::Raw(bytes) => {
            stream.write_all(&bytes).await?;
        }
        Reply::Head(status, headers) => {
            let mut head = format!("HTTP/1.1 {status} {}\r\n", reason(status));
            for (k, v) in headers {
                head.push_str(&format!("{k}: {v}\r\n"));
            }
            head.push_str("Content-Length: 0\r\n\r\n");
            stream.write_all(head.as_bytes()).await?;
        }
        Reply::Hijack => {
            stream.write_all(b"HTTP/1.1 101 UPGRADED\r\nContent-Type: application/vnd.docker.raw-stream\r\nConnection: Upgrade\r\nUpgrade: tcp\r\n\r\n").await?;
            if !leftover.is_empty() {
                stream.write_all(&leftover.to_ascii_uppercase()).await?;
            }
            let mut tmp = [0u8; 1024];
            loop {
                let n = stream.read(&mut tmp).await?;
                if n == 0 {
                    break;
                }
                let up = tmp[..n].to_ascii_uppercase();
                if up.windows(4).any(|w| w == b"EXIT") {
                    stream.write_all(b"bye\r\n").await?;
                    break;
                }
                stream.write_all(&up).await?;
            }
        }
        Reply::Hang => {
            tokio::time::sleep(Duration::from_secs(600)).await;
        }
    }
    let _ = stream.shutdown().await;
    Ok(())
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        201 => "Created",
        204 => "No Content",
        304 => "Not Modified",
        400 => "Bad Request",
        404 => "Not Found",
        409 => "Conflict",
        500 => "Internal Server Error",
        _ => "Status",
    }
}

pub fn version_json(api: &str, min: &str) -> Value {
    json!({
        "Platform": { "Name": "Docker Engine - Community" },
        "Version": "29.10.0",
        "ApiVersion": api,
        "MinAPIVersion": min,
        "Os": "linux",
        "Arch": "amd64",
        "KernelVersion": "7.3.4",
        "Components": [{ "Name": "Engine", "Version": "29.10.0" }]
    })
}

pub fn podman_version_json() -> Value {
    json!({
        "Platform": { "Name": "linux/amd64/fedora-40" },
        "Version": "5.2.0",
        "ApiVersion": "1.41",
        "MinAPIVersion": "1.24",
        "Os": "linux",
        "Arch": "amd64",
        "Components": [{ "Name": "Podman Engine", "Version": "5.2.0" }]
    })
}

/// One frame of Docker's multiplexed stdout/stderr stream.
pub fn mux_frame(stream: u8, payload: &[u8]) -> Vec<u8> {
    let mut f = vec![stream, 0, 0, 0];
    f.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    f.extend_from_slice(payload);
    f
}

/// Collects events emitted by the hub.
#[derive(Clone, Default)]
pub struct Sink(pub Arc<Mutex<Vec<(String, Value)>>>);

impl Sink {
    pub fn events(&self, name: &str) -> Vec<Value> {
        self.0.lock().unwrap().iter().filter(|(n, _)| n == name).map(|(_, v)| v.clone()).collect()
    }

    pub async fn wait_for(&self, name: &str, pred: impl Fn(&Value) -> bool, secs: u64) -> Option<Value> {
        let end = std::time::Instant::now() + Duration::from_secs(secs);
        while std::time::Instant::now() < end {
            if let Some(v) = self.events(name).into_iter().find(|v| pred(v)) {
                return Some(v);
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        None
    }
}
