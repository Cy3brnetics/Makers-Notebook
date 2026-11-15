# ADR 0010: Phase 5 code studio: JSON CLI over gRPC, stdio clangd, in-house ELF/HEX inspector

- **Status:** Accepted (2026-11-12).
- **Scope:** `roadmap-detailed.md` Phase 5, §2.5 R15, §3.9, §3.20.3.

## Decisions

1. **Keep `arduino-cli --json`; do not embed the gRPC daemon (§2.5 R15).** Every Board Manager, Library Manager, board option (`board details -b <fqbn> --json`) and compilation-database (`compile --only-compilation-database`) operation works cleanly over `--json` one-shot invocations without keeping a background daemon alive or pulling in `tonic`/`prost` and Arduino's `.proto` tree.
2. **One `clangd` process per project over stdio (`crates/mn-lsp`).** Tauri's IPC sits between the webview and the Rust backend, so no WebSocket proxy is needed. Documents sync in full on edit (`textDocument/didOpen`, `didChange`), diagnostics arrive via `textDocument/publishDiagnostics` and are pushed to the editor over a Tauri event, and hover, completion and go-to-definition (`F12` or `Ctrl+click`) are commands. For Arduino sketches, `arduino-cli compile --only-compilation-database` writes entries that point at its temporary `sketch/*.ino.cpp` copies; `mn_lsp::compdb::rewrite_arduino` rewrites them to point at the project's real source files and adds `-x c++ -include Arduino.h` entries for `.ino` files.
3. **Build backends (`crates/mn-build`) run only when the user clicks Verify or Upload.** A project's `.maker/config.json` can configure `arduino-cli`, `platformio` (`pio run` / `-t upload`, with `platformio.ini` environment detection), `cmake` (exports `compile_commands.json` automatically), `make`, `cargo` (`--message-format=json-diagnostic-rendered-ansi` plus an optional flash runner) or `custom_script` (`custom_build_command` / `custom_flash_command` with `{port}` substitution and an optional `error_regex`). Output lines stream to the Build column (`build://line`), and GCC/Clang, Cargo JSON and user-regex diagnostics open the file at the error line on click. Opening a project never executes a configured build command.
4. **In-house ELF32/ELF64 and Intel HEX parser (`crates/mn-binary`) with `objdump` disassembly.** Sections, Flash/RAM totals and `.symtab` symbols are parsed directly in Rust without executing the binary; disassembly calls the matching architecture `objdump` (`avr-objdump`, `arm-none-eabi-objdump`, `xtensa-*-elf-objdump`, `riscv*-objdump`, `llvm-objdump`, `objdump`) discovered on `PATH` or under `~/.arduino15/packages/*/tools/*/*/bin`, using `--start-address` / `--stop-address` so older binutils without `--disassemble=<sym>` still disassemble individual functions.

## Not built

- `arduino-cli` gRPC daemon mode (rejected after evaluation; `--json` covers all Phase 5 needs).
- Docking a terminal or other dock panel as a vertical split beside a strip column (terminals live in the bottom dock).
