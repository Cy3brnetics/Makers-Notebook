//! Image update checks (opt-in network): compare the digest the engine
//! recorded when the image was pulled (`RepoDigests`) with the registry's
//! current digest for the tag, read with a `HEAD` on the manifest through
//! the registry HTTP API (anonymous bearer tokens for public images). It
//! only reports "update available"; it never pulls or restarts anything.

use crate::error::{Result, SquirrelError};
use serde::Serialize;
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegistryRef {
    /// Host for the API (`registry-1.docker.io` for Docker Hub).
    pub registry: String,
    /// Repository path (`library/nginx`).
    pub repository: String,
    pub tag: String,
}

impl RegistryRef {
    /// Parse `name[:tag]`; digests-only and image ids give `None`.
    pub fn parse(r: &str) -> Option<RegistryRef> {
        if r.contains('@') || r.starts_with("sha256:") || crate::validate::image_ref(r).is_err() {
            return None;
        }
        let (name, tag) = match r.rfind(':') {
            Some(i) if !r[i + 1..].contains('/') => (&r[..i], &r[i + 1..]),
            _ => (r, "latest"),
        };
        let mut parts: Vec<&str> = name.split('/').collect();
        let registry = if parts.len() > 1 && (parts[0].contains('.') || parts[0].contains(':') || parts[0] == "localhost") { parts.remove(0).to_string() } else { "docker.io".to_string() };
        let mut repository = parts.join("/");
        let registry = if registry == "docker.io" || registry == "index.docker.io" {
            if !repository.contains('/') {
                repository = format!("library/{repository}");
            }
            "registry-1.docker.io".to_string()
        } else {
            registry
        };
        Some(RegistryRef { registry, repository, tag: tag.to_string() })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateState {
    UpToDate,
    UpdateAvailable,
    /// Built locally or loaded: no registry digest to compare.
    LocalOnly,
    Unknown,
    Error,
}

/// Compare the local `RepoDigests` (`repo@sha256:…`) for `repository`
/// against the registry's digest.
pub fn compare(repo_digests: &[String], repository: &str, remote: &str) -> UpdateState {
    if repo_digests.is_empty() {
        return UpdateState::LocalOnly;
    }
    let short = repository.strip_prefix("library/").unwrap_or(repository);
    let mine: Vec<&str> = repo_digests
        .iter()
        .filter_map(|d| d.split_once('@'))
        .filter(|(repo, _)| *repo == short || *repo == repository || repo.ends_with(&format!("/{repository}")))
        .map(|(_, d)| d)
        .collect();
    let candidates: Vec<&str> = if mine.is_empty() { repo_digests.iter().filter_map(|d| d.split_once('@')).map(|(_, d)| d).collect() } else { mine };
    if candidates.contains(&remote) {
        UpdateState::UpToDate
    } else {
        UpdateState::UpdateAvailable
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Challenge {
    pub realm: String,
    pub service: Option<String>,
    pub scope: Option<String>,
}

/// `WWW-Authenticate: Bearer realm="…",service="…",scope="…"`
pub fn parse_challenge(h: &str) -> Option<Challenge> {
    let rest = h.trim().strip_prefix("Bearer ").or_else(|| h.trim().strip_prefix("bearer "))?;
    let mut realm = None;
    let mut service = None;
    let mut scope = None;
    let mut i = 0;
    let b = rest.as_bytes();
    while i < b.len() {
        let eq = rest[i..].find('=')? + i;
        let key = rest[i..eq].trim().trim_start_matches(',').trim().to_string();
        let (val, next) = if b.get(eq + 1) == Some(&b'"') {
            let end = rest[eq + 2..].find('"')? + eq + 2;
            (rest[eq + 2..end].to_string(), end + 1)
        } else {
            let end = rest[eq + 1..].find(',').map(|p| p + eq + 1).unwrap_or(rest.len());
            (rest[eq + 1..end].to_string(), end)
        };
        match key.as_str() {
            "realm" => realm = Some(val),
            "service" => service = Some(val),
            "scope" => scope = Some(val),
            _ => {}
        }
        i = next;
        while i < b.len() && (b[i] == b',' || b[i] == b' ') {
            i += 1;
        }
    }
    Some(Challenge { realm: realm?, service, scope })
}

const ACCEPT: &str = "application/vnd.oci.image.index.v1+json, application/vnd.docker.distribution.manifest.list.v2+json, application/vnd.docker.distribution.manifest.v2+json, application/vnd.oci.image.manifest.v1+json";

/// The registry's current manifest digest for `r` (public images; HTTPS only).
pub fn remote_digest(r: &RegistryRef) -> Result<String> {
    let agent: ureq::Agent = ureq::Agent::config_builder().http_status_as_error(false).timeout_global(Some(Duration::from_secs(15))).user_agent("mn-squirrel").build().into();
    let url = format!("https://{}/v2/{}/manifests/{}", r.registry, r.repository, r.tag);
    let head = |token: Option<&str>| {
        let mut req = agent.head(&url).header("Accept", ACCEPT);
        if let Some(t) = token {
            req = req.header("Authorization", &format!("Bearer {t}"));
        }
        req.call().map_err(|e| SquirrelError::Other(format!("{url}: {e}")))
    };
    let mut resp = head(None)?;
    if resp.status().as_u16() == 401 {
        let ch = resp.headers().get("www-authenticate").and_then(|v| v.to_str().ok()).and_then(parse_challenge).ok_or_else(|| SquirrelError::Other("registry wants authentication this check cannot give".into()))?;
        if !ch.realm.starts_with("https://") {
            return Err(SquirrelError::refused("registry token endpoint is not HTTPS"));
        }
        let scope = ch.scope.unwrap_or_else(|| format!("repository:{}:pull", r.repository));
        let mut turl = format!("{}?scope={}", ch.realm, crate::http::enc(&scope));
        if let Some(s) = ch.service {
            turl.push_str(&format!("&service={}", crate::http::enc(&s)));
        }
        let mut tr = agent.get(&turl).call().map_err(|e| SquirrelError::Other(format!("token: {e}")))?;
        let body: serde_json::Value = serde_json::from_str(&tr.body_mut().read_to_string().map_err(|e| SquirrelError::Other(e.to_string()))?)?;
        let token = body.get("token").or_else(|| body.get("access_token")).and_then(|t| t.as_str()).ok_or_else(|| SquirrelError::Other("no token from registry".into()))?.to_string();
        resp = head(Some(&token))?;
    }
    let st = resp.status().as_u16();
    if st != 200 {
        return Err(SquirrelError::Other(format!("registry answered {st} for {}:{}", r.repository, r.tag)));
    }
    resp.headers().get("docker-content-digest").and_then(|v| v.to_str().ok()).map(str::to_string).ok_or_else(|| SquirrelError::Other("registry sent no Docker-Content-Digest".into()))
}

#[derive(Debug, Clone, Serialize)]
pub struct UpdateStatus {
    pub image_id: String,
    pub reference: String,
    pub local_digests: Vec<String>,
    pub remote_digest: Option<String>,
    pub status: UpdateState,
    pub message: String,
}

pub fn check(image_id: &str, tag: &str, repo_digests: &[String]) -> UpdateStatus {
    let base = |status, message: String, remote| UpdateStatus { image_id: image_id.into(), reference: tag.into(), local_digests: repo_digests.to_vec(), remote_digest: remote, status, message };
    let Some(r) = RegistryRef::parse(tag) else { return base(UpdateState::Unknown, "not a registry reference".into(), None) };
    if repo_digests.is_empty() {
        return base(UpdateState::LocalOnly, "built or loaded locally: no registry digest to compare".into(), None);
    }
    match remote_digest(&r) {
        Ok(d) => {
            let st = compare(repo_digests, &r.repository, &d);
            let msg = if st == UpdateState::UpdateAvailable { format!("{tag} has a newer image in the registry (pull to update; nothing is updated automatically)") } else { "up to date".into() };
            base(st, msg, Some(d))
        }
        Err(e) => base(UpdateState::Error, e.to_string(), None),
    }
}
