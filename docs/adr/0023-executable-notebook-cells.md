# ADR 0023: Executable Markdown cells, capabilities and the interpreter sandbox

- **Status:** Accepted (2026-11-17).
- **Scope:** the first Phase 12 slice:
  - executable cells with persistent kernels and execution badges;
  - the interpreters (Python, JS, Lua, shell) behind the capability sandbox (§3.18.3a);
  - the HTTP request runner (without payload piping yet).
- **Later slices:** widgets, the reactive DAG, flows and the plugin runtime.

## Decisions

1. **A cell is a fenced block with `{run}` in its info string:** `python {run}`, `bash {run}`, `js {run}`, `lua {run}`, `http {run}`.
   - **Options:** `id=` names a cell, and `timeout=` sets seconds (default 30, at most 600).
   - **Outputs are written into the note** as an ` ```output {of=<id> ok=… ms=…} ` fence right after the cell, replaced on every run. Results then live in the file, show in diffs and sync like any text.
   - **Fences:** an output containing fences gets a longer fence, so it can't end early. "Clear outputs" removes them all.
2. **Capabilities are declared in the note's front matter** (`caps: [fs.read, net]`).
   - **The known set:** `fs.read`, `fs.write`, `net`, `shell`, `ai`, `inventory.read`, `inventory.write`, plus the hardware ones.
   - **Approval:** the user approves the exact set once per device. Approvals are stored in `.maker/notebook-approvals.json`, which is never synced. Any change to the set asks again, and a note that declares nothing needs no approval (its cells get nothing).
   - **Cells that require one:** `bash` cells need `shell`, and `http` cells need `net`.
   - **Hardware capabilities are refused:** `serial.write`, `power.set` and `printer.rerun` can't be granted. This follows the project rule that no automation changes a power-supply output, heater, motor or relay unattended. When hardware actions arrive (with the flows slice) they will go through the existing per-action approval prompt, not a standing grant.
3. **Python and shell run as persistent kernels inside bubblewrap.**
   - **The sandbox:** every namespace is unshared, so there is no network unless `net`. `/usr` is read-only, `/tmp` is private, the home folder is empty and the environment is cleared.
   - **The project** is at `/work`, but only with `fs.read` (read-only) or `fs.write` (read-write).
   - **Protected folders:** even with `fs.write`, `.maker/` and the VCS metadata (`.git`, `.hg`, `.jj`, `.svn`, `.sl`) stay read-only. Otherwise a cell could approve its own capabilities, or plant a Git hook the host runs later.
   - **What `fs.write` still allows:** changing build scripts that run later. The prompt says so.
   - **Python** runs `python3 -I -u`, or the project's `.venv` when the project is mounted. Variables persist; a final expression's value is shown; `input()` sees end of input.
   - **Bash:** one process with each cell `eval`ed (sent base64, stdin `/dev/null`), so variables and `cd` persist.
   - **The protocol:** a random per-session token ends each reply, so cell output can't fake it.
   - **A timeout kills the kernel.**
   - **Without `bwrap` these cells refuse to run.** There is no unsandboxed fallback.
4. **JavaScript (QuickJS through rquickjs) and Lua 5.4 (through mlua) run embedded, in-process, with no host access at all.**
   - **What's missing on purpose:** no files, network, `require`, `io`, `os` or `package`; `dofile`, `loadfile` and `require` are removed.
   - **Limits:** each has a 64 MiB memory cap and an interrupt hook that stops it at its time limit. One engine per note per language runs on its own thread, so state persists.
   - Both engines are MIT-licensed (the `deny.toml` policy holds).
5. **HTTP cells:** `METHOD URL`, headers, a blank line, then the body. Only `http:`/`https:` URLs; at most 5 redirects; nothing is kept between requests.
   - **Output:** the status, a few useful headers and the body (JSON pretty-printed, 1 MiB cap).
6. **Lifecycle:**
   - Kernels are per (project, note, language), and a long cell in one note doesn't block others.
   - A kernel started under other capabilities is replaced.
   - Opening another project stops all kernels.
   - **The panic switch** (`Ctrl+Alt+Shift+K`) SIGKILLs every kernel process and interrupts running JS/Lua mid-cell.
7. **UI:**
   - In the rendered note, each cell has a header with a ▶ Run button ("Running…" while busy), and each output a ✓/✗ badge with its time.
   - `Shift+Enter` in the source runs the cell under the cursor.
   - The note's menus offer Run all (stops at the first failure), Clear outputs, Restart kernels and Forget approval.
   - Front matter now renders as a small metadata block instead of a rule plus a heading.

## Not built (this slice)

- **Browser kernel state:** PWA Python (Pyodide) and JavaScript cells run in fresh workers inside opaque-origin frames. The installed PWA caches the Python runtime for offline use. Persisted output fences and declared dependencies carry values between runs. Browser cells refuse all declared host capabilities.
- **Persistent kernels for JS/TS beyond QuickJS:** no TypeScript or Node APIs.
- **Rich tables** remain open. Desktop cells with `{run format=image}` can print a single base64 PNG, JPEG or WebP data URL (up to 1 MiB). With `{run format=plot}`, print a JSON array of 2–4096 finite numbers (up to 128 KiB) for a line plot in sample order. For example, a JavaScript cell can return `JSON.stringify([1, 4, 2])`. The output fence keeps the original text for downstream cells. Errors and unsupported payloads display as text.
- **Inputs and widgets:** the next slice.
- **Payload piping between cells:** a reactive-DAG item.
- **Sandboxes on macOS/Windows:** cells there would need their own sandbox design and stay off until then.
- **A per-cell (rather than per-note) capability scope.**

## Verification

- `mn-notebook`: 20 tests.
  - **Cells:** parsing, output insert/replace/clear and fence lengthening; capability approval, changes and refusals.
  - **The real bwrap sandbox:** Python state, errors and protocol spoofing; no network, home or project without caps; `fs.read` is read-only; `fs.write` can't touch `.maker`/`.git`; bash state, exit codes and timeouts.
  - **Embedded engines:** QuickJS and Lua values, errors, no host objects, time and memory limits.
  - **HTTP** against a local server.
  - **The panic abort** stops a running engine and kernel in under 5 s.
- **Desktop e2e** (`MN_E2E_ONLY=notebook`), 3 checks:
  - The first run shows the capability prompt. Then a sandboxed Python cell reads a project CSV, and its output is written into the note on disk.
  - State persists between Python cells with no network; JS and Lua outputs work; the approval is stored per device.
  - A bash cell without `shell` is refused, and Clear outputs removes them from the file.
- `mdview` e2e still passes with the front matter change.
