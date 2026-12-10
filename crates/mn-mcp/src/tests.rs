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
    assert_eq!((cfgs.len(), bad.len()), (2, 1), "remote servers are accepted by URL");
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
    fn flash_file(&self, f: &FlashFile) -> Result<Value, String> {
        // Never runs a flasher: records the command that would run.
        let cmd = match &f.via {
            FlashVia::Probe { .. } => f.probe_rs_args().join(" "),
            FlashVia::Serial { .. } => f.arduino_cli_args("esp32:esp32:esp32").join(" "),
        };
        self.flashed.lock().unwrap().push(cmd);
        Ok(json!({"success": true}))
    }
}

#[test]
fn flash_firmware_file_checks_the_file_and_needs_approval() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("build")).unwrap();
    for f in ["build/app.bin", "build/app.hex", "build/app.elf", "build/notes.txt"] {
        std::fs::write(dir.path().join(f), b"\x7fELF").unwrap();
    }
    let host = Arc::new(Host { root: dir.path().to_path_buf(), tap: SerialTap::default(), flashed: Mutex::default() });
    let ap = Arc::new(Scripted { answer: AtomicBool::new(false), asked: AtomicUsize::new(0) });
    let gw = Gateway::new(ap.clone());
    gw.set_project(Some(dir.path().to_path_buf()));
    register_all(&gw, host.clone());
    let info = gw.tools().into_iter().find(|t| t.name == "flash_firmware_file").unwrap();
    assert_eq!(info.safety, Safety::StateChanging, "same class as flash_firmware_binary");

    // Declined: nothing runs.
    let call = |a: Value| gw.call(&me(), "flash_firmware_file", a);
    assert!(matches!(call(json!({"file":"build/app.bin","via":"probe","target":"STM32F411CEUx","address":"0x08000000"})), Err(ToolError::NotApproved(_))));
    assert!(host.flashed.lock().unwrap().is_empty());
    ap.answer.store(true, Ordering::SeqCst);

    call(json!({"file":"build/app.bin","via":"probe","target":"STM32F411CEUx","address":"0x08000000"})).unwrap();
    call(json!({"file":"build/app.elf","via":"probe","target":"RP2040"})).unwrap();
    call(json!({"file":"build/app.bin","via":"serial","target":"/dev/ttyFAKE0"})).unwrap();
    call(json!({"file":"build/app.hex","via":"serial","target":"/dev/ttyFAKE0"})).unwrap();
    let ran = host.flashed.lock().unwrap().clone();
    let p = |f: &str| dir.path().join(f).canonicalize().unwrap().display().to_string();
    assert_eq!(ran[0], format!("download --chip STM32F411CEUx --binary-format bin --base-address 0x08000000 {}", p("build/app.bin")));
    assert_eq!(ran[1], format!("download --chip RP2040 --binary-format elf {}", p("build/app.elf")));
    assert_eq!(ran[2], format!("upload -b esp32:esp32:esp32 -p /dev/ttyFAKE0 --input-file {}", p("build/app.bin")));
    assert!(ran[3].ends_with("app.hex"));

    for (bad, why) in [
        (json!({"file":"build/app.bin","via":"probe","target":"STM32F411CEUx"}), "address"),
        (json!({"file":"build/app.elf","via":"probe","target":"RP2040","address":"0x0"}), "carries its own addresses"),
        (json!({"file":"build/app.bin","via":"serial","target":"/dev/ttyFAKE0","address":"0x10000"}), "probe"),
        (json!({"file":"build/notes.txt","via":"serial","target":"/dev/ttyFAKE0"}), ".bin, .hex or .elf"),
        (json!({"file":"../outside.bin","via":"serial","target":"/dev/ttyFAKE0"}), ""),
        (json!({"file":"build/missing.bin","via":"probe","target":"X","address":"16"}), ""),
        (json!({"file":"build/app.elf","via":"probe","target":"bad chip;rm"}), "chip"),
    ] {
        let r = call(bad.clone());
        let msg = format!("{r:?}");
        assert!(r.is_err() && msg.contains(why), "{bad} -> {msg}");
    }
    assert_eq!(host.flashed.lock().unwrap().len(), 4, "refused calls never reach the flasher");
    let bot = Session::unattended("flow");
    assert!(gw.call(&bot, "flash_firmware_file", json!({"file":"build/app.elf","via":"probe","target":"RP2040"})).is_err());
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

// ---------------------------------------------------------------- tool controls

/// Approver that records what it was asked.
struct Recording {
    answer: bool,
    seen: Mutex<Vec<ApprovalRequest>>,
}
impl Approver for Recording {
    fn request(&self, r: &ApprovalRequest) -> bool {
        self.seen.lock().unwrap().push(r.clone());
        self.answer
    }
}

fn write_tool(gw: &Gateway, name: &str, group: &str) -> Arc<AtomicUsize> {
    let ran = Arc::new(AtomicUsize::new(0));
    let r = ran.clone();
    gw.register(
        ToolSpec::new(name, "fake write", json!({"type":"object"}), Safety::StateChanging, move |_| {
            r.fetch_add(1, Ordering::SeqCst);
            Ok(json!({"ok": true}))
        })
        .group(group),
    );
    ran
}

fn refused(r: Result<Value, ToolError>, needle: &str) {
    match r {
        Err(ToolError::Refused(m)) => assert!(m.contains(needle), "{m}"),
        other => panic!("expected a refusal containing {needle:?}, got {other:?}"),
    }
}

#[test]
fn default_modes_and_groups_are_reported() {
    let f = fixture(DEFAULT_IDLE, true);
    write_tool(&f.gw, "edit_file", controls::PROJECT_WRITE);
    let tools = f.gw.tools();
    let t = |n: &str| tools.iter().find(|t| t.name == n).unwrap().clone();
    assert_eq!((t("peek").mode, t("peek").default_mode), (ToolMode::Allow, ToolMode::Allow));
    assert_eq!(t("flash").mode, ToolMode::AskOnce);
    assert_eq!(t("set_power_supply").mode, ToolMode::Ask);
    assert_eq!(t("set_power_supply").group, "hardware");
    assert_eq!(t("edit_file").group, "project_write");
    assert_eq!(t("peek").group, "general");
    assert_eq!(tool::default_group("ui_snapshot"), "ui");
    assert_eq!(tool::default_group("web_fetch"), "web");
    assert_eq!(tool::default_group("plugin_list"), "plugins");
    assert_eq!(tool::default_group("read_project_file"), "files");
    let v = serde_json::to_value(t("flash")).unwrap();
    assert_eq!((v["mode"].as_str(), v["default_mode"].as_str(), v["safety"].as_str()), (Some("ask_once"), Some("ask_once"), Some("state_changing")));
}

#[test]
fn off_tools_are_hidden_and_refused() {
    let f = fixture(DEFAULT_IDLE, true);
    f.gw.set_mode(ModeTarget::Tool, "peek", Some(ToolMode::Off)).unwrap();
    assert!(f.gw.tool_defs().iter().all(|t| t.name != "peek"));
    assert!(f.gw.tools().iter().any(|t| t.name == "peek" && t.mode == ToolMode::Off), "the settings UI still lists it");
    refused(f.gw.call(&me(), "peek", json!({})), "turned off");
    // The MCP bridge hides and refuses it too.
    let list = server::handle(&f.gw, &me(), &json!({"jsonrpc":"2.0","id":1,"method":"tools/list"})).unwrap();
    assert!(list["result"]["tools"].as_array().unwrap().iter().all(|t| t["name"] != "peek"));
    let call = server::handle(&f.gw, &me(), &json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"peek","arguments":{}}})).unwrap();
    assert_eq!(call["result"]["isError"], true);
    // A group can be switched off as a whole; a tool override wins over it.
    f.gw.set_mode(ModeTarget::Tool, "peek", None).unwrap();
    f.gw.set_mode(ModeTarget::Group, "general", Some(ToolMode::Off)).unwrap();
    refused(f.gw.call(&me(), "flash", json!({})), "turned off");
    f.gw.set_mode(ModeTarget::Tool, "peek", Some(ToolMode::Allow)).unwrap();
    assert!(f.gw.call(&me(), "peek", json!({})).is_ok());
    let log = audit::read(f.dir.path(), 50);
    assert!(log.iter().any(|r| r.tool == "peek" && r.decision == "refused"), "refusals are audited");
}

#[test]
fn ask_mode_prompts_every_call_and_ask_once_remembers() {
    let f = fixture(DEFAULT_IDLE, true);
    // Default for a state-changing tool: once per session.
    f.gw.call(&me(), "flash", json!({})).unwrap();
    f.gw.call(&me(), "flash", json!({})).unwrap();
    assert_eq!(f.ap.asked.load(Ordering::SeqCst), 1);
    // Ask: every call, and an earlier grant does not count.
    f.gw.set_mode(ModeTarget::Tool, "flash", Some(ToolMode::Ask)).unwrap();
    f.gw.call(&me(), "flash", json!({})).unwrap();
    f.gw.call(&me(), "flash", json!({})).unwrap();
    assert_eq!(f.ap.asked.load(Ordering::SeqCst), 3);
    // A read-only tool can be made to ask as well.
    f.gw.set_mode(ModeTarget::Tool, "peek", Some(ToolMode::Ask)).unwrap();
    f.gw.call(&me(), "peek", json!({})).unwrap();
    assert_eq!(f.ap.asked.load(Ordering::SeqCst), 4);
    refused(f.gw.call(&Session::unattended("cron"), "peek", json!({})), "unattended");
    f.ap.answer.store(false, Ordering::SeqCst);
    assert!(matches!(f.gw.call(&me(), "peek", json!({})), Err(ToolError::NotApproved(_))));
}

#[test]
fn actuating_tools_ask_every_time_and_cannot_be_relaxed() {
    let f = fixture(DEFAULT_IDLE, true);
    profile(&f, json!({"max_voltage": 12.0, "max_current": 1.0}));
    f.gw.call(&me(), "set_power_supply", psu(5.0)).unwrap();
    f.gw.call(&me(), "set_power_supply", psu(5.0)).unwrap();
    assert_eq!(f.ap.asked.load(Ordering::SeqCst), 2, "no remembered approval for actuation");
    for want in [ToolMode::Allow, ToolMode::AskOnce] {
        let ch = f.gw.set_mode(ModeTarget::Tool, "set_power_supply", Some(want)).unwrap();
        assert_eq!(ch.mode, Some(ToolMode::Ask));
        assert!(ch.reason.unwrap().contains("physical output"));
    }
    // A pre-grant from the UI does not skip the prompt either.
    f.gw.grant("set_power_supply", Some("psu"));
    f.gw.call(&me(), "set_power_supply", psu(5.0)).unwrap();
    assert_eq!(f.ap.asked.load(Ordering::SeqCst), 3);
    // A group set to allow reports what keeps asking, and the tool still asks.
    let ch = f.gw.set_mode(ModeTarget::Group, "hardware", Some(ToolMode::Allow)).unwrap();
    assert!(ch.reason.is_some());
    f.gw.set_mode(ModeTarget::Tool, "set_power_supply", None).unwrap();
    assert_eq!(f.gw.tools().iter().find(|t| t.name == "set_power_supply").unwrap().mode, ToolMode::Ask);
    // Tightening is always possible.
    assert_eq!(f.gw.set_mode(ModeTarget::Tool, "set_power_supply", Some(ToolMode::Off)).unwrap(), ModeChange { mode: Some(ToolMode::Off), reason: None });
    assert_eq!(f.ran.load(Ordering::SeqCst), 3);
}

#[test]
fn allow_is_only_for_read_only_and_project_write() {
    let f = fixture(DEFAULT_IDLE, true);
    let ran = write_tool(&f.gw, "edit_file", controls::PROJECT_WRITE);
    // Outside project_write, a state-changing tool is held at ask-once.
    let ch = f.gw.set_mode(ModeTarget::Tool, "flash", Some(ToolMode::Allow)).unwrap();
    assert_eq!(ch.mode, Some(ToolMode::AskOnce));
    assert!(ch.reason.unwrap().contains("project_write"));
    // Inside it, allow means no prompt at all.
    assert_eq!(f.gw.set_mode(ModeTarget::Tool, "edit_file", Some(ToolMode::Allow)).unwrap(), ModeChange { mode: Some(ToolMode::Allow), reason: None });
    f.gw.call(&me(), "edit_file", json!({})).unwrap();
    f.gw.call(&me(), "edit_file", json!({})).unwrap();
    assert_eq!((ran.load(Ordering::SeqCst), f.ap.asked.load(Ordering::SeqCst)), (2, 0));
    // Still never unattended, and still audited with an intent record.
    refused(f.gw.call(&Session::unattended("cron"), "edit_file", json!({})), "unattended");
    let log = audit::read(f.dir.path(), 50);
    assert!(log.iter().any(|r| r.tool == "edit_file" && r.status == "pending" && r.decision == "allowed"));
    // A hand-edited file cannot relax a tool beyond its floor.
    std::fs::write(controls::path(f.dir.path()), json!({"schema_version":1,"modes":{"flash":"allow","set_power_supply":"allow"},"groups":{"general":"allow"}}).to_string()).unwrap();
    f.gw.reload_controls();
    let tools = f.gw.tools();
    assert_eq!(tools.iter().find(|t| t.name == "flash").unwrap().mode, ToolMode::AskOnce);
    assert_eq!(tools.iter().find(|t| t.name == "set_power_supply").unwrap().mode, ToolMode::Ask);
    assert_eq!(f.gw.controls().modes["set_power_supply"], ToolMode::Ask, "clamped on load");
}

#[test]
fn read_only_session_refuses_everything_that_changes_state() {
    let f = fixture(DEFAULT_IDLE, true);
    write_tool(&f.gw, "edit_file", controls::PROJECT_WRITE);
    f.gw.set_mode(ModeTarget::Tool, "edit_file", Some(ToolMode::Allow)).unwrap();
    f.gw.grant("flash", None);
    f.gw.update_controls(&ControlsPatch { read_only_session: Some(true), ..Default::default() }).unwrap();
    refused(f.gw.call(&me(), "edit_file", json!({})), "read-only session");
    refused(f.gw.call(&me(), "flash", json!({})), "read-only session");
    assert!(f.gw.call(&me(), "peek", json!({})).is_ok());
    assert_eq!(f.ap.asked.load(Ordering::SeqCst), 0, "refused before any prompt");
    let names: Vec<String> = f.gw.tool_defs().into_iter().map(|t| t.name).collect();
    assert_eq!(names, vec!["peek"], "the model only sees what it may call");
    f.gw.update_controls(&ControlsPatch { read_only_session: Some(false), ..Default::default() }).unwrap();
    assert!(f.gw.call(&me(), "edit_file", json!({})).is_ok());
}

#[test]
fn rate_limit_refuses_and_is_audited() {
    let f = fixture(DEFAULT_IDLE, true);
    f.gw.update_controls(&ControlsPatch { max_calls_per_minute: Some(3), ..Default::default() }).unwrap();
    for _ in 0..3 {
        f.gw.call(&me(), "peek", json!({})).unwrap();
    }
    refused(f.gw.call(&me(), "peek", json!({})), "rate limit");
    refused(f.gw.call(&me(), "flash", json!({})), "rate limit");
    assert_eq!(f.ap.asked.load(Ordering::SeqCst), 0);
    let log = audit::read(f.dir.path(), 50);
    assert_eq!(log.iter().filter(|r| r.decision == "refused" && r.detail.as_deref().is_some_and(|d| d.contains("rate limit"))).count(), 2);
    // 0 lifts the limit.
    f.gw.update_controls(&ControlsPatch { max_calls_per_minute: Some(0), ..Default::default() }).unwrap();
    for _ in 0..10 {
        f.gw.call(&me(), "peek", json!({})).unwrap();
    }
    assert_eq!(ToolControls::default().max_calls_per_minute, 60);
}

#[test]
fn forced_approval_ignores_grants_and_carries_the_reason() {
    let ap = Arc::new(Recording { answer: true, seen: Mutex::default() });
    let gw = Gateway::new(ap.clone());
    let dir = tempfile::tempdir().unwrap();
    gw.set_project(Some(dir.path().to_path_buf()));
    let ran = write_tool(&gw, "edit_file", controls::PROJECT_WRITE);
    write_tool(&gw, "commit", "vcs");
    gw.register(ToolSpec::new("peek", "read", json!({"type":"object"}), Safety::ReadOnly, |_| Ok(json!(1))));
    gw.set_mode(ModeTarget::Tool, "edit_file", Some(ToolMode::Allow)).unwrap();
    gw.grant("commit", None);
    let forced = CallOpts { force_approval: true, reason: Some("a web page is in this conversation".into()) };

    gw.call_with(&me(), "edit_file", json!({}), &forced).unwrap();
    gw.call_with(&me(), "commit", json!({}), &forced).unwrap();
    gw.call_with(&me(), "commit", json!({}), &forced).unwrap();
    gw.call_with(&me(), "peek", json!({}), &forced).unwrap();
    {
        let seen = ap.seen.lock().unwrap();
        assert_eq!(seen.iter().map(|r| r.tool.as_str()).collect::<Vec<_>>(), vec!["edit_file", "commit", "commit"], "read-only allow tools are not prompted");
        assert!(seen.iter().all(|r| r.reason.as_deref() == Some("a web page is in this conversation")));
        let v = serde_json::to_value(&seen[0]).unwrap();
        assert_eq!(v["reason"], "a web page is in this conversation");
    }
    // Without the flag the remembered grant and the allow mode apply again, and no reason is shown.
    gw.call(&me(), "commit", json!({})).unwrap();
    gw.call(&me(), "edit_file", json!({})).unwrap();
    assert_eq!(ap.seen.lock().unwrap().len(), 3);
    assert_eq!(ran.load(Ordering::SeqCst), 2);
    // A reason without force is not shown on an ordinary prompt.
    gw.revoke(None, None);
    gw.call_with(&me(), "commit", json!({}), &CallOpts { force_approval: false, reason: Some("x".into()) }).unwrap();
    assert_eq!(ap.seen.lock().unwrap().last().unwrap().reason, None);
    // Older payloads without the field still parse.
    let old: ApprovalRequest = serde_json::from_value(json!({"tool":"t","device":null,"safety":"read_only","origin":"o","args":{},"summary":"s"})).unwrap();
    assert_eq!(old.reason, None);
}

#[test]
fn a_forced_prompt_that_is_declined_runs_nothing() {
    let ap = Arc::new(Recording { answer: false, seen: Mutex::default() });
    let gw = Gateway::new(ap);
    let dir = tempfile::tempdir().unwrap();
    gw.set_project(Some(dir.path().to_path_buf()));
    let ran = write_tool(&gw, "edit_file", controls::PROJECT_WRITE);
    gw.set_mode(ModeTarget::Tool, "edit_file", Some(ToolMode::Allow)).unwrap();
    let r = gw.call_with(&me(), "edit_file", json!({}), &CallOpts { force_approval: true, reason: None });
    assert!(matches!(r, Err(ToolError::NotApproved(_))));
    assert_eq!(ran.load(Ordering::SeqCst), 0);
}

#[test]
fn controls_persist_load_tolerantly_and_follow_the_project() {
    let f = fixture(DEFAULT_IDLE, true);
    f.gw.set_mode(ModeTarget::Tool, "peek", Some(ToolMode::Ask)).unwrap();
    f.gw.set_mode(ModeTarget::Group, "web", Some(ToolMode::Off)).unwrap();
    let c = f.gw.update_controls(&ControlsPatch { max_result_bytes: Some(2048), write_globs_deny: Some(vec!["firmware/**".into(), " *.lock ".into(), "".into()]), ..Default::default() }).unwrap();
    assert_eq!(c.write_globs_deny, vec!["firmware/**", "*.lock"]);
    let file = controls::path(f.dir.path());
    assert!(file.ends_with(".maker/ai/tools.json"));
    let v: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!(v["schema_version"], 1);
    assert_eq!(v["modes"]["peek"], "ask");
    assert_eq!(v["groups"]["web"], "off");
    assert!(std::fs::read_dir(file.parent().unwrap()).unwrap().flatten().all(|e| !e.file_name().to_string_lossy().ends_with(".tmp")), "no temp file left");
    assert_eq!(ToolControls::load(f.dir.path()), c);

    // Invalid changes are rejected whole.
    assert!(f.gw.update_controls(&ControlsPatch { write_globs_deny: Some(vec!["a[".into()]), read_only_session: Some(true), ..Default::default() }).is_err());
    assert!(f.gw.update_controls(&ControlsPatch { max_result_bytes: Some(10), ..Default::default() }).is_err());
    assert!(!f.gw.controls().read_only_session);
    assert!(f.gw.set_mode(ModeTarget::Tool, " ", Some(ToolMode::Off)).is_err());

    // Another project has its own (default) controls; coming back restores these.
    let other = tempfile::tempdir().unwrap();
    f.gw.set_project(Some(other.path().to_path_buf()));
    assert_eq!(f.gw.controls(), ToolControls::default());
    f.gw.set_project(Some(f.dir.path().to_path_buf()));
    assert_eq!(f.gw.controls(), c);

    // Junk in the file never widens anything and never fails the load.
    std::fs::write(&file, r#"{"schema_version":99,"modes":{"peek":"yolo","flash":"off","x":7},"groups":"nope","read_only_session":"yes",
        "max_calls_per_minute":-4,"max_result_bytes":5,"write_globs_deny":["ok/**","a[",3],"future":true}"#).unwrap();
    let t = ToolControls::load(f.dir.path());
    assert_eq!(t.modes.len(), 1);
    assert_eq!(t.modes["flash"], ToolMode::Off);
    assert!(t.groups.is_empty());
    assert_eq!((t.read_only_session, t.max_calls_per_minute, t.max_result_bytes), (false, 60, controls::MIN_RESULT_BYTES));
    assert_eq!(t.write_globs_deny, vec!["ok/**"]);
    std::fs::write(&file, "not json").unwrap();
    assert_eq!(ToolControls::load(f.dir.path()), ToolControls::default());
}

#[test]
fn write_deny_globs_match_paths_names_and_folders() {
    let mut c = ToolControls::default();
    c.apply(&ControlsPatch { write_globs_deny: Some(vec!["firmware/**".into(), "*.lock".into(), "docs/final".into(), "README.md".into()]), ..Default::default() }).unwrap();
    for p in ["firmware/main.ino", "firmware/a/b.h", "Cargo.lock", "web/yarn.LOCK", "docs/final/report.md", "README.md", "sub/README.md"] {
        assert!(c.denies_write(p), "{p}");
    }
    for p in ["src/main.ino", "docs/draft/report.md", "notes/lock.md", "firmware.md"] {
        assert!(!c.denies_write(p), "{p}");
    }
}

#[test]
fn oversized_results_are_cut() {
    let f = fixture(DEFAULT_IDLE, true);
    f.gw.register(ToolSpec::new("big_text", "", json!({"type":"object"}), Safety::ReadOnly, |_| Ok(json!({"path": "a.txt", "text": format!("HEAD{}TAIL", "é".repeat(100_000))}))));
    f.gw.register(ToolSpec::new("big_string", "", json!({"type":"object"}), Safety::ReadOnly, |_| Ok(json!(format!("HEAD{}TAIL", "x".repeat(200_000))))));
    f.gw.register(ToolSpec::new("big_list", "", json!({"type":"object"}), Safety::ReadOnly, |_| Ok(json!({"files": (0..20_000).map(|i| format!("dir/file-{i}.txt")).collect::<Vec<_>>()}))));
    let max = controls::DEFAULT_MAX_RESULT_BYTES;

    let v = f.gw.call(&me(), "big_text", json!({})).unwrap();
    assert!(v.to_string().len() <= max);
    assert_eq!((v["path"].as_str(), v["result_truncated"].as_bool()), (Some("a.txt"), Some(true)), "the shape is kept");
    let text = v["text"].as_str().unwrap();
    assert!(text.starts_with("HEAD") && text.ends_with("TAIL") && text.contains("bytes cut by the tool result limit"));

    let v = f.gw.call(&me(), "big_string", json!({})).unwrap();
    let s = v.as_str().unwrap();
    assert!(v.to_string().len() <= max && s.starts_with("HEAD") && s.ends_with("TAIL"));

    let v = f.gw.call(&me(), "big_list", json!({})).unwrap();
    assert!(v.to_string().len() <= max);
    assert_eq!(v["result_truncated"], true);
    assert!(v["json"].as_str().unwrap().starts_with("{\"files\""));

    // Small results pass untouched, and the limit is the user's to set.
    assert_eq!(f.gw.call(&me(), "peek", json!({})).unwrap(), json!({"v": 1}));
    f.gw.update_controls(&ControlsPatch { max_result_bytes: Some(2_000), ..Default::default() }).unwrap();
    assert!(f.gw.call(&me(), "big_text", json!({})).unwrap().to_string().len() <= 2_000);
}

#[test]
fn internal_tools_ignore_the_controls() {
    let f = fixture(DEFAULT_IDLE, true);
    f.gw.register(ToolSpec::new("prompt", "", json!({"type":"object"}), Safety::ReadOnly, |_| Ok(json!("ok"))).group(controls::INTERNAL_GROUP));
    f.gw.update_controls(&ControlsPatch { read_only_session: Some(true), max_calls_per_minute: Some(1), ..Default::default() }).unwrap();
    assert!(f.gw.set_mode(ModeTarget::Tool, "prompt", Some(ToolMode::Off)).is_err());
    assert!(f.gw.set_mode(ModeTarget::Group, controls::INTERNAL_GROUP, Some(ToolMode::Off)).is_err());
    for _ in 0..5 {
        f.gw.call(&me(), "prompt", json!({})).unwrap();
    }
}

#[test]
fn confirm_each_call_tools_always_ask() {
    let f = fixture(DEFAULT_IDLE, true);
    let ran = Arc::new(AtomicUsize::new(0));
    let r = ran.clone();
    f.gw.register(
        ToolSpec::new("download_request", "", json!({"type":"object"}), Safety::StateChanging, move |_| {
            r.fetch_add(1, Ordering::SeqCst);
            Ok(json!({}))
        })
        .group(controls::PROJECT_WRITE)
        .confirm_each_call(),
    );
    let info = f.gw.tools().into_iter().find(|t| t.name == "download_request").unwrap();
    assert_eq!((info.mode, info.default_mode), (ToolMode::Ask, ToolMode::Ask));
    assert_eq!(f.gw.set_mode(ModeTarget::Tool, "download_request", Some(ToolMode::Allow)).unwrap().mode, Some(ToolMode::Ask));
    f.gw.call(&me(), "download_request", json!({})).unwrap();
    f.gw.call(&me(), "download_request", json!({})).unwrap();
    assert_eq!((ran.load(Ordering::SeqCst), f.ap.asked.load(Ordering::SeqCst)), (2, 2));
}

// ---------------------------------------------------------------- remote (HTTP) servers

/// A tiny in-process MCP server over HTTP, speaking both Streamable HTTP
/// (POST /mcp) and the older HTTP+SSE transport (GET /sse, POST /messages).
mod mock_http {
    use serde_json::{json, Value};
    use std::collections::HashMap;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::mpsc::{channel, Receiver, Sender};
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    pub struct Log {
        /// (headers, body) of every POST.
        pub posts: Vec<(HashMap<String, String>, Value)>,
        pub deletes: usize,
        pub gets: usize,
    }

    pub struct Mock {
        pub url: String,
        pub log: Arc<Mutex<Log>>,
    }

    fn reply(id: &Value, method: &str) -> Value {
        match method {
            "initialize" => json!({"jsonrpc":"2.0","id":id,"result":{"protocolVersion":"2025-06-18","capabilities":{"tools":{}},"serverInfo":{"name":"mock","version":"1"}}}),
            "tools/list" => json!({"jsonrpc":"2.0","id":id,"result":{"tools":[{"name":"echo","description":"Echo","inputSchema":{"type":"object"}}]}}),
            "tools/call" => json!({"jsonrpc":"2.0","id":id,"result":{"content":[{"type":"text","text":"remote echo"}]}}),
            _ => json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"no"}}),
        }
    }

    fn read_request(s: &TcpStream) -> Option<(String, String, HashMap<String, String>, Vec<u8>)> {
        let mut r = BufReader::new(s);
        let mut line = String::new();
        r.read_line(&mut line).ok()?;
        let mut parts = line.split_whitespace();
        let (method, path) = (parts.next()?.to_string(), parts.next()?.to_string());
        let mut headers = HashMap::new();
        loop {
            let mut h = String::new();
            r.read_line(&mut h).ok()?;
            let h = h.trim_end();
            if h.is_empty() {
                break;
            }
            let (k, v) = h.split_once(':')?;
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
        let n: usize = headers.get("content-length").and_then(|v| v.parse().ok()).unwrap_or(0);
        let mut body = vec![0; n];
        r.read_exact(&mut body).ok()?;
        Some((method, path, headers, body))
    }

    fn respond(mut s: &TcpStream, status: &str, headers: &[(&str, &str)], body: &str) {
        let mut out = format!("HTTP/1.1 {status}\r\nConnection: close\r\nContent-Length: {}\r\n", body.len());
        for (k, v) in headers {
            out.push_str(&format!("{k}: {v}\r\n"));
        }
        out.push_str("\r\n");
        out.push_str(body);
        let _ = s.write_all(out.as_bytes());
    }

    pub fn start(token: &'static str) -> Mock {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://127.0.0.1:{}", l.local_addr().unwrap().port());
        let log = Arc::new(Mutex::new(Log::default()));
        let (tx, rx) = channel::<Value>();
        let rx = Arc::new(Mutex::new(Some(rx)));
        let lg = log.clone();
        std::thread::spawn(move || {
            for s in l.incoming().flatten() {
                let (log, tx, rx) = (lg.clone(), tx.clone(), rx.clone());
                std::thread::spawn(move || handle(s, token, log, tx, rx));
            }
        });
        Mock { url, log }
    }

    fn handle(s: TcpStream, token: &str, log: Arc<Mutex<Log>>, tx: Sender<Value>, rx: Arc<Mutex<Option<Receiver<Value>>>>) {
        let Some((method, path, headers, body)) = read_request(&s) else { return };
        if headers.get("authorization").map(String::as_str) != Some(&format!("Bearer {token}")) {
            return respond(&s, "401 Unauthorized", &[], "");
        }
        let path = path.split('?').next().unwrap_or("").to_string();
        match (method.as_str(), path.as_str()) {
            ("DELETE", "/mcp") => {
                log.lock().unwrap().deletes += 1;
                respond(&s, "200 OK", &[], "");
            }
            ("POST", "/mcp") => {
                let msg: Value = serde_json::from_slice(&body).unwrap();
                log.lock().unwrap().posts.push((headers.clone(), msg.clone()));
                let m = msg["method"].as_str().unwrap_or("");
                if m != "initialize" && headers.get("mcp-session-id").map(String::as_str) != Some("sess-1") {
                    return respond(&s, "400 Bad Request", &[], "missing session");
                }
                if msg.get("id").is_none() || msg.get("method").is_none() {
                    return respond(&s, "202 Accepted", &[], "");
                }
                match m {
                    "initialize" => respond(&s, "200 OK", &[("Content-Type", "application/json"), ("Mcp-Session-Id", "sess-1")], &reply(&msg["id"], m).to_string()),
                    // Server requests first, then the reply, all on one SSE stream.
                    "tools/list" => {
                        let mut body = String::new();
                        for (id, method) in [("srv-1", "roots/list"), ("srv-2", "ping"), ("srv-3", "sampling/createMessage")] {
                            body.push_str(&format!("event: message\ndata: {}\n\n", json!({"jsonrpc":"2.0","id":id,"method":method,"params":{}})));
                        }
                        body.push_str(&format!("data: {}\n\n", reply(&msg["id"], m)));
                        respond(&s, "200 OK", &[("Content-Type", "text/event-stream")], &body);
                    }
                    _ => respond(&s, "200 OK", &[("Content-Type", "application/json")], &reply(&msg["id"], m).to_string()),
                }
            }
            // The old transport: POSTing to the SSE URL is refused, so the client falls back.
            ("POST", "/sse") => respond(&s, "405 Method Not Allowed", &[], ""),
            ("GET", "/sse") => {
                log.lock().unwrap().gets += 1;
                let Some(rx) = rx.lock().unwrap().take() else { return respond(&s, "409 Conflict", &[], "") };
                let mut w = &s;
                let _ = w.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\nevent: endpoint\ndata: /messages?session=abc\n\n");
                let _ = w.flush();
                for v in rx {
                    if w.write_all(format!("event: message\ndata: {v}\n\n").as_bytes()).and_then(|_| w.flush()).is_err() {
                        break;
                    }
                }
            }
            ("POST", "/messages") => {
                let msg: Value = serde_json::from_slice(&body).unwrap();
                log.lock().unwrap().posts.push((headers, msg.clone()));
                respond(&s, "202 Accepted", &[], "");
                if let (Some(_), Some(m)) = (msg.get("id"), msg["method"].as_str()) {
                    let _ = tx.send(reply(&msg["id"], m));
                }
            }
            _ => respond(&s, "404 Not Found", &[], ""),
        }
    }
}

#[test]
fn streamable_http_client_uses_session_token_and_answers_server_requests() {
    use crate::client::{ClientOptions, Root};
    use crate::http::HttpOptions;
    let mock = mock_http::start("tok123");
    let roots: crate::client::RootsFn = Arc::new(|| vec![Root { uri: "file:///work/proj".into(), name: "proj".into() }]);
    let opts = HttpOptions { headers: vec![("X-Team".into(), "bench".into())], bearer: Some("tok123".into()), ..Default::default() };
    let url = format!("{}/mcp", mock.url);
    // Wrong token: a clear auth error.
    let bad = HttpOptions { bearer: Some("nope".into()), ..opts.clone() };
    let err = McpClient::connect_http(&url, bad, Duration::from_secs(5), ClientOptions::default()).err().unwrap();
    assert!(err.contains("401") && err.contains("token"), "{err}");

    let c = McpClient::connect_http(&url, opts, Duration::from_secs(5), ClientOptions { roots: Some(roots) }).unwrap();
    assert_eq!(c.transport(), "http");
    let tools = c.list_tools().unwrap();
    assert_eq!(tools.len(), 1);
    assert_eq!(c.call_tool("echo", json!({})).unwrap(), json!("remote echo"));
    // Our answers to the server's requests are POSTed back (202) before the stream ends.
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let answers = loop {
        let log = mock.log.lock().unwrap();
        let a: Vec<Value> = log.posts.iter().map(|(_, b)| b.clone()).filter(|b| b["id"].is_string()).collect();
        if a.len() == 3 || std::time::Instant::now() > deadline {
            break a;
        }
        drop(log);
        std::thread::sleep(Duration::from_millis(20));
    };
    let by_id = |id: &str| answers.iter().find(|a| a["id"] == id).cloned().unwrap();
    assert_eq!(by_id("srv-1")["result"]["roots"], json!([{"uri":"file:///work/proj","name":"proj"}]));
    assert_eq!(by_id("srv-2")["result"], json!({}));
    assert!(by_id("srv-3")["error"]["message"].as_str().unwrap().contains("sampling"));
    {
        let log = mock.log.lock().unwrap();
        let init = &log.posts.iter().find(|(_, b)| b["method"] == "initialize").unwrap().1;
        assert_eq!(init["params"]["capabilities"], json!({"roots":{"listChanged":false}}), "only what we support");
        for (h, b) in log.posts.iter().filter(|(_, b)| b["method"] != "initialize") {
            assert_eq!(h.get("mcp-session-id").map(String::as_str), Some("sess-1"), "{b}");
            assert_eq!(h.get("mcp-protocol-version").map(String::as_str), Some("2025-06-18"));
            assert_eq!(h.get("x-team").map(String::as_str), Some("bench"));
            assert!(h.get("accept").unwrap().contains("text/event-stream"));
        }
        assert!(log.posts.iter().any(|(_, b)| b["method"] == "notifications/initialized"));
    }
    drop(c);
    assert_eq!(mock.log.lock().unwrap().deletes, 1, "the session is ended on disconnect");
}

#[test]
fn legacy_sse_server_is_used_when_post_is_refused() {
    use crate::client::ClientOptions;
    use crate::http::HttpOptions;
    let mock = mock_http::start("t");
    let opts = HttpOptions { bearer: Some("t".into()), ..Default::default() };
    let c = McpClient::connect_http(&format!("{}/sse", mock.url), opts, Duration::from_secs(5), ClientOptions::default()).unwrap();
    assert_eq!(c.transport(), "sse");
    assert_eq!(c.list_tools().unwrap()[0].name, "echo");
    assert_eq!(c.call_tool("echo", json!({})).unwrap(), json!("remote echo"));
    let log = mock.log.lock().unwrap();
    assert_eq!(log.gets, 1);
    assert_eq!(log.posts.iter().find(|(_, b)| b["method"] == "initialize").unwrap().1["params"]["capabilities"], json!({}), "no roots offered without a provider");
}

#[test]
fn server_requests_get_specific_answers() {
    use crate::client::{answer, ClientOptions};
    let none = ClientOptions::default();
    let ask = |m: &str| answer(&none, &json!({"jsonrpc":"2.0","id":7,"method":m}));
    assert_eq!(ask("ping"), json!({"jsonrpc":"2.0","id":7,"result":{}}));
    for (m, word) in [("roots/list", "directories"), ("sampling/createMessage", "AI model"), ("elicitation/create", "input forms"), ("x/y", "not supported")] {
        let r = ask(m);
        assert_eq!(r["error"]["code"], -32601);
        assert!(r["error"]["message"].as_str().unwrap().contains(word), "{r}");
    }
}

#[test]
fn remote_servers_are_configured_by_url_with_token_from_the_credential_store() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("firmware")).unwrap();
    let mock = mock_http::start("s3cret");
    let ai = json!({"mcp_servers":[
        {"name":"remote","url":format!("{}/mcp", mock.url),"headers":{"X-Team":"bench"},"read_only_tools":["echo"]},
        {"name":"plain","url":"http://mcp.example.com/mcp"},
        {"name":"leaky","url":"https://mcp.example.com/mcp","headers":{"Authorization":"Bearer x"}},
        {"name":"both","url":"https://a","command":"sh"},
        {"name":"neither"}]});
    let (cfgs, bad) = parse_configs(Some(&ai));
    assert_eq!(cfgs.len(), 1, "{bad:?}");
    assert_eq!(bad.len(), 4, "{bad:?}");
    assert!(bad.iter().any(|b| b.contains("plain") && b.contains("https")));
    assert!(bad.iter().any(|b| b.contains("leaky") && b.contains("credential")));
    assert_eq!(cfgs[0].token_key().as_deref(), Some(format!("mcp:{}/mcp", mock.url).as_str()));

    let ap = Arc::new(Scripted { answer: AtomicBool::new(true), asked: AtomicUsize::new(0) });
    let gw = Gateway::new(ap);
    gw.set_project(Some(dir.path().to_path_buf()));
    let ext = ExternalServers::default();
    let key = cfgs[0].token_key().unwrap();
    ext.set_token_source(Arc::new(move |k: &str| (k == key).then(|| "s3cret".to_string())));
    ext.set_privacy(Some(json!({"context_boundary":{"whitelist":["firmware/**", "docs/**/*.md"]}})));
    ext.configure(&gw, cfgs);
    let st = &ext.status()[0];
    assert_eq!((st.state.as_str(), st.transport.as_str(), st.url.as_deref()), ("configured", "http", Some(format!("{}/mcp", mock.url).as_str())));
    assert_eq!(ext.connect(&gw, "remote").unwrap(), 1);
    assert_eq!(gw.call(&me(), "remote__echo", json!({})).unwrap(), json!("remote echo"));
    // Roots follow the privacy whitelist: only plain directories that exist.
    let roots = ext.roots_now(&gw);
    assert_eq!(roots.len(), 1);
    assert!(roots[0].uri.starts_with("file://") && roots[0].uri.ends_with("/firmware"), "{roots:?}");
}

#[test]
fn roots_follow_the_privacy_firewall() {
    use crate::external::roots_for;
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("fw")).unwrap();
    let root = dir.path();
    assert_eq!(roots_for(root, None).len(), 1, "no boundary: the project root");
    assert_eq!(roots_for(root, Some(&json!({"context_boundary":{"whitelist":["fw/**"]}})))[0].name, "fw");
    assert!(roots_for(root, Some(&json!({"context_boundary":{"whitelist":["fw/**"], "blacklist":["fw/"]}}))).is_empty(), "denied directories are not shared");
    assert!(roots_for(root, Some(&json!({"context_boundary":{"whitelist":["src/*.c"]}}))).is_empty(), "globs can't be expressed as roots");
    std::fs::create_dir_all(root.join("private")).unwrap();
    let names: Vec<String> = roots_for(root, Some(&json!({"context_boundary":{"blacklist":["private/"]}}))).into_iter().map(|r| r.name).collect();
    assert_eq!(names, ["fw"], "blacklist only: top-level folders it doesn't deny");
}
