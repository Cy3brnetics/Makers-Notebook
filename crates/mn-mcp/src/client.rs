//! MCP client over stdio: spawn a configured server, handshake, list and
//! call its tools.

use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

type Pending = Arc<Mutex<HashMap<u64, Sender<Value>>>>;

#[derive(Debug, Clone)]
pub struct RemoteTool {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
}

pub struct McpClient {
    stdin: Mutex<ChildStdin>,
    child: Mutex<Child>,
    pending: Pending,
    next: AtomicU64,
    alive: Arc<AtomicBool>,
}

impl Drop for McpClient {
    fn drop(&mut self) {
        let mut c = self.child.lock().unwrap();
        let _ = c.kill();
        let _ = c.wait();
    }
}

impl McpClient {
    /// Spawn `command args...` and complete the MCP handshake.
    pub fn spawn_stdio(command: &str, args: &[String], env: &[(String, String)], handshake: Duration) -> Result<Arc<Self>, String> {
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
        let pending: Pending = Arc::default();
        let alive = Arc::new(AtomicBool::new(true));

        let client = Arc::new(Self { stdin: Mutex::new(stdin), child: Mutex::new(child), pending: pending.clone(), next: AtomicU64::new(1), alive: alive.clone() });

        // Reader thread holds only a Weak-free copy of what it needs (not the client),
        // so dropping the client kills the child and ends the thread.
        let reply_to = Arc::downgrade(&client);
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                let Ok(msg) = serde_json::from_str::<Value>(&line) else { continue };
                let id = msg.get("id").cloned();
                if msg.get("method").is_some() {
                    // Server-initiated request: answer ping, refuse everything else
                    // (we grant no sampling, roots or elicitation).
                    if let (Some(id), Some(c)) = (id, reply_to.upgrade()) {
                        let m = msg["method"].as_str().unwrap_or("");
                        let r = if m == "ping" {
                            json!({"jsonrpc":"2.0","id":id,"result":{}})
                        } else {
                            json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"not supported by this client"}})
                        };
                        let _ = c.send(&r);
                    }
                } else if let Some(n) = id.and_then(|i| i.as_u64()) {
                    if let Some(tx) = pending.lock().unwrap().remove(&n) {
                        let _ = tx.send(msg);
                    }
                }
            }
            alive.store(false, Ordering::SeqCst);
            pending.lock().unwrap().clear(); // wakes waiters with a disconnect
        });

        client.request(
            "initialize",
            json!({"protocolVersion": crate::server::PROTOCOL_VERSION, "capabilities": {},
                   "clientInfo": {"name": "makers-notebook", "version": env!("CARGO_PKG_VERSION")}}),
            handshake,
        )?;
        client.send(&json!({"jsonrpc":"2.0","method":"notifications/initialized"}))?;
        Ok(client)
    }

    fn send(&self, msg: &Value) -> Result<(), String> {
        let mut w = self.stdin.lock().unwrap();
        writeln!(w, "{msg}").and_then(|_| w.flush()).map_err(|e| format!("server pipe closed: {e}"))
    }

    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::SeqCst)
    }

    /// Send a request and return its `result`.
    pub fn request(&self, method: &str, params: Value, timeout: Duration) -> Result<Value, String> {
        if !self.is_alive() {
            return Err("server process has exited".into());
        }
        let id = self.next.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = channel();
        self.pending.lock().unwrap().insert(id, tx);
        if let Err(e) = self.send(&json!({"jsonrpc":"2.0","id":id,"method":method,"params":params})) {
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
