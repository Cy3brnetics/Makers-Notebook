//! Ready-made flows. Each is a new flow when instantiated: fresh id, no
//! capabilities (the grant panel lists what it needs).

use crate::model::{new_id, Flow};
use serde::Serialize;
use serde_json::{json, Value};

#[derive(Debug, Clone, Serialize)]
pub struct Starter {
    pub id: &'static str,
    pub title: &'static str,
    pub about: &'static str,
    pub flow: Flow,
}

fn flow(id: &str, name: &str, description: &str, v: Value) -> Flow {
    let mut v = v;
    v["schema_version"] = json!(1);
    v["id"] = json!(format!("starter_{id}"));
    v["name"] = json!(name);
    v["description"] = json!(description);
    let mut f = Flow::from_value(v).unwrap_or_else(|e| panic!("starter {id}: {e}"));
    f.capabilities.clear();
    f
}

fn edges(list: &[&str]) -> Value {
    Value::Array(
        list.iter()
            .filter_map(|s| s.split_once("->"))
            .map(|(a, b)| json!({ "from": a.trim(), "to": b.trim() }))
            .collect(),
    )
}

pub fn starters() -> Vec<Starter> {
    vec![
        Starter {
            id: "find_one_fix_one",
            title: "Find one small thing and fix it",
            about: "On save or a failed build: a local model finds one small problem, fixes only that, the check verifies it, and the loop stops when nothing is found or nothing changes.",
            flow: flow(
                "find_one_fix_one",
                "Find one small thing and fix it",
                "Local sweep loop: find one, fix one, verify, stop on diminishing returns.",
                json!({
                    "limits": { "max_runtime_ms": 1_800_000, "max_model_calls": 60, "max_tokens": 300_000, "max_cost_usd": 0.0, "max_iterations": 5, "max_node_runs": 400 },
                    "triggers": [
                        { "id": "on_save", "type": "trigger.file", "params": { "glob": "src/**", "events": "save", "debounce_ms": 3000 }, "position": [40, 60] },
                        { "id": "on_fail", "type": "trigger.build", "params": { "on": "failed" }, "position": [40, 220] }
                    ],
                    "nodes": [
                        { "id": "rounds", "type": "logic.loop_until", "label": "Until nothing is left", "params": { "until": "!msg.found || !msg.passed", "max_iterations": 5, "stop_when_unchanged": 2 }, "position": [300, 140] },
                        { "id": "sweep", "type": "ai.sweep", "params": { "scope": ["src/**"], "checks": ["build"], "look_for": "warnings", "max_passes": 1, "tier": "local" }, "position": [560, 40] },
                        { "id": "verify", "type": "tool.call", "label": "Verify", "params": { "tool": "run_check", "args": { "id": "build" } }, "position": [800, 40] },
                        { "id": "result", "type": "data.set", "params": { "fields": { "found": "{{ nodes.sweep.found }}", "passed": "{{ msg.status == 'passed' }}", "summary": "{{ nodes.sweep.summary }}" } }, "position": [1040, 40] },
                        { "id": "report", "type": "human.notify", "params": { "title": "Sweep: {{ msg.iterations }} round(s)", "body": "Stopped: {{ msg.stopped }}. {{ msg.value.summary }}", "level": "info" }, "position": [560, 280] }
                    ],
                    "edges": edges(&["on_save.out -> rounds.in", "on_fail.out -> rounds.in", "rounds.body -> sweep.in", "sweep.out -> verify.in", "verify.out -> result.in", "result.out -> rounds.next", "rounds.done -> report.in"])
                }),
            ),
        },
        Starter {
            id: "nightly_sweep_cleanup",
            title: "Nightly: local sweep, then paid cleanup of the leftovers",
            about: "Every night a local model sweeps until passes stop helping; what it could not fix goes to a paid model, but only after you approve, and within a budget cap.",
            flow: flow(
                "nightly_sweep_cleanup",
                "Nightly sweep and cleanup",
                "Local sweep at 02:00; leftovers go to the paid tier after your approval, within max_cost_usd.",
                json!({
                    "limits": { "max_runtime_ms": 3_600_000, "max_model_calls": 80, "max_tokens": 400_000, "max_cost_usd": 0.5, "max_iterations": 10, "max_node_runs": 200 },
                    "triggers": [
                        { "id": "nightly", "type": "trigger.schedule", "params": { "cron": "0 2 * * *" }, "position": [40, 140] }
                    ],
                    "nodes": [
                        { "id": "sweep", "type": "ai.sweep", "label": "Local sweep", "params": { "checks": ["build"], "look_for": "any", "max_passes": 12, "stale_passes": 2, "tier": "local" }, "position": [280, 140] },
                        { "id": "leftovers", "type": "data.compute", "params": { "expr": "default(msg.leftovers, [])" }, "position": [520, 140] },
                        { "id": "any_left", "type": "logic.if", "params": { "condition": "len(msg) > 0" }, "position": [760, 140] },
                        { "id": "approve", "type": "human.approval", "label": "Pay for cleanup?", "params": { "title": "Pay for a cleanup of {{ len(msg) }} leftover(s)?", "detail": "A paid model will try: {{ join(map(msg, 'message'), '; ') }}. It stops at the flow's cost limit." }, "position": [1000, 60] },
                        { "id": "cleanup", "type": "ai.cleanup", "params": { "leftovers": "{{ msg }}", "checks": ["build"], "max_cost_usd": 0.5 }, "position": [1240, 20] },
                        { "id": "verify", "type": "tool.call", "label": "Verify", "params": { "tool": "run_check", "args": { "id": "build" } }, "position": [1480, 20] },
                        { "id": "report", "type": "human.notify", "params": { "title": "Nightly cleanup: {{ nodes.cleanup.summary }}", "body": "Check: {{ msg.status }}", "level": "success" }, "position": [1720, 20] },
                        { "id": "skipped", "type": "human.notify", "params": { "title": "Leftovers kept for later", "body": "{{ len(msg) }} left", "level": "info" }, "position": [1240, 180] },
                        { "id": "clean", "type": "human.notify", "params": { "title": "Nightly sweep: nothing left over", "body": "{{ nodes.sweep.summary }}", "level": "success" }, "position": [1000, 280] }
                    ],
                    "edges": edges(&[
                        "nightly.out -> sweep.in", "sweep.out -> leftovers.in", "leftovers.out -> any_left.in",
                        "any_left.then -> approve.in", "any_left.else -> clean.in", "approve.approved -> cleanup.in", "approve.denied -> skipped.in", "cleanup.out -> verify.in", "verify.out -> report.in"
                    ])
                }),
            ),
        },
        Starter {
            id: "build_failed_explain",
            title: "Build failed → explain + propose a fix → ask me",
            about: "When a build fails: read the diagnostics, explain the first error in plain words, propose the smallest fix, and ask before a local fix loop touches anything.",
            flow: flow(
                "build_failed_explain",
                "Explain build failures",
                "Diagnostics → explanation → proposed fix → your approval → fix loop.",
                json!({
                    "limits": { "max_runtime_ms": 1_200_000, "max_model_calls": 30, "max_tokens": 150_000, "max_cost_usd": 0.0, "max_iterations": 4, "max_node_runs": 200 },
                    "triggers": [
                        { "id": "on_fail", "type": "trigger.build", "params": { "on": "failed" }, "position": [40, 140] }
                    ],
                    "nodes": [
                        { "id": "diag", "type": "tool.call", "label": "Diagnostics", "params": { "tool": "read_diagnostics", "args": {} }, "position": [280, 140] },
                        { "id": "explain", "type": "ai.model", "params": { "role": "explainer", "objective": "Explain the first build error in plain words, in at most three sentences.", "inputs": { "diagnostics": "{{ msg }}" }, "output": "text", "max_words": 80 }, "position": [520, 140] },
                        { "id": "propose", "type": "ai.model", "params": { "role": "fixer", "objective": "Propose the smallest code change that fixes this error: the file, the line and the change.", "inputs": { "diagnostics": "{{ nodes.diag }}", "explanation": "{{ msg.text }}" }, "output": "text", "max_words": 200 }, "position": [760, 140] },
                        { "id": "ask", "type": "human.approval", "params": { "title": "Build failed: try the proposed fix?", "detail": "{{ nodes.explain.text }}\n\nProposed: {{ msg.text }}" }, "position": [1000, 140] },
                        { "id": "fix", "type": "ai.loop", "params": { "recipe": "fix_build_error", "job": { "check": "build" }, "tier": "local" }, "position": [1240, 60] },
                        { "id": "tell", "type": "human.notify", "params": { "title": "Fix attempt: {{ msg.summary }}", "level": "info" }, "position": [1480, 60] },
                        { "id": "left", "type": "human.notify", "params": { "title": "OK, I left the build as it is", "body": "{{ nodes.explain.text }}", "level": "info" }, "position": [1240, 240] }
                    ],
                    "edges": edges(&["on_fail.out -> diag.in", "diag.out -> explain.in", "explain.out -> propose.in", "propose.out -> ask.in", "ask.approved -> fix.in", "ask.denied -> left.in", "fix.out -> tell.in"])
                }),
            ),
        },
        Starter {
            id: "serial_error_log",
            title: "Serial error pattern → log to note + notify",
            about: "When a serial line looks like trouble (brownout, panic, watchdog…), append it to a log note and tell you.",
            flow: flow(
                "serial_error_log",
                "Log serial errors",
                "Serial regex → a line in notes/logs/serial-errors.md → notification.",
                json!({
                    "limits": { "max_runtime_ms": 60_000, "max_model_calls": 1, "max_tokens": 1000, "max_cost_usd": 0.0, "max_iterations": 1, "max_node_runs": 20 },
                    "triggers": [
                        { "id": "serial", "type": "trigger.serial", "params": { "pattern": "(?i)(?P<what>brownout|panic|guru meditation|watchdog|assert)", "port": "", "debounce_ms": 2000 }, "position": [40, 140] }
                    ],
                    "nodes": [
                        { "id": "line", "type": "data.template", "params": { "template": "- {{ run.date }} `{{ msg.port }}` **{{ msg.groups.what }}**: {{ msg.line }}\n" }, "position": [280, 140] },
                        { "id": "log", "type": "tool.call", "label": "Append to log", "params": { "tool": "append_to_file", "args": { "path": "notes/logs/serial-errors.md", "text": "{{ msg }}" } }, "position": [520, 140] },
                        { "id": "tell", "type": "human.notify", "params": { "title": "Serial: {{ trigger.groups.what }} on {{ trigger.port }}", "body": "{{ trigger.line }}", "level": "warning" }, "position": [760, 140] }
                    ],
                    "edges": edges(&["serial.out -> line.in", "line.out -> log.in", "log.out -> tell.in"])
                }),
            ),
        },
        Starter {
            id: "webhook_plan_step",
            title: "Webhook → add a plan step",
            about: "A local POST (from a script, a phone shortcut, another tool) adds a step to a plan. Off until you grant the webhook and generate its token.",
            flow: flow(
                "webhook_plan_step",
                "Webhook to plan step",
                "POST { plan, title, who? } to the local webhook to add a plan step.",
                json!({
                    "limits": { "max_runtime_ms": 60_000, "max_model_calls": 1, "max_tokens": 1000, "max_cost_usd": 0.0, "max_iterations": 1, "max_node_runs": 20 },
                    "triggers": [
                        { "id": "hook", "type": "trigger.webhook", "params": { "rate_per_minute": 6 }, "position": [40, 140] }
                    ],
                    "nodes": [
                        { "id": "valid", "type": "logic.if", "params": { "condition": "len(str(default(msg.plan, ''))) > 0 && len(str(default(msg.title, ''))) > 0" }, "position": [280, 140] },
                        { "id": "add", "type": "tool.call", "label": "Add step", "params": { "tool": "plan_update", "args": { "id": "{{ msg.plan }}", "ops": [{ "op": "add", "title": "{{ msg.title }}", "who": "{{ default(msg.who, 'human') }}" }] } }, "position": [520, 60] },
                        { "id": "tell", "type": "human.notify", "params": { "title": "Plan {{ trigger.plan }}: added “{{ trigger.title }}”", "level": "info" }, "position": [760, 60] },
                        { "id": "bad", "type": "human.notify", "params": { "title": "Webhook ignored: it needs plan and title", "body": "{{ json(msg) }}", "level": "warning" }, "position": [520, 240] }
                    ],
                    "edges": edges(&["hook.out -> valid.in", "valid.then -> add.in", "valid.else -> bad.in", "add.out -> tell.in"])
                }),
            ),
        },
        Starter {
            id: "research_note",
            title: "Research a topic → cited note",
            about: "Research a topic on the web with numbered sources (grounding checked by code) and write it to a note.",
            flow: flow(
                "research_note",
                "Research to note",
                "Run with { topic }: research_web loop → notes/research/<topic>.md.",
                json!({
                    "limits": { "max_runtime_ms": 1_200_000, "max_model_calls": 40, "max_tokens": 200_000, "max_cost_usd": 0.0, "max_iterations": 4, "max_node_runs": 100 },
                    "triggers": [
                        { "id": "start", "type": "trigger.manual", "params": { "payload": { "topic": "LiFePO4 charging for a solar data logger" } }, "position": [40, 140] }
                    ],
                    "nodes": [
                        { "id": "research", "type": "ai.loop", "params": { "recipe": "research_web", "job": { "question": "{{ msg.topic }}" }, "tier": "local" }, "position": [280, 140] },
                        { "id": "ok", "type": "logic.if", "params": { "condition": "msg.ok" }, "position": [520, 140] },
                        { "id": "write", "type": "tool.call", "label": "Write note", "params": { "tool": "write_file", "args": { "path": "notes/research/{{ slug(trigger.topic) }}.md", "content": "# {{ trigger.topic }}\n\n{{ default(msg.output.text, msg.summary) }}\n" } }, "position": [760, 60] },
                        { "id": "tell", "type": "human.notify", "params": { "title": "Research note written", "body": "notes/research/{{ slug(trigger.topic) }}.md", "level": "success" }, "position": [1000, 60] },
                        { "id": "failed", "type": "human.notify", "params": { "title": "Research stopped: {{ msg.stop }}", "body": "{{ msg.summary }}", "level": "warning" }, "position": [760, 240] }
                    ],
                    "edges": edges(&["start.out -> research.in", "research.out -> ok.in", "ok.then -> write.in", "ok.else -> failed.in", "write.out -> tell.in"])
                }),
            ),
        },
    ]
}

pub fn starter(id: &str) -> Option<Starter> {
    starters().into_iter().find(|s| s.id == id)
}

/// A new flow from a starter: fresh id, no capabilities, optional name.
pub fn instantiate(id: &str, name: Option<&str>) -> Result<Flow, String> {
    let s = starter(id).ok_or_else(|| crate::names::unknown("starter", id, starters().iter().map(|s| s.id).collect::<Vec<_>>()))?;
    let mut f = s.flow;
    f.id = new_id("f_");
    f.capabilities.clear();
    if let Some(n) = name.map(str::trim).filter(|n| !n.is_empty()) {
        f.name = n.to_string();
    }
    Ok(f)
}

/// The starters as JSON for the frontend (template ids `starter_<id>`).
pub fn starters_json() -> Value {
    serde_json::to_value(starters()).unwrap_or(Value::Null)
}
