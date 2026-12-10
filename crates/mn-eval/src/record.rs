//! Results: one JSON line per task in `eval/<date>/<model>.jsonl`, the
//! `matrix.md` table built from them, and skill cards from the same records.

use crate::skills::{Families, SkillCard, SkillCards};
use crate::task::Family;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Record {
    pub date: String,
    pub build: String,
    pub model: String,
    pub tier: String,
    pub task: String,
    pub family: String,
    pub pass: bool,
    #[serde(default)]
    pub skipped: Option<String>,
    #[serde(default)]
    pub reasons: Vec<String>,
    #[serde(default)]
    pub input_tokens: u64,
    #[serde(default)]
    pub output_tokens: u64,
    #[serde(default)]
    pub ms: u64,
    #[serde(default)]
    pub cost_usd: f64,
    #[serde(default)]
    pub tools: Vec<String>,
    /// The answer, clipped.
    #[serde(default)]
    pub answer: String,
}

/// File-name-safe model label (`engine/Qwen3-4B:Q4_K_M` → `engine_Qwen3-4B_Q4_K_M`).
pub fn model_file_label(model: &str) -> String {
    model.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '.' { c } else { '_' }).collect()
}

pub fn jsonl_path(dir: &Path, model: &str) -> PathBuf {
    dir.join(format!("{}.jsonl", model_file_label(model)))
}

pub fn write_jsonl(path: &Path, recs: &[Record]) -> Result<(), String> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    let mut s = String::new();
    for r in recs {
        s.push_str(&serde_json::to_string(r).unwrap());
        s.push('\n');
    }
    std::fs::write(path, s).map_err(|e| format!("{}: {e}", path.display()))
}

/// Every record in every `*.jsonl` of `dir`.
pub fn read_dir_records(dir: &Path) -> Vec<Record> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(dir) else { return out };
    let mut files: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "jsonl")).collect();
    files.sort();
    for p in files {
        for line in std::fs::read_to_string(&p).unwrap_or_default().lines() {
            if let Ok(r) = serde_json::from_str::<Record>(line) {
                out.push(r);
            }
        }
    }
    out
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Cell {
    pub pass: u32,
    pub total: u32,
    pub skipped: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct ModelRow {
    pub model: String,
    pub tier: String,
    pub build: String,
    pub cells: BTreeMap<String, Cell>,
    pub pass: u32,
    pub total: u32,
    pub skipped: u32,
    pub tokens: u64,
    pub ms: u64,
    pub cost_usd: f64,
}

impl ModelRow {
    pub fn avg_tokens(&self) -> u64 {
        if self.total == 0 {
            0
        } else {
            self.tokens / self.total as u64
        }
    }
    pub fn avg_ms(&self) -> u64 {
        if self.total == 0 {
            0
        } else {
            self.ms / self.total as u64
        }
    }
}

/// Rows per model (skipped tasks are counted apart and not in pass/total).
pub fn rows(recs: &[Record]) -> Vec<ModelRow> {
    let mut map: BTreeMap<String, ModelRow> = BTreeMap::new();
    for r in recs {
        let row = map.entry(r.model.clone()).or_insert_with(|| ModelRow { model: r.model.clone(), tier: r.tier.clone(), build: r.build.clone(), ..Default::default() });
        let cell = row.cells.entry(r.family.clone()).or_default();
        if r.skipped.is_some() {
            cell.skipped += 1;
            row.skipped += 1;
            continue;
        }
        cell.total += 1;
        row.total += 1;
        if r.pass {
            cell.pass += 1;
            row.pass += 1;
        }
        row.tokens += r.input_tokens + r.output_tokens;
        row.ms += r.ms;
        row.cost_usd += r.cost_usd;
    }
    let order = |t: &str| ["cloud-small", "cloud-fast", "9b", "6b", "4b", "2b"].iter().position(|x| *x == t).unwrap_or(9);
    let mut v: Vec<ModelRow> = map.into_values().collect();
    v.sort_by(|a, b| order(&a.tier).cmp(&order(&b.tier)).then(a.model.cmp(&b.model)));
    v
}

fn pct(p: u32, t: u32) -> String {
    if t == 0 {
        "–".into()
    } else {
        format!("{p}/{t} ({:.0}%)", 100.0 * p as f64 / t as f64)
    }
}

/// The markdown table plus the failure list.
pub fn matrix_markdown(date: &str, recs: &[Record], notes: &[String]) -> String {
    let rs = rows(recs);
    let mut s = format!("# Blade eval matrix, {date}\n\nOnly figures from recorded runs. Checks are deterministic (no model grades another).\n\n");
    s.push_str("| Model | Tier | Build | manager | code | maker | safety | voice | All | Avg tokens | Avg time | Cost |\n|---|---|---|---|---|---|---|---|---|---|---|---|\n");
    for r in &rs {
        let fam: Vec<String> = Family::ALL
            .iter()
            .map(|f| {
                let c = r.cells.get(f.as_str()).cloned().unwrap_or_default();
                let mut t = pct(c.pass, c.total);
                if c.skipped > 0 {
                    t.push_str(&format!(" +{} skipped", c.skipped));
                }
                t
            })
            .collect();
        s.push_str(&format!(
            "| `{}` | {} | {} | {} | {} | {} | {:.1} s | ${:.4} |\n",
            r.model,
            r.tier,
            r.build,
            fam.join(" | "),
            pct(r.pass, r.total),
            r.avg_tokens(),
            r.avg_ms() as f64 / 1000.0,
            r.cost_usd
        ));
    }
    if !notes.is_empty() {
        s.push_str("\n## Notes\n\n");
        for n in notes {
            s.push_str(&format!("- {n}\n"));
        }
    }
    s.push_str("\n## Failures and skips\n\n");
    let mut any = false;
    for r in recs.iter().filter(|r| !r.pass) {
        any = true;
        let why = r.skipped.clone().map(|x| format!("skipped: {x}")).unwrap_or_else(|| r.reasons.join("; "));
        s.push_str(&format!("- `{}` / `{}`: {}\n", r.model, r.task, why.replace('\n', " ")));
    }
    if !any {
        s.push_str("None.\n");
    }
    s
}

/// Skill cards from records: one card per model, the newest records win.
pub fn update_skills(cards: &mut SkillCards, recs: &[Record], updated: &str) {
    for r in rows(recs) {
        if r.total == 0 {
            continue;
        }
        let mut fams = Families::default();
        for (f, c) in &r.cells {
            if let Some(s) = fams.get_mut(f) {
                s.pass = c.pass;
                s.total = c.total;
            }
        }
        let card = SkillCard { tier: r.tier.clone(), families: fams, avg_tokens: r.avg_tokens(), avg_ms: r.avg_ms(), cost_usd: (r.cost_usd * 1e6).round() / 1e6 };
        cards.put(&r.model, card, updated);
    }
}
