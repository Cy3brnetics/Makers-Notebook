//! What every agent backend has in common: identity, capabilities, how a run
//! is launched, how its output is parsed, how its availability is checked.

use crate::detect::{Detection, Probe};
use crate::event::StreamParser;
use mn_workflow::delegate::AgentClass;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::path::PathBuf;
use std::str::FromStr;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentKind {
    /// A model in the app's pool (local engine, cluster node, API provider),
    /// run by the app's own chat service and tool gateway.
    Builtin,
    ClaudeCode,
    Antigravity,
    Codex,
    /// A command-line tool the user set up in Settings -> Providers
    /// ("Custom CLI"): always named by its instance (`custom@<id>`).
    Custom,
}

impl AgentKind {
    pub const EXTERNAL: [AgentKind; 3] = [AgentKind::ClaudeCode, AgentKind::Antigravity, AgentKind::Codex];

    /// Stable key, also the prefix in an [`AgentRef`] string.
    pub fn key(self) -> &'static str {
        match self {
            AgentKind::Builtin => "model",
            AgentKind::ClaudeCode => "claude-code",
            AgentKind::Antigravity => "antigravity",
            AgentKind::Codex => "codex",
            AgentKind::Custom => "custom",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            AgentKind::Builtin => "Built-in model",
            AgentKind::ClaudeCode => "Claude Code",
            AgentKind::Antigravity => "Antigravity",
            AgentKind::Codex => "Codex",
            AgentKind::Custom => "Custom CLI",
        }
    }
}

/// Who trains the model: the "second opinion" rule wants a different one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Vendor {
    Anthropic,
    Google,
    OpenAi,
    /// Open-weights model family (Qwen, Llama, Gemma, Mistral, ...).
    OpenWeights,
    Other,
}

impl Vendor {
    /// Guess from a model id: `claude-sonnet-5-5` → Anthropic, `lmstudio/qwen3.5-9b` → open weights.
    pub fn of_model(model: &str) -> Vendor {
        let m = model.to_ascii_lowercase();
        let last = m.rsplit('/').next().unwrap_or(&m);
        if last.contains("claude") || ["opus", "sonnet", "haiku", "fable"].iter().any(|k| last.starts_with(k)) {
            Vendor::Anthropic
        } else if last.starts_with("gemma") {
            Vendor::OpenWeights
        } else if last.contains("gemini") {
            Vendor::Google
        } else if last.starts_with("gpt-oss") {
            Vendor::OpenWeights
        } else if last.starts_with("gpt") || last.starts_with("o3") || last.starts_with("o4") || last.starts_with("codex") {
            Vendor::OpenAi
        } else if ["qwen", "llama", "mistral", "mixtral", "phi", "deepseek", "granite", "smollm", "olmo", "glm", "kimi"].iter().any(|k| last.contains(k)) {
            Vendor::OpenWeights
        } else {
            Vendor::Other
        }
    }
}

/// One agent the user can pick: a backend plus (optionally) a model.
///
/// Written as a string in `roles.json` and in the UI: `claude-code`,
/// `claude-code:opus`, `antigravity:gemini-4-argon-high`, `codex`,
/// `model:lmstudio/qwen3.5-9b`. A provider instance from Settings ->
/// Providers is named with `@`: `claude-code@claude-work`,
/// `claude-code@claude-work:opus`, `custom@opencode`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct AgentRef {
    pub kind: AgentKind,
    /// For `Builtin` the pool's model ref (required); for the CLIs an
    /// optional `--model` value.
    pub model: Option<String>,
    /// A provider instance id (Settings -> Providers); `None` is the kind's
    /// default instance.
    pub instance: Option<String>,
}

impl AgentRef {
    pub fn builtin(model: impl Into<String>) -> Self {
        Self { kind: AgentKind::Builtin, model: Some(model.into()), instance: None }
    }
    pub fn external(kind: AgentKind, model: Option<&str>) -> Self {
        Self { kind, model: model.map(str::to_string), instance: None }
    }
    /// One provider instance of `kind`.
    pub fn instance(kind: AgentKind, id: &str, model: Option<&str>) -> Self {
        Self { kind, model: model.map(str::to_string), instance: Some(id.to_string()) }
    }
    /// Key for quota bookkeeping: the account, not the model. Each instance
    /// is its own account ("Claude Work" has its own limits).
    pub fn quota_key(&self) -> String {
        match (self.kind, &self.instance) {
            (AgentKind::Builtin, _) => self.to_string(),
            (k, Some(i)) => format!("{}@{i}", k.key()),
            (k, None) => k.key().to_string(),
        }
    }
}

/// A provider instance id: lower-case letters, digits, `-` and `_`.
pub fn valid_instance_id(s: &str) -> bool {
    !s.is_empty() && s.len() <= 64 && !s.starts_with('-') && s.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
}

impl fmt::Display for AgentRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.kind.key())?;
        if let Some(i) = &self.instance {
            write!(f, "@{i}")?;
        }
        match &self.model {
            Some(m) => write!(f, ":{m}"),
            None => Ok(()),
        }
    }
}

impl FromStr for AgentRef {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        let s = s.trim();
        let (head, model) = match s.split_once(':') {
            Some((h, m)) => (h, Some(m.trim())),
            None => (s, None),
        };
        let (head, instance) = match head.split_once('@') {
            Some((h, i)) => (h, Some(i)),
            None => (head, None),
        };
        let kind = match head {
            "model" => AgentKind::Builtin,
            "custom" => AgentKind::Custom,
            "claude-code" | "claude" => AgentKind::ClaudeCode,
            "antigravity" | "agy" => AgentKind::Antigravity,
            "codex" => AgentKind::Codex,
            _ => return Err(format!("unknown agent {s:?}")),
        };
        let model = model.filter(|m| !m.is_empty()).map(str::to_string);
        if let Some(m) = &model {
            if m.len() > 160 || m.starts_with('-') || m.chars().any(|c| c.is_control() || c.is_whitespace()) {
                return Err(format!("not a model name: {m:?}"));
            }
        }
        if kind == AgentKind::Builtin && model.is_none() {
            return Err("a built-in agent needs a model: model:<ref>".into());
        }
        if let Some(i) = instance {
            if kind == AgentKind::Builtin || !valid_instance_id(i) {
                return Err(format!("not a provider instance: {s:?}"));
            }
        }
        if kind == AgentKind::Custom && instance.is_none() {
            return Err("a custom CLI is named by its instance: custom@<id>".into());
        }
        Ok(AgentRef { kind, model, instance: instance.map(str::to_string) })
    }
}

impl Serialize for AgentRef {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for AgentRef {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        s.parse().map_err(serde::de::Error::custom)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CostModel {
    /// Runs on the user's hardware: free per call.
    Local,
    /// Included in a subscription, with usage limits (Claude Pro/Max, ChatGPT plans).
    Subscription,
    /// A free tier with a quota (Antigravity personal).
    FreeTier,
    /// Billed per token.
    Api,
}

/// How the app's MCP bridge (its tools, behind the gateway) reaches the agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum McpSupport {
    /// The app's gateway is the agent's tool layer.
    Native,
    /// A flag per run (`--mcp-config`, `-c mcp_servers.*`).
    PerRun,
    /// Only by changing the CLI's own saved config (`agy mcp add`): the user
    /// opts in once; the app never edits it silently.
    GlobalConfig,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunMode {
    /// Read and answer; no file edits, no shell side effects.
    ReadOnly,
    /// May edit files in the working directory.
    Edit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "approval")]
pub enum Approval {
    /// Anything outside the allow-list goes to the app's approval prompt when
    /// the backend can route it there; otherwise it is refused.
    Ask,
    /// Bypass every permission check and sandbox. Only with `confirmed`, which
    /// the UI sets per run after showing a red warning; never stored.
    Unrestricted { confirmed: bool },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Capabilities {
    pub can_edit_files: bool,
    pub can_run_shell: bool,
    pub mcp: McpSupport,
    pub cost: CostModel,
    /// Sandboxes the backend offers (labels for the UI).
    pub sandboxes: Vec<String>,
    /// Approval modes it can honour (`ask` via the app, plan, accept-edits, ...).
    pub approval_modes: Vec<String>,
    pub context_tokens: Option<u32>,
    /// Permission requests can be answered by the app's approval prompt.
    pub routes_approvals: bool,
    pub vision: bool,
    pub resumable: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BackendInfo {
    pub kind: AgentKind,
    pub label: String,
    /// Executable name looked up on PATH (empty for built-in).
    pub program: String,
    /// Default vendor (a CLI may run other vendors' models: agy runs Claude too).
    pub vendor: Vendor,
    pub class: AgentClass,
    pub caps: Capabilities,
    /// Models the CLI is known to accept (detect() refreshes this when the CLI can list them).
    pub models: Vec<String>,
    pub notes: Vec<String>,
}

/// The app's MCP bridge (`mn-mcp-server --endpoint FILE`).
pub type McpBridge = mn_claude::args::McpBridge;

/// Everything needed to start one run. Built by the lead from the chat turn,
/// the role, the project settings and the guard's verdict.
#[derive(Debug, Clone, PartialEq)]
pub struct RunRequest {
    /// The brief (already through the guard). Never passed where it could be read as a flag.
    pub prompt: String,
    /// Project root or a worktree/snapshot of it.
    pub cwd: PathBuf,
    pub model: Option<String>,
    pub mode: RunMode,
    pub approval: Approval,
    pub bridge: Option<McpBridge>,
    pub max_turns: Option<u32>,
    pub max_usd: Option<f64>,
    /// Continue an earlier session of the same backend.
    pub resume: Option<String>,
    /// Claude Code only: the privacy firewall's settings file (`--settings`).
    pub settings: Option<String>,
    /// Claude Code only: extra permission rules (`Bash(cargo test:*)`).
    pub allow: Vec<String>,
    /// Wall-clock limit for the CLIs that take one.
    pub timeout_secs: Option<u32>,
}

impl RunRequest {
    pub fn new(prompt: impl Into<String>, cwd: impl Into<PathBuf>, mode: RunMode) -> Self {
        Self {
            prompt: prompt.into(),
            cwd: cwd.into(),
            model: None,
            mode,
            approval: Approval::Ask,
            bridge: None,
            max_turns: None,
            max_usd: None,
            resume: None,
            settings: None,
            allow: Vec::new(),
            timeout_secs: None,
        }
    }

    /// True when the run would bypass the CLI's permission checks/sandbox.
    pub fn unrestricted(&self) -> Result<bool, String> {
        match self.approval {
            Approval::Ask => Ok(false),
            Approval::Unrestricted { confirmed: true } => Ok(true),
            Approval::Unrestricted { confirmed: false } => Err("an unrestricted run needs the user's confirmation for this run".into()),
        }
    }
}

/// How to start a process. Never through a shell.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Invocation {
    /// Program name; the runner resolves it with [`crate::detect::find_program`].
    pub program: String,
    pub args: Vec<String>,
    /// Written to stdin, then stdin is closed.
    pub stdin: Option<String>,
    pub cwd: PathBuf,
    /// Variables to set on top of the scrubbed environment.
    pub env: Vec<(String, String)>,
    /// Things the user should know before it runs (shown on the run card).
    pub warnings: Vec<String>,
    /// Bypasses permissions/sandbox (the UI shows it red).
    pub unrestricted: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "launch", rename_all = "snake_case")]
pub enum Launch {
    /// Run by the app's chat service with this pool model ref.
    InProcess { model_ref: String },
    Process(Invocation),
}

pub trait AgentBackend: Send + Sync {
    fn kind(&self) -> AgentKind;
    fn info(&self) -> BackendInfo;
    /// Zero-cost availability check (version, login state, model list).
    fn detect(&self, probe: &dyn Probe) -> Detection;
    fn launch(&self, req: &RunRequest) -> Result<Launch, String>;
    /// Parser for one run; `root` makes reported file paths project-relative.
    fn parser(&self, root: &std::path::Path) -> Box<dyn StreamParser>;
}

/// The backend for a kind. Built-in needs the pool's model list for
/// metadata, so it is created by the caller ([`crate::builtin::Builtin`]).
pub fn external(kind: AgentKind) -> Option<Box<dyn AgentBackend>> {
    match kind {
        AgentKind::ClaudeCode => Some(Box::new(crate::claude::ClaudeCode)),
        AgentKind::Antigravity => Some(Box::new(crate::antigravity::Antigravity)),
        AgentKind::Codex => Some(Box::new(crate::codex::Codex)),
        // Built from its Settings -> Providers entry: [`crate::custom::CustomCli`].
        AgentKind::Builtin | AgentKind::Custom => None,
    }
}

/// A model value a CLI may receive after `--model`.
pub fn valid_model(s: &str) -> bool {
    mn_claude::args::valid_model(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agent_ref_round_trips() {
        for s in ["claude-code", "claude-code:opus", "antigravity:gemini-4-argon-high", "codex", "model:lmstudio/qwen3.5-9b", "model:engine/qwen3.5-9b:q4"] {
            let r: AgentRef = s.parse().unwrap();
            assert_eq!(r.to_string(), s);
            let j = serde_json::to_string(&r).unwrap();
            assert_eq!(serde_json::from_str::<AgentRef>(&j).unwrap(), r);
        }
        assert_eq!("agy".parse::<AgentRef>().unwrap().kind, AgentKind::Antigravity);
        for bad in ["model", "model:", "gpt", "codex:--yolo", "codex:a b", ""] {
            assert!(bad.parse::<AgentRef>().is_err(), "{bad}");
        }
        assert_eq!("antigravity:gemini-4-argon-high".parse::<AgentRef>().unwrap().quota_key(), "antigravity");
    }

    #[test]
    fn instance_refs_round_trip() {
        for s in ["claude-code@claude-work", "claude-code@claude-work:opus", "custom@opencode", "custom@opencode:qwen3", "codex@team_2"] {
            let r: AgentRef = s.parse().unwrap();
            assert_eq!(r.to_string(), s);
        }
        let r: AgentRef = "claude-code@claude-work:opus".parse().unwrap();
        assert_eq!((r.kind, r.instance.as_deref(), r.model.as_deref()), (AgentKind::ClaudeCode, Some("claude-work"), Some("opus")));
        // Each instance is its own account for quota bookkeeping.
        assert_eq!(r.quota_key(), "claude-code@claude-work");
        assert_eq!("custom@opencode".parse::<AgentRef>().unwrap().kind, AgentKind::Custom);
        for bad in ["custom", "custom:x", "claude-code@", "claude-code@a b", "claude-code@-x", "model@x:engine/q", "codex@x/y"] {
            assert!(bad.parse::<AgentRef>().is_err(), "{bad}");
        }
    }

    #[test]
    fn vendors_from_model_names() {
        assert_eq!(Vendor::of_model("claude-sonnet-5-5"), Vendor::Anthropic);
        assert_eq!(Vendor::of_model("opus"), Vendor::Anthropic);
        assert_eq!(Vendor::of_model("gemini-4-argon-high"), Vendor::Google);
        assert_eq!(Vendor::of_model("lmstudio/gemma-3-4b"), Vendor::OpenWeights);
        assert_eq!(Vendor::of_model("gpt-5-codex"), Vendor::OpenAi);
        assert_eq!(Vendor::of_model("gpt-oss-120b-medium"), Vendor::OpenWeights);
        assert_eq!(Vendor::of_model("engine/qwen3.5-9b"), Vendor::OpenWeights);
        assert_eq!(Vendor::of_model("mystery"), Vendor::Other);
    }

    #[test]
    fn unrestricted_needs_confirmation() {
        let mut r = RunRequest::new("x", "/p", RunMode::Edit);
        assert_eq!(r.unrestricted(), Ok(false));
        r.approval = Approval::Unrestricted { confirmed: false };
        assert!(r.unrestricted().is_err());
        r.approval = Approval::Unrestricted { confirmed: true };
        assert_eq!(r.unrestricted(), Ok(true));
    }
}
