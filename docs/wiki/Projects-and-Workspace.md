# Projects and the workspace

## A project is a folder

Everything about a project is an ordinary file in its folder. Nothing important hides in a database, so Git, other editors and backups just work.

| Path | What it holds |
| :--- | :--- |
| `.maker/config.json` | Project settings: name, build toolchain and board, serial defaults, AI preferences, sync includes. Shared, so commit it. |
| `.maker/config.local.json` | This computer's settings: serial port, sync server. Don't commit it (the templates add it to `.gitignore`). |
| `.maker/workspace.json` | Which columns were open. |
| `.maker/trash/` | Files you deleted, restorable from the file menu. |
| `.maker/cache/` | The search index (rebuildable). |
| `.maker/vcs_routing.json` | Which version control engine owns which folder (if you mix them). |

Settings are edited in **Settings** (`Ctrl+K S`). Unknown sections are preserved, and old config files are migrated forward automatically.

## Columns and desktops

Every view (an editor, a board, a 3D preview, a lab tool) is a **column** on a horizontal strip, in the style of scrollable tiling window managers such as niri.

- **Move focus** with `Alt+←/→`, and **move a column** with `Alt+Shift+←/→` or by dragging its tab.
- **Maximize** with `Ctrl+K F` or a double-click on the tab. **Stack** two columns vertically with `Ctrl+K ↓`.
- **Pan the strip** with the middle mouse button or by dragging empty background; it has momentum.
- **Nine desktops** (`Ctrl+K 1` … `9`) each remember a project and its columns.
- A column can move into the **dock** (`Ctrl+K D`) to stay visible while you scroll.

## Search

`Ctrl+K P` searches the contents of every text file in the project. It uses a SQLite FTS5 trigram index that updates as you save. Archived projects are searched from the [Project Vault](Storage-and-Security.md#project-vault).

## Files that aren't text

The file engine detects the encoding (UTF-8/16/32 with or without BOM, legacy) and line endings, and keeps both when you save. It warns about invisible and bidirectional "Trojan Source" characters. Binary files open in an inspector instead of the editor. See [Files, transfers and remote](Files-Transfers-Remote.md).

## Context menus

Right-click works on everything: files and folders, tabs, editor text, rendered Markdown, text fields. The menu adapts to what you clicked and what you're doing (a selection, a link, a task box…).
