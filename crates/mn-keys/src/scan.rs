//! Plain-text secrets in a project, using the same rules that redact AI
//! context (`mn-privacy`). Findings carry the path, line and kind, never the value.

use crate::manifest;
use serde::Serialize;
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SecretFinding {
    pub path: String,
    pub line: usize,
    pub kind: String,
    /// git tracks this file (so the secret is, or will be, in history).
    pub tracked: bool,
}

const MAX_BYTES: u64 = 1 << 20;
const MAX_FILES: usize = 20_000;

fn key_file_name(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    matches!(n.as_str(), "id_rsa" | "id_ecdsa" | "id_ed25519" | "id_dsa") || [".pem", ".key", ".p12", ".pfx", ".keystore", ".jks"].iter().any(|e| n.ends_with(e))
}

fn env_file_name(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    (n == ".env" || n.starts_with(".env.")) && !["example", "sample", "template", "dist", "defaults"].iter().any(|s| n.ends_with(s))
}

pub fn scan_project(root: &Path) -> Vec<SecretFinding> {
    let repo = git2::Repository::open(root).ok();
    let index = repo.as_ref().and_then(|r| r.index().ok());
    let tracked = |rel: &str| index.as_ref().is_some_and(|i| i.get_path(Path::new(rel), 0).is_some());
    let mut out = Vec::new();
    let mut walked = 0;
    let mut it = walkdir::WalkDir::new(root).follow_links(false).into_iter();
    while let Some(Ok(e)) = it.next() {
        let Ok(rel) = e.path().strip_prefix(root) else { continue };
        let rel = rel.to_string_lossy().replace('\\', "/");
        if rel.is_empty() {
            continue;
        }
        if manifest::skipped(&rel) {
            if e.file_type().is_dir() {
                it.skip_current_dir();
            }
            continue;
        }
        if !e.file_type().is_file() {
            continue;
        }
        walked += 1;
        if walked > MAX_FILES {
            break;
        }
        let name = e.file_name().to_string_lossy();
        if key_file_name(&name) && !name.ends_with(".pub") {
            out.push(SecretFinding { path: rel.clone(), line: 0, kind: "key-file".into(), tracked: tracked(&rel) });
        }
        if e.metadata().map(|m| m.len()).unwrap_or(0) > MAX_BYTES {
            continue;
        }
        let Ok(bytes) = std::fs::read(e.path()) else { continue };
        if bytes.iter().take(8192).any(|b| *b == 0) {
            continue;
        }
        let text = String::from_utf8_lossy(&bytes);
        if env_file_name(&name) {
            if let Some(n) = text.lines().position(|l| l.split_once('=').is_some_and(|(k, v)| !k.trim().starts_with('#') && !v.trim().trim_matches(['"', '\'']).is_empty())) {
                out.push(SecretFinding { path: rel.clone(), line: n + 1, kind: "env-file".into(), tracked: tracked(&rel) });
            }
        }
        let r = mn_privacy::scan::Redactor::new(0.0).scan(&text);
        let mut lines_seen = std::collections::HashSet::new();
        for f in r.findings {
            if lines_seen.insert((f.line, f.kind.clone())) {
                out.push(SecretFinding { path: rel.clone(), line: f.line, kind: f.kind, tracked: tracked(&rel) });
            }
        }
    }
    out
}

/// Private keys in `~/.ssh` that have no passphrase (only the key file is read, nothing is kept).
pub fn unencrypted_ssh_keys(ssh_dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(ssh_dir) else { return out };
    for e in rd.flatten() {
        let p = e.path();
        let name = e.file_name().to_string_lossy().into_owned();
        if !p.is_file() || name.ends_with(".pub") || p.metadata().map(|m| m.len()).unwrap_or(0) > 64 * 1024 {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&p) else { continue };
        let open = if text.contains("BEGIN OPENSSH PRIVATE KEY") {
            ssh_key::PrivateKey::from_openssh(text.trim()).is_ok_and(|k| !k.is_encrypted())
        } else if text.contains("PRIVATE KEY-----") {
            !text.contains("ENCRYPTED")
        } else {
            false
        };
        if open {
            out.push(name);
        }
    }
    out.sort();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_secrets_without_values() {
        let d = tempfile::tempdir().unwrap();
        let r = d.path();
        git2::Repository::init(r).unwrap();
        std::fs::create_dir_all(r.join("src")).unwrap();
        std::fs::create_dir_all(r.join("node_modules/a")).unwrap();
        std::fs::write(r.join("src/main.cpp"), "#include <WiFi.h>\nconst char* password = \"hunter2hunter\";\nvoid setup(){}\n").unwrap();
        std::fs::write(r.join(".env"), "# keys\nAPI_TOKEN=abc123def456\n").unwrap();
        std::fs::write(r.join(".env.example"), "API_TOKEN=\n").unwrap();
        std::fs::write(r.join("deploy.pem"), "-----BEGIN PRIVATE KEY-----\nMII\n-----END PRIVATE KEY-----\n").unwrap();
        std::fs::write(r.join("node_modules/a/k.js"), "const password = \"inside-deps\";").unwrap();
        let repo = git2::Repository::open(r).unwrap();
        let mut idx = repo.index().unwrap();
        idx.add_path(Path::new("src/main.cpp")).unwrap();
        idx.write().unwrap();
        let f = scan_project(r);
        let pw = f.iter().find(|x| x.path == "src/main.cpp").unwrap();
        assert_eq!((pw.line, pw.kind.as_str(), pw.tracked), (2, "credential-assignment", true));
        assert!(f.iter().any(|x| x.path == ".env" && x.kind == "env-file" && x.line == 2 && !x.tracked));
        assert!(!f.iter().any(|x| x.path == ".env.example"));
        assert!(f.iter().any(|x| x.path == "deploy.pem" && x.kind == "key-file"));
        assert!(f.iter().any(|x| x.path == "deploy.pem" && x.kind == "private-key"));
        assert!(!f.iter().any(|x| x.path.starts_with("node_modules")));
        assert!(!serde_json::to_string(&f).unwrap().contains("hunter2"), "values never appear");
    }

    #[test]
    fn spots_passphrase_less_ssh_keys() {
        let d = tempfile::tempdir().unwrap();
        let k = ssh_key::PrivateKey::random(&mut rand::rng(), ssh_key::Algorithm::Ed25519).unwrap();
        std::fs::write(d.path().join("id_plain"), k.to_openssh(ssh_key::LineEnding::LF).unwrap().as_bytes()).unwrap();
        std::fs::write(d.path().join("id_plain.pub"), k.public_key().to_openssh().unwrap()).unwrap();
        std::fs::write(d.path().join("config"), "Host x").unwrap();
        assert_eq!(unencrypted_ssh_keys(d.path()), vec!["id_plain".to_string()]);
    }
}
