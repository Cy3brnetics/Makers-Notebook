//! Project file edits proposed while the window is closed.
//!
//! Every edit is a `write_file` / `append_to_file` proposal reviewed by the
//! constitution with `Origin::Proactive` and the autonomy setting (capped
//! while the window is closed). With autonomy at Assist (shown as "Ask")
//! or Advise, it becomes a pending item and **no project file changes**
//! until the user approves it. Only Delegate with `project_write` in the
//! delegated scopes applies it directly. Writes hold the project lock.

use crate::lock;
use mn_assistant::constitution::{self, Context, Origin, Proposal, Safety, Settings, Verdict};
use mn_assistant::Now;
use std::path::{Component, Path, PathBuf};

#[derive(Debug, Clone, PartialEq)]
pub enum Decision {
    Applied(String),
    /// Waits for approval; the pending item number is filled in by the caller.
    Ask(String),
    Refused(String),
}

pub fn proposal(path: &str, append: bool) -> Proposal {
    Proposal::ToolCall {
        name: if append { "append_to_file" } else { "write_file" }.into(),
        safety: Safety::StateChanging,
        args_summary: path.to_string(),
        targets: vec![path.to_string()],
        scope: Some("project_write".into()),
    }
}

/// Resolve a project-relative path, refusing anything that leaves the
/// project or touches places the guard protects (`.git`, `.maker/ai`, keys).
pub fn resolve(project: &Path, rel: &str) -> Result<PathBuf, String> {
    let args = serde_json::json!({ "path": rel });
    let mut turn = mn_guard::TurnState::new();
    let (v, f) = mn_guard::check_tool_call(&mn_guard::ToolCall { name: "write_file", args: &args, state_changing: true }, &mut turn, &mn_guard::Settings::default());
    if v.is_deny() || v.needs_approval() && f.iter().any(|x| x.rule.starts_with("path.")) {
        return Err(format!("the guard refused the path {rel}"));
    }
    let p = Path::new(rel);
    if p.is_absolute() || p.components().any(|c| !matches!(c, Component::Normal(_) | Component::CurDir)) {
        return Err(format!("{rel} is not inside the project"));
    }
    Ok(project.join(p))
}

pub fn review(path: &str, append: bool, settings: &Settings, now_ms: u64) -> Verdict {
    constitution::review(&proposal(path, append), &Context::new(settings, Now { unix: now_ms / 1000, utc_offset_secs: 0 }, Origin::Proactive))
}

/// Write the file now (after approval, or when Delegate allows it).
pub fn apply(project: &Path, rel: &str, content: &str, append: bool, holder: &str) -> Result<String, String> {
    let full = resolve(project, rel)?;
    lock::with_lock(project, holder, || {
        if let Some(d) = full.parent() {
            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
        if append {
            use std::io::Write;
            let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&full).map_err(|e| e.to_string())?;
            f.write_all(content.as_bytes()).map_err(|e| e.to_string())?;
        } else {
            let tmp = full.with_extension("blade-tmp");
            std::fs::write(&tmp, content).map_err(|e| e.to_string())?;
            std::fs::rename(&tmp, &full).map_err(|e| e.to_string())?;
        }
        Ok(format!("{} {rel}.", if append { "Appended to" } else { "Wrote" }))
    })
}

/// Decide what happens to a proposed edit.
pub fn decide(project: &Path, rel: &str, content: &str, append: bool, settings: &Settings, now_ms: u64, holder: &str) -> Decision {
    if let Err(e) = resolve(project, rel) {
        return Decision::Refused(e);
    }
    match review(rel, append, settings, now_ms) {
        Verdict::Allow => match apply(project, rel, content, append, holder) {
            Ok(s) => Decision::Applied(s),
            Err(e) => Decision::Refused(e),
        },
        Verdict::AskUser { why } => Decision::Ask(why),
        Verdict::Refuse { why, .. } => Decision::Refused(why),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mn_assistant::constitution::Autonomy;

    #[test]
    fn ask_waits_and_delegate_applies() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("src")).unwrap();
        std::fs::write(d.path().join("src/main.cpp"), "old").unwrap();
        let mut s = Settings { autonomy: Autonomy::Assist, ..Settings::default() };
        assert!(matches!(decide(d.path(), "src/main.cpp", "new", false, &s, 0, "t"), Decision::Ask(_)));
        assert_eq!(std::fs::read_to_string(d.path().join("src/main.cpp")).unwrap(), "old");
        s.autonomy = Autonomy::Advise;
        assert!(matches!(decide(d.path(), "src/main.cpp", "new", false, &s, 0, "t"), Decision::Ask(_)));
        s.autonomy = Autonomy::Delegate;
        assert!(matches!(decide(d.path(), "src/main.cpp", "new", false, &s, 0, "t"), Decision::Applied(_)));
        assert_eq!(std::fs::read_to_string(d.path().join("src/main.cpp")).unwrap(), "new");
        s.delegate_scopes.clear();
        assert!(matches!(decide(d.path(), "src/main.cpp", "x", false, &s, 0, "t"), Decision::Ask(_)), "outside the delegated scopes");
    }

    #[test]
    fn paths_outside_the_project_are_refused() {
        let d = tempfile::tempdir().unwrap();
        let s = Settings { autonomy: Autonomy::Delegate, ..Settings::default() };
        for bad in ["../x", "/etc/passwd", ".git/config", "a/../../b"] {
            assert!(matches!(decide(d.path(), bad, "x", false, &s, 0, "t"), Decision::Refused(_)), "{bad}");
        }
    }
}
