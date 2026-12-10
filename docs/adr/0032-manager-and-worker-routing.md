# ADR 0032: Manager and worker routing

- **Status:** Accepted (2026-12-09). Records decisions already made in `crates/mn-manager`, `src-tauri/src/manager.rs` and `crates/mn-eval`.
- **Goal:** BLADE turns a goal into a plan, hands each step to the right worker (local model, cloud model, agent CLI or the person), checks the result and reports (roadmap M3), with the same outcome on any model tier.
- **Details:** [docs/integration.md](../integration.md) §29 and §32.

## Decisions

### 1. The manager is pure
- `mn-manager` has no processes, network or blocking calls. The host implements `Workers`, `PlanStore` and `Checks`; `Manager::tick` returns actions. The same core runs in the app and in `blade-daemon` (ADR 0030).

### 2. Plans come from a strict proposal schema
- A model's reply is one JSON object `{goal, steps: [{title, who, done_when, …}]}`. Every step needs an owner and a "done when"; an AI-owned step that is risky, hands-on, money or deletion is rejected, and the re-ask lists every reason.

### 3. Routing is a rule table, not a prompt
- In order: hardware, money, deletion and `@risk` go to the person; a local-only step never goes to a cloud worker; quota cooldowns; cost ceilings (per step and per day); a minimum tier per task family; a measured pass rate of at least 60 % when skill cards exist. The cheapest adequate worker wins.
- **Skill cards** come from the eval harness (`mn-eval`, `<project>/.maker/ai/skills.json`): 31 golden tasks graded by deterministic checks only, never by another model. Without skill cards only the tier table applies.

### 4. Review by probes
- A step's `check:` and "done when" become probes (named check, file exists, file contains, step done, report present). Pass closes the step; fail reopens it with the reason logged; plain words become a question for the person.

### 5. Escalation is bounded
- Three failures on a tier raise the floor one tier; failing at the top tier, running out of workers or nine attempts in total hands the step to the person, and the manager never restarts it.

### 6. Autonomy and concurrency
- The constitution dial applies: Advise proposes only, Assist asks before starting, Delegate acts. Hardware, money and deletion always ask.
- One manager run at a time per project, and none while another editing run is live.

### 7. One work-order template for every worker
- Every hand-off brief uses the same sections (Goal, Your part, Referenced files, What to do, Do not, Return), whatever the model. Sub-agents get only read-only tools that the step's `tools:` list and the policy allow.

## Consequences

- Small models get fixed options and short steps instead of free choice, and routing decisions can be explained and tested.
- The routing is only as good as the skill cards; the 6B tier has no recorded results yet.

## Not done

- Manager runs are signed as each worker's agent, not as a manager actor of their own.
- The `delegate` tool schema does not advertise `plan_step`.
