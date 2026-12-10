//! Adaptive smart context for AI chat, aimed at small local models (2B–9B,
//! 4k–16k windows) and fine for large ones.
//!
//! Given the question, the project folder and what is open in the editor,
//! [`Engine::plan`] picks and sizes the most useful project information to
//! fit a token [`Budget`]. [`compact_history`] fits the chat history,
//! [`select_tools`] narrows the tool list, and [`squeeze`] shrinks text
//! without losing anything (or elides by reference, with a placeholder the
//! model can fetch). Deterministic: no model calls, no network, no async.
//!
//! - [`budget`]: windows, reserves and size classes.
//! - [`squeeze`]: lossless token reduction, and the reply rules.
//! - Every path that goes into a [`Pack`] passes `Policy::permits`; local-only
//!   files only go when [`Inputs::local_destination`] is set.

pub mod budget;
mod history;
mod intent;
mod outline;
mod plan;
mod scan;
pub mod squeeze;
mod text;
mod tools;

#[cfg(test)]
mod tests;

pub use budget::{Budget, SizeClass};
pub use history::{compact_history, compact_history_with, Compacted, HistMsg, Role};
pub use intent::{classify, Intent};
pub use squeeze::{
    expand_reply, is_looping, reply_rules, reply_token_cap, squeeze, squeeze_system, squeeze_tool_schema, squeeze_with, unsqueeze,
    ContentKind, Elision, Level, SpanStore, Squeezed,
};
pub use tools::{select_tools, tool_cap, ToolBrief};

use mn_privacy::policy::Policy;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// The file the user is looking at.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Focus {
    /// Project-relative path.
    pub path: String,
    /// 1-based.
    pub cursor_line: Option<usize>,
    pub selection: Option<String>,
    /// Editor text when it differs from the disk; wins over the file.
    pub unsaved_text: Option<String>,
}

/// What the planner knows about this turn.
#[derive(Debug, Clone)]
pub struct Inputs<'a> {
    pub root: &'a Path,
    pub query: &'a str,
    pub focused: Option<Focus>,
    /// Other open editor paths, most recent first.
    pub open_files: Vec<String>,
    /// Earlier user messages in the thread, oldest first.
    pub recent_queries: Vec<String>,
    /// Paths attached by the user or sent earlier: not sent again.
    pub already_sent: Vec<String>,
    /// True when the model runs locally (local-only files may go).
    pub local_destination: bool,
}

impl<'a> Inputs<'a> {
    pub fn new(root: &'a Path, query: &'a str) -> Self {
        Inputs { root, query, focused: None, open_files: Vec::new(), recent_queries: Vec::new(), already_sent: Vec::new(), local_destination: false }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Brief,
    Tree,
    /// Text selected in the editor, verbatim.
    Selection,
    Focus,
    File,
    Outline,
    Snippet,
    Notes,
    Tasks,
    Changes,
}

/// One block of context.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Item {
    pub kind: Kind,
    /// Project-relative path, or a label (`project`, `tree`, `tasks`, `recent edits`).
    pub source: String,
    /// Header line, with the line ranges shown.
    pub title: String,
    pub text: String,
    /// Tokens of the rendered block (header, text, footer).
    pub tokens: u32,
    /// Tokens of the source text this item covers, before squeezing.
    pub raw_tokens: u32,
    pub score: f32,
    /// Short reason for the UI: "open in the editor", "matches 'servo', 'pwm'".
    pub why: String,
}

/// Something left out, and why: "budget", "privacy policy", "local-only",
/// "binary", "too large", "already sent"...
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Dropped {
    pub source: String,
    pub why: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Pack {
    /// In render order: brief, selection, focus, files, outlines, tasks, notes, changes, tree.
    pub items: Vec<Item>,
    /// `estimate_tokens(render())`; never above `budget`.
    pub total_tokens: u32,
    /// `Budget::available()` at planning time.
    pub budget: u32,
    pub dropped: Vec<Dropped>,
    pub intent: Intent,
    /// Sum over items of `raw_tokens` minus the tokens of the text sent.
    pub saved_tokens: u32,
    pub class: SizeClass,
    /// Squeeze level used, from the class. Pair it with [`reply_rules`].
    pub level: Level,
}

impl Pack {
    /// One delimited block per item (`<<< title >>>` … `<<< end >>>`) under a
    /// one-line legend, ready to prepend to the user's message. Empty when
    /// there are no items.
    pub fn render(&self) -> String {
        plan::render(&self.items)
    }
}

/// One entry of [`Engine::rank`].
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RankedFile {
    pub path: String,
    pub score: f32,
    pub why: String,
}

/// How long a scan is trusted before the next plan re-stats the tree.
const RESTAT_AFTER: Duration = Duration::from_secs(2);

#[derive(Default)]
struct State {
    root: Option<PathBuf>,
    project: scan::Project,
    scanned: Option<Instant>,
    dirty: Vec<String>,
}

/// Plans context. Keeps the project scan (file stats and per-file terms,
/// symbols, tasks) between calls, so re-planning is cheap; keep one alive
/// per open project. Safe to share between threads.
#[derive(Default)]
pub struct Engine {
    state: Mutex<State>,
}

impl Engine {
    pub fn new() -> Self {
        Self::default()
    }

    fn with_project<R>(&self, root: &Path, f: impl FnOnce(&mut scan::Project) -> R) -> R {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if st.root.as_deref() != Some(root) {
            *st = State { root: Some(root.to_path_buf()), ..Default::default() };
        }
        let stale = st.scanned.is_none_or(|t| t.elapsed() > RESTAT_AFTER);
        let st = &mut *st;
        if stale {
            st.project.refresh(root);
            st.scanned = Some(Instant::now());
            st.dirty.clear();
        } else {
            for rel in std::mem::take(&mut st.dirty) {
                st.project.restat(root, &rel);
            }
        }
        f(&mut st.project)
    }

    /// Pick and size context for one turn, within `budget.available()`.
    pub fn plan(&self, inputs: &Inputs, policy: &Policy, budget: &Budget) -> Pack {
        self.with_project(inputs.root, |p| plan::run(p, inputs, policy, budget))
    }

    /// The files that best match the query, best first (for a UI or debugging).
    pub fn rank(&self, inputs: &Inputs, policy: &Policy, limit: usize) -> Vec<RankedFile> {
        self.with_project(inputs.root, |p| plan::ranked_files(p, inputs, policy, limit))
    }

    /// Forget what is cached about `rel` (a project-relative path), or about
    /// everything with `None`. Call it when a file is saved, created or deleted.
    pub fn invalidate(&self, rel: Option<&str>) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        match rel {
            None => st.scanned = None,
            Some(r) => {
                let r = r.replace('\\', "/").trim_start_matches("./").to_string();
                if !st.dirty.contains(&r) {
                    st.dirty.push(r);
                }
            }
        }
    }
}
