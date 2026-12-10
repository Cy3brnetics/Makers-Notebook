//! `claude -p --output-format stream-json --verbose` prints one JSON object
//! per line. [`parse_line`] turns a line into the few events the app shows;
//! everything else (hook lifecycle, token estimates, rate-limit heartbeats)
//! is dropped. Unknown shapes never fail a run.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Longest tool output or tool-input string forwarded to the UI.
pub const MAX_TEXT: usize = 8_000;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct McpServer {
    pub name: String,
    pub status: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Denial {
    pub tool: String,
    pub input: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Event {
    /// First line of a run: which session, model and servers.
    Init { session_id: String, model: String, cwd: String, permission_mode: String, version: String, tools: usize, mcp_servers: Vec<McpServer> },
    /// Assistant prose (Markdown).
    Text { text: String, parent: Option<String> },
    Thinking { text: String },
    ToolUse { id: String, name: String, input: Value, parent: Option<String> },
    ToolResult { id: String, content: String, is_error: bool },
    /// Last line of a run.
    Result { session_id: String, subtype: String, is_error: bool, text: String, turns: u32, duration_ms: u64, cost_usd: Option<f64>, denials: Vec<Denial> },
    /// Something the user should see that is not part of the conversation
    /// (rate limit reached, a line that was not JSON).
    Notice { text: String },
    /// Added by the runner: a file-editing tool succeeded on this project path.
    FileChanged { path: String },
    /// Added by the runner: a line the CLI wrote to stderr.
    Stderr { text: String },
}

fn s(v: &Value, key: &str) -> String {
    v.get(key).and_then(Value::as_str).unwrap_or_default().to_string()
}

fn opt_s(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).map(str::to_string)
}

/// Cut on a character boundary and say how much is missing.
pub fn clip(text: &str, max: usize) -> String {
    let n = text.chars().count();
    if n <= max {
        return text.to_string();
    }
    format!("{}\n… ({} more characters)", text.chars().take(max).collect::<String>(), n - max)
}

/// Clip every long string inside a tool input (file contents, patches).
fn clip_value(v: &Value) -> Value {
    match v {
        Value::String(t) => Value::String(clip(t, MAX_TEXT)),
        Value::Array(a) => Value::Array(a.iter().map(clip_value).collect()),
        Value::Object(o) => Value::Object(o.iter().map(|(k, x)| (k.clone(), clip_value(x))).collect()),
        other => other.clone(),
    }
}

/// A tool result is a string or a list of blocks; images become a marker.
fn result_text(content: Option<&Value>) -> String {
    match content {
        Some(Value::String(t)) => t.clone(),
        Some(Value::Array(blocks)) => blocks
            .iter()
            .map(|b| match b.get("type").and_then(Value::as_str) {
                Some("text") => s(b, "text"),
                Some(other) => format!("[{other}]"),
                None => b.as_str().unwrap_or_default().to_string(),
            })
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

fn blocks(msg: &Value) -> Vec<Value> {
    match msg.get("message").and_then(|m| m.get("content")) {
        Some(Value::Array(a)) => a.clone(),
        Some(Value::String(t)) => vec![serde_json::json!({"type": "text", "text": t})],
        _ => Vec::new(),
    }
}

fn assistant(v: &Value) -> Vec<Event> {
    let parent = opt_s(v, "parent_tool_use_id");
    let mut out = Vec::new();
    for b in blocks(v) {
        match b.get("type").and_then(Value::as_str) {
            Some("text") => {
                let text = s(&b, "text");
                if !text.trim().is_empty() {
                    out.push(Event::Text { text, parent: parent.clone() });
                }
            }
            Some("thinking") => {
                let text = s(&b, "thinking");
                if !text.trim().is_empty() {
                    out.push(Event::Thinking { text: clip(&text, MAX_TEXT) });
                }
            }
            Some("tool_use") => out.push(Event::ToolUse {
                id: s(&b, "id"),
                name: s(&b, "name"),
                input: clip_value(b.get("input").unwrap_or(&Value::Null)),
                parent: parent.clone(),
            }),
            _ => {}
        }
    }
    out
}

fn user(v: &Value) -> Vec<Event> {
    blocks(v)
        .iter()
        .filter(|b| b.get("type").and_then(Value::as_str) == Some("tool_result"))
        .map(|b| Event::ToolResult {
            id: s(b, "tool_use_id"),
            content: clip(&result_text(b.get("content")), MAX_TEXT),
            is_error: b.get("is_error").and_then(Value::as_bool).unwrap_or(false),
        })
        .collect()
}

fn result(v: &Value) -> Event {
    let subtype = s(v, "subtype");
    let mut text = s(v, "result");
    if text.is_empty() {
        if let Some(errs) = v.get("errors").and_then(Value::as_array) {
            text = errs.iter().map(|e| e.as_str().map(str::to_string).unwrap_or_else(|| e.to_string())).collect::<Vec<_>>().join("\n");
        }
    }
    let denials = v
        .get("permission_denials")
        .and_then(Value::as_array)
        .map(|a| a.iter().map(|d| Denial { tool: s(d, "tool_name"), input: clip_value(d.get("tool_input").unwrap_or(&Value::Null)) }).collect())
        .unwrap_or_default();
    Event::Result {
        session_id: s(v, "session_id"),
        is_error: v.get("is_error").and_then(Value::as_bool).unwrap_or(subtype != "success"),
        subtype,
        text,
        turns: v.get("num_turns").and_then(Value::as_u64).unwrap_or(0) as u32,
        duration_ms: v.get("duration_ms").and_then(Value::as_u64).unwrap_or(0),
        cost_usd: v.get("total_cost_usd").and_then(Value::as_f64),
        denials,
    }
}

/// Events for one output line. Blank lines give nothing; a line that is not
/// JSON is passed on as a notice so nothing the CLI says is lost.
pub fn parse_line(line: &str) -> Vec<Event> {
    let line = line.trim();
    if line.is_empty() {
        return Vec::new();
    }
    let Ok(v) = serde_json::from_str::<Value>(line) else {
        return vec![Event::Notice { text: clip(line, 2_000) }];
    };
    match v.get("type").and_then(Value::as_str) {
        Some("system") if v.get("subtype").and_then(Value::as_str) == Some("init") => vec![Event::Init {
            session_id: s(&v, "session_id"),
            model: s(&v, "model"),
            cwd: s(&v, "cwd"),
            permission_mode: s(&v, "permissionMode"),
            version: s(&v, "claude_code_version"),
            tools: v.get("tools").and_then(Value::as_array).map_or(0, Vec::len),
            mcp_servers: v
                .get("mcp_servers")
                .and_then(Value::as_array)
                .map(|a| a.iter().map(|m| McpServer { name: s(m, "name"), status: s(m, "status") }).collect())
                .unwrap_or_default(),
        }],
        Some("assistant") => assistant(&v),
        Some("user") => user(&v),
        Some("result") => vec![result(&v)],
        Some("rate_limit_event") => {
            let info = v.get("rate_limit_info").cloned().unwrap_or(Value::Null);
            let status = s(&info, "status");
            if status.is_empty() || status == "allowed" {
                Vec::new()
            } else {
                vec![Event::Notice { text: format!("Usage limit: {} ({})", status.replace('_', " "), s(&info, "rateLimitType").replace('_', " ")) }]
            }
        }
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn all(sample: &str) -> Vec<Event> {
        sample.lines().flat_map(parse_line).collect()
    }

    /// Recorded from `claude` 2.1.326 (lists and signatures shortened).
    const BASIC: &str = include_str!("../testdata/basic.jsonl");
    const EDIT: &str = include_str!("../testdata/edit.jsonl");
    const DENIED: &str = include_str!("../testdata/denied.jsonl");

    #[test]
    fn basic_run_is_init_text_result() {
        let ev = all(BASIC);
        assert_eq!(ev.len(), 3, "{ev:?}");
        let Event::Init { session_id, model, permission_mode, version, tools, mcp_servers, .. } = &ev[0] else { panic!("{:?}", ev[0]) };
        assert_eq!(session_id, "743787f7-bd6b-408d-b48a-67e75fe18a34");
        assert_eq!(model, "claude-haiku-5-5");
        assert_eq!(permission_mode, "default");
        assert_eq!(version, "2.1.326");
        assert!(*tools > 0);
        assert!(mcp_servers.is_empty());
        assert_eq!(ev[1], Event::Text { text: "ok".into(), parent: None });
        let Event::Result { session_id, subtype, is_error, text, turns, duration_ms, cost_usd, denials } = &ev[2] else { panic!("{:?}", ev[2]) };
        assert_eq!((session_id.as_str(), subtype.as_str(), *is_error, text.as_str(), *turns), ("743787f7-bd6b-408d-b48a-67e75fe18a34", "success", false, "ok", 1));
        assert_eq!(*duration_ms, 1400);
        assert!((cost_usd.unwrap() - 0.00218984).abs() < 1e-9);
        assert!(denials.is_empty());
    }

    #[test]
    fn edit_run_pairs_tool_uses_with_results() {
        let ev = all(EDIT);
        let uses: Vec<(&str, &str)> = ev.iter().filter_map(|e| if let Event::ToolUse { id, name, .. } = e { Some((name.as_str(), id.as_str())) } else { None }).collect();
        assert_eq!(uses.iter().map(|u| u.0).collect::<Vec<_>>(), ["Read", "Edit", "Bash"]);
        let results: Vec<&str> = ev.iter().filter_map(|e| if let Event::ToolResult { id, is_error, .. } = e { (!is_error).then_some(id.as_str()) } else { None }).collect();
        assert_eq!(results, uses.iter().map(|u| u.1).collect::<Vec<_>>());
        let edit = ev.iter().find_map(|e| if let Event::ToolUse { name, input, .. } = e { (name == "Edit").then_some(input) } else { None }).unwrap();
        assert_eq!(edit["file_path"], "/tmp/mn-claude-samples/work/a.txt");
        assert_eq!(edit["new_string"], "bye");
        // Empty thinking blocks and system chatter are not shown.
        assert!(!ev.iter().any(|e| matches!(e, Event::Thinking { .. } | Event::Notice { .. })));
        assert!(matches!(ev.last(), Some(Event::Result { turns: 4, is_error: false, .. })));
        assert!(matches!(&ev[0], Event::Init { permission_mode, .. } if permission_mode == "acceptEdits"));
    }

    #[test]
    fn denied_command_is_an_error_result_and_listed() {
        // Recorded with `--permission-prompt-tool` answered "deny" through the
        // app's MCP bridge (examples/permission_harness.rs); other MCP servers
        // of the recording account are left out of the init line.
        let ev = all(DENIED);
        assert!(matches!(&ev[0], Event::Init { mcp_servers, .. } if mcp_servers == &[McpServer { name: "makers-notebook".into(), status: "connected".into() }]));
        let denied_use = ev.iter().find_map(|e| if let Event::ToolUse { id, name, .. } = e { (name == "Bash").then_some(id.clone()) } else { None }).unwrap();
        assert!(ev.iter().any(|e| matches!(e, Event::ToolResult { id, is_error: true, .. } if *id == denied_use)), "{ev:?}");
        // A declined action does not fail the run: the model carries on.
        let Some(Event::Result { denials, is_error: false, .. }) = ev.last() else { panic!() };
        assert_eq!(denials.len(), 1);
        assert_eq!(denials[0].tool, "Bash");
        assert!(denials[0].input["command"].as_str().unwrap().contains("python3"));
    }

    #[test]
    fn odd_lines_never_panic() {
        assert!(parse_line("").is_empty());
        assert!(parse_line("   ").is_empty());
        assert_eq!(parse_line("Warning: something"), vec![Event::Notice { text: "Warning: something".into() }]);
        assert!(parse_line("[1,2]").is_empty());
        assert!(parse_line(r#"{"type":"system","subtype":"hook_started"}"#).is_empty());
        assert!(parse_line(r#"{"type":"assistant"}"#).is_empty());
        assert!(parse_line(r#"{"type":"future_thing","x":1}"#).is_empty());
    }

    #[test]
    fn error_results_and_block_results() {
        let ev = parse_line(&json!({"type":"result","subtype":"error_max_turns","session_id":"s","num_turns":8,"errors":["Reached maximum number of turns (8)"]}).to_string());
        assert!(matches!(&ev[0], Event::Result { is_error: true, text, cost_usd: None, .. } if text.contains("maximum number of turns")));
        let ev = parse_line(
            &json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","is_error":true,"content":[{"type":"text","text":"a"},{"type":"image","source":{}},{"type":"text","text":"b"}]}]}})
                .to_string(),
        );
        assert_eq!(ev, vec![Event::ToolResult { id: "t1".into(), content: "a\n[image]\nb".into(), is_error: true }]);
        // A plain user text message (the echoed prompt) is not a tool result.
        assert!(parse_line(&json!({"type":"user","message":{"content":"hi"}}).to_string()).is_empty());
    }

    #[test]
    fn subagent_text_keeps_its_parent_and_long_inputs_are_clipped() {
        let big = "x".repeat(MAX_TEXT + 50);
        let ev = parse_line(
            &json!({"type":"assistant","parent_tool_use_id":"toolu_p","message":{"content":[
                {"type":"thinking","thinking":"plan"},
                {"type":"text","text":"hello"},
                {"type":"tool_use","id":"t2","name":"Write","input":{"file_path":"a.txt","content":big}}]}})
            .to_string(),
        );
        assert_eq!(ev[0], Event::Thinking { text: "plan".into() });
        assert_eq!(ev[1], Event::Text { text: "hello".into(), parent: Some("toolu_p".into()) });
        let Event::ToolUse { input, parent, .. } = &ev[2] else { panic!() };
        assert_eq!(parent.as_deref(), Some("toolu_p"));
        assert!(input["content"].as_str().unwrap().ends_with("… (50 more characters)"));
        assert_eq!(input["file_path"], "a.txt");
    }

    #[test]
    fn rate_limit_is_shown_only_when_it_bites() {
        assert!(parse_line(r#"{"type":"rate_limit_event","rate_limit_info":{"status":"allowed","rateLimitType":"five_hour"}}"#).is_empty());
        let ev = parse_line(r#"{"type":"rate_limit_event","rate_limit_info":{"status":"allowed_warning","rateLimitType":"five_hour"}}"#);
        assert_eq!(ev, vec![Event::Notice { text: "Usage limit: allowed warning (five hour)".into() }]);
    }

    #[test]
    fn events_serialize_with_a_kind_tag() {
        let v = serde_json::to_value(Event::ToolResult { id: "t".into(), content: "c".into(), is_error: false }).unwrap();
        assert_eq!(v, json!({"kind":"tool_result","id":"t","content":"c","is_error":false}));
        assert_eq!(serde_json::to_value(Event::FileChanged { path: "a/b.rs".into() }).unwrap(), json!({"kind":"file_changed","path":"a/b.rs"}));
    }
}
