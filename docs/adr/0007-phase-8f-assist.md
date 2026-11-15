# ADR 0007: Phase 8f: ghost text, co-creation standby, hard-logic gate, AI sandbox, metadata sidecars

- **Status:** Accepted (2026-11-11). Extends [ADR 0006](0006-phase-8-ai-scope.md).
- **Scope:** `roadmap-detailed.md` Phase 8, §3.13.4, §3.13.6–§3.13.8; the Phase 6 "AI commit-message hook".

## Decisions

1. **The AI sandbox is an overlay directory, not a VCS worktree.** Proposed file contents are staged under `<app data>/ai-sandboxes/<project key>/`, each with the BLAKE3 hash of the working file it was proposed against. The merge inspector diffs a staged file against the current working file and applies accepted hunks through the normal `ai_apply_write` path.
   - *Why not `git worktree` / `jj workspace` / a second Fossil checkout:* a worktree starts from the last commit, so the model's change would be diffed against text the user no longer has on disk; it needs three engine-specific code paths plus a fourth for unversioned projects; and it leaves branches and workspace records behind when the app dies. The overlay behaves the same for every engine and stores nothing inside the project.
   - *Consequence:* the sandbox holds file contents only. It cannot build or run the AI's version in isolation. That would need real worktrees and is not built.
   - Startup cleanup removes only sandboxes that are empty or whose project directory is gone. Staged work is never deleted by age.
2. **The Co-Creation switch gates background AI only.** Standby (`Ctrl+K I`, status bar, Settings) stops ghost text: no timers are armed, in-flight requests are cancelled, and `ai_complete` refuses in the backend. Explicit actions (Send in chat, Suggest message, Summary) still work, because the user asked for each one. `Super+Shift+A` is not bound (compositor key, ADR 0003). The `thread::park` wording in the spec does not apply: there is no AI thread to park, since nothing runs between requests.
3. **Ghost text goes through a chat model with a fill-in-the-middle prompt**, not a dedicated FIM endpoint, so it works with every configured provider. It is off until the user picks a model. One short single-line request after a 300 ms pause; a multi-line request after 750 ms only when a second model is configured. Latency is whatever the provider gives; the sub-50 ms target in the spec is not claimed.
4. **`Ctrl+M` is not bound** for the chat model (CodeMirror uses it for tab-focus mode); the picker is in the chat header. `Ctrl+Shift+M` cycles the ghost-text model as specified.
5. **The hard-logic gate is a whole-message pattern match** in `crates/mn-calc` (radix, length and temperature units, Ohm's law, divider, LED resistor, E-series, resistor colour code). It runs only when no context is attached. "Format this file" is not matched: formatters are external tools reached through the Cleanup Workbench.
6. **Metadata sidecars** live in `.maker/ai/meta/<path>.json`. `"ai": {"ai_metadata": false}` stops writes and hides existing sidecars. Only file summaries use them so far.

## Not built

Self-healing model escalation, automatic tier routing, building or running sandboxed changes, MCP tools that read from the sandbox, and summaries in search results.
