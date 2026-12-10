//! HTTP transports for the MCP client.
//!
//! - **Streamable HTTP** (MCP 2025-03-26 and later): every message is a POST
//!   to one endpoint with `Accept: application/json, text/event-stream`. A
//!   request's reply comes back as JSON or as an SSE stream that may carry
//!   server requests first. The `Mcp-Session-Id` from `initialize` and the
//!   negotiated `MCP-Protocol-Version` go on every later message; the session
//!   is ended with a DELETE. The optional GET stream for unprompted server
//!   messages is not opened: server requests are answered when they arrive
//!   on a POST's stream.
//! - **HTTP+SSE** (MCP 2024-11-05): a GET opens an event stream whose first
//!   `endpoint` event names the URL to POST to; replies arrive on the stream.
//!
//! Redirects are not followed, so the bearer token never leaves the
//! configured origin.

use crate::client::Pending;
use serde_json::Value;
use std::io::{BufRead, BufReader, Read};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Which HTTP transport to use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HttpTransport {
    /// Streamable HTTP, falling back to HTTP+SSE when the POST is rejected.
    #[default]
    Auto,
    Streamable,
    Sse,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct HttpOptions {
    /// Extra headers (non-secret; tokens go in `bearer`).
    pub headers: Vec<(String, String)>,
    /// Sent as `Authorization: Bearer …`.
    pub bearer: Option<String>,
    pub transport: HttpTransport,
}

pub(crate) type Sink = Arc<dyn Fn(Value) + Send + Sync>;

#[derive(Default)]
struct State {
    session: Option<String>,
    protocol: Option<String>,
    /// HTTP+SSE: where messages are POSTed (from the `endpoint` event).
    legacy: Option<String>,
}

pub(crate) struct HttpLink {
    url: String,
    agent: ureq::Agent,
    opts: HttpOptions,
    sink: Sink,
    alive: Arc<AtomicBool>,
    pending: Pending,
    state: Mutex<State>,
}

/// `http://` is only accepted for this machine; anything remote needs TLS.
pub fn check_url(url: &str) -> Result<(), String> {
    let lower = url.to_ascii_lowercase();
    if lower.starts_with("https://") {
        return Ok(());
    }
    let Some(rest) = lower.strip_prefix("http://") else { return Err(format!("\"{url}\" is not an http(s) URL")) };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = if host.starts_with('[') { host.split(']').next().unwrap_or("").trim_start_matches('[') } else { host.split(':').next().unwrap_or("") };
    if matches!(host, "localhost" | "127.0.0.1" | "::1") {
        Ok(())
    } else {
        Err(format!("\"{url}\": plain http is only allowed for localhost; use https"))
    }
}

/// `scheme://host[:port]` of a URL.
fn origin(url: &str) -> &str {
    let start = url.find("://").map_or(0, |i| i + 3);
    let end = url[start..].find(['/', '?', '#']).map_or(url.len(), |j| start + j);
    &url[..end]
}

/// Resolve the `endpoint` event's URI against the SSE URL (same origin only).
fn resolve(base: &str, rel: &str) -> Result<String, String> {
    let abs = if rel.contains("://") {
        rel.to_string()
    } else if rel.starts_with('/') {
        format!("{}{rel}", origin(base))
    } else {
        let path_end = base.find(['?', '#']).unwrap_or(base.len());
        let dir = &base[..path_end];
        let dir = &dir[..dir.rfind('/').filter(|i| *i >= origin(base).len()).map_or(dir.len(), |i| i + 1)];
        if dir.ends_with('/') {
            format!("{dir}{rel}")
        } else {
            format!("{dir}/{rel}")
        }
    };
    if !origin(&abs).eq_ignore_ascii_case(origin(base)) {
        return Err(format!("the server asked to send messages to another site ({abs})"));
    }
    Ok(abs)
}

/// Read server-sent events, calling `f(event, data)` for each until it returns false.
pub(crate) fn read_sse(r: impl Read, mut f: impl FnMut(&str, &str) -> bool) {
    let mut event = String::new();
    let mut data = String::new();
    for line in BufReader::new(r).lines() {
        let Ok(line) = line else { break };
        let line = line.strip_suffix('\r').unwrap_or(&line);
        if line.is_empty() {
            if !data.is_empty() && !f(if event.is_empty() { "message" } else { &event }, data.trim_end_matches('\n')) {
                return;
            }
            event.clear();
            data.clear();
            continue;
        }
        let (field, value) = line.split_once(':').map_or((line, ""), |(f, v)| (f, v.strip_prefix(' ').unwrap_or(v)));
        match field {
            "event" => event = value.to_string(),
            "data" => {
                data.push_str(value);
                data.push('\n');
            }
            _ => {} // id, retry, comments
        }
    }
}

fn status_error(code: u16, body: &str) -> String {
    let body: String = body.chars().take(200).collect();
    match code {
        401 | 403 => format!("HTTP {code}: the server refused the credentials (set or check its token)"),
        _ if body.trim().is_empty() => format!("HTTP {code}"),
        _ => format!("HTTP {code}: {}", body.trim()),
    }
}

impl HttpLink {
    pub(crate) fn new(url: &str, opts: HttpOptions, sink: Sink, alive: Arc<AtomicBool>, pending: Pending) -> HttpLink {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .max_redirects(0)
            .timeout_connect(Some(Duration::from_secs(15)))
            .user_agent(concat!("makers-notebook/", env!("CARGO_PKG_VERSION")))
            .build()
            .into();
        HttpLink { url: url.to_string(), agent, opts, sink, alive, pending, state: Mutex::default() }
    }

    pub(crate) fn kind(&self) -> &'static str {
        if self.state.lock().unwrap().legacy.is_some() {
            "sse"
        } else {
            "http"
        }
    }

    pub(crate) fn set_protocol(&self, v: &str) {
        self.state.lock().unwrap().protocol = Some(v.to_string());
    }

    fn post(&self, url: &str, msg: &Value, timeout: Duration) -> Result<ureq::http::Response<ureq::Body>, String> {
        let mut req = self.agent.post(url).header("Content-Type", "application/json").header("Accept", "application/json, text/event-stream");
        for (k, v) in &self.opts.headers {
            req = req.header(k.as_str(), v.as_str());
        }
        if let Some(t) = &self.opts.bearer {
            req = req.header("Authorization", format!("Bearer {t}"));
        }
        {
            let st = self.state.lock().unwrap();
            if st.legacy.is_none() {
                if let Some(s) = &st.session {
                    req = req.header("Mcp-Session-Id", s.as_str());
                }
                if let Some(p) = &st.protocol {
                    req = req.header("MCP-Protocol-Version", p.as_str());
                }
            }
        }
        req.config().timeout_global(Some(timeout)).build().send(msg.to_string()).map_err(|e| e.to_string())
    }

    /// Send `initialize` (id already registered by nobody: we register here).
    pub(crate) fn initialize(&self, (id, msg): (u64, Value), timeout: Duration) -> Result<Value, String> {
        let (tx, rx) = channel();
        self.pending.lock().unwrap().insert(id, tx);
        let result = self.initialize_inner(id, &msg, timeout).and_then(|()| rx.recv_timeout(timeout).map_err(|_| "initialize: no reply (timeout)".to_string()));
        self.pending.lock().unwrap().remove(&id);
        let reply = result?;
        if let Some(e) = reply.get("error") {
            return Err(format!("initialize: {}", e.get("message").and_then(Value::as_str).unwrap_or("error")));
        }
        Ok(reply.get("result").cloned().unwrap_or(Value::Null))
    }

    fn initialize_inner(&self, id: u64, msg: &Value, timeout: Duration) -> Result<(), String> {
        if self.opts.transport == HttpTransport::Sse {
            return self.open_legacy(timeout).and_then(|url| self.post_legacy(&url, msg, timeout));
        }
        let resp = self.post(&self.url, msg, timeout)?;
        let code = resp.status().as_u16();
        if (400..500).contains(&code) && !matches!(code, 401 | 403) && self.opts.transport == HttpTransport::Auto {
            // An older server: try the HTTP+SSE transport on the same URL.
            return self.open_legacy(timeout).and_then(|url| self.post_legacy(&url, msg, timeout));
        }
        if let Some(s) = resp.headers().get("mcp-session-id").and_then(|v| v.to_str().ok()) {
            self.state.lock().unwrap().session = Some(s.to_string());
        }
        self.read_reply(resp, id)
    }

    /// POST a request on Streamable HTTP and feed its reply (and anything
    /// the server sends before it) to the sink.
    pub(crate) fn request(&self, msg: &Value, id: u64, timeout: Duration) -> Result<(), String> {
        let legacy = self.state.lock().unwrap().legacy.clone();
        if let Some(url) = legacy {
            return self.post_legacy(&url, msg, timeout);
        }
        let resp = self.post(&self.url, msg, timeout)?;
        self.read_reply(resp, id)
    }

    fn read_reply(&self, resp: ureq::http::Response<ureq::Body>, id: u64) -> Result<(), String> {
        let code = resp.status().as_u16();
        let had_session = self.state.lock().unwrap().session.is_some();
        let ctype = resp.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("").to_ascii_lowercase();
        let mut body = resp.into_body();
        if code == 404 && had_session {
            self.alive.store(false, Ordering::SeqCst);
            return Err("the server ended the session (HTTP 404); reconnect".into());
        }
        if !(200..300).contains(&code) {
            return Err(status_error(code, &body.read_to_string().unwrap_or_default()));
        }
        if ctype.starts_with("text/event-stream") {
            let sink = self.sink.clone();
            read_sse(body.into_reader(), |_, data| {
                if let Ok(v) = serde_json::from_str::<Value>(data) {
                    sink(v);
                }
                // Stop once our reply has been delivered.
                self.pending.lock().unwrap().contains_key(&id)
            });
            Ok(())
        } else if code == 202 {
            Err("the server accepted the request but sent no reply".into())
        } else {
            let text = body.read_to_string().map_err(|e| e.to_string())?;
            let v: Value = serde_json::from_str(&text).map_err(|e| format!("bad JSON from the server: {e}"))?;
            (self.sink)(v);
            Ok(())
        }
    }

    /// A notification or a reply to the server: expect 202 Accepted.
    pub(crate) fn send(&self, msg: &Value) -> Result<(), String> {
        let legacy = self.state.lock().unwrap().legacy.clone();
        if let Some(url) = legacy {
            return self.post_legacy(&url, msg, Duration::from_secs(30));
        }
        let resp = self.post(&self.url, msg, Duration::from_secs(30))?;
        let code = resp.status().as_u16();
        if !(200..300).contains(&code) {
            return Err(status_error(code, &resp.into_body().read_to_string().unwrap_or_default()));
        }
        Ok(())
    }

    fn post_legacy(&self, url: &str, msg: &Value, timeout: Duration) -> Result<(), String> {
        let resp = self.post(url, msg, timeout)?;
        let code = resp.status().as_u16();
        if !(200..300).contains(&code) {
            return Err(status_error(code, &resp.into_body().read_to_string().unwrap_or_default()));
        }
        Ok(())
    }

    /// Open the HTTP+SSE stream; returns the POST endpoint.
    fn open_legacy(&self, timeout: Duration) -> Result<String, String> {
        let mut req = self.agent.get(&self.url).header("Accept", "text/event-stream");
        for (k, v) in &self.opts.headers {
            req = req.header(k.as_str(), v.as_str());
        }
        if let Some(t) = &self.opts.bearer {
            req = req.header("Authorization", format!("Bearer {t}"));
        }
        let resp = req.call().map_err(|e| e.to_string())?;
        let code = resp.status().as_u16();
        if code != 200 {
            return Err(status_error(code, &resp.into_body().read_to_string().unwrap_or_default()));
        }
        let (tx, rx) = channel::<Result<String, String>>();
        let (base, sink, alive, pending) = (self.url.clone(), self.sink.clone(), self.alive.clone(), self.pending.clone());
        std::thread::spawn(move || {
            let mut tx = Some(tx);
            read_sse(resp.into_body().into_reader(), |event, data| {
                if event == "endpoint" {
                    if let Some(t) = tx.take() {
                        let _ = t.send(resolve(&base, data.trim()));
                    }
                } else if let Ok(v) = serde_json::from_str::<Value>(data) {
                    sink(v);
                }
                alive.load(Ordering::SeqCst)
            });
            alive.store(false, Ordering::SeqCst);
            pending.lock().unwrap().clear();
        });
        let url = rx.recv_timeout(timeout).map_err(|_| "the SSE stream sent no endpoint event".to_string())??;
        self.state.lock().unwrap().legacy = Some(url.clone());
        Ok(url)
    }

    /// End the session (best effort; never blocks for long).
    pub(crate) fn close(&self) {
        self.alive.store(false, Ordering::SeqCst);
        let st = self.state.lock().unwrap();
        if let (None, Some(s)) = (&st.legacy, &st.session) {
            let mut req = self.agent.delete(&self.url).header("Mcp-Session-Id", s.as_str());
            if let Some(t) = &self.opts.bearer {
                req = req.header("Authorization", format!("Bearer {t}"));
            }
            let _ = req.config().timeout_global(Some(Duration::from_secs(3))).build().call();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls() {
        assert!(check_url("https://mcp.example.com/mcp").is_ok());
        assert!(check_url("http://127.0.0.1:8080/mcp").is_ok());
        assert!(check_url("http://localhost/mcp").is_ok());
        assert!(check_url("http://[::1]:9/x").is_ok());
        assert!(check_url("http://mcp.example.com/mcp").unwrap_err().contains("https"));
        assert!(check_url("http://localhost.evil.com/").is_err());
        assert!(check_url("ftp://x").is_err());
        assert_eq!(resolve("http://127.0.0.1:5/sse", "/messages?s=1").unwrap(), "http://127.0.0.1:5/messages?s=1");
        assert_eq!(resolve("https://h/a/sse", "msg").unwrap(), "https://h/a/msg");
        assert!(resolve("https://h/sse", "https://evil/x").is_err());
    }

    #[test]
    fn sse_parsing() {
        let text = ": comment\nevent: endpoint\ndata: /m\n\ndata: {\"a\":\ndata: 1}\r\n\r\nid: 3\ndata: x\n\n";
        let mut got = Vec::new();
        read_sse(text.as_bytes(), |e, d| {
            got.push((e.to_string(), d.to_string()));
            true
        });
        assert_eq!(got, [("endpoint".into(), "/m".into()), ("message".into(), "{\"a\":\n1}".into()), ("message".to_string(), "x".to_string())]);
    }
}
