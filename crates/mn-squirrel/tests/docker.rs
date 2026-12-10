//! Live test against the local Docker engine. Runs only with
//! `MN_SQUIRREL_DOCKER=1`:
//!
//!     MN_SQUIRREL_DOCKER=1 cargo test -p mn-squirrel --test docker -- --nocapture
//!
//! It touches only objects it creates: containers, a compose project, volumes
//! and a network named `mn-squirrel-test-*` and labelled
//! `dev.makersnotebook.squirrel.test=1`, all removed by exact name at the end
//! (also when the test fails). It needs the local images `alpine:3` and
//! `cgr.dev/chainguard/wolfi-base:latest` (the backup helper) and pulls nothing.
//! The cleanup step is a preview only; nothing is pruned.

mod common;

use common::Sink;
use mn_remote::HostProfile;
use mn_squirrel::{Hub, HubConfig, SshProfiles, SshTarget};
use serde_json::{json, Value};
use std::process::Command;
use std::sync::Arc;

const LABEL: &str = "dev.makersnotebook.squirrel.test=1";
const C1: &str = "mn-squirrel-test-c1";
const C2: &str = "mn-squirrel-test-stopped";
const PROJECT: &str = "mn-squirrel-test-stack";
const VOL: &str = "mn-squirrel-test-vol";
const VOL2: &str = "mn-squirrel-test-restored";
const NET: &str = "mn-squirrel-test-net";

struct NoProfiles;
impl SshProfiles for NoProfiles {
    fn profiles(&self) -> Vec<HostProfile> {
        vec![]
    }
    fn resolve(&self, _: &str) -> Result<SshTarget, String> {
        Err("none".into())
    }
}

fn docker(args: &[&str]) -> (bool, String) {
    let o = Command::new("docker").args(args).output().expect("docker CLI");
    (o.status.success(), format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)))
}

/// Removes every test object by exact name, whatever happened.
struct Cleanup;
impl Drop for Cleanup {
    fn drop(&mut self) {
        let _ = docker(&["rm", "-f", C1, C2, &format!("{PROJECT}-sleeper-1")]);
        let _ = docker(&["volume", "rm", VOL, VOL2]);
        let _ = docker(&["network", "rm", NET, &format!("{PROJECT}_default")]);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn docker_live_end_to_end_on_throwaway_objects() {
    if std::env::var("MN_SQUIRREL_DOCKER").ok().as_deref() != Some("1") {
        eprintln!("skipped: set MN_SQUIRREL_DOCKER=1 to run the live Docker test");
        return;
    }
    let _cleanup = Cleanup;
    let data = tempfile::tempdir().unwrap();
    let sink = Sink::default();
    let s2 = sink.clone();
    let hub = Hub::new(HubConfig { data_dir: data.path().to_path_buf(), local_socket: None, docker_cli: None }, Arc::new(move |n: &str, v: Value| s2.0.lock().unwrap().push((n.to_string(), v))), Arc::new(NoProfiles));
    let call = |cmd: &'static str, args: Value| {
        let hub = hub.clone();
        async move { hub.call(cmd, args.clone()).await.unwrap_or_else(|e| panic!("{cmd} {args}: {e}")) }
    };
    let token = |action: &'static str, target: &'static str, typed: bool| {
        let hub = hub.clone();
        async move { hub.call("confirm_request", json!({"host": "local", "action": action, "target": target, "typed": if typed { Some(target) } else { None }})).await.unwrap()["token"].as_str().unwrap().to_string() }
    };

    let c = call("host_connect", json!({"host": "local"})).await;
    assert_eq!(c["status"], "connected", "{c}");
    eprintln!("connected: {} API {} via {} ({})", c["version"], c["api_version"], c["transport"], c["endpoint"]);

    // Throwaway objects.
    let (ok, out) = docker(&["run", "-d", "--name", C1, "--label", LABEL, "--health-cmd", "true", "--health-interval", "2s", "alpine:3", "sh", "-c", "i=0; while true; do echo tick $i; echo warn $i >&2; i=$((i+1)); sleep 1; done"]);
    assert!(ok, "{out}");
    let (ok, out) = docker(&["create", "--name", C2, "--label", LABEL, "alpine:3", "true"]);
    assert!(ok, "{out}");
    tokio::time::sleep(std::time::Duration::from_secs(3)).await;

    // list + inspect
    let rows = call("containers_list", json!({"host": "local", "all": true})).await;
    let row = rows.as_array().unwrap().iter().find(|r| r["name"] == C1).expect("test container listed").clone();
    assert_eq!(row["state"], "running");
    eprintln!("list: {} rows; {C1}: state {} health {} uptime {}s", rows.as_array().unwrap().len(), row["state"], row["health"], row["uptime_s"]);
    let insp = call("container_inspect", json!({"host": "local", "id": C1})).await;
    assert_eq!(insp["Name"], format!("/{C1}"));

    // stats
    let s = call("stats_snapshot", json!({"host": "local"})).await;
    let mine = s.as_array().unwrap().iter().find(|x| x["name"] == C1).expect("stats for the test container").clone();
    assert!(mine["mem_used"].as_u64().unwrap() > 0);
    eprintln!("stats: cpu {:.2}% mem {} B pids {}", mine["cpu_percent"].as_f64().unwrap(), mine["mem_used"], mine["pids"]);

    // logs (multiplexed stdout + stderr)
    let logs = call("container_logs", json!({"host": "local", "id": C1, "tail": 6, "timestamps": true})).await;
    let arr = logs.as_array().unwrap();
    assert!(arr.iter().any(|l| l["stream"] == "stdout" && l["text"].as_str().unwrap().starts_with("tick")), "{logs}");
    assert!(arr.iter().any(|l| l["stream"] == "stderr" && l["text"].as_str().unwrap().starts_with("warn")), "{logs}");
    assert!(arr.iter().all(|l| l["ts"].is_string()));
    eprintln!("logs: {} lines (stdout and stderr, timestamps)", arr.len());
    let f = call("logs_follow", json!({"host": "local", "id": C1, "tail": 1})).await;
    let fid = f["stream"].as_u64().unwrap();
    sink.wait_for("squirrel://logs", |v| v["stream"] == fid && v["lines"].is_array(), 10).await.expect("followed lines");
    call("stream_stop", json!({"stream": fid})).await;

    // exec
    let shells = call("exec_shells", json!({"host": "local", "id": C1})).await;
    eprintln!("shells: {shells}");
    assert!(shells.as_array().unwrap().iter().any(|s| s == "/bin/sh"));
    let t = token("container.exec", C1, false).await;
    let e = call("exec_open", json!({"host": "local", "id": C1, "shell": "/bin/sh", "cols": 100, "rows": 30, "confirm": t})).await;
    let sid = e["session"].as_u64().unwrap();
    call("exec_write", json!({"session": sid, "data": "echo mn-$((40+2)); stty size\n"})).await;
    let got = |needle: &'static str| {
        let sink = sink.clone();
        async move {
            use base64::Engine as _;
            for _ in 0..200 {
                let all: Vec<u8> = sink.events("squirrel://exec").iter().filter(|v| v["session"] == sid).filter_map(|v| v["data"].as_str()).flat_map(|d| base64::engine::general_purpose::STANDARD.decode(d).unwrap()).collect();
                if String::from_utf8_lossy(&all).contains(needle) {
                    return true;
                }
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
            false
        }
    };
    assert!(got("mn-42").await, "exec output");
    assert!(got("30 100").await, "tty size applied");
    call("exec_write", json!({"session": sid, "data": "exit\n"})).await;
    sink.wait_for("squirrel://exec", |v| v["session"] == sid && v["closed"] == true, 10).await.expect("exec closed");
    eprintln!("exec: /bin/sh ran a command, TTY 100x30, exited");

    // stop / start / remove
    call("container_action", json!({"host": "local", "id": C1, "action": "stop", "timeout": 1})).await;
    let st = call("container_inspect", json!({"host": "local", "id": C1})).await;
    assert_eq!(st["State"]["Status"], "exited");
    call("container_action", json!({"host": "local", "id": C1, "action": "start"})).await;
    let st = call("container_inspect", json!({"host": "local", "id": C1})).await;
    assert_eq!(st["State"]["Status"], "running");
    eprintln!("stop/start: ok");

    // cleanup preview (not executed): the stopped test container is listed, the running one is not.
    let plan = call("cleanup_plan", json!({"host": "local", "older_than_days": 0})).await;
    let items = plan["items"].as_array().unwrap();
    assert!(items.iter().any(|i| i["name"] == C2), "stopped test container in the preview");
    assert!(!items.iter().any(|i| i["name"] == C1), "running container never in the preview");
    eprintln!("cleanup preview: {} items listed ({} bytes), none removed", items.len(), plan["total_bytes"]);

    let t = token("container.remove", C1, true).await;
    call("container_remove", json!({"host": "local", "id": C1, "volumes": false, "force": true, "confirm": t})).await;
    let t = token("container.remove", C2, true).await;
    call("container_remove", json!({"host": "local", "id": C2, "volumes": false, "force": false, "confirm": t})).await;
    assert!(!docker(&["inspect", C1]).0 && !docker(&["inspect", C2]).0);
    eprintln!("remove: ok");

    // compose up / down
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("compose.yaml");
    std::fs::write(&file, format!("name: {PROJECT}\nservices:\n  sleeper:\n    image: alpine:3\n    command: [\"sleep\", \"300\"]\n    labels:\n      dev.makersnotebook.squirrel.test: \"1\"\n")).unwrap();
    let file_s = file.to_string_lossy().into_owned();
    let v = call("compose_validate", json!({"host": "local", "path": file_s})).await;
    assert_eq!(v["ok"], true, "{v}");
    let up = call("stack_action", json!({"host": "local", "project": PROJECT, "action": "up", "config_file": file_s, "working_dir": dir.path()})).await;
    let done = sink.wait_for("squirrel://progress", |p| p["stream"] == up["stream"] && p["done"] == true, 120).await.expect("compose up finished");
    assert_eq!(done["ok"], true, "{done}");
    let stacks = call("stacks_list", json!({"host": "local"})).await;
    let mine = stacks.as_array().unwrap().iter().find(|s| s["project"] == PROJECT).expect("stack detected from labels").clone();
    assert_eq!(mine["running"], 1);
    assert_eq!(mine["config_files"], json!([file_s]));
    let t = token("stack.down", PROJECT, true).await;
    let down = call("stack_action", json!({"host": "local", "project": PROJECT, "action": "down", "confirm": t})).await;
    let done = sink.wait_for("squirrel://progress", |p| p["stream"] == down["stream"] && p["done"] == true, 120).await.expect("compose down finished");
    assert_eq!(done["ok"], true, "{done}");
    let stacks = call("stacks_list", json!({"host": "local"})).await;
    assert!(!stacks.as_array().unwrap().iter().any(|s| s["project"] == PROJECT));
    eprintln!("compose: validate, up (detected from labels), down: ok");

    // volume backup + restore
    let mut labels = serde_json::Map::new();
    labels.insert("dev.makersnotebook.squirrel.test".into(), json!("1"));
    call("volume_create", json!({"host": "local", "name": VOL, "labels": labels})).await;
    let (ok, out) = docker(&["run", "--rm", "--label", LABEL, "-v", &format!("{VOL}:/v"), "alpine:3", "sh", "-c", "mkdir -p /v/sub && echo payload-123 > /v/sub/data.txt && chown 1234:1234 /v/sub/data.txt"]);
    assert!(ok, "{out}");
    let outdir = tempfile::tempdir().unwrap();
    let b = call("volume_backup", json!({"host": "local", "name": VOL, "dest_dir": outdir.path()})).await;
    let done = sink.wait_for("squirrel://progress", |p| p["stream"] == b["stream"] && p["done"] == true, 120).await.expect("backup finished");
    assert_eq!(done["ok"], true, "{done}");
    let archive = done["result"]["path"].as_str().unwrap().to_string();
    eprintln!("backup: {archive} ({} bytes, sha256 {})", done["result"]["bytes"], done["result"]["sha256"]);
    let e = hub.call("volume_restore", json!({"host": "local", "archive": archive, "name": VOL})).await.unwrap_err();
    assert!(e.contains("exists"), "{e}");
    let r = call("volume_restore", json!({"host": "local", "archive": archive, "name": VOL2})).await;
    let done = sink.wait_for("squirrel://progress", |p| p["stream"] == r["stream"] && p["done"] == true, 120).await.expect("restore finished");
    assert_eq!(done["ok"], true, "{done}");
    let (ok, out) = docker(&["run", "--rm", "--label", LABEL, "-v", &format!("{VOL2}:/v:ro"), "alpine:3", "sh", "-c", "cat /v/sub/data.txt; stat -c %u /v/sub/data.txt"]);
    assert!(ok && out.contains("payload-123") && out.contains("1234"), "{out}");
    eprintln!("restore: into a new volume, content and ownership intact");
    // No helper containers left behind.
    let (_, left) = docker(&["ps", "-a", "--filter", "label=dev.makersnotebook.squirrel=helper", "--format", "{{.Names}}"]);
    assert!(left.trim().is_empty(), "helper left: {left}");
    for v in [VOL, VOL2] {
        let t = hub.call("confirm_request", json!({"host": "local", "action": "volume.remove", "target": v, "typed": v})).await.unwrap()["token"].as_str().unwrap().to_string();
        call("volume_remove", json!({"host": "local", "name": v, "confirm": t})).await;
    }

    // network create/remove
    call("network_create", json!({"host": "local", "name": NET, "labels": labels})).await;
    let t = token("network.remove", NET, true).await;
    call("network_remove", json!({"host": "local", "id": NET, "confirm": t})).await;

    // checks run over the real containers without errors
    let rep = call("checks_run", json!({"host": "local"})).await;
    eprintln!("checks: {} findings; scanner: {}", rep["findings"].as_array().unwrap().len(), rep["scanner"]["hint"]);
    let audit = call("audit_list", json!({"host": "local"})).await;
    eprintln!("audit: {} entries", audit.as_array().unwrap().len());
}
