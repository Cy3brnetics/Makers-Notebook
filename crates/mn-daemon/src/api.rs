//! The attach API on `127.0.0.1:<port>`. Every request needs
//! `Authorization: Bearer <token>` (the token file is mode 0600 in the
//! user's app data dir) and must come from loopback.
//!
//! | Method | Path | Body | Does |
//! |---|---|---|---|
//! | GET | /status | – | the status view |
//! | POST | /attach | `{client, project?}` | the app is open; adds the project |
//! | POST | /ping | – | keep the attachment alive (every 30 s) |
//! | POST | /detach | – | the app closed |
//! | GET | /observations?since=N | – | `{next, items}` for the assistant |
//! | GET | /pending | – | all items |
//! | POST | /pending/approve, /pending/deny | `{n}` | decide an item (the user clicked) |
//! | POST | /report/check | `CheckStatus` | last result of a check |
//! | POST | /report/devices | `{ports}` | devices the app uses |
//! | POST | /report/nodes | `{nodes: [NodeStatus]}` | fleet health the app saw |
//! | GET | /channels | – | Telegram view (paired, code, events) |
//! | POST | /channels/telegram/token | `{token}` | start Telegram (token kept in memory) |
//! | POST | /channels/telegram/stop | – | stop Telegram |
//! | GET | /channels/all | – | `{telegram, matrix, signal, email}` views |
//! | POST | /channels/matrix/start | `{homeserver, token, room}` | start Matrix (token kept in memory) |
//! | POST | /channels/signal/start | `{account}` | start Signal through signal-cli |
//! | POST | /channels/email/start | `{config, password}` | start the email digest (password in memory) |
//! | POST | /channels/email/send-now | – | mail the digest now (asks first for someone else's address) |
//! | POST | /channels/{matrix,signal,email}/stop | – | stop that channel |
//! | POST | /channels/pair-code | `{channel?}` | `{code, expires_ms}` (default Telegram) |
//! | POST | /channels/allow/remove | `{id, channel?}` | unpair a phone |
//! | POST | /channels/test | `{channel?}` | send a test message |
//! | GET | /channels/chat/next | – | next phone message for the app's chat, or `null` |
//! | POST | /channels/chat/reply | `{id, text}` | the app's answer |
//! | POST | /propose-edit | `{project, path, content, append}` | an edit from the app's background work (tests too) |
//! | POST | /config/reload | – | re-read `config.json` after the app changed it |
//! | POST | /shutdown | – | stop the daemon |

use crate::host::DaemonHost;
use crate::{now_ms, Attach, Inner};
use mn_channels::localhttp::{Handler, Request, Response};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::Arc;

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn ok(v: Value) -> Response {
    Response::json(200, &v)
}

fn err(status: u16, msg: &str) -> Response {
    Response::json(status, &json!({ "error": msg }))
}

fn result(r: Result<String, String>) -> Response {
    match r {
        Ok(m) => ok(json!({ "ok": true, "message": m })),
        Err(e) => Response::json(400, &json!({ "ok": false, "error": e })),
    }
}

pub fn handler(inner: Arc<Inner>) -> Handler {
    Arc::new(move |req: Request| {
        if !req.peer_loopback {
            return err(403, "loopback only");
        }
        let auth = req.header("authorization").and_then(|h| h.strip_prefix("Bearer ")).unwrap_or("");
        if !ct_eq(auth.as_bytes(), inner.token.as_bytes()) {
            return err(401, "bad token");
        }
        route(&inner, req)
    })
}

fn route(inner: &Arc<Inner>, req: Request) -> Response {
    let body = req.json();
    match (req.method.as_str(), req.path.as_str()) {
        ("GET", "/status") => ok(inner.status_json()),
        ("POST", "/attach") => {
            let project = body["project"].as_str().map(str::to_string);
            if let Some(p) = &project {
                let mut f = inner.file.lock().unwrap();
                if f.add_project(&PathBuf::from(p)) {
                    let _ = f.save(inner.data());
                }
            }
            let now = now_ms();
            *inner.attached.lock().unwrap() = Some(Attach { client: body["client"].as_str().unwrap_or("app").to_string(), project, since_ms: now, last_ping_ms: now });
            ok(inner.status_json())
        }
        ("POST", "/ping") => {
            if let Some(a) = inner.attached.lock().unwrap().as_mut() {
                a.last_ping_ms = now_ms();
                return ok(json!({ "attached": true }));
            }
            ok(json!({ "attached": false }))
        }
        ("POST", "/detach") => {
            *inner.attached.lock().unwrap() = None;
            ok(json!({ "attached": false }))
        }
        ("GET", "/observations") => {
            let since = req.query.get("since").and_then(|s| s.parse().ok()).unwrap_or(0);
            let o = inner.outbox.lock().unwrap();
            ok(json!({ "next": o.last_seq(), "items": o.since(since) }))
        }
        ("GET", "/pending") => ok(json!(inner.pending.lock().unwrap().all())),
        ("POST", "/pending/approve") | ("POST", "/pending/deny") => {
            let Some(n) = body["n"].as_u64().map(|n| n as u32) else { return err(400, "n is missing") };
            result(if req.path.ends_with("approve") { inner.approve(n) } else { inner.deny(n) })
        }
        ("POST", "/report/check") => match serde_json::from_value(body) {
            Ok(c) => {
                crate::sources::report_check(inner, c);
                ok(json!({ "ok": true }))
            }
            Err(e) => err(400, &e.to_string()),
        },
        ("POST", "/report/devices") => {
            let ports: Vec<String> = body["ports"].as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).take(64).collect()).unwrap_or_default();
            inner.reports.lock().unwrap().devices = ports;
            ok(json!({ "ok": true }))
        }
        ("POST", "/report/nodes") => {
            let nodes = serde_json::from_value(body["nodes"].clone()).unwrap_or_default();
            inner.reports.lock().unwrap().nodes = nodes;
            ok(json!({ "ok": true }))
        }
        ("POST", "/heartbeat") => {
            crate::sources::beat(inner);
            ok(json!({ "beats": inner.heartbeat.lock().unwrap().beats }))
        }
        ("GET", "/channels") => ok(inner.channels.view(now_ms())),
        ("GET", "/channels/all") => ok(json!({ "telegram": inner.channels.view(now_ms()), "matrix": inner.matrix.view(now_ms()), "signal": inner.signal.view(now_ms()), "email": inner.email.view() })),
        ("POST", "/channels/matrix/start") => {
            let (Some(hs), Some(t), Some(room)) = (body["homeserver"].as_str(), body["token"].as_str(), body["room"].as_str()) else { return err(400, "homeserver, token and room are needed") };
            result(inner.matrix.start_matrix(hs, t, room, Arc::new(DaemonHost(inner.clone()))))
        }
        ("POST", "/channels/signal/start") => {
            let Some(acc) = body["account"].as_str() else { return err(400, "account is missing") };
            result(inner.signal.start_signal(acc, None, Arc::new(DaemonHost(inner.clone()))).map(|_| "Signal started.".into()))
        }
        ("POST", "/channels/email/start") => {
            let Ok(cfg) = serde_json::from_value::<mn_channels::email::EmailConfig>(body["config"].clone()) else { return err(400, "config is not valid") };
            result(inner.email.start(cfg, body["password"].as_str().unwrap_or("")).map(|_| "Email digest started.".into()))
        }
        ("POST", "/channels/email/send-now") => result(inner.email.flush(inner, true, None)),
        ("POST", "/channels/matrix/stop") | ("POST", "/channels/signal/stop") | ("POST", "/channels/email/stop") => {
            match req.path.split('/').nth(2) {
                Some("email") => inner.email.stop(),
                Some(k) => {
                    if let Some(c) = inner.service(k) {
                        c.stop();
                    }
                }
                None => {}
            }
            ok(json!({ "ok": true }))
        }
        ("POST", "/channels/telegram/token") => {
            let Some(t) = body["token"].as_str() else { return err(400, "token is missing") };
            if !inner.file.lock().unwrap().telegram.enabled {
                return err(400, "Telegram is turned off in the daemon settings");
            }
            result(inner.channels.start(t, Arc::new(DaemonHost(inner.clone()))).map(|_| "Telegram started.".into()))
        }
        ("POST", "/channels/telegram/stop") => {
            inner.channels.stop();
            ok(json!({ "ok": true }))
        }
        ("POST", "/channels/pair-code") => {
            let Some(svc) = inner.service(body["channel"].as_str().unwrap_or("telegram")) else { return err(400, "no such channel") };
            let (code, exp) = svc.pair_code(now_ms());
            ok(json!({ "code": code, "expires_ms": exp }))
        }
        ("POST", "/channels/allow/remove") => {
            let Some(id) = body["id"].as_str() else { return err(400, "id is missing") };
            let Some(svc) = inner.service(body["channel"].as_str().unwrap_or("telegram")) else { return err(400, "no such channel") };
            match svc.remove(id) {
                Ok(b) => ok(json!({ "removed": b })),
                Err(e) => err(400, &e),
            }
        }
        ("POST", "/channels/test") => match inner.service(body["channel"].as_str().unwrap_or("telegram")).ok_or_else(|| "no such channel".to_string()).and_then(|c| c.test_message()) {
            Ok(n) => ok(json!({ "sent": n })),
            Err(e) => err(400, &e),
        },
        ("GET", "/channels/chat/next") => ok(match inner.chat.next_job() {
            Some((id, r)) => json!({ "id": id, "request": r }),
            None => Value::Null,
        }),
        ("POST", "/channels/chat/reply") => {
            let (Some(id), Some(text)) = (body["id"].as_u64(), body["text"].as_str()) else { return err(400, "id and text are needed") };
            inner.chat.reply(id, text.to_string());
            ok(json!({ "ok": true }))
        }
        ("POST", "/propose-edit") => {
            let (Some(p), Some(path), Some(content)) = (body["project"].as_str(), body["path"].as_str(), body["content"].as_str()) else { return err(400, "project, path and content are needed") };
            let project = PathBuf::from(p);
            if !inner.projects().contains(&project) {
                return err(400, "that project is not one the daemon watches");
            }
            result(inner.propose_edit(&project, path, content, body["append"].as_bool().unwrap_or(false), body["origin"].as_str().unwrap_or("app")))
        }
        ("POST", "/config/reload") => {
            // The app saved config.json (channels, closed-window workers).
            let f = crate::settings::FileConfig::load(inner.data());
            *inner.file.lock().unwrap() = f;
            ok(json!({ "ok": true }))
        }
        ("POST", "/shutdown") => {
            inner.stop.store(true, Ordering::SeqCst);
            ok(json!({ "ok": true }))
        }
        _ => err(404, "no such endpoint"),
    }
}
