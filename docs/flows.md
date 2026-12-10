# Flows

Flows are visual automations for AI loops, tools and events: wire nodes on an infinite canvas like n8n or Node-RED, or stack the same flow as Scratch-style blocks. The typical use is a loop such as "find one small thing and fix it" run by a small local model, with the hard parts handed to a paid model only after you approve.

The engine is the `mn-flow` crate (pure Rust: no network, no async, no model calls of its own). The editor is the Flow column (`src/lib/components/flow/`).

## Files

Flows live in `flows/<name>.flow.json` so they can go into git. Saving always gives the same bytes: nodes and triggers are sorted by id, edges by their ends, params by key, and short objects stay on one line.

```json
{
  "schema_version": 1,
  "id": "f_3b9c0e5a1d2f4c6b",
  "name": "Find one small thing and fix it",
  "capabilities": [],
  "limits": { "max_cost_usd": 0.0, "max_iterations": 5, "max_model_calls": 60, "max_node_runs": 400, "max_runtime_ms": 1800000, "max_tokens": 300000 },
  "triggers": [
    { "id": "on_save", "type": "trigger.file", "params": { "debounce_ms": 3000, "events": "save", "glob": "src/**" }, "position": [40, 60] }
  ],
  "nodes": [
    { "id": "sweep", "type": "ai.sweep", "params": { "checks": ["build"], "look_for": "warnings", "max_passes": 1 }, "position": [560, 40] }
  ],
  "edges": [
    { "from": "on_save.out", "to": "sweep.in" }
  ]
}
```

- Triggers and nodes share one set of ids (`lower_snake_case`). An edge is `node.port` → `node.port`.
- `subflows` (optional) hold reusable node groups. A `flow.subflow` node runs one; inside, `flow.input` receives what the node received and whatever reaches `flow.output` comes out.
- `schema_version` newer than the build is refused. Run records live in `.maker/flows/runs/<flow id>/<run id>.json`.

## Nodes

| Category | Node | What it does |
|---|---|---|
| Triggers | `trigger.manual` | Starts when you press Run (test payload in `payload`). |
| | `trigger.file` | A file matching `glob` is saved / changed (`on_file_save`, `on_file_edit`), debounced. |
| | `trigger.build` | A build failed / succeeded / finished (`on_compile_error`, `on_compile_success`). |
| | `trigger.check` | A project check failed / passed / finished (app signal `check_finished { check, ok, passed, failed, status, errors, warnings, duration_ms }`; `passed` / `failed` are 1 or 0 for this run). |
| | `trigger.schedule` | Cron in local time (`0 2 * * *`, `*/15 9-17 * * mon-fri`, `@daily`). A missed tick fires once. |
| | `trigger.webhook` | `POST http://127.0.0.1:<port>/flows/<flow id>/<trigger id>` with `Authorization: Bearer <token>`; loopback only, rate-limited, off until granted. **New token…** shows the token once with the full URL. Inventory API hooks are not this trigger (use `trigger.event` on `on_webhook_receive`). |
| | `trigger.serial` | A line from the serial monitor matches `pattern` (`port` empty = any); named groups go into `payload.groups`. Each match that queues a run is also published as `on_serial_regex`. |
| | `trigger.plan_step` | A plan step is ready (app signal `plan_step_ready`). |
| | `trigger.assistant` | An assistant observation (`build.failed`, `serial.error_pattern`, …) at or above an urgency. |
| | `trigger.event` | Any event-bus topic, with an optional filter expression. |
| AI | `ai.model` | One contract-checked model call: role, objective, named inputs, output shape (text, json + schema, choice, outline, edit). |
| | `ai.loop` | Any mn-loop recipe (fix a build error, small feature, research, write a note, plan, sweep, …). |
| | `ai.sweep` | Find one small thing, fix it, keep the fix only if the checks are no worse. |
| | `ai.cleanup` | The paid tier runs the same passes over the leftovers, within the cost limit. |
| | `ai.delegate` | Hands one self-contained task to a sub-agent on another pool model (`to`: auto / local / cluster / cloud, or `model` by name; `scope` = files given as context) under the chat's delegate policy and approvals, and waits for its folded result `{ ok, stop, summary, output }`. Claude Code, Antigravity and Codex runs are not reachable from flows. |
| | `ai.route` | Sorts a request by kind and difficulty with the hard-coded router (no model): `local` or `escalate`. |
| Tools | `tool.call` | Any gateway tool, arguments mapped from the message with templates. |
| Logic | `logic.if`, `logic.switch` | Route by a condition / by case (one output per case). |
| | `logic.for_each` | Runs its body once per item, one at a time, and collects the results. |
| | `logic.loop_until` | Repeats its body, feeding each result into the next round, until `until` holds, the result stops changing, or `max_iterations`. |
| | `logic.retry` | Runs its body; on an error waits (backoff × factor) and tries again; `failed` after the last attempt. |
| | `logic.try` | Runs its body; an error anywhere inside stops the body and goes to `catch`. |
| | `logic.wait`, `logic.rate_limit` | Delay; at most N per minute (delay or drop). |
| | `logic.merge` | `any`: pass through; `all`: wait for each connected input and send `{ in1, in2, in3 }`. |
| | `logic.stop` | Ends the run with a message. |
| Data | `data.set`, `data.template`, `data.pick`, `data.regex`, `data.compute` | Set fields and run variables; build text; pick by path (`msg.errors[0].file`, `$.items[*].name`); regex extract; compute an expression. |
| Human | `human.approval` | Pauses until you approve or deny (an unattended run waits for you). |
| | `human.ask` | Asks a question; the answer is added as `answer`. |
| | `human.notify` | A notification; the message goes on. |
| Code | `code.script` | A short script in a sandbox (no network, no files): input is the message, the return value goes on. |
| | `flow.subflow` | Runs a sub-flow of this flow. |

Containers (`for_each`, `loop_until`, `retry`, `try`) wire `body` into their steps and the last step back into `next` (a dotted port). These loop-back wires are the only cycles allowed; anything else is a validation error.

## Expressions and templates

Conditions, computed values and templates use a small closed language (no `eval`, no host access):

- Names: `msg` (the incoming message), `vars` (run variables), `trigger` (the trigger payload), `run` (`id`, `unattended`, `date`, …), `nodes.<id>` (a node's last output), `loop` (`index`, `iteration`, `attempt`).
- Operators: `+ - * / %`, `== != < <= > >=`, `&& || !` (or `and or not`), `a.b`, `a[0]`, `a[-1]`, `[1, 2]`, `'text'`.
- Functions: `len contains starts_with ends_with lower upper trim replace matches split join min max sum abs round floor ceil num str bool json default keys values first last map slug`.
- Empty values (`null`, `false`, `0`, `""`, `[]`, `{}`) are false. A result that is not a finite number is an error.
- Templates: `"Fix {{ msg.file }}:{{ msg.line }}"`. A param that is only `{{ expr }}` keeps the value's type (a list stays a list).

Mistakes come back with the nearest valid name: `unknown function 'lenght'; did you mean len?`.

## What a flow may do

A flow can only use what you granted it (roadmap §3.18.3a). New flows, starters and imported flows start with nothing.

| Capability | Lets the flow |
|---|---|
| `tools.<group>` | call gateway tools of that group (`files`, `project_write`, `code`, `notes`, `plans`, `cad`, `vcs`, `web`, `lab`, `hardware`, …). Runs you start still go through the gateway's approval. |
| `unattended.<group>` | call *state-changing* tools of that group when a trigger started the run |
| `triggers` | start by itself (otherwise its triggers are dormant) |
| `webhook` | listen for its webhook on 127.0.0.1 |
| `ai.local` / `ai.paid` | call local / paid models (paid within `limits.max_cost_usd`, which starts at $0) |
| `delegate`, `script` | hand work to other agents; run sandboxed scripts |

Rules the engine enforces before every effect:

- A tool node runs only if its tool's group is granted. Loops get the same rules (`CallCtx.policy`) for the tools they use.
- A run a trigger started is **unattended**: it never runs actuating tools (power, heat, motion, flashing; confirm-each-call tools count as actuating), whatever was granted, and runs state-changing tools only with `unattended.<group>`.
- Grants are bound to this machine. The file's `capabilities` list shows them in reviews, but the effective set is the file ∩ a ledger kept outside the project, so a flow pulled from git or copied in gets nothing until you grant it here. Editor saves never change grants; only the Access panel does. An AI builder cannot grant (`grant_capability` is user-only and not offered to models) and can only lower limits.
- Webhook tokens are set only by you (New token in the inspector shows the token once and stores its hash). Sharing (Copy as JSON / `export_flow`) and importing (`import_flow`) drop grants and webhook token hashes.

The Access panel lists what the flow needs, what is granted, and in plain words what it can and cannot do when it starts by itself.

## Running

- **Limits** (per run): wall time (time waiting for you does not count), model calls, tokens, spend, loop rounds, node runs. They are checked before every node; the model runners get what is left (`budget`).
- **Timeouts** per node (`timeout_ms`): runners get the deadline; a call that comes back late counts as timed out.
- **Stop** and **Pause** take effect before the next node.
- **Errors** go to the innermost `try` / `retry`; elsewhere they fail the run at that node.
- **Backpressure**: loops run one item at a time; a run's message queue is bounded; triggers are debounced and queued per flow (bounded, a burst of the same trigger becomes one run with the latest payload).
- **Loop guards**: iteration caps (the node's and the flow's), "result unchanged for N rounds" detection, and mn-loop's own progress checks inside AI loops.

## Debugging

- Wires pulse as messages move; hover a wire (or select it) to see its last values (cut to a few KB).
- Nodes show latency, token and cost badges.
- Breakpoints (the dot on a node, or **B**) pause before that node; then **Step** (one node) or **Continue**.
- **Runs** lists past runs: **View** shows a run's badges and wire values; **Replay** steps through it again answering every tool and model call from its record, with no side effects (it stops if the flow no longer matches); **Run again** repeats it for real with the same trigger payload.

## Blocks

**Blocks** shows the same flow as scripts: an event on top, actions stacked below, loops and try/retry as C blocks holding their body, if/switch/approval with a mouth per branch. "↩ back to the loop" marks the block whose result goes back into the loop. Tree-shaped flows convert both ways without loss; a flow with a merge, a fan-out or a wire into a second input shows "open in node view". Drag blocks between blocks, or use the keyboard: **Alt+↑/↓** moves a block, **Delete** removes it.

## Starters

| Starter | What it does |
|---|---|
| Find one small thing and fix it | On save or a failed build: local sweep → verify → loop until nothing is found or nothing changes. |
| Nightly: local sweep, then paid cleanup | 02:00: local sweep until passes stop helping; leftovers → your approval → paid cleanup within a $0.50 cap → verify. |
| Build failed → explain + propose a fix → ask me | Diagnostics → explanation → proposed fix → approval → local fix loop. |
| Serial error pattern → log to note + notify | Brownout / panic / watchdog lines → `notes/logs/serial-errors.md` → notification. |
| Webhook → add a plan step | POST `{ plan, title, who? }` → `plan_update`. |
| Research a topic → cited note | `research_web` loop → `notes/research/<topic>.md`. |

## Building flows with AI

`ops::ops_schema()` is a compact description of the ops, node types, recipes and the expression language for model prompts. Ops: `add_node`, `connect`, `disconnect`, `set_param`, `remove`, `set_trigger`, `set_limits` (lower only), `set_info`, `set_disabled`, `revoke_capability`. An AI actor cannot grant capabilities, raise limits or set webhook tokens. `ops::apply_all(flow, ops, Actor::Ai, ctx)` applies a batch, skips and reports failed ops, then validates; `ops::flow_summary(flow)` is the flow as a short listing for model context.

## Keys

Canvas: **Tab** to a node, arrows move it (**Shift** for more), **Delete** removes the node or wire, **B** breakpoint, **F** fit, **+**/**−** zoom, drag empty space to pan, wheel to zoom. Column: **Ctrl+Z** / **Ctrl+Shift+Z** undo / redo.

## Integration (for the app)

### Traits

| Trait | Back it with |
|---|---|
| `exec::ToolRunner` | `meta`: `mn_mcp::ToolInfo` (`group`, `mode_safety()`); `call`: `Gateway::call` with `Session::unattended("flow:<id>")` when `ctx.unattended`, else attended; guard and constitution apply there. |
| `exec::ModelRunner` | `step`: an mn-loop `solve` with an `Objective` built from the request; `run_loop`: `serde_json::from_value::<mn_loop::Job>(req.job)` then `Runner` with the profile for `req.tier` (`local` / `paid`), limits from `req.budget`, and an `mn_loop::Tools` impl that filters with `ctx.policy.check(meta)`. For `ai.sweep` put `{ found, fixed, leftovers }` in `LoopResult.output` (from `mn_loop::sweep::report`: leftovers = hard + left issues as findings). |
| `exec::Clock` | `exec::SystemClock`. |
| `exec::Notifier` | the app's toasts / notification inbox. |
| `exec::Approver` | the approval UI; return `Pending` when nobody can answer now, save the run (`store::save_state`) and call `Executor::resume` + `answer` later. |
| `exec::ScriptRunner` | the notebook's QuickJS / bwrap kernels or a container sandbox (`exec::NoScripts` otherwise). |
| `exec::Delegator` | mn-workflow delegate (the desktop app: `delegate.rs`, the chat tool's path; `exec::NoDelegate` otherwise). `DelegateRequest { to, model, task, context, scope }`. |

Run `Executor::advance(Advance::Run)` on a worker thread, forward `FlowEvent`s from `on_event`, and save `record()` with `store::save_run` when it ends (prune with `store::prune_runs`). `cancel_flag()` and `pause_flag()` are `Arc<AtomicBool>`s for Stop / Pause.

### Event topics

`trigger.event` lists every `mn_events` topic; the checker warns when nothing in this build publishes the chosen one (`Topic::produced`, `mn_events::PRODUCED`; a test in the app checks each has a publish site). Topics added for flows:

| Topic | Published when | Payload |
|---|---|---|
| `on_desktop_switch` | you switch desktops (Ctrl+K 1…9); flows of the project now open see it | `{ from, to, project }` (1-based) |
| `on_app_idle_timeout` | no keyboard, pointer or wheel input (and no window focus) for 5, 15, 30 and 60 minutes, each once per idle stretch | `{ idle_minutes, idle_secs }` |
| `on_serial_regex` | a serial trigger matched a line and queued a run | `{ port, line, groups, pattern, flow, trigger }` |
| `on_mqtt_topic_receive` | a message arrives on an MQTT subscription (Hub) | `{ subscription, topic, payload, retained, bytes, parsed_json? }` |
| `on_ble_advertisement` | a BLE scan (BLE panel) heard a device; no background scanning | `{ address, name, rssi, services, driver }` |
| `on_cad_recompile` | a CAD render finished (WASM or native) | `{ file, ok, ms, engine, triangles, error }` |
| `cron_interval_timer` | once a minute (not shown in the activity log) | `{ at, minute, hour, interval_secs }` |
| `on_webhook_receive` | an inventory API hook (`via: "local-api"`) or a flow webhook (`via: "flows"`, with `flow`, `trigger`) | `{ hook, body, signed, via }`; never the token |

### Triggers

- Feed bus events and the app signals (`check_finished { check, ok, passed, failed, status, errors, warnings, duration_ms }`, `plan_step_ready { plan, step, title, owner }`, `assistant_observation { key, subject, summary, urgency }`) to `triggers::match_event(flow, effective_caps, event)`. Paths in file events are project-relative.
- Each scheduler tick (every 20 s): `triggers::due_schedules(flow, caps, last_tick, now)` (local `NaiveDateTime`), then `triggers::schedule_fire`.
- Serial lines are high-rate: build a `triggers::SerialWatch` from the enabled flows (regexes compiled once) and skip lines entirely while `wants_lines()` is false; `line(port, text)` gives the fires (serial-trigger matches carry `pattern`). `on_serial_regex` is never fed back to `trigger.serial`.
- Queue fires per flow in a `TriggerQueue` (`offer(fire, now, triggers::debounce_ms(trigger))`), start a run from `ready(now)` when the flow is idle: `RunOptions::from_fire`.
- Webhook listener: bind 127.0.0.1 only (`webhook::is_loopback`), one `RateLimiter` per trigger (`rate_per_minute`), then `match_event` with topic `on_webhook_receive` and payload `{ flow, trigger, token, body }` (built by the listener, never published). Publish `webhook::bus_payload(…)` on the bus instead, the shape every `on_webhook_receive` producer uses.

### Grants

Keep a `grants::Ledger` in the app data dir (not the project). Effective capabilities = `ledger.effective(project_root, &flow)`. The grant command updates both `store::set_capabilities` and `ledger.grant`.

### Tauri commands

| Command | Args | Returns |
|---|---|---|
| `flow_list` | – | `FlowEntry[]` |
| `flow_load` | `path` | `FlowView { path, flow, effective, requested, changed_since_grant, report, problems }` |
| `flow_save` | `path: string \| null, flow` | `FlowView` (grants in `flow` ignored) |
| `flow_create` | `name, starter: string \| null` | `FlowView` |
| `flow_delete` | `path` | – |
| `flow_import` | `text` | `FlowView` (`import_flow`: no grants, new id) |
| `flow_export` | `path` | `string` (`export_flow`) |
| `flow_validate` | `flow` | `Problem[]` (with the gateway's tools and the effective grants) |
| `flow_grant` / `flow_revoke` | `path, capability` | `FlowView` (UI only, never an AI tool) |
| `flow_webhook_token` | `path, trigger` | `{ token, url, listener }` (UI only; stores the hash; starts the listener, `url` has its port) |
| `flow_run` | `path, trigger: string \| null, payload: Json \| null, breakpoints: string[]` | `{ run_id }` (attended) |
| `flow_stop` / `flow_pause` / `flow_step` / `flow_continue` | `run_id` | – |
| `flow_breakpoints` | `run_id, nodes: string[]` | – |
| `flow_answer` | `run_id, reply: HumanReply` | – |
| `flow_waiting` | – | `HumanRequest[]` |
| `flow_runs` | `flow_id` | `RunSummary[]` |
| `flow_run_record` | `flow_id, run_id` | `RunRecord` |
| `flow_replay` | `path, run_id, breakpoints` | `{ run_id }` (`RunOptions::replay`) |
| `flow_rerun` | `path, run_id` | `{ run_id }` (`RunOptions::rerun`) |
| `flow_apply_ops` | `path, ops` | `ApplyReport` (`Actor::Ai`; for an AI builder, not used by the UI, which saves with `flow_save`) |
| `flow_activity` | – | – (UI input, throttled to one call per 20 s: resets the idle timer) |
| `flow_ops_schema` | – | `ops_schema()` |
| `flow_summary` | `flow` | `string` |

Events: `flow://event` with `{ run_id, flow_id, event: FlowEvent }`. The column also uses the existing `ai_tools_list`.

### Column

Kind `flow` (`{ id, kind: "flow", path?: string }`), component `src/lib/components/flow/FlowColumn.svelte` with props `{ column, index }`.

### Tests

`cargo test -p mn-flow`; `cargo test -p mn-flow --features mn-loop-contract` also checks that every loop job deserializes into `mn_loop::Job`. The frontend ships generated copies of the catalog and starters (`src/lib/flow/*.generated.json`); a Rust test fails when they drift: regenerate with `MN_FLOW_UPDATE_SNAPSHOTS=1 cargo test -p mn-flow`.
