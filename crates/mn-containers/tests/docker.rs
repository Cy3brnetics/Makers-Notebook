//! Integration tests that need a container runtime. They run only with
//! `MN_CONTAINERS_DOCKER=1` (and need network for image builds):
//!
//!     MN_CONTAINERS_DOCKER=1 cargo test -p mn-containers --test docker -- --nocapture --test-threads=2
//!
//! Every container, image and volume they make carries a name starting with
//! `mn-sbx-`, `mn-sandbox-`, `mn-containers-test-` or `mn-cache-`. Test app
//! images, containers and volumes are removed by explicit name; the sandbox
//! images (`mn-sandbox-<stack>:<hash>`) are kept so a second run is fast —
//! remove them with `sandbox::remove_sandbox_images` (by label) when done.

use mn_containers::lint::lint;
use mn_containers::pin::{pin_text, PinMode};
use mn_containers::runtime::{detect_runtime, Runtime, RuntimeStatus};
use mn_containers::sandbox::workdir::ChangeKind;
use mn_containers::sandbox::{ensure_image, remove_cache_volumes, run_with, RunOptions, RunStatus, SandboxProfile, SandboxRequest, SandboxStack};
use mn_containers::templates::{render, Meta, NodeParams, Pins, PythonEntry, PythonParams, TemplateParams};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

fn runtime() -> Option<Runtime> {
    if std::env::var("MN_CONTAINERS_DOCKER").ok().as_deref() != Some("1") {
        eprintln!("skipped: set MN_CONTAINERS_DOCKER=1 to run container tests");
        return None;
    }
    match detect_runtime() {
        RuntimeStatus::Ready(r) => Some(r),
        other => panic!("MN_CONTAINERS_DOCKER=1 but no usable runtime: {other:?}"),
    }
}

fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

fn docker(rt: &Runtime, args: &[&str]) -> (bool, String, String) {
    let out = Command::new(&rt.program).args(args).output().expect("runtime CLI");
    (out.status.success(), String::from_utf8_lossy(&out.stdout).trim().to_string(), String::from_utf8_lossy(&out.stderr).trim().to_string())
}

fn image_size_mb(rt: &Runtime, tag: &str) -> f64 {
    let (_, out, _) = docker(rt, &["image", "inspect", "--format", "{{.Size}}", tag]);
    out.parse::<f64>().unwrap_or(0.0) / 1_000_000.0
}

fn opts(scratch: &Path) -> RunOptions {
    RunOptions { scratch_dir: scratch.to_path_buf() }
}

#[test]
fn docker_sandbox_python_runs_offline_as_nonroot_and_reports_changes() {
    let Some(rt) = runtime() else { return };
    let img = ensure_image(&rt, SandboxStack::Python).expect("sandbox image");
    eprintln!("sandbox image {} ({:.1} MB, built now: {})", img.tag, img.size_bytes as f64 / 1e6, img.built);
    let project = tempfile::tempdir().unwrap();
    write(project.path(), "data.txt", "before\n");
    write(project.path(), ".env", "API_KEY=sk-should-not-be-visible\n");
    let script = r#"
import os, socket, pathlib
print("uid=%d gid=%d" % (os.getuid(), os.getgid()))
try:
    socket.create_connection(("1.1.1.1", 53), timeout=3)
    print("net=open")
except OSError as e:
    print("net=blocked", type(e).__name__)
try:
    open("/etc/mn-test", "w").write("x")
    print("etc=writable")
except OSError:
    print("etc=readonly")
open("/tmp/x", "w").write("x"); print("tmp=ok")
print("env-file=" + ("present" if pathlib.Path(".env").exists() else "absent"))
pathlib.Path("out.txt").write_text("made in the sandbox\n")
pathlib.Path("data.txt").write_text("after\n")
os.makedirs("__pycache__", exist_ok=True); open("__pycache__/junk.pyc", "w").write("x")
"#;
    let scratch = tempfile::tempdir().unwrap();
    let req = SandboxRequest::new(vec!["python3".into(), "-c".into(), script.into()], SandboxProfile::for_stack(SandboxStack::Python));
    let r = run_with(project.path(), &req, &rt, &opts(scratch.path())).expect("run");
    eprintln!("python run: {:?} exit={:?} {} ms\nstdout:\n{}\nstderr:\n{}", r.status, r.exit, r.duration_ms, r.stdout.text, r.stderr.text);
    assert_eq!(r.status, RunStatus::Passed, "{}", r.stderr.text);
    for want in ["uid=65532 gid=65532", "net=blocked", "etc=readonly", "tmp=ok", "env-file=absent"] {
        assert!(r.stdout.text.contains(want), "missing {want}: {}", r.stdout.text);
    }
    let mut changes: Vec<(&str, ChangeKind)> = r.files_changed.iter().map(|c| (c.path.as_str(), c.kind)).collect();
    changes.sort_by(|a, b| a.0.cmp(b.0));
    assert_eq!(changes, vec![("data.txt", ChangeKind::Modified), ("out.txt", ChangeKind::Added)]);
    assert_eq!(r.ignored_new_files, 1, "__pycache__ is noise");
    assert_eq!(std::fs::read_to_string(project.path().join("data.txt")).unwrap(), "before\n", "the real project is never written");
    assert!(!project.path().join("out.txt").exists());
    assert!(!r.network);
    assert!(r.workdir.is_none(), "the copy is removed after the run");
    assert!(std::fs::read_dir(scratch.path()).unwrap().next().is_none(), "nothing left in the scratch dir");
    let (_, ps, _) = docker(&rt, &["ps", "-a", "--filter", &format!("name=mn-sbx-{}", r.run_id), "--format", "{{.Names}}"]);
    assert!(ps.is_empty(), "container removed: {ps}");
    remove_cache_volumes(&rt, project.path()).unwrap();
}

#[test]
fn docker_sandbox_node_runs_offline() {
    let Some(rt) = runtime() else { return };
    let img = ensure_image(&rt, SandboxStack::Node).expect("sandbox image");
    eprintln!("sandbox image {} ({:.1} MB, built now: {})", img.tag, img.size_bytes as f64 / 1e6, img.built);
    let project = tempfile::tempdir().unwrap();
    write(project.path(), "package.json", r#"{"name":"t","private":true}"#);
    let js = "console.log('node', process.version, 'uid', process.getuid()); fetch('https://example.com').then(() => { console.log('net=open'); process.exit(0) }, (e) => { console.log('net=blocked', (e.cause && e.cause.code) || e.message); require('fs').writeFileSync('result.json', JSON.stringify({ blocked: true })); process.exit(0) })";
    let scratch = tempfile::tempdir().unwrap();
    let req = SandboxRequest::new(vec!["node".into(), "-e".into(), js.into()], SandboxProfile::for_stack(SandboxStack::Node));
    let r = run_with(project.path(), &req, &rt, &opts(scratch.path())).expect("run");
    eprintln!("node run: {:?} exit={:?} {} ms\nstdout:\n{}\nstderr:\n{}", r.status, r.exit, r.duration_ms, r.stdout.text, r.stderr.text);
    assert_eq!(r.status, RunStatus::Passed);
    assert!(r.stdout.text.contains("uid 65532"), "{}", r.stdout.text);
    assert!(r.stdout.text.contains("net=blocked"), "{}", r.stdout.text);
    let added: Vec<&str> = r.files_changed.iter().filter(|c| c.kind == ChangeKind::Added).map(|c| c.path.as_str()).collect();
    assert_eq!(added, vec!["result.json"]);
    assert_eq!(r.files_changed[0].after_text.as_deref(), Some("{\"blocked\":true}"));
    remove_cache_volumes(&rt, project.path()).unwrap();
}

#[test]
fn docker_sandbox_times_out_caps_output_and_cleans_up() {
    let Some(rt) = runtime() else { return };
    ensure_image(&rt, SandboxStack::Base).expect("sandbox image");
    let project = tempfile::tempdir().unwrap();
    write(project.path(), "a.txt", "x\n");
    let scratch = tempfile::tempdir().unwrap();
    let mut prof = SandboxProfile::for_stack(SandboxStack::Base);
    prof.limits.timeout_secs = 3;
    let req = SandboxRequest::new(vec!["sh".into(), "-c".into(), "echo started; sleep 60; echo never".into()], prof);
    let t = Instant::now();
    let r = run_with(project.path(), &req, &rt, &opts(scratch.path())).expect("run");
    assert_eq!(r.status, RunStatus::TimedOut, "{r:?}");
    assert!(t.elapsed() < Duration::from_secs(30), "killed promptly: {:?}", t.elapsed());
    assert!(r.stdout.text.contains("started") && !r.stdout.text.contains("never"));
    let (_, ps, _) = docker(&rt, &["ps", "-a", "--filter", &format!("name=mn-sbx-{}", r.run_id), "--format", "{{.Names}}"]);
    assert!(ps.is_empty(), "timed-out container removed: {ps}");

    let mut req = SandboxRequest::new(vec!["sh".into(), "-c".into(), "yes 'a fairly long line of output' | head -c 3000000; echo; echo done >&2".into()], SandboxProfile::for_stack(SandboxStack::Base));
    req.output_cap = 64 * 1024;
    let r = run_with(project.path(), &req, &rt, &opts(scratch.path())).expect("run");
    assert_eq!(r.status, RunStatus::Passed, "{}", r.stderr.text);
    assert!(r.stdout.truncated && r.stdout.total_bytes >= 3_000_000, "{} bytes", r.stdout.total_bytes);
    assert!(r.stdout.text.len() < 80 * 1024);
    assert!(r.stderr.text.contains("done"));

    // Fork bombs hit the pids limit instead of the host.
    let mut prof = SandboxProfile::for_stack(SandboxStack::Base);
    prof.limits.pids = 32;
    prof.limits.timeout_secs = 20;
    let req = SandboxRequest::new(vec!["sh".into(), "-c".into(), "for i in $(seq 1 100); do sleep 5 & done; wait; echo spawned".into()], prof);
    let r = run_with(project.path(), &req, &rt, &opts(scratch.path())).expect("run");
    eprintln!("pids test: {:?}\n{}\n{}", r.status, r.stdout.text, r.stderr.text);
    assert!(r.stderr.text.to_lowercase().contains("resource") || r.stderr.text.contains("fork") || r.stderr.text.contains("Cannot"), "the pids limit bites: {}", r.stderr.text);
}

fn wait_for_http(port: &str, path: &str, timeout: Duration) -> Result<String, String> {
    let deadline = Instant::now() + timeout;
    let mut last = String::new();
    while Instant::now() < deadline {
        match std::net::TcpStream::connect(port) {
            Ok(mut s) => {
                let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
                let _ = write!(s, "GET {path} HTTP/1.0\r\nHost: localhost\r\n\r\n");
                let mut buf = String::new();
                let _ = s.read_to_string(&mut buf);
                if buf.starts_with("HTTP/") {
                    return Ok(buf);
                }
                last = buf;
            }
            Err(e) => last = e.to_string(),
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    Err(last)
}

fn wait_healthy(rt: &Runtime, name: &str, timeout: Duration) -> String {
    let deadline = Instant::now() + timeout;
    let mut status = String::new();
    while Instant::now() < deadline {
        status = docker(rt, &["inspect", "--format", "{{.State.Health.Status}}", name]).1;
        if status == "healthy" || status == "unhealthy" {
            break;
        }
        std::thread::sleep(Duration::from_secs(1));
    }
    status
}

/// Build a rendered template in `dir`, run it hardened, check it answers and is
/// healthy, has no shell, and runs as nonroot. Returns the image size in MB.
fn build_and_check(rt: &Runtime, dir: &Path, params: &TemplateParams, tag: &str, port: u16, path: &str) -> f64 {
    let rendered = render(params, &Pins::new()).unwrap();
    for f in &rendered.files {
        write(dir, &f.path, &f.text);
    }
    let report = lint(rendered.dockerfile());
    assert!(report.findings.iter().all(|f| f.rule == "unpinned-image" || f.rule == "no-healthcheck"), "{:#?}", report.findings);
    let t = Instant::now();
    let log = rt.build(dir, "Dockerfile", tag, &BTreeMap::from([("dev.makersnotebook.test".to_string(), "1".to_string())])).unwrap_or_else(|e| panic!("build {tag} failed:\n{e}"));
    eprintln!("built {tag} in {:.0}s; log tail:\n{}", t.elapsed().as_secs_f64(), log.lines().rev().take(5).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n"));
    let size = image_size_mb(rt, tag);
    let name = format!("{}-run", tag.replace([':', '/'], "-"));
    let vol = format!("{name}-data");
    let _ = docker(rt, &["rm", "-f", &name]);
    let (ok, _, err) = docker(
        rt,
        &[
            "run", "-d", "--name", &name, "--label", "dev.makersnotebook.test=1", "--read-only", "--tmpfs", "/tmp", "--cap-drop", "ALL", "--security-opt", "no-new-privileges", "-p", &format!("127.0.0.1::{port}"), "-v", &format!("{vol}:/data"),
            tag,
        ],
    );
    assert!(ok, "run failed: {err}");
    let mapped = docker(rt, &["port", &name, &format!("{port}/tcp")]).1.lines().next().unwrap_or_default().to_string();
    let resp = wait_for_http(&mapped, path, Duration::from_secs(60));
    let logs = docker(rt, &["logs", &name]);
    let health = wait_healthy(rt, &name, Duration::from_secs(90));
    let user = docker(rt, &["inspect", "--format", "{{.Config.User}}", &name]).1;
    let shell = docker(rt, &["exec", &name, "/bin/sh", "-c", "echo shell"]);
    let _ = docker(rt, &["rm", "-f", &name]);
    let _ = docker(rt, &["volume", "rm", &vol]);
    let resp = resp.unwrap_or_else(|e| panic!("{tag} did not answer on {mapped}{path}: {e}\nlogs: {}\n{}", logs.1, logs.2));
    eprintln!("{tag}: {} | health={health} user={user} size={size:.1} MB", resp.lines().next().unwrap_or(""));
    assert!(resp.starts_with("HTTP/1.1 200") || resp.starts_with("HTTP/1.0 200"), "{resp}");
    assert_eq!(health, "healthy");
    assert_eq!(user, "65532:65532");
    assert!(!shell.0, "no shell in the final image");
    size
}

#[test]
fn docker_python_template_builds_and_serves() {
    let Some(rt) = runtime() else { return };
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "requirements.txt", "fastapi>=0.110\nuvicorn>=0.29\n");
    // Like the UI builder's FastAPI app: SQLite next to the code (made a link into /data by the template).
    write(
        dir.path(),
        "app.py",
        r#"import sqlite3
from pathlib import Path
from fastapi import FastAPI

HERE = Path(__file__).resolve().parent
app = FastAPI()

@app.get("/api/state")
def state():
    con = sqlite3.connect(HERE / "app.db")
    con.execute("CREATE TABLE IF NOT EXISTS hits (n INTEGER)")
    con.execute("INSERT INTO hits VALUES (1)")
    con.commit()
    return {"hits": con.execute("SELECT COUNT(*) FROM hits").fetchone()[0]}
"#,
    );
    write(dir.path(), "app.db", "local dev database that must not ship");
    let p = PythonParams {
        meta: Meta { name: "mn-test-fastapi".into(), ..Meta::default() },
        entry: PythonEntry::Command { program: "uvicorn".into(), args: vec!["app:app".into(), "--host".into(), "0.0.0.0".into(), "--port".into(), "8000".into()] },
        port: Some(8000),
        health_path: Some("/api/state".into()),
        data_dir: Some("/data".into()),
        data_links: vec!["app.db".into()],
        ..PythonParams::default()
    };
    let tag = "mn-containers-test-python:latest";
    let size = build_and_check(&rt, dir.path(), &TemplateParams::Python(p), tag, 8000, "/api/state");
    eprintln!("MEASURED python template image: {size:.1} MB");
    let _ = docker(&rt, &["image", "rm", tag]);
}

#[test]
fn docker_node_template_builds_and_serves() {
    let Some(rt) = runtime() else { return };
    let dir = tempfile::tempdir().unwrap();
    // Like the UI builder's Express backend: express + better-sqlite3 (a native addon), DB_PATH, PORT, HOST.
    write(dir.path(), "package.json", r#"{"name":"mn-test-express","private":true,"type":"module","scripts":{"start":"node server.js"},"dependencies":{"better-sqlite3":"^12.0.0","express":"^4.21.0"}}"#);
    write(
        dir.path(),
        "server.js",
        r#"import express from "express";
import Database from "better-sqlite3";
const db = new Database(process.env.DB_PATH || "app.db");
db.exec("CREATE TABLE IF NOT EXISTS items (id INTEGER PRIMARY KEY, name TEXT)");
const app = express();
app.get("/api/items", (req, res) => { db.prepare("INSERT INTO items (name) VALUES (?)").run("x"); res.json(db.prepare("SELECT COUNT(*) AS n FROM items").get()); });
const port = Number(process.env.PORT || 3001);
app.listen(port, process.env.HOST || "127.0.0.1", () => console.log("API on " + port));
"#,
    );
    let p = NodeParams {
        meta: Meta { name: "mn-test-express".into(), ..Meta::default() },
        port: Some(3001),
        native_addons: true,
        allow_scripts: vec!["better-sqlite3".into()],
        data_dir: Some("/data".into()),
        env: BTreeMap::from([("DB_PATH".to_string(), "/data/app.db".to_string()), ("HOST".to_string(), "0.0.0.0".to_string())]),
        ..NodeParams::default()
    };
    let tag = "mn-containers-test-node:latest";
    let size = build_and_check(&rt, dir.path(), &TemplateParams::Node(p), tag, 3001, "/api/items");
    eprintln!("MEASURED node template image: {size:.1} MB");
    let _ = docker(&rt, &["image", "rm", tag]);
}

#[test]
fn docker_pin_resolves_a_real_digest() {
    let Some(rt) = runtime() else { return };
    let text = "FROM cgr.dev/chainguard/static:latest\nUSER 65532:65532\n";
    let out = pin_text(&rt, text, PinMode::MissingOnly);
    assert!(out.failures.is_empty(), "{:?}", out.failures);
    assert_eq!(out.changes.len(), 1);
    assert!(out.text.starts_with("FROM cgr.dev/chainguard/static:latest@sha256:"), "{}", out.text);
    // Already pinned: nothing to do unless a refresh is asked for.
    let again = pin_text(&rt, &out.text, PinMode::MissingOnly);
    assert!(again.changes.is_empty() && again.text == out.text);
}

#[test]
fn docker_orphans_past_their_deadline_are_removed_and_live_runs_are_not() {
    let Some(rt) = runtime() else { return };
    let img = ensure_image(&rt, SandboxStack::Base).expect("sandbox image");
    let id = uuid_like();
    let orphan = format!("mn-sbx-orphan-{id}");
    let live = format!("mn-sbx-live-{id}");
    let far_future = (std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() + 3600).to_string();
    for (name, deadline) in [(&orphan, "1".to_string()), (&live, far_future)] {
        let (ok, _, err) = docker(
            &rt,
            &["create", "--name", name, "--label", &format!("{}=1", mn_containers::sandbox::LABEL_SANDBOX), "--label", &format!("{}={deadline}", mn_containers::sandbox::LABEL_DEADLINE), "--network", "none", &img.tag, "sleep", "1000"],
        );
        assert!(ok, "{err}");
    }
    let removed = mn_containers::sandbox::cleanup_orphans(&rt).unwrap();
    let still_live = docker(&rt, &["ps", "-a", "--filter", &format!("name={live}"), "--format", "{{.Names}}"]).1;
    let _ = docker(&rt, &["rm", "-f", &live, &orphan]);
    assert!(removed.contains(&orphan), "{removed:?}");
    assert!(!removed.contains(&live) && still_live == live, "a run inside its deadline is left alone");
}

fn uuid_like() -> String {
    format!("{:x}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos() & 0xffff_ffff)
}
