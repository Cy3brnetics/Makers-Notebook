//! The hard-coded node catalog: every node type with its params (kind,
//! default, range, options), typed ports, block shape for the Scratch view,
//! default timeout and the sample payload triggers use for test runs.
//! Also the loop recipes (mn-loop's, plus `sweep` and `cleanup`) and the
//! tool metadata the gateway provides.

use crate::model::Node;
use crate::names::unknown;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::OnceLock;

/// What a tool can do (mirrors `mn_mcp::Safety`, same serde names).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Safety {
    ReadOnly,
    StateChanging,
    Actuating,
}

impl Safety {
    pub fn describe(self) -> &'static str {
        match self {
            Safety::ReadOnly => "read-only",
            Safety::StateChanging => "changes state",
            Safety::Actuating => "drives hardware",
        }
    }
}

/// A gateway tool as the flow engine needs to know it. The lead fills this
/// from `mn_mcp::ToolInfo` (`group`, and `mode_safety()` so that
/// confirm-each-call tools count as actuating).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolMeta {
    pub name: String,
    pub group: String,
    pub safety: Safety,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Category {
    Trigger,
    Ai,
    Tool,
    Logic,
    Data,
    Human,
    Code,
}

impl Category {
    pub const ALL: &'static [Category] = &[Category::Trigger, Category::Ai, Category::Tool, Category::Logic, Category::Data, Category::Human, Category::Code];

    pub fn title(self) -> &'static str {
        match self {
            Category::Trigger => "Triggers",
            Category::Ai => "AI",
            Category::Tool => "Tools",
            Category::Logic => "Logic",
            Category::Data => "Data",
            Category::Human => "Human",
            Category::Code => "Code",
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Category::Trigger => "trigger",
            Category::Ai => "ai",
            Category::Tool => "tool",
            Category::Logic => "logic",
            Category::Data => "data",
            Category::Human => "human",
            Category::Code => "code",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PortType {
    Any,
    Event,
    Text,
    Number,
    Bool,
    Object,
    List,
    Result,
}

impl PortType {
    /// Can a value of `self` reasonably feed a port of type `to`?
    pub fn fits(self, to: PortType) -> bool {
        use PortType::*;
        matches!((self, to), (Any, _) | (_, Any) | (Event, Object) | (Result, Object) | (Number | Bool, Text))
            || self == to
            || (to == Text && matches!(self, Object | List | Result | Event))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ParamKind {
    Text,
    LongText,
    /// Text with `{{ expr }}` holes.
    Template,
    /// One expression (see [`crate::expr`]).
    Expr,
    Number,
    Int,
    Bool,
    Enum,
    Json,
    /// Name → template.
    Map,
    /// List of strings.
    List,
    /// A gateway tool name.
    Tool,
    /// A loop recipe name.
    Recipe,
    /// An event-bus topic.
    Topic,
    Glob,
    Regex,
    Cron,
    Code,
    /// A sub-flow id of this flow.
    Subflow,
    /// Stored but not shown (webhook token hash).
    Secret,
}

#[derive(Debug, Clone, Serialize)]
pub struct ParamSpec {
    pub name: &'static str,
    pub kind: ParamKind,
    pub default: Value,
    pub required: bool,
    pub about: &'static str,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PortSpec {
    pub name: &'static str,
    #[serde(rename = "type")]
    pub ty: PortType,
    pub about: &'static str,
    /// Where a container's body wires back in (allowed to close a cycle).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub loop_back: bool,
}

/// How the node looks in the Scratch-style block view.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BlockShape {
    /// "when …" event block on top of a script.
    Hat,
    /// A plain stack block.
    Stack,
    /// C-shaped: holds its body inside (loops, try, retry).
    C,
    /// If / else: two mouths.
    IfElse,
    /// One mouth per case.
    Switch,
    /// Ends a script (nothing can attach below).
    Cap,
}

#[derive(Debug, Clone, Serialize)]
pub struct NodeSpec {
    #[serde(rename = "type")]
    pub ty: &'static str,
    pub category: Category,
    pub title: &'static str,
    pub about: &'static str,
    pub params: Vec<ParamSpec>,
    pub inputs: Vec<PortSpec>,
    pub outputs: Vec<PortSpec>,
    pub container: bool,
    pub block: BlockShape,
    /// Param whose list values add output ports (switch cases).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dynamic_outputs: Option<&'static str>,
    /// Sample payload for test runs (triggers only).
    pub sample: Value,
    /// Default per-node timeout (0 = none).
    pub timeout_ms: u64,
    /// Not in the palette (sub-flow input / output).
    pub hidden: bool,
    /// What it needs, in words, for the palette tooltip.
    pub needs: &'static str,
}

impl NodeSpec {
    pub fn param(&self, name: &str) -> Option<&ParamSpec> {
        self.params.iter().find(|p| p.name == name)
    }

    pub fn input(&self, name: &str) -> Option<&PortSpec> {
        self.inputs.iter().find(|p| p.name == name)
    }

    pub fn output(&self, name: &str) -> Option<&PortSpec> {
        self.outputs.iter().find(|p| p.name == name)
    }

    /// Output port names for this node (switch cases first, then `default`).
    pub fn output_ports(&self, node: &Node) -> Vec<String> {
        let mut out = vec![];
        if let Some(p) = self.dynamic_outputs {
            for c in node.param_list(p) {
                let port = case_port(&c);
                if !out.contains(&port) {
                    out.push(port);
                }
            }
        }
        for p in &self.outputs {
            if !out.iter().any(|o| o == p.name) {
                out.push(p.name.to_string());
            }
        }
        out
    }

    /// Type of an output port (dynamic ones are `any`).
    pub fn output_type(&self, port: &str) -> PortType {
        self.output(port).map(|p| p.ty).unwrap_or(PortType::Any)
    }
}

/// Port name for a switch case value: lower_snake_case.
pub fn case_port(case: &str) -> String {
    let mut s: String = case.trim().to_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
    while s.contains("__") {
        s = s.replace("__", "_");
    }
    let s = s.trim_matches('_').to_string();
    let s = if s.is_empty() { "case".to_string() } else if s.starts_with(|c: char| c.is_ascii_digit()) { format!("case_{s}") } else { s };
    s.chars().take(40).collect()
}

// ------------------------------------------------------------------ builders

fn p(name: &'static str, kind: ParamKind, default: Value, about: &'static str) -> ParamSpec {
    ParamSpec { name, kind, default, required: false, about, options: vec![], min: None, max: None }
}

fn req(mut s: ParamSpec) -> ParamSpec {
    s.required = true;
    s
}

fn range(mut s: ParamSpec, min: f64, max: f64) -> ParamSpec {
    s.min = Some(min);
    s.max = Some(max);
    s
}

fn choice(name: &'static str, options: &[&'static str], default: &'static str, about: &'static str) -> ParamSpec {
    ParamSpec { name, kind: ParamKind::Enum, default: json!(default), required: false, about, options: options.to_vec(), min: None, max: None }
}

fn port(name: &'static str, ty: PortType, about: &'static str) -> PortSpec {
    PortSpec { name, ty, about, loop_back: false }
}

fn back(name: &'static str, about: &'static str) -> PortSpec {
    PortSpec { name, ty: PortType::Any, about, loop_back: true }
}

fn timeout(ms: u64) -> ParamSpec {
    range(p("timeout_ms", ParamKind::Int, json!(ms), "Stop waiting for this node after this long (ms)"), 10.0, 86_400_000.0)
}

struct B {
    s: NodeSpec,
}

fn node(ty: &'static str, category: Category, title: &'static str, about: &'static str) -> B {
    let (inputs, outputs, block) = if category == Category::Trigger {
        (vec![], vec![port("out", PortType::Event, "The event payload")], BlockShape::Hat)
    } else {
        (vec![port("in", PortType::Any, "Incoming message")], vec![port("out", PortType::Any, "Result")], BlockShape::Stack)
    };
    B {
        s: NodeSpec {
            ty,
            category,
            title,
            about,
            params: vec![],
            inputs,
            outputs,
            container: false,
            block,
            dynamic_outputs: None,
            sample: if category == Category::Trigger { json!({}) } else { Value::Null },
            timeout_ms: 0,
            hidden: false,
            needs: "",
        },
    }
}

impl B {
    fn params(mut self, p: Vec<ParamSpec>) -> Self {
        self.s.params = p;
        self
    }
    fn ins(mut self, p: Vec<PortSpec>) -> Self {
        self.s.inputs = p;
        self
    }
    fn outs(mut self, p: Vec<PortSpec>) -> Self {
        self.s.outputs = p;
        self
    }
    fn container(mut self) -> Self {
        self.s.container = true;
        self.s.block = BlockShape::C;
        self
    }
    fn block(mut self, b: BlockShape) -> Self {
        self.s.block = b;
        self
    }
    fn sample(mut self, v: Value) -> Self {
        self.s.sample = v;
        self
    }
    fn timeout(mut self, ms: u64) -> Self {
        self.s.timeout_ms = ms;
        self
    }
    fn needs(mut self, n: &'static str) -> Self {
        self.s.needs = n;
        self
    }
    fn hidden(mut self) -> Self {
        self.s.hidden = true;
        self
    }
    fn dynamic(mut self, param: &'static str) -> Self {
        self.s.dynamic_outputs = Some(param);
        self
    }
}

use ParamKind as K;
use PortType as T;

const ROLES: &[&str] = &["worker", "planner", "explainer", "fixer", "critic", "summarizer", "classifier"];
const TIERS: &[&str] = &["local", "paid"];
pub const OBSERVATION_KEYS: &[&str] = &[
    "build.passed", "build.failed", "flash.ok", "flash.failed", "serial.connected", "serial.disconnected", "serial.error_pattern", "print.started", "print.progress",
    "print.finished", "print.failed", "instrument.out_of_range", "checks.result", "plan.waiting", "calendar.due", "task.done", "files.external_change", "fleet.health",
    "thermal.alarm",
];
/// App signals that are not event-bus topics (yet); the lead feeds them
/// to [`crate::triggers::match_event`] with these topic names.
pub const SIGNALS: &[(&str, &str)] = &[
    ("check_finished", "{ check, ok, passed, failed, status, errors, warnings, duration_ms } after a check (Checks column) ran: passed / failed are 1 or 0 for this run (ok = passed), status is passed | failed | timed_out | cancelled | error, errors / warnings count its diagnostics"),
    ("plan_step_ready", "{ plan, step, title, owner } when a plan step's dependencies are done"),
    ("assistant_observation", "{ key, subject, summary, urgency } from the workshop assistant"),
];

fn build_catalog() -> Vec<NodeSpec> {
    let tier = || choice("tier", TIERS, "local", "local = your own models (ai.local); paid = cloud models (ai.paid, within the cost limit)");
    let model = || p("model", K::Text, json!(""), "Model name (empty = the default for the tier)");
    vec![
        // ------------------------------------------------------------ triggers
        node("trigger.manual", Category::Trigger, "Manual", "Starts when you press Run. Edit the test payload in the run bar.").params(vec![p("payload", K::Json, json!({}), "Default payload for Run")]).s,
        node("trigger.file", Category::Trigger, "File saved / changed", "Starts when a project file matching the glob is saved or changed.")
            .params(vec![
                req(p("glob", K::Glob, json!("**/*"), "Project-relative glob, e.g. src/**/*.cpp")),
                choice("events", &["save", "change", "both"], "save", "save = on_file_save, change = on_file_edit"),
                range(p("debounce_ms", K::Int, json!(2000), "A burst of saves becomes one run"), 0.0, 600_000.0),
            ])
            .sample(json!({ "path": "src/main.cpp", "event": "save" }))
            .s,
        node("trigger.build", Category::Trigger, "Build finished", "Starts when a build finishes (on_compile_success / on_compile_error).")
            .params(vec![choice("on", &["failed", "succeeded", "finished"], "failed", "Which outcome starts the flow")])
            .sample(json!({ "ok": false, "errors": 2, "first_error": "src/main.cpp:12: error: expected ';' before '}' token" }))
            .s,
        node("trigger.check", Category::Trigger, "Check finished", "Starts when a project check (Checks column) finishes.")
            .params(vec![p("check", K::Text, json!(""), "Check id (empty = any)"), choice("on", &["failed", "passed", "finished"], "failed", "Which outcome starts the flow")])
            .sample(json!({ "check": "build", "ok": false, "passed": 0, "failed": 1, "status": "failed", "errors": 2, "warnings": 0, "duration_ms": 5400 }))
            .s,
        node("trigger.schedule", Category::Trigger, "Schedule", "Starts on a cron schedule, in local time: minute hour day month weekday, or @hourly / @daily / @weekly.")
            .params(vec![req(p("cron", K::Cron, json!("0 2 * * *"), "e.g. 0 2 * * * = every night at 02:00"))])
            .sample(json!({ "at": "2026-11-20T02:00:00" }))
            .s,
        node("trigger.webhook", Category::Trigger, "Webhook (local)", "Starts on a POST to the flows webhook listener (127.0.0.1 only; the URL comes with the token). Off until you grant `webhook`; needs the token as Bearer; rate-limited. Inventory API hooks are not this trigger: use a Bus event on on_webhook_receive.")
            .params(vec![p("token_sha256", K::Secret, json!(""), "Hash of the secret token (generate it in the inspector)"), range(p("rate_per_minute", K::Int, json!(6), "Requests allowed per minute"), 1.0, 120.0)])
            .sample(json!({ "title": "Order more flux", "plan": "bench" }))
            .needs("triggers, webhook")
            .s,
        node("trigger.serial", Category::Trigger, "Serial line matches", "Starts when a line from the serial monitor matches the regex. Named groups are passed on; each match is also published as on_serial_regex.")
            .params(vec![
                req(p("pattern", K::Regex, json!("(?i)error|panic|brownout"), "Regex; (?P<name>…) groups become payload.groups")),
                p("port", K::Text, json!(""), "Port (empty = any)"),
                range(p("debounce_ms", K::Int, json!(1000), "Repeated matches inside this window become one run"), 0.0, 600_000.0),
            ])
            .sample(json!({ "port": "/dev/ttyUSB0", "line": "E (1234) Brownout detector was triggered", "groups": {} }))
            .s,
        node("trigger.plan_step", Category::Trigger, "Plan step ready", "Starts when a plan step becomes ready to work on.")
            .params(vec![p("plan", K::Text, json!(""), "Plan id (empty = any)"), choice("owner", &["ai", "human", "any"], "ai", "Whose steps")])
            .sample(json!({ "plan": "servo-gripper", "step": 2, "title": "Write PWM driver", "owner": "ai" }))
            .s,
        node("trigger.assistant", Category::Trigger, "Assistant observation", "Starts on an observation from the workshop assistant (only sources you enabled there).")
            .params(vec![p("kind", K::Text, json!("build.failed"), "Observation key (empty = any)"), choice("min_urgency", &["low", "normal", "high", "critical"], "normal", "Ignore anything less urgent")])
            .sample(json!({ "key": "build.failed", "subject": "firmware", "summary": "Build failed: 2 errors", "urgency": "normal" }))
            .s,
        node("trigger.event", Category::Trigger, "Bus event", "Starts on any event-bus topic (print finished, low stock, …), with an optional filter.")
            .params(vec![req(p("topic", K::Topic, json!("on_print_finish"), "Event-bus topic")), p("filter", K::Expr, json!(""), "Only when this is true, e.g. msg.secs > 60")])
            .sample(json!({ "secs": 3600 }))
            .s,
        // ------------------------------------------------------------ AI
        node("ai.model", Category::Ai, "Model step", "One contract-checked model call: a role, an objective and an output shape. The output is checked by code before it moves on.")
            .params(vec![
                choice("role", ROLES, "worker", "Who the model plays in this step"),
                req(p("objective", K::LongText, json!(""), "What this step must achieve, in one or two sentences")),
                p("inputs", K::Map, json!({ "input": "{{ msg }}" }), "Named inputs (templates)"),
                choice("output", &["text", "json", "choice", "outline", "edit"], "text", "Output shape"),
                p("schema", K::Json, json!({}), "JSON schema when output = json"),
                p("choices", K::List, json!([]), "Options when output = choice"),
                range(p("max_words", K::Int, json!(200), "Word cap for text output"), 1.0, 4000.0),
                tier(),
                model(),
                timeout(300_000),
            ])
            .outs(vec![port("out", T::Result, "{ ok, text, output, problems }")])
            .timeout(300_000)
            .needs("ai.local or ai.paid (by tier)")
            .s,
        node("ai.loop", Category::Ai, "Loop recipe", "Runs an mn-loop recipe (fix a build error, small feature, research, …): short checked steps, hard limits, honest stops.")
            .params(vec![
                req(choice("recipe", &[], "answer", "Which recipe")),
                p("job", K::Map, json!({}), "Recipe inputs (templates), e.g. check = build"),
                tier(),
                model(),
                range(p("max_model_calls", K::Int, json!(0), "Cap for this loop (0 = what is left of the flow budget)"), 0.0, 1000.0),
                timeout(1_800_000),
            ])
            .outs(vec![port("out", T::Result, "{ ok, stop, summary, progress, changed_files, output }")])
            .timeout(1_800_000)
            .needs("ai.local or ai.paid (by tier), and the tool groups the recipe uses")
            .s,
        node("ai.sweep", Category::Ai, "Sweep: find one, fix one", "Finds one small problem (an error, a warning, a failing test, a TODO), fixes just that, and keeps the fix only if the checks are no worse. Repeat it in a loop, or give it more passes; it stops when passes stop helping.")
            .params(vec![
                p("scope", K::List, json!([]), "Files, folders or globs to look at (empty = the whole project)"),
                p("checks", K::List, json!(["build"]), "Check ids that run on every scan; a fix must leave each no worse"),
                choice("look_for", &["any", "errors", "warnings", "tests", "todos", "markdown"], "any", "What counts as a small thing (any = all finders in priority order)"),
                range(p("max_passes", K::Int, json!(1), "Passes inside this node (1 = find one, fix one)"), 1.0, 50.0),
                range(p("stale_passes", K::Int, json!(2), "Stop after this many passes without improvement"), 1.0, 20.0),
                p("local_only", K::List, json!([]), "Globs whose content must never go to a cloud model"),
                tier(),
                model(),
                timeout(1_800_000),
            ])
            .outs(vec![port("out", T::Result, "{ ok, found, fixed, leftovers, summary, progress, changed_files, output }")])
            .timeout(1_800_000)
            .needs("ai.local, tools.code / files / project_write")
            .s,
        node("ai.cleanup", Category::Ai, "Cleanup (paid tier)", "Hands what the local models could not fix to a paid model: the same find-fix-verify passes over the leftovers, within the cost limit.")
            .params(vec![
                p("leftovers", K::Template, json!("{{ msg.leftovers }}"), "The leftovers: findings { path, line, rule, message } or lines like path:line: message"),
                p("checks", K::List, json!(["build"]), "Check ids that must stay no worse"),
                p("scope", K::List, json!([]), "Files, folders or globs it may change (empty = the whole project)"),
                range(p("max_passes", K::Int, json!(8), "Most passes"), 1.0, 50.0),
                model(),
                range(p("max_cost_usd", K::Number, json!(0.5), "Cap for this step (the flow limit still applies)"), 0.0, 50.0),
                timeout(1_800_000),
            ])
            .outs(vec![port("out", T::Result, "{ ok, stop, summary, progress, changed_files, output }")])
            .timeout(1_800_000)
            .needs("ai.paid, a cost limit above $0")
            .s,
        node("ai.delegate", Category::Ai, "Delegate", "Hands one self-contained task to a sub-agent on another model of your pool (the chat's delegate rules: policy, approvals, read-only tools) and waits for its short result.")
            .params(vec![
                req(p("task", K::Template, json!(""), "The task, with context")),
                choice("to", &["auto", "local", "cluster", "cloud"], "auto", "Which kind of model (auto = the delegate policy picks a stronger one)"),
                p("model", K::Text, json!(""), "A pool model by name (wins over to)"),
                p("scope", K::List, json!([]), "Project files the sub-agent gets as context"),
                timeout(3_600_000),
            ])
            .outs(vec![port("out", T::Result, "{ ok, stop, summary, output, model } (output = the sub-agent's folded answer)")])
            .timeout(3_600_000)
            .needs("delegate")
            .s,
        node("ai.route", Category::Ai, "Classify / route", "Sorts a request by kind and difficulty with the hard-coded router (no model call): easy work stays local, hard work goes to escalate.")
            .params(vec![p("text", K::Template, json!("{{ msg }}"), "Text to classify"), choice("escalate_at", &["medium", "hard"], "hard", "Difficulty that goes to escalate")])
            .outs(vec![port("local", T::Any, "Small enough for a local model"), port("escalate", T::Any, "Needs a bigger model")])
            .block(BlockShape::IfElse)
            .s,
        // ------------------------------------------------------------ tools
        node("tool.call", Category::Tool, "Tool", "Calls a gateway tool with arguments mapped from the message. The guard, your tool modes and approvals still apply.")
            .params(vec![req(p("tool", K::Tool, json!(""), "Tool name")), p("args", K::Map, json!({}), "Arguments (templates), e.g. path = {{ msg.path }}"), timeout(120_000)])
            .timeout(120_000)
            .needs("tools.<group of the tool>")
            .s,
        // ------------------------------------------------------------ logic
        node("logic.if", Category::Logic, "If", "Sends the message to then or else.")
            .params(vec![req(p("condition", K::Expr, json!("msg"), "e.g. msg.status == 'passed'"))])
            .outs(vec![port("then", T::Any, "When true"), port("else", T::Any, "When false")])
            .block(BlockShape::IfElse)
            .s,
        node("logic.switch", Category::Logic, "Switch", "Sends the message to the output named after the matching case, or default.")
            .params(vec![req(p("value", K::Expr, json!("msg"), "Value to compare")), p("cases", K::List, json!(["a", "b"]), "One output per case")])
            .outs(vec![port("default", T::Any, "No case matched")])
            .dynamic("cases")
            .block(BlockShape::Switch)
            .s,
        node("logic.for_each", Category::Logic, "For each", "Runs its body once per item, one at a time, and collects what reaches next.")
            .params(vec![req(p("items", K::Expr, json!("msg"), "A list, e.g. msg.files")), range(p("max_items", K::Int, json!(100), "More items than this is an error"), 1.0, 10_000.0)])
            .ins(vec![port("in", T::List, "The list"), back("next", "End of the body: the item's result")])
            .outs(vec![port("body", T::Any, "Each item"), port("done", T::List, "The collected results")])
            .container()
            .s,
        node("logic.loop_until", Category::Logic, "Loop until", "Repeats its body, feeding each result into the next round, until the condition holds, nothing changes, or the limit.")
            .params(vec![
                req(p("until", K::Expr, json!("msg.done"), "Checked on each round's result")),
                range(p("max_iterations", K::Int, json!(5), "Hard limit (the flow limit also applies)"), 1.0, 1000.0),
                range(p("stop_when_unchanged", K::Int, json!(2), "Stop after this many rounds with an unchanged result (0 = off)"), 0.0, 100.0),
            ])
            .ins(vec![port("in", T::Any, "First input"), back("next", "End of the body: the round's result")])
            .outs(vec![port("body", T::Any, "Each round"), port("done", T::Object, "{ value, iterations, stopped }")])
            .container()
            .s,
        node("logic.wait", Category::Logic, "Wait", "Waits, then passes the message on.").params(vec![range(p("ms", K::Int, json!(1000), "Milliseconds"), 0.0, 86_400_000.0)]).s,
        node("logic.merge", Category::Logic, "Merge / join", "any: passes every message on. all: waits for one message on each connected input, then sends { in1, in2, in3 }.")
            .params(vec![choice("mode", &["any", "all"], "any", "Pass through or join")])
            .ins(vec![port("in1", T::Any, "Input 1"), port("in2", T::Any, "Input 2"), port("in3", T::Any, "Input 3")])
            .s,
        node("logic.rate_limit", Category::Logic, "Rate limit", "Lets at most N messages per minute through; the rest wait (delay) or are dropped. A hard-logic guard in front of tools.")
            .params(vec![range(p("per_minute", K::Number, json!(6), "Messages per minute"), 0.01, 6000.0), choice("mode", &["delay", "drop"], "delay", "What happens to the excess")])
            .s,
        node("logic.retry", Category::Logic, "Retry with backoff", "Runs its body; on an error waits and runs it again, longer each time, up to the attempt limit.")
            .params(vec![
                range(p("max_attempts", K::Int, json!(3), "Attempts in total"), 1.0, 20.0),
                range(p("backoff_ms", K::Int, json!(1000), "Wait before the 2nd attempt"), 0.0, 3_600_000.0),
                range(p("factor", K::Number, json!(2.0), "Each wait is this much longer"), 1.0, 10.0),
                range(p("max_backoff_ms", K::Int, json!(60_000), "Longest wait"), 0.0, 3_600_000.0),
            ])
            .ins(vec![port("in", T::Any, "Input"), back("next", "End of the body: the result")])
            .outs(vec![port("body", T::Any, "Each attempt"), port("done", T::Any, "The result"), port("failed", T::Object, "{ error, node, attempts, value }")])
            .container()
            .s,
        node("logic.try", Category::Logic, "Try / catch", "Runs its body; an error anywhere inside stops the body and goes to catch.")
            .ins(vec![port("in", T::Any, "Input"), back("next", "End of the body: the result")])
            .outs(vec![port("body", T::Any, "The body"), port("done", T::Any, "The result"), port("catch", T::Object, "{ error, node, value }")])
            .container()
            .s,
        node("logic.stop", Category::Logic, "Stop", "Ends the run here with a message.")
            .params(vec![choice("status", &["done", "failed"], "done", "How the run ends"), p("message", K::Template, json!("stopped"), "Shown in the run history")])
            .outs(vec![])
            .block(BlockShape::Cap)
            .s,
        // ------------------------------------------------------------ data
        node("data.set", Category::Data, "Set fields", "Adds fields to the message (templates) and sets run variables (vars.x).")
            .params(vec![p("fields", K::Map, json!({}), "Message fields"), p("vars", K::Map, json!({}), "Run variables")])
            .s,
        node("data.template", Category::Data, "Template", "Builds text from a template.")
            .params(vec![req(p("template", K::LongText, json!(""), "Text with {{ expr }} holes"))])
            .outs(vec![port("out", T::Text, "The text")])
            .s,
        node("data.pick", Category::Data, "JSON path pick", "Picks a value: msg.errors[0].file, $.items[*].name.")
            .params(vec![req(p("path", K::Text, json!("msg"), "Path")), p("required", K::Bool, json!(false), "Missing value is an error")])
            .s,
        node("data.regex", Category::Data, "Regex extract", "Extracts with a regex: { matched, match, groups } (or a list with all).")
            .params(vec![p("text", K::Template, json!("{{ msg }}"), "Text to search"), req(p("pattern", K::Regex, json!(""), "Regex with optional (?P<name>…) groups")), p("all", K::Bool, json!(false), "Every match")])
            .outs(vec![port("out", T::Object, "{ matched, match, groups }")])
            .s,
        node("data.compute", Category::Data, "Compute", "Evaluates an expression (no code, no host access). With target, writes it into that message field.")
            .params(vec![req(p("expr", K::Expr, json!(""), "e.g. len(msg.errors) > 0")), p("target", K::Text, json!(""), "Field to write (empty = the value is the message)")])
            .s,
        // ------------------------------------------------------------ human
        node("human.approval", Category::Human, "Approval", "Asks you to approve, and pauses the run until you answer (unattended runs wait for you).")
            .params(vec![
                req(p("title", K::Template, json!("Continue?"), "The question")),
                p("detail", K::Template, json!(""), "What will happen"),
                range(p("timeout_min", K::Int, json!(0), "Deny after this many minutes (0 = wait)"), 0.0, 10_080.0),
            ])
            .outs(vec![port("approved", T::Any, "You said yes"), port("denied", T::Any, "You said no (or it timed out)")])
            .block(BlockShape::IfElse)
            .s,
        node("human.ask", Category::Human, "Ask", "Asks you a question; your answer is added to the message as answer.")
            .params(vec![
                req(p("question", K::Template, json!("?"), "The question")),
                p("choices", K::List, json!([]), "Offered answers (empty = free text)"),
                p("default", K::Text, json!(""), "Used when it times out"),
                range(p("timeout_min", K::Int, json!(0), "Give up after this many minutes (0 = wait)"), 0.0, 10_080.0),
            ])
            .outs(vec![port("answer", T::Object, "The message with answer")])
            .s,
        node("human.notify", Category::Human, "Notify", "Shows you a notification and passes the message on.")
            .params(vec![p("title", K::Template, json!("{{ msg }}"), "Title"), p("body", K::Template, json!(""), "Body"), choice("level", &["info", "success", "warning", "error"], "info", "Style")])
            .s,
        // ------------------------------------------------------------ code
        node("code.script", Category::Code, "Script (sandboxed)", "Runs a short script in a sandbox (no network, no files): input is the message, the return value goes on.")
            .params(vec![choice("language", &["js", "python", "lua", "shell"], "js", "Language"), req(p("code", K::Code, json!(""), "The script")), timeout(5_000)])
            .timeout(5_000)
            .needs("script")
            .s,
        node("flow.subflow", Category::Code, "Sub-flow", "Runs a reusable group of nodes defined in this flow.").params(vec![req(p("subflow", K::Subflow, json!(""), "Which sub-flow"))]).s,
        node("flow.input", Category::Code, "Sub-flow input", "Where a sub-flow starts.").ins(vec![]).outs(vec![port("out", T::Any, "What the sub-flow node received")]).hidden().s,
        node("flow.output", Category::Code, "Sub-flow output", "What reaches here leaves the sub-flow node.").outs(vec![]).hidden().block(BlockShape::Cap).s,
    ]
}

pub fn catalog() -> &'static [NodeSpec] {
    static C: OnceLock<Vec<NodeSpec>> = OnceLock::new();
    C.get_or_init(|| {
        let mut c = build_catalog();
        // `cleanup` is the ai.cleanup node's paid stage, not an mn-loop recipe name
        let names: Vec<&'static str> = recipes().iter().filter(|r| r.name != "cleanup").map(|r| r.name).collect();
        if let Some(lp) = c.iter_mut().find(|s| s.ty == "ai.loop") {
            if let Some(r) = lp.params.iter_mut().find(|p| p.name == "recipe") {
                r.options = names;
            }
        }
        c
    })
}

pub fn spec(ty: &str) -> Option<&'static NodeSpec> {
    catalog().iter().find(|s| s.ty == ty)
}

pub fn type_names() -> Vec<&'static str> {
    catalog().iter().map(|s| s.ty).collect()
}

/// Check a param value against its spec; returns the normalised value.
pub fn check_param(spec: &ParamSpec, v: &Value) -> Result<Value, String> {
    let name = spec.name;
    let got = || crate::json::one_line(v);
    let num = |v: &Value| v.as_f64().or_else(|| v.as_str().and_then(|s| s.trim().parse::<f64>().ok()));
    let in_range = |f: f64| -> Result<(), String> {
        if let Some(lo) = spec.min {
            if f < lo {
                return Err(format!("{name} must be at least {}, got {}", crate::json::fmt_f64(lo), crate::json::fmt_f64(f)));
            }
        }
        if let Some(hi) = spec.max {
            if f > hi {
                return Err(format!("{name} must be at most {}, got {}", crate::json::fmt_f64(hi), crate::json::fmt_f64(f)));
            }
        }
        Ok(())
    };
    match spec.kind {
        K::Number => {
            let f = num(v).filter(|f| f.is_finite()).ok_or_else(|| format!("{name} must be a number, got {}", got()))?;
            in_range(f)?;
            Ok(json!(f))
        }
        K::Int => {
            let f = num(v).filter(|f| f.is_finite() && f.fract() == 0.0).ok_or_else(|| format!("{name} must be a whole number, got {}", got()))?;
            in_range(f)?;
            Ok(json!(f as i64))
        }
        K::Bool => match v {
            Value::Bool(_) => Ok(v.clone()),
            Value::String(s) if s == "true" || s == "false" => Ok(json!(s == "true")),
            _ => Err(format!("{name} must be true or false, got {}", got())),
        },
        K::Enum => {
            let s = v.as_str().ok_or_else(|| format!("{name} must be one of {}, got {}", spec.options.join(", "), got()))?;
            if spec.options.contains(&s) {
                Ok(v.clone())
            } else {
                Err(unknown(name, s, spec.options.iter().copied()))
            }
        }
        K::Json => Ok(v.clone()),
        K::Map => match v {
            Value::Object(_) => Ok(v.clone()),
            _ => Err(format!("{name} must be an object of name: value, got {}", got())),
        },
        K::List => match v {
            Value::Array(a) if a.iter().all(|x| x.is_string() || x.is_number() || x.is_boolean()) => Ok(Value::Array(a.iter().map(|x| Value::String(crate::json::to_text(x))).collect())),
            Value::String(s) => Ok(json!(s.split(',').map(str::trim).filter(|x| !x.is_empty()).collect::<Vec<_>>())),
            _ => Err(format!("{name} must be a list of strings, got {}", got())),
        },
        _ => match v {
            Value::String(_) => Ok(v.clone()),
            Value::Number(_) | Value::Bool(_) if matches!(spec.kind, K::Text | K::Template | K::LongText) => Ok(Value::String(crate::json::to_text(v))),
            _ => Err(format!("{name} must be text, got {}", got())),
        },
    }
}

// ------------------------------------------------------------------ recipes

/// A loop recipe the `ai.loop` node can run. `name` is mn-loop's
/// `RecipeKind::name()`; the job JSON is `{"recipe": name, ...params}`,
/// which is `mn_loop::Job`'s serde shape.
#[derive(Debug, Clone, Serialize)]
pub struct RecipeInfo {
    pub name: &'static str,
    pub title: &'static str,
    pub about: &'static str,
    pub params: Vec<ParamSpec>,
    /// Tool groups the recipe uses, and whether it changes state with them.
    pub groups: Vec<(&'static str, bool)>,
    /// Runs on the paid tier.
    pub paid: bool,
}

fn build_recipes() -> Vec<RecipeInfo> {
    let edit = vec![("code", true), ("files", false), ("project_write", true)];
    let r = |name, title, about, params, groups| RecipeInfo { name, title, about, params, groups, paid: false };
    vec![
        r("answer", "Answer", "Answers a question with the scaffolding strategies for the model's size.", vec![req(p("question", K::Template, json!("{{ msg }}"), "The question"))], vec![]),
        r("fix_build_error", "Fix build error", "Runs the check, reads the first error, makes one edit, checks again (retry / escalate / give up).", vec![p("check", K::Text, json!("build"), "Check id")], edit.clone()),
        r(
            "implement_small_feature",
            "Small feature",
            "Plans, picks files, edits step by step with the check after each step.",
            vec![req(p("request", K::Template, json!(""), "What to build")), p("check", K::Text, json!(""), "Check id"), p("files", K::List, json!([]), "Files to work in")],
            edit.clone(),
        ),
        r("answer_from_project", "Answer from project", "Searches the project and answers with verified [path:line] citations.", vec![req(p("question", K::Template, json!("{{ msg }}"), "The question"))], vec![("files", false)]),
        r(
            "cad_change",
            "CAD change",
            "Changes one parameter of an OpenSCAD model and checks the bounding box moved the right way.",
            vec![req(p("path", K::Text, json!(""), "The .scad file")), req(p("request", K::Template, json!(""), "What to change"))],
            vec![("files", false), ("cad", true), ("project_write", true)],
        ),
        r("research_web", "Research the web", "Searches, outlines, writes sections tied to numbered sources (grounding checked by code).", vec![req(p("question", K::Template, json!("{{ msg }}"), "The topic"))], vec![("web", false)]),
        r("write_note", "Write a note", "Picks a note template and writes it section by section.", vec![req(p("topic", K::Template, json!("{{ msg }}"), "Topic")), p("path", K::Text, json!(""), "Where to write it")], vec![("project_write", true)]),
        r("plan_project", "Plan a project", "Drafts a plan from an outline (owners by rules) and asks you about human steps.", vec![req(p("goal", K::Template, json!("{{ msg }}"), "Goal"))], vec![("plans", true)]),
        r(
            "sweep",
            "Sweep",
            "Find one small thing, fix it, verify, repeat (mn_loop::Job::Sweep): scope { paths, checks, finders, findings, local_only }, sweep { stale_passes, max_passes, window }, cleanup.",
            vec![
                p("scope", K::Json, json!({ "paths": [], "checks": ["build"] }), "What it looks at and may change"),
                p("sweep", K::Json, json!({ "stale_passes": 2, "max_passes": 12, "window": 10 }), "Local pass options"),
            ],
            edit.clone(),
        ),
        RecipeInfo {
            name: "cleanup",
            title: "Cleanup (paid)",
            about: "The paid tier runs the sweep over the leftovers (as findings), with the checks as the judge. Used by the ai.cleanup node.",
            params: vec![p("leftovers", K::Json, json!([]), "What is left"), p("checks", K::List, json!(["build"]), "Check ids")],
            groups: edit,
            paid: true,
        },
    ]
}

pub fn recipes() -> &'static [RecipeInfo] {
    static R: OnceLock<Vec<RecipeInfo>> = OnceLock::new();
    R.get_or_init(build_recipes)
}

pub fn recipe(name: &str) -> Option<&'static RecipeInfo> {
    recipes().iter().find(|r| r.name == name)
}

// ------------------------------------------------------------------ text

/// One line for the capability panel: "file saved matching src/**".
pub fn describe_trigger(t: &Node) -> String {
    match t.ty.as_str() {
        "trigger.manual" => "Run button".into(),
        "trigger.file" => {
            let ev = match t.param_str("events").as_str() {
                "change" => "changed",
                "both" => "saved or changed",
                _ => "saved",
            };
            format!("file {ev} matching {}", t.param_str("glob"))
        }
        "trigger.build" => format!("build {}", t.param_str("on")),
        "trigger.check" => {
            let c = t.param_str("check");
            format!("check {} {}", if c.is_empty() { "(any)".to_string() } else { c }, t.param_str("on"))
        }
        "trigger.schedule" => format!("schedule {} (local time)", t.param_str("cron")),
        "trigger.webhook" => "webhook on 127.0.0.1 (with token)".into(),
        "trigger.serial" => format!("serial line matching /{}/", t.param_str("pattern")),
        "trigger.plan_step" => format!("plan step ready ({})", t.param_str("owner")),
        "trigger.assistant" => format!("assistant observation {}", t.param_str("kind")),
        "trigger.event" => format!("event {}", t.param_str("topic")),
        other => other.to_string(),
    }
}

/// Everything the frontend needs, as JSON (shipped as a generated file so
/// the palette works without a backend).
pub fn catalog_json() -> Value {
    let topics: Vec<Value> = mn_events::Topic::ALL.iter().map(|t| json!({ "name": t.name(), "available": t.available(), "produced": t.produced() })).collect();
    json!({
        "schema_version": 1,
        "categories": Category::ALL.iter().map(|c| json!({ "id": c.id(), "title": c.title() })).collect::<Vec<_>>(),
        "nodes": catalog(),
        "recipes": recipes(),
        "topics": topics,
        "signals": SIGNALS.iter().map(|(n, a)| json!({ "name": n, "about": a })).collect::<Vec<_>>(),
        "observation_keys": OBSERVATION_KEYS,
        "tool_groups": crate::caps::TOOL_GROUPS.iter().map(|(g, a)| json!({ "group": g, "about": a })).collect::<Vec<_>>(),
        "capabilities": [
            { "form": "tools.<group>", "about": "call gateway tools of that group (approval rules still apply)" },
            { "form": "unattended.<group>", "about": "call state-changing tools of that group when a trigger started the run" },
            { "form": "triggers", "about": "start by itself when its triggers fire" },
            { "form": "webhook", "about": "listen for its webhook on 127.0.0.1" },
            { "form": "ai.local", "about": "call local models" },
            { "form": "ai.paid", "about": "call paid models within the cost limit" },
            { "form": "delegate", "about": "hand work to other agents" },
            { "form": "script", "about": "run sandboxed scripts" }
        ],
        "limits": crate::model::Limits::default(),
    })
}
