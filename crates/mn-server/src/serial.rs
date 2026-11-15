//! Serial proxy: a USB serial port on the server machine, streamed to a
//! browser over a WebSocket (§3.2.3). Makers can monitor; writes, DTR/RTS
//! and board resets need the Admin role (the spec gives Makers "monitor
//! serial" and Admins "full terminal").

use crate::auth::{bad, forbidden, principal, ApiResult, Shared};
use crate::state::Role;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Query, State};
use axum::http::{header, HeaderMap, Method};
use axum::response::Response;
use futures_util::{SinkExt, StreamExt};
use mn_serial::{SerialEvent, Session, SessionParams};
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};

#[derive(Deserialize)]
pub struct Open {
    port: String,
    baud: u32,
}

/// Ports a client may open: those the OS lists, plus `MN_SERIAL_EXTRA`
/// (comma-separated, for virtual ports).
fn allowed(port: &str) -> bool {
    let extra = std::env::var("MN_SERIAL_EXTRA").unwrap_or_default();
    extra.split(',').any(|p| !p.is_empty() && p.trim() == port) || mn_serial::list_ports().map(|v| v.iter().any(|p| p.name == port)).unwrap_or(false)
}

pub async fn serial_ws(State(app): State<Shared>, h: HeaderMap, Query(q): Query<Open>, ws: WebSocketUpgrade) -> ApiResult<Response> {
    let p = principal(&app, &h, &Method::GET)?;
    p.need(Role::Maker)?;
    // Cookie-authenticated sockets: refuse other sites (cross-site WebSocket hijacking).
    if p.session.is_some() {
        let origin = h.get(header::ORIGIN).and_then(|v| v.to_str().ok()).unwrap_or("");
        let public = app.cfg.public_url.trim_end_matches('/');
        let host = h.get(header::HOST).and_then(|v| v.to_str().ok()).unwrap_or("");
        if origin != public && origin != format!("http://{host}") && origin != format!("https://{host}") {
            return Err(forbidden("this page's origin may not open serial ports"));
        }
    }
    if !(50..=4_000_000).contains(&q.baud) {
        return Err(bad("baud rate out of range"));
    }
    if !allowed(&q.port) {
        return Err(bad(format!("{} is not a serial port on this server", q.port)));
    }
    if !app.serial_busy.lock().unwrap().insert(q.port.clone()) {
        return Err(bad(format!("{} is already open on this server", q.port)));
    }
    let admin = p.role >= Role::Admin;
    let app2 = app.clone();
    Ok(ws.on_upgrade(move |socket| async move {
        run(socket, q.port.clone(), q.baud, admin).await;
        app2.serial_busy.lock().unwrap().remove(&q.port);
    }))
}

async fn run(socket: WebSocket, port: String, baud: u32, admin: bool) {
    let (mut tx, mut rx) = socket.split();
    let (etx, mut erx) = tokio::sync::mpsc::unbounded_channel::<SerialEvent>();
    let sink: mn_serial::EventSink = Arc::new(move |e| {
        let _ = etx.send(e);
    });
    let params = SessionParams { port: port.clone(), baud };
    let opened = tokio::task::spawn_blocking(move || Session::open(params, sink)).await;
    let session = match opened {
        Ok(Ok(s)) => Arc::new(Mutex::new(Some(s))),
        Ok(Err(e)) => {
            let _ = tx.send(Message::Text(json!({ "type": "error", "message": e.to_string() }).to_string().into())).await;
            return;
        }
        Err(e) => {
            let _ = tx.send(Message::Text(json!({ "type": "error", "message": e.to_string() }).to_string().into())).await;
            return;
        }
    };
    let _ = tx.send(Message::Text(json!({ "type": "open", "port": port, "baud": baud, "write": admin }).to_string().into())).await;
    loop {
        tokio::select! {
            ev = erx.recv() => {
                let Some(ev) = ev else { break };
                let done = matches!(ev, SerialEvent::Disconnected { .. });
                if tx.send(Message::Text(serde_json::to_string(&ev).unwrap_or_default().into())).await.is_err() || done {
                    break;
                }
            }
            msg = rx.next() => {
                let Some(Ok(msg)) = msg else { break };
                let Message::Text(t) = msg else { continue };
                let Ok(v) = serde_json::from_str::<Value>(&t) else { continue };
                let reply = if !admin {
                    Some("writing to the port needs the Admin role".to_string())
                } else {
                    let s = session.clone();
                    tokio::task::spawn_blocking(move || {
                        let mut g = s.lock().unwrap();
                        let Some(sess) = g.as_mut() else { return Some("closed".to_string()) };
                        let r = if let Some(w) = v.get("write").and_then(Value::as_str) {
                            sess.write(w.as_bytes())
                        } else if let Some(l) = v.get("lines") {
                            sess.set_lines(l.get("dtr").and_then(Value::as_bool), l.get("rts").and_then(Value::as_bool))
                        } else if v.get("reset").is_some() {
                            sess.reset_board()
                        } else {
                            return None;
                        };
                        r.err().map(|e| e.to_string())
                    })
                    .await
                    .unwrap_or_else(|e| Some(e.to_string()))
                };
                if let Some(m) = reply {
                    let _ = tx.send(Message::Text(json!({ "type": "error", "message": m }).to_string().into())).await;
                }
            }
        }
    }
    let taken = session.lock().unwrap().take();
    if let Some(s) = taken {
        tokio::task::spawn_blocking(move || s.close());
    }
}
