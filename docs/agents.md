# Agents: roster, roles and chat integration

`crates/mn-agents` puts the app's own models, Claude Code, Antigravity (`agy`) and Codex behind
one trait, routes **roles** to them with fallbacks, budgets and privacy rules, and gives the chat
`@mentions`, briefs and attributed results. Frontend logic is in `src/lib/agents/`, components in
`src/lib/components/agents/`.

## Backends

| | Built-in | Claude Code | Antigravity | Codex |
|---|---|---|---|---|
| Runs as | app chat service (`AiService`) | `claude -p --output-format stream-json --verbose` | `agy --print=<brief> --output-format stream-json` | `codex exec --json … -` |
| Prompt | in-process | stdin | one `--print=` argument (Go flag value; can't become a flag; max 120 KB) | stdin |
| Read-only mode | tools gated by gateway | `--permission-mode plan` | `--mode plan` | `--sandbox read-only` |
| Edit mode | app tools (gateway) | `acceptEdits` + allow-list | `--mode accept-edits --sandbox` | `--sandbox workspace-write` (no network) |
| Approvals to the app | yes | yes (`--permission-prompt-tool` via the MCP bridge) | no (print mode can't ask) | no (exec can't ask; sandbox refuses) |
| App tools (MCP) | native | per run (`--mcp-config`, `--strict-mcp-config`) | only after a one-time, user-confirmed `agy mcp add makers-notebook -- <bridge>` | per run (`-c mcp_servers.makers-notebook.command/args`) |
| Cost | local / API | subscription | free tier (quota) | subscription or API key |
| Detect (zero cost) | model list | `--version`, `auth status` (JSON) | `--version`, `agy models` | `--version`, `login status` |
| Unrestricted (per run, red confirm) | n/a | `bypassPermissions` | `--dangerously-skip-permissions` (drops `--sandbox`) | `--dangerously-bypass-approvals-and-sandbox` |

Always: no shell; argv values that could be flags are refused (model, session ids); scrubbed
environment (`mn_pty::env` + other agent CLIs' session markers + **other vendors' API keys**: a
Gemini run never sees `OPENAI_API_KEY`); own process group (Stop reaches children); time limit;
per-run baseline (below). agy also gets `--disable-slash-commands` so a brief starting with `/`
stays text.

All CLIs' output becomes `AgentEvent`: `started{model}`, `text{delta}`, `thinking`,
`tool_use{name, summary}`, `tool_result`, `file_edit{path}` (project-relative; outside the project is
dropped), `usage{tokens, cost?}`, `notice`, `error{kind: quota|rate_limit|auth|network|unsupported|timeout|crash|denied|other, retry_after_ms}`, `done{ok, summary}`.
Quota/rate-limit errors are recognised in any line (e.g. agy's `RESOURCE_EXHAUSTED (code 429) …
Resets in 152h30m38s`), booked in the `QuotaBook` (`<app data>/ai/agent-quota.json`) with the
named wait or a backoff, and routing skips the agent until then.

### Review for every agent

`runner::start` takes a baseline with `mn_claude::baseline` under the run id (`agy-…`, `codex-…`),
so `claude_run_diff/file/reject/reject_all/accept` work unchanged for any agent run and
`ClaudeReview.svelte` renders it (`toClaudeRun()` adapter). Baselines share one store per project,
so **only one editing run per project at a time** (Claude column or agent) or diffs mix.

## Roles

Objective contracts are hard-coded in `roles.rs` (`CATALOG`) and put into every brief; the same
objective whichever model fills the role.

| Role | Objective (short) | Output | Mode | Default privacy |
|---|---|---|---|---|
| chat | answer accurately using project context; don't change files unless asked | Markdown, cite `path:line` | read | any |
| planner | goal → plan through the plans tools; owners, done-when, risks; hands-on = human | plan ops + summary | read | any |
| coder | smallest correct diff, conventions, tests, run checks | edits + summary | edit | any |
| reviewer | real bugs/safety/rule breaks with evidence; no edits | JSON findings (`FINDINGS_SCHEMA`, parsed by `parse_findings`) | read | any |
| researcher | web + wiki + notes, primary sources, cite every claim | Markdown + Sources | read | any |
| tester | run checks, classify each failure (change / pre-existing / flaky) | Markdown | read | any |
| cad | OpenSCAD change, parametric, mm, printable, still renders | .scad edits + notes | edit | any |
| writer | notes/docs accurate to the project, existing voice | Markdown edits | edit | any |
| autocomplete | continue at cursor | inserted text only | stream | private |
| quick | short answer / routing | 1–2 sentences | stream | any |
| vision | describe/reason about images | Markdown | stream | any |
| embeddings | vectors for search | vectors | stream | private |

Agent CLIs cannot fill autocomplete, quick, vision, embeddings.

### roles.json (v2)

`<project>/.maker/ai/roles.json` over `<app data>/ai/roles.json` (a project role replaces the
global one entirely). Missing global file = preset `local-first`.

```json
{
  "version": 2,
  "preset": "claude-codes-gemini-reviews",
  "roles": {
    "coder": {
      "candidates": [
        { "agent": "claude-code" },
        { "agent": "antigravity", "when": "on_limit" },
        { "agent": "model:engine/qwen3.5-9b", "when": "offline" }
      ],
      "budget": { "max_usd_per_run": 1.0, "max_usd_per_day": 5.0, "max_tokens_per_run": 200000 },
      "privacy": "private",
      "second_opinion": false
    },
    "reviewer": { "candidates": [{ "agent": "antigravity" }, { "agent": "codex" }], "second_opinion": true }
  }
}
```

Agent refs: `claude-code[:model]`, `antigravity[:model]`, `codex[:model]`, `model:<pool ref>`, or a
symbolic pool model `model:@local | @local-small | @cluster | @private | @cloud | @embed | @vision | @autocomplete`.
`when`: `always` (default), `on_limit` (an earlier one is out of quota/rate limited), `offline`.
v1 (`"coder": ["claude-code", "antigravity"]`, or no `version`) is migrated on load; unknown
roles/agents/conditions are dropped with warnings; unknown privacy becomes `local_only`; a newer
version is refused.

### resolve(role, cx) hard rules

Privacy (role default ∨ assignment, tightened to `private` when the project disallows cloud or the
thread has local-only items) is checked before anything else: a private/local-only role **never**
resolves to a cloud agent. Then: capability, excluded-this-turn, offline, availability (detect),
quota cooldown, budget caps (local agents are never over budget), second opinion (reviewer vendor ≠
coder vendor; `antigravity:claude-*` counts as Anthropic). The result carries every skip with its
reason and a note ("Claude Code: out of quota — using Antigravity"). `after_failure()` books the
cooldown and returns "Antigravity is out of quota (retry in 2 h). Use Claude Code instead?".

Presets: `all-local`, `local-first`, `claude-codes-gemini-reviews`, `gemini-codes-claude-reviews`,
`cheapest`, `best-quality`.

## Chat

* **Picker**: `agents_picker` → Local / Cluster / API / Agents with cost and privacy badges (`AgentPicker.svelte`).
* **@mentions**: `@claude`, `@gemini`/`@agy`, `@codex`, `@local`, `@small`, `@cluster`, `@cloud`,
  any role (`@reviewer`, `@planner`), `@claude:opus`. Not inside code, not in e-mail addresses.
  `route_turn(text)` → distinct targets in order + the prompt with leading mentions removed.
  `MentionMenu.svelte` does the `@` autocomplete.
* **Brief** (`brief::build_brief`): core instructions (`system_prompt(root)`), role contract,
  conversation digest (last N turns nearly verbatim, older one-line or a model summary), focus
  (file, lines, selection), plan step, task. Budgeted; the task always survives. The lead passes
  it through the privacy guard before it leaves the app.
* **Result**: `AttributedMessage` (agent, model, role, tokens/cost, files changed, `review_run`) →
  `AgentRunCard.svelte`; `to_markdown()` is what the thread stores.
* **Plan steps**: `brief::step_handoff(plan, n, budget)` → (role via `@role(x)` chip or wording,
  rendered handoff); `brief::child_result(...)` → `mn_workflow::delegate::ChildResult` for
  `fold_result` / `ops_from_child` (AI steps get done/blocked; human steps only a log line).

## Integration (src-tauri; for the lead)

> Wired in wave 2: `src-tauri/src/agents.rs`, the chat hook in `ai_chat_send`, the `claude.rs` changes and the UI mounts. See docs/integration.md §11 and §16 for what differs from this plan (approval once per thread and agent kind; the hook lives in the Tauri layer).

New `src-tauri/src/agents.rs` with `AgentsState { runs: Mutex<HashMap<String, RunHandle>>, records: Mutex<()>, quota: Mutex<QuotaBook>, detections: Mutex<BTreeMap<AgentKind, Detection>>, next: AtomicU32 }`.
Add `mn-agents = { path = "../crates/mn-agents" }` to `src-tauri/Cargo.toml`.

| Command | Args | Returns | Body |
|---|---|---|---|
| `agents_roster` | – | `Vec<BackendInfo>` | `roster::agents()` |
| `agents_detect` | `kind: Option<AgentKind>` | `Vec<RosterEntry>` | spawn_blocking `roster::detect/detect_all(&SystemProbe::default())`, `api::with_quota`, store in `detections`; clear an `auth` cooldown when logged in |
| `agents_picker` | – | `Vec<PickerEntry>` | `roster::picker(models, detections)`; `models` = `AiService::models()` → `ModelInfo` (class `cluster` for cluster-node providers, `metered` for API-key cloud credentials) |
| `agents_catalog` | – | `Vec<RoleSpecView>` | `api::catalog_view()` |
| `agents_presets` / `agents_preset` | – / `id` | `PRESETS` / `RoleAssignments` | `presets::preset(id)` |
| `agents_roles_get` | `scope` | `RolesView` | `api::roles_get(data_dir, root, scope)` |
| `agents_roles_set` | `scope, roles` | `RolesView` | `api::roles_set` |
| `agents_roles_clear_project` | – | `RolesView` | `api::roles_clear_project` |
| `agents_resolve` | `role, coder: Option<String>` | `ResolveResult` | build `ResolveCx` (below), `api::resolve_view` |
| `agents_mentions` | – | `Vec<MentionName>` | `mentions::vocabulary()` |
| `agents_start` | `req: StartRequest` | `StartedRun {record, note, warnings}` | see flow |
| `agents_cancel` | `id` | `()` | `RunHandle::cancel` |
| `agents_runs` | – | `Vec<AgentRunRecord>` | `history::load(root)` + live records |
| `agents_fallback` | `run_id` | `Option<Suggestion>` | `route::after_failure(role, roles, cx, agent, kind, retry, msg)`, save quota |
| `agents_antigravity_add_bridge` | – | `String` | run `agy` with `antigravity::mcp_add_args(&bridge)` (no shell, scrubbed env); only from the confirm button |

Events: `agents://event` `{run, event: AgentEvent}` and `agents://done` `{run: AgentRunRecord, message: AttributedMessage}`.

`ResolveCx`: `models` (as above), `agents` = detections, `quota` = book, `now_ms`, `offline`
(network state), `cloud_allowed` = privacy policy (`firewall::Source::from_ai_config(..).allows_all()`
or `ai.cloud_allowed`), `local_only_context` = the thread has `local_items`, `spent_today` per role
(sum from `agent-runs.json`), `est_usd` from the brief's `est_tokens` × model price, `coder` = the
agent of the run under review, `exclude` = agents that failed this turn.

`agents_start` flow: (1) route: `req.agent` parsed, or `mentions::route_turn` target, or
`resolve(req.role)`; an explicit agent still goes through the privacy check (resolve with a one-item
assignment). (2) brief: `build_brief` with `system_prompt(root)`, thread turns, focus. (3) guard:
run the brief through the same `Payload::assemble`/eligibility as `chat()` for a cloud
destination; refuse or mask as there. (4) built-in agent (`Launch::InProcess`) → call
`AiService::chat` with that `model_ref` and map `ChatEvent`s with `builtin::ChatEventParser::event`
(serialize each `ChatEvent` to JSON). (5) external → `RunRequest { mode: spec.mode or req.mode,
approval: Unrestricted{confirmed: req.unrestricted} only when the user ticked it, bridge: claude.rs
`bridge(&mcp)`, settings: claude.rs `write_run_settings(&fw)` for Claude Code, allow: Claude settings'
allow-list, max_usd/max_turns from the role budget, timeout_secs: 1800 }`, `runner::run(backend,
&req, &id, Some(30 min), Some(ReviewCfg { excludes: DEFAULT_EXCLUDES, lock: Some(&BASELINES) }), emit)`;
`id = runner::run_id(kind, now, n)`. (6) on done: `history::upsert/save`, `AttributedMessage::new`,
append `to_markdown()` to the thread as an assistant message (attributed), on a fallback-worthy
error book the quota (`QuotaBook::note`, `save_quota`); on success `QuotaBook::clear`.

Changes needed in existing src-tauri code:

* `claude.rs`: make `BASELINES` `pub(crate)`; `with_store(writes)` and `claude_checks_begin` must also refuse while an agent run is live in the project; `find_run` falls back to `mn_agents::history::load` + `history::to_claude_record` so `claude_verification`/`claude_checks_*` (ClaudeVerify) work for agent runs (and `store_checks` writes to `agent-runs.json` for those ids).
* `ai/service.rs::chat`: before step 1, `mentions::route_turn(prompt)`: if a target is an external agent or a role that resolves to one, hand the turn to `agents_start` (thread id, role) instead of the pool and return; a role resolving to a built-in model just swaps `model_ref`. Thread model selection: `ChatInput.model_ref` may be an agent ref (`claude-code`, …) from the picker → same path.
* Ghost text / quick / embeddings callers: resolve `Role::Autocomplete` / `Quick` / `Embeddings` to pick the model instead of hard-coded defaults (optional, same `resolve`).
* Register commands in `lib.rs`, manage `AgentsState`.

Frontend to mount:

* Settings › AI: `AgentRoster.svelte` and `RoleMatrix.svelte` (no props).
* Chat header: `<AgentPicker entries={await agentsApi.picker()} value={thread.agent} onchange=… />`.
* Chat input: wrap the textarea in `position: relative`, add `<MentionMenu bind:this={menu} text caret onpick />`, call `menu.handleKey(e)` first in keydown.
* Chat transcript: render agent turns with `<AgentRunCard run live fallback oncancel onreview onrejectall onfallback />` (live = `applyAgentEvent` fold of `agents://event`).
* Columns: register kind `agent` → `<AgentColumn index kind="antigravity" />` (also `"codex"`, `"claude_code"`), next to `claude` → `ClaudeColumn`.

## Live verification (2026-11-19)

* `claude 2.1.328`, `agy 1.5.11`, `codex-cli 0.170.0` installed; `claude auth status` logged in;
  `agy models` lists 23 models (Gemini 4 Neon/Argon/Hydrogen, 3.8 Flash, Claude 5.5, GPT-OSS);
  `codex login status` = not logged in.
* agy headless run: `--print=… --output-format stream-json --mode plan --model gemini-3.8-flash-low`
  → `testdata/agy_ok.jsonl` (9,975 tokens, free tier). A second tiny run happened by accident while
  checking `--print=` parsing (bad `--output-format` value falls back to text and runs).
* codex: `codex exec --json -s read-only --ephemeral -` logged out → `testdata/codex_auth.jsonl`
  (401, retries as `error` events, `turn.failed`). No cost.
* Claude Code: no new run; parsers use `crates/mn-claude/testdata` (captured earlier).

Fixtures: `agy_ok.jsonl`, `codex_auth.jsonl` captured; `agy_quota.txt` copied from agy's own log
of a quota-exhausted run; `agy_tool.jsonl` (tool-step field names) and `codex_ok.jsonl` (documented
exec schema) are synthetic.

## Known gaps

* agy tool-step fields are guessed (no tool run captured); the parser reads several names.
* agy and Codex cannot route permission requests to the app. `agy acp` (Agent Client Protocol)
  supports per-session MCP servers and permission requests and is the better long-term transport.
* agy has no turn/cost flag and no per-run MCP; the brief is visible in `ps` (it is an argument).
* Codex success stream is from the documented schema, not captured (not logged in here).
* Cost for agy/Codex runs is not reported (tokens only); `max_usd_per_run` relies on estimates.
* No worktree isolation yet: one editing run per project at a time.
