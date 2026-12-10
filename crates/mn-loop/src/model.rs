//! The model interface. The engine never talks to a model directly: it builds
//! a [`StepRequest`] (one small job, a constrained output) and the caller's
//! [`Model`] answers it. Sync on purpose; an async client adapts with
//! `block_on` or a channel.

use serde::{Deserialize, Serialize};

use crate::objective::ObjectiveId;
pub use mn_tune::Tier;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChatRole {
    System,
    User,
    Assistant,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Msg {
    pub role: ChatRole,
    pub content: String,
}

impl Msg {
    pub fn system(text: impl Into<String>) -> Self {
        Msg { role: ChatRole::System, content: text.into() }
    }
    pub fn user(text: impl Into<String>) -> Self {
        Msg { role: ChatRole::User, content: text.into() }
    }
}

/// The synthetic role a step is played in. The same model plays every role;
/// the role only selects the hard-coded prompt and is passed along so the
/// caller can log it, pick a slot, or route a role to another model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepRole {
    Planner,
    Worker,
    Editor,
    Chooser,
    Critic,
    Proposer,
    Skeptic,
    Judge,
    Restater,
    Scratchpad,
    Answerer,
    Extractor,
    Writer,
    /// The paid tier in a sweep's cleanup stage (review of the local fixes,
    /// attempts at the issues the local model could not fix). Routing
    /// metadata only: the step's contract is the same as for the local model.
    Cleanup,
}

impl StepRole {
    pub fn as_str(self) -> &'static str {
        match self {
            StepRole::Planner => "planner",
            StepRole::Worker => "worker",
            StepRole::Editor => "editor",
            StepRole::Chooser => "chooser",
            StepRole::Critic => "critic",
            StepRole::Proposer => "proposer",
            StepRole::Skeptic => "skeptic",
            StepRole::Judge => "judge",
            StepRole::Restater => "restater",
            StepRole::Scratchpad => "scratchpad",
            StepRole::Answerer => "answerer",
            StepRole::Extractor => "extractor",
            StepRole::Writer => "writer",
            StepRole::Cleanup => "cleanup",
        }
    }
}

/// One model call: one job, a short output.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StepRequest {
    pub role: StepRole,
    /// Which contract this call works towards (for logs and scripted replies).
    pub objective: ObjectiveId,
    pub messages: Vec<Msg>,
    /// llama.cpp GBNF grammar constraining the reply. llama-server refuses a
    /// request with both `grammar` and native `tools`; the engine never sends
    /// tools to the model (tools are called by code), so pass this as `grammar`.
    pub grammar: Option<String>,
    pub max_tokens: u32,
    pub temperature: f32,
    pub stop: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct StepReply {
    pub text: String,
    /// Real counts from the server when known; estimated otherwise.
    #[serde(default)]
    pub prompt_tokens: Option<u32>,
    #[serde(default)]
    pub completion_tokens: Option<u32>,
}

impl StepReply {
    pub fn text(text: impl Into<String>) -> Self {
        StepReply { text: text.into(), ..Default::default() }
    }
}

/// The small model the run drives.
pub trait Model {
    fn complete(&self, req: StepRequest) -> Result<StepReply, String>;
}

/// Hands one stuck step (never the whole run) to a bigger tier. The caller
/// decides what "bigger" means (local 9B, cloud, ...) and may refuse with `Err`.
pub trait Escalator {
    fn complete(&self, tier: Tier, req: StepRequest, why: &str) -> Result<StepReply, String>;
}

/// What the engine knows about the model: its size class and whether its
/// server enforces GBNF grammars.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelProfile {
    pub name: String,
    pub tier: Tier,
    /// The server accepts a `grammar` (llama.cpp). Cloud APIs: false.
    pub grammar: bool,
}

impl ModelProfile {
    pub fn new(name: impl Into<String>, tier: Tier, grammar: bool) -> Self {
        ModelProfile { name: name.into(), tier, grammar }
    }

    /// Guess the tier from a model or GGUF file name: ≤ 4B Tiny, ≤ 14B Small,
    /// bigger Large; well-known hosted names are Cloud (no grammar).
    pub fn from_name(name: &str) -> Self {
        let lower = name.to_lowercase();
        let cloud = ["claude", "gpt-4", "gpt-5", "gemini", "o3", "o4-", "sonnet", "opus", "haiku"].iter().any(|c| lower.contains(c));
        if cloud {
            return ModelProfile::new(name, Tier::Cloud, false);
        }
        let tier = match mn_tune::profile::param_billions(name) {
            Some(b) if b <= 4.5 => Tier::Tiny,
            Some(b) if b <= 14.5 => Tier::Small,
            Some(_) => Tier::Large,
            None if lower.contains("e2b") || lower.contains("e4b") => Tier::Tiny,
            None => Tier::Small,
        };
        ModelProfile::new(name, tier, true)
    }
}
