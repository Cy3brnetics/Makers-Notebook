//! A small LSP client over stdio (§3.9.3).
//!
//! [`servers`] is the table of known language servers (clangd, rust-analyzer,
//! typescript-language-server, svelte-language-server) and picks one per file;
//! [`servers::Pool`] keeps one process per (server, workspace root). Requests
//! block the calling thread with a timeout (call from a blocking task);
//! `textDocument/publishDiagnostics` notifications go to a callback. Documents
//! are synced in full on every change, which is simple and fast enough for
//! source files.

pub mod compdb;
pub mod servers;

use serde::Serialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Debug, thiserror::Error)]
pub enum LspError {
    #[error("{0} was not found on PATH")]
    NotInstalled(String),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("the language server did not answer in time")]
    Timeout,
    #[error("the language server stopped")]
    Closed,
    #[error("{0}")]
    Server(String),
}

pub type Result<T> = std::result::Result<T, LspError>;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Diagnostic {
    /// Zero-based, as in LSP.
    pub line: u32,
    pub character: u32,
    pub end_line: u32,
    pub end_character: u32,
    /// error | warning | info | hint
    pub severity: String,
    pub message: String,
    pub source: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Location {
    pub path: String,
    pub line: u32,
    pub character: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CompletionItem {
    pub label: String,
    pub detail: Option<String>,
    /// Text to insert (`insertText` / text edit, snippets flattened).
    pub insert: String,
    pub kind: Option<u32>,
}

type Pending = Arc<Mutex<HashMap<i64, Sender<std::result::Result<Value, String>>>>>;
pub type DiagSink = Arc<dyn Fn(PathBuf, Vec<Diagnostic>) + Send + Sync>;

pub struct Client {
    child: Mutex<Child>,
    stdin: Mutex<ChildStdin>,
    pending: Pending,
    next: Mutex<i64>,
    versions: Mutex<HashMap<PathBuf, i64>>,
    pub root: PathBuf,
}

pub fn uri(p: &Path) -> String {
    let s = p.to_string_lossy().replace('\\', "/");
    let enc: String = s
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' | b':' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect();
    if enc.starts_with('/') { format!("file://{enc}") } else { format!("file:///{enc}") }
}

pub fn path_of(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let mut out = Vec::new();
    let b = rest.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(std::str::from_utf8(&b[i + 1..i + 3]).ok()?, 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    let s = String::from_utf8(out).ok()?;
    // file:///C:/x -> C:/x on Windows
    let s = if s.len() > 2 && s.as_bytes()[0] == b'/' && s.as_bytes()[2] == b':' { s[1..].to_string() } else { s };
    Some(PathBuf::from(s))
}

fn severity(n: u64) -> &'static str {
    match n {
        1 => "error",
        2 => "warning",
        3 => "info",
        _ => "hint",
    }
}

pub fn parse_diagnostics(params: &Value) -> Option<(PathBuf, Vec<Diagnostic>)> {
    let path = path_of(params["uri"].as_str()?)?;
    let list = params["diagnostics"].as_array()?.iter().map(|d| Diagnostic {
        line: d["range"]["start"]["line"].as_u64().unwrap_or(0) as u32,
        character: d["range"]["start"]["character"].as_u64().unwrap_or(0) as u32,
        end_line: d["range"]["end"]["line"].as_u64().unwrap_or(0) as u32,
        end_character: d["range"]["end"]["character"].as_u64().unwrap_or(0) as u32,
        severity: severity(d["severity"].as_u64().unwrap_or(1)).into(),
        message: d["message"].as_str().unwrap_or("").to_string(),
        source: d["source"].as_str().map(str::to_string),
    });
    Some((path, list.collect()))
}

/// Flatten a snippet (`foo(${1:int a})` -> `foo(int a)`).
pub fn unsnippet(s: &str) -> String {
    let mut out = String::new();
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '$' {
            match chars.peek() {
                Some('{') => {
                    chars.next();
                    let mut depth = 1;
                    let mut inner = String::new();
                    for d in chars.by_ref() {
                        match d {
                            '{' => depth += 1,
                            '}' => {
                                depth -= 1;
                                if depth == 0 {
                                    break;
                                }
                            }
                            _ => {}
                        }
                        inner.push(d);
                    }
                    out.push_str(&unsnippet(inner.split_once(':').map_or("", |x| x.1)));
                    continue;
                }
                Some(d) if d.is_ascii_digit() => {
                    while chars.peek().is_some_and(|d| d.is_ascii_digit()) {
                        chars.next();
                    }
                    continue;
                }
                _ => {}
            }
        }
        if c == '\\' {
            if let Some(n) = chars.next() {
                out.push(n);
            }
            continue;
        }
        out.push(c);
    }
    out
}

pub fn parse_completion(v: &Value) -> Vec<CompletionItem> {
    parse_completion_for(v, "")
}

/// Like [`parse_completion`], keeping only items that match the word typed so
/// far. clangd filters on its side; rust-analyzer and the TypeScript server
/// send everything in scope (thousands of items) and expect the client to
/// filter, so this has to happen before the list is capped. Items are ordered
/// by the server's `sortText`.
pub fn parse_completion_for(v: &Value, prefix: &str) -> Vec<CompletionItem> {
    let items = v.get("items").and_then(Value::as_array).or_else(|| v.as_array()).cloned().unwrap_or_default();
    let want = prefix.to_lowercase();
    let mut items: Vec<&Value> = items
        .iter()
        .filter(|it| want.is_empty() || [&it["filterText"], &it["label"]].iter().any(|t| t.as_str().is_some_and(|t| t.trim_start().to_lowercase().starts_with(&want))))
        .collect();
    let key = |it: &Value| it["sortText"].as_str().or(it["label"].as_str()).unwrap_or("").to_string();
    items.sort_by_cached_key(|it| key(it));
    items
        .into_iter()
        .take(200)
        .map(|it| {
            let raw = it["textEdit"]["newText"].as_str().or(it["insertText"].as_str()).or(it["label"].as_str()).unwrap_or("");
            let insert = if it["insertTextFormat"].as_u64() == Some(2) { unsnippet(raw) } else { raw.to_string() };
            CompletionItem { label: it["label"].as_str().unwrap_or("").trim().to_string(), detail: it["detail"].as_str().map(str::to_string), insert: insert.trim_start().to_string(), kind: it["kind"].as_u64().map(|k| k as u32) }
        })
        .collect()
}

pub fn parse_locations(v: &Value) -> Vec<Location> {
    let arr = match v {
        Value::Array(a) => a.clone(),
        Value::Object(_) => vec![v.clone()],
        _ => vec![],
    };
    arr.iter()
        .filter_map(|l| {
            let u = l["uri"].as_str().or(l["targetUri"].as_str())?;
            let r = if l.get("range").is_some() { &l["range"] } else { &l["targetSelectionRange"] };
            Some(Location { path: path_of(u)?.to_string_lossy().into_owned(), line: r["start"]["line"].as_u64()? as u32, character: r["start"]["character"].as_u64()? as u32 })
        })
        .collect()
}

pub fn parse_hover(v: &Value) -> Option<String> {
    let c = &v["contents"];
    let s = match c {
        Value::String(s) => s.clone(),
        Value::Object(o) => o.get("value").and_then(Value::as_str).unwrap_or("").to_string(),
        Value::Array(a) => a.iter().map(|x| x.as_str().map(str::to_string).or_else(|| x["value"].as_str().map(str::to_string)).unwrap_or_default()).collect::<Vec<_>>().join("\n\n"),
        _ => String::new(),
    };
    (!s.trim().is_empty()).then_some(s)
}

/// The answer to a server-to-client request. `workspace/configuration` wants
/// one entry per requested item (null means "use your default"; the client
/// does not advertise the capability, but some servers ask anyway); everything else (`client/registerCapability`,
/// `window/workDoneProgress/create`, ...) is acknowledged with null.
pub fn reply_to(msg: &Value) -> Value {
    let result = match msg["method"].as_str() {
        Some("workspace/configuration") => Value::Array(vec![Value::Null; msg["params"]["items"].as_array().map_or(0, Vec::len)]),
        _ => Value::Null,
    };
    json!({"jsonrpc":"2.0","id":msg["id"].clone(),"result":result})
}

/// `initialize` parameters: the workspace root both as `rootUri` and as the
/// only workspace folder, and the few client capabilities this client has.
pub fn initialize_params(root: &Path, init_options: Value) -> Value {
    let name = root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "workspace".into());
    json!({
        "processId": std::process::id(),
        "rootPath": root.to_string_lossy(),
        "rootUri": uri(root),
        "workspaceFolders": [{"uri": uri(root), "name": name}],
        "capabilities": {
            "workspace": {"workspaceFolders": true, "configuration": false},
            "textDocument": {
                "synchronization": {"didSave": true},
                "publishDiagnostics": {},
                "completion": {"completionItem": {"snippetSupport": false}},
                "hover": {"contentFormat": ["plaintext", "markdown"]},
                "definition": {}
            }
        },
        "initializationOptions": init_options
    })
}

fn write_msg(w: &mut impl Write, v: &Value) -> std::io::Result<()> {
    let body = v.to_string();
    write!(w, "Content-Length: {}\r\n\r\n{body}", body.len())?;
    w.flush()
}

/// Read one framed message. `None` at end of stream.
pub fn read_msg(r: &mut impl BufRead) -> Option<Value> {
    let mut len = None;
    loop {
        let mut line = String::new();
        if r.read_line(&mut line).ok()? == 0 {
            return None;
        }
        let l = line.trim();
        if l.is_empty() {
            break;
        }
        if let Some(v) = l.strip_prefix("Content-Length:") {
            len = v.trim().parse::<usize>().ok();
        }
    }
    let mut buf = vec![0u8; len?];
    r.read_exact(&mut buf).ok()?;
    serde_json::from_slice(&buf).ok()
}

impl Client {
    /// Start `program args...` in `root` and run the `initialize` handshake
    /// (with clangd's initialization options, as before the server table).
    pub fn start(program: &str, args: &[String], root: &Path, on_diag: DiagSink) -> Result<Arc<Self>> {
        Self::start_with(Path::new(program), args, root, json!({"clangdFileStatus": false}), on_diag)
    }

    /// Start a server with its own `initializationOptions`.
    pub fn start_with(program: &Path, args: &[String], root: &Path, init_options: Value, on_diag: DiagSink) -> Result<Arc<Self>> {
        let mut child = Command::new(program).args(args).current_dir(root).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(|e| if e.kind() == std::io::ErrorKind::NotFound { LspError::NotInstalled(program.to_string_lossy().into_owned()) } else { LspError::Io(e) })?;
        let stdin = child.stdin.take().expect("piped");
        let stdout = child.stdout.take().expect("piped");
        let pending: Pending = Arc::new(Mutex::new(HashMap::new()));
        let client = Arc::new(Client { child: Mutex::new(child), stdin: Mutex::new(stdin), pending: pending.clone(), next: Mutex::new(1), versions: Mutex::new(HashMap::new()), root: root.to_path_buf() });
        let weak = Arc::downgrade(&client);
        std::thread::spawn(move || {
            let mut r = BufReader::new(stdout);
            while let Some(msg) = read_msg(&mut r) {
                // A server->client request (workspace/configuration etc.). Its id
                // can be a string (typescript-language-server), so test this first.
                if msg.get("id").is_some_and(|i| !i.is_null()) && msg.get("method").is_some() {
                    if let Some(c) = weak.upgrade() {
                        let _ = write_msg(&mut *c.stdin.lock().unwrap(), &reply_to(&msg));
                    }
                    continue;
                }
                if let Some(id) = msg.get("id").and_then(Value::as_i64) {
                    if let Some(tx) = pending.lock().unwrap().remove(&id) {
                        let _ = tx.send(match msg.get("error") {
                            Some(e) => Err(e["message"].as_str().unwrap_or("error").to_string()),
                            None => Ok(msg.get("result").cloned().unwrap_or(Value::Null)),
                        });
                    }
                } else if msg["method"] == "textDocument/publishDiagnostics" {
                    if let Some((p, d)) = parse_diagnostics(&msg["params"]) {
                        on_diag(p, d);
                    }
                }
            }
            // Stream closed: fail every waiter.
            for (_, tx) in pending.lock().unwrap().drain() {
                let _ = tx.send(Err("closed".into()));
            }
        });
        client.request("initialize", initialize_params(root, init_options), Duration::from_secs(20))?;
        client.notify("initialized", json!({}))?;
        Ok(client)
    }

    pub fn alive(&self) -> bool {
        matches!(self.child.lock().unwrap().try_wait(), Ok(None))
    }

    pub fn notify(&self, method: &str, params: Value) -> Result<()> {
        write_msg(&mut *self.stdin.lock().unwrap(), &json!({"jsonrpc":"2.0","method":method,"params":params})).map_err(|_| LspError::Closed)
    }

    pub fn request(&self, method: &str, params: Value, timeout: Duration) -> Result<Value> {
        let id = {
            let mut n = self.next.lock().unwrap();
            *n += 1;
            *n
        };
        let (tx, rx) = channel();
        self.pending.lock().unwrap().insert(id, tx);
        if write_msg(&mut *self.stdin.lock().unwrap(), &json!({"jsonrpc":"2.0","id":id,"method":method,"params":params})).is_err() {
            self.pending.lock().unwrap().remove(&id);
            return Err(LspError::Closed);
        }
        match rx.recv_timeout(timeout) {
            Ok(Ok(v)) => Ok(v),
            Ok(Err(e)) if e == "closed" => Err(LspError::Closed),
            Ok(Err(e)) => Err(LspError::Server(e)),
            Err(_) => {
                self.pending.lock().unwrap().remove(&id);
                Err(LspError::Timeout)
            }
        }
    }

    /// Open or update a document (full sync).
    pub fn sync(&self, path: &Path, language: &str, text: &str) -> Result<()> {
        let mut v = self.versions.lock().unwrap();
        match v.get_mut(path) {
            Some(n) => {
                *n += 1;
                let n = *n;
                drop(v);
                self.notify("textDocument/didChange", json!({"textDocument":{"uri":uri(path),"version":n},"contentChanges":[{"text":text}]}))
            }
            None => {
                v.insert(path.to_path_buf(), 1);
                drop(v);
                self.notify("textDocument/didOpen", json!({"textDocument":{"uri":uri(path),"languageId":language,"version":1,"text":text}}))
            }
        }
    }

    pub fn close(&self, path: &Path) -> Result<()> {
        if self.versions.lock().unwrap().remove(path).is_some() {
            self.notify("textDocument/didClose", json!({"textDocument":{"uri":uri(path)}}))?;
        }
        Ok(())
    }

    pub fn is_open(&self, path: &Path) -> bool {
        self.versions.lock().unwrap().contains_key(path)
    }

    /// Tell the server an open document was written to disk. rust-analyzer
    /// runs `cargo check` on this, which is where most of its errors come from.
    pub fn saved(&self, path: &Path) -> Result<()> {
        if self.is_open(path) {
            self.notify("textDocument/didSave", json!({"textDocument":{"uri":uri(path)}}))?;
        }
        Ok(())
    }

    fn pos(path: &Path, line: u32, character: u32) -> Value {
        json!({"textDocument":{"uri":uri(path)},"position":{"line":line,"character":character}})
    }

    pub fn completion(&self, path: &Path, line: u32, character: u32) -> Result<Vec<CompletionItem>> {
        self.completion_for(path, line, character, "")
    }

    /// Completion filtered to the word typed so far (see [`parse_completion_for`]).
    pub fn completion_for(&self, path: &Path, line: u32, character: u32, prefix: &str) -> Result<Vec<CompletionItem>> {
        Ok(parse_completion_for(&self.request("textDocument/completion", Self::pos(path, line, character), Duration::from_secs(5))?, prefix))
    }

    pub fn hover(&self, path: &Path, line: u32, character: u32) -> Result<Option<String>> {
        let v = self.request("textDocument/hover", Self::pos(path, line, character), Duration::from_secs(5))?;
        Ok(if v.is_null() { None } else { parse_hover(&v) })
    }

    pub fn definition(&self, path: &Path, line: u32, character: u32) -> Result<Vec<Location>> {
        Ok(parse_locations(&self.request("textDocument/definition", Self::pos(path, line, character), Duration::from_secs(5))?))
    }

    pub fn shutdown(&self) {
        let _ = self.request("shutdown", Value::Null, Duration::from_secs(2));
        let _ = self.notify("exit", Value::Null);
        let mut c = self.child.lock().unwrap();
        std::thread::sleep(Duration::from_millis(50));
        if matches!(c.try_wait(), Ok(None)) {
            let _ = c.kill();
        }
        let _ = c.wait();
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        if let Ok(mut c) = self.child.lock() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn framing_and_parsers() {
        let mut buf = Vec::new();
        write_msg(&mut buf, &json!({"a":1})).unwrap();
        write_msg(&mut buf, &json!({"b":"é"})).unwrap();
        let mut r = std::io::Cursor::new(buf);
        assert_eq!(read_msg(&mut r), Some(json!({"a":1})));
        assert_eq!(read_msg(&mut r), Some(json!({"b":"é"})));
        assert_eq!(read_msg(&mut r), None);
        let p = Path::new("/home/u/my proj/a.cpp");
        assert_eq!(uri(p), "file:///home/u/my%20proj/a.cpp");
        assert_eq!(path_of(&uri(p)).unwrap(), p);
        assert_eq!(path_of("file:///C:/x/y.c").unwrap(), PathBuf::from("C:/x/y.c"));
        assert_eq!(unsnippet("digitalWrite(${1:uint8_t pin}, ${2:uint8_t val})$0"), "digitalWrite(uint8_t pin, uint8_t val)");
        let c = parse_completion(&json!({"items":[{"label":" printf(const char *, ...)","insertText":"printf(${1:const char *})","insertTextFormat":2,"kind":3,"detail":"int"}]}));
        assert_eq!((c[0].label.as_str(), c[0].insert.as_str(), c[0].kind), ("printf(const char *, ...)", "printf(const char *)", Some(3)));
        let l = parse_locations(&json!([{"uri":"file:///a/b.h","range":{"start":{"line":4,"character":2},"end":{"line":4,"character":5}}}]));
        assert_eq!(l, vec![Location { path: "/a/b.h".into(), line: 4, character: 2 }]);
        assert_eq!(parse_hover(&json!({"contents":{"kind":"markdown","value":"### function `f`"}})).as_deref(), Some("### function `f`"));
        let (path, d) = parse_diagnostics(&json!({"uri":"file:///a/m.c","diagnostics":[{"range":{"start":{"line":1,"character":2},"end":{"line":1,"character":3}},"severity":1,"message":"use of undeclared identifier 'x'","source":"clang"}]})).unwrap();
        assert_eq!((path, d[0].severity.as_str(), d[0].line), (PathBuf::from("/a/m.c"), "error", 1));
    }

    #[test]
    fn server_requests_and_initialize() {
        // workspace/configuration: one null per item, and the id is echoed whatever its type.
        let r = reply_to(&json!({"jsonrpc":"2.0","id":"cfg-1","method":"workspace/configuration","params":{"items":[{"section":"rust-analyzer"},{"section":"svelte"}]}}));
        assert_eq!(r, json!({"jsonrpc":"2.0","id":"cfg-1","result":[null,null]}));
        let r = reply_to(&json!({"jsonrpc":"2.0","id":7,"method":"client/registerCapability","params":{"registrations":[]}}));
        assert_eq!(r, json!({"jsonrpc":"2.0","id":7,"result":null}));
        let p = initialize_params(Path::new("/home/u/my proj"), json!({"x":1}));
        assert_eq!(p["rootUri"], "file:///home/u/my%20proj");
        assert_eq!(p["workspaceFolders"], json!([{"uri":"file:///home/u/my%20proj","name":"my proj"}]));
        assert_eq!(p["initializationOptions"], json!({"x":1}));
        assert_eq!(p["capabilities"]["textDocument"]["completion"]["completionItem"]["snippetSupport"], false);
    }

    #[test]
    fn completion_is_filtered_before_the_cap() {
        // 300 unrelated items first, as rust-analyzer and tsserver send them.
        let mut items: Vec<Value> = (0..300).map(|i| json!({"label": format!("zzz{i:03}"), "sortText": format!("{i:04}")})).collect();
        items.push(json!({"label":"spawn_blocking(…)","filterText":"spawn_blocking","textEdit":{"newText":"spawn_blocking","range":{}},"sortText":"9000","kind":3}));
        items.push(json!({"label":"Spawner","sortText":"0001","kind":22}));
        let v = json!({"isIncomplete":true,"items":items});
        assert_eq!(parse_completion(&v).len(), 200);
        let c = parse_completion_for(&v, "spa");
        assert_eq!(c.iter().map(|c| c.insert.as_str()).collect::<Vec<_>>(), vec!["Spawner", "spawn_blocking"]);
        assert!(parse_completion_for(&v, "nomatch").is_empty());
    }

    #[test]
    fn talks_to_real_clangd() {
        if Command::new("clangd").arg("--version").output().is_err() {
            eprintln!("clangd not installed; skipped");
            return;
        }
        let d = tempfile::tempdir().unwrap();
        let root = d.path().canonicalize().unwrap();
        std::fs::write(root.join("util.h"), "int add(int a, int b);\n").unwrap();
        let main = root.join("main.c");
        let src = "#include \"util.h\"\nint main(void) {\n  int r = add(1, 2);\n  return undefined_thing + r;\n}\n";
        std::fs::write(&main, src).unwrap();
        let (tx, rx) = channel();
        let tx = Mutex::new(tx);
        let sink: DiagSink = Arc::new(move |p, d| {
            let _ = tx.lock().unwrap().send((p, d));
        });
        let c = Client::start("clangd", &["--background-index=false".into()], &root, sink).unwrap();
        c.sync(&main, "c", src).unwrap();
        let (p, diags) = rx.recv_timeout(Duration::from_secs(20)).expect("diagnostics");
        assert_eq!(p, main);
        assert!(diags.iter().any(|x| x.message.contains("undefined_thing") && x.severity == "error"), "{diags:?}");
        let defs = c.definition(&main, 2, 11).unwrap();
        assert!(defs.iter().any(|l| l.path.ends_with("util.h")), "{defs:?}");
        assert!(c.hover(&main, 2, 11).unwrap().unwrap_or_default().contains("add"));
        let raw = c.request("textDocument/completion", Client::pos(&main, 2, 11), Duration::from_secs(5)).unwrap();
        let comp = parse_completion(&raw);
        assert!(comp.iter().any(|c| c.insert.starts_with("add")), "{raw}");
        c.close(&main).unwrap();
        c.shutdown();
        assert!(!c.alive());
    }
}
