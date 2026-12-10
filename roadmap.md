# Maker's Notebook — Product Roadmap & Architecture Specification

> A unified, local-first engineering notebook, CAD studio, and lab control bench for makers, hardware hackers, and embedded systems engineers. Blending the fluid documentation of **Obsidian**, developer ergonomics of **VS Code**, live parametric 3D CAD of **OpenSCAD**, and an intelligent **AI-Augmented Document & Script Templating Engine**, all arranged inside an infinite **scrollable tiling window manager** (Niri/MangoWC style) with dedicated project workspaces, a **Universal Download/Upload Transfer Manager**, remote **SSH/SFTP** lab connectivity, an encrypted **SSH Key Vault**, interactive hardware instruments, native **Markdown Mindmaps & Kanban boards**, and **Universal Cross-Platform Deployment** spanning native Desktop, Mobile (Native Android & Universal PWA), and Self-Hosted Web/Server Docker Containers — engineered from the ground up for **low, benchmarked latency and near-instant responsiveness**.

> [!NOTE]
> **This file is the summary.** [`roadmap-detailed.md`](roadmap-detailed.md) is the **single source of truth** for the engineering specification, protocol contracts, thread/memory models, verified platform constraints (§2.5 there), release milestones, and the authoritative phase checklist. See also [`ui-ux-roadmap.md`](ui-ux-roadmap.md) for UX and [`speed-optimizations-roadmap.md`](speed-optimizations-roadmap.md) for the speed optimization blueprint & shared code audit. If files disagree, the detailed file wins; update this one.
>
> **Status:** specification only — nothing is implemented yet. Revision 2.1 (2026-11-05).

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

**Maker's Notebook** unifies this entire workflow into a single cohesive desktop engineering cockpit and ubiquitous mobile/web experience, built around fourteen core tenets:
1. **Uncompromising, Near-Instant Performance (Zero Latency Mindset):** The primary focus of the entire application is speed. Targets: keystroke-to-screen latency <8ms, instant tab and ribbon pans, sub-50ms local AI ghost-text completions, off-main-thread OpenSCAD/Three.js 60fps viewports, and no main-thread blocking. These are benchmarked budgets (see detailed §2.3, §7.1), not guarantees; mobile budgets are relaxed 2×.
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
8. **Universal Transfer Hub (Download / Upload Manager):** Centralized multi-protocol engine handling G-code uploads to 3D printers, OTA microcontroller updates, SFTP transfers, torrent, datasheet grabs, and background downloads with resume support.
9. **Markdown-Native Visual Intelligence:** Mindmaps and Kanban boards render from and write directly to plain Markdown text files in real time.
10. **Hardware Bench & Lab Instruments:** Integrated logic analyzer viewer, protocol packet sniffer (I2C/SPI/UART), real-time sensor plotter, oscilloscope bridge, and USB power profiler.
11. **Dual-Tier AI (Offline Privacy + Cloud Superpowers):** In-app local model for private, offline autocomplete, code generation, and math (via llama.cpp native or WebGPU on browser/mobile), coupled with API-key cloud LLMs (Anthropic, OpenAI, Google, DeepSeek, OpenRouter) for deep multi-file engineering. Consumer subscriptions are not used as credentials (see §3.13.5 of the detailed spec).
12. **Physical Reality Awareness:** Integrated component inventory, Gridfinity bin locator, camera QR/barcode scanner on mobile, interactive microcontroller pinouts, and live lab calculators.
13. **Interactive Computational Notebooks & Lab Dashboards (Jupyter/Observable Style):** Embed executable computational cells (Python, JS/TS, Lua, Shell) directly into markdown documents with reactive UI widgets (sliders, knobs, toggles), live telemetry charts, dynamic card dashboard grids, and embedded API/HTTP request runners.
14. **Visual Flow Logic & Omnipresent Event-Driven Automation (Node-RED/n8n Style):** Visual node-graph automation canvas with multi-language embedded script interpreters (Python, JS/TS, Lua, POSIX Shell) hooked into a deep application-wide event bus (`on_file_save`, `on_file_edit`, `on_window_focus`, `on_serial_data`, `on_print_finish`, `on_vcs_commit`, timers; canonical names in detailed §3.18.2). Capable of automating any workflow, UI state, or hardware action in the notebook.

---

## 2. System Architecture & Performance Matrix

```
┌─────────────────────────────────────────────────────────────────────────────────────────────────┐
│                    MAKER'S NOTEBOOK CORE — HIGH-PERFORMANCE ARCHITECTURE                        │
├─────────────────────────┬──────────────────────────┬────────────────────────────────────────────┤
│    KNOWLEDGE & NOTES    │      CODE & FIRMWARE     │            3D CAD & FABRICATION            │
│ • Obsidian-style MD     │ • CodeMirror 6 editor engine   │ • OpenSCAD WASM + Multi-worker CSG engine  │
│ • <8ms keystroke latency│ • Native Arduino CLI     │ • 60fps Three.js WebGPU CAD Viewport       │
│ • Split-view sync       │ • Multi-VCS: Git/jj/SVN  │ • Interactive calipers & measure tape      │
│ • Bi-directional links  │ • Simultaneous multi-VCS │ • 3MF / STL / STEP / OBJ 3D viewer         │
│ • Markdown Mindmaps     │ • Exclusive CAD locks    │ • Visual 3D CAD diffs & slicer export      │
│ • Markdown Kanban       │ • Clangd C++ LSP engine  │ • G-code visualizer & print volume check   │
├─────────────────────────┴──────────────────────────┴────────────────────────────────────────────┤
│                    SCROLLABLE TILING RIBBON & PROJECT DESKTOPS (Niri / MangoWC)                 │
│ • Infinite horizontal panning strip        • Column vertical splits & card tiling              │
│ • Independent virtual project workspaces   • Touchpad gestures & ctrl+H/L keyboard hotkeys    │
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
   - **Universal Installable Progressive Web App (PWA):** Runs out of the box on all platforms (Linux, Windows, Android, ChromeOS, any modern browser, or standalone PWA install). Powered by standard Web App Manifest, Service Worker caching, and the Origin Private File System (OPFS) for 100% offline persistence (notes, CAD, notebooks and inventory work in any modern browser; direct serial/USB hardware access is Chromium-only)—providing universal access with zero app store gatekeeping, zero proprietary developer fees, and zero vendor restrictions.
9. **Optional Self-Hosted Server & Sealed Docker Container:**
   - For users who prefer a centralized setup, an optional single-container Docker image (`ghcr.io/makers-notebook/server:latest` or sealed lightweight container) runs a headless Rust daemon serving the entire UI via web browser over LAN, Tailscale, or WireGuard.
   - Strictly optional: the app never requires or prefers server hosting.
10. **Zero-Latency Local-First Sync Engine:**
    - For multi-device workflows (Desktop lab PC + workbench laptop + mobile parts checker), state and file changes synchronize using non-blocking, optimistic local-first sync (P2P encrypted sync / CRDT / Git remotes).
    - Changes apply instantly locally without waiting for network confirmation, resolving any remote deltas in the background.
11. **Multi-User Authentication & Role-Based Access Control (RBAC):** Optional password/passkey/OIDC login when running in server container mode with user roles (*Admin*, *Maker*, *Guest Read-Only*) to protect project files and serial hardware.
12. **WebAssembly Hardware Shim (WebSerial & WebUSB):** Chromium-based browser clients connect to lab instruments and microcontrollers using WebSerial and WebUSB; Safari/iOS and Firefox do not implement these APIs and must tunnel serial data through the server daemon or use the native apps.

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
29. **Cross-Project Global Omnisearch & Encrypted SQL Cache Engine (`Ctrl+Shift+F`):**
    - High-speed embedded SQL cache database (`cache.db` via SQLCipher / SQLite-MC) with transparent page-level AES-256 or ChaCha20 encryption, memory-mapped I/O, and WAL mode.
    - Full-text search (FTS5 + Trigram) indexing all markdown notes, code lines, commit logs, BOM items, and tags with specialized electronics part tokenizers (`ESP32-S3-WROOM-1` -> `esp32`, `s3`, `wroom`, `1`).
    - Tree-Sitter AST symbol cache (`ast_symbols`) for instantaneous outline navigation and jump-to-definition without re-parsing source trees.
    - Pre-computed preview cache (`preview_blobs`): cached 3D CAD mesh bounding boxes and LOD0 thumbnails (`.step`, `.stl`, `.3mf`, `.scad`), compiled KaTeX markdown HTML, KiCad vector layers, and PDF bookmarks.
    - Volatile memory protection (`mlock` + `zeroize`), Argon2id key derivation from OS keychain or hardware token, and emergency zeroize panic switch.
30. **Unified Backup Management & Point-in-Time Snapshot Recovery:**
    - Dedicated Backup & Snapshot Manager to create, label, export, and restore full project or multi-project archives (`.tar.zst` / `.zip`).
    - Configurable automatic pre-action snapshots (e.g., auto-snapshot before firmware flash, Git merge, or major CAD refactor).
    - Point-in-time recovery timeline: restore a project to any historical milestone with a single click while preserving subsequent snapshots.
31. **Consolidated Project Vault VHD & Tiered Archive Engine (Post-1.0, Phase 13):**
    - Consolidate legacy, inactive, or completed hardware projects into a single dynamically expanding virtual disk file (`makers_project_vault.vhdx` on Windows/Linux, sparse `.img` on macOS), eliminating host filesystem fragmentation (reducing 500,000+ tiny loose files to 1 single host file).
    - **User-Configurable Security, Deduplication & Compression:** Makers can choose their vault parameters at creation or reconfiguration:
      - *Encryption:* Disabled (raw max throughput) or Authenticated AEAD (AES-256-GCM hardware-accelerated / ChaCha20-Poly1305) with Argon2id memory-hard key derivation from a master passphrase.
      - *Block-Level Deduplication:* FastCDC (Content-Defined Chunking) with BLAKE3 cryptographic fingerprints, mapping duplicate SDK cores (ESP-IDF, Arduino), KiCad 3D STEP models, and Python packages across projects to single physical blocks, saving 40%–75% disk space.
      - *Block Compression:* User choice between None (uncompressed), LZ4 (ultra-fast 4,000+ MB/s decompression for low-power CPUs/battery), or Zstandard (Zstd levels 1–19 with level 3 default for optimal ratio/throughput).
    - **Cross-Platform Runtime Adaptation (Windows, Linux, Android, Web):**
      - *Windows:* Pure Rust userland I/O (no admin required) or optional native `virtdisk.dll` mounting as drive `V:`.
      - *Linux:* Pure Rust userland cluster parsing (no root/polkit required) or optional `qemu-nbd` kernel mount.
      - *Android:* Sandboxed pure Rust engine over Scoped Storage & Storage Access Framework (SAF) with bounded 4MB buffer pool and ARMv8 crypto/LZ4 battery preservation (no loop/root required).
      - *Web (WASM / Browser PWA):* Pure WebAssembly engine running over Origin Private File System (OPFS) and WebCrypto API; allows dragging `.vhdx` vaults directly into the browser for zero-upload local decryption and <5ms search.
    - **Embedded SQLite Vault Catalog (`vault_index.db`):** High-speed catalog indexing all archived projects, files, FTS5 markdown notes, Tree-sitter AST symbols, and BOM components in an embedded database on the fast SSD (<2ms search) with an exact replica inside the VHDX root (`/vault_index.db`) for self-healing portability. Unlocks instant cross-project component reuse (e.g., querying *"Which old project used the INA219 current sensor, and what were its I2C pins?"*).
    - **Application-Level Tiered Storage:** Active working projects stay on the high-speed NVMe/SSD as raw, transparent files (0% overhead, <8ms typing, native Git); inactive projects are demoted with 1-click to the HDD Bulk Vault container, freeing up gigabytes of SSD space.
    - **Virtual RAID Rejected:** Virtual RAID over virtual disk files is rejected due to 2.5×–4× write amplification, split-brain corruption risks, and root elevation requirements; replaced with safe, userland **Asynchronous Atomic Vault Mirroring** (1-click delta sync to a secondary drive or NAS).
    - **Zero-Elevation Userland Vault Inspector:** Browse old project trees, view schematics, diff CAD models, and extract individual files from within the vault VHD without requiring OS root/administrator loopback mounting privileges.

### 3.5. Intelligent AI-Augmented Templating & Report Engine
32. **Dynamic Variable Interpolation:** Clean Jinja/Handlebars-style template variables (`{{ project.name }}`, `{{ date.iso }}`, `{{ git.branch }}`, `{{ author.name }}`).
33. **Interactive User Input Form Generation:** When generating a template, variables like `{{ input.target_voltage | prompt("Target Voltage (V)") }}` or `{{ input.mcu_choice | select(["ESP32-S3", "RP2040", "STM32"]) }}` dynamically create an input modal form to configure values before generation.
34. **Embedded AI Execution Blocks (`{{ ai.prompt(...) }}`):** Embed inline AI prompts directly within templates. When the template is instantiated, the selected model (Local or Cloud) executes the prompt and substitutes the response into the output file.
35. **Multi-File Context Transclusion (`{{ file.read(...) }}`):** Read and concatenate arbitrary files, notes, or code snippets into the prompt context (e.g., combine `main.cpp` and `config.h` into an AI documentation prompt).
36. **Glob Multi-File Aggregation (`{{ files.match(...) }}`):** Aggregate multiple files matching wildcards (e.g., `src/*.py` or `docs/logs/*.md`) to feed into a project-wide summary prompt.
37. **Automated Firmware Script Documentation Generator:** Pre-built template that ingests a firmware sketch/script, extracts functions, pin configurations, and dependencies, and auto-generates markdown API documentation with pinout tables.
38. **Automated Hardware Test & Quality Report Generator:** Template combining serial log recordings, multimeter/logic analyzer CSV captures, and user notes to synthesize a structured engineering test report.
39. **Automated Firmware & CAD Changelog Generator:** Template that analyzes `git log` diffs and updated SCAD parameters to write human-readable release notes for 3D printed iterations and firmware revisions.
40. **Project BOM Synthesis Template:** Ingests KiCad schematic parts, 3D print filament usage, and fasteners from the project folder to compile a consolidated Bill of Materials with unit pricing.
41. **Model Tier Selector per Template Block:** Specify whether an AI block runs via fast offline Local AI or heavyweight Cloud AI (e.g., `{{ ai.prompt("Summarize this log", engine="local") }}` vs. `{{ ai.prompt("Perform comprehensive security and pin collision audit", engine="cloud") }}`).
42. **Interactive Template Playground & Live Dry-Run Preview:** Live preview pane showing rendered output with real-time prompt token cost estimate and cache controls before committing the generated file to disk.

### 3.6. Markdown Note System & Split-Window Editing
43. **Synchronized Dual-Pane Split:** Side-by-side editing of raw Markdown source and live rendered preview with synchronized smooth scrolling.
44. **Dual-Note Comparative Split:** Open two independent markdown notes side-by-side in a single column (e.g., active build log next to component datasheet notes).
45. **Bi-Directional Wiki-Links & Backlink Panel:** Link notes using `[[Page Name]]` with automatic backlink discovery and visual graph linking.
46. **Block Embeds & Transclusions:** Embed specific headings or blocks from one note into another using `![[Note#Heading]]`.
47. **Interactive Task Checklists:** Clickable `- [ ]` markdown checkboxes that update underlying text and feed into project progress gauges.
48. **KaTeX Mathematical Formula Rendering:** Full LaTeX math support (`$...$` and `$$...$$`) for electronics equations and thermal formulas.
49. **Mermaid Diagram Generator:** In-note rendering of flowcharts, state machines, sequence diagrams, and hardware timing charts.
50. **Embedded Rich Media Viewer:** Direct embedding of PDF datasheets, MP4 build videos, voice notes, and interactive web iframes.

### 3.7. Markdown-Native Visual Workspaces: Mindmaps, Kanban & Calendar/Task Studio
51. **Bi-Directional Markdown Mindmaps:** Transform indented Markdown bullet lists into an interactive, zoomable node tree where node edits update the `.md` file in real time.
52. **Interactive Mindmap Canvas Controls:** Smooth canvas panning, zooming, branch folding/unfolding, and drag-and-drop node hierarchy restructuring.
53. **Mindmap Node Badges:** Attach wiki-links, color tags, hardware SKUs (`@part-sku`), and thumbnail previews to mindmap nodes.
54. **Mindmap Vector Export:** 1-click export of the mindmap to high-resolution SVG, PNG, or printable PDF.
55. **Markdown-Native Kanban Boards:** Plain-text Markdown backing where headings (`## Backlog`, `## In Progress`, `## Done`) become columns and `- [ ]` tasks become cards.
56. **Drag-and-Drop Card Manipulation:** Drag cards across columns to automatically rewrite heading levels in the underlying Markdown document.
57. **Kanban Card Metadata Chips:** Due dates, priority chips (Low, Medium, High, Critical), linked notes (`[[BOM-Spec]]`), CAD attachments, and sub-task checklists with progress bars.
58. **1-Click View Toggle:** Instant toggle between visual drag-and-drop Kanban view and raw Markdown text editor.
59. **Unified Engineering Calendar, Automated Task Triggers & AI Token Dump Allocation (`Ctrl+Shift+C`):** Multi-view interactive planner (Month, Week, Day, Agenda, Timeline/Gantt) bi-directionally synchronized with Markdown `- [ ]` tasks and CalDAV / `.ics` integration. Automated shop maintenance schedulers (3D printer lubrication, desiccant bake, solder paste shelf-life, LiPo conditioning). Active event triggers executing automated compilation/flashing, overnight lab bench SCPI sweeps, and multi-VCS snapshot commits. Integrated **AI Token Dump Allocation Studio**: schedule overnight or idle-time autonomous AI sprints with hard project/milestone token and dollar caps (`.maker/ai_budget.json`), intelligent token dumping algorithms prioritizing high-ROI tasks (comprehensive unit test generation, complex C++ refactoring, formal test reports) while pruning deterministic chores to Layer 0 hard logic, and live token burn-down velocity gauges.

### 3.8. Universal Download & Upload Transfer Manager
> **Workflow Note (Slicer vs. Notebook):** Slicers (PrusaSlicer, OrcaSlicer, Bambu Studio, Cura) natively generate G-code and dispatch prints directly to Moonraker, OctoPrint, and Bambu Cloud. Maker's Notebook avoids duplicating slicing engines and instead integrates with 3D printers via **Passive Telemetry Monitoring, Automated Visual Build Logging, Spool Inventory Tracking, and Klipper Remote Lab Management**, while the Transfer Hub focuses on direct pipelines: **Wireless Microcontroller OTA Flashing (ESP32, Pico W), Remote SBC/Server SFTP Sync, and Accelerated Asset/Toolchain Downloads**.
60. **Central Multi-Protocol Transfer Hub:** Unified progress tray and full-height ribbon panel monitoring all inbound and outbound file transfers.
61. **Wireless Microcontroller OTA Flashing:** Over-The-Air firmware flashing over Wi-Fi for ESP32/ESP8266 (ArduinoOTA / ElegantOTA) and Raspberry Pi Pico W (where no intermediate slicer exists).
62. **Remote Lab SFTP / SCP Batch Sync:** Multi-file queue for remote SBCs and lab servers with auto-resume, conflict handling (Overwrite, Rename, Skip), and in-place remote config editing.
63. **Datasheet & 3D Asset Downloader:** 1-click download of PDF datasheets and STEP/STL files straight into project folders from component distributor and model links.
64. **Chunked HTTP/HTTPS Accelerated Downloader:** Multi-part segmented downloads with pause/resume support and automatic SHA256 checksum verification.
65. **Background Board Toolchain Downloader:** Background downloading and extraction of heavy Arduino/PlatformIO toolchains without blocking the editor UI.
66. **Post-Transfer Automation Hooks:** Configurable actions on transfer completion (e.g., auto-open in editor, switch to serial monitor, or execute test commands).
67. **Optional Calibration G-Code Re-run Dispatch:** Direct fallback dispatch to Moonraker / OctoPrint specifically for re-running pre-sliced, verified calibration models (bed leveling, temp towers) without re-opening the slicer.
*(For comprehensive multi-protocol internet transfers including HTTP/3, FTPS, SFTP, WebDAV, Rsync, S3, TFTP, MQTT, BitTorrent, IPFS and zero-config local P2P Lan-Drop discovery & sharing, see [§3.23](#323-universal-internet-protocol-transfer-hub--local-p2p-sharing-engine), features 216–217).*

### 3.9. First-Class Arduino & Embedded Toolchain
68. **Native Arduino Sketch Support:** First-class editing and structure handling for `.ino`, `.cpp`, `.h` sketches and multi-tab sketch folders.
69. **Integrated `arduino-cli` Backend:** Headless compilation, flashing, and board core management embedded natively.
70. **Visual Board & Port Selectors:** Prominently placed toolbar dropdowns with automatic hardware detection and USB device names.
71. **Integrated Board Manager:** Graphical search, installation, and updating of board cores (AVR, ESP32, RP2040, STM32, SAMD, Teensy).
72. **Integrated Library Manager:** Search and 1-click install libraries from the official Arduino Library registry.
73. **One-Click Verify & Upload:** Instant compile and flash buttons with clean diagnostic logs and error highlighting.
74. **Smart Serial Handoff:** Automatically closes and releases the serial port connection to the Serial Monitor during sketch upload, then immediately reconnects once flashing completes.
75. **PlatformIO Integration:** Optional detection and runner for `platformio.ini` projects (`pio run`, `pio run -t upload`).
76. **Clangd C/C++ LSP Support:** Fast code navigation, jump to definition, symbol search, and semantic error checking for embedded C/C++.
77. **Compiled Binary & Disassembly Inspector:** Built-in viewer for compiled `.hex`, `.bin`, and `.elf` files with symbol size tree and disassembly preview.

### 3.10. Universal Multi-VCS Hub & Version Control (Git, Jujutsu, Fossil, Sapling, Mercurial, SVN & Perforce)
78. **Interactive Visual Commit Graph:** Branching tree visualization displaying commit history, forks, merges, tags, authors, and timestamps.
79. **Fast Branch Switcher (`Ctrl+B`):** Quick dropdown and fuzzy search picker to switch branches with a single keystroke.
80. **Rapid Branch Management:** Instant branch creation, checkout, rename, and local/remote branch deletion from the UI.
81. **Side-by-Side Diff Inspector:** Visual side-by-side and inline diffs for working tree modifications.
82. **Visual Staging & Stash Manager:** 1-click stage/unstage buttons, chunk staging, and stash/pop management.
83. **AI Commit Message Generator:** Local AI button to inspect staged diffs and generate concise Conventional Commit messages.
84. **Git Sync Status Indicators:** Real-time push/pull counters showing commits ahead/behind upstream remotes.
85. **Multi-VCS Architecture & Simultaneous Multi-Engine Projects:**
    - Maker's Notebook enables configuring and managing **multiple version control systems concurrently within a single project workspace**.
    - Path-based routing rules in project configuration (e.g., `src/` tracked by Git/Jujutsu for firmware, `cad/` and `pcb/` tracked by Subversion or Perforce for binary locking, `docs/` and `logs/` tracked by Fossil).
    - Transparent management of nested multi-repo topologies, Git submodules, and dual-backend checkouts (e.g., operating on the same working tree with both Git and Jujutsu or Sapling without metadata conflicts).
86. **First-Class Jujutsu (`jj`) Next-Gen Engine Integration:**
    - Native integration with Jujutsu—the modern, Git-compatible DVCS designed for high ergonomics and safety.
    - Automatic working-copy commits: every file edit or save automatically forms an anonymous revision, eliminating accidental data loss and eliminating the need to manually commit work-in-progress states.
    - First-class conflict storage (revisions can hold unresolved conflict states without aborting operations), operation log (`jj op log`) with instantaneous 1-click undo/redo for any VCS action, and powerful revset queries for custom commit filtering.
87. **Fossil SCM Integration (Embedded SQLite-Native Version Control):**
    - Native support for Fossil SCM—the zero-dependency, ultra-reliable distributed VCS engineered by D. Richard Hipp (creator of SQLite).
    - Entire project history, nested tickets, wiki, and lab technotes live in a single portable SQLite file (`.fossil`) alongside the project files.
    - Ideal for standalone, air-gapped embedded projects and lab benches where having self-contained revision history and issue tracking with zero daemon setup is essential.
88. **Sapling (`sl`) & Mercurial (`hg`) Engine Support:**
    - Seamless support for Meta's Sapling (`sl`) and Mercurial (`hg`).
    - Interactive "smartlog" visualization rendering stacked diffs, dependent branches, and remote bookmarks cleanly.
    - Native support for large-file management extensions (`hg-largefiles` and `sl lfs`), preventing repository bloat when managing large firmware binaries and datasheets.
89. **Subversion (SVN) & Perforce Helix Core (`p4`) Binary Asset & Exclusive File Locking:**
    - Enterprise-grade support for SVN and Perforce Helix Core (`p4`), the industry standards for managing massive binary hardware assets (3D CAD `.step`, `.sldprt`, `.blend`, `.stl`, and KiCad/Altium PCB layouts) that cannot be cleanly merged by line-based merge tools.
    - Integrated exclusive checkout and file locking controls (`svn lock`, `p4 edit`), preventing team collisions on shared hardware models.
    - Visual lock indicators in the file explorer and column ribbon headers showing real-time lock owners and checkout status.
90. **Unified Multi-VCS Abstraction Layer & Coordinated Multi-Commit:**
    - A single, consistent UI providing a unified commit graph, branch switcher (`Ctrl+B`), and visual diff viewer regardless of which underlying VCS backend manages a file or subfolder.
    - **Coordinated Multi-Commit / Snapshot:** 1-click command creating synchronized, atomic checkpoints across all active VCS backends (e.g., simultaneously committing firmware to Git, locking/submitting 3D models to SVN/Perforce, and recording lab notes to Fossil).
91. **Visual 3D CAD & Schematic Diff Inspector:**
    - Visual side-by-side and color-coded overlay comparisons for 3D CAD models (showing added geometry in green, deleted in red, and modified in amber across revisions).
    - Visual layer diffing for KiCad schematics (`.kicad_sch`) and PCB gerbers (`.kicad_pcb`), pinpointing routing and trace modifications across historical commits.

### 3.11. Remote Lab: SSH, SFTP Browser & Encrypted SSH Key Vault
92. **Remote Target Manager:** Quick-connect profile list for lab machines: Raspberry Pis, 3D printer hosts, Home Assistant nodes, and remote VPS instances.
93. **Embedded SSH Terminal Panes:** Interactive SSH terminal panes running directly on the horizontal ribbon.
94. **SFTP Remote Explorer & Live Editing:** Remote directory tree with drag-and-drop file transfers and direct in-place editing of remote configs (e.g. `printer.cfg`) in CodeMirror 6 with automatic background sync.
95. **Encrypted SSH Key Vault:** Secure key storage integrated with the OS Keychain (`libsecret` on Linux, Apple Keychain on macOS, Credential Manager on Windows) or master AES-256-GCM vault.
96. **Key Generation & Import:** Generate Ed25519 or RSA-4096 keys directly in-app, or import existing keys from `~/.ssh/`.
97. **1-Click Public Key Deployment:** Copy public keys to clipboard or deploy via automated `ssh-copy-id` to remote lab machines.
98. **Per-Host Key Association:** Automatically binds the correct key to specific SSH hosts, SFTP connections, and Git remotes.
99. **SSH Port Forwarding & Tunnel Helper:** Configure local port forwards with one toggle (e.g., forward port `7125` for Klipper API or port `80` for web dashboards).

### 3.12. Parametric CAD & 3D Fabrication Studio (OpenSCAD & Beyond)
100. **Live Parametric 3D Viewport:** Real-time live preview rendering OpenSCAD (`.scad`) models using WebAssembly/native backend.
101. **Interactive Parameter Customizer:** Automatically parses OpenSCAD variables/customizer comments to generate UI sliders, dropdowns, and toggles in a side panel.
102. **Measurement Calipers & Inspection Tools:** Interactive 3D point-to-point distance measurement, bounding box overlays, and cross-section cut-planes.
103. **Multi-Format 3D Model Viewer:** Native viewer for STL, 3MF, STEP, and OBJ files with wireframe and shading options.
104. **One-Click Slicer Export & Launch:** Export to STL/3MF and trigger external slicers (PrusaSlicer, Bambu Studio, OrcaSlicer, Cura) via hotkey.
105. **Built-in G-Code Previewer:** Visual layer-by-layer G-code toolpath inspection with print time and filament usage estimates.
106. **Print Volume Bounds Checker:** Visual warning if a 3D model exceeds the build dimensions of the configured 3D printer profile.
107. **OpenSCAD Community Library Manager & GitHub Registry:**
    - Integrated library browser and package manager aggregating the official OpenSCAD libraries catalog ([openscad.org/libraries.html](https://openscad.org/libraries.html)), curated GitHub repositories, and custom Git URLs.
    - 1-click search, install, update, and dependency resolution into the project's local `libraries/` directory or global OpenSCAD library path.
    - First-class support for essential community libraries:
      - **General CAD Frameworks:** **BOSL & BOSL2** (Belfry OpenSCAD Library v2), **NopSCADlib** (comprehensive vitamins, fasteners, bearings, steppers, extrusions), **dotSCAD**, **UB.scad**, **BOLTS**, **Functional OpenSCAD**.
      - **Enclosures & Project Boxes:** **YAPP Generator** (Yet Another Parametric PCB Enclosure), **Mark's Enclosure Helper**, snap-fit lids, and PCB standoffs.
      - **Fasteners, Threads & Mechanics:** **Catch'n'Hole** (nut catches and screw countersinks), **threads.scad** (standard ISO/UTS screw threads, augers, lead screws), **LEGO.scad / Technic.scad**, **STEMFIE**.
      - **Rounding & Geometry Tools:** **Round-Anything** (fillets, chamfers, polyrounds), **Smooth Primitives**, **Pathbuilder**, **Altair's 2D Library**.
      - **Workshop Storage:** **Gridfinity Ecosystem** (Gridfinity-Rebuilt, Gridfinity-Extended).
108. **Library Introspection, Code Autocomplete & Hover Docs:**
    - CodeMirror 6 editor automatically scans and indexes installed OpenSCAD libraries.
    - Typing `include <...>` or `use <...>` enables instant autocomplete for library modules, functions, parameters, and default values.
    - Interactive hover documentation showing module signatures, parameter types, and example snippets directly in the editor.
    - Parameter Customizer automatically populates UI sliders and dropdowns for imported library variables.
109. **Bundled Offline Core Libraries:**
    - Essential standard libraries (BOSL2, NopSCADlib vitamins, Round-Anything, Catch'n'Hole, Gridfinity) are pre-bundled offline for instant zero-install modeling on desktop and mobile without requiring internet access.
109a. **Visual Box, Bin & Enclosure Studio ("Hinged Box & Bin Maker"):**
    - **Direct On-Mesh 3D Canvas Manipulation:** Interactive floating dimension pills (`Width 100 mm`, `Depth 80 mm`, `Height 32 mm`) and draggable arrow handles directly on the 3D model with real-time parametric feedback.
    - **Interactive Compartment Subdivision:** Click `+` directly inside any 3D compartment to recursively split into columns or cross-dividers (`+ Column`, `+ Cross-divider`), drag divider walls with sub-millimeter precision, toggle section removal, and set custom divider heights.
    - **Base Enclosure Geometries & Custom Outlines:** 1-click presets for Rounded rectangle, Sharp rectangle, Cylinder/Circle, Oval, Hexagon, Heart, or custom uploaded vector contours (SVG, DXF) with automatic wall shell offset and fillet generation.
    - **Multi-State Inspection Modes:**
      - *Open Box:* Inspect interior compartments, divider layouts, and inner wall clearances.
      - *Closed Box:* Verify exterior bounding envelope, snap-latch clearances, and hinge travel bounds.
      - *Print Layout:* Automatically plates box halves flat on the build volume with optimal orientation for zero-support print-in-place fabrication.
    - **Bidirectional OpenSCAD Code Synchronization:** Visual edits immediately generate clean, modular `.scad` code; editing OpenSCAD variables or parameters in CodeMirror 6 instantly updates the 3D canvas and interactive dimension pills.
109b. **Composable Stackable Box & Enclosure OpenSCAD Library (`mn_box.scad`):**
    - Modular preset function library designed to be stacked like Lego bricks:
      - `box_shell()`: Outer protective enclosures with configurable wall thickness, floor thickness, corner fillets, and draft angles.
      - `box_hinge_pip()` & `box_clasp_snap()`: Print-in-place multi-knuckle hinges and tactile snap-fit latches with built-in clearance tolerances ($0.2\text{mm}$ to $0.4\text{mm}$).
      - `box_dividers()`: Recursive compartment subdivision with smooth curved scoop bottoms (finger scoops for grabbing tiny SMD chips, screws, and washers), slotted removable divider tracks, and lid-side divider mirroring.
      - `box_gridfinity()`: Composable adapter turning any bin or box into a Gridfinity-compatible storage module (standard stacking lip, baseplate grid profile, and neodymium magnet/weight holes).
      - `box_lid_magnetic()` & `box_lid_slide()`: Recessed neodymium magnet pockets ($6\times2\text{mm}$ / $6\times3\text{mm}$) or sliding dovetail lids with detent stops.
      - `box_gasket_channel()`: Recessed O-ring / TPU gasket channel along the sealing rim for IP54/IP67 splashproof and dustproof sealing.
      - `box_hardware_mounts()`: Internal mounting bosses for M2/M2.5/M3 brass heat-set threaded inserts, nut traps, PCB standoffs, DIN rail clips, and cable gland cutouts.
      - `box_label_slot()`: Slide-in paper label slots, embossed text, and dual-extrusion color accents.

### 3.13. Dual-Tier AI Integration & Privacy Firewall
110. **Universal Local Inference Engine (Arbitrary Weights & Parameter Scales):** In-app local model runner supporting models of **any weight or parameter size** (from 0.5B, 1.5B, 3B, 7B, 14B, 32B up to 70B, 120B, and 671B MoE architectures) across GGUF (`Q2_K` through `Q8_0`, `FP16`), SafeTensors, ONNX, and EXL2 formats. Native GPU acceleration via CUDA, ROCm, Metal (zero-copy unified memory), Vulkan, and SYCL with automated VRAM budget calculators, `n_gpu_layers` layer-offloading slider, `mmap` zero-copy loading, CPU AVX-512/AMX/NEON vector fallback, and dynamic KV-cache scaling.
111. **Universal Model Weight & Autocomplete Selector:** Granular selector and unified manager (`Ctrl+,` -> AI Studio) for any discovered local weight, custom directory paths, Hugging Face 1-click downloads, local inference bridges (Ollama, LM Studio, vLLM, LocalAI), or cloud endpoints, with real-time VRAM allocation and benchmark metrics.
112. **Inline Ghost-Text Autocomplete with Seamless Local ↔ Cloud Hot-Swapping & Speculative Decoding:** Fast, low-latency code and markdown autocompletion. Switch instantaneously (`Ctrl+Shift+M`) between local weights (0.5B, 1.5B, 7B) and cloud streaming endpoints (the fast cloud tier (`registry:fast`)). Supports **Speculative Decoding** (tiny 0.5B local draft model speculates candidate tokens at 80+ tok/s while a larger local weight or cloud model verifies in parallel batches) and cadence-aware dual-speed completion (instant single-line completions during fast typing; deep multi-line proposals on idle pause >750ms).
113. **Response Time Telemetry & Latency Logger:** Real-time metrics tracking time-to-first-token (TTFT), tokens-per-second (TPS), and total round-trip generation latency for every autocomplete query, displayed in a status bar sparkline or benchmark panel.
114. **Hardened Encrypted Response Vault & Bulletproof Key Isolation (Anti-Scraping Defense):**
    - **Threat Model & Anti-Targeting Architecture:** Hackers and scrapers increasingly target developers' machines to harvest proprietary model responses, confidential engineering prompts, and training data from cutting-edge frontier models (Claude, Codex, Antigravity). The response vault is engineered with defense-in-depth to ensure data remains impenetrable even if the host machine or project files are accessed.
    - **Authenticated Strong Encryption at Rest:** Database encrypted at rest using authenticated **ChaCha20-Poly1305** or **AES-256-GCM** with per-record salt, combined with high-ratio **Zstandard (zstd)** compression to minimize storage footprint.
    - **Air-Gapped & Offline Key Isolation:**
      - *Offline Master Key / Physical Token:* Option to store the master decryption key exclusively on an offline removable physical USB key, FIDO2 / YubiKey hardware token (HMAC-SHA1 / PIV / PKCS#11), or purely in user memory via an **Argon2id** memory-hard passphrase (never written to disk or swap).
      - *Isolated VM / MicroVM Enclave Key Daemon:* Option to isolate the cryptographic key store and encryption/decryption routines inside a dedicated, isolated microVM (e.g., Firecracker / QEMU / hypervisor enclave) or hardware enclave (TPM 2.0, Apple Secure Enclave, Android StrongBox). The host application requests decryption of records via a strictly authenticated IPC socket without ever holding the raw master private key in host memory.
    - **Volatile Memory Protection & Zeroization:** All decrypted plaintexts and ephemeral session keys reside in protected, pinned memory regions (`mlock` to prevent paging to swap/hibernation files) and are aggressively scrubbed using Rust's `zeroize` on drop.
    - **Emergency Zeroize Panic Switch:** 1-click or hotkey command to instantly zeroize all decryption keys in memory and lock the vault, requiring physical offline key re-insertion or passphrase re-entry.
    - **Strict Data Sovereignty:** Zero telemetry, zero external network transmission, and configurable auto-purge retention policies (e.g., 24h, 7 days, 30 days, or on-demand shredding).
115. **Deterministic Hard Logic Primacy & Tool-Wielding AI Architecture (Model Context Protocol):**
    - **Hard Logic Operations Run First & Consistently:** 100% of physical workbench and project operations (firmware compilers, serial parsers, SCPI lab equipment, inventory stock databases, BOM arithmetic, OpenSCAD CAD boolean geometry, static security AST/WASM sandboxes, and visual flow logic) run on self-sufficient, deterministic native engines that execute consistently and reproducibly with zero reliance on AI.
    - **AI Agents as Tool-Wielding Operators:** AI models (cloud frontier reasoning or offline local weights) operate strictly as tool-calling clients that interact with the application exclusively by discovering and invoking strongly-typed Layer 2 tools via the Model Context Protocol (MCP) or schema-validated tool calls (`read_serial_stream`, `send_scpi_command`, `set_power_supply`, `query_inventory_part`, `reserve_bom_components`, `render_cad_assembly`).
    - **Inviolable Invariant Enforcement & Physical Safety Clamps:** Native driver safety interlocks (voltage/current limits, thermal cutoffs, axis travel bounds) enforce physical safety regardless of model instructions. If an agent hallucinates invalid parameters, Layer 2 catches and rejects the call with actionable error feedback, ensuring the physical lab and project databases are never corrupted.
    - **Offline & Zero-AI Completeness:** If AI is disabled or offline, 100% of the notebook, stockroom, CAD studio, and lab bench features operate at full capability with zero degradation.
116. **Privacy Firewall & Context Boundary Modal:** Granular configuration modal defining what data can touch the local model (restrict to line, block, active file, or open files).
117. **Sensitive File Masking & Blacklists:** Automatic exclusion patterns preventing sensitive files (`.env`, private keys, API secrets, password notes) from ever entering the AI context.
118. **Live AI Payload Inspector:** Real-time inspector window showing the exact token payload and context window sent to the model.
119. **Conversational AI Chat Hub with Fluid Local ↔ Cloud Switching:** Dedicated conversational side-panel supporting seamless switching between local weights (any scale) and cloud subscriptions (Claude Code, OpenAI Codex, Antigravity/Gemini, DeepSeek, OpenRouter) mid-conversation with zero dropped context (`Ctrl+M`). Features a Universal Context Normalizer translating Anthropic XML, OpenAI JSON, and local ChatML/Llama-3 formats on the fly, with per-turn model attribution badges and token burn telemetry.
120. **Context Attachment Chips:** Tag items explicitly into AI chat queries (`@file`, `@cad-model`, `@bom`, `@terminal`, `@git-diff`, `@schematic`).
121. **Interactive Inline Diff Reviewer:** Cloud AI proposed code edits appear as side-by-side or inline diffs with "Accept", "Reject", or "Edit" controls.
122. **Multi-Credential Pool & Automatic Provider Failover (API keys only):**
    - **Multi-Credential Vault (API keys first):** Add and manage multiple API keys and provider accounts (Claude, OpenAI/Codex, Google Antigravity/Gemini, DeepSeek, OpenRouter, custom endpoints). Consumer *subscriptions* are not supported as credentials: no pooling, rotation or OAuth-token reuse. See detailed §3.13.5 and §2.5 R10.
    - **Live Quota & Rate-Limit Telemetry:** Continuous real-time tracking of credential utilization, rate-limit headers (`x-ratelimit-remaining`, `retry-after`), token burn rates, and daily/monthly quota ceilings per account.
    - **Seamless Zero-Drop Failover Engine:** When an active credential exhausts its allowance, hits a 429 rate limit, or triggers a billing cap, Maker's Notebook reroutes the active turn to the next prioritized standby credential or provider without dropping context. Failover is shown in the UI, and it never sends a request to a cloud fallback that the privacy firewall blocked.
    - **Intelligent Tiered Fallback Matrix:** User-configurable priority hierarchy (e.g., `Primary API key (Anthropic)` -> `Backup API key (Anthropic)` -> `API key (OpenAI)` -> `API key (Gemini)` -> `High-Speed Offline Local Model`).
    - **Automatic Account Cooldown & Recovery Scheduler:** Automatically puts quota-depleted accounts into a timed cooldown based on vendor reset headers (e.g. "Quota resets at 3:00 PM") and silently returns them to the active routing pool once limits replenish.
123. **Dual Human & AI Work Environments (Synchronized Sandboxes & Worktrees):**
    - AI agents operate in isolated, independent work environments (ephemeral Git worktrees or isolated sub-workspace sandboxes) so background agents never disrupt the human maker's active cursor, typing flow, or open files.
    - Synchronized live diff monitor and merge inspector on the horizontal ribbon: review AI agent changes, CAD parameter tweaks, or firmware patches side-by-side with 1-click merge, reject, or partial cherry-pick.
124. **Cybernetic Co-Creation Mode, Instant Standby & Dynamic Smallest-Viable-Model Router:**
    - **Global Co-Creation Master Toggle (`Super+Shift+A`):** Master switch and header indicator allowing the maker to seamlessly engage cybernetic co-creation or instantly cut off all AI agency with zero residual CPU cycles or RAM leak (`thread::park`, zero background drain).
    - **Real-Time Task Difficulty Router ("Custom Head Model"):** Ultra-fast (<5ms) ONNX classification head or 0.5B routing model assessing task difficulty, token budget, and AST complexity in real time.
    - **Hard-Logic Primacy Short-Circuit:** Any task solvable with hard deterministic logic (code formatting, regex refactoring, unit conversions, SQL queries, syntax checking, AST transformations) is short-circuited to Layer 1 native Rust/WASM engines at 0 tokens and <1ms latency.
    - **Smallest-Viable-Model Escalation Ladder (Arbitrary Weights & Fluid Switching):** Cascading hierarchy starting at Level 0 (Hard Logic) -> Level 1 (Tiny Local SLM 0.5B-1.5B) -> Level 2 (Mid-Tier Cloud/Local 7B-14B) -> Level 3 (Frontier Cloud Reasoning or Local 70B+ Workstation Weights). Local weights of any parameter size can fulfill tiers, and users can fluidly switch between local models and cloud providers mid-turn with zero context drop for both chat (`Ctrl+M`) and autocomplete (`Ctrl+Shift+M`).
    - **Self-Healing Error Loop:** Automatic model escalation if compiler/linter errors persist across 2 turns, followed by immediate de-escalation back to Level 0/1 for cleanup.
    - **Non-Intrusive & Optional AI Metadata & Tagging Layer:** AI agents can auto-generate semantic tags, version notes, file summaries, and changelog annotations stored in clean sidecar files (`.maker/ai/`) or metadata overlays, fully toggleable (`ai_metadata: false`), keeping files 100% human-authored and pristine.

### 3.14. Host Terminal, USB Serial Lab & Hardware Instruments
125. **Embedded Host PTY Terminal:** Embedded terminal emulator (`xterm.js`) supporting native host shells (`bash`, `zsh`, `powershell`) with tabs and splits.
126. **Native USB Serial Monitor:** Serial communication with baud rate selector, DTR/RTS toggles, line ending choices, and timestamped logging (with WebSerial fallback on browser).
127. **Multi-Channel Real-Time Serial Plotter:** Live 2D graphs plotting streaming sensor values (temperature, accelerometer, ADC) with zoom and pause controls.
128. **Data Logger & CSV Export:** Stream serial telemetry directly into CSV files or timestamped markdown tables in project notes.
129. **Logic Analyzer Visualizer (Sigrok / PulseView bridge):** Embedded visualizer for digital signal captures from low-cost USB logic analyzers.
130. **Bus Packet Sniffer & OBD-II Automotive Telemetry (I2C / SPI / UART / CAN / ELM327):** Protocol decoders displaying decoded bus frames, device addresses, and ACK status. Universal OBD-II automotive diagnostic bridge supporting ELM327 and STN11xx/STN21xx adapters across USB Serial, Bluetooth SPP/BLE, and Wi-Fi (port 35000), SAE J1979 Mode 01–09 diagnostic pipeline, 50,000+ offline DTC library, custom vehicle profiles (`.maker-obd-profile.json`) with math formula decoders, EV battery telemetry, interactive cluster HUD (`Ctrl+Shift+O`), and continuous CSV/Parquet data logger with GPS correlation.
131. **Oscilloscope Bridge:** Interface for popular DIY and benchtop USB oscilloscopes to capture and embed waveform screenshots directly into lab notes.
132. **USB Power Delivery, BLE Multimeter Bridge & Reverse-Engineering Protocol Dissector:** Monitor voltage/current draw from smart power supplies and USB meters. Cross-platform BLE engine (`btleplug` in Rust + WebBluetooth) with interactive GATT Explorer & live notification sniffer (`Ctrl+Shift+B`), automated framing/CRC/checksum cracker (testing 20+ algorithms concurrently), visual 7-segment LCD / BCD nibble mapper for DMM ASICs (FS9721, DTM0660), sandboxed QuickJS packet decoders, AI-assisted reverse-engineering assistant, and community driver registry (`.maker-ble-driver.json`) supporting arbitrary multimeters, clamp meters, and test tools (Aneng, Owon, ZT, FNIRSI, Mooshimeter, etc.).
*(For the complete radio lab suite including Universal Radio Programmer & Codeplug Studio, open firmware bootloader flasher, SDR waterfall & multi-protocol decoders, Meshtastic/LoRa mesh, NanoVNA/TinySA RF analyzers, and Hamlib CAT rig control, see [§3.22](#322-universal-radio-studio-sdr-signal-decoders--rf-bench), features 210–215).*

### 3.15. Material & Hardware Stockroom Inventory (BOM Engine)
133. **Digital Component Stockroom:** Database for electronic components, fasteners, and fabrication materials.
134. **Fastener Catalog:** Metric/Imperial specs (M2, M3, M4 socket heads, nuts, heat-set inserts, washers) with thread pitch and length filters.
135. **Filament & Resin Spool Manager:** Track filament types (PLA, PETG, TPU, ABS, CF-Nylon), brand, color, remaining spool weight, and optimal print temperatures.
136. **Electronics & Microcontroller Catalog:** Microcontrollers, ICs, passives, sensors, and breakout boards with pin counts, package types, and operating voltages.
137. **Dynamic Project BOM (Bill of Materials) Engine:** Link inventory items directly into markdown project notes using `@part-sku` with automated total build cost calculations.
138. **Stock Allocation & Deduction:** Automatically reserve or deduct parts when a project transitions from `Prototype` to `Built`.
139. **Distributor Reorder Links:** One-click search and reorder links for DigiKey, Mouser, Adafruit, SparkFun, AliExpress, and McMaster-Carr.
140. **Physical Bin Indexer (Gridfinity Support):** Map components to physical storage drawer locations (e.g., `Rack A -> Drawer 2 -> Bin 4`).
141. **Camera QR & Barcode Scanner (Mobile & Desktop):** Scan physical bin labels directly using your smartphone camera or USB webcam for instant stock lookup and deduction.
142. **Distributor 2D Barcode Decoder & 1-Scan Receiving:** Scan high-density 2D DataMatrix (ECC200) and QR labels from DigiKey, Mouser, LCSC, and Arrow to automatically parse MPN, quantity, date code, lot number, and PO with zero manual typing.
143. **Alternate Part & Parametric Replacement Suggester:** Algorithmic cross-referencing and drop-in substitution suggestions for passives, op-amps, MOSFETs, and voltage regulators based on pinout compatibility, footprints, and parametric tolerances.
144. **Live Market Sourcing & Lifecycle Tracking:** Real-time pricing tiers (qty 1/10/100), distributor stock availability, factory lead times, and lifecycle status (Active, NRND, EOL) powered by Octopart / FindChips integration.
145. **"Kit Buildability" Calculator & Shortage Forecaster:** Instant determination of how many complete units of a project can be fabricated from on-hand stock, highlighting exact bottleneck parts and lead times to reach target batch sizes.
146. **Visual "Pick-to-Light" & "Put-to-Light" LED Bin Locator:** Hardware bridge to addressable RGB LED strips (WLED, WS2812B, SK6812) along Gridfinity baseplates or parts racks to illuminate the target bin (green for pick, cyan for put-away, flashing red for out-of-stock).
147. **USB Precision Counting Scale Bridge & SMD Cut-Tape Calculator:** Direct USB serial/HID bridge to digital bench counting scales with piece-weight tare calibration, plus vision/ruler calculators converting SMD tape lengths (2mm/4mm pitch) into exact resistor/capacitor counts.
148. **Consumables, MSL Moisture Tracking & Chemical Expiry:** Expiration countdowns for solder pastes, UV resins, epoxies, and thermal pads, paired with JEDEC J-STD-033 moisture-sensitivity level (MSL) floor-life exposure timers and desiccant baking logs.
149. **NFC/RFID Spool Identification & Multi-Material AMS/MMU Sync:** Read and write NFC/RFID tags (NTAG213/215, Bambu RFID, OpenSpool standard) for instant spool detection upon tap, automatically synchronizing loaded spools with multi-material systems (Bambu AMS, Prusa MMU3, Voron ERCF).
150. **Outbound Event Webhooks (HMAC-SHA256 Signed):** Secure outbound HTTP POST webhook dispatcher with automatic exponential backoff retries and cryptographic HMAC-SHA256 signatures, emitting real-time events (`inventory.stock_changed`, `inventory.low_stock_alert`, `inventory.bom_reserved`, `inventory.part_scanned`, `inventory.spool_depleted`) to Home Assistant, Discord, Slack, n8n, Node-RED, or custom backends.
151. **Inbound Receiving Webhooks & Local REST/WebSocket Telemetry API:** Embedded local HTTP webhook listener allowing external systems, warehouse scanners, and distributor shipping notices to inject stock updates directly, paired with a low-latency local REST API and WebSocket stream (`ws://127.0.0.1:7130/api/v1/inventory/stream`) for benchtop tablets and custom pick carts.
152. **Blind Cycle Counting Audits & Prototyping Scrap / Defect Logging:** Mobile-friendly blind cycle counting workflows for rapid physical audits, alongside a "magic smoke" / scrap log recording parts lost to soldering defects, ESD, or testing mishaps for accurate failure-rate and cost modeling.
153. **External Inventory Interoperability & InvenTree Sync:** Full bi-directional synchronization with self-hosted InvenTree servers via REST API and Webhooks, legacy PartKeepr database importer, and portable JSON/CSV stockroom snapshot export.

### 3.16. Maker Tools & Lab Bench Helpers
154. **Interactive Electronic Calculators:** Built-in interactive calculators for Ohm's law, voltage dividers, LED current-limiting resistors, and battery life estimation.
155. **Stepper Motor & 3D Printer Calculator:** Compute steps/mm based on belt pitch, pulley tooth count, lead-screw pitch, and microstepping settings.
156. **PCB Trace Width & Current Capacity Calculator:** Calculate internal/external copper trace dimensions based on IPC-2152 standards.
157. **RF & Antenna Length Calculator:** Quick calculations for quarter-wave and dipole antenna lengths for 433MHz, 868MHz, 915MHz, and 2.4GHz Wi-Fi.
158. **Interactive MCU Pinout Explorer:** Visual pinout cheatsheets for ESP32-S3, RP2040, Arduino Nano, and STM32 with searchable pin functions (PWM, ADC, I2C, SPI).
159. **Datasheet PDF Quick-Annotator:** Built-in PDF reader with text search, pin diagram bookmarking, and snippet clipping into notes.
160. **KiCad Schematic & PCB Viewer:** Native read-only preview of KiCad schematics (`.kicad_sch`) and PCB layouts (`.kicad_pcb`) with interactive BOM highlighting.
161. **3D Printer Telemetry Bar:** Live MQTT/Moonraker status widget in the application header showing nozzle/bed temperatures, print progress percentage, and webcam snapshot.

### 3.17. Interactive Computational Notebooks & Dynamic Lab Dashboards (Jupyter & Observable Style)
162. **Executable Computational Code Blocks in Markdown Notes:**
    - Embed executable computational code blocks directly inside standard Markdown documents with interactive language tags (````python {run}````, ````js {run}````, ````lua {run}````, ````bash {run}````).
    - In-gutter 1-click execution button (`Shift+Enter`), execution order badges (`[1]`, `[2]`), execution timer (e.g. `12ms`), and "Run All Below" controls.
    - Persistent stateful execution kernels where variables, functions, and imports persist across cells within the same notebook document.
163. **Dynamic UI Widget Bindings (Reactive Sliders, Toggles, Knobs & Selectors):**
    - Markdown-native reactive widgets embedded via inline tags (e.g., `@slider(min=0, max=255, step=1, var="pwm_duty")`, `@toggle(var="relay_pin_12")`, `@dropdown(options=["9600", "115200"], var="baud_rate")`, `@knob(var="frequency_hz")`).
    - Moving a slider or toggling a switch immediately injects new values into the notebook kernel, re-computing formulas and updating live serial outputs or charts with zero UI hitching.
164. **Rich Computational Outputs & Interactive Scientific Plots:**
    - Native cell output rendering for interactive 2D/3D charts (via Plotly, Vega-Lite, and Apache ECharts), auto-paginated interactive data tables (DataFrames), audio spectrum visualizers, and rendered LaTeX equations.
    - Export rendered plots directly to SVG, PNG, or embed them into project build documentation with one click.
165. **Dynamic Dashboard Grid Layout Mode:**
    - Switch any markdown notebook into a responsive dashboard grid view with 1-click (`Super+D`).
    - Cells, markdown blocks, and output widgets automatically tile into customizable, resizable card tiles (gauges, metric cards, status LED lamps, toggle switchboards, and line charts).
    - Allows makers to rapidly construct bespoke test-jig cockpits, battery cycle monitors, or lab sensor dashboards without writing boilerplate web code.
166. **Embedded HTTP & API Request Runner (Postman/cURL Style):**
    - First-class API request blocks inside markdown (HTTP/REST, WebSocket, SSE, and GraphQL) with full header, query parameter, and payload customization.
    - Send requests directly to local lab devices (e.g., ESP32 REST servers, Klipper Moonraker API, Home Assistant endpoints) or external cloud APIs.
    - Real-time response inspection (status code, latency, headers, body formatting) with the ability to pipe response JSON payloads directly into downstream Python or JavaScript notebook variables.
167. **Reactive Graph Execution vs. Linear Step-by-Step Execution:**
    - Support for two distinct execution paradigms selectable per notebook:
      - *Reactive Graph Mode (Observable / Marimo style):* A Directed Acyclic Graph (DAG) traces variable dependencies. Editing an upstream variable or slider automatically cascades execution only to affected downstream cells.
      - *Linear State Mode (Jupyter style):* Traditional linear top-to-bottom step execution with manual cell control and kernel state restart capabilities.

### 3.18. Visual Flow Logic Editor & Automation Engine (Node-RED & n8n Style)
168. **Infinite Visual Automation Flow Canvas (Node-RED / n8n Style):**
    - Dedicated visual node-graph canvas pane embedded directly in the horizontal ribbon window manager.
    - Drag-and-drop nodes connected by animated Bezier curve wires showing live data packet pulses as messages flow between nodes.
    - Palette categories: *Triggers*, *Logic & Gates*, *Interpreters*, *Hardware & Serial*, *Network & API*, *File I/O*, *AI Prompts*, *UI & Notifications*, and *Custom Sub-Flows*.
169. **Universal Event Bus & Deep Trigger Matrix (Full Program Lifecycle Automation):**
    - Program-wide event bus allowing visual flows or automation scripts to fire triggers from almost any event inside Maker's Notebook:
      - **Document & File Lifecycle:** `on_file_save`, `on_file_edit` (debounced or per-keystroke), `on_file_open`, `on_file_close`, `on_file_create`, `on_file_delete`.
      - **Workspace & Window Focus:** `on_window_focus`, `on_window_blur` (gain/lose application focus), `on_column_focus`, `on_desktop_switch`, `on_app_idle_timeout`.
      - **Hardware & Bus Events:** `on_serial_data` (regex / byte sequence match), `on_serial_connect`, `on_serial_disconnect`, `on_mqtt_topic_receive`, `on_ble_advertisement`.
      - **Fabrication & Lab Events:** `on_print_start`, `on_print_layer`, `on_print_pause`, `on_print_finish`, `on_print_error`, `on_bed_temp_reached`.
      - **Toolchain & Build Events:** `on_compile_start`, `on_compile_success`, `on_compile_error`, `on_flash_success`, `on_flash_fail`, `on_cad_recompile`.
      - **Version Control Events:** `on_vcs_commit`, `on_vcs_push`, `on_vcs_branch_switch`, `on_vcs_tag`, `on_vcs_conflict`.
      - **Inventory & Stockroom Events:** `on_inventory_stock_change`, `on_inventory_low_stock`, `on_inventory_part_scan`, `on_inventory_spool_deduct`, `on_inventory_bom_reserve`.
      - **Time & Webhook Events:** Interval timers (`every 5s`), cron schedules (`0 8 * * *`), incoming local webhook listener (`http://localhost:port/webhook/...`), and global keyboard shortcuts.
170. **Comprehensive Notebook & Lab Bench Automation API:**
    - Automation nodes and scripts have full programmatic control over Maker's Notebook functionality:
      - Open, close, navigate, and resize ribbon columns or switch virtual desktops.
      - Programmatically create, edit, transclude, or append log entries to Markdown notes and BOM tables.
      - Adjust OpenSCAD parametric variables and trigger background headless rendering.
      - Re-run pre-sliced, verified calibration assets on 3D printers via Moonraker/OctoPrint/Bambu (new prints are dispatched from the user's slicer, per the slicer boundary in §3.8).
      - Trigger microcontroller firmware compilation and flashing via `arduino-cli` or PlatformIO.
      - Query inventory stock (`app.inventory.get_stock`), adjust stock quantities (`app.inventory.adjust_stock`), trigger pick-to-light bin illumination (`app.inventory.trigger_pick_to_light`), or dispatch webhooks (`app.inventory.dispatch_webhook`).
      - Send desktop notifications, chime sound effects, or trigger external shell commands.
171. **Multi-Language Embedded Script Interpreters:**
    - Built-in, zero-dependency sandboxed code execution nodes supporting four native interpreters:
      - **Python Interpreter:** Native Python environment via local virtualenv integration, with WebAssembly **Pyodide** fallback for isolated, zero-setup execution on mobile and browser.
      - **JavaScript / TypeScript Interpreter:** High-speed V8 / Deno core engine for desktop, coupled with an ultra-lightweight **QuickJS** sandboxed evaluator for instant event handling.
      - **Lua Interpreter:** High-performance, zero-overhead embedded **Lua 5.4 / LuaJIT** via Rust `mlua` for sub-millisecond automation scripts and tight loops.
      - **POSIX Shell & CLI Bridge:** Sandboxed command node for executing local bash, zsh, or powershell scripts with streaming stdout/stderr parsing.
172. **Visual Flow Debugger, Payload Peeking & Wire Breakpoints:**
    - Interactive inspect bubbles attached to wires showing real-time message payloads as structured JSON or raw bytes.
    - Per-node execution diagnostics: latency metrics (microseconds/milliseconds), invocation counter, error traces, and pause-on-wire breakpoints for step-by-step logic tracing.
173. **Sub-Flows & Modular Reusable Automation Libraries:**
    - Group complex node networks into clean, reusable single-block "Sub-Flow" components with configurable input/output pins.
    - Community library sharing: export and import flow recipes as human-readable JSON/YAML files stored in the project's `flows/` directory or embedded in markdown documents (````flow ... ````).

### 3.19. Universal File Engine, Archive Inspector & Document Cleanup Workbench
174. **Universal File Preview & Magic-Byte Signature Routing:** Sniffs file magic bytes to accurately detect and preview file formats even if extensions are missing or altered.
175. **In-Place Virtual Archive Inspector:** Mount and explore compressed archives (`.zip`, `.tar`, `.tar.gz`, `.tar.zst`, `.tar.bz2`, `.tar.xz`, `.7z`, `.rar` (read-only), `.gz`, `.zst`, `.bz2`, `.xz`) virtually without extracting to disk.
176. **Interactive Hex Grid & Binary Inspector:** Hex viewer with address offsets, hex columns, ASCII/UTF-8 sidebar, variable type inspector (`uint8`..`float64`), Shannon entropy graphs, and binary diffing.
177. **High-Performance Virtualized Structured Data Grid:** Rapid virtualized grid viewer for `.csv`, `.tsv`, `.parquet`, `.json`, `.jsonl`, `.yaml`, `.toml`, `.xml`, and `.kdl` with multi-column sorting and regex filtering.
178. **Universal Character Encoding Auto-Detection:** Backed by ICU/`encoding_rs` detecting UTF-8, UTF-16, Latin1, Windows-1252, Shift-JIS, GBK, etc., with manual override dropdown.
179. **Non-Destructive Byte Order Mark (BOM) Management:** Automatically detects, preserves, or strips UTF-8 and UTF-16 BOMs to prevent compiler/script errors.
180. **Line Ending Detection & 1-Click Normalization:** Status bar indicator (`LF`, `CRLF`, `CR`) with 1-click conversion and `.gitattributes` auto-enforcement.
181. **Trojan Source & Malicious Unicode Security Scanner:** Detects and flags zero-width spaces (`\u200B`), non-breaking spaces, Cyrillic homoglyphs, and bi-directional Unicode override attacks (`\u202E`, `\u2066`).
182. **Universal Tree-Sitter & CodeMirror 6 Syntax Highlighting:** 100+ language grammars spanning embedded C/C++, Rust, Assembly (ARM, RISC-V, AVR), OpenSCAD, KiCad S-expressions, G-code, Klipper `printer.cfg`, DeviceTree, Python, Lua, Shell, and SCPI.
183. **Document & Code Prettifiers / Formatters:** Prettier, clang-format, rustfmt, ruff/black, and shfmt integration with 1-click "Format Document" (`Shift+Alt+F`).
184. **Whitespace Sanitization & Cleanup:** Trims trailing whitespace, converts tabs to spaces or spaces to tabs, and collapses multiple blank lines.
185. **Log Sanitization & ANSI Escape Sequence Stripper:** 1-click scrubber removing ANSI color codes, VT100 control sequences, and carriage returns (`\r`) from raw serial and terminal logs.
186. **Data & Line Manipulation Tools:** Alphabetical/numerical line sorting, deduplication, regex line filtering, text wrap/unwrap, and table format conversions (CSV <-> TSV <-> Markdown <-> JSON).
187. **Case Conversion Utilities:** Instant case transformation across camelCase, snake_case, kebab-case, PascalCase, CONSTANT_CASE, and Title Case.
188. **Forensic Encoders, Decoders & Radix Tools:** Base64, Hex, URL, and HTML entity converters, endianness byte-swapper (16/32/64-bit), and live Binary/Octal/Decimal/Hex radix calculator.
189. **Cryptographic Checksums & Regex Extraction Workbench:** Instant MD5, SHA-1, SHA-256, CRC32, BLAKE3 checksum generator with vendor hash verifier, paired with a live regex testing and batch token extraction workbench.

### 3.20. Project Configuration Engine & Settings Studio (`.maker/config.json`)
190. **Master Project Configuration (`.maker/config.json`):** Self-contained JSON project configuration controlling model selection, compiler backends, hardware baud rates, and CAD slicer paths without global settings bleed.
191. **Per-Project AI Model Selector:** Specify which model to use for ghost-text inline completions (`local:<gguf-name>`, `cloud:<provider>/<model-id>`, a registry tier, or `disabled`) and chat reasoning (a registry tier or explicit model ID). Model IDs resolve through an updatable model registry so config never goes stale.
192. **Context Boundary Whitelist & Blacklist:** Explicit project-level file globs whitelisting source/CAD files while blacklisting secrets, `.env`, and private credentials from ever touching model contexts.
193. **Multi-Toolchain & Compiler Backend Selector ("If Any"):** Select active build systems per project (`none`, `arduino-cli`, `platformio`, `cmake`, `make`, `cargo`, `custom_script`) or toggle compilers off entirely for pure CAD/notes builds.
194. **Microcontroller Target Architecture & Board FQBN:** Configure target board FQBN (`esp32:esp32:esp32s3`, `rp2040:rp2040:pico`), custom preprocessor defines, and flash tool (`esptool`, `probe-rs`, `picotool`, `openocd`).
195. **Custom Build & Flash Script Runners:** Execute bespoke shell scripts for proprietary hardware builds with regex-based syntax error line parsing.
196. **Project CAD & Slicer Machine Profile:** Specify OpenSCAD Manifold multi-threading settings, external slicer binary path, build volume bounds `[x,y,z]`, and nozzle diameter per project.
197. **Hardware Lab & Default Serial Profile:** Set default USB serial device, baud rate (`115200`), DTR/RTS reset line behavior, and registered SCPI lab equipment.
198. **Interactive Project Settings Studio UI (`Ctrl+,`):** Tabbed graphical configuration wizard with live environment detection (`✓ arduino-cli detected`, `✓ arm-none-eabi-gcc detected`, `✓ OrcaSlicer detected`) and 1-click install suggestions.
199. **Version-Controlled Project Portability:** Pure JSON schema enabling team members and CI pipelines to clone repositories and inherit identical toolchains and build rules immediately.

### 3.21. Extensible Plugin Architecture, AI Plugin Forge & Security Sandbox
200. **Dual-Tier Isolated Plugin Sandboxes (Wasmtime WASI & QuickJS):**
    - High-performance, memory-isolated runtime architecture executing compiled plugins in native Rust **Wasmtime WASI** sandboxes (zero ambient host access) and script/UI plugins in hardened **QuickJS** JavaScript isolates with stripped `eval`, dynamic constructors, and shared memory buffers.
201. **Zero-Trust Capability Model & Hardware Safety Interlocks (`cap:*`):**
    - Granular capability declarations in `plugin.json` (`cap:inventory.read/write`, `cap:serial.read/write`, `cap:scpi`, `cap:net.domains`, `cap:fs.project_only`, `cap:ui.ribbon`).
    - Explicit network domain whitelisting (wildcard `*` blocked without elevated consent).
    - Hardware safety interlocks strictly clamp serial/SCPI voltages and currents, with an emergency stop button severing all plugin access instantly.
    - Android/iOS-style interactive permission approval modal on installation or privilege escalation.
202. **Interactive Pre-Install Source Code Inspector & Action Reality Check:**
    - Read-only pre-install drawer inspecting full plugin source code (TypeScript, JavaScript, HTML/CSS), WebAssembly Text format (`.wat`) disassembly for compiled WASM with exported/imported symbol tables, and package asset file trees before install or execution.
    - Dynamic action manifest extracting all registered Event Bus hooks, Automation API calls, and outbound network domains, cross-referencing capabilities to code lines and flagging over-permissioning or undeclared API attempts.
203. **Model-of-Choice AI Security Audit & Behavioral Verification Engine:**
    - Option to route complete plugin source code and `.wat` disassembly through **any model of the user's choice**: 100% offline local models (`llama.cpp`, e.g. `local:qwen-2.5-coder-32b`) with zero bytes leaving the machine, or frontier cloud reasoning models (the frontier reasoning tier (`registry:reasoning`)) protected by Privacy Firewall pre-flight token/payload estimates.
    - Rigorous security analysis assessing code obfuscation, covert telemetry, hardware interlock safety (verifying serial/SCPI payloads cannot damage instruments or override limits), and capability justification.
    - Generates an interactive Security Report Card (`plugin.audit.json` / `audit.md`) with risk ratings (0–100), plain-English behavioral summary, clickable line-by-line code annotations, and an enforced pre-execution user approval gate (`Approve & Install`, `Approve Restricted`, `Re-Audit with Different Model`, `Reject & Delete`).
204. **Automated Static AST, Bytecode Analysis & Resource Watchdogs:**
    - Automated pre-install static scanner disassembling WASM for forbidden imports and analyzing JS/TS ASTs for obfuscated strings, dynamic `eval`/`Function()` constructors, Trojan Source bidi Unicode overrides (`\u202E`), zero-width spaces, and hardcoded exfiltration IPs.
    - Active runtime quotas (64MB default RAM ceiling, 128MB hard kill), 10ms execution slices to eliminate UI hitching, and a global emergency kill switch (`Ctrl+Alt+Shift+K`).
205. **AI Plugin Forge Studio (Natural-Language Prompt-to-Plugin Generator):**
    - Built-in prompt-to-plugin wizard (`Ctrl+Shift+P` -> "AI Plugin Forge") allowing makers to describe custom plugins in natural language (e.g., custom supplier price checkers, WLED pick-to-light drivers, proprietary serial decoders, ribbon widgets).
    - AI automatically synthesizes typed `plugin.json` manifests, TypeScript or Rust/WASM source files, configuration UI schemas, and test suites.
206. **Sandboxed In-App Testing Workbench & Virtual Hardware Simulator:**
    - Live development workbench with sub-second hot-reloading inside the ribbon.
    - Built-in hardware simulator providing virtual serial loopbacks, mock SCPI instruments, and test inventory databases for safe verification without physical hardware.
207. **Single-File Package Format (`.maker-plugin`) & Cryptographic Developer Signing (Ed25519):**
    - High-ratio Zstandard-compressed container bundling manifest, binary/script assets, documentation, and metadata.
    - Cryptographic developer signing with Ed25519 keys (`signature.sig`) verified by Maker's Notebook prior to unpacking.
208. **Four-Tier Trust Model & Security Badges:**
    - Explicit trust categorization: Tier 1 (Official Core), Tier 2 (Verified Community with audited source), Tier 3 (Local / Self-Authored developer mode), Tier 4 (Untrusted / Unsigned with blocked execution and warning banner).
209. **Community & Air-Gapped Federated Plugin Registry (`Ctrl+Shift+X`):**
    - In-app graphical marketplace browser with category filters, permission manifests, audit badges, 1-click install, and rollback.
    - Federated architecture supporting custom private/enterprise registries and 100% offline drag-and-drop sideloading into `.maker/plugins/`.

### 3.22. Universal Radio Studio, SDR Signal Decoders & RF Bench
210. **Universal Radio Programmer, Codeplug Studio & Memory Channel Editor:** Declarative codeplug schema (`.maker-radio-codeplug.json`) unifying analog FM and digital (DMR, P25, NXDN, C4FM) memory channels; multi-cable USB Serial programming bridge (FTDI, CH340, CP2102, PL2303); CHIRP-compatible memory image drivers (`.img`, `.dat`, `.csv`) and binary serializers for 30+ transceivers (Baofeng UV-5R/Plus, Quansheng UV-K5/K6, AnyTone AT-D878UV, Yaesu FT-60/65/70, Icom IC-705/ID-51/52, Kenwood, TYT, Retevis); cross-vendor codeplug migration engine with band-limit clamping; and live RepeaterBook/RadioReference GPS directory sync.
211. **Hackable Radio Bootloader Flasher & Custom Firmware Studio:** Direct 1-click serial bootloader flasher for open-source microcontroller radios (Quansheng UV-K5/K6 community firmwares: Egzumer, IJV, Fagoci, OEFW; TYT OpenRTX); wideband reception frequency unlock (18–1300 MHz); custom boot logo 128x64 monochrome pixel canvas; and battery ADC calibration curve tuner.
212. **Software Defined Radio (SDR) Lab, Real-Time Waterfall & Multi-Protocol Decoders:** Zero-overhead Rust SDR transports (RTL-SDR v3/v4, HackRF One, Airspy, PlutoSDR, LimeSDR, `rtl_tcp`); 60/120fps WebGPU waterfall and spectrum analyzer with SIMD FFT (2048–16384 pts); dynamic amateur/aviation/marine/ISM band plan overlays; analog demodulators (AM/NFM/WFM/USB/LSB/CW); digital protocol decoders for DMR Tier I/II with open vocoder pipeline, P25 Phase 1 C4FM/NAC, ADS-B 1090 MHz aircraft radar with OSM map overlay, AIS marine vessel tracking, ACARS/VDL2, NOAA APT false-color weather satellite synchronizer, Meteor-M2 LRPT QPSK, ISS SSTV image decoder, APRS 1200/9600 AX.25 packet decoder/gateway, FT8/FT4 weak-signal engine, and 200+ ISM device decoders via integrated `rtl_433`.
213. **Off-Grid LoRa Mesh Radio Workbench (Meshtastic & Reticulum RNS):** Multi-transport hardware bridge (USB Serial, BLE, Wi-Fi/TCP) for Meshtastic nodes (Heltec, T-Beam, T-Echo, RAK4631); live force-directed mesh topology visualizer; offline vector map GIS overlay; tabbed encrypted messaging console with delivery ACK and traceroute; and Reticulum Network Stack (RNS) nomadic encrypted peer-to-peer transport node.
214. **RF Test Bench, NanoVNA Vector Network Analyzer & TinySA Bridge:** High-speed USB bridge to NanoVNA (H/H4, V2, LiteVNA); real-time S11/S21 sweeps; interactive Smith Chart ($R + jX$); VSWR curves; automated antenna resonance tracker; automated $L/C$ impedance matching network synthesizer; TDR cable fault locator; Touchstone `.s1p`/`.s2p` import/export; and TinySA spectrum analyzer bridge with harmonic distortion and spur checks.
215. **Ham Radio Transceiver Rig Control (Hamlib CAT), Satellite Pass Tracker & Space Weather Logbook:** Hamlib `rigctl` client (USB/TCP) for 400+ transceivers with interactive VFO dial and watchdog-safe PTT; SGP4/SDP4 satellite orbit pass predictor with polar radar horizon plot and real-time Doppler shift VFO tuning; automated antenna rotator steering (Yaesu GS-232, Easycomm); ADIF 3.x station logbook with Maidenhead grid distance/bearing calculation and QRZ/HamQTH lookup; and live NOAA SWPC space weather widget (SFI, SSN, A/K index, MUF predictions).
218. **Audio & Baseband RF Signal Inspector, Offline Decoder & I/Q Recording Forensics:** Import and forensic analysis of standard audio containers (`.wav`, `.flac`, `.ogg`, `.mp3`) and SDR baseband recordings (SigMF `.sigmf-data`/`.sigmf-meta`, stereo I/Q WAV, raw 8/16-bit I/Q); time-domain waveform oscilloscope with zero-crossing frequency detection; audio-frequency spectrogram (0–96 kHz) with adjustable FFT windows and variable bandpass filter handles; offline audio decoders for sub-audible tones (CTCSS detector, DCS octal decoders), DTMF/Selcall dialing logs, APRS 1200 baud Bell 202 AFSK packet telemetry, Slow Scan TV (SSTV) image reconstruction, NOAA APT 137 MHz weather satellite line synchronization and false-color cloud imaging, Morse code (CW) text transcriber, and weak-signal modes (FT8, FT4, RTTY, PSK31); virtual SDR I/Q playback engine with time scrubbing, variable-rate playback, constellation diagram (I/Q scatter plot for PSK/QAM/FSK), 99% occupied bandwidth (OBW) power calculations, transmitter frequency deviation meters, and digital bit-slicing symbol extraction.

### 3.23. Universal Internet Protocol Transfer Hub & Local P2P Sharing Engine
216. **Universal Multi-Protocol Internet Transfer Engine (HTTP/3, FTPS, SFTP, WebDAV, Rsync, S3, TFTP, MQTT, BitTorrent, IPFS):** Asynchronous non-blocking transfer worker pool in Rust supporting HTTP/1.1, HTTP/2, HTTP/3 (QUIC), FTP/FTPS (explicit TLS), SFTP/SCP, WebDAV remote mounts, Rsync differential delta-transfers, AWS S3 / MinIO compatible object storage, TFTP client/server for PXE and network recovery, MQTT v3.1.1/v5.0, CoAP, embedded BitTorrent engine, and IPFS gateway client.
217. **Zero-Config Local P2P Discovery & Lan-Drop Sharing Engine:** Multi-tier zero-cloud peer discovery via mDNS/DNS-SD (`_makers-notebook._tcp`), BLE proximity beaconing, and SSDP; Ed25519 node identities; LocalSend/AirDrop-style end-to-end encrypted direct peer transfers (TLS 1.3/Noise Protocol + ChaCha20-Poly1305); visual SAS PIN / QR-code pairing verification; 1-click ribbon file/project drop; and BitTorrent Local Peer Discovery (LPD) LAN swarming.

### 3.24. Embedded Hardware In-Circuit Debugger & Probe Studio (SWD, JTAG & probe-rs)
219. **Native Hardware Debug Probe Engine & Ribbon Debugger (SWD, JTAG, probe-rs, CMSIS-DAP):** Zero-overhead native Rust debug engine powered by `probe-rs`, eliminating complex GDB/OpenOCD daemon setup; native support for CMSIS-DAP v1/v2 (Picoprobe, DAPLink, micro:bit), Segger J-Link, ST-Link v2/v3, ESP-Prog, and Raspberry Pi Debug Probe; interactive hardware breakpoints, data watchpoints, call stack unwinding, step-over/into/out, and disassembly view mapped to C/C++/Rust source; and non-intrusive live memory inspection and variable graphing without halting target CPU cores.
220. **Peripheral Register Bitfield Explorer (CMSIS-SVD) & Real-Time Transfer (RTT) High-Speed Logger:** Automated CMSIS-SVD register map indexing for STM32, ESP32, RP2040, nRF52, SAMD, and RISC-V architectures with searchable tree of peripherals (RCC, GPIO, TIM, ADC, SPI), interactive live bitfield definitions, value polling, and bitmask writes; and multi-channel Segger RTT / probe-rs RTT high-speed logging reading directly from target microcontroller circular RAM buffers at microsecond latencies without UART hardware baud-rate bottlenecks.

### 3.25. Automotive, Industrial & Robotics Bus Studio (CAN Bus, CAN FD, LIN & Modbus)
221. **High-Speed CAN & CAN FD Packet Sniffer, DBC Signal Decoder & Transmit Injector:** Native Linux SocketCAN (`can0`, `vcan0`), Candlelight / CANable (`gs_usb`), PCAN-USB, and serial slcan adapter support; high-throughput packet sniffer with microsecond delta timestamps, bit-rate switching (CAN FD up to 5 Mbps, 64-byte payload), message ID filtering, and byte-difference highlighting; Vector DBC database loader (`.dbc`) translating raw arbitration IDs and bitfields into physical engineering signals (RPM, battery pack voltage, motor inverter temperature, steering angle) with real-time gauges and time-series plots; and interactive transmit scheduler and cyclic frame injector (1ms to 10s intervals) with dynamic checksum and rolling counter synthesizers for ECU reverse engineering.
222. **Automotive OBD-II Diagnostic Scanner, DTC Code Workbench & Industrial Modbus RTU/TCP:** Standard SAE J1979 OBD-II diagnostic interrogation over CAN; live PID telemetry dashboard (coolant temp, engine load, fuel trim, MAF); read and clear Diagnostic Trouble Codes (DTCs) with offline database of SAE and manufacturer-specific definitions; and Industrial Modbus RTU (RS-485 serial) and Modbus TCP master/client engine with configurable polling tables for holding/input registers and coils, live register visualization, and manual coil toggle workbench.

### 3.26. Radiometric Thermal Imaging, Hotspot Tracker & Optical Inspection Bench
223. **Radiometric Thermal Camera Workbench & Automated Thermal Runaway Watchdog:** Direct USB/UVC radiometric video streaming supporting FLIR Lepton (via PureThermal), InfiRay P2 Pro / T2L, Seek Thermal Compact/Shot, and MLX90640 $32 \times 24$ sensor arrays; dynamic false-color thermal palettes (Ironbow, Rainbow, Inferno, Black Hot, White Hot) with auto-scaling or manual min/max temperature window locking; real-time auto-tracking spot crosshairs (hottest spot, coldest spot, center probe) in $^\circ\text{C}$, $^\circ\text{F}$, or $\text{K}$; interactive ROI measurement boxes and thermal gradient line probes; and safety-critical thermal watchdog linked to the event bus (`on_thermal_alarm`) halting serial power tests or triggering an audible/visual alarm if any component exceeds a safe operating temperature threshold.
224. **Digital Soldering Microscope Studio, Calibrated Optical Metrology & SMD Laser OCR:** 60fps UVC microscope streaming with digital pan, digital zoom, crosshair reticles, and multi-point calibration for precise micrometric pad pitch / solder fillet measurements; focus stacking / depth-of-field synthesis merging multiple macro exposures at different focal planes into an ultra-sharp, all-in-focus inspection photo of dense PCBA assemblies; Golden Sample comparator providing split-screen and flicker comparison between a reference design and newly assembled PCB to quickly detect missing parts, backwards polarized tantalum caps, or solder bridges; and macro IC laser marking OCR featuring adaptive contrast filters and local OCR engine paired with an offline SMD package code dictionary to resolve cryptic top-markings (e.g. "A7W", "S4", "1AM") to full manufacturer part numbers and pinouts.

### 3.27. Battery Cycler, Cell Characterization & Automated Lab Power Bench
225. **Automated Battery Capacity Cycler, Internal Resistance ($R_{dc}$) & Degradation Profiler:** Programmable DC electronic load integration (Rigol DL3000, Siglent SDL1000X, Korad, Atorch DL24, ZK-4KX) via SCPI, Modbus, or serial protocols; automated constant current (CC), constant power (CP), and constant resistance (CR) discharge testing with cutoff voltage watchdogs and automatic thermal emergency cutoffs; real-time Coulomb counter and true energy integration (mAh and Wh); DC pulse internal resistance calculation ($R_{dc} = \Delta V / \Delta I$); and multi-cycle endurance degradation logging ($SOH$ vs. cycle number).
226. **IoT Sleep-Current Profiler & Power Delivery (USB-PD / QC) Protocol Trigger:** High dynamic range sub-microamp current logging (Nordic Power Profiler Kit II / Otii Arc / Joulescope bridges) to profile IoT sleep states (nA to µA) and active RF transmission spikes (mA to A), with automated battery lifetime projection in days/months; and USB Power Delivery (USB-PD 2.0/3.0/3.1 EPR) and Qualcomm Quick Charge hardware trigger control (via FNB58, KM003C, or CH224K bridges) allowing the workbench to request fixed voltages (5V, 9V, 12V, 15V, 20V, 28V, 48V) and PPS variable voltage steps directly from the UI.

### 3.28. Subtractive Fabrication Workbench: CNC Milling, PCB Isolation & Laser Toolpath Studio
227. **Subtractive CNC Milling, PCB Isolation Routing & Auto-Leveling Heightmap Engine:** Universal motion controller bridge for GRBL 1.1, FluidNC, Marlin, and LinuxCNC over USB serial or WebSocket/Telnet; integrated Gerber-to-Gcode isolation milling generator (`.gbr` to isolation toolpaths) with Voronoi and offset contours, rubout clearing for high-voltage clearances, and Excellon drill-to-Gcode converter; and surface auto-leveling heightmap probing matrix probing PCB copper surface irregularities with touch probes and warping Z-coordinates in real-time to guarantee consistent 0.05mm isolation trace depth across uneven FR4 blanks.
228. **Laser Engraving / Cutting Toolpath Studio & 3D CNC Backplotter:** 2D vector ingest (SVG, DXF) with layer-based speed, laser power (PWM $S$-value), and pass count assignments; kerf compensation algorithms; and lead-in/lead-out trajectory smoothing; and interactive 3D G-code backplotter with rapid traverse collision detection, workpiece boundary envelopes, soft/hard limit verification, and live tool position tracking.

### 3.29. TinyML & Edge AI Studio: Sensor Data Harvesting & Microcontroller Model Export
229. **High-Rate Sensor Telemetry Harvester & Dataset Labeling Studio:** Multi-channel synchronized data collection from MCU sensors (accelerometer, gyroscope, microphone, vibration, current) over USB serial or probe-rs RTT directly into structured, timestamped dataset files (`.maker-dataset`); and integrated interactive waveform scrubber, segment selector, and class labeling interface (e.g., gesture classes: "shake", "tap", "wave", or machinery states: "normal", "bearing_fault").
230. **Embedded DSP Feature Extractor, Model Quantizer & C-Array Code Generator:** Real-time DSP preprocessing pipeline: Fast Fourier Transform (FFT), Mel-Frequency Cepstral Coefficients (MFCC), filter banks, and peak detection implemented in high-performance Rust/WASM; 1-click INT8 quantization and export to lightweight C header arrays (`model_data.h`) ready for TensorFlow Lite for Microcontrollers (TFLite Micro), MicroTVM, and NNoM, with live on-device inference benchmarking (latency in microseconds, SRAM and flash memory usage).

---

## 4. Phased Development Roadmap

> Authoritative checklist with dependency rules and milestones: [`roadmap-detailed.md` §5](roadmap-detailed.md). This is a condensed mirror.

**Legend:** `[x]` done (parts left out are named, with the ADR) · `[-]` closed by decision (see ADR) · `[ ]` open.

**Milestones:** **v0.1 "Bench Alpha"** = Phases 1, 5 (Arduino core), 10 (serial monitor) · **v0.2 "Notebook"** = 2, 3, 6, 7 · **v0.3 "Assistant"** = 4, 8, 9 · **v1.0** = 10 (full), 11, 12 · **Post-1.0** = 13.

### Phase 1: Core Shell, Window Manager, Config Engine, Event Bus & File Engine Core
- [x] Tauri 2.0 scaffold, WebGL2 baseline renderer (WebGPU optional), COOP/COEP cross-origin isolation, first-run graphics self-test. *Status: WebGL2 viewports (3D preview, mesh viewer), COOP/COEP with an end-to-end isolation check, first-run self-test (WebGL2 readback, WebGPU, isolation, SharedArrayBuffer) and safe-rendering switch in Settings → Graphics. WebKitGTK reports isolation but has no SharedArrayBuffer.*
- [x] Editor core: CodeMirror 6 (decided, §2.5 R14); atomic debounced saves; micro-versioning time-machine. *Status: CodeMirror 6, atomic saves, debounced autosave and local file history (`mn-history`, History in the editor header).*
- [x] Read-only Git status via `git2-rs` (needed by the v0.1 status panel; the full VCS adapter stays in Phase 6).
- [x] Markdown editor core with split preview, wiki-links, backlinks. *Status: preview beside the source with wiki-links and backlinks.*
- [x] **Scrollable ribbon window manager:** kinetic panning, vertical splits, fullscreen/reorder, multi-project virtual desktops (`Super+1..9`) with persisted state. *Status: tab bar with drag reorder, maximize (`Ctrl+K F`), vertical stacks with a resizable gutter (`Ctrl+K ↓/↑`), momentum panning, distance-based culling, desktops on `Ctrl+K 1`–`9` (`Super` keys unbound pending AUDIT.md).*
- [x] **Config Engine** (`.maker/config.json`, schema versioning/migrations) and basic Settings Studio with toolchain discovery.
- [x] **Event Bus core** with the canonical topic registry.
- [x] **File Engine core:** magic-byte sniffing, encoding/BOM/line-ending handling, Trojan Source scanner, tree-sitter highlighting. *Status: done, plus a reopen-with-encoding override. Highlighting uses Lezer, which comes with CodeMirror 6 (§2.5 R14), instead of tree-sitter.*
- [x] Omnisearch over plain SQLite FTS5 (rebuildable, unencrypted; encrypted cache.db moves to Phase 7/8, see detailed §3.4.5). Previously: Encrypted Embedded SQL Cache & Omnisearch Engine (`cache.db` / SQLCipher with FTS5, AST symbols, preview thumbnails, and `mlock` memory protection), Backup & Snapshot Manager, Project Dashboard.
- [x] *Moved to Phase 8 and done there:* selective note encryption (`#encrypted`).
- [x] CI benchmark harness for the latency budgets. *Status: `mn-bench --check crates/mn-bench/budgets.json` fails CI when a p95 ceiling is exceeded. Rust hot paths only; ceilings are first values from a developer machine.*

### Phase 2: Visual Workspaces (Mindmaps & Kanban) & Advanced File Tools
- [x] Markdown-native mindmap engine with bi-directional sync and SVG/PNG/PDF export. *Status: PDF is a single-page image PDF.*
- [x] Markdown-native Kanban with drag-and-drop, metadata chips, board/raw toggle, and global task aggregator. *Status: global task aggregator included; board and aggregator exercised in the real app by `tests/e2e/run.py`.*
- [x] Unified Engineering Calendar, Task Studio (`Ctrl+Shift+C`) with Markdown `- [ ]` sync, CalDAV / `.ics`, and shop maintenance reminders. Event triggers are enabled per target as it ships: compile/flash after Phase 5, VCS commits after Phase 6, SCPI sweeps after Phase 10, AI budget actions after Phase 8. *Status: Month/Week/Day/Agenda/Timeline views with `start:` spans and drag to reschedule, maintenance, `.ics`, CalDAV VTODO two-way sync (password in the OS keychain), and triggers (time or event → template, note or notification; never hardware). `Ctrl+K C`; `Ctrl+Shift+C` stays with the editor.*
- [x] Archive inspector (`.rar` read-only), hex/binary inspector, structured data grid. *Status: zip/tar/tar.gz/tar.zst/7z, `.rar` through `bsdtar` or `7z` (needs one installed), hex + type inspector + entropy + binary diff, CSV/TSV/JSON/Parquet grid.*
- [x] Document Cleanup Workbench (formatters, sanitizers, encoders, hashes, regex). *Status: `Ctrl+K B`.*

### Phase 3: Templating & Report Generator (AI hooks stubbed)
- [x] Minijinja engine, input forms, `file.read`/`files.match` transclusion.
- [x] `AiProvider` trait with `{{ ai.prompt(...) }}` stubbed until Phase 8.
- [x] Template playground (dry-run, token estimate); built-in firmware-doc, test-report, changelog, BOM templates. *Status: `Ctrl+K R`.*

### Phase 4: Transfer Hub, Wireless MCU OTA & Slicer Ingest
- [x] Transfer queue UI; wireless OTA (ESP32, Pico W, STM32 HTTP boot, mDNS discovery). *Status: queue, downloads and wireless OTA done (ADR 0009).*
- [x] Universal multi-protocol Internet transfer engine (HTTP/3 QUIC, FTPS, SFTP, WebDAV, Rsync deltas, S3/MinIO, TFTP client/server, MQTT/CoAP, BitTorrent, IPFS). *Status: HTTP/1.1 and HTTP/2, FTP/FTPS, WebDAV, S3/MinIO, TFTP client and server, rsync, MQTT, `ipfs://` via a gateway; SFTP in the Remote lab. HTTP/3, BitTorrent, CoAP and a native IPFS node cut (ADR 0012).*
- [x] Zero-config local P2P discovery & Lan-Drop sharing (mDNS/DNS-SD, BLE proximity, TLS+ChaCha20, visual SAS PIN/QR verification, LPD LAN swarming). *Status: mDNS discovery, Ed25519 identities, signed X25519 handshake with ChaCha20-Poly1305, 6-digit code on both screens, explicit accept (ADR 0012). BLE, QR and LPD cut.*
- [x] Chunked HTTP downloader with SHA-256 and resume; background toolchain installs. *Status: resume and SHA-256 verification; arduino-cli install verified against the release checksums. Single stream, not segmented.*
- [x] Slicer handoff (`Ctrl+Shift+S`) and G-code header metadata watcher. *Status: `Ctrl+Shift+S`; OrcaSlicer, PrusaSlicer, Bambu Studio, SuperSlicer, Cura; header summaries for PrusaSlicer/Orca/Bambu/Cura G-code.*
- [x] Printer telemetry listener, print-finish webcam snapshot to `build_log.md`; optional calibration re-run dispatch. *Status: Moonraker, OctoPrint and Bambu Lab (MQTT, read-only, certificate pinned) telemetry, snapshot to the build log, calibration re-run with confirmation (not on Bambu).*
- *Moved:* SFTP queue → Phase 6; Spoolman deduction → Phase 9.

### Phase 5: Embedded Code Studio & Arduino Toolchain
- [x] `arduino-cli` (gRPC daemon), board/port selectors, Board & Library Managers, one-click Verify & Upload, serial handoff. *Status: all over `arduino-cli --json`; the gRPC daemon was evaluated and not used (ADR 0010).*
- [x] PlatformIO runner; Clangd LSP; host PTY terminal; binary/disassembly inspector. *Status: `pio run` with environment detection, clangd over stdio (diagnostics, completion, hover, go to definition), PTY terminal in the dock, ELF/HEX inspector with objdump disassembly (ADR 0010).*
- [x] `cmake`/`make`/`cargo`/`custom_script` backends from the Config Engine. *Status: `crates/mn-build`, with GCC/Clang, Cargo JSON and custom-regex diagnostics.*

### Phase 6: Multi-VCS Hub (Git, jj, Fossil) & Remote Lab
- [x] VCS adapter trait; commit graph, staging/stash, diff inspector, branch switcher (`Ctrl+B`). *Status: Version control column (`Ctrl+K G`; `Ctrl+B` reserved by ADR 0003): commit graph, staging and stash (Git), undo (jj, Fossil), redo (jj), branches, diff viewer, AI "Suggest message", remotes with fetch/pull/push, tags (Git, Fossil), merge with a conflict panel (ours/theirs/mark resolved/abort; snapshot taken first). Network operations use each engine's CLI, so the SSH agent and credential helpers work; a vault key can be bound per remote URL.*
- [x] Git (`git2-rs`), Jujutsu (pinned `jj-lib`, CLI fallback), Fossil (CLI). *Status: jj through its CLI only.*
- [x] Path-based multi-VCS routing and coordinated multi-commit.
- [x] SSH terminal, SFTP browser with live editing and batch queue, port forwarding. *Status: `Ctrl+K L`.*
- [x] Encrypted SSH Key Vault with per-host and per-remote key binding. *Status: `crates/mn-keyvault`: AES-256-GCM vault under Argon2id, Ed25519/RSA generation, import/export, `ssh-copy-id`, per-host keys, and per-Git-remote keys now used for fetch/pull/push (written to a 0600 temp file for the one command, then wiped). Opt-in OS keychain unlock for the key vault (also the response vault and CalDAV).*

### Phase 7: Parametric CAD Studio (OpenSCAD + Manifold)
- [x] OpenSCAD WASM worker (benchmark threaded vs single-thread), WebGL2/WebGPU viewport. *Status: OpenSCAD 2025 WASM + Manifold worker and WebGL2 viewport (ADR 0005). Threaded WASM and WebGPU cannot run in WebKitGTK 2.54 (no SharedArrayBuffer, no navigator.gpu); a million drawn triangles orbit at p95 7 ms, so offscreen rendering is not needed (ADR 0013).*
- [x] Parameter Customizer, calipers, cut planes, STL/3MF/OBJ viewers, lazy STEP, G-code inspector, print-volume checker. *Status: STEP via lazy-loaded `occt-import-js` (OpenCASCADE WASM, 64 MiB gate).*
- [x] Library Manager with bundled offline libraries and CodeMirror 6 introspection. *Status: 1-click install, autocomplete/hover, "Add to project" (`.maker/libraries/`) and Export/Import bundle for offline machines; libraries are not shipped in the app (ADR 0013).*
- [x] Visual 3D CAD diff and KiCad schematic/PCB diff. *Status: mesh/SCAD overlay diff and in-house KiCad 6–9 renderer and diff (`mn-kicad`). The working-tree viewer navigates nested and reused schematic sheets with instance-specific probing and BOMs. Revision overlays navigate nested and reused schematic instances, comparing the selected sheet against its counterpart in the owning VCS revision. The schematic picker includes the 30 most recent route commits (including child-only edits) plus recent root-file history. The overlay reports changes per selected sheet, supports one-sided roots and instances, and reports broken links and route escapes.*
- [x] **Visual Box, Bin & Enclosure Studio ("Hinged Box & Bin Maker"):** Direct 3D on-mesh interactive dimension handles, floating measurement pills, recursive compartment subdivision (`+ Column`, `+ Cross-divider`), and synchronized "Open box", "Closed box", and "Print layout" views. *Status: Box studio (`Ctrl+K Z`): dimensions, shape presets (rounded, sharp, circle, oval, hexagon, heart), cap/hinged/no lid, recursive compartments in a 2D floorplan (+ Column, + Cross-divider, drag dividers, remove section), finger scoops, dividers in the lid, magnets, Gridfinity base, label slot, and Open/Closed/Print layout views; writes a `.scad` that round-trips with hand edits. On-mesh Width/Depth/Height/Wall handles and SVG/DXF outlines with holes and nested islands added (ADR 0013).*
- [x] **Composable Stackable Box & Enclosure Library (`mn_box.scad`):** Modular preset functions for shells, print-in-place hinges, snap latches, magnetic closures, scoop-bottom dividers, and Gridfinity adapters. *Status: `crates/mn-cad/scad/mn_box.scad`, bundled and installed at startup: shells with draft, lids, recursive dividers with scoops, print-in-place and pinned hinges, snap latches, magnet pockets, sliding lid, Gridfinity feet with magnets, gasket channel, insert bosses and label slots; all render as valid 2-manifolds with native OpenSCAD 2021 and the built-in 2025 engine.*

### Phase 8: Dual-Tier AI, Hardware MCP & Hardened Response Vault
- [x] Model registry supporting arbitrary local weights (0.5B to 70B+ MoE, GGUF/SafeTensors/ONNX, CUDA/Metal/Vulkan/mmap), speculative decoding, and seamless local ↔ cloud switching for chat (`Ctrl+M`) and autocomplete (`Ctrl+Shift+M`). *Status: registry, discovery and local/cloud switching done; weights and GPU backends are the external local server's. Speculative decoding cut (ADR 0006); `Ctrl+M` unbound (ADR 0003).*
- [-] Local `llama.cpp` / ONNX runtime with KV pre-warm, dynamic VRAM layer offloader, and latency telemetry sparkline. *Status: embedded runtime, KV pre-warm and VRAM offloader cut (ADR 0006). The latency sparkline is built: TTFT and tok/s for chat and ghost text in the chat header.*
- [x] Privacy firewall, sensitive-file masking, Live Payload Inspector — before any cloud provider is enabled. *Status: `mn-privacy`, Payload Inspector in the chat column.*
- [x] Cloud chat panel, context chips, inline diff reviewer. *Status: `Ctrl+K A`; also ghost text, commit-message suggestion and file summaries.*
- [x] **Account pool & failover:** API keys and local endpoints only (no consumer-subscription pooling), quota telemetry, fallback matrix, cooldowns, no cross-privacy failover. *Status: `mn-ai`; tested against mock servers only.*
- [x] Hardened Response Vault (ChaCha20-Poly1305/zstd/Argon2id, FIDO2, `mlock`, `zeroize`, panic switch). *Status: all but FIDO2 (cut, ADR 0006); records are zstd-compressed before encryption; opt-in OS keychain unlock.*
- [x] Selective note encryption (`#encrypted`) with passphrase, recovery key and in-memory decryption (moved from Phase 1). *Status: Encrypt… in the editor header.*
- [x] MCP client and hardware server with per-device safety profiles and per-session approval. *Status: `mn-mcp`: gateway, stdio server and client, approvals, audit log. Read-only tools plus firmware flash; SCPI and power tools wait for Phase 10.*
- [x] Dual human/AI worktree environments; optional `.maker/ai/` metadata with kill switch. *Status: AI sandbox as an overlay directory with a merge inspector instead of VCS worktrees (ADR 0007); `.maker/ai/meta/` sidecars with the `ai_metadata: false` kill switch.*
- [x] Cybernetic Co-Creation master toggle (`Super+Shift+A`, zero-drain standby), sub-5ms custom head difficulty router, and 4-tier cascading model escalation ladder (Hard Logic -> Tiny SLM -> Mid-Tier -> Frontier Reasoning). *Status: switch with standby (`Ctrl+K I`) and the hard-logic gate done; router and escalation ladder cut (ADR 0006); `Super+Shift+A` pending AUDIT.md.*
- [-] AI Token Allocation, Autonomous Project Sprints & "Token Dump" Studio (`.maker/ai_budget.json`) with hard token/dollar caps, high-ROI dump optimizer (tests, refactoring, docs), and live burn-down gauges. *Status: caps, ledger, gauges and the 90% warning are built; autonomous and scheduled sprints cut (ADR 0006: unattended AI work).*

### Phase 9: Material Inventory, Gridfinity, Webhooks & Camera Scanning
- [x] Stockroom database (`inventory.db`) with parametric passives, semiconductor packages, fastener specs, and spool tracking. *Status: `crates/mn-inventory`; one stockroom per user by default (ADR 0008). Raw-stock catalogues are plain parts with categories; no bundled catalogue data.*
- [x] Project BOM engine with `@part-sku`, hierarchical sub-assemblies, variant tags, cost optimization, and reserve/deduct workflow on `Prototype` → `Built`. *Status: Markdown and CSV BOMs, sub-assemblies, variants, price-break volume costs, builds planned → prototype → built (ADR 0008).*
- [x] Kit Buildability calculator & shortage forecaster ("can I build N units?"). *Status: buildability, bottlenecks and shortages per BOM and per build.*
- [x] Parametric replacement & drop-in alternative suggester for out-of-stock components. *Status: passives and fasteners by parameters; ICs only within user-declared pin groups (no pinout inference).*
- [x] Distributor 2D DataMatrix (ECC200) & QR decoder (DigiKey, Mouser, LCSC bag labels) and packing slip CSV ingest. *Status: scanner text, photos and webcam frames (`rxing`), packing-slip CSVs (ADR 0014).*
- [x] Live sourcing intelligence feeds (Octopart/FindChips API, price breaks, lead times, lifecycle status). *Status: Mouser and Octopart/Nexar with your own keys (ADR 0014).*
- [x] Outbound and inbound webhooks (HMAC-SHA256 signed, retry backoff) and local REST/WebSocket telemetry API. *Status: local API off by default, token required, read-only (ADR 0014).*
- [x] Pick-to-Light & Put-to-Light hardware bridge (WLED / WS2812B) for visual bin illumination. *Status: WLED JSON API (ADR 0014).*
- [x] USB precision counting scale bridge and SMD cut-tape length-to-count calculator. *Status: serial scale reader and calculators (ADR 0014).*
- [x] Consumable expiry, JEDEC MSL moisture floor-life tracking, and desiccant baking logs. *Status: MSL open/reseal/bake per lot, expiry alerts. Dry-cabinet sensors not integrated.*
- [x] Spoolman integration, NFC/RFID spool tags, AMS/MMU slot mapping, and print-finish filament auto-deduction. *Status: all built; NFC through PC/SC (ADR 0014).*
- [x] Hierarchical Gridfinity 42 mm bin model, snap-in label generator (`gflabel`), and printable tape layouts (Brother P-Touch/Dymo). *Status: gflabel-style two-colour OpenSCAD labels (ADR 0014).*
- [x] Camera barcode/QR scanner (desktop webcam; mobile arrives with Phase 11). *Status: webcam or photo, decoded locally (ADR 0014).*
- [x] Blind cycle counting audit mode and prototyping scrap / "magic smoke" failure rate tracking. *Status: blind count sheets with reconciliation; scrap causes and failure rates.*
- [x] InvenTree bi-directional REST sync adapter and legacy PartKeepr database importer. *Status: InvenTree pull/push; PartKeepr via CSV export (ADR 0014).*

### Phase 10: Hardware Lab Bench & Maker Tools
- [x] Serial monitor and plotter with CSV logger (monitor ships in v0.1). *Status: done. Line timestamps (toggle), CSV rows with `unix_ms` and `elapsed_ms`, and Auto baud (listens at common rates and scores readable text; tested against a pty).*
- [ ] Native Hardware In-Circuit Debugger & Probe Studio (§3.24): `probe-rs` core, SWD/JTAG, CMSIS-DAP, J-Link, ST-Link, hardware breakpoints, live memory viewer, CMSIS-SVD peripheral bitfield explorer, and multi-channel Segger RTT console.
- [ ] Automotive, Industrial & Robotics Bus Studio (§3.25): Linux SocketCAN (`can0`), Candlelight/CANable, PCAN, CAN FD 5 Mbps, Vector DBC signal decoder, cyclic frame injector, OBD-II PID scanner/DTC reader, and Modbus RTU/TCP master. *Status: partly built (ADR 0016 §12–13): SocketCAN (libc, unit-tested only) and slcan (e.g. CANable with slcan firmware), DBC signal decoding, single and cyclic frame transmit (manual, confirmed), OBD-II PID/DTC reader (`mn-obd`), Modbus RTU/TCP master (`mn-bus`). Not built: CAN FD, PCAN, Candlelight (gs_usb) firmware.*
- [ ] Radiometric Thermal Imaging & Hotspot Tracker (§3.26): FLIR Lepton, InfiRay P2 Pro, MLX90640, Ironbow/Inferno palettes, real-time spot crosshairs, ROI thermal gradient probes, and automated `on_thermal_alarm` safety watchdog.
- [ ] Digital Soldering Microscope Studio (§3.26): 60fps UVC video, calibrated measurement reticles (µm/mil pad pitch), focus stacking, Golden Sample PCB diff, and macro SMD laser marking OCR.
- [ ] Battery Cycler & Automated Lab Power Bench (§3.27): SCPI DC electronic load discharge cycler, Coulomb counter (mAh/Wh), $R_{dc}$ pulse measurement, endurance degradation curves, IoT nanoamp sleep-current profiler (PPK2/Otii), and USB-PD/QC protocol trigger.
- [ ] Subtractive Fabrication Workbench (§3.28): GRBL 1.1 / FluidNC motion bridge, Gerber-to-Gcode PCB isolation milling with auto-leveling heightmap matrix, 2D vector laser toolpath engine (SVG/DXF), and 3D backplotter. *Status: partly built (`mn-cnc`, ADR 0016 §15): GRBL 1.1/FluidNC streaming with realtime commands, SVG/DXF to laser G-code, Excellon drilling, height-map auto-levelling. Cut: Gerber isolation routing (needs copper polygon offsetting). No 3D backplotter.*
- [ ] TinyML & Edge AI Studio (§3.29): High-rate sensor dataset harvester (`.maker-dataset`), interactive labeling canvas, DSP feature extractor (FFT/MFCC), INT8 quantizer, and embedded C array export (TFLite Micro/MicroTVM). *Status: partly built (`mn-ml`): labelled CSV datasets in `datasets/<name>/`, DSP features (mean, SD, min/max, RMS, zero-crossing, Goertzel band energy), a small MLP classifier, INT8 quantisation and C header export that computes the same features. Not built: FFT/MFCC features, TFLite Micro / MicroTVM export, the `.maker-dataset` format.*
- [ ] Universal BLE hardware bridge, interactive GATT Explorer & multimeter protocol reverse-engineering workbench (`.maker-ble-driver.json`). *Status: started (ADR 0015): drivers, AN9002 meter, Bench devices column with readout, plot, CSV log and GATT explorer. Writes, advertisements and a driver editor are not built.*
- [ ] Universal OBD-II & Automotive Telemetry Interface: ELM327 / STN11xx bridge (USB, Bluetooth, Wi-Fi), SAE J1979 live PID logger, 50,000+ offline DTC library, custom vehicle profiles (`.maker-obd-profile.json`), and digital cluster HUD (`Ctrl+Shift+O`).
- [ ] Universal Radio Programmer & Codeplug Studio (§3.22 / §3.14.8): CHIRP compatibility, open radio bootloader flasher (Quansheng UV-K5/K6 custom firmwares Egzumer/IJV, 18–1300MHz unlock, 128x64 boot canvas), and RepeaterBook/RadioReference GPS directory sync.
- [ ] Software Defined Radio (SDR) Lab & Multi-Protocol Decoders (§3.22 / §3.14.9): RTL-SDR v3/v4, HackRF, Airspy, 60/120fps WebGPU waterfall, DMR Tier I/II, P25, ADS-B radar, AIS marine, NOAA APT satellite false-color images, SSTV, APRS AX.25, FT8, rtl_433.
- [ ] Off-Grid LoRa Mesh Radio Workbench (§3.22 / §3.14.10): Meshtastic USB/BLE/TCP bridge, live topology graph, offline vector map, encrypted chat terminal, and Reticulum Network Stack (RNS) nomadic node.
- [ ] RF Test Bench & Vector Network Analyzer Bridge (§3.22 / §3.14.11): NanoVNA USB Serial bridge, real-time S11/S21 sweeps, Smith Chart ($R + jX$), VSWR curves, $L/C$ tuner, TDR cable fault locator, Touchstone `.s1p`/`.s2p` support, and TinySA spectrum analyzer.
- [ ] Ham Radio Transceiver Rig Control (Hamlib CAT), Satellite Tracker & Space Weather Logbook (§3.22 / §3.14.12): Hamlib `rigctl` for 400+ rigs, SGP4/SDP4 satellite orbit tracker with polar radar and Doppler VFO tuning, antenna rotator control, ADIF 3.x logbook, and live NOAA SWPC solar/geomagnetic space weather. *Status: largely built (`mn-ham`, ADR 0016 §14): rigctld/rotctld client (all Hamlib rigs, out of process), hold-to-talk PTT with a watchdog, SGP4 passes with Doppler, Maidenhead and bearings, ADIF 3 logbook, NOAA SWPC space weather. Tested against `rigctld` in the integration tier, not a real rig.*
- [ ] Audio & Baseband RF Signal Inspector, Offline Decoder & I/Q Playback Forensics (§3.22 / §3.14.13): Audio container import (`.wav`, `.flac`, `.ogg`, `.mp3`) and SDR I/Q playback (`.sigmf`, I/Q WAV, raw I/Q); audio spectrogram and oscilloscope; offline CTCSS/DCS, DTMF, APRS, SSTV, NOAA APT weather satellite, CW, FT8 decoders; I/Q constellation diagrams, OBW power calculators, and virtual VFO playback.
- [x] Sigrok bridge as an isolated sidecar; native Rust bus decoders. *Status: capture shells out to `sigrok-cli`; `mn-logic` reads VCD, sigrok `.sr` and CSV and decodes UART, I2C, SPI and CAN natively (ADR 0016 §9).*
- [ ] SCPI bridge, oscilloscope bridge, USB power profiler. *Status: SCPI bridge and oscilloscope waveforms built (`mn-scpi`, ADR 0016 §6, §10); USB power profilers (PPK2/Otii/Joulescope) cut for now (ADR 0016 §11). Not tested on real instruments.*
- [x] Calculators, MCU pinout explorer, PDF datasheet annotator, KiCad viewer, printer telemetry widget. *Status: built (ADR 0016 §2–5): calculators in `src/lib/calc.ts`, data-driven pinouts (`.maker/pinouts/*.json`), pdf.js datasheet notes, KiCad viewer with cross-probing and BOM (`mn-kicad`), printer chip.*

### Phase 11: Android, Universal PWA & Optional Server / Sync
- [x] **Sync ADR first** (model, VCS-tracked path behavior, conflict policy). *(ADR 0017)*
- [ ] Android APK (USB-OTG, camera scanner, WebGL2 baseline). *Status: scaffold only (`android/`): a Tauri 2 mobile project (`dev.makersnotebook.mobile`) that wraps the browser build with the serial (USB-OTG) and barcode-scanner plugins, plus a mock-IPC smoke test (`npm run android:smoke`). `tauri android init` has not been run and no APK has been built: the build machine has no Android SDK/NDK or rustup Android targets (ADR 0018).*
- [x] PWA (service worker, OPFS, COOP/COEP) with Chromium-only hardware drivers and graceful degradation elsewhere. *(ADR 0018, docs/browser-support.md)*
- [x] Sealed Docker server with serial proxy, RBAC, passkey/OIDC. *(docker/README.md)*
- [x] Optimistic local-first sync daemon.

### Phase 12: Computational Notebooks, Interpreters, Plugins & Visual Flow Automation
- [ ] Executable Markdown cells, persistent kernels, reactive widgets, dashboard grid, HTTP runner, DAG + linear modes. The PWA runs Python (Pyodide) and JavaScript/TypeScript offline in fresh workers. Outputs persist in the note. Persistent language kernels (including QuickJS for TypeScript), Lua, shell and HTTP execution are desktop features.
- [ ] Python/JS/Lua/shell interpreters behind a capability-permission sandbox.
- [ ] Flow canvas on the Phase 1 Event Bus; full trigger catalog; Automation API; flow debugger; `flows/` storage. *Status: largely built (`mn-flow`, [docs/flows.md](docs/flows.md)): node canvas and Scratch-style block view, `flows/<name>.flow.json` storage, triggers (events, cron, manual), capability grants, debugger records and journal replay, scheduled runs also in `blade-daemon`. Open: the loopback webhook listener is not started, `ai.delegate` has no backend, notifications are toasts only (docs/integration.md, Deferred).*
- [ ] **Dual-Tier Plugin Runtime & Hardened Security Sandbox (§3.21.1–3.21.2):** Wasmtime WASI engine + QuickJS isolate with zero-trust capability checks (`cap:*`), hardware safety interlocks, memory quotas, watchdog supervisor, and emergency panic switch (`Ctrl+Alt+Shift+K`). *Desktop status: QuickJS and Wasmtime 46 share capability grants and content-pinned approval. WASI Preview 1 command modules use bounded in-memory stdio, a 32 MiB linear-memory limit and epoch interruption. Browser execution and hardware interlocks remain open.*
- [x] **Pre-install source inspection in Plugins (§3.21.3):** The approval view browses the fingerprinted package by folder, highlights bounded text previews with the editor’s CodeMirror grammars, and disassembles WASM to bounded WAT. Declared actions link to resolved UI files or top-level JS function declarations. WASM exports are listed separately because Wasmtime dispatches actions through WASI stdin. Direct `mn.*` calls, JS event handlers and WASM imports have source locations. Dynamic targets remain unresolved. Source-map cross-probing, per-asset SHA-256 and capability mismatch analysis remain open.
- [ ] **Model-of-Choice AI Security Audit & Approval Gate (§3.21.4):** Interactive security review allowing makers to send plugin source and disassembly to any local (`llama.cpp`) or cloud model with Privacy Firewall safeguards, generating risk scores, behavioral summaries, line annotations, and mandatory user approval prior to execution.
- [ ] **AI-Augmented Plugin Development Studio ("AI Plugin Forge", §3.21.5):** Natural language prompt-to-plugin generator, typed boilerplate scaffolder, sandboxed in-app testing workbench with virtual hardware simulators, and 1-click Ed25519 packaging.
- [ ] **Community & Air-Gapped Plugin Registry (§3.21.7):** In-app Marketplace (`Ctrl+Shift+X`), federated registry client, and offline `.maker-plugin` drag-and-drop sideloading. *Status: private registry only: the `plugin-registry` CLI (`mn-plugins`) publishes signed bundles with an attestation and imports them against a pinned key; static HTTPS hosting via `packaging/plugin-registry/` (Caddyfile). Not built: in-app Marketplace, federated client, `.maker-plugin` drag-and-drop.*

### Phase 13: Advanced Isolation & Long-Tail Integrations (post-1.0)
- [x] Encrypted VHD/LUKS workspaces with a privileged helper.
- [x] **Consolidated Project Vault VHD/VHDX & Tiered Archive Engine (§3.4.6):** Single-container dynamic VHDX for consolidated historical projects; user-configurable block-level encryption (AES-256-GCM / ChaCha20-Poly1305 + Argon2id), FastCDC block deduplication (BLAKE3), and compression (LZ4 / Zstd levels 1–19); runtime profiles for Windows, Linux, Android, and Web; embedded SQLite vault catalog (`vault_index.db`, §4.2.15) for <2ms search across all historical files, FTS5 markdown notes, AST symbols, and BOM components without physical VHD mounting; zero-elevation userland archive inspector; and asynchronous vault snapshot mirroring.
- [x] MicroVM / hardware-enclave key daemon.
- [x] SVN and Perforce locking; Sapling and Mercurial. *(ADR 0020)*
- [x] Wokwi and Renode bridges; InvenTree sync. *Wokwi/Renode (ADR 0021); InvenTree supports saved sites, per-site credentials, part imports and explicit stock-count pushes. Low-stock shortages generate persistent, reviewable drafts grouped by supplier at the selected site. Remote PO creation requires confirmation. Each authenticated site has its own optional 1–1440 minute pull interval for the active desktop stockroom. Site pulls run independently, preserve linked local counts and show count differences on manual review. Custom ERP connections preview a single bearer-authenticated JSON response using configurable JSON Pointers for rows, external ID, SKU, name and stock. Explicit import seeds new parts atomically and preserves existing parts and counts on repeat imports, keyed by endpoint and external ID.*
- [x] Enterprise private plugin registry and CI signing for version-pinned project imports. The CI CLI validates the packaged manifest and signs its SHA-256 attestation with SSHSIG. A mounted registry or authenticated static HTTPS host serves release files. Offline import checks the pinned signer and stages validated files for the existing capability review. Local fixture tests cover quarantine, preserved grants, duplicate installs, tampering and unknown signers. Marketplace indexing and automatic updates remain open under §3.21.7. [Operator instructions](packaging/plugin-registry/README.md)

---

## 5. Technology Stack Recommendations

| Component | Recommended Technology | Rationale |
| :--- | :--- | :--- |
| **Desktop Framework** | Tauri 2.0 (Rust + Web) | Small binary size (~15MB), low memory footprint, sub-millisecond native Rust speed for serial ports, SSH, transfers & filesystems. |
| **Mobile & Web App** | Tauri 2.0 Android (Native APK) + Universal PWA | Direct native USB/OTG on Android; universal offline PWA running across all platforms without store gatekeeping. |
| **Optional Server / Docker** | Rust (`axum` / `tokio`) Docker container | Ultra-low RAM footprint (~25MB), high concurrency, serves browser frontend with zero external dependencies. |
| **Window Manager** | Custom Virtual Ribbon (Niri-inspired CSS/Canvas) | Implements infinite horizontal strip scrolling with columns and vertical sub-splits for mouse, trackpad, and touch. |
| **UI Framework** | Svelte 5 + CSS custom properties | Decided for the v0.1 scaffold (`prompt.md` §3). Fine-grained reactivity suits dense toolbars and dockable panels. |
| **Templating Engine**| Minijinja (Rust) / Handlebars | Fast, secure sandboxed templating engine supporting custom async filters and functions (`ai.prompt`). |
| **Transfer Engine** | Native Rust async streams (`reqwest`, `ssh2`, `tokio`) | High-throughput chunked transfers, low CPU overhead, pause/resume support. |
| **Visual Mindmap** | Markmap / d3-hierarchy | Transforms standard indented markdown lists and headings into interactive, zoomable SVG/canvas mindmaps. |
| **Kanban Engine** | A Svelte-compatible drag-and-drop library (chosen in Phase 2) | High-performance drag-and-drop card UI reading from and writing to Markdown headings/lists. |
| **Code Editor** | CodeMirror 6 (decided) | One editor engine for notes, code and mobile. Touch-capable and embeddable. CodeMirror 6 was rejected for mobile (R14). |
| **Language Server**| Clangd (C/C++) via LSP WebSocket | Fast code navigation, definitions, and errors for embedded firmware. |
| **Arduino Backend** | `arduino-cli` | Official headless CLI for board/library management, compilation, and flashing. |
| **Multi-VCS Engines** | `git2-rs`; pinned `jj-lib` behind an adapter (CLI fallback); `fossil` CLI; SVN/P4/hg/sl CLI wrappers | Unified multi-VCS abstraction. `jj-lib` is `0.x`/experimental and Fossil's schema is not a stable API, hence pinning and CLI use. |
| **SSH & SFTP** | `russh` / `ssh2` (Rust) | Native SSH/SFTP client connection, remote terminal PTY, and stream tunnels. |
| **SSH Key Vault** | `keyring-rs` + AES-256-GCM | Encrypted storage tied to OS-level secure credential storage (libsecret/Keychain). |
| **Markdown Engine**| Milkdown / TipTap or CodeMirror 6 | Robust live-preview markdown with split synchronized scrolling and interactive widgets. |
| **3D CAD Viewport** | Three.js (WebGL2 baseline, WebGPU optional) + OpenSCAD WASM (Manifold) | WebGPU is not reliably available in WebKitGTK or older Android WebViews; threaded WASM needs COOP/COEP cross-origin isolation. |
| **Terminal Core** | xterm.js + portable-pty (Rust) | Standard terminal emulator used in VS Code; robust ANSI/VT100 support. |
| **Hardware Sniffer**| Native Rust decoders; `libsigrok` as an isolated sidecar; WebUSB/WebSerial (Chromium) | `libsigrokdecode` is GPLv3+, so it runs out-of-process until licensing is decided. |
| **Local AI Engine** | `llama.cpp` (Rust bindings) / WebGPU (browser/mobile) | Sub-50ms ghost-text completions with KV-cache pre-warming. |
| **Encrypted VHD & Containers** | LUKS / cryptsetup / sparse disk image / VHD | Support for mounting encrypted container volumes as workspace desktops for confidential/NDA hardware projects. |
| **Response Vault Crypto** | ChaCha20-Poly1305 / AES-256-GCM + zstd + Argon2id | Hardened at-rest encryption with offline USB / MicroVM enclave key isolation & memory zeroization. |
| **Database & Sync** | SQLite (via `rusqlite`) + CRDT / Git sync | Optimistic local-first sync with instantaneous local writes and background delta exchange. |
| **Computational Notebooks** | Pyodide (WASM Python) + Native Python venv / Jupyter Kernel protocol | Sub-millisecond cell execution in notes with persistent memory states across cells. |
| **Interactive Plotting** | Apache ECharts / Plotly / Vega-Lite | High-performance interactive 2D/3D telemetry and scientific plotting in notebook outputs. |
| **Visual Flow Canvas** | Svelte Flow or a custom Canvas DAG engine | Fluid node-graph editing with animated data pulses, wire peeking, and sub-flow nesting. |
| **Embedded Script Interpreters** | QuickJS (JS), `mlua` (Lua 5.4/LuaJIT), Pyodide/PyO3 (Python) | Zero-dependency, lightweight sandboxed script execution for sub-millisecond event automation. |
| **Plugin Sandbox & AI Forge** | Wasmtime WASI + QuickJS isolates + Ed25519 signing | Zero-ambient-access sandboxed execution, capability checks (`cap:*`), AST security scanner, and AI prompt-to-plugin generator. |
| **Event Bus & Automation Engine** | Tokio Broadcast Channels + Cross-thread Event Dispatcher (Rust) | Low-latency pub/sub event system unifying file, UI, serial, MQTT, git, and timer triggers. |

---

## 6. Verified Constraints & Open Risks (Summary)

Full register with sources and confidence levels: [`roadmap-detailed.md` §2.5](roadmap-detailed.md).

- **Rendering:** WebGL2 is the baseline everywhere; WebGPU is optional (WebKitGTK shows no WebGPU in 2.51–2.53 notes; Android WebView varies by device).
- **WASM threads:** require COOP/COEP; Tauri v2 supports this via `app.security.headers`. Whether the official OpenSCAD WASM build is threaded is **unverified**.
- **Browser hardware access:** Chromium only. Safari/iOS and stable Firefox have no WebSerial/WebUSB.
- **VCS libraries:** `jj-lib` is experimental (pin it); Fossil is driven via its CLI.
- **Licensing:** `libsigrokdecode` is GPLv3+ — isolate it and get legal review before Phase 10.
- **AI accounts:** API keys and local endpoints only. Consumer subscription credentials are not pooled, rotated or reused by the app. Re-read provider terms before shipping the account pool (§7.4).
- **Unverified (general knowledge, spike before use):** RAR write support, elevated privileges for VHD/LUKS mounts, CodeMirror 6 on Android WebView, `arduino-cli` gRPC interface.

---

## 7. Contribution & Next Steps

1. **Decide the open items:** sync model, project licence and keymap (see [`AUDIT.md`](AUDIT.md#open-decisions) for the conflicting bindings). The editor core and UI framework are decided.
2. **Build the v0.1 MVP first (Phases 1, 5 and 10 serial):** scaffold per `prompt.md` §3, then the column strip, the editor, the config engine and the serial monitor. Mindmaps, Kanban and templating are v0.2 work.
3. **Spec Review:** Validate the Local AI privacy firewall schema, `arduino-cli` hooks, printer upload protocols (Moonraker/OctoPrint/Bambu), SSH Vault security model, and optional sealed Docker container specifications.
