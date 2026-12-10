# ADR 0034: Flows engine

- **Status:** Accepted (2026-12-09). Records decisions already made in `crates/mn-flow`, `src-tauri/src/flows.rs` and the Flow column.
- **Goal:** visual automations for AI loops, tools and events (roadmap Phase 12), safe to run unattended and to build with small models.
- **Details:** [docs/flows.md](../flows.md), [docs/integration.md](../integration.md) §22.

## Decisions

### 1. Flows are project files
- `flows/<name>.flow.json`, saved with sorted ids and short objects on one line, so the same flow always gives the same bytes and diffs read well in git.

### 2. A pure, deterministic executor
- `mn-flow` has no network, no async and no model calls of its own. Tools, models, the clock, notifications, approvals, scripts and delegation sit behind traits that the app (and `blade-daemon`) implement. This makes runs testable and replayable from their records.

### 3. A hard-coded node catalog and a closed expression language
- Node types, ports and params are fixed in code. Expressions and templates use a small closed language with no `eval`.

### 4. Capabilities start at zero and are bound to the machine
- New, starter and imported flows have no grants. Capabilities (`tools.<group>`, `unattended.<group>`, `triggers`, `webhook`, `ai.local`, `ai.paid`, `delegate`, `script`) are granted only by the person in the Access panel.
- The effective set is the file's list intersected with a ledger outside the project, so a flow pulled from git gets nothing until granted here. Sharing and importing drop grants and webhook token hashes.

### 5. Unattended runs never actuate
- A run started by a trigger is unattended: it never calls actuating tools (power, heat, motion, flashing), whatever is granted, and calls state-changing tools only with `unattended.<group>`. Tool calls still go through the guard, the constitution and the gateway, signed as `flow/<id>`.

### 6. AI builds flows through typed ops
- Models edit flows only through ops (`add_node`, `connect`, `set_param`, `set_limits` lower only, …). An AI actor cannot grant capabilities, raise limits or set webhook tokens; nodes it adds are marked.

### 7. Limits everywhere
- Per run: wall time, model calls, tokens, spend (paid spend starts at $0), loop rounds and node runs, checked before every node; per-node timeouts; bounded queues; debounced triggers; loop guards that stop when results stop changing.

## Consequences

- Flows can run in the daemon with the window closed under the same rules.
- The catalog grows only by code changes.

## Not done

- The loopback webhook listener is not started; `ai.delegate` has no backend; notifications are toasts only.
