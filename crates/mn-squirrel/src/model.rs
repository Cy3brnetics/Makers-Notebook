//! UI-facing rows (snake_case JSON) built from the engine's PascalCase
//! answers, plus secret masking for environment variables.

use crate::time::{now_s, rfc3339_to_unix};
use serde::Serialize;
use serde_json::{Map, Value};
use std::collections::BTreeMap;

pub const MASK: &str = "••••••";

/// Keys whose values are hidden by default: anything containing KEY,
/// TOKEN, SECRET, PASS (PASSWORD, PASSPHRASE…), plus CREDENTIAL/AUTH.
pub fn is_secret_key(key: &str) -> bool {
    let k = key.to_ascii_uppercase();
    ["KEY", "TOKEN", "SECRET", "PASS", "CREDENTIAL", "AUTH", "PRIVATE"].iter().any(|w| k.contains(w))
}

#[derive(Debug, Clone, Serialize)]
pub struct EnvVar {
    pub key: String,
    pub value: String,
    pub secret: bool,
    pub masked: bool,
}

pub fn env_vars(env: &[String], reveal: bool) -> Vec<EnvVar> {
    env.iter()
        .map(|e| {
            let (k, v) = e.split_once('=').unwrap_or((e.as_str(), ""));
            let secret = is_secret_key(k);
            let masked = secret && !reveal;
            EnvVar { key: k.to_string(), value: if masked { MASK.into() } else { v.to_string() }, secret, masked }
        })
        .collect()
}

/// Mask secret values in an inspect document (Config.Env) in place.
pub fn mask_inspect(v: &mut Value) {
    if let Some(env) = v.pointer_mut("/Config/Env").and_then(Value::as_array_mut) {
        for e in env.iter_mut() {
            if let Some(s) = e.as_str() {
                if let Some((k, _)) = s.split_once('=') {
                    if is_secret_key(k) {
                        *e = Value::String(format!("{k}={MASK}"));
                    }
                }
            }
        }
    }
}

pub fn s(v: &Value, ptr: &str) -> String {
    v.pointer(ptr).and_then(Value::as_str).unwrap_or("").to_string()
}

pub fn opt_s(v: &Value, ptr: &str) -> Option<String> {
    v.pointer(ptr).and_then(Value::as_str).filter(|x| !x.is_empty()).map(str::to_string)
}

pub fn labels(v: Option<&Value>) -> BTreeMap<String, String> {
    v.and_then(Value::as_object).map(|m| m.iter().map(|(k, v)| (k.clone(), v.as_str().unwrap_or("").to_string())).collect()).unwrap_or_default()
}

#[derive(Debug, Clone, Serialize)]
pub struct PortRow {
    pub ip: String,
    pub private_port: u64,
    pub public_port: Option<u64>,
    pub proto: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct MountRow {
    pub kind: String,
    pub name: Option<String>,
    pub source: String,
    pub destination: String,
    pub rw: bool,
}

pub fn mounts(v: Option<&Value>) -> Vec<MountRow> {
    v.and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .map(|m| MountRow {
                    kind: s(m, "/Type"),
                    name: opt_s(m, "/Name"),
                    source: s(m, "/Source"),
                    destination: s(m, "/Destination"),
                    rw: m.get("RW").and_then(Value::as_bool).unwrap_or(true),
                })
                .collect()
        })
        .unwrap_or_default()
}

#[derive(Debug, Clone, Serialize)]
pub struct ContainerRow {
    pub id: String,
    pub short_id: String,
    pub name: String,
    pub image: String,
    pub image_id: String,
    pub command: String,
    pub state: String,
    pub status: String,
    pub health: Option<String>,
    pub created: i64,
    pub started_at: Option<i64>,
    pub finished_at: Option<i64>,
    pub uptime_s: Option<i64>,
    pub exit_code: Option<i64>,
    pub oom_killed: bool,
    pub restart_policy: String,
    pub restart_count: i64,
    pub ports: Vec<PortRow>,
    pub mounts: Vec<MountRow>,
    pub networks: Vec<String>,
    pub labels: BTreeMap<String, String>,
    pub compose_project: Option<String>,
    pub compose_service: Option<String>,
    pub compose_files: Vec<String>,
    pub compose_working_dir: Option<String>,
    pub tty: bool,
}

/// Health from the status text: "Up 2 hours (healthy)", "(health: starting)".
pub fn health_from_status(status: &str) -> Option<String> {
    let st = status.to_ascii_lowercase();
    if st.contains("(unhealthy)") {
        Some("unhealthy".into())
    } else if st.contains("(healthy)") {
        Some("healthy".into())
    } else if st.contains("health: starting") {
        Some("starting".into())
    } else {
        None
    }
}

pub fn first_name(names: Option<&Value>) -> String {
    names.and_then(Value::as_array).and_then(|a| a.first()).and_then(Value::as_str).unwrap_or("").trim_start_matches('/').to_string()
}

/// One row from a `/containers/json` entry and (when available) its inspect.
pub fn container_row(list: &Value, inspect: Option<&Value>) -> ContainerRow {
    let id = s(list, "/Id");
    let lbl = labels(list.get("Labels"));
    let state = s(list, "/State");
    let status = s(list, "/Status");
    let mut ports: Vec<PortRow> = list
        .get("Ports")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .map(|p| PortRow { ip: s(p, "/IP"), private_port: p.get("PrivatePort").and_then(Value::as_u64).unwrap_or(0), public_port: p.get("PublicPort").and_then(Value::as_u64), proto: s(p, "/Type") })
                .collect()
        })
        .unwrap_or_default();
    ports.sort_by(|a, b| (a.private_port, &a.ip).cmp(&(b.private_port, &b.ip)));
    let mut networks: Vec<String> = list.pointer("/NetworkSettings/Networks").and_then(Value::as_object).map(|m| m.keys().cloned().collect()).unwrap_or_default();
    networks.sort();
    let i = inspect.unwrap_or(&Value::Null);
    let started_at = opt_s(i, "/State/StartedAt").and_then(|t| rfc3339_to_unix(&t));
    let finished_at = opt_s(i, "/State/FinishedAt").and_then(|t| rfc3339_to_unix(&t));
    let running = state == "running" || state == "paused";
    let health = opt_s(i, "/State/Health/Status").or_else(|| health_from_status(&status));
    ContainerRow {
        short_id: id.chars().take(12).collect(),
        name: first_name(list.get("Names")),
        image: s(list, "/Image"),
        image_id: s(list, "/ImageID"),
        command: s(list, "/Command"),
        health,
        created: list.get("Created").and_then(Value::as_i64).unwrap_or(0),
        uptime_s: if running { started_at.map(|t| (now_s() - t).max(0)) } else { None },
        started_at,
        finished_at,
        exit_code: if inspect.is_some() && !running { i.pointer("/State/ExitCode").and_then(Value::as_i64) } else { None },
        oom_killed: i.pointer("/State/OOMKilled").and_then(Value::as_bool).unwrap_or(false),
        restart_policy: s(i, "/HostConfig/RestartPolicy/Name"),
        restart_count: i.get("RestartCount").and_then(Value::as_i64).unwrap_or(0),
        ports,
        mounts: mounts(list.get("Mounts")),
        networks,
        compose_project: lbl.get("com.docker.compose.project").cloned(),
        compose_service: lbl.get("com.docker.compose.service").cloned(),
        compose_files: lbl.get("com.docker.compose.project.config_files").map(|f| f.split(',').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect()).unwrap_or_default(),
        compose_working_dir: lbl.get("com.docker.compose.project.working_dir").cloned(),
        tty: i.pointer("/Config/Tty").and_then(Value::as_bool).unwrap_or(false),
        labels: lbl,
        state,
        status,
        id,
    }
}

pub fn obj(pairs: Vec<(&str, Value)>) -> Value {
    let mut m = Map::new();
    for (k, v) in pairs {
        m.insert(k.to_string(), v);
    }
    Value::Object(m)
}
