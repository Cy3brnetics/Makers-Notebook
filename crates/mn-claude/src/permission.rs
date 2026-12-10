//! The gateway tool Claude Code calls instead of prompting in a terminal
//! (`--permission-prompt-tool mcp__makers-notebook__approve_agent_action`).
//!
//! Claude Code sends `{tool_name, input, tool_use_id}` for every action its
//! own rules do not already allow, and expects one text block holding
//! `{"behavior":"allow","updatedInput":…}` or `{"behavior":"deny","message":…}`.
//! The tool runs nothing itself; it only asks the human. Every request is
//! asked: unlike gateway tools, an answer is not remembered, because
//! "Bash" once approved would otherwise mean any command.

use crate::args::PROMPT_TOOL;
use mn_mcp::{ApprovalRequest, Approver, Safety, ToolSpec};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};

/// Shown as the requester in the approval prompt and the audit log.
pub const ORIGIN: &str = "claude-code";
pub const DENY_MESSAGE: &str = "The user declined this action in Maker's Notebook. Do not retry it; continue without it or say what you need.";

/// One request that reached the approval prompt, and what the human said.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answer {
    pub ts_ms: u64,
    pub tool: String,
    /// The command, file or URL, shortened.
    pub summary: String,
    pub allowed: bool,
}

/// Answers kept for the audit record of the run in progress.
const MAX_ANSWERS: usize = 200;
/// One run at a time (`ClaudeState`), so one list is enough. The gateway
/// tool has no idea which run called it; the runner empties the list when
/// a run starts and takes it when the run ends.
static ANSWERS: Mutex<Vec<Answer>> = Mutex::new(Vec::new());

fn record(tool: &str, summary: &str, allowed: bool) {
    let ts_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
    let mut log = ANSWERS.lock().unwrap_or_else(|e| e.into_inner());
    if log.len() < MAX_ANSWERS {
        log.push(Answer { ts_ms, tool: tool.to_string(), summary: crate::events::clip(summary, 300), allowed });
    }
}

/// The answers given since the last call, oldest first.
pub fn take_answers() -> Vec<Answer> {
    std::mem::take(&mut *ANSWERS.lock().unwrap_or_else(|e| e.into_inner()))
}

/// What the human reads: the command for Bash, the file for edits, the URL
/// for fetches, otherwise the arguments as compact JSON.
pub fn summarize(tool: &str, input: &Value) -> String {
    let str_of = |k: &str| input.get(k).and_then(Value::as_str);
    let text = match tool {
        "Bash" | "PowerShell" => str_of("command").map(str::to_string),
        "Edit" | "Write" | "MultiEdit" | "Read" => str_of("file_path").map(str::to_string),
        "NotebookEdit" => str_of("notebook_path").map(str::to_string),
        "WebFetch" => str_of("url").map(str::to_string),
        "WebSearch" => str_of("query").map(str::to_string),
        _ => None,
    }
    .unwrap_or_else(|| input.to_string());
    crate::events::clip(&text, 1_500)
}

/// The text Claude Code parses.
pub fn decision(allow: bool, input: &Value) -> String {
    if allow {
        json!({"behavior": "allow", "updatedInput": input}).to_string()
    } else {
        json!({"behavior": "deny", "message": DENY_MESSAGE}).to_string()
    }
}

/// The tool to register on the gateway. It is read-only as far as the
/// gateway is concerned (it changes nothing), so the gateway does not put
/// its own remembered approval in front of it; the handler asks `approver`.
pub fn tool(approver: Arc<dyn Approver>) -> ToolSpec {
    ToolSpec::new(
        PROMPT_TOOL,
        "Ask the person at the Maker's Notebook window whether Claude Code may run one action. Called by Claude Code itself, not by the model.",
        json!({
            "type": "object",
            "properties": {
                "tool_name": {"type": "string", "description": "Tool that wants to run, e.g. Bash"},
                "input": {"type": "object", "description": "That tool's arguments"},
                "tool_use_id": {"type": "string"}
            },
            "required": ["tool_name", "input"]
        }),
        Safety::ReadOnly,
        move |args| {
            let name = args.get("tool_name").and_then(Value::as_str).unwrap_or("unknown").to_string();
            let input = args.get("input").cloned().unwrap_or_else(|| json!({}));
            let summary = summarize(&name, &input);
            let req = ApprovalRequest {
                summary: summary.clone(),
                tool: name.clone(),
                device: None,
                safety: Safety::StateChanging,
                origin: ORIGIN.to_string(),
                args: input.clone(),
                reason: None,
            };
            let allowed = approver.request(&req);
            record(&name, &summary, allowed);
            Ok(Value::String(decision(allowed, &input)))
        },
    )
    // Infrastructure, not a model tool: exempt from the user's tool controls.
    .group(mn_mcp::controls::INTERNAL_GROUP)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mn_mcp::{server, Gateway, Session};
    use std::sync::Mutex;

    struct Scripted {
        answer: bool,
        seen: Mutex<Vec<ApprovalRequest>>,
    }
    impl Approver for Scripted {
        fn request(&self, req: &ApprovalRequest) -> bool {
            self.seen.lock().unwrap().push(req.clone());
            self.answer
        }
    }

    /// One `tools/call` through the real MCP server code path.
    fn call(answer: bool, args: Value) -> (Value, Vec<ApprovalRequest>) {
        let ap = Arc::new(Scripted { answer, seen: Mutex::default() });
        let gw = Gateway::new(Arc::new(mn_mcp::DenyAll));
        gw.register(tool(ap.clone()));
        let msg = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":PROMPT_TOOL,"arguments":args}});
        let reply = server::handle(&gw, &Session::attended("test"), &msg).unwrap();
        let seen = ap.seen.lock().unwrap().clone();
        (reply, seen)
    }

    fn body(reply: &Value) -> Value {
        assert_eq!(reply["result"]["isError"], false, "{reply}");
        serde_json::from_str(reply["result"]["content"][0]["text"].as_str().unwrap()).unwrap()
    }

    #[test]
    fn approve_returns_allow_with_the_same_input() {
        let input = json!({"command": "npm install left-pad", "description": "Install"});
        let (reply, seen) = call(true, json!({"tool_name": "Bash", "input": input, "tool_use_id": "toolu_1"}));
        assert_eq!(body(&reply), json!({"behavior": "allow", "updatedInput": input}));
        assert_eq!(seen.len(), 1);
        assert_eq!((seen[0].tool.as_str(), seen[0].origin.as_str(), seen[0].summary.as_str()), ("Bash", ORIGIN, "npm install left-pad"));
        assert_eq!(seen[0].safety, Safety::StateChanging);
        assert_eq!(seen[0].args, input);
    }

    #[test]
    fn decline_returns_deny_with_a_message() {
        let (reply, _) = call(false, json!({"tool_name": "Write", "input": {"file_path": "/etc/hosts", "content": "x"}}));
        let b = body(&reply);
        assert_eq!(b["behavior"], "deny");
        assert!(b["message"].as_str().unwrap().contains("declined"));
        assert!(b.get("updatedInput").is_none());
    }

    #[test]
    fn every_request_is_asked_again() {
        let ap = Arc::new(Scripted { answer: true, seen: Mutex::default() });
        let gw = Gateway::new(Arc::new(mn_mcp::DenyAll));
        gw.register(tool(ap.clone()));
        for cmd in ["ls", "rm -rf build"] {
            gw.call(&Session::attended("t"), PROMPT_TOOL, json!({"tool_name": "Bash", "input": {"command": cmd}})).unwrap();
        }
        assert_eq!(ap.seen.lock().unwrap().iter().map(|r| r.summary.clone()).collect::<Vec<_>>(), ["ls", "rm -rf build"]);
    }

    #[test]
    fn answers_are_kept_for_the_audit_record() {
        call(true, json!({"tool_name": "Bash", "input": {"command": "echo audit-marker-yes"}}));
        call(false, json!({"tool_name": "WebFetch", "input": {"url": "https://audit-marker.example"}}));
        // Other tests ask too; only these two carry the marker.
        let got = take_answers();
        let mine: Vec<_> = got.iter().filter(|a| a.summary.contains("audit-marker")).map(|a| (a.tool.as_str(), a.summary.as_str(), a.allowed)).collect();
        assert_eq!(mine, [("Bash", "echo audit-marker-yes", true), ("WebFetch", "https://audit-marker.example", false)]);
        assert!(got.iter().all(|a| a.ts_ms > 0));
        assert!(!take_answers().iter().any(|a| a.summary.contains("audit-marker")), "taken once");
    }

    #[test]
    fn malformed_requests_are_rejected_before_anyone_is_asked() {
        let (reply, seen) = call(true, json!({"tool_name": "Bash"}));
        assert_eq!(reply["result"]["isError"], true);
        assert!(seen.is_empty());
    }

    #[test]
    fn summaries_show_what_matters() {
        assert_eq!(summarize("Edit", &json!({"file_path": "src/a.ts", "old_string": "x", "new_string": "y"})), "src/a.ts");
        assert_eq!(summarize("WebFetch", &json!({"url": "https://docs.rs", "prompt": "p"})), "https://docs.rs");
        assert_eq!(summarize("mcp__x__y", &json!({"a": 1})), r#"{"a":1}"#);
        assert_eq!(summarize("Bash", &json!({})), "{}");
    }
}
