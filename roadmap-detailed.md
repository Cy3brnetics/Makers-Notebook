# Maker's Notebook — Master Engineering Specification & Detailed Roadmap

> **Document Version:** 2.0.0-PROD-SPEC  
> **Target Release Architecture:** Desktop (Tauri 2.0 Rust + WebGPU), Native Android (Rust JNI / NDK APK), Universal PWA (OPFS Offline), and Optional Server Container (Rust Axum / Docker)  
> **Core Focus:** Sub-millisecond latency, zero-friction local-first engineering, multi-VCS concurrent project routing, parametric 3D CAD studio, embedded lab instrumentation, and deep event-driven automation.

---

## Table of Contents

1. [Executive Summary & System Vision](#1-executive-summary--system-vision)
2. [Architectural Foundation & Performance SLA Matrix](#2-architectural-foundation--performance-sla-matrix)
   - 2.1 [High-Level System Topology Diagram](#21-high-level-system-topology-diagram)
   - 2.2 [Thread, Memory & Concurrency Model](#22-thread-memory--concurrency-model)
   - 2.3 [Latency Budgets & Performance SLAs](#23-latency-budgets--performance-slas)
   - 2.4 [Universal Cross-Platform Deployment Target](#24-universal-cross-platform-deployment-target)
3. [Exhaustive Feature Specification Catalog](#3-exhaustive-feature-specification-catalog)
   - 3.1 [Zero-Latency Core & High-Performance Subsystems](#31-zero-latency-core--high-performance-subsystems)
   - 3.2 [Universal Deployment, Offline PWA & Optional Server Container](#32-universal-deployment-offline-pwa--optional-server-container)
   - 3.3 [Scrollable Ribbon Window Manager & Virtual Project Desktops](#33-scrollable-ribbon-window-manager--virtual-project-desktops)
   - 3.4 [Project Hub, Omnisearch & Encrypted VHD Workspaces](#34-project-hub-omnisearch--encrypted-vhd-workspaces)
   - 3.5 [Intelligent AI-Augmented Templating & Report Engine](#35-intelligent-ai-augmented-templating--report-engine)
   - 3.6 [Markdown Engineering Notes & Split-View System](#36-markdown-engineering-notes--split-view-system)
   - 3.7 [Markdown-Native Visual Mindmaps & Kanban Boards](#37-markdown-native-visual-mindmaps--kanban-boards)
   - 3.8 [Universal Download & Upload Transfer Manager](#38-universal-download--upload-transfer-manager)
   - 3.9 [First-Class Embedded Toolchain & Arduino Studio](#39-first-class-embedded-toolchain--arduino-studio)
   - 3.10 [Universal Multi-VCS Hub & Multi-Engine Project Routing](#310-universal-multi-vcs-hub--multi-engine-project-routing)
   - 3.11 [Remote Lab: SSH, SFTP Browser & Encrypted Key Vault](#311-remote-lab-ssh-sftp-browser--encrypted-key-vault)
   - 3.12 [Parametric 3D CAD Studio, Manifold CSG & OpenSCAD Ecosystem](#312-parametric-3d-cad-studio-manifold-csg--openscad-ecosystem)
   - 3.13 [Dual-Tier AI Engine, Model Context Protocol (MCP) & Hardened Response Vault](#313-dual-tier-ai-engine-model-context-protocol-mcp--hardened-response-vault)
   - 3.14 [Hardware Lab Bench, USB Serial, Sigrok Decoders & SCPI Instrumentation](#314-hardware-lab-bench-usb-serial-sigrok-decoders--scpi-instrumentation)
   - 3.15 [Material & Stockroom Inventory Engine (Gridfinity & InvenTree)](#315-material--stockroom-inventory-engine-gridfinity--inventree)
   - 3.16 [Maker Tools, Interactive EDA Viewers & Lab Helpers](#316-maker-tools-interactive-eda-viewers--lab-helpers)
   - 3.17 [Interactive Computational Notebooks & Lab Dashboards (Jupyter/Observable)](#317-interactive-computational-notebooks--lab-dashboards-jupyterobservable)
   - 3.18 [Visual Flow Logic Editor & Universal Event Automation (Node-RED/n8n)](#318-visual-flow-logic-editor--universal-event-automation-node-redn8n)
   - 3.19 [Universal File Engine, Archive Inspector & Document Cleanup Workbench](#319-universal-file-engine-archive-inspector--document-cleanup-workbench)
   - 3.20 [Project Configuration Engine & Settings Studio (.maker/config.json)](#320-project-configuration-engine--settings-studio-makerconfigjson)
4. [Data Models, File Structures & Wire Protocols](#4-data-models-file-structures--wire-protocols)
   - 4.1 [Project Directory Layout (`.maker/`)](#41-project-directory-layout-maker)
   - 4.2 [JSON Schemas & Data Contracts](#42-json-schemas--data-contracts)
   - 4.3 [Hardware Wire Protocols & Telemetry Formats](#43-hardware-wire-protocols--telemetry-formats)
5. [Phased Implementation Roadmap & Milestones](#5-phased-implementation-roadmap--milestones)
   - Phase 1: Core Shell, Zero-Latency Window Manager & File Engine
   - Phase 2: Visual Workspaces (Markdown Mindmaps & Kanban)
   - Phase 3: AI-Augmented Templating & Report Generator
   - Phase 4: Universal Transfer Hub & Printer Network Dispatch
   - Phase 5: Embedded Code Studio, Arduino CLI & Disassembly
   - Phase 6: Multi-VCS Hub (Git, jj, Fossil, Sapling, SVN, Perforce) & Remote Lab
   - Phase 7: Parametric 3D CAD Studio (Manifold Engine & Library Manager)
   - Phase 8: Dual-Tier AI, Hardware MCP & Hardened Response Vault
   - Phase 9: Material Inventory, Gridfinity & InvenTree Integration
   - Phase 10: Hardware Lab Bench, Sigrok Decoders & SCPI Bridge
   - Phase 11: Universal PWA, Native Android APK & Optional Server Container
   - Phase 12: Computational Notebooks, Interpreters & Visual Flow Automation
6. [Technology Stack Recommendations & Trade-Off Analysis](#6-technology-stack-recommendations--trade-off-analysis)
7. [Verification, Quality Assurance & Security Audit Checklist](#7-verification-quality-assurance--security-audit-checklist)

---

## 1. Executive Summary & System Vision

### 1.1 The Hardware Maker Fragmentation Problem
Modern physical computing, mechatronics, embedded firmware development, and rapid fabrication suffer from acute application sprawl:
1. **Firmware:** Written in VS Code, Arduino IDE, or PlatformIO with separate compilers and terminal windows.
2. **Mechanical CAD:** Designed in OpenSCAD, FreeCAD, or Fusion 360, requiring manual export of STL/3MF files into slicers.
3. **Electronic EDA:** Schematics and board layouts routed in KiCad or Altium, with manual PDF/Gerber exports.
4. **Engineering Logs & Lab Notes:** Scattered across Obsidian, Notion, Apple Notes, or physical paper notebooks.
5. **Physical Stock & Fasteners:** Counted in spreadsheets or third-party web apps, disconnected from CAD BOMs.
6. **Lab Instruments:** Logic analyzers (PulseView/Saleae), serial plotters, multimeters, and power supplies each require dedicated native software windows.
7. **Fabrication Dispatch:** 3D print G-code and firmware binaries manually uploaded across local web interfaces (Moonraker/Mainsail, OctoPrint, Bambu Cloud).

### 1.2 The Maker's Notebook Philosophy
**Maker's Notebook** eliminates this fragmentation by providing a unified, high-performance engineering cockpit designed with six non-negotiable architectural axioms:
* **Axiom I: Zero-Latency Execution.** Every interaction—from keystrokes (<8ms) to local AI ghost-text completions (<50ms) to 60fps WebGPU CAD viewports—is engineered for immediate tactile feedback. No garbage-collection hitches, no main-thread UI blocking, no background network stalls.
* **Axiom II: Standalone-First, Optional Sync.** Desktop (Linux, macOS, Windows) and mobile (Android APK) versions operate 100% offline with zero external dependencies. An optional lightweight Docker server container enables multi-device sync over LAN/Tailscale without ever mandating cloud accounts or third-party servers.
* **Axiom III: Raw Open Standards with Multi-VCS Routing.** Notes are plain Markdown (`.md`), 3D models are OpenSCAD (`.scad`) and STEP, firmware is standard C++/Rust/Arduino. Projects can route multiple version control systems simultaneously—Jujutsu (`jj`) or Git for code, Subversion or Perforce with exclusive binary locking for massive CAD assemblies, and Fossil for embedded sqlite lab logs.
* **Axiom IV: Selective Pragmatic Encryption & Encrypted VHD Workspaces.** Everyday notes and code remain transparent filesystem files for speed and git compatibility. Confidential, NDA, or commercial prototype builds run inside isolated Encrypted Virtual Hard Disks (VHD / LUKS containers) with physical key tokens (YubiKey/FIDO2) or memory-isolated microVM enclaves.
* **Axiom V: Spatial Ribbon Window Management.** Inspired by modern scrollable compositors (Niri / MangoWC), panes arrange on an infinite horizontal ribbon strip with multi-touch kinetic scrolling, column vertical splits, and multi-project virtual desktops.
* **Axiom VI: Complete Event-Driven Lab Automation.** A unified event bus connects file changes, git operations, serial data streams, 3D printer events, and timer triggers to an embedded visual node-graph (Node-RED/n8n style) and computational notebooks (Jupyter/Observable/Marimo style).

---

## 2. Architectural Foundation & Performance SLA Matrix

### 2.1 High-Level System Topology Diagram

```
┌────────────────────────────────────────────────────────────────────────────────────────────────────────┐
│                              MAKER'S NOTEBOOK — HIGH-PERFORMANCE SYSTEM ARCHITECTURE                   │
├────────────────────────────────────────────────────────────────────────────────────────────────────────┤
│                                         USER INTERACTION LAYER                                         │
│  ┌──────────────────────────────────────────────────────────────────────────────────────────────────┐  │
│  │                    INFINITE SCROLLABLE RIBBON WINDOW MANAGER (Niri / MangoWC Engine)              │  │
│  │   [Col 1: Markdown] │ [Col 2: Monaco C++] │ [Col 3: 3D CAD Manifold] │ [Col 4: Logic Analyzer]    │  │
│  └──────────────────────────────────────────────────────────────────────────────────────────────────┘  │
│  ┌────────────────────────┬──────────────────────────┬─────────────────────────┬────────────────────┐  │
│  │ Visual Workspaces      │ AI Templating & Reports  │ Computational Notebooks │ Visual Flow Logic  │  │
│  │ • Mindmaps (Markmap)   │ • Minijinja AST Runner   │ • Jupyter/Observable    │ • Node-RED canvas  │  │
│  │ • Markdown Kanban      │ • Modal Form Prompter    │ • Reactive UI Widgets   │ • Event Bus Hooks  │  │
│  └────────────────────────┴──────────────────────────┴─────────────────────────┴────────────────────┘  │
├────────────────────────────────────────────────────────────────────────────────────────────────────────┤
│                                      CORE ENGINE RUNTIME (Rust / Tauri 2.0)                            │
│  ┌────────────────────────┬──────────────────────────┬─────────────────────────┬────────────────────┐  │
│  │ Multi-VCS Hub          │ Universal Transfer Hub   │ Lab Instrumentation     │ 3D CAD Engine      │  │
│  │ • Git (`git2-rs`)      │ • Moonraker / OctoPrint  │ • Libsigrok Decoders    │ • OpenSCAD WASM    │  │
│  │ • Jujutsu (`jj-lib`)   │ • Bambu MQTT / FTPS      │ • WebSerial / USB CDC   │ • Manifold Fast CSG│  │
│  │ • Fossil SCM (SQLite)  │ • Wireless OTA (ESP32)   │ • SCPI Instrument Bus   │ • Three.js WebGPU  │  │
│  │ • SVN / P4 Lock Engine │ • Chunked HTTP Resume    │ • Wokwi/Renode Bridges  │ • Library Manager  │  │
│  └────────────────────────┴──────────────────────────┴─────────────────────────┴────────────────────┘  │
│  ┌───────────────────────────────────────────────────┬──────────────────────────────────────────────┐  │
│  │ Dual-Tier AI & Security Subsystem                 │ Embedded Execution Interpreters              │  │
│  │ • In-App Local LLM (`llama.cpp` / WebGPU)         │ • Python (Pyodide WASM + Native Virtualenv)  │  │
│  │ • Model Context Protocol (MCP) Hardware Server    │ • JavaScript / TypeScript (QuickJS / Deno)   │  │
│  │ • Hardened Response Vault (ChaCha20 + zstd)       │ • Lua 5.4 / LuaJIT (`mlua`)                  │  │
│  │ • Air-gapped Physical USB / MicroVM Enclave Key   │ • Native Host Shell PTY (`portable-pty`)     │  │
│  └───────────────────────────────────────────────────┴──────────────────────────────────────────────┘  │
├────────────────────────────────────────────────────────────────────────────────────────────────────────┤
│                                        STORAGE & HARDWARE INTERFACE                                    │
│  ┌───────────────────────────────────────────────────┬──────────────────────────────────────────────┐  │
│  │ Filesystem & Persistence Layer                    │ Physical Hardware Interfaces                 │  │
│  │ • Host Filesystem (Raw Markdown, SCAD, C++, JSON) │ • USB CDC ACM / FTDI / CH340 / CP2102        │  │
│  │ • Selective Encrypted Notes (`#encrypted`)        │ • CMSIS-DAP / J-Link / ST-Link / SWD (Probe) │  │
│  │ • Encrypted VHD / LUKS Workspace Mounts           │ • Sigrok USB Logic Analyzers (FX2, Saleae)   │  │
│  │ • Point-in-time Snapshot Vault (`.tar.zst`)       │ • Wi-Fi / LAN / Tailscale / SSH / SFTP       │  │
│  └───────────────────────────────────────────────────┴──────────────────────────────────────────────┘  │
└────────────────────────────────────────────────────────────────────────────────────────────────────────┘
```

### 2.2 Thread, Memory & Concurrency Model

```
┌───────────────────────────────────────────────────────────────────────────────────────────────────┐
│                                  CONCURRENCY & THREAD WORKER TOPOLOGY                             │
├────────────────────────────┬─────────────────────────────┬────────────────────────────────────────┤
│ Thread Pool / Process      │ Technology Base             │ Responsibilities                       │
├────────────────────────────┼─────────────────────────────┼────────────────────────────────────────┤
│ **Main UI Thread**         │ Web / Chromium / WebView    │ DOM layout, ribbon transforms, Monaco  │
│                            │                             │ keystrokes, 120Hz/60Hz frame pacing    │
│ **WebGPU / Three.js**      │ Canvas Worker / Offscreen   │ 3D CAD mesh rendering, caliper picking,│
│                            │                             │ g-code toolpath vertex rendering       │
│ **CSG Geometry Worker**    │ WebAssembly (Manifold Core) │ Boolean differences, union, hull, STL  │
│                            │                             │ slicing; never stalls UI thread        │
│ **Native Tokio Async**     │ Rust Tokio Runtime (M:N)    │ File I/O, atomic saves, Git/jj ops,    │
│                            │                             │ HTTP/SFTP transfers, SSH sessions      │
│ **Hardware Polling Worker**│ Dedicated OS Thread (Rust)  │ Non-blocking USB serial reads, ring    │
│                            │                             │ buffer ingestion, timestamp tagging    │
│ **Sigrok Decoder Thread**  │ Embedded Python/Rust Worker │ Protocol state machines (I2C/SPI/CAN), │
│                            │                             │ streaming sample decoding              │
│ **Local AI Inference**     │ Native `llama.cpp` / wgpu   │ Off-thread prompt evaluation, token    │
│                            │                             │ streaming, speculative decoding        │
│ **Notebook Kernel Worker** │ Sandboxed Subprocess/Pyodide│ Stateful computational cell execution, │
│                            │                             │ stdout/stderr capture, plot rendering  │
└────────────────────────────┴─────────────────────────────┴────────────────────────────────────────┘
```

### 2.3 Latency Budgets & Performance SLAs

| Subsystem Interaction | Maximum Allowed Latency | Engineering Strategy & Optimization Technique |
| :--- | :--- | :--- |
| **Monaco Keystroke to Screen** | **<8 ms (Target: <4 ms)** | Direct input pipeline, zero synchronous IPC on keystroke, zero synchronous regex, batched DOM mutations. |
| **Ribbon Pan & Smooth Scroll** | **120 fps / 60 fps (0 frame drops)** | CSS `will-change: transform`, GPU hardware-composited canvas, offscreen column virtualization. |
| **Local AI Ghost-Text Completion**| **<50 ms (Time-to-First-Token)**| Aggressive KV-cache pre-warming on cursor idle, speculative decoding, quantized weights (Q4_K_M). |
| **OpenSCAD Fast CSG Evaluation** | **<100 ms for medium assemblies** | Emmett Lalish **Manifold** multi-core engine compiling via WebAssembly multi-threading; eliminates CGAL bottlenecks. |
| **Serial Telemetry Ingestion** | **>2,000,000 baud with 0 loss** | Ring buffer in dedicated Rust OS thread; chunked batch dispatch (16ms throttle) to WebGL/Canvas plotter. |
| **Project Switch (`Super+1..9`)** | **<15 ms** | In-memory virtual desktop state caching; zero cold reload of Monaco or Three.js contexts. |
| **Global Omnisearch Query** | **<25 ms across 10,000 files** | SQLite FTS5 index with prefix matching, memory-mapped inverted index, async stream rendering. |
| **Atomic File Save & Micro-Snapshot** | **<12 ms** | Write to temporary file on same filesystem (`.tmp_xyz`), followed by atomic `rename()` syscall. |

### 2.4 Universal Cross-Platform Deployment Target

1. **Native Desktop Application (Linux, macOS, Windows):**
   - Packaged via Tauri 2.0.
   - Native binary size ~15 MB; cold memory usage <60 MB.
   - Direct POSIX/Win32 filesystem access, raw USB CDC access, and native PTY child process management.
2. **Native Android Application (Standalone APK):**
   - Packaged via Tauri 2.0 Android (Rust NDK + JNI bridge).
   - Direct USB-OTG access via Android USB Host API (`android.hardware.usb`), supporting FTDI, CH340, CP2102, and CDC-ACM serial adapters on tablets and smartphones.
   - Native camera QR/barcode scanner integration via Google ML Kit / CameraX.
   - 100% offline standalone operation with local SQLite storage.
3. **Universal Installable Progressive Web App (PWA):**
   - Zero-install, browser-agnostic deployment runnable on ChromeOS, iPadOS, iOS, Windows, and Linux.
   - Powered by Web App Manifest, Service Worker offline caching, and Origin Private File System (OPFS) with SQLite WebAssembly.
   - Hardware connections via Chromium **WebSerial**, **WebUSB**, and **WebHID** APIs.
4. **Optional Self-Hosted Server Container (Docker / Podman):**
   - Single multi-arch container (`linux/amd64`, `linux/arm64` for Raspberry Pi 4/5).
   - Minimalist Rust Axum daemon with <25 MB RAM footprint.
   - Serves the PWA client over LAN, Tailscale, or WireGuard, with optional multi-user password/passkey (WebAuthn) authentication.

---

## 3. Exhaustive Feature Specification Catalog

### 3.1 Zero-Latency Core & High-Performance Subsystems

#### 3.1.1 Input Pipeline & Non-Blocking Typing Loop
- **Zero-Synchronous Inter-Process Communication:** Keystrokes inside Monaco Editor and note edit fields never issue synchronous Tauri IPC commands. All syntax analysis, markdown linting, and micro-versioning occur asynchronously via web workers or debounced Tokio channels.
- **Off-Main-Thread Syntax Highlighting:** Syntax parsing for C++, Arduino (`.ino`), OpenSCAD, Python, Markdown, and JSON executes in dedicated WebAssembly web workers using tree-sitter grammars.
- **Zero-GC Object Pools:** High-frequency event objects (mouse move, ribbon drag, serial stream chunks) utilize pre-allocated reusable object rings to eliminate JavaScript V8 garbage collection pauses.

#### 3.1.2 GPU-Accelerated 120Hz Rendering Architecture
- **Compositor Ribbon Virtualization:** Columns positioned beyond the physical viewport display buffer are virtualized into lightweight DOM placeholders, maintaining sub-millisecond memory consumption regardless of how many columns are open.
- **Hardware-Accelerated WebGL/WebGPU Viewports:** 3D CAD previews, real-time logic analyzer traces, and high-speed serial oscilloscope plots utilize WebGL2 / WebGPU rendering pipelines directly bound to offscreen canvas contexts.

---

### 3.2 Universal Deployment, Offline PWA & Optional Server Container

#### 3.2.1 Standalone-First Architecture
- The application requires zero daemon, zero external server, and zero cloud account to function. All file systems, project registries, local AI models, and hardware drivers execute locally.

#### 3.2.2 Universal Installable Progressive Web App (PWA)
- **Origin Private File System (OPFS):** Provides high-throughput, private virtual disk storage for browser environments with SQLite WASM integration.
- **Service Worker Stale-While-Revalidate Engine:** Automatically caches all UI assets, editor grammars, OpenSCAD WebAssembly binaries, and bundled libraries, guaranteeing immediate offline startup.
- **Hardware Fallback Bridges:** When running in browser mode without native Rust binaries, serial hardware falls back to the native browser **WebSerial** and **WebUSB** standards with automatic baud rate negotiation and permission persistence.

#### 3.2.3 Optional Sealed Docker Container Server
- **Architecture:** Lightweight multi-stage Alpine/Scratch Docker container compiling a native Rust `axum` + `tokio` binary.
- **Container Footprint:** Image size <35 MB; idle memory usage ~20 MB.
- **WebSerial Proxy Daemon:** Allows remote laboratory workstations (e.g., headless Raspberry Pi mounted to a 3D printer or electronics bench) to proxy USB serial streams over encrypted WebSockets to remote client browsers.
- **Role-Based Access Control (RBAC):** Supports *Admin* (full terminal, filesystem, flash permissions), *Maker* (edit notes, compile code, monitor serial), and *Guest* (read-only dashboards and camera feeds).

---

### 3.3 Scrollable Ribbon Window Manager & Virtual Project Desktops

#### 3.3.1 Mathematical Ribbon Layout Model
- **Coordinate Space:** Windows exist along an unbounded one-dimensional horizontal axis \(X \in [-\infty, +\infty]\).
- **Column Dimensions:** Columns feature configurable default widths:
  - *Standard Note:* 720 px
  - *Code Editor:* 900 px
  - *3D CAD Viewport:* 1024 px
  - *Serial / Logic Analyzer:* 1100 px
  - *Full Width Toggle (`Super+F`):* Expands focused column to 100% viewport width.
- **Dynamic Vertical Sub-Splits:** Any column can be split vertically into 2, 3, or 4 stacked panes (e.g., firmware source code on top, USB serial monitor on bottom, terminal in between) with draggable horizontal splitters.
- **Kinetic Ribbon Navigation:**
  - Trackpad: Smooth two-finger horizontal panning with natural momentum decay.
  - Mouse: `Shift + Mouse Wheel` or drag on the ribbon progress track.
  - Keyboard: `Super+H` / `Super+L` (or `Alt+Left` / `Alt+Right`) moves active focus column-by-column; `Super+Shift+H` / `Super+Shift+L` swaps column positions.

#### 3.3.2 Multi-Project Virtual Desktops
- **Workspace Isolation:** Projects run in dedicated virtual desktops (1 to 9). Switching desktops (`Super+1` through `Super+9`) instantly pans the viewport to the isolated project workspace.
- **Spatial State Persistence:** Every virtual desktop automatically records its exact horizontal scroll offset, column order, vertical split ratios, active cursor positions, open document paths, and 3D camera angles in `.maker/workspace.json`.
- **Global Overview Matrix (`Super+W`):** Displays a zoomed-out spatial grid thumbnail of all active virtual desktops and their tiled columns for rapid point-and-click jumping.

---

### 3.4 Project Hub, Omnisearch & Encrypted VHD Workspaces

#### 3.4.1 Project Dashboard & Time-Machine Slider
- **Visual Project Cards:** Displays active hardware projects with thumbnail renders of CAD models, last-used Git branch, compilation status, and active hardware tags (`ESP32-S3`, `Klipper`, `BOSL2`).
- **Default Micro-Versioning & Time-Machine Slider:** Every file save generates a lightweight zstd-compressed reverse delta snapshot. A visual slider at the top of the editor lets makers scrub back in time to inspect or restore historical edits made within the last 24 hours, even if not committed to Git.
- **Atomic File Swapping:** All saves write to a hidden `.file.tmp` before executing an OS-level atomic replace to guarantee files are never corrupted by workbench power cuts.

#### 3.4.2 Cross-Project Omnisearch (`Ctrl+Shift+F`)
- High-speed fuzzy search engine indexing notes, code symbols, CAD modules, BOM SKUs, and inventory bins across all projects.
- Powered by SQLite FTS5 with BM25 ranking and custom tokenizers for electronics part numbers (e.g., matching `ESP32-S3-WROOM-1`, `WROOM`, `S3`).

#### 3.4.3 Selective Pragmatic Encryption vs. Encrypted VHD Workspaces
- **Layer 1: Raw Plaintext Files (Default):** Normal notes, CAD files, and firmware remain raw, unencrypted files on the disk for zero-overhead performance, standard CLI access, and seamless Git diffing.
- **Layer 2: Selective Note Encryption (`#encrypted`):** Individual sensitive notes or credential sheets are tagged with `#encrypted` in YAML frontmatter. Decrypted strictly in memory upon entering the master passphrase; re-encrypted with AES-256-GCM on disk.
- **Layer 3: Encrypted Virtual Hard Disk (VHD / LUKS Containers):** For confidential, military, medical, or proprietary hardware builds:
  - Supports mounting encrypted disk images (LUKS on Linux, encrypted DMG/sparse bundle on macOS, BitLocker VHDX on Windows).
  - Maker's Notebook mounts the container directly to a loopback path on project activation, providing native raw disk speed.
  - On project close or idle timeout, the container is unmounted and locked, leaving zero unencrypted artifacts on the host filesystem.

#### 3.4.4 Unified Backup & Point-in-Time Snapshot Recovery
- 1-click snapshot archive generation exporting compressed `.tar.zst` packages containing workspace files, Git histories, and local inventory allocations.
- Automated pre-flight snapshots triggered before high-risk actions (firmware flash, Git hard reset, major CAD refactor).

---

### 3.5 Intelligent AI-Augmented Templating & Report Engine

#### 3.5.1 Dynamic Template Engine Architecture
- Built on a sandboxed Rust Minijinja runtime with custom filter chains and asynchronous execution blocks.
- **Variable Syntax:** Standard interpolation `{{ project.name }}`, `{{ date.iso }}`, `{{ git.sha }}`, `{{ author.email }}`.

#### 3.5.2 Interactive User Form Prompting
When instantiating a template, missing variables generate interactive input forms dynamically:
```jinja
# {{ input.board_name | prompt("Board Name", default="Main Controller") }}
- Target MCU: {{ input.mcu | select(["ESP32-S3", "RP2040", "STM32F4"], default="ESP32-S3") }}
- Operating Voltage: {{ input.voltage | prompt("Nominal Voltage (V)", type="number", default=3.3) }} V
- Battery Powered: {{ input.battery | toggle("Enable Battery Management Circuit?", default=true) }}
```

#### 3.5.3 Inline AI Execution Blocks (`{{ ai.prompt(...) }}`)
Templates can execute synchronous or asynchronous AI prompt blocks during generation:
```jinja
## Firmware Architecture Overview
{{ ai.prompt(
    "Analyze the following pin definitions from " ~ file.read("src/pins.h") ~ 
    " and generate a comprehensive markdown pinout table with electrical safety warnings.",
    engine="local",
    temperature=0.2
) }}
```

#### 3.5.4 Multi-File Transclusion & Aggregation
- `{{ file.read("filepath") }}`: Injects specific file contents directly into the template context.
- `{{ files.match("src/*.cpp") }}`: Aggregates matching source files for multi-file code auditing or automated documentation generation.

#### 3.5.5 Pre-Built Engineering Templates
1. **Automated Hardware Test & Quality Report:** Combines logic analyzer CSVs, multimeter voltage sweeps, and user test notes into a structured PDF/Markdown report.
2. **Firmware & CAD Release Changelog:** Queries `git log` and OpenSCAD parameter diffs to compile release notes.
3. **Automated Bill of Materials (BOM) Synthesis:** Scans KiCad schematic files, 3D print filament usage, and fastener lists to calculate total prototype production cost.

---

### 3.6 Markdown Engineering Notes & Split-View System

#### 3.6.1 Editor Engine & Split-Pane Modes
- Engineered on a customized Milkdown / CodeMirror 6 architecture.
- **Synchronized Dual-Pane Split:** Live raw markdown source on the left, rendered HTML/CSS preview on the right, with line-accurate synchronized scroll locking.
- **Dual-Note Comparative Split:** View two distinct notes side-by-side within a single ribbon column (e.g., active build log beside component datasheet notes).

#### 3.6.2 Engineering Markdown Extensions
- **Bi-Directional Wiki-Links:** `[[Note Title]]` with automatic backlink tracking, rename refactoring, and interactive graph views.
- **Block Embeds & Transclusions:** `![[Schematic-Notes#Power-Section]]` renders live headings or paragraphs from external notes inline.
- **Interactive Checklists:** Clickable `- [ ]` markdown checkboxes that update underlying text and feed into project progress gauges.
- **KaTeX Electronics & Physics Math:** Full LaTeX formula rendering for impedance, thermal dissipation, and RF resonant frequencies.
- **Mermaid Diagrams:** Live rendering of state machines, timing diagrams (`wavedrom` syntax), and system flowcharts.
- **Embedded Media:** In-note rendering of PDF datasheets with page bookmarking, MP4 build recordings, and interactive KiCad web viewers.

---

### 3.7 Markdown-Native Visual Mindmaps & Kanban Boards

#### 3.7.1 Bi-Directional Markdown Mindmaps
- **Underlying Text Engine:** Parses standard indented markdown lists and headings directly into an interactive D3 / Markmap canvas tree:
  ```markdown
  # Quadcopter Flight Controller
  ## Power Distribution
    - 5V 3A Buck Regulator (MP1584EN)
    - 3.3V LDO for IMU (AP2112K)
  ## Sensors
    - Gyro/Accel: ICM-42688-P via SPI
    - Barometer: DPS310 via I2C
  ```
- **Real-Time Bi-Directional Synchronization:** Dragging a node, altering hierarchies, or typing labels inside the graphical canvas immediately rewrites the markdown source file with accurate indentation.
- **Node Badges & Previews:** Mindmap nodes support `@part-sku` inventory chips, wiki-link tags, thumbnail image previews, and completion checkboxes.
- **Vector Export:** 1-click export of mindmaps to SVG, high-resolution PNG, or vector PDF.

#### 3.7.2 Markdown-Native Kanban Boards
- **Heading-to-Column Mapping:** Columns map directly to Markdown Level-2 headings (`## Backlog`, `## In Progress`, `## Testing`, `## Done`).
- **Task Cards:** Bulleted tasks `- [ ] Fix SPI bus timeout` become draggable Kanban cards.
- **Metadata Chips:** Card titles support inline metadata tags:
  - Priority: `!high`, `!critical`, `!low`
  - Due Date: `@due(2026-11-20)`
  - Assigned Inventory: `@part(ESP32-S3)`
  - Sub-tasks: Embedded checkbox lists with visual progress bars.
- **1-Click View Toggle:** Instant hotkey toggle between visual Kanban board and raw Markdown text editor.

---

### 3.8 Universal Download & Upload Transfer Manager

#### 3.8.1 Multi-Protocol Architecture & Slicer Workflow Clarification
> **Architectural Boundary Note (Slicer vs. Notebook):** In standard 3D printing workflows, dedicated slicers (**PrusaSlicer**, **OrcaSlicer**, **Bambu Studio**, **Cura**) natively handle G-code toolpath generation and direct network upload to printers (Moonraker, OctoPrint, PrusaLink, Bambu Cloud). Maker's Notebook **does not duplicate slicing engines** and recognizes that users slice and dispatch prints directly from their slicer.
>
> Consequently, Maker's Notebook's 3D printer integration is architected around **Passive Telemetry Monitoring, Automated Visual Build Logging, Spool Inventory Tracking, and Klipper Remote Lab Management**, while the Universal Transfer Hub focuses on domains where direct local-first file transfer is genuinely needed: **Wireless Microcontroller OTA Flashing (ESP32, RP2040), Remote SBC/Server SFTP Sync, and Accelerated Asset/Toolchain Downloads**.

```
┌──────────────────────────────────────────────────────────────────────────────────────────────┐
│                        UNIVERSAL TRANSFER HUB — PROTOCOL ENGINE                              │
├─────────────────────┬──────────────────────┬──────────────────────┬──────────────────────────┤
│ WIRELESS MCU OTA    │ REMOTE SBC & LAB     │ ASSET & TOOLCHAIN    │ OPTIONAL G-CODE RE-RUN   │
│ • ESP32 ArduinoOTA  │ • SFTP Batch Queue   │ • Chunked HTTP/HTTPS │ • Moonraker/OctoPrint    │
│ • ElegantOTA Web    │ • SCP Direct Copy    │ • SHA256 Checksums   │ • Pre-sliced test prints │
│ • RP2040 Pico W OTA │ • Rsync Bridge       │ • Auto-resume drops  │ • Headless batch prints  │
│ • STM32 HTTP Boot   │ • Remote SSH Tunnels │ • Compiler Packages  │ • (Slicer handles main)  │
└─────────────────────┴──────────────────────┴──────────────────────┴──────────────────────────┘
```

#### 3.8.2 Wireless Microcontroller OTA Flashing (Zero-Slicer Direct Pipeline)
- Because microcontrollers do not use an intermediate slicer, direct network flashing from the IDE is essential:
  - Flashes compiled firmware `.bin` files wirelessly over LAN to ESP32/ESP8266 devices using ArduinoOTA (UDP port 3232) or ElegantOTA HTTP endpoints.
  - Supports Raspberry Pi Pico W OTA flashing and STM32 HTTP bootloaders.
  - Auto-discovers local OTA-enabled microcontrollers via mDNS (`_arduino._tcp` and `_http._tcp`).

#### 3.8.3 Remote Lab SFTP Batch Sync & Configuration Management
- Multi-file queue for remote SBCs (Raspberry Pi, Orange Pi, Klipper hosts) and lab servers.
- Automatic resume on connection drop, conflict resolution (Overwrite, Rename, Skip), and background sync.

#### 3.8.4 Accelerated Asset & Toolchain Downloader
- Multi-part segmented HTTP/HTTPS downloader with automated resume and SHA256 checksum verification.
- In-place background extraction of heavy compiler toolchains (`arm-none-eabi-gcc`, `riscv32-unknown-elf-gcc`, `arduino-cli`) and 3D assets/datasheets without freezing the user interface.

#### 3.8.5 Optional Pre-Sliced G-Code Re-run Dispatch (Fallback Mode)
- While the primary slicer dispatches new prints, Maker's Notebook retains a lightweight Moonraker / OctoPrint API client for re-running pre-sliced, verified calibration models (bed level test, temperature tower, tolerance coin) directly from project archives without re-opening the slicer.

---

### 3.9 First-Class Embedded Toolchain & Arduino Studio

#### 3.9.1 Native `arduino-cli` Core Integration
- **Direct Engine Integration:** Embeds `arduino-cli` as a managed background daemon communicating over high-speed JSON-RPC / gRPC.
- **Visual Board & Port Selectors:** Prominently positioned header dropdowns with automatic USB device enumeration, displaying board FQBN (`esp32:esp32:esp32s3`), serial port (`/dev/ttyACM0`, `COM3`), and device VID:PID.
- **Graphical Board & Library Managers:** Search, install, and update official and community board cores (ESP32, RP2040, STM32, Teensy, AVR) and libraries directly within the interface.
- **One-Click Verify & Flash:** Instant compilation with structured diagnostic error parsing, highlighting syntax errors directly on code lines.

#### 3.9.2 Smart Serial Handoff Protocol
- Prevents serial port access conflicts during firmware programming:
  1. User triggers "Upload".
  2. Maker's Notebook automatically pauses and releases the active USB serial connection in the Serial Monitor.
  3. Flashing tool (`esptool`, `bossac`, `openocd`, `rp2040picotool`) claims the port and uploads binary.
  4. Flasher exits; Maker's Notebook automatically reclaims and re-opens the Serial Monitor within 100ms, streaming bootloader output with zero user intervention.

#### 3.9.3 PlatformIO & Clangd Language Server (LSP)
- **PlatformIO Integration:** Automatic detection of `platformio.ini` project configurations, supporting `pio run` and `pio run -t upload`.
- **Embedded C/C++ Clangd LSP:** Full language server support providing instant autocomplete, semantic syntax highlighting, jump-to-definition, parameter hints, and cross-reference finding for embedded C/C++.
- **Binary & Disassembly Inspector:** Built-in viewer for compiled `.elf`, `.hex`, and `.bin` binaries, displaying flash/RAM memory section bar charts (`.text`, `.data`, `.bss`) and disassembly inspection via `objdump`.

---

### 3.10 Universal Multi-VCS Hub & Multi-Engine Project Routing

#### 3.10.1 Multi-VCS Architecture & Concurrent Project Routing
Maker's Notebook solves a fundamental engineering paradox: Git is ideal for line-based firmware code, but fails catastrophically on massive binary 3D CAD files (`.step`, `.sldprt`) and PCB layouts (`.kicad_pcb`), where merge conflicts cannot be resolved with text diffs.

Maker's Notebook allows configuring **multiple version control engines concurrently inside a single project workspace** via path-based routing rules in `.maker/vcs_routing.json`:

```json
{
  "routing_rules": [
    {
      "pattern": "firmware/**",
      "engine": "jujutsu",
      "git_colocated": true,
      "description": "Firmware code tracked via Jujutsu with Git upstream mirror"
    },
    {
      "pattern": "cad/**",
      "engine": "subversion",
      "binary_locking": true,
      "auto_lock_on_open": true,
      "description": "Heavy 3D assemblies tracked via SVN with exclusive file locks"
    },
    {
      "pattern": "pcb/**",
      "engine": "perforce",
      "server": "perforce.lab:1666",
      "description": "KiCad boards and schematics tracked via Perforce Helix Core"
    },
    {
      "pattern": "docs/logs/**",
      "engine": "fossil",
      "sqlite_repo": ".maker/lab_notes.fossil",
      "description": "Lab build logs and technotes in a self-contained SQLite Fossil repo"
    }
  ]
}
```

#### 3.10.2 Next-Gen Jujutsu (`jj`) Engine Integration
- Native integration with `jj-lib` (Jujutsu Rust core).
- **Automatic Working-Copy Commits:** Every file edit automatically registers as an anonymous working copy revision. No uncommitted work can ever be lost due to editor crashes or accidental branch switches.
- **Conflict-as-First-Class-Object:** Merges that produce conflicts do not halt operations or lock the working directory; conflicts are stored cleanly in the commit tree for visual resolution at any time.
- **Operation Log (`jj op log`):** Complete linear history of every VCS command, providing 1-click instant undo/redo across any branch or rebase action.

#### 3.10.3 Fossil SCM (Embedded SQLite-Native Version Control)
- Full support for Fossil SCM. Entire project history, ticket tracker, and lab technotes live inside a single portable SQLite file (`.fossil`).
- Ideal for air-gapped, standalone embedded benches where zero-server, self-contained documentation is mandatory.

#### 3.10.4 Meta Sapling (`sl`) & Mercurial (`hg`) Engine Support
- Native support for Sapling (`sl`) and Mercurial (`hg`).
- Interactive smartlog visualizer for stacked diffs, dependent branches, and large-file management (`sl lfs` / `hg-largefiles`).

#### 3.10.5 Subversion (SVN) & Perforce Helix Core (`p4`) Binary Locking
- **Exclusive Checkout & File Locking:** Integrated controls for `svn lock` / `svn unlock` and `p4 edit` / `p4 submit`.
- When an engineer opens a 3D CAD model or PCB layout, Maker's Notebook checks lock status and prompts to acquire exclusive lock, preventing team members from modifying the file simultaneously.
- Visual lock indicators in the file tree and ribbon headers show the lock owner, timestamp, and lock message.

#### 3.10.6 Coordinated Multi-VCS Atomic Commits
- 1-click unified commit command: Creates coordinated, synchronized snapshots across all active engines simultaneously (e.g., commits firmware in Git/jj, locks/submits mechanical CAD in SVN/Perforce, and writes a build log in Fossil).

#### 3.10.7 Visual 3D CAD & EDA Schematic Diff Inspectors
- **Visual 3D CAD Diff:** Evaluates two revisions of an OpenSCAD model or STL/STEP file, performing an automated CSG boolean difference in WebGPU:
  - Added material rendered in **Green**.
  - Removed material rendered in **Red**.
  - Unmodified geometry rendered in **Translucent Gray**.
- **EDA Schematic & PCB Visual Diff:** Interfaces with `kicad-cli` and KiRI to render SVG overlays of schematic and PCB layout changes, highlighting routed trace differences and moved components across commits.

---

### 3.11 Remote Lab: SSH, SFTP Browser & Encrypted Key Vault

#### 3.11.1 Remote Host Profile Manager
- Profile configurations for lab machines: Raspberry Pi 3D printer hosts, remote Linux build servers, Home Assistant SBCs, and cloud VPS instances.
- Stores host address, port, username, authentication method, and default environment paths.

#### 3.11.2 Embedded SSH Terminal & SFTP Browser
- **Embedded SSH PTY Panes:** Terminal instances powered by `xterm.js` and Rust `russh` running directly on the horizontal ribbon.
- **Remote SFTP Filesystem Browser:** Remote directory tree with drag-and-drop transfers and direct in-place editing of remote configs (e.g., Klipper `printer.cfg`, systemd service files) inside Monaco, with automatic background sync upon save.

#### 3.11.3 Encrypted SSH Key Vault
- Secure key storage backed by OS Keychain (`libsecret` on Linux, Apple Keychain on macOS, Windows Credential Manager) or master AES-256-GCM vault.
- Built-in Ed25519 and RSA-4096 key generator; imports existing keys from `~/.ssh/`.
- **1-Click Public Key Deployment:** Deploys public keys to remote target hosts via automated `ssh-copy-id` scripting.
- **Port Forwarding & Tunneling:** 1-click SSH port tunnels (e.g., tunneling remote Moonraker port `7125` or remote camera streaming port `8080` to `localhost`).

---

### 3.12 Parametric 3D CAD Studio, Manifold CSG & OpenSCAD Ecosystem

#### 3.12.1 OpenSCAD Multi-Core Manifold Engine
- Uses modern OpenSCAD architecture powered by Emmett Lalish's **Manifold** geometry library.
- Replaces legacy single-threaded CGAL Nef polyhedra, delivering **10x to 100x rendering speedups** on complex models, fillets, and high `$fn` curves.
- Multi-threaded WebAssembly compilation executes in an isolated web worker, guaranteeing the editor UI never drops below 60fps during heavy geometric CSG evaluations.

#### 3.12.2 Interactive Parameter Customizer
- Automatically parses OpenSCAD variables and customizer annotation comments to render dynamic UI widgets in an inspector panel:
  ```scad
  /* [Enclosure Dimensions] */
  length = 120; // [50:1:250]
  width = 80;   // [40:1:150]
  height = 45;  // [20:1:100]
  wall_thickness = 2.4; // [1.2:0.2:4.0]

  /* [Hardware Options] */
  screw_type = "M3"; // [M2, M2.5, M3, M4]
  enable_ventilation = true;
  ```
- Adjusting sliders or dropdowns updates customizer variables in memory and re-evaluates the 3D mesh in sub-100ms.

#### 3.12.3 3D Viewport Tools & Slicer Handoff Architecture
- **Measurement Calipers & Tolerances:** Interactive 3D snap-to-vertex and point-to-point distance measurement calipers with bounding-box volume calculations.
- **Cross-Section Cut Planes:** Interactive XYZ clipping planes for inspecting internal wall clearances, infill spaces, and snap-fit tolerances.
- **Multi-Format 3D Viewer:** Native viewer for STL, 3MF, STEP (via OpenCASCADE WASM), and OBJ files.
- **1-Click "Slice in External Slicer" (`Ctrl+Shift+S`):**
  - Exports the current OpenSCAD parametric model to `.3mf` or `.step` (with embedded metadata, part dimensions, and filament tags).
  - Immediately launches the configured external slicer (**OrcaSlicer**, **PrusaSlicer**, **Bambu Studio**, or **Cura**) with the exported model placed on the virtual bed.
  - Leaves toolpath generation, support strategies, multi-material painting, and printer dispatch to the dedicated slicer.
- **Slicer Ingest & Metadata Watcher:**
  - Watches the project's `cad/exports/` folder and listens for slicer output files.
  - When the slicer exports or uploads G-code, Maker's Notebook automatically reads the slicer's header comments, extracting estimated print time, filament consumption (grams and meters), layer count, and optimal temperatures, logging them into project specs.
- **Layer-by-Layer G-Code Toolpath Inspector:** Visual inspection tool for loaded G-code files showing travel paths, retraction points, speed heatmaps, and volumetric extrusion rates.
- **Print Volume Bounds Checker:** Visual boundary warning if a parametric model exceeds the physical build dimensions of the target 3D printer profile.

#### 3.12.4 OpenSCAD Community Library Manager & GitHub Registry
- Integrated package manager aggregating the official OpenSCAD library catalog ([openscad.org/libraries.html](https://openscad.org/libraries.html)) and curated GitHub repositories.
- 1-click install, dependency resolution, and updates into the local project `libraries/` directory.
- **Pre-Bundled Offline Core Libraries:**
  - **BOSL & BOSL2:** Comprehensive modeling framework (attachments, bevels, transforms).
  - **NopSCADlib:** Extensive catalog of standard vitamins (fasteners, steppers, bearings, extrusions).
  - **Round-Anything:** Smooth fillets, chamfers, and polyrounds.
  - **Catch'n'Hole:** Nut catches, hex pockets, and screw countersinks.
  - **Gridfinity Ecosystem:** Parametric baseplates, standard bins, and drawer organizers.
  - **YAPP Generator:** Parametric PCB enclosures with snap-fits, standoffs, and port cutouts.
- **Monaco Library Autocomplete:** Monaco editor indexes installed libraries, providing instant autocomplete and hover documentation for all imported modules and functions.

---

### 3.13 Dual-Tier AI Engine, Model Context Protocol (MCP) & Hardened Response Vault

#### 3.13.1 Embedded Local Inference Engine (Offline Privacy Tier)
- In-app local model inference powered by native `llama.cpp` Rust bindings (on desktop) and WebGPU / MLC-LLM (on browser and mobile).
- Granular autocomplete model selector: Qwen-2.5-Coder (0.5B / 1.5B / 7B), DeepSeek-Coder, Gemma-2B, or custom GGUF weights.
- **Sub-50ms Ghost-Text Autocompletion:** Aggressive KV-cache pre-warming on cursor idle, streaming inline suggestions as translucent ghost text.
- **Response Time Telemetry:** Real-time metrics tracking Time-to-First-Token (TTFT), tokens-per-second (TPS), and total round-trip generation latency displayed on the status bar.

#### 3.13.2 Model Context Protocol (MCP) Lab Hardware Server & Client
Maker's Notebook implements both an **MCP Client** and an **MCP Hardware Server**, exposing physical laboratory instruments as standardized AI tool-calling endpoints:
- **Exposed MCP Tools:**
  - `read_serial_stream(port, duration_ms, filter_regex)`
  - `send_scpi_command(instrument_id, command)`
  - `capture_logic_traces(channels, sample_rate, num_samples)`
  - `flash_firmware_binary(target_fqbn, binary_path)`
  - `read_multimeter_value(channel)`
  - `set_power_supply(voltage, current_limit, output_state)`
- **Deterministic Hardware Safety Interlocks:** Safety clamps (maximum voltage limit, current over-current cutoffs, thermal thresholds) are enforced at the native driver level in Rust. If an AI prompt suggests `set_power_supply(32V)` on a 5V rail, the driver interlock rejects the command immediately, preventing hardware damage.

#### 3.13.3 Hardened Encrypted Response Vault & Anti-Scraping Defense
- **Threat Model:** Protects proprietary prompt context, frontier model outputs (Claude Code, OpenAI Codex, Antigravity), and trade-secret firmware algorithms against host malware, data scrapers, or unauthorized physical access.
- **Authenticated Strong Encryption at Rest:** Vault records encrypted using **ChaCha20-Poly1305** or **AES-256-XTS** with per-record salts, combined with Zstandard (zstd) compression.
- **Air-Gapped Key Isolation Modes:**
  1. *Physical Hardware Key Token:* Decryption key stored exclusively on a physical USB key or YubiKey / FIDO2 hardware token (HMAC-SHA1 / PIV / PKCS#11); unreadable by software without physical touch.
  2. *Argon2id Memory-Hard Passphrase:* Decryption key derived entirely from user memory; never written to disk or swap.
  3. *Isolated MicroVM / Enclave Key Daemon:* Key store isolated inside a dedicated microVM (Firecracker/QEMU) or hardware enclave (TPM 2.0 / Apple Secure Enclave / Android StrongBox). Host application requests record decryption over a strictly authenticated Unix domain socket without ever holding the master private key in host memory.
- **Volatile Memory Protection & Zeroization:** All decrypted plaintexts reside in pinned memory regions (`mlock` prevents paging to disk/swap) and are zeroed out via Rust's `zeroize` trait on drop.
- **Emergency Panic Switch (`Ctrl+Shift+Alt+Z`):** Immediately zeroes all decryption keys in memory, terminates active sessions, and locks the vault.

#### 3.13.4 Cloud AI Chat Hub & Dual Human/AI Sandboxes
- Dedicated conversational panel supporting API keys for Claude Code, OpenAI Codex, and Antigravity/Gemini.
- **Context Chips:** Tag specific assets into the prompt (`@file`, `@cad-model`, `@bom`, `@serial-log`, `@git-diff`, `@schematic`).
- **Dual Human & AI Work Environments:** AI agents operate in isolated ephemeral Git worktrees or isolated sub-workspace sandboxes, ensuring background AI edits never interfere with the human maker's active cursor or open files.
- **Interactive Inline Diff Reviewer:** Proposed AI code changes render as visual diffs with 1-click "Accept", "Reject", or "Partial Cherry-Pick" controls.

---

### 3.14 Hardware Lab Bench, USB Serial, Sigrok Decoders & SCPI Instrumentation

#### 3.14.1 Embedded Host PTY Terminal
- Built on `xterm.js` and Rust `portable-pty`.
- Native host shells (`bash`, `zsh`, `fish`, `powershell`) with full ANSI color support, terminal tabs, and ribbon column splits.

#### 3.14.2 Native USB Serial Monitor & Multi-Channel Plotter
- High-speed serial monitor supporting baud rates from 300 to 2,000,000+ baud.
- Hardware control toggles for DTR / RTS (essential for resetting ESP32 / Arduino boards into bootloader mode), line endings (`LF`, `CRLF`, `CR`), and millisecond timestamping.
- **Multi-Channel Real-Time Plotter:** Automatically parses streaming serial values (`temp:24.5,pressure:1013,current:1.24`) into real-time WebGL charts with auto-scaling, zoom, pan, and pause controls.
- **Data Logger:** Streams incoming serial telemetry directly into CSV files or timestamped markdown tables in project notes.

#### 3.14.3 Logic Analyzer Visualizer & Sigrok Protocol Decoders
- **Sigrok / PulseView Hardware Bridge:** Direct interface to low-cost USB logic analyzers (8-channel 24MHz Saleae clones, FX2-based hardware, Raspberry Pi Pico Logic).
- **130+ Protocol Decoders (via `libsigrokdecode`):** Decode digital bus traffic in real time:
  - *Serial Buses:* I2C, SPI, UART, RS-232, RS-485, 1-Wire, Microwire.
  - *Automotive & Industrial:* CAN Bus, CAN FD, LIN, Modbus RTU/ASCII.
  - *Microcontroller Debugging:* SWD (Serial Wire Debug), JTAG, AVR ISP.
  - *Audio & Media:* I2S, S/PDIF, MIDI, DMX512.
- **Decoded Packet Table:** Interactive packet list displaying timestamps, packet types, device hex addresses, payload bytes, and CRC/ACK validity checks.
- **Native Rust High-Speed Decoder Alternative:** Incorporates `packetry` and `oxrok-decode` for sub-millisecond USB packet decoding without Python overhead.

#### 3.14.4 SCPI Instrument Bus over WebSerial & USB
- Interfaces with benchtop multimeters, programmable DC power supplies (Rigol DP832, Siglent, Korad, Owon XDM1241), and electronic loads over standard SCPI (Standard Commands for Programmable Instruments):
  - Sends commands: `*IDN?`, `:MEAS:VOLT:DC?`, `:SOUR:VOLT 5.0`, `:OUTP ON`.
  - Automated voltage/current sweeps and battery discharge curve logging directly into notebook charts.

#### 3.14.5 Virtual Simulation Bridges (Wokwi & Renode)
- **Wokwi CLI & Simulation Runner:** Executes embedded simulation scenarios defined in `diagram.json` and `wokwi.toml`. Simulates ESP32/RP2040/AVR circuits, peripheral buttons, sensors, and displays without physical hardware.
- **Antmicro Renode Integration:** Full-system SoC emulation runner for ARM Cortex-M and RISC-V targets with Robot Framework test assertions and deterministic virtual-time execution.

---

### 3.15 Material & Stockroom Inventory Engine (Gridfinity & InvenTree)

#### 3.15.1 Digital Component & Material Stockroom
- Centralized database for electronic components, fasteners, raw stock, and 3D printing filaments.
- **Fastener Catalog:** Metric and Imperial specifications (M2, M2.5, M3, M4, M5 socket head cap screws, button heads, countersunk, hex nuts, nylon lock nuts, brass heat-set inserts, washers) with thread pitch and length filters.
- **Filament & Resin Spool Manager:** Tracks spool material (PLA, PETG, TPU, ABS, ASA, CF-Nylon), brand, color hex code, remaining spool weight (grams), and optimal nozzle/bed temperatures.
- **Semiconductor Catalog:** Microcontrollers, ICs, passives (resistors, capacitors, inductors), sensors, and breakout modules with footprint package types (`0805`, `SOIC-8`, `QFN-32`), voltage ratings, and pin counts.

#### 3.15.2 Dynamic Project BOM Engine
- Link inventory items directly into markdown project notes using `@part-sku(M3-12-SHCS)` or `@part-sku(ESP32-S3-WROOM-1)`.
- Calculates total prototype unit cost based on component quantities and current supplier pricing.
- **Stock Allocation & Deduction:** Automatically reserves stock during `Prototyping` phase and deducts parts from physical inventory when a project marks `Built`.
- **Distributor Reorder Links:** 1-click search and cart creation for DigiKey, Mouser, Adafruit, SparkFun, AliExpress, and McMaster-Carr.

#### 3.15.3 Gridfinity Ecosystem & Physical Bin Locator
- **Hierarchical Gridfinity Modeling:** Models workshop storage using the open 42mm Gridfinity standard:
  - `Cabinet -> Drawer 02 -> Baseplate (5x4) -> Bin C2 (1x2)`
- **InvenTree REST API Integration:** Synchronizes stock levels, locations, and part numbers bi-directionally with self-hosted InvenTree servers.
- **Automated Bin Label Generator:** Generates 12mm printable label tape layouts (Brother P-Touch / Dymo) and snap-in 3D-printable dual-color labels (`gflabel`), complete with human-readable part names, specs, and high-density 2D DataMatrix/QR codes.
- **Mobile Camera Barcode/QR Scanner:** Scan bin labels with a smartphone camera or USB bench webcam to instantly open the part's datasheet, update stock counts, or allocate parts to the active project.

---

### 3.16 Maker Tools, Interactive EDA Viewers & Lab Helpers

#### 3.16.1 Interactive Engineering Calculators
- **Electronics Calculators:** Ohm's Law, resistor voltage dividers, LED current-limiting resistors, 555 timer frequencies, and lithium-ion battery discharge runtime estimators.
- **PCB Trace Width & Current Capacity:** IPC-2152 standard calculations for internal and external copper trace widths based on target current (A), copper thickness (oz), and allowed temperature rise.
- **Mechanics & 3D Printing:** Stepper motor steps/mm calculator based on belt pitch (GT2 2mm), pulley tooth count (16T/20T), lead-screw lead, and driver microstepping (1/16, 1/32).
- **RF & Antenna Length:** Quarter-wave and dipole antenna length calculators for 433 MHz, 868 MHz, 915 MHz, and 2.4 GHz bands.

#### 3.16.2 Interactive MCU Pinout Explorer
- Interactive visual pinout cheatsheets for popular microcontrollers (ESP32-S3, RP2040, Arduino Nano, STM32 BlackPill, Teensy 4.1).
- Search and filter pins by alternate hardware function: PWM, ADC channels, I2C (SDA/SCL), SPI (MOSI/MISO/SCK), UART (TX/RX), or capacitive touch. Clicking a pin copies its macro name (`GPIO18`) to the clipboard.

#### 3.16.3 Native KiCad Schematic & PCB Layout Viewer
- Direct read-only vector rendering of KiCad 7/8/9 schematics (`.kicad_sch`) and board layouts (`.kicad_pcb`).
- Interactive component cross-probing: clicking a component on the schematic highlights its physical footprint and routed traces on the PCB view.
- Interactive BOM generator extracting part values, footprints, and manufacturer part numbers directly from schematic files.

#### 3.16.4 3D Printer Cockpit Telemetry, Build Logging & Spool Tracking (Moonraker / OctoPrint / Bambu)
- **Passive Lab Telemetry Widget:** Displays live nozzle/bed temperatures, fan speed, chamber temperature, print progress percentage, and time remaining in the notebook header or lab bench column without interrupting notes or code editing.
- **Automated Visual Build Logs (`on_print_finished` Snapshot Capture):**
  - When Moonraker, OctoPrint, or Bambu Lab emits a print completion event, Maker's Notebook automatically queries the printer's webcam endpoint (`GET /webcam/?action=snapshot`).
  - Downloads the high-resolution photo of the finished part on the build plate to `assets/prints/`.
  - Automatically appends a structured entry into `docs/build_log.md` containing the timestamp, total print duration, layer count, sliced file name, and embedded photo.
- **Spool Inventory Auto-Deduction (Spoolman Integration):**
  - Slicers embed exact filament usage metadata (`filament used [g]`) into the G-code header.
  - When the print finishes, Maker's Notebook captures the extruded weight and automatically decrements the remaining grams from the corresponding spool in the Material Stockroom (Phase 9 / Section 3.15), keeping physical inventory synchronized with zero manual entry.
- **Klipper Remote Lab Configuration & MCU Toolhead Flashing:**
  - In-place editing of `printer.cfg`, macros, and `moonraker.conf` over SFTP/SSH directly in Monaco with Klipper syntax highlighting and automated `RESTART` / `FIRMWARE_RESTART` macros.
  - Flashing Klipper toolhead MCU boards (CAN-bus toolheads like EBB36/EBB42, BTT Octopus, RP2040 toolhead boards) via USB DFU or CAN-bus bootloaders from the embedded terminal.

---

### 3.17 Interactive Computational Notebooks & Lab Dashboards (Jupyter/Observable)

#### 3.17.1 Executable Code Cells in Markdown
- Embed executable code cells directly inside standard Markdown notes using language runner tags:
  ````markdown
  ```python {run}
  import math
  r1, r2, v_in = 10000, 4700, 5.0
  v_out = v_in * (r2 / (r1 + r2))
  print(f"Calculated Voltage Divider Output: {v_out:.3f} V")
  ```
  ````
- In-gutter 1-click execution button (`Shift+Enter`), execution order badges (`[1]`, `[2]`), execution timer (`8ms`), and "Run All Below" controls.
- **Stateful Execution Kernels:** Variables, imported modules, and functions persist across cells within the same notebook document.

#### 3.17.2 Reactive UI Widget Bindings
- Inline markdown tags bind interactive UI widgets directly to kernel variables:
  ```markdown
  Set Target PWM: @slider(min=0, max=255, step=1, var="pwm_duty")
  Toggle Relay: @toggle(var="relay_state")
  Select Baud: @dropdown(options=["9600", "115200", "921600"], var="baud_rate")
  Adjust Frequency: @knob(min=10, max=10000, step=10, var="freq_hz")
  ```
- Moving a slider or adjusting a knob immediately updates the variable in the running kernel, re-computing downstream dependent formulas and streaming updated values to connected hardware instruments with zero UI lag.

#### 3.17.3 Rich Computational Outputs & Telemetry Charts
- Renders interactive 2D/3D charts via Apache ECharts, Plotly, and Vega-Lite.
- Dynamic data tables with column sorting, filtering, and CSV export.
- Embedded audio spectrum visualizers and rendered KaTeX mathematical solutions.

#### 3.17.4 Dynamic Card Dashboard Grid Mode (`Super+D`)
- 1-click transformation toggling any computational notebook into a responsive lab dashboard.
- Cells, output charts, and input widgets automatically tile into resizable, draggable card tiles: metric counters, circular gauges, toggle switchboards, status LEDs, and real-time line charts.
- Allows makers to rapidly assemble customized hardware test-jig cockpits without writing web frontend boilerplate.

#### 3.17.5 Embedded HTTP & API Request Runner
- First-class API request blocks embedded inside markdown (REST, WebSocket, SSE):
  ````markdown
  ```http {run}
  GET http://192.168.1.150/printer/info
  Accept: application/json
  ```
  ````
- Inspects status codes, latency, headers, and formatted JSON bodies, with the ability to pipe response JSON payloads directly into downstream Python or JavaScript notebook variables.

#### 3.17.6 Reactive DAG vs. Linear Execution Engine
- Supports two selectable execution paradigms:
  1. *Reactive Graph Mode (Observable / Marimo Style):* Automatically traces variable dependencies in a Directed Acyclic Graph (DAG). Modifying an upstream variable or UI slider cascades execution only to affected downstream cells.
  2. *Linear State Mode (Jupyter Style):* Traditional sequential top-to-bottom cell execution with manual execution control.

---

### 3.18 Visual Flow Logic Editor & Universal Event Automation (Node-RED/n8n)

#### 3.18.1 Infinite Visual Automation Flow Canvas
- Dedicated node-graph canvas pane integrated directly into the horizontal ribbon window manager.
- Drag-and-drop nodes connected by animated Bezier curve wires displaying live data pulses as message packets transit between nodes.
- **Node Palette Categories:**
  - *Triggers:* File events, window focus, serial patterns, 3D print events, webhooks, cron timers.
  - *Logic & Gates:* If/Else, switch cases, debouncers, rate limiters, latches.
  - *Interpreters:* Sandboxed Python (Pyodide), JavaScript (QuickJS), Lua (LuaJIT), Shell.
  - *Hardware & Serial:* USB serial write, SCPI query, GPIO toggle, logic capture trigger.
  - *Network & API:* HTTP Request, MQTT publish/subscribe, WebSocket, Discord/Telegram notification.
  - *File I/O:* Read/write note, append CSV log, atomic snapshot export, CAD recompile.
  - *AI Prompts:* Local AI transformation, Cloud LLM query, prompt formatting.
  - *Custom Sub-Flows:* Reusable nested node groups with encapsulated inputs/outputs.

#### 3.18.2 Universal Event Bus & Deep Trigger Matrix
The program-wide event bus hooks into every lifecycle event in Maker's Notebook:

```
┌─────────────────────────────────────────────────────────────────────────────────────────────┐
│                          UNIVERSAL EVENT BUS — TRIGGER MATRIX                               │
├─────────────────────┬──────────────────────┬──────────────────────┬─────────────────────────┤
│ FILE & WORKSPACE    │ HARDWARE & SERIAL    │ FABRICATION & PRINT  │ APPLICATION & TIMERS    │
│ • on_file_save      │ • on_serial_data     │ • on_print_start     │ • on_window_focus       │
│ • on_file_edit      │ • on_serial_regex    │ • on_print_layer     │ • on_window_blur        │
│ • on_file_open      │ • on_port_connect    │ • on_print_finish    │ • on_desktop_switch     │
│ • on_vcs_commit     │ • on_port_disconnect │ • on_print_error     │ • on_app_idle_timeout   │
│ • on_vcs_conflict   │ • on_scpi_response   │ • on_cad_recompile   │ • cron_interval_timer   │
└─────────────────────┴──────────────────────┴──────────────────────┴─────────────────────────┘
```

#### 3.18.3 Comprehensive Notebook Automation API
Visual flows and automation scripts can invoke any internal functionality through the Automation API:
- `app.ribbon.focus_column(index_or_id)`
- `app.workspace.switch_desktop(desktop_number)`
- `app.notes.create_or_append(path, content)`
- `app.cad.recompute_and_export(scad_path, output_stl)`
- `app.printer.dispatch_gcode(printer_id, gcode_path, auto_start)`
- `app.serial.send_bytes(port, payload)`
- `app.ai.execute_prompt(prompt, engine)`

#### 3.18.4 Multi-Language Embedded Interpreter Runtimes
- **Python Runtime:** Zero-install client-side execution via Pyodide WebAssembly, with optional automatic delegation to native host Python virtual environments (`.venv`).
- **JavaScript / TypeScript Runtime:** Embedded QuickJS engine for sub-millisecond function node execution.
- **Lua Runtime:** Native Lua 5.4 / LuaJIT via Rust `mlua` for deterministic, low-overhead embedded scripting.
- **POSIX Shell Bridge:** Secure sandboxed shell command runner for invoking local CLI utilities.

#### 3.18.5 Visual Flow Debugger & Declarative Storage
- **Wire Peeking:** Hovering over any Bezier wire displays the latest JSON message payload and transit timestamp.
- **Execution Latency Profiling:** Displays per-node execution time badges (e.g., `1.4ms`), highlighting automation bottlenecks.
- **Declarative Storage:** Flows persist as clean JSON/YAML files under `flows/`, enabling standard Git version control and team reviews.

---

### 3.19 Universal File Engine, Archive Inspector & Document Cleanup Workbench

#### 3.19.1 Universal File Previewer & Virtual Archive Inspector (Any File, Compressed or Not)
Maker's Notebook includes a universal virtual file engine capable of previewing and opening any file format without external applications:
- **Magic-Byte MIME Sniffing & File Signature Routing:**
  - Identifies file types even when file extensions are missing or incorrect by sniffing magic byte signatures (e.g., detecting ELF, Mach-O, PE, ZIP, Zstandard, SQLite, PNG, PDF headers).
- **In-Place Virtual Archive Explorer (Compressed & Container Formats):**
  - Directly opens and mounts compressed archives: `.zip`, `.tar`, `.tar.gz` (`.tgz`), `.tar.zst` (`.tzst`), `.tar.bz2`, `.tar.xz`, `.7z`, `.rar`, `.gz`, `.zst`, `.bz2`, `.xz`.
  - Makers can navigate archive folder trees virtually, search contents, and double-click to preview or edit any nested document or code file **without manually extracting the archive to disk**.
  - Supports extracting individual files, adding files into existing archives, and repacking with high-ratio Zstandard compression.
- **Interactive Hex Grid & Binary Inspector:**
  - For unparsed binary files, compiled firmware blobs (`.bin`, `.hex`, `.elf`), EEPROM dumps, raw serial captures, or corrupted files:
    - Interactive hex grid displaying memory address offsets, 16 hex byte columns, and ASCII/UTF-8 decoded sidebar with synchronized cursor highlight.
    - **Variable Type Inspector:** Select any byte sequence to view decoded values as `uint8`, `int8`, `uint16_le`, `uint16_be`, `uint32_le`, `uint32_be`, `float32`, `float64`, Unix timestamps, and bitfield flags.
    - **Shannon Entropy Visualization:** Visual bar graph across file chunks displaying entropy density (0.0 to 8.0), instantly identifying encrypted payload sections, compressed streams, or zero-padded sectors.
    - **Binary Diffing:** Side-by-side hex comparison between two binary firmware revisions with modified bytes highlighted.
- **High-Performance Virtualized Structured Data Grid:**
  - Instantaneous virtualized table rendering for `.csv`, `.tsv`, `.parquet`, `.json`, `.jsonl`, `.yaml`, `.toml`, `.xml`, and `.kdl`.
  - Capable of opening multi-gigabyte telemetry logs with zero UI freeze using row virtualization.
  - Interactive multi-column sorting, type-aware filtering (numbers, dates, strings), column re-ordering, and regex row search.
- **Comprehensive Hardware & Engineering Media Previews:**
  - **PDF Datasheet Reader:** High-speed vector PDF renderer with full-text search, pin table bookmarks, and 1-click clipping into notes.
  - **KiCad Schematic & PCB Layouts:** Native read-only vector viewer for `.kicad_sch` and `.kicad_pcb` with netlist search and layer isolation.
  - **G-code & 3D Fabrication Toolpaths:** 3D toolpath viewer with travel moves, extrusion heatmaps, and layer scrubber.
  - **3D Mechanical Meshes:** Three.js / WebGPU renderer for `.stl`, `.3mf`, `.step`, `.stp`, and `.obj` with wireframe and measurement calipers.
  - **Digital Logic Waveforms:** Value Change Dump (`.vcd`) and Sigrok (`.sr`) interactive digital trace viewers with zoom, cursor markers, and timing bus decoders.
  - **Media & Audio:** Hardware image viewer (`.svg`, `.png`, `.jpg`, `.webp`, `.bmp`, `.tiff`, `.ico`, `.heic`) with pixel zoom and color picker, plus video/audio build log player (`.mp4`, `.webm`, `.wav`, `.mp3`).

#### 3.19.2 Character Detection, Encoding Engine & Trojan Source Security
- **Universal Character Encoding Auto-Detection:**
  - Backed by ICU and Rust `encoding_rs` / `chardet-ng`: automatically determines document character encodings with high confidence.
  - Supports UTF-8, UTF-16LE, UTF-16BE, UTF-32, ISO-8859-1 (Latin1), Windows-1252, Shift-JIS, EUC-KR, GBK, Big5, and ASCII.
  - Manual encoding override dropdown on the status bar for re-interpreting files under different character sets without file corruption.
- **Non-Destructive Byte Order Mark (BOM) Management:**
  - Automatically detects UTF-8 BOM (`EF BB BF`), UTF-16 LE/BE BOMs.
  - Option to preserve or cleanly strip BOMs during save, preventing compiler and shell script errors caused by unwanted BOM markers.
- **Line Ending Detection & 1-Click Conversion:**
  - Status bar indicator displaying active document line endings (`LF`, `CRLF`, `CR`).
  - 1-click conversion between Unix (`LF`) and Windows (`CRLF`) formats, with optional `.gitattributes` auto-enforcement.
- **Invisible & Malicious Unicode Scanner (Trojan Source Protection):**
  - Scans and visually flags dangerous or invisible Unicode characters:
    - Zero-width spaces (`\u200B`), zero-width joiners (`\u200D`), and non-breaking spaces (`\u00A0`).
    - **Trojan Source & Bi-Directional (Bidi) Override Attacks:** Detects Unicode directional override characters (`\u202E`, `\u202D`, `\u2066`) often used to disguise malicious code logic in C/C++ firmware while appearing harmless in editors.
    - Homoglyph detection: Flags look-alike Cyrillic or Greek characters embedded in variable names.

#### 3.19.3 Universal Tree-Sitter & Monaco Syntax Highlighting (100+ Languages)
- Universal syntax highlighting powered by Tree-Sitter grammars and Monaco:
  - **Embedded Systems & Firmware:** C, C++, Rust, Assembly (ARM, RISC-V, AVR, x86_64), MicroPython, Arduino (`.ino`), Linker Scripts (`.ld`), DeviceTree (`.dts`, `.dtsi`).
  - **CAD & Hardware Description:** OpenSCAD (`.scad`), KiCad S-expressions (`.kicad_sch`, `.kicad_pcb`), G-code, Verilog, SystemVerilog, VHDL.
  - **Scripting & Interpreters:** Python, JavaScript, TypeScript, Lua, Bash/POSIX Shell, PowerShell, Make, CMake, Kconfig.
  - **Data, Config & Machine Control:** JSON, JSONC, YAML, TOML, KDL, INI/CFG (Klipper `printer.cfg`), XML, SCPI script, SQL, CSV/TSV.
  - **Documentation & Math:** Markdown, LaTeX, KaTeX, HTML, CSS, Diff/Patch, Mermaid, WaveDrom.

#### 3.19.4 Comprehensive Document Analysis, Cleanup & Formatting Workbench (CyberChef & DevToys Style)
Integrated "Swiss Army Knife" utility panel accessible via hotkey (`Ctrl+Shift+T` / `Super+T`) or context menu, providing rich toolsets for analyzing, cleaning, and transforming document text:
- **Document & Code Prettifiers / Formatters:**
  - Integrated formatters for JSON, YAML, XML, HTML, CSS, Markdown, C/C++ (clang-format), Rust (rustfmt), Python (ruff/black), and Shell (shfmt).
  - Configurable indentation rules (tabs vs. 2/4 spaces) with 1-click "Format Document" (`Shift+Alt+F`).
- **Whitespace Sanitization & Cleanup:**
  - Trim trailing whitespace across document or selection.
  - Convert tabs to spaces / spaces to tabs with configurable tab stop widths.
  - Collapse multiple consecutive blank lines into single blank lines.
  - Remove empty lines or strip leading/trailing line whitespace.
- **Log Sanitization & ANSI Escape Sequence Stripper:**
  - 1-click scrubber removing ANSI color codes, VT100 control sequences (`\x1b[32m`), and terminal carriage returns (`\r`) from raw USB serial logs, compiler dumps, and SSH terminal recordings.
  - Removes non-printable ASCII control characters (`\x00` - `\x1F` excluding standard newlines and tabs).
- **Data & Line Manipulation Tools:**
  - **Sort Lines:** Alphabetical (A-Z / Z-A), natural numerical sort, case-sensitive/insensitive sort, and reverse line order.
  - **Deduplicate Lines:** Remove duplicate lines while preserving original ordering or sorting uniquely.
  - **Filter / Grep Lines:** Keep only lines matching a regex pattern or remove lines matching a pattern.
  - **Line Prefix / Suffix Injector:** Batch prepend or append strings, line numbers, or quotes across all selected lines.
  - **Text Wrap & Unwrap:** Hard wrap text at specified column width (e.g., 80 or 100 characters) or unwrap formatted paragraphs into single lines.
  - **Table / Data Converter:** 1-click conversion between CSV, TSV, Markdown tables, and JSON arrays of objects.
- **Case Conversion Utilities:**
  - Transform text across: `camelCase`, `snake_case`, `kebab-case`, `PascalCase`, `CONSTANT_CASE`, `Title Case`, `lowercase`, and `UPPERCASE`.
- **Forensic Encoders, Decoders & Radix Converters:**
  - **Base64:** Encode and decode standard, URL-safe, and MIME Base64 with padding toggles.
  - **Hexadecimal:** String to hex dump, hex bytes to ASCII/UTF-8 string, with spaced, prefixed (`0x`), or continuous formats.
  - **URL & HTML Entities:** URL encode/decode (RFC 3986) and HTML entity escape/unescape.
  - **Endianness Byte-Swapper:** Swap byte orders (16-bit, 32-bit, 64-bit big-endian <-> little-endian) for raw binary registers and hex payloads.
  - **Integer Radix Converter:** Live conversion between Binary (`0b...`), Octal (`0o...`), Decimal, and Hexadecimal (`0x...`).
- **Cryptographic Hash & Checksum Workbench:**
  - Generates instant file or selection hashes: MD5, SHA-1, SHA-256, SHA-512, CRC32, and BLAKE3 with 1-click clipboard copy.
  - Checksum comparison tool: paste a vendor-provided hash (e.g., from a datasheet or toolchain download) to verify file integrity with visual pass/fail indicator.
- **Regex Testing & Token Extraction Workbench:**
  - Live regex test playground running against document text with real-time match highlighting and capture group breakdowns.
  - **Batch Extraction:** Extract all matching groups into a clean table or newline-delimited list (e.g., extract all `GPIO\d+` pin occurrences, MAC addresses, IP addresses, or hex addresses from firmware logs).

---

### 3.20 Project Configuration Engine & Settings Studio (`.maker/config.json`)

#### 3.20.1 Per-Project Isolation Philosophy (Zero Global Bleed)
Maker's Notebook treats every project as a self-contained engineering entity. All operational parameters—which AI models are permitted to inspect code, which compiler or toolchain to run (if any), target microcontroller architectures, serial baud rates, and CAD slicer paths—are stored locally in `.maker/config.json` (or root `maker.config.json`).
- **Zero Global Contamination:** A drone autopilot project can run `cargo` (Rust embedded) targeting `thumbv7em-none-eabihf` with an offline local `qwen-2.5-coder-7b` model and strict response vaulting, while a separate 3D printed mechanical bracket project runs with `toolchain: "none"`, OpenSCAD Manifold, and cloud `claude-3-7-sonnet`.
- **Portability & Version Control:** The configuration file is pure JSON, designed to be checked into version control so team members and build machines share identical compiler and hardware definitions.

#### 3.20.2 Granular AI Model Selection & Privacy Policy Matrix
Configure active AI models and strict privacy boundaries per project:
- **`ai.autocomplete_model`:** Active model for inline ghost-text completions:
  - Options: Local models (`local:qwen-2.5-coder-0.5b`, `local:qwen-2.5-coder-1.5b`, `local:deepseek-coder-1.3b`, `local:custom-gguf`), Cloud models (`cloud:claude-3-5-haiku`, `cloud:gpt-4o-mini`), or `disabled`.
  - Configurable max generation tokens (default 32) and temperature (default 0.1).
- **`ai.chat_model`:** Primary reasoning model for the side-panel chat hub and multi-file refactoring:
  - Options: `cloud:claude-3-7-sonnet`, `cloud:gemini-2.5-pro`, `cloud:gpt-4o`, `local:llama-3.3-70b-q4`, `local:deepseek-r1-q4`.
- **`ai.context_boundary`:** Explicit whitelist and blacklist globs:
  - Whitelist: Defines readable directories (e.g., `["src/**", "cad/**", "docs/**"]`).
  - Blacklist: Prevents confidential or sensitive files from ever entering model prompt windows (e.g., `[".env*", "secrets/**", "*.pem", "*.key", "credentials.json", "private_notes.md"]`).
- **`ai.response_vault_mode`:** Hardened response vault encryption policy for the project:
  - `hardened_token`: Encryption tied to physical USB / YubiKey hardware token.
  - `passphrase`: AES-256-GCM derived via Argon2id.
  - `ephemeral`: Keys reside in memory only and wipe on project close.
  - `plaintext`: Unencrypted response caching for non-sensitive builds.

#### 3.20.3 Multi-Toolchain & Compiler Engine ("If Any")
Makers work across wildly diverse physical computing domains. The project configuration engine provides full flexibility over what compilers are invoked—or whether any compiler is used at all:
- **`build.enabled`:** Master toggle. If set to `false` or `toolchain: "none"`, all compile/upload buttons are cleanly removed from the toolbar, and background compiler listeners are disabled (eliminating IDE bloat for pure CAD, PCB, or lab note projects).
- **Supported Toolchain Backends (`build.toolchain`):**
  - **`none`:** Clean mode for pure 3D printing, electronics documentation, or notebook calculations.
  - **`arduino-cli`:**
    - `board_fqbn`: Microcontroller target (e.g., `esp32:esp32:esp32s3`, `rp2040:rp2040:pico`, `arduino:avr:nano`).
    - `custom_build_properties`: Pass custom preprocessor macros and compile flags (e.g., `build.extra_flags=-DDEBUG_LEVEL=3 -DENABLE_CAN_BUS`).
    - `programmer`: In-system programmer choice (`esptool`, `picotool`, `stlink`, `jlink`).
  - **`platformio`:**
    - `environment`: Target environment from `platformio.ini` (e.g., `env:featheresp32s3`).
    - `custom_ini_path`: Alternate path if not in project root.
  - **`cmake` / `make`:**
    - Toolchain file (`arm-none-eabi.cmake`), generator (`Ninja` / `Unix Makefiles`), build type (`Debug`, `Release`, `RelWithDebInfo`).
    - Compiler binaries: Explicit overrides for `CC`, `CXX`, `AS`, and `LD` (e.g., `/opt/arm-toolchain/bin/arm-none-eabi-gcc`).
  - **`cargo` (Rust Embedded):**
    - `target`: Target triple (e.g., `thumbv7em-none-eabihf`, `riscv32imc-unknown-none-elf`).
    - `runner`: Hardware flashing runner (e.g., `probe-rs run --chip STM32F401CCUx`).
    - `features`: Cargo feature flags to compile.
  - **`custom_script`:**
    - Arbitrary user-defined build command (e.g., `./tools/build.sh --target prod`) and flash command (`./tools/flash.sh`).
    - Custom regex patterns to extract error lines, file paths, and column numbers for inline Monaco error gutters.
- **Optimization & Diagnostic Flags:**
  - Optimization level: `-O0` (Debug), `-O2` (Speed), `-Os` (Size / flash constrained), `-Oz` (Extreme size).
  - Warnings policy: `-Wall`, `-Wextra`, `-Werror` (treat warnings as errors).

#### 3.20.4 CAD, Slicer & Target Machine Settings
- **`cad.engine`:** `openscad` (with Manifold multi-threading enabled), `freecad`, or `none`.
- **`cad.slicer_executable`:** Absolute path or command name to external slicer (e.g., `orca-slicer`, `prusa-slicer`, `BambuStudio`).
- **`cad.target_printer`:**
  - Build volume bounds `[x, y, z]` in millimeters (e.g., `[256, 256, 256]`).
  - Nozzle diameter (`0.4mm`, `0.6mm`), bed shape (`rectangular`, `circular`), and center origin offset.

#### 3.20.5 Hardware Lab & Instrumentation Defaults
- **`hardware.default_serial_port`:** Preferred serial device (e.g., `/dev/ttyACM0`, `COM4`) and default baud rate (`115200`, `921600`).
- **`hardware.dtr_rts_mode`:** Reset line behavior (`esp32_autoreset`, `dtr_active_low`, `none`).
- **`hardware.sigrok`:** Default logic analyzer sample rate (`24MHz`), channel labels (`ch0: I2C_SDA`, `ch1: I2C_SCL`), and auto-loaded protocol decoders.
- **`hardware.scpi_instruments`:** Registered lab devices (DMM, bench power supply addresses) for automated script access.

#### 3.20.6 Interactive Project Settings Studio UI (`Ctrl+,` / Project Gear Menu)
Makers do not need to edit JSON by hand unless they choose to. The Settings Studio provides a clean graphical interface with live hardware and environment diagnostics:
- **Live Toolchain Discovery:**
  - Scans system environment upon opening: displays green checkmarks for detected toolchains (`✓ arduino-cli 0.35.3`, `✓ arm-none-eabi-gcc 13.2`, `✓ OrcaSlicer 2.1`, `✓ OpenSCAD 2024.11-nightly with Manifold`).
  - 1-click download / install triggers for missing toolchains via the Transfer Hub.
- **Visual Board Picker:** Searchable graphical board browser displaying official core logos, MCU specs, and pin counts.
- **Model Weight Dropdown:** Automatically populates with local GGUF weights found in the application model folder or connected cloud API keys.

---

## 4. Data Models, File Structures & Wire Protocols

### 4.1 Project Directory Layout (`.maker/`)

```
my-hardware-project/
├── .maker/                         # Project metadata & local configuration
│   ├── config.json                 # Master Project Configuration (models, toolchain, hardware)
│   ├── workspace.json              # Ribbon window positions, splits & camera state
│   ├── vcs_routing.json            # Multi-VCS path-based routing rules
│   ├── lab_notes.fossil            # Embedded SQLite Fossil repo (if enabled)
│   ├── encrypted_vault.bin         # ChaCha20 encrypted response records
│   ├── snapshots/                  # Point-in-time micro-versions (.tar.zst)
│   └── ai/                         # Optional sidecar semantic tags & notes
├── firmware/                       # Embedded firmware source code (Git/jj tracked)
│   ├── platformio.ini              # PlatformIO environment configuration
│   └── src/
│       ├── main.cpp                # Firmware entry point
│       └── pins.h                  # Hardware pin definitions
├── cad/                            # Mechanical 3D CAD models (SVN/Perforce locked)
│   ├── enclosure.scad              # Parametric OpenSCAD assembly
│   ├── vitamins.scad               # Fasteners and bearings imports
│   └── exports/
│       ├── enclosure_top.stl       # Generated fabrication mesh
│       └── enclosure_bottom.3mf    # 3MF with slicer color data
├── pcb/                            # KiCad electronic designs (SVN/Perforce tracked)
│   ├── controller.kicad_sch        # Schematic sheets
│   └── controller.kicad_pcb        # Multi-layer PCB layout
├── docs/                           # Engineering notes & documentation (Markdown)
│   ├── build_log.md                # Daily lab notes with embedded widgets
│   ├── test_report.md              # AI-synthesized quality audit report
│   ├── mindmap.md                  # Bi-directional visual architecture map
│   └── tasks.md                    # Markdown Kanban board
├── flows/                          # Visual automation flows (Node-RED style)
│   └── automated_test_jig.json     # Declarative event automation graph
├── libraries/                      # Local OpenSCAD community libraries
│   ├── BOSL2/                      # Belfry OpenSCAD Library v2
│   └── YAPP/                       # Yet Another Parametric PCB Enclosure
└── bom.json                        # Bill of Materials specification & pricing
```

### 4.2 JSON Schemas & Data Contracts

#### 4.2.1 Workspace Ribbon State Schema (`.maker/workspace.json`)
```json
{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "title": "WorkspaceRibbonState",
  "type": "object",
  "properties": {
    "active_desktop": { "type": "integer", "minimum": 1, "maximum": 9 },
    "desktops": {
      "type": "array",
      "items": {
        "type": "object",
        "properties": {
          "id": { "type": "integer" },
          "name": { "type": "string" },
          "ribbon_scroll_offset_x": { "type": "number" },
          "focused_column_index": { "type": "integer" },
          "columns": {
            "type": "array",
            "items": {
              "type": "object",
              "properties": {
                "id": { "type": "string" },
                "width": { "type": "number" },
                "splits": {
                  "type": "array",
                  "items": {
                    "type": "object",
                    "properties": {
                      "type": { "type": "string", "enum": ["editor", "cad", "terminal", "serial", "mindmap", "kanban", "flow", "dashboard"] },
                      "file_path": { "type": "string" },
                      "height_ratio": { "type": "number" },
                      "state": { "type": "object" }
                    },
                    "required": ["type", "height_ratio"]
                  }
                }
              },
              "required": ["id", "width", "splits"]
            }
          }
        },
        "required": ["id", "ribbon_scroll_offset_x", "columns"]
      }
    }
  },
  "required": ["active_desktop", "desktops"]
}
```

#### 4.2.2 Master Project Configuration Schema (`.maker/config.json`)
```json
{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "title": "MakerProjectConfiguration",
  "type": "object",
  "properties": {
    "project_name": { "type": "string" },
    "version": { "type": "string", "default": "0.1.0" },
    "description": { "type": "string" },
    "tags": { "type": "array", "items": { "type": "string" } },
    "virtual_desktop": { "type": "integer", "minimum": 1, "maximum": 9, "default": 1 },
    "ai": {
      "type": "object",
      "properties": {
        "autocomplete_model": {
          "type": "string",
          "default": "local:qwen-2.5-coder-1.5b",
          "description": "Model used for inline ghost text: 'local:qwen-2.5-coder-1.5b', 'cloud:claude-3-5-haiku', or 'disabled'"
        },
        "chat_model": {
          "type": "string",
          "default": "cloud:claude-3-7-sonnet",
          "description": "Primary conversational chat and code refactoring model"
        },
        "context_boundary": {
          "type": "object",
          "properties": {
            "whitelist": { "type": "array", "items": { "type": "string" }, "default": ["src/**", "cad/**", "docs/**"] },
            "blacklist": { "type": "array", "items": { "type": "string" }, "default": [".env*", "secrets/**", "*.pem", "*.key", "credentials.json"] }
          },
          "required": ["whitelist", "blacklist"]
        },
        "response_vault_mode": {
          "type": "string",
          "enum": ["hardened_token", "passphrase", "ephemeral", "plaintext"],
          "default": "ephemeral"
        }
      },
      "required": ["autocomplete_model", "chat_model", "context_boundary"]
    },
    "build": {
      "type": "object",
      "properties": {
        "enabled": { "type": "boolean", "default": true },
        "toolchain": {
          "type": "string",
          "enum": ["none", "arduino-cli", "platformio", "cmake", "make", "cargo", "custom_script"],
          "default": "none"
        },
        "board_fqbn": { "type": "string", "example": "esp32:esp32:esp32s3" },
        "environment": { "type": "string", "example": "env:esp32s3" },
        "compiler_path": { "type": "string", "example": "/usr/bin/arm-none-eabi-gcc" },
        "build_flags": { "type": "array", "items": { "type": "string" }, "default": ["-O2", "-Wall"] },
        "flash_tool": { "type": "string", "enum": ["esptool", "probe-rs", "picotool", "openocd", "dfu-util", "custom"], "default": "esptool" },
        "custom_build_command": { "type": "string" },
        "custom_flash_command": { "type": "string" }
      },
      "required": ["enabled", "toolchain"]
    },
    "cad": {
      "type": "object",
      "properties": {
        "engine": { "type": "string", "enum": ["openscad", "freecad", "step_only", "none"], "default": "openscad" },
        "manifold_backend": { "type": "boolean", "default": true },
        "slicer_executable": { "type": "string", "example": "/usr/bin/orca-slicer" },
        "target_printer": {
          "type": "object",
          "properties": {
            "name": { "type": "string" },
            "build_volume": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "default": [256, 256, 256] },
            "nozzle_diameter": { "type": "number", "default": 0.4 }
          }
        }
      },
      "required": ["engine"]
    },
    "hardware": {
      "type": "object",
      "properties": {
        "default_serial_port": { "type": "string", "example": "/dev/ttyACM0" },
        "default_baud_rate": { "type": "integer", "default": 115200 },
        "dtr_rts_mode": { "type": "string", "enum": ["esp32_autoreset", "dtr_active_low", "none"], "default": "esp32_autoreset" },
        "sigrok_sample_rate": { "type": "string", "default": "24MHz" }
      }
    }
  },
  "required": ["project_name", "ai", "build", "cad"]
}
```

#### 4.2.3 Event Bus Message Payload Schema
```json
{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "title": "EventBusMessage",
  "type": "object",
  "properties": {
    "event_id": { "type": "string", "format": "uuid" },
    "topic": { "type": "string" },
    "timestamp_us": { "type": "integer" },
    "source": { "type": "string" },
    "payload": {
      "type": "object",
      "properties": {
        "file": { "type": "string" },
        "port": { "type": "string" },
        "baud": { "type": "integer" },
        "raw_bytes": { "type": "string", "contentEncoding": "base64" },
        "parsed_json": { "type": "object" },
        "metric_value": { "type": "number" }
      }
    }
  },
  "required": ["event_id", "topic", "timestamp_us", "payload"]
}
```

### 4.3 Hardware Wire Protocols & Telemetry Formats

#### 4.3.1 SCPI over WebSerial Frame Structure
```
[Client Request]   -->  ASCII Command + Line Feed: "*IDN?\n"
[Instrument Echo]  <--  ASCII Response + Line Feed: "RIGOL TECHNOLOGIES,DP832,DP8C1234567,00.01.16\n"
[Voltage Query]    -->  ":MEAS:VOLT? CH1\n"
[Instrument Echo]  <--  "5.0012\n"
```

#### 4.3.2 Moonraker WebSocket Telemetry Stream
```json
{
  "jsonrpc": "2.0",
  "method": "notify_status_update",
  "params": [
    {
      "heater_bed": { "temperature": 60.02, "target": 60.0 },
      "extruder": { "temperature": 215.14, "target": 215.0 },
      "print_stats": { "filename": "enclosure_top.gcode", "progress": 0.428, "state": "printing" }
    },
    1730850000.124
  ]
}
```

---

## 5. Phased Implementation Roadmap & Milestones

### Phase 1: Core Shell, Zero-Latency Window Manager & File Engine
- [ ] Initialize Tauri 2.0 Rust project scaffold with high-performance WebGPU canvas view.
- [ ] Implement infinite horizontal ribbon layout engine with kinetic smooth scrolling and column virtualization.
- [ ] Build dynamic vertical sub-splitting system with resizable gutter handles.
- [ ] Implement multi-project virtual desktop manager (`Super+1..9`) with in-memory state switching (<15ms).
- [ ] Build Monaco Editor integration with debounced atomic file saving and micro-versioning reverse delta engine.
- [ ] Implement SQLite FTS5 cross-project omnisearch indexer (`Ctrl+Shift+F`).
- [ ] Implement Encrypted VHD / LUKS container mount/unmount automation for confidential project workspaces.

### Phase 2: Visual Workspaces (Markdown Mindmaps & Kanban)
- [ ] Build bi-directional Markdown AST parser mapping indented bullet lists to D3/Markmap interactive node trees.
- [ ] Implement real-time drag-and-drop mindmap canvas reorganization updating markdown text indentation.
- [ ] Build Markdown-native Kanban board parser mapping `## Headings` to columns and `- [ ]` tasks to cards.
- [ ] Add drag-and-drop card physics with automatic heading rewriting in the underlying `.md` file.
- [ ] Add card metadata chips: priority tags, due dates, linked notes, and sub-task progress bars.
- [ ] Build 1-click vector export (SVG, high-res PNG, printable PDF) for mindmaps.

### Phase 3: AI-Augmented Templating & Report Generator
- [ ] Embed sandboxed Minijinja templating engine in Rust backend with asynchronous filter support.
- [ ] Implement interactive user input form generator (`{{ input.name | prompt(...) }}`).
- [ ] Build inline AI prompt execution blocks (`{{ ai.prompt(...) }}`) with local and cloud engine routing.
- [ ] Implement file transclusion functions (`{{ file.read(...) }}` and `{{ files.match(...) }}`).
- [ ] Build live template playground modal with dry-run preview and token cost estimator.
- [ ] Ship pre-built engineering templates: firmware API docs, hardware test reports, changelogs, and BOM synthesizer.

### Phase 4: Universal Transfer Hub, Wireless MCU OTA & Slicer Ingest
- [ ] Build centralized multi-protocol transfer queue drawer with chunked progress tracking.
- [ ] Build wireless microcontroller OTA flashing engine for ESP32 (ArduinoOTA / ElegantOTA) and RP2040 Pico W.
- [ ] Implement accelerated chunked HTTP downloader with SHA256 verification and resume support for toolchains and datasheets.
- [ ] Implement remote SBC batch SFTP file synchronization and remote config live-editing.
- [ ] Build 1-click external slicer launch (`Ctrl+Shift+S`) and Slicer G-code/3MF output watcher with metadata extraction.
- [ ] Implement Moonraker, OctoPrint, and Bambu Lab telemetry listener, automated print-finish webcam snapshot capture to `build_log.md`, and Spoolman inventory auto-deduction.
- [ ] Add optional pre-sliced G-code calibration model re-run dispatch (fallback mode).

### Phase 5: Embedded Code Studio, Arduino CLI & Disassembly
- [ ] Embed `arduino-cli` JSON-RPC background service in Rust backend.
- [ ] Build visual toolbar board and serial port selectors with auto-detection.
- [ ] Implement graphical Board Core Manager and Library Manager with registry search.
- [ ] Build smart serial handoff: automatically disconnect serial monitor before upload and reconnect post-flash.
- [ ] Integrate Clangd C/C++ Language Server (LSP) over WebSockets for code navigation and diagnostics.
- [ ] Build compiled binary inspector parsing `.elf` memory sections and generating symbol size trees.

### Phase 6: Multi-VCS Hub (Git, jj, Fossil, Sapling, SVN, Perforce) & Remote Lab
- [ ] Implement interactive visual commit graph with branching tree visualization.
- [ ] Build fast branch switcher (`Ctrl+B`) with fuzzy search.
- [ ] Implement multi-VCS path-based routing engine (`.maker/vcs_routing.json`) routing files to distinct backends.
- [ ] Build native Jujutsu (`jj-lib`) integration: working-copy auto-commits, `jj op log` undo/redo, and revsets.
- [ ] Build Fossil SCM single-file SQLite repository integration.
- [ ] Implement Subversion (`svn lock`) and Perforce (`p4 edit`) exclusive binary file locking with visual UI lock chips.
- [ ] Build coordinated 1-click multi-VCS atomic commit command.
- [ ] Implement visual 3D CAD diffing (CSG difference booleans) and KiCad schematic/PCB visual layer diffing.
- [ ] Build embedded SSH terminal (`russh` + `xterm.js`) and SFTP remote file browser with Monaco live editing.
- [ ] Implement encrypted SSH Key Vault with OS Keychain integration and 1-click `ssh-copy-id`.

### Phase 7: Parametric 3D CAD Studio (Manifold Engine & Library Manager)
- [ ] Integrate OpenSCAD WebAssembly engine powered by Emmett Lalish's multi-core **Manifold** library.
- [ ] Implement Three.js WebGPU 60fps 3D viewport with offscreen worker compilation.
- [ ] Build interactive Parameter Customizer auto-generating UI sliders from OpenSCAD comments.
- [ ] Add interactive 3D measurement calipers and cross-section clipping planes.
- [ ] Implement multi-format 3D viewer supporting STL, 3MF, STEP, and OBJ models.
- [ ] Build layer-by-layer G-code toolpath visualizer with print time estimates.
- [ ] Implement OpenSCAD Community Library Manager with 1-click install (BOSL2, NopSCADlib, Round-Anything, Catch'n'Hole, Gridfinity, YAPP).
- [ ] Pre-bundle offline core libraries for instant zero-install parametric modeling.

### Phase 8: Dual-Tier AI, Hardware MCP & Hardened Response Vault
- [ ] Embed `llama.cpp` Rust runtime with model selector (Qwen-2.5-Coder, DeepSeek-Coder) for sub-50ms ghost-text completions.
- [ ] Implement real-time response latency telemetry (TTFT, tokens/sec) on status bar sparkline.
- [ ] Build Model Context Protocol (MCP) Hardware Server exposing SCPI, serial, logic analyzer, and debugger tools with native driver safety interlocks.
- [ ] Implement Hardened Encrypted Response Vault (ChaCha20-Poly1305 + zstd) with memory zeroization (`zeroize` on drop) and `mlock`.
- [ ] Build air-gapped physical USB key / YubiKey token authentication and microVM enclave key daemon.
- [ ] Add emergency zeroize panic switch (`Ctrl+Shift+Alt+Z`).
- [ ] Implement subscription Cloud AI chat panel (Claude Code, OpenAI Codex, Antigravity) with `@file`, `@cad`, `@bom` context chips.
- [ ] Build dual human and AI work environments (isolated ephemeral Git worktrees) with visual merge diff inspector.

### Phase 9: Material Inventory, Gridfinity & InvenTree Integration
- [ ] Build digital stockroom database for components, fasteners (M2-M8 specs), filament spools, and ICs.
- [ ] Implement dynamic project BOM engine linking inventory via `@part-sku` with automated build cost calculations.
- [ ] Build stock reservation and deduction workflows on project status transitions (`Prototype` -> `Built`).
- [ ] Implement hierarchical Gridfinity 42mm storage model (`Cabinet -> Drawer -> Baseplate -> Slot`).
- [ ] Implement InvenTree REST API client for bi-directional stock synchronization.
- [ ] Build automated label layout generator for Brother P-Touch / slip-in 3D labels (`gflabel`) with 2D DataMatrix codes.
- [ ] Integrate camera barcode/QR scanner for desktop webcams and mobile devices.

### Phase 10: Hardware Lab Bench, Sigrok Decoders & SCPI Bridge
- [ ] Build native USB Serial Monitor with DTR/RTS toggles, line endings, and timestamping.
- [ ] Implement multi-channel real-time serial plotter (WebGL/Canvas) with auto-scaling and CSV logger.
- [ ] Integrate Sigrok / PulseView hardware bridge for USB logic analyzers.
- [ ] Embed `libsigrokdecode` with 130+ protocol decoders (I2C, SPI, UART, CAN, 1-Wire, SWD, JTAG, MIDI).
- [ ] Implement high-performance native Rust protocol decoders (`packetry` / `oxrok`).
- [ ] Build SCPI over WebSerial instrument bridge for benchtop DMMs, power supplies, and loads with automated sweep logging.
- [ ] Integrate Wokwi CLI embedded circuit simulation runner and Antmicro Renode SoC emulator.

### Phase 11: Universal PWA, Native Android APK & Optional Server Container
- [ ] Package native standalone Android APK via Tauri 2.0 Android (Rust NDK + JNI bridge) with USB-OTG Host support.
- [ ] Build Universal Progressive Web App (PWA) with Service Worker asset caching and OPFS offline storage.
- [ ] Implement browser WebSerial, WebUSB, and WebHID fallback drivers for PWA clients.
- [ ] Build lightweight sealed Docker server container (Rust `axum`, <25MB RAM) with WebSerial WebSocket proxying.
- [ ] Implement optimistic local-first sync daemon for non-blocking delta exchange between Desktop, Android, and Server.

### Phase 12: Computational Notebooks, Interpreters & Visual Flow Automation
- [ ] Build executable code block runner inside Markdown notes (````python {run}````, ````js {run}````, ````lua {run}````, ````bash {run}````).
- [ ] Implement persistent execution kernels maintaining stateful memory across cells.
- [ ] Build reactive UI widget bindings (`@slider`, `@knob`, `@toggle`, `@dropdown`) with bi-directional variable injection.
- [ ] Implement 1-click dynamic dashboard grid mode (`Super+D`) with draggable, resizable card tiles.
- [ ] Build embedded HTTP/API request runner with response JSON payload piping.
- [ ] Implement dual execution engine: Reactive DAG dependency cascade + Linear step-by-step execution.
- [ ] Build infinite visual automation flow canvas (Node-RED/n8n style) with animated Bezier wires and data pulses.
- [ ] Implement program-wide Universal Event Bus hooking into all file, serial, print, VCS, and timer triggers.
- [ ] Expose complete Notebook Automation API to visual flows and embedded scripts.
- [ ] Embed multi-language interpreters: Python (Pyodide/venv), JavaScript (QuickJS), Lua (LuaJIT/mlua), and Shell.
- [ ] Build visual flow debugger with wire payload peeking and execution latency metrics.

---

## 6. Technology Stack Recommendations & Trade-Off Analysis

| Subsystem | Recommended Technology | Evaluated Alternatives | Technical Rationale & Trade-Off Analysis |
| :--- | :--- | :--- | :--- |
| **Desktop Shell** | **Tauri 2.0 (Rust + Web)** | Electron, Flutter, Qt/C++ | Tauri delivers ~15MB binaries and ~60MB RAM (vs 200MB+ for Electron). Rust backend provides native thread safety, raw USB CDC speed, and sub-millisecond OS file I/O. |
| **Mobile Deployment**| **Tauri 2.0 Android (NDK/JNI)**| React Native, Kotlin Multiplatform | Direct Rust JNI bridge enables native Android USB Host OTG serial communication without duplicating core business logic. |
| **Web / Browser** | **Universal PWA (OPFS + WebSerial)**| Cloud SaaS, WebSockets-only | 100% client-side execution via WebAssembly and Origin Private File System; eliminates server hosting costs and vendor gatekeeping. |
| **Optional Server** | **Rust (`axum` + `tokio`) Docker** | Node.js, Python FastAPI | Extremely low memory footprint (~20MB RAM vs 150MB+ for Node/Python), safe multi-threaded concurrency, single static multi-arch binary. |
| **Window Manager** | **Custom Ribbon Engine (Virtual DOM + Canvas)** | GoldenLayout, FlexLayout, native OS WM | Tiling ribbon offers spatial continuity without cramped tab bars. Virtualized DOM nodes prevent memory leaks during infinite horizontal strips. |
| **Code Editor** | **Monaco Editor** | CodeMirror 6, Ace Editor | Monaco provides the battle-tested VS Code editing experience, rich LSP client protocol, and native side-by-side diffing engines. |
| **Markdown Engine** | **Milkdown / TipTap (ProseMirror core)**| Marked.js, Showdown | ProseMirror AST architecture enables synchronized dual-pane scrolling, embedded reactive widgets, and live bi-directional Markdown edits. |
| **3D CAD CSG Core** | **OpenSCAD WASM + Emmett Lalish Manifold** | Legacy CGAL, OpenCASCADE, CadQuery | Manifold replaces single-threaded CGAL Nef polyhedra, unlocking 10x-100x multi-threaded speedups and robust, non-crashing boolean operations. |
| **Multi-VCS Engine**| **`git2-rs`, `jj-lib`, `rusqlite` (Fossil)**| CLI shelling, libgit2-only | Direct C/Rust library bindings eliminate process spawn latency; enables atomic multi-engine routing across Git, jj, Fossil, SVN, and Perforce. |
| **Hardware Sniffer**| **`libsigrokdecode` + Native Rust decoders** | Saleae proprietary, Python-only | Combines the 130+ open community protocol decoders of Sigrok with the sub-millisecond throughput of Rust state-machine decoders (`packetry`/`oxrok`). |
| **Local AI Engine** | **`llama.cpp` Rust bindings / WebGPU** | Ollama local daemon, ONNX Runtime | Embedded in-process execution eliminates external daemon dependencies; sub-50ms TTFT achieved via aggressive KV-cache pre-warming. |
| **Response Crypto** | **ChaCha20-Poly1305 + zstd + Argon2id** | AES-256-CBC, SQLite cipher | Modern authenticated AEAD encryption with high-ratio Zstandard compression, memory-pinned zeroization (`mlock`), and air-gapped physical token support. |
| **Notebook Runtime**| **Pyodide WASM + Native Python venv** | Jupyter Server daemon only | Immediate zero-install Python execution in-browser, with transparent fallback to native local `.venv` for heavy NumPy/SciPy computing. |
| **Automation Flow** | **Custom Canvas DAG Engine (Svelte/React Flow)**| Node-RED Node.js daemon | Zero-dependency browser-native node graph connected directly to Tauri's internal Tokio event bus, executing with sub-millisecond trigger latencies. |

---

## 7. Verification, Quality Assurance & Security Audit Checklist

### 7.1 Performance & Latency Benchmarks
- [ ] **Typing Latency:** Verify input-to-display latency is <8ms at 120Hz/60Hz under continuous typing stress tests in Monaco.
- [ ] **Ribbon Scrolling:** Verify 0 dropped frames during rapid trackpad flicking across a 20-column workspace.
- [ ] **Local AI Autocomplete:** Verify Time-to-First-Token (TTFT) is <50ms using Qwen-2.5-Coder 1.5B (Q4_K_M) on target hardware.
- [ ] **CAD Manifold CSG:** Verify parametric re-evaluation of a complex enclosure model completes in <100ms.
- [ ] **Serial Ingestion:** Stream 2,000,000 baud random telemetry for 1 hour without memory growth or UI hitching.

### 7.2 Multi-VCS & File Integrity Tests
- [ ] **Concurrent Multi-VCS:** Test simultaneous Git, Jujutsu, and SVN routing within a single workspace; ensure zero metadata cross-contamination.
- [ ] **Exclusive Binary Lock:** Verify SVN/Perforce locks prevent simultaneous editing across two distinct client instances.
- [ ] **Power-Loss Resilience:** Simulate abrupt power loss during save; verify atomic temporary file swapping prevents corrupted project files.
- [ ] **Micro-Versioning:** Verify time-machine slider restores point-in-time file states accurately across 50 consecutive edits.

### 7.3 Cryptographic Security & Vault Audit
- [ ] **Memory Zeroization:** Verify via GDB core dump analysis that plaintexts and decryption keys are zeroed out in memory upon vault locking.
- [ ] **Swap Prevention:** Confirm `mlock` prevents secret key pages from writing to OS swap or hibernation files.
- [ ] **Physical Token Interlock:** Verify vault remains locked when physical USB key / YubiKey is removed.
- [ ] **Hardware Safety Clamps:** Attempt sending out-of-spec voltage/current SCPI commands via AI tool call; verify native driver interlock blocks execution.
