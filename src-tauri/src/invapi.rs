//! Local inventory API (§3.15.6): read-only REST endpoints, a WebSocket
//! event stream, and inbound webhooks. Off by default; binds to 127.0.0.1
//! unless "LAN" is ticked. Every request needs the API token
//! (`Authorization: Bearer <token>`, or `?token=` for WebSocket clients);
//! inbound webhooks may instead sign the body with HMAC-SHA256 using the
//! token as key (`X-MN-Signature: sha256=<hex>`).
//!
//! Endpoints: `GET /api/v1/health`, `GET /api/v1/parts?q=&limit=`,
//! `GET /api/v1/parts/{sku}`, `GET /api/v1/low-stock`,
//! `POST /api/v1/hooks/{name}` (published as `on_webhook_receive`),
//! `GET /api/v1/events` (WebSocket: inventory, print, transfer and webhook events).
//!
//! Nothing here changes stock or drives hardware: inbound webhooks only
//! publish an event, and flows cannot actuate hardware unattended.

use super::inventory::{with, InventoryState};
use super::AppState;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use hmac::{Hmac, Mac};
use mn_events::Topic;
use serde_json::{json, Value};
use sha2::Sha256;
use std::collections::HashMap;
use std::sync::Mutex;
use tauri::{AppHandle, Manager};
use tokio_util::sync::CancellationToken;

static RUNNING: Mutex<Option<(CancellationToken, String)>> = Mutex::new(None);

pub fn running() -> Option<String> {
    RUNNING.lock().unwrap().as_ref().map(|(_, a)| a.clone())
}

#[derive(Clone)]
struct Ctx {
    app: AppHandle,
    token: String,
}

fn bearer_ok(h: &HeaderMap, q: &HashMap<String, String>, token: &str) -> bool {
    let given = h.get("authorization").and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer ")).map(str::to_string).or_else(|| q.get("token").cloned());
    given.is_some_and(|g| constant_eq(g.as_bytes(), token.as_bytes()))
}

fn constant_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

pub fn signature(token: &str, body: &[u8]) -> String {
    let mut m = Hmac::<Sha256>::new_from_slice(token.as_bytes()).expect("hmac");
    m.update(body);
    format!("sha256={}", m.finalize().into_bytes().iter().map(|b| format!("{b:02x}")).collect::<String>())
}

fn deny() -> Response {
    (StatusCode::UNAUTHORIZED, Json(json!({ "error": "missing or wrong API token" }))).into_response()
}

fn inv_call<R: serde::Serialize>(c: &Ctx, f: impl FnOnce(&mut mn_inventory::Inventory) -> mn_inventory::Result<R>) -> Response {
    let st = c.app.state::<AppState>();
    let inv = c.app.state::<InventoryState>();
    match with(&st, &inv, f) {
        Ok(v) => Json(v).into_response(),
        Err(e) if e.starts_with("no part") || e.contains("not found") => (StatusCode::NOT_FOUND, Json(json!({ "error": e }))).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))).into_response(),
    }
}

async fn health(State(c): State<Ctx>, h: HeaderMap, Query(q): Query<HashMap<String, String>>) -> Response {
    if !bearer_ok(&h, &q, &c.token) {
        return deny();
    }
    Json(json!({ "ok": true, "app": "makers-notebook", "api": 1 })).into_response()
}

async fn parts(State(c): State<Ctx>, h: HeaderMap, Query(q): Query<HashMap<String, String>>) -> Response {
    if !bearer_ok(&h, &q, &c.token) {
        return deny();
    }
    let filter = mn_inventory::db::parse_filter(q.get("q").map(String::as_str).unwrap_or(""));
    let limit = q.get("limit").and_then(|l| l.parse().ok()).unwrap_or(100usize).min(1000);
    inv_call(&c, |db| db.search(&filter, limit))
}

async fn part(State(c): State<Ctx>, h: HeaderMap, Query(q): Query<HashMap<String, String>>, Path(sku): Path<String>) -> Response {
    if !bearer_ok(&h, &q, &c.token) {
        return deny();
    }
    inv_call(&c, |db| {
        let row = db.stock(&sku)?;
        let lots = db.lots(&sku)?;
        Ok(json!({ "stock": row, "lots": lots }))
    })
}

async fn low(State(c): State<Ctx>, h: HeaderMap, Query(q): Query<HashMap<String, String>>) -> Response {
    if !bearer_ok(&h, &q, &c.token) {
        return deny();
    }
    inv_call(&c, |db| db.low_stock())
}

async fn hook(State(c): State<Ctx>, h: HeaderMap, Query(q): Query<HashMap<String, String>>, Path(name): Path<String>, body: axum::body::Bytes) -> Response {
    let signed = h.get("x-mn-signature").and_then(|v| v.to_str().ok()).is_some_and(|s| constant_eq(s.as_bytes(), signature(&c.token, &body).as_bytes()));
    if !signed && !bearer_ok(&h, &q, &c.token) {
        return deny();
    }
    if name.is_empty() || name.len() > 64 || !name.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_') {
        return (StatusCode::BAD_REQUEST, Json(json!({ "error": "hook names are letters, digits, - and _" }))).into_response();
    }
    let payload: Value = serde_json::from_slice(&body).unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&body).chars().take(64 * 1024).collect()));
    // The shared `on_webhook_receive` shape (also the flows listener's): `{ hook, body, signed, via }`.
    c.app.state::<AppState>().publish(Topic::WebhookReceive, "local-api", mn_flow::triggers::webhook::bus_payload(&name, payload, "local-api", signed, None));
    (StatusCode::ACCEPTED, Json(json!({ "accepted": true, "event": "on_webhook_receive" }))).into_response()
}

async fn events(State(c): State<Ctx>, h: HeaderMap, Query(q): Query<HashMap<String, String>>, ws: WebSocketUpgrade) -> Response {
    if !bearer_ok(&h, &q, &c.token) {
        return deny();
    }
    let rx = c.app.state::<AppState>().bus.subscribe();
    ws.on_upgrade(move |s| stream(s, rx))
}

fn streamed(t: Topic) -> bool {
    let n = t.name();
    n.starts_with("on_inventory_") || n.starts_with("on_print_") || n.starts_with("on_transfer_") || n == "on_bed_temp_reached" || n == "on_webhook_receive"
}

async fn stream(mut s: WebSocket, mut rx: tokio::sync::broadcast::Receiver<mn_events::Event>) {
    let _ = s.send(Message::Text(json!({ "hello": "makers-notebook", "api": 1 }).to_string().into())).await;
    loop {
        tokio::select! {
            ev = rx.recv() => match ev {
                Ok(e) if streamed(e.topic) => {
                    if s.send(Message::Text(e.to_json().to_string().into())).await.is_err() {
                        return;
                    }
                }
                Ok(_) => {}
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                Err(_) => return,
            },
            m = s.recv() => match m {
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => return,
                _ => {}
            },
        }
    }
}

/// Start (or restart) the server with the current settings. Returns the address.
pub async fn start(app: AppHandle) -> Result<String, String> {
    stop();
    let mut s = super::invio::load(&app);
    if s.api_token.as_deref().is_none_or(|t| t.len() < 32) {
        s.api_token = Some((0..32).map(|_| format!("{:x}", rand::random::<u8>() % 16)).collect());
    }
    s.api_enabled = true;
    super::transfer::write_private(&app.state::<AppState>().data_dir.join("inventory-integrations.json"), &serde_json::to_vec_pretty(&s).map_err(|e| e.to_string())?)?;
    let ip = if s.api_lan { "0.0.0.0" } else { "127.0.0.1" };
    let l = tokio::net::TcpListener::bind((ip, s.api_port.unwrap_or(7319))).await.map_err(|e| format!("cannot listen on {ip}:{}: {e}", s.api_port.unwrap_or(7319)))?;
    let addr = l.local_addr().map_err(|e| e.to_string())?.to_string();
    let ctx = Ctx { app, token: s.api_token.unwrap() };
    let router = Router::new()
        .route("/api/v1/health", get(health))
        .route("/api/v1/parts", get(parts))
        .route("/api/v1/parts/{sku}", get(part))
        .route("/api/v1/low-stock", get(low))
        .route("/api/v1/hooks/{name}", post(hook))
        .route("/api/v1/events", get(events))
        .layer(DefaultBodyLimit::max(1024 * 1024))
        .with_state(ctx);
    let cancel = CancellationToken::new();
    let c2 = cancel.clone();
    tauri::async_runtime::spawn(async move {
        let _ = axum::serve(l, router).with_graceful_shutdown(async move { c2.cancelled().await }).await;
    });
    *RUNNING.lock().unwrap() = Some((cancel, addr.clone()));
    Ok(addr)
}

pub fn stop() {
    if let Some((c, _)) = RUNNING.lock().unwrap().take() {
        c.cancel();
    }
}

#[tauri::command]
pub async fn inventory_api_set(enabled: bool, rotate: bool, app: AppHandle) -> Result<Value, String> {
    if rotate {
        let mut s = super::invio::load(&app);
        s.api_token = None;
        super::transfer::write_private(&app.state::<AppState>().data_dir.join("inventory-integrations.json"), &serde_json::to_vec_pretty(&s).map_err(|e| e.to_string())?)?;
    }
    if enabled {
        start(app.clone()).await?;
    } else {
        stop();
        let mut s = super::invio::load(&app);
        s.api_enabled = false;
        super::transfer::write_private(&app.state::<AppState>().data_dir.join("inventory-integrations.json"), &serde_json::to_vec_pretty(&s).map_err(|e| e.to_string())?)?;
    }
    Ok(super::invio::inventory_integrations(app))
}

/// Restart the API at app start if the user left it on.
pub fn autostart(app: AppHandle) {
    if super::invio::load(&app).api_enabled {
        tauri::async_runtime::spawn(async move {
            if let Err(e) = start(app).await {
                eprintln!("inventory API: {e}");
            }
        });
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn signatures() {
        assert_eq!(super::signature("key", b"The quick brown fox jumps over the lazy dog"), "sha256=f7bc83f430538424b13298e6aa6fb143ef4d59a14946175997479dbc2d1a3cd8");
        assert!(super::constant_eq(b"abc", b"abc"));
        assert!(!super::constant_eq(b"abc", b"abd"));
    }
}
