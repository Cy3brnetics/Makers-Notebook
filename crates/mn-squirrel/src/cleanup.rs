//! Safe cleanup. A plan lists exactly what would go: dangling images no
//! container uses, stopped containers older than N days, unused
//! user-defined networks older than N days, and idle build-cache entries
//! last used more than N days ago. Execution removes only items that were
//! in the plan, that the person selected, and that still qualify when
//! re-checked — one call per item, by id. No blanket prune call is ever
//! made: build cache goes through `/build/prune` with an `id` filter for
//! one entry at a time (Docker engines with API ≥ 1.42 only).

use crate::containers::list_rows;
use crate::engine::{Engine, EngineKind};
use crate::error::Result;
use crate::http::{query, Method, Request};
use crate::images;
use crate::model::s;
use crate::storage::{df, networks};
use crate::time::{now_s, rfc3339_to_unix};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::Arc;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CleanupItem {
    /// `image`, `container`, `network`, `build_cache`
    pub kind: String,
    pub id: String,
    pub name: String,
    pub size: Option<u64>,
    pub reason: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Include {
    #[serde(default = "yes")]
    pub images: bool,
    #[serde(default = "yes")]
    pub containers: bool,
    #[serde(default = "yes")]
    pub networks: bool,
    #[serde(default = "yes")]
    pub build_cache: bool,
}

fn yes() -> bool {
    true
}

impl Default for Include {
    fn default() -> Self {
        Include { images: true, containers: true, networks: true, build_cache: true }
    }
}

pub async fn plan(engine: &Arc<Engine>, older_than_days: u32, inc: &Include) -> Result<Vec<CleanupItem>> {
    let cutoff = now_s() - older_than_days as i64 * 86_400;
    let mut items = Vec::new();
    if inc.images {
        for i in images::list_rows(engine).await? {
            if i.dangling && i.used_by.is_empty() {
                items.push(CleanupItem { kind: "image".into(), name: format!("<none> {}", i.short_id), id: i.id, size: Some(i.size), reason: "dangling image, no container uses it".into() });
            }
        }
    }
    if inc.containers {
        for c in list_rows(engine, true).await? {
            if !matches!(c.state.as_str(), "exited" | "created" | "dead") {
                continue;
            }
            let when = c.finished_at.unwrap_or(c.created);
            if when < cutoff {
                let days = (now_s() - when) / 86_400;
                items.push(CleanupItem { kind: "container".into(), id: c.id, name: c.name, size: None, reason: format!("{} {days} days ago", if c.finished_at.is_some() { "stopped" } else { "created, never started," }) });
            }
        }
    }
    if inc.networks {
        for n in networks(engine).await? {
            if n.builtin || !n.users.is_empty() || n.driver == "host" || n.driver == "null" {
                continue;
            }
            if n.created.is_none_or(|c| c < cutoff) {
                items.push(CleanupItem { kind: "network".into(), id: n.id, name: n.name, size: None, reason: "no container (running or stopped) uses it".into() });
            }
        }
    }
    if inc.build_cache && engine.kind() == EngineKind::Docker {
        if let Ok(d) = df(engine).await {
            for b in d.get("BuildCache").and_then(Value::as_array).into_iter().flatten() {
                let in_use = b.get("InUse").and_then(Value::as_bool).unwrap_or(true);
                let shared = b.get("Shared").and_then(Value::as_bool).unwrap_or(true);
                let last = rfc3339_to_unix(&s(b, "/LastUsedAt")).or_else(|| rfc3339_to_unix(&s(b, "/CreatedAt"))).unwrap_or(now_s());
                let id = s(b, "/ID");
                if !in_use && !shared && last < cutoff && id.len() >= 10 && id.bytes().all(|c| c.is_ascii_alphanumeric()) {
                    let desc = s(b, "/Description");
                    items.push(CleanupItem { kind: "build_cache".into(), name: if desc.is_empty() { id.clone() } else { desc.chars().take(80).collect() }, size: b.get("Size").and_then(Value::as_u64), reason: format!("build cache last used {} days ago", (now_s() - last) / 86_400), id });
                }
            }
        }
    }
    Ok(items)
}

#[derive(Debug, Default, Serialize)]
pub struct Outcome {
    pub removed: Vec<Value>,
    pub skipped: Vec<Value>,
    pub failed: Vec<Value>,
}

/// Remove the selected items of a stored plan that still qualify.
pub async fn execute(engine: &Arc<Engine>, stored: &[CleanupItem], selected: &[String], older_than_days: u32) -> Result<Outcome> {
    let fresh = plan(engine, older_than_days, &Include::default()).await?;
    let mut out = Outcome::default();
    for id in selected {
        let Some(item) = stored.iter().find(|i| &i.id == id) else {
            out.skipped.push(json!({"id": id, "reason": "not in this plan"}));
            continue;
        };
        if !fresh.iter().any(|f| f.id == item.id && f.kind == item.kind) {
            out.skipped.push(json!({"id": id, "reason": "no longer qualifies (in use or changed since the plan)"}));
            continue;
        }
        let r: Result<bool> = match item.kind.as_str() {
            "container" => engine.delete(&format!("/containers/{}?{}", item.id, query(&[("v", "0"), ("force", "0")]))).await.map(|_| true),
            "image" => engine.delete(&format!("/images/{}?{}", crate::http::enc(&item.id), query(&[("force", "0"), ("noprune", "0")]))).await.map(|_| true),
            "network" => engine.delete(&format!("/networks/{}", item.id)).await.map(|_| true),
            "build_cache" => {
                if !engine.api_at_least("1.42") {
                    out.skipped.push(json!({"id": id, "reason": "removing single build-cache entries needs engine API 1.42 or newer"}));
                    continue;
                }
                let filters = json!({"id": [item.id]}).to_string();
                match engine.call(Request::new(Method::Post, format!("/build/prune?{}", query(&[("filters", &filters)])))).await {
                    Ok(resp) => {
                        let v: Value = resp.json(1 << 20).await.unwrap_or(Value::Null);
                        Ok(v.get("CachesDeleted").and_then(Value::as_array).is_some_and(|a| !a.is_empty()))
                    }
                    Err(e) => Err(e),
                }
            }
            _ => continue,
        };
        match r {
            Ok(true) => out.removed.push(json!({"id": item.id, "kind": item.kind, "name": item.name})),
            Ok(false) => out.skipped.push(json!({"id": id, "reason": "the engine kept it"})),
            Err(e) => out.failed.push(json!({"id": id, "error": e.to_string()})),
        }
    }
    Ok(out)
}
