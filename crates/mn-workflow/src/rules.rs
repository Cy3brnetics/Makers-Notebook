//! The hard-coded rules: who may do a step, in which order, what is ready,
//! what is wrong with a plan, and when an unattended AI run must stop.

use crate::model::*;
use crate::WorkflowError;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// How a tool is set in the app.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolMode {
    On,
    /// Usable after the human approves each call.
    Ask,
    Off,
}

/// The AI's tools and how each is set. Tools not listed are unknown (treated as unavailable).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Toolbox {
    pub tools: BTreeMap<String, ToolMode>,
}

/// The app's usual tool names; used by [`Toolbox::standard`].
pub const STANDARD_TOOLS: &[&str] = &["read_file", "list_project_files", "search_files", "edit_file", "write_file", "web_search", "run_check", "read_diagnostics", "serial_read", "get_vcs_diff"];

impl Toolbox {
    pub fn new<'a>(on: impl IntoIterator<Item = &'a str>) -> Self {
        Toolbox { tools: on.into_iter().map(|t| (t.to_string(), ToolMode::On)).collect() }
    }
    /// [`STANDARD_TOOLS`], all on.
    pub fn standard() -> Self {
        Self::new(STANDARD_TOOLS.iter().copied())
    }
    pub fn with(mut self, name: &str, mode: ToolMode) -> Self {
        self.tools.insert(name.to_string(), mode);
        self
    }
    pub fn mode(&self, name: &str) -> Option<ToolMode> {
        self.tools.get(name).copied()
    }
    /// On or Ask.
    pub fn usable(&self, name: &str) -> bool {
        matches!(self.mode(name), Some(ToolMode::On | ToolMode::Ask))
    }
}

/// What kind of tool an AI action needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Cap {
    /// Pure reasoning: no tool needed.
    Think,
    Edit,
    Search,
    Read,
    Check,
    Serial,
}

impl Cap {
    fn tools(self) -> &'static [&'static str] {
        match self {
            Cap::Think => &[],
            Cap::Edit => &["edit_file", "write_file", "apply_patch", "create_file", "write_note", "scad_edit"],
            Cap::Search => &["web_search", "search_files", "search", "grep", "fetch_url", "search_notes", "library_search"],
            Cap::Read => &["read_file", "list_project_files", "search_files", "read_note", "get_vcs_diff", "read_diagnostics"],
            Cap::Check => &["run_check", "build", "run_build", "run_tests", "compile", "lint", "read_diagnostics"],
            Cap::Serial => &["serial_read", "read_serial", "serial_monitor"],
        }
    }
    fn what(self) -> &'static str {
        match self {
            Cap::Think => "reasoning",
            Cap::Edit => "a file-editing tool",
            Cap::Search => "a search tool",
            Cap::Read => "a file-reading tool",
            Cap::Check => "a build/check tool",
            Cap::Serial => "a serial-reading tool",
        }
    }
}

/// Verbs that mean hands on hardware, money, or an irreversible act.
const HUMAN_VERBS: &[(&str, &str)] = &[
    ("solder", "soldering is physical"),
    ("desolder", "desoldering is physical"),
    ("reflow", "reflowing is physical"),
    ("wire", "wiring is physical"),
    ("rewire", "wiring is physical"),
    ("crimp", "crimping is physical"),
    ("strip", "stripping wire is physical"),
    ("measure", "measuring needs hands and instruments"),
    ("probe", "probing needs hands and instruments"),
    ("plug", "plugging things in is physical"),
    ("unplug", "unplugging is physical"),
    ("buy", "buying spends money"),
    ("order", "ordering spends money"),
    ("purchase", "purchasing spends money"),
    ("pay", "paying spends money"),
    ("print", "printing runs a physical machine"),
    ("cut", "cutting is physical"),
    ("drill", "drilling is physical"),
    ("mill", "milling runs a physical machine"),
    ("glue", "gluing is physical"),
    ("sand", "sanding is physical"),
    ("mount", "mounting is physical"),
    ("assemble", "assembly is physical"),
    ("disassemble", "disassembly is physical"),
    ("screw", "fastening is physical"),
    ("bolt", "fastening is physical"),
    ("attach", "attaching parts is physical"),
    ("flash", "flashing writes to real hardware"),
    ("upload", "uploading writes to real hardware"),
    ("burn", "burning writes to real hardware"),
    ("press", "pressing buttons is physical"),
    ("power", "powering hardware is physical and can damage it"),
    ("connect", "connecting hardware is physical"),
    ("disconnect", "disconnecting hardware is physical"),
    ("install", "installing a part is physical"),
    ("replace", "replacing a part is physical"),
    ("swap", "swapping parts is physical"),
    ("sign", "signing is a human commitment"),
    ("approve", "approval is a human decision"),
    ("publish", "publishing cannot be taken back"),
    ("push", "pushing publishes changes"),
    ("release", "releasing publishes changes"),
    ("deploy", "deploying changes live systems"),
    ("send", "sending cannot be taken back"),
    ("ship", "shipping is physical"),
    ("photograph", "taking photos is physical"),
    ("film", "filming is physical"),
    ("weigh", "weighing is physical"),
    ("calibrate", "calibration needs the real device"),
    ("bench", "bench work is physical"),
];

/// Decisions: the AI can propose, the human decides.
const DECIDE_VERBS: &[&str] = &["choose", "pick", "select", "decide", "agree", "confirm"];

/// Verbs whose meaning depends on whether real hardware is involved.
const AMBIGUOUS_VERBS: &[&str] = &["test", "check", "verify", "debug", "try", "run", "tune", "observe", "inspect", "set", "setup", "configure", "validate", "monitor", "capture", "log", "record"];

/// Words that put an ambiguous verb on the bench.
const PHYSICAL_NOUNS: &[&str] = &[
    "bench", "breadboard", "multimeter", "meter", "scope", "oscilloscope", "psu", "supply", "battery", "iron", "hardware", "pcb", "board", "enclosure", "printer", "device", "motor", "servo", "relay", "led", "leds", "voltage", "current", "continuity", "fuse", "mains", "jumper", "wires", "cable", "connector", "chip", "sensor", "physically", "hand", "hands", "real", "bed", "nozzle", "filament", "solder", "probe", "probes", "camera", "photo",
];

/// Verbs the AI can do, and what tool each needs.
const AI_VERBS: &[(&str, Cap)] = &[
    ("write", Cap::Edit),
    ("edit", Cap::Edit),
    ("refactor", Cap::Edit),
    ("implement", Cap::Edit),
    ("code", Cap::Edit),
    ("add", Cap::Edit),
    ("fix", Cap::Edit),
    ("update", Cap::Edit),
    ("rename", Cap::Edit),
    ("port", Cap::Edit),
    ("create", Cap::Edit),
    ("generate", Cap::Edit),
    ("draft", Cap::Edit),
    ("document", Cap::Edit),
    ("comment", Cap::Edit),
    ("model", Cap::Edit),
    ("parametrize", Cap::Edit),
    ("parameterize", Cap::Edit),
    ("design", Cap::Edit),
    ("sketch", Cap::Edit),
    ("note", Cap::Edit),
    ("annotate", Cap::Edit),
    ("translate", Cap::Edit),
    ("search", Cap::Search),
    ("research", Cap::Search),
    ("find", Cap::Search),
    ("look", Cap::Search),
    ("lookup", Cap::Search),
    ("compare", Cap::Search),
    ("survey", Cap::Search),
    ("source", Cap::Search),
    ("calculate", Cap::Think),
    ("compute", Cap::Think),
    ("estimate", Cap::Think),
    ("size", Cap::Think),
    ("derive", Cap::Think),
    ("convert", Cap::Think),
    ("plan", Cap::Think),
    ("outline", Cap::Think),
    ("summarize", Cap::Think),
    ("summarise", Cap::Think),
    ("explain", Cap::Think),
    ("list", Cap::Think),
    ("propose", Cap::Think),
    ("suggest", Cap::Think),
    ("analyse", Cap::Think),
    ("analyze", Cap::Think),
    ("brainstorm", Cap::Think),
    ("review", Cap::Read),
    ("read", Cap::Read),
    ("audit", Cap::Read),
    ("study", Cap::Read),
    ("build", Cap::Check),
    ("compile", Cap::Check),
    ("lint", Cap::Check),
    ("simulate", Cap::Check),
    ("render", Cap::Check),
];

/// Phrases that are human work wherever they appear.
const HUMAN_PHRASES: &[(&str, &str)] = &[
    ("delete permanently", "permanent deletion cannot be undone"),
    ("permanently delete", "permanent deletion cannot be undone"),
    ("wipe", "wiping cannot be undone"),
    ("erase", "erasing cannot be undone"),
    ("format the", "formatting cannot be undone"),
    ("power on", "powering hardware is physical"),
    ("power up", "powering hardware is physical"),
    ("connect power", "connecting power is physical"),
    ("apply power", "connecting power is physical"),
    ("on the bench", "bench work is physical"),
    ("with the multimeter", "measuring needs hands and instruments"),
    ("with a multimeter", "measuring needs hands and instruments"),
    ("with the scope", "measuring needs hands and instruments"),
    ("mains", "mains voltage is a safety risk"),
    ("git push", "pushing publishes changes"),
    ("force push", "force-pushing rewrites shared history"),
];

const FILLER: &[&str] = &["then", "and", "also", "next", "finally", "first", "please", "now", "to", "we", "i", "you", "should", "must", "will", "can", "let's", "lets", "go", "re", "quickly", "carefully"];

/// Remove `#tags`, dates, priorities and `@chip(…)` chips from a title.
pub fn strip_chips(title: &str) -> String {
    let (rest, _) = crate::format::take_chips(title, &["due", "priority", "who", "after", "tools", "ctx", "check", "risk", "needs", "state", "parent", "step", "start", "done"]);
    let mut out = Vec::new();
    let mut skip_next = false;
    for w in rest.split_whitespace() {
        if skip_next {
            skip_next = false;
            continue;
        }
        if w == "📅" || w == "🛫" {
            skip_next = true;
            continue;
        }
        let bare = w.trim_end_matches([',', '.', ';']);
        let chip = (bare.starts_with('#') && bare.len() > 1)
            || (bare.starts_with('@') && bare[1..].chars().next().is_some_and(|c| c.is_ascii_digit()))
            || bare.starts_with("due:")
            || bare.starts_with("start:")
            || (bare.starts_with('!') && bare.len() <= 7 && bare != "!");
        if !chip {
            out.push(w);
        }
    }
    out.join(" ")
}

fn words(text: &str) -> Vec<String> {
    text.to_lowercase().split(|c: char| !(c.is_alphanumeric() || c == '-' || c == '\'' || c == '_')).filter(|w| !w.is_empty()).map(str::to_string).collect()
}

/// Strip simple English endings so `soldering`, `solders`, `soldered` all match `solder`.
fn stem(w: &str) -> &str {
    for suf in ["ing", "ed", "es", "s"] {
        if let Some(s) = w.strip_suffix(suf) {
            if s.len() >= 3 {
                return s;
            }
        }
    }
    w
}

fn verb_matches(word: &str, verb: &str) -> bool {
    word == verb || stem(word) == verb || stem(word) == stem(verb) || word.strip_suffix('e').is_some_and(|w| w == verb) || format!("{}e", stem(word)) == verb
}

fn human_verb(w: &str) -> Option<&'static str> {
    HUMAN_VERBS.iter().find(|(v, _)| verb_matches(w, v)).map(|(_, why)| *why)
}

fn ai_verb(w: &str) -> Option<Cap> {
    AI_VERBS.iter().find(|(v, _)| verb_matches(w, v)).map(|(_, c)| *c)
}

/// The leading verb of each clause (split on `and`, `then`, commas, semicolons, `+`).
fn clause_verbs(text: &str) -> Vec<(String, Vec<String>)> {
    let mut clauses = Vec::new();
    let lower = text.to_lowercase();
    for part in lower.split([',', ';', '+', '&']).flat_map(|p| p.split(" and ")).flat_map(|p| p.split(" then ")) {
        let ws: Vec<String> = words(part);
        if let Some(v) = ws.iter().find(|w| !FILLER.contains(&w.as_str())) {
            clauses.push((v.clone(), ws.clone()));
        }
    }
    clauses
}

/// Who should do a step, and why. `risk` is the step's `@risk(…)`, if any.
///
/// The table, in order: a risk makes it human; a human-only phrase anywhere
/// makes it human; the leading verb decides (hands-on verbs → human, decisions
/// → both, AI verbs → AI if a tool for it is usable, else both); a later
/// clause with a hands-on verb turns an AI step into both; ambiguous verbs
/// (test, check, debug…) are human when hardware words appear, else AI.
pub fn classify_owner(title: &str, risk: Option<&Risk>, tools: &Toolbox) -> (Owner, String) {
    if let Some(r) = risk {
        return (Owner::Human, format!("@risk({}): the human does risky steps", r.as_str()));
    }
    let plain = strip_chips(title);
    let lower = plain.to_lowercase();
    for (p, why) in HUMAN_PHRASES {
        if lower.contains(p) {
            return (Owner::Human, (*why).to_string());
        }
    }
    let all = words(&plain);
    let physical = all.iter().any(|w| PHYSICAL_NOUNS.contains(&w.as_str()) || PHYSICAL_NOUNS.contains(&stem(w)));
    let clauses = clause_verbs(&plain);
    let Some((lead, _)) = clauses.first() else {
        return (Owner::Both, "empty step: decide together".into());
    };
    let later_human = clauses.iter().skip(1).find_map(|(v, _)| human_verb(v).map(|why| (v.clone(), why)));
    let need_tool = |cap: Cap| -> Result<String, String> {
        if cap == Cap::Think {
            return Ok("the AI can work this out without tools".into());
        }
        match cap.tools().iter().find(|t| tools.usable(t)) {
            Some(t) => Ok(format!("the AI can do this with {t}")),
            None => Err(format!("the AI needs {} ({}) and none is enabled", cap.what(), cap.tools().iter().take(3).copied().collect::<Vec<_>>().join(", "))),
        }
    };
    if let Some(why) = human_verb(lead) {
        return (Owner::Human, why.to_string());
    }
    if DECIDE_VERBS.iter().any(|v| verb_matches(lead, v)) {
        return (Owner::Both, "a decision: the AI can propose, the human decides".into());
    }
    let serial = all.iter().any(|w| w == "serial" || w == "uart" || w == "console");
    let cap = if serial && matches!(lead.as_str(), "read" | "monitor" | "log" | "capture" | "watch" | "record") {
        Some(Cap::Serial)
    } else if let Some(c) = ai_verb(lead) {
        Some(c)
    } else if AMBIGUOUS_VERBS.iter().any(|v| verb_matches(lead, v)) {
        if physical {
            return (Owner::Human, format!("`{lead}` on real hardware is hands-on"));
        }
        Some(Cap::Check)
    } else {
        None
    };
    let Some(cap) = cap else {
        return (Owner::Both, format!("unclear who can `{lead}`: the AI can prepare, the human confirms"));
    };
    match (need_tool(cap), later_human) {
        (Ok(_), Some((v, why))) => (Owner::Both, format!("the AI can {lead}, but `{v}`: {why}")),
        (Ok(why), None) => (Owner::Ai, why),
        (Err(why), _) => (Owner::Both, why),
    }
}

/// A step in a list of what to do next.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StepRef {
    pub n: u32,
    pub title: String,
    pub who: Owner,
    pub state: String,
    pub readiness: Readiness,
    /// One line for a person or a model: "your turn: step 3", "waiting on human: step 3".
    pub line: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Readiness {
    /// The asking actor can start (or continue) now.
    Ready,
    InProgress,
    /// Prerequisites are open; `on` says who has to finish them.
    WaitingOnSteps { steps: Vec<u32>, on: Vec<Owner> },
    /// Ready, but it is the other side's step.
    OtherSide { owner: Owner },
    Blocked { reason: String },
}

/// Step numbers in an order where every step comes after its prerequisites
/// (Kahn's algorithm, ties broken by file order). Dangling `@after` are ignored here; see [`validate`].
pub fn topo_order(plan: &Plan) -> Result<Vec<u32>, WorkflowError> {
    let known: BTreeSet<u32> = plan.steps.iter().map(|s| s.n).collect();
    let mut indeg: BTreeMap<u32, usize> = plan.steps.iter().map(|s| (s.n, s.after.iter().filter(|a| known.contains(a) && **a != s.n).count())).collect();
    let mut order = Vec::with_capacity(plan.steps.len());
    let mut done = BTreeSet::new();
    while let Some(s) = plan.steps.iter().find(|s| !done.contains(&s.n) && indeg[&s.n] == 0) {
        done.insert(s.n);
        order.push(s.n);
        for t in &plan.steps {
            if t.after.contains(&s.n) && t.n != s.n {
                *indeg.get_mut(&t.n).expect("known") -= 1;
            }
        }
    }
    if order.len() < plan.steps.len() {
        let rest: Vec<u32> = plan.steps.iter().map(|s| s.n).filter(|n| !done.contains(n)).collect();
        return Err(WorkflowError::Cycle(find_cycle(plan, &rest).unwrap_or(rest)));
    }
    Ok(order)
}

/// One concrete cycle among `among`, as a path `a → b → … → a` (listed without repeating `a`).
fn find_cycle(plan: &Plan, among: &[u32]) -> Option<Vec<u32>> {
    for &start in among {
        let mut path = vec![start];
        let mut cur = start;
        let mut seen = BTreeSet::new();
        while seen.insert(cur) {
            let next = plan.step(cur)?.after.iter().copied().find(|a| among.contains(a))?;
            if let Some(i) = path.iter().position(|&p| p == next) {
                let mut cyc = path[i..].to_vec();
                cyc.reverse();
                // Start at the lowest step number so the message is stable.
                let min = cyc.iter().enumerate().min_by_key(|(_, n)| **n).map(|(i, _)| i).unwrap_or(0);
                cyc.rotate_left(min);
                return Some(cyc);
            }
            path.push(next);
            cur = next;
        }
    }
    None
}

/// Would adding `n @after(dep)` close a cycle?
pub(crate) fn would_cycle(plan: &Plan, n: u32, dep: u32) -> bool {
    if n == dep {
        return true;
    }
    // Is n reachable from dep's prerequisites chain? i.e. does dep (transitively) depend on n?
    let mut stack = vec![dep];
    let mut seen = BTreeSet::new();
    while let Some(c) = stack.pop() {
        if c == n {
            return true;
        }
        if seen.insert(c) {
            if let Some(s) = plan.step(c) {
                stack.extend(s.after.iter().copied());
            }
        }
    }
    false
}

fn open_deps(plan: &Plan, s: &Step) -> Vec<u32> {
    s.after.iter().copied().filter(|a| plan.step(*a).is_some_and(|d| !d.state.is_finished())).collect()
}

/// What the step means to `actor` right now; `None` when it is finished.
pub fn readiness(plan: &Plan, s: &Step, actor: Actor) -> Option<Readiness> {
    if s.state.is_finished() {
        return None;
    }
    if let State::Blocked { reason } = &s.state {
        return Some(Readiness::Blocked { reason: reason.clone() });
    }
    let deps = open_deps(plan, s);
    if !deps.is_empty() {
        let mut on: Vec<Owner> = deps.iter().filter_map(|d| plan.step(*d).map(|d| d.who)).collect();
        on.sort_by_key(|o| o.rank());
        on.dedup();
        return Some(Readiness::WaitingOnSteps { steps: deps, on });
    }
    if !s.who.includes(actor) {
        return Some(Readiness::OtherSide { owner: s.who });
    }
    Some(if s.state == State::Doing { Readiness::InProgress } else { Readiness::Ready })
}

fn line_for(s: &Step, r: &Readiness, actor: Actor) -> String {
    let t = strip_chips(&s.title);
    match r {
        Readiness::Ready => format!("your turn: step {} — {t}", s.n),
        Readiness::InProgress => format!("in progress: step {} — {t}", s.n),
        Readiness::OtherSide { owner } => {
            let who = if *owner == Owner::from(actor.other()) || *owner == Owner::Both { actor.other().as_str() } else { owner.as_str() };
            format!("waiting on {who}: step {} — {t}", s.n)
        }
        Readiness::WaitingOnSteps { steps, on } => {
            let steps = steps.iter().map(u32::to_string).collect::<Vec<_>>().join(", ");
            let on = on.iter().map(|o| if o.includes(actor) && *o != Owner::Both { "you".to_string() } else { o.to_string() }).collect::<Vec<_>>().join("/");
            format!("step {} waits for step {steps} ({on})", s.n)
        }
        Readiness::Blocked { reason } if reason.is_empty() => format!("blocked: step {} — {t}", s.n),
        Readiness::Blocked { reason } => format!("blocked: step {} — {t} ({reason})", s.n),
    }
}

/// Every unfinished step as seen by `actor`, in dependency order, most actionable first:
/// in progress, ready, waiting on the other side, blocked, waiting on prerequisites.
/// Fails on a dependency cycle.
pub fn next_actions(plan: &Plan, actor: Actor) -> Result<Vec<StepRef>, WorkflowError> {
    let order = topo_order(plan)?;
    let mut out: Vec<(u8, usize, StepRef)> = Vec::new();
    for (i, n) in order.iter().enumerate() {
        let s = plan.step(*n).expect("ordered steps exist");
        let Some(r) = readiness(plan, s, actor) else { continue };
        let rank = match r {
            Readiness::InProgress => 0,
            Readiness::Ready => 1,
            Readiness::OtherSide { .. } => 2,
            Readiness::Blocked { .. } => 3,
            Readiness::WaitingOnSteps { .. } => 4,
        };
        let line = line_for(s, &r, actor);
        out.push((rank, i, StepRef { n: s.n, title: s.title.clone(), who: s.who, state: s.state.name().into(), readiness: r, line }));
    }
    out.sort_by_key(|(r, i, _)| (*r, *i));
    Ok(out.into_iter().map(|(_, _, s)| s).collect())
}

/// Steps `actor` can work on right now.
pub fn ready_for(plan: &Plan, actor: Actor) -> Vec<u32> {
    plan.steps.iter().filter(|s| matches!(readiness(plan, s, actor), Some(Readiness::Ready | Readiness::InProgress))).map(|s| s.n).collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    Error,
    Warning,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Problem {
    pub level: Level,
    /// Stable machine code: `dangling_after`, `cycle`, `tool_off`, …
    pub code: String,
    pub step: Option<u32>,
    pub message: String,
}

fn problem(level: Level, code: &str, step: Option<u32>, message: String) -> Problem {
    Problem { level, code: code.into(), step, message }
}

/// Everything wrong with a plan, errors first.
pub fn validate(plan: &Plan, tools: &Toolbox) -> Vec<Problem> {
    use Level::*;
    let mut out = Vec::new();
    for s in &plan.steps {
        for a in &s.after {
            if *a == s.n {
                out.push(problem(Error, "self_dependency", Some(s.n), format!("step {} depends on itself", s.n)));
            } else if plan.step(*a).is_none() {
                out.push(problem(Error, "dangling_after", Some(s.n), format!("step {} is @after({a}) but there is no step {a}", s.n)));
            }
        }
        if let Some(p) = s.parent {
            if plan.step(p).is_none() || p == s.n {
                out.push(problem(Error, "dangling_parent", Some(s.n), format!("step {} has @parent({p}) but there is no such step", s.n)));
            }
        }
        for c in &s.ctx {
            if let CtxRef::Step(k) = c {
                if plan.step(*k).is_none() {
                    out.push(problem(Warning, "dangling_ctx", Some(s.n), format!("step {} uses the result of step {k}, which does not exist", s.n)));
                }
            }
        }
        if s.who != Owner::Human {
            for t in &s.tools {
                match tools.mode(t) {
                    Some(ToolMode::Off) => out.push(problem(Error, "tool_off", Some(s.n), format!("step {} needs `{t}`, which is turned off", s.n))),
                    None if !tools.tools.is_empty() => out.push(problem(Warning, "tool_unknown", Some(s.n), format!("step {} names `{t}`, which is not an available tool", s.n))),
                    _ => {}
                }
            }
        }
        if s.who == Owner::Ai {
            if let Some(r) = &s.risk {
                out.push(problem(Warning, "risky_ai_step", Some(s.n), format!("step {} is @risk({}) but owned by the AI; the AI still cannot close it alone", s.n, r.as_str())));
            } else if !s.state.is_finished() {
                let (o, why) = classify_owner(&s.title, None, tools);
                if o == Owner::Human {
                    out.push(problem(Warning, "looks_human", Some(s.n), format!("step {} is given to the AI but looks like human work: {why}", s.n)));
                }
            }
        }
        if s.who != Owner::Ai && s.done_when.as_deref().is_none_or(|d| d.trim().is_empty()) && !s.state.is_finished() {
            out.push(problem(Warning, "no_done_when", Some(s.n), format!("step {} is the human's but has no `> done-when:`; say what to report back", s.n)));
        }
    }
    if let Err(WorkflowError::Cycle(c)) = topo_order(plan) {
        out.push(problem(Error, "cycle", c.first().copied(), format!("dependency cycle: {}", cycle_text(&c))));
    }
    for q in &plan.questions {
        if let Some(n) = q.step.filter(|n| plan.step(*n).is_none()) {
            out.push(problem(Warning, "dangling_question", None, format!("question Q{} refers to step {n}, which does not exist", q.id)));
        }
    }
    out.sort_by_key(|p| (p.level != Error, p.step));
    out
}

pub(crate) fn cycle_text(c: &[u32]) -> String {
    let mut parts: Vec<String> = c.iter().map(|n| format!("step {n}")).collect();
    if let Some(f) = c.first() {
        parts.push(format!("step {f}"));
    }
    parts.join(" → ")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Counts {
    pub todo: u32,
    pub doing: u32,
    pub blocked: u32,
    pub done: u32,
    pub skipped: u32,
}

impl Counts {
    fn add(&mut self, s: &State) {
        match s {
            State::Todo => self.todo += 1,
            State::Doing => self.doing += 1,
            State::Blocked { .. } => self.blocked += 1,
            State::Done => self.done += 1,
            State::Skipped => self.skipped += 1,
        }
    }
    pub fn total(&self) -> u32 {
        self.todo + self.doing + self.blocked + self.done + self.skipped
    }
    pub fn open(&self) -> u32 {
        self.todo + self.doing + self.blocked
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Progress {
    pub all: Counts,
    pub ai: Counts,
    pub human: Counts,
    pub both: Counts,
    /// Done or skipped, 0–100.
    pub percent: u32,
    pub ready_for_ai: Vec<u32>,
    pub ready_for_human: Vec<u32>,
    /// The side the plan is waiting on most, if any.
    pub bottleneck: Option<Owner>,
    pub bottleneck_reason: String,
}

fn dependants(plan: &Plan, n: u32) -> usize {
    let mut seen = BTreeSet::new();
    let mut stack = vec![n];
    while let Some(c) = stack.pop() {
        for s in plan.steps.iter().filter(|s| s.after.contains(&c) && !s.state.is_finished()) {
            if seen.insert(s.n) {
                stack.push(s.n);
            }
        }
    }
    seen.len()
}

/// Counts by owner and state, and who is holding things up: the side whose
/// ready or blocked steps gate the most unfinished work.
pub fn progress(plan: &Plan) -> Progress {
    let (mut all, mut ai, mut human, mut both) = (Counts::default(), Counts::default(), Counts::default(), Counts::default());
    for s in &plan.steps {
        all.add(&s.state);
        match s.who {
            Owner::Ai => ai.add(&s.state),
            Owner::Human => human.add(&s.state),
            Owner::Both => both.add(&s.state),
        }
    }
    let finished = all.done + all.skipped;
    let percent = if all.total() == 0 { 0 } else { finished * 100 / all.total() };
    let ready_for_ai = ready_for(plan, Actor::Ai);
    let ready_for_human = ready_for(plan, Actor::Human);
    // Weight = the step itself plus everything downstream of it.
    let mut weight: BTreeMap<u8, usize> = BTreeMap::new();
    for s in &plan.steps {
        let gating = matches!(readiness(plan, s, Actor::Human), Some(Readiness::Ready | Readiness::InProgress | Readiness::Blocked { .. } | Readiness::OtherSide { .. }));
        if gating {
            *weight.entry(s.who.rank()).or_default() += 1 + dependants(plan, s.n);
        }
    }
    let mut ranked: Vec<(usize, u8)> = weight.iter().map(|(o, w)| (*w, *o)).collect();
    ranked.sort_by(|a, b| b.cmp(a));
    let owner_of = |r: u8| match r {
        0 => Owner::Ai,
        1 => Owner::Both,
        _ => Owner::Human,
    };
    let (bottleneck, bottleneck_reason) = match ranked.as_slice() {
        [] => (None, if all.open() == 0 { "nothing left".to_string() } else { "everything open is waiting on prerequisites".to_string() }),
        [(w, o)] => (Some(owner_of(*o)), format!("only {} steps are actionable ({w} steps gated)", owner_of(*o))),
        [(w1, o1), (w2, _), ..] if w1 > w2 => (Some(owner_of(*o1)), format!("{} steps gate {w1} steps, the rest {w2}", owner_of(*o1))),
        _ => (None, "both sides have equal work waiting".to_string()),
    };
    Progress { all, ai, human, both, percent, ready_for_ai, ready_for_human, bottleneck, bottleneck_reason }
}

/// Limits for an unattended AI run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AiPolicy {
    /// Stop after this many AI step completions with no human log entry in between.
    pub max_ai_steps_without_human: u32,
    /// Stop after this many AI log entries (any change) with no human entry in between.
    pub step_budget: u32,
    /// Stop when the next AI-ready step carries a `@risk`.
    pub stop_on_risk: bool,
}

impl Default for AiPolicy {
    fn default() -> Self {
        AiPolicy { max_ai_steps_without_human: 3, step_budget: 25, stop_on_risk: true }
    }
}

/// True if a log line records a step being finished (`step 3 done …`, `step 3 → done`).
pub(crate) fn is_completion(text: &str) -> bool {
    let t = text.to_lowercase();
    t.starts_with("step ") && (t.contains(" done") || t.contains("→ done") || t.contains("skipped"))
}

/// May the AI keep going on its own? `Err` says why it must stop and what it is waiting for.
pub fn can_ai_continue(plan: &Plan, policy: &AiPolicy) -> Result<(), String> {
    if plan.status != PlanStatus::Active {
        return Err(format!("the plan is {}, not active", plan.status));
    }
    if let Some(q) = plan.open_questions(Actor::Human).first() {
        return Err(format!("waiting for your answer to Q{}: {}", q.id, q.text));
    }
    let since: Vec<&LogEntry> = plan.log.iter().rev().take_while(|e| e.actor == Actor::Ai).collect();
    let completions = since.iter().filter(|e| is_completion(&e.text)).count() as u32;
    if completions >= policy.max_ai_steps_without_human {
        return Err(format!("the AI finished {completions} steps in a row; check its work before it continues"));
    }
    if since.len() as u32 >= policy.step_budget {
        return Err(format!("the AI made {} changes without you; budget is {}", since.len(), policy.step_budget));
    }
    let actions = next_actions(plan, Actor::Ai).map_err(|e| e.to_string())?;
    let mine: Vec<&StepRef> = actions.iter().filter(|a| matches!(a.readiness, Readiness::Ready | Readiness::InProgress)).collect();
    let Some(first) = mine.first() else {
        let waiting: Vec<String> = actions.iter().filter(|a| matches!(a.readiness, Readiness::OtherSide { .. } | Readiness::Blocked { .. })).map(|a| format!("step {}", a.n)).collect();
        return Err(if waiting.is_empty() { "nothing left for the AI to do".to_string() } else { format!("waiting on you: {}", waiting.join(", ")) });
    };
    if policy.stop_on_risk {
        if let Some(r) = plan.step(first.n).and_then(|s| s.risk.as_ref()) {
            return Err(format!("step {} is @risk({}); a human must start it", first.n, r.as_str()));
        }
    }
    Ok(())
}
