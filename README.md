<p align="center">
  <img src="assets/icon.svg" width="72" height="72" alt="">
</p>

<h1 align="center">Maker's Notebook</h1>

<p align="center">
  <b>One desktop workspace for everything on your bench:</b><br>
  notes and plans, firmware, 3D CAD, serial and lab instruments, parts inventory and version control.<br>
  Local-first, works offline, no account needed.
</p>

<p align="center">
  <img src="docs/images/notes.png" alt="A Markdown build log with tasks and a PID tuning table, next to the project's file tree" width="900">
</p>

> **Status: early alpha, not released.** Most of the roadmap is built and covered by automated tests. Only the Arduino compile, upload and serial monitor were tried against a real board. The radios, CNC machines, instruments, cameras and cloud services were tested against simulators and stand-ins. Every feature's real status, including what was deliberately left out, is in the [roadmap](roadmap-detailed.md#5-phased-implementation-roadmap--milestones) and the [decision records](docs/adr/).

---

## What it is

Maker's Notebook is a desktop app (Tauri + Rust + Svelte) that keeps a hardware project's notes, code, models, logs and parts in **one folder of ordinary files**: Markdown, `.ino`, `.scad`, CSV and KiCad. The app gives you fast, specialised views of those files, plus tools that talk to the hardware on your bench.

- **Everything is a file.** Your project works with Git, any editor and any backup tool. Nothing is locked in a database.
- **Columns, not windows.** Open notes, code, a 3D preview, a board view or a serial plot side by side on a horizontal strip, and give each project its own desktop.
- **Offline by default.** Optional extras: your own sync server, a browser version, and AI through your own API keys or local models.
- **Hardware stays safe.** Nothing automated, AI included, can switch a power supply, motor, heater or relay without you there.

## A quick tour

| | |
| :---: | :---: |
| ![Kanban board built from a Markdown file](docs/images/kanban.png) | ![Mind map of the same Markdown plan](docs/images/mindmap.png) |
| **Plans are Markdown.** `## Todo` / `## Doing` / `## Done` become a drag-and-drop board… | …or a mind map. Edits in either view rewrite the Markdown. |
| ![OpenSCAD code with a live 3D preview and customizer sliders](docs/images/cad.png) | ![Arduino sketch in the code editor](docs/images/code.png) |
| **Parametric CAD.** OpenSCAD runs in the app: live 3D preview, sliders for parameters, measurements, STL/3MF export. | **Firmware.** Arduino CLI, PlatformIO, CMake or Cargo builds, clangd diagnostics, upload and a serial monitor. |
| ![A simulated board streaming PID telemetry into the serial plotter](docs/images/simulator-plotter.png) | ![Engineering calculators](docs/images/lab-calculators.png) |
| **Bench tools.** Serial monitor and plotter, logic analyzer, instruments over SCPI, oscilloscope, CAN/Modbus, SDR, OBD-II and more. Here, firmware runs in a simulator. | **Calculators** for Ohm's law, dividers, LEDs, batteries, trace widths, steppers and filters. |
| ![Commit graph and changes in the version control column](docs/images/version-control.png) | ![The Project Vault with search results across archived projects](docs/images/project-vault.png) |
| **Version control.** Git, Jujutsu, Fossil and Mercurial, even mixed within one project, plus Subversion/Perforce file locks. | **Project Vault.** Finished projects packed into one VHDX file, searchable without unpacking. |
| ![The calendar and task list](docs/images/tasks-calendar.png) | ![The welcome screen with encrypted workspaces and the vault](docs/images/welcome.png) |
| **Tasks and calendar** gathered from checkboxes in every note, plus maintenance reminders and CalDAV. | **Encrypted workspaces** keep a confidential project in a LUKS2 image, unlocked only while you work. |

<p align="center">
  <img src="docs/images/browser.png" alt="The browser version served by a self-hosted server" width="760"><br>
  <sub>The same app in a browser, served by the optional self-hosted server (here from a Raspberry Pi on the LAN).</sub>
</p>

## Highlights

| Area | What you get |
| :--- | :--- |
| **Notes & planning** | Markdown that opens rendered (double-click to edit), wiki links and backlinks, Obsidian-style callouts, tags and embeds, daily notes, note templates and note systems (lab notebook, PARA, Zettelkasten), kanban, mind maps, tasks, calendar with CalDAV, reports, encrypted notes |
| **Code & build** | CodeMirror editor with language detection and beautify/minify, Arduino CLI / PlatformIO / CMake / Cargo / ESP-IDF, project starters, a library of tested ESP32/MicroPython/Python snippets, PlatformIO package search, clangd, binary size inspector, upload with automatic serial hand-off |
| **CAD & PCB** | OpenSCAD with live preview and customizer, a parts library (every module in BOSL2, NopSCADlib and others, plus featured parts with previews, one click to insert), box/enclosure studio, G-code viewer, KiCad schematic/board viewer with cross-probing and BOM, 3D and KiCad visual diffs |
| **Lab bench** | Serial plotter, SCPI supplies/loads/scopes, battery tests, logic analyzer, CAN/Modbus, NanoVNA, ham station, SDR, LoRa mesh, radio programmer, CNC/laser, thermal camera, microscope, debug probe, TinyML, BLE meters, Wokwi/Renode simulator |
| **Inventory** | Parts stockroom, BOM builds ("can I build 5?"), barcode receiving, distributor prices, Spoolman, InvenTree, pick-to-light |
| **Files & data** | Archive browsing (zip, tar, 7z, rar), hex/entropy inspector, CSV/Parquet grids, PDF datasheets with notes, a cleanup workbench |
| **Version control** | Git, jj, Fossil, Mercurial, Sapling, routed per folder; SVN/Perforce locks; remotes, merges, conflict resolution |
| **Remote & transfer** | SSH terminal, SFTP, FTP/WebDAV/S3/rsync/MQTT, encrypted LAN drop, code-protected sharing (a short code, LAN or your own server), ESP OTA, printer telemetry |
| **Storage & security** | Snapshots, Project Vault (VHDX), encrypted LUKS workspaces, a key vault, SSH-signed commits, tags, releases and snapshots, files encrypted for people (age), a protection report with a secrets scan, a key held in a micro VM, a panic lock |
| **Sync & web** | Self-hosted server (Docker, amd64/arm64) with users, passkeys and SSO; desktop sync with conflict copies; installable browser version (PWA) |
| **Web & downloads** | SearXNG search, a text-only page reader, opt-in .onion and .i2p, downloads and leech-only torrents into the project, each route (Tor, a SOCKS proxy or a VPN interface) checked for leaks and failing closed |
| **AI (optional)** | Local models (a built-in llama.cpp engine, optionally spread over your other machines) or your own API keys; chat, ghost text and summaries behind a privacy firewall; tools through MCP with human approval; plugins that agents can write. Off by default. |

See the **[wiki](docs/wiki/Home.md)** for a guided tour of each area.

## Get started

**Run from source** (Linux; Rust, Node 22 and the [Tauri prerequisites](https://tauri.app/start/prerequisites/)):

```sh
npm install
npm run tauri dev
```

**Build packages:** `npx tauri build` gives a `.deb`, an `.rpm` and an AppImage in `target/release/bundle/`. There is an Arch `PKGBUILD` in [`packaging/arch`](packaging/arch/PKGBUILD).

**Self-hosted server and browser version:**

```sh
docker buildx build -f docker/Dockerfile -t makers-notebook-server .
docker run -p 8080:8080 -v mn-data:/data makers-notebook-server
# open http://localhost:8080 and enter the setup code from the log
```

The server's page covers TLS, roles and serial passthrough: [docker/README.md](docker/README.md).

## Documentation

- **[Wiki](docs/wiki/Home.md):** user guide, architecture, development and FAQ
- **[Keyboard shortcuts](docs/keymap.md)**
- **[Browser support](docs/browser-support.md):** what works in which browser
- **[Decision records](docs/adr/)** and the full **[engineering specification and roadmap](roadmap-detailed.md)** (summary: [roadmap.md](roadmap.md))
- **Other roadmaps:** [BLADE manager](blade-manager-roadmap.md) (background service, phone channels, voice, model routing), [self-hosting](self-hosting-roadmap.md), [speed](speed-optimizations-roadmap.md), [UI/UX](ui-ux-roadmap.md)
- **[Markdown in notes](docs/markdown.md):** what notes can contain
- **[Backend integration](docs/integration.md):** what the app wires from each crate, with command shapes
- **[Agents](docs/agents.md):** roster, roles and chat integration
- **[Assistant voice and avatar](docs/assistant-voice-avatar.md)**
- **[Flows](docs/flows.md):** visual automations for AI loops, tools and events
- **[Design workspace](docs/cad-design.md)**, **[circuits](docs/circuits.md)** (breadboard, schematic, PCB) and the **[UI builder](docs/ui-builder.md)**
- **[Wiki manager](docs/wiki-manager.md):** wikis across projects and the offline viewer
- **[Squirrel](docs/squirrel.md):** the container manager (no AI) and **[containers](docs/containers.md):** Wolfi images and the sandbox
- **[Agent provenance](docs/provenance.md):** signed agent actions and the immutable core
- **[Dependency audit](docs/security-audit.md)**
- **[CHANGELOG](CHANGELOG.md)**

## Testing

```sh
cargo test --workspace          # Rust: about 2,350 tests across the crates
npm test                        # frontend unit tests (vitest, about 750)
npm run check                   # Svelte/TypeScript type check
python3 -I tests/e2e/run.py     # the real desktop app, driven by WebDriver (over 100 checks)
node tests/web/run.mjs          # the browser version and server, in Chromium (npm run test:web)
npm run test:web:panels         # stand-alone Chromium checks of single panels and the SVG outline importer
tests/integration/run.sh        # against real services in Docker (Keycloak, svnserve, rigctld, sigrok, S3...)
tests/fuzz/run.sh               # long fuzzing run over 25 parsers
```

The end-to-end suite needs `tauri-driver`, WebKitWebDriver and a debug build (`npx tauri build --debug --no-bundle`). `MN_E2E_ONLY=vault,sync` runs a subset. The [wiki's development page](docs/wiki/Development.md) explains the stand-in devices the tests use.

## Support this project

Maker's Notebook is free and built in spare time. If it helps on your bench, you can chip in on [Ko-fi](https://ko-fi.com/gabemurk).

Donations pay for:

- test hardware: dev boards, bench instruments and radios, so features get tested on real devices and not just simulators
- hosting for the sync-server tests and release builds
- AI tokens and credits for code review and test generation
- time to work on it

Have a spare board or instrument to give? Open an issue to offer hardware. Reports of how it works with your board or instrument help too.

## License

[WTFPL](LICENSE): do what you want with it. Third-party GPL tools (sigrok, Hamlib, rtl_433, Meshtastic) are run as separate programs, never linked in.
