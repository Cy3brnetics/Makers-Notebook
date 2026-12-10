# Keymap (v0.1)

Defaults. Remap with `localStorage["mn.keymap.v1"]`, for example `{"build.verify":"Alt+V"}`. See [ADR 0003](adr/0003-keymap-leader.md).

| Action | Default |
|---|---|
| Save file | `Ctrl+S` |
| Focus column left / right | `Alt+←` / `Alt+→` |
| Move column left / right | `Alt+Shift+←` / `Alt+Shift+→` |
| Close column | `Ctrl+K W` |
| Maximize / restore the focused column (also double-click its tab) | `Ctrl+K F` |
| Stack the next column under this one / unstack | `Ctrl+K ↓` / `Ctrl+K ↑` |
| Reorder columns: drag a tab, or | `Alt+Shift+←/→` |
| Pan the strip with momentum | middle-drag, or drag empty strip background |
| Search notes and code | `Ctrl+K P` |
| Toggle file tree | `Ctrl+K E` |
| New file | `Ctrl+K N` |
| Open project | `Ctrl+K O` |
| Project settings | `Ctrl+K S` |
| All tasks (aggregated) | `Ctrl+K T` |
| Minimize / restore the dock | `Ctrl+K M` |
| Verify (compile) | `Ctrl+K V` |
| Upload | `Ctrl+K U` |
| Calendar and maintenance | `Ctrl+K C` |
| Cleanup Workbench | `Ctrl+K B` |
| Templates and reports | `Ctrl+K R` |
| Version control | `Ctrl+K G` |
| Remote lab (SSH, SFTP, keys) | `Ctrl+K L` |
| Move focused column to the dock, or a docked column back to the strip | `Ctrl+K D` |
| Terminal in the dock | `Ctrl+K J` |
| Notepad in the dock | `Ctrl+K Q` |
| Snapshots (project backups) | `Ctrl+K H` |
| AI chat | `Ctrl+K A` |
| Models (built-in local model engine: download, import and run GGUF models) | `Ctrl+K ;` |
| Plugins (review, approve, dev mode, logs) | `Ctrl+K '` |
| Web (search, reader, private downloads) | `Ctrl+K [` |
| Keys (signing, encryption for people, code-protected sharing, protection status) | `Ctrl+K ]` |
| Library (CAD parts, code snippets and packages, note templates) | `Ctrl+K =` |
| Today's daily note | `Ctrl+K -` |
| Turn every plugin off until the next start | `Ctrl+Alt+Shift+K` |
| Claude Code (run the Claude Code agent on this project) | `Ctrl+K ,` |
| Checks (run the project's type check, tests and lints; results jump to the file) | `Ctrl+K /` |
| Inventory (stockroom, BOM builds, receiving) | `Ctrl+K Y` |
| Transfers (downloads, wireless OTA, printers, slicer) | `Ctrl+K X` |
| Bench devices (Bluetooth meters and sensors: live readout, plot, CSV log) | `Ctrl+Shift+E` |
| Lab tools (calculators and bench instruments) | `Ctrl+Shift+L` |
| Open the focused model in the slicer | `Ctrl+Shift+S` |
| Boards & libraries (Board Manager, Library Manager, board picker) | `Ctrl+K K` |
| Box studio (parametric boxes, bins and enclosures) | `Ctrl+K Z` |
| C/C++: go to definition (clangd) | `F12` or `Ctrl+click` |
| Co-creation on / standby (background AI) | `Ctrl+K I` |
| Switch the ghost-text model (off, then each model) | `Ctrl+Shift+M` |
| Ghost text: accept / accept one word / dismiss (in the editor, not remappable) | `Tab` / `Ctrl+→` / `Esc` |
| Lock everything (panic) | `Ctrl+Alt+Shift+Z` |
| Switch to desktop 1…9 (one project each) | `Ctrl+K 1` … `Ctrl+K 9` |
| Switch to the next interface design (also the design button in the top bar) | `Ctrl+K .` |
| Plans: board shared with the AI (kanban, mind map, whiteboard) | `Ctrl+Alt+B` |
| AI controls (tool modes, guard, what the AI would see) | `Ctrl+Alt+A` |
| Runs (a goal in short, checked steps) | `Ctrl+Alt+E` |
| Assistant (Blade: inbox, memory, sources, briefings, audit) | `Ctrl+Alt+J` |
| Antigravity agent column | `Ctrl+Alt+Q` |
| UI builder (opens `ui/dashboard.ui.json`; any `*.ui.json` opens in it) | `Ctrl+Alt+U` |
| CAD (Assembly view; opens `cad/assembly.design.json`; any `*.design.json` opens in it; docs/cad-design.md) | `Ctrl+Alt+D` |
| Talk with Blade: start or end a voice conversation (docs/assistant-voice-avatar.md) | `Ctrl+Alt+K` |
| Close the project on this desktop | `Ctrl+K Shift+W` |
| Wiki: open | `Ctrl+Alt+W` |
| Wiki: search across projects (suggested `Ctrl+Shift+F` is reserved, see AUDIT.md) | `Ctrl+Alt+F` |
| Wiki: graph / health checks / sources / offline archives (ZIM) / AI context sources | `Ctrl+Alt+G` / `Ctrl+Alt+H` / `Ctrl+Alt+S` / `Ctrl+Alt+O` / `Ctrl+Alt+C` |
| Wiki: related across projects / new page / promote page / insert table of contents | `Ctrl+Alt+R` / `Ctrl+Alt+N` / `Ctrl+Alt+P` / `Ctrl+Alt+I` |
| Wiki: rename the open page (inside the Wiki column) | `Shift+F2` |

Every `Ctrl+K` key is taken, so tools added later use `Ctrl+Alt` chords. `Ctrl+Alt+T`, `Ctrl+Alt+L` and `Ctrl+Alt+Delete` are left to the desktop; `Ctrl+Alt+D` draws a sketch in the Markdown editor and `Ctrl+Alt+V` opens the project vault.

## Plans, whiteboard and mind map

| Where | Action | Key |
| --- | --- | --- |
| Kanban | Move the focus between cards / move the focused card | arrows / `Alt+arrows` |
| Kanban | Show the card's briefing | `Enter` |
| Mind map | Move between nodes (towards a branch's children, back to its parent, siblings) | arrows |
| Mind map | Add a sub-step / a sibling / rename / collapse / remove | `Tab` / `Enter` / `F2` / `Space` / `Delete` |
| Mind map | Reorder among siblings / move out one level | `Alt+↑` / `Alt+↓` / `Shift+Tab` |
| Whiteboard | Tools: select, pen, sticky, arrow, link, image | `V` `P` `N` `C` `L` `I` |
| Whiteboard | Pan / zoom / fit | `Space`+drag or middle-drag / wheel or `+` `-` / `0` |
| Whiteboard | Move the selection (10 px, `Shift` 50 px) / edit text / delete / select all / undo | arrows / `Enter` / `Delete` / `Ctrl+A` / `Ctrl+Z` |
| Whiteboard | Save a sticky's text / any other text | `Ctrl+Enter` / `Enter` |

## Markdown and context menus

| Action | Key |
| --- | --- |
| Markdown: switch between rendered and source | `Ctrl+E` |
| Markdown: back to rendered after editing from it | `Esc` (when no search panel or ghost text is open) |
| Rendered view: edit at a spot | double-click it (or `E` / `Enter` with the view focused) |
| Rendered view: tick a task | click its box |
| Markdown: insert a block, sketch or colour ([syntax](markdown.md)) | type `/` at the start of a line |
| Markdown: draw a sketch at the cursor | `Ctrl+Alt+D` (editor; every `Ctrl+K` letter is taken) |
| Sketch pad: tools / grid / undo / redo / save / close | `V P M E L A R O T` / `G` / `Ctrl+Z` / `Ctrl+Shift+Z` / `Ctrl+S` / `Esc` |
| File tree: rename / delete to the project trash | `F2` / `Del` |
| Context menu for the focused tree row | `Menu` key or `Shift+F10` |
| Context menu | right-click (file tree, tabs, editor, rendered Markdown, text fields, empty space) |

