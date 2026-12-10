//! Plans shared by the human and the AI (`mn-workflow`): one SQLite store
//! per project (`.maker/plans.db`), the `plans_*` commands (actor Human),
//! the `plan_*` AI tools (actor Ai, group `plans`) and the
//! `plans://changed {id}` event after every write.
//!
//! The permission rules (the AI never closes a human step, never lowers a
//! risk, never undoes the human) live in `Plan::apply`; errors from it are
//! returned to the model verbatim.

use super::{AppState, CmdResult};
use chrono::NaiveDateTime;
use mn_mcp::{Gateway, Safety, ToolError, ToolSpec};
use mn_workflow::views::{self, Board, CanvasEdit, CardMove, GroupBy, MindEdit};
use mn_workflow::{Actor, Owner, Plan, Progress, Problem, StepRef, Store, Toolbox};
use serde::Serialize;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, Manager, State};

/// The store of the open project, opened on first use.
#[derive(Default)]
pub struct PlansState {
    slot: Mutex<Option<(PathBuf, Store)>>,
}

impl PlansState {
    pub(crate) fn with<R>(&self, root: &Path, f: impl FnOnce(&mut Store) -> Result<R, String>) -> Result<R, String> {
        let mut g = self.slot.lock().unwrap();
        if g.as_ref().is_none_or(|(r, _)| r != root) {
            *g = Some((root.to_path_buf(), Store::open(root).map_err(|e| e.to_string())?));
        }
        // Single writer with blade-daemon (docs/integration.md §33).
        let _lock = mn_daemon::lock::ProjectLock::acquire(root, "app", std::time::Duration::from_secs(5))?;
        f(&mut g.as_mut().expect("opened").1)
    }
}

fn now() -> NaiveDateTime {
    chrono::Local::now().naive_local()
}

fn e(err: impl ToString) -> String {
    err.to_string()
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct PlanSummary {
    pub id: String,
    pub goal: String,
    pub status: mn_workflow::PlanStatus,
    pub progress: u32,
}

/// What the plan views show: the full plan plus what each side can do next.
#[derive(Debug, Clone, Serialize)]
pub struct PlanView {
    pub plan: Plan,
    pub next_human: Vec<StepRef>,
    pub next_ai: Vec<StepRef>,
    pub progress: Progress,
    pub problems: Vec<Problem>,
}

#[derive(Debug, Clone, Serialize)]
pub struct HandoffView {
    #[serde(flatten)]
    pub handoff: mn_workflow::Handoff,
    /// The briefing as the human reads it.
    pub text: String,
}

// ------------------------------------------------------------ pure core

pub fn view_of(plan: Plan) -> PlanView {
    PlanView {
        next_human: mn_workflow::next_actions(&plan, Actor::Human).unwrap_or_default(),
        next_ai: mn_workflow::next_actions(&plan, Actor::Ai).unwrap_or_default(),
        progress: mn_workflow::progress(&plan),
        problems: mn_workflow::validate(&plan, &Toolbox::standard()),
        plan,
    }
}

pub fn list(store: &Store) -> Result<Vec<PlanSummary>, String> {
    let mut out = Vec::new();
    for s in store.list().map_err(e)? {
        let progress = store.load(&s.id).map(|p| mn_workflow::progress(&p).percent).unwrap_or(0);
        out.push(PlanSummary { id: s.id, goal: s.goal, status: s.status, progress });
    }
    Ok(out)
}

/// A new plan from a goal and an optional outline (one step per line).
/// `@manual` (a person must do it) and `@ai` (the AI may do it) are the
/// planner's owner chips `@who(human)` / `@who(ai)`.
pub fn normalize_work_tags(line: &str) -> String {
    static RE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| regex::Regex::new(r"(?i)(^|\s)@(manual|ai)\b").expect("regex"));
    RE.replace_all(line, |c: &regex::Captures| {
        format!("{}@who({})", &c[1], if c[2].eq_ignore_ascii_case("manual") { "human" } else { "ai" })
    })
    .into_owned()
}

pub fn create(store: &mut Store, goal: &str, outline: Option<Vec<String>>, actor: Actor) -> Result<String, String> {
    let goal = goal.trim();
    if goal.is_empty() {
        return Err("a plan needs a goal".into());
    }
    let today = now().date();
    let plan = match outline.filter(|o| o.iter().any(|l| !l.trim().is_empty())) {
        Some(lines) => {
            let lines: Vec<String> = lines.iter().map(|l| normalize_work_tags(l)).collect();
            mn_workflow::draft_from_outline(goal, &lines, &Toolbox::standard(), today)
        }
        None => Plan::new(goal, today),
    };
    store.create(&plan, actor, now()).map_err(e)
}

pub fn apply_ops(store: &mut Store, id: &str, ops: &Value, actor: Actor) -> Result<(), String> {
    let ops = mn_workflow::parse_ops(ops).map_err(e)?;
    store.apply_all(id, ops, actor, now()).map_err(e)?;
    Ok(())
}

pub fn parse_group(g: &str) -> Result<GroupBy, String> {
    match g {
        "state" => Ok(GroupBy::State),
        "owner" => Ok(GroupBy::Owner),
        "tag" => Ok(GroupBy::Tag),
        other => Err(format!("group_by must be state, owner or tag (got '{other}')")),
    }
}

pub fn parse_owner(to: &str) -> Result<Owner, String> {
    match to {
        "human" => Ok(Owner::Human),
        "ai" => Ok(Owner::Ai),
        other => Err(format!("to must be human or ai (got '{other}')")),
    }
}

// ------------------------------------------------- agent step hand-off

/// Tokens the model-facing step hand-off may take in an agent's brief.
const STEP_BRIEF_TOKENS: u32 = 2_000;

/// The role and model-facing hand-off of plan step `n` for an agent's brief
/// (`mn_agents::brief::step_handoff`); `None` for a human step or no step.
pub fn step_brief_for(plan: &Plan, n: u32) -> Option<(mn_agents::roles::Role, String)> {
    mn_agents::brief::step_handoff(plan, n, STEP_BRIEF_TOKENS).ok()
}

/// The step an agent task is for (`[[plan:<id>#<n>]]`, step 0 = the whole
/// plan) and its hand-off, from the open project's store.
pub(crate) fn step_brief(app: &AppHandle, root: &Path, task: &str) -> Option<(mn_agents::roles::Role, String)> {
    let (id, n) = mn_manager::marker_of(task).filter(|(_, n)| *n > 0)?;
    let plan = app.try_state::<PlansState>()?.with(root, |s| s.load(&id).map_err(e)).ok()?;
    step_brief_for(&plan, n)
}

/// Ops that fold a finished agent run back into plan step `n`
/// (`ops_from_child`): always a log line; the state only while the step is
/// still to do or doing (the agent may already have closed or blocked it
/// through the plan tools).
pub fn fold_ops(plan: &Plan, n: u32, child: &mn_workflow::delegate::ChildResult) -> Vec<mn_workflow::Op> {
    let Some(step) = plan.step(n) else { return Vec::new() };
    let open = matches!(step.state, mn_workflow::State::Todo | mn_workflow::State::Doing);
    mn_workflow::delegate::ops_from_child(&(plan.id.clone(), n), step.who, child).into_iter().filter(|op| open || !matches!(op, mn_workflow::Op::SetState { .. })).collect()
}

/// An agent run for a plan step ended: fold its result into the step (as
/// the AI). Runs the manager started are left to the manager's review.
pub(crate) fn fold_agent_run(app: &AppHandle, root: &Path, record: &mn_agents::history::AgentRunRecord, class: mn_workflow::delegate::AgentClass) {
    if record.status == mn_agents::history::RunStatus::Cancelled {
        return;
    }
    let Some((id, n)) = mn_manager::marker_of(&record.task).filter(|(_, n)| *n > 0) else { return };
    if crate::manager::load(root).in_flight.contains_key(&record.id) {
        return;
    }
    let child = mn_agents::brief::child_result(&record.id, &record.agent, class, &record.task, &record.summary);
    let Some(ps) = app.try_state::<PlansState>() else { return };
    let ops = match ps.with(root, |s| s.load(&id).map_err(e)) {
        Ok(plan) => fold_ops(&plan, n, &child),
        Err(_) => return,
    };
    if ops.is_empty() {
        return;
    }
    let json_ops = serde_json::to_value(&ops).unwrap_or(Value::Null);
    match ps.with(root, |s| s.apply_all(&id, ops, Actor::Ai, now()).map_err(e)) {
        Ok(_) => {
            sign_ops(app, &id, &json_ops, false);
            changed(app, &id);
        }
        Err(err) => eprintln!("plans: cannot fold run {} into {id}#{n}: {err}", record.id),
    }
}

// ------------------------------------------------------------- commands

fn root(state: &AppState) -> CmdResult<PathBuf> {
    state.root()
}

/// Provenance: one `plan` record per op, signed by the human (commands) or
/// by the agent making the tool call.
fn sign_ops(app: &AppHandle, id: &str, ops: &Value, human: bool) {
    let actor = if human { crate::provenance::human_actor(app, "plans") } else { crate::provenance::current_actor() };
    let Some(actor) = actor else { return };
    let list: Vec<Value> = match ops {
        Value::Array(v) => v.clone(),
        Value::Null => vec![],
        one => vec![one.clone()],
    };
    for op in list {
        crate::provenance::sign(app, &actor, crate::provenance::Sign::Plan { plan: id, op: &op });
    }
}

pub(crate) fn changed(app: &AppHandle, id: &str) {
    let _ = app.emit("plans://changed", json!({ "id": id }));
    // Flows: `trigger.plan_step` for each step that is ready now.
    if let Ok(root) = app.state::<AppState>().root() {
        if let Ok(plan) = app.state::<PlansState>().with(&root, |s| s.load(id).map_err(e)) {
            for (owner, who) in [(Actor::Human, "human"), (Actor::Ai, "ai")] {
                for st in mn_workflow::next_actions(&plan, owner).unwrap_or_default() {
                    crate::flows::signal(app, "plan_step_ready", json!({ "plan": id, "step": st.n, "title": st.title, "owner": who }));
                }
            }
        }
    }
    crate::assistant::observe_plan(app, id);
}

/// Steps of plan `id` the human can do now (for the assistant): the goal
/// and the step titles. `None` when no project is open or nothing waits.
pub(crate) fn waiting_on_human(app: &AppHandle, id: &str) -> Option<(String, Vec<String>)> {
    let st = app.state::<AppState>();
    let r = st.root().ok()?;
    let ps = app.state::<PlansState>();
    let plan = ps.with(&r, |s| s.load(id).map_err(e)).ok()?;
    if !matches!(plan.status, mn_workflow::PlanStatus::Active) {
        return None;
    }
    let steps: Vec<String> = mn_workflow::next_actions(&plan, Actor::Human)
        .unwrap_or_default()
        .into_iter()
        .filter(|s| matches!(s.readiness, mn_workflow::Readiness::Ready) && s.who != Owner::Ai)
        .map(|s| s.title)
        .collect();
    (!steps.is_empty()).then(|| (plan.goal.clone(), steps))
}

/// Every active plan's steps waiting on the human (briefings).
pub(crate) fn all_waiting(app: &AppHandle) -> Vec<mn_assistant::briefing::PlanItem> {
    let st = app.state::<AppState>();
    let Ok(r) = st.root() else { return Vec::new() };
    let ps = app.state::<PlansState>();
    let ids: Vec<String> = ps.with(&r, |s| s.list().map_err(e)).map(|l| l.into_iter().map(|p| p.id).collect()).unwrap_or_default();
    let mut out = Vec::new();
    for id in ids.into_iter().take(20) {
        if let Some((goal, steps)) = waiting_on_human(app, &id) {
            out.extend(steps.into_iter().map(|step| mn_assistant::briefing::PlanItem { plan: goal.clone(), step, waiting_on_user: true, due_unix: None }));
        }
    }
    out
}

fn load_view(ps: &PlansState, root: &Path, id: &str) -> CmdResult<PlanView> {
    ps.with(root, |s| s.load(id).map(view_of).map_err(e))
}

#[tauri::command]
pub fn plans_list(state: State<'_, AppState>, ps: State<'_, PlansState>) -> CmdResult<Vec<PlanSummary>> {
    ps.with(&root(&state)?, |s| list(s))
}

#[tauri::command]
pub fn plans_create(goal: String, outline: Option<Vec<String>>, app: AppHandle, state: State<'_, AppState>, ps: State<'_, PlansState>) -> CmdResult<PlanView> {
    let r = root(&state)?;
    let id = ps.with(&r, |s| create(s, &goal, outline.clone(), Actor::Human))?;
    sign_ops(&app, &id, &json!({ "op": "create", "goal": goal, "outline": outline }), true);
    changed(&app, &id);
    load_view(&ps, &r, &id)
}

#[tauri::command]
pub fn plans_get(id: String, state: State<'_, AppState>, ps: State<'_, PlansState>) -> CmdResult<PlanView> {
    load_view(&ps, &root(&state)?, &id)
}

#[tauri::command]
pub fn plans_apply(id: String, ops: Value, app: AppHandle, state: State<'_, AppState>, ps: State<'_, PlansState>) -> CmdResult<PlanView> {
    let r = root(&state)?;
    ps.with(&r, |s| apply_ops(s, &id, &ops, Actor::Human))?;
    sign_ops(&app, &id, &ops, true);
    changed(&app, &id);
    load_view(&ps, &r, &id)
}

/// Undo the human's own latest change.
#[tauri::command]
pub fn plans_undo(id: String, app: AppHandle, state: State<'_, AppState>, ps: State<'_, PlansState>) -> CmdResult<PlanView> {
    let r = root(&state)?;
    ps.with(&r, |s| s.undo_last(&id, Actor::Human, now()).map(|_| ()).map_err(e))?;
    sign_ops(&app, &id, &json!({ "op": "undo" }), true);
    changed(&app, &id);
    load_view(&ps, &r, &id)
}

#[tauri::command]
pub fn plans_history(id: String, since: Option<i64>, state: State<'_, AppState>, ps: State<'_, PlansState>) -> CmdResult<Vec<mn_workflow::store::Change>> {
    ps.with(&root(&state)?, |s| s.history(&id, since.unwrap_or(0)).map_err(e))
}

#[tauri::command]
pub fn plans_kanban(id: String, group_by: String, state: State<'_, AppState>, ps: State<'_, PlansState>) -> CmdResult<Board> {
    let g = parse_group(&group_by)?;
    ps.with(&root(&state)?, |s| s.load(&id).map(|p| views::kanban(&p, g)).map_err(e))
}

#[tauri::command]
pub fn plans_kanban_move(id: String, group_by: String, mv: CardMove, app: AppHandle, state: State<'_, AppState>, ps: State<'_, PlansState>) -> CmdResult<PlanView> {
    let g = parse_group(&group_by)?;
    let r = root(&state)?;
    ps.with(&r, |s| {
        let plan = s.load(&id).map_err(e)?;
        let ops = views::move_card(&plan, g, &mv).map_err(e)?;
        let signed = serde_json::to_value(&ops).unwrap_or(Value::Null);
        s.apply_all(&id, ops, Actor::Human, now()).map(|_| signed).map_err(e)
    })
    .map(|ops| sign_ops(&app, &id, &ops, true))?;
    changed(&app, &id);
    load_view(&ps, &r, &id)
}

#[tauri::command]
pub fn plans_mindmap(id: String, state: State<'_, AppState>, ps: State<'_, PlansState>) -> CmdResult<views::Tree> {
    ps.with(&root(&state)?, |s| s.load(&id).map(|p| views::mindmap(&p)).map_err(e))
}

#[tauri::command]
pub fn plans_mindmap_edit(id: String, edit: MindEdit, app: AppHandle, state: State<'_, AppState>, ps: State<'_, PlansState>) -> CmdResult<PlanView> {
    let r = root(&state)?;
    ps.with(&r, |s| {
        let plan = s.load(&id).map_err(e)?;
        let ops = views::mindmap_ops(&plan, &edit).map_err(e)?;
        let signed = serde_json::to_value(&ops).unwrap_or(Value::Null);
        s.apply_all(&id, ops, Actor::Human, now()).map(|_| signed).map_err(e)
    })
    .map(|ops| sign_ops(&app, &id, &ops, true))?;
    changed(&app, &id);
    load_view(&ps, &r, &id)
}

#[tauri::command]
pub fn plans_whiteboard(id: String, state: State<'_, AppState>, ps: State<'_, PlansState>) -> CmdResult<views::Canvas> {
    ps.with(&root(&state)?, |s| s.load(&id).map(|p| views::whiteboard(&p)).map_err(e))
}

#[tauri::command]
pub fn plans_canvas_edit(id: String, edit: CanvasEdit, app: AppHandle, state: State<'_, AppState>, ps: State<'_, PlansState>) -> CmdResult<PlanView> {
    let r = root(&state)?;
    ps.with(&r, |s| {
        let plan = s.load(&id).map_err(e)?;
        let ops = views::canvas_ops(&plan, &edit).map_err(e)?;
        let signed = serde_json::to_value(&ops).unwrap_or(Value::Null);
        s.apply_all(&id, ops, Actor::Human, now()).map(|_| signed).map_err(e)
    })
    .map(|ops| sign_ops(&app, &id, &ops, true))?;
    changed(&app, &id);
    load_view(&ps, &r, &id)
}

#[tauri::command]
pub fn plans_handoff(id: String, step: u32, to: String, state: State<'_, AppState>, ps: State<'_, PlansState>) -> CmdResult<HandoffView> {
    let owner = parse_owner(&to)?;
    ps.with(&root(&state)?, |s| {
        let plan = s.load(&id).map_err(e)?;
        let h = mn_workflow::handoff(&plan, step, owner).map_err(e)?;
        let text = h.render_for_human();
        Ok(HandoffView { handoff: h, text })
    })
}

#[tauri::command]
pub fn plans_export_md(id: String, state: State<'_, AppState>, ps: State<'_, PlansState>) -> CmdResult<String> {
    ps.with(&root(&state)?, |s| s.export(&id).map_err(e))
}

#[tauri::command]
pub fn plans_import_md(text: String, app: AppHandle, state: State<'_, AppState>, ps: State<'_, PlansState>) -> CmdResult<PlanView> {
    let r = root(&state)?;
    let text = text.lines().map(normalize_work_tags).collect::<Vec<_>>().join("\n");
    let id = ps.with(&r, |s| s.import(&text, Actor::Human, now()).map_err(e))?;
    sign_ops(&app, &id, &json!({ "op": "import", "sha256": mn_provenance::sha256_hex(text.as_bytes()) }), true);
    changed(&app, &id);
    load_view(&ps, &r, &id)
}

/// The `plans/<id>.md` Markdown mirror: whether it is on, and (with `id`) that plan's file state.
#[tauri::command]
pub fn plans_mirror_status(id: Option<String>, state: State<'_, AppState>, ps: State<'_, PlansState>) -> CmdResult<Value> {
    ps.with(&root(&state)?, |s| {
        let status = id.as_deref().map(|i| s.mirror_status(i)).transpose().map_err(e)?;
        Ok(json!({ "enabled": s.mirror_enabled().map_err(e)?, "status": status }))
    })
}

/// Switch the mirror on (writes every plan's file) or off (files stay).
#[tauri::command]
pub fn plans_mirror_set(on: bool, state: State<'_, AppState>, ps: State<'_, PlansState>) -> CmdResult<Value> {
    ps.with(&root(&state)?, |s| {
        let written: Vec<Value> = s.enable_mirror(on).map_err(e)?.into_iter().map(|(id, st)| json!({ "id": id, "status": st })).collect();
        Ok(json!({ "enabled": on, "written": written }))
    })
}

/// Take in hand edits made to the plan's mirror file (a human change).
#[tauri::command]
pub fn plans_mirror_import(id: String, app: AppHandle, state: State<'_, AppState>, ps: State<'_, PlansState>) -> CmdResult<Value> {
    let r = root(&state)?;
    let imported = ps.with(&r, |s| s.import_mirror(&id, now()).map_err(e))?.is_some();
    if imported {
        sign_ops(&app, &id, &json!({ "op": "import_mirror" }), true);
        changed(&app, &id);
    }
    let status = ps.with(&r, |s| s.mirror_status(&id).map_err(e))?;
    Ok(json!({ "imported": imported, "status": status }))
}

#[tauri::command]
pub fn plans_delete(id: String, app: AppHandle, state: State<'_, AppState>, ps: State<'_, PlansState>) -> CmdResult<()> {
    ps.with(&root(&state)?, |s| s.delete(&id, Actor::Human, now()).map_err(e))?;
    sign_ops(&app, &id, &json!({ "op": "delete" }), true);
    changed(&app, &id);
    Ok(())
}

// ----------------------------------------------------------------- tools

fn need<'a>(a: &'a Value, k: &str) -> Result<&'a str, ToolError> {
    a.get(k).and_then(Value::as_str).map(str::trim).filter(|v| !v.is_empty()).ok_or_else(|| ToolError::InvalidArgs(vec![format!("{k} is required")]))
}

fn step_arg(a: &Value) -> Result<u32, ToolError> {
    a.get("step").and_then(Value::as_u64).map(|n| n as u32).ok_or_else(|| ToolError::InvalidArgs(vec!["step is required (a step number)".into()]))
}

fn tool_root(app: &AppHandle) -> Result<PathBuf, ToolError> {
    app.state::<AppState>().root().map_err(ToolError::Failed)
}

/// Run `f` on the store as the AI; `Err` text goes back to the model as is.
fn ai_store<R>(app: &AppHandle, f: impl FnOnce(&mut Store) -> Result<R, String>) -> Result<R, ToolError> {
    let r = tool_root(app)?;
    app.state::<PlansState>().with(&r, f).map_err(ToolError::Failed)
}

/// Compact plan for the model: `tool_view` plus what the AI can do next.
pub fn ai_view(plan: &Plan) -> Value {
    let mut v = mn_workflow::tool_view(plan);
    v["next_for_ai"] = json!(mn_workflow::next_actions(plan, Actor::Ai).unwrap_or_default().iter().map(|s| s.line.clone()).collect::<Vec<_>>());
    v["can_continue"] = json!(mn_workflow::can_ai_continue(plan, &mn_workflow::AiPolicy::default()).err().unwrap_or_else(|| "yes".into()));
    v
}

pub fn register_tools(app: &AppHandle, gw: &Gateway) {
    let obj = |req: &[&str], props: Value| json!({ "type": "object", "properties": props, "required": req, "additionalProperties": false });
    let id_p = json!({ "type": "string", "description": "Plan id from plan_list" });

    let a = app.clone();
    gw.register(
        ToolSpec::new("plan_list", "List the project's plans (id, goal, status, percent done).", obj(&[], json!({})), Safety::ReadOnly, move |_| {
            ai_store(&a, |s| list(s)).map(|l| json!({ "plans": l }))
        })
        .group("plans"),
    );
    let a = app.clone();
    gw.register(
        ToolSpec::new("plan_view", "Show one plan: steps with owner (ai/human/both), state, dependencies, and what the AI can do next.", obj(&["id"], json!({ "id": id_p })), Safety::ReadOnly, move |args| {
            let id = need(&args, "id")?.to_string();
            ai_store(&a, |s| s.load(&id).map(|p| ai_view(&p)).map_err(e))
        })
        .group("plans"),
    );
    let a = app.clone();
    gw.register(
        ToolSpec::new(
            "plan_create",
            "Create a plan from a goal and short steps. Steps that need hands (solder, measure, buy, flash, approve) are given to the human automatically.",
            obj(&["goal", "steps"], json!({ "goal": { "type": "string", "minLength": 3, "maxLength": 300 }, "steps": { "type": "array", "items": { "type": "string", "maxLength": 300 }, "minItems": 1, "maxItems": 40 } })),
            Safety::StateChanging,
            move |args| {
                let goal = need(&args, "goal")?.to_string();
                let steps: Vec<String> = args.get("steps").and_then(Value::as_array).map(|l| l.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default();
                let id = ai_store(&a, |s| create(s, &goal, Some(steps.clone()), Actor::Ai))?;
                sign_ops(&a, &id, &json!({ "op": "create", "goal": goal, "outline": steps }), false);
                changed(&a, &id);
                ai_store(&a, |s| s.load(&id).map(|p| ai_view(&p)).map_err(e))
            },
        )
        .describe(|a| Some(format!("Create a plan: {}", a.get("goal").and_then(Value::as_str).unwrap_or(""))))
        .group("plans"),
    );
    let a = app.clone();
    gw.register(
        ToolSpec::new(
            "plan_update",
            "Change a plan with ops, e.g. [{\"op\":\"set_state\",\"step\":2,\"state\":\"done\",\"result\":\"build passed\"}, {\"op\":\"add\",\"title\":\"Write tests\",\"who\":\"ai\"}, {\"op\":\"note\",\"step\":3,\"text\":\"...\"}]. You cannot close or change human steps; ask the human instead.",
            obj(&["id", "ops"], json!({ "id": id_p, "ops": { "description": "One op object or a list of ops" } })),
            Safety::StateChanging,
            move |args| {
                let id = need(&args, "id")?.to_string();
                let ops = args.get("ops").cloned().unwrap_or(Value::Null);
                ai_store(&a, |s| apply_ops(s, &id, &ops, Actor::Ai))?;
                sign_ops(&a, &id, &ops, false);
                changed(&a, &id);
                ai_store(&a, |s| s.load(&id).map(|p| ai_view(&p)).map_err(e))
            },
        )
        .describe(|a| Some(format!("Update plan {}: {}", a.get("id").and_then(Value::as_str).unwrap_or("?"), a.get("ops").map(|o| o.to_string()).unwrap_or_default().chars().take(400).collect::<String>())))
        .group("plans"),
    );
    let a = app.clone();
    gw.register(
        ToolSpec::new("plan_next", "What the AI can work on next in a plan, and what waits on the human.", obj(&["id"], json!({ "id": id_p })), Safety::ReadOnly, move |args| {
            let id = need(&args, "id")?.to_string();
            ai_store(&a, |s| {
                let p = s.load(&id).map_err(e)?;
                let ai = mn_workflow::next_actions(&p, Actor::Ai).map_err(e)?;
                let human = mn_workflow::next_actions(&p, Actor::Human).map_err(e)?;
                Ok(json!({ "ai": ai.iter().map(|x| &x.line).collect::<Vec<_>>(), "human": human.iter().map(|x| &x.line).collect::<Vec<_>>() }))
            })
        })
        .group("plans"),
    );
    let a = app.clone();
    gw.register(
        ToolSpec::new("plan_handoff", "The briefing for one step: summary, context references, instructions, checklist and results of earlier steps.", obj(&["id", "step"], json!({ "id": id_p, "step": { "type": "integer", "minimum": 1 } })), Safety::ReadOnly, move |args| {
            let id = need(&args, "id")?.to_string();
            let n = step_arg(&args)?;
            ai_store(&a, |s| {
                let p = s.load(&id).map_err(e)?;
                let h = mn_workflow::handoff(&p, n, Owner::Ai).map_err(e)?;
                Ok(json!({ "briefing": h.render_for_model(1500) }))
            })
        })
        .group("plans"),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_finished_agent_run_folds_back_into_its_step() {
        let plan = mn_workflow::import_markdown("---\nplan: g\ngoal: Gripper\n---\n# G\n\n## Steps\n- [ ] 1. Pick a servo @who(human)\n- [ ] 2. Write PWM driver @who(ai) @check(build)\n- [x] 3. Wire it @who(ai)\n").unwrap();
        // The agent's brief gets the model-facing hand-off of the step, and its role.
        let (role, text) = step_brief_for(&plan, 2).unwrap();
        assert_eq!(role, mn_agents::roles::Role::Coder);
        assert!(text.contains("PWM driver"));
        assert!(step_brief_for(&plan, 1).is_none(), "a human step is not handed to an agent");
        let mut sum = mn_agents::result::RunSummary::default();
        sum.apply(&mn_agents::AgentEvent::Text { delta: "Added src/pwm.rs".into() });
        sum.apply(&mn_agents::AgentEvent::Done { ok: true, summary: "Added src/pwm.rs".into(), session_id: None, turns: 1, duration_ms: 5 });
        let child = mn_agents::brief::child_result("run-1", &"claude-code".parse().unwrap(), mn_workflow::delegate::AgentClass::Cloud, "step 2", &sum);
        let ops = fold_ops(&plan, 2, &child);
        assert_eq!(ops.len(), 2, "a log line and done: {ops:?}");
        assert!(matches!(&ops[1], mn_workflow::Op::SetState { n: 2, state: mn_workflow::StateArg::Done, .. }));
        // The step was already closed (the agent used the plan tools): only the log.
        assert_eq!(fold_ops(&plan, 3, &child).len(), 1);
        // Failed: blocked with the reason.
        let mut bad = child.clone();
        bad.ok = false;
        assert!(matches!(&fold_ops(&plan, 2, &bad)[1], mn_workflow::Op::SetState { state: mn_workflow::StateArg::Blocked, .. }));
        assert!(fold_ops(&plan, 9, &child).is_empty(), "no such step");
        // Applied to a real store, the step is done with the run's result.
        let d = tempfile::tempdir().unwrap();
        let mut s = Store::open(&d.path().join("plans.db")).unwrap();
        let id = s.create(&plan, Actor::Human, now()).unwrap();
        let p = s.load(&id).unwrap();
        s.apply_all(&id, fold_ops(&p, 2, &child), Actor::Ai, now()).unwrap();
        let p = s.load(&id).unwrap();
        assert_eq!(p.step(2).unwrap().state, mn_workflow::State::Done);
    }

    #[test]
    fn manual_and_ai_tags_set_the_step_owner() {
        assert_eq!(normalize_work_tags("Solder the header @manual"), "Solder the header @who(human)");
        assert_eq!(normalize_work_tags("Driver @ai, then @who(both)"), "Driver @who(ai), then @who(both)");
        assert_eq!(normalize_work_tags("mail a@ai.dev"), "mail a@ai.dev");
        let d = tempfile::tempdir().unwrap();
        let mut s = Store::open(&d.path().join("plans.db")).unwrap();
        let id = create(&mut s, "Robot arm", Some(vec!["Write the kinematics @manual".into(), "Wire the servos @ai".into()]), Actor::Human).unwrap();
        let p = s.load(&id).unwrap();
        assert_eq!(serde_json::to_value(p.steps[0].who).unwrap(), json!("human"));
        assert_eq!(serde_json::to_value(p.steps[1].who).unwrap(), json!("ai"));
    }

    #[test]
    fn create_apply_undo_and_ai_permissions() {
        let mut s = Store::open_in_memory().unwrap();
        let id = create(&mut s, "Servo gripper", Some(vec!["Solder the servo header".into(), "Write the PWM driver".into()]), Actor::Human).unwrap();
        let v = view_of(s.load(&id).unwrap());
        assert_eq!(v.plan.steps.len(), 2);
        assert_eq!(v.plan.steps[0].who, Owner::Human, "hands-on work goes to the human");
        // The AI may not close the human's step: the error text goes to the model verbatim.
        let err = apply_ops(&mut s, &id, &json!([{"op":"set_state","step":1,"state":"done"}]), Actor::Ai).unwrap_err();
        assert!(err.to_lowercase().contains("not allowed"), "{err}");
        apply_ops(&mut s, &id, &json!([{"op":"set_state","step":1,"state":"done"}]), Actor::Human).unwrap();
        assert!(s.load(&id).unwrap().steps[0].state.is_finished());
        s.undo_last(&id, Actor::Human, now()).unwrap();
        assert!(!s.load(&id).unwrap().steps[0].state.is_finished());
        assert_eq!(list(&s).unwrap()[0].id, id);
        let md = s.export(&id).unwrap();
        assert!(md.contains("Servo gripper"));
        let board = views::kanban(&s.load(&id).unwrap(), parse_group("owner").unwrap());
        assert!(!board.columns.is_empty());
        assert!(ai_view(&s.load(&id).unwrap())["next_for_ai"].is_array());
        assert!(parse_group("x").is_err() && parse_owner("robot").is_err());
    }
}
