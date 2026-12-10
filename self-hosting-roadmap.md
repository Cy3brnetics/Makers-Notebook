# Maker's Notebook — Self-Hosting Roadmap

> **Goal:** open Maker's Notebook's own source in Maker's Notebook, ask Claude Code for a feature, review it, verify it, and have the app rebuild and restart into the new version, without leaving the app.

Companion to [`roadmap.md`](roadmap.md), [`roadmap-detailed.md`](roadmap-detailed.md) and [`ui-ux-roadmap.md`](ui-ux-roadmap.md).

---

## 1. Where it stands (trial of 2026-11-17)

The trial ran the real desktop build (`target/debug/makers-notebook`, driven over tauri-driver) with this repository opened as the project.

**The loop closes today, by hand, through the terminal.** Claude Code was started from the dock terminal and asked to add a status-bar chip that shows and cycles the interface design. It edited one file correctly in 24 s (6 turns, $0.19). The app was then rebuilt from the same terminal (26 s), restarted, and the chip worked. Nothing in that loop is integrated: the app contributed a terminal and a file tree.

| Step | Result | Notes |
|---|---|---|
| Open own source as a project | Works | 36 top-level entries; `target`, `node_modules`, `.git` hidden. Writes `.maker/workspace.json` into the repo. |
| Search (`Ctrl+K P`) | Works | Found `cycleDesign` in both files that use it. |
| Version control column | Works | Listed all 161 changed files and the commit history. |
| Read and edit Rust, Svelte, TS, CSS, Python | Plain text only | Editor ships grammars for Markdown and C/C++ only. LSP is clangd only. |
| Terminal runs `claude` | Works | TUI renders correctly in the dock terminal. |
| Claude Code adds a feature | Works, headless | `claude -p … --permission-mode acceptEdits`. Change was correct and passed `svelte-check`. |
| Built-in AI chat | Not usable for this | No provider configured; providers are API-key only (OpenAI-compatible, Anthropic). No route to a Claude subscription or to Claude Code. |
| MCP bridge to the running app | Works | `mn-mcp-server --endpoint …` answered an external client with 12 tools. None of them run checks, tests or inspect the UI. |
| Review the agent's change in the app | Partly | The VCS column shows the diff, but mixed in with all other uncommitted work. No per-run review. |
| Verify from the app | By hand | Checks ran only because the prompt told Claude Code to run them. `custom_script` builds exist but were not tried here. |
| Rebuild from inside | Works, by hand | `npx tauri build --debug --no-bundle` in the terminal. |
| Restart into the new build | Missing | The running app keeps the old UI. It had to be closed and started from outside. Open columns were restored after restart. |

### Problems found along the way
- **The terminal bypasses the privacy firewall.** MCP file tools hide secrets; an agent in the terminal reads everything in the folder.
- **The terminal inherits the launching process's environment.** Started from another Claude Code session, the app passed 12 `CLAUDE*` variables to its shell, which confuses a nested agent.
- **First interactive `claude` run lands in onboarding** (theme picker) when the CLI has only ever been used headless. Headless `-p` runs are unaffected.
- **Top bar does not adapt to a narrow window.** At about 950 px the toolchain chip wraps and the search box and design button are pushed off-screen.
- **`.maker/workspace.json` is untracked.** Only `.maker/cache/` is in `.gitignore`. Decide whether the layout is committed or ignored.

---

## 1a. Status after implementation (2026-11-17)

All six phases are implemented. What was exercised in the real desktop build, on this repository:

| Phase | State | Exercised in the real app |
|---|---|---|
| S1 Readable source | Done | Rust, Svelte, TS and TOML files highlight. Top bar fits a 954 px window. Language servers: only clangd is installed here; the other three passed round trips in tests against temporary installs, not in the app. |
| S2 Claude Code agent | Done | Run, live transcript, follow-up in the same session, approval prompt (deny reached the run). |
| S3 Review per run | Done | A run edited one file and created another; "Reject all" restored the first byte-for-byte and removed the second. Per-hunk reject and the conflict refusal are covered by unit tests only. |
| S4 Checks | Done | Suggested checks saved, `npm run check` and `npm test` passed from the column; `read_diagnostics` and `ui_snapshot` answered over the MCP bridge. |
| S5 Self-upgrade | Done | A failing build stopped with the binary unchanged. A real upgrade built, passed the self-test in 2.5 s, switched to the new instance and the old one exited. |
| S6 Guardrails | Done | A run was refused `.maker/cache/claude-runs.json` and could read `package.json`; the run was written to the audit log. |

### Not yet exercised in the real app
- Roll back to the previous build, the watchdog path (new instance never reports healthy) and a self-test failure with a really broken binary. All three are covered with stand-in binaries in `mn-upgrade` tests.
- The live-reload session (`npx tauri dev`).
- Budget caps stopping or refusing a run, the "verified" status flow in the column, and "Fix these".
- The new column UIs in the five designs other than Classic.

### Open decisions
- **Shipping the bridge.** Agent runs need `mn-mcp-server` next to the app. The Arch PKGBUILD now installs it; Tauri's own bundles do not. Doing that needs `bundle.externalBin` plus a pre-build step.
- **What of `.maker/` is committed.** The app now writes `config.json` (checks), `workspace.json` and `ai/*.jsonl` (audit logs, which contain prompts) in the project. Only `.maker/cache/` is ignored.
- **Disk use.** Each saved build for rollback is about 1 GB (the debug binary is 893 MB), and the run-baseline store keeps one copy of every small project file. Both live in `.maker/cache/`.
- **`acceptEdits` is wider than file edits.** Claude Code runs simple file commands such as `touch` without asking in this mode.

### Known gaps
- One agent run at a time; earlier runs show prompt and result, not the full transcript.
- A rejected hunk cannot be re-applied.
- Self-upgrade is offered on Linux only.
- TypeScript and Svelte intelligence for this repo needs the two servers installed (as devDependencies or globally).

## 1b. The same loop with Antigravity and a local model (2026-11-18)

The loop was repeated without Claude Code. Each agent was given a feature and worked from inside the running app. The app then verified the result and upgraded itself.

| | Antigravity (Gemini 4 Argon, high), started from the app's terminal | Local model (Qwen3.5-9B Q4_K_M in the app's own engine, through the built-in AI chat) |
|---|---|---|
| Feature | ADR 0024, the built-in model engine. Run 1 wrote the `mn-engine` crate (12 files, about 5,000 lines, 18 tests). Run 2 wired it into the app (4 new files, 13 changed). | A status-bar chip for the running engine model (`StatusBar.svelte`) |
| Time and tokens | 24.5 min and 378k tokens; 28 min and 806k tokens (free tier) | 8 min for the first try, 6 min for the fix. About 7 tok/s generation and 150 tok/s prompt on a GTX 1660, with layers split between GPU and CPU |
| Self-checks | 10 and 13 runs of build, test and lint. All passed at the end. | None. The app's Checks column found 2 type errors after the change was applied. |
| Human fixes | Run 1: 4 (key file created world-readable, a dead server still reported as running, stop during start, vision projector always downloaded). Run 2: 1 (import copied the projector by default). | Rejected one reformatting hunk twice. Rewrote the `$effect` cleanup, which leaked the event listener after both tries. |
| Self-upgrade | 3 times from the Checks column. Each time the build passed its self-test (3.2 to 7.9 s), switched over, and the old instance exited. | Included in the third upgrade. The chip works in the new build. |

### What the local-model run exposed
These are app bugs, now fixed:
- **A reply without text vanished.** Qwen3.5 used its whole 2,000-token reply limit on hidden reasoning. The chat stored nothing, and the message disappeared when the thread reloaded. Such runs now end with an error that explains why.
- **Thinking models were too slow by default.** The engine now starts with `--reasoning off` unless "Let thinking models reason first" is on. This matches Unsloth's instruct sampling values, which the catalog uses.
- **The context was split four ways.** llama.cpp's automatic slot count gave each request 8k of the 16k context. The engine now runs `--parallel 1`, and models outside the catalog take their context length from the GGUF, capped at 16k.

### Antigravity notes
- **Permission mode:** `--mode auto` worked for the first run. Later runs got "not available for this account" and fell back to the default mode. File writes and commands still ran without prompts in headless mode.
- **Scope:** it stayed inside the files its brief named. It read the house style first and ran the checks it was asked to run.
- **Quality of misses:** its mistakes were edge cases, not compile errors.

---

## 2. Phases

Each phase is usable on its own. Order is by how much friction it removes from the loop.

### S1 — Readable source (small)
The app is uncomfortable for its own code before any AI is involved.
- Add CodeMirror grammars: Rust, TypeScript/JavaScript, Svelte, CSS, JSON, TOML, Python, shell. Load them lazily by extension.
- Extend `mn-lsp` beyond clangd: rust-analyzer, typescript-language-server, svelte-language-server. Reuse the existing diagnostics and hover plumbing.
- Collapse top-bar items into an overflow menu below about 1100 px.

**Done when:** `src-tauri/src/ai.rs` and `src/App.svelte` open highlighted, with go-to-definition and inline errors.

### S2 — Claude Code as a first-class agent (medium)
Replace "type `claude` in the terminal" with an agent the app understands.
- New agent backend beside the API providers: spawn `claude -p --output-format stream-json --input-format stream-json` in the project root (or use the Agent SDK) and stream its messages into the chat column. It uses the user's existing Claude Code login, so no API key is needed.
- Route permission requests to the existing `ApprovalPrompt` through a permission-prompt MCP tool on the app's gateway, instead of `acceptEdits`.
- Register the app's MCP bridge for the session automatically (`mcp_connection_info` already returns the command and arguments).
- Start the agent with a scrubbed environment; do the same for dock terminals.
- Session list with resume, cost and turn count per run.

**Done when:** a feature can be requested, watched and approved from the chat column with no terminal.

### S3 — Review per run (medium)
- Take a snapshot (Snapshots already exist) or create a git worktree before each run, so the run's changes are separable from other uncommitted work.
- Show the run's diff in `DiffReview` with accept and reject per hunk; rejected hunks are reverted.
- Warn before starting a run on a dirty tree, and offer the worktree instead.

**Done when:** one run's changes can be reviewed and partly rejected without touching anything else in the tree.

### S4 — Verification the agent and the user share (medium)
- Named project checks in `.maker/config.json` (for this repo: `npm run check`, `npm test`, `cargo test -p …`, `cargo clippy`). Run them from the Build column, with output parsed into diagnostics that jump to the file.
- MCP tools: `run_check`, `read_diagnostics`, `run_tests`. State-changing ones go through approval like the existing tools.
- Dev-build-only MCP tools for the app's own UI: screenshot, DOM summary, send key, open column. This is what lets an agent see whether a UI change worked. This trial needed an outside WebDriver harness for that.
- A run is marked verified only when its checks pass; the review screen shows the results.

**Done when:** the agent can change a component, run the checks and look at the result in the running app, and the review screen shows that evidence.

### S5 — Self-upgrade (large)
- **Live frontend:** a "development mode" that runs the app against the Vite dev server, so frontend edits appear through hot reload with no rebuild. Not exercised in this trial.
- **Rebuild and restart command:** build to a staging path, start the staged binary with a self-test flag (boot, open the project, run a smoke subset of `tests/e2e`), then swap and relaunch with the workspace restored.
- **Rollback:** keep the previous binary. If the new one does not report healthy within a timeout, relaunch the old one and show the build log.
- Only for a source checkout. Packaged installs never replace themselves this way.

**Done when:** "apply and restart" takes the app from an approved change to running it, and a deliberately broken build rolls back on its own.

### S6 — Guardrails (ongoing, starts with S2)
- Apply the privacy firewall to agent runs: deny rules for hidden paths, generated from the same policy the MCP tools use.
- Record every agent run in the MCP audit log: prompt, files touched, checks, cost.
- Per-run and per-day budget caps using the existing budget code.
- Self-upgrade always needs an explicit approval; an agent cannot trigger a restart on its own.

---

## 3. Suggested order

S1 and S2 first: together they make the app a reasonable place to work on itself. S3 and S4 make agent output trustworthy. S5 is the actual self-upgrade and should not start before S4, because an unverified build that replaces the running app is the main risk in this whole plan.
