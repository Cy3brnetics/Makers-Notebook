//! Images: list (dangling, used-by), pull with progress, remove (refused
//! while any container uses the image), history, Dockerfile lint
//! (mn-containers), and local builds through the CLI.

use crate::containers::list_raw;
use crate::engine::{Engine, JSON_CAP, SMALL_CAP};
use crate::error::{Result, SquirrelError};
use crate::http::{enc, query, Method, Request};
use crate::model::{first_name, s};
use crate::validate;
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::Path;

/// Splits a byte stream of newline-separated JSON objects.
#[derive(Default)]
pub struct JsonLines {
    buf: Vec<u8>,
}

impl JsonLines {
    pub fn push(&mut self, bytes: &[u8]) -> Vec<Value> {
        self.buf.extend_from_slice(bytes);
        let mut out = Vec::new();
        while let Some(p) = self.buf.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = self.buf.drain(..=p).collect();
            let t = String::from_utf8_lossy(&line);
            let t = t.trim();
            if !t.is_empty() {
                if let Ok(v) = serde_json::from_str(t) {
                    out.push(v);
                }
            }
        }
        if self.buf.len() > (4 << 20) {
            self.buf.clear();
        }
        out
    }
    pub fn finish(&mut self) -> Vec<Value> {
        let rest = std::mem::take(&mut self.buf);
        let t = String::from_utf8_lossy(&rest);
        serde_json::from_str(t.trim()).ok().into_iter().collect()
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ImageRow {
    pub id: String,
    pub short_id: String,
    pub tags: Vec<String>,
    pub digests: Vec<String>,
    pub size: u64,
    pub created: i64,
    pub dangling: bool,
    pub used_by: Vec<String>,
    pub labels: BTreeMap<String, String>,
}

pub async fn list_rows(engine: &Engine) -> Result<Vec<ImageRow>> {
    let imgs: Vec<Value> = engine.get_json("/images/json", JSON_CAP).await?;
    let containers = list_raw(engine, true).await?;
    let mut users: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for c in &containers {
        users.entry(s(c, "/ImageID")).or_default().push(first_name(c.get("Names")));
    }
    let mut rows: Vec<ImageRow> = imgs
        .iter()
        .map(|i| {
            let id = s(i, "/Id");
            let strs = |k: &str, none: &str| -> Vec<String> { i.get(k).and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).filter(|t| *t != none).map(str::to_string).collect()).unwrap_or_default() };
            let tags = strs("RepoTags", "<none>:<none>");
            let mut used_by = users.get(&id).cloned().unwrap_or_default();
            used_by.sort();
            ImageRow {
                short_id: id.trim_start_matches("sha256:").chars().take(12).collect(),
                digests: strs("RepoDigests", "<none>@<none>"),
                size: i.get("Size").and_then(Value::as_u64).unwrap_or(0),
                created: i.get("Created").and_then(Value::as_i64).unwrap_or(0),
                dangling: tags.is_empty(),
                labels: crate::model::labels(i.get("Labels")),
                tags,
                used_by,
                id,
            }
        })
        .collect();
    rows.sort_by_key(|r| std::cmp::Reverse(r.created));
    Ok(rows)
}

/// Find the image a reference names among the listed rows.
pub fn find_row<'a>(rows: &'a [ImageRow], r: &str) -> Option<&'a ImageRow> {
    let with_tag = if r.contains(':') && !r.starts_with("sha256:") && r.rsplit_once(':').is_some_and(|(_, t)| !t.contains('/')) { r.to_string() } else { format!("{r}:latest") };
    rows.iter().find(|i| i.id == r || i.id == format!("sha256:{r}") || (r.len() >= 12 && i.id.trim_start_matches("sha256:").starts_with(r.trim_start_matches("sha256:"))) || i.tags.iter().any(|t| t == r || *t == with_tag))
}

pub async fn remove(engine: &Engine, r: &str) -> Result<Value> {
    let r = validate::image_ref(r)?;
    let rows = list_rows(engine).await?;
    if let Some(row) = find_row(&rows, r) {
        if !row.used_by.is_empty() {
            return Err(SquirrelError::refused(format!("image {r} is in use by {}; remove those containers first", row.used_by.join(", "))));
        }
    }
    let v = engine.delete(&format!("/images/{}?{}", enc(r), query(&[("force", "0"), ("noprune", "0")]))).await?;
    Ok(v)
}

pub async fn inspect(engine: &Engine, r: &str) -> Result<Value> {
    let r = validate::image_ref(r)?;
    engine.get_json(&format!("/images/{}/json", enc(r)), JSON_CAP).await
}

pub async fn history(engine: &Engine, r: &str) -> Result<Vec<Value>> {
    let r = validate::image_ref(r)?;
    let v: Vec<Value> = engine.get_json(&format!("/images/{}/history", enc(r)), SMALL_CAP).await?;
    Ok(v.iter()
        .map(|h| json!({"id": s(h, "/Id"), "created": h.get("Created").and_then(Value::as_i64), "created_by": s(h, "/CreatedBy"), "size": h.get("Size").and_then(Value::as_u64).unwrap_or(0), "tags": h.get("Tags").cloned().unwrap_or(Value::Null), "comment": s(h, "/Comment")}))
        .collect())
}

/// Lint a Dockerfile, or every Dockerfile under a folder.
pub fn lint_path(path: &str) -> Result<Value> {
    let p = Path::new(validate::local_path(path)?);
    if p.is_dir() {
        return Ok(serde_json::to_value(mn_containers::lint_project(p))?);
    }
    let meta = std::fs::metadata(p).map_err(|e| SquirrelError::Other(format!("{}: {e}", p.display())))?;
    if meta.len() > 1 << 20 {
        return Err(SquirrelError::TooLarge { what: "Dockerfile".into(), limit: 1 << 20 });
    }
    let text = std::fs::read_to_string(p)?;
    Ok(serde_json::to_value(mn_containers::lint(&text))?)
}

/// `fromImage`/`tag` for a pull; a bare name pulls `:latest`, never every tag.
pub fn pull_query(r: &str) -> Result<String> {
    let r = validate::image_ref(r)?;
    if r.starts_with("sha256:") {
        return Err(SquirrelError::invalid("pull needs a name, not an image id"));
    }
    let has_tag = r.contains('@') || r.rsplit_once(':').is_some_and(|(_, t)| !t.contains('/'));
    Ok(if has_tag { query(&[("fromImage", r)]) } else { query(&[("fromImage", r), ("tag", "latest")]) })
}

/// Pull with progress; `on(event)` per progress object. Errors in the
/// stream fail the pull.
pub async fn pull(engine: &Engine, r: &str, on: impl Fn(&Value)) -> Result<()> {
    let q = pull_query(r)?;
    let mut resp = engine.call(Request::new(Method::Post, format!("/images/create?{q}"))).await?;
    let mut jl = JsonLines::default();
    let mut err = None;
    while let Some(c) = resp.chunk().await? {
        for v in jl.push(&c) {
            if let Some(e) = v.get("error").and_then(Value::as_str) {
                err = Some(e.to_string());
            }
            on(&v);
        }
    }
    for v in jl.finish() {
        on(&v);
    }
    match err {
        Some(e) => Err(SquirrelError::Other(format!("pull failed: {e}"))),
        None => Ok(()),
    }
}

/// argv for a local build (`docker build --progress=plain …`).
pub fn build_argv(context: &str, dockerfile: Option<&str>, tag: &str) -> Result<Vec<String>> {
    let ctx = validate::local_path(context)?;
    if !Path::new(ctx).is_dir() {
        return Err(SquirrelError::invalid(format!("{ctx} is not a folder")));
    }
    let tag = validate::image_ref(tag)?;
    let mut a = vec!["build".to_string(), "--progress=plain".into(), "-t".into(), tag.to_string()];
    if let Some(df) = dockerfile.filter(|d| !d.is_empty()) {
        let df = validate::local_path(df)?;
        a.push("-f".into());
        a.push(df.to_string());
    }
    a.push("--".into());
    a.push(ctx.to_string());
    Ok(a)
}
