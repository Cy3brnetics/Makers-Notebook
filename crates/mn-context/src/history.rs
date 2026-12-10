//! Chat history compaction: keep the last turns and pinned messages as they
//! are, shorten what is older, and fold the oldest turns into one digest.

use crate::squeeze::{squeeze_opts, ContentKind, Elision, Level, Opts, SpanStore};
use mn_privacy::estimate_tokens;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::sync::OnceLock;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    User,
    Assistant,
    Tool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistMsg {
    pub role: Role,
    pub text: String,
    /// Pinned messages are never shortened or folded away.
    pub pinned: bool,
}

/// Result of [`compact_history_with`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Compacted {
    pub messages: Vec<HistMsg>,
    pub before_tokens: u32,
    pub after_tokens: u32,
    /// How many messages were folded into the digest.
    pub digested: usize,
    /// Spans replaced by placeholders inside messages that were kept.
    pub elided: Vec<Elision>,
}

/// Rough per-message overhead of a chat template (role markers).
const MSG_OVERHEAD: u32 = 4;
const OLD_TOOL_CAP: u32 = 100;
const OLD_REPLY_CAP: u32 = 60;

fn cost(m: &HistMsg) -> u32 {
    estimate_tokens(&m.text) + MSG_OVERHEAD
}

fn total(ms: &[HistMsg]) -> u32 {
    ms.iter().map(cost).sum()
}

fn file_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| {
        Regex::new(r"(?:[\w.-]+/)+[\w.-]+\.[A-Za-z_]\w{0,9}|\b[\w-]+\.(?:cpp|c|h|hpp|ino|scad|md|py|rs|js|ts|json|ini|toml|yaml|yml|txt|csv|kicad_sch|kicad_pcb)\b").expect("static regex")
    })
}

fn files_in(text: &str, out: &mut Vec<String>) {
    for m in file_re().find_iter(text) {
        let before = &text[..m.start()];
        if before.ends_with('/') || before.ends_with(':') || m.as_str().starts_with("www.") {
            continue;
        }
        let f = m.as_str().trim_end_matches('.').to_string();
        if !out.contains(&f) {
            out.push(f);
        }
    }
}

fn clip(s: &str, max_chars: usize) -> String {
    let one = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.chars().count() > max_chars {
        let head: String = one.chars().take(max_chars - 1).collect();
        format!("{}…", head.trim_end())
    } else {
        one
    }
}

fn digest_text(asks: &[String], files: &[String], folded: usize) -> String {
    let mut s = String::from("Earlier in this chat: ");
    if asks.is_empty() {
        s.push_str(&format!("{folded} earlier messages were folded away."));
    } else {
        s.push_str("user asked ");
        let skip = asks.len().saturating_sub(12);
        if skip > 0 {
            s.push_str("…; ");
        }
        s.push_str(&asks[skip..].join("; "));
        s.push('.');
    }
    if !files.is_empty() {
        s.push_str(" Files touched: ");
        s.push_str(&files.iter().take(8).cloned().collect::<Vec<_>>().join(", "));
        s.push('.');
    }
    s
}

/// The digest, dropping the oldest asks and then files until it fits `room`.
fn fit_digest(asks: &mut Vec<String>, files: &mut Vec<String>, folded: usize, room: u32) -> String {
    loop {
        let d = digest_text(asks, files, folded);
        if estimate_tokens(&d) <= room || (asks.is_empty() && files.is_empty()) {
            return d;
        }
        if asks.len() > 1 {
            asks.remove(0);
        } else if !files.is_empty() {
            files.pop();
        } else {
            asks.clear();
        }
    }
}

/// Shorten one message to `max` tokens by elision; placeholders point into
/// `store` when there is one.
fn shorten(m: &mut HistMsg, max: u32, store: Option<&dyn SpanStore>, elided: &mut Vec<Elision>) {
    let kind = if m.role == Role::Tool { ContentKind::ToolResult } else { ContentKind::Prose };
    let level = if m.role == Role::Tool { Level::Light } else { Level::Off };
    let s = squeeze_opts(&m.text, &Opts { kind, level, max_tokens: Some(max), store, ..Default::default() });
    if s.after_tokens < s.before_tokens {
        elided.extend(s.elided);
        m.text = s.text;
    }
}

/// Fit `messages` into `budget_tokens`. See [`compact_history_with`].
pub fn compact_history(messages: &[HistMsg], budget_tokens: u32) -> Vec<HistMsg> {
    compact_history_with(messages, budget_tokens, None).messages
}

/// Fit `messages` into `budget_tokens`, in this order, stopping as soon as
/// they fit:
///
/// 1. the last turns (as many as fit in half the budget, at least one) and
///    every pinned message stay as they are;
/// 2. older tool results are cut to head and tail around a placeholder;
/// 3. older assistant replies are cut to their opening;
/// 4. the oldest turns are folded into one digest ("Earlier in this chat:
///    user asked A; B. Files touched: …"), which opens the conversation;
/// 5. as a last resort the kept turns are shortened too.
///
/// The roles stay valid: an assistant message and the tool results after it
/// are kept or folded together, and two user messages never follow each
/// other (the digest is a user message; it is joined with the user message
/// after it when there is one). Only pinned messages and the last user
/// message can keep the result over budget.
pub fn compact_history_with(messages: &[HistMsg], budget_tokens: u32, store: Option<&dyn SpanStore>) -> Compacted {
    let before = total(messages);
    let mut msgs: Vec<HistMsg> = messages.to_vec();
    let mut elided: Vec<Elision> = Vec::new();
    let mut digested = 0usize;
    let done = |msgs: Vec<HistMsg>, digested: usize, elided: Vec<Elision>| {
        let msgs = merge_users(msgs);
        Compacted { after_tokens: total(&msgs), messages: msgs, before_tokens: before, digested, elided }
    };
    if before <= budget_tokens || msgs.is_empty() {
        return done(msgs, 0, elided);
    }

    // Turns start at user messages.
    let mut starts: Vec<usize> = msgs.iter().enumerate().filter(|(_, m)| m.role == Role::User).map(|(i, _)| i).collect();
    if starts.first() != Some(&0) {
        starts.insert(0, 0);
    }
    let mut tail_start = *starts.last().unwrap();
    let mut acc = total(&msgs[tail_start..]);
    for w in starts.windows(2).rev() {
        let t = total(&msgs[w[0]..w[1]]);
        if acc + t > budget_tokens / 2 {
            break;
        }
        acc += t;
        tail_start = w[0];
    }

    // 2 and 3: shorten older tool results, then older replies.
    for (role, cap) in [(Role::Tool, OLD_TOOL_CAP), (Role::Assistant, OLD_REPLY_CAP)] {
        for m in msgs[..tail_start].iter_mut().filter(|m| m.role == role && !m.pinned) {
            if estimate_tokens(&m.text) > cap {
                shorten(m, cap, store, &mut elided);
            }
        }
        if total(&msgs) <= budget_tokens {
            return done(msgs, digested, elided);
        }
    }

    // 4: fold the oldest turns into a digest. An assistant message and its
    // tool results form one unit, kept whole when any part is pinned.
    let mut keep = vec![false; msgs.len()];
    let mut i = 0;
    while i < tail_start {
        let mut j = i + 1;
        if msgs[i].role == Role::Assistant {
            while j < tail_start && msgs[j].role == Role::Tool {
                j += 1;
            }
        }
        let pinned = msgs[i..j].iter().any(|m| m.pinned);
        keep[i..j].iter_mut().for_each(|k| *k = pinned);
        i = j;
    }
    keep[tail_start..].iter_mut().for_each(|k| *k = true);
    let mut asks: Vec<String> = Vec::new();
    let mut files: Vec<String> = Vec::new();
    let mut gone = vec![false; msgs.len()];
    let old_turns: Vec<(usize, usize)> = starts.iter().filter(|s| **s < tail_start).map(|s| (*s, starts.iter().find(|n| *n > s).copied().unwrap_or(tail_start).min(tail_start))).collect();
    let mut fits = false;
    for (a, b) in old_turns {
        for k in a..b {
            if keep[k] {
                continue;
            }
            gone[k] = true;
            digested += 1;
            if msgs[k].role == Role::User {
                asks.push(clip(&msgs[k].text, 80));
            }
            files_in(&msgs[k].text, &mut files);
        }
        let rest: u32 = msgs.iter().enumerate().filter(|(k, _)| !gone[*k]).map(|(_, m)| cost(m)).sum();
        if rest + estimate_tokens(&digest_text(&asks, &files, digested)) + MSG_OVERHEAD <= budget_tokens {
            fits = true;
            break;
        }
    }
    if digested > 0 {
        let rest: u32 = msgs.iter().enumerate().filter(|(k, _)| !gone[*k]).map(|(_, m)| cost(m)).sum();
        let room = budget_tokens.saturating_sub(rest + MSG_OVERHEAD);
        let digest = HistMsg { role: Role::User, text: fit_digest(&mut asks, &mut files, digested, room), pinned: false };
        let mut next: Vec<HistMsg> = vec![digest];
        next.extend(msgs.into_iter().enumerate().filter(|(k, _)| !gone[*k]).map(|(_, m)| m));
        msgs = next;
    }
    if fits {
        return done(msgs, digested, elided);
    }

    // 5: shorten what is left, largest first; never pinned messages or the
    // last user message.
    let last_user = msgs.iter().rposition(|m| m.role == Role::User);
    for _ in 0..64 {
        let over = total(&msgs).saturating_sub(budget_tokens);
        if over == 0 {
            break;
        }
        let pick = msgs
            .iter()
            .enumerate()
            .filter(|(k, m)| !m.pinned && Some(*k) != last_user && !(digested > 0 && *k == 0) && estimate_tokens(&m.text) > 24)
            .max_by_key(|(k, m)| (estimate_tokens(&m.text), std::cmp::Reverse(*k)))
            .map(|(k, _)| k);
        let Some(k) = pick else { break };
        let now = estimate_tokens(&msgs[k].text);
        let target = now.saturating_sub(over).max(now / 2).max(16);
        let was = msgs[k].text.len();
        shorten(&mut msgs[k], target, store, &mut elided);
        if msgs[k].text.len() >= was {
            break;
        }
    }
    done(msgs, digested, elided)
}

/// Join user messages that ended up next to each other.
fn merge_users(msgs: Vec<HistMsg>) -> Vec<HistMsg> {
    let mut out: Vec<HistMsg> = Vec::with_capacity(msgs.len());
    for m in msgs {
        match out.last_mut() {
            Some(p) if p.role == Role::User && m.role == Role::User => {
                p.text.push_str("\n\n");
                p.text.push_str(&m.text);
                p.pinned |= m.pinned;
            }
            _ => out.push(m),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u(t: &str) -> HistMsg {
        HistMsg { role: Role::User, text: t.into(), pinned: false }
    }
    fn a(t: &str) -> HistMsg {
        HistMsg { role: Role::Assistant, text: t.into(), pinned: false }
    }
    fn t(t: &str) -> HistMsg {
        HistMsg { role: Role::Tool, text: t.into(), pinned: false }
    }

    fn valid(ms: &[HistMsg]) {
        for w in ms.windows(2) {
            assert!(!(w[0].role == Role::User && w[1].role == Role::User), "two user messages in a row");
            if w[1].role == Role::Tool {
                assert!(w[0].role != Role::User, "tool result without its assistant call");
            }
        }
        assert!(ms.first().is_none_or(|m| m.role != Role::Tool));
    }

    fn chat() -> Vec<HistMsg> {
        let long_reply = "The servo jitters because the PWM timer is shared with the LED strip. ".repeat(12);
        let tool_out = (0..200).map(|i| format!("src/main.cpp:{i}: line of file content number {i}")).collect::<Vec<_>>().join("\n");
        vec![
            u("why does the servo jitter in src/main.cpp"),
            a("Let me read the file."),
            t(&tool_out),
            a(&long_reply),
            u("ok and which pin is the LED on"),
            a("Reading config."),
            t("#define LED_PIN 2\n#define SERVO_PIN 9"),
            a("The LED is on GPIO 2, see src/config.h."),
            u("make the lid 2mm taller in cad/enclosure.scad"),
            a(&"I changed lid_height from 12 to 14 and re-rendered the part. ".repeat(10)),
            u("thanks, now flash it"),
            a("Uploading."),
            t("Writing at 0x00010000... (100 %)\nHard resetting via RTS pin..."),
            a("Done, the board is running the new firmware."),
            u("is the jitter gone?"),
        ]
    }

    #[test]
    fn fits_already() {
        let c = chat();
        assert_eq!(compact_history(&c, 100_000), c);
        assert!(compact_history(&[], 10).is_empty());
    }

    #[test]
    fn shortens_old_tool_results_first() {
        let c = chat();
        let full = total(&c);
        let r = compact_history_with(&c, full - 500, None);
        valid(&r.messages);
        assert!(r.after_tokens <= full - 500);
        assert_eq!((r.messages.len(), r.digested), (c.len(), 0), "nothing folded yet");
        assert!(r.messages[2].text.contains("elided") && r.messages[2].text.starts_with("src/main.cpp:0:"));
        assert!(!r.elided.is_empty());
        assert_eq!(r.messages[10..], c[10..], "the last turns are untouched");
    }

    #[test]
    fn digest_keeps_alternation_and_last_turns() {
        let c = chat();
        for budget in [60, 120, 200, 300, 400, 600, 900] {
            let r = compact_history_with(&c, budget, None);
            valid(&r.messages);
            assert!(r.after_tokens <= budget, "budget {budget}: {}", r.after_tokens);
            assert!(r.messages.last().unwrap().text.ends_with("is the jitter gone?"));
            assert_eq!(r.messages[0].role, Role::User);
            assert_eq!(compact_history(&c, budget), r.messages, "deterministic");
        }
        let r = compact_history_with(&c, 200, None);
        assert!(r.digested > 0);
        let d = &r.messages[0].text;
        assert!(d.starts_with("Earlier in this chat: user asked why does the servo jitter in src/main.cpp;"), "{d}");
        assert!(d.contains("Files touched: src/main.cpp"), "{d}");
        // The turn before last survives whole at this size.
        let n = r.messages.len();
        assert_eq!(r.messages[n - 4..], c[c.len() - 4..]);
    }

    #[test]
    fn pinned_messages_and_tool_units_survive() {
        let mut c = chat();
        c[6].pinned = true; // a tool result: its assistant call must stay with it
        c[0].pinned = true;
        let r = compact_history_with(&c, 150, None);
        valid(&r.messages);
        let texts: Vec<&str> = r.messages.iter().map(|m| m.text.as_str()).collect();
        assert!(texts.iter().any(|x| x.contains("why does the servo jitter in src/main.cpp")));
        let at = r.messages.iter().position(|m| m.text == "#define LED_PIN 2\n#define SERVO_PIN 9").expect("pinned tool result kept verbatim");
        assert_eq!(r.messages[at - 1].text, "Reading config.");
        assert_eq!(r.messages[at].role, Role::Tool);
    }

    #[test]
    fn stash_backs_the_placeholders() {
        struct Store(std::cell::RefCell<Vec<String>>);
        impl SpanStore for Store {
            fn put(&self, text: &str) -> String {
                self.0.borrow_mut().push(text.to_string());
                format!("h{}", self.0.borrow().len())
            }
        }
        let c = chat();
        let store = Store(Default::default());
        let r = compact_history_with(&c, total(&c) - 500, Some(&store));
        assert!(r.messages[2].text.contains("⟦stash:h1 lines "), "{}", r.messages[2].text);
        assert_eq!(store.0.borrow()[0], c[2].text);
        assert_eq!(r.elided[0].source.as_deref(), Some("stash:h1"));
    }

    #[test]
    fn huge_last_turn_is_shortened_last() {
        let big = (0..2000).map(|i| format!("log line {i} with some text")).collect::<Vec<_>>().join("\n");
        let c = vec![u("run the build"), a("Running."), t(&big), a("It failed, see above."), u("why?")];
        let r = compact_history_with(&c, 300, None);
        valid(&r.messages);
        assert!(r.after_tokens <= 300, "{}", r.after_tokens);
        assert_eq!(r.messages.last().unwrap().text, "why?");
        assert!(r.messages.iter().any(|m| m.role == Role::Tool && m.text.contains("elided")));
    }
}
