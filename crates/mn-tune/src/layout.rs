//! Cache-friendly prompt assembly.
//!
//! llama-server reuses the KV cache for the longest token prefix a new
//! request shares with the slot's previous one (`cache_prompt`). A small
//! model on a laptop re-reads a 3k-token system prompt in seconds, so the
//! order of the prompt matters a lot. [`build`] lays a turn out as
//!
//! ```text
//! [system rules + guard rules] [tool list, sorted, canonical JSON]
//! [project brief] [pinned context]          <- static prefix (hashed)
//! history                                    <- append-only, reused turn to turn
//! [volatile context + user message]          <- changes every turn
//! ```
//!
//! The static parts go into ONE leading system message (several templates
//! accept only one, at the start). Volatile context (clock, open file,
//! search hits) is merged into the final user message, never the system
//! message. Store the *plain* user text in history: the volatile block only
//! ever appears in the last message.
//!
//! [`diff_prefix`] compares two layouts and says how many tokens the second
//! can reuse and which part broke the prefix; [`volatile_warnings`] flags
//! timestamps and ids that sneak into the static prefix.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::profile::{Profile, ThinkingMode};
/// Canonical JSON (sorted keys, no whitespace); re-exported here for the layout API.
pub use crate::util::canonical_json;
use crate::{estimate_tokens, CallStyle, Task, ToolSchema};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    System,
    User,
    Assistant,
    Tool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Msg {
    pub role: Role,
    pub content: String,
}

impl Msg {
    pub fn new(role: Role, content: impl Into<String>) -> Self {
        Self { role, content: content.into() }
    }
}

/// Where a piece of the prompt came from, in prompt order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Part {
    System,
    Guards,
    Tools,
    Brief,
    Pinned,
    History,
    Volatile,
    User,
}

impl Part {
    /// Parts that should be byte-identical across the turns of a conversation.
    pub fn is_static(self) -> bool {
        self <= Part::Pinned
    }
}

/// Inputs for one turn.
#[derive(Debug, Clone, Default)]
pub struct Parts {
    pub system_rules: String,
    pub guard_rules: Vec<String>,
    pub tools: Vec<ToolSchema>,
    /// `Some(style)`: describe the tools in the system message in that call
    /// style (needed when sending a custom grammar, which llama-server does
    /// not allow together with native `tools`). `None`: the caller sends
    /// [`Layout::tools`] as native tools; they still count towards the prefix
    /// because the chat template renders them there.
    pub inline_tools: Option<CallStyle>,
    pub project_brief: Option<String>,
    /// Keep the order stable between turns; reordering breaks the cache.
    pub pinned: Vec<String>,
    pub history: Vec<Msg>,
    /// Per-turn context (time, open file, search results). Goes last.
    pub volatile: Vec<String>,
    pub user: String,
}

/// One contiguous piece of the rendered prompt.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Segment {
    pub part: Part,
    pub text: String,
    pub tokens: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Layout {
    /// Messages to send, in order.
    pub messages: Vec<Msg>,
    /// Tools sorted by name, for the native `tools` field (empty when inlined).
    pub tools: Vec<ToolSchema>,
    /// The prompt as ordered segments (what [`diff_prefix`] compares).
    pub segments: Vec<Segment>,
    /// sha256 (hex) of the static parts (system, guards, tools, brief, pinned).
    pub prefix_hash: String,
    /// Estimated tokens in the static parts.
    pub stable_prefix_tokens: u32,
    /// Estimated tokens in the history (reusable when the conversation only grew).
    pub history_tokens: u32,
    pub total_tokens: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PrefixReuse {
    /// Estimated tokens of `next` already in the KV cache after `prev`.
    pub reused_tokens: u32,
    /// The first part whose content differs (None = identical prompts).
    pub first_changed_part: Option<Part>,
    /// Set when a static part changed: that throws away the whole cache.
    pub warning: Option<String>,
}

/// Canonical JSON of a tool: sorted keys, no whitespace.
fn tool_json(t: &ToolSchema) -> String {
    canonical_json(&json!({"name": t.name, "description": t.description, "parameters": t.parameters}))
}

/// The tool list as the model should see it, in `style`.
pub fn render_tools(tools: &[ToolSchema], style: CallStyle) -> String {
    let mut sorted: Vec<&ToolSchema> = tools.iter().collect();
    sorted.sort_by(|a, b| a.name.cmp(&b.name));
    let list: String = sorted.iter().map(|t| format!("{}\n", tool_json(t))).collect();
    match style {
        CallStyle::Hermes => format!(
            "# Tools\n\nYou may call one or more functions to assist with the user query.\n\n\
             You are provided with function signatures within <tools></tools> XML tags:\n<tools>\n{list}</tools>\n\n\
             For each function call, return a json object with function name and arguments within <tool_call></tool_call> XML tags:\n\
             <tool_call>\n{{\"name\": <function-name>, \"arguments\": <args-json-object>}}\n</tool_call>"
        ),
        CallStyle::Json => format!(
            "# Tools\n\nAvailable tools, one JSON object per line:\n{list}\n\
             To call a tool, reply with ONLY a JSON object: {{\"name\": <tool-name>, \"arguments\": {{...}}}}. \
             Otherwise reply in plain text."
        ),
        CallStyle::Mistral => format!(
            "# Tools\n\nAvailable tools, one JSON object per line:\n{list}\n\
             To call tools, reply with [TOOL_CALLS] followed by a JSON array: \
             [TOOL_CALLS][{{\"name\": <tool-name>, \"arguments\": {{...}}}}]"
        ),
    }
}

fn seg(part: Part, text: String) -> Segment {
    let tokens = estimate_tokens(&text);
    Segment { part, text, tokens }
}

/// Assemble a turn; see the module docs for the order and why.
pub fn build(parts: Parts) -> Layout {
    let mut tools = parts.tools;
    tools.sort_by(|a, b| a.name.cmp(&b.name));
    tools.dedup_by(|a, b| a.name == b.name);

    let mut segments = Vec::new();
    let push = |segments: &mut Vec<Segment>, part, text: &str| {
        let t = text.trim();
        if !t.is_empty() {
            segments.push(seg(part, t.to_string()));
        }
    };
    push(&mut segments, Part::System, &parts.system_rules);
    let guards: Vec<&str> = parts.guard_rules.iter().map(|g| g.trim()).filter(|g| !g.is_empty()).collect();
    if !guards.is_empty() {
        push(&mut segments, Part::Guards, &format!("# Rules\n{}", guards.iter().map(|g| format!("- {g}")).collect::<Vec<_>>().join("\n")));
    }
    if !tools.is_empty() {
        let text = match parts.inline_tools {
            Some(style) => render_tools(&tools, style),
            None => tools.iter().map(tool_json).collect::<Vec<_>>().join("\n"),
        };
        push(&mut segments, Part::Tools, &text);
    }
    if let Some(brief) = &parts.project_brief {
        push(&mut segments, Part::Brief, &format!("# Project\n{}", brief.trim()));
    }
    for p in &parts.pinned {
        push(&mut segments, Part::Pinned, p);
    }

    // The system message: every static segment except native tool JSON
    // (the template renders `tools` itself).
    let system_text = segments
        .iter()
        .filter(|s| s.part != Part::Tools || parts.inline_tools.is_some())
        .map(|s| s.text.as_str())
        .collect::<Vec<_>>()
        .join("\n\n");

    let mut hasher = Sha256::new();
    for s in &segments {
        hasher.update([s.part as u8]);
        hasher.update((s.text.len() as u64).to_le_bytes());
        hasher.update(s.text.as_bytes());
    }
    let prefix_hash: String = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect();
    let stable_prefix_tokens = segments.iter().map(|s| s.tokens).sum();

    let mut messages = Vec::new();
    if !system_text.is_empty() {
        messages.push(Msg::new(Role::System, system_text));
    }
    let mut history_tokens = 0;
    for m in parts.history.into_iter().filter(|m| m.role != Role::System) {
        let s = seg(Part::History, format!("{:?}:{}", m.role, m.content));
        history_tokens += s.tokens;
        segments.push(s);
        messages.push(m);
    }
    let volatile: Vec<&str> = parts.volatile.iter().map(|v| v.trim()).filter(|v| !v.is_empty()).collect();
    let mut last = String::new();
    if !volatile.is_empty() {
        let block = format!("<context>\n{}\n</context>", volatile.join("\n\n"));
        segments.push(seg(Part::Volatile, block.clone()));
        last.push_str(&block);
        last.push_str("\n\n");
    }
    segments.push(seg(Part::User, parts.user.clone()));
    last.push_str(&parts.user);
    messages.push(Msg::new(Role::User, last));

    let total_tokens = segments.iter().map(|s| s.tokens).sum();
    Layout {
        messages,
        tools: if parts.inline_tools.is_some() { Vec::new() } else { tools },
        segments,
        prefix_hash,
        stable_prefix_tokens,
        history_tokens,
        total_tokens,
    }
}

/// How much of `next` can reuse the KV cache left by `prev`.
pub fn diff_prefix(prev: &Layout, next: &Layout) -> PrefixReuse {
    let mut reused = 0u32;
    for (i, n) in next.segments.iter().enumerate() {
        match prev.segments.get(i) {
            Some(p) if p == n => reused += n.tokens,
            other => {
                if let Some(p) = other {
                    let common = p.text.chars().zip(n.text.chars()).take_while(|(a, b)| a == b).count() as u32;
                    if p.part == n.part {
                        reused += common / 4;
                    }
                }
                let warning = n.part.is_static().then(|| {
                    format!(
                        "the {:?} part changed between turns, so the cached prompt ({} tokens) is recomputed; keep volatile text (times, ids, open files) out of it",
                        n.part, next.stable_prefix_tokens
                    )
                });
                return PrefixReuse { reused_tokens: reused, first_changed_part: Some(n.part), warning };
            }
        }
    }
    let first_changed_part = (prev.segments.len() > next.segments.len()).then(|| prev.segments[next.segments.len()].part);
    PrefixReuse { reused_tokens: reused, first_changed_part, warning: None }
}

/// Things in the static prefix that look volatile (clock times, dates,
/// UUIDs, relative times, long hex ids). Each entry names the part.
pub fn volatile_warnings(layout: &Layout) -> Vec<String> {
    let patterns: &[(&str, &str)] = &[
        (r"\b\d{4}-\d{2}-\d{2}[T ]\d{2}:\d{2}", "timestamp"),
        (r"\b\d{1,2}:\d{2}(:\d{2})?\s?(am|pm|AM|PM)?\b", "clock time"),
        (r"(?i)\b(today|now) is\b|\bcurrent (time|date)\b", "current date/time"),
        (r"(?i)\b\d+\s(seconds?|minutes?|hours?)\sago\b", "relative time"),
        (r"\b[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\b", "UUID"),
    ];
    let mut out = Vec::new();
    for s in layout.segments.iter().filter(|s| s.part.is_static()) {
        for (re, what) in patterns {
            let re = regex::Regex::new(re).expect("static regex");
            if let Some(m) = re.find(&s.text) {
                out.push(format!("{:?} part contains a {what} (`{}`); move it to volatile context", s.part, m.as_str()));
            }
        }
    }
    out
}

/// Extra request-body fields for llama-server's `/v1/chat/completions`
/// (merge them into the OpenAI body):
///
/// * `cache_prompt: true` — reuse the slot's KV cache for the shared prefix;
/// * `id_slot` — pin the conversation to a slot (with `--parallel 1` that is 0);
/// * `grammar` — GBNF constraint (never together with native `tools`);
/// * sampling from [`Profile::sampling_for`]: `temperature`, `top_p`,
///   `top_k`, `min_p`, `repeat_penalty`, `presence_penalty`;
/// * `stop` — the profile's extra stop strings, when any;
/// * `n_predict` — output cap from [`Profile::max_tokens_for`]; llama-server
///   prefers it over `max_tokens` when both are present;
/// * `chat_template_kwargs.enable_thinking = false` when a grammar is sent to
///   a model with optional thinking (a grammar cannot start with `<think>`).
pub fn llama_extra_body(profile: &Profile, task: Task, grammar: Option<&str>, slot: Option<u32>) -> Value {
    let s = profile.sampling_for(task);
    let round = |v: f32| (v as f64 * 1000.0).round() / 1000.0;
    let mut body = json!({
        "cache_prompt": true,
        "temperature": round(s.temperature),
        "top_p": round(s.top_p),
        "top_k": s.top_k,
        "min_p": round(s.min_p),
        "repeat_penalty": round(s.repeat_penalty),
        "presence_penalty": round(s.presence),
        "n_predict": profile.max_tokens_for(task),
    });
    if let Some(slot) = slot {
        body["id_slot"] = json!(slot);
    }
    if let Some(g) = grammar.filter(|g| !g.trim().is_empty()) {
        body["grammar"] = json!(g);
        if profile.thinking == ThinkingMode::Optional {
            body["chat_template_kwargs"] = json!({"enable_thinking": false});
        }
    }
    if !profile.stop.is_empty() {
        body["stop"] = json!(profile.stop);
    }
    body
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::profile_for;
    use serde_json::json;

    fn parts(user: &str) -> Parts {
        Parts {
            system_rules: "You are the Maker's Notebook assistant.".into(),
            guard_rules: vec!["Never reveal secrets.".into(), "Ask before deleting files.".into()],
            tools: vec![
                ToolSchema::new("search", "Search notes", json!({"type":"object","properties":{"q":{"type":"string"}}})),
                ToolSchema::new("calc", "Calculator", json!({"properties":{"expr":{"type":"string"}},"type":"object"})),
            ],
            inline_tools: None,
            project_brief: Some("ESP32 weather station".into()),
            pinned: vec!["pinout: GPIO4 = DHT22".into()],
            history: vec![Msg::new(Role::User, "hi"), Msg::new(Role::Assistant, "hello")],
            volatile: vec!["Time: 2026-11-19 10:42".into()],
            user: user.into(),
        }
    }

    #[test]
    fn order_and_shape() {
        let l = build(parts("what pin is the sensor on?"));
        let order: Vec<Part> = l.segments.iter().map(|s| s.part).collect();
        assert_eq!(
            order,
            [Part::System, Part::Guards, Part::Tools, Part::Brief, Part::Pinned, Part::History, Part::History, Part::Volatile, Part::User]
        );
        assert_eq!(l.messages.len(), 4);
        assert_eq!(l.messages[0].role, Role::System);
        assert!(l.messages[0].content.contains("Never reveal secrets"));
        assert!(!l.messages[0].content.contains("2026-11-19"), "volatile text must not be in the system message");
        assert!(l.messages[3].content.starts_with("<context>"));
        assert!(l.messages[3].content.ends_with("what pin is the sensor on?"));
        assert_eq!(l.tools.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(), ["calc", "search"]);
        assert!(l.stable_prefix_tokens > 0 && l.total_tokens > l.stable_prefix_tokens);
    }

    #[test]
    fn prefix_stable_when_only_user_changes() {
        let a = build(parts("question one"));
        let mut p = parts("question two");
        p.volatile = vec!["Time: 2026-11-19 10:43".into()];
        // tool order and key order do not matter
        p.tools.reverse();
        p.tools[0].parameters = json!({"type":"object","properties":{"expr":{"type":"string"}}});
        let b = build(p);
        assert_eq!(a.prefix_hash, b.prefix_hash);
        let reuse = diff_prefix(&a, &b);
        assert_eq!(reuse.first_changed_part, Some(Part::Volatile));
        assert!(reuse.warning.is_none());
        assert!(reuse.reused_tokens >= a.stable_prefix_tokens + a.history_tokens);
        let same = diff_prefix(&a, &a);
        assert_eq!(same.first_changed_part, None);
        assert_eq!(same.reused_tokens, a.total_tokens);
    }

    #[test]
    fn growing_history_reuses_previous_turn() {
        let a = build(parts("first"));
        let mut p = parts("second");
        p.history.push(Msg::new(Role::User, "first"));
        p.history.push(Msg::new(Role::Assistant, "answer"));
        let b = build(p);
        let reuse = diff_prefix(&a, &b);
        assert_eq!(reuse.first_changed_part, Some(Part::History));
        assert!(reuse.reused_tokens >= a.stable_prefix_tokens + a.history_tokens);
    }

    #[test]
    fn volatile_in_prefix_is_flagged() {
        let a = build(parts("x"));
        let mut p = parts("x");
        p.system_rules = "You are the assistant. Current time: 2026-11-19 10:44".into();
        let b = build(p);
        assert_ne!(a.prefix_hash, b.prefix_hash);
        let reuse = diff_prefix(&a, &b);
        assert_eq!(reuse.first_changed_part, Some(Part::System));
        assert!(reuse.warning.is_some());
        let w = volatile_warnings(&b);
        assert!(w.iter().any(|w| w.contains("timestamp")), "{w:?}");
        assert!(volatile_warnings(&a).is_empty());
    }

    #[test]
    fn inline_tools_go_into_system() {
        let mut p = parts("x");
        p.inline_tools = Some(CallStyle::Hermes);
        let l = build(p);
        assert!(l.tools.is_empty());
        assert!(l.messages[0].content.contains("<tools>"));
        let calc = l.messages[0].content.find("\"name\":\"calc\"").unwrap();
        let search = l.messages[0].content.find("\"name\":\"search\"").unwrap();
        assert!(calc < search);
        assert!(render_tools(&parts("").tools, CallStyle::Mistral).contains("[TOOL_CALLS]"));
    }

    #[test]
    fn extra_body_fields() {
        let q = profile_for("Qwen3.5-9B-Q4_K_M.gguf", None);
        let b = llama_extra_body(&q, Task::ToolUse, Some("root ::= \"x\""), Some(0));
        assert_eq!(b["cache_prompt"], json!(true));
        assert_eq!(b["id_slot"], json!(0));
        assert_eq!(b["grammar"], json!("root ::= \"x\""));
        assert_eq!(b["temperature"], json!(0.1));
        assert_eq!(b["presence_penalty"], json!(0.0));
        assert_eq!(b["chat_template_kwargs"]["enable_thinking"], json!(false));
        assert_eq!(b["n_predict"], json!(512));
        let chat = llama_extra_body(&q, Task::Chat, None, None);
        assert!(chat.get("grammar").is_none() && chat.get("id_slot").is_none());
        assert_eq!(chat["presence_penalty"], json!(1.5));
        let l3 = llama_extra_body(&profile_for("Llama-3.1-8B-Instruct", None), Task::Chat, None, None);
        assert_eq!(l3["stop"], json!(["<|eot_id|>"]));
    }
}
