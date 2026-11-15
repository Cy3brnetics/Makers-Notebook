//! Optional AI metadata sidecars (§3.13.6): summaries and tags stored under
//! `.maker/ai/meta/<path>.json`. The described file is never modified.
//!
//! Kill switch: `"ai": { "ai_metadata": false }` in `.maker/config.json`.
//! When it is false nothing is written and existing sidecars are not shown.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FileMeta {
    pub summary: String,
    #[serde(default)]
    pub tags: Vec<String>,
    /// `provider/model` that wrote it.
    pub model: String,
    /// "local" or "cloud"
    pub class: String,
    pub ts_ms: u64,
    /// BLAKE3 of the file when it was summarised.
    pub source_hash: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct FileMetaView {
    #[serde(flatten)]
    pub meta: FileMeta,
    /// The file changed since the summary was written.
    pub stale: bool,
}

/// `ai.ai_metadata` defaults to true.
pub fn enabled(ai: Option<&Value>) -> bool {
    ai.and_then(|a| a.get("ai_metadata")).and_then(Value::as_bool).unwrap_or(true)
}

pub fn sidecar_path(root: &Path, rel: &str) -> Result<PathBuf, String> {
    let rel = super::sandbox::safe_rel(rel)?;
    Ok(root.join(".maker/ai/meta").join(format!("{rel}.json")))
}

pub fn hash(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

pub fn load(root: &Path, rel: &str) -> Option<FileMetaView> {
    let p = sidecar_path(root, rel).ok()?;
    let meta: FileMeta = serde_json::from_str(&std::fs::read_to_string(p).ok()?).ok()?;
    let current = std::fs::read(root.join(rel)).ok().map(|b| hash(&b));
    let stale = current.as_deref() != Some(meta.source_hash.as_str());
    Some(FileMetaView { meta, stale })
}

pub fn save(root: &Path, rel: &str, meta: &FileMeta) -> Result<(), String> {
    let p = sidecar_path(root, rel)?;
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    let tmp = p.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(meta).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &p).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn kill_switch_defaults_on() {
        assert!(enabled(None));
        assert!(enabled(Some(&json!({}))));
        assert!(enabled(Some(&json!({"ai_metadata": true}))));
        assert!(!enabled(Some(&json!({"ai_metadata": false}))));
    }

    #[test]
    fn sidecar_roundtrip_and_staleness() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("src")).unwrap();
        std::fs::write(d.path().join("src/main.c"), "int a;\n").unwrap();
        assert_eq!(load(d.path(), "src/main.c"), None);
        let m = FileMeta { summary: "Declares a.".into(), tags: vec!["c".into()], model: "local/small".into(), class: "local".into(), ts_ms: 1, source_hash: hash(b"int a;\n") };
        save(d.path(), "src/main.c", &m).unwrap();
        assert!(d.path().join(".maker/ai/meta/src/main.c.json").is_file());
        assert_eq!(std::fs::read_to_string(d.path().join("src/main.c")).unwrap(), "int a;\n", "the described file is untouched");
        let v = load(d.path(), "src/main.c").unwrap();
        assert!(!v.stale && v.meta == m);
        std::fs::write(d.path().join("src/main.c"), "int b;\n").unwrap();
        assert!(load(d.path(), "src/main.c").unwrap().stale);
        assert!(sidecar_path(d.path(), "../x").is_err());
    }
}
