//! Per-model, per-tool outcome statistics and the advice they imply.
//!
//! Every tool call a model makes is recorded as an [`Outcome`]. From those
//! counts [`Scorecard::advice`] says which tools to hide from that model
//! (more than half failing over at least 6 tries), whose schemas to
//! simplify, whether to force a grammar and whether to run it colder.
//! Counts decay with time (half-life 7 days), so a hidden tool comes back
//! after a while and a model that improves (new quant, better prompt) is
//! not punished forever. Stored as JSON at a path the caller supplies.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::util::unix_now;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Ok,
    InvalidArgs,
    /// The model called a tool that was not offered (record under the name it used).
    UnknownTool,
    Refused,
    /// Worked after `repair_args` / tolerant parsing fixed it.
    Repaired,
    /// Repeated the same call without progress.
    Loop,
}

/// Decayed counts for one (model, tool).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ToolStats {
    pub ok: f64,
    pub invalid_args: f64,
    pub unknown_tool: f64,
    pub refused: f64,
    pub repaired: f64,
    pub looped: f64,
    /// Unix seconds of the last decay/update.
    pub updated: u64,
}

impl ToolStats {
    pub fn total(&self) -> f64 {
        self.ok + self.invalid_args + self.unknown_tool + self.refused + self.repaired + self.looped
    }
    pub fn failures(&self) -> f64 {
        self.invalid_args + self.unknown_tool + self.refused + self.looped
    }
    fn decay_to(&mut self, now: u64) {
        if self.updated != 0 && now > self.updated {
            let days = (now - self.updated) as f64 / 86_400.0;
            let f = 0.5f64.powf(days / HALF_LIFE_DAYS);
            for v in [&mut self.ok, &mut self.invalid_args, &mut self.unknown_tool, &mut self.refused, &mut self.repaired, &mut self.looped] {
                *v *= f;
            }
        }
        self.updated = now.max(self.updated);
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Advice {
    /// Tools to leave out for this model.
    pub hide_tools: Vec<String>,
    /// Tools whose arguments it often gets wrong: offer a flatter schema / fewer optional keys.
    pub simplify_schema: Vec<String>,
    /// Always constrain tool calls with a grammar.
    pub force_grammar: bool,
    pub lower_temperature: bool,
    /// Human-readable lines for the UI.
    pub summary: Vec<String>,
}

const HALF_LIFE_DAYS: f64 = 7.0;
const MIN_TRIES_HIDE: f64 = 6.0;
const MIN_TRIES_SIMPLIFY: f64 = 4.0;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Data {
    models: BTreeMap<String, BTreeMap<String, ToolStats>>,
}

#[derive(Debug)]
pub struct Scorecard {
    path: PathBuf,
    data: Data,
}

fn model_key(model: &str) -> String {
    model.trim().to_lowercase()
}

impl Scorecard {
    /// Load the scorecard at `path` (a missing or corrupt file starts empty).
    pub fn open(path: impl AsRef<Path>) -> io::Result<Self> {
        let path = path.as_ref().to_path_buf();
        let data = match fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str(&text).unwrap_or_default(),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Data::default(),
            Err(e) => return Err(e),
        };
        Ok(Self { path, data })
    }

    /// Write to disk (atomically: temp file, then rename).
    pub fn save(&self) -> io::Result<()> {
        if let Some(dir) = self.path.parent().filter(|d| !d.as_os_str().is_empty()) {
            fs::create_dir_all(dir)?;
        }
        let mut tmp = self.path.clone().into_os_string();
        tmp.push(".tmp");
        fs::write(&tmp, serde_json::to_vec_pretty(&self.data).map_err(io::Error::other)?)?;
        fs::rename(&tmp, &self.path)
    }

    pub fn record(&mut self, model: &str, tool: &str, outcome: Outcome) {
        self.record_at(model, tool, outcome, unix_now());
    }

    /// `record` with an explicit clock (unix seconds).
    pub fn record_at(&mut self, model: &str, tool: &str, outcome: Outcome, now: u64) {
        let s = self.data.models.entry(model_key(model)).or_default().entry(tool.to_string()).or_default();
        s.decay_to(now);
        match outcome {
            Outcome::Ok => s.ok += 1.0,
            Outcome::InvalidArgs => s.invalid_args += 1.0,
            Outcome::UnknownTool => s.unknown_tool += 1.0,
            Outcome::Refused => s.refused += 1.0,
            Outcome::Repaired => s.repaired += 1.0,
            Outcome::Loop => s.looped += 1.0,
        }
    }

    /// Current (decayed) stats for a model's tool.
    pub fn stats(&self, model: &str, tool: &str) -> Option<ToolStats> {
        self.data.models.get(&model_key(model)).and_then(|m| m.get(tool)).cloned()
    }

    pub fn advice(&self, model: &str) -> Advice {
        self.advice_at(model, unix_now())
    }

    pub fn advice_at(&self, model: &str, now: u64) -> Advice {
        let mut advice = Advice::default();
        let Some(tools) = self.data.models.get(&model_key(model)) else { return advice };
        let mut all = ToolStats::default();
        for (name, raw) in tools {
            let mut s = raw.clone();
            s.decay_to(now);
            for (acc, v) in [
                (&mut all.ok, s.ok),
                (&mut all.invalid_args, s.invalid_args),
                (&mut all.unknown_tool, s.unknown_tool),
                (&mut all.refused, s.refused),
                (&mut all.repaired, s.repaired),
                (&mut all.looped, s.looped),
            ] {
                *acc += v;
            }
            let total = s.total();
            let invented = s.unknown_tool > 0.0 && s.unknown_tool >= total - 1e-9;
            if invented {
                if s.unknown_tool >= 2.0 {
                    advice.summary.push(format!("invents a tool called `{name}` ({:.0}×)", s.unknown_tool));
                }
                continue;
            }
            if total >= MIN_TRIES_HIDE && s.failures() / total > 0.5 {
                advice.summary.push(format!("hiding `{name}`: {:.0} of {:.0} recent calls failed", s.failures(), total));
                advice.hide_tools.push(name.clone());
            } else if total >= MIN_TRIES_SIMPLIFY && (s.invalid_args + s.repaired) / total > 0.3 {
                advice.summary.push(format!("`{name}` arguments often wrong or repaired; simplify its schema"));
                advice.simplify_schema.push(name.clone());
            }
        }
        let total = all.total();
        if total > 0.0 {
            let good = all.ok + all.repaired;
            advice.summary.insert(0, format!("{:.0}% of {:.0} recent tool calls worked", 100.0 * good / total, total));
        }
        if total >= MIN_TRIES_HIDE {
            if (all.invalid_args + all.unknown_tool + all.repaired) / total > 0.2 {
                advice.force_grammar = true;
                advice.summary.push("malformed calls are common: constrain tool calls with a grammar".into());
            }
            if all.looped / total > 0.1 || all.failures() / total > 0.3 {
                advice.lower_temperature = true;
                advice.summary.push("loops or frequent failures: lower the temperature".into());
            }
        }
        advice
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: u64 = 86_400;
    const T0: u64 = 1_800_000_000;

    #[test]
    fn hide_threshold_needs_six_tries_and_majority_failure() {
        let mut s = Scorecard::open("/nonexistent/dir/score.json").unwrap();
        for _ in 0..3 {
            s.record_at("Qwen3.5-2B", "write_file", Outcome::InvalidArgs, T0);
        }
        s.record_at("Qwen3.5-2B", "write_file", Outcome::Ok, T0);
        s.record_at("Qwen3.5-2B", "write_file", Outcome::InvalidArgs, T0);
        assert!(s.advice_at("qwen3.5-2b", T0).hide_tools.is_empty(), "only 5 tries");
        s.record_at("Qwen3.5-2B", "write_file", Outcome::Ok, T0);
        let a = s.advice_at("qwen3.5-2b", T0);
        assert_eq!(a.hide_tools, vec!["write_file".to_string()], "4/6 failed: {a:?}");
        assert!(a.force_grammar && a.lower_temperature);
        // exactly half failing is not "more than half"
        for o in [Outcome::Ok, Outcome::Ok, Outcome::Ok, Outcome::Refused, Outcome::Refused, Outcome::Refused] {
            s.record_at("m2", "search", o, T0);
        }
        assert!(s.advice_at("m2", T0).hide_tools.is_empty());
    }

    #[test]
    fn simplify_and_healthy_models() {
        let mut s = Scorecard::open("/nonexistent/score.json").unwrap();
        for o in [Outcome::Ok, Outcome::Repaired, Outcome::Repaired, Outcome::Ok, Outcome::Ok] {
            s.record_at("m", "set_pin", o, T0);
        }
        for _ in 0..20 {
            s.record_at("m", "search", Outcome::Ok, T0);
        }
        let a = s.advice_at("m", T0);
        assert_eq!(a.simplify_schema, vec!["set_pin".to_string()]);
        assert!(a.hide_tools.is_empty() && !a.force_grammar && !a.lower_temperature);
        assert!(a.summary[0].starts_with("100% of 25"), "{:?}", a.summary);
        assert_eq!(s.advice_at("never-seen", T0), Advice::default());
    }

    #[test]
    fn invented_tools_are_reported_not_hidden() {
        let mut s = Scorecard::open("/nonexistent/score.json").unwrap();
        for _ in 0..6 {
            s.record_at("m", "delete_everything", Outcome::UnknownTool, T0);
        }
        let a = s.advice_at("m", T0);
        assert!(a.hide_tools.is_empty());
        assert!(a.summary.iter().any(|l| l.contains("invents a tool called `delete_everything`")));
        assert!(a.force_grammar);
    }

    #[test]
    fn decay_lets_models_recover_and_persists() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("score.json");
        let mut s = Scorecard::open(&path).unwrap();
        for _ in 0..8 {
            s.record_at("m", "flash", Outcome::Loop, T0);
        }
        assert_eq!(s.advice_at("m", T0).hide_tools, vec!["flash".to_string()]);
        // two weeks later the 8 failures weigh 2: below the threshold again
        assert!(s.advice_at("m", T0 + 14 * DAY).hide_tools.is_empty());
        let st = {
            let mut x = s.stats("m", "flash").unwrap();
            x.decay_to(T0 + 7 * DAY);
            x
        };
        assert!((st.looped - 4.0).abs() < 1e-6);
        s.save().unwrap();
        let back = Scorecard::open(&path).unwrap();
        assert_eq!(back.stats("m", "flash").unwrap().looped, 8.0);
        // new successes after a bad spell bring it back sooner
        let mut s = back;
        for _ in 0..10 {
            s.record_at("m", "flash", Outcome::Ok, T0 + DAY);
        }
        assert!(s.advice_at("m", T0 + DAY).hide_tools.is_empty());
        // corrupt file: start empty instead of failing
        fs::write(&path, "not json").unwrap();
        assert!(Scorecard::open(&path).unwrap().stats("m", "flash").is_none());
    }
}
