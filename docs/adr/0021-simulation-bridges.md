# ADR 0021: Wokwi and Renode as out-of-process simulators feeding the serial monitor

- **Status:** Accepted (2026-11-14).
- **Scope:** the Phase 13 item "Wokwi CLI and Renode simulation bridges".

## Decisions

1. **Both run as separate programs** (`wokwi-cli`, `renode`, overridable with `MN_WOKWI_CLI` / `MN_RENODE`). We don't link them: the Wokwi CLI is a client for a cloud service, and Renode is a .NET application. `crates/mn-sim` builds their inputs, and `src-tauri/src/sim.rs` runs them.
2. **Simulated UART output becomes ordinary serial-monitor lines** (`serial://event`, parsed for the plotter). The monitor, plotter, CSV log and TinyML capture work the same as with a board. The Lab tools column has a Simulator tool with its own output pane.
3. **Wokwi:**
   - The project gets `sim/wokwi/wokwi.toml` (rewritten each run with relative firmware/ELF paths) and a starter `diagram.json` that wires the board's serial port to Wokwi's serial monitor. The diagram is kept after it's created, so users can edit it on wokwi.com.
   - `--timeout` and `--expect-text` give a pass/fail result from the exit code.
   - The API token comes from `WOKWI_CLI_TOKEN` or the OS keychain, never project files.
   - The UI says the firmware is uploaded to wokwi.com.
4. **Renode:**
   - A generated `.resc` script creates one machine from a platform description shipped with Renode and loads the ELF. It exposes the board's UART with `CreateServerSocketTerminal` on a free local port, which the app reads.
   - Five platforms are listed: STM32F4 Discovery, nRF52840 DK, Arduino Nano 33 BLE, HiFive1, STM32F746G.
   - Paths with spaces or quotes are refused (Renode's `@path` syntax).
5. **Not built:**
   - editing the Wokwi diagram in the app;
   - Wokwi scenario files;
   - Renode Robot Framework tests;
   - GDB attach;
   - more Renode peripherals than the UART.

## Verification

- `mn-sim` unit tests: TOML and diagram contents, `.resc` script, argument lists, line splitting.
- **Neither tool is installed here** (and Wokwi needs a paid or free cloud token). The desktop e2e (`MN_E2E_ONLY=sim`) uses stand-in CLIs:
  - **Wokwi stand-in:** checks the token, `wokwi.toml`, the diagram and the firmware path, prints serial lines and honours `--expect-text`.
  - **Renode stand-in:** parses the generated script, checks the ELF, opens the socket terminal and streams lines.

  **Real Wokwi and Renode were not tested.**
