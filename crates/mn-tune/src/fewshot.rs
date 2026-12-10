//! A store of past tool-use turns that worked, replayed as few-shot
//! examples.
//!
//! A 2B model calls tools much more reliably after seeing two or three
//! examples of *this app's* tools used correctly. [`ExampleStore`] keeps
//! them in a JSONL file whose path the caller supplies; [`ExampleStore::pick`]
//! chooses the most similar successful examples (word-overlap similarity
//! plus a small recency bonus) whose tools are all still offered, deduped
//! and within a token budget; [`render`] writes them in the model's call
//! style. The file is capped: past the limit, the older half is moved to
//! `<path>.1` and failures are dropped first.
//!
//! **Privacy:** the store writes what it is given to disk in plain text.
//! Pass a query that has already been through the privacy redactor
//! (`mn-privacy`) and never record turns flagged secret. As a last guard,
//! [`ExampleStore::record`] refuses text that looks like a credential
//! (API-key prefixes, private-key blocks, `password=` pairs).

use std::collections::HashSet;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::util::{canonical_json, unix_now, words};
use crate::{estimate_tokens, CallStyle};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Example {
    /// Already-redacted user query.
    pub query: String,
    /// Short label such as "open_note" or "calc"; free-form.
    pub intent: String,
    /// `(tool name, arguments)` in call order.
    pub tool_calls: Vec<(String, Value)>,
    pub ok: bool,
    pub model: String,
    /// Unix seconds; filled in by `record` when 0.
    #[serde(default)]
    pub ts: u64,
}

const STOPWORDS: &[&str] = &[
    "a", "an", "the", "to", "of", "in", "on", "for", "and", "or", "is", "it", "my", "me", "i", "please", "can", "you",
    "with", "this", "that", "what", "how", "do", "be", "at", "from", "by", "as",
];

fn content_words(text: &str) -> HashSet<String> {
    words(text).into_iter().filter(|w| !STOPWORDS.contains(&w.as_str())).collect()
}

fn similarity(a: &HashSet<String>, b: &HashSet<String>) -> f32 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let inter = a.intersection(b).count() as f32;
    let union = a.union(b).count() as f32;
    inter / union
}

/// Rough credential detector (last line of defence; redact before calling).
pub fn looks_secret(text: &str) -> bool {
    let re = regex::Regex::new(
        r#"(?i)(sk-[a-z0-9_-]{16,}|sk-ant-|ghp_[a-z0-9]{20,}|github_pat_|xox[bap]-|AKIA[0-9A-Z]{16}|AIza[0-9A-Za-z_-]{30,}|-----BEGIN [A-Z ]*PRIVATE KEY|\b(password|passwd|secret|token|api[_-]?key)"?\s*[:=]\s*"?[^\s"]{4,}|eyJ[a-z0-9_-]{10,}\.[a-z0-9_-]{10,}\.)"#,
    )
    .expect("static regex");
    re.is_match(text)
}

#[derive(Debug)]
pub struct ExampleStore {
    path: PathBuf,
    max_bytes: u64,
    examples: Vec<Example>,
}

impl ExampleStore {
    /// Load (or start) the store at `path`; unreadable lines are skipped.
    /// The file is rotated when it grows past `max_bytes`.
    pub fn open(path: impl AsRef<Path>, max_bytes: u64) -> io::Result<Self> {
        let path = path.as_ref().to_path_buf();
        let examples = match fs::read_to_string(&path) {
            Ok(text) => text.lines().filter_map(|l| serde_json::from_str::<Example>(l).ok()).collect(),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e),
        };
        Ok(Self { path, max_bytes: max_bytes.max(1024), examples })
    }

    pub fn len(&self) -> usize {
        self.examples.len()
    }

    pub fn is_empty(&self) -> bool {
        self.examples.is_empty()
    }

    /// Append an example. Returns `Ok(false)` (and stores nothing) when the
    /// text looks like it contains a credential.
    pub fn record(&mut self, mut ex: Example) -> io::Result<bool> {
        let args_text: String = ex.tool_calls.iter().map(|(_, a)| a.to_string()).collect();
        if looks_secret(&ex.query) || looks_secret(&args_text) {
            return Ok(false);
        }
        if ex.ts == 0 {
            ex.ts = unix_now();
        }
        let line = serde_json::to_string(&ex).map_err(io::Error::other)?;
        if let Some(dir) = self.path.parent().filter(|d| !d.as_os_str().is_empty()) {
            fs::create_dir_all(dir)?;
        }
        let mut f = fs::OpenOptions::new().create(true).append(true).open(&self.path)?;
        writeln!(f, "{line}")?;
        drop(f);
        self.examples.push(ex);
        if fs::metadata(&self.path)?.len() > self.max_bytes {
            self.rotate()?;
        }
        Ok(true)
    }

    /// Move the file to `<path>.1` and keep the newest successful examples
    /// that fit in half the cap.
    fn rotate(&mut self) -> io::Result<()> {
        let mut backup = self.path.clone().into_os_string();
        backup.push(".1");
        fs::rename(&self.path, &backup)?;
        let budget = self.max_bytes / 2;
        let mut kept: Vec<Example> = Vec::new();
        let mut used = 0u64;
        for ex in self.examples.iter().rev().filter(|e| e.ok) {
            let n = serde_json::to_string(ex).map_err(io::Error::other)?.len() as u64 + 1;
            if used + n > budget {
                break;
            }
            used += n;
            kept.push(ex.clone());
        }
        kept.reverse();
        let mut text = String::new();
        for ex in &kept {
            text.push_str(&serde_json::to_string(ex).map_err(io::Error::other)?);
            text.push('\n');
        }
        fs::write(&self.path, text)?;
        self.examples = kept;
        Ok(())
    }

    /// Up to `k` successful examples similar to `query`, all of whose tools
    /// are in `tools_offered`, deduped by query and by call pattern, whose
    /// rendered size fits in `budget_tokens`. Most similar first.
    pub fn pick(&self, query: &str, tools_offered: &[&str], k: usize, budget_tokens: u32) -> Vec<Example> {
        let q = content_words(query);
        let n = self.examples.len().max(1) as f32;
        let mut scored: Vec<(f32, &Example)> = self
            .examples
            .iter()
            .enumerate()
            .filter(|(_, e)| e.ok && !e.tool_calls.is_empty())
            .filter(|(_, e)| e.tool_calls.iter().all(|(name, _)| tools_offered.contains(&name.as_str())))
            .filter_map(|(i, e)| {
                let sim = similarity(&q, &content_words(&e.query));
                (sim >= 0.15).then(|| (sim + 0.1 * (i as f32 + 1.0) / n, e))
            })
            .collect();
        scored.sort_by(|a, b| b.0.total_cmp(&a.0));
        let mut out = Vec::new();
        let mut seen_q = HashSet::new();
        let mut seen_calls = HashSet::new();
        let mut used = 0u32;
        for (_, e) in scored {
            if out.len() >= k {
                break;
            }
            let qkey = words(&e.query).join(" ");
            let ckey: String = e.tool_calls.iter().map(|(n, a)| format!("{n}{}", canonical_json(a))).collect();
            if !seen_q.insert(qkey) || !seen_calls.insert(ckey) {
                continue;
            }
            let cost = estimate_tokens(&render(std::slice::from_ref(e), CallStyle::Hermes));
            if used + cost > budget_tokens {
                continue;
            }
            used += cost;
            out.push(e.clone());
        }
        out
    }
}

/// Examples as text for the system prompt, calls written in `style`.
pub fn render(examples: &[Example], style: CallStyle) -> String {
    let mut out = String::new();
    for (i, ex) in examples.iter().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        out.push_str(&format!("User: {}\nAssistant: ", ex.query.trim()));
        // name first, as the tool-call grammar requires
        let call = |(name, args): &(String, Value)| format!("{{\"name\":{},\"arguments\":{}}}", Value::String(name.clone()), canonical_json(args));
        match style {
            CallStyle::Hermes => {
                let calls: Vec<String> = ex.tool_calls.iter().map(|c| format!("<tool_call>\n{}\n</tool_call>", call(c))).collect();
                out.push_str(&calls.join("\n"));
            }
            CallStyle::Json => {
                let calls: Vec<String> = ex.tool_calls.iter().map(call).collect();
                out.push_str(&calls.join("\n"));
            }
            CallStyle::Mistral => {
                let calls: Vec<String> = ex.tool_calls.iter().map(call).collect();
                out.push_str(&format!("[TOOL_CALLS][{}]", calls.join(",")));
            }
        }
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ex(query: &str, tool: &str, args: Value, ok: bool) -> Example {
        Example { query: query.into(), intent: tool.into(), tool_calls: vec![(tool.into(), args)], ok, model: "qwen3.5-2b".into(), ts: 0 }
    }

    #[test]
    fn records_and_picks_similar_successful_examples() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub/examples.jsonl");
        let mut s = ExampleStore::open(&path, 1 << 20).unwrap();
        assert!(s.record(ex("open the servo notes", "open_note", json!({"path":"notes/servo.md"}), true)).unwrap());
        assert!(s.record(ex("open the servo notes please", "open_note", json!({"path":"notes/servo.md"}), true)).unwrap());
        assert!(s.record(ex("search for servo datasheet", "search", json!({"q":"servo datasheet"}), true)).unwrap());
        assert!(s.record(ex("open the stepper notes", "open_note", json!({"path":"notes/stepper.md"}), false)).unwrap());
        assert!(s.record(ex("flash the servo firmware", "flash", json!({"port":"/dev/ttyUSB0"}), true)).unwrap());
        assert!(s.record(ex("bake a cake", "recipe", json!({}), true)).unwrap());

        // reload from disk
        let s = ExampleStore::open(&path, 1 << 20).unwrap();
        assert_eq!(s.len(), 6);
        let picked = s.pick("open my servo notes", &["open_note", "search"], 3, 1000);
        assert_eq!(picked[0].tool_calls[0].0, "open_note");
        // same call pattern deduped; failure excluded; flash not offered; cake unrelated
        assert_eq!(picked.iter().filter(|e| e.tool_calls[0].0 == "open_note").count(), 1);
        assert!(picked.iter().all(|e| e.ok && e.tool_calls[0].0 != "flash" && e.intent != "recipe"));
        assert!(picked.iter().any(|e| e.tool_calls[0].0 == "search"));
        // k and budget respected
        assert_eq!(s.pick("open my servo notes", &["open_note", "search"], 1, 1000).len(), 1);
        assert!(s.pick("open my servo notes", &["open_note", "search"], 3, 5).is_empty());
        assert!(s.pick("unrelated words entirely", &["open_note", "search", "flash"], 3, 1000).is_empty());
    }

    #[test]
    fn refuses_secrets() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = ExampleStore::open(dir.path().join("e.jsonl"), 1 << 20).unwrap();
        assert!(!s.record(ex("use key sk-abcdefghijklmnopqrstuvwx", "x", json!({}), true)).unwrap());
        assert!(!s.record(ex("set wifi", "wifi", json!({"password":"hunter22"}), true)).unwrap());
        assert!(!s.record(ex("login", "x", json!({"cfg":"api_key=abcd1234"}), true)).unwrap());
        assert!(s.is_empty());
        assert!(!looks_secret("open notes/servo.md"));
    }

    #[test]
    fn rotates_when_over_cap() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("e.jsonl");
        let mut s = ExampleStore::open(&path, 2048).unwrap();
        for i in 0..40 {
            s.record(ex(&format!("open note number {i}"), "open_note", json!({"path": format!("n{i}.md")}), i % 5 != 0)).unwrap();
        }
        assert!(fs::metadata(&path).unwrap().len() <= 2048);
        assert!(dir.path().join("e.jsonl.1").exists());
        let reloaded = ExampleStore::open(&path, 2048).unwrap();
        assert!(!reloaded.is_empty() && reloaded.len() < 40);
        assert!(reloaded.examples.last().unwrap().query.contains("39"), "newest kept");
    }

    #[test]
    fn renders_each_style() {
        let e = vec![ex("open servo notes", "open_note", json!({"path":"notes/servo.md"}), true)];
        let h = render(&e, CallStyle::Hermes);
        assert_eq!(h, "User: open servo notes\nAssistant: <tool_call>\n{\"name\":\"open_note\",\"arguments\":{\"path\":\"notes/servo.md\"}}\n</tool_call>\n");
        assert!(render(&e, CallStyle::Mistral).contains("[TOOL_CALLS][{"));
        assert!(render(&e, CallStyle::Json).contains("Assistant: {\"name\":\"open_note\""));
    }
}
