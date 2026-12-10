//! Environment for child processes the user (or an agent on their behalf)
//! drives: dock terminal shells and Claude Code runs.
//!
//! When the app itself was started from inside an agent session (for example
//! from a Claude Code terminal), it inherits that session's bookkeeping
//! variables. Passing them on makes a nested `claude` believe it is a child
//! of the outer session. This is the one place that decides what is dropped.

use std::ffi::OsString;

/// True for variables that belong to a parent agent session:
/// `CLAUDE*` (including `CLAUDECODE`), `ANTHROPIC*` and `AI_AGENT`.
///
/// Dropping `ANTHROPIC_API_KEY` here does not hide the user's own setup: a
/// key exported from their shell profile is read again by the login shell.
pub fn is_agent_var(name: &str) -> bool {
    let n = name.to_ascii_uppercase();
    n.starts_with("CLAUDE") || n.starts_with("ANTHROPIC") || n == "AI_AGENT"
}

/// `vars` without the parent agent session's variables. Everything else
/// (PATH, HOME, XDG_*, locale, display, ...) is kept as it is.
pub fn scrub<I, K, V>(vars: I) -> Vec<(K, V)>
where
    I: IntoIterator<Item = (K, V)>,
    K: AsRef<std::ffi::OsStr>,
{
    vars.into_iter().filter(|(k, _)| !k.as_ref().to_str().is_some_and(is_agent_var)).collect()
}

/// The app's own environment, scrubbed.
pub fn scrubbed_env() -> Vec<(OsString, OsString)> {
    scrub(std::env::vars_os())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drops_parent_agent_variables_only() {
        for k in [
            "CLAUDECODE",
            "CLAUDE_CODE_ENTRYPOINT",
            "CLAUDE_CODE_SESSION_ID",
            "CLAUDE_AGENT_SDK_VERSION",
            "CLAUDE_PID",
            "CLAUDE_EFFORT",
            "ANTHROPIC_API_KEY",
            "ANTHROPIC_BASE_URL",
            "AI_AGENT",
            "claude_code_execpath",
        ] {
            assert!(is_agent_var(k), "{k} should be dropped");
        }
        for k in ["PATH", "HOME", "SHELL", "XDG_CONFIG_HOME", "XDG_RUNTIME_DIR", "LANG", "DISPLAY", "WAYLAND_DISPLAY", "AI_AGENTS", "MY_CLAUDE", "OPENAI_API_KEY", "TERM", "SSH_AUTH_SOCK"] {
            assert!(!is_agent_var(k), "{k} should be kept");
        }
    }

    #[test]
    fn scrub_keeps_order_and_values() {
        let vars = vec![("PATH", "/usr/bin"), ("CLAUDECODE", "1"), ("HOME", "/home/u"), ("ANTHROPIC_API_KEY", "sk-x"), ("AI_AGENT", "x"), ("XDG_DATA_HOME", "/d")];
        assert_eq!(scrub(vars), vec![("PATH", "/usr/bin"), ("HOME", "/home/u"), ("XDG_DATA_HOME", "/d")]);
    }

    #[test]
    fn scrubbed_env_has_no_agent_variables() {
        // Whatever this test process inherited, the result is clean and PATH survives.
        let env = scrubbed_env();
        assert!(env.iter().all(|(k, _)| !k.to_str().is_some_and(is_agent_var)));
        assert_eq!(env.iter().any(|(k, _)| k == "PATH"), std::env::var_os("PATH").is_some());
    }
}
