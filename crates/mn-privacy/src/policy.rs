//! Boundary policy: which paths may enter a model context, and where.

use crate::context::Radius;
use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Component, Path, PathBuf};

/// Globs that can never be overridden by `allow`, config or the UI.
/// Matched case-insensitively against the project-relative path.
pub const HARD_DENY: &[&str] = &[
    ".env*",
    "**/.env*",
    "**/*.pem",
    "**/*.key",
    "**/*.p12",
    "**/*.pfx",
    "**/*.jks",
    "**/*.keystore",
    "**/*.kdbx",
    "**/*.ppk",
    "**/id_rsa*",
    "**/id_dsa*",
    "**/id_ecdsa*",
    "**/id_ed25519*",
    "**/*credentials*.json",
    "**/*credentials*.yaml",
    "**/*credentials*.yml",
    "**/*service-account*.json",
    "**/*service_account*.json",
    "**/*serviceaccount*.json",
    "**/client_secret*.json",
    "**/.netrc",
    "**/.npmrc",
    "**/.aws/**",
    "**/.ssh/**",
    "**/.gnupg/**",
    ".git/**",
    "**/.git/**",
    ".maker/secrets",
    ".maker/secrets/**",
    ".maker/vault",
    ".maker/vault/**",
    "**/known_hosts",
];

const ENCRYPTED_TAG: &str = "#encrypted";

/// Armor header written by `mn-vault` for encrypted notes (`mn_vault::note`).
const ARMOR_BEGIN: &str = "-----BEGIN MAKER ENCRYPTED NOTE-----";

/// True when `text` carries the `#encrypted` tag (as a whole tag, not a prefix
/// of `#encryptedness`), or is an armored encrypted note. Shared with `mn-search`.
pub fn has_encrypted_tag(text: &str) -> bool {
    if text.trim_start_matches('\u{feff}').trim_start().starts_with(ARMOR_BEGIN) {
        return true;
    }
    text.match_indices(ENCRYPTED_TAG).any(|(i, _)| {
        let before = text[..i].chars().next_back();
        let after = text[i + ENCRYPTED_TAG.len()..].chars().next();
        !before.is_some_and(|c| c.is_alphanumeric() || c == '_')
            && !after.is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '-')
    })
}

/// User-configurable allow/deny globs, relative to the project root.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Boundary {
    pub allow: Vec<String>,
    pub deny: Vec<String>,
}

impl Default for Boundary {
    fn default() -> Self {
        Boundary { allow: vec!["**".into()], deny: Vec::new() }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum PolicyError {
    #[error("invalid glob {0:?}: {1}")]
    Glob(String, String),
}

/// Why a path or content was refused. Deny always wins.
#[derive(Debug, Clone, thiserror::Error, PartialEq, Eq)]
pub enum Refusal {
    #[error("{0} is outside the project")]
    Escape(String),
    #[error("{0} is outside the context boundary (hard deny: secrets, keys, credentials, vault, .git)")]
    HardDeny(String),
    #[error("{0} is outside the context boundary (denied by project rule)")]
    Denied(String),
    #[error("{0} is outside the context boundary (not in the allow list)")]
    NotAllowed(String),
    #[error("{0} is tagged #encrypted")]
    Encrypted(String),
    #[error("{0} is binary")]
    Binary(String),
    #[error("{0} is too large for a model context")]
    TooLarge(String),
    #[error("{0}")]
    Io(String),
}

/// Result of `privacy_check_path`.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct PathVerdict {
    pub path: String,
    pub allowed: bool,
    pub local_only: bool,
    pub reason: Option<String>,
}

fn build(pats: impl IntoIterator<Item = String>, ci: bool) -> Result<GlobSet, PolicyError> {
    let mut s = GlobSetBuilder::new();
    for p in pats {
        let g = GlobBuilder::new(&p)
            .literal_separator(true)
            .case_insensitive(ci)
            .build()
            .map_err(|e| PolicyError::Glob(p.clone(), e.to_string()))?;
        s.add(g);
    }
    s.build().map_err(|e| PolicyError::Glob(String::new(), e.to_string()))
}

/// Deny-style patterns apply at any depth: `*.pem` also means `**/*.pem`.
fn widen(pats: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for p in pats {
        let p = p.trim().trim_start_matches("./");
        if p.is_empty() {
            continue;
        }
        out.push(p.to_string());
        if !p.starts_with("**/") && !p.starts_with('/') {
            out.push(format!("**/{p}"));
        }
        // `dir/` and `dir` both mean the directory subtree.
        if let Some(d) = p.strip_suffix('/') {
            out.push(format!("{d}/**"));
        }
    }
    out
}

/// The compiled firewall policy for one project.
#[derive(Debug, Clone)]
pub struct Policy {
    allow: GlobSet,
    deny: GlobSet,
    hard: GlobSet,
    local_only: GlobSet,
    pub cloud_allowed: bool,
    pub radius: Radius,
    /// Bits per character at which an unlabelled token is treated as a secret.
    /// `0.0` disables entropy detection.
    pub entropy_threshold: f64,
    /// Per-item cap; longer content is truncated (and says so).
    pub max_item_bytes: usize,
}

impl Default for Policy {
    fn default() -> Self {
        Self::from_boundary(&Boundary::default()).expect("default boundary compiles")
    }
}

impl Policy {
    pub const DEFAULT_ENTROPY: f64 = 4.3;
    pub const DEFAULT_MAX_ITEM_BYTES: usize = 256 * 1024;
    const READ_CAP: u64 = 4 * 1024 * 1024;

    pub fn from_boundary(b: &Boundary) -> Result<Self, PolicyError> {
        let allow = if b.allow.is_empty() { vec!["**".to_string()] } else { b.allow.clone() };
        Ok(Policy {
            allow: build(allow.iter().map(|p| p.trim_start_matches("./").to_string()), false)?,
            deny: build(widen(&b.deny), false)?,
            hard: build(HARD_DENY.iter().map(|s| s.to_string()), true)?,
            local_only: build(widen(&[]), false)?,
            cloud_allowed: true,
            radius: Radius::File,
            entropy_threshold: Self::DEFAULT_ENTROPY,
            max_item_bytes: Self::DEFAULT_MAX_ITEM_BYTES,
        })
    }

    /// Replace the local-only globs (matched at any depth, like deny rules).
    pub fn with_local_only(mut self, globs: &[String]) -> Result<Self, PolicyError> {
        self.local_only = build(widen(globs), false)?;
        Ok(self)
    }

    /// Build from the preserved `ai` section of `.maker/config.json`
    /// (`ProjectConfig.extra["ai"]`). Keys read:
    ///
    /// - `ai.context_boundary.whitelist` / `.blacklist` (§3.20.2)
    /// - `ai.context_boundary.local_only`: globs whose files may only go to local models
    /// - `ai.cloud_allowed` (bool, default true)
    /// - `ai.context_radius` (`line|block|file|open_files`, default `file`)
    /// - `ai.secret_entropy_threshold` (number, `0` disables, default 4.3)
    ///
    /// A missing section yields the default (allow all, hard denies only).
    pub fn from_ai_config(ai: Option<&Value>) -> Result<Self, PolicyError> {
        let list = |v: Option<&Value>| -> Vec<String> {
            v.and_then(Value::as_array)
                .map(|a| a.iter().filter_map(|s| s.as_str().map(str::to_string)).collect())
                .unwrap_or_default()
        };
        let cb = ai.and_then(|a| a.get("context_boundary"));
        let boundary = Boundary {
            allow: list(cb.and_then(|c| c.get("whitelist"))),
            deny: list(cb.and_then(|c| c.get("blacklist"))),
        };
        let mut p = Policy::from_boundary(&boundary)?
            .with_local_only(&list(cb.and_then(|c| c.get("local_only"))))?;
        if let Some(a) = ai {
            if let Some(b) = a.get("cloud_allowed").and_then(Value::as_bool) {
                p.cloud_allowed = b;
            }
            if let Some(r) = a.get("context_radius").and_then(Value::as_str).and_then(Radius::parse) {
                p.radius = r;
            }
            if let Some(t) = a.get("secret_entropy_threshold").and_then(Value::as_f64) {
                p.entropy_threshold = t.max(0.0);
            }
        }
        Ok(p)
    }

    /// Lexical check of a project-relative path. Returns the normalised path
    /// (forward slashes, no `./`). Deny wins over allow.
    pub fn check_rel(&self, rel: &str) -> Result<String, Refusal> {
        let norm = rel.replace('\\', "/");
        let p = Path::new(&norm);
        if norm.is_empty()
            || norm.contains('\0')
            || p.is_absolute()
            || norm.starts_with('/')
            || p.components().any(|c| matches!(c, Component::ParentDir | Component::Prefix(_) | Component::RootDir))
        {
            return Err(Refusal::Escape(rel.to_string()));
        }
        let norm: String = p
            .components()
            .filter(|c| !matches!(c, Component::CurDir))
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("/");
        if norm.is_empty() {
            return Err(Refusal::Escape(rel.to_string()));
        }
        if self.hard.is_match(&norm) {
            return Err(Refusal::HardDeny(norm));
        }
        if self.deny.is_match(&norm) {
            return Err(Refusal::Denied(norm));
        }
        if !self.allow.is_match(&norm) {
            return Err(Refusal::NotAllowed(norm));
        }
        Ok(norm)
    }

    /// Boolean form of [`check_rel`](Self::check_rel).
    pub fn permits(&self, rel: &str) -> bool {
        self.check_rel(rel).is_ok()
    }

    /// True when files at `rel` may only be sent to a local model.
    pub fn is_local_only(&self, rel: &str) -> bool {
        self.local_only.is_match(rel.replace('\\', "/").trim_start_matches("./"))
    }

    /// Full check against the filesystem: lexical rules, then the canonical
    /// location (symlinks leaving the project, or pointing at a denied file,
    /// are refused). The final component need not exist.
    pub fn resolve(&self, root: &Path, rel: &str) -> Result<(String, PathBuf), Refusal> {
        let norm = self.check_rel(rel)?;
        let croot = root.canonicalize().map_err(|e| Refusal::Io(format!("project root: {e}")))?;
        let full = croot.join(&norm);
        let mut probe = full.as_path();
        let mut tail: Vec<&std::ffi::OsStr> = Vec::new();
        while !probe.exists() {
            tail.push(probe.file_name().ok_or_else(|| Refusal::Escape(norm.clone()))?);
            probe = probe.parent().ok_or_else(|| Refusal::Escape(norm.clone()))?;
        }
        let mut canon = probe.canonicalize().map_err(|e| Refusal::Io(format!("{norm}: {e}")))?;
        for t in tail.iter().rev() {
            canon.push(t);
        }
        let Ok(inner) = canon.strip_prefix(&croot) else {
            return Err(Refusal::Escape(norm));
        };
        let inner = inner.to_string_lossy().replace('\\', "/");
        // A symlink inside the project must not smuggle in a denied target.
        if inner != norm {
            self.check_rel(&inner)?;
        }
        Ok((norm, canon))
    }

    /// Check a path and report instead of failing; used by the UI.
    pub fn verdict(&self, root: &Path, rel: &str) -> PathVerdict {
        match self.resolve(root, rel) {
            Ok((norm, full)) => {
                let enc = std::fs::metadata(&full).map(|m| m.is_file()).unwrap_or(false)
                    && self.read_text(&full, &norm).err().is_some_and(|r| matches!(r, Refusal::Encrypted(_)));
                if enc {
                    PathVerdict { path: norm, allowed: false, local_only: false, reason: Some(Refusal::Encrypted(rel.into()).to_string()) }
                } else {
                    let lo = self.is_local_only(&norm);
                    PathVerdict { path: norm, allowed: true, local_only: lo, reason: None }
                }
            }
            Err(r) => PathVerdict { path: rel.to_string(), allowed: false, local_only: false, reason: Some(r.to_string()) },
        }
    }

    fn read_text(&self, full: &Path, label: &str) -> Result<String, Refusal> {
        let meta = std::fs::metadata(full).map_err(|e| Refusal::Io(format!("{label}: {e}")))?;
        if !meta.is_file() {
            return Err(Refusal::Io(format!("{label} is not a file")));
        }
        if meta.len() > Self::READ_CAP {
            return Err(Refusal::TooLarge(label.to_string()));
        }
        let bytes = std::fs::read(full).map_err(|e| Refusal::Io(format!("{label}: {e}")))?;
        if bytes.contains(&0) {
            return Err(Refusal::Binary(label.to_string()));
        }
        let text = String::from_utf8_lossy(&bytes).into_owned();
        if has_encrypted_tag(&text) {
            return Err(Refusal::Encrypted(label.to_string()));
        }
        Ok(text)
    }

    /// Read a project file for a prompt: resolve, size/binary check, and
    /// `#encrypted` refusal. Returns `(normalised path, text)`.
    pub fn read_allowed(&self, root: &Path, rel: &str) -> Result<(String, String), Refusal> {
        let (norm, full) = self.resolve(root, rel)?;
        let text = self.read_text(&full, &norm)?;
        Ok((norm, text))
    }
}


#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn pol() -> Policy {
        Policy::default()
    }

    #[test]
    fn hard_denies_cannot_be_allowed() {
        let p = Policy::from_boundary(&Boundary { allow: vec!["**".into(), ".env".into()], deny: vec![] }).unwrap();
        for f in [
            ".env", ".env.local", "a/b/.env.prod", "k/server.pem", "KEY.PEM", "x/id_rsa", "x/id_rsa.pub", "id_ed25519",
            "gcp-credentials.json", "cfg/my_service_account.json", ".maker/secrets/a.txt", ".maker/vault/v.bin",
            ".git/config", "sub/.git/HEAD", "home/.ssh/config", "a/b.key",
        ] {
            assert!(matches!(p.check_rel(f), Err(Refusal::HardDeny(_))), "{f}");
        }
        assert!(p.check_rel("src/main.ino").is_ok());
        assert!(p.check_rel("docs/environment.md").is_ok());
    }

    #[test]
    fn deny_wins_and_allow_restricts() {
        let p = Policy::from_boundary(&Boundary { allow: vec!["src/**".into(), "docs/**".into()], deny: vec!["docs/private/**".into(), "*.secret".into()] }).unwrap();
        assert!(p.permits("src/a.c"));
        assert!(p.permits("docs/a.md"));
        assert!(matches!(p.check_rel("docs/private/a.md"), Err(Refusal::Denied(_))));
        assert!(matches!(p.check_rel("src/deep/x.secret"), Err(Refusal::Denied(_))));
        assert!(matches!(p.check_rel("cad/a.scad"), Err(Refusal::NotAllowed(_))));
    }

    #[test]
    fn escapes_refused() {
        for f in ["../x", "a/../../x", "/etc/passwd", "", ".", "a\0b", "..\\x"] {
            assert!(matches!(pol().check_rel(f), Err(Refusal::Escape(_))), "{f:?}");
        }
        assert_eq!(pol().check_rel("./src\\a.c").unwrap(), "src/a.c");
    }

    #[test]
    fn config_parsing() {
        let ai = serde_json::json!({
            "context_boundary": {"whitelist": ["src/**"], "blacklist": ["private_notes.md"], "local_only": ["firmware/keys-notes/**", "*.priv.md"]},
            "cloud_allowed": false, "context_radius": "block", "secret_entropy_threshold": 0
        });
        let p = Policy::from_ai_config(Some(&ai)).unwrap();
        assert!(!p.cloud_allowed);
        assert_eq!(p.radius, Radius::Block);
        assert_eq!(p.entropy_threshold, 0.0);
        assert!(p.permits("src/a.c") && !p.permits("docs/a.md") && !p.permits("src/private_notes.md"));
        assert!(p.is_local_only("a/b.priv.md") && p.is_local_only("firmware/keys-notes/x.md") && !p.is_local_only("src/a.c"));
        let d = Policy::from_ai_config(None).unwrap();
        assert!(d.cloud_allowed && d.permits("anything/x.txt") && !d.permits(".env"));
        assert!(Policy::from_ai_config(Some(&serde_json::json!({"context_boundary":{"blacklist":["["]}}))).is_err());
    }

    #[test]
    fn encrypted_tag_detection() {
        assert!(has_encrypted_tag("x\n#encrypted"));
        assert!(has_encrypted_tag("#encrypted note"));
        assert!(!has_encrypted_tag("#encryptedness"));
        assert!(!has_encrypted_tag("a#encrypted"));
        assert!(!has_encrypted_tag("#encrypted-ish"));
        assert!(has_encrypted_tag("\u{feff}\n-----BEGIN MAKER ENCRYPTED NOTE-----\nVersion: 1\n"));
    }

    #[test]
    fn read_allowed_refuses_encrypted_and_binary() {
        let d = tempfile::tempdir().unwrap();
        fs::write(d.path().join("a.md"), "hello").unwrap();
        fs::write(d.path().join("s.md"), "wifi hunter2\n#encrypted").unwrap();
        fs::write(d.path().join("b.bin"), [1u8, 0, 2]).unwrap();
        let p = pol();
        assert_eq!(p.read_allowed(d.path(), "a.md").unwrap().1, "hello");
        assert!(matches!(p.read_allowed(d.path(), "s.md"), Err(Refusal::Encrypted(_))));
        assert!(matches!(p.read_allowed(d.path(), "b.bin"), Err(Refusal::Binary(_))));
        assert!(!p.verdict(d.path(), "s.md").allowed);
        assert!(p.verdict(d.path(), "a.md").allowed);
        assert!(!p.verdict(d.path(), ".env").allowed);
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_refused() {
        let d = tempfile::tempdir().unwrap();
        let out = tempfile::tempdir().unwrap();
        fs::write(out.path().join("o.txt"), "x").unwrap();
        fs::write(d.path().join(".env"), "K=V").unwrap();
        fs::write(d.path().join("ok.txt"), "fine").unwrap();
        std::os::unix::fs::symlink(out.path().join("o.txt"), d.path().join("link.txt")).unwrap();
        std::os::unix::fs::symlink(out.path(), d.path().join("dir")).unwrap();
        std::os::unix::fs::symlink(d.path().join(".env"), d.path().join("innocent.txt")).unwrap();
        std::os::unix::fs::symlink(d.path().join("ok.txt"), d.path().join("fine.txt")).unwrap();
        let p = pol();
        assert!(matches!(p.resolve(d.path(), "link.txt"), Err(Refusal::Escape(_))));
        assert!(matches!(p.resolve(d.path(), "dir/o.txt"), Err(Refusal::Escape(_))));
        assert!(matches!(p.resolve(d.path(), "innocent.txt"), Err(Refusal::HardDeny(_))));
        assert!(p.resolve(d.path(), "fine.txt").is_ok());
        assert!(p.resolve(d.path(), "new/unsaved.txt").is_ok());
    }
}
