//! A command-line tool the user set up in Settings -> Providers ("Custom
//! CLI"): any program that takes a task and prints its answer.
//!
//! The command line is the instance's binary plus its launch arguments
//! (split like a shell would, never run through one). The prompt goes in:
//! - where an argument is exactly `{prompt}`, or
//! - as the last argument when the prompt mode is `arg`, or
//! - on stdin (the default).
//!
//! An argument `{model}` becomes the run's model (dropped when there is
//! none). Output is read as plain text: every stdout line is part of the
//! answer; the exit code says whether it worked.

use crate::backend::*;
use crate::detect::{base, Detection, Probe, QuotaState};
use crate::event::{AgentEvent, RunState, StreamParser};
use mn_workflow::delegate::AgentClass;
use serde::{Deserialize, Serialize};
use std::path::Path;

/// How the prompt reaches the program.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PromptMode {
    /// Written to stdin, then stdin is closed.
    #[default]
    Stdin,
    /// Appended as the last argument.
    Arg,
}

impl PromptMode {
    pub fn parse(s: &str) -> PromptMode {
        match s.trim() {
            "arg" | "argument" | "last_arg" | "last-arg" => PromptMode::Arg,
            _ => PromptMode::Stdin,
        }
    }
}

/// One custom CLI instance.
#[derive(Debug, Clone, PartialEq)]
pub struct CustomCli {
    pub id: String,
    pub label: String,
    pub program: String,
    /// Launch arguments, already split.
    pub args: Vec<String>,
    pub prompt: PromptMode,
}

impl CustomCli {
    fn agent(&self) -> AgentRef {
        AgentRef::instance(AgentKind::Custom, &self.id, None)
    }
}

/// Static facts about a custom CLI for routing: we do not know where it
/// sends data, so it counts as cloud (the brief goes through the privacy
/// firewall like any external agent's).
pub fn info(label: &str, program: &str) -> BackendInfo {
    BackendInfo {
        kind: AgentKind::Custom,
        label: label.to_string(),
        program: program.to_string(),
        vendor: Vendor::Other,
        class: AgentClass::Cloud,
        caps: Capabilities {
            can_edit_files: true,
            can_run_shell: true,
            mcp: McpSupport::None,
            cost: CostModel::Subscription,
            sandboxes: vec![],
            approval_modes: vec!["none (the app cannot see its permission requests)".into()],
            context_tokens: None,
            routes_approvals: false,
            vision: false,
            resumable: false,
        },
        models: vec![],
        notes: vec!["A command you set up in Settings -> Providers. Its output is read as plain text.".into()],
    }
}

impl AgentBackend for CustomCli {
    fn kind(&self) -> AgentKind {
        AgentKind::Custom
    }

    fn info(&self) -> BackendInfo {
        info(&self.label, &self.program)
    }

    fn detect(&self, probe: &dyn Probe) -> Detection {
        let (mut d, _) = base(probe, &self.program, "Set the binary path in Settings -> Providers.");
        // Many tools have no --version; being installed is enough.
        if d.installed {
            d.problem = None;
        }
        d.quota = QuotaState::Unknown;
        d
    }

    fn launch(&self, req: &RunRequest) -> Result<Launch, String> {
        if req.prompt.trim().is_empty() {
            return Err("nothing to send".into());
        }
        if self.program.trim().is_empty() {
            return Err(format!("{}: set its binary path in Settings -> Providers", self.label));
        }
        if req.unrestricted()? {
            return Err("a custom CLI has no permission checks the app could turn off".into());
        }
        let mut args = Vec::new();
        let mut placed = false;
        for a in &self.args {
            match a.as_str() {
                "{prompt}" => {
                    args.push(req.prompt.clone());
                    placed = true;
                }
                "{model}" => args.extend(req.model.clone()),
                _ => args.push(a.clone()),
            }
        }
        let mut stdin = None;
        if !placed {
            match self.prompt {
                PromptMode::Stdin => stdin = Some(req.prompt.clone()),
                PromptMode::Arg => args.push(req.prompt.clone()),
            }
        }
        let mut warnings = vec![format!("{} is a custom command: the app cannot sandbox it or route its permission requests.", self.label)];
        if req.mode == RunMode::ReadOnly {
            warnings.push("Read-only was asked for, but a custom command cannot be held to it; its edits are still recorded for review.".into());
        }
        Ok(Launch::Process(Invocation { program: self.program.clone(), args, stdin, cwd: req.cwd.clone(), env: vec![], warnings, unrestricted: false }))
    }

    fn parser(&self, _root: &Path) -> Box<dyn StreamParser> {
        Box::new(PlainText { model: self.agent().to_string(), started: false, state: RunState::default() })
    }
}

/// Plain stdout: every line is answer text.
pub struct PlainText {
    model: String,
    started: bool,
    state: RunState,
}

impl StreamParser for PlainText {
    fn line(&mut self, line: &str) -> Vec<AgentEvent> {
        let mut out = Vec::new();
        if !self.started {
            self.started = true;
            out.push(AgentEvent::Started { model: self.model.clone(), session_id: None, tools: 0 });
        }
        let delta = format!("{line}\n");
        self.state.add_text(&delta);
        out.push(AgentEvent::Text { delta });
        out
    }

    fn finish(&mut self, exit_ok: bool, stderr_tail: &str) -> Vec<AgentEvent> {
        self.state.finish(exit_ok, stderr_tail)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cli(args: &[&str], prompt: PromptMode) -> CustomCli {
        CustomCli { id: "opencode".into(), label: "OpenCode".into(), program: "opencode".into(), args: args.iter().map(|s| s.to_string()).collect(), prompt }
    }

    fn inv(c: &CustomCli, model: Option<&str>) -> Invocation {
        let mut r = RunRequest::new("fix the build", "/p", RunMode::Edit);
        r.model = model.map(str::to_string);
        match c.launch(&r).unwrap() {
            Launch::Process(i) => i,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn prompt_goes_where_configured() {
        let i = inv(&cli(&["run", "--quiet"], PromptMode::Stdin), None);
        assert_eq!((i.program.as_str(), i.args.clone(), i.stdin.as_deref()), ("opencode", vec!["run".to_string(), "--quiet".into()], Some("fix the build")));
        let i = inv(&cli(&["run"], PromptMode::Arg), None);
        assert_eq!(i.args, ["run", "fix the build"]);
        assert!(i.stdin.is_none());
        let i = inv(&cli(&["run", "-m", "{model}", "--task", "{prompt}", "--json"], PromptMode::Stdin), Some("qwen3"));
        assert_eq!(i.args, ["run", "-m", "qwen3", "--task", "fix the build", "--json"]);
        assert!(i.stdin.is_none(), "a placed prompt is not sent twice");
        let i = inv(&cli(&["{model}"], PromptMode::Stdin), None);
        assert!(i.args.is_empty(), "no model: the placeholder is dropped");
        assert_eq!(PromptMode::parse("arg"), PromptMode::Arg);
        assert_eq!(PromptMode::parse(""), PromptMode::Stdin);
    }

    #[test]
    fn refuses_what_it_cannot_honour() {
        let mut r = RunRequest::new("x", "/p", RunMode::Edit);
        r.approval = Approval::Unrestricted { confirmed: true };
        assert!(cli(&[], PromptMode::Stdin).launch(&r).is_err());
        let mut c = cli(&[], PromptMode::Stdin);
        c.program = " ".into();
        assert!(c.launch(&RunRequest::new("x", "/p", RunMode::Edit)).is_err());
    }

    #[test]
    fn plain_text_output_is_the_answer() {
        let mut p = cli(&[], PromptMode::Stdin).parser(Path::new("/p"));
        let mut ev = p.line("Done: fixed");
        ev.extend(p.line("the build"));
        assert!(matches!(&ev[0], AgentEvent::Started { model, .. } if model == "custom@opencode"));
        assert_eq!(ev.iter().filter(|e| matches!(e, AgentEvent::Text { .. })).count(), 2);
        let end = p.finish(true, "");
        assert!(matches!(&end[0], AgentEvent::Done { ok: true, summary, .. } if summary == "Done: fixed\nthe build"));
        let mut p = cli(&[], PromptMode::Stdin).parser(Path::new("/p"));
        assert!(matches!(p.finish(false, "command failed").last(), Some(AgentEvent::Done { ok: false, .. })));
    }
}
