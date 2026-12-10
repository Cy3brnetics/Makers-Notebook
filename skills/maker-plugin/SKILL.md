---
name: maker-plugin
description: Extend the Maker's Notebook app itself with a plugin (a folder with plugin.json, main.js and an optional ui/index.html) that loads into the running app without a rebuild. Use only when the user asks for a new feature of the app — a column, dashboard, command, status-bar item, file viewer, agent tool, integration or automation — instead of editing the app's own source code. Not for the user's project files: to write or change code, CAD (.scad), notes or schematics in the project, edit those files directly.
---

# Writing a Maker's Notebook plugin

Maker's Notebook loads plugins at runtime. A plugin is a folder. The user reviews it once and approves it, and from then on it is part of the app. Nothing is rebuilt and nothing restarts.

## Plugin or source change?

**Write a plugin** when the request is a new capability on top of the app:
- a column or dashboard, a viewer for a file type, a command on the tool rail, a status-bar readout;
- an integration with a web API, an inventory helper, a serial-log parser;
- a tool that other agents can call.

**Change the app's source** only in two cases:
- the user explicitly asks for a core change, such as how the editor, the builds or the layout work;
- the plugin API cannot do it.

If the plugin API is missing something, stop and tell the user. Say what is missing and which small API addition would make it a plugin. Do not quietly fall back to editing the core.

## Where plugins live

| Kind | Folder | Use for |
|---|---|---|
| Project plugin | `<project>/.maker/plugins/<id>/` | Features for this project, such as a board's pin map or this repo's release checklist. Travels with the project. |
| User plugin | the app's data folder `plugins/<id>/` | Tools the user wants in every project. |

The id is 3–40 characters of `a-z`, `0-9` and `-`. If unsure, use a project plugin.

## The loop

1. **Scaffold:** call the `plugin_scaffold` tool with `{id, name, kind, where}`. `kind` is `column`, `command`, `statusbar` or `tool`. Without the tool, write the files by hand, using the layout in `api.md`.
2. **Write** `plugin.json`, then `main.js` and/or `ui/index.html`. Keep them small and readable: the user will read every file before approving.
3. **Validate:** call `plugin_validate`, and fix every error it reports.
4. **Ask the user to review it.** Say exactly this, filled in:

   > The plugin `<id>` is ready. Open Plugins (Ctrl+K ') to review its files and approve it. It asks for: <each capability, in plain words>. Turn on dev mode there if you want me to iterate on it.

   You cannot approve it yourself, and you must not try to work around that.
5. **Test** once it is approved or in dev mode:
   - call `plugin_reload`, then `plugin_call` to run logic functions with test inputs;
   - read `plugin_logs` for exceptions;
   - for a column, open it (`ui_open`) and look at it (`ui_snapshot`) when those tools exist.
6. **Iterate.** In dev mode, saved changes reload by themselves with the same capabilities. Adding a capability sends the plugin back to review, so tell the user why it needs it.

## Rules

- **Least privilege.** Request only the capabilities the feature uses. For network access, name each host (`cap:net.domains:api.example.com`).
- **Hardware is off limits.** No serial writes, instruments, power supplies or motion control. Those capabilities do not exist for plugins.
- **No secrets in plugin files.** If the feature needs an API key, store it with `mn.storage` after the user enters it in the plugin's UI. Never hard-code it.
- **The sandbox is plain JavaScript.** There is no Node, no `require`, no npm packages and no build step. Logic runs in QuickJS: synchronous, no timers, 2 s per call (30 s for tools). The UI runs in a sandboxed iframe with no network; everything goes through `mn`.
- **Follow the active design.** Use the theme variables (`var(--bg)`, `var(--panel)`, `var(--fg)`, `var(--fg-dim)`, `var(--accent)`, `var(--border)`, `var(--radius)`, `var(--ui-font)`, `var(--mono)`). They are injected into your UI and updated when the user switches design. No hard-coded colours.
- **Fail visibly.** Catch errors in UI code and show them in the column. Log details with `mn.log`.
- **Write a README.md** of a few lines: what the plugin does and why it needs each capability.

## Reference

- `api.md` (next to this file): the manifest fields, every `mn.*` function with its capability, events, and the UI messaging shim.
- `examples/pin-map/`: a complete column plugin that reads a header file and renders a table, with a tool other agents can call.
