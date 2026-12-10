//! The environment an agent process gets.
//!
//! Starts from `mn_pty::env::scrub` (drops a parent Claude session's
//! variables), then also drops other agent CLIs' session markers and the API
//! keys of vendors other than the one being run: an agent that can run shell
//! commands can read its environment, and a Gemini run has no business with
//! the user's OpenAI key.

use crate::backend::AgentKind;
use std::ffi::{OsStr, OsString};

/// Session markers of agent CLIs (a nested CLI must not think it is a child).
fn is_session_marker(n: &str) -> bool {
    (n.starts_with("CODEX_") && n != "CODEX_HOME") || n.starts_with("ANTIGRAVITY_") || n == "GEMINI_CLI" || n.starts_with("GEMINI_CLI_") || n == "AGY_SESSION" || n == "MCP_SERVER_ENDPOINT"
}

/// AI vendor credentials and which agent may keep them.
fn vendor_key_owner(n: &str) -> Option<Option<AgentKind>> {
    let owner = if n.starts_with("OPENAI_") {
        Some(AgentKind::Codex)
    } else if n == "GEMINI_API_KEY" || n == "GOOGLE_API_KEY" || n.starts_with("GOOGLE_GENAI") || n == "GOOGLE_CLOUD_PROJECT" || n == "GOOGLE_APPLICATION_CREDENTIALS" {
        Some(AgentKind::Antigravity)
    } else if ["MISTRAL_API_KEY", "GROQ_API_KEY", "OPENROUTER_API_KEY", "DEEPSEEK_API_KEY", "XAI_API_KEY", "TOGETHER_API_KEY", "FIREWORKS_API_KEY", "COHERE_API_KEY", "PERPLEXITY_API_KEY"].contains(&n) {
        None
    } else {
        return None;
    };
    Some(owner)
}

/// Keep this variable for a run of `kind`?
pub fn keep(name: &str, kind: Option<AgentKind>) -> bool {
    if mn_pty::env::is_agent_var(name) {
        return false;
    }
    let n = name.to_ascii_uppercase();
    if is_session_marker(&n) {
        return false;
    }
    match vendor_key_owner(&n) {
        None => true,
        Some(owner) => owner.is_some() && owner == kind,
    }
}

pub fn scrub_for<I, K, V>(vars: I, kind: Option<AgentKind>) -> Vec<(K, V)>
where
    I: IntoIterator<Item = (K, V)>,
    K: AsRef<OsStr>,
{
    vars.into_iter().filter(|(k, _)| k.as_ref().to_str().is_some_and(|k| keep(k, kind))).collect()
}

/// Environment for a run of `kind`.
pub fn env_for(kind: AgentKind) -> Vec<(OsString, OsString)> {
    scrub_for(std::env::vars_os(), Some(kind))
}

/// Environment for probes (`--version`): no vendor keys at all.
pub fn child_env() -> Vec<(OsString, OsString)> {
    scrub_for(std::env::vars_os(), None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drops_parent_sessions_and_other_vendors_keys() {
        let vars = vec![
            ("PATH", "/usr/bin"),
            ("CLAUDECODE", "1"),
            ("ANTHROPIC_API_KEY", "sk-ant"),
            ("OPENAI_API_KEY", "sk-oa"),
            ("GEMINI_API_KEY", "g"),
            ("GROQ_API_KEY", "q"),
            ("CODEX_SANDBOX", "seatbelt"),
            ("CODEX_HOME", "/h/.codex"),
            ("ANTIGRAVITY_SESSION", "x"),
            ("HOME", "/h"),
            ("AI_AGENT", "x"),
        ];
        let names = |kind| scrub_for(vars.clone(), kind).into_iter().map(|(k, _)| k).collect::<Vec<_>>();
        assert_eq!(names(Some(AgentKind::Codex)), ["PATH", "OPENAI_API_KEY", "CODEX_HOME", "HOME"]);
        assert_eq!(names(Some(AgentKind::Antigravity)), ["PATH", "GEMINI_API_KEY", "CODEX_HOME", "HOME"]);
        assert_eq!(names(Some(AgentKind::ClaudeCode)), ["PATH", "CODEX_HOME", "HOME"]);
        assert_eq!(names(None), ["PATH", "CODEX_HOME", "HOME"]);
    }

    #[test]
    fn real_env_is_clean() {
        for kind in AgentKind::EXTERNAL {
            assert!(env_for(kind).iter().all(|(k, _)| k.to_str().is_some_and(|k| keep(k, Some(kind)))));
        }
        assert!(child_env().iter().all(|(k, _)| !k.to_str().unwrap_or("").starts_with("CLAUDE")));
    }
}
