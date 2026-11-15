//! [`Remote`] over the server's HTTP API (`/api/sync/<project>/…`).

use crate::{Error, PutResult, Remote, RemoteManifest, Result};
use std::time::Duration;

pub struct HttpRemote {
    agent: ureq::Agent,
    base: String,
    token: String,
}

const MAX_BODY: u64 = 300 * 1024 * 1024;

fn e(x: impl std::fmt::Display) -> Error {
    Error::Remote(x.to_string())
}

impl HttpRemote {
    /// `server` like `http://pi.local:8080`, `project` the hub's project id,
    /// `token` a device token from the server.
    pub fn new(server: &str, project: &str, token: &str) -> Result<HttpRemote> {
        crate::store::check_project_id(project)?;
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(120)))
            .http_status_as_error(false)
            .user_agent("makers-notebook-sync")
            .build()
            .into();
        Ok(HttpRemote { agent, base: format!("{}/api/sync/{project}", server.trim_end_matches('/')), token: format!("Bearer {token}") })
    }

    fn check(resp: &mut ureq::http::Response<ureq::Body>) -> Result<()> {
        let s = resp.status().as_u16();
        if (200..300).contains(&s) {
            return Ok(());
        }
        let msg = resp
            .body_mut()
            .read_json::<serde_json::Value>()
            .ok()
            .and_then(|v| v.get("error").and_then(|m| m.as_str()).map(str::to_string))
            .unwrap_or_else(|| format!("HTTP {s}"));
        Err(Error::Remote(match s {
            401 => format!("the server refused the device token ({msg})"),
            403 => format!("not allowed: {msg}"),
            _ => msg,
        }))
    }

    fn bytes(resp: &mut ureq::http::Response<ureq::Body>) -> Result<Vec<u8>> {
        resp.body_mut().with_config().limit(MAX_BODY).read_to_vec().map_err(e)
    }

    fn put_result(mut resp: ureq::http::Response<ureq::Body>) -> Result<PutResult> {
        match resp.status().as_u16() {
            200 | 409 | 428 => resp.body_mut().read_json::<PutResult>().map_err(e),
            _ => {
                Self::check(&mut resp)?;
                Err(Error::Remote("unexpected reply".into()))
            }
        }
    }
}

impl Remote for HttpRemote {
    fn manifest(&mut self) -> Result<RemoteManifest> {
        let mut r = self.agent.get(format!("{}/manifest", self.base)).header("Authorization", &self.token).call().map_err(e)?;
        Self::check(&mut r)?;
        r.body_mut().with_config().limit(MAX_BODY).read_json().map_err(e)
    }

    fn get(&mut self, path: &str) -> Result<Vec<u8>> {
        let mut r = self.agent.get(format!("{}/file", self.base)).query("path", path).header("Authorization", &self.token).call().map_err(e)?;
        Self::check(&mut r)?;
        Self::bytes(&mut r)
    }

    fn blob(&mut self, hash: &str) -> Result<Option<Vec<u8>>> {
        let mut r = self.agent.get(format!("{}/blob/{hash}", self.base)).header("Authorization", &self.token).call().map_err(e)?;
        if r.status().as_u16() == 404 {
            return Ok(None);
        }
        Self::check(&mut r)?;
        Self::bytes(&mut r).map(Some)
    }

    fn put(&mut self, path: &str, hash: &str, data: Option<&[u8]>, if_match: Option<&str>) -> Result<PutResult> {
        let mut req = self
            .agent
            .put(format!("{}/file", self.base))
            .query("path", path)
            .query("hash", hash)
            .header("Authorization", &self.token)
            .header("If-Match", if_match.unwrap_or("*"));
        if data.is_none() {
            req = req.header("X-MN-No-Data", "1");
        }
        let r = req.send(data.unwrap_or(&[])).map_err(e)?;
        Self::put_result(r)
    }

    fn delete(&mut self, path: &str, if_match: &str) -> Result<PutResult> {
        let r = self
            .agent
            .delete(format!("{}/file", self.base))
            .query("path", path)
            .header("Authorization", &self.token)
            .header("If-Match", if_match)
            .call()
            .map_err(e)?;
        Self::put_result(r)
    }
}
