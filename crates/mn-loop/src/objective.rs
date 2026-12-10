//! Objective contracts and their delivery.
//!
//! An [`Objective`] is the model-independent contract of one step: the goal
//! (a single canonical instruction text), the named inputs, the exact output
//! shape and the acceptance checks code runs on the output. It is the same
//! for every model. [`delivery_for`] decides only *how* the contract is
//! delivered to a given model: add-on sections (steps, an example, a care
//! note), whether a grammar is sent, temperature, token cap, how many format
//! retries, and which scaffolding strategies wrap it. A big model may meet a
//! contract in one call and a 2B model in eight; the accepted result passes
//! the same checks either way, and a result that does not pass is never
//! accepted.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::model::{ModelProfile, StepRole, Tier};
use crate::rubric::{self, TaskKind};
use crate::strategy::{self, Strategy};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ObjectiveId {
    Answer,
    CitedAnswer,
    Notes,
    Restate,
    PlanOutline,
    StepResult,
    Critique,
    Objection,
    Verdict,
    ExtractClaims,
    Expressions,
    EditBlock,
    PickOption,
    ParamValue,
    Facts,
    SectionText,
    NoteSection,
    /// Sweep: fix exactly one issue with one search/replace block.
    SweepFix,
    /// Cleanup: review the local model's fixes against a fixed findings schema.
    CleanupReview,
    /// Suggest names to search the project for when the question's own words found nothing.
    SearchTerms,
}

pub const ALL_OBJECTIVES: &[ObjectiveId] = &[
    ObjectiveId::Answer,
    ObjectiveId::CitedAnswer,
    ObjectiveId::Notes,
    ObjectiveId::Restate,
    ObjectiveId::PlanOutline,
    ObjectiveId::StepResult,
    ObjectiveId::Critique,
    ObjectiveId::Objection,
    ObjectiveId::Verdict,
    ObjectiveId::ExtractClaims,
    ObjectiveId::Expressions,
    ObjectiveId::EditBlock,
    ObjectiveId::PickOption,
    ObjectiveId::ParamValue,
    ObjectiveId::Facts,
    ObjectiveId::SectionText,
    ObjectiveId::NoteSection,
    ObjectiveId::SweepFix,
    ObjectiveId::CleanupReview,
    ObjectiveId::SearchTerms,
];

/// The assistant's default name. The system is BLADE, the Balanced Linear
/// Action Dev Env; the assistant inside it is Blade unless the user renames it.
pub const DEFAULT_IDENTITY: &str = "Blade";

/// The identity line that opens every Core section. The name is squeezed to
/// one short line (whitespace collapsed, at most 40 characters), so a rename
/// can never add instructions; an empty name falls back to "Blade".
pub fn identity_line(name: &str) -> String {
    let squeezed: String = name.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(40).collect();
    let name = squeezed.trim();
    let name = if name.is_empty() { DEFAULT_IDENTITY } else { name };
    format!("You are {name}, working inside BLADE, the Balanced Linear Action Dev Env.")
}

/// The exact shape of an objective's output.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum OutputSpec {
    Text { max_words: u32 },
    Json { schema: Value },
    Outline { max_steps: usize },
    EditBlocks,
    /// Exactly one SEARCH/REPLACE block.
    OneEditBlock,
    /// One of the lines of the `options` input.
    Choice,
}

/// A check code runs on an output. Identical for every model.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "check", rename_all = "snake_case")]
pub enum Acceptance {
    NonEmpty,
    MaxWords { n: u32 },
    SchemaValid,
    StepsAtMost { n: usize },
    OneOfOptions,
    /// Every edit block applies to the file text the recipe holds.
    EditApplies,
    /// At least one citation, and every citation exists (path:line within
    /// the lines read, or `[n]` within the sources).
    CitationsExist,
    /// Every `source` index refers to a real source.
    SourcesExist,
    NumberInRange { field: String, min: f64, max: f64 },
    /// Every expression evaluates with the calculator.
    ExpressionsEvaluate,
    /// Every `a op b = c` in the text holds (recomputed by the calculator).
    ArithmeticHolds,
    /// The project check passes after the output is applied. Run by the
    /// recipe (it needs tools), not inside a single step.
    CheckPasses,
    /// The rendered model's bounding box moved the way the request says. Run by the recipe.
    BboxMatches,
    /// Exactly one block, for the file being fixed, inside the lines shown.
    OneBlock,
    /// The finders run again and the issue is gone. Run by the recipe.
    IssueGone,
    /// No issue appears that was not there before. Run by the recipe.
    NoNewIssues,
    /// Every project check is no worse than before. Run by the recipe.
    ChecksNoWorse,
    /// Every finding names a listed fix, and every weak or regression
    /// finding says what is wrong.
    FindingsValid,
}

impl Acceptance {
    pub fn describe(&self) -> String {
        match self {
            Acceptance::NonEmpty => "the reply is not empty".into(),
            Acceptance::MaxWords { n } => format!("at most {n} words"),
            Acceptance::SchemaValid => "the JSON matches the schema".into(),
            Acceptance::StepsAtMost { n } => format!("at most {n} steps"),
            Acceptance::OneOfOptions => "the reply is one of the options".into(),
            Acceptance::EditApplies => "every SEARCH part matches the file exactly once".into(),
            Acceptance::CitationsExist => "every citation exists in the sources, and there is at least one".into(),
            Acceptance::SourcesExist => "every source number exists".into(),
            Acceptance::NumberInRange { field, min, max } => format!("{field} is between {min} and {max}"),
            Acceptance::ExpressionsEvaluate => "every expression evaluates on a calculator".into(),
            Acceptance::ArithmeticHolds => "every calculation in the text is recomputed and must be right".into(),
            Acceptance::CheckPasses => "the project check (compiler/tests) passes after the change".into(),
            Acceptance::BboxMatches => "the rendered bounding box changes as requested".into(),
            Acceptance::OneBlock => "exactly one SEARCH/REPLACE block, for FILE, inside the CODE lines shown".into(),
            Acceptance::IssueGone => "the finders run again after the change and the ISSUE must be gone".into(),
            Acceptance::NoNewIssues => "no new issue may appear anywhere in scope".into(),
            Acceptance::ChecksNoWorse => "every project check must be no worse than before".into(),
            Acceptance::FindingsValid => "every finding names a listed fix, and every weak or regression finding says what is wrong".into(),
        }
    }

    /// Checks that need tools and are run by the recipe, not by the step.
    pub fn is_external(&self) -> bool {
        matches!(self, Acceptance::CheckPasses | Acceptance::BboxMatches | Acceptance::IssueGone | Acceptance::NoNewIssues | Acceptance::ChecksNoWorse)
    }
}

/// The contract of one step.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Objective {
    pub id: ObjectiveId,
    /// The task kind it was built for (selects the rubric and care add-on;
    /// never depends on the model).
    pub task: TaskKind,
    pub role: StepRole,
    /// The canonical instruction, one per objective.
    pub goal: String,
    /// Declared inputs, in render order.
    pub inputs: Vec<&'static str>,
    pub output: OutputSpec,
    pub accept: Vec<Acceptance>,
    pub done_when: String,
}

fn obj_schema(props: Value, required: &[&str]) -> Value {
    json!({"type": "object", "properties": props, "required": required})
}

impl Objective {
    /// The contract for `id` on a task of kind `task`.
    pub fn new(id: ObjectiveId, task: TaskKind) -> Objective {
        use Acceptance as A;
        use ObjectiveId as O;
        let (role, goal, inputs, output, mut accept, done): (StepRole, &str, Vec<&'static str>, OutputSpec, Vec<Acceptance>, &str) = match id {
            O::Answer => (
                StepRole::Answerer,
                "Answer the QUESTION. Use CONTEXT, NOTES and CORRECTIONS when they are given. COMPUTED values are exact calculator results: use them as given and do not recompute them.",
                vec!["question", "context", "notes", "computed", "corrections", "draft"],
                OutputSpec::Text { max_words: 200 },
                vec![A::NonEmpty, A::MaxWords { n: 200 }],
                "a non-empty answer that passes every check",
            ),
            O::CitedAnswer => (
                StepRole::Answerer,
                "Answer the QUESTION using only the SOURCES. After each fact, cite the line it comes from as [path:line]. If the SOURCES do not contain the answer, say so in one sentence.",
                vec!["question", "sources", "notes", "corrections", "draft"],
                OutputSpec::Text { max_words: 220 },
                vec![A::NonEmpty, A::MaxWords { n: 220 }, A::CitationsExist],
                "an answer whose every citation points at a line that was read",
            ),
            O::Notes => (
                StepRole::Scratchpad,
                "Write short working notes for the QUESTION: the givens, the unknowns, the approach, and one thing that could make an answer wrong. Do not write the final answer.",
                vec!["question", "context"],
                OutputSpec::Text { max_words: 120 },
                vec![A::NonEmpty, A::MaxWords { n: 120 }],
                "notes the next step can use; shown to the user",
            ),
            O::Restate => (
                StepRole::Restater,
                "Before doing the TASK, restate it in your own words: what must be done, every constraint (numbers, units, names, paths, things to avoid), and what the result is.",
                vec!["task"],
                OutputSpec::Json {
                    schema: obj_schema(
                        json!({"task": {"type": "string"}, "constraints": {"type": "array", "items": {"type": "string"}, "maxItems": 8}, "deliverable": {"type": "string"}}),
                        &["constraints", "deliverable", "task"],
                    ),
                },
                vec![A::SchemaValid],
                "a restatement; code compares it with the task",
            ),
            O::PlanOutline => (
                StepRole::Planner,
                "Split the GOAL into short steps in order, one action per step, each with a visible result.",
                vec!["goal", "context", "corrections"],
                OutputSpec::Outline { max_steps: 6 },
                vec![A::StepsAtMost { n: 6 }],
                "a numbered list of 1 to 6 steps",
            ),
            O::StepResult => (
                StepRole::Worker,
                "Do only the STEP, which is one part of the GOAL. Use RESULTS_SO_FAR. Reply with the result of this step only.",
                vec!["goal", "step", "results_so_far", "context"],
                OutputSpec::Text { max_words: 150 },
                vec![A::NonEmpty, A::MaxWords { n: 150 }],
                "the result of one step",
            ),
            O::Critique => (
                StepRole::Critic,
                "You are a strict reviewer. Find exactly one problem in the DRAFT, the most important one, judged against the RUBRIC and the REQUEST. If there is no real problem, use criterion \"none\".",
                vec!["request", "draft", "rubric"],
                OutputSpec::Json {
                    schema: {
                        let mut ids: Vec<&str> = rubric::rubric(task).iter().map(|c| c.id).collect();
                        ids.push("none");
                        obj_schema(
                            json!({"criterion": {"type": "string", "enum": ids}, "problem": {"type": "string"}, "severity": {"type": "string", "enum": ["high", "low"]}, "fix": {"type": "string"}}),
                            &["criterion", "problem", "severity"],
                        )
                    },
                },
                vec![A::SchemaValid],
                "one problem (or none); code decides whether to revise",
            ),
            O::Objection => (
                StepRole::Skeptic,
                "You are a skeptic. Give the strongest reason the ANSWER to the QUESTION could be wrong. Set wrong to \"yes\" only if you are confident it is wrong, and then give a better answer.",
                vec!["question", "answer", "context"],
                OutputSpec::Json {
                    schema: obj_schema(
                        json!({"wrong": {"type": "string", "enum": ["yes", "no"]}, "objection": {"type": "string"}, "better": {"type": "string"}}),
                        &["objection", "wrong"],
                    ),
                },
                vec![A::SchemaValid],
                "an objection with a yes/no flag",
            ),
            O::Verdict => (
                StepRole::Judge,
                "Decide whether the ANSWER correctly answers the QUESTION, taking the OBJECTION into account. Reply yes or no, and one line why.",
                vec!["question", "answer", "objection"],
                OutputSpec::Json { schema: obj_schema(json!({"verdict": {"type": "string", "enum": ["yes", "no"]}, "why": {"type": "string"}}), &["verdict", "why"]) },
                vec![A::SchemaValid],
                "yes or no",
            ),
            O::ExtractClaims => (
                StepRole::Extractor,
                "List the checkable claims in the DRAFT, at most 5: arithmetic (kind \"calc\": the expression in expr, the stated result in expect), facts about project files (kind \"file\": path, and the text expected in it in expect), and facts a search would confirm (kind \"search\": query). Copy numbers exactly as the DRAFT states them.",
                vec!["draft"],
                OutputSpec::Json {
                    schema: obj_schema(
                        json!({"claims": {"type": "array", "maxItems": 5, "items": obj_schema(
                            json!({"kind": {"type": "string", "enum": ["calc", "file", "search"]}, "text": {"type": "string"}, "expr": {"type": "string"}, "expect": {"type": "string"}, "path": {"type": "string"}, "query": {"type": "string"}}),
                            &["kind", "text"])}}),
                        &["claims"],
                    ),
                },
                vec![A::SchemaValid],
                "a list of claims code can check with tools",
            ),
            O::Expressions => (
                StepRole::Extractor,
                "Write the arithmetic needed to answer the QUESTION as calculator expressions, one per unknown, using the numbers from the QUESTION (units such as V, A, ohm, k, m, u are allowed). Do not compute the results.",
                vec!["question", "notes"],
                OutputSpec::Json {
                    schema: obj_schema(
                        json!({"steps": {"type": "array", "maxItems": 4, "items": obj_schema(json!({"name": {"type": "string"}, "expr": {"type": "string"}}), &["expr", "name"])}}),
                        &["steps"],
                    ),
                },
                vec![A::SchemaValid, A::ExpressionsEvaluate],
                "expressions the calculator evaluates",
            ),
            O::EditBlock => (
                StepRole::Editor,
                "Write the SEARCH/REPLACE block(s) that make this one change to FILE: the PROBLEM. Change only what is needed for it.",
                vec!["goal", "problem", "file", "code"],
                OutputSpec::EditBlocks,
                vec![A::EditApplies],
                "edit blocks that apply cleanly",
            ),
            O::PickOption => (
                StepRole::Chooser,
                "Choose the one option from OPTIONS that best fits the GOAL.",
                vec!["goal", "options", "context"],
                OutputSpec::Choice,
                vec![A::OneOfOptions],
                "exactly one of the options",
            ),
            O::ParamValue => (
                StepRole::Worker,
                "Give the new value of the PARAMETER that carries out the REQUEST. Use the model's units (usually mm).",
                vec!["request", "parameter", "current", "computed", "context"],
                OutputSpec::Json { schema: obj_schema(json!({"value": {"type": "number"}, "why": {"type": "string"}}), &["value"]) },
                vec![A::SchemaValid, A::NumberInRange { field: "value".into(), min: 0.0, max: 10000.0 }],
                "a number in range",
            ),
            O::Facts => (
                StepRole::Extractor,
                "From the numbered SOURCES, list the facts that answer the SECTION of the QUESTION, at most 6, each with the number of the source it comes from. Use only what the sources say.",
                vec!["question", "section", "sources"],
                OutputSpec::Json {
                    schema: obj_schema(
                        json!({"facts": {"type": "array", "maxItems": 6, "items": obj_schema(json!({"fact": {"type": "string"}, "source": {"type": "integer"}}), &["fact", "source"])}}),
                        &["facts"],
                    ),
                },
                vec![A::SchemaValid, A::SourcesExist],
                "facts tied to real sources",
            ),
            O::SectionText => (
                StepRole::Writer,
                "Write the SECTION from the FACTS only. Put the source number after each fact, like [2].",
                vec!["question", "section", "facts"],
                OutputSpec::Text { max_words: 140 },
                vec![A::NonEmpty, A::MaxWords { n: 140 }, A::CitationsExist],
                "a cited section",
            ),
            O::NoteSection => (
                StepRole::Writer,
                "Write only the SECTION of a note about the TOPIC: plain Markdown, no heading. Do not repeat the EARLIER sections.",
                vec!["topic", "template", "section", "earlier", "corrections"],
                OutputSpec::Text { max_words: 120 },
                vec![A::NonEmpty, A::MaxWords { n: 120 }],
                "one filled section",
            ),
            O::SweepFix => (
                StepRole::Editor,
                "Fix exactly the ISSUE and nothing else. It is in FILE at the line it names; CODE shows the lines around it with line numbers. EARLIER, when given, says why an earlier attempt was rejected. Reply with one SEARCH/REPLACE block for FILE: copy the lines to change from CODE into SEARCH (without the line numbers) and put the fixed lines in REPLACE.",
                vec!["issue", "file", "code", "earlier"],
                OutputSpec::OneEditBlock,
                vec![A::EditApplies, A::OneBlock, A::IssueGone, A::NoNewIssues, A::ChecksNoWorse],
                "one block that removes the issue and makes nothing worse",
            ),
            O::CleanupReview => (
                StepRole::Cleanup,
                "Review the FIXES a smaller model made. Each fix lists the ISSUE it was for and its diff. For each fix decide: ok (it really fixes the issue), weak (it hides the issue instead of fixing it, for example deletes a TODO without doing it or silences a warning) or regression (it breaks behaviour). Give the problem for every weak or regression fix.",
                vec!["fixes"],
                OutputSpec::Json {
                    schema: obj_schema(
                        json!({"findings": {"type": "array", "maxItems": 12, "items": obj_schema(
                            json!({"fix": {"type": "integer"}, "verdict": {"type": "string", "enum": ["ok", "weak", "regression"]}, "problem": {"type": "string"}}),
                            &["fix", "verdict"])}}),
                        &["findings"],
                    ),
                },
                vec![A::SchemaValid, A::FindingsValid],
                "one verdict per fix; code redoes the weak ones under the fix contract",
            ),
            O::SearchTerms => (
                StepRole::Extractor,
                "Suggest up to 5 words or names to search the project's files for, to find what answers the QUESTION. TRIED lists searches that found nothing: suggest different ones, such as likely constant, variable, function or file names.",
                vec!["question", "tried"],
                OutputSpec::Json { schema: obj_schema(json!({"terms": {"type": "array", "maxItems": 5, "items": {"type": "string"}}}), &["terms"]) },
                vec![A::SchemaValid],
                "search terms code can try",
            ),
        };
        if id == O::Answer && task == TaskKind::Math {
            accept.push(A::ArithmeticHolds);
        }
        Objective { id, task, role, goal: goal.to_string(), inputs, output, accept, done_when: done.to_string() }
    }

    /// Add a recipe-level acceptance check (e.g. [`Acceptance::CheckPasses`]).
    pub fn with(mut self, a: Acceptance) -> Self {
        if !self.accept.contains(&a) {
            self.accept.push(a);
        }
        self
    }

    /// Canonical instruction block with the default identity: identical for
    /// every model.
    pub fn core_text(&self) -> String {
        self.core_text_for(DEFAULT_IDENTITY)
    }

    /// Canonical instruction block for an assistant named `identity_name`:
    /// identical for every model and size class.
    pub fn core_text_for(&self, identity_name: &str) -> String {
        let checks: Vec<String> = self.accept.iter().map(|a| a.describe()).collect();
        format!("{}\n{}\n\nYour output is checked by code: {}.", identity_line(identity_name), self.goal, checks.join("; "))
    }

    /// Output format block: identical for every model.
    pub fn format_text(&self) -> String {
        match &self.output {
            OutputSpec::Text { max_words } => format!("Output: plain text only, at most {max_words} words."),
            OutputSpec::Json { schema } => format!("Output: one JSON object matching this schema, and nothing else:\n{}", mn_tune::canonical_json(schema)),
            OutputSpec::Outline { max_steps } => format!("Output: a numbered list, one short step per line (\"1. ...\"), at most {max_steps} steps, nothing else."),
            OutputSpec::EditBlocks => format!("Output:\n{}", mn_tune::edits::EDIT_RULES),
            OutputSpec::OneEditBlock => format!("Output:\n{ONE_EDIT_RULES}"),
            OutputSpec::Choice => "Output: exactly one option from OPTIONS, copied exactly, nothing else.".into(),
        }
    }
}

/// Format rules for [`OutputSpec::OneEditBlock`].
pub const ONE_EDIT_RULES: &str = "\
Exactly one SEARCH/REPLACE block, and nothing else:
path/to/file.ext
<<<<<<< SEARCH
the existing lines, copied exactly from CODE (same indentation, no line numbers)
=======
the fixed lines
>>>>>>> REPLACE

Rules:
- Put the file path alone on the line before <<<<<<< SEARCH.
- SEARCH must match the file exactly once: include a neighbouring line if the text appears more than once.
- Change only the lines the issue needs; do not touch anything else.
- To delete lines, leave the part between ======= and >>>>>>> REPLACE empty.
- Do not use \"...\" or comments like \"rest of code unchanged\".";

/// Named inputs for a step.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Inputs(pub BTreeMap<String, String>);

impl Inputs {
    pub fn new() -> Self {
        Inputs::default()
    }
    pub fn with(mut self, k: &str, v: impl Into<String>) -> Self {
        self.set(k, v);
        self
    }
    pub fn set(&mut self, k: &str, v: impl Into<String>) {
        let v = v.into();
        if v.trim().is_empty() {
            self.0.remove(k);
        } else {
            self.0.insert(k.to_string(), v);
        }
    }
    pub fn get(&self, k: &str) -> Option<&str> {
        self.0.get(k).map(String::as_str)
    }
    /// Append a paragraph to an input.
    pub fn push(&mut self, k: &str, v: &str) {
        let joined = match self.get(k) {
            Some(old) => format!("{old}\n{v}"),
            None => v.to_string(),
        };
        self.set(k, joined);
    }
    pub fn options(&self) -> Vec<String> {
        self.get("options").map(|o| o.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect()).unwrap_or_default()
    }
}

// ---------------------------------------------------------------------------
// Delivery
// ---------------------------------------------------------------------------

/// Extra prompt sections for smaller models. They add structure; they never
/// change the goal, the inputs, the output shape or the checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Addon {
    Steps,
    Example,
    Care,
}

/// How an objective is delivered to one model.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Delivery {
    pub tier: Tier,
    pub use_grammar: bool,
    pub addons: Vec<Addon>,
    pub temperature: f32,
    pub max_tokens: u32,
    /// Re-asks with feedback after a reply fails its checks.
    pub format_retries: u32,
    /// Strategies that wrap this kind of step for this tier (`Runner::start`
    /// takes the run's default stack from the core step's delivery).
    pub scaffolding: Vec<Strategy>,
}

/// Delivery for `obj` on `profile`. Only this adapts by model.
pub fn delivery_for(obj: &Objective, profile: &ModelProfile) -> Delivery {
    let tier = profile.tier;
    let addons = match tier {
        Tier::Tiny => vec![Addon::Steps, Addon::Example, Addon::Care],
        Tier::Small => vec![Addon::Example, Addon::Care],
        Tier::Large | Tier::Cloud => vec![],
    };
    let (temperature, max_tokens) = match &obj.output {
        OutputSpec::Text { max_words } => (0.3, max_words * 2 + 40),
        OutputSpec::Json { .. } => (0.1, if matches!(obj.id, ObjectiveId::Restate | ObjectiveId::Facts | ObjectiveId::ExtractClaims | ObjectiveId::CleanupReview) { 420 } else { 300 }),
        OutputSpec::Outline { .. } => (0.1, 240),
        OutputSpec::EditBlocks => (0.15, 700),
        OutputSpec::OneEditBlock => (0.15, 500),
        OutputSpec::Choice => (0.0, 48),
    };
    let has_grammar = matches!(obj.output, OutputSpec::Json { .. } | OutputSpec::Outline { .. } | OutputSpec::Choice);
    Delivery {
        tier,
        use_grammar: profile.grammar && has_grammar,
        addons,
        temperature,
        max_tokens,
        format_retries: if tier <= Tier::Small { 2 } else { 1 },
        scaffolding: strategy::select(obj.task, tier),
    }
}

// ---------------------------------------------------------------------------
// Rendering
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SectionKind {
    /// The canonical instruction and the checks.
    Core,
    /// The exact output shape.
    Format,
    Addon(Addon),
    Inputs,
    Feedback,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Section {
    pub kind: SectionKind,
    pub text: String,
}

/// A rendered step prompt.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Prompt {
    pub sections: Vec<Section>,
    pub grammar: Option<String>,
}

impl Prompt {
    pub fn section(&self, kind: SectionKind) -> Option<&str> {
        self.sections.iter().find(|s| s.kind == kind).map(|s| s.text.as_str())
    }
    /// System message: core, format, add-ons. User message: inputs, feedback.
    pub fn messages(&self) -> Vec<crate::model::Msg> {
        let join = |user: bool| {
            self.sections.iter().filter(|s| matches!(s.kind, SectionKind::Inputs | SectionKind::Feedback) == user).map(|s| s.text.as_str()).collect::<Vec<_>>().join("\n\n")
        };
        vec![crate::model::Msg::system(join(false)), crate::model::Msg::user(join(true))]
    }
}

fn steps_addon(output: &OutputSpec) -> &'static str {
    match output {
        OutputSpec::Text { .. } => "How to do it: 1) find what you need in the inputs, 2) write short plain sentences, 3) stop when the job is done.",
        OutputSpec::Json { .. } => "How to do it: 1) read the inputs, 2) fill every required field, 3) reply with the JSON object only: no explanation, no code fence.",
        OutputSpec::Outline { .. } => "How to do it: 1) decide what has to happen first, 2) write one action per line, 3) no sub-points, no explanation.",
        OutputSpec::EditBlocks => "How to do it: 1) find the exact lines in CODE, 2) copy them into SEARCH unchanged and without the line numbers, 3) put the corrected lines in REPLACE.",
        OutputSpec::OneEditBlock => "How to do it: 1) find the line the ISSUE names in CODE, 2) copy that line (and a neighbour if needed) into SEARCH without the line numbers, 3) write the fixed lines in REPLACE, 4) reply with that one block only.",
        OutputSpec::Choice => "How to do it: compare each option with the GOAL, then reply with the option text only.",
    }
}

fn example_addon(id: ObjectiveId) -> &'static str {
    use ObjectiveId as O;
    match id {
        O::Answer => "Example: QUESTION: What does GND mean? Reply: Ground, the 0 V reference all voltages are measured from.",
        O::CitedAnswer => "Example reply: The LED is on pin 13 [src/main.ino:4] and blinks every 500 ms [src/main.ino:9].",
        O::Notes => "Example: Givens: 5 V supply, LED 2 V at 20 mA. Unknown: resistor. Approach: Ohm's law on the 3 V drop. Risk: mA vs A.",
        O::Restate => "Example: {\"constraints\":[\"3 mm\",\"keep the base unchanged\"],\"deliverable\":\"edited lid.scad\",\"task\":\"make the lid thicker\"}",
        O::PlanOutline => "Example:\n1. Read the current pin setup\n2. Add the button input\n3. Build and fix errors",
        O::StepResult => "Example: STEP: list the pins used. Reply: Pins used: 2 (button), 13 (LED).",
        O::Critique => "Example: {\"criterion\":\"errors\",\"fix\":\"return early when read() < 0\",\"problem\":\"read() result is not checked\",\"severity\":\"high\"}",
        O::Objection => "Example: {\"better\":\"\",\"objection\":\"the units might be mA, but the answer states A correctly\",\"wrong\":\"no\"}",
        O::Verdict => "Example: {\"verdict\":\"yes\",\"why\":\"the objection does not apply\"}",
        O::ExtractClaims => "Example: {\"claims\":[{\"expect\":\"0.015\",\"expr\":\"3.3/220\",\"kind\":\"calc\",\"text\":\"3.3/220 = 0.015\"}]}",
        O::Expressions => "Example: {\"steps\":[{\"expr\":\"(5-2)/150\",\"name\":\"current\"}]}",
        O::EditBlock => "Example:\nsrc/main.cpp\n<<<<<<< SEARCH\n  int x = 1\n=======\n  int x = 1;\n>>>>>>> REPLACE",
        O::PickOption => "Example: OPTIONS: 1. a.scad 2. b.scad. Reply: b.scad",
        O::ParamValue => "Example: {\"value\":42,\"why\":\"2 mm wider\"}",
        O::Facts => "Example: {\"facts\":[{\"fact\":\"The ESP32-C3 has one RISC-V core\",\"source\":2}]}",
        O::SectionText => "Example: The ESP32-C3 has a single RISC-V core [2] running at up to 160 MHz [1].",
        O::NoteSection => "Example (section 'Next steps'):\n- Order the 10 kOhm resistors\n- Re-test with the scope",
        O::SweepFix => "Example: ISSUE: src/main.c:3: error: expected ';' after declaration. Reply:\nsrc/main.c\n<<<<<<< SEARCH\n  int x = 1\n=======\n  int x = 1;\n>>>>>>> REPLACE",
        O::CleanupReview => "Example: {\"findings\":[{\"fix\":1,\"verdict\":\"ok\"},{\"fix\":2,\"problem\":\"deletes the TODO instead of handling the overflow\",\"verdict\":\"weak\"}]}",
        O::SearchTerms => "Example: QUESTION: Which pin is the buzzer on? TRIED: buzzer, pin. Reply: {\"terms\":[\"BUZZER_PIN\",\"beeper\",\"tone\"]}",
    }
}

fn gbnf_literal(s: &str) -> String {
    let mut out = String::from("\"");
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Render `obj` for `delivery` with the default identity. `feedback` lists
/// what failed last time.
pub fn render(obj: &Objective, delivery: &Delivery, inputs: &Inputs, feedback: &[String]) -> Prompt {
    render_as(obj, DEFAULT_IDENTITY, delivery, inputs, feedback)
}

/// Render `obj` for `delivery` for an assistant named `identity_name`.
pub fn render_as(obj: &Objective, identity_name: &str, delivery: &Delivery, inputs: &Inputs, feedback: &[String]) -> Prompt {
    let mut sections = vec![Section { kind: SectionKind::Core, text: obj.core_text_for(identity_name) }, Section { kind: SectionKind::Format, text: obj.format_text() }];
    for a in &delivery.addons {
        let text = match a {
            Addon::Steps => steps_addon(&obj.output).to_string(),
            Addon::Example => example_addon(obj.id).to_string(),
            Addon::Care => rubric::care_addon(obj.task, &obj.accept),
        };
        sections.push(Section { kind: SectionKind::Addon(*a), text });
    }
    let mut body = Vec::new();
    for k in &obj.inputs {
        let Some(v) = inputs.get(k) else { continue };
        let v = if *k == "options" { inputs.options().iter().enumerate().map(|(i, o)| format!("{}. {o}", i + 1)).collect::<Vec<_>>().join("\n") } else { v.to_string() };
        body.push(format!("## {}\n{}", k.to_uppercase(), v));
    }
    sections.push(Section { kind: SectionKind::Inputs, text: body.join("\n\n") });
    if !feedback.is_empty() {
        let fb: Vec<String> = feedback.iter().map(|f| format!("- {f}")).collect();
        sections.push(Section { kind: SectionKind::Feedback, text: format!("## FEEDBACK ON YOUR LAST REPLY (fix this)\n{}", fb.join("\n")) });
    }
    let grammar = if !delivery.use_grammar {
        None
    } else {
        match &obj.output {
            OutputSpec::Json { schema } => Some(mn_tune::grammar::json_schema_gbnf(schema)),
            OutputSpec::Outline { max_steps } => Some(mn_tune::grammar::plan_outline_gbnf(*max_steps)),
            OutputSpec::Choice => {
                let opts = inputs.options();
                (!opts.is_empty()).then(|| format!("root ::= {}\n", opts.iter().map(|o| gbnf_literal(o)).collect::<Vec<_>>().join(" | ")))
            }
            _ => None,
        }
    };
    Prompt { sections, grammar }
}

// ---------------------------------------------------------------------------
// Parsing and acceptance
// ---------------------------------------------------------------------------

/// What code knows when it judges an output.
#[derive(Debug, Clone, Default)]
pub struct AcceptCtx {
    /// path → (first, last) line read; for `[path:line]` citations.
    pub citable: BTreeMap<String, (u32, u32)>,
    /// Number of numbered sources; for `[n]` citations and `source` fields.
    pub sources: usize,
    /// path → current text; for [`Acceptance::EditApplies`].
    pub files: BTreeMap<String, String>,
    /// Path used for edit blocks that name none.
    pub default_path: Option<String>,
    /// First and last line of the CODE shown, for [`Acceptance::OneBlock`].
    pub window: Option<(usize, usize)>,
    /// Number of fixes listed, for [`Acceptance::FindingsValid`].
    pub fixes: usize,
}

fn strip_think(text: &str) -> String {
    let mut s = text.to_string();
    while let (Some(a), Some(b)) = (s.find("<think>"), s.find("</think>")) {
        if b < a {
            break;
        }
        s.replace_range(a..b + "</think>".len(), "");
    }
    s.trim().to_string()
}

/// Read the reply into the objective's output shape.
pub fn parse_output(obj: &Objective, inputs: &Inputs, text: &str) -> Result<Value, String> {
    let text = strip_think(text);
    match &obj.output {
        OutputSpec::Text { .. } => {
            let t = text.trim_matches('`').trim();
            Ok(Value::String(t.to_string()))
        }
        OutputSpec::Json { schema } => {
            let (start, end) = (text.find('{'), text.rfind('}'));
            let slice = match (start, end) {
                (Some(a), Some(b)) if b > a => &text[a..=b],
                (Some(a), _) => &text[a..],
                _ => return Err("the reply has no JSON object; reply with only the JSON object".into()),
            };
            let (v, _) = mn_tune::grammar::loose_json(slice).ok_or("the JSON could not be read; reply with only one valid JSON object")?;
            let (v, _) = mn_tune::grammar::repair_args(&v, schema);
            Ok(v)
        }
        OutputSpec::Outline { .. } => {
            let re = regex::Regex::new(r"^\s*(?:\d+[.)]|[-*])\s+(.+?)\s*$").expect("static regex");
            let steps: Vec<Value> = text.lines().filter_map(|l| re.captures(l).map(|c| Value::String(c[1].to_string()))).collect();
            if steps.is_empty() {
                return Err("no numbered steps found; write \"1. ...\" one step per line".into());
            }
            Ok(Value::Array(steps))
        }
        OutputSpec::EditBlocks | OutputSpec::OneEditBlock => {
            let blocks = mn_tune::edits::parse_blocks(&text);
            if blocks.is_empty() {
                return Err("no SEARCH/REPLACE block found; use the exact block format".into());
            }
            Ok(Value::Array(blocks.into_iter().map(|b| json!({"path": b.path, "search": b.search, "replace": b.replace})).collect()))
        }
        OutputSpec::Choice => {
            let opts = inputs.options();
            let t = text.trim().trim_matches(|c: char| c == '"' || c == '`' || c == '.').trim();
            let t = t.strip_prefix("Reply:").unwrap_or(t).trim();
            if let Some(o) = opts.iter().find(|o| o.as_str() == t) {
                return Ok(Value::String(o.clone()));
            }
            if let Some(o) = opts.iter().find(|o| o.eq_ignore_ascii_case(t)) {
                return Ok(Value::String(o.clone()));
            }
            let num = t.trim_end_matches([')', '.']);
            if let Ok(i) = num.parse::<usize>() {
                if (1..=opts.len()).contains(&i) {
                    return Ok(Value::String(opts[i - 1].clone()));
                }
            }
            let stripped = t.split_once(". ").filter(|(n, _)| n.chars().all(|c| c.is_ascii_digit())).map(|(_, r)| r).unwrap_or(t);
            if let Some(o) = opts.iter().find(|o| o.as_str() == stripped) {
                return Ok(Value::String(o.clone()));
            }
            let lower = t.to_lowercase();
            let inside: Vec<&String> = opts.iter().filter(|o| lower.contains(&o.to_lowercase())).collect();
            if inside.len() == 1 {
                return Ok(Value::String(inside[0].clone()));
            }
            Err(format!("\"{}\" is not one of the options; reply with one of: {}", crate::util::clip(t, 60), opts.join(" | ")))
        }
    }
}

/// Minimal JSON-schema validation (type, required, properties, enum, items,
/// maxItems), enough for the objective schemas.
pub fn validate(schema: &Value, v: &Value, at: &str) -> Vec<String> {
    let mut out = Vec::new();
    let here = if at.is_empty() { "the reply".to_string() } else { at.to_string() };
    if let Some(e) = schema.get("enum").and_then(Value::as_array) {
        if !e.contains(v) {
            out.push(format!("{here} must be one of {}", e.iter().map(|x| x.to_string()).collect::<Vec<_>>().join(", ")));
        }
        return out;
    }
    match schema.get("type").and_then(Value::as_str) {
        Some("object") => {
            let Some(obj) = v.as_object() else {
                out.push(format!("{here} must be an object"));
                return out;
            };
            for r in schema.get("required").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str) {
                if !obj.contains_key(r) || obj[r].is_null() {
                    out.push(format!("missing required field \"{r}\""));
                }
            }
            if let Some(props) = schema.get("properties").and_then(Value::as_object) {
                for (k, s) in props {
                    if let Some(x) = obj.get(k).filter(|x| !x.is_null()) {
                        out.extend(validate(s, x, &format!("{}{k}", if at.is_empty() { String::new() } else { format!("{at}.") })));
                    }
                }
            }
        }
        Some("array") => {
            let Some(arr) = v.as_array() else {
                out.push(format!("{here} must be a list"));
                return out;
            };
            if let Some(m) = schema.get("maxItems").and_then(Value::as_u64) {
                if arr.len() as u64 > m {
                    out.push(format!("{here} has {} items; at most {m}", arr.len()));
                }
            }
            if let Some(items) = schema.get("items") {
                for (i, x) in arr.iter().enumerate() {
                    out.extend(validate(items, x, &format!("{here}[{i}]")));
                }
            }
        }
        Some("string") if !v.is_string() => out.push(format!("{here} must be a string")),
        Some("number") if !v.is_number() => out.push(format!("{here} must be a number")),
        Some("integer") if !(v.is_i64() || v.is_u64()) => out.push(format!("{here} must be an integer")),
        _ => {}
    }
    out
}

/// `[path:line]` / `[path:a-b]` citations in `text`.
pub fn path_citations(text: &str) -> Vec<(String, u32, u32)> {
    let re = regex::Regex::new(r"\[([^\[\]\s:]+\.[A-Za-z0-9]+):(\d+)(?:-(\d+))?\]").expect("static regex");
    re.captures_iter(text)
        .filter_map(|c| {
            let a: u32 = c[2].parse().ok()?;
            let b: u32 = c.get(3).and_then(|m| m.as_str().parse().ok()).unwrap_or(a);
            Some((c[1].to_string(), a, b))
        })
        .collect()
}

/// `[n]` citations in `text`.
pub fn number_citations(text: &str) -> Vec<usize> {
    let re = regex::Regex::new(r"\[(\d{1,2})\]").expect("static regex");
    re.captures_iter(text).filter_map(|c| c[1].parse().ok()).collect()
}

/// Edit blocks from a parsed EditBlocks value.
pub fn edit_blocks(v: &Value, default_path: Option<&str>) -> Vec<mn_tune::edits::EditBlock> {
    v.as_array()
        .into_iter()
        .flatten()
        .map(|b| mn_tune::edits::EditBlock {
            path: b.get("path").and_then(Value::as_str).map(str::to_string).or_else(|| default_path.map(str::to_string)),
            search: b.get("search").and_then(Value::as_str).unwrap_or("").to_string(),
            replace: b.get("replace").and_then(Value::as_str).unwrap_or("").to_string(),
        })
        .collect()
}

/// Apply parsed edit blocks to the files in `ctx`; path → new text.
pub fn apply_edits(v: &Value, ctx: &AcceptCtx) -> Result<BTreeMap<String, String>, String> {
    let mut out: BTreeMap<String, String> = BTreeMap::new();
    for b in edit_blocks(v, ctx.default_path.as_deref()) {
        let path = b.path.clone().unwrap_or_default();
        let key = ctx.files.keys().find(|k| **k == path || k.ends_with(&format!("/{path}")) || path.ends_with(&format!("/{}", k))).cloned().or_else(|| ctx.default_path.clone().filter(|_| ctx.files.len() == 1));
        let Some(key) = key else { return Err(format!("the block names {path:?}, but the file being edited is {}", ctx.files.keys().cloned().collect::<Vec<_>>().join(", "))) };
        let current = out.get(&key).cloned().unwrap_or_else(|| ctx.files[&key].clone());
        if b.search.trim().is_empty() && !current.trim().is_empty() {
            return Err("SEARCH is empty, which would append; copy the lines to change into SEARCH".into());
        }
        let numbered = b.search.lines().filter(|l| !l.trim().is_empty()).all(|l| l.trim_start().split_once('|').is_some_and(|(n, _)| n.trim().parse::<u32>().is_ok()));
        let applied = match mn_tune::edits::apply(&current, &b) {
            Ok(a) => a,
            Err(_) if numbered => return Err("SEARCH contains line numbers (\"12|\"); copy the code without them".into()),
            Err(e) => return Err(e.feedback(Some(&key))),
        };
        if applied.text == current {
            return Err("the block changes nothing".into());
        }
        out.insert(key, applied.text);
    }
    Ok(out)
}

fn same_file(a: &str, b: &str) -> bool {
    a == b || a.ends_with(&format!("/{b}")) || b.ends_with(&format!("/{a}"))
}

/// [`Acceptance::OneBlock`]: exactly one block, for the file being fixed,
/// whose SEARCH lies inside the CODE window.
fn one_block_problems(out: &Value, ctx: &AcceptCtx) -> Vec<String> {
    let blocks = edit_blocks(out, ctx.default_path.as_deref());
    if blocks.len() != 1 {
        return vec![format!("{} blocks; reply with exactly one SEARCH/REPLACE block", blocks.len())];
    }
    let b = &blocks[0];
    let Some(want) = ctx.default_path.as_deref() else { return vec![] };
    let got = b.path.as_deref().unwrap_or(want);
    if !same_file(want, got) {
        return vec![format!("the block names {got}, but the issue is in {want}; edit {want} only")];
    }
    if let (Some((lo, hi)), Some(text)) = (ctx.window, ctx.files.get(want)) {
        if let Ok(a) = mn_tune::edits::apply(text, b) {
            let n = b.search.lines().count().max(1);
            let (s, e) = (a.line_start, a.line_start + n - 1);
            if s < lo || e > hi {
                return vec![format!("the SEARCH text is at lines {s}-{e}, outside the CODE lines {lo}-{hi}; change only the lines shown")];
            }
        }
    }
    vec![]
}

/// Problems with `out` under `obj`'s in-step checks (external ones skipped).
pub fn accept(obj: &Objective, inputs: &Inputs, out: &Value, ctx: &AcceptCtx) -> Vec<String> {
    let mut p = Vec::new();
    let text = out.as_str().unwrap_or("");
    for a in &obj.accept {
        match a {
            Acceptance::NonEmpty => {
                if out.is_null() || (out.is_string() && text.trim().is_empty()) {
                    p.push("the reply is empty".into());
                }
            }
            Acceptance::MaxWords { n } => {
                let w = text.split_whitespace().count() as u32;
                if w > *n {
                    p.push(format!("too long: {w} words, at most {n}"));
                }
            }
            Acceptance::SchemaValid => {
                if let OutputSpec::Json { schema } = &obj.output {
                    p.extend(validate(schema, out, ""));
                }
            }
            Acceptance::StepsAtMost { n } => {
                let k = out.as_array().map_or(0, Vec::len);
                if k > *n {
                    p.push(format!("{k} steps; at most {n}"));
                }
            }
            Acceptance::OneOfOptions => {
                if !inputs.options().iter().any(|o| Some(o.as_str()) == out.as_str()) {
                    p.push("the reply is not one of the options".into());
                }
            }
            Acceptance::EditApplies => {
                if let Err(e) = apply_edits(out, ctx) {
                    p.push(e);
                }
            }
            Acceptance::CitationsExist => {
                if ctx.sources > 0 {
                    let cites = number_citations(text);
                    if cites.is_empty() {
                        p.push("no citations; put the source number after each fact, like [1]".into());
                    }
                    for n in cites {
                        if n == 0 || n > ctx.sources {
                            p.push(format!("[{n}] is not a source; there are {} sources", ctx.sources));
                        }
                    }
                } else {
                    let cites = path_citations(text);
                    if cites.is_empty() {
                        p.push("no citations; cite each fact as [path:line] from the SOURCES".into());
                    }
                    for (path, a, b) in cites {
                        let hit = ctx.citable.iter().find(|(k, _)| **k == path || k.ends_with(&format!("/{path}")));
                        match hit {
                            None => p.push(format!("[{path}:{a}] cites a file that was not read")),
                            Some((k, (lo, hi))) if a < *lo || b > *hi => p.push(format!("[{path}:{a}] is outside the lines read from {k} ({lo}-{hi})")),
                            _ => {}
                        }
                    }
                }
            }
            Acceptance::SourcesExist => {
                for f in out.get("facts").and_then(Value::as_array).into_iter().flatten() {
                    let s = f.get("source").and_then(Value::as_u64).unwrap_or(0) as usize;
                    if s == 0 || s > ctx.sources {
                        p.push(format!("source {s} does not exist; there are {} sources", ctx.sources));
                    }
                }
            }
            Acceptance::NumberInRange { field, min, max } => match out.get(field).and_then(Value::as_f64) {
                Some(x) if x >= *min && x <= *max => {}
                Some(x) => p.push(format!("{field} = {x} is out of range ({min} to {max})")),
                None => p.push(format!("{field} must be a number")),
            },
            Acceptance::ExpressionsEvaluate => {
                for s in out.get("steps").and_then(Value::as_array).into_iter().flatten() {
                    let e = s.get("expr").and_then(Value::as_str).unwrap_or("");
                    if crate::util::calc(e).is_none() {
                        p.push(format!("the calculator cannot evaluate \"{e}\"; use numbers, + - * / ( ) and units"));
                    }
                }
            }
            Acceptance::ArithmeticHolds => {
                for m in crate::strategy::wrong_arithmetic(text) {
                    p.push(format!("{} is wrong: the calculator gives {}", m.stated_text, m.actual));
                }
            }
            Acceptance::OneBlock => p.extend(one_block_problems(out, ctx)),
            Acceptance::FindingsValid => {
                for f in out.get("findings").and_then(Value::as_array).into_iter().flatten() {
                    let n = f.get("fix").and_then(Value::as_u64).unwrap_or(0) as usize;
                    if n == 0 || n > ctx.fixes {
                        p.push(format!("fix {n} is not in the list; the fixes are numbered 1 to {}", ctx.fixes));
                    }
                    let verdict = f.get("verdict").and_then(Value::as_str).unwrap_or("");
                    if verdict != "ok" && f.get("problem").and_then(Value::as_str).is_none_or(|t| t.trim().is_empty()) {
                        p.push(format!("fix {n} is marked {verdict}: say what the problem is"));
                    }
                }
            }
            Acceptance::CheckPasses | Acceptance::BboxMatches | Acceptance::IssueGone | Acceptance::NoNewIssues | Acceptance::ChecksNoWorse => {}
        }
    }
    p
}
