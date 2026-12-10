//! The logic tier (ADR 0026 §4): one QuickJS runtime per plugin on its own
//! thread, and the capability-checked dispatcher shared with the UI bridge.
//!
//! Plugin code reaches the app only through one native function. Every call
//! names a method; [`dispatch`] checks the granted capabilities before the
//! [`Host`] (implemented by the app) does anything.

use crate::manifest::NET_PREFIX;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::cell::Cell;
use std::rc::Rc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const MEMORY_LIMIT: usize = 32 << 20;
pub const CALL_TIMEOUT: Duration = Duration::from_secs(2);
pub const TOOL_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FsEntry {
    pub name: String,
    pub path: String,
    pub dir: bool,
    pub size: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct HttpRequest {
    pub url: String,
    #[serde(default)]
    pub method: Option<String>,
    #[serde(default)]
    pub headers: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    pub body: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct HttpResponse {
    pub status: u16,
    pub headers: std::collections::BTreeMap<String, String>,
    pub text: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AiRequest {
    pub prompt: String,
    #[serde(default)]
    pub system: Option<String>,
    #[serde(default)]
    pub max_tokens: Option<u32>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum UiAction {
    Toast { text: String, kind: String },
    OpenFile { path: String },
    OpenColumn { column: String },
}

/// What the app provides to one plugin. Capability checks happen before these are called.
pub trait Host: Send + Sync {
    fn fs_read(&self, path: &str) -> Result<String, String>;
    fn fs_list(&self, dir: &str) -> Result<Vec<FsEntry>, String>;
    fn fs_write(&self, path: &str, text: &str) -> Result<(), String>;
    fn http_fetch(&self, req: HttpRequest) -> Result<HttpResponse, String>;
    fn ai_complete(&self, req: AiRequest) -> Result<String, String>;
    fn inventory_search(&self, query: &str) -> Result<Value, String>;
    fn inventory_part(&self, sku: &str) -> Result<Value, String>;
    fn serial_tail(&self, n: usize) -> Vec<String>;
    fn ui(&self, action: UiAction);
    fn storage_get(&self, key: &str) -> Option<Value>;
    fn storage_set(&self, key: &str, value: Value) -> Result<(), String>;
    fn project_root_name(&self) -> String;
    fn project_config(&self) -> Value;
    fn log(&self, line: &str);
}

/// The capabilities a plugin was granted.
#[derive(Debug, Clone, Default)]
pub struct Caps(Vec<String>);

impl Caps {
    pub fn new(granted: &[String]) -> Self {
        Self(granted.to_vec())
    }
    pub fn has(&self, c: &str) -> bool {
        self.0.iter().any(|x| x == c)
    }
    fn need(&self, c: &str) -> Result<(), String> {
        if self.has(c) {
            Ok(())
        } else {
            Err(format!("capability {c} not granted"))
        }
    }
    /// `https://<host>/…` with `cap:net.domains:<host>` granted.
    pub fn check_url(&self, raw: &str) -> Result<(), String> {
        let u = url::Url::parse(raw).map_err(|e| format!("bad URL {raw}: {e}"))?;
        if u.scheme() != "https" {
            return Err("only https URLs are allowed".into());
        }
        let host = u.host_str().unwrap_or_default().to_ascii_lowercase();
        self.need(&format!("{NET_PREFIX}{host}"))
    }
}

fn arg_str(args: &Value, i: usize) -> Result<String, String> {
    args.get(i).and_then(|v| v.as_str()).map(str::to_string).ok_or_else(|| format!("argument {} must be a string", i + 1))
}

/// Paths from plugins are project-relative; the host enforces the privacy rules on top.
fn plugin_path(p: &str) -> Result<String, String> {
    let t = p.trim().trim_start_matches("./").replace('\\', "/");
    if t.starts_with('/') || t.contains('\0') || t.split('/').any(|s| s == "..") || t.chars().nth(1) == Some(':') {
        return Err(format!("'{p}' is not a project-relative path"));
    }
    Ok(t.trim_end_matches('/').to_string())
}

/// The single entry point from plugin code (both tiers) into the app.
pub fn dispatch(caps: &Caps, host: &dyn Host, method: &str, args: &Value) -> Result<Value, String> {
    const READ: &str = "cap:fs.project_only:read";
    const WRITE: &str = "cap:fs.project_only:write";
    match method {
        "fs.read" => {
            caps.need(READ)?;
            Ok(Value::String(host.fs_read(&plugin_path(&arg_str(args, 0)?)?)?))
        }
        "fs.list" => {
            caps.need(READ)?;
            let dir = args.get(0).and_then(|v| v.as_str()).unwrap_or("");
            Ok(serde_json::to_value(host.fs_list(&plugin_path(dir)?)?).unwrap_or(Value::Null))
        }
        "fs.write" => {
            caps.need(WRITE)?;
            let path = plugin_path(&arg_str(args, 0)?)?;
            let first = path.split('/').next().unwrap_or("");
            if first.starts_with('.') {
                return Err(format!("plugins may not write to {first}/ or other hidden paths"));
            }
            host.fs_write(&path, &arg_str(args, 1)?)?;
            host.log(&format!("wrote {path}"));
            Ok(Value::Bool(true))
        }
        "http.fetch" => {
            let url = arg_str(args, 0)?;
            caps.check_url(&url)?;
            let mut req: HttpRequest = args.get(1).cloned().map(serde_json::from_value).transpose().map_err(|e| e.to_string())?.unwrap_or_default();
            req.url = url;
            Ok(serde_json::to_value(host.http_fetch(req)?).unwrap_or(Value::Null))
        }
        "ai.complete" => {
            caps.need("cap:ai")?;
            let req: AiRequest = serde_json::from_value(args.get(0).cloned().unwrap_or(Value::Null)).map_err(|e| format!("ai.complete: {e}"))?;
            Ok(Value::String(host.ai_complete(req)?))
        }
        "inventory.search" => {
            caps.need("cap:inventory.read")?;
            host.inventory_search(&arg_str(args, 0)?)
        }
        "inventory.part" => {
            caps.need("cap:inventory.read")?;
            host.inventory_part(&arg_str(args, 0)?)
        }
        "serial.tail" => {
            caps.need("cap:serial.read")?;
            let n = args.get(0).and_then(|v| v.as_u64()).unwrap_or(50).min(2000) as usize;
            Ok(json!(host.serial_tail(n)))
        }
        "ui.toast" => {
            let kind = args.get(1).and_then(|v| v.as_str()).filter(|k| matches!(*k, "info" | "ok" | "error")).unwrap_or("info");
            let text: String = arg_str(args, 0)?.chars().take(300).collect();
            host.ui(UiAction::Toast { text, kind: kind.into() });
            Ok(Value::Null)
        }
        "ui.openFile" => {
            host.ui(UiAction::OpenFile { path: plugin_path(&arg_str(args, 0)?)? });
            Ok(Value::Null)
        }
        "ui.openColumn" => {
            host.ui(UiAction::OpenColumn { column: arg_str(args, 0)? });
            Ok(Value::Null)
        }
        "storage.get" => Ok(host.storage_get(&arg_str(args, 0)?).unwrap_or(Value::Null)),
        "storage.set" => {
            let v = args.get(1).cloned().unwrap_or(Value::Null);
            if v.to_string().len() > 1 << 20 {
                return Err("storage values are limited to 1 MB".into());
            }
            host.storage_set(&arg_str(args, 0)?, v)?;
            Ok(Value::Null)
        }
        "project.root" => Ok(Value::String(host.project_root_name())),
        "project.config" => Ok(host.project_config()),
        "log" => {
            let line: String = arg_str(args, 0).unwrap_or_default().chars().take(4000).collect();
            host.log(&line);
            Ok(Value::Null)
        }
        other => Err(format!("unknown method mn.{other}")),
    }
}

/// JS that builds the frozen `mn` object on top of the one native function.
const PRELUDE: &str = r#"
(function () {
  const host = globalThis.__mn_host;
  function call(m, a) {
    const r = JSON.parse(host(m, JSON.stringify(a)));
    if (r.err !== undefined) throw new Error(r.err);
    return r.ok;
  }
  const str = (x) => (typeof x === "string" ? x : JSON.stringify(x));
  const mn = {
    fs: { read: (p) => call("fs.read", [p]), list: (d) => call("fs.list", [d || ""]), write: (p, t) => call("fs.write", [p, t]) },
    http: { fetch: (u, o) => call("http.fetch", [u, o || {}]) },
    ai: { complete: (o) => call("ai.complete", [o]) },
    inventory: { search: (q) => call("inventory.search", [q]), part: (s) => call("inventory.part", [s]) },
    serial: { tail: (n) => call("serial.tail", [n || 50]) },
    ui: {
      toast: (t, k) => call("ui.toast", [String(t), k || "info"]),
      openFile: (p) => call("ui.openFile", [p]),
      openColumn: (id) => call("ui.openColumn", [id]),
    },
    storage: { get: (k) => call("storage.get", [k]), set: (k, v) => call("storage.set", [k, v]) },
    project: { root: () => call("project.root", []), config: () => call("project.config", []) },
    log: (...a) => { call("log", [a.map(str).join(" ")]); },
  };
  for (const k of Object.keys(mn)) if (typeof mn[k] === "object") Object.freeze(mn[k]);
  Object.freeze(mn);
  Object.defineProperty(globalThis, "mn", { value: mn, writable: false, configurable: false });
  globalThis.console = { log: mn.log, info: mn.log, warn: mn.log, error: mn.log, debug: mn.log };
  globalThis.__mn_invoke = function (name, argJson) {
    const f = globalThis[name];
    if (typeof f !== "function") throw new Error("main.js has no function " + name + "()");
    const r = f(JSON.parse(argJson));
    return JSON.stringify(r === undefined ? null : r);
  };
  globalThis.__mn_event = function (topic, payloadJson) {
    if (typeof globalThis.onEvent === "function") globalThis.onEvent(topic, JSON.parse(payloadJson));
  };
  delete globalThis.__mn_host;
  delete globalThis.eval;
})();
"#;

mod wasm;

enum Job {
    Call { func: String, arg: String, timeout: Duration, reply: Sender<Result<Value, String>> },
    Event { topic: String, payload: String },
}

/// A running plugin logic runtime. Dropping it stops the thread.
pub struct Runtime {
    cancelled: Arc<std::sync::atomic::AtomicBool>,
    tx: Option<Sender<Job>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Runtime {
    /// Start a runtime for `main_js` (None: no logic, every call fails clearly).
    pub fn start(id: &str, main_js: Option<String>, caps: Caps, host: Arc<dyn Host>) -> Runtime {
        Self::worker(id, move |rx, stop| js_loop(main_js, caps, host, rx, stop))
    }

    pub fn start_wasm(id: &str, bytes: Vec<u8>, caps: Caps, host: Arc<dyn Host>) -> Runtime {
        Self::worker(id, move |rx, stop| wasm::run(bytes, caps, host, rx, stop))
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, std::sync::atomic::Ordering::Release);
    }

    fn worker(id: &str, work: impl FnOnce(Receiver<Job>, Arc<std::sync::atomic::AtomicBool>) + Send + 'static) -> Runtime {
        let cancelled = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop = cancelled.clone();
        let (tx, rx) = mpsc::channel::<Job>();
        let thread = std::thread::Builder::new()
            .name(format!("mn-plugin-{id}"))
            .spawn(move || work(rx, stop))
            .ok();
        Runtime { cancelled, tx: Some(tx), thread }
    }

    /// Call a top-level function in main.js with one JSON argument.
    pub fn call(&self, func: &str, arg: &Value, timeout: Duration) -> Result<Value, String> {
        let (rtx, rrx) = mpsc::channel();
        let job = Job::Call { func: func.to_string(), arg: arg.to_string(), timeout, reply: rtx };
        if self.tx.as_ref().is_none_or(|t| t.send(job).is_err()) {
            return Err("the plugin runtime stopped".into());
        }
        rrx.recv_timeout(timeout + Duration::from_secs(5)).unwrap_or_else(|_| Err("the plugin runtime did not answer".into()))
    }

    /// Deliver an event to `onEvent(topic, payload)` if the plugin defines it.
    pub fn event(&self, topic: &str, payload: &Value) {
        if let Some(t) = &self.tx {
            let _ = t.send(Job::Event { topic: topic.to_string(), payload: payload.to_string() });
        }
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        self.cancel();
        self.tx.take();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn exception_text(ctx: &rquickjs::Ctx<'_>) -> String {
    let e = ctx.catch();
    if let Some(ex) = e.as_exception() {
        let msg = ex.message().unwrap_or_default();
        let stack = ex.stack().unwrap_or_default();
        return if stack.trim().is_empty() { msg } else { format!("{msg}\n{}", stack.trim_end()) };
    }
    if let Some(s) = e.as_string() {
        return s.to_string().unwrap_or_default();
    }
    "exception".into()
}

fn js_loop(main_js: Option<String>, caps: Caps, host: Arc<dyn Host>, rx: Receiver<Job>, stop: Arc<std::sync::atomic::AtomicBool>) {
    use rquickjs::{Context, Function, Runtime as QjsRuntime};
    let fail_all = |rx: Receiver<Job>, why: String| {
        for job in rx {
            if let Job::Call { reply, .. } = job {
                let _ = reply.send(Err(why.clone()));
            }
        }
    };
    let rt = match QjsRuntime::new() {
        Ok(r) => r,
        Err(e) => return fail_all(rx, format!("QuickJS failed to start: {e}")),
    };
    rt.set_memory_limit(MEMORY_LIMIT);
    rt.set_max_stack_size(1 << 20);
    let deadline = Rc::new(Cell::new(Instant::now() + CALL_TIMEOUT));
    let d2 = deadline.clone();
    let interrupt = stop.clone();
    rt.set_interrupt_handler(Some(Box::new(move || interrupt.load(std::sync::atomic::Ordering::Acquire) || Instant::now() > d2.get())));
    let ctx = match Context::full(&rt) {
        Ok(c) => c,
        Err(e) => return fail_all(rx, format!("QuickJS context: {e}")),
    };
    let load = ctx.with(|ctx| -> Result<(), String> {
        let h = host.clone();
        let c = caps.clone();
        let native = Function::new(ctx.clone(), move |method: String, args: String| -> String {
            let args: Value = serde_json::from_str(&args).unwrap_or(Value::Array(vec![]));
            match dispatch(&c, h.as_ref(), &method, &args) {
                Ok(v) => json!({ "ok": v }).to_string(),
                Err(e) => json!({ "err": e }).to_string(),
            }
        })
        .map_err(|e| e.to_string())?;
        ctx.globals().set("__mn_host", native).map_err(|e| e.to_string())?;
        ctx.eval::<(), _>(PRELUDE).map_err(|_| exception_text(&ctx))?;
        if let Some(src) = &main_js {
            deadline.set(Instant::now() + CALL_TIMEOUT);
            ctx.eval::<(), _>(src.as_bytes().to_vec()).map_err(|_| {
                if Instant::now() > deadline.get() {
                    "main.js ran longer than 2 s while loading".to_string()
                } else {
                    format!("main.js: {}", exception_text(&ctx))
                }
            })?;
        }
        Ok(())
    });
    if let Err(e) = load {
        host.log(&format!("load failed: {e}"));
        return fail_all(rx, e);
    }
    if main_js.is_none() {
        return fail_all(rx, "this plugin has no main.js".into());
    }
    for job in rx {
        if stop.load(std::sync::atomic::Ordering::Acquire) { break; }
        match job {
            Job::Call { func, arg, timeout, reply } => {
                deadline.set(Instant::now() + timeout);
                let res = ctx.with(|ctx| {
                    let inv: Function = ctx.globals().get("__mn_invoke").map_err(|e| e.to_string())?;
                    match inv.call::<_, String>((func.as_str(), arg.as_str())) {
                        Ok(s) => serde_json::from_str::<Value>(&s).map_err(|e| e.to_string()),
                        Err(_) => {
                            let t = exception_text(&ctx);
                            Err(if Instant::now() > deadline.get() { format!("{func}() ran longer than {} s", timeout.as_secs()) } else { t })
                        }
                    }
                });
                if let Err(e) = &res {
                    host.log(&format!("{func}() failed: {e}"));
                }
                let _ = reply.send(res);
            }
            Job::Event { topic, payload } => {
                deadline.set(Instant::now() + CALL_TIMEOUT);
                let r = ctx.with(|ctx| {
                    let f: Function = ctx.globals().get("__mn_event").map_err(|e| e.to_string())?;
                    f.call::<_, ()>((topic.as_str(), payload.as_str())).map_err(|_| exception_text(&ctx))
                });
                if let Err(e) = r {
                    host.log(&format!("onEvent({topic}) failed: {e}"));
                }
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::Mutex;

    /// A host over a fixed set of files that records UI actions and log lines.
    #[derive(Default)]
    pub struct FakeHost {
        pub files: Vec<(String, String)>,
        pub logs: Mutex<Vec<String>>,
        pub ui: Mutex<Vec<UiAction>>,
        pub store: Mutex<std::collections::BTreeMap<String, Value>>,
    }

    impl Host for FakeHost {
        fn fs_read(&self, path: &str) -> Result<String, String> {
            self.files.iter().find(|(p, _)| p == path).map(|(_, t)| t.clone()).ok_or_else(|| format!("{path}: not found"))
        }
        fn fs_list(&self, dir: &str) -> Result<Vec<FsEntry>, String> {
            let prefix = if dir.is_empty() { String::new() } else { format!("{dir}/") };
            let mut out: Vec<FsEntry> = Vec::new();
            for (p, t) in &self.files {
                if let Some(rest) = p.strip_prefix(&prefix) {
                    let (name, is_dir) = match rest.split_once('/') {
                        Some((d, _)) => (d.to_string(), true),
                        None => (rest.to_string(), false),
                    };
                    if !out.iter().any(|e| e.name == name) {
                        out.push(FsEntry { path: format!("{prefix}{name}"), name, dir: is_dir, size: t.len() as u64 });
                    }
                }
            }
            Ok(out)
        }
        fn fs_write(&self, _: &str, _: &str) -> Result<(), String> {
            Ok(())
        }
        fn http_fetch(&self, req: HttpRequest) -> Result<HttpResponse, String> {
            Ok(HttpResponse { status: 200, text: format!("fetched {}", req.url), ..Default::default() })
        }
        fn ai_complete(&self, req: AiRequest) -> Result<String, String> {
            Ok(format!("ai: {}", req.prompt))
        }
        fn inventory_search(&self, q: &str) -> Result<Value, String> {
            Ok(json!([{ "sku": q }]))
        }
        fn inventory_part(&self, sku: &str) -> Result<Value, String> {
            Ok(json!({ "sku": sku }))
        }
        fn serial_tail(&self, n: usize) -> Vec<String> {
            (0..n.min(3)).map(|i| format!("line {i}")).collect()
        }
        fn ui(&self, a: UiAction) {
            self.ui.lock().unwrap().push(a);
        }
        fn storage_get(&self, key: &str) -> Option<Value> {
            self.store.lock().unwrap().get(key).cloned()
        }
        fn storage_set(&self, key: &str, v: Value) -> Result<(), String> {
            self.store.lock().unwrap().insert(key.into(), v);
            Ok(())
        }
        fn project_root_name(&self) -> String {
            "demo".into()
        }
        fn project_config(&self) -> Value {
            json!({ "project_name": "demo" })
        }
        fn log(&self, line: &str) {
            self.logs.lock().unwrap().push(line.into());
        }
    }

    pub const BOARD_H: &str = "constexpr uint8_t PIN_I2S_BCLK = 9;   // D9  -> BCLK\nconstexpr uint8_t PIN_I2S_LRCK = 10;  // D10 -> WSEL\nconstexpr uint8_t PIN_SD_CMD = 17;  // A1\n";

    fn example_main() -> String {
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../skills/maker-plugin/examples/pin-map/main.js")).unwrap()
    }
    use std::path::Path;

    #[test]
    fn runs_the_pin_map_example() {
        let host = Arc::new(FakeHost { files: vec![("fw/board.h".into(), BOARD_H.into())], ..Default::default() });
        let caps = Caps::new(&["cap:fs.project_only:read".into()]);
        let rt = Runtime::start("pin-map", Some(example_main()), caps, host.clone());
        let rows = rt.call("rows", &json!({}), CALL_TIMEOUT).unwrap();
        assert_eq!(rows["path"], "fw/board.h");
        assert_eq!(rows["rows"].as_array().unwrap().len(), 3);
        let hit = rt.call("pinLookup", &json!({ "signal": "i2s" }), TOOL_TIMEOUT).unwrap();
        let names: Vec<&str> = hit["matches"].as_array().unwrap().iter().map(|m| m["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["PIN_I2S_BCLK", "PIN_I2S_LRCK"]);
    }

    #[test]
    fn refuses_ungranted_capabilities() {
        let host = Arc::new(FakeHost { files: vec![("a.txt".into(), "x".into())], ..Default::default() });
        let src = "function read(){ return mn.fs.read('a.txt') } function net(){ return mn.http.fetch('https://example.com/x') } function ok(){ mn.ui.toast('hi'); mn.storage.set('k', 3); return mn.storage.get('k') }";
        let rt = Runtime::start("t", Some(src.into()), Caps::default(), host.clone());
        let e = rt.call("read", &json!({}), CALL_TIMEOUT).unwrap_err();
        assert!(e.contains("capability cap:fs.project_only:read not granted"), "{e}");
        let e = rt.call("net", &json!({}), CALL_TIMEOUT).unwrap_err();
        assert!(e.contains("cap:net.domains:example.com"), "{e}");
        assert_eq!(rt.call("ok", &json!({}), CALL_TIMEOUT).unwrap(), json!(3));
        assert_eq!(host.ui.lock().unwrap().len(), 1);
    }

    #[test]
    fn net_capability_is_per_host_and_https_only() {
        let caps = Caps::new(&["cap:net.domains:api.example.com".into()]);
        assert!(caps.check_url("https://api.example.com/v1").is_ok());
        assert!(caps.check_url("http://api.example.com/v1").is_err());
        assert!(caps.check_url("https://evil.example.com/").is_err());
        assert!(caps.check_url("https://api.example.com.evil.net/").is_err());
    }

    #[test]
    fn stops_runaway_code_and_memory() {
        let host = Arc::new(FakeHost::default());
        let src = "function spin(){ for(;;){} } function hog(){ const a=[]; for(;;){ a.push(new Array(100000).fill(1)) } } function fine(){ return 'ok' }";
        let rt = Runtime::start("t", Some(src.into()), Caps::default(), host);
        let t0 = Instant::now();
        let e = rt.call("spin", &json!({}), Duration::from_millis(300)).unwrap_err();
        assert!(e.contains("ran longer"), "{e}");
        assert!(t0.elapsed() < Duration::from_secs(3));
        assert!(rt.call("hog", &json!({}), CALL_TIMEOUT).is_err());
        assert_eq!(rt.call("fine", &json!({}), CALL_TIMEOUT).unwrap(), json!("ok"), "the runtime survives both");
    }

    #[test]
    fn plugin_code_cannot_reach_the_native_function_or_eval() {
        let host = Arc::new(FakeHost::default());
        let src = "function probe(){ return [typeof __mn_host, typeof eval, Object.isFrozen(mn)] }";
        let rt = Runtime::start("t", Some(src.into()), Caps::default(), host);
        assert_eq!(rt.call("probe", &json!({}), CALL_TIMEOUT).unwrap(), json!(["undefined", "undefined", true]));
    }

    #[test]
    fn events_and_load_errors() {
        let host = Arc::new(FakeHost::default());
        let rt = Runtime::start("t", Some("function onEvent(t, p){ mn.log(t, p.path) }".into()), Caps::default(), host.clone());
        rt.event("on_file_save", &json!({ "path": "a.md" }));
        let _ = rt.call("onEvent", &json!(null), CALL_TIMEOUT); // barrier: events are processed in order
        assert!(host.logs.lock().unwrap().iter().any(|l| l.contains("on_file_save a.md")), "{:?}", host.logs.lock().unwrap());
        let bad = Runtime::start("t", Some("this is not js".into()), Caps::default(), host);
        assert!(bad.call("x", &json!({}), CALL_TIMEOUT).unwrap_err().contains("main.js"));
    }
}
