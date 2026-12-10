//! End-to-end tests of `mn-engine gate` as a local process, the way sshd runs
//! it as a forced command: a copy of the built binary in `<tmp>/bin/`, the
//! request in `SSH_ORIGINAL_COMMAND`. Workers run with `selftest` set in
//! `gate.json`, so they serve the restricted agent API without loading a model.
#![cfg(target_os = "linux")]

use mn_cluster::spawn::{parse_reply, parse_status, GateInstallConfig};
use std::collections::BTreeMap;
use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, Instant};

const MODEL: &str = "Test-Model:Q4_K_M";

struct Install {
    _tmp: tempfile::TempDir,
    dir: PathBuf,
    port_min: u16,
}

impl Install {
    fn new(max_workers: u32, max_lease_s: u32) -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("node");
        fs::create_dir_all(dir.join("bin")).unwrap();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
        fs::set_permissions(dir.join("bin"), fs::Permissions::from_mode(0o755)).unwrap();
        let exe = dir.join("bin/mn-engine");
        fs::copy(env!("CARGO_BIN_EXE_mn-engine"), &exe).unwrap();
        fs::set_permissions(&exe, fs::Permissions::from_mode(0o755)).unwrap();

        let port_min = free_port_block(4);
        let cfg = GateInstallConfig {
            v: 1,
            bind: "127.0.0.1".into(),
            port_min,
            port_max: port_min + 3,
            max_lease_s,
            max_workers,
            allow_root: false,
            selftest: true,
            worker_env: BTreeMap::new(),
        };
        let cfg_path = dir.join("gate.json");
        fs::write(&cfg_path, cfg.to_json()).unwrap();
        fs::set_permissions(&cfg_path, fs::Permissions::from_mode(0o600)).unwrap();

        let models = dir.join("engine/models");
        fs::create_dir_all(&models).unwrap();
        fs::write(
            models.join("index.json"),
            format!(
                r#"[{{"id":"{MODEL}","path":"x/y/model.gguf","bytes":1,"source":"import","repo":"x/y","file":"model.gguf","added_ms":1}}]"#
            ),
        )
        .unwrap();
        Self { _tmp: tmp, dir, port_min }
    }

    fn gate_raw(&self, request: Option<&[u8]>, args: &[&str]) -> Output {
        use std::os::unix::ffi::OsStrExt;
        let mut cmd = Command::new(self.dir.join("bin/mn-engine"));
        cmd.arg("gate")
            .args(args)
            .env_clear()
            .env("SSH_CONNECTION", "192.0.2.7 50000 192.0.2.1 22")
            .env("MN_EVIL_INHERITED", "1")
            .env("MN_ENGINE_SERVER", "/bin/sh")
            .current_dir("/");
        if let Some(r) = request {
            cmd.env("SSH_ORIGINAL_COMMAND", std::ffi::OsStr::from_bytes(r));
        }
        cmd.output().unwrap()
    }

    fn gate(&self, request: &str) -> Output {
        self.gate_raw(Some(request.as_bytes()), &[])
    }

    fn audit(&self) -> Vec<serde_json::Value> {
        fs::read_to_string(self.dir.join("gate-audit.jsonl"))
            .unwrap_or_default()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    fn state(&self, worker: &str) -> Option<serde_json::Value> {
        fs::read(self.dir.join(format!("workers/{worker}.json")))
            .ok()
            .map(|b| serde_json::from_slice(&b).unwrap())
    }

    fn spawn(&self, worker: &str, port: u16, lease: u32) -> mn_cluster::SpawnReply {
        let out = self.gate(&format!(
            "mn1 spawn {worker} {MODEL} ctx=4096 port={port} lease={lease}"
        ));
        assert_eq!(code(&out), 0, "spawn failed: {}", String::from_utf8_lossy(&out.stderr));
        parse_reply(&String::from_utf8(out.stdout).unwrap()).unwrap()
    }
}

impl Drop for Install {
    fn drop(&mut self) {
        let _ = Command::new(self.dir.join("bin/mn-engine"))
            .args(["gate-admin", "stop-all"])
            .output();
    }
}

fn code(out: &Output) -> i32 {
    out.status.code().unwrap_or(-1)
}

/// `n` consecutive free loopback ports.
fn free_port_block(n: u16) -> u16 {
    for _ in 0..200 {
        let base = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        if !(20000..=60000).contains(&base) {
            continue;
        }
        if (0..n).all(|i| TcpListener::bind(("127.0.0.1", base + i)).is_ok()) {
            return base;
        }
    }
    panic!("no free port block");
}

fn http(port: u16, method: &str, path: &str, token: &str) -> u16 {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    write!(
        s,
        "{method} {path} HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer {token}\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}"
    )
    .unwrap();
    let mut buf = String::new();
    let _ = s.read_to_string(&mut buf);
    buf.split(' ').nth(1).and_then(|c| c.parse().ok()).unwrap_or(0)
}

fn alive(pid: u64) -> bool {
    fs::read_to_string(format!("/proc/{pid}/stat"))
        .map(|s| {
            let state = s.rsplit(')').next().unwrap_or("").trim_start().chars().next();
            state != Some('Z')
        })
        .unwrap_or(false)
}

fn wait_until(timeout: Duration, mut f: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + timeout;
    while Instant::now() < end {
        if f() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    f()
}

fn mode(p: &Path) -> u32 {
    fs::metadata(p).unwrap().permissions().mode() & 0o777
}

#[test]
fn spawn_status_stop_and_limits() {
    let inst = Install::new(2, 600);
    let p = inst.port_min;

    let ping = inst.gate("mn1 ping");
    assert_eq!(code(&ping), 0);
    assert!(String::from_utf8_lossy(&ping.stdout).contains("\"pong\":true"));

    let a = inst.spawn("alpha", p, 600);
    assert_eq!(a.worker.as_str(), "alpha");
    assert_eq!(a.port, p);
    let state = inst.state("alpha").unwrap();
    let pid = state["pid"].as_u64().unwrap();
    assert!(alive(pid));
    assert_eq!(mode(&inst.dir.join("workers/alpha.json")), 0o600);
    assert_eq!(mode(&inst.dir.join("workers/alpha.token")), 0o600);

    // The worker answers its token on read-only routes and refuses everything else.
    assert_eq!(http(p, "GET", "/node", &a.token), 200);
    assert_eq!(http(p, "GET", "/node", "wrong-token"), 401);
    for (m, path) in [
        ("POST", "/node/start"),
        ("POST", "/node/pull"),
        ("POST", "/node/import"),
        ("POST", "/node/stop"),
        ("POST", "/node/rpc/start"),
    ] {
        assert_eq!(http(p, m, path, &a.token), 403, "{m} {path}");
    }
    // No model runs in selftest mode, so the proxy has nothing to reach.
    assert_eq!(http(p, "GET", "/v1/models", &a.token), 503);

    // The environment the gate was started with does not reach the worker.
    let env = fs::read(format!("/proc/{pid}/environ")).unwrap();
    let env = String::from_utf8_lossy(&env);
    assert!(!env.contains("MN_EVIL_INHERITED") && !env.contains("MN_ENGINE_SERVER") && !env.contains("SSH_"));

    // Limits from gate.json.
    let denied = |req: String| {
        let out = inst.gate(&req);
        assert_eq!(code(&out), 3, "{req}: {}", String::from_utf8_lossy(&out.stderr));
        assert!(out.stdout.is_empty());
        let err = String::from_utf8_lossy(&out.stderr).to_string();
        assert_eq!(err.lines().count(), 1);
        err
    };
    assert!(denied(format!("mn1 spawn alpha {MODEL} ctx=4096 port={} lease=60", p + 1)).contains("in use"));
    assert!(denied(format!("mn1 spawn beta {MODEL} ctx=4096 port={p} lease=60")).contains("port"));
    assert!(denied(format!("mn1 spawn beta {MODEL} ctx=4096 port={} lease=60", p + 9)).contains("port must be within"));
    assert!(denied(format!("mn1 spawn beta {MODEL} ctx=4096 port={} lease=601", p + 1)).contains("lease"));
    assert!(denied(format!("mn1 spawn beta Other:Q4 ctx=4096 port={} lease=60", p + 1)).contains("not installed"));

    let b = inst.spawn("beta", p + 1, 600);
    assert_ne!(a.token, b.token);
    assert!(denied(format!("mn1 spawn gamma {MODEL} ctx=4096 port={} lease=60", p + 2)).contains("limit"));

    let status = inst.gate("mn1 status");
    assert_eq!(code(&status), 0);
    let status = parse_status(&String::from_utf8(status.stdout).unwrap()).unwrap();
    let names: Vec<&str> = status.workers.iter().map(|w| w.worker.as_str()).collect();
    assert_eq!(names, ["alpha", "beta"]);
    assert_eq!(status.max_workers, 2);
    let one = inst.gate("mn1 status beta");
    let one = parse_status(&String::from_utf8(one.stdout).unwrap()).unwrap();
    assert_eq!(one.workers.len(), 1);
    assert!(!String::from_utf8_lossy(&inst.gate("mn1 status").stdout).contains(&a.token));

    let stop = inst.gate("mn1 stop alpha");
    assert_eq!(code(&stop), 0);
    assert!(String::from_utf8_lossy(&stop.stdout).contains("\"stopped\":true"));
    assert!(wait_until(Duration::from_secs(5), || !alive(pid)));
    assert!(inst.state("alpha").is_none());
    assert!(!inst.dir.join("workers/alpha.token").exists());
    let again = inst.gate("mn1 stop alpha");
    assert!(String::from_utf8_lossy(&again.stdout).contains("\"stopped\":false"));

    // A free slot again.
    let c = inst.spawn("gamma", p + 2, 600);
    assert_eq!(c.port, p + 2);

    // Every request was audited with the client address, and no token appears.
    let audit = inst.audit();
    assert!(audit.len() >= 14);
    assert!(audit.iter().all(|e| e["client"] == "192.0.2.7"));
    assert!(audit.iter().any(|e| e["verdict"] == "denied"));
    let text = fs::read_to_string(inst.dir.join("gate-audit.jsonl")).unwrap();
    assert!(!text.contains(&a.token) && !text.contains(&b.token));
    assert_eq!(mode(&inst.dir.join("gate-audit.jsonl")), 0o600);
}

#[test]
fn lease_expiry_ends_the_worker_by_itself() {
    let inst = Install::new(2, 600);
    let r = inst.spawn("short", inst.port_min, 2);
    let pid = inst.state("short").unwrap()["pid"].as_u64().unwrap();
    assert!(r.expires_ms > 0);
    assert!(alive(pid));
    assert!(wait_until(Duration::from_secs(10), || !alive(pid)), "worker outlived its lease");
    // The worker removed its own files; status shows nothing.
    assert!(inst.state("short").is_none());
    let status = inst.gate("mn1 status");
    let status = parse_status(&String::from_utf8(status.stdout).unwrap()).unwrap();
    assert!(status.workers.is_empty());
}

#[test]
fn stop_refuses_to_signal_a_process_that_is_not_its_worker() {
    let inst = Install::new(2, 600);
    inst.spawn("victim", inst.port_min, 600);
    let state_path = inst.dir.join("workers/victim.json");
    let mut state: serde_json::Value = serde_json::from_slice(&fs::read(&state_path).unwrap()).unwrap();
    let worker_pid = state["pid"].as_u64().unwrap();

    // Point the record at an unrelated process, as if the pid had been reused.
    let mut bystander = Command::new("sleep").arg("30").spawn().unwrap();
    state["pid"] = serde_json::json!(bystander.id());
    fs::write(&state_path, serde_json::to_vec(&state).unwrap()).unwrap();

    let out = inst.gate("mn1 stop victim");
    assert_eq!(code(&out), 0);
    assert!(String::from_utf8_lossy(&out.stdout).contains("\"stopped\":false"));
    assert!(bystander.try_wait().unwrap().is_none(), "the gate signalled an unrelated process");
    let _ = bystander.kill();
    let _ = bystander.wait();

    // The real worker still runs; end it directly (its record is gone).
    assert!(alive(worker_pid));
    unsafe_kill(worker_pid);
    assert!(wait_until(Duration::from_secs(5), || !alive(worker_pid)));
}

fn unsafe_kill(pid: u64) {
    let _ = Command::new("kill").arg(pid.to_string()).status();
}

#[test]
fn hostile_requests_are_refused_and_audited() {
    let inst = Install::new(1, 60);

    let none = inst.gate_raw(None, &[]);
    assert_eq!(code(&none), 2);
    assert!(String::from_utf8_lossy(&none.stderr).contains("interactive"));

    let extra = inst.gate_raw(Some(b"mn1 ping"), &["--engine-dir", "/tmp"]);
    assert_eq!(code(&extra), 2);

    let hostile: Vec<&[u8]> = vec![
        b"",
        b"sh",
        b"/bin/sh -c id",
        b"internal-sftp",
        b"scp -t /tmp",
        b"mn1 ping; id",
        b"mn1 ping\nid",
        b"mn1 spawn a ../../x ctx=512 port=18100 lease=1",
        b"mn1 stop $(touch /tmp/pwned)",
        b"mn1 status `id`",
        b"mn2 ping",
        b"mn1 ping\xff",
    ];
    for h in &hostile {
        let out = inst.gate_raw(Some(h), &[]);
        assert_eq!(code(&out), 2, "{:?}", String::from_utf8_lossy(h));
        assert!(out.stdout.is_empty());
        let err = String::from_utf8_lossy(&out.stderr);
        assert_eq!(err.lines().count(), 1, "{err}");
        assert!(err.starts_with("mn-gate: refused: "));
    }
    let long = vec![b'a'; 4000];
    assert_eq!(code(&inst.gate_raw(Some(&long), &[])), 2);

    let audit = inst.audit();
    assert_eq!(audit.len(), 2 + hostile.len() + 1);
    assert!(audit.iter().all(|e| e["verdict"] == "refused"));
    // Each request is one audit line, newlines included, and long input is shortened.
    let text = fs::read_to_string(inst.dir.join("gate-audit.jsonl")).unwrap();
    assert_eq!(text.lines().count(), audit.len());
    assert!(audit.last().unwrap()["request"].as_str().unwrap().len() <= 256);
    assert_eq!(audit.last().unwrap()["len"], 4000);
    assert!(!inst.dir.join("workers").exists() || fs::read_dir(inst.dir.join("workers")).unwrap().count() == 0);
}

#[test]
fn unsafe_install_state_stops_the_gate() {
    // gate.json writable by others.
    let inst = Install::new(1, 60);
    let cfg = inst.dir.join("gate.json");
    fs::set_permissions(&cfg, fs::Permissions::from_mode(0o666)).unwrap();
    let out = inst.gate("mn1 ping");
    assert_eq!(code(&out), 1);
    assert!(String::from_utf8_lossy(&out.stderr).contains("gate.json"));
    fs::set_permissions(&cfg, fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(code(&inst.gate("mn1 ping")), 0);

    // Unknown field in gate.json.
    let text = fs::read_to_string(&cfg).unwrap();
    fs::write(&cfg, text.replacen('{', "{\"worker_program\": \"/bin/sh\",", 1)).unwrap();
    assert_eq!(code(&inst.gate("mn1 ping")), 1);
    fs::write(&cfg, text).unwrap();

    // Install directory writable by group.
    fs::set_permissions(&inst.dir, fs::Permissions::from_mode(0o770)).unwrap();
    let out = inst.gate("mn1 ping");
    assert_eq!(code(&out), 1);
    fs::set_permissions(&inst.dir, fs::Permissions::from_mode(0o700)).unwrap();

    // The worker verb refuses ids that are not worker ids.
    let out = Command::new(inst.dir.join("bin/mn-engine"))
        .args(["gate-worker", "../x"])
        .output()
        .unwrap();
    assert_ne!(code(&out), 0);
}
