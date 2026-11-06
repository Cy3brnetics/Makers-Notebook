<img src="assets/icon.svg" width="64" height="64" alt="">

# Makers-Notebook

A hybrid desktop engineering notebook and lab workspace for makers, built with a **zero-latency mindset** for near-instant responses in every interaction — from typing to AI autocomplete to 3D CAD rendering. It operates as a **100% offline standalone application on Desktop and Mobile**, with an **optional sealed Docker container / server setup** for users who want multi-device synchronization:
- **Zero-Latency & Instant Response**: Sub-8ms typing latency, <50ms local AI ghost-text completions, 60fps WebGPU 3D viewports, and multi-threaded background OpenSCAD compilation that never hitches the UI.
- **Standalone-First with Optional Sync**: Runs completely offline with zero dependencies; optional sealed Docker server container for background peer-to-peer sync between desktop, mobile, and web.
- **Selective Encryption & Encrypted VHD Workspaces**: Not everything is encrypted — normal project files, notes, and CAD scripts remain 100% open, raw, ultra-fast files on the filesystem. Users can selectively encrypt individual sensitive files (`#encrypted`) or spin up/mount an **Encrypted Virtual Hard Disk (VHD / LUKS container)** to isolate proprietary and NDA builds.
- **Cross-Project Omnisearch & Snapshot Backups**: Universal fuzzy search bar (`Ctrl+Shift+F`) indexing all projects, notes, code, CAD assets, and inventory, backed by a dedicated Backup & Snapshot Manager with `.tar.zst` exports and point-in-time recovery.
- **Scrollable Tiling Ribbon & Project Desktops**: Inspired by modern scrollable window managers like **Niri** and **MangoWC** — documents, code, CAD viewports, and terminals tile across an infinite horizontal strip with dedicated virtual project desktops.
- **Obsidian-Style Markdown & Split Editing**: Notes, bi-directional wiki-links, split-window file editing with synchronized live preview, and asset embedding.
- **Markdown-Native Mindmaps & Kanban Boards**: Visual, interactive mindmaps and drag-and-drop Kanban boards that synchronize 100% bi-directionally with standard `.md` bullet lists and headings.
- **AI-Augmented Templating & Report Engine**: Dynamic Jinja/Handlebars template syntax supporting live variable interpolation, interactive user input prompts, multi-file concatenation, and embedded AI prompt blocks (`{{ ai.prompt(...) }}`) to auto-generate firmware documentation, hardware test reports, changelogs, and BOMs.
- **Universal Download / Upload Transfer Manager**: Centralized multi-protocol transfer engine for G-code/3MF dispatch to 3D printers (Moonraker/Klipper, OctoPrint, Bambu), wireless MCU OTA flashing (ESP32/RP2040), SFTP transfers, and accelerated datasheet downloads with resume.
- **VS Code & Embedded Toolchain**: Monaco code editor, host terminal, first-class `arduino-cli` integration, PlatformIO support, and Clangd C/C++ LSP diagnostics.
- **Hardware Bench & Lab Instruments**: USB Serial Monitor & multi-channel real-time plotter, Sigrok logic analyzer viewer, I2C/SPI/CAN bus packet sniffer, and oscilloscope waveform bridge.
- **Git Repo Browser & Fast Branch Switcher**: Interactive visual commit history graph, instant branch switching (`Ctrl+B`), side-by-side diffs, and staging.
- **Remote Lab (SSH, SFTP & Key Vault)**: Remote SSH terminal panes, SFTP filesystem browser with live in-place editing, port tunnels (Klipper/OctoPrint), and an encrypted SSH Key Vault with OS keychain integration.
- **OpenSCAD Live 3D CAD, Library Manager & EDA**: In-app parametric CAD viewport with dynamic customizer sliders, slicer export, layer-by-layer G-code previewer, native KiCad schematic/PCB viewer, and an **OpenSCAD Community Library Manager** ([openscad.org/libraries.html](https://openscad.org/libraries.html) + GitHub) with 1-click install, LSP autocomplete, and bundled offline essentials (BOSL2, NopSCADlib, Round-Anything, Catch'n'Hole, Gridfinity, YAPP).
- **Dual-Tier AI & Bulletproof Response Vault**: User-selectable models for inline autocomplete with sub-50ms latency, real-time response time telemetry (TTFT, tokens/sec), a cloud AI chat hub, and an optional **hardened encrypted response vault** (ChaCha20-Poly1305 + zstd) with **air-gapped offline key storage** (USB/YubiKey/Argon2id) or **isolated MicroVM enclave key daemons** (Firecracker/TPM) to shield proprietary prompts and frontier model responses against scrapers and malware.
- **Hardware & Material Inventory**: Digital stockroom for components, fasteners, and spools with project BOM tracking and physical bin/Gridfinity integration.

See the complete architecture and phased plan in [roadmap.md](file:///home/archie/.t3/projects/makers-notebook/roadmap.md).

