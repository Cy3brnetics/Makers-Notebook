# ADR 0004: Start Phase 2 before v0.1 is verified on hardware

- **Status:** Accepted (2026-11-06), by explicit user instruction ("finish the roadmaps").
- **Overrides:** `prompt.md` §0 ("Do not build any later-phase feature").

## Decision

Phase 2 work (Markdown Kanban, mindmap outline engine, task aggregation, calendar planner, `.ics`) starts while v0.1 is still unverified on a physical board and on screen. The dependency rule in `roadmap-detailed.md` §5.0 still holds: Phase 2 uses only Phase 1 subsystems (config, event bus, file engine). Nothing in it depends on a later phase.

## Risks and how they are contained

- **v0.1 stays untagged.** No `v0.1.0-alpha.1` until the UI and an upload have been checked by a person.
- **Calendar triggers do not execute anything.** `mn-planner` only reports what is due. Compile, flash, VCS and SCPI triggers wait for their phases (§3.7.4).
- **Board edits never overwrite editor edits.** The board refuses to write while the same file has unsaved editor changes, and the editor reloads when the board rewrites the file.

## Alternatives

- **Stop at v0.1 and wait.** Rejected by the instruction above.
