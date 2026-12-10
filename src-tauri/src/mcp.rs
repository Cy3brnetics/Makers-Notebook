//! Phase 8e: Tauri glue for `mn-mcp` (the Layer-2 tool gateway). The
//! gateway, MCP server and client live in the crate; this file supplies the
//! app-specific host (serial tap, VCS, toolchain, upload handoff), the
//! approval prompt and the commands.

use super::{AppState, CmdResult};
use mn_mcp::builtin::{self, BenchHost, DiffFile, ProjectAccess, SerialRequest, SerialTap};
use mn_mcp::external::{self, ExternalServers, ServerStatus};
use mn_mcp::{net, ApprovalInfo, ApprovalRequest, Approver, Gateway, ToolInfo};
use mn_privacy::Policy;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, State};

/// How long the user has to answer an approval prompt before it counts as "no".
const PROMPT_TIMEOUT: Duration = Duration::from_secs(120);

type Pending = Arc<Mutex<HashMap<u64, Sender<bool>>>>;

struct UiApprover {
    app: AppHandle,
    pending: Pending,
    next: AtomicU64,
}

impl Approver for UiApprover {
    fn request(&self, req: &ApprovalRequest) -> bool {
        // The ledger's verdict for this call is "approved" (or "declined").
        crate::provenance::note_prompt();
        let id = self.next.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = channel();
        self.pending.lock().unwrap().insert(id, tx);
        if self.app.emit("mcp://approval", json!({ "id": id, "request": req })).is_err() {
            self.pending.lock().unwrap().remove(&id);
            return false;
        }
        let answer = rx.recv_timeout(PROMPT_TIMEOUT).unwrap_or(false);
        self.pending.lock().unwrap().remove(&id);
        let _ = self.app.emit("mcp://approval-closed", json!({ "id": id }));
        answer
    }
}

struct AppHost {
    app: AppHandle,
    tap: Arc<SerialTap>,
}

impl AppHost {
    fn state(&self) -> tauri::State<'_, AppState> {
        self.app.state::<AppState>()
    }
}

impl ProjectAccess for AppHost {
    fn project_root(&self) -> Result<PathBuf, String> {
        self.state().root()
    }
    fn privacy_policy(&self) -> Result<Policy, String> {
        let st = self.state();
        let guard = st.project.lock().unwrap();
        let p = guard.as_ref().ok_or("no project is open")?;
        Policy::from_ai_config(p.config.extra.get("ai")).map_err(|e| e.to_string())
    }
}

fn render_diff(d: &mn_vcs::diff::FileDiff) -> String {
    use mn_vcs::diff::LineKind;
    if d.binary {
        return format!("Binary file {} changed\n", d.path);
    }
    let mut s = format!("--- a/{}\n+++ b/{}\n", d.old_path.as_deref().unwrap_or(&d.path), d.path);
    for h in &d.hunks {
        s.push_str(&h.header);
        s.push('\n');
        for l in &h.lines {
            s.push(match l.kind {
                LineKind::Add => '+',
                LineKind::Remove => '-',
                LineKind::Context => ' ',
            });
            s.push_str(&l.text);
            s.push('\n');
        }
    }
    s
}

impl BenchHost for AppHost {
    fn scpi_measure(&self, instrument: &str, channel: u32) -> Result<Value, String> {
        let s = self.app.state::<super::scpi::ScpiState>();
        super::scpi::mcp_measure(&s, instrument, channel)
    }

    fn ble_readings(&self, device: Option<&str>) -> Result<Value, String> {
        let v = super::ble::latest(&self.app.state::<super::ble::BleState>(), device);
        if v.is_empty() {
            return Err("no Bluetooth meter is streaming (connect one in Bench devices, Ctrl+Shift+E)".into());
        }
        Ok(serde_json::json!(v))
    }

    fn obd_read(&self, keys: &[String]) -> Result<Value, String> {
        super::obd::mcp_read(&self.app, keys)
    }

    fn obd_codes(&self) -> Result<Value, String> {
        super::obd::mcp_codes(&self.app)
    }

    fn obd_clear(&self) -> Result<Value, String> {
        super::obd::mcp_clear(&self.app)
    }

    fn set_power_supply(&self, instrument: &str, channel: u32, voltage: Option<f64>, current: Option<f64>, output: Option<bool>) -> Result<Value, String> {
        let s = self.app.state::<super::scpi::ScpiState>();
        super::scpi::mcp_set_power(&s, instrument, channel, voltage, current, output)
    }

    fn serial_capture(&self, req: &SerialRequest) -> Result<Vec<String>, String> {
        let st = self.state();
        // The monitor already owns this port: tap its stream, never reopen it.
        if st.serial.current().is_some_and(|p| p.port == req.port) {
            let rx = self.tap.subscribe();
            return Ok(builtin::collect_lines(&rx, req));
        }
        // Otherwise open a private session just for this capture.
        let (tx, rx) = channel::<String>();
        let tx = Mutex::new(tx);
        let sink: mn_serial::EventSink = Arc::new(move |ev| {
            if let mn_serial::SerialEvent::Line { text, .. } = ev {
                let _ = tx.lock().unwrap().send(text);
            }
        });
        let session = mn_serial::Session::open(mn_serial::SessionParams { port: req.port.clone(), baud: req.baud.unwrap_or(115_200) }, sink)
            .map_err(|e| e.to_string())?;
        let lines = builtin::collect_lines(&rx, req);
        session.close();
        Ok(lines)
    }

    fn vcs_diff(&self, path: Option<&str>) -> Result<Vec<DiffFile>, String> {
        let root = self.project_root()?;
        let v = mn_vcs::adapter::open(&root).map_err(|e| e.to_string())?;
        let files = v.diff(path, false).map_err(|e| e.to_string())?;
        Ok(files.iter().map(|d| DiffFile { path: d.path.clone(), text: render_diff(d) }).collect())
    }

    fn toolchain_verify(&self) -> Result<Value, String> {
        let st = self.state();
        let (sketch, fqbn) = super::sketch_and_fqbn(&st)?;
        let res = super::arduino()?.compile(&sketch, &fqbn).map_err(|e| e.to_string())?;
        serde_json::to_value(res).map_err(|e| e.to_string())
    }

    fn flash_firmware(&self, port: &str, target_fqbn: Option<&str>) -> Result<Value, String> {
        {
            let st = self.state();
            let (_, fqbn) = super::sketch_and_fqbn(&st)?;
            if let Some(t) = target_fqbn {
                if t != fqbn {
                    return Err(format!("target_fqbn {t} does not match the project's build.fqbn {fqbn}"));
                }
            }
        }
        // Reuse the UI's upload path (monitor handoff, bus events). Called from
        // a blocking worker thread, never from the async runtime.
        let res = tauri::async_runtime::block_on(super::arduino_upload(port.to_string(), self.app.clone()))?;
        serde_json::to_value(res).map_err(|e| e.to_string())
    }

    fn flash_file(&self, f: &builtin::FlashFile) -> Result<Value, String> {
        use builtin::FlashVia;
        use std::process::Command;
        let (program, args, port) = match &f.via {
            FlashVia::Probe { .. } => (PathBuf::from(std::env::var("MN_PROBE_RS").unwrap_or_else(|_| "probe-rs".into())), f.probe_rs_args(), None),
            FlashVia::Serial { port } => {
                let (_, fqbn) = super::sketch_and_fqbn(&self.state())?;
                (super::arduino()?.program, f.arduino_cli_args(&fqbn), Some(port.clone()))
            }
        };
        // Same serial-monitor handoff as the sketch upload: release the port, then reconnect.
        let resume = match &port {
            Some(p) => super::code::upload_handoff(&self.state(), Some(p))?,
            None => None,
        };
        let out = Command::new(&program).args(&args).output();
        super::code::resume_after_upload(&self.app, resume);
        let out = out.map_err(|e| if e.kind() == std::io::ErrorKind::NotFound { format!("{} is not installed", program.display()) } else { e.to_string() })?;
        let text = |b: &[u8]| String::from_utf8_lossy(b).trim().to_string();
        let ok = out.status.success();
        self.state().publish(if ok { mn_events::Topic::FlashSuccess } else { mn_events::Topic::FlashFail }, "mcp", json!({ "file": f.rel, "port": port }));
        if !ok {
            let e = text(&out.stderr);
            return Err(format!("{}: {}", program.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), e.lines().last().unwrap_or("failed")));
        }
        Ok(json!({ "success": true, "file": f.rel, "output": text(&out.stdout).lines().rev().take(20).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n") }))
    }
}

pub struct McpState {
    pub gateway: Arc<Gateway>,
    approver: Arc<dyn Approver>,
    external: ExternalServers,
    pending: Pending,
    config_errors: Mutex<Vec<String>>,
    endpoint_file: PathBuf,
}

impl McpState {
    pub fn new(app: &AppHandle, tap: Arc<SerialTap>, data_dir: PathBuf) -> Self {
        let pending: Pending = Arc::default();
        let approver = Arc::new(UiApprover { app: app.clone(), pending: pending.clone(), next: AtomicU64::new(1) });
        let gateway = Arc::new(Gateway::new(approver.clone()));
        // Claude Code runs ask here instead of in a terminal (src-tauri/src/claude.rs).
        gateway.register(mn_claude::permission::tool(approver.clone()));
        builtin::register_all(&gateway, Arc::new(AppHost { app: app.clone(), tap }));

        // Local socket for `mn-mcp-server` bridges (external MCP clients).
        let endpoint_file = data_dir.join("mcp-endpoint.json");
        match net::listen(gateway.clone(), net::new_token()).and_then(|ep| net::write_endpoint(&endpoint_file, &ep)) {
            Ok(()) => {}
            Err(e) => eprintln!("mcp: cannot start local server: {e}"),
        }
        let external = ExternalServers::default();
        // Remote servers' bearer tokens live in the OS keychain, bound to their URL.
        external.set_token_source(Arc::new(|key: &str| crate::keychain::get(key)));
        Self { gateway, approver, external, pending, config_errors: Mutex::default(), endpoint_file }
    }

    /// Ask the user through the same approval prompt the tools use (blocks;
    /// call from a blocking thread). `false` on timeout or no UI.
    pub fn ask(&self, req: &ApprovalRequest) -> bool {
        self.approver.request(req)
    }

    /// Called when a project is opened: revokes approvals and re-reads the
    /// configured external servers (without starting them).
    pub fn on_project_open(&self, root: PathBuf, ai: Option<&Value>) {
        self.gateway.set_project(Some(root));
        self.configure(ai);
    }

    /// Called when the project is closed: no project root, so file tools refuse.
    pub fn on_project_close(&self) {
        self.gateway.set_project(None);
    }

    /// Endpoint file `mn-mcp-server --endpoint` bridges read.
    pub fn endpoint_file(&self) -> &std::path::Path {
        &self.endpoint_file
    }

    fn configure(&self, ai: Option<&Value>) {
        let (cfgs, bad) = external::parse_configs(ai);
        self.external.set_privacy(ai.cloned());
        self.external.configure(&self.gateway, cfgs);
        *self.config_errors.lock().unwrap() = bad;
    }
}

#[tauri::command]
pub fn mcp_tools(mcp: State<'_, McpState>) -> Vec<ToolInfo> {
    mcp.gateway.tools()
}

#[tauri::command]
pub fn mcp_approvals(mcp: State<'_, McpState>) -> Vec<ApprovalInfo> {
    mcp.gateway.approvals()
}

/// The user's answer to an `mcp://approval` event.
#[tauri::command]
pub fn mcp_answer_approval(id: u64, approve: bool, mcp: State<'_, McpState>) {
    if let Some(tx) = mcp.pending.lock().unwrap().get(&id) {
        let _ = tx.send(approve);
    }
}

/// Pre-approve a tool (and device) for this session.
#[tauri::command]
pub fn mcp_grant(tool: String, device: Option<String>, mcp: State<'_, McpState>) -> CmdResult<()> {
    let info = mcp.gateway.tools().into_iter().find(|t| t.name == tool).ok_or_else(|| format!("unknown tool {tool}"))?;
    if info.safety == mn_mcp::Safety::ReadOnly {
        return Err("read-only tools do not need approval".into());
    }
    mcp.gateway.grant(&tool, device.as_deref());
    Ok(())
}

#[tauri::command]
pub fn mcp_revoke(tool: Option<String>, device: Option<String>, mcp: State<'_, McpState>) -> usize {
    mcp.gateway.revoke(tool.as_deref(), device.as_deref())
}

#[tauri::command]
pub fn mcp_audit(limit: Option<usize>, mcp: State<'_, McpState>) -> Vec<mn_mcp::audit::AuditRecord> {
    mcp.gateway.audit_log(limit.unwrap_or(200).min(2000))
}

#[tauri::command]
pub fn mcp_servers(state: State<'_, AppState>, mcp: State<'_, McpState>) -> Value {
    let ai = state.project.lock().unwrap().as_ref().and_then(|p| p.config.extra.get("ai").cloned());
    mcp.configure(ai.as_ref());
    let servers: Vec<ServerStatus> = mcp.external.status();
    json!({ "servers": servers, "config_errors": *mcp.config_errors.lock().unwrap() })
}

/// Start a configured external server (explicit user action: the command
/// comes from project config and must never run on project open).
#[tauri::command]
pub async fn mcp_server_connect(name: String, app: AppHandle) -> CmdResult<usize> {
    tauri::async_runtime::spawn_blocking(move || {
        let mcp = app.state::<McpState>();
        mcp.external.connect(&mcp.gateway, &name)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub fn mcp_server_disconnect(name: String, mcp: State<'_, McpState>) {
    mcp.external.disconnect(&mcp.gateway, &name);
}

/// How to point an external MCP client at this app.
#[tauri::command]
pub fn mcp_connection_info(mcp: State<'_, McpState>) -> Value {
    json!({
        "endpoint_file": mcp.endpoint_file.to_string_lossy(),
        "command": "mn-mcp-server",
        "args": ["--endpoint", mcp.endpoint_file.to_string_lossy()],
    })
}
