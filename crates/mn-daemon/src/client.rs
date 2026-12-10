//! The app's side of the attach API: find a running daemon from
//! `<data>/daemon/daemon.json` and the 0600 token file, and call it.

use crate::{daemon_file, token_file, DaemonFile};
use serde_json::Value;
use std::path::Path;
use std::time::Duration;

#[derive(Clone)]
pub struct Client {
    base: String,
    token: String,
    pub info: DaemonFile,
}

impl std::fmt::Debug for Client {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Client").field("base", &self.base).field("token", &"<hidden>").finish()
    }
}

fn token_ok(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let Ok(m) = std::fs::metadata(path) else { return false };
        // Refuse a token file others can read or that someone else owns.
        // SAFETY: getuid has no preconditions.
        m.permissions().mode() & 0o077 == 0 && m.uid() == unsafe { libc::getuid() }
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}

impl Client {
    /// The daemon for this data folder, if one runs and answers.
    pub fn discover(data: &Path) -> Option<Client> {
        let info: DaemonFile = serde_json::from_slice(&std::fs::read(daemon_file(data)).ok()?).ok()?;
        let tp = token_file(data);
        if !token_ok(&tp) {
            return None;
        }
        let token = std::fs::read_to_string(tp).ok()?.trim().to_string();
        let c = Client { base: format!("http://127.0.0.1:{}", info.port), token, info };
        c.get("/status").ok()?;
        Some(c)
    }

    /// For an in-process daemon (port and token known).
    pub fn direct(port: u16, token: &str) -> Client {
        Client { base: format!("http://127.0.0.1:{port}"), token: token.to_string(), info: DaemonFile { port, pid: std::process::id(), version: crate::VERSION.into(), started_ms: 0 } }
    }

    fn agent() -> ureq::Agent {
        ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(10))).http_status_as_error(false).proxy(None).build().into()
    }

    fn finish(mut resp: ureq::http::Response<ureq::Body>) -> Result<Value, String> {
        let status = resp.status().as_u16();
        let bytes = resp.body_mut().with_config().limit(8 * 1024 * 1024).read_to_vec().map_err(|e| e.to_string())?;
        let v: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        if (200..300).contains(&status) {
            Ok(v)
        } else {
            Err(v["error"].as_str().map(str::to_string).unwrap_or_else(|| format!("HTTP {status}")))
        }
    }

    pub fn get(&self, path: &str) -> Result<Value, String> {
        let r = Self::agent().get(&format!("{}{path}", self.base)).header("Authorization", &format!("Bearer {}", self.token)).call().map_err(|e| format!("blade-daemon: {e}"))?;
        Self::finish(r)
    }

    pub fn post(&self, path: &str, body: &Value) -> Result<Value, String> {
        let r = Self::agent()
            .post(&format!("{}{path}", self.base))
            .header("Authorization", &format!("Bearer {}", self.token))
            .header("Content-Type", "application/json")
            .send(serde_json::to_vec(body).unwrap_or_default().as_slice())
            .map_err(|e| format!("blade-daemon: {e}"))?;
        Self::finish(r)
    }
}
