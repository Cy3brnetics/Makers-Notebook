//! Read-only integration test against a real remote engine over SSH. Runs
//! only with `MN_SQUIRREL_REMOTE=1`:
//!
//!     MN_SQUIRREL_REMOTE=1 cargo test -p mn-squirrel --test remote -- --nocapture
//!
//! Target: `MN_SQUIRREL_REMOTE_HOST` (default 10.42.0.3), user
//! `MN_SQUIRREL_REMOTE_USER` (default rocks), key `~/.ssh/id_ed25519`. The
//! server's key must already be in `~/.ssh/known_hosts`; its fingerprint is
//! checked against that file (via `ssh-keygen -F`) before connecting.
//!
//! **No state changes on the remote host**: it only lists containers and
//! images, inspects one container and reads its logs and stats. The host is
//! read-only in Squirrel (the default for remote hosts), and the test makes
//! no mutating call at all. It prints container names only — no env, no
//! secrets.

mod common;

use mn_remote::{Auth, HostProfile, KnownHosts};
use mn_squirrel::{Hub, HubConfig, SshProfiles, SshTarget};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::Arc;

struct Profiles {
    profile: HostProfile,
    key: PathBuf,
    known: PathBuf,
}

impl SshProfiles for Profiles {
    fn profiles(&self) -> Vec<HostProfile> {
        vec![self.profile.clone()]
    }
    fn resolve(&self, _: &str) -> Result<SshTarget, String> {
        let key = russh::keys::load_secret_key(&self.key, None).map_err(|e| e.to_string())?;
        Ok(SshTarget { profile: self.profile.clone(), auth: Auth::Key(Box::new(key)), known_hosts: KnownHosts::new(&self.known) })
    }
}

fn known_fingerprints(host: &str) -> Vec<String> {
    let kh = PathBuf::from(std::env::var("HOME").unwrap()).join(".ssh/known_hosts");
    let out = std::process::Command::new("ssh-keygen").arg("-F").arg(host).arg("-l").arg("-f").arg(kh).output().expect("ssh-keygen");
    String::from_utf8_lossy(&out.stdout).lines().filter(|l| !l.starts_with('#')).filter_map(|l| l.split_whitespace().find(|w| w.starts_with("SHA256:")).map(str::to_string)).collect()
}

async fn connect(hub: &Arc<Hub>, fps: &[String]) -> Value {
    let r = hub.call("host_connect", json!({"host": "ssh:remote"})).await.unwrap();
    if r["status"] == "unknown_host" {
        let fp = r["fingerprint"].as_str().unwrap().to_string();
        assert!(fps.contains(&fp), "server key {fp} is not in ~/.ssh/known_hosts ({fps:?}); refusing");
        return hub.call("host_connect", json!({"host": "ssh:remote", "accept_fingerprint": fp})).await.unwrap();
    }
    r
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn remote_read_only_listing_inspect_logs_and_stats() {
    if std::env::var("MN_SQUIRREL_REMOTE").ok().as_deref() != Some("1") {
        eprintln!("skipped: set MN_SQUIRREL_REMOTE=1 to run the read-only remote test");
        return;
    }
    let host = std::env::var("MN_SQUIRREL_REMOTE_HOST").unwrap_or_else(|_| "10.42.0.3".into());
    let user = std::env::var("MN_SQUIRREL_REMOTE_USER").unwrap_or_else(|_| "rocks".into());
    let target = std::env::var("MN_SQUIRREL_REMOTE_CONTAINER").unwrap_or_else(|_| "makers-notebook-server".into());
    let fps = known_fingerprints(&host);
    assert!(!fps.is_empty(), "{host} is not in ~/.ssh/known_hosts");
    let data = tempfile::tempdir().unwrap();
    let profiles = Arc::new(Profiles {
        profile: HostProfile { id: "remote".into(), name: "remote".into(), host: host.clone(), port: 22, user },
        key: PathBuf::from(std::env::var("HOME").unwrap()).join(".ssh/id_ed25519"),
        known: data.path().join("known_hosts"),
    });

    for transport in ["auto", "dial-stdio"] {
        let hub = Hub::new(HubConfig { data_dir: data.path().join(transport), local_socket: None, docker_cli: None }, Arc::new(|_: &str, _: Value| {}), profiles.clone());
        let hosts = hub.call("hosts_list", json!({})).await.unwrap();
        let h = hosts.as_array().unwrap().iter().find(|h| h["id"] == "ssh:remote").unwrap().clone();
        assert_eq!(h["read_only"], true, "remote hosts start read-only");
        if transport != "auto" {
            // A local setting only; nothing changes on the remote host.
            hub.call("host_settings_set", json!({"host": "ssh:remote", "transport": transport, "read_only": true})).await.unwrap();
        }
        let c = connect(&hub, &fps).await;
        assert_eq!(c["status"], "connected", "{c}");
        eprintln!("[{transport}] connected: engine {} {} API {} via {} — {}{}", c["engine"], c["version"], c["api_version"], c["transport"], c["endpoint"], c["note"].as_str().map(|n| format!(" (note: {n})")).unwrap_or_default());

        let rows = hub.call("containers_list", json!({"host": "ssh:remote", "all": true})).await.unwrap();
        let names: Vec<&str> = rows.as_array().unwrap().iter().map(|r| r["name"].as_str().unwrap()).collect();
        eprintln!("[{transport}] containers ({}): {}", names.len(), names.join(", "));
        if transport != "auto" {
            continue;
        }
        assert!(names.contains(&target.as_str()), "{target} not found");
        let imgs = hub.call("images_list", json!({"host": "ssh:remote"})).await.unwrap();
        eprintln!("[{transport}] images: {}", imgs.as_array().unwrap().len());
        let stacks = hub.call("stacks_list", json!({"host": "ssh:remote"})).await.unwrap();
        eprintln!("[{transport}] compose stacks: {}", stacks.as_array().unwrap().iter().map(|s| s["project"].as_str().unwrap_or("")).collect::<Vec<_>>().join(", "));

        let insp = hub.call("container_inspect", json!({"host": "ssh:remote", "id": target})).await.unwrap();
        assert_eq!(insp["Name"], format!("/{target}"));
        let st = &insp["State"];
        eprintln!("[{transport}] inspect {target}: status {} restart {} image {}", st["Status"], insp["HostConfig"]["RestartPolicy"]["Name"], insp["Config"]["Image"]);
        let logs = hub.call("container_logs", json!({"host": "ssh:remote", "id": target, "tail": 20, "timestamps": true})).await.unwrap();
        eprintln!("[{transport}] logs: {} lines read (not printed)", logs.as_array().unwrap().len());
        let stats = hub.call("stats_snapshot", json!({"host": "ssh:remote"})).await.unwrap();
        let mine = stats.as_array().unwrap().iter().find(|s| s["name"] == target.as_str()).cloned();
        if let Some(s) = mine {
            eprintln!("[{transport}] stats {target}: cpu {:.2}% mem {} B", s["cpu_percent"].as_f64().unwrap_or(0.0), s["mem_used"]);
        } else {
            eprintln!("[{transport}] stats: {target} is not running");
        }
        let checks = hub.call("checks_run", json!({"host": "ssh:remote"})).await.unwrap();
        eprintln!("[{transport}] checks: {} findings (not printed)", checks["findings"].as_array().unwrap().len());
        let audit = hub.call("audit_list", json!({"host": "ssh:remote"})).await.unwrap();
        assert!(audit.as_array().unwrap().iter().all(|e| e["action"] == "host.settings"), "no changes were attempted: {audit}");
        hub.call("host_disconnect", json!({"host": "ssh:remote"})).await.unwrap();
    }
}
