//! Phase 10: LoRa mesh workbench. Meshtastic nodes are reached through a
//! bridge script (bundled, written to the app data folder) that uses the
//! official `meshtastic` Python package as a separate program, so its GPL
//! protocol code is never linked into the app. JSON lines in both
//! directions. Messages are sent only when the user presses Send.
//! Reticulum: `rnstatus` output.

use super::{AppState, CmdResult};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, State};

const BRIDGE: &str = include_str!("../resources/mn-meshtastic-bridge.py");

#[derive(Default)]
pub struct MeshState {
    child: Mutex<Option<(Child, ChildStdin)>>,
}

fn bridge_cmd(state: &AppState) -> CmdResult<Command> {
    if let Ok(p) = std::env::var("MN_MESH_BRIDGE") {
        return Ok(Command::new(p));
    }
    let path = state.data_dir.join("mn-meshtastic-bridge.py");
    if std::fs::read_to_string(&path).ok().as_deref() != Some(BRIDGE) {
        std::fs::create_dir_all(&state.data_dir).map_err(|e| e.to_string())?;
        std::fs::write(&path, BRIDGE).map_err(|e| e.to_string())?;
    }
    let py = if cfg!(windows) { "python" } else { "python3" };
    let mut c = Command::new(py);
    c.arg("-I").arg(path);
    Ok(c)
}

#[tauri::command]
pub fn mesh_connect(port: Option<String>, host: Option<String>, app: AppHandle, state: State<'_, AppState>, s: State<'_, MeshState>) -> CmdResult<()> {
    mesh_disconnect(s.clone());
    let mut cmd = bridge_cmd(&state)?;
    match (port.filter(|p| !p.trim().is_empty()), host.filter(|h| !h.trim().is_empty())) {
        (Some(p), _) => cmd.args(["--port", p.trim()]),
        (None, Some(h)) => cmd.args(["--host", h.trim()]),
        _ => return Err("give the node's serial port or its IP address".into()),
    };
    let mut child = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| format!("could not start the Meshtastic bridge: {e} (needs Python 3 with `pip install meshtastic`)"))?;
    let stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    *s.child.lock().unwrap() = Some((child, stdin));
    let a2 = app.clone();
    std::thread::spawn(move || {
        let last: Vec<String> = BufReader::new(stderr).lines().map_while(Result::ok).collect();
        if let Some(l) = last.iter().rev().find(|l| !l.trim().is_empty()) {
            let _ = a2.emit("mesh://stderr", json!({ "line": l }));
        }
    });
    std::thread::spawn(move || {
        for l in BufReader::new(stdout).lines().map_while(Result::ok) {
            if let Ok(v) = serde_json::from_str::<Value>(&l) {
                let _ = app.emit("mesh://event", v);
            }
        }
        let _ = app.emit("mesh://closed", Value::Null);
    });
    Ok(())
}

fn command(s: &MeshState, v: Value) -> CmdResult<()> {
    let mut g = s.child.lock().unwrap();
    let (_, stdin) = g.as_mut().ok_or("no node is connected")?;
    writeln!(stdin, "{v}").and_then(|_| stdin.flush()).map_err(|_| "the bridge has stopped".to_string())
}

/// Send a text message (the user pressed Send). `to` is "^all" or a node id like "!abcd1234".
#[tauri::command]
pub fn mesh_send(text: String, channel: u32, to: Option<String>, s: State<'_, MeshState>) -> CmdResult<()> {
    let t = text.trim();
    if t.is_empty() || t.len() > 228 {
        return Err("messages are 1–228 bytes".into());
    }
    if channel > 7 {
        return Err("channel 0–7".into());
    }
    command(&s, json!({ "cmd": "send", "text": t, "channel": channel, "to": to.unwrap_or_else(|| "^all".into()) }))
}

#[tauri::command]
pub fn mesh_traceroute(to: String, s: State<'_, MeshState>) -> CmdResult<()> {
    if !to.starts_with('!') || to.len() > 12 {
        return Err("node ids look like !abcd1234".into());
    }
    command(&s, json!({ "cmd": "traceroute", "to": to, "hops": 5 }))
}

#[tauri::command]
pub fn mesh_nodes(s: State<'_, MeshState>) -> CmdResult<()> {
    command(&s, json!({ "cmd": "nodes" }))
}

#[tauri::command]
pub fn mesh_disconnect(s: State<'_, MeshState>) {
    if let Some((mut c, mut stdin)) = s.child.lock().unwrap().take() {
        let _ = writeln!(stdin, "{}", json!({ "cmd": "quit" }));
        std::thread::sleep(std::time::Duration::from_millis(200));
        let _ = c.kill();
        let _ = c.wait();
    }
}

/// Reticulum interface status from `rnstatus`.
#[tauri::command]
pub async fn rns_status() -> CmdResult<String> {
    tauri::async_runtime::spawn_blocking(|| {
        let out = Command::new(std::env::var("MN_RNSTATUS").unwrap_or_else(|_| "rnstatus".into())).output().map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound { "Reticulum is not installed (pip install rns, then run rnsd)".to_string() } else { e.to_string() }
        })?;
        Ok(String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr))
    })
    .await
    .map_err(|e| e.to_string())?
}
