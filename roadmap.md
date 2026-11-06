# Maker's Notebook — Product Roadmap & Architecture Specification

> A unified, local-first engineering notebook, CAD studio, and lab control bench for makers, hardware hackers, and embedded systems engineers. Blending the fluid documentation of **Obsidian**, developer ergonomics of **VS Code**, live parametric 3D CAD of **OpenSCAD**, and an intelligent **AI-Augmented Document & Script Templating Engine**, all arranged inside an infinite **scrollable tiling window manager** (Niri/MangoWC style) with dedicated project workspaces, a **Universal Download/Upload Transfer Manager**, remote **SSH/SFTP** lab connectivity, an encrypted **SSH Key Vault**, interactive hardware instruments, native **Markdown Mindmaps & Kanban boards**, and **Universal Cross-Platform Deployment** spanning native Desktop, Mobile (Native Android & Universal PWA), and Self-Hosted Web/Server Docker Containers — engineered from the ground up for **sub-millisecond latency and near-instant responsiveness**.

> [!NOTE]
> For the exhaustive, comprehensive engineering specification, low-level protocol contracts, thread/memory models, and expanded phased breakdown, see **[roadmap-detailed.md](file:///home/archie/.t3/projects/makers-notebook/roadmap-detailed.md)**.

---

## 1. Vision & Core Philosophy

Physical computing, hardware fabrication, and 3D prototyping suffer from severe tool fragmentation:
- Firmware code lives in an IDE (VS Code, Arduino IDE, PlatformIO).
- Enclosures and brackets live in CAD (OpenSCAD, FreeCAD, Fusion 360).
- Circuit diagrams live in KiCad or web EDA tools.
- Hardware build logs, pinout tables, and wiring notes live in note apps (Obsidian, Notion).
- Parts, fasteners, and stock live in spreadsheets or physical bins.
- Device testing requires separate serial monitors, logic analyzers, SSH clients, SFTP tools, and slicers.
- Files, datasheets, G-code, and 3D models are scattered across browser download folders.
- Makers move between workstations: high-powered desktop lab PCs, laptops on the workshop bench, tablets at the 3D printer, and phones when checking part bins.

**Maker's Notebook** unifies this entire workflow into a single cohesive desktop engineering cockpit and ubiquitous mobile/web experience, built around six non-negotiable core tenets:
1. **Uncompromising, Near-Instant Performance (Zero Latency Mindset):** The primary focus of the entire application is blazing fast speed. Keystroke-to-screen typing latency <8ms, instant tab and ribbon pans, sub-50ms local AI ghost-text completions, multithreaded OpenSCAD/Three.js 60fps viewports, and zero main-thread blocking. The app must never lag or hitch.
2. **Local-First Standalone Priority with Optional Multi-Device Sync:**
   - **Standalone-First:** The desktop app and mobile app are 100% complete, fully functional standalone tools that run entirely offline without requiring any server, account, or external daemon.
   - **Optional Server / Container Sync:** For users who want cross-device synchronization between their Desktop lab PC, laptop, phone, and tablet, an optional self-hosted server container (or sealed lightweight Docker container) can be run to sync state, files, and inventory. However, server hosting is strictly optional and never preferred or required for local operations.
3. **Local-First & Multi-VCS Open Standards:** All data lives on your filesystem in open standards (Markdown, SCAD, INO/C++, JSON, SQLite, KiCad). First-class support not just for Git, but for multiple modern, distributed, and enterprise version control systems—**Jujutsu (jj)**, **Fossil SCM**, **Sapling (sl)**, **Mercurial (hg)**, **Subversion (SVN)**, and **Perforce Helix Core (p4)**—with the unique ability to **assign, route, and concurrently manage multiple version control systems within a single project** (e.g., Git/jj for firmware, SVN/Perforce with exclusive binary locking for heavy 3D CAD models, Fossil for self-contained lab logs). Zero proprietary vendor lock-in.
4. **Selective Pragmatic Encryption & Encrypted VHD Workspaces:**
   - **Not Everything Encrypted:** Normal files, code, notes, and CAD designs stay 100% plain, raw files on the host filesystem for frictionless access, raw git branching, and maximum throughput.
   - **Targeted & Encrypted VHD Options:** Users can selectively encrypt individual sensitive files (keys, credentials, proprietary notes), or mount an **Encrypted Virtual Hard Disk (VHD / LUKS container)** to isolate and work directly inside an encrypted volume for sensitive or NDA projects.
5. **Scrollable Ribbon Window Manager (Niri / MangoWC Inspired):** Windows, CAD viewers, terminals, and boards tile horizontally across an infinite ribbon without cramped tabs or squished UI, supporting touchpad swipes on desktop and smooth touch gestures on mobile.
6. **Multi-Project Virtual Desktops:** Isolate different hardware builds into independent workspaces with instant hotkey switching and saved ribbon states.
7. **Intelligent AI Templating & Document Engine:** Dynamic template syntax with live variable interpolation, document concatenation, and automated AI generation blocks (`{{ ai.prompt(...) }}`) to auto-produce script documentation, test reports, hardware changelogs, and BOM breakdowns.
8. **Universal Transfer Hub (Download / Upload Manager):** Centralized multi-protocol engine handling G-code uploads to 3D printers, OTA microcontroller updates, SFTP transfers, datasheet grabs, and background downloads with resume support.
9. **Markdown-Native Visual Intelligence:** Mindmaps and Kanban boards render from and write directly to plain Markdown text files in real time.
10. **Hardware Bench & Lab Instruments:** Integrated logic analyzer viewer, protocol packet sniffer (I2C/SPI/UART), real-time sensor plotter, oscilloscope bridge, and USB power profiler.
11. **Dual-Tier AI (Offline Privacy + Cloud Superpowers):** In-app local model for private, offline autocomplete, code generation, and math (via llama.cpp native or WebGPU on browser/mobile), coupled with subscription cloud LLMs (Claude Code, OpenAI, Antigravity) for deep multi-file engineering.
12. **Physical Reality Awareness:** Integrated component inventory, Gridfinity bin locator, camera QR/barcode scanner on mobile, interactive microcontroller pinouts, and live lab calculators.
13. **Interactive Computational Notebooks & Lab Dashboards (Jupyter/Observable Style):** Embed executable computational cells (Python, JS/TS, Lua, Shell) directly into markdown documents with reactive UI widgets (sliders, knobs, toggles), live telemetry charts, dynamic card dashboard grids, and embedded API/HTTP request runners.
14. **Visual Flow Logic & Omnipresent Event-Driven Automation (Node-RED/n8n Style):** Visual node-graph automation canvas with multi-language embedded script interpreters (Python, JS/TS, Lua, POSIX Shell) hooked into a deep application-wide event bus (`on_file_save`, `on_file_edit`, `on_window_focus`, `on_serial_data`, `on_print_finished`, `on_git_commit`, timers). Capable of automating any workflow, UI state, or hardware action in the notebook.

---

## 2. System Architecture & Performance Matrix

```
┌─────────────────────────────────────────────────────────────────────────────────────────────────┐
│                    MAKER'S NOTEBOOK CORE — HIGH-PERFORMANCE ARCHITECTURE                        │
├─────────────────────────┬──────────────────────────┬────────────────────────────────────────────┤
│    KNOWLEDGE & NOTES    │      CODE & FIRMWARE     │            3D CAD & FABRICATION            │
│ • Obsidian-style MD     │ • Monaco Editor engine   │ • OpenSCAD WASM + Multi-worker CSG engine  │
│ • <8ms keystroke latency│ • Native Arduino CLI     │ • 60fps Three.js WebGPU CAD Viewport       │
│ • Split-view sync       │ • Multi-VCS: Git/jj/SVN  │ • Interactive calipers & measure tape      │
│ • Bi-directional links  │ • Simultaneous multi-VCS │ • 3MF / STL / STEP / OBJ 3D viewer         │
│ • Markdown Mindmaps     │ • Exclusive CAD locks    │ • Visual 3D CAD diffs & slicer export      │
│ • Markdown Kanban       │ • Clangd C++ LSP engine  │ • G-code visualizer & print volume check   │
├─────────────────────────┴──────────────────────────┴────────────────────────────────────────────┤
│                    SCROLLABLE TILING RIBBON & PROJECT DESKTOPS (Niri / MangoWC)                 │
│ • Infinite horizontal panning strip        • Column vertical splits & card tiling              │
│ • Independent virtual project workspaces   • Touchpad gestures & Super+H/L keyboard hotkeys    │
├──────────────────────────────────────────┬──────────────────────────────────────────────────────┤
│    STANDALONE ENGINE & OPTIONAL SYNC     │               HIGH-SPEED INTELLIGENCE LAYER          │
│ • 100% Offline Standalone Desktop/Mobile │ • Tier 1: Local In-App AI (<50ms autocomplete)       │
│ • Optional Server / Docker Container     │ • Privacy Firewall (Context boundary & token masks)  │
│ • Peer-to-Peer Encrypted Sync (P2P/CRDT) │ • Tier 2: Cloud / CLI Chat (Claude, Codex, Gemini)   │
│ • Background differential sync daemon    │ • Inline Diff Applier & Auto-Commit Generator        │
├──────────────────────────────────────────┼──────────────────────────────────────────────────────┤
│    INTELLIGENT AI TEMPLATING ENGINE      │           PHYSICAL BENCH & STOCKROOM INVENTORY       │
│ • Dynamic variables & file transclusion  │ • Fastener, Filament & Electronics Inventory (BOM)   │
│ • {{ ai.prompt(...) }} template blocks   │ • Gridfinity QR / Barcode physical bin tracking      │
├──────────────────────────────────────────┴──────────────────────────────────────────────────────┤
│        COMPUTATIONAL NOTEBOOKS & VISUAL AUTOMATION FLOWS (Jupyter & Node-RED Inspired)          │
│ • Executable cells in MD (Python, JS, Lua, Bash)  • Reactive UI widgets (sliders, knobs, toggles)│
│ • Interactive plots (ECharts/Plotly) & Dashboards • Embedded HTTP/API runner (REST, WebSocket)  │
│ • Node-RED/n8n visual flow canvas with wires      • Universal Event Bus (save, edit, focus, bus)│
│ • Full Notebook Automation API for all UI/lab ops • Multi-language interpreters (QuickJS, mlua) │
│ • Automated script docs & test reports   │ • Logic Analyzer (Sigrok) & I2C/SPI Packet Sniffer   │
│ • Multi-file synthesis & BOM compiler    │ • KiCad schematic viewer & Engineering Calculators   │
└──────────────────────────────────────────┴──────────────────────────────────────────────────────┘
```

---

## 3. Comprehensive Feature Catalog

### 3.1. Zero-Latency Engine & Performance Specifications
1. **Sub-8ms Keystroke & Typing Latency:** Highly optimized editor pipeline utilizing lightweight native rendering and asynchronous background tokenizers to eliminate any input lag while typing notes or code.
2. **60 FPS Hardware-Accelerated Viewports:** 3D OpenSCAD preview, STL/3MF rendering, and Niri-style horizontal ribbon scrolling rendered via WebGL/WebGPU with VSync synchronization and zero frame-dropping.
3. **Multi-Threaded Background CAD Compilation:** OpenSCAD CSG (Constructive Solid Geometry) rendering runs in isolated native worker threads/WebAssembly Web Workers, ensuring the UI, editor, and typing never freeze or stutter during complex 3D model re-renders.
4. **Near-Instant Local Autocomplete (<50ms):** Specially quantized compact local AI models (e.g. Qwen 0.5B/1.5B via llama.cpp or WebGPU) with aggressive KV cache pre-warming for immediate ghost-text suggestions as you type.
5. **Instant In-Memory Project Indexing:** SQLite in-memory caching and fast Rust file indexing for instantaneous bi-directional link lookups, fuzzy file searches (`Ctrl+P`), and symbol navigations.

### 3.2. Universal Deployment & Optional Sync Engine (Desktop, Mobile & Server)
6. **100% Autonomous Standalone Priority:** The desktop and mobile versions are fully autonomous, complete standalone applications. They store data directly on the local filesystem and operate completely offline without requiring any server daemon, database container, or internet connection.
7. **Native Desktop Standalone (Linux, macOS, Windows):** Compiled via Tauri 2.0 with a lightweight Rust native backend, high-speed filesystem I/O, native USB serial drivers, and embedded PTY shells.
8. **Native Android Standalone & Universal Installable PWA (All Systems):**
   - **Native Android Standalone (APK):** Built with Tauri 2.0 Android (direct APK distribution, bypassing app store bloat and lock-in) with direct USB OTG serial communication to microcontrollers, camera-based barcode/QR code inventory scanning, touch-first ribbon swipe gestures, and full local filesystem storage.
   - **Universal Installable Progressive Web App (PWA):** Runs out of the box on all platforms (Linux, Windows, Android, ChromeOS, any modern browser, or standalone PWA install). Powered by standard Web App Manifest, Service Worker caching, and the Origin Private File System (OPFS) for 100% offline persistence—providing universal access with zero app store gatekeeping, zero proprietary developer fees, and zero vendor restrictions.
9. **Optional Self-Hosted Server & Sealed Docker Container:**
   - For users who prefer a centralized setup, an optional single-container Docker image (`ghcr.io/makers-notebook/server:latest` or sealed lightweight container) runs a headless Rust daemon serving the entire UI via web browser over LAN, Tailscale, or WireGuard.
   - Strictly optional: the app never requires or prefers server hosting.
10. **Zero-Latency Local-First Sync Engine:**
    - For multi-device workflows (Desktop lab PC + workbench laptop + mobile parts checker), state and file changes synchronize using non-blocking, optimistic local-first sync (P2P encrypted sync / CRDT / Git remotes).
    - Changes apply instantly locally without waiting for network confirmation, resolving any remote deltas in the background.
11. **Multi-User Authentication & Role-Based Access Control (RBAC):** Optional password/passkey/OIDC login when running in server container mode with user roles (*Admin*, *Maker*, *Guest Read-Only*) to protect project files and serial hardware.
12. **WebAssembly Hardware Shim (WebSerial & WebUSB):** Browser and web container clients connect to lab instruments and microcontrollers using browser WebSerial and WebUSB APIs, or tunnel serial data through the server daemon.

### 3.3. Scrollable Window Manager & Virtual Project Desktops (Niri / MangoWC Inspired)
13. **Infinite Horizontal Ribbon Layout:** Panes (markdown notes, code files, CAD previews, terminals, SFTP browsers, mindmaps, kanban boards, inventory tables) tile side-by-side along an infinite horizontal layout strip without shrinking.
14. **Fluid Navigation Gestures & Hotkeys:** Two-finger horizontal trackpad swipe, `Shift + Mouse Wheel`, mobile touch swipe, or keyboard shortcuts (`Super+H/L` or `Alt+Left/Right`) to glide smoothly across the ribbon.
15. **Dynamic Column Vertical Splitting:** Split any column on the ribbon vertically into stacked sub-tiles (e.g. note on top, serial monitor on bottom).
16. **Column Resizing & Fullscreen Zoom:** Expand the focused column to full window width with `Super+F` and return to the ribbon layout seamlessly.
17. **Column Group Reordering:** Drag-and-drop column headers to rearrange tools and documents along the ribbon.
18. **Multi-Project Virtual Desktops:** Create isolated virtual desktops per project (e.g. `Desktop 1: Drone FC`, `Desktop 2: Macro Keyboard`, `Desktop 3: 3D Printer Enclosure`).
19. **Workspace State Persistence:** Each virtual desktop remembers its exact ribbon scroll position, open documents, active terminal sessions, and 3D CAD camera angles across app restarts.
20. **Visual Workspace Overview Map:** Bird's-eye thumbnail strip showing all active virtual desktops and open columns for rapid jumping (`Super+W`).

### 3.4. Clean Project Dashboard & File Engine
21. **Visual Project Hub & Gallery:** Thumbnail cards for active projects showing 3D model renders, status tags (`Planning`, `Prototyping`, `Testing`, `Done`), and last-modified dates.
22. **Quick Scratchpad & Sticky Ideas:** Global pop-up scratchpad (`Super+N`) for capturing quick component values, pin numbers, or ideas without creating a formal file.
23. **Default Micro-Versioning & Time-Machine Slider:** Local delta snapshots taken automatically on file changes, allowing users to scrub back in time via a visual slider.
24. **Debounced Atomic Auto-Save:** Background file saving with atomic temporary file swapping to prevent data corruption during unexpected power loss.
25. **Universal Project File Tree:** Unified sidebar showing project markdown notes, firmware source code, CAD assets, datasheets, and schematics in a clean hierarchy.
26. **Template Library Browser:** Fast picker for pre-built project starters and document generators with categorized tags (*Firmware*, *Mechanics*, *Lab Log*, *Test Report*).
27. **Selective File & Note Encryption (Pragmatic Zero-Overhead Security):** Normal markdown notes, CAD scripts, firmware sketches, and assets remain 100% open, plain-text files on the host filesystem for frictionless access, raw git branching, and maximum speed. Users can choose to encrypt only specific sensitive files or notes (e.g., proprietary pin mappings, secret credentials, NDA notes) with `#encrypted` frontmatter or right-click lock, decrypted on-the-fly in memory.
28. **Encrypted Virtual Hard Disk (VHD / Sparse Container) Workspaces:** For confidential hardware builds or commercial client prototypes, users can work directly out of an encrypted virtual disk image (`.vhd`, `.vhdx`, LUKS `.img`, or sparse bundle). When unlocked (via password, offline USB key, or enclave), Maker's Notebook mounts the volume directly as a workspace desktop folder, offering full native performance and Git tracking within the volume. On project close or inactivity timeout, it unmounts and condenses back into an encrypted blob on disk.
29. **Cross-Project File Browser & Global Omnisearch (`Ctrl+Shift+F`):**
    - Universal search bar indexing all projects, markdown notes, code files, CAD models, BOM inventory, and tags across every virtual desktop.
    - High-speed fuzzy search powered by SQLite FTS5 / Rust indexing for instant cross-project asset discovery.
    - Global file tree panel allowing makers to browse, reference, link (`[[Project-B/note]]`), and borrow assets across projects without switching workspaces.
30. **Unified Backup Management & Point-in-Time Snapshot Recovery:**
    - Dedicated Backup & Snapshot Manager to create, label, export, and restore full project or multi-project archives (`.tar.zst` / `.zip`).
    - Configurable automatic pre-action snapshots (e.g., auto-snapshot before firmware flash, Git merge, or major CAD refactor).
    - Point-in-time recovery timeline: restore a project to any historical milestone with a single click while preserving subsequent snapshots.

### 3.5. Intelligent AI-Augmented Templating & Report Engine
31. **Dynamic Variable Interpolation:** Clean Jinja/Handlebars-style template variables (`{{ project.name }}`, `{{ date.iso }}`, `{{ git.branch }}`, `{{ author.name }}`).
32. **Interactive User Input Form Generation:** When generating a template, variables like `{{ input.target_voltage | prompt("Target Voltage (V)") }}` or `{{ input.mcu_choice | select(["ESP32-S3", "RP2040", "STM32"]) }}` dynamically create an input modal form to configure values before generation.
33. **Embedded AI Execution Blocks (`{{ ai.prompt(...) }}`):** Embed inline AI prompts directly within templates. When the template is instantiated, the selected model (Local or Cloud) executes the prompt and substitutes the response into the output file.
34. **Multi-File Context Transclusion (`{{ file.read(...) }}`):** Read and concatenate arbitrary files, notes, or code snippets into the prompt context (e.g., combine `main.cpp` and `config.h` into an AI documentation prompt).
35. **Glob Multi-File Aggregation (`{{ files.match(...) }}`):** Aggregate multiple files matching wildcards (e.g., `src/*.py` or `docs/logs/*.md`) to feed into a project-wide summary prompt.
36. **Automated Firmware Script Documentation Generator:** Pre-built template that ingests a firmware sketch/script, extracts functions, pin configurations, and dependencies, and auto-generates markdown API documentation with pinout tables.
37. **Automated Hardware Test & Quality Report Generator:** Template combining serial log recordings, multimeter/logic analyzer CSV captures, and user notes to synthesize a structured engineering test report.
38. **Automated Firmware & CAD Changelog Generator:** Template that analyzes `git log` diffs and updated SCAD parameters to write human-readable release notes for 3D printed iterations and firmware revisions.
39. **Project BOM Synthesis Template:** Ingests KiCad schematic parts, 3D print filament usage, and fasteners from the project folder to compile a consolidated Bill of Materials with unit pricing.
40. **Model Tier Selector per Template Block:** Specify whether an AI block runs via fast offline Local AI or heavyweight Cloud AI (e.g., `{{ ai.prompt("Summarize this log", engine="local") }}` vs. `{{ ai.prompt("Perform comprehensive security and pin collision audit", engine="cloud") }}`).
41. **Interactive Template Playground & Live Dry-Run Preview:** Live preview pane showing rendered output with real-time prompt token cost estimate and cache controls before committing the generated file to disk.

### 3.6. Markdown Note System & Split-Window Editing
42. **Synchronized Dual-Pane Split:** Side-by-side editing of raw Markdown source and live rendered preview with synchronized smooth scrolling.
43. **Dual-Note Comparative Split:** Open two independent markdown notes side-by-side in a single column (e.g., active build log next to component datasheet notes).
44. **Bi-Directional Wiki-Links & Backlink Panel:** Link notes using `[[Page Name]]` with automatic backlink discovery and visual graph linking.
45. **Block Embeds & Transclusions:** Embed specific headings or blocks from one note into another using `![[Note#Heading]]`.
46. **Interactive Task Checklists:** Clickable `- [ ]` markdown checkboxes that update underlying text and feed into project progress gauges.
47. **KaTeX Mathematical Formula Rendering:** Full LaTeX math support (`$...$` and `$$...$$`) for electronics equations and thermal formulas.
48. **Mermaid Diagram Generator:** In-note rendering of flowcharts, state machines, sequence diagrams, and hardware timing charts.
49. **Embedded Rich Media Viewer:** Direct embedding of PDF datasheets, MP4 build videos, voice notes, and interactive web iframes.

### 3.7. Markdown-Native Visual Workspaces: Mindmaps & Kanban
50. **Bi-Directional Markdown Mindmaps:** Transform indented Markdown bullet lists into an interactive, zoomable node tree where node edits update the `.md` file in real time.
51. **Interactive Mindmap Canvas Controls:** Smooth canvas panning, zooming, branch folding/unfolding, and drag-and-drop node hierarchy restructuring.
52. **Mindmap Node Badges:** Attach wiki-links, color tags, hardware SKUs (`@part-sku`), and thumbnail previews to mindmap nodes.
53. **Mindmap Vector Export:** 1-click export of the mindmap to high-resolution SVG, PNG, or printable PDF.
54. **Markdown-Native Kanban Boards:** Plain-text Markdown backing where headings (`## Backlog`, `## In Progress`, `## Done`) become columns and `- [ ]` tasks become cards.
55. **Drag-and-Drop Card Manipulation:** Drag cards across columns to automatically rewrite heading levels in the underlying Markdown document.
56. **Kanban Card Metadata Chips:** Due dates, priority chips (Low, Medium, High, Critical), linked notes (`[[BOM-Spec]]`), CAD attachments, and sub-task checklists with progress bars.
57. **1-Click View Toggle:** Instant toggle between visual drag-and-drop Kanban view and raw Markdown text editor.
58. **Multi-Project Task Aggregator:** Global task board aggregating open checkboxes across all project notes on a virtual desktop.

### 3.8. Universal Download & Upload Transfer Manager
> **Workflow Note (Slicer vs. Notebook):** Slicers (PrusaSlicer, OrcaSlicer, Bambu Studio, Cura) natively generate G-code and dispatch prints directly to Moonraker, OctoPrint, and Bambu Cloud. Maker's Notebook avoids duplicating slicing engines and instead integrates with 3D printers via **Passive Telemetry Monitoring, Automated Visual Build Logging, Spool Inventory Tracking, and Klipper Remote Lab Management**, while the Transfer Hub focuses on direct pipelines: **Wireless Microcontroller OTA Flashing (ESP32, Pico W), Remote SBC/Server SFTP Sync, and Accelerated Asset/Toolchain Downloads**.
59. **Central Multi-Protocol Transfer Hub:** Unified progress tray and full-height ribbon panel monitoring all inbound and outbound file transfers.
60. **Wireless Microcontroller OTA Flashing:** Over-The-Air firmware flashing over Wi-Fi for ESP32/ESP8266 (ArduinoOTA / ElegantOTA) and Raspberry Pi Pico W (where no intermediate slicer exists).
61. **Remote Lab SFTP / SCP Batch Sync:** Multi-file queue for remote SBCs and lab servers with auto-resume, conflict handling (Overwrite, Rename, Skip), and in-place remote config editing.
62. **Datasheet & 3D Asset Downloader:** 1-click download of PDF datasheets and STEP/STL files straight into project folders from component distributor and model links.
63. **Chunked HTTP/HTTPS Accelerated Downloader:** Multi-part segmented downloads with pause/resume support and automatic SHA256 checksum verification.
64. **Background Board Toolchain Downloader:** Background downloading and extraction of heavy Arduino/PlatformIO toolchains without blocking the editor UI.
65. **Post-Transfer Automation Hooks:** Configurable actions on transfer completion (e.g., auto-open in editor, switch to serial monitor, or execute test commands).
66. **Optional Calibration G-Code Re-run Dispatch:** Direct fallback dispatch to Moonraker / OctoPrint specifically for re-running pre-sliced, verified calibration models (bed leveling, temp towers) without re-opening the slicer.

### 3.9. First-Class Arduino & Embedded Toolchain
67. **Native Arduino Sketch Support:** First-class editing and structure handling for `.ino`, `.cpp`, `.h` sketches and multi-tab sketch folders.
68. **Integrated `arduino-cli` Backend:** Headless compilation, flashing, and board core management embedded natively.
69. **Visual Board & Port Selectors:** Prominently placed toolbar dropdowns with automatic hardware detection and USB device names.
70. **Integrated Board Manager:** Graphical search, installation, and updating of board cores (AVR, ESP32, RP2040, STM32, SAMD, Teensy).
71. **Integrated Library Manager:** Search and 1-click install libraries from the official Arduino Library registry.
72. **One-Click Verify & Upload:** Instant compile and flash buttons with clean diagnostic logs and error highlighting.
73. **Smart Serial Handoff:** Automatically closes and releases the serial port connection to the Serial Monitor during sketch upload, then immediately reconnects once flashing completes.
74. **PlatformIO Integration:** Optional detection and runner for `platformio.ini` projects (`pio run`, `pio run -t upload`).
75. **Clangd C/C++ LSP Support:** Fast code navigation, jump to definition, symbol search, and semantic error checking for embedded C/C++.
76. **Compiled Binary & Disassembly Inspector:** Built-in viewer for compiled `.hex`, `.bin`, and `.elf` files with symbol size tree and disassembly preview.

### 3.10. Universal Multi-VCS Hub & Version Control (Git, Jujutsu, Fossil, Sapling, Mercurial, SVN & Perforce)
77. **Interactive Visual Commit Graph:** Branching tree visualization displaying commit history, forks, merges, tags, authors, and timestamps.
78. **Fast Branch Switcher (`Ctrl+B`):** Quick dropdown and fuzzy search picker to switch branches with a single keystroke.
79. **Rapid Branch Management:** Instant branch creation, checkout, rename, and local/remote branch deletion from the UI.
80. **Side-by-Side Diff Inspector:** Visual side-by-side and inline diffs for working tree modifications.
81. **Visual Staging & Stash Manager:** 1-click stage/unstage buttons, chunk staging, and stash/pop management.
82. **AI Commit Message Generator:** Local AI button to inspect staged diffs and generate concise Conventional Commit messages.
83. **Git Sync Status Indicators:** Real-time push/pull counters showing commits ahead/behind upstream remotes.
84. **Multi-VCS Architecture & Simultaneous Multi-Engine Projects:**
    - Maker's Notebook enables configuring and managing **multiple version control systems concurrently within a single project workspace**.
    - Path-based routing rules in project configuration (e.g., `src/` tracked by Git/Jujutsu for firmware, `cad/` and `pcb/` tracked by Subversion or Perforce for binary locking, `docs/` and `logs/` tracked by Fossil).
    - Transparent management of nested multi-repo topologies, Git submodules, and dual-backend checkouts (e.g., operating on the same working tree with both Git and Jujutsu or Sapling without metadata conflicts).
85. **First-Class Jujutsu (`jj`) Next-Gen Engine Integration:**
    - Native integration with Jujutsu—the modern, Git-compatible DVCS designed for high ergonomics and safety.
    - Automatic working-copy commits: every file edit or save automatically forms an anonymous revision, eliminating accidental data loss and eliminating the need to manually commit work-in-progress states.
    - First-class conflict storage (revisions can hold unresolved conflict states without aborting operations), operation log (`jj op log`) with instantaneous 1-click undo/redo for any VCS action, and powerful revset queries for custom commit filtering.
86. **Fossil SCM Integration (Embedded SQLite-Native Version Control):**
    - Native support for Fossil SCM—the zero-dependency, ultra-reliable distributed VCS engineered by D. Richard Hipp (creator of SQLite).
    - Entire project history, nested tickets, wiki, and lab technotes live in a single portable SQLite file (`.fossil`) alongside the project files.
    - Ideal for standalone, air-gapped embedded projects and lab benches where having self-contained revision history and issue tracking with zero daemon setup is essential.
87. **Sapling (`sl`) & Mercurial (`hg`) Engine Support:**
    - Seamless support for Meta's Sapling (`sl`) and Mercurial (`hg`).
    - Interactive "smartlog" visualization rendering stacked diffs, dependent branches, and remote bookmarks cleanly.
    - Native support for large-file management extensions (`hg-largefiles` and `sl lfs`), preventing repository bloat when managing large firmware binaries and datasheets.
88. **Subversion (SVN) & Perforce Helix Core (`p4`) Binary Asset & Exclusive File Locking:**
    - Enterprise-grade support for SVN and Perforce Helix Core (`p4`), the industry standards for managing massive binary hardware assets (3D CAD `.step`, `.sldprt`, `.blend`, `.stl`, and KiCad/Altium PCB layouts) that cannot be cleanly merged by line-based merge tools.
    - Integrated exclusive checkout and file locking controls (`svn lock`, `p4 edit`), preventing team collisions on shared hardware models.
    - Visual lock indicators in the file explorer and column ribbon headers showing real-time lock owners and checkout status.
89. **Unified Multi-VCS Abstraction Layer & Coordinated Multi-Commit:**
    - A single, consistent UI providing a unified commit graph, branch switcher (`Ctrl+B`), and visual diff viewer regardless of which underlying VCS backend manages a file or subfolder.
    - **Coordinated Multi-Commit / Snapshot:** 1-click command creating synchronized, atomic checkpoints across all active VCS backends (e.g., simultaneously committing firmware to Git, locking/submitting 3D models to SVN/Perforce, and recording lab notes to Fossil).
90. **Visual 3D CAD & Schematic Diff Inspector:**
    - Visual side-by-side and color-coded overlay comparisons for 3D CAD models (showing added geometry in green, deleted in red, and modified in amber across revisions).
    - Visual layer diffing for KiCad schematics (`.kicad_sch`) and PCB gerbers (`.kicad_pcb`), pinpointing routing and trace modifications across historical commits.

### 3.11. Remote Lab: SSH, SFTP Browser & Encrypted SSH Key Vault
91. **Remote Target Manager:** Quick-connect profile list for lab machines: Raspberry Pis, 3D printer hosts, Home Assistant nodes, and remote VPS instances.
92. **Embedded SSH Terminal Panes:** Interactive SSH terminal panes running directly on the horizontal ribbon.
93. **SFTP Remote Explorer & Live Editing:** Remote directory tree with drag-and-drop file transfers and direct in-place editing of remote configs (e.g. `printer.cfg`) in Monaco with automatic background sync.
94. **Encrypted SSH Key Vault:** Secure key storage integrated with the OS Keychain (`libsecret` on Linux, Apple Keychain on macOS, Credential Manager on Windows) or master AES-256-GCM vault.
95. **Key Generation & Import:** Generate Ed25519 or RSA-4096 keys directly in-app, or import existing keys from `~/.ssh/`.
96. **1-Click Public Key Deployment:** Copy public keys to clipboard or deploy via automated `ssh-copy-id` to remote lab machines.
97. **Per-Host Key Association:** Automatically binds the correct key to specific SSH hosts, SFTP connections, and Git remotes.
98. **SSH Port Forwarding & Tunnel Helper:** Configure local port forwards with one toggle (e.g., forward port `7125` for Klipper API or port `80` for web dashboards).

### 3.12. Parametric CAD & 3D Fabrication Studio (OpenSCAD & Beyond)
99. **Live Parametric 3D Viewport:** Real-time live preview rendering OpenSCAD (`.scad`) models using WebAssembly/native backend.
100. **Interactive Parameter Customizer:** Automatically parses OpenSCAD variables/customizer comments to generate UI sliders, dropdowns, and toggles in a side panel.
101. **Measurement Calipers & Inspection Tools:** Interactive 3D point-to-point distance measurement, bounding box overlays, and cross-section cut-planes.
102. **Multi-Format 3D Model Viewer:** Native viewer for STL, 3MF, STEP, and OBJ files with wireframe and shading options.
103. **One-Click Slicer Export & Launch:** Export to STL/3MF and trigger external slicers (PrusaSlicer, Bambu Studio, OrcaSlicer, Cura) via hotkey.
104. **Built-in G-Code Previewer:** Visual layer-by-layer G-code toolpath inspection with print time and filament usage estimates.
105. **Print Volume Bounds Checker:** Visual warning if a 3D model exceeds the build dimensions of the configured 3D printer profile.
106. **OpenSCAD Community Library Manager & GitHub Registry:**
    - Integrated library browser and package manager aggregating the official OpenSCAD libraries catalog ([openscad.org/libraries.html](https://openscad.org/libraries.html)), curated GitHub repositories, and custom Git URLs.
    - 1-click search, install, update, and dependency resolution into the project's local `libraries/` directory or global OpenSCAD library path.
    - First-class support for essential community libraries:
      - **General CAD Frameworks:** **BOSL & BOSL2** (Belfry OpenSCAD Library v2), **NopSCADlib** (comprehensive vitamins, fasteners, bearings, steppers, extrusions), **dotSCAD**, **UB.scad**, **BOLTS**, **Functional OpenSCAD**.
      - **Enclosures & Project Boxes:** **YAPP Generator** (Yet Another Parametric PCB Enclosure), **Mark's Enclosure Helper**, snap-fit lids, and PCB standoffs.
      - **Fasteners, Threads & Mechanics:** **Catch'n'Hole** (nut catches and screw countersinks), **threads.scad** (standard ISO/UTS screw threads, augers, lead screws), **LEGO.scad / Technic.scad**, **STEMFIE**.
      - **Rounding & Geometry Tools:** **Round-Anything** (fillets, chamfers, polyrounds), **Smooth Primitives**, **Pathbuilder**, **Altair's 2D Library**.
      - **Workshop Storage:** **Gridfinity Ecosystem** (Gridfinity-Rebuilt, Gridfinity-Extended).
107. **Library Introspection, Code Autocomplete & Hover Docs:**
    - Monaco editor automatically scans and indexes installed OpenSCAD libraries.
    - Typing `include <...>` or `use <...>` enables instant autocomplete for library modules, functions, parameters, and default values.
    - Interactive hover documentation showing module signatures, parameter types, and example snippets directly in the editor.
    - Parameter Customizer automatically populates UI sliders and dropdowns for imported library variables.
108. **Bundled Offline Core Libraries:**
    - Essential standard libraries (BOSL2, NopSCADlib vitamins, Round-Anything, Catch'n'Hole, Gridfinity) are pre-bundled offline for instant zero-install modeling on desktop and mobile without requiring internet access.

### 3.13. Dual-Tier AI Integration & Privacy Firewall
109. **Embedded Local Inference Engine:** In-app local model runner (llama.cpp / WebGPU / ONNX runtime) running entirely within the desktop application, mobile app, or browser without requiring external daemons.
110. **Model Weight & Autocomplete Selector:** Granular dropdown to select active models specifically for inline autocomplete (e.g., Qwen-2.5-Coder 0.5B/1.5B/7B, DeepSeek-Coder, Gemma-2B, StarCoder2, or custom imported GGUF/ONNX weights).
111. **Inline Ghost-Text Autocomplete:** Fast, low-latency offline code and markdown autocompletion with aggressive KV-cache pre-warming.
112. **Response Time Telemetry & Latency Logger:** Real-time metrics tracking time-to-first-token (TTFT), tokens-per-second (TPS), and total round-trip generation latency for every autocomplete query, displayed in a status bar sparkline or benchmark panel.
113. **Hardened Encrypted Response Vault & Bulletproof Key Isolation (Anti-Scraping Defense):**
    - **Threat Model & Anti-Targeting Architecture:** Hackers and scrapers increasingly target developers' machines to harvest proprietary model responses, confidential engineering prompts, and training data from cutting-edge frontier models (Claude, Codex, Antigravity). The response vault is engineered with defense-in-depth to ensure data remains impenetrable even if the host machine or project files are accessed.
    - **Authenticated Strong Encryption at Rest:** Database encrypted at rest using authenticated **ChaCha20-Poly1305** or **AES-256-XTS** with per-record salt, combined with high-ratio **Zstandard (zstd)** compression to minimize storage footprint.
    - **Air-Gapped & Offline Key Isolation:**
      - *Offline Master Key / Physical Token:* Option to store the master decryption key exclusively on an offline removable physical USB key, FIDO2 / YubiKey hardware token (HMAC-SHA1 / PIV / PKCS#11), or purely in user memory via an **Argon2id** memory-hard passphrase (never written to disk or swap).
      - *Isolated VM / MicroVM Enclave Key Daemon:* Option to isolate the cryptographic key store and encryption/decryption routines inside a dedicated, isolated microVM (e.g., Firecracker / QEMU / hypervisor enclave) or hardware enclave (TPM 2.0, Apple Secure Enclave, Android StrongBox). The host application requests decryption of records via a strictly authenticated IPC socket without ever holding the raw master private key in host memory.
    - **Volatile Memory Protection & Zeroization:** All decrypted plaintexts and ephemeral session keys reside in protected, pinned memory regions (`mlock` to prevent paging to swap/hibernation files) and are aggressively scrubbed using Rust's `zeroize` on drop.
    - **Emergency Zeroize Panic Switch:** 1-click or hotkey command to instantly zeroize all decryption keys in memory and lock the vault, requiring physical offline key re-insertion or passphrase re-entry.
    - **Strict Data Sovereignty:** Zero telemetry, zero external network transmission, and configurable auto-purge retention policies (e.g., 24h, 7 days, 30 days, or on-demand shredding).
114. **Local Quick Utility Transformations:** Convert raw text to BOM tables, decode resistor color codes, fix syntax errors, and generate commit messages.
115. **Privacy Firewall & Context Boundary Modal:** Granular configuration modal defining what data can touch the local model (restrict to line, block, active file, or open files).
116. **Sensitive File Masking & Blacklists:** Automatic exclusion patterns preventing sensitive files (`.env`, private keys, API secrets, password notes) from ever entering the AI context.
117. **Live AI Payload Inspector:** Real-time inspector window showing the exact token payload and context window sent to the model.
118. **Subscription Cloud AI Chat Panel:** Dedicated conversational side-panel connecting to user subscriptions (Claude Code, OpenAI Codex, Antigravity/Gemini).
119. **Context Attachment Chips:** Tag items explicitly into AI chat queries (`@file`, `@cad-model`, `@bom`, `@terminal`, `@git-diff`, `@schematic`).
120. **Interactive Inline Diff Reviewer:** Cloud AI proposed code edits appear as side-by-side or inline diffs with "Accept", "Reject", or "Edit" controls.
121. **Multi-Subscription Pool & Automatic AI Account / Provider Failover:**
    - **Multi-Account Credential Vault:** Add and manage multiple AI subscription accounts and API keys across providers (e.g., multiple Claude Pro/Team seats, multiple OpenAI/Codex accounts, Google Antigravity/Gemini keys, DeepSeek, OpenRouter, and custom endpoint pools).
    - **Live Quota & Rate-Limit Telemetry:** Continuous real-time tracking of subscription utilization, rate-limit headers (`x-ratelimit-remaining`, `retry-after`), token burn rates, and daily/monthly quota ceilings per account.
    - **Seamless Zero-Drop Failover Engine:** When an active subscription exhausts its usage allowance, hits a 429 rate limit, or triggers a billing quota cap, Maker's Notebook automatically and invisibly reroutes the active prompt/agent turn to the next prioritized standby account or secondary provider with zero dropped context and zero turn disruption.
    - **Intelligent Tiered Fallback Matrix:** User-configurable priority hierarchy (e.g., `Primary Claude Pro Account A` -> `Backup Claude Pro Account B` -> `Codex Subscription` -> `Antigravity` -> `High-Speed Offline Local Model`).
    - **Automatic Account Cooldown & Recovery Scheduler:** Automatically puts quota-depleted accounts into a timed cooldown based on vendor reset headers (e.g. "Quota resets at 3:00 PM") and silently returns them to the active routing pool once limits replenish.
122. **Dual Human & AI Work Environments (Synchronized Sandboxes & Worktrees):**
    - AI agents operate in isolated, independent work environments (ephemeral Git worktrees or isolated sub-workspace sandboxes) so background agents never disrupt the human maker's active cursor, typing flow, or open files.
    - Synchronized live diff monitor and merge inspector on the horizontal ribbon: review AI agent changes, CAD parameter tweaks, or firmware patches side-by-side with 1-click merge, reject, or partial cherry-pick.
123. **Non-Intrusive & Optional AI Metadata & Tagging Layer:**
    - AI agents can auto-generate semantic tags, version notes, file summaries, and changelog annotations stored in clean sidecar files (`.maker/ai/`) or metadata overlays.
    - **Strict User Opt-Out & Toggleable Visibility:** If the user prefers a clean workspace without AI annotations, AI tags and notes can be toggled invisible or completely disabled with one switch (`ai_metadata: false`), keeping files 100% human-authored and pristine.

### 3.14. Host Terminal, USB Serial Lab & Hardware Instruments
124. **Embedded Host PTY Terminal:** Embedded terminal emulator (`xterm.js`) supporting native host shells (`bash`, `zsh`, `powershell`) with tabs and splits.
125. **Native USB Serial Monitor:** Serial communication with baud rate selector, DTR/RTS toggles, line ending choices, and timestamped logging (with WebSerial fallback on browser).
126. **Multi-Channel Real-Time Serial Plotter:** Live 2D graphs plotting streaming sensor values (temperature, accelerometer, ADC) with zoom and pause controls.
127. **Data Logger & CSV Export:** Stream serial telemetry directly into CSV files or timestamped markdown tables in project notes.
128. **Logic Analyzer Visualizer (Sigrok / PulseView bridge):** Embedded visualizer for digital signal captures from low-cost USB logic analyzers.
129. **Bus Packet Sniffer (I2C / SPI / UART / CAN):** Protocol decoder displaying decoded bus packets, device addresses, and ACK/NACK status frames.
130. **Oscilloscope Bridge:** Interface for popular DIY and benchtop USB oscilloscopes to capture and embed waveform screenshots directly into lab notes.
131. **USB Power Delivery & Current Profiler:** Monitor voltage/current draw over time from supported smart power supplies and USB meters.

### 3.15. Material & Hardware Stockroom Inventory (BOM Engine)
132. **Digital Component Stockroom:** Database for electronic components, fasteners, and fabrication materials.
133. **Fastener Catalog:** Metric/Imperial specs (M2, M3, M4 socket heads, nuts, heat-set inserts, washers) with thread pitch and length filters.
134. **Filament & Resin Spool Manager:** Track filament types (PLA, PETG, TPU, ABS, CF-Nylon), brand, color, remaining spool weight, and optimal print temperatures.
135. **Electronics & Microcontroller Catalog:** Microcontrollers, ICs, passives, sensors, and breakout boards with pin counts, package types, and operating voltages.
136. **Dynamic Project BOM (Bill of Materials) Engine:** Link inventory items directly into markdown project notes using `@part-sku` with automated total build cost calculations.
137. **Stock Allocation & Deduction:** Automatically reserve or deduct parts when a project transitions from `Prototype` to `Built`.
138. **Distributor Reorder Links:** One-click search and reorder links for DigiKey, Mouser, Adafruit, SparkFun, AliExpress, and McMaster-Carr.
139. **Physical Bin Indexer (Gridfinity Support):** Map components to physical storage drawer locations (e.g., `Rack A -> Drawer 2 -> Bin 4`).
140. **Camera QR & Barcode Scanner (Mobile & Desktop):** Scan physical bin labels directly using your smartphone camera or USB webcam for instant stock lookup and deduction.

### 3.16. Maker Tools & Lab Bench Helpers
141. **Interactive Electronic Calculators:** Built-in interactive calculators for Ohm's law, voltage dividers, LED current-limiting resistors, and battery life estimation.
142. **Stepper Motor & 3D Printer Calculator:** Compute steps/mm based on belt pitch, pulley tooth count, lead-screw pitch, and microstepping settings.
143. **PCB Trace Width & Current Capacity Calculator:** Calculate internal/external copper trace dimensions based on IPC-2152 standards.
144. **RF & Antenna Length Calculator:** Quick calculations for quarter-wave and dipole antenna lengths for 433MHz, 868MHz, 915MHz, and 2.4GHz Wi-Fi.
145. **Interactive MCU Pinout Explorer:** Visual pinout cheatsheets for ESP32-S3, RP2040, Arduino Nano, and STM32 with searchable pin functions (PWM, ADC, I2C, SPI).
146. **Datasheet PDF Quick-Annotator:** Built-in PDF reader with text search, pin diagram bookmarking, and snippet clipping into notes.
147. **KiCad Schematic & PCB Viewer:** Native read-only preview of KiCad schematics (`.kicad_sch`) and PCB layouts (`.kicad_pcb`) with interactive BOM highlighting.
148. **3D Printer Telemetry Bar:** Live MQTT/Moonraker status widget in the application header showing nozzle/bed temperatures, print progress percentage, and webcam snapshot.

### 3.17. Interactive Computational Notebooks & Dynamic Lab Dashboards (Jupyter & Observable Style)
149. **Executable Computational Code Blocks in Markdown Notes:**
    - Embed executable computational code blocks directly inside standard Markdown documents with interactive language tags (````python {run}````, ````js {run}````, ````lua {run}````, ````bash {run}````).
    - In-gutter 1-click execution button (`Shift+Enter`), execution order badges (`[1]`, `[2]`), execution timer (e.g. `12ms`), and "Run All Below" controls.
    - Persistent stateful execution kernels where variables, functions, and imports persist across cells within the same notebook document.
150. **Dynamic UI Widget Bindings (Reactive Sliders, Toggles, Knobs & Selectors):**
    - Markdown-native reactive widgets embedded via inline tags (e.g., `@slider(min=0, max=255, step=1, var="pwm_duty")`, `@toggle(var="relay_pin_12")`, `@dropdown(options=["9600", "115200"], var="baud_rate")`, `@knob(var="frequency_hz")`).
    - Moving a slider or toggling a switch immediately injects new values into the notebook kernel, re-computing formulas and updating live serial outputs or charts with zero UI hitching.
151. **Rich Computational Outputs & Interactive Scientific Plots:**
    - Native cell output rendering for interactive 2D/3D charts (via Plotly, Vega-Lite, and Apache ECharts), auto-paginated interactive data tables (DataFrames), audio spectrum visualizers, and rendered LaTeX equations.
    - Export rendered plots directly to SVG, PNG, or embed them into project build documentation with one click.
152. **Dynamic Dashboard Grid Layout Mode:**
    - Switch any markdown notebook into a responsive dashboard grid view with 1-click (`Super+D`).
    - Cells, markdown blocks, and output widgets automatically tile into customizable, resizable card tiles (gauges, metric cards, status LED lamps, toggle switchboards, and line charts).
    - Allows makers to rapidly construct bespoke test-jig cockpits, battery cycle monitors, or lab sensor dashboards without writing boilerplate web code.
153. **Embedded HTTP & API Request Runner (Postman/cURL Style):**
    - First-class API request blocks inside markdown (HTTP/REST, WebSocket, SSE, and GraphQL) with full header, query parameter, and payload customization.
    - Send requests directly to local lab devices (e.g., ESP32 REST servers, Klipper Moonraker API, Home Assistant endpoints) or external cloud APIs.
    - Real-time response inspection (status code, latency, headers, body formatting) with the ability to pipe response JSON payloads directly into downstream Python or JavaScript notebook variables.
154. **Reactive Graph Execution vs. Linear Step-by-Step Execution:**
    - Support for two distinct execution paradigms selectable per notebook:
      - *Reactive Graph Mode (Observable / Marimo style):* A Directed Acyclic Graph (DAG) traces variable dependencies. Editing an upstream variable or slider automatically cascades execution only to affected downstream cells.
      - *Linear State Mode (Jupyter style):* Traditional linear top-to-bottom step execution with manual cell control and kernel state restart capabilities.

### 3.18. Visual Flow Logic Editor & Automation Engine (Node-RED & n8n Style)
155. **Infinite Visual Automation Flow Canvas (Node-RED / n8n Style):**
    - Dedicated visual node-graph canvas pane embedded directly in the horizontal ribbon window manager.
    - Drag-and-drop nodes connected by animated Bezier curve wires showing live data packet pulses as messages flow between nodes.
    - Palette categories: *Triggers*, *Logic & Gates*, *Interpreters*, *Hardware & Serial*, *Network & API*, *File I/O*, *AI Prompts*, *UI & Notifications*, and *Custom Sub-Flows*.
156. **Universal Event Bus & Deep Trigger Matrix (Full Program Lifecycle Automation):**
    - Program-wide event bus allowing visual flows or automation scripts to fire triggers from almost any event inside Maker's Notebook:
      - **Document & File Lifecycle:** `on_file_save`, `on_file_edit` (debounced or per-keystroke), `on_file_open`, `on_file_close`, `on_file_create`, `on_file_delete`.
      - **Workspace & Window Focus:** `on_window_focus`, `on_window_blur` (gain/lose application focus), `on_column_focus`, `on_desktop_switch`, `on_app_idle_timeout`.
      - **Hardware & Bus Events:** `on_serial_data` (regex / byte sequence match), `on_serial_connect`, `on_serial_disconnect`, `on_mqtt_topic_receive`, `on_ble_advertisement`.
      - **Fabrication & Lab Events:** `on_print_started`, `on_print_finished`, `on_print_paused`, `on_layer_change`, `on_bed_temp_reached`.
      - **Toolchain & Build Events:** `on_compile_start`, `on_compile_success`, `on_compile_error`, `on_flash_success`, `on_flash_fail`.
      - **Version Control Events:** `on_git_commit`, `on_git_push`, `on_branch_switch`, `on_tag_created`.
      - **Time & Webhook Events:** Interval timers (`every 5s`), cron schedules (`0 8 * * *`), incoming local webhook listener (`http://localhost:port/webhook/...`), and global keyboard shortcuts.
157. **Comprehensive Notebook & Lab Bench Automation API:**
    - Automation nodes and scripts have full programmatic control over Maker's Notebook functionality:
      - Open, close, navigate, and resize ribbon columns or switch virtual desktops.
      - Programmatically create, edit, transclude, or append log entries to Markdown notes and BOM tables.
      - Adjust OpenSCAD parametric variables and trigger background headless rendering.
      - Dispatch G-code or 3MF print files directly to 3D printers via Moonraker/OctoPrint/Bambu protocols.
      - Trigger microcontroller firmware compilation and flashing via `arduino-cli` or PlatformIO.
      - Send desktop notifications, chime sound effects, or trigger external shell commands.
158. **Multi-Language Embedded Script Interpreters:**
    - Built-in, zero-dependency sandboxed code execution nodes supporting four native interpreters:
      - **Python Interpreter:** Native Python environment via local virtualenv integration, with WebAssembly **Pyodide** fallback for isolated, zero-setup execution on mobile and browser.
      - **JavaScript / TypeScript Interpreter:** High-speed V8 / Deno core engine for desktop, coupled with an ultra-lightweight **QuickJS** sandboxed evaluator for instant event handling.
      - **Lua Interpreter:** High-performance, zero-overhead embedded **Lua 5.4 / LuaJIT** via Rust `mlua` for sub-millisecond automation scripts and tight loops.
      - **POSIX Shell & CLI Bridge:** Sandboxed command node for executing local bash, zsh, or powershell scripts with streaming stdout/stderr parsing.
159. **Visual Flow Debugger, Payload Peeking & Wire Breakpoints:**
    - Interactive inspect bubbles attached to wires showing real-time message payloads as structured JSON or raw bytes.
    - Per-node execution diagnostics: latency metrics (microseconds/milliseconds), invocation counter, error traces, and pause-on-wire breakpoints for step-by-step logic tracing.
160. **Sub-Flows & Modular Reusable Automation Libraries:**
    - Group complex node networks into clean, reusable single-block "Sub-Flow" components with configurable input/output pins.
    - Community library sharing: export and import flow recipes as human-readable JSON/YAML files stored in the project's `flows/` directory or embedded in markdown documents (````flow ... ````).

### 3.19. Universal File Engine, Archive Inspector & Document Cleanup Workbench
161. **Universal File Preview & Magic-Byte Signature Routing:** Sniffs file magic bytes to accurately detect and preview file formats even if extensions are missing or altered.
162. **In-Place Virtual Archive Inspector:** Mount and explore compressed archives (`.zip`, `.tar`, `.tar.gz`, `.tar.zst`, `.tar.bz2`, `.tar.xz`, `.7z`, `.rar`, `.gz`, `.zst`, `.bz2`, `.xz`) virtually without extracting to disk.
163. **Interactive Hex Grid & Binary Inspector:** Hex viewer with address offsets, hex columns, ASCII/UTF-8 sidebar, variable type inspector (`uint8`..`float64`), Shannon entropy graphs, and binary diffing.
164. **High-Performance Virtualized Structured Data Grid:** Rapid virtualized grid viewer for `.csv`, `.tsv`, `.parquet`, `.json`, `.jsonl`, `.yaml`, `.toml`, `.xml`, and `.kdl` with multi-column sorting and regex filtering.
165. **Universal Character Encoding Auto-Detection:** Backed by ICU/`encoding_rs` detecting UTF-8, UTF-16, Latin1, Windows-1252, Shift-JIS, GBK, etc., with manual override dropdown.
166. **Non-Destructive Byte Order Mark (BOM) Management:** Automatically detects, preserves, or strips UTF-8 and UTF-16 BOMs to prevent compiler/script errors.
167. **Line Ending Detection & 1-Click Normalization:** Status bar indicator (`LF`, `CRLF`, `CR`) with 1-click conversion and `.gitattributes` auto-enforcement.
168. **Trojan Source & Malicious Unicode Security Scanner:** Detects and flags zero-width spaces (`\u200B`), non-breaking spaces, Cyrillic homoglyphs, and bi-directional Unicode override attacks (`\u202E`, `\u2066`).
169. **Universal Tree-Sitter & Monaco Syntax Highlighting:** 100+ language grammars spanning embedded C/C++, Rust, Assembly (ARM, RISC-V, AVR), OpenSCAD, KiCad S-expressions, G-code, Klipper `printer.cfg`, DeviceTree, Python, Lua, Shell, and SCPI.
170. **Document & Code Prettifiers / Formatters:** Prettier, clang-format, rustfmt, ruff/black, and shfmt integration with 1-click "Format Document" (`Shift+Alt+F`).
171. **Whitespace Sanitization & Cleanup:** Trims trailing whitespace, converts tabs to spaces or spaces to tabs, and collapses multiple blank lines.
172. **Log Sanitization & ANSI Escape Sequence Stripper:** 1-click scrubber removing ANSI color codes, VT100 control sequences, and carriage returns (`\r`) from raw serial and terminal logs.
173. **Data & Line Manipulation Tools:** Alphabetical/numerical line sorting, deduplication, regex line filtering, text wrap/unwrap, and table format conversions (CSV <-> TSV <-> Markdown <-> JSON).
174. **Case Conversion Utilities:** Instant case transformation across camelCase, snake_case, kebab-case, PascalCase, CONSTANT_CASE, and Title Case.
175. **Forensic Encoders, Decoders & Radix Tools:** Base64, Hex, URL, and HTML entity converters, endianness byte-swapper (16/32/64-bit), and live Binary/Octal/Decimal/Hex radix calculator.
176. **Cryptographic Checksums & Regex Extraction Workbench:** Instant MD5, SHA-1, SHA-256, CRC32, BLAKE3 checksum generator with vendor hash verifier, paired with a live regex testing and batch token extraction workbench.

### 3.20. Project Configuration Engine & Settings Studio (`.maker/config.json`)
177. **Master Project Configuration (`.maker/config.json`):** Self-contained JSON project configuration controlling model selection, compiler backends, hardware baud rates, and CAD slicer paths without global settings bleed.
178. **Per-Project AI Model Selector:** Specify which model to use for ghost-text inline completions (`local:qwen-2.5-coder-1.5b`, `cloud:claude-3-5-haiku`, or `disabled`) and chat reasoning (`claude-3-7-sonnet`, `gemini-2.5-pro`, `gpt-4o`, `deepseek-r1`).
179. **Context Boundary Whitelist & Blacklist:** Explicit project-level file globs whitelisting source/CAD files while blacklisting secrets, `.env`, and private credentials from ever touching model contexts.
180. **Multi-Toolchain & Compiler Backend Selector ("If Any"):** Select active build systems per project (`none`, `arduino-cli`, `platformio`, `cmake`, `make`, `cargo`, `custom_script`) or toggle compilers off entirely for pure CAD/notes builds.
181. **Microcontroller Target Architecture & Board FQBN:** Configure target board FQBN (`esp32:esp32:esp32s3`, `rp2040:rp2040:pico`), custom preprocessor defines, and flash tool (`esptool`, `probe-rs`, `picotool`, `openocd`).
182. **Custom Build & Flash Script Runners:** Execute bespoke shell scripts for proprietary hardware builds with regex-based syntax error line parsing.
183. **Project CAD & Slicer Machine Profile:** Specify OpenSCAD Manifold multi-threading settings, external slicer binary path, build volume bounds `[x,y,z]`, and nozzle diameter per project.
184. **Hardware Lab & Default Serial Profile:** Set default USB serial device, baud rate (`115200`), DTR/RTS reset line behavior, and registered SCPI lab equipment.
185. **Interactive Project Settings Studio UI (`Ctrl+,`):** Tabbed graphical configuration wizard with live environment detection (`✓ arduino-cli detected`, `✓ arm-none-eabi-gcc detected`, `✓ OrcaSlicer detected`) and 1-click install suggestions.
186. **Version-Controlled Project Portability:** Pure JSON schema enabling team members and CI pipelines to clone repositories and inherit identical toolchains and build rules immediately.

---

## 4. Phased Development Roadmap

### Phase 1: Core Shell, Zero-Latency Window Manager & File Engine
- [ ] Application architecture setup (Tauri 2.0 desktop wrapper with native Rust bridges).
- [ ] **Scrollable Tiling Window Manager (Niri/MangoWC style):**
  - [ ] High-performance horizontal ribbon layout engine (<8ms input latency, 60fps pan).
  - [ ] Smooth two-finger trackpad, mouse wheel, and touch gesture panning.
  - [ ] Vertical column splitting for stacked sub-panes.
  - [ ] Column fullscreen expansion (`Super+F`) and drag-to-reorder.
  - [ ] Multi-project Virtual Desktops with independent ribbon scroll states and hotkey switching (`Super+1..9`).
- [ ] Central Project Dashboard (project creation, recent files, template selection).
- [ ] Local filesystem storage engine with safe file watcher (standard raw file access).
- [ ] **Selective Encryption & Encrypted VHD Container Support:**
  - [ ] Per-note/per-file selective encryption lock with `#encrypted` frontmatter.
  - [ ] Encrypted Virtual Hard Disk (VHD / LUKS container) volume creation, mounting, and auto-lock on inactivity.
- [ ] **Cross-Project File Browser, Omnisearch & Backup Management:**
  - [ ] Universal cross-project search bar (`Ctrl+Shift+F`) with SQLite FTS5 / Rust indexing.
  - [ ] Global file tree across all project virtual desktops.
  - [ ] Dedicated Backup & Snapshot Manager with `.tar.zst` export and point-in-time recovery.
- [ ] Default debounced auto-save mechanism with atomic write protections.
- [ ] Snapshot micro-versioning engine (local delta history with visual time-machine slider).
- [ ] Markdown editor core with split-window source/preview and synchronized scroll.

### Phase 2: Visual Workspaces: Markdown Mindmaps & Kanban
- [ ] **Markdown-Native Mindmap Engine:**
  - [ ] Parser/generator converting Markdown bullet lists & headings to visual node tree.
  - [ ] Interactive canvas with zoom, pan, node drag-and-drop, and branch folding.
  - [ ] Real-time bi-directional sync with underlying `.md` file.
  - [ ] Node styling, wiki-links, SKU tags, and vector SVG/PNG export.
- [ ] **Markdown-Native Kanban Boards:**
  - [ ] Headings-to-columns (`## Backlog`, `## In Progress`, `## Done`) and task card parser.
  - [ ] Drag-and-drop card UI with reordering and column transfers.
  - [ ] Card metadata chips (due dates, priority, sub-task checklists, `@part` tags).
  - [ ] 1-click toggle between Kanban board and raw Markdown editor.
  - [ ] Multi-project global task aggregator on virtual desktops.

### Phase 3: Intelligent AI-Augmented Templating Engine
- [ ] Template parser with Jinja/Handlebars syntax for variables (`{{ project.name }}`).
- [ ] Interactive input form generator (`{{ input.field | prompt(...) }}`).
- [ ] Multi-file reading & transclusion helpers (`{{ file.read("src/main.cpp") }}`).
- [ ] Embedded AI prompt execution engine (`{{ ai.prompt("prompt text", engine="local"|"cloud") }}`).
- [ ] Built-in templates: Firmware script docs, hardware test report, Git changelog, and BOM compiler.
- [ ] Live template playground with token cost estimation and dry-run preview.

### Phase 4: Universal Transfer Hub, Wireless MCU OTA & Slicer Ingest
- [ ] Central transfer queue UI with active, completed, and failed tasks.
- [ ] Wireless microcontroller OTA flashing runner (ESP32 ArduinoOTA / ElegantOTA, Pico W).
- [ ] Chunked HTTP/HTTPS downloader with pause/resume and SHA256 checksums for toolchains and datasheets.
- [ ] SFTP background upload/download queue with auto-retry, conflict resolution, and remote config sync.
- [ ] Slicer handoff helper (`Ctrl+Shift+S`) and Slicer G-code/3MF output watcher with metadata extraction.
- [ ] 3D printer telemetry listener, automated print-finish webcam snapshot capture to `build_log.md`, and Spoolman inventory auto-deduction.
- [ ] Optional pre-sliced calibration G-code re-run dispatch (fallback mode).

### Phase 5: Embedded Code Studio & Arduino Toolchain
- [ ] Monaco code editor integration with multi-language syntax highlighting and keybindings.
- [ ] **First-Class Arduino Integration:**
  - [ ] `arduino-cli` binary detection and embedded runner.
  - [ ] Board & Port selector UI with automatic hardware detection.
  - [ ] Board Manager & Library Manager index search and installer.
  - [ ] One-click Verify & Upload workflow.
  - [ ] Smart upload serial port lock/release handoff.
- [ ] Clangd C/C++ LSP integration for embedded navigation and error diagnostics.
- [ ] PlatformIO project detection and task runner.
- [ ] Embedded host PTY terminal with multi-tab / split pane support.
- [ ] Compiled binary and disassembly inspector (`.hex`, `.bin`, `.elf`).

### Phase 6: Multi-VCS Hub & Remote Lab Connectivity
- [ ] **Multi-VCS Repository & Architecture Engine:**
  - [ ] Git repository core with visual branching graph, staging, stashing, and commit history.
  - [ ] Jujutsu (`jj`) next-gen engine integration with auto working-copy commits, operation log (`jj op log`), and undo/redo.
  - [ ] Fossil SCM single-file SQLite database support (`.fossil`) with integrated wiki and bug tracking.
  - [ ] Sapling (`sl`) and Mercurial (`hg`) smartlog visualization and stacked diffs.
  - [ ] Subversion (SVN) & Perforce Helix Core (`p4`) binary asset management with exclusive file locking (`svn lock` / `p4 edit`).
  - [ ] Simultaneous multi-VCS project routing: assign distinct VCS backends to specific project folders (code -> Git/jj, CAD -> SVN/P4, docs -> Fossil).
  - [ ] Coordinated multi-VCS synchronized commit checkpoint ("Commit All Systems").
  - [ ] Visual 3D CAD model diffs (color-coded volume overlays) and KiCad schematic/PCB visual layer diffs.
  - [ ] Fast branch switcher (`Ctrl+B`) and side-by-side diff inspector across all supported systems.
  - [ ] AI-assisted commit message generator.
- [ ] **Remote Lab (SSH & SFTP):**
  - [ ] Remote host connection manager with auto-reconnect.
  - [ ] Integrated SSH terminal panes embedded in the ribbon.
  - [ ] SFTP remote file browser with transparent live editing in Monaco.
  - [ ] SSH Port forwarding tunnel configuration (Klipper, OctoPrint, Node-RED).
- [ ] **Encrypted SSH Key Vault:**
  - [ ] OS keychain / encrypted master key store integration.
  - [ ] Ed25519/RSA key generator and key importer.
  - [ ] 1-click "Copy Public Key" and `ssh-copy-id` deployment helper.
  - [ ] Per-host and per-git remote key association.

### Phase 7: Parametric CAD Live Preview (OpenSCAD & 3D Engine)
- [ ] 3D WebGL/WebGPU Three.js viewport integration (60fps, orbit controls, shading modes, grid plane).
- [ ] Multi-threaded OpenSCAD WebAssembly / worker rendering pipeline for `.scad` files.
- [ ] Parameter Customizer panel (automatic extraction of SCAD variables into UI widgets).
- [ ] **OpenSCAD Library Manager & Community Registry:**
  - [ ] Browser and installer for official OpenSCAD libraries catalog ([openscad.org/libraries.html](https://openscad.org/libraries.html)) and GitHub repos.
  - [ ] Pre-bundled offline core libraries (BOSL2, NopSCADlib, Round-Anything, Catch'n'Hole, Gridfinity).
  - [ ] Monaco LSP module introspection, autocomplete, and hover documentation.
- [ ] 3D model loaders for STL, 3MF, STEP, and OBJ with wireframe and measurement calipers.
- [ ] One-click slicer export actions (PrusaSlicer, Bambu Studio, OrcaSlicer, Cura).
- [ ] Layer-by-layer G-code toolpath visualizer and print volume bounds checker.

### Phase 8: Dual-Tier AI (Sub-50ms Local In-App Engine & Cloud AI Hub)
- [ ] In-app local model inference runtime with KV-cache pre-warming (llama.cpp native / WebGPU).
- [ ] User model selector for inline autocomplete (compact GGUF/ONNX weights).
- [ ] Real-time response time metrics logger (Time-To-First-Token, tokens/sec, round-trip latency).
- [ ] **Hardened Encrypted Response Vault & Key Isolation:**
  - [ ] ChaCha20-Poly1305 / AES-256-XTS authenticated encryption with Zstandard compression.
  - [ ] Air-gapped / offline master key storage (removable USB key, FIDO2/YubiKey, Argon2id passphrase).
  - [ ] Isolated MicroVM / Enclave key daemon (Firecracker / TPM 2.0 / Apple Secure Enclave / Android StrongBox).
  - [ ] Memory locking (`mlock`), zeroization on drop (`zeroize`), and emergency zeroize panic switch.
  - [ ] Searchable encrypted history log and automatic retention/shredding policies.
- [ ] Sub-50ms ghost-text code and markdown autocompletion.
- [ ] Model management UI: download, select, and benchmark local GGUF/ONNX weights.
- [ ] Privacy & Data Context Firewall modal (context radius, token budget, exclusion patterns, inspection log).
- [ ] Sensitive file blacklist engine (`.env`, SSH keys, password notes).
- [ ] AI Chat panel supporting subscription APIs (Claude Code, OpenAI Codex, Antigravity/Gemini).
- [ ] **Multi-Subscription Account Pool & Automatic Usage Failover Engine:**
  - [ ] Multi-account credential pool management across providers (Claude, OpenAI, Antigravity, OpenRouter).
  - [ ] Real-time quota, token burn, and rate-limit header tracking (`429` / remaining quota detection).
  - [ ] Automatic zero-disruption account failover and tiered fallback priority matrix.
  - [ ] Cooldown timer and automatic account re-activation on quota window reset.
- [ ] Context attachment badges (`@file`, `@terminal`, `@part`, `@git-diff`, `@kanban`, `@schematic`) and inline diff applier.
- [ ] **Dual Human & AI Work Environments & Metadata Layer:**
  - [ ] Ephemeral worktree / sandbox isolation for background AI agents.
  - [ ] Synchronized side-by-side diff monitor and merge inspector on the ribbon.
  - [ ] Optional non-intrusive AI metadata sidecars (`.maker/ai/`) with 1-click hide/disable toggle.

### Phase 9: Material & Hardware Inventory Management
- [ ] Inventory database schema (SQLite/local JSON) for components, fasteners, and materials.
- [ ] Stockroom visual dashboard (category tree, search, filter, stock thresholds).
- [ ] Fastener specs and filament spool tracking module.
- [ ] Dynamic Project BOM component: link parts to markdown notes, calculate build cost, track reserves.
- [ ] Mobile camera barcode & QR code scanner integration (Gridfinity bin lookup).
- [ ] Parts vendor export (CSV / copyable BOM for DigiKey/Mouser cart import).

### Phase 10: Hardware Lab Bench & Test Instruments
- [ ] Native USB Serial monitor with auto-baud detection, line ending control, and timestamping (WebSerial for browser).
- [ ] Real-time multi-channel Serial Plotter for sensor streaming and diagnostics.
- [ ] Logic analyzer viewer (Sigrok / PulseView integration).
- [ ] Bus packet sniffer for I2C, SPI, UART, and CAN protocols.
- [ ] Oscilloscope waveform capture bridge and USB power profiler.
- [ ] Built-in interactive maker calculators (Ohm's law, voltage dividers, steps/mm, LED resistors, trace width, RF antenna).
- [ ] Interactive MCU pinout overlays and embedded PDF datasheet reader.
- [ ] KiCad schematic and PCB layout viewer with interactive BOM cross-probing.
- [ ] 3D printer telemetry status widget (Moonraker / OctoPrint / Bambu MQTT).

### Phase 11: Native Android, Universal PWA & Optional Server Container / Sync
- [ ] **Native Mobile Standalone App (Android):**
  - [ ] Tauri 2.0 Android (APK) build with direct USB OTG serial port access.
  - [ ] Touchscreen responsive horizontal ribbon navigation and bottom-sheet controls.
  - [ ] Mobile camera barcode/QR scanner for workshop bin inventory management.
  - [ ] 100% offline local SQLite / Markdown filesystem cache.
- [ ] **Universal Installable Progressive Web App (PWA for All Systems):**
  - [ ] Zero-friction installable PWA for any device, desktop, or mobile browser ("Add to Home Screen" / "Install App").
  - [ ] Full Service Worker asset caching and Origin Private File System (OPFS) for 100% offline operation without any app store gatekeeping.
  - [ ] Touch-first ribbon gestures and camera barcode scanning via WebRTC `getUserMedia`.
- [ ] **Optional Server / Sealed Container Setup:**
  - [ ] Lightweight sealed Docker container (`linux/amd64`, `linux/arm64` for Raspberry Pi).
  - [ ] Ultra-low RAM footprint (~25MB) Rust web server serving PWA client over HTTP/HTTPS.
  - [ ] WebSerial / WebUSB shims and remote serial proxying.
  - [ ] Multi-user auth & role-based access control.
- [ ] **Optimistic Local-First Sync Daemon:**
  - [ ] Non-blocking background sync between Desktop, Mobile, and optional Server container with conflict-free delta resolution.

### Phase 12: Computational Notebooks, Interpreters & Visual Automation (Jupyter & Node-RED Engine)
- [ ] **Interactive Computational Notebook Core (Jupyter & Observable Style):**
  - [ ] Markdown-embedded executable code blocks (````python {run}````, ````js {run}````, ````lua {run}````).
  - [ ] Reactive UI widgets (sliders, knobs, toggles, dropdowns) with bi-directional variable binding.
  - [ ] Rich output visualizers (Plotly / Apache ECharts, data tables, KaTeX, SVG renders).
  - [ ] 1-click dynamic dashboard grid mode (`Super+D`) with draggable telemetry cards.
  - [ ] Embedded HTTP & API request block runner (REST, WebSocket, SSE) with payload piping.
  - [ ] Dual execution engine: Reactive DAG dependency mode + Linear state step-by-step mode.
- [ ] **Visual Flow Logic Editor & Automation Engine (Node-RED & n8n Style):**
  - [ ] Canvas-based node-graph editor with smooth Bezier connections and animated data pulses.
  - [ ] Node palette (Triggers, Logic, Hardware, Network, AI, File I/O, Sub-flows).
  - [ ] Universal Event Bus hooking into all program triggers (`on_file_save`, `on_window_focus`, `on_serial_data`, `on_print_finished`, `on_compile_error`, cron/timers).
  - [ ] Full Notebook Automation API (programmatic ribbon navigation, note generation, CAD export, printer dispatch, serial writes).
  - [ ] Multi-language interpreter runtimes: Python (native + Pyodide WASM), JavaScript/TypeScript (Deno/QuickJS), Lua (LuaJIT/mlua), and POSIX Shell bridge.
  - [ ] Visual flow debugger with wire payload peeking, execution latency metrics, and breakpoints.
  - [ ] Declarative JSON/YAML flow storage under `flows/` with Git version control.

---

## 5. Technology Stack Recommendations

| Component | Recommended Technology | Rationale |
| :--- | :--- | :--- |
| **Desktop Framework** | Tauri 2.0 (Rust + Web) | Small binary size (~15MB), low memory footprint, sub-millisecond native Rust speed for serial ports, SSH, transfers & filesystems. |
| **Mobile & Web App** | Tauri 2.0 Android (Native APK) + Universal PWA | Direct native USB/OTG on Android; universal offline PWA running across all platforms without store gatekeeping. |
| **Optional Server / Docker** | Rust (`axum` / `tokio`) Docker container | Ultra-low RAM footprint (~25MB), high concurrency, serves browser frontend with zero external dependencies. |
| **Window Manager** | Custom Virtual Ribbon (Niri-inspired CSS/Canvas) | Implements infinite horizontal strip scrolling with columns and vertical sub-splits for mouse, trackpad, and touch. |
| **UI Framework** | React / Solid.js + Tailwind CSS | Fast rendering for dense toolbars, flexible dockable panels, and rich custom controls. |
| **Templating Engine**| Minijinja (Rust) / Handlebars | Fast, secure sandboxed templating engine supporting custom async filters and functions (`ai.prompt`). |
| **Transfer Engine** | Native Rust async streams (`reqwest`, `ssh2`, `tokio`) | High-throughput chunked transfers, low CPU overhead, pause/resume support. |
| **Visual Mindmap** | Markmap / React Flow / d3-hierarchy | Transforms standard indented markdown lists and headings into interactive, zoomable SVG/canvas mindmaps. |
| **Kanban Engine** | dnd-kit / Pragmatic Drag and Drop | High-performance drag-and-drop card UI reading from and writing to Markdown headings/lists. |
| **Code Editor** | Monaco Editor | Industry standard from VS Code; excellent language server support and diff engines. |
| **Language Server**| Clangd (C/C++) via LSP WebSocket | Fast code navigation, definitions, and errors for embedded firmware. |
| **Arduino Backend** | `arduino-cli` | Official headless CLI for board/library management, compilation, and flashing. |
| **Multi-VCS Engines** | `git2-rs`, `jj-lib` (Jujutsu Rust core), `rusqlite` (Fossil), SVN / P4 CLI wrappers | Unified multi-VCS abstraction supporting concurrent Git, jj, Fossil, Sapling, Mercurial, SVN, and P4 repos in one project. |
| **SSH & SFTP** | `russh` / `ssh2` (Rust) | Native SSH/SFTP client connection, remote terminal PTY, and stream tunnels. |
| **SSH Key Vault** | `keyring-rs` + AES-256-GCM | Encrypted storage tied to OS-level secure credential storage (libsecret/Keychain). |
| **Markdown Engine**| Milkdown / TipTap or CodeMirror 6 | Robust live-preview markdown with split synchronized scrolling and interactive widgets. |
| **3D CAD Viewport** | Three.js / WebGPU + OpenSCAD WASM | Multi-worker background compilation and 60fps rendering without main-thread blocking. |
| **Terminal Core** | xterm.js + portable-pty (Rust) | Standard terminal emulator used in VS Code; robust ANSI/VT100 support. |
| **Hardware Sniffer**| `libsigrok` / WebUSB / WebSerial | Open-source hardware signal capture and bus decoding across native and browser environments. |
| **Local AI Engine** | `llama.cpp` (Rust bindings) / WebGPU (browser/mobile) | Sub-50ms ghost-text completions with KV-cache pre-warming. |
| **Encrypted VHD & Containers** | LUKS / cryptsetup / sparse disk image / VHD | Support for mounting encrypted container volumes as workspace desktops for confidential/NDA hardware projects. |
| **Response Vault Crypto** | ChaCha20-Poly1305 / AES-256-XTS + zstd + Argon2id | Hardened at-rest encryption with offline USB / MicroVM enclave key isolation & memory zeroization. |
| **Database & Sync** | SQLite (via `rusqlite`) + CRDT / Git sync | Optimistic local-first sync with instantaneous local writes and background delta exchange. |
| **Computational Notebooks** | Pyodide (WASM Python) + Native Python venv / Jupyter Kernel protocol | Sub-millisecond cell execution in notes with persistent memory states across cells. |
| **Interactive Plotting** | Apache ECharts / Plotly / Vega-Lite | High-performance interactive 2D/3D telemetry and scientific plotting in notebook outputs. |
| **Visual Flow Canvas** | Svelte Flow / React Flow / custom Canvas DAG engine | Fluid node-graph editing with animated data pulses, wire peeking, and sub-flow nesting. |
| **Embedded Script Interpreters** | QuickJS (JS), `mlua` (Lua 5.4/LuaJIT), Pyodide/PyO3 (Python) | Zero-dependency, lightweight sandboxed script execution for sub-millisecond event automation. |
| **Event Bus & Automation Engine** | Tokio Broadcast Channels + Cross-thread Event Dispatcher (Rust) | Low-latency pub/sub event system unifying file, UI, serial, MQTT, git, and timer triggers. |

---

## 6. Contribution & Next Steps

1. **Review and Refine:** Validate keyboard navigation maps for the scrollable ribbon window manager (`Super+H/L`, column split commands) and fast branch switcher shortcut (`Ctrl+B`).
2. **Prototype Phase 1, 2 & 3:** Set up repository scaffolding, the infinite horizontal ribbon layout, Markdown-native Mindmap/Kanban parsers, and the AI Templating Engine.
3. **Spec Review:** Validate the Local AI privacy firewall schema, `arduino-cli` hooks, printer upload protocols (Moonraker/OctoPrint/Bambu), SSH Vault security model, and optional sealed Docker container specifications.
