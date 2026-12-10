//! `@mentions` in a chat message: `@claude refactor this`, `@gemini review`,
//! `@local summarise`, `@reviewer`, `@planner`, `@claude:opus …`.
//!
//! A mention starts at `@` at the start of the text or after whitespace or
//! an opening bracket (so `a@b.com` is not one), and is never inside inline
//! code or a fenced block. Unknown names are not mentions.

use crate::backend::{AgentKind, AgentRef};
use crate::roles::{Role, CATALOG};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum MentionTarget {
    Agent(AgentRef),
    Role(Role),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mention {
    pub target: MentionTarget,
    /// Byte range of `@name` in the text.
    pub start: usize,
    pub end: usize,
    pub raw: String,
}

/// One entry of the `@` menu.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MentionName {
    pub name: &'static str,
    pub target: MentionTarget,
    pub label: &'static str,
}

/// Agent names (roles come from the catalog).
const AGENT_NAMES: [(&str, AgentKind, Option<&str>, &str); 12] = [
    ("claude", AgentKind::ClaudeCode, None, "Claude Code"),
    ("claude-code", AgentKind::ClaudeCode, None, "Claude Code"),
    ("cc", AgentKind::ClaudeCode, None, "Claude Code"),
    ("gemini", AgentKind::Antigravity, None, "Antigravity (Gemini)"),
    ("antigravity", AgentKind::Antigravity, None, "Antigravity"),
    ("agy", AgentKind::Antigravity, None, "Antigravity"),
    ("codex", AgentKind::Codex, None, "Codex"),
    ("openai", AgentKind::Codex, None, "Codex"),
    ("local", AgentKind::Builtin, Some("@local"), "Best local model"),
    ("small", AgentKind::Builtin, Some("@local-small"), "Fastest local model"),
    ("cluster", AgentKind::Builtin, Some("@cluster"), "Your cluster"),
    ("cloud", AgentKind::Builtin, Some("@cloud"), "Best cloud model"),
];

pub fn vocabulary() -> Vec<MentionName> {
    let mut v: Vec<MentionName> = AGENT_NAMES.iter().map(|(n, k, m, l)| MentionName { name: n, target: MentionTarget::Agent(AgentRef { kind: *k, model: m.map(str::to_string), instance: None }), label: l }).collect();
    v.extend(CATALOG.iter().map(|s| MentionName { name: s.key, target: MentionTarget::Role(s.role), label: s.label }));
    v
}

/// Resolve one name (without `@`). `claude:opus` names a model too.
pub fn lookup(name: &str) -> Option<MentionTarget> {
    let lower = name.to_ascii_lowercase();
    let (head, model) = match lower.split_once(':') {
        Some((h, m)) if !m.is_empty() => (h.to_string(), Some(&name[h.len() + 1..])),
        _ => (lower.clone(), None),
    };
    if let Some((_, k, m, _)) = AGENT_NAMES.iter().find(|(n, ..)| *n == head) {
        return match (k, model) {
            (AgentKind::Builtin, None) => Some(MentionTarget::Agent(AgentRef { kind: *k, model: m.map(str::to_string), instance: None })),
            (AgentKind::Builtin, Some(_)) => None,
            (_, Some(model)) if crate::backend::valid_model(model) => Some(MentionTarget::Agent(AgentRef::external(*k, Some(model)))),
            (_, Some(_)) => None,
            (_, None) => Some(MentionTarget::Agent(AgentRef::external(*k, None))),
        };
    }
    if model.is_none() {
        if let Ok(r) = head.parse::<Role>() {
            return Some(MentionTarget::Role(r));
        }
    }
    None
}

fn name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':' | '/' | '[' | ']')
}

/// Byte ranges inside `inline code` or ``` fences.
fn code_ranges(text: &str) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let b = text.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'`' {
            let mut n = 0;
            while i + n < b.len() && b[i + n] == b'`' {
                n += 1;
            }
            let fence = &text[i..i + n];
            let after = i + n;
            match text[after..].find(fence) {
                Some(j) => {
                    out.push((i, after + j + n));
                    i = after + j + n;
                }
                None => {
                    // Unclosed: a fence runs to the end, a single backtick is literal.
                    if n >= 3 {
                        out.push((i, b.len()));
                        break;
                    }
                    i = after;
                }
            }
        } else {
            i += 1;
        }
    }
    out
}

pub fn parse_mentions(text: &str) -> Vec<Mention> {
    let code = code_ranges(text);
    let in_code = |p: usize| code.iter().any(|(a, b)| p >= *a && p < *b);
    let mut out = Vec::new();
    let mut prev: Option<char> = None;
    let mut iter = text.char_indices().peekable();
    while let Some((i, c)) = iter.next() {
        let boundary = prev.is_none_or(|p| p.is_whitespace() || matches!(p, '(' | '[' | '{' | '"' | '\'' | ','));
        prev = Some(c);
        if c != '@' || !boundary || in_code(i) {
            continue;
        }
        let start = i;
        let rest = &text[i + 1..];
        let len: usize = rest.chars().take_while(|c| name_char(*c)).map(char::len_utf8).sum();
        let mut name = &rest[..len];
        // Trailing punctuation belongs to the sentence.
        name = name.trim_end_matches(['.', ':', '/', ']', '-', '_']);
        if name.is_empty() {
            continue;
        }
        if let Some(target) = lookup(name) {
            let end = start + 1 + name.len();
            out.push(Mention { target, start, end, raw: text[start..end].to_string() });
            // Skip the consumed name.
            while iter.peek().is_some_and(|(j, _)| *j < end) {
                prev = iter.next().map(|(_, c)| c);
            }
        }
    }
    out
}

/// How a turn is routed by its mentions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Routing {
    /// Distinct targets in order of appearance. Empty: the thread's agent.
    pub targets: Vec<MentionTarget>,
    /// The message with mentions at its very start removed (`@claude fix
    /// it` → `fix it`); mentions inside the sentence stay as written.
    pub prompt: String,
}

pub fn route_turn(text: &str) -> Routing {
    let ms = parse_mentions(text);
    let mut targets: Vec<MentionTarget> = Vec::new();
    for m in &ms {
        if !targets.contains(&m.target) {
            targets.push(m.target.clone());
        }
    }
    let mut cut = 0;
    for m in &ms {
        if text[cut..m.start].trim().is_empty() || text[cut..m.start].trim() == "," {
            cut = m.end;
        } else {
            break;
        }
    }
    let prompt = text[cut..].trim_start_matches([',', ':', ' ', '\t', '\n']).to_string();
    Routing { targets, prompt: if prompt.trim().is_empty() { text.trim().to_string() } else { prompt } }
}

/// Completions for the `@` menu given what follows the `@` so far.
pub fn complete(prefix: &str) -> Vec<MentionName> {
    let p = prefix.to_ascii_lowercase();
    let mut v: Vec<MentionName> = vocabulary().into_iter().filter(|n| n.name.starts_with(&p)).collect();
    v.sort_by_key(|n| (n.name.len(), n.name));
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent(s: &str) -> MentionTarget {
        MentionTarget::Agent(s.parse().unwrap())
    }

    #[test]
    fn agents_roles_and_models() {
        let ms = parse_mentions("@claude refactor this, then @reviewer check it and @gemini:gemini-4-neon-high summarise. Ask @local.");
        let t: Vec<_> = ms.iter().map(|m| m.target.clone()).collect();
        assert_eq!(t, [agent("claude-code"), MentionTarget::Role(Role::Reviewer), agent("antigravity:gemini-4-neon-high"), agent("model:@local")]);
        assert_eq!(&"@claude refactor"[ms[0].start..ms[0].end], "@claude");
        assert_eq!(ms[3].raw, "@local", "trailing full stop is not part of the name");
        assert_eq!(parse_mentions("@Planner draft it")[0].target, MentionTarget::Role(Role::Planner));
        assert_eq!(parse_mentions("@review")[0].target, MentionTarget::Role(Role::Reviewer));
    }

    #[test]
    fn not_mentions() {
        for t in ["mail me at gabe@example.com", "`@claude` is the name", "```\n@claude do x\n```", "@nobody here", "@ claude", "@local:qwen", "@claude:--yolo", "x@claude"] {
            assert!(parse_mentions(t).is_empty(), "{t}");
        }
        // After the fence closes, mentions count again.
        assert_eq!(parse_mentions("```\n@claude\n``` then @codex").len(), 1);
        // Unclosed single backtick is literal text.
        assert_eq!(parse_mentions("it's a ` tick @codex").len(), 1);
        assert_eq!(parse_mentions("(@codex) and \"@claude\"").len(), 2);
    }

    #[test]
    fn unicode_does_not_break_offsets() {
        let text = "héllo — @gemini résumé ça";
        let m = &parse_mentions(text)[0];
        assert_eq!(&text[m.start..m.end], "@gemini");
    }

    #[test]
    fn routing_strips_leading_mentions_only() {
        let r = route_turn("@claude, @gemini: review src/a.rs and tell @local");
        assert_eq!(r.targets, [agent("claude-code"), agent("antigravity"), agent("model:@local")]);
        assert_eq!(r.prompt, "review src/a.rs and tell @local");
        let r = route_turn("please @reviewer look");
        assert_eq!(r.prompt, "please @reviewer look");
        let r = route_turn("@claude @claude");
        assert_eq!(r.targets.len(), 1);
        assert_eq!(r.prompt, "@claude @claude", "nothing else to send: keep the text");
        assert!(route_turn("plain").targets.is_empty());
    }

    #[test]
    fn completion_menu() {
        let names: Vec<_> = complete("c").iter().map(|n| n.name).collect();
        assert_eq!(&names[..4], ["cc", "cad", "chat", "cloud"]);
        assert!(names.contains(&"claude") && names.contains(&"codex") && names.contains(&"coder"));
        assert!(complete("zzz").is_empty());
        assert_eq!(complete("").len(), vocabulary().len());
        // Every vocabulary name parses back to its own target.
        for n in vocabulary() {
            assert_eq!(lookup(n.name), Some(n.target.clone()), "{}", n.name);
        }
    }
}
