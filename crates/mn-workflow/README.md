# mn-workflow

Plans shared by the human and the AI. A plan says what the AI can do, what the
human must do (solder, measure, buy, flash, approve), in which order, and gives
each side the context a step needs. Pure Rust: no model calls, no network, no async.

## Pieces

| Module | What |
|---|---|
| `model` | `Plan`, `Step`, `Owner` (ai/human/both), `State`, `CtxRef`, `Risk`, board items, `NodeId` (`s3`, `b7`, `goal`) |
| `rules` | `classify_owner`, `topo_order`, `next_actions`, `validate`, `progress`, `can_ai_continue` |
| `ops` | `Op` + `Plan::apply(op, actor, now)`: permission checks, every change logged |
| `handoff` | `handoff(plan, n, to)` → `render_for_model(budget)` / `render_for_human()` |
| `outline` | `draft_from_outline`: a numbered list from a small model → a plan |
| `json` | `tool_view` (compact) and `parse_ops` (forgiving, helpful errors) |
| `store` | SQLite `<project>/.maker/plans.db`: change log, `history`, `undo_last`, optional `plans/<id>.md` mirror |
| `views` | `kanban`/`move_card`, `mindmap`/`mindmap_ops`, `whiteboard`/`canvas_ops`: all produce `Op`s |
| `delegate` | sub-agent policy: `decide`, `pick_target`, `Ledger`, `fold_result`, `ops_from_child`, tool schema |

## Rules the AI cannot get around

- The AI never marks a human or shared step done or skipped, and never changes a human step's state.
- It cannot take over a `@risk` step or one that looks like hands-on work, and cannot remove or lower a risk.
- These checks live in `Plan::apply`, so the kanban, mind-map, whiteboard, tool calls and sub-agents all hit them.
- `can_ai_continue` stops unattended runs at human gates, open questions to the human, risky next steps,
  and after N AI completions without a human entry.
- `undo_last` only undoes the actor's own latest change; the AI can never undo the human.

## Markdown format (import/export, optional mirror)

```markdown
---
plan: servo-gripper
goal: Gripper opens/closes from a button
status: active            # draft | active | paused | done | abandoned
created: 2026-11-19
---
# Servo gripper

## Steps
- [ ] 1. Pick a servo @who(human) @needs(datasheet) @ctx(notes/servo.md, inventory:SG90)
  > done-when: stall current written in notes/servo.md
- [x] 2. Write PWM driver @who(ai) @after(1) @tools(edit_file) @check(build) @parent(1)
  > result: src/servo.cpp added
  > note: anything else
- [ ] 3. Flash it @who(human) @after(2) @risk(hardware) @state(blocked)
  > blocked: no 5V supply

## Log
- 2026-11-19 14:02 ai: step 2 done — build passed

## Decisions / Open questions
- [ ] Q1 human->ai: can it run from USB? @step(3)
- [x] Q2 ai->human: which servo?
  > answer: SG90
```

- Checkbox marks: `[ ]` todo, `[x]` done, `[/]` doing, `[!]` blocked, `[-]`/`[~]` skipped; `@state(doing|blocked|skipped)` also works (and is what the writer emits).
- No `@who` means human. A step without a number gets the next free one. Numbers are stable and never reused.
- `#tags`, `@2026-11-30`, `due:`, `📅`, `!high`, `@due(…)`, `@priority(…)` (mn-markdown / mn-planner chips) stay in the title and are readable via `Step::due/priority/tags`.
- Unknown chips, lines, sections and front-matter keys are kept where they were; an unchanged
  file exports byte for byte (LF or CRLF), and a change rewrites only the changed item.
- `ctx` refs: `path`, `path#L10-60`, `note:x` / `[[x]]`, `inventory:id`, `https://…`, `step:2`, `stash:id`.

## Database

`schema_version` + migrations (v1 core tables, v2 whiteboard and settings). Tables: `plans`,
`steps` (owner, state, positions, Markdown source per row), `edges` (`depends_on`, `parent`,
`relates`; `blocks` is accepted and normalised), `log`, `questions`, `ctx_refs`, `board_items`,
`changes` (actor, time, op JSON, snapshot before, undone), `settings`. WAL mode.
Each `Store::apply` is one immediate transaction plus a `changes` row.
