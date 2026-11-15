# Architecture

```text
┌──────────────────────────── Svelte 5 frontend (src/) ────────────────────────────┐
│  columns · editor (CodeMirror 6) · 3D (three.js, OpenSCAD WASM) · lab tool UIs     │
│  invoke("command", args)  ▲ events ("serial://event", "bus://event", "sync://…")    │
└─────────────┬───────────────────────────────────────────────────────────────────────┘
              │ Tauri 2 IPC                       browser build: shims → server or OPFS
┌─────────────▼──────── src-tauri/ (thin command layer, no domain logic) ─────────────┐
│  AppState (open project, search index, serial, event bus) · one module per area     │
└─────────────┬───────────────────────────────────────────────────────────────────────┘
              │ plain Rust calls
┌─────────────▼──────── crates/ (domain logic, unit-tested in isolation) ──────────────┐
│  file engine · config · search · markdown · vcs · serial · build · cad · inventory    │
│  lab protocols · AI gateway · vault/VHDX · sync · server · enclave · …                │
└─────────────┬───────────────────────────────────────────────────────────────────────┘
              │ separate processes where licences or size require it
     arduino-cli · clangd · sigrok-cli · probe-rs · rigctld · rtl_433 · QEMU · udisksctl · …
```

## Rules the code follows

- **Files are the source of truth.** Every view reads and writes ordinary project files. Caches (the search index, the vault catalog copy) can be rebuilt.
- **Deterministic first.** Calculations, parsing, builds, inventory arithmetic and geometry are ordinary code. AI is an optional layer that calls typed tools.
- **The command layer is thin.** `src-tauri` wires crates to the UI and resolves every path inside the open project (`mn-project::resolve`), refusing escapes through `..` or symlinks.
- **Separate processes for GPL code and heavy tools.** The project is unlicensed for now, so GPL programs (sigrok, Hamlib, rtl_433, Meshtastic) run separately and are never linked.
- **Secrets never live in project files:** they go in the OS keychain or per-user files with mode 0600.
- **Attended hardware:** see [Safety](Safety.md).

## The event bus

`mn-events` publishes typed topics (`on_file_save`, `on_serial_data`, `on_print_finished`, `on_scpi_response`, `on_thermal_alarm`…) to the UI, triggers and the MCP gateway. Topics are versioned by milestone, so a feature can't emit a topic before it's declared.

## Crates by area

| Area | Crates |
| :--- | :--- |
| Core | `mn-project` (paths, file views, templates), `mn-config`, `mn-events`, `mn-file-engine`, `mn-file-tools`, `mn-search`, `mn-history`, `mn-markdown`, `mn-planner`, `mn-template`, `mn-workbench`, `mn-calc` |
| Code | `mn-build`, `mn-arduino`, `mn-lsp`, `mn-binary`, `mn-pty` |
| CAD & PCB | `mn-cad`, `mn-kicad` |
| Version control | `mn-vcs` (Git, jj, Fossil, Mercurial/Sapling, SVN/Perforce locks, routing, remotes) |
| Lab | `mn-serial`, `mn-scpi`, `mn-logic`, `mn-obd`, `mn-bus`, `mn-rf`, `mn-ham`, `mn-dsp`, `mn-cnc`, `mn-ml`, `mn-thermal`, `mn-svd`, `mn-radio`, `mn-ble`, `mn-bench`, `mn-sim` |
| Inventory | `mn-inventory` (pure SQLite), `mn-inventory-io` (barcodes, sourcing, Spoolman, InvenTree, WLED, scales) |
| Transfer & remote | `mn-transfer`, `mn-remote`, `mn-keyvault` |
| AI | `mn-ai`, `mn-privacy`, `mn-mcp` |
| Storage & security | `mn-vault` (secure notes, response vault), `mn-vhdx`, `mn-projvault`, `mn-workspace`, `mn-enclave`, `mn-enclaved`, `mn-enclave-proto` |
| Sync & server | `mn-sync`, `mn-server` |

## Browser build

`vite build --mode web` swaps `@tauri-apps/api/*` for shims in `src/lib/web/`. The components don't change; `invoke` goes either to the server (`POST /api/invoke/<cmd>`) or to a browser-storage backend (OPFS + SQLite WASM), and serial commands go to Web Serial / WebUSB / WebHID drivers. See [ADR 0018](../adr/0018-phase-11-browser-server.md).

## Decisions

Every significant choice and every cut is recorded in [docs/adr/](../adr/). The [engineering specification](../../roadmap-detailed.md) gives each roadmap item a status note.
