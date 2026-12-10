//! Models in the app's own pool (local engine, cluster nodes, API providers).
//! The chat service runs them; this backend supplies metadata and maps the
//! service's `ChatEvent` (serialised, `{"type": …}`) into [`AgentEvent`]s so
//! a built-in turn and an external agent run look the same in the UI.

use crate::backend::*;
use crate::detect::{Detection, Probe, QuotaState};
use crate::event::{clip, one_line, AgentEvent, ErrorKind, RunState, StreamParser, MAX_TEXT};
use mn_workflow::delegate::AgentClass;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;

/// What the lead knows about a pool model (`ai/service.rs` `ModelView`,
/// plus whether its provider is a cluster node).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelInfo {
    /// Pool model ref (`engine/qwen3.5-9b`, `anthropic/claude-sonnet-5-5`).
    pub id: String,
    pub provider: String,
    /// `tiny`, `small`, `large`, `cloud`.
    #[serde(default)]
    pub tier: String,
    pub class: AgentClass,
    #[serde(default = "yes")]
    pub usable: bool,
    #[serde(default)]
    pub autocomplete: bool,
    #[serde(default)]
    pub vision: bool,
    #[serde(default)]
    pub embeddings: bool,
    #[serde(default)]
    pub context_tokens: Option<u32>,
    /// Billed per token (API key) rather than local or subscription.
    #[serde(default)]
    pub metered: bool,
}

fn yes() -> bool {
    true
}

impl ModelInfo {
    pub fn agent(&self) -> AgentRef {
        AgentRef::builtin(self.id.clone())
    }
    pub fn vendor(&self) -> Vendor {
        Vendor::of_model(&self.id)
    }
}

pub struct Builtin {
    pub model: ModelInfo,
}

impl AgentBackend for Builtin {
    fn kind(&self) -> AgentKind {
        AgentKind::Builtin
    }

    fn info(&self) -> BackendInfo {
        let m = &self.model;
        BackendInfo {
            kind: AgentKind::Builtin,
            label: m.id.rsplit('/').next().unwrap_or(&m.id).to_string(),
            program: String::new(),
            vendor: m.vendor(),
            class: m.class,
            caps: Capabilities {
                // Through the app's own tools (edit_file etc.), behind the gateway.
                can_edit_files: true,
                can_run_shell: false,
                mcp: McpSupport::Native,
                cost: match (m.class, m.metered) {
                    (AgentClass::Cloud, true) => CostModel::Api,
                    (AgentClass::Cloud, false) => CostModel::Subscription,
                    _ => CostModel::Local,
                },
                sandboxes: vec!["app tool gateway".into()],
                approval_modes: vec!["ask (app prompt)".into()],
                context_tokens: m.context_tokens,
                routes_approvals: true,
                vision: m.vision,
                resumable: true,
            },
            models: vec![m.id.clone()],
            notes: vec![format!("{} via {}", m.class.as_str(), m.provider)],
        }
    }

    fn detect(&self, _probe: &dyn Probe) -> Detection {
        Detection {
            installed: true,
            path: None,
            version: Some("built-in".into()),
            logged_in: Some(true),
            auth_method: Some(self.model.provider.clone()),
            quota: if self.model.usable { QuotaState::Ok } else { QuotaState::Unknown },
            models: vec![self.model.id.clone()],
            problem: (!self.model.usable).then(|| format!("{} is not usable right now (provider offline or no credential)", self.model.id)),
        }
    }

    fn launch(&self, _req: &RunRequest) -> Result<Launch, String> {
        Ok(Launch::InProcess { model_ref: self.model.id.clone() })
    }

    fn parser(&self, _root: &Path) -> Box<dyn StreamParser> {
        Box::new(ChatEventParser::default())
    }
}

/// Maps serialised `ChatEvent`s of the chat service, one JSON object per call.
#[derive(Default)]
pub struct ChatEventParser {
    st: RunState,
    tool_n: u32,
}

impl ChatEventParser {
    pub fn event(&mut self, v: &Value) -> Vec<AgentEvent> {
        let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        match s("type").as_str() {
            "started" => vec![AgentEvent::Started { model: s("model"), session_id: None, tools: 0 }],
            "text" => {
                let d = s("delta");
                self.st.add_text(&d);
                vec![AgentEvent::Text { delta: d }]
            }
            "tool" => {
                let status = s("status");
                let id = format!("tool-{}", self.tool_n);
                match status.as_str() {
                    "start" | "started" | "running" | "calling" => vec![AgentEvent::ToolUse { id, name: s("name"), summary: one_line(&s("detail"), 300) }],
                    _ => {
                        self.tool_n += 1;
                        let ok = !matches!(status.as_str(), "error" | "failed" | "denied");
                        vec![AgentEvent::ToolResult { id, ok, summary: one_line(&s("detail"), 300) }]
                    }
                }
            }
            "failover" => vec![AgentEvent::Notice { text: format!("Switched from {} to {}: {}", s("from"), s("to"), s("reason")) }],
            "done" => {
                let a = v.get("attribution").cloned().unwrap_or(Value::Null);
                let n = |k: &str| a.get(k).and_then(Value::as_u64).unwrap_or(0);
                self.st.done = true;
                vec![
                    AgentEvent::Usage { input_tokens: n("input_tokens"), output_tokens: n("output_tokens"), cost_usd: None },
                    AgentEvent::Done { ok: true, summary: clip(self.st.text.trim(), MAX_TEXT), session_id: None, turns: 1, duration_ms: n("total_ms") },
                ]
            }
            "cancelled" => {
                self.st.done = true;
                vec![AgentEvent::Done { ok: false, summary: "Stopped.".into(), session_id: None, turns: 0, duration_ms: 0 }]
            }
            "error" => {
                let m = s("message");
                let f = crate::quota::classify(&m);
                self.st.error = Some((f.map_or(ErrorKind::Other, |f| f.kind), m.clone()));
                vec![AgentEvent::Error { error: f.map_or(ErrorKind::Other, |f| f.kind), message: one_line(&m, 600), retry_after_ms: f.and_then(|f| f.retry_after_ms) }]
            }
            _ => Vec::new(),
        }
    }
}

impl StreamParser for ChatEventParser {
    fn line(&mut self, line: &str) -> Vec<AgentEvent> {
        match serde_json::from_str::<Value>(line) {
            Ok(v) if v.is_object() => self.event(&v),
            _ => Vec::new(),
        }
    }
    fn finish(&mut self, exit_ok: bool, stderr_tail: &str) -> Vec<AgentEvent> {
        self.st.finish(exit_ok, stderr_tail)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(class: AgentClass) -> ModelInfo {
        ModelInfo { id: "engine/qwen3.5-9b".into(), provider: "engine".into(), tier: "small".into(), class, usable: true, autocomplete: false, vision: false, embeddings: false, context_tokens: Some(32_768), metered: false }
    }

    #[test]
    fn builtin_runs_in_process() {
        let b = Builtin { model: model(AgentClass::Local) };
        assert_eq!(b.launch(&RunRequest::new("x", "/p", RunMode::Edit)).unwrap(), Launch::InProcess { model_ref: "engine/qwen3.5-9b".into() });
        let i = b.info();
        assert_eq!((i.class, i.caps.cost, i.vendor), (AgentClass::Local, CostModel::Local, Vendor::OpenWeights));
        assert!(b.detect(&crate::detect::SystemProbe::default()).usable());
    }

    #[test]
    fn chat_events_map() {
        let mut p = ChatEventParser::default();
        let lines = [
            r#"{"type":"accepted","message_id":"m","dest_class":"local","context":[],"notices":[]}"#,
            r#"{"type":"started","provider":"engine","credential":"c","model":"qwen3.5-9b","class":"local"}"#,
            r#"{"type":"text","delta":"Hel"}"#,
            r#"{"type":"tool","name":"read_file","status":"start","detail":"notes/a.md"}"#,
            r#"{"type":"tool","name":"read_file","status":"ok","detail":"12 lines"}"#,
            r#"{"type":"text","delta":"lo"}"#,
            r#"{"type":"done","attribution":{"provider":"engine","credential":"c","model":"qwen3.5-9b","class":"local","ttft_ms":10,"tokens_per_sec":40.0,"input_tokens":100,"output_tokens":5,"total_ms":900}}"#,
        ];
        let ev: Vec<_> = lines.iter().flat_map(|l| p.line(l)).collect();
        assert!(matches!(&ev[0], AgentEvent::Started { model, .. } if model == "qwen3.5-9b"));
        assert!(matches!(&ev[2], AgentEvent::ToolUse { id, .. } if id == "tool-0"));
        assert!(matches!(&ev[3], AgentEvent::ToolResult { id, ok: true, .. } if id == "tool-0"));
        assert!(matches!(ev.last().unwrap(), AgentEvent::Done { ok: true, summary, duration_ms: 900, .. } if summary == "Hello"));
        assert!(p.finish(true, "").is_empty());
    }
}
