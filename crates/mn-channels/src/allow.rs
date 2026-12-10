//! The allowlist: senders BLADE answers. Everyone else gets nothing.
//!
//! Entries are added only by pairing with a one-time code shown in the app
//! (or by the user in the app). For Telegram the id is the numeric user id;
//! user names can change hands, ids cannot.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Allowed {
    pub id: String,
    pub name: String,
    pub paired_at_ms: u64,
}

/// What is saved per channel in `<dir>/<channel>.json` (mode 0600). Never the token.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelState {
    #[serde(default)]
    pub allow: Vec<Allowed>,
    /// Telegram `getUpdates` offset, so a restart does not replay messages.
    #[serde(default)]
    pub offset: i64,
}

#[derive(Debug, Clone)]
pub struct Allowlist {
    path: Option<PathBuf>,
    pub state: ChannelState,
    /// When set, ids must be all digits (Telegram).
    numeric: bool,
}

/// A Telegram user id: digits only, at most 15 of them.
pub fn valid_numeric_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 15 && id.bytes().all(|b| b.is_ascii_digit())
}

impl Allowlist {
    pub fn in_memory(numeric: bool) -> Self {
        Allowlist { path: None, state: ChannelState::default(), numeric }
    }

    pub fn load(path: &Path, numeric: bool) -> Self {
        let state = std::fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        let mut a = Allowlist { path: Some(path.to_path_buf()), state, numeric };
        if numeric {
            a.state.allow.retain(|e| valid_numeric_id(&e.id));
        }
        a
    }

    pub fn save(&self) -> Result<(), String> {
        let Some(p) = &self.path else { return Ok(()) };
        crate::write_private(p, &serde_json::to_vec_pretty(&self.state).map_err(|e| e.to_string())?).map_err(|e| e.to_string())
    }

    pub fn contains(&self, id: &str) -> bool {
        self.state.allow.iter().any(|e| e.id == id)
    }

    pub fn add(&mut self, id: &str, name: &str, now_ms: u64) -> Result<(), String> {
        if self.numeric && !valid_numeric_id(id) {
            return Err("only numeric user ids can be allowed".into());
        }
        if !self.contains(id) {
            self.state.allow.push(Allowed { id: id.to_string(), name: crate::clip(name, 64), paired_at_ms: now_ms });
        }
        self.save()
    }

    pub fn remove(&mut self, id: &str) -> Result<bool, String> {
        let before = self.state.allow.len();
        self.state.allow.retain(|e| e.id != id);
        let changed = before != self.state.allow.len();
        if changed {
            self.save()?;
        }
        Ok(changed)
    }

    pub fn list(&self) -> Vec<Allowed> {
        self.state.allow.clone()
    }

    pub fn set_offset(&mut self, offset: i64) {
        if offset != self.state.offset {
            self.state.offset = offset;
            let _ = self.save();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numeric_ids_only_and_persisted_private() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("telegram.json");
        let mut a = Allowlist::load(&p, true);
        assert!(a.add("@bob", "bob", 1).is_err());
        a.add("42", "Gabe", 1).unwrap();
        a.add("42", "Gabe", 2).unwrap();
        assert_eq!(a.list().len(), 1);
        let b = Allowlist::load(&p, true);
        assert!(b.contains("42") && !b.contains("43"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
        }
        let mut b = b;
        assert!(b.remove("42").unwrap());
        assert!(!Allowlist::load(&p, true).contains("42"));
    }
}
