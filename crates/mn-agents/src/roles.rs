//! The role catalog (hard-coded objective contracts) and per-role
//! assignments: which agents fill a role, in which order, under which
//! conditions, budgets and privacy rules.
//!
//! Project rule: a role's objective is the same whichever model fills it.
//! The contract text is part of every brief for that role; only the agent
//! changes.

use crate::backend::{AgentKind, AgentRef, CostModel, RunMode, Vendor};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Chat,
    Planner,
    Coder,
    Reviewer,
    Researcher,
    Tester,
    Cad,
    Writer,
    Autocomplete,
    Quick,
    Vision,
    Embeddings,
}

impl Role {
    pub const ALL: [Role; 12] = [
        Role::Chat,
        Role::Planner,
        Role::Coder,
        Role::Reviewer,
        Role::Researcher,
        Role::Tester,
        Role::Cad,
        Role::Writer,
        Role::Autocomplete,
        Role::Quick,
        Role::Vision,
        Role::Embeddings,
    ];

    pub fn key(self) -> &'static str {
        self.spec().key
    }

    pub fn spec(self) -> &'static RoleSpec {
        CATALOG.iter().find(|s| s.role == self).expect("every role has a spec")
    }
}

impl fmt::Display for Role {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.key())
    }
}

impl FromStr for Role {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        let k = s.trim().to_ascii_lowercase();
        CATALOG.iter().find(|r| r.key == k || r.aliases.contains(&k.as_str())).map(|r| r.role).ok_or_else(|| format!("unknown role {s:?}"))
    }
}

/// Where a role's data may go. Ordered: a stricter class is greater.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Privacy {
    /// Cloud allowed (if the project's privacy policy allows cloud at all).
    #[default]
    Any,
    /// This computer or the user's own cluster nodes.
    Private,
    /// This computer only.
    LocalOnly,
}

/// What a role needs from an agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Needs {
    pub edit_files: bool,
    /// External agent CLIs can fill it (an agent run, not a streamed completion).
    pub agents_ok: bool,
    pub vision: bool,
    pub embeddings: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RoleSpec {
    pub role: Role,
    pub key: &'static str,
    pub label: &'static str,
    /// Extra names accepted in @mentions and files.
    pub aliases: &'static [&'static str],
    /// The objective, identical for every model that fills the role.
    pub objective: &'static str,
    /// What the output must look like.
    pub output: &'static str,
    pub mode: RunMode,
    pub needs: Needs,
    pub default_privacy: Privacy,
}

const N_TEXT: Needs = Needs { edit_files: false, agents_ok: true, vision: false, embeddings: false };
const N_EDIT: Needs = Needs { edit_files: true, agents_ok: true, vision: false, embeddings: false };
const N_STREAM: Needs = Needs { edit_files: false, agents_ok: false, vision: false, embeddings: false };

/// JSON schema of the reviewer's findings (also checked by [`parse_findings`]).
pub const FINDINGS_SCHEMA: &str = r#"{"verdict":"approve|changes_requested","summary":"one paragraph","findings":[{"severity":"blocker|major|minor|nit","file":"path/relative/to/project","line":12,"title":"short","detail":"what is wrong and why","suggestion":"how to fix"}]}"#;

pub static CATALOG: [RoleSpec; 12] = [
    RoleSpec {
        role: Role::Chat,
        key: "chat",
        label: "Chat",
        aliases: &[],
        objective: "Hold the conversation: answer the user's question about their project accurately, using the project's notes, files and tools when they help. Say when you are unsure; do not change files unless asked.",
        output: "Markdown prose. Cite project files as `path:line` when you rely on them.",
        mode: RunMode::ReadOnly,
        needs: N_TEXT,
        default_privacy: Privacy::Any,
    },
    RoleSpec {
        role: Role::Planner,
        key: "planner",
        label: "Planner",
        aliases: &["plan", "plans"],
        objective: "Turn the goal into a plan in the project's plans (use the plans tools): small ordered steps, each with an owner (ai/human/both), what done looks like, the context it needs, and risks. Hands-on work (soldering, flashing, measuring, buying) is the human's. Do not implement anything.",
        output: "Plan operations through the plans tools, then a short Markdown summary of the plan and open questions.",
        mode: RunMode::ReadOnly,
        needs: N_TEXT,
        default_privacy: Privacy::Any,
    },
    RoleSpec {
        role: Role::Coder,
        key: "coder",
        label: "Coder",
        aliases: &["code", "implement"],
        objective: "Implement the requested change in the project with the smallest correct diff. Follow the project's conventions, keep unrelated code untouched, add or update tests when the project has them, and run the project's checks if you can.",
        output: "File edits in the working tree, then a Markdown summary: what changed and why, files touched, checks run and their result, anything left undone.",
        mode: RunMode::Edit,
        needs: N_EDIT,
        default_privacy: Privacy::Any,
    },
    RoleSpec {
        role: Role::Reviewer,
        key: "reviewer",
        label: "Reviewer",
        aliases: &["review"],
        objective: "Review the given diff for correctness bugs, safety problems (hardware, privacy, security) and broken project rules. Report only real problems with evidence; no style nits unless asked. Do not edit files.",
        output: "Only a JSON object matching the findings schema (FINDINGS_SCHEMA), optionally in a ```json fence.",
        mode: RunMode::ReadOnly,
        needs: N_TEXT,
        default_privacy: Privacy::Any,
    },
    RoleSpec {
        role: Role::Researcher,
        key: "researcher",
        label: "Researcher",
        aliases: &["research"],
        objective: "Answer the question from the web, the wiki and the project's notes. Prefer primary sources (datasheets, standards, official docs). Every claim that is not common knowledge gets a citation. Say what you could not verify.",
        output: "Markdown answer with numbered citations [1] and a Sources list (URL or wiki/note path).",
        mode: RunMode::ReadOnly,
        needs: N_TEXT,
        default_privacy: Privacy::Any,
    },
    RoleSpec {
        role: Role::Tester,
        key: "tester",
        label: "Tester",
        aliases: &["test", "checks"],
        objective: "Run the project's checks (build, tests, linters) relevant to the change, interpret every failure, and say for each whether it is caused by the change, pre-existing, or flaky. Do not fix code unless asked.",
        output: "Markdown: checks run with pass/fail, then one entry per failure: cause, evidence (file:line, log excerpt), suggested fix.",
        mode: RunMode::ReadOnly,
        needs: N_TEXT,
        default_privacy: Privacy::Any,
    },
    RoleSpec {
        role: Role::Cad,
        key: "cad",
        label: "CAD",
        aliases: &["openscad", "scad"],
        objective: "Make the requested change to the project's OpenSCAD models: parametric, units in millimetres, existing parameters kept, printability (overhangs, wall thickness, tolerances) considered. The model must still render.",
        output: "Edits to .scad files, then a Markdown summary: parameters added/changed, dimensions, printing notes.",
        mode: RunMode::Edit,
        needs: N_EDIT,
        default_privacy: Privacy::Any,
    },
    RoleSpec {
        role: Role::Writer,
        key: "writer",
        label: "Writer",
        aliases: &["docs", "notes", "write"],
        objective: "Write or update the project's notes and documentation: accurate to the project as it is, concise, in the existing structure and voice. Do not touch code.",
        output: "Edits to Markdown notes/docs, then a one-paragraph summary of what was written.",
        mode: RunMode::Edit,
        needs: N_EDIT,
        default_privacy: Privacy::Any,
    },
    RoleSpec {
        role: Role::Autocomplete,
        key: "autocomplete",
        label: "Autocomplete",
        aliases: &["ghost", "complete"],
        objective: "Continue the text or code at the cursor with what the user most likely types next; nothing else.",
        output: "Only the inserted text, no explanation, no fences.",
        mode: RunMode::ReadOnly,
        needs: N_STREAM,
        default_privacy: Privacy::Private,
    },
    RoleSpec {
        role: Role::Quick,
        key: "quick",
        label: "Quick",
        aliases: &["router", "fast"],
        objective: "Give a short, direct answer (or a routing decision) as fast as possible. One or two sentences.",
        output: "Plain text, at most a few sentences.",
        mode: RunMode::ReadOnly,
        needs: N_STREAM,
        default_privacy: Privacy::Any,
    },
    RoleSpec {
        role: Role::Vision,
        key: "vision",
        label: "Vision",
        aliases: &["image", "images"],
        objective: "Describe and reason about the given images (boards, schematics, parts, screenshots): identify what is shown, read markings, and answer the question about them. Say what is unreadable.",
        output: "Markdown description and answer.",
        mode: RunMode::ReadOnly,
        needs: Needs { edit_files: false, agents_ok: false, vision: true, embeddings: false },
        default_privacy: Privacy::Any,
    },
    RoleSpec {
        role: Role::Embeddings,
        key: "embeddings",
        label: "Embeddings",
        aliases: &["embed"],
        objective: "Turn project text into vectors for search.",
        output: "Vectors.",
        mode: RunMode::ReadOnly,
        needs: Needs { edit_files: false, agents_ok: false, vision: false, embeddings: true },
        default_privacy: Privacy::Private,
    },
];

/// The contract text put in every brief for `role`.
pub fn contract(role: Role) -> String {
    let s = role.spec();
    let mut t = format!("Role: {}\nObjective: {}\nOutput: {}", s.label, s.objective, s.output);
    if role == Role::Reviewer {
        t.push_str("\nFindings schema: ");
        t.push_str(FINDINGS_SCHEMA);
    }
    t
}

// ------------------------------------------------------------- findings

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Blocker,
    Major,
    Minor,
    Nit,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Finding {
    pub severity: Severity,
    #[serde(default)]
    pub file: Option<String>,
    #[serde(default)]
    pub line: Option<u32>,
    pub title: String,
    #[serde(default)]
    pub detail: String,
    #[serde(default)]
    pub suggestion: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Approve,
    ChangesRequested,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Findings {
    pub verdict: Verdict,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub findings: Vec<Finding>,
}

impl Severity {
    pub fn label(self) -> &'static str {
        match self {
            Severity::Blocker => "blocker",
            Severity::Major => "major",
            Severity::Minor => "minor",
            Severity::Nit => "nit",
        }
    }
}

impl Findings {
    /// Readable Markdown for the chat (and for later briefs): verdict,
    /// summary, then one bullet per finding, most severe first.
    pub fn to_markdown(&self) -> String {
        let verdict = match self.verdict {
            Verdict::Approve => "Approved",
            Verdict::ChangesRequested => "Changes requested",
        };
        let mut t = format!("**{verdict}**");
        if !self.summary.trim().is_empty() {
            t.push_str(&format!(": {}", self.summary.trim()));
        }
        let mut list: Vec<&Finding> = self.findings.iter().collect();
        list.sort_by_key(|f| f.severity);
        for f in list {
            let loc = match (&f.file, f.line) {
                (Some(p), Some(l)) => format!(" `{p}:{l}`"),
                (Some(p), None) => format!(" `{p}`"),
                _ => String::new(),
            };
            t.push_str(&format!("\n- **{}**{loc} {}", f.severity.label(), f.title.trim()));
            if !f.detail.trim().is_empty() {
                t.push_str(&format!(" — {}", f.detail.trim()));
            }
            if !f.suggestion.trim().is_empty() {
                t.push_str(&format!(" Suggestion: {}", f.suggestion.trim()));
            }
        }
        t
    }
}

/// A reviewer run's findings, when its reply parses; other roles: `None`.
pub fn reviewer_findings(role: Option<Role>, text: &str) -> Option<Findings> {
    (role == Some(Role::Reviewer)).then(|| parse_findings(text).ok()).flatten()
}

/// The reviewer's output: bare JSON or the first ```json fence; tolerant of
/// prose around it. Severity words outside the schema map to the nearest.
pub fn parse_findings(text: &str) -> Result<Findings, String> {
    let candidates = {
        let mut c = Vec::new();
        if let Some(i) = text.find("```json") {
            let rest = &text[i + 7..];
            c.push(rest[..rest.find("```").unwrap_or(rest.len())].to_string());
        }
        if let (Some(a), Some(b)) = (text.find('{'), text.rfind('}')) {
            if a < b {
                c.push(text[a..=b].to_string());
            }
        }
        c
    };
    for c in candidates {
        let Ok(mut v) = serde_json::from_str::<serde_json::Value>(c.trim()) else { continue };
        if let Some(list) = v.get_mut("findings").and_then(|f| f.as_array_mut()) {
            for f in list.iter_mut() {
                let sev = f.get("severity").and_then(|s| s.as_str()).unwrap_or("minor").to_ascii_lowercase();
                let norm = match sev.as_str() {
                    "blocker" | "critical" | "high" | "error" => "blocker",
                    "major" | "medium" | "warning" => "major",
                    "nit" | "style" | "info" => "nit",
                    _ => "minor",
                };
                f["severity"] = norm.into();
            }
        }
        if let Some(verdict) = v.get("verdict").and_then(|x| x.as_str()) {
            let norm = if verdict.to_ascii_lowercase().starts_with("approve") { "approve" } else { "changes_requested" };
            v["verdict"] = norm.into();
        }
        if let Ok(f) = serde_json::from_value::<Findings>(v) {
            return Ok(f);
        }
    }
    Err("the reviewer did not return findings in the required JSON shape".into())
}

// ------------------------------------------------------------- assignments

/// When a candidate may be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Condition {
    /// Whenever the ones before it cannot be used, for any reason.
    #[default]
    Always,
    /// Only when an earlier candidate is out of quota or rate limited.
    OnLimit,
    /// Only when offline (or an earlier candidate failed to connect).
    Offline,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Candidate {
    pub agent: AgentRef,
    #[serde(default, skip_serializing_if = "is_always")]
    pub when: Condition,
}

fn is_always(c: &Condition) -> bool {
    *c == Condition::Always
}

impl Candidate {
    pub fn new(agent: &str) -> Self {
        Self { agent: agent.parse().expect("valid agent ref"), when: Condition::Always }
    }
    pub fn when(mut self, c: Condition) -> Self {
        self.when = c;
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct RoleBudget {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_usd_per_run: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_usd_per_day: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens_per_run: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct RoleAssignment {
    #[serde(default)]
    pub candidates: Vec<Candidate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget: Option<RoleBudget>,
    /// Stricter than the role's default only; a looser value is ignored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub privacy: Option<Privacy>,
    /// Must come from a different vendor than the agent that did the work
    /// (the coder of the diff under review).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub second_opinion: bool,
}

impl RoleAssignment {
    pub fn of(list: &[&str]) -> Self {
        Self { candidates: list.iter().map(|a| Candidate::new(a)).collect(), ..Default::default() }
    }

    /// The privacy class this role runs under: the role default or the
    /// assignment, whichever is stricter.
    pub fn privacy(&self, role: Role) -> Privacy {
        self.privacy.unwrap_or_default().max(role.spec().default_privacy)
    }
}

pub const VERSION: u32 = 2;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RoleAssignments {
    pub version: u32,
    /// Preset this was made from (informational; edits keep it until changed).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preset: Option<String>,
    #[serde(default)]
    pub roles: std::collections::BTreeMap<Role, RoleAssignment>,
}

impl Default for RoleAssignments {
    fn default() -> Self {
        crate::presets::preset("local-first").expect("built-in preset")
    }
}

impl RoleAssignments {
    pub fn get(&self, role: Role) -> RoleAssignment {
        self.roles.get(&role).cloned().unwrap_or_default()
    }

    /// Project roles over global defaults: a role set in the project replaces
    /// the global one entirely (no merging of candidate lists).
    pub fn layered(global: &RoleAssignments, project: Option<&RoleAssignments>) -> RoleAssignments {
        let mut out = global.clone();
        if let Some(p) = project {
            for (r, a) in &p.roles {
                out.roles.insert(*r, a.clone());
            }
            if p.preset.is_some() {
                out.preset = p.preset.clone();
            }
        }
        out
    }

    /// Problems worth showing in the role matrix (not errors: routing copes).
    pub fn warnings(&self) -> Vec<String> {
        let mut w = Vec::new();
        for role in Role::ALL {
            let a = self.get(role);
            if a.candidates.is_empty() {
                w.push(format!("{}: no agent assigned", role.spec().label));
                continue;
            }
            let p = a.privacy(role);
            if p > Privacy::Any && a.candidates.iter().all(|c| c.agent.kind != AgentKind::Builtin) {
                w.push(format!("{}: only cloud agents are listed, but the role is {}; it will never run", role.spec().label, privacy_label(p)));
            }
            if !role.spec().needs.agents_ok && a.candidates.iter().any(|c| c.agent.kind != AgentKind::Builtin) {
                w.push(format!("{}: agent CLIs cannot fill this role and are skipped", role.spec().label));
            }
            if a.second_opinion && a.candidates.len() < 2 {
                w.push(format!("{}: second opinion needs candidates from at least two vendors", role.spec().label));
            }
        }
        w
    }
}

pub fn privacy_label(p: Privacy) -> &'static str {
    match p {
        Privacy::Any => "cloud allowed",
        Privacy::Private => "private (this computer or your cluster)",
        Privacy::LocalOnly => "local only",
    }
}

/// Cost order for "cheapest": local < free tier < subscription < API.
pub fn cost_rank(c: CostModel) -> u8 {
    match c {
        CostModel::Local => 0,
        CostModel::FreeTier => 1,
        CostModel::Subscription => 2,
        CostModel::Api => 3,
    }
}

/// Vendor of an agent: the model's vendor when a model is named (agy can
/// run Claude models), else the backend's.
pub fn vendor_of(agent: &AgentRef) -> Vendor {
    if let Some(m) = agent.model.as_deref().filter(|m| !m.starts_with('@')) {
        let v = Vendor::of_model(m);
        if v != Vendor::Other || agent.kind == AgentKind::Builtin {
            return v;
        }
    }
    match agent.kind {
        AgentKind::ClaudeCode => Vendor::Anthropic,
        AgentKind::Antigravity => Vendor::Google,
        AgentKind::Codex => Vendor::OpenAi,
        AgentKind::Builtin | AgentKind::Custom => Vendor::Other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_is_complete_and_unique() {
        assert_eq!(CATALOG.len(), Role::ALL.len());
        for r in Role::ALL {
            assert_eq!(r.spec().role, r);
            assert_eq!(r.key().parse::<Role>().unwrap(), r);
            assert!(!r.spec().objective.is_empty() && !r.spec().output.is_empty());
            let json = serde_json::to_string(&r).unwrap();
            assert_eq!(json, format!("\"{}\"", r.key()));
        }
        let mut names: Vec<&str> = CATALOG.iter().flat_map(|s| std::iter::once(s.key).chain(s.aliases.iter().copied())).collect();
        let n = names.len();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), n, "role names and aliases are unique");
        assert_eq!("Review".parse::<Role>().unwrap(), Role::Reviewer);
        assert!("boss".parse::<Role>().is_err());
    }

    #[test]
    fn contracts_do_not_depend_on_the_agent() {
        let c = contract(Role::Reviewer);
        assert!(c.contains("Findings schema") && c.contains("\"verdict\""));
        assert!(contract(Role::Coder).contains("smallest correct diff"));
    }

    #[test]
    fn findings_parse_tolerantly() {
        let text = "Here you go:\n```json\n{\"verdict\":\"Changes requested\",\"summary\":\"one bug\",\"findings\":[{\"severity\":\"HIGH\",\"file\":\"src/a.rs\",\"line\":3,\"title\":\"off by one\",\"detail\":\"…\"}]}\n```\nthanks";
        let f = parse_findings(text).unwrap();
        assert_eq!(f.verdict, Verdict::ChangesRequested);
        assert_eq!(f.findings[0].severity, Severity::Blocker);
        assert_eq!(f.findings[0].line, Some(3));
        let f = parse_findings(r#"{"verdict":"approve","findings":[]}"#).unwrap();
        assert_eq!(f.verdict, Verdict::Approve);
        assert!(parse_findings("looks good to me").is_err());
        assert!(parse_findings(r#"{"findings":[{"title":1}]}"#).is_err());
        let schema = parse_findings(FINDINGS_SCHEMA).unwrap();
        assert_eq!(schema.findings.len(), 1);
    }

    #[test]
    fn privacy_is_never_looser_than_the_role_default() {
        let a = RoleAssignment { privacy: Some(Privacy::Any), ..Default::default() };
        assert_eq!(a.privacy(Role::Embeddings), Privacy::Private);
        let a = RoleAssignment { privacy: Some(Privacy::LocalOnly), ..Default::default() };
        assert_eq!(a.privacy(Role::Chat), Privacy::LocalOnly);
    }

    #[test]
    fn vendors_of_agents() {
        assert_eq!(vendor_of(&"antigravity".parse().unwrap()), Vendor::Google);
        assert_eq!(vendor_of(&"antigravity:claude-sonnet-5-5-high".parse().unwrap()), Vendor::Anthropic);
        assert_eq!(vendor_of(&"claude-code:opus".parse().unwrap()), Vendor::Anthropic);
        assert_eq!(vendor_of(&"codex".parse().unwrap()), Vendor::OpenAi);
        assert_eq!(vendor_of(&"model:engine/qwen3.5-9b".parse().unwrap()), Vendor::OpenWeights);
    }

    #[test]
    fn layering_replaces_whole_roles() {
        let mut g = RoleAssignments { version: VERSION, preset: None, roles: Default::default() };
        g.roles.insert(Role::Coder, RoleAssignment::of(&["claude-code", "antigravity"]));
        g.roles.insert(Role::Chat, RoleAssignment::of(&["model:@local"]));
        let mut p = RoleAssignments { version: VERSION, preset: Some("x".into()), roles: Default::default() };
        p.roles.insert(Role::Coder, RoleAssignment::of(&["codex"]));
        let l = RoleAssignments::layered(&g, Some(&p));
        assert_eq!(l.get(Role::Coder), RoleAssignment::of(&["codex"]));
        assert_eq!(l.get(Role::Chat), RoleAssignment::of(&["model:@local"]));
        assert_eq!(l.preset.as_deref(), Some("x"));
        assert_eq!(RoleAssignments::layered(&g, None), g);
    }

    #[test]
    fn warnings_flag_impossible_roles() {
        let mut a = RoleAssignments { version: VERSION, preset: None, roles: Default::default() };
        a.roles.insert(Role::Autocomplete, RoleAssignment::of(&["claude-code"]));
        a.roles.insert(Role::Reviewer, RoleAssignment { second_opinion: true, ..RoleAssignment::of(&["antigravity"]) });
        let w = a.warnings().join("\n");
        assert!(w.contains("Autocomplete: only cloud agents"), "{w}");
        assert!(w.contains("Autocomplete: agent CLIs cannot fill"), "{w}");
        assert!(w.contains("Reviewer: second opinion"), "{w}");
        assert!(w.contains("Chat: no agent assigned"), "{w}");
    }
}
