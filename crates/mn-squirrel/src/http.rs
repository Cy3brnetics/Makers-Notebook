//! A small hand-written HTTP/1.1 client for the Docker Engine API over any
//! byte stream (unix socket, named pipe, SSH channel). One request per
//! connection (`Connection: close`), Content-Length and chunked bodies in
//! both directions, `101` upgrades for exec, size caps on headers and
//! buffered bodies, and a timeout on everything except streamed bodies.

use crate::error::{Result, SquirrelError};
use serde::de::DeserializeOwned;
use serde::Serialize;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};

pub trait Io: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Io for T {}
pub type BoxIo = Box<dyn Io>;

pub const MAX_HEADER: usize = 64 * 1024;
const MAX_LINE: usize = 4096;
const ERROR_BODY_CAP: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    Get,
    Post,
    Put,
    Delete,
    Head,
}

impl Method {
    pub fn as_str(&self) -> &'static str {
        match self {
            Method::Get => "GET",
            Method::Post => "POST",
            Method::Put => "PUT",
            Method::Delete => "DELETE",
            Method::Head => "HEAD",
        }
    }
}

pub enum ReqBody {
    Empty,
    Bytes { content_type: String, data: Vec<u8> },
    /// Sent with chunked transfer encoding; not covered by the timeout.
    Stream { content_type: String, reader: Box<dyn AsyncRead + Send + Unpin> },
}

pub struct Request {
    pub method: Method,
    target: String,
    headers: Vec<(String, String)>,
    body: ReqBody,
    upgrade: bool,
}

impl Request {
    pub fn new(method: Method, target: impl Into<String>) -> Self {
        Request { method, target: target.into(), headers: Vec::new(), body: ReqBody::Empty, upgrade: false }
    }

    pub fn json(mut self, v: &impl Serialize) -> Self {
        self.body = ReqBody::Bytes { content_type: "application/json".into(), data: serde_json::to_vec(v).unwrap_or_default() };
        self
    }

    pub fn body(mut self, b: ReqBody) -> Self {
        self.body = b;
        self
    }

    pub fn header(mut self, k: &str, v: &str) -> Self {
        self.headers.push((k.to_string(), v.to_string()));
        self
    }

    /// Ask for `Connection: Upgrade` / `Upgrade: tcp` (exec and attach).
    pub fn upgrade(mut self) -> Self {
        self.upgrade = true;
        self
    }

    pub fn target(&self) -> &str {
        &self.target
    }

    /// Prefix the target (the engine adds `/v1.NN`).
    pub fn prefixed(mut self, prefix: &str) -> Self {
        self.target = format!("{prefix}{}", self.target);
        self
    }

    pub fn is_stream_body(&self) -> bool {
        matches!(self.body, ReqBody::Stream { .. })
    }
}

/// `k=v&…` with every value percent-encoded (RFC 3986 unreserved kept).
pub fn query(pairs: &[(&str, &str)]) -> String {
    pairs.iter().map(|(k, v)| format!("{}={}", enc(k), enc(v))).collect::<Vec<_>>().join("&")
}

pub fn enc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn timeout_err(what: &str, t: Duration) -> SquirrelError {
    SquirrelError::Timeout(format!("{what} after {} ms", t.as_millis()))
}

/// Send `req` and read the response head. The timeout covers connecting
/// work done here (writing a buffered body and reading the head); a
/// streamed request body is written without a deadline.
pub async fn send(mut io: BoxIo, req: Request, timeout: Duration) -> Result<Response> {
    let head_request = req.method == Method::Head;
    let streamed = req.is_stream_body();
    if streamed {
        write_request(&mut io, req).await?;
    } else {
        tokio::time::timeout(timeout, write_request(&mut io, req)).await.map_err(|_| timeout_err("sending the request", timeout))??;
    }
    tokio::time::timeout(timeout, read_head(io, head_request)).await.map_err(|_| timeout_err("waiting for the engine", timeout))?
}

async fn write_request(io: &mut BoxIo, req: Request) -> Result<()> {
    let mut head = format!("{} {} HTTP/1.1\r\nHost: docker\r\nUser-Agent: mn-squirrel/{}\r\n", req.method.as_str(), req.target, env!("CARGO_PKG_VERSION"));
    if req.upgrade {
        head.push_str("Connection: Upgrade\r\nUpgrade: tcp\r\n");
    } else {
        head.push_str("Connection: close\r\n");
    }
    for (k, v) in &req.headers {
        if k.contains(['\r', '\n', ':']) || v.contains(['\r', '\n']) {
            return Err(SquirrelError::invalid("bad header"));
        }
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    match req.body {
        ReqBody::Empty => {
            if matches!(req.method, Method::Post | Method::Put) {
                head.push_str("Content-Length: 0\r\n");
            }
            head.push_str("\r\n");
            io.write_all(head.as_bytes()).await?;
        }
        ReqBody::Bytes { content_type, data } => {
            head.push_str(&format!("Content-Type: {content_type}\r\nContent-Length: {}\r\n\r\n", data.len()));
            io.write_all(head.as_bytes()).await?;
            io.write_all(&data).await?;
        }
        ReqBody::Stream { content_type, mut reader } => {
            head.push_str(&format!("Content-Type: {content_type}\r\nTransfer-Encoding: chunked\r\n\r\n"));
            io.write_all(head.as_bytes()).await?;
            let mut buf = vec![0u8; 64 * 1024];
            loop {
                let n = reader.read(&mut buf).await?;
                if n == 0 {
                    break;
                }
                io.write_all(format!("{n:x}\r\n").as_bytes()).await?;
                io.write_all(&buf[..n]).await?;
                io.write_all(b"\r\n").await?;
            }
            io.write_all(b"0\r\n\r\n").await?;
        }
    }
    io.flush().await?;
    Ok(())
}

fn find(h: &[u8], n: &[u8]) -> Option<usize> {
    h.windows(n.len()).position(|w| w == n)
}

async fn read_head(mut io: BoxIo, head_request: bool) -> Result<Response> {
    let mut buf: Vec<u8> = Vec::with_capacity(4096);
    loop {
        let end = loop {
            if let Some(p) = find(&buf, b"\r\n\r\n") {
                break p;
            }
            if buf.len() > MAX_HEADER {
                return Err(SquirrelError::TooLarge { what: "response headers".into(), limit: MAX_HEADER });
            }
            let mut tmp = vec![0u8; 8192];
            let n = io.read(&mut tmp).await?;
            if n == 0 {
                return Err(SquirrelError::Protocol("the engine closed the connection without answering".into()));
            }
            buf.extend_from_slice(&tmp[..n]);
        };
        if end > MAX_HEADER {
            return Err(SquirrelError::TooLarge { what: "response headers".into(), limit: MAX_HEADER });
        }
        let head = String::from_utf8_lossy(&buf[..end]).into_owned();
        let rest = buf[end + 4..].to_vec();
        let mut lines = head.split("\r\n");
        let status_line = lines.next().unwrap_or("");
        let mut parts = status_line.splitn(3, ' ');
        let proto = parts.next().unwrap_or("");
        if !proto.starts_with("HTTP/1.") {
            return Err(SquirrelError::Protocol(format!("not an HTTP response: {:?}", status_line.chars().take(40).collect::<String>())));
        }
        let status: u16 = parts.next().and_then(|s| s.parse().ok()).ok_or_else(|| SquirrelError::Protocol("bad status line".into()))?;
        let reason = parts.next().unwrap_or("").to_string();
        if (100..200).contains(&status) && status != 101 {
            buf = rest;
            continue;
        }
        let headers: Vec<(String, String)> = lines.filter_map(|l| l.split_once(':').map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))).collect();
        let get = |n: &str| headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(n)).map(|(_, v)| v.as_str());
        let mode = if status == 101 {
            Mode::Raw
        } else if head_request || status == 204 || status == 304 {
            Mode::Length(0)
        } else if get("transfer-encoding").is_some_and(|v| v.to_ascii_lowercase().contains("chunked")) {
            Mode::Chunked(Chunk::Size)
        } else if let Some(len) = get("content-length") {
            Mode::Length(len.parse().map_err(|_| SquirrelError::Protocol("bad Content-Length".into()))?)
        } else {
            Mode::Eof
        };
        return Ok(Response { status, reason, headers, body: BodyReader { io, buf: rest, pos: 0, mode } });
    }
}

#[derive(Debug)]
enum Chunk {
    Size,
    Data(u64),
    Crlf,
    Trailers,
    Done,
}

#[derive(Debug)]
enum Mode {
    Length(u64),
    Chunked(Chunk),
    Eof,
    Raw,
}

struct BodyReader {
    io: BoxIo,
    buf: Vec<u8>,
    pos: usize,
    mode: Mode,
}

impl BodyReader {
    fn avail(&self) -> usize {
        self.buf.len() - self.pos
    }

    async fn fill(&mut self) -> std::io::Result<usize> {
        if self.pos > 0 {
            self.buf.drain(..self.pos);
            self.pos = 0;
        }
        let old = self.buf.len();
        self.buf.resize(old + 32 * 1024, 0);
        let n = self.io.read(&mut self.buf[old..]).await;
        let n = match n {
            Ok(n) => n,
            Err(e) => {
                self.buf.truncate(old);
                return Err(e);
            }
        };
        self.buf.truncate(old + n);
        Ok(n)
    }

    fn take(&mut self, n: usize) -> Vec<u8> {
        let out = self.buf[self.pos..self.pos + n].to_vec();
        self.pos += n;
        out
    }

    async fn line(&mut self) -> Result<String> {
        loop {
            if let Some(p) = find(&self.buf[self.pos..], b"\r\n") {
                let l = String::from_utf8_lossy(&self.buf[self.pos..self.pos + p]).into_owned();
                self.pos += p + 2;
                return Ok(l);
            }
            if self.avail() > MAX_LINE {
                return Err(SquirrelError::Protocol("chunk header line too long".into()));
            }
            if self.fill().await? == 0 {
                return Err(SquirrelError::Protocol("connection closed inside a chunked body".into()));
            }
        }
    }

    async fn next(&mut self) -> Result<Option<Vec<u8>>> {
        loop {
            match &mut self.mode {
                Mode::Length(0) => return Ok(None),
                Mode::Length(rem) => {
                    let rem_now = *rem;
                    if self.avail() == 0 && self.fill().await? == 0 {
                        return Err(SquirrelError::Protocol("connection closed before the body ended".into()));
                    }
                    let n = (self.avail() as u64).min(rem_now) as usize;
                    self.mode = Mode::Length(rem_now - n as u64);
                    return Ok(Some(self.take(n)));
                }
                Mode::Eof | Mode::Raw => {
                    if self.avail() == 0 && self.fill().await? == 0 {
                        return Ok(None);
                    }
                    let n = self.avail();
                    return Ok(Some(self.take(n)));
                }
                Mode::Chunked(Chunk::Done) => return Ok(None),
                Mode::Chunked(Chunk::Size) => {
                    let l = self.line().await?;
                    let size = u64::from_str_radix(l.split(';').next().unwrap_or("").trim(), 16).map_err(|_| SquirrelError::Protocol(format!("bad chunk size {l:?}")))?;
                    self.mode = Mode::Chunked(if size == 0 { Chunk::Trailers } else { Chunk::Data(size) });
                }
                Mode::Chunked(Chunk::Data(rem)) => {
                    let rem_now = *rem;
                    if self.avail() == 0 && self.fill().await? == 0 {
                        return Err(SquirrelError::Protocol("connection closed inside a chunk".into()));
                    }
                    let n = (self.avail() as u64).min(rem_now) as usize;
                    let left = rem_now - n as u64;
                    self.mode = Mode::Chunked(if left == 0 { Chunk::Crlf } else { Chunk::Data(left) });
                    return Ok(Some(self.take(n)));
                }
                Mode::Chunked(Chunk::Crlf) => {
                    let l = self.line().await?;
                    if !l.is_empty() {
                        return Err(SquirrelError::Protocol("missing CRLF after chunk".into()));
                    }
                    self.mode = Mode::Chunked(Chunk::Size);
                }
                Mode::Chunked(Chunk::Trailers) => {
                    let l = self.line().await?;
                    if l.is_empty() {
                        self.mode = Mode::Chunked(Chunk::Done);
                    }
                }
            }
        }
    }
}

impl std::fmt::Debug for Response {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Response").field("status", &self.status).field("headers", &self.headers).finish()
    }
}

pub struct Response {
    pub status: u16,
    pub reason: String,
    headers: Vec<(String, String)>,
    body: BodyReader,
}

impl Response {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }

    pub fn headers(&self) -> &[(String, String)] {
        &self.headers
    }

    /// The next piece of the decoded body, as it arrives; `None` at the end.
    pub async fn chunk(&mut self) -> Result<Option<Vec<u8>>> {
        self.body.next().await
    }

    pub async fn bytes(mut self, cap: usize) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        while let Some(c) = self.chunk().await? {
            if out.len() + c.len() > cap {
                return Err(SquirrelError::TooLarge { what: "response body".into(), limit: cap });
            }
            out.extend_from_slice(&c);
        }
        Ok(out)
    }

    pub async fn json<T: DeserializeOwned>(self, cap: usize) -> Result<T> {
        let b = self.bytes(cap).await?;
        Ok(serde_json::from_slice(&b)?)
    }

    /// Turn a status of 400 or more into [`SquirrelError::Engine`] with the
    /// engine's `message`.
    pub async fn error_for_status(self) -> Result<Self> {
        if self.status < 400 {
            return Ok(self);
        }
        let status = self.status;
        let reason = self.reason.clone();
        let body = self.bytes(ERROR_BODY_CAP).await.unwrap_or_default();
        let message = serde_json::from_slice::<serde_json::Value>(&body)
            .ok()
            .and_then(|v| v.get("message").and_then(|m| m.as_str()).map(str::to_string))
            .unwrap_or_else(|| {
                let t = String::from_utf8_lossy(&body).trim().to_string();
                if t.is_empty() {
                    reason
                } else {
                    t.chars().take(500).collect()
                }
            });
        Err(SquirrelError::Engine { status, message })
    }

    /// The raw stream after `101 Switching Protocols` (or a `200` raw
    /// stream from older engines), with any bytes already read in front.
    pub fn upgraded(self) -> Result<Upgraded> {
        if self.status != 101 && self.status != 200 {
            return Err(SquirrelError::Protocol(format!("expected an upgraded stream, got status {}", self.status)));
        }
        let BodyReader { io, buf, pos, .. } = self.body;
        Ok(Upgraded { io, pending: buf[pos..].to_vec(), pos: 0 })
    }
}

pub struct Upgraded {
    io: BoxIo,
    pending: Vec<u8>,
    pos: usize,
}

impl AsyncRead for Upgraded {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, out: &mut ReadBuf<'_>) -> Poll<std::io::Result<()>> {
        let me = &mut *self;
        if me.pos < me.pending.len() {
            let n = (me.pending.len() - me.pos).min(out.remaining());
            out.put_slice(&me.pending[me.pos..me.pos + n]);
            me.pos += n;
            return Poll::Ready(Ok(()));
        }
        Pin::new(&mut me.io).poll_read(cx, out)
    }
}

impl AsyncWrite for Upgraded {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.io).poll_write(cx, buf)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.io).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.io).poll_shutdown(cx)
    }
}
