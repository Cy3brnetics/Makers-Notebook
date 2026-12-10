//! MCP server: JSON-RPC 2.0 over newline-delimited streams
//! (spec revision 2025-06-18, stdio framing). Implements `initialize`,
//! `notifications/initialized`, `ping`, `tools/list`, `tools/call`.
//!
//! The official `rmcp` SDK was not adopted: the subset needed here is small,
//! and keeping the dispatch in this crate keeps the safety boundary (the
//! gateway) the only path to a handler.

use crate::tool::{Safety, Session, ToolError};
use crate::Gateway;
use serde_json::{json, Value};
use std::io::{BufRead, Write};

pub const PROTOCOL_VERSION: &str = "2025-06-18";
const SUPPORTED: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];

fn ok(id: &Value, result: Value) -> Value {
    json!({"jsonrpc":"2.0","id":id,"result":result})
}

fn rpc_err(id: &Value, code: i64, msg: impl Into<String>) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":msg.into()}})
}

/// Handle one JSON-RPC message. Notifications produce no reply.
pub fn handle(gw: &Gateway, session: &Session, msg: &Value) -> Option<Value> {
    let Some(method) = msg.get("method").and_then(Value::as_str) else {
        // A response or garbage: nothing to answer.
        return msg.get("id").filter(|_| msg.get("result").is_none() && msg.get("error").is_none()).map(|id| rpc_err(id, -32600, "invalid request"));
    };
    let Some(id) = msg.get("id") else {
        return None; // notification (e.g. notifications/initialized)
    };
    let params = msg.get("params").cloned().unwrap_or(Value::Null);
    Some(match method {
        "initialize" => {
            let want = params.get("protocolVersion").and_then(Value::as_str).unwrap_or("");
            let version = if SUPPORTED.contains(&want) { want } else { PROTOCOL_VERSION };
            ok(
                id,
                json!({
                    "protocolVersion": version,
                    "capabilities": {"tools": {"listChanged": false}},
                    "serverInfo": {"name": "makers-notebook", "version": env!("CARGO_PKG_VERSION")},
                    "instructions": "Lab bench tools. State-changing tools ask for approval in the Maker's Notebook window."
                }),
            )
        }
        "ping" => ok(id, json!({})),
        "tools/list" => {
            // Tools the user turned off are not listed (the gateway refuses them anyway).
            let tools: Vec<Value> = gw
                .enabled_tools()
                .into_iter()
                .map(|t| {
                    json!({
                        "name": t.name,
                        "description": format!("{} [safety: {}]", t.description, match t.safety {
                            Safety::ReadOnly => "read-only", Safety::StateChanging => "state-changing, needs approval", Safety::Actuating => "actuating, needs approval" }),
                        "inputSchema": t.input_schema,
                        "annotations": {"readOnlyHint": t.safety == Safety::ReadOnly, "destructiveHint": t.safety == Safety::Actuating},
                    })
                })
                .collect();
            ok(id, json!({"tools": tools}))
        }
        "tools/call" => {
            let Some(name) = params.get("name").and_then(Value::as_str) else {
                return Some(rpc_err(id, -32602, "missing tool name"));
            };
            let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
            match gw.call(session, name, args) {
                Ok(v) => {
                    let text = match &v {
                        Value::String(s) => s.clone(),
                        other => serde_json::to_string_pretty(other).unwrap_or_default(),
                    };
                    let mut r = json!({"content":[{"type":"text","text":text}],"isError":false});
                    if v.is_object() {
                        r["structuredContent"] = v;
                    }
                    ok(id, r)
                }
                Err(ToolError::UnknownTool(n)) => rpc_err(id, -32602, format!("unknown tool \"{n}\"")),
                // Execution and validation failures are reported in-band so the model can correct itself.
                Err(e) => ok(id, json!({"content":[{"type":"text","text":e.to_string()}],"isError":true})),
            }
        }
        _ => rpc_err(id, -32601, format!("method not found: {method}")),
    })
}

/// Serve until EOF. One message per line.
pub fn serve<R: BufRead, W: Write>(gw: &Gateway, session: &Session, reader: R, mut writer: W) -> std::io::Result<()> {
    for line in reader.lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<Value>(&line) {
            Ok(Value::Array(batch)) => {
                let rs: Vec<Value> = batch.iter().filter_map(|m| handle(gw, session, m)).collect();
                (!rs.is_empty()).then_some(Value::Array(rs))
            }
            Ok(msg) => handle(gw, session, &msg),
            Err(e) => Some(rpc_err(&Value::Null, -32700, format!("parse error: {e}"))),
        };
        if let Some(r) = reply {
            writeln!(writer, "{r}")?;
            writer.flush()?;
        }
    }
    Ok(())
}
