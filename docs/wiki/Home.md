# Maker's Notebook wiki

Maker's Notebook is a desktop workspace for hardware projects. A project's notes, firmware, CAD models, logs and parts live in one folder of ordinary files, and the app gives you fast views of them plus tools that talk to the hardware on your bench.

![The notes view](../images/notes.png)

> **Status:** early alpha, not released. Features are built and covered by automated tests. Except for the Arduino compile, upload and serial monitor, the hardware tools were tested against simulators and stand-ins, not real devices. Each page says what was and wasn't tested.

## Start here

- **[Getting started](Getting-Started.md):** install, open your first project, find your way around
- **[Projects and the workspace](Projects-and-Workspace.md):** the project folder, columns, desktops, the dock, search

## Using it

| Page | Covers |
| :--- | :--- |
| [Notes and planning](Notes-and-Planning.md) | Markdown, kanban, mind maps, tasks, calendar, templates |
| [Code and build](Code-and-Build.md) | The editor, Arduino/PlatformIO/CMake/Cargo, clangd, upload, serial monitor |
| [CAD and PCB](CAD-and-PCB.md) | OpenSCAD, the box studio, G-code, KiCad, visual diffs |
| [Lab tools](Lab-Tools.md) | Instruments, logic analyzer, buses, RF, SDR, CNC, cameras, simulators… |
| [Inventory](Inventory.md) | Stockroom, BOM builds, barcodes, prices, Spoolman, InvenTree |
| [Version control](Version-Control.md) | Git, jj, Fossil, Mercurial, Sapling, SVN/Perforce locks |
| [Files, transfers and remote](Files-Transfers-Remote.md) | Inspectors, downloads and endpoints, LAN drop, SSH/SFTP, printers |
| [Storage and security](Storage-and-Security.md) | Snapshots, encrypted notes, Project Vault, encrypted workspaces, key VM |
| [Sync, server and browser](Sync-Server-Browser.md) | Self-hosted server, desktop sync, the browser version |
| [AI (optional)](AI.md) | Providers, privacy firewall, chat, ghost text, MCP tools |

## Under the hood

- **[Architecture](Architecture.md):** crates, the Tauri shell, the event bus, design rules
- **[Development](Development.md):** building, testing, stand-in devices, conventions
- **[Safety rules](Safety.md):** the hardware invariant and how each tool keeps it
- **[FAQ](FAQ.md)**

Reference: [keyboard shortcuts](../keymap.md) · [browser support](../browser-support.md) · [decision records](../adr/) · [full roadmap](../../roadmap-detailed.md) · [changelog](../../CHANGELOG.md)
