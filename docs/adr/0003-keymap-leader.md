# ADR 0003: Leader-chord keymap for v0.1

- **Status:** Accepted (2026-11-06). Resolves the keymap items in `AUDIT.md` "Open decisions" #3 for the v0.1 actions only.

## Decision

Every v0.1 action has a binding that avoids the reserved keys in `AUDIT.md`. Less common actions use a `Ctrl+K` leader, followed by one key. Bindings are remappable through `localStorage` (`mn.keymap.v1`), and conflicts are detectable with `conflicts()` in `src/lib/keymap.ts`.

## Why

- No Super bindings. The compositor often owns them.
- No `Ctrl+B`, `Ctrl+T`, or `Ctrl+Shift+T/B/C/P/F`. These clash with browser and editor shortcuts.
- `Ctrl+,` is not used, because the spec overloads it across three studios.

## Consequences

- `Ctrl+K` is a leader in the Maker's Notebook window. Its "kill line" meaning in CodeMirror is therefore not available. The keymap checks the leader before the editor.
- A user who wants another layout edits `mn.keymap.v1`. A settings UI for keymaps is not built yet.
