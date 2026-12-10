//! MCP client: connect to a server over stdio (a child process), Streamable
//! HTTP, or the older HTTP+SSE transport; handshake, list and call its tools.
//!
//! Requests from the server are answered here: `ping`, and `roots/list` when
//! the caller supplies roots. Sampling (`sampling/createMessage`) and
//! elicitation (`elicitation/create`) are refused with a specific error and
//! are not advertised in `initialize`: the app has no approval path that lets
//! a server drive the user's AI model or show its own input forms.

use crate::http::{HttpLink, HttpOptions};
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

pub(crate) type Pending = Arc<Mutex<HashMap<u64, Sender<Value>>>>;

#[derive(Debug, Clone)]
pub struct RemoteTool {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
}

/// One directory the server may work in (`roots/list`).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Root {
    pub uri: String,
    pub name: String,
}

/// Called on every `roots/list`, so it reflects the project open right now.
pub type RootsFn = Arc<dyn Fn() -> Vec<Root> + Send + Sync>;

/// What the client offers the server.
#[derive(Clone, Default)]
pub struct ClientOptions {
    /// `None`: the roots capability is not advertised and `roots/list` is refused.
    pub roots: Option<RootsFn>,
}

enum Link {
    Stdio { stdin: Mutex<ChildStdin>, child: Mutex<Child> },
    Http(HttpLink),
}

pub struct McpClient {
    link: Link,
    pending: Pending,
    next: AtomicU64,
    alive: Arc<AtomicBool>,
    opts: ClientOptions,
}

impl Drop for McpClient {
    fn drop(&mut self) {
        match &self.link {
            Link::Stdio { child, .. } => {
                let mut c = child.lock().unwrap();
                let _ = c.kill();
                let _ = c.wait();
            }
            Link::Http(h) => h.close(),
        }
    }
}

/// The JSON-RPC error code for "method not found".
const NOT_FOUND: i64 = -32601;

/// Answer a request the server sent us.
pub(crate) fn answer(opts: &ClientOptions, msg: &Value) -> Value {
    let id = msg.get("id").cloned().unwrap_or(Value::Null);
    let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
    let error = |message: String| json!({"jsonrpc":"2.0","id":id,"error":{"code":NOT_FOUND,"message":message}});
    match method {
        "ping" => json!({"jsonrpc":"2.0","id":id,"result":{}}),
        "roots/list" => match &opts.roots {
            Some(f) => json!({"jsonrpc":"2.0","id":id,"result":{"roots": f()}}),
            None => error("roots/list: this client does not share any directories with this server".into()),
        },
        "sampling/createMessage" => error("sampling/createMessage: Maker's Notebook does not let MCP servers run prompts on the user's AI model".into()),
        "elicitation/create" => error("elicitation/create: Maker's Notebook does not show input forms requested by MCP servers".into()),
        m => error(format!("{m}: method not supported by this client")),
    }
}

fn capabilities(opts: &ClientOptions) -> Value {
    if opts.roots.is_some() {
        json!({"roots": {"listChanged": false}})
    } else {
        json!({})
    }
}

impl McpClient {
    /// Spawn `command args...` and complete the MCP handshake.
    pub fn spawn_stdio(command: &str, args: &[String], env: &[(String, String)], handshake: Duration) -> Result<Arc<Self>, String> {
        Self::spawn_stdio_with(command, args, env, handshake, ClientOptions::default())
    }

    pub fn spawn_stdio_with(command: &str, args: &[String], env: &[(String, String)], handshake: Duration, opts: ClientOptions) -> Result<Arc<Self>, String> {
        let mut child = Command::new(command)
            .args(args)
            .envs(env.iter().cloned())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("cannot start {command}: {e}"))?;
        let stdin = child.stdin.take().ok_or("no stdin")?;
        let stdout = child.stdout.take().ok_or("no stdout")?;
        let client = Arc::new(Self { link: Link::Stdio { stdin: Mutex::new(stdin), child: Mutex::new(child) }, pending: Arc::default(), next: AtomicU64::new(1), alive: Arc::new(AtomicBool::new(true)), opts });

        // The reader thread holds only a weak reference, so dropping the
        // client kills the child and ends the thread.
        let weak = Arc::downgrade(&client);
        let (pending, alive) = (client.pending.clone(), client.alive.clone());
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                let Ok(msg) = serde_json::from_str::<Value>(&line) else { continue };
                dispatch(&weak, &pending, msg);
            }
            alive.store(false, Ordering::SeqCst);
            pending.lock().unwrap().clear(); // wakes waiters with a disconnect
        });
        client.handshake(handshake)?;
        Ok(client)
    }

    /// Connect to a remote server by URL: Streamable HTTP, falling back to
    /// the older HTTP+SSE transport when the server answers the first POST
    /// with a 4xx other than 401/403 (as the MCP spec suggests).
    pub fn connect_http(url: &str, http: HttpOptions, handshake: Duration, opts: ClientOptions) -> Result<Arc<Self>, String> {
        let alive = Arc::new(AtomicBool::new(true));
        let pending: Pending = Arc::default();
        let client = Arc::new_cyclic(|weak: &Weak<McpClient>| {
            let w = weak.clone();
            let p = pending.clone();
            let sink: crate::http::Sink = Arc::new(move |msg| dispatch(&w, &p, msg));
            Self { link: Link::Http(HttpLink::new(url, http, sink, alive.clone(), pending.clone())), pending: pending.clone(), next: AtomicU64::new(1), alive: alive.clone(), opts }
        });
        client.handshake(handshake)?;
        Ok(client)
    }

    fn handshake(&self, timeout: Duration) -> Result<(), String> {
        let init = json!({"protocolVersion": crate::server::PROTOCOL_VERSION, "capabilities": capabilities(&self.opts),
                          "clientInfo": {"name": "makers-notebook", "version": env!("CARGO_PKG_VERSION")}});
        let r = match &self.link {
            Link::Http(h) => h.initialize(self.message("initialize", init), timeout)?,
            _ => self.request("initialize", init, timeout)?,
        };
        if let (Link::Http(h), Some(v)) = (&self.link, r.get("protocolVersion").and_then(Value::as_str)) {
            h.set_protocol(v);
        }
        self.send(&json!({"jsonrpc":"2.0","method":"notifications/initialized"}))
    }

    fn message(&self, method: &str, params: Value) -> (u64, Value) {
        let id = self.next.fetch_add(1, Ordering::SeqCst);
        (id, json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))
    }

    fn send(&self, msg: &Value) -> Result<(), String> {
        match &self.link {
            Link::Stdio { stdin, .. } => {
                let mut w = stdin.lock().unwrap();
                writeln!(w, "{msg}").and_then(|_| w.flush()).map_err(|e| format!("server pipe closed: {e}"))
            }
            Link::Http(h) => h.send(msg),
        }
    }

    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::SeqCst)
    }

    /// Which transport this client ended up on: "stdio", "http" or "sse".
    pub fn transport(&self) -> &'static str {
        match &self.link {
            Link::Stdio { .. } => "stdio",
            Link::Http(h) => h.kind(),
        }
    }

    /// Send a request and return its `result`.
    pub fn request(&self, method: &str, params: Value, timeout: Duration) -> Result<Value, String> {
        if !self.is_alive() {
            return Err("the server connection has closed".into());
        }
        let (id, msg) = self.message(method, params);
        let (tx, rx) = channel();
        self.pending.lock().unwrap().insert(id, tx);
        let sent = match &self.link {
            // Streamable HTTP: the reply comes back on this POST (JSON or an SSE stream).
            Link::Http(h) => h.request(&msg, id, timeout),
            _ => self.send(&msg),
        };
        if let Err(e) = sent {
            self.pending.lock().unwrap().remove(&id);
            return Err(e);
        }
        let reply = rx.recv_timeout(timeout).map_err(|_| {
            self.pending.lock().unwrap().remove(&id);
            format!("{method}: no reply (timeout or server exited)")
        })?;
        if let Some(e) = reply.get("error") {
            return Err(format!("{method}: {}", e.get("message").and_then(Value::as_str).unwrap_or("error")));
        }
        Ok(reply.get("result").cloned().unwrap_or(Value::Null))
    }

    pub fn list_tools(&self) -> Result<Vec<RemoteTool>, String> {
        let mut out = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..20 {
            let params = cursor.as_ref().map(|c| json!({"cursor": c})).unwrap_or_else(|| json!({}));
            let r = self.request("tools/list", params, Duration::from_secs(15))?;
            for t in r.get("tools").and_then(Value::as_array).into_iter().flatten() {
                let Some(name) = t.get("name").and_then(Value::as_str) else { continue };
                out.push(RemoteTool {
                    name: name.to_string(),
                    description: t.get("description").and_then(Value::as_str).unwrap_or("").to_string(),
                    input_schema: t.get("inputSchema").cloned().unwrap_or_else(|| json!({"type":"object"})),
                });
            }
            cursor = r.get("nextCursor").and_then(Value::as_str).map(str::to_string);
            if cursor.is_none() {
                break;
            }
        }
        Ok(out)
    }

    /// Call a tool. Text-only results come back as a string, otherwise the
    /// raw `content` array. `isError` results become `Err`.
    pub fn call_tool(&self, name: &str, args: Value) -> Result<Value, String> {
        let r = self.request("tools/call", json!({"name": name, "arguments": args}), Duration::from_secs(120))?;
        let content = r.get("content").cloned().unwrap_or(Value::Null);
        let texts: Option<Vec<&str>> = content
            .as_array()
            .map(|a| a.iter().map(|c| if c["type"] == "text" { c["text"].as_str() } else { None }).collect::<Option<Vec<_>>>())
            .unwrap_or(None);
        let value = match texts {
            Some(t) => Value::String(t.join("\n")),
            None => content,
        };
        if r.get("isError").and_then(Value::as_bool).unwrap_or(false) {
            return Err(match value {
                Value::String(s) => s,
                v => v.to_string(),
            });
        }
        Ok(value)
    }
}

/// Route one incoming message: a reply wakes its waiter; a request from the
/// server is answered; notifications are ignored.
pub(crate) fn dispatch(client: &Weak<McpClient>, pending: &Pending, msg: Value) {
    if let Value::Array(batch) = msg {
        for m in batch {
            dispatch(client, pending, m);
        }
        return;
    }
    let id = msg.get("id").cloned();
    if msg.get("method").is_some() {
        if let (Some(_), Some(c)) = (id, client.upgrade()) {
            let _ = c.send(&answer(&c.opts, &msg));
        }
    } else if let Some(n) = id.and_then(|i| i.as_u64()) {
        if let Some(tx) = pending.lock().unwrap().remove(&n) {
            let _ = tx.send(msg);
        }
    }
}
