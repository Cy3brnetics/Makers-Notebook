# ADR 0026: Plugins, and a plugin skill for every agent

- **Status:** Accepted (2026-11-18).
- **Goal:** agents extend Maker's Notebook through plugins instead of editing the app's source. This covers Claude Code, Antigravity and Gemini, and local models in the built-in chat. A plugin loads into the running app with no rebuild or self-upgrade. The app's source is opened only when the user asks for a core change, or when the plugin API cannot do what is needed. In that case the agent says so and proposes the missing API.
- **Scope:** the first slice of roadmap §3.21. It covers the manifest with `cap:*` capabilities, the QuickJS logic tier, sandboxed UI, quarantine with review, hot reload and the agent skill. The desktop Wasmtime tier is described below. Signed `.maker-plugin` packages and the automated AI audit come later. The review screen already offers "Ask AI to review", which sends the plugin to the chat.

## Decisions

### 1. A plugin is a folder
- **Locations:**
  - **Project plugins:** `<project>/.maker/plugins/<id>/`. They travel with the project, for example a dashboard for one board.
  - **User plugins:** `<app data>/plugins/<id>/`. They are available in every project.
- **The id:** `[a-z0-9-]{3,40}`. A project plugin overrides a user plugin with the same id.
- **Layout:**
  ```
  plugin.json        manifest (required)
  main.js            logic, run in QuickJS (optional)
  ui/index.html      UI for a plugin column, run in a sandboxed iframe (optional; ui/ may hold more files)
  README.md          what it does (shown in the review screen)
  ```
- **The manifest (`plugin.json`):**
  ```json
  {
    "id": "pin-map",
    "name": "Pin map",
    "version": "0.1.0",
    "description": "Shows board.h as a pin table.",
    "capabilities": ["cap:fs.project_only:read", "cap:ui.column"],
    "contributes": {
      "columns":   [{ "id": "main", "title": "Pin map", "ui": "ui/index.html" }],
      "commands":  [{ "id": "open", "title": "Pin map", "short": "Pins", "icon": "<24x24 SVG path>", "run": "column:main" }],
      "statusbar": [{ "id": "count", "fn": "statusText", "every_s": 10 }],
      "tools":     [{ "name": "pin_lookup", "description": "Find which GPIO a signal uses", "fn": "pinLookup",
                      "input_schema": { "type": "object", "properties": { "signal": { "type": "string" } }, "required": ["signal"] } }],
      "files":     [{ "ext": ["h"], "column": "main", "match": "board\\.h$" }]
    }
  }
  ```
- **Validation** is a pure function returning every error with its JSON path. It checks:
  - the id and version (semver);
  - that every referenced file exists inside the folder;
  - that each `fn` name is a valid JS identifier;
  - that capabilities are known names;
  - that `run` points at a declared column (`column:<id>`) or a function (`fn:<name>`).

### 2. Capabilities
These are roadmap §3.21.2's names, limited to what this slice implements. Nothing is granted that is not declared.

| Capability | What it grants |
|---|---|
| `cap:fs.project_only:read` | Read and list files inside the project, through the privacy firewall. Hidden paths, `.git` and `.maker` stay hidden. |
| `cap:fs.project_only:write` | Write files inside the project. `.maker/`, VCS folders and hidden paths are refused. Every write is recorded in the plugin log. |
| `cap:net.domains:<host>` | `fetch` to that exact host over https. One entry per host; there are no wildcards in this slice. |
| `cap:ai` | Completion through the AI pool, with the project's privacy settings and budget. |
| `cap:inventory.read` | Inventory search and part lookup. |
| `cap:inventory.write` | Inventory writes. |
| `cap:serial.read` | The serial monitor's received lines. |
| `cap:ui.column` | Contribute columns. |
| `cap:ui.statusbar` | Contribute status-bar items. |
| `cap:ui.commands` | Contribute commands and rail entries. |
| `cap:agent.tools` | Expose functions as MCP tools to agents. |

- **Never grantable in this slice:** `cap:serial.write`, `cap:scpi` and power or motion control. This is the project's rule: no automation changes hardware outputs unattended.
- **Unknown capabilities** make the manifest invalid.

### 3. Quarantine, review and the dev loop
- **A new plugin is quarantined, and so is a changed one.** A quarantined plugin is listed but inert.
- **The Plugins column** (`Ctrl+K '`, rail group "Keep", short "Plugins") shows for each plugin:
  - the manifest, the requested capabilities in plain words, the README, and every file in a read-only viewer;
  - validation errors;
  - **Approve**, **Approve without** (untick capabilities), **Reject** (deletes the folder after confirming), and **Ask AI to review**, which opens the chat with the plugin's files attached and an audit prompt (roadmap §3.21.4 items 1–4).
- **Approval is pinned.** Approving records the BLAKE3 hash over all files (sorted paths and contents) and the granted capabilities. It is stored in `<app data>/plugins/approvals.json` for user plugins, and in `<app data>/plugins/project-approvals/<project key>.json` for project plugins. Approvals never live inside the project, so a cloned repo cannot approve its own plugins.
- **Dev mode is a per-plugin switch the user turns on.** While it is on, file changes reload automatically with the same granted capabilities and no new prompt. That is the loop agents use.
- **Asking for a new capability always quarantines again.** That holds even in dev mode.
- **Agents cannot approve.** No MCP tool, shortcut or chat action approves a plugin. Only a click in the Plugins column does.
- **Kill switch:** `Ctrl+Alt+Shift+K` disables every plugin until the next start (roadmap §3.21).

### 4. The logic tier runs in QuickJS
- **The runtime** follows the pattern in `mn-notebook/src/embed.rs`.
  - **One runtime per plugin,** on its own thread.
  - **Limits:** 32 MB memory, 1 MB stack, and an interrupt handler that stops any call longer than 2 s, or 30 s for tool calls.
  - **No std or os modules,** no `eval`-like host hooks, and no timers beyond what the host offers.
- **Entry point:** `main.js` is plain JavaScript (ES2023) that defines functions. The host calls exported functions by name, with JSON arguments, and expects JSON or text back.
- **The host API** is a global `mn`. Every call is checked against the granted capabilities, and a refusal throws `Error("capability cap:… not granted")`.
  - **Files:** `mn.fs.read(path)`, `mn.fs.list(dir)`, `mn.fs.write(path, text)`.
  - **Network:** `mn.http.fetch(url, {method, headers, body})` returns `{status, headers, text}`. It is synchronous from the plugin's view: the host performs it on its own thread.
  - **AI:** `mn.ai.complete({prompt, system?, max_tokens?})` returns text.
  - **Inventory:** `mn.inventory.search(query)`, `mn.inventory.part(sku)`.
  - **Serial:** `mn.serial.tail(n)`.
  - **UI:** `mn.ui.toast(text, kind)`, `mn.ui.openFile(path)`, `mn.ui.openColumn(id)`.
  - **Storage:** `mn.storage.get(key)` and `mn.storage.set(key, json)`, plugin-private, kept in `<app data>/plugins/data/<id>.json`.
  - **Logging:** `mn.log(...)` writes to the plugin log.
  - **Project:** `mn.project.root()` returns the folder name only, never the absolute path. `mn.project.config()` returns `.maker/config.json` without secrets.
- **Events:** `main.js` may define `onEvent(topic, payload)` to receive event-bus topics. This slice delivers `on_file_save`, `on_build_done` and `on_serial_line` (throttled to 20 per second).

### Desktop Wasmtime command modules

Set `"runtime": "wasmtime"` (alias `"wasm"`) and supply `main.wasm`. Omitting the runtime selects QuickJS. The host compiles a core module once per worker and instantiates a fresh store per invocation. Export `_start: () -> ()`. Read one UTF-8 JSON object with `func` and `args` from WASI Preview 1 stdin and write one JSON value to stdout. Events use `func = "onEvent"` and an argument array containing the topic and payload.

For host calls, export linear memory as `memory` and import `maker.dispatch(ptr, len, dst, capacity) -> i32` (all parameters are i32). Supply UTF-8 JSON `[method, args]` and reserve a separate response buffer. Success returns the byte length of the JSON response. Capability failures trap. Each ABI buffer and each stdio payload is limited to 1 MiB. Linear memory is limited to 32 MiB. Epoch checks interrupt guest execution on timeout or cancellation. Synchronous host operations already in progress finish on their own schedule.

### 5. The UI tier runs in a sandboxed iframe
- **The column:** a plugin column renders `ui/index.html` in an `<iframe sandbox="allow-scripts">`. There is no `allow-same-origin`, so its origin is opaque: no access to the app's DOM, storage, cookies or Tauri `invoke`.
- **Serving:** files are served by a custom protocol `mnplugin://<id>/<path>` that only serves the plugin's own folder. Every response carries:

  `Content-Security-Policy: default-src 'none'; script-src mnplugin: 'unsafe-inline'; style-src mnplugin: 'unsafe-inline'; img-src mnplugin: data:; connect-src 'none'`
- **Messaging:** the UI talks to the host only with `postMessage`. A small `mn-plugin-ui.js` shim, served at `mnplugin://<id>/_mn/ui.js`, gives the page the same `mn` API as the logic tier, asynchronous, plus:
  - `mn.call(fnName, args)`: call a logic-tier function;
  - `mn.theme()`: the active design's CSS variables, which are also injected into the iframe on load and on every design change, so plugin UIs follow the six designs.
- **Checking:** the host validates every message (shape, size up to 1 MB, capability) before acting.

### 6. Where plugins appear
- **Commands** become rail entries in the tool rail (Launcher), in a "Plugins" group at the end. They also appear in the right-click menu. A command runs a function, or opens its column.
- **Columns** are a new column kind, `plugin`, with `{plugin, column}`. They are restorable across restarts, like other columns.
- **Status-bar items** call their function every `every_s` seconds (at least 2) and show the returned text, up to 40 characters.
- **Tools** become MCP gateway tools named `plugin_<id>_<name>`. They are available to Claude Code runs, the MCP bridge and the built-in chat. They are read-only unless the plugin holds a write capability, in which case each call goes through the approval prompt like the other state-changing tools.
- **File handlers:** with a matching file, the editor offers "Open in <plugin column>".

### 7. Tools for agents developing plugins
These are MCP tools on the gateway, available to every agent. None of them can approve.

| Tool | What it does |
|---|---|
| `plugin_list` | Plugins, their state (quarantined, approved, dev mode, error) and their capabilities. |
| `plugin_scaffold` | `{id, name, kind: "column"\|"command"\|"statusbar"\|"tool", where: "project"\|"user"}`. Writes a working skeleton from the built-in template and returns the file list. Refuses an existing id. |
| `plugin_validate` | `{id}`: manifest and file checks, with paths and messages. |
| `plugin_reload` | `{id}`: reload now. Applies in dev mode or when approved and unchanged; otherwise it explains that the user must review. |
| `plugin_logs` | `{id, lines}`: the plugin log, including exceptions with stack traces from QuickJS and from the UI iframe. |
| `plugin_call` | `{id, fn, args}`: call a logic function for testing. Allowed only for approved or dev-mode plugins. |
| `read_skill` | `{name}`: the full text of an agent skill (section 8). |

The existing debug UI tools (`ui_snapshot`, `ui_open`) let an agent look at a plugin column.

### 8. One skill, three kinds of agent
- **The skill:** `maker-plugin` is a `SKILL.md` with name and description front matter, plus `api.md` (the host API reference) and `examples/`.
- **Where its source lives:** in the app's source at `skills/maker-plugin/`, embedded into the binary at build time.
- **How each agent gets it:**
  - **Claude Code:** the Claude Code column exposes the skill to every run. When a run starts and the project's `.claude/skills/maker-plugin/` is missing, the app writes it there. The column's settings have a switch, "Teach agents to write plugins" (on by default), and the written files are listed in the run's review, so the user can reject them.
  - **Antigravity and Gemini:** the Plugins column has a button, "Add the plugin skill to this project for terminal agents". It writes `.agents/skills/maker-plugin/` and `.gemini/skills/maker-plugin/`. Antigravity reads `.agents/skills`.
  - **Local and API models in the built-in chat:** the system prompt carries a "Skills" list, which is each available skill's name and description, from the app's embedded skills plus the project's `.agents/skills/*`. The chat can load a skill's body with `read_skill`. This is the same progressive disclosure the CLI agents use.
- **What the skill says:**
  - when to write a plugin and when to touch the app's source;
  - the manifest format;
  - least-privilege capabilities;
  - the host API;
  - the dev loop: scaffold, write, validate, ask the user to approve or turn on dev mode, reload, read the logs, look with `ui_snapshot`;
  - how to make plugin UIs follow the active design with the theme variables;
  - what plugins cannot do.

## Consequences
- **New features need no rebuild.** Features that fit the plugin API ship as folders in the project or the user's plugin folder. Self-upgrade stays for core changes.
- **Agents can make features but cannot activate them.** Every plugin, and every capability escalation, passes a human review pinned to a content hash.
- **Plugins are portable.** Project plugins are plain files, so they sync, version and review like any other project file. Approvals do not travel with them.
- **Later:** the WASM tier (roadmap §3.21.1), `.maker-plugin` packages with Ed25519 signatures (§3.21.6), the automated AI audit report card (§3.21.4), and domain wildcards.
