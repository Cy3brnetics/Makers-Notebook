//! Hard-coded security checks over container inspect data. Deterministic
//! rules, no scoring model. CVE scanning is offered only when `trivy` or
//! `grype` is on PATH.

use serde::Serialize;
use serde_json::Value;
use std::collections::HashMap;
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Finding {
    pub container: String,
    pub container_id: String,
    pub check: String,
    /// `high`, `medium`, `low`
    pub severity: String,
    pub message: String,
    pub fix: String,
}

const DANGEROUS_CAPS: &[&str] = &["ALL", "SYS_ADMIN", "NET_ADMIN", "SYS_PTRACE", "SYS_MODULE", "DAC_READ_SEARCH", "SYS_RAWIO"];
const SENSITIVE: &[&str] = &["/", "/etc", "/root", "/proc", "/sys", "/boot", "/dev", "/var/run", "/run", "/home"];

fn str_at<'a>(v: &'a Value, p: &str) -> &'a str {
    v.pointer(p).and_then(Value::as_str).unwrap_or("")
}

/// Run every check on one inspect document. `image_created` is the image's
/// creation time (unix seconds) if known.
pub fn check_container(inspect: &Value, image_created: Option<i64>, image_age_days: u32) -> Vec<Finding> {
    let name = str_at(inspect, "/Name").trim_start_matches('/').to_string();
    let id = str_at(inspect, "/Id").to_string();
    let mut out = Vec::new();
    let mut add = |check: &str, severity: &str, message: String, fix: &str| out.push(Finding { container: name.clone(), container_id: id.clone(), check: check.into(), severity: severity.into(), message, fix: fix.into() });
    let hc = inspect.get("HostConfig").cloned().unwrap_or(Value::Null);
    if hc.get("Privileged").and_then(Value::as_bool).unwrap_or(false) {
        add("privileged", "high", "runs privileged: full access to the host's devices and kernel".into(), "drop `privileged: true`; add only the capabilities or devices it needs");
    }
    if str_at(&hc, "/NetworkMode") == "host" {
        add("host-network", "medium", "uses the host network: every port it opens is on the host".into(), "use a bridge network and publish only the ports you need");
    }
    if str_at(&hc, "/PidMode") == "host" {
        add("host-pid", "high", "shares the host's process namespace".into(), "remove `pid: host`");
    }
    if str_at(&hc, "/IpcMode") == "host" {
        add("host-ipc", "medium", "shares the host's IPC namespace".into(), "remove `ipc: host`");
    }
    let caps: Vec<String> = hc.get("CapAdd").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(|c| c.trim_start_matches("CAP_").to_ascii_uppercase()).collect()).unwrap_or_default();
    let bad: Vec<&String> = caps.iter().filter(|c| DANGEROUS_CAPS.contains(&c.as_str())).collect();
    if !bad.is_empty() {
        add("dangerous-caps", "high", format!("adds capabilities {}", bad.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")), "remove cap_add entries it does not strictly need");
    }
    let secopt: Vec<String> = hc.get("SecurityOpt").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default();
    if secopt.iter().any(|o| o.contains("seccomp=unconfined") || o.contains("seccomp:unconfined") || o.contains("apparmor=unconfined") || o.contains("apparmor:unconfined")) {
        add("unconfined", "medium", "seccomp or AppArmor is disabled".into(), "remove the `unconfined` security_opt");
    }
    for m in inspect.get("Mounts").and_then(Value::as_array).into_iter().flatten() {
        let src = str_at(m, "/Source");
        if src.ends_with("docker.sock") || src.ends_with("podman.sock") {
            add("docker-socket", "high", format!("mounts the engine socket {src}: root on the host for anyone in this container"), "remove the socket mount, or use a read-only socket proxy that allows only what it needs");
        } else if str_at(m, "/Type") == "bind" && SENSITIVE.contains(&(if src == "/" { "/" } else { src.trim_end_matches('/') })) && m.get("RW").and_then(Value::as_bool).unwrap_or(true) {
            add("sensitive-mount", "high", format!("mounts host path {src} writable"), "mount only the folder it needs, read-only (`:ro`)");
        }
    }
    let user = str_at(inspect, "/Config/User");
    if user.is_empty() || user == "root" || user == "0" || user.starts_with("0:") || user.starts_with("root:") {
        add("root-user", "medium", "runs as root".into(), "set `user:` to a non-root uid (images often have one, e.g. 65532 or 1000)");
    }
    let hcheck = inspect.pointer("/Config/Healthcheck");
    let no_hc = match hcheck {
        None | Some(Value::Null) => true,
        Some(h) => h.get("Test").and_then(Value::as_array).is_some_and(|t| t.first().and_then(Value::as_str) == Some("NONE")),
    };
    if no_hc {
        add("no-healthcheck", "low", "has no healthcheck: failures only show up as exits".into(), "add a `healthcheck:` that probes the service");
    }
    let image = str_at(inspect, "/Config/Image");
    if !image.contains('@') {
        let last = image.rsplit('/').next().unwrap_or(image);
        if !last.contains(':') || last.ends_with(":latest") {
            add("latest-tag", "low", format!("image {image} uses `latest` (or no tag) without a digest: what runs can change on the next pull"), "pin a version tag and digest (`image:1.2.3@sha256:…`)");
        }
    }
    if !hc.get("ReadonlyRootfs").and_then(Value::as_bool).unwrap_or(false) {
        add("writable-rootfs", "low", "root filesystem is writable".into(), "set `read_only: true` and give it `tmpfs: [/tmp]` and volumes for data");
    }
    let mut public = Vec::new();
    if let Some(pb) = hc.get("PortBindings").and_then(Value::as_object) {
        for (port, binds) in pb {
            for b in binds.as_array().into_iter().flatten() {
                let ip = str_at(b, "/HostIp");
                if (ip.is_empty() || ip == "0.0.0.0" || ip == "::") && !str_at(b, "/HostPort").is_empty() {
                    public.push(format!("{}→{port}", str_at(b, "/HostPort")));
                }
            }
        }
    }
    if !public.is_empty() {
        public.sort();
        add("public-port", "medium", format!("publishes {} on all interfaces (0.0.0.0)", public.join(", ")), "bind to 127.0.0.1 (`127.0.0.1:8080:80`) unless it must be reachable from the network");
    }
    let rp = str_at(&hc, "/RestartPolicy/Name");
    if rp.is_empty() || rp == "no" {
        add("no-restart-policy", "low", "no restart policy: it stays down after a crash or reboot".into(), "set `restart: unless-stopped` (or on-failure)");
    }
    if let Some(c) = image_created {
        let days = (crate::time::now_s() - c) / 86_400;
        if days > image_age_days as i64 {
            add("old-image", "low", format!("image is {days} days old (older than {image_age_days})"), "pull a current version of the image and recreate the container");
        }
    }
    out
}

pub fn severity_rank(s: &str) -> u8 {
    match s {
        "high" => 0,
        "medium" => 1,
        _ => 2,
    }
}

/// Image id → created (unix seconds), from `/images/json`.
pub fn image_ages(images: &[Value]) -> HashMap<String, i64> {
    images.iter().filter_map(|i| Some((i.get("Id")?.as_str()?.to_string(), i.get("Created")?.as_i64()?))).collect()
}

#[derive(Debug, Clone, Serialize)]
pub struct Scanner {
    pub name: String,
    pub path: PathBuf,
}

/// `trivy` / `grype` on PATH (local host only).
pub fn scanners() -> Vec<Scanner> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut out = Vec::new();
    for name in ["trivy", "grype"] {
        if let Some(p) = std::env::split_paths(&path).map(|d| d.join(name)).find(|p| p.is_file()) {
            out.push(Scanner { name: name.into(), path: p });
        }
    }
    out
}

pub fn scanner_hint(found: &[Scanner]) -> String {
    if found.is_empty() {
        "install trivy (or grype) for CVE scans; Squirrel finds it on PATH".into()
    } else {
        format!("CVE scans available with {}", found.iter().map(|s| s.name.as_str()).collect::<Vec<_>>().join(", "))
    }
}

/// argv for a JSON CVE scan of a local image.
pub fn scan_argv(scanner: &str, image: &str) -> Option<Vec<String>> {
    crate::validate::image_ref(image).ok()?;
    match scanner {
        "trivy" => Some(vec!["image".into(), "--quiet".into(), "--format".into(), "json".into(), "--".into(), image.into()]),
        "grype" => Some(vec!["-o".into(), "json".into(), "-q".into(), "--".into(), image.into()]),
        _ => None,
    }
}

/// Count vulnerabilities by severity in trivy or grype JSON.
pub fn summarize_scan(scanner: &str, v: &Value) -> HashMap<String, u64> {
    let mut m: HashMap<String, u64> = HashMap::new();
    let mut add = |sev: &str| *m.entry(sev.to_ascii_lowercase()).or_default() += 1;
    if scanner == "trivy" {
        for r in v.get("Results").and_then(Value::as_array).into_iter().flatten() {
            for x in r.get("Vulnerabilities").and_then(Value::as_array).into_iter().flatten() {
                add(x.get("Severity").and_then(Value::as_str).unwrap_or("unknown"));
            }
        }
    } else {
        for x in v.get("matches").and_then(Value::as_array).into_iter().flatten() {
            add(x.pointer("/vulnerability/severity").and_then(Value::as_str).unwrap_or("unknown"));
        }
    }
    m
}
