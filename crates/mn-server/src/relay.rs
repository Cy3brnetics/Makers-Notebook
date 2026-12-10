//! Blind relay for code-protected shares (ADR 0028 §7).
//!
//! The sender opens `/api/relay/<number>?role=open` (signed in: only this
//! server's users can create shares) and waits. The receiver joins with
//! `?role=join` (no account needed). The server tells both "paired" and then
//! copies binary messages between them. Everything it carries is already
//! encrypted end to end with a key it never sees (SPAKE2 over the share code).
//!
//! Limits: 8 shares at once, 30 minutes to join, 30 minutes and 4 GiB per pair.

use crate::auth::{bad, principal, ApiError, ApiResult, Shared};
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::Response;
use futures_util::{SinkExt, StreamExt};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;
use tokio::sync::oneshot;

const MAX_SHARES: usize = 8;
const WAIT: Duration = Duration::from_secs(30 * 60);
const PAIR_TIME: Duration = Duration::from_secs(30 * 60);
const PAIR_BYTES: u64 = 4 << 30;
const MAX_MESSAGE: usize = 2 << 20;

struct Slot {
    id: u64,
    tx: oneshot::Sender<WebSocket>,
}

#[derive(Default)]
struct Relays {
    waiting: Mutex<HashMap<u16, Slot>>,
    live: AtomicUsize,
    next: AtomicU64,
}

static RELAYS: LazyLock<Relays> = LazyLock::new(Relays::default);

#[derive(serde::Deserialize)]
pub struct RelayQ {
    role: String,
}

fn err(code: StatusCode, m: &str) -> ApiError {
    ApiError(code, m.to_string())
}

pub async fn relay_ws(State(app): State<Shared>, h: HeaderMap, Path(np): Path<u16>, Query(q): Query<RelayQ>, ws: WebSocketUpgrade) -> ApiResult<Response> {
    if !(1..=999).contains(&np) {
        return Err(bad("share numbers run from 1 to 999"));
    }
    let ws = ws.max_message_size(MAX_MESSAGE).max_frame_size(MAX_MESSAGE);
    match q.role.as_str() {
        "open" => {
            principal(&app, &h, &Method::GET)?;
            let mut w = RELAYS.waiting.lock().unwrap();
            if w.contains_key(&np) {
                return Err(err(StatusCode::CONFLICT, "that share number is already waiting"));
            }
            if RELAYS.live.load(Ordering::SeqCst) + w.len() >= MAX_SHARES {
                return Err(err(StatusCode::SERVICE_UNAVAILABLE, "the relay is busy; try again in a few minutes"));
            }
            let (tx, rx) = oneshot::channel();
            let id = RELAYS.next.fetch_add(1, Ordering::SeqCst);
            w.insert(np, Slot { id, tx });
            Ok(ws.on_upgrade(move |sock| opener(np, id, sock, rx)))
        }
        "join" => {
            if !RELAYS.waiting.lock().unwrap().contains_key(&np) {
                return Err(err(StatusCode::NOT_FOUND, "no share with that number is waiting"));
            }
            Ok(ws.on_upgrade(move |sock| joiner(np, sock)))
        }
        _ => Err(bad("role must be open or join")),
    }
}

fn forget(np: u16, id: u64) {
    let mut w = RELAYS.waiting.lock().unwrap();
    if w.get(&np).is_some_and(|s| s.id == id) {
        w.remove(&np);
    }
}

async fn opener(np: u16, id: u64, mut sock: WebSocket, mut rx: oneshot::Receiver<WebSocket>) {
    let deadline = tokio::time::sleep(WAIT);
    tokio::pin!(deadline);
    let peer = loop {
        tokio::select! {
            r = &mut rx => break r.ok(),
            m = sock.recv() => match m {
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
                _ => break None, // the sender gave up (or sent data too early)
            },
            _ = &mut deadline => break None,
        }
    };
    forget(np, id);
    match peer {
        Some(peer) => pipe(sock, peer).await,
        None => {
            let _ = sock.send(Message::Close(None)).await;
        }
    }
}

async fn joiner(np: u16, mut sock: WebSocket) {
    let slot = RELAYS.waiting.lock().unwrap().remove(&np);
    match slot {
        Some(s) => {
            if let Err(mut sock) = s.tx.send(sock) {
                let _ = sock.send(Message::Close(None)).await;
            }
        }
        None => {
            let _ = sock.send(Message::Close(None)).await;
        }
    }
}

async fn pipe(a: WebSocket, b: WebSocket) {
    RELAYS.live.fetch_add(1, Ordering::SeqCst);
    let bytes = Arc::new(AtomicU64::new(0));
    let (mut a_tx, mut a_rx) = a.split();
    let (mut b_tx, mut b_rx) = b.split();
    let ok = a_tx.send(Message::Text("paired".into())).await.is_ok() && b_tx.send(Message::Text("paired".into())).await.is_ok();
    if ok {
        let count = |n: usize, bytes: &AtomicU64| bytes.fetch_add(n as u64, Ordering::SeqCst) + n as u64 <= PAIR_BYTES;
        let ab = {
            let bytes = bytes.clone();
            async move {
                while let Some(Ok(m)) = a_rx.next().await {
                    match m {
                        Message::Binary(d) if count(d.len(), &bytes) => {
                            if b_tx.send(Message::Binary(d)).await.is_err() {
                                break;
                            }
                        }
                        Message::Ping(_) | Message::Pong(_) => {}
                        _ => break,
                    }
                }
                let _ = b_tx.send(Message::Close(None)).await;
            }
        };
        let ba = {
            let bytes = bytes.clone();
            async move {
                while let Some(Ok(m)) = b_rx.next().await {
                    match m {
                        Message::Binary(d) if count(d.len(), &bytes) => {
                            if a_tx.send(Message::Binary(d)).await.is_err() {
                                break;
                            }
                        }
                        Message::Ping(_) | Message::Pong(_) => {}
                        _ => break,
                    }
                }
                let _ = a_tx.send(Message::Close(None)).await;
            }
        };
        let _ = tokio::time::timeout(PAIR_TIME, async {
            tokio::select! {
                _ = ab => {}
                _ = ba => {}
            }
        })
        .await;
    }
    RELAYS.live.fetch_sub(1, Ordering::SeqCst);
}
