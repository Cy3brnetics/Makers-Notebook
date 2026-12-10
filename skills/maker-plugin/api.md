# Maker's Notebook plugin API

## Files

```
<id>/
  plugin.json      required
  main.js          logic functions, run in QuickJS (optional)
  ui/index.html    UI for a column, run in a sandboxed iframe (optional; ui/ may hold more .js/.css/.svg files)
  README.md        what it does and why it needs each capability
```

## plugin.json

```json
{
  "id": "my-plugin",
  "name": "My plugin",
  "version": "0.1.0",
  "description": "One sentence.",
  "capabilities": ["cap:ui.column", "cap:fs.project_only:read"],
  "contributes": {
    "columns":   [{ "id": "main", "title": "My plugin", "ui": "ui/index.html" }],
    "commands":  [{ "id": "open", "title": "My plugin", "short": "Mine", "icon": "M4 4h16v16H4z", "run": "column:main" }],
    "statusbar": [{ "id": "s", "fn": "statusText", "every_s": 10 }],
    "tools":     [{ "name": "do_thing", "description": "…", "fn": "doThing",
                    "input_schema": { "type": "object", "properties": {}, "required": [] } }],
    "files":     [{ "ext": ["csv"], "column": "main", "match": "\\.csv$" }]
  }
}
```

- **`version`:** semver.
- **`short`:** the label under the rail icon, at most 6 characters.
- **`icon`:** one SVG path for a 24×24 viewBox, drawn as a stroke.
- **`run`:** `column:<column id>` or `fn:<function name>`.
- **`every_s`:** at least 2.
- **Tools:** each tool appears to agents as `plugin_<id>_<name>`.
- **Contributions and capabilities:** each kind needs its capability. Columns need `cap:ui.column`, commands `cap:ui.commands`, status-bar items `cap:ui.statusbar`, and tools `cap:agent.tools`.

## Capabilities

| Capability | Grants |
|---|---|
| `cap:fs.project_only:read` | `mn.fs.read`, `mn.fs.list`: project files through the privacy firewall. Hidden and secret paths, `.git` and `.maker` are not visible. |
| `cap:fs.project_only:write` | `mn.fs.write`. `.maker/`, VCS folders and hidden paths are refused. Writes are logged. |
| `cap:net.domains:<host>` | `mn.http.fetch` to `https://<host>/…`. One capability per host. |
| `cap:ai` | `mn.ai.complete`, through the AI pool, the project's privacy rules and its budget. |
| `cap:inventory.read` | `mn.inventory.search`, `mn.inventory.part` |
| `cap:inventory.write` | Reserved. Inventory writes are not exposed yet. |
| `cap:serial.read` | `mn.serial.tail` |
| `cap:ui.column`, `cap:ui.statusbar`, `cap:ui.commands` | The matching contributions |
| `cap:agent.tools` | The `tools` contribution |

Serial writes, instruments, power and motion control are not available to plugins.

## Logic tier: main.js (QuickJS)

- **Language:** plain ES2023. No modules, no `require`, no timers.
- **Functions:** declare top-level functions. The host calls them by name with one JSON argument, and the return value must be JSON-serialisable or a string.
- **Limits:** 2 s per call (30 s for tools) and 32 MB memory.

```js
function statusText() {
  const files = mn.fs.list("notes");
  return `${files.length} notes`;
}

function doThing(args) {          // tool input arrives as one object
  return { ok: true, echo: args };
}

function onEvent(topic, payload) { // optional: on_file_save, on_build_done, on_serial_line
  if (topic === "on_file_save") mn.log("saved", payload.path);
}
```

### The `mn` object (logic tier; synchronous)

| Call | Returns | Needs |
|---|---|---|
| `mn.fs.read(path)` | text (UTF-8; at most 4 MB) | fs read |
| `mn.fs.list(dir)` | `[{name, path, dir, size}]` | fs read |
| `mn.fs.write(path, text)` | `true` | fs write |
| `mn.http.fetch(url, {method, headers, body})` | `{status, headers, text}` | `cap:net.domains:<host>` |
| `mn.ai.complete({prompt, system, max_tokens})` | text | `cap:ai` |
| `mn.inventory.search(query)` | `[part, …]` (see below) | inventory read |
| `mn.inventory.part(sku)` | one part, or `null` if the SKU is unknown | inventory read |
| `mn.serial.tail(n)` | last `n` received lines | serial read |
| `mn.ui.toast(text, kind)` | — (`kind`: `info`, `ok`, `error`) | — |
| `mn.ui.openFile(path)`, `mn.ui.openColumn(columnId)` | — | — |
| `mn.storage.get(key)`, `mn.storage.set(key, value)` | the stored JSON value | — |
| `mn.project.root()` | project folder name | — |
| `mn.project.config()` | `.maker/config.json` without secrets | — |
| `mn.log(...args)` | — (goes to the plugin log) | — |

A call without its capability throws `Error("capability cap:… not granted")`.

A **part** is a flat object with these fields:
- **identity:** `sku`, `name`, `mpn`, `manufacturer`, `category`, `package`, `description`, `datasheet_url`, `lifecycle`;
- **price:** `unit_cost` (number or `null`);
- **stock:** `min_stock`, `on_hand`, `reserved`, `available`, `locations` (array of strings), and `low` (boolean).

## UI tier: ui/index.html (sandboxed iframe)

- **The sandbox:** the page runs with an opaque origin. It has no access to the app, no network and no storage APIs, so everything goes through `mn`.
- **The shim:** load it first.

```html
<!doctype html>
<html>
<head>
  <meta charset="utf-8" />
  <script src="/_mn/ui.js"></script>
  <style>
    body { margin: 0; padding: 10px; font: 13px var(--ui-font); color: var(--fg); background: var(--bg); }
    table { border-collapse: collapse; width: 100%; }
    td, th { border-bottom: 1px solid var(--border); padding: 3px 6px; text-align: left; }
    th { color: var(--fg-dim); font-weight: 600; }
    .err { color: var(--err, var(--accent)); }
  </style>
</head>
<body>
  <div id="out">Loading…</div>
  <script>
    mn.ready(async () => {
      try {
        const rows = await mn.call("rows", {});          // a main.js function
        document.getElementById("out").innerHTML = render(rows);
      } catch (e) {
        document.getElementById("out").innerHTML = `<p class="err">${e.message}</p>`;
      }
    });
  </script>
</body>
</html>
```

- **API differences in the UI:**
  - the same `mn.*` functions as the logic tier, but each returns a Promise;
  - `mn.call(fn, args)` calls a `main.js` function;
  - `mn.ready(cb)` runs once the host has connected and the theme variables are applied;
  - `mn.onTheme(cb)` fires after each design switch.
  - `mn.file()` is the project file the column was opened for, or `null`; `mn.onFile(cb)` is called with that path now and whenever the user opens another matching file. Files match through `contributes.files`: `ext` (extensions without the dot) and/or `match` (a regular expression on the project-relative path; both must match when both are given). Opening a matching file shows it in the plugin's column, with an "Open as text" button for the editor. Reading the file still needs `cap:fs.project_only:read`.
- **Theme variables:**
  - colours: `--bg`, `--panel`, `--panel-2`, `--fg`, `--fg-dim`, `--fg-faint`, `--accent`, `--accent-2`, `--border`, `--border-strong`, `--hover`;
  - shape and type: `--radius`, `--ui-font`, `--mono`, `--head-font`.

## Testing tools (MCP)

- **`plugin_scaffold`** writes a working skeleton.
- **`plugin_validate`** checks the manifest and files.
- **`plugin_reload`** reloads the plugin. **`plugin_call`** calls a function with test input. **`plugin_logs`** returns errors and `mn.log` output. **`plugin_list`** shows each plugin's state.
- **`read_skill`** loads a skill's full text.

Only the user can approve a plugin, in the Plugins column.
