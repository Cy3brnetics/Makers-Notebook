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

## Markdown and context menus

| Action | Key |
| --- | --- |
| Markdown: switch between rendered and source | `Ctrl+E` |
| Markdown: back to rendered after editing from it | `Esc` (when no search panel or ghost text is open) |
| Rendered view: edit at a spot | double-click it (or `E` / `Enter` with the view focused) |
| Rendered view: tick a task | click its box |
| File tree: rename / delete to the project trash | `F2` / `Del` |
| Context menu for the focused tree row | `Menu` key or `Shift+F10` |
| Context menu | right-click (file tree, tabs, editor, rendered Markdown, text fields, empty space) |

