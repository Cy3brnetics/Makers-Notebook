//! Parts 2–9 acceptance: the hub as the UI drives it (`Hub::call(cmd, args)`),
//! against the fake engine. No Docker needed.

mod common;

use base64::Engine as _;
use common::fixtures::*;
use common::*;
use mn_remote::HostProfile;
use mn_squirrel::{Hub, HubConfig, SshProfiles, SshTarget};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

type Extra = Arc<dyn Fn(&Req) -> Option<Reply> + Send + Sync>;

struct NoProfiles;
impl SshProfiles for NoProfiles {
    fn profiles(&self) -> Vec<HostProfile> {
        vec![]
    }
    fn resolve(&self, _id: &str) -> Result<SshTarget, String> {
        Err("no remote hosts in this test".into())
    }
}

struct OneProfile;
impl SshProfiles for OneProfile {
    fn profiles(&self) -> Vec<HostProfile> {
        vec![HostProfile { id: "h1".into(), name: "lab box".into(), host: "192.0.2.10".into(), port: 22, user: "rocks".into() }]
    }
    fn resolve(&self, _id: &str) -> Result<SshTarget, String> {
        Err("the key vault is locked".into())
    }
}

struct Ctx {
    hub: Arc<Hub>,
    sink: Sink,
    fake: FakeEngine,
    data: tempfile::TempDir,
    compose_dir: tempfile::TempDir,
}

fn fake_cli(dir: &Path) -> PathBuf {
    // A stand-in `docker` CLI: records its argv (one arg per line) and prints progress.
    let script = dir.join("docker");
    let log = dir.join("argv.log");
    std::fs::write(&script, format!("#!/bin/sh\nfor a in \"$@\"; do printf '%s\\n' \"$a\" >> '{}'; done\necho '---' >> '{}'\necho \"step one\"\necho \"warn line\" >&2\nexit 0\n", log.display(), log.display())).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    script
}

fn cli_calls(dir: &Path) -> Vec<Vec<String>> {
    let text = std::fs::read_to_string(dir.join("argv.log")).unwrap_or_default();
    text.split("---\n").filter(|c| !c.trim().is_empty()).map(|c| c.lines().map(str::to_string).collect()).collect()
}

async fn ctx_with(extra: Option<Extra>, profiles: Arc<dyn SshProfiles>) -> Ctx {
    let compose_dir = tempfile::tempdir().unwrap();
    std::fs::write(compose_dir.path().join("compose.yaml"), "services:\n  web:\n    image: nginx:1.27\n").unwrap();
    let base = world_handler(&compose_dir.path().to_string_lossy());
    let fake = FakeEngine::start(move |r| {
        if let Some(x) = &extra {
            if let Some(rep) = x(r) {
                return rep;
            }
        }
        base(r)
    })
    .await;
    let data = tempfile::tempdir().unwrap();
    let sink = Sink::default();
    let s2 = sink.clone();
    let cfg = HubConfig { data_dir: data.path().to_path_buf(), local_socket: Some(fake.socket.clone()), docker_cli: Some(fake_cli(compose_dir.path())) };
    let hub = Hub::new(cfg, Arc::new(move |name: &str, v: Value| s2.0.lock().unwrap().push((name.to_string(), v))), profiles);
    Ctx { hub, sink, fake, data, compose_dir }
}

async fn ctx() -> Ctx {
    ctx_with(None, Arc::new(NoProfiles)).await
}

impl Ctx {
    async fn call(&self, cmd: &str, args: Value) -> Value {
        self.hub.call(cmd, args.clone()).await.unwrap_or_else(|e| panic!("{cmd} {args}: {e}"))
    }
    async fn fail(&self, cmd: &str, args: Value) -> String {
        match self.hub.call(cmd, args.clone()).await {
            Ok(v) => panic!("{cmd} {args} should fail, got {v}"),
            Err(e) => e,
        }
    }
    async fn connect(&self) {
        let r = self.call("host_connect", json!({"host": "local"})).await;
        assert_eq!(r["status"], "connected", "{r}");
    }
    async fn token(&self, action: &str, target: &str, typed: Option<&str>) -> String {
        let r = self.call("confirm_request", json!({"host": "local", "action": action, "target": target, "typed": typed})).await;
        r["token"].as_str().unwrap().to_string()
    }
}

// ---------------------------------------------------------------- hosts

#[tokio::test]
async fn hosts_list_local_and_remote_profiles_with_safe_defaults() {
    let c = ctx_with(None, Arc::new(OneProfile)).await;
    let hosts = c.call("hosts_list", json!({})).await;
    let arr = hosts.as_array().unwrap();
    assert_eq!(arr[0]["id"], "local");
    assert_eq!(arr[0]["read_only"], false);
    assert_eq!(arr[0]["status"]["state"], "disconnected");
    let remote = arr.iter().find(|h| h["id"] == "ssh:h1").expect("remote lab profile listed");
    assert_eq!(remote["kind"], "ssh");
    assert_eq!(remote["name"], "lab box");
    assert_eq!(remote["read_only"], true, "remote hosts start read-only");
    assert_eq!(remote["allow_file_writes"], false);
    // Connecting a remote host whose credentials cannot be resolved says why.
    let r = c.call("host_connect", json!({"host": "ssh:h1"})).await;
    assert_eq!(r["status"], "error");
    assert!(r["message"].as_str().unwrap().contains("vault"), "{r}");

    c.connect().await;
    let hosts = c.call("hosts_list", json!({})).await;
    let st = &hosts[0]["status"];
    assert_eq!(st["state"], "connected");
    assert_eq!(st["api_version"], "1.47");
    assert_eq!(st["engine"], "docker");
    assert_eq!(st["transport"], "unix");
}

#[tokio::test]
async fn read_only_hosts_refuse_every_change_and_the_audit_log_records_it() {
    let c = ctx().await;
    c.connect().await;
    c.call("host_settings_set", json!({"host": "local", "read_only": true})).await;
    let e = c.fail("container_action", json!({"host": "local", "id": "web", "action": "stop"})).await;
    assert!(e.contains("read-only"), "{e}");
    assert!(c.fake.calls("POST", &format!("/containers/{}/stop", "web")).is_empty());
    // Reads still work.
    assert_eq!(c.call("containers_list", json!({"host": "local", "all": true})).await.as_array().unwrap().len(), 3);
    // Settings persist across hubs.
    let cfg = HubConfig { data_dir: c.data.path().to_path_buf(), local_socket: Some(c.fake.socket.clone()), docker_cli: None };
    let hub2 = Hub::new(cfg, Arc::new(|_: &str, _: Value| {}), Arc::new(NoProfiles));
    let hosts = hub2.call("hosts_list", json!({})).await.unwrap();
    assert_eq!(hosts[0]["read_only"], true);

    c.call("host_settings_set", json!({"host": "local", "read_only": false})).await;
    c.call("container_action", json!({"host": "local", "id": "web", "action": "stop"})).await;
    let audit = c.call("audit_list", json!({"host": "local"})).await;
    let entries = audit.as_array().unwrap();
    assert!(entries.iter().any(|e| e["action"] == "container.stop" && e["result"] == "refused"), "{audit}");
    assert!(entries.iter().any(|e| e["action"] == "container.stop" && e["result"] == "ok" && e["target"] == "web"), "{audit}");
    let raw = std::fs::read_to_string(c.data.path().join("squirrel/audit.jsonl")).unwrap();
    assert!(raw.lines().count() >= 2 && raw.lines().all(|l| serde_json::from_str::<Value>(l).is_ok()));
}

// ----------------------------------------------------------- containers

#[tokio::test]
async fn containers_list_has_state_health_ports_uptime_restart_and_compose() {
    let c = ctx().await;
    c.connect().await;
    let rows = c.call("containers_list", json!({"host": "local", "all": true})).await;
    let web = rows.as_array().unwrap().iter().find(|r| r["name"] == "web").unwrap();
    assert_eq!(web["state"], "running");
    assert_eq!(web["health"], "healthy");
    assert_eq!(web["image"], "nginx:1.27");
    assert_eq!(web["restart_policy"], "unless-stopped");
    assert_eq!(web["compose_project"], "shop");
    assert_eq!(web["compose_service"], "web");
    assert_eq!(web["ports"][0]["public_port"], 8080);
    assert_eq!(web["ports"][0]["ip"], "0.0.0.0");
    let up = web["uptime_s"].as_i64().unwrap();
    assert!((7100..7300).contains(&up), "{up}");
    assert_eq!(web["short_id"], &hex('1')[..12]);
    let old = rows.as_array().unwrap().iter().find(|r| r["name"] == "old").unwrap();
    assert_eq!(old["exit_code"], 1);
    assert!(old["uptime_s"].is_null());
    // Unconnected hosts are connected on first use.
    let c2 = ctx().await;
    assert_eq!(c2.call("containers_list", json!({"host": "local"})).await.as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn inspect_and_env_mask_secrets_unless_revealed() {
    let c = ctx().await;
    let insp = c.call("container_inspect", json!({"host": "local", "id": "web"})).await;
    let env: Vec<&str> = insp["Config"]["Env"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
    assert!(env.contains(&"API_TOKEN=••••••"), "{env:?}");
    assert!(env.contains(&"DB_PASSWORD=••••••"));
    assert!(env.contains(&"MODE=prod"));
    assert!(!insp.to_string().contains("hunter2"));
    let shown = c.call("container_inspect", json!({"host": "local", "id": "web", "reveal_env": true})).await;
    assert!(shown.to_string().contains("hunter2"));

    let env = c.call("container_env", json!({"host": "local", "id": "web"})).await;
    let tok = env.as_array().unwrap().iter().find(|e| e["key"] == "API_TOKEN").unwrap();
    assert_eq!(tok["secret"], true);
    assert_eq!(tok["masked"], true);
    assert_eq!(tok["value"], "••••••");
    let mode = env.as_array().unwrap().iter().find(|e| e["key"] == "MODE").unwrap();
    assert_eq!(mode["secret"], false);
    assert_eq!(mode["value"], "prod");
}

#[tokio::test]
async fn lifecycle_actions_and_destructive_ones_need_a_matching_confirm_token() {
    let c = ctx().await;
    for a in ["start", "stop", "restart", "pause", "unpause"] {
        c.call("container_action", json!({"host": "local", "id": "web", "action": a})).await;
        assert_eq!(c.fake.calls("POST", &format!("/containers/web/{a}")).len(), 1, "{a}");
    }
    // kill: refused without a token, and with a token for another target.
    let e = c.fail("container_action", json!({"host": "local", "id": "web", "action": "kill"})).await;
    assert!(e.contains("confirm"), "{e}");
    let other = c.token("container.kill", "db", Some("db")).await;
    assert!(c.fail("container_action", json!({"host": "local", "id": "web", "action": "kill", "confirm": other})).await.contains("confirm"));
    // Typing the wrong name does not get a token.
    assert!(c.fail("confirm_request", json!({"host": "local", "action": "container.kill", "target": "web", "typed": "wbe"})).await.contains("type"));
    let t = c.token("container.kill", "web", Some("web")).await;
    c.call("container_action", json!({"host": "local", "id": "web", "action": "kill", "signal": "SIGTERM", "confirm": t})).await;
    let k = c.fake.calls("POST", "/containers/web/kill");
    assert_eq!(k.len(), 1);
    assert_eq!(k[0].query("signal").as_deref(), Some("SIGTERM"));
    // A token is single-use.
    assert!(c.fail("container_action", json!({"host": "local", "id": "web", "action": "kill", "confirm": t})).await.contains("confirm"));

    // remove: volumes is its own explicit choice.
    let t = c.token("container.remove", "old", Some("old")).await;
    c.call("container_remove", json!({"host": "local", "id": "old", "volumes": false, "force": false, "confirm": t})).await;
    let d = c.fake.calls("DELETE", "/containers/old");
    assert_eq!(d[0].query("v").as_deref(), Some("0"));
    assert_eq!(d[0].query("force").as_deref(), Some("0"));
    // Bad identifiers never reach the engine.
    assert!(c.fail("container_action", json!({"host": "local", "id": "web;rm -rf", "action": "stop"})).await.contains("valid"));
    c.call("container_rename", json!({"host": "local", "id": "web", "name": "web2"})).await;
    assert_eq!(c.fake.calls("POST", "/containers/web/rename")[0].query("name").as_deref(), Some("web2"));
    assert!(c.fail("container_rename", json!({"host": "local", "id": "web", "name": "-x"})).await.contains("valid"));
}

#[tokio::test]
async fn logs_tail_since_timestamps_grep_tty_and_download() {
    let c = ctx().await;
    let lines = c.call("container_logs", json!({"host": "local", "id": "web", "tail": 50, "since": "10m", "timestamps": true})).await;
    let arr = lines.as_array().unwrap();
    assert_eq!(arr.len(), 3);
    assert_eq!(arr[0]["text"], "GET / 200");
    assert_eq!(arr[2]["stream"], "stderr");
    assert_eq!(arr[2]["ts"], "2024-05-01T10:00:02Z");
    let q = &c.fake.calls("GET", "/containers/web/logs")[0];
    assert_eq!(q.query("tail").as_deref(), Some("50"));
    assert_eq!(q.query("since").as_deref(), Some("10m"));
    assert_eq!(q.query("timestamps").as_deref(), Some("1"));
    let only = c.call("container_logs", json!({"host": "local", "id": "web", "grep": "404"})).await;
    assert_eq!(only.as_array().unwrap().len(), 1);
    // TTY containers send raw logs (no frame headers).
    let tty = c.call("container_logs", json!({"host": "local", "id": "old", "timestamps": true})).await;
    assert_eq!(tty[0]["text"], "tty line");
    assert!(c.fail("container_logs", json!({"host": "local", "id": "web", "since": "$(id)"})).await.contains("valid"));

    let out = c.data.path().join("web.log");
    let r = c.call("logs_download", json!({"host": "local", "id": "web", "path": out, "timestamps": true})).await;
    assert_eq!(r["lines"], 3);
    let text = std::fs::read_to_string(&out).unwrap();
    assert!(text.contains("2024-05-01T10:00:01Z GET /x 404"));
    // Never overwrites without asking.
    assert!(c.fail("logs_download", json!({"host": "local", "id": "web", "path": out})).await.contains("exists"));
}

#[tokio::test]
async fn follow_streams_logs_as_events_until_stopped() {
    let c = ctx().await;
    let id = c.call("logs_follow", json!({"host": "local", "id": "web", "tail": 10})).await;
    let sid = id["stream"].as_u64().unwrap();
    let ev = c.sink.wait_for("squirrel://logs", |v| v["stream"] == sid && v["lines"].as_array().is_some_and(|a| !a.is_empty()), 5).await.expect("log lines event");
    assert!(ev["lines"].to_string().contains("GET / 200"));
    assert_eq!(c.fake.calls("GET", "/containers/web/logs")[0].query("follow").as_deref(), Some("1"));
    c.sink.wait_for("squirrel://logs", |v| v["stream"] == sid && v["done"] == true, 5).await.expect("done event when the engine ends the stream");
    c.call("stream_stop", json!({"stream": sid})).await;
}

#[tokio::test]
async fn stats_snapshot_computes_cpu_memory_io_and_keeps_history() {
    let c = ctx().await;
    let s = c.call("stats_snapshot", json!({"host": "local"})).await;
    let arr = s.as_array().unwrap();
    assert_eq!(arr.len(), 2, "running containers only");
    let web = arr.iter().find(|x| x["name"] == "web").unwrap();
    assert!((web["cpu_percent"].as_f64().unwrap() - 80.0).abs() < 0.01, "{web}");
    assert_eq!(web["mem_used"], 800);
    assert_eq!(web["mem_limit"], 4000);
    assert!((web["mem_percent"].as_f64().unwrap() - 20.0).abs() < 0.01);
    assert_eq!(web["net_rx"], 11);
    assert_eq!(web["net_tx"], 22);
    assert_eq!(web["blk_read"], 305);
    assert_eq!(web["blk_write"], 400);
    assert_eq!(web["pids"], 7);
    c.call("stats_snapshot", json!({"host": "local"})).await;
    let h = c.call("stats_history", json!({"host": "local", "id": hex('1')})).await;
    assert_eq!(h.as_array().unwrap().len(), 2);
    let top = c.call("container_top", json!({"host": "local", "id": "web"})).await;
    assert_eq!(top["titles"][1], "PID");
}

#[tokio::test]
async fn exec_picks_a_shell_needs_confirmation_and_streams_a_terminal() {
    let c = ctx().await;
    let shells = c.call("exec_shells", json!({"host": "local", "id": "web"})).await;
    assert_eq!(shells, json!(["/bin/ash", "/bin/sh"]), "bash is absent in this image");
    assert!(c.fail("exec_open", json!({"host": "local", "id": "web", "shell": "/bin/sh", "cols": 80, "rows": 24})).await.contains("confirm"));
    let t = c.token("container.exec", "web", None).await;
    let r = c.call("exec_open", json!({"host": "local", "id": "web", "shell": "/bin/sh", "cols": 80, "rows": 24, "confirm": t})).await;
    let sid = r["session"].as_u64().unwrap();
    let create = &c.fake.calls("POST", "/containers/web/exec")[0];
    assert_eq!(create.json()["Cmd"], json!(["/bin/sh"]));
    assert_eq!(create.json()["Tty"], true);
    c.call("exec_write", json!({"session": sid, "data": "echo hi\n"})).await;
    let ev = c.sink.wait_for("squirrel://exec", |v| v["session"] == sid && v["data"].is_string(), 5).await.expect("terminal output");
    let bytes = base64::engine::general_purpose::STANDARD.decode(ev["data"].as_str().unwrap()).unwrap();
    assert_eq!(String::from_utf8_lossy(&bytes), "ECHO HI\n");
    c.call("exec_resize", json!({"session": sid, "cols": 120, "rows": 40})).await;
    let rz = c.fake.calls("POST", &format!("/exec/{}/resize", hex('f'))).pop().unwrap();
    assert_eq!(rz.query("w").as_deref(), Some("120"));
    assert_eq!(rz.query("h").as_deref(), Some("40"));
    c.call("exec_write", json!({"session": sid, "data": "exit\n"})).await;
    c.sink.wait_for("squirrel://exec", |v| v["session"] == sid && v["closed"] == true, 5).await.expect("closed event");
    assert!(c.fail("exec_open", json!({"host": "local", "id": "web", "shell": "/bin/sh -c id", "cols": 80, "rows": 24})).await.contains("valid"));
}

// --------------------------------------------------------------- stacks

#[tokio::test]
async fn stacks_are_detected_from_labels_and_run_compose_with_a_fixed_argv() {
    let c = ctx().await;
    let dir = c.compose_dir.path().to_string_lossy().into_owned();
    let file = format!("{dir}/compose.yaml");
    let stacks = c.call("stacks_list", json!({"host": "local"})).await;
    let arr = stacks.as_array().unwrap();
    assert_eq!(arr.len(), 1);
    assert_eq!(arr[0]["project"], "shop");
    assert_eq!(arr[0]["config_files"], json!([file]));
    assert_eq!(arr[0]["running"], 2);
    assert_eq!(arr[0]["total"], 2);
    assert_eq!(arr[0]["services"], json!(["db", "web"]));

    let r = c.call("stack_action", json!({"host": "local", "project": "shop", "action": "up"})).await;
    let sid = r["stream"].as_u64().unwrap();
    let done = c.sink.wait_for("squirrel://progress", |v| v["stream"] == sid && v["done"] == true, 10).await.expect("compose finished");
    assert_eq!(done["ok"], true, "{done}");
    assert!(c.sink.events("squirrel://progress").iter().any(|v| v["stream"] == sid && v["line"] == "step one"));
    let calls = cli_calls(c.compose_dir.path());
    assert_eq!(calls[0], ["compose", "-p", "shop", "--project-directory", &dir, "-f", &file, "up", "-d"].iter().map(|s| s.to_string()).collect::<Vec<_>>());

    // down needs a typed confirmation; volumes only when asked.
    assert!(c.fail("stack_action", json!({"host": "local", "project": "shop", "action": "down"})).await.contains("confirm"));
    let t = c.token("stack.down", "shop", Some("shop")).await;
    let r = c.call("stack_action", json!({"host": "local", "project": "shop", "action": "down", "confirm": t})).await;
    c.sink.wait_for("squirrel://progress", |v| v["stream"] == r["stream"] && v["done"] == true, 10).await.unwrap();
    let calls = cli_calls(c.compose_dir.path());
    assert_eq!(calls[1].last().unwrap(), "down");

    let pv = c.call("compose_read", json!({"host": "local", "path": file})).await;
    assert!(pv["text"].as_str().unwrap().contains("nginx:1.27"));
    assert_eq!(pv["writable"], true);
    let v = c.call("compose_validate", json!({"host": "local", "path": file})).await;
    assert_eq!(v["ok"], true);
    let calls = cli_calls(c.compose_dir.path());
    assert!(calls[2].contains(&"config".to_string()) && calls[2].contains(&"--quiet".to_string()), "{:?}", calls[2]);
    assert!(c.fail("compose_read", json!({"host": "local", "path": "/etc/passwd"})).await.contains("valid"));
}

#[tokio::test]
async fn compose_write_keeps_a_backup_and_new_stack_from_template_is_linted() {
    let c = ctx().await;
    let file = c.compose_dir.path().join("compose.yaml");
    let t = c.token("compose.write", &file.to_string_lossy(), None).await;
    let r = c.call("compose_write", json!({"host": "local", "path": file, "text": "services: {}\n", "confirm": t})).await;
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "services: {}\n");
    let backup = PathBuf::from(r["backup"].as_str().unwrap());
    assert!(backup.starts_with(c.data.path()), "backups live in the app data dir, not the stack folder");
    assert!(std::fs::read_to_string(backup).unwrap().contains("nginx:1.27"));

    let tpl = c.call("templates_list", json!({})).await;
    assert!(tpl.as_array().unwrap().iter().any(|t| t["id"] == "node"));
    let target = c.data.path().join("newapp");
    let r = c.call("stack_create", json!({"dir": target, "project": "newapp", "template": "node", "port": 3000})).await;
    let compose = std::fs::read_to_string(target.join("compose.yaml")).unwrap();
    assert!(compose.contains("read_only: true") && compose.contains("cap_drop:") && compose.contains("no-new-privileges:true"), "{compose}");
    assert!(compose.contains("name: newapp"));
    assert!(target.join("Dockerfile").exists() && target.join(".dockerignore").exists());
    assert!(r["lint"]["findings"].is_array(), "{r}");
    // Never overwrites an existing stack folder's files.
    assert!(c.fail("stack_create", json!({"dir": target, "project": "newapp", "template": "node"})).await.contains("exists"));
}

// --------------------------------------------------------------- images

#[tokio::test]
async fn images_list_dangling_used_by_remove_refuses_in_use_and_history() {
    let c = ctx().await;
    let imgs = c.call("images_list", json!({"host": "local"})).await;
    let arr = imgs.as_array().unwrap();
    let nginx = arr.iter().find(|i| i["tags"] == json!(["nginx:1.27"])).unwrap();
    assert_eq!(nginx["used_by"], json!(["web"]));
    assert_eq!(nginx["dangling"], false);
    let d = arr.iter().find(|i| i["id"] == format!("sha256:{}", hex('d'))).unwrap();
    assert_eq!(d["dangling"], true);
    assert_eq!(d["tags"], json!([]));
    let e = arr.iter().find(|i| i["id"] == format!("sha256:{}", hex('e'))).unwrap();
    assert_eq!(e["used_by"], json!(["old"]));

    let t = c.token("image.remove", "nginx:1.27", None).await;
    let err = c.fail("image_remove", json!({"host": "local", "id": "nginx:1.27", "confirm": t})).await;
    assert!(err.contains("in use") && err.contains("web"), "{err}");
    let t = c.token("image.remove", &format!("sha256:{}", hex('d')), None).await;
    c.call("image_remove", json!({"host": "local", "id": format!("sha256:{}", hex('d')), "confirm": t})).await;
    let del = c.fake.requests().into_iter().filter(|r| r.method == "DELETE" && r.route().starts_with("/images/")).collect::<Vec<_>>();
    assert_eq!(del.len(), 1);
    assert_eq!(del[0].query("force").as_deref(), Some("0"));

    let h = c.call("image_history", json!({"host": "local", "id": "nginx:1.27"})).await;
    assert_eq!(h[0]["created_by"], "/bin/sh -c #(nop) CMD");
    // Lint a local Dockerfile with mn-containers' rules.
    let df = c.data.path().join("Dockerfile");
    std::fs::write(&df, "FROM debian:latest\nRUN curl http://x | sh\n").unwrap();
    let lint = c.call("image_lint", json!({"path": df})).await;
    assert!(lint["findings"].as_array().unwrap().iter().any(|f| f["rule"] == "pipe-to-shell"), "{lint}");
    // Update checks contact registries only when asked.
    assert!(c.fail("image_updates", json!({"host": "local"})).await.contains("network"));
}

#[test]
fn registry_references_and_update_comparison() {
    use mn_squirrel::registry::{compare, parse_challenge, RegistryRef, UpdateState};
    let r = RegistryRef::parse("nginx:1.27").unwrap();
    assert_eq!((r.registry.as_str(), r.repository.as_str(), r.tag.as_str()), ("registry-1.docker.io", "library/nginx", "1.27"));
    let r = RegistryRef::parse("ghcr.io/org/app").unwrap();
    assert_eq!((r.registry.as_str(), r.repository.as_str(), r.tag.as_str()), ("ghcr.io", "org/app", "latest"));
    let r = RegistryRef::parse("localhost:5000/x:y").unwrap();
    assert_eq!(r.registry, "localhost:5000");
    assert!(RegistryRef::parse("nginx@sha256:".to_string().as_str()).is_none());
    let local = vec![format!("nginx@sha256:{}", hex('9'))];
    assert_eq!(compare(&local, "library/nginx", &format!("sha256:{}", hex('9'))), UpdateState::UpToDate);
    assert_eq!(compare(&local, "library/nginx", &format!("sha256:{}", hex('8'))), UpdateState::UpdateAvailable);
    assert_eq!(compare(&[], "library/nginx", &format!("sha256:{}", hex('8'))), UpdateState::LocalOnly);
    let ch = parse_challenge(r#"Bearer realm="https://auth.docker.io/token",service="registry.docker.io",scope="repository:library/nginx:pull""#).unwrap();
    assert_eq!(ch.realm, "https://auth.docker.io/token");
    assert_eq!(ch.service.as_deref(), Some("registry.docker.io"));
    assert_eq!(ch.scope.as_deref(), Some("repository:library/nginx:pull"));
}

// ----------------------------------------------------- volumes, networks

#[tokio::test]
async fn volumes_and_networks_list_users_sizes_and_refuse_in_use_removal() {
    let c = ctx().await;
    let vols = c.call("volumes_list", json!({"host": "local", "sizes": true})).await;
    let data = vols.as_array().unwrap().iter().find(|v| v["name"] == "shop-data").unwrap();
    assert_eq!(data["users"], json!(["db"]));
    assert_eq!(data["size"], 123_456);
    assert_eq!(data["compose_project"], "shop");
    let t = c.token("volume.remove", "shop-data", Some("shop-data")).await;
    assert!(c.fail("volume_remove", json!({"host": "local", "name": "shop-data", "confirm": t})).await.contains("in use"));
    let t = c.token("volume.remove", "spare", Some("spare")).await;
    c.call("volume_remove", json!({"host": "local", "name": "spare", "confirm": t})).await;
    assert_eq!(c.fake.calls("DELETE", "/volumes/spare").len(), 1);
    let v = c.call("volume_create", json!({"host": "local", "name": "mn-x", "labels": {"a": "b"}})).await;
    assert_eq!(v["name"], "mn-x");

    let nets = c.call("networks_list", json!({"host": "local"})).await;
    let shop = nets.as_array().unwrap().iter().find(|n| n["name"] == "shop_default").unwrap();
    assert_eq!(shop["users"], json!(["db", "web"]));
    assert_eq!(shop["subnets"], json!(["172.20.0.0/16"]));
    let bridge = nets.as_array().unwrap().iter().find(|n| n["name"] == "bridge").unwrap();
    assert_eq!(bridge["builtin"], true);
    let t = c.token("network.remove", "bridge", Some("bridge")).await;
    assert!(c.fail("network_remove", json!({"host": "local", "id": "bridge", "confirm": t})).await.contains("built-in"));
    let t = c.token("network.remove", "shop_default", Some("shop_default")).await;
    assert!(c.fail("network_remove", json!({"host": "local", "id": "shop_default", "confirm": t})).await.contains("in use"));
    let t = c.token("network.remove", "stale_net", Some("stale_net")).await;
    c.call("network_remove", json!({"host": "local", "id": "stale_net", "confirm": t})).await;
    c.call("network_create", json!({"host": "local", "name": "mn-net", "driver": "bridge", "internal": true})).await;
    assert_eq!(c.fake.calls("POST", "/networks/create")[0].json()["Internal"], true);
}

#[tokio::test]
async fn volume_backup_streams_a_read_only_archive_and_restore_never_overwrites() {
    // The archive the fake engine serves for the volume.
    let mut tarball = Vec::new();
    {
        let mut b = tar::Builder::new(&mut tarball);
        let mut h = tar::Header::new_gnu();
        h.set_size(5);
        h.set_mode(0o644);
        h.set_cksum();
        b.append_data(&mut h, "volume/hello.txt", &b"hello"[..]).unwrap();
        b.finish().unwrap();
    }
    let served = tarball.clone();
    let extra: Extra = Arc::new(move |r: &Req| {
        let route = r.route();
        if r.method == "POST" && route == "/containers/create" {
            return Some(Reply::Json(201, json!({"Id": hex('c'), "Warnings": []})));
        }
        if r.method == "GET" && route == format!("/containers/{}/archive", hex('c')) {
            return Some(Reply::Chunked(200, "application/x-tar", served.chunks(100).map(|c| c.to_vec()).collect()));
        }
        if r.method == "PUT" && route == format!("/containers/{}/archive", hex('c')) {
            return Some(Reply::Bytes(200, "text/plain", vec![]));
        }
        if r.method == "POST" && route == format!("/containers/{}/wait", hex('c')) {
            return Some(Reply::Json(200, json!({"StatusCode": 0})));
        }
        None
    });
    let c = ctx_with(Some(extra), Arc::new(NoProfiles)).await;
    let out = c.data.path().join("backups");
    std::fs::create_dir_all(&out).unwrap();
    let r = c.call("volume_backup", json!({"host": "local", "name": "shop-data", "dest_dir": out})).await;
    let sid = r["stream"].as_u64().unwrap();
    let done = c.sink.wait_for("squirrel://progress", |v| v["stream"] == sid && v["done"] == true, 10).await.expect("backup done");
    assert_eq!(done["ok"], true, "{done}");
    let path = PathBuf::from(done["result"]["path"].as_str().unwrap());
    assert!(path.to_string_lossy().ends_with(".tar.zst"));
    let decoded = zstd::decode_all(std::fs::File::open(&path).unwrap()).unwrap();
    assert_eq!(decoded, tarball);
    // The helper container mounted the volume read-only, never ran, and was removed.
    let create = &c.fake.calls("POST", "/containers/create")[0];
    let body = create.json();
    assert!(create.query("name").unwrap().starts_with("mn-squirrel-helper-"));
    assert_eq!(body["HostConfig"]["Mounts"][0]["ReadOnly"], true);
    assert_eq!(body["HostConfig"]["Mounts"][0]["Source"], "shop-data");
    assert_eq!(body["Labels"]["dev.makersnotebook.squirrel"], "helper");
    assert!(c.fake.calls("POST", &format!("/containers/{}/start", hex('c'))).is_empty());
    assert_eq!(c.fake.calls("DELETE", &format!("/containers/{}", hex('c'))).len(), 1);
    assert!(path.with_extension("zst.json").exists() || PathBuf::from(format!("{}.json", path.display())).exists(), "manifest written");

    // Restore into an existing volume: refused without the overwrite confirmation.
    let e = c.fail("volume_restore", json!({"host": "local", "archive": path, "name": "spare"})).await;
    assert!(e.contains("exists"), "{e}");
    let r = c.call("volume_restore", json!({"host": "local", "archive": path, "name": "restored-vol"})).await;
    let done = c.sink.wait_for("squirrel://progress", |v| v["stream"] == r["stream"] && v["done"] == true, 10).await.unwrap();
    assert_eq!(done["ok"], true, "{done}");
    assert_eq!(c.fake.calls("POST", "/volumes/create")[0].json()["Name"], "restored-vol");
    // The exact backup tar goes into the helper as one file, and the helper
    // (no network) extracts it as root so ownership and modes survive.
    let put = &c.fake.calls("PUT", &format!("/containers/{}/archive", hex('c')))[0];
    let mut outer = tar::Archive::new(&put.body[..]);
    let mut entries = outer.entries().unwrap();
    let mut e = entries.next().unwrap().unwrap();
    assert_eq!(e.path().unwrap().to_string_lossy(), "mn-squirrel-restore.tar");
    let mut inner = Vec::new();
    std::io::Read::read_to_end(&mut e, &mut inner).unwrap();
    assert_eq!(inner, tarball, "the exact tar went back in");
    let creates = c.fake.calls("POST", "/containers/create");
    let restore_helper = creates.last().unwrap().json();
    assert_eq!(restore_helper["Cmd"], json!(["tar", "-xpf", "/mn-squirrel-restore.tar", "-C", "/"]));
    assert_eq!(restore_helper["HostConfig"]["Mounts"][0]["ReadOnly"], false);
    assert_eq!(restore_helper["NetworkDisabled"], true);
    assert_eq!(c.fake.calls("POST", &format!("/containers/{}/start", hex('c'))).len(), 1);
    assert_eq!(c.fake.calls("POST", &format!("/containers/{}/wait", hex('c'))).len(), 1);
}

// --------------------------------------------------------------- system

#[tokio::test]
async fn cleanup_plan_lists_exact_items_and_execution_removes_only_those() {
    let c = ctx().await;
    let plan = c.call("cleanup_plan", json!({"host": "local", "older_than_days": 7})).await;
    let items = plan["items"].as_array().unwrap();
    let ids: Vec<(&str, &str)> = items.iter().map(|i| (i["kind"].as_str().unwrap(), i["name"].as_str().unwrap())).collect();
    assert!(ids.contains(&("container", "old")), "{ids:?}");
    assert!(ids.contains(&("network", "stale_net")), "{ids:?}");
    assert!(items.iter().any(|i| i["kind"] == "image" && i["id"] == format!("sha256:{}", hex('d'))));
    assert!(!items.iter().any(|i| i["id"] == format!("sha256:{}", hex('e'))), "image used by a container is kept");
    assert!(!ids.iter().any(|(_, n)| *n == "web" || *n == "db" || *n == "bridge" || *n == "host" || *n == "shop_default"));
    assert!(items.iter().any(|i| i["kind"] == "build_cache" && i["id"] == "bc1abcdefghijklmnopqrstuv"));
    assert!(!items.iter().any(|i| i["id"] == "bc2abcdefghijklmnopqrstuv"), "recently used cache is kept");
    assert!(plan["total_bytes"].as_u64().unwrap() > 0);

    let pid = plan["plan_id"].as_str().unwrap();
    assert!(c.fail("cleanup_execute", json!({"host": "local", "plan_id": pid, "item_ids": [hex('3')]})).await.contains("confirm"));
    let t = c.token("cleanup.execute", pid, None).await;
    let r = c.call("cleanup_execute", json!({"host": "local", "plan_id": pid, "item_ids": [hex('3'), "bc1abcdefghijklmnopqrstuv", hex('1')], "confirm": t})).await;
    assert_eq!(r["removed"].as_array().unwrap().len(), 2, "{r}");
    assert!(r["skipped"].as_array().unwrap().iter().any(|s| s["id"] == hex('1')), "not in the plan: skipped");
    // Only the listed container went, by id; no prune endpoint without an id filter.
    let deletes: Vec<String> = c.fake.requests().into_iter().filter(|r| r.method == "DELETE").map(|r| r.route()).collect();
    assert_eq!(deletes, vec![format!("/containers/{}", hex('3'))]);
    let prunes = c.fake.calls("POST", "/build/prune");
    assert_eq!(prunes.len(), 1);
    assert_eq!(prunes[0].query("filters").as_deref(), Some(r#"{"id":["bc1abcdefghijklmnopqrstuv"]}"#));
    assert!(c.fake.requests().iter().all(|r| !r.route().ends_with("/prune") || r.route() == "/build/prune"), "no blanket prune calls");
    // Plans are single-use.
    let t = c.token("cleanup.execute", pid, None).await;
    assert!(c.fail("cleanup_execute", json!({"host": "local", "plan_id": pid, "item_ids": [hex('3')], "confirm": t})).await.contains("plan"));
}

#[tokio::test]
async fn system_info_and_disk_usage() {
    let c = ctx().await;
    let info = c.call("system_info", json!({"host": "local"})).await;
    assert_eq!(info["name"], "box");
    assert_eq!(info["cpus"], 24);
    assert_eq!(info["containers_running"], 2);
    let df = c.call("system_df", json!({"host": "local"})).await;
    assert_eq!(df["volumes_bytes"], 123_498);
    assert_eq!(df["build_cache_bytes"], 1_002_000);
    assert!(df["images_bytes"].as_u64().unwrap() > 0);
}

// --------------------------------------------------------------- alerts

#[tokio::test]
async fn watched_containers_raise_alerts_and_restart_once_if_unhealthy() {
    let n = now();
    let ev = |action: &str, attrs: Value| serde_json::to_vec(&json!({"Type": "container", "Action": action, "Actor": {"ID": hex('1'), "Attributes": attrs}, "time": n, "timeNano": n * 1_000_000_000})).unwrap();
    let mut chunks = vec![
        [ev("health_status: unhealthy", json!({"name": "web"})), b"\n".to_vec()].concat(),
        [ev("health_status: unhealthy", json!({"name": "web"})), b"\n".to_vec()].concat(),
        [ev("oom", json!({"name": "web"})), b"\n".to_vec()].concat(),
        [ev("die", json!({"name": "web", "exitCode": "137"})), b"\n".to_vec()].concat(),
    ];
    for _ in 0..3 {
        chunks.push([ev("start", json!({"name": "web"})), b"\n".to_vec()].concat());
    }
    chunks.push([ev("die", json!({"name": "other", "exitCode": "1"})), b"\n".to_vec()].concat());
    let extra: Extra = Arc::new(move |r: &Req| (r.method == "GET" && r.route() == "/events").then(|| Reply::Chunked(200, "application/json", chunks.clone())));
    let c = ctx_with(Some(extra), Arc::new(NoProfiles)).await;
    c.connect().await;
    c.call("watch_set", json!({"rule": {"host": "local", "target": "web", "restart_once_if_unhealthy": true}})).await;
    let kinds = ["unhealthy", "oom", "exit", "restart_loop"];
    for k in kinds {
        c.sink.wait_for("squirrel://alert", |v| v["kind"] == k && v["container"] == "web", 10).await.unwrap_or_else(|| panic!("no {k} alert; got {:?}", c.sink.events("squirrel://alert")));
    }
    assert!(!c.sink.events("squirrel://alert").iter().any(|v| v["container"] == "other"), "unwatched containers stay quiet");
    let exit = c.sink.events("squirrel://alert").into_iter().find(|v| v["kind"] == "exit").unwrap();
    assert!(exit["message"].as_str().unwrap().contains("137"));
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(c.fake.calls("POST", &format!("/containers/{}/restart", hex('1'))).len(), 1, "restarted exactly once for two unhealthy events");
    let audit = c.call("audit_list", json!({"host": "local"})).await;
    assert!(audit.as_array().unwrap().iter().any(|e| e["action"] == "rule.restart_once_if_unhealthy"));
    let rules = c.call("watch_list", json!({})).await;
    assert_eq!(rules.as_array().unwrap().len(), 1);
    let id = rules[0]["id"].as_str().unwrap().to_string();
    c.call("watch_remove", json!({"id": id})).await;
    assert!(c.call("watch_list", json!({})).await.as_array().unwrap().is_empty());
}

// --------------------------------------------------------------- checks

#[tokio::test]
async fn security_checks_flag_risky_configuration() {
    let c = ctx().await;
    let rep = c.call("checks_run", json!({"host": "local", "image_age_days": 180})).await;
    let f = rep["findings"].as_array().unwrap();
    let has = |name: &str, check: &str| f.iter().any(|x| x["container"] == name && x["check"] == check);
    assert!(has("web", "public-port"), "{rep}");
    assert!(has("web", "root-user"));
    assert!(has("web", "writable-rootfs"));
    assert!(!has("web", "no-healthcheck"));
    assert!(!has("web", "no-restart-policy"));
    assert!(has("db", "privileged"));
    assert!(has("db", "docker-socket"));
    assert!(has("db", "no-healthcheck"));
    assert!(has("db", "no-restart-policy"));
    assert!(has("db", "old-image"), "postgres image is 400 days old");
    assert!(!has("db", "root-user") && !has("db", "public-port") && !has("db", "writable-rootfs"));
    assert!(has("old", "host-network"));
    assert!(has("old", "latest-tag"));
    assert!(has("old", "root-user"));
    let sev = f.iter().find(|x| x["check"] == "privileged").unwrap()["severity"].clone();
    assert_eq!(sev, "high");
    assert!(rep["scanner"]["hint"].as_str().unwrap_or("").contains("trivy") || rep["scanner"]["available"].as_array().is_some_and(|a| !a.is_empty()));
}

#[tokio::test]
async fn unknown_commands_and_bad_args_are_errors_not_panics() {
    let c = ctx().await;
    assert!(c.fail("rm_rf", json!({})).await.contains("unknown"));
    assert!(c.fail("containers_list", json!({"host": 5})).await.len() > 3);
    assert!(c.fail("containers_list", json!({"host": "nope"})).await.contains("host"));
}

#[tokio::test]
async fn watched_hosts_connect_at_startup_so_alerts_fire_without_opening_the_ui() {
    let n = now();
    let die = [serde_json::to_vec(&json!({"Type": "container", "Action": "die", "Actor": {"ID": hex('1'), "Attributes": {"name": "web", "exitCode": "3"}}, "time": n})).unwrap(), b"\n".to_vec()].concat();
    let extra: Extra = Arc::new(move |r: &Req| (r.method == "GET" && r.route() == "/events").then(|| Reply::Chunked(200, "application/json", vec![die.clone()])));
    let c = ctx_with(Some(extra), Arc::new(NoProfiles)).await;
    // A rule saved in an earlier session (the host was never connected now).
    c.call("watch_set", json!({"rule": {"host": "local", "target": "web"}})).await;
    // The app starts again: a fresh hub over the same data folder.
    let sink = Sink::default();
    let s2 = sink.clone();
    let cfg = HubConfig { data_dir: c.data.path().to_path_buf(), local_socket: Some(c.fake.socket.clone()), docker_cli: None };
    let hub = Hub::new(cfg, Arc::new(move |name: &str, v: Value| s2.0.lock().unwrap().push((name.to_string(), v))), Arc::new(NoProfiles));
    let res = hub.autoconnect().await;
    assert_eq!(res.len(), 1, "{res:?}");
    assert_eq!(res[0].0, "local");
    assert!(res[0].1.is_ok(), "{res:?}");
    sink.wait_for("squirrel://alert", |v| v["kind"] == "exit" && v["container"] == "web", 10).await.unwrap_or_else(|| panic!("no alert; events {:?}", sink.events("squirrel://alert")));
    let hosts = hub.call("hosts_list", json!({})).await.unwrap();
    assert_eq!(hosts[0]["status"]["state"], "connected");
}

#[tokio::test]
async fn startup_autoconnect_does_nothing_without_rules_and_reports_failures() {
    let c = ctx().await;
    assert!(c.hub.autoconnect().await.is_empty(), "no watch rules: no connections at start-up");
    // A rule on a host whose engine is gone: the failure is returned (to be logged), not panicked.
    c.call("watch_set", json!({"rule": {"host": "local", "target": "web"}})).await;
    let cfg = HubConfig { data_dir: c.data.path().to_path_buf(), local_socket: Some(c.data.path().join("no-such.sock")), docker_cli: None };
    let hub = Hub::new(cfg, Arc::new(|_: &str, _: Value| {}), Arc::new(NoProfiles));
    let res = hub.autoconnect().await;
    assert_eq!(res.len(), 1);
    assert!(res[0].1.is_err(), "{res:?}");
}
