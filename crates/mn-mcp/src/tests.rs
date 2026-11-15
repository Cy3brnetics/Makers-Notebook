use crate::audit;
use crate::builtin::*;
use crate::client::McpClient;
use crate::external::{parse_configs, ExternalServers};
use crate::*;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

struct Scripted {
    answer: AtomicBool,
    asked: AtomicUsize,
}
impl Approver for Scripted {
    fn request(&self, _: &ApprovalRequest) -> bool {
        self.asked.fetch_add(1, Ordering::SeqCst);
        self.answer.load(Ordering::SeqCst)
    }
}

struct Fixture {
    gw: Gateway,
    ap: Arc<Scripted>,
    dir: tempfile::TempDir,
    ran: Arc<AtomicUsize>,
}

fn fixture(idle: Duration, answer: bool) -> Fixture {
    let ap = Arc::new(Scripted { answer: AtomicBool::new(answer), asked: AtomicUsize::new(0) });
    let gw = Gateway::with_idle(ap.clone(), idle);
    let dir = tempfile::tempdir().unwrap();
    gw.set_project(Some(dir.path().to_path_buf()));
    let ran = Arc::new(AtomicUsize::new(0));
    let r = ran.clone();
    gw.register(
        ToolSpec::new(
            "set_power_supply",
            "fake actuating tool",
            json!({"type":"object","required":["instrument_id","voltage","current_limit"],"additionalProperties":false,
                   "properties":{"instrument_id":{"type":"string"},"voltage":{"type":"number","minimum":0},
                                 "current_limit":{"type":"number","minimum":0},"output_state":{"type":"boolean"}}}),
            Safety::Actuating,
            move |_| {
                r.fetch_add(1, Ordering::SeqCst);
                Ok(json!({"set": true}))
            },
        )
        .device_arg("instrument_id")
        .limit("voltage", LimitKind::Voltage)
        .limit("current_limit", LimitKind::Current),
    );
    let r = ran.clone();
    gw.register(
        ToolSpec::new("flash", "fake state-changing", json!({"type":"object","properties":{"port":{"type":"string"}}}), Safety::StateChanging, move |_| {
            r.fetch_add(1, Ordering::SeqCst);
            Ok(json!("flashed"))
        })
        .device_arg("port"),
    );
    gw.register(ToolSpec::new("peek", "read", json!({"type":"object"}), Safety::ReadOnly, |_| Ok(json!({"v": 1}))));
    Fixture { gw, ap, dir, ran }
}

fn profile(f: &Fixture, body: Value) {
    let d = f.dir.path().join(".maker/devices");
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("psu.json"), body.to_string()).unwrap();
}

fn psu(v: f64) -> Value {
    json!({"instrument_id":"psu","voltage":v,"current_limit":0.5})
}

fn me() -> Session {
    Session::attended("test")
}

#[test]
fn schema_rejection_runs_no_handler() {
    let f = fixture(DEFAULT_IDLE, true);
    profile(&f, json!({"id":"psu","max_voltage":5.0,"max_current":1.0}));
    for bad in [json!({}), json!({"instrument_id":"psu","voltage":"5","current_limit":1}), json!({"instrument_id":"psu","voltage":-1,"current_limit":1}), json!({"instrument_id":"psu","voltage":1,"current_limit":1,"extra":1})] {
        assert!(matches!(f.gw.call(&me(), "set_power_supply", bad), Err(ToolError::InvalidArgs(_))));
    }
    assert!(matches!(f.gw.call(&me(), "nope", json!({})), Err(ToolError::UnknownTool(_))));
    assert_eq!(f.ran.load(Ordering::SeqCst), 0);
    assert_eq!(f.ap.asked.load(Ordering::SeqCst), 0);
}

#[test]
fn approval_required_scoped_and_remembered() {
    let f = fixture(DEFAULT_IDLE, false);
    assert!(matches!(f.gw.call(&me(), "flash", json!({"port":"/dev/ttyA"})), Err(ToolError::NotApproved(_))));
    assert_eq!(f.ran.load(Ordering::SeqCst), 0);
    f.ap.answer.store(true, Ordering::SeqCst);
    f.gw.call(&me(), "flash", json!({"port":"/dev/ttyA"})).unwrap();
    f.gw.call(&me(), "flash", json!({"port":"/dev/ttyA"})).unwrap();
    assert_eq!(f.ap.asked.load(Ordering::SeqCst), 2, "one decline + one approval; the second call reuses it");
    // A different device needs its own approval.
    f.gw.call(&me(), "flash", json!({"port":"/dev/ttyB"})).unwrap();
    assert_eq!(f.ap.asked.load(Ordering::SeqCst), 3);
    assert_eq!(f.gw.approvals().len(), 2);
    assert_eq!(f.gw.revoke(None, Some("/dev/ttyA")), 1);
    f.ap.answer.store(false, Ordering::SeqCst);
    assert!(f.gw.call(&me(), "flash", json!({"port":"/dev/ttyA"})).is_err());
    // read-only tools never ask
    let asked = f.ap.asked.load(Ordering::SeqCst);
    f.gw.call(&me(), "peek", json!({})).unwrap();
    assert_eq!(f.ap.asked.load(Ordering::SeqCst), asked);
}

#[test]
fn approval_expires_on_idle() {
    let f = fixture(Duration::from_millis(80), true);
    f.gw.call(&me(), "flash", json!({"port":"p"})).unwrap();
    f.gw.call(&me(), "flash", json!({"port":"p"})).unwrap();
    assert_eq!(f.ap.asked.load(Ordering::SeqCst), 1);
    std::thread::sleep(Duration::from_millis(120));
    assert!(f.gw.approvals().is_empty());
    f.gw.call(&me(), "flash", json!({"port":"p"})).unwrap();
    assert_eq!(f.ap.asked.load(Ordering::SeqCst), 2, "expired approval prompts again");
}

#[test]
fn project_switch_revokes_approvals() {
    let f = fixture(DEFAULT_IDLE, true);
    f.gw.call(&me(), "flash", json!({"port":"p"})).unwrap();
    assert_eq!(f.gw.approvals().len(), 1);
    let other = tempfile::tempdir().unwrap();
    f.gw.set_project(Some(other.path().to_path_buf()));
    assert!(f.gw.approvals().is_empty());
    f.gw.call(&me(), "flash", json!({"port":"p"})).unwrap();
    assert_eq!(f.ap.asked.load(Ordering::SeqCst), 2);
}

#[test]
fn unattended_sessions_cannot_change_state_even_when_pre_approved() {
    let f = fixture(DEFAULT_IDLE, true);
    profile(&f, json!({"id":"psu","max_voltage":5.0,"max_current":1.0}));
    f.gw.grant("set_power_supply", Some("psu"));
    f.gw.grant("flash", Some("p"));
    let bot = Session::unattended("schedule");
    assert!(matches!(f.gw.call(&bot, "set_power_supply", psu(3.3)), Err(ToolError::Refused(_))));
    assert!(matches!(f.gw.call(&bot, "flash", json!({"port":"p"})), Err(ToolError::Refused(_))));
    assert_eq!(f.ran.load(Ordering::SeqCst), 0);
    f.gw.call(&bot, "peek", json!({})).unwrap();
    // the same call from an attended session works
    f.gw.call(&me(), "set_power_supply", psu(3.3)).unwrap();
}

#[test]
fn device_profile_limits_and_missing_profile() {
    let f = fixture(DEFAULT_IDLE, true);
    // no profile at all: actuation refused, and the human is never asked
    assert!(matches!(f.gw.call(&me(), "set_power_supply", psu(3.3)), Err(ToolError::Refused(_))));
    assert_eq!(f.ap.asked.load(Ordering::SeqCst), 0);
    profile(&f, json!({"id":"psu","max_voltage":5.0,"max_current":1.0}));
    let e = f.gw.call(&me(), "set_power_supply", psu(32.0)).unwrap_err();
    assert!(matches!(e, ToolError::Refused(ref m) if m.contains("max_voltage")), "{e}");
    assert!(matches!(f.gw.call(&me(), "set_power_supply", json!({"instrument_id":"psu","voltage":3,"current_limit":2})), Err(ToolError::Refused(_))));
    f.gw.call(&me(), "set_power_supply", psu(5.0)).unwrap();
    // profile that omits a ceiling for a controlled quantity fails closed
    profile(&f, json!({"id":"psu","max_voltage":5.0}));
    assert!(matches!(f.gw.call(&me(), "set_power_supply", psu(1.0)), Err(ToolError::Refused(_))));
    // allowed_tools list
    profile(&f, json!({"id":"psu","max_voltage":5.0,"max_current":1.0,"allowed_tools":["other"]}));
    assert!(matches!(f.gw.call(&me(), "set_power_supply", psu(1.0)), Err(ToolError::Refused(_))));
    // malformed profile fails closed
    profile(&f, json!("garbage"));
    assert!(matches!(f.gw.call(&me(), "set_power_supply", psu(1.0)), Err(ToolError::Refused(_))));
    assert_eq!(f.ran.load(Ordering::SeqCst), 1);
}

#[test]
fn audit_log_records_every_decision() {
    let f = fixture(DEFAULT_IDLE, true);
    profile(&f, json!({"id":"psu","max_voltage":5.0,"max_current":1.0}));
    f.gw.call(&me(), "peek", json!({})).unwrap();
    let _ = f.gw.call(&me(), "set_power_supply", psu(32.0));
    f.gw.call(&me(), "set_power_supply", psu(3.0)).unwrap();
    let _ = f.gw.call(&me(), "nope", json!({}));
    let text = std::fs::read_to_string(f.dir.path().join(".maker/ai/tool_audit.jsonl")).unwrap();
    assert!(text.lines().all(|l| serde_json::from_str::<Value>(l).is_ok()));
    let recs = audit::read(f.dir.path(), 100);
    let pairs: Vec<_> = recs.iter().map(|r| (r.tool.as_str(), r.decision.as_str(), r.status.as_str())).collect();
    assert_eq!(
        pairs,
        [
            ("peek", "allowed", "ok"),
            ("set_power_supply", "refused", "not_run"),
            ("set_power_supply", "approved", "pending"),
            ("set_power_supply", "approved", "ok"),
            ("nope", "unknown_tool", "not_run"),
        ]
    );
    assert_eq!(recs[3].device.as_deref(), Some("psu"));
    assert_eq!(f.gw.audit_log(2).len(), 2);
}

#[test]
fn gated_call_without_project_is_refused() {
    let f = fixture(DEFAULT_IDLE, true);
    f.gw.set_project(None);
    assert!(matches!(f.gw.call(&me(), "flash", json!({})), Err(ToolError::Refused(_))));
    assert_eq!(f.ran.load(Ordering::SeqCst), 0);
}

#[test]
fn exports_ai_tool_defs() {
    let f = fixture(DEFAULT_IDLE, true);
    let defs = f.gw.tool_defs();
    assert!(defs.iter().any(|d| d.name == "peek" && d.parameters["type"] == "object"));
}

// ---------------------------------------------------------------- server

fn rpc(gw: &Gateway, lines: &[Value]) -> Vec<Value> {
    let input: String = lines.iter().map(|l| format!("{l}\n")).collect();
    let mut out = Vec::new();
    server::serve(gw, &me(), input.as_bytes(), &mut out).unwrap();
    String::from_utf8(out).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect()
}

#[test]
fn mcp_roundtrip_initialize_list_call() {
    let f = fixture(DEFAULT_IDLE, true);
    let r = rpc(
        &f.gw,
        &[
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"0"}}}),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"peek","arguments":{}}}),
            json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"set_power_supply","arguments":{"voltage":"x"}}}),
            json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"zzz","arguments":{}}}),
            json!({"jsonrpc":"2.0","id":6,"method":"bogus"}),
            json!({"jsonrpc":"2.0","id":7,"method":"ping"}),
        ],
    );
    assert_eq!(r.len(), 7, "the notification gets no reply");
    assert_eq!(r[0]["result"]["protocolVersion"], "2025-06-18");
    assert!(r[0]["result"]["capabilities"]["tools"].is_object());
    let names: Vec<_> = r[1]["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["flash", "peek", "set_power_supply"]);
    assert_eq!(r[1]["result"]["tools"][1]["annotations"]["readOnlyHint"], true);
    assert_eq!(r[2]["result"]["isError"], false);
    assert_eq!(r[2]["result"]["structuredContent"]["v"], 1);
    assert_eq!(r[3]["result"]["isError"], true, "schema failures are in-band tool errors");
    assert_eq!(r[4]["error"]["code"], -32602);
    assert_eq!(r[5]["error"]["code"], -32601);
    assert_eq!(r[6]["result"], json!({}));
    // parse error
    let mut out = Vec::new();
    server::serve(&f.gw, &me(), "{nope\n".as_bytes(), &mut out).unwrap();
    assert!(String::from_utf8(out).unwrap().contains("-32700"));
}

#[test]
fn mcp_state_changing_call_asks_the_approver() {
    let f = fixture(DEFAULT_IDLE, false);
    let r = rpc(&f.gw, &[json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"flash","arguments":{"port":"p"}}})]);
    assert_eq!(r[0]["result"]["isError"], true);
    assert_eq!(f.ap.asked.load(Ordering::SeqCst), 1);
    assert_eq!(f.ran.load(Ordering::SeqCst), 0);
}

#[test]
fn tcp_bridge_requires_the_token() {
    let f = fixture(DEFAULT_IDLE, true);
    let gw = Arc::new(f.gw);
    let ep = net::listen(gw, net::new_token()).unwrap();
    let mut bad = ep.clone();
    bad.token = "wrong".into();
    assert!(net::connect(&bad).is_err());
    let mut s = net::connect(&ep).unwrap();
    use std::io::{BufRead, Write};
    writeln!(s, "{}", json!({"jsonrpc":"2.0","id":1,"method":"ping"})).unwrap();
    let mut line = String::new();
    std::io::BufReader::new(s).read_line(&mut line).unwrap();
    assert!(line.contains("\"result\""));
}

// ---------------------------------------------------------------- client

const FAKE_SERVER: &str = r#"#!/bin/sh
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  [ -z "$id" ] && continue
  case "$line" in
    *'"method":"initialize"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":"2025-06-18","capabilities":{"tools":{}},"serverInfo":{"name":"fake","version":"1"}}}\n' "$id";;
    *'"method":"tools/list"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{"tools":[{"name":"echo","description":"Echo","inputSchema":{"type":"object","required":["text"],"properties":{"text":{"type":"string"}},"additionalProperties":false}},{"name":"status","description":"Status","inputSchema":{"type":"object"}}]}}\n' "$id";;
    *'"method":"tools/call"'*'"name":"echo"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{"content":[{"type":"text","text":"echoed"}],"isError":false}}\n' "$id";;
    *'"method":"tools/call"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{"content":[{"type":"text","text":"idle"}],"isError":false}}\n' "$id";;
    *) printf '{"jsonrpc":"2.0","id":%s,"error":{"code":-32601,"message":"no"}}\n' "$id";;
  esac
done
"#;

#[test]
fn client_lists_and_calls_fake_stdio_server_through_gateway() {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("fake.sh");
    std::fs::write(&script, FAKE_SERVER).unwrap();

    let c = McpClient::spawn_stdio("sh", &[script.to_string_lossy().into_owned()], &[], Duration::from_secs(10)).unwrap();
    assert_eq!(c.list_tools().unwrap().len(), 2);
    assert_eq!(c.call_tool("echo", json!({"text":"x"})).unwrap(), json!("echoed"));
    drop(c);

    let ap = Arc::new(Scripted { answer: AtomicBool::new(false), asked: AtomicUsize::new(0) });
    let gw = Gateway::new(ap.clone());
    gw.set_project(Some(dir.path().to_path_buf()));
    let ai = json!({"mcp_servers":[
        {"name":"fake","command":"sh","args":[script.to_string_lossy()],"read_only_tools":["status"]},
        {"name":"bad__name","command":"x"}, {"name":"http","url":"https://x"}]});
    let (cfgs, bad) = parse_configs(Some(&ai));
    assert_eq!((cfgs.len(), bad.len()), (1, 2));
    let ext = ExternalServers::default();
    ext.configure(&gw, cfgs);
    assert_eq!(ext.status()[0].state, "configured");
    assert!(gw.tools().is_empty(), "configuring must not start anything");
    assert_eq!(ext.connect(&gw, "fake").unwrap(), 2);
    assert_eq!(ext.status()[0].state, "connected");
    let tools = gw.tools();
    let safety = |n: &str| tools.iter().find(|t| t.name == n).unwrap().safety;
    assert_eq!(safety("fake__echo"), Safety::StateChanging);
    assert_eq!(safety("fake__status"), Safety::ReadOnly);
    // read-only external tool: no prompt
    assert_eq!(gw.call(&me(), "fake__status", json!({})).unwrap(), json!("idle"));
    // default class needs approval; declined -> never reaches the server
    assert!(matches!(gw.call(&me(), "fake__echo", json!({"text":"a"})), Err(ToolError::NotApproved(_))));
    // schema from the remote server is enforced locally
    assert!(matches!(gw.call(&me(), "fake__echo", json!({})), Err(ToolError::InvalidArgs(_))));
    ap.answer.store(true, Ordering::SeqCst);
    assert_eq!(gw.call(&me(), "fake__echo", json!({"text":"a"})).unwrap(), json!("echoed"));
    ext.disconnect(&gw, "fake");
    assert!(gw.tools().is_empty());
}

// ---------------------------------------------------------------- builtin tools

struct Host {
    root: std::path::PathBuf,
    tap: SerialTap,
    flashed: Mutex<Vec<String>>,
}
impl ProjectAccess for Host {
    fn project_root(&self) -> Result<std::path::PathBuf, String> {
        Ok(self.root.clone())
    }
    fn privacy_policy(&self) -> Result<mn_privacy::Policy, String> {
        Ok(mn_privacy::Policy::default())
    }
}
impl BenchHost for Host {
    fn serial_capture(&self, req: &SerialRequest) -> Result<Vec<String>, String> {
        let rx = self.tap.subscribe();
        let tap = &self.tap;
        std::thread::scope(|s| {
            s.spawn(|| {
                std::thread::sleep(Duration::from_millis(20));
                for l in ["temp=21", "noise", "temp=22"] {
                    tap.publish(l);
                }
            });
            Ok(collect_lines(&rx, req))
        })
    }
    fn vcs_diff(&self, _: Option<&str>) -> Result<Vec<DiffFile>, String> {
        Ok(vec![DiffFile { path: "a.ino".into(), text: "+ok".into() }, DiffFile { path: ".env".into(), text: "+SECRET=1".into() }])
    }
    fn toolchain_verify(&self) -> Result<Value, String> {
        Ok(json!({"success": true}))
    }
    fn flash_firmware(&self, port: &str, _: Option<&str>) -> Result<Value, String> {
        self.flashed.lock().unwrap().push(port.into());
        Ok(json!({"success": true}))
    }
}

#[test]
fn builtin_tools() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.ino"), "void setup(){}").unwrap();
    std::fs::write(dir.path().join(".env"), "KEY=secret").unwrap();
    std::fs::write(dir.path().join("n.md"), "#encrypted\nhi").unwrap();
    std::fs::create_dir(dir.path().join("sub")).unwrap();
    std::fs::write(dir.path().join("sub/b.ino"), "x").unwrap();
    let host = Arc::new(Host { root: dir.path().to_path_buf(), tap: SerialTap::default(), flashed: Mutex::default() });
    let ap = Arc::new(Scripted { answer: AtomicBool::new(true), asked: AtomicUsize::new(0) });
    let gw = Gateway::new(ap.clone());
    gw.set_project(Some(dir.path().to_path_buf()));
    register_all(&gw, host.clone());

    assert_eq!(gw.call(&me(), "read_project_file", json!({"path":"a.ino"})).unwrap()["text"], "void setup(){}");
    for p in [".env", "n.md", "../x", "sub/../../x"] {
        assert!(gw.call(&me(), "read_project_file", json!({"path":p})).is_err(), "{p}");
    }
    let l = gw.call(&me(), "list_project_files", json!({"glob":"**/*"})).unwrap();
    let files: Vec<_> = l["files"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
    assert!(files.contains(&"a.ino") && files.contains(&"sub/b.ino") && !files.contains(&".env"), "{files:?}");
    let d = gw.call(&me(), "get_vcs_diff", json!({})).unwrap();
    assert!(d["diff"].as_str().unwrap().contains("+ok") && !d["diff"].as_str().unwrap().contains("SECRET"));
    assert_eq!(d["files_omitted_by_privacy_policy"], 1);
    assert!(gw.call(&me(), "get_vcs_diff", json!({"path":".env"})).is_err());

    let s = gw.call(&me(), "read_serial_stream", json!({"port":"/dev/x","duration_ms":300,"filter_regex":"^temp"})).unwrap();
    assert_eq!(s["lines"], json!(["temp=21", "temp=22"]));
    for bad in [json!({"port":"p","duration_ms":10001}), json!({"port":"p","duration_ms":0}), json!({"port":"p"}), json!({"port":"p","duration_ms":5,"filter_regex":"("})] {
        assert!(matches!(gw.call(&me(), "read_serial_stream", bad), Err(ToolError::InvalidArgs(_))));
    }
    assert_eq!(ap.asked.load(Ordering::SeqCst), 0, "read-only tools never prompt");

    gw.call(&me(), "run_toolchain_verify", json!({})).unwrap();
    gw.call(&me(), "flash_firmware_binary", json!({"port":"/dev/ttyUSB0"})).unwrap();
    assert_eq!(ap.asked.load(Ordering::SeqCst), 1);
    assert_eq!(host.flashed.lock().unwrap().as_slice(), ["/dev/ttyUSB0"]);
    let bot = Session::unattended("flow");
    assert!(gw.call(&bot, "flash_firmware_binary", json!({"port":"/dev/ttyUSB0"})).is_err());
    assert_eq!(host.flashed.lock().unwrap().len(), 1);
}
