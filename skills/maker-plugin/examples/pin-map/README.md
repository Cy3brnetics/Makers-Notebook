# Pin map

This plugin shows the `constexpr` pin assignments in the project's `board.h` as a filterable table. It also gives agents a `pin_lookup` tool.

It needs these capabilities:
- **`cap:fs.project_only:read`** finds and reads `board.h`;
- **`cap:ui.column`** and **`cap:ui.commands`** add the column and its rail entry;
- **`cap:agent.tools`** exposes `pin_lookup`.
