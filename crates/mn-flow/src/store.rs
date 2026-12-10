//! Files: flows in `flows/<slug>.flow.json` (meant for git), run records
//! and paused run states in `.maker/flows/runs/<flow id>/`.
//!
//! Grants never change through an editor save: [`save_flow`] /
//! [`save_flow_at`] keep the capabilities already in the file (none for a
//! new file); only [`set_capabilities`] changes them, and the app calls it
//! only from the user's grant panel (together with the machine ledger,
//! [`crate::grants::Ledger`]).

use crate::caps::Capabilities;
use crate::exec::{RunRecord, RunState, Usage};
use crate::model::{Flow, FLOW_EXT};
use serde::Serialize;
use std::path::{Path, PathBuf};

pub const FLOWS_DIR: &str = "flows";

/// File-name slug of a flow name ("flow" when nothing is left).
pub fn slug(name: &str) -> String {
    let s = crate::expr::slug(name);
    if s.is_empty() {
        "flow".into()
    } else {
        s
    }
}

/// Atomic write (temp file, then rename), creating folders.
pub fn write_atomic(path: &Path, text: &str) -> Result<(), String> {
    let dir = path.parent().ok_or("no parent folder")?;
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let tmp = dir.join(format!(".{}.{}.tmp", path.file_name().and_then(|n| n.to_str()).unwrap_or("f"), std::process::id()));
    std::fs::write(&tmp, text).map_err(|e| format!("{}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("{}: {e}", path.display())
    })
}

/// `flows/<name>.flow.json` only; nothing outside, no traversal.
fn check_rel(rel: &str) -> Result<PathBuf, String> {
    let rel = rel.replace('\\', "/");
    let name = rel.strip_prefix("flows/").ok_or_else(|| format!("'{rel}': flows live in flows/<name>{FLOW_EXT}"))?;
    let stem = name.strip_suffix(FLOW_EXT).ok_or_else(|| format!("'{rel}': a flow file ends in {FLOW_EXT}"))?;
    if stem.is_empty() || stem.len() > 80 || !stem.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        return Err(format!("'{rel}': use letters, digits, - and _ in flow file names"));
    }
    Ok(PathBuf::from(FLOWS_DIR).join(name))
}

fn read_flow(path: &Path) -> Result<Flow, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    Flow::from_json(&text)
}

pub fn load_flow(root: &Path, rel: &str) -> Result<Flow, String> {
    read_flow(&root.join(check_rel(rel)?))
}

/// Write `flow` to `rel`, keeping the capabilities the file already has
/// (an editor save can never grant anything).
pub fn save_flow_at(root: &Path, rel: &str, flow: &Flow) -> Result<(), String> {
    let path = root.join(check_rel(rel)?);
    let mut f = flow.clone();
    f.capabilities = if path.exists() { read_flow(&path).map(|old| old.capabilities).unwrap_or_default() } else { Capabilities::new() };
    write_atomic(&path, &f.to_json())
}

/// Save a flow: to its existing file (found by id), or a new
/// `flows/<slug>.flow.json` (`-2`, `-3`… when taken). Returns the path.
pub fn save_flow(root: &Path, flow: &Flow) -> Result<String, String> {
    if let Some(e) = list_flows(root)?.into_iter().find(|e| e.id == flow.id) {
        save_flow_at(root, &e.path, flow)?;
        return Ok(e.path);
    }
    let base = slug(&flow.name);
    let rel = (1..1000)
        .map(|i| if i == 1 { format!("{FLOWS_DIR}/{base}{FLOW_EXT}") } else { format!("{FLOWS_DIR}/{base}-{i}{FLOW_EXT}") })
        .find(|r| !root.join(r).exists())
        .ok_or("too many flows with this name")?;
    save_flow_at(root, &rel, flow)?;
    Ok(rel)
}

/// The only way capabilities in a flow file change (the user's grant panel).
pub fn set_capabilities(root: &Path, rel: &str, caps: Capabilities) -> Result<Flow, String> {
    let path = root.join(check_rel(rel)?);
    let mut f = read_flow(&path)?;
    f.capabilities = caps;
    write_atomic(&path, &f.to_json())?;
    Ok(f)
}

pub fn delete_flow(root: &Path, rel: &str) -> Result<(), String> {
    let path = root.join(check_rel(rel)?);
    std::fs::remove_file(&path).map_err(|e| format!("{}: {e}", path.display()))
}

/// A row of the flow list.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FlowEntry {
    pub path: String,
    pub id: String,
    pub name: String,
    pub description: String,
    pub triggers: Vec<String>,
    pub nodes: usize,
    /// Set when the file could not be read.
    pub error: Option<String>,
}

/// Every flow in `flows/`, sorted by name.
pub fn list_flows(root: &Path) -> Result<Vec<FlowEntry>, String> {
    let dir = root.join(FLOWS_DIR);
    let Ok(rd) = std::fs::read_dir(&dir) else { return Ok(vec![]) };
    let mut out = vec![];
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if !name.ends_with(FLOW_EXT) || name.starts_with('.') {
            continue;
        }
        let rel = format!("{FLOWS_DIR}/{name}");
        match read_flow(&e.path()) {
            Ok(f) => out.push(FlowEntry { path: rel, id: f.id.clone(), name: f.name.clone(), description: f.description.clone(), triggers: f.triggers.iter().map(|t| t.ty.clone()).collect(), nodes: f.nodes.len(), error: None }),
            Err(err) => out.push(FlowEntry { path: rel, id: String::new(), name, description: String::new(), triggers: vec![], nodes: 0, error: Some(err) }),
        }
    }
    out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then_with(|| a.path.cmp(&b.path)));
    Ok(out)
}

// ------------------------------------------------------------------ runs

fn safe_id(id: &str) -> Result<&str, String> {
    if !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
        Ok(id)
    } else {
        Err(format!("'{id}' is not a valid id"))
    }
}

pub fn runs_dir(root: &Path, flow_id: &str) -> PathBuf {
    root.join(".maker").join("flows").join("runs").join(flow_id)
}

pub fn run_path(root: &Path, flow_id: &str, run_id: &str) -> PathBuf {
    runs_dir(root, flow_id).join(format!("{run_id}.json"))
}

pub fn save_run(root: &Path, rec: &RunRecord) -> Result<(), String> {
    safe_id(&rec.flow_id)?;
    safe_id(&rec.run_id)?;
    let v = serde_json::to_value(rec).map_err(|e| e.to_string())?;
    write_atomic(&run_path(root, &rec.flow_id, &rec.run_id), &crate::json::pretty(&v))
}

pub fn load_run(root: &Path, flow_id: &str, run_id: &str) -> Result<RunRecord, String> {
    let p = run_path(root, safe_id(flow_id)?, safe_id(run_id)?);
    let text = std::fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()))?;
    serde_json::from_str(&text).map_err(|e| format!("{}: {e}", p.display()))
}

/// A row of the run history.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RunSummary {
    pub run_id: String,
    pub status: String,
    pub trigger: String,
    pub unattended: bool,
    pub started_at_ms: u64,
    pub finished_at_ms: Option<u64>,
    pub usage: Usage,
    pub replay_of: Option<String>,
}

/// Runs of a flow, newest first.
pub fn list_runs(root: &Path, flow_id: &str) -> Result<Vec<RunSummary>, String> {
    let dir = runs_dir(root, safe_id(flow_id)?);
    let Ok(rd) = std::fs::read_dir(&dir) else { return Ok(vec![]) };
    let mut out = vec![];
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if !name.ends_with(".json") || name.ends_with(".state.json") || name.starts_with('.') {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(e.path()) else { continue };
        let Ok(r) = serde_json::from_str::<RunRecord>(&text) else { continue };
        out.push(RunSummary { run_id: r.run_id, status: r.status.line(), trigger: r.trigger, unattended: r.unattended, started_at_ms: r.started_at_ms, finished_at_ms: r.finished_at_ms, usage: r.usage, replay_of: r.replay_of });
    }
    out.sort_by(|a, b| b.started_at_ms.cmp(&a.started_at_ms).then_with(|| b.run_id.cmp(&a.run_id)));
    Ok(out)
}

/// Keep the newest `keep` runs; returns how many were removed.
pub fn prune_runs(root: &Path, flow_id: &str, keep: usize) -> Result<usize, String> {
    let runs = list_runs(root, flow_id)?;
    let mut n = 0;
    for r in runs.iter().skip(keep) {
        if std::fs::remove_file(run_path(root, flow_id, &r.run_id)).is_ok() {
            n += 1;
        }
    }
    Ok(n)
}

/// A run waiting for a human is kept as its full state next to its record.
pub fn state_path(root: &Path, flow_id: &str, run_id: &str) -> PathBuf {
    runs_dir(root, flow_id).join(format!("{run_id}.state.json"))
}

pub fn save_state(root: &Path, st: &RunState) -> Result<(), String> {
    safe_id(&st.flow_id)?;
    safe_id(&st.run_id)?;
    let text = serde_json::to_string(st).map_err(|e| e.to_string())?;
    write_atomic(&state_path(root, &st.flow_id, &st.run_id), &text)
}

pub fn load_state(root: &Path, flow_id: &str, run_id: &str) -> Result<RunState, String> {
    let p = state_path(root, safe_id(flow_id)?, safe_id(run_id)?);
    let text = std::fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()))?;
    serde_json::from_str(&text).map_err(|e| format!("{}: {e}", p.display()))
}

pub fn delete_state(root: &Path, flow_id: &str, run_id: &str) -> Result<(), String> {
    let p = state_path(root, safe_id(flow_id)?, safe_id(run_id)?);
    match std::fs::remove_file(&p) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("{}: {e}", p.display())),
    }
}
