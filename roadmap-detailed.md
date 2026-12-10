# Maker's Notebook — Master Engineering Specification & Detailed Roadmap

> **Document Version:** 2.2.0-spec  
> **Target Release Architecture:** Desktop (Tauri 2.0 Rust + WebGPU), Native Android (Rust JNI / NDK APK), Universal PWA (OPFS Offline), and Optional Server Container (Rust Axum / Docker)  
> **Core Focus:** Low, measured latency budgets (§2.3), zero-friction local-first engineering, multi-VCS concurrent project routing, parametric 3D CAD studio, embedded lab instrumentation, and deep event-driven automation.
>
> **Status:** Specification only — nothing is implemented yet. This file is the **single source of truth**; [`roadmap.md`](roadmap.md) is a summary and must be kept in sync with it.
>
> **Revision 2.2 (2026-11-05, audit):** Fixed layer, editor and phase contradictions; moved encrypted cache and note encryption to Phases 7/8; set the v0.1 MVP cut (§5.0); reframed benchmark tables as unmeasured targets; removed consumer-subscription pooling; replaced hard-coded model names with registry tiers; unified the vault panic key; removed unverified crate claims. See `AUDIT.md`.
>
> **Revision 2.1 (2026-11-05):** Reconciled with `roadmap.md` (AI account pooling, privacy firewall, File Engine, Config Engine); added §2.5 *Verified Platform Constraints & Risk Register* (each claim marked researched or unverified); re-ordered phases to fix dependency bugs (Config Engine, Event Bus and File Engine now in Phase 1); added §5.0 release milestones and a post-1.0 Phase 13; replaced hard-coded model IDs with a model registry; corrected the slicer-boundary contradiction and event-name drift.

---

## Table of Contents

1. [Executive Summary & System Vision](#1-executive-summary--system-vision)
2. [Architectural Foundation & Performance SLA Matrix](#2-architectural-foundation--performance-sla-matrix)
   - 2.1 [High-Level System Topology Diagram](#21-high-level-system-topology-diagram)
   - 2.2 [Thread, Memory & Concurrency Model](#22-thread-memory--concurrency-model)
   - 2.3 [Latency Budgets & Performance SLAs](#23-latency-budgets--performance-slas)
   - 2.4 [Universal Cross-Platform Deployment Target](#24-universal-cross-platform-deployment-target)
   - 2.5 [Verified Platform Constraints & Risk Register](#25-verified-platform-constraints--risk-register)
   - 2.6 [The 4-Layer Deterministic Execution Hierarchy (Hard Logic First, AI as Tool Operator)](#26-the-4-layer-deterministic-execution-hierarchy-hard-logic-first-ai-as-tool-operator)
3. [Exhaustive Feature Specification Catalog](#3-exhaustive-feature-specification-catalog)
   - 3.1 [Zero-Latency Core & High-Performance Subsystems](#31-zero-latency-core--high-performance-subsystems)
   - 3.2 [Universal Deployment, Offline PWA & Optional Server Container](#32-universal-deployment-offline-pwa--optional-server-container)
   - 3.3 [Scrollable Ribbon Window Manager & Virtual Project Desktops](#33-scrollable-ribbon-window-manager--virtual-project-desktops)
   - 3.4 [Project Hub, Omnisearch & Encrypted VHD Workspaces](#34-project-hub-omnisearch--encrypted-vhd-workspaces)
   - 3.5 [Intelligent AI-Augmented Templating & Report Engine](#35-intelligent-ai-augmented-templating--report-engine)
   - 3.6 [Markdown Engineering Notes & Split-View System](#36-markdown-engineering-notes--split-view-system)
   - 3.7 [Markdown-Native Visual Mindmaps & Kanban Boards](#37-markdown-native-visual-mindmaps--kanban-boards)
   - 3.8 [Universal Download & Upload Transfer Manager](#38-universal-download--upload-transfer-manager)
     - 3.8.6 [Universal Multi-Protocol Internet Transfer Engine](#386-universal-multi-protocol-internet-transfer-engine-http3-ftps-sftp-webdav-rsync-s3-tftp-mqtt-bittorrent-ipfs)
     - 3.8.7 [Zero-Config Local P2P Discovery & Lan-Drop Sharing Engine](#387-zero-config-local-p2p-discovery--lan-drop-sharing-engine-mdns-ble-tlschacha20-qrpin)
   - 3.9 [First-Class Embedded Toolchain & Arduino Studio](#39-first-class-embedded-toolchain--arduino-studio)
   - 3.10 [Universal Multi-VCS Hub & Multi-Engine Project Routing](#310-universal-multi-vcs-hub--multi-engine-project-routing)
   - 3.11 [Remote Lab: SSH, SFTP Browser & Encrypted Key Vault](#311-remote-lab-ssh-sftp-browser--encrypted-key-vault)
   - 3.12 [Parametric 3D CAD Studio, Manifold CSG & OpenSCAD Ecosystem](#312-parametric-3d-cad-studio-manifold-csg--openscad-ecosystem)
   - 3.13 [Dual-Tier AI Engine, Model Context Protocol (MCP) & Hardened Response Vault](#313-dual-tier-ai-engine-model-context-protocol-mcp--hardened-response-vault)
   - 3.14 [Hardware Lab Bench, USB Serial, Sigrok Decoders & SCPI Instrumentation](#314-hardware-lab-bench-usb-serial-sigrok-decoders--scpi-instrumentation)
     - 3.14.8 [Universal Radio Programmer, Codeplug Studio & Open Firmware Flasher](#3148-universal-radio-programmer-codeplug-studio--open-firmware-flasher-chirp-compatible-memory-channel-editor-vendor-translation-engine--bootloader-flasher)
     - 3.14.9 [Software Defined Radio (SDR) Lab, Real-Time Waterfall & Multi-Protocol Signal Demodulator/Decoder Suite](#3149-software-defined-radio-sdr-lab-real-time-waterfall--multi-protocol-signal-demodulatordecoder-suite-rtl-sdr-hackrf-airspy-dmr-p25-aprs-ads-b-weather-satellites-sstv-ft8-rtl_433)
     - 3.14.10 [Off-Grid LoRa Mesh Radio Workbench (Meshtastic & Reticulum Network Stack)](#31410-off-grid-lora-mesh-radio-workbench-meshtastic--reticulum-network-stack)
     - 3.14.11 [RF Test Bench & Vector Network Analyzer Bridge (NanoVNA & TinySA)](#31411-rf-test-bench--vector-network-analyzer-bridge-nanovna--tinysa)
     - 3.14.12 [Ham Radio Transceiver Rig Control (Hamlib CAT), Satellite Orbit Pass Tracker & Space Weather Logbook](#31412-ham-radio-transceiver-rig-control-hamlib-cat-satellite-orbit-pass-tracker--space-weather-logbook)
     - 3.14.13 [Audio & Baseband RF Signal Inspector, Offline Decoder & I/Q Recording Forensics](#31413-audio--baseband-rf-signal-inspector-offline-decoder--iq-recording-forensics-wavflac-audio-demodulation-sstv-aprs-noaa-apt-sigmf-and-iq-playback-engine)
   - 3.15 [Material & Stockroom Inventory Engine (Gridfinity, InvenTree & Automation Webhooks)](#315-material--stockroom-inventory-engine-gridfinity-inventree--automation-webhooks)
   - 3.16 [Maker Tools, Interactive EDA Viewers & Lab Helpers](#316-maker-tools-interactive-eda-viewers--lab-helpers)
   - 3.17 [Interactive Computational Notebooks & Lab Dashboards (Jupyter/Observable)](#317-interactive-computational-notebooks--lab-dashboards-jupyterobservable)
   - 3.18 [Visual Flow Logic Editor & Universal Event Automation (Node-RED/n8n)](#318-visual-flow-logic-editor--universal-event-automation-node-redn8n)
   - 3.19 [Universal File Engine, Archive Inspector & Document Cleanup Workbench](#319-universal-file-engine-archive-inspector--document-cleanup-workbench)
   - 3.20 [Project Configuration Engine & Settings Studio (.maker/config.json)](#320-project-configuration-engine--settings-studio-makerconfigjson)
   - 3.21 [Extensible Plugin Architecture, AI Plugin Forge & Security Sandbox](#321-extensible-plugin-architecture-ai-augmented-plugin-development-studio--hardened-security-sandbox)
4. [Data Models, File Structures & Wire Protocols](#4-data-models-file-structures--wire-protocols)
   - 4.1 [Project Directory Layout (`.maker/`)](#41-project-directory-layout-maker)
   - 4.2 [JSON Schemas & Data Contracts](#42-json-schemas--data-contracts)
   - 4.3 [Hardware Wire Protocols & Telemetry Formats](#43-hardware-wire-protocols--telemetry-formats)
5. [Phased Implementation Roadmap & Milestones](#5-phased-implementation-roadmap--milestones)
   - 5.0 Release Milestones (v0.1 → v1.0 → post-1.0) & Phase Dependency Map
   - Phase 1: Core Shell, Zero-Latency Window Manager, Config, Event Bus & File Engine Core
   - Phase 2: Visual Workspaces (Markdown Mindmaps & Kanban) & Advanced File Tools
   - Phase 3: Templating & Report Generator (AI Hooks Stubbed)
   - Phase 4: Universal Transfer Hub, Wireless MCU OTA & Slicer Ingest
   - Phase 5: Embedded Code Studio, Arduino CLI & Disassembly
   - Phase 6: Multi-VCS Hub (Git, jj, Fossil) & Remote Lab
   - Phase 7: Parametric 3D CAD Studio (Manifold Engine & Library Manager)
   - Phase 8: Dual-Tier AI, Hardware MCP & Hardened Response Vault
   - Phase 9: Material Inventory, Gridfinity & Camera Scanning
   - Phase 10: Hardware Lab Bench, Instruments & Maker Tools
   - Phase 11: Universal PWA, Native Android APK & Optional Server Container
   - Phase 12: Computational Notebooks, Interpreters & Visual Flow Automation
   - Phase 13: Advanced Isolation & Long-Tail Integrations (post-1.0)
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
* **Axiom I: Zero-Latency Execution.** Every interaction—from keystrokes (<8ms) to local AI ghost-text completions (<50ms) to 60fps WebGL2/WebGPU CAD viewports—is engineered against explicit, benchmarked latency budgets (§2.3, §7.1). No garbage-collection hitches, no main-thread UI blocking, no background network stalls.
* **Axiom II: Standalone-First, Optional Sync.** Desktop (Linux, macOS, Windows) and mobile (Android APK) versions operate 100% offline with zero external dependencies. An optional lightweight Docker server container enables multi-device sync over LAN/Tailscale without ever mandating cloud accounts or third-party servers.
* **Axiom III: Raw Open Standards with Multi-VCS Routing.** Notes are plain Markdown (`.md`), 3D models are OpenSCAD (`.scad`) and STEP, firmware is standard C++/Rust/Arduino. Projects can route multiple version control systems simultaneously—Jujutsu (`jj`) or Git for code, Subversion or Perforce with exclusive binary locking for massive CAD assemblies, and Fossil for embedded sqlite lab logs.
* **Axiom IV: Selective Pragmatic Encryption & Encrypted VHD Workspaces.** Everyday notes and code remain transparent filesystem files for speed and git compatibility. Confidential, NDA, or commercial prototype builds run inside isolated Encrypted Virtual Hard Disks (VHD / LUKS containers) with physical key tokens (YubiKey/FIDO2) or memory-isolated microVM enclaves.
* **Axiom V: Spatial Ribbon Window Management.** Inspired by modern scrollable compositors (Niri / MangoWC), panes arrange on an infinite horizontal ribbon strip with multi-touch kinetic scrolling, column vertical splits, and multi-project virtual desktops.
* **Axiom VI: Complete Event-Driven Lab Automation.** A unified event bus connects file changes, git operations, serial data streams, 3D printer events, and timer triggers to an embedded visual node-graph (Node-RED/n8n style) and computational notebooks (Jupyter/Observable/Marimo style).
* **Axiom VII: Deterministic Hard-Logic Primacy (Hard Logic First, AI as Tool-Wielding Operator).** Non-negotiable architectural separation: 100% of core operations—compilers, serial frame parsing, SCPI instrument communication, hardware safety interlocks, stockroom inventory transactions, BOM arithmetic, static AST/WASM security sandboxing, and visual flow logic—run on deterministic, hardcoded logic engines that execute consistently and reproducibly without AI. AI agents are layered strictly as tool-wielding operators that inspect state and request actions through typed, schema-validated tool surfaces (MCP / Tool APIs). The deterministic layer enforces all bounds checks, clamps, and safety interlocks, guaranteeing that hardware and codebases remain rock-solid regardless of model hallucinations or offline states.
* **Axiom VIII: Frugal Cybernetic Co-Creation & Cascading Hard-Logic Routing (Smallest Viable Intelligence).** Real-time co-creation with cybernetic agents is completely user-controlled: toggle on for interactive agent assistance, or turn it off with one keystroke (`Super+Shift+A`) to enter a 100% manual, zero-drain mode where all agent loops and KV caches sleep with 0% CPU/RAM impact. Token consumption is ruthlessly optimized via a sub-5ms custom head classifier that routes tasks to the smallest viable intelligence: Level 0 (zero-token hard logic) whenever possible, Level 1 (tiny 0.5B–1.5B local SLM) for boilerplate and formatting, Level 2 (7B–14B / fast cloud) for multi-file contexts, and Level 3 (frontier reasoning) only for deep engineering synthesis. Lower tiers escalate automatically if verification checks fail.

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
│  │   [Col 1: Markdown] │ [Col 2: CodeMirror 6 C++] │ [Col 3: 3D CAD Manifold] │ [Col 4: Logic Analyzer]    │  │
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
│ **Main UI Thread**         │ Web / Chromium / WebView    │ DOM layout, ribbon transforms, CodeMirror 6  │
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
| **Keystroke: input event to DOM commit** (excludes display refresh) | **<8 ms (Target: <4 ms)** | Direct input pipeline, zero synchronous IPC on keystroke, zero synchronous regex, batched DOM mutations. |
| **Ribbon Pan & Smooth Scroll** | **120 fps / 60 fps (0 frame drops)** | CSS `will-change: transform`, GPU hardware-composited canvas, offscreen column virtualization. |
| **Local AI Ghost-Text Completion**| **<50 ms (Time-to-First-Token)**| Aggressive KV-cache pre-warming on cursor idle, speculative decoding, quantized weights (Q4_K_M). |
| **OpenSCAD Fast CSG Evaluation** | **<100 ms for medium assemblies** | Emmett Lalish **Manifold** multi-core engine compiling via WebAssembly multi-threading; eliminates CGAL bottlenecks. |
| **Serial Telemetry Ingestion** | **>2,000,000 baud with 0 loss** | Ring buffer in dedicated Rust OS thread; chunked batch dispatch (16ms throttle) to WebGL/Canvas plotter. |
| **Project Switch (`Super+1..9`)** | **<15 ms** | In-memory virtual desktop state caching; zero cold reload of CodeMirror 6 or Three.js contexts. |
| **Global Omnisearch Query** | **<25 ms across 10,000 files** | SQLite FTS5 index with prefix matching, memory-mapped inverted index, async stream rendering. |
| **Atomic File Save & Micro-Snapshot** | **<12 ms** | Write to temporary file on same filesystem (`.tmp_xyz`), followed by atomic `rename()` syscall. |

> **How to read these budgets:** they are engineering *targets* verified by the benchmark harness in §7.1 on defined reference hardware, not guarantees. Mobile (Android WebView) budgets are relaxed 2×. A budget that fails its benchmark blocks the release of the phase that owns it.

### 2.4 Universal Cross-Platform Deployment Target

1. **Native Desktop Application (Linux, macOS, Windows):**
   - Packaged via Tauri 2.0.
   - Native binary size ~15 MB; cold memory usage <60 MB (targets; measured per release, see §7.1).
   - Linux renders through the system **WebKitGTK**, which has known NVIDIA/DMABUF issues (workaround: `WEBKIT_DISABLE_DMABUF_RENDERER=1`); the app ships a first-run graphics self-test and an automatic fallback (§2.5).
   - Direct POSIX/Win32 filesystem access, raw USB CDC access, and native PTY child process management.
2. **Native Android Application (Standalone APK):**
   - Packaged via Tauri 2.0 Android (Rust NDK + JNI bridge).
   - Direct USB-OTG access via Android USB Host API (`android.hardware.usb`), supporting FTDI, CH340, CP2102, and CDC-ACM serial adapters on tablets and smartphones.
   - Native camera QR/barcode scanner integration via Google ML Kit / CameraX.
   - 100% offline standalone operation with local SQLite storage.
   - Renders in the **system Android WebView**; WebGPU availability depends on the device's WebView version, so the WebGL2 baseline renderer is mandatory (§2.5).
3. **Universal Installable Progressive Web App (PWA):**
   - Zero-install deployment runnable on ChromeOS, iPadOS, iOS, Windows, macOS, and Linux for notes, CAD, notebooks, and inventory. **Direct hardware access is Chromium-only** (see below and §2.5).
   - Powered by Web App Manifest, Service Worker offline caching, and Origin Private File System (OPFS) with SQLite WebAssembly.
   - Hardware connections via **WebSerial**, **WebUSB**, and **WebHID**, available only in Chromium-based browsers (Chrome, Edge, Opera; desktop and Android). Safari/iOS/iPadOS do not implement them (WebKit's position is "oppose"), and stable Firefox does not either (Web Serial is only in Firefox Nightly behind a flag). Those clients reach hardware through the **server serial proxy** (§3.2.3) or the native apps.
4. **Optional Self-Hosted Server Container (Docker / Podman):**
   - Single multi-arch container (`linux/amd64`, `linux/arm64` for Raspberry Pi 4/5).
   - Minimalist Rust Axum daemon with <25 MB RAM footprint.
   - Serves the PWA client over LAN, Tailscale, or WireGuard, with optional multi-user password/passkey (WebAuthn) authentication.

---

### 2.5 Verified Platform Constraints & Risk Register

Each row says what the plan now assumes, and how well that assumption is established. **Researched** = checked against a source on 2026-11-05. **Unverified** = from general knowledge; must be confirmed by a spike before the owning phase starts.

| # | Topic | Finding | Decision in this spec | Confidence |
| :-- | :--- | :--- | :--- | :--- |
| R1 | **WebGPU on Linux desktop** | Tauri renders via WebKitGTK on Linux. WebKitGTK 2.51–2.53 release notes list GPU-process WebGL but no WebGPU. Tauri maintainers have said WebGPU is not something Tauri directly supports. | **WebGL2 is the baseline renderer on every platform.** WebGPU is a feature-detected enhancement, never a requirement. | Researched (absence of evidence in release notes; confirm with a spike) |
| R2 | **WebKitGTK + NVIDIA** | Tauri documents DMABUF renderer crashes on some NVIDIA setups; workaround `WEBKIT_DISABLE_DMABUF_RENDERER=1` costs rendering speed. | Ship a first-run graphics self-test with automatic fallback; track in the Phase 1 perf harness. | Researched |
| R3 | **WebGPU on Android** | WebGPU shipped in Chrome 121 for Android 12+ (Qualcomm/ARM GPUs). Android System WebView follows Chromium but device WebView versions vary; a Compatibility Mode targeting WebView was planned around Chrome 146. | WebGL2 baseline on Android; WebGPU only when detected. | Researched (WebView default status partly unconfirmed) |
| R4 | **`SharedArrayBuffer` / WASM threads** | Requires cross-origin isolation (`Cross-Origin-Opener-Policy: same-origin` + `Cross-Origin-Embedder-Policy: require-corp`). Tauri v2 supports these via `app.security.headers` in `tauri.conf.json` (applies to responses served by the app protocol; the Vite dev server needs `server.headers` too). Every cross-origin subresource must then send CORP/CORS. | Phase 1 configures COOP/COEP for the Tauri app, the Vite dev server, the PWA service worker, and the Docker server. Remote assets are vendored/proxied, not hot-linked. | Researched (dev-vs-prod header behaviour reported by a third party; verify) |
| R5 | **OpenSCAD Manifold in WASM** | Manifold is now OpenSCAD's default backend (Aug 2025) and the official playground uses it. No source found stating whether the WASM build runs Manifold multi-threaded. | The "<100 ms medium assembly" budget is measured twice: single-thread WASM and threaded WASM. If threaded isn't available, the budget is relaxed, not the architecture. | Researched; threading **unverified** |
| R6 | **Browser hardware APIs** | WebUSB is unsupported in Safari on iOS (all versions through 26.x on caniuse). WebKit opposes Web Serial/WebUSB/WebHID. Firefox has Web Serial only in Nightly behind a flag. | Browser hardware access is **Chromium-only**. iOS/iPadOS and Firefox use the server serial proxy or the native app. | Researched (Safari Web Serial row not individually confirmed; WebKit position reported) |
| R7 | **`jj-lib` stability** | Crate is `0.x` and self-described as an "experimental version control system" library; docs coverage has historically been low; no API-stability promise found. | Pin an exact version, wrap in an internal adapter trait, keep `jj` CLI as fallback. | Researched |
| R8 | **Fossil repo access** | No documented stable programmatic schema; the repo file format is documented but the internal schema is versioned and can change; `libfossil` is alpha and unofficial. | Use the **`fossil` CLI** (not raw `rusqlite`) for all Fossil operations. Read-only SQL inspection allowed only as a diagnostic. | Researched (inference from sources; confirm in Fossil docs) |
| R9 | **`libsigrokdecode` licence** | Upstream states **GPLv3+**, and argues its protocol decoders are part of the library (older Debian packaging lists some decoders as GPL-2.0+/BSD). | Decision needed before Phase 10: either (a) the app is distributed under a GPLv3-compatible licence, or (b) run sigrok in a **separate process** and rely on native Rust decoders for the in-process path. Process separation is not a guaranteed safe harbour — **legal review required**. | Researched; legal conclusion **unverified** |
| R10 | **Multi-account AI subscription pooling** | Account sharing/reselling and ban-circumvention are prohibited; bans of users with several Max accounts have been reported while an Anthropic employee was quoted saying multiple legitimately purchased accounts are not against ToS — sources conflict and are mostly secondary. | **API keys and local endpoints only.** Consumer subscriptions (Pro/Max/Plus) are not pooled, rotated or reused as credentials. Subscription terms restrict sharing and reselling access and OAuth tokens are tied to their own client; sources conflict, so the conservative rule applies until counsel or the provider confirms otherwise (§7.4). | Researched (secondary sources; read current provider terms before building) |
| R11 | **Model IDs go stale** | Hard-coded IDs (`claude-3-7-sonnet`, `gpt-4o`, …) were already outdated. | All model references resolve through a **model registry** (`provider/model-id` plus capability tags) that can be updated without a release. | Design decision |
| R12 | **RAR write support** | RAR compression is proprietary. | `.rar` is **read-only**; repack to `.zip`/`.tar.zst`/`.7z`. | Unverified (general knowledge) |
| R13 | **Encrypted VHD/LUKS mounts** | Mounting needs elevated privileges (root/polkit on Linux, admin on Windows; BitLocker VHDX needs Pro/Enterprise editions). | Moved to Phase 13 with a privileged-helper design; not a Phase 1 item. | Unverified (general knowledge) |
| R14 | **Editor core** | CodeMirror 6 is not designed for touch/mobile browsers. CodeMirror 6 supports touch and embeds in WebKitGTK, Android WebView and browsers. | **Decided: CodeMirror 6** for notes, code and flow/plugin editors. CodeMirror 6 is not used; revisit only through a new ADR. | Design decision (touch support, one engine) |
| R15 | **`arduino-cli` integration** | `arduino-cli` exposes a **gRPC** daemon mode. | Spec says gRPC (not JSON-RPC). | Unverified (general knowledge) |
| R16 | **Sync model** | The spec names CRDT, P2P and Git remotes without choosing, and plain files may also be VCS-tracked. | Phase 11 begins with a written ADR: sync operates on files, defers to the VCS for tracked paths, and defines a conflict policy. | Design decision |
| R17 | **Virtual RAID across VHDs vs. Application-Level Tiering** | Layering software RAID (RAID 0/1/5) over virtual disk image files causes dual-filesystem write amplification, severe split-brain corruption vulnerability, and demands root/admin privileges. | **Reject Virtual RAID over VHD files.** Adopt **Application-Level Storage Tiering** (§3.4.6): Active SSD working trees (raw zero-overhead files) + Consolidated Historical Project Vault (`.vhdx`) on HDD. Redundancy is achieved via **Asynchronous Atomic Vault Mirroring** (zero RAID risk, zero elevation). | Architectural Decision |

---

### 2.6 The 4-Layer Deterministic Execution Hierarchy (Hard Logic First, AI as Tool Operator)

To ensure non-negotiable operational stability, reproducible engineering builds, and physical benchtop safety, Maker's Notebook enforces an unbreachable 4-layer architectural hierarchy:

```
┌────────────────────────────────────────────────────────────────────────────────────────┐
│               LAYER 3: AI AGENT ORCHESTRATION & ASSISTANCE (NON-DETERMINISTIC)         │
│  • Local Models (llama.cpp) & Cloud Reasoning (Claude, GPT, Gemini, DeepSeek)          │
│  • Operates strictly as a tool-calling client; CANNOT touch Layer 0/1 directly         │
└───────────────────────────────────────────┬────────────────────────────────────────────┘
                                            │ Typed Tool Invocations (JSON-RPC / MCP)
                                            ▼
┌────────────────────────────────────────────────────────────────────────────────────────┐
│               LAYER 2: TYPED TOOL SURFACE & MCP SAFETY GATEWAY                         │
│  • JSON Schema parameter validation, range clamps, and capability checks (`cap:*`)     │
│  • Hardware Safety Profiles (voltage/current ceilings, thermal shutoffs)               │
│  • Interactive Permission & Human Confirmation Gates (state-mutating operations)       │
│  • Rejects hallucinated, invalid, or out-of-bounds parameters with structured errors    │
└───────────────────────────────────────────┬────────────────────────────────────────────┘
                                            │ Validated, Hard-Clamped Commands
                                            ▼
┌────────────────────────────────────────────────────────────────────────────────────────┐
│               LAYER 1: DETERMINISTIC HARD-LOGIC SUBSYSTEM ENGINES                      │
│  • 100% Deterministic, Reproducible, Zero-AI Core Routines (Native Rust / WASM):       │
│    - Stockroom Inventory (inventory.db, ACID SQLite, FIFO deduction, BOM arithmetic)   │
│    - Outbound/Inbound Webhooks (HMAC-SHA256, exponential backoff, WebSocket streams)   │
│    - USB Serial & Instrument Protocols (packet framing, baud negotiation, SCPI sweeps) │
│    - Compiler CLI & Flash Run (arduino-cli, PlatformIO, Cargo, CMake error parsers)    │
│    - OpenSCAD Manifold CSG (deterministic boolean geometric evaluation)                │
│    - Event Bus & Visual Flow DAG Engine (topological dispatch, state machines)         │
│    - Plugin Security Sandbox (Wasmtime WASI isolate, memory quotas, AST scanner)       │
│  • Runs at 100% capability and performance even when AI is disabled, offline, or nil   │
└───────────────────────────────────────────┬────────────────────────────────────────────┘
                                            │ Native System Calls & Direct Hardware I/O
                                            ▼
┌────────────────────────────────────────────────────────────────────────────────────────┐
│               LAYER 0: HOST OS & HARDWARE RUNTIME BINDINGS                             │
│  • Native OS Kernel (Linux, macOS, Windows, Android NDK), POSIX / Win32 APIs           │
│  • USB CDC / WebSerial hardware ports, physical storage, and network sockets           │
└────────────────────────────────────────────────────────────────────────────────────────┘
```

#### Principles of Deterministic Hard-Logic Primacy:
1. **Self-Sufficient Hard Logic Core (Layer 1):** Every single functional subsystem in Maker's Notebook (markdown note editing, compiling, flashing, parametric 3D CAD modeling, inventory stock keeping, webhooks, serial logging, and logic analysis) is fully implemented as a deterministic native engine in Layer 1. The software is 100% feature-complete and fully operational without AI.
2. **AI as a Tool-Wielding Operator (Layer 3):** AI agents (whether local Qwen or cloud Claude/GPT) never replace native business logic. Instead, they interact with the application *exclusively* by discovering and invoking Layer 2 typed tools (via Model Context Protocol or native schema-validated tool calls).
3. **Inviolable Invariants & Physical Safety Clamps (Layer 2):** When an AI agent decides to act (e.g., adjust a power supply, deduct inventory stock, or trigger a firmware build), the request must pass through Layer 2 safety profiles and Layer 1 hard logic. If an AI model hallucinates an invalid voltage, an out-of-bounds serial payload, or an invalid part SKU, Layer 2 instantly catches and rejects the call with actionable error feedback. Physical hardware, power supplies, 3D printers, and stockroom databases can never be corrupted by model hallucinations.
4. **Offline & Zero-AI Guarantee:** If a user chooses to run in air-gapped mode with AI disabled (`ai_enabled: false`), the entire application functions with identical speed, feature completeness, and reliability.

#### 2.6.1 The Cascading Model Escalation Ladder & Token Frugality Matrix

> Routing tiers are named **T0–T3** (older text says "Level 0–3"). They are separate from architecture layers L0–L3 above.
To maximize token usage efficiency and eliminate wasteful frontier reasoning calls, Maker's Notebook routes all user and agent intents down a 4-tier cascading ladder:

| Tier | Intelligence Engine | Latency SLA | Token Cost | Typical Workload & Task Scope |
| :--- | :--- | :--- | :--- | :--- |
| **Level 0: Hard Logic** | Native Rust / AST / Regex / SQLite | **<1 ms** | **$0.00 (0 tokens)** | Resistor color decoding, Ohm's law, code formatting (`rustfmt`/`prettier`), Gridfinity math, inventory queries, checksums. |
| **Level 1: Tiny Local SLM** | Embedded 0.5B–1.5B (Qwen2.5-Coder / DeepSeek) | **<25 ms** | **$0.00 (0 cloud tokens)** | Syntax error quick-fixes, variable renames, docstring/comment generation, boilerplate expansion, git commit messages. |
| **Level 2: Mid-Tier Balanced** | Local 7B–14B or Fast Cloud (Haiku / Gemini Flash) | **<150 ms** | **Ultra-Low (<$0.001)** | Multi-file context queries, component cross-referencing, template report filling, moderate refactoring. |
| **Level 3: Frontier Reasoning** | Cloud SOTA (the frontier reasoning tier) or Local 70B+ | **500ms–2s** | **High / Offline Compute** | Architectural system synthesis, complex DSP filters, state-machine race conditions, multi-layer PCB EMI mitigation. |

> [!NOTE]
> **Arbitrary Weight Agnosticism & Fluid Local ↔ Cloud Interchangeability:**
> Local models are **never restricted to small parameter sizes**. Users with dedicated workstation GPUs, Apple Silicon unified memory, or high-speed NVMe storage can load local weights of **any scale** (0.5B, 1.5B, 3B, 7B, 14B, 32B, 70B, 120B, or MoE like Mixtral and DeepSeek). Consequently, Level 1, Level 2, and Level 3 can be served by local weights, cloud endpoints, or a dynamic hybrid mix. The platform guarantees **seamless, mid-conversation switching between local models and cloud providers** for both conversational chat reasoning and inline code autocompletion, preserving complete conversational state and context continuity.

#### 2.6.2 Real-Time Task Difficulty Router ("Custom Head Model") & Hard-Logic Short-Circuit
Every incoming user request, agent sub-task, or code-assist trigger passes through an ultra-fast, two-stage evaluation pipeline:
1. **Stage 1: Hard-Logic Short-Circuit Gate:**
   - Evaluates whether the intent matches known deterministic handlers (regex patterns, AST linters, calculator formulas, database Lookups).
   - *Example:* If the user asks *"Calculate current for 12V with 24 ohm resistor"*, the engine matches the Ohm's law pattern and dispatches it directly to Layer 1 hard logic. **Zero tokens are consumed.**
2. **Stage 2: Custom Head Classifier (Sub-5ms Real-Time Routing):**
   - If hard logic cannot resolve the task directly, a lightweight neural classifier (tiny ONNX classification head or distilled 0.5B embedding model running in <5ms) scores task complexity based on:
     - *Syntactic Depth:* Number of AST nodes affected.
     - *Context Radius:* Local line/block vs multi-file workspace dependency.
     - *Domain Difficulty:* Repetitive boilerplate vs novel mathematical/algorithmic derivation.
   - Outputs an authoritative routing directive: `BUMP_DOWN (Level 1 Local)` or `BUMP_UP (Level 2/3 Cloud)`.

#### 2.6.3 Self-Healing Escalation on Validation Failure
When a lower-tier engine attempts a task, its output is immediately verified by Layer 1 deterministic validation tools:
- **Compiler / Linter Feedback Loop:** If a Level 1 model generates firmware code that fails `arduino-cli compile` or `clangd` diagnostics, the system automatically catches the error in Layer 1.
- **Dynamic Model Escalation:** Rather than repeatedly re-prompting the tiny model, the orchestrator automatically **bumps up** the task to Level 2 or Level 3, attaching the exact compiler stderr and failing lines.
- **Immediate De-escalation:** Once the root bug is resolved by the higher-tier model, subsequent formatting, docstring generation, and commit creation automatically **bump down** back to Level 0/1.

#### 2.6.4 Toggleable Cybernetic Co-Creation Mode (Zero-Drain Standby)
Makers maintain absolute control over when AI agents participate:
- **Master Co-Creation Toggle (`Super+Shift+A`):**
  - **Co-Creation ON:** Cybernetic agents monitor the active ribbon panes, providing ghost-text completions, background CAD parameter checks, and proactive inventory shortage alerts.
  - **Co-Creation OFF:** All AI worker threads, background agent loops, and KV caches are suspended immediately (`thread::park`). Zero CPU utilization, zero memory allocation churn, zero network calls, and 0% background battery drain.

---

## 3. Exhaustive Feature Specification Catalog

### 3.1 Zero-Latency Core & High-Performance Subsystems

#### 3.1.1 Input Pipeline & Non-Blocking Typing Loop
- **Zero-Synchronous Inter-Process Communication:** Keystrokes inside CodeMirror 6 Editor and note edit fields never issue synchronous Tauri IPC commands. All syntax analysis, markdown linting, and micro-versioning occur asynchronously via web workers or debounced Tokio channels.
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
  - **Privilege model (Phase 13):** mounting requires elevation (root/polkit on Linux, admin on Windows; BitLocker VHDX needs Pro/Enterprise). Elevation is isolated in a minimal privileged helper; the main app never runs as root. See §2.5 R13.
- **Selective note encryption key recovery:** `#encrypted` notes use a per-vault key wrapped by the passphrase; a printable recovery key is generated at setup. Losing both is unrecoverable by design, and the UI says so before first use.

#### 3.4.4 Unified Backup & Point-in-Time Snapshot Recovery
- 1-click snapshot archive generation exporting compressed `.tar.zst` packages containing workspace files, Git histories, and local inventory allocations.
- Automated pre-flight snapshots triggered before high-risk actions (firmware flash, Git hard reset, major CAD refactor).

#### 3.4.5 Encrypted Embedded SQL Cache & Instant Preview Engine (`cache.db` / SQLCipher)

> **Scheduling:** plain FTS5 index in Phase 1; AST cache and preview blobs in Phase 7; SQLCipher encryption and the mlock/zeroize layer in Phase 8. Until encryption ships, the index is plaintext and rebuildable, and `#encrypted` notes are never indexed.
- **High-Performance Embedded Cache Engine:**
  - Powered by an embedded SQLite engine with **SQLCipher** (AES-256-CBC page-level encryption with PBKDF2/Argon2id and HMAC-SHA512 per-page integrity verification) or **SQLite3 Multiple Ciphers** with ChaCha20-Poly1305.
  - Fast multi-read concurrent access via WAL (Write-Ahead Logging) mode and memory-mapped I/O (`PRAGMA mmap_size = 268435456`).
- **Accelerated Caching Subsystems:**
  - **Full-Text Search Index (FTS5 + Trigram):** Pre-tokenizes all markdown text, code lines, commit messages, and BOM entries with specialized electronics tokenizers (`ESP32-S3-WROOM-1` -> `esp32`, `s3`, `wroom`, `1`). Sub-5ms search response across 100,000 files.
  - **AST Symbol & Outline Cache:** Tree-Sitter symbol graphs (C/C++ structs, function signatures, pin defines `#define SDA 21`, OpenSCAD module declarations, Python classes) cached on file save, enabling instantaneous symbol search (`Ctrl+T` or `@symbol`) and jump-to-definition without re-parsing source trees.
  - **Instant Preview & Thumbnail Cache:**
    - Pre-computed 3D CAD mesh bounding boxes, simplified LOD0 bounding meshes, and WebGL offscreen thumbnail renders (`.step`, `.stl`, `.3mf`, `.scad`).
    - Pre-rendered markdown HTML snippets with compiled KaTeX math expressions.
    - Vector thumbnail previews of KiCad `.kicad_sch` and `.kicad_pcb` layers.
    - PDF datasheet text extraction & table-of-contents bookmarks.
  - **Project Dashboard Metadata Card Cache:** Recent build statuses, Git commit hashes, dirty file counts, inventory shortages, and printer status cached for sub-10ms Project Hub rendering on startup.
- **Encryption Architecture & Key Management:**
  - **Transparent At-Rest Page Encryption:** The entire `cache.db` and WAL journal files are encrypted using AES-256 or ChaCha20-Poly1305, preventing search indexes or preview tokens from leaking sensitive code, proprietary CAD designs, or API keys onto disk unencrypted.
  - **Key Derivation & Vault Binding:**
    - *Standard Mode:* Cache key derived from machine-specific OS keychain secret (`SecretService` on Linux, `DPAPI` on Windows, `Apple Keychain` on macOS) via Argon2id.
    - *Hardened Confidential Mode:* Bound to the project master passphrase or physical hardware token (YubiKey/FIDO2). When the project locks, the cache encryption key is wiped from memory via `zeroize`.
  - **Volatile Memory Protection:** Active page buffers and plaintext key material reside in pinned RAM (`mlock`) to prevent paging to swap or hibernation files.
  - **Emergency Zeroize Panic Switch:** Triggers `PRAGMA cipher_memory_security = ON;` and immediate key zeroization, rendering cache unreadable.
- **Cache Invalidation & Delta Synchronization:**
  - Background debounced file watcher (`notify` crate): tracks filesystem events (`create`, `modify`, `delete`).
  - Content verification: BLAKE3 cryptographic hash of file content compared against cached hash; skips re-indexing if hash matches, even if `mtime` changed.
  - LRU Cache Eviction: Configurable cache ceiling (default 500MB per project, 2GB global) with Least Recently Used (LRU) pruning of rendered thumbnail blobs and G-code preview paths.

#### 3.4.6 Project Vault VHD & Tiered Storage Architecture (Active SSD Working Set vs. Bulk HDD Vault)

> **Scope:** Post-1.0 (Phase 13). Not part of any milestone before v1.0.

##### 3.4.6.1 The Maker Storage Dilemma & Inactive Project Clutter
Maker hardware repositories accumulate tens of thousands of fragmented micro-files over their lifecycles:
1. Compiler build trees (`.pio/`, `build/`, `target/`), dependency trees (`node_modules/`, `.cargo/`), and Git loose objects (`.git/objects/`).
2. High-polygon intermediate CAD mesh exports (`.stl`, `.3mf`, `.step`), KiCad symbol/footprint caches, and toolpath G-code files.
3. Multi-channel logic analyzer session captures and serial telemetry CSV logs.
When a maker completes 20–50 projects over several years, this results in **500,000 to 2,000,000+ tiny loose files** on their storage drives. On mechanical hard disk drives (HDDs), random 4K reads/writes crawl at **0.5 MB/s to 1.5 MB/s and 75–150 IOPS** due to physical head actuator seek times. Performing a virus scan, moving a folder, or making a cloud backup across millions of loose files completely thrashes the OS disk queue and can freeze explorer operations for hours.

##### 3.4.6.2 Consolidated Project Vault Container (`.vhdx` / `.vhd` / sparse `.img`)
To solve this fragmentation without losing historical projects, Maker's Notebook introduces the **Consolidated Project Vault**:
- **Single-File Encapsulation:** Inactive, legacy, or completed projects are consolidated into a **single, dynamically expanding virtual disk file** (default: `makers_project_vault.vhdx` on Windows/Linux; sparse `.img` or `.dmg` on macOS).
- **Filesystem De-clutter:** Consolidating 50 old projects transforms 1,000,000 loose files into **1 single contiguous file** on the host file system. Host directory traversal, MFT/inode lookups, and host filesystem searches remain instantaneous.
- **Portability & High-Speed Bulk Backup:** Copying, moving to a backup drive, or transferring an entire 200GB legacy project archive to a secondary HDD or NAS achieves full sequential streaming write speeds (**150 MB/s – 250 MB/s** on spinning rust; **1 GB/s – 2 GB/s** over USB3/NVMe) instead of 1 MB/s random seek thrashing.
- **Format Architecture (VHDX vs. VHD vs. Raw IMG):**
  - **VHDX (Primary Target):** Standard Microsoft VHDX specification. Supports dynamic growth up to 64TB, internal log journaling that protects against file corruption during sudden power failure or unplugging, and 4KB logical sector alignment.
  - **VHD (Legacy Fallback):** Fixed or dynamic VHD format for backward compatibility with older tools and hypervisors.
  - **Sparse Raw IMG / Ext4:** Linux-native sparse disk image formatted with Ext4 or Btrfs for pure Linux workstations.

##### 3.4.6.3 Architecture Trade-Off Analysis: Virtual RAID vs. Application-Level Tiering
An inquiry into virtual disk engineering asks: *Can we run Virtual RAID across multiple VHD files, and use a small VHD on an SSD as a cache with a large VHD on an HDD for bulk storage? Or does that add more overhead than it's worth?*

**Authoritative Engineering Verdict:**
> [!CAUTION]
> **Virtual RAID across virtual disk image files (e.g. running software RAID 0/1/5 over `.vhd` files via `mdadm` or Storage Spaces) is REJECTED as a severe anti-pattern for desktop engineering software.**
> 
> **Why Virtual RAID over VHD Files Adds Unacceptable Overhead & Risk:**
> 1. **Extreme Dual-Layer Write Amplification:** Running a software RAID driver over virtual disk files hosted on an underlying host filesystem (NTFS, Ext4, APFS) forces every write to traverse two separate journal and allocation engines. This doubles CPU cache misses, multiplies write amplification by 2.5×–4×, and degrades random I/O.
> 2. **Severe Split-Brain & Catastrophic Corruption Vulnerability:** If two VHD files composing a virtual RAID array reside on different host drives, and one drive sleeps, unmounts, or suffers a latency spike, the virtual RAID engine flags the array as degraded or crashes mid-write. Recovering a corrupted RAID array inside broken loopback files is nearly impossible for non-experts and risks catastrophic data loss.
> 3. **Elevation & Privilege Barriers:** Creating, mounting, and managing loopback software RAID arrays requires root privileges (`polkit` / `sudo`) on Linux and Administrator rights on Windows. This directly violates Maker's Notebook Axiom II (zero-friction standalone-first operation without elevated security daemons).

##### 3.4.6.4 The Pragmatic Solution: Application-Level Storage Tiering & Asynchronous Vault Mirroring
Instead of dangerous kernel-level virtual RAID, Maker's Notebook implements **Application-Level Storage Tiering & Zero-Risk Vault Mirroring**:

```
┌────────────────────────────────────────────────────────────────────────────────────────┐
│               MAKER'S NOTEBOOK APPLICATION-LEVEL TIERED STORAGE ARCHITECTURE           │
├────────────────────────────────────────────────────────────────────────────────────────┤
│  HOT WORKING TIER (Fast NVMe / SSD)                                                    │
│  • Format: Plain, transparent host directory (`~/makers-projects/active-drone-fc/`)    │
│  • Performance: Native NVMe speed (3,500+ MB/s, <8ms keystroke loop, 0 overhead)       │
│  • Tooling: Standard native Git/jj, raw CLI access, instant file watchers              │
│  • Policy: Holds currently active, ongoing projects (typically 1 to 5 active builds)  │
├────────────────────────────────────────────────────────────────────────────────────────┤
│                       ▲ Demote on Project Completion / Inactivity (1-Click)            │
│                       ▼ Promote to SSD on Revive / Active Edit                         │
├────────────────────────────────────────────────────────────────────────────────────────┤
│  COLD VAULT TIER (Bulk HDD / External Drive / NAS)                                     │
│  • Format: Single consolidated dynamic container (`makers_project_vault.vhdx`)         │
│  • Performance: Sequential streaming I/O (180–250 MB/s), 0 host inode/MFT fragmentation│
│  • Storage: Packs 50+ archived projects, heavy CAD revisions, and gigabyte sensor logs │
│  • Zero-Elevation Inspection: Userland read-only virtual browsing (no root/admin needed)│
├────────────────────────────────────────────────────────────────────────────────────────┤
│                       │ Continuous / 1-Click Asynchronous Mirroring (Zero RAID Risk)   │
│                       ▼                                                                │
├────────────────────────────────────────────────────────────────────────────────────────┤
│  REDUNDANT VAULT MIRROR (Secondary Drive / Home Lab NAS / Cold Storage)                │
│  • Format: Exact atomic block-level replica (`makers_project_vault_mirror.vhdx`)       │
│  • Mechanism: Safe userland snapshot mirror (rsync/delta blocks) without RAID drivers  │
└────────────────────────────────────────────────────────────────────────────────────────┘
```

1. **Hot Active Tier (NVMe / SSD):**
   - Active, daily projects remain **100% normal, uncontainerized folders on the user's fast SSD**.
   - Preserves sub-8ms typing latency, raw Git performance, zero filesystem abstraction overhead, and complete transparency.
2. **Cold Project Vault Tier (Bulk HDD / Secondary Drive):**
   - When a maker finishes a build, they right-click the project card and select **"Archive to Project Vault"** (or configure auto-archive for projects inactive for >90 days).
   - The project is cleanly packed into the centralized `makers_project_vault.vhdx` stored on their large mechanical HDD or external storage drive.
   - The SSD folder is removed, freeing up gigabytes of high-speed NVMe storage.
3. **Zero-Elevation Userland Vault Browsing (No Root Required):**
   - Unlike raw kernel loopback mounting which requires root/admin elevation, Maker's Notebook embeds a **pure userland VHD/VHDX and filesystem parser** (in native Rust, utilizing `vhd` parser crates and userland Ext4/FAT readers).
   - Makers can browse historical project trees, read old build notes, search schematics, diff CAD models, and extract individual files from the Vault VHD **with zero administrator/root prompts and zero host filesystem mounting**.
4. **Full Workspace Revive (Promote back to Hot SSD):**
   - If an archived project needs active revisions (e.g. designing a v2.0 revision of an old PCB), 1-click **"Revive Project"** unpacks the project from the Vault VHD back onto the SSD working tree.
5. **Fault Tolerance: Asynchronous Vault Mirroring (The True RAID 1 Alternative):**
   - Instead of fragile real-time virtual RAID 1, the app provides **Asynchronous Vault Snapshot Mirroring**:
   - The single `makers_project_vault.vhdx` file can be mirrored asynchronously to a secondary hard drive, external USB drive, or LAN NAS via background streaming block-level deltas or 1-click manual trigger.
   - If a drive fails, the mirror file is an intact, self-contained, corruption-free VHDX that can be opened on any machine with zero RAID rebuild stress.

##### 3.4.6.5 Embedded SQL Vault Catalog & Full-Text Search Index (`vault_index.db`)
Rather than spinning up the mechanical HDD and parsing VHD clusters on every search or UI render, Maker's Notebook maintains a high-performance **Embedded SQLite Vault Catalog (`vault_index.db`)**:

1. **Host-Side Fast SSD Placement (<2ms Search):**
   - The primary `vault_index.db` is stored locally in the user's application data directory on the fast SSD (alongside `cache.db`).
   - SQLite WAL mode and memory-mapping (`PRAGMA mmap_size = 64MB`) enable global Omnisearch (`Ctrl+Shift+F`) to query across 100+ archived projects in **<2ms**, without waiting for cold HDD spindle spin-up or reading a single cluster from the VHDX.
2. **Self-Healing Dual Storage (Portable Container Header):**
   - An exact replica of `vault_index.db` is saved **directly inside the root of the VHDX container itself** (`/vault_index.db`) upon each archive transaction.
   - If the user moves `makers_project_vault.vhdx` to a new computer, reinstalls their OS, or restores from a cold backup, Maker's Notebook reads `/vault_index.db` directly out of the VHD container in a single sequential streaming read, reconstructing the host SSD index in seconds with zero rescanning.
3. **Exhaustive Schema Capabilities:**
   - **`vault_projects`:** Metadata table storing `project_id`, `project_name`, `archived_at`, `size_bytes`, `git_head_sha`, `board_fqbn`, `summary_md`, `tags_json`, and internal VHD offset.
   - **`vault_files`:** Index of every single file within every archived project with `file_path`, `file_size`, `content_blake3_hash`, `mtime`, and classification flags (`is_cad`, `is_firmware`, `is_schematic`).
   - **`vault_fts` (SQLite FTS5 Full-Text Search):** Trigram-indexed search table indexing all historical markdown build notes, C++ firmware functions, commit logs, and documentation strings.
   - **`vault_ast_symbols`:** Cached Tree-Sitter symbols (pin defines `#define SDA 21`, C++ classes, OpenSCAD module definitions) for instantaneous symbol outline lookups across historical builds.
   - **`vault_bom_components`:** Part SKUs, component values (`10k 0805`, `ESP32-S3-WROOM-1`), quantities, and package footprints used in archived builds. Unlocks **Cross-Project Component Reuse** (e.g. asking *"Which past project used the INA219 current sensor, and what were its I2C pins?"*).
   - **`vault_previews`:** Cached LOD0 3D CAD meshes, 2D renders, and KiCad schematic vector previews, enabling the Project Hub to render visual cards for old projects without reading the 100GB VHDX from spinning disk.

##### 3.4.6.6 User-Configurable Vault Security, Deduplication & Compression Engine
During vault initialization or reconfiguration, the maker can fine-tune security, storage efficiency, and computational overhead according to their hardware and threat model:

1. **User-Selectable Block-Level Encryption:**
   - **`disabled` (Default for maximum throughput):** Raw payload blocks are written directly. Saturates maximum NVMe / USB 3.2 Gen 2 bus speeds with zero CPU overhead.
   - **`aes_256_gcm`:** Authenticated Encryption with Associated Data (AEAD) using 256-bit keys. Hardware-accelerated via Intel/AMD AES-NI and ARMv8 Cryptography Extensions. Guarantees confidentiality and instant detection of block bit-rot or malicious tampering.
   - **`chacha20_poly1305`:** Modern 256-bit stream cipher optimized for devices lacking hardware AES acceleration (e.g. budget ARM SBCs, older Android tablets).
   - **Cross-Platform Envelope Architecture:** Uses an Argon2id memory-hard Key Derivation Function (64MB memory cost, 3 iterations) to derive a Master Key Encryption Key (KEK) from the user's master passphrase. The vault header stores an encrypted Volume Master Key (VMK). Because encryption is executed at the application/container layer, an encrypted vault created on Linux can be unlocked seamlessly on Windows, Android, or Web with zero OS driver dependency.
2. **User-Selectable Block-Level Deduplication (Content-Defined Chunking):**
   - **`disabled`:** Standard 1:1 project archive streaming.
   - **`fast_cdc_blake3` (Default for high project density):** Implements FastCDC (Fast Content-Defined Chunking) with variable chunk boundaries (min 16 KB, average 64 KB, max 256 KB) fingerprinted with BLAKE3 256-bit cryptographic hashes.
   - **Makers' Duplicate Elimination Advantage:** Maker projects routinely duplicate massive libraries across multiple workspaces:
     - ESP-IDF / Arduino core framework trees (`~150 MB` per project).
     - Standard KiCad 3D STEP models (`SOIC-8.step`, `LQFP-48.step`, `0805.step` duplicated across dozens of PCB repositories).
     - Common Python virtual environments, `node_modules`, and standard toolchain headers.
   - With block deduplication enabled, duplicate chunks across 50+ archived projects are physically stored **only once** in the VHDX payload area and referenced by multiple projects via `vault_blocks`. Users routinely achieve **40%–75% storage footprint reductions**.
3. **User-Selectable Block Compression:**
   - **`none`:** Uncompressed raw blocks. Ideal for projects already dominated by pre-compressed assets (ZIP archives, MP4 build videos, PNG photos).
   - **`lz4`:** High-throughput, ultra-low CPU compression. Decompresses at >4,000 MB/s per core. Recommended for battery-constrained mobile devices, Raspberry Pi lab computers, and mechanical HDDs where CPU cycles must be preserved.
   - **`zstd` (Zstandard, Configurable Levels 1–19, Default Level 3):**
     - *Level 1–3 (Fast/Balanced):* ~500 MB/s compression, ~1,500 MB/s decompression. Yields ~2.2×–2.8× compression on source code, KiCad netlists, G-code, and sensor logs.
     - *Level 9–15 (High Density):* Recommended for cold mechanical HDD vaults where maximizing free space on external archive drives is desired.
     - *Level 19 (Ultra Archive):* Maximum entropy reduction for permanent offline cold storage vaults.
4. **Deterministic Storage Pipeline (Compress -> Encrypt):**
   - Raw File Stream -> FastCDC Variable Chunking -> BLAKE3 Hash Fingerprint -> Deduplication Lookup -> Block Compression (Zstd/LZ4) -> Authenticated AEAD Encryption (AES-GCM / ChaCha20) -> VHDX Payload Block Append.
   - Compressing before encrypting guarantees optimal data reduction before ciphertext entropy randomization.

##### 3.4.6.7 Multi-Platform Runtime Profiles (Windows, Linux, Android, Web)
Maker's Notebook automatically detects or allows users to explicitly select their runtime deployment profile to optimize I/O and permission paradigms:

```
┌─────────────────────────────────────────────────────────────────────────────────────────┐
│                    CROSS-PLATFORM VAULT RUNTIME ADAPTATION ARCHITECTURE                 │
├───────────────────┬───────────────────┬─────────────────────────┬───────────────────────┤
│      WINDOWS      │       LINUX       │         ANDROID         │       WEB (WASM)      │
├───────────────────┼───────────────────┼─────────────────────────┼───────────────────────┤
│ • Pure Rust User- │ • Pure Rust User- │ • Pure Rust Userland    │ • WebAssembly (WASM)  │
│   land I/O (no    │   land I/O (no    │   Engine (no loop/nbd   │   pure userland engine│
│   admin required) │   root / polkit)  │   privileges available) │ • Origin Private File │
│ • Optional Native │ • Optional Loop / │ • Scoped Storage & SAF  │   System (OPFS) /     │
│   `virtdisk.dll`  │   `qemu-nbd`      │   (Direct `fd` I/O)     │   File System Access  │
│   Mount (Drive V:)│   kernel mount    │ • 4MB streaming buffer  │ • WebCrypto AES-GCM   │
│ • AES-NI + AVX2   │ • AVX-512 / AVX2  │ • ARMv8 Crypto + NEON   │ • Zero-upload local   │
│   hardware accel  │   + ARM64 NEON    │   battery preservation  │   browser decryption  │
└───────────────────┴───────────────────┴─────────────────────────┴───────────────────────┘
```

1. **Windows Profile:**
   - **Default Execution:** Pure Rust Userland VHDX engine operating over standard Win32 file handles. Requires **zero administrator elevation**.
   - **Optional OS-Level Mounting:** Uses Windows Virtual Disk API (`virtdisk.dll` / `AttachVirtualDisk`) to mount `makers_project_vault.vhdx` directly as a native drive letter (e.g. `V:\`) for access in external tools (FreeCAD, VS Code).
   - **Hardware Acceleration:** Native AES-NI and AVX2 SIMD acceleration for BLAKE3 hashing and Zstd compression.
2. **Linux Profile:**
   - **Default Execution:** Pure Rust Userland engine parsing ext4/exFAT filesystem clusters directly inside the VHDX. Runs entirely in user space with **zero `sudo` or `polkit` prompts**.
   - **Optional Kernel Loopback:** Mountable via standard `guestmount` or `qemu-nbd` when raw kernel block device exposure is explicitly desired.
   - **Hardware Acceleration:** AVX-512, AVX2, and ARM64 NEON vector optimizations.
3. **Android Profile (Mobile / Tablet Workshop Companion):**
   - **Security Sandbox Compliance:** Android's security architecture strictly prohibits userland applications from creating `/dev/loop*` devices or executing kernel mounts.
   - **Native Storage Access Framework (SAF) Integration:** The Rust engine interfaces directly with Android Content Providers and scoped external SD card file descriptors (`ParcelFileDescriptor`), allowing users to store their 500 GB project vault on a high-capacity Micro-SD card or USB OTG drive.
   - **Memory & Thermal Safeguards:** Implements a bounded 4 MB chunk streaming buffer pool rather than memory-mapping multi-gigabyte containers, preventing mobile Android LMK (Low Memory Killer) crashes. Uses ARMv8 Crypto and LZ4 to preserve battery life and prevent thermal throttling.
4. **Web Profile (WASM / Browser PWA):**
   - **Zero-Kernel WebAssembly Engine:** Compiles the complete Rust VHDX, FastCDC, SQLite, and compression pipelines into WebAssembly (`wasm32-unknown-unknown`).
   - **High-Speed Storage via OPFS:** Utilizes the W3C Origin Private File System (OPFS) `FileSystemSyncAccessHandle` for ultra-low latency, multi-megabyte direct block I/O in browser web workers.
   - **Hardware WebCrypto API:** Leverages browser native `crypto.subtle.encrypt` and `crypto.subtle.decrypt` for AES-256-GCM hardware execution without WASM translation penalties.
   - **Zero-Upload Privacy:** The user can open or drop their `makers_project_vault.vhdx` file directly into Chrome/Edge/Firefox, enter their passphrase, and perform instant `<5ms` SQLite catalog searches and CAD mesh extraction entirely client-side without a single byte leaving their computer.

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

### 3.7 Markdown-Native Visual Mindmaps, Kanban Boards & Unified Task/Calendar Studio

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

#### 3.7.3 Unified Engineering Calendar, Timeline / Gantt Schedule & CalDAV Hub (`Ctrl+Shift+C`)
- **Multi-View Unified Planning Canvas:** Seamlessly switch between Month, Week, Multi-Day, Agenda, and Engineering Timeline / Gantt views directly in a scrollable ribbon column.
- **100% Markdown-Native Task Sync:**
  - Tasks originate directly from standard markdown project notes, lab build logs, and checklists:
    ```markdown
    - [ ] Assemble Rev 2 Flight Controller @due(2026-11-20 14:00) @priority(high) @recur(weekly) @trigger(flow:run_flight_tests) @ai-budget(100k) @part(ESP32-S3)
    ```
  - Full bi-directional reactivity: dragging tasks across calendar days or adjusting Gantt dependency bars immediately updates the underlying Markdown source files with new `@due(...)` timestamps, preserving user comments and context.
- **CalDAV & Offline iCalendar (`.ics`) Synchronization:**
  - Native two-way synchronization with standard CalDAV servers (Nextcloud, Google Calendar, Fastmail, Apple iCloud, Radicale) with conflict-free offline caching.
  - Project-local calendar exports: saves calendars as standard `.ics` files in `.maker/calendar/` for 100% air-gapped versioning and portable Git backup.
- **Hardware & Shop Lifecycle Schedulers:**
  - Automatically schedules recurring physical maintenance events:
    - *3D Printer Maintenance:* Lead screw lubrication (every 200 print hours), desiccant bake/replacement (every 30 days), nozzle replacement reminders based on Moonraker/OctoPrint telemetry.
    - *Chemical & Consumable Shelf-Life:* Solder paste and epoxy expiration alerts based on §3.15.7 MSL trackers.
    - *Battery Conditioning:* Periodic storage recharge reminders for lithium-polymer (LiPo) cells to prevent over-discharge.
    - *Distributor Shipment Tracking:* Projected arrival dates for component orders placed via DigiKey, Mouser, and LCSC.

#### 3.7.4 Event & Task Trigger Automation Engine (Scheduled Builds, Sweeps & Webhooks)
- **Active Task Triggers (Beyond Passive Reminders):**
  - Tasks can declare automated execution hooks via `@trigger(...)` tags or the visual Task Inspector.
  - **Pre-Scheduled Embedded Operations:**
    - *Scheduled Compilation & Flash:* Run `arduino-cli compile` at 3:00 AM, uploading nightly builds to testbench microcontrollers over OTA or USB serial.
    - *Automated Lab Bench Sweeps:* Trigger long-duration SCPI sweeps overnight, read-only or within each instrument's hardware limits, with a watchdog and an emergency stop, saving results directly to `reports/battery_discharge_{date}.csv`.
    - *Multi-VCS Snapshots:* Auto-commit uncommitted worktrees across Git, Jujutsu, and Fossil with automated changelog summaries.
    - *Batch CAD Exports:* Automatically render OpenSCAD parametric variations and dispatch batch STEP/STL exports during computer idle periods.
- **Trigger Conditionals & Safety Interlocks:**
  - Tasks enforce physical pre-conditions (e.g., *"Only run if 3D printer status is idle"*, *"Only run if USB COM port is connected"*, *"Only run if AC power is plugged in"*).
  - Outbound alerts: Sends desktop notifications or dispatches signed webhook payloads (`task.triggered`, `task.failed`, `task.completed`) to Discord, Telegram, or lab dashboard monitors.

#### 3.7.5 AI Token Allocation, Autonomous Project Sprints & "Token Dump" Studio
- **Autonomous Project Sprints ("Scheduled AI Token Dumps"):**
  - Makers can schedule dedicated autonomous AI work blocks on the calendar (e.g., *"Overnight Autonomous Sprint: 2:00 AM – 5:00 AM"* or *"Idle Shop Token Dump"*).
  - The AI agent wakes up during scheduled off-peak compute windows or user-designated focus blocks to process the project backlog without interrupting active workbench sessions.
- **Project & Task Token Budgeting (`.maker/ai_budget.json`):**
  - Define hard token and financial cost ceilings per project, milestone, or task (e.g., `Budget: 1,500,000 tokens / $4.00 cap for Firmware Refactoring; 250,000 tokens for KiCad ERC Review`).
  - **Zero Cost Overrun Guarantee:** Strict budget enforcement—once a task reaches 90% of its token ceiling, the agent transitions to synthesis/wrapping-up, halting execution and saving the worktree state if the limit is reached.
- **Token Dump ROI & Model Optimization Algorithm:**
  - Automatically determines **how and where to dump tokens** across backlog tasks to maximize engineering value:
    - *High-ROI Deep Work Tasks (Frontier / High-Context Local Weights):* Generating comprehensive unit test suites with boundary condition coverage; refactoring legacy C++ driver classes into clean decoupled interfaces; synthesizing formal PDF/Markdown test reports from raw logic analyzer CSVs; comprehensive architectural security reviews.
    - *Low-ROI / Zero-Token Pruning:* Filtering out tasks solvable deterministically via Layer 0 hard-logic (formatting, linting, pinout queries, BOM calculations) or Layer 1 lightweight local SLMs (0.5B–1.5B), preventing wasteful token burns.
    - *Dynamic Model Tier Escalation:* Assigns the optimal cost-per-token model for each sub-task (Local 14B/32B for rapid code edits, a frontier reasoning model / a frontier reasoning model for complex system architecture, tiny 0.5B for tag extraction and summaries).
- **Interactive Burndown & Velocity Telemetry:**
  - Live Burndown Gauges: Displays spent vs remaining tokens and dollars across projects and calendar sprints.
  - "Token Dump Efficiency Score": Measures compilation success rate, test passage percentage, and lines of verified documentation produced per 100k tokens consumed.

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

#### 3.8.6 Universal Multi-Protocol Internet Transfer Engine (HTTP/3, FTPS, SFTP, WebDAV, Rsync, S3, TFTP, MQTT, BitTorrent, IPFS)
- **Universal Multi-Protocol Architecture & Zero-Hitch Pipeline:**
  - Standardizes all inbound and outbound network data transfers through an asynchronous, non-blocking transfer worker pool built in Rust (`reqwest` with HTTP/3 QUIC, `suppaftp` with explicit TLS, `ssh2`/`russh` for SFTP/SCP, `reqwest` WebDAV methods, `aws-sdk-s3` compatible S3/MinIO engine, and raw asynchronous socket streams).
  - Sustains multi-gigabit throughput while guaranteeing zero UI hitching (<8ms frame time) via zero-copy buffer handoffs directly to local disk or OPFS.
- **Protocol Capabilities & Lab Workflow Integration:**
  - **HTTP/1.1, HTTP/2 & HTTP/3 (QUIC):** Multi-stream multiplexing with 0-RTT connection resumption for high-latency mobile or field Wi-Fi links. Automatic segmented parallel downloads for multi-gigabyte files (LLM model weights, disk images, toolchains) with automated checksum integrity verification (SHA-256, BLAKE3).
  - **FTP / FTPS (Explicit TLS) & SFTP / SCP:** Dual-mode secure file transfer supporting legacy lab equipment (oscilloscopes, spectrum analyzers with embedded FTP daemons) and modern remote Linux SBCs (Raspberry Pi, Orange Pi, BeagleBone, Jetson) with SSH Key Vault key-pair authentication.
  - **WebDAV Remote Mounts & Sync:** Connects to Nextcloud, ownCloud, TrueNAS, and Synology NAS shares for seamless cloud-backup and synchronization of lab notebooks and CAD archives.
  - **Native Rsync Delta Algorithm:** Block-level rolling checksum differential sync engine. Synchronizes updated project directories and multi-gigabyte disk images across machines by transmitting only modified byte chunks, dramatically reducing bandwidth and transfer times over field networks.
  - **S3 / MinIO Compatible Object Storage:** Direct multi-part upload and bucket browsing across AWS S3, Cloudflare R2, MinIO, and Backblaze B2. Supports generation of time-limited pre-signed download/upload URLs for sharing project deliverables with external collaborators.
  - **TFTP (Trivial File Transfer Protocol) Client & Embedded Server:** Crucial for embedded networking and hardware recovery: PXE-booting test bench SBCs, unbricking network switches/routers, and delivering FPGA bitstreams or RTOS kernel images over raw UDP port 69 without authentication overhead.
  - **IoT & Sensor Telemetry (MQTT & CoAP):** Integrated MQTT v3.1.1/v5.0 client (QoS 0/1/2, TLS, retain flags, Last Will and Testament) and CoAP (Constrained Application Protocol) engine for subscribing to live lab telemetry (environmental monitors, smart plugs, current shunts) and publishing firmware OTA triggers.
  - **Decentralized Transfers (BitTorrent & IPFS):**
    - Lightweight, embedded BitTorrent client engine (BEP 3, BEP 9, BEP 10, BEP 29) for rapid parallel downloading of open-source community AI weights (GGUF checkpoints), Linux distributions, and large dataset archives via `.torrent` files and magnet links.
    - IPFS gateway client for retrieving content-addressed immutable project assets, hardware schemas, and community libraries via `ipfs://` URIs.
  - **Raw TCP/UDP Sockets & Netcat Debugger:** Configurable raw socket pipe for sending raw byte buffers, hex strings, or ASCII commands to custom microcontroller server sockets on LAN with live hex stream inspection.

#### 3.8.7 Zero-Config Local P2P Discovery & Lan-Drop Sharing Engine (mDNS, BLE, TLS+ChaCha20, QR/PIN)
- **Local Network Zero-Config Peer Discovery:**
  - Multi-tier peer discovery operating 100% offline without central coordination servers, internet access, or cloud relays:
    - *mDNS / DNS-SD Service Discovery:* Advertises and listens for `_makers-notebook._tcp` across the local broadcast domain using pure Rust multicast DNS (`mdns-sd`).
    - *SSDP / UPnP Discovery:* Automatic discovery of local UPnP-enabled media, storage, and companion devices.
    - *Bluetooth Low Energy (BLE) Proximity Beaconing:* Uses platform BLE adapters to broadcast localized device identity beacons when two devices are in close physical proximity on the same workbench.
  - **Cryptographic Device Identity & Pairing:**
    - Each Maker's Notebook installation maintains a persistent Ed25519 identity key-pair.
    - Devices present human-friendly visual names, platform badges, and auto-generated geometric avatars (e.g., *"Bench-Rig-Linux"*, *"Shop-Toughbook"*, *"Field-Android-Tablet"*).
- **End-to-End Encrypted Direct Transfer Pipeline (LocalSend / AirDrop Style):**
  - **Encrypted Transport:** Direct peer-to-peer TCP connection secured with TLS 1.3 or Noise Protocol handshake, utilizing ChaCha20-Poly1305 symmetric encryption for all payload transfers.
  - **Man-in-the-Middle (MitM) Protection:** Optional SAS (Short Authentication String) numerical PIN or 2D QR-code display for physical visual confirmation before accepting initial transfers between newly discovered nodes.
  - **Full Gigabit LAN Saturation:** Transfers bypass internet routing entirely, moving data directly over local Wi-Fi 6 or 10GbE switched connections at wire speed (100MB/s to 1GB/s+).
- **1-Click Share Workflows:**
  - Right-click any note, 3D CAD `.scad`/`.stl`, compiled `.bin` firmware, radio codeplug (`.maker-radio-codeplug.json`), or full project directory in the ribbon -> select *"Share with Nearby Device"*.
  - Discovered local peers appear in an animated radial proximity HUD. Clicking a peer immediately dispatches the transfer request.
- **Receiving & Ingest Drawer:**
  - Receiving nodes display an actionable slide-over prompt with sender name, IP address, cryptographic fingerprint, file count, total size, and individual file manifests.
  - Actions: *Accept to Active Project*, *Save to Downloads*, or *Reject*.
- **LAN Swarm & Local Peer Discovery (LPD / Multicast Distribution):**
  - When distributing large shared assets (10GB+ Consolidated Project Vaults, GGUF local model weights, or large toolchain packages) across multiple lab workstations, nodes employ BitTorrent Local Peer Discovery (LPD / BEP 14) and multicast chunk swarming.
  - Once any single machine on the local network downloads a file from the internet, all other local machines pull chunks directly from that LAN peer at local network speeds, eliminating redundant internet downloads.

---

### 3.9 First-Class Embedded Toolchain & Arduino Studio

#### 3.9.1 Native `arduino-cli` Core Integration
- **Direct Engine Integration:** Embeds `arduino-cli` as a managed background daemon communicating over its gRPC daemon interface (§2.5 R15).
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
- Native integration with `jj-lib` (Jujutsu Rust core). The crate is `0.x`/experimental: pin an exact version, wrap it behind an internal VCS adapter trait, and fall back to the `jj` CLI if an upgrade breaks (§2.5 R7).
- **Automatic Working-Copy Commits:** Every file edit automatically registers as an anonymous working copy revision. No uncommitted work can ever be lost due to editor crashes or accidental branch switches.
- **Conflict-as-First-Class-Object:** Merges that produce conflicts do not halt operations or lock the working directory; conflicts are stored cleanly in the commit tree for visual resolution at any time.
- **Operation Log (`jj op log`):** Complete linear history of every VCS command, providing 1-click instant undo/redo across any branch or rebase action.

#### 3.10.3 Fossil SCM (Embedded SQLite-Native Version Control)
- Full support for Fossil SCM. Entire project history, ticket tracker, and lab technotes live inside a single portable SQLite file (`.fossil`). All operations go through the `fossil` CLI; the internal schema is not a stable API (§2.5 R8).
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
- **Remote SFTP Filesystem Browser:** Remote directory tree with drag-and-drop transfers and direct in-place editing of remote configs (e.g., Klipper `printer.cfg`, systemd service files) inside CodeMirror 6, with automatic background sync upon save.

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
- WebAssembly compilation executes in an isolated web worker so the editor UI stays responsive during heavy CSG evaluations. Multi-threaded WASM requires cross-origin isolation (§2.5 R4) and the official build's threading support is unverified (R5); the worker architecture holds either way, and the performance budget is benchmarked in both modes.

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
- **CodeMirror 6 Library Autocomplete:** CodeMirror 6 editor indexes installed libraries, providing instant autocomplete and hover documentation for all imported modules and functions.

#### 3.12.5 Interactive Visual Box, Bin & Enclosure Designer (Bidirectional SCAD Studio)
- **Direct 3D On-Mesh Manipulation Engine:**
  - Interactive floating dimension badges and draggable arrow handles rendered directly on the 3D model surface (`Width 100 mm`, `Depth 80 mm`, `Closed height 32 mm`, `Wall thickness 2.4 mm`).
  - Dragging any dimension handle re-evaluates the OpenSCAD geometry in real time via the Manifold WASM worker, updating bounding geometry with sub-millimeter precision.
- **Recursive Compartment Subdivision & Tactile Splitters:**
  - Interactive compartment floorplan editor synchronized between a 2D ribbon card and the 3D viewport.
  - Click `+` inside any 3D compartment to recursively subdivide into columns or cross-dividers (`+ Column`, `+ Cross-divider`).
  - Interactive divider position handles with precise millimeter readouts and 1-click "Remove section" controls.
  - "Dividers in the lid" selector: option to mirror divider layout into the lid or keep lid flush with custom closing clearance.
  - Optional smooth curved scoop bottoms (finger scoops) for effortless retrieval of small SMD components, screws, and washers.
- **Base Enclosure Geometries & Custom Outlines:**
  - 1-click shape presets: Rounded rectangle (with adjustable corner radii), Sharp rectangle, Cylinder/Circle, Oval, Hexagon, and Heart.
  - Custom vector contour ingestion: Drag and drop any 2D SVG or DXF outline to automatically generate a fitted parametric box shell with matching lid and divider walls.
- **Three Core Inspection & Manufacturing View Modes:**
  - *Open Box:* View internal compartments, divider layout, wall thickness, and internal clearances.
  - *Closed Box:* Inspect exterior bounding envelope, snap-latch engagement, and hinge travel clearances.
  - *Print Layout:* Automatically plates both box halves flat on the build volume with optimized orientation for zero-support, print-in-place fabrication.
- **Bidirectional OpenSCAD Code Synchronization:**
  - Every visual edit in the 3D designer immediately generates clean, modular, human-readable OpenSCAD (`.scad`) source code in CodeMirror 6.
  - Manual edits to OpenSCAD parameters or variables in the editor immediately update the 3D canvas and interactive dimension pills, providing full developer freedom without vendor lock-in.

#### 3.12.6 Composable Stackable Box & Enclosure OpenSCAD Library (`mn_box.scad`)
- **Modular Building-Block Architecture:**
  - A comprehensive, modular OpenSCAD preset library pre-bundled in Maker's Notebook, designed to be stacked like Lego bricks:
  - `box_shell(w, d, h, wall, floor, radius, draft_angle)`: Base hollow shell with customizable fillets, floor thickness, and draft angles for injection molding or easy FDM printing.
  - `box_hinge_pip(side, knuckles, pin_clearance)`: Print-in-place multi-knuckle hinges with calibrated clearance gaps ($0.2\text{mm}$ to $0.4\text{mm}$) engineered for zero-support 3D printing.
  - `box_hinge_pinned(pin_diameter, fastener_type)`: High-strength hinges designed for standard 1.75mm filament pins or M3 screws.
  - `box_clasp_snap(profile, engagement_depth)`: Tactile snap-fit latches with audible click-closure and thumb-release tab.
  - `box_lid_magnetic(magnet_d, magnet_h)`: Recessed cylindrical neodymium magnet pockets ($6\times2\text{mm}$, $6\times3\text{mm}$) with press-fit or glue-in tolerances.
  - `box_lid_slide(dovetail_angle, detent)`: Sliding lid with dovetail tracks and tactile detent lock.
  - `box_dividers(grid, thickness, scoop_radius, removable)`: Recursive compartment subdivision with optional slotted removable dividers and finger scoops.
  - `box_gridfinity(units_x, units_y, lip, magnets)`: Gridfinity adapter module turning any custom box or bin into a standard Gridfinity storage unit with stacking rim, baseplate profile, and magnet pockets.
  - `box_gasket_channel(width, depth, path)`: Continuous perimeter channel along the mating rim for silicone O-rings or custom TPU printed seals (IP54/IP67 water/dust resistance).
  - `box_hardware_mounts(boss_type, pcb_clearance)`: Internal mounting bosses for M2/M2.5/M3 brass heat-set threaded inserts, nut traps, PCB standoffs, DIN rail clips, and cable gland cutouts.
  - `box_label_slot(w, h, thickness)`: Slide-in paper label slots, debossed/embossed identification text, and dual-extrusion color tags.

---

### 3.13 Dual-Tier AI Engine, Model Context Protocol (MCP) & Hardened Response Vault

#### 3.13.1 Universal Local Model Engine (Arbitrary Weights, Quantizations & Hardware Scaling)
- **Support for Any Model Weight & Parameter Scale:**
  - Local models are not limited to small SLMs: makers can run models of **any weight or parameter size** locally—ranging from ultra-lightweight SLMs (0.5B, 1.5B, 3B) to mid-tier workhorses (7B, 8B, 14B, 32B), large workstation weights (70B, 120B), and Mixture-of-Experts (MoE) architectures (e.g. Mixtral 8x7B / 8x22B, DeepSeek-V2/V3/R1 quantized MoE).
  - **Comprehensive Quantization & File Format Support:** Native support for GGUF (all quantization types: `Q2_K`, `Q3_K_M`, `Q4_K_M`, `Q5_K_M`, `Q6_K`, `Q8_0`, `FP16`, `BF16`), SafeTensors, ONNX, EXL2, AWQ, and GPTQ.
  - **Arbitrary Local Weight Ingestion & Sourcing:**
    - Load weights directly from any arbitrary directory on the local filesystem (custom fine-tunes, external high-speed NVMe drives, Thunderbolt SSDs, NAS mounts).
    - 1-click discovery and download directly from Hugging Face Hub (`Ctrl+,` -> AI Model Manager) with automatic SHA-256 integrity verification.
    - Standardized local server bridges: connect seamlessly to existing local inference engines (Ollama, LM Studio, vLLM, LocalAI, text-generation-webui) via local loopback APIs (`http://localhost:11434`, `http://localhost:1234/v1`).
- **Intelligent Hardware Offloading & Multi-Backend Acceleration:**
  - **Hardware Compute Backends:** Native acceleration via CUDA (NVIDIA), ROCm (AMD), Apple Metal (zero-copy unified memory on Apple Silicon), Vulkan (universal cross-platform on Linux, Windows, and Android), SYCL (Intel Arc), and OpenCL.
  - **Granular Layer Offloading (`n_gpu_layers`):** Interactive slider paired with an automated VRAM budget calculator: splits layers seamlessly between GPU VRAM and host RAM via zero-copy memory mapping (`mmap`).
  - **CPU Thread Scaling & Vector Extensions:** Highly optimized CPU fallback leveraging AVX-512, AMX, and ARM NEON vector instructions for responsive inference on systems without discrete graphics.
  - **Dynamic Context Window & KV-Cache Management:** Automatically adjusts active KV-cache allocation and context lengths according to real-time system memory headroom, preventing out-of-memory (OOM) crashes during heavy 3D CAD rendering or multi-project operations.
- **Sub-50ms Ghost-Text Autocompletion:** Aggressive KV-cache pre-warming on cursor idle, streaming inline suggestions as translucent ghost text with near-zero latency.
- **Real-Time Telemetry & Profiling:** Status bar metrics tracking Time-to-First-Token (TTFT), tokens-per-second (TPS), loaded VRAM/RAM consumption, and total round-trip latency.

#### 3.13.2 Model Context Protocol (MCP) Lab Hardware Server & Client (Tool-Wielding AI Architecture)
Maker's Notebook implements both an **MCP Client** and an **MCP Hardware Server**, enforcing the architectural principle that **hard logic operations run first and consistently**, while AI agents interact solely as tool-calling operators:
- **Strict Separation of Concerns:** AI models (whether cloud frontier reasoning or offline local weights) have zero direct access to raw OS handles, memory pointers, serial buffers, or instrument registers. They must discover, inspect, and invoke strongly-typed Layer 2 tools via MCP.
- **Comprehensive Laboratory & Workbench Tool Surface:**
  - **Hardware Bench Tools:**
    - `read_serial_stream(port, duration_ms, filter_regex)`
    - `send_scpi_command(instrument_id, command)`
    - `capture_logic_traces(channels, sample_rate, num_samples)`
    - `flash_firmware_binary(target_fqbn, binary_path)`
    - `read_multimeter_value(channel)`
    - `set_power_supply(voltage, current_limit, output_state)`
  - **Stockroom & BOM Tools:**
    - `query_inventory_part(sku_or_mpn)`
    - `calculate_bom_buildability(project_path, target_units)`
    - `reserve_bom_components(project_path)`
    - `trigger_pick_to_light_bin(location_path, led_color)`
  - **CAD & Toolchain Tools:**
    - `render_cad_assembly(scad_path, parameters)`
    - `run_toolchain_verify(project_path, backend)`
    - `get_vcs_diff(project_path, revision_range)`
- **Deterministic Hardware Safety Interlocks & Invariant Enforcement:** Safety clamps (maximum voltage limit, current over-current cutoffs, thermal thresholds, and physical motor speed bounds) are enforced at the native driver level in Rust. If an AI prompt suggests `set_power_supply(32V)` on a 5V rail or out-of-bounds motor travel, Layer 1 hard logic instantly rejects the command, logs the safety violation, and returns a structured error to the agent, preventing hardware damage.
- **Per-Device Safety Profiles & Human Confirmation:** Interlock limits come from a per-instrument safety profile (rail voltage, current ceiling, thermal limit), not only from project config. Any MCP tool that changes physical state (`set_power_supply`, `flash_firmware_binary`, output enable) requires explicit per-session user approval, and the approval expires on idle or project switch. Read-only tools may be pre-approved. Every call is logged to the audit trail.
- **No unattended actuation:** scheduled tasks, flows and AI plans may not change a power-supply output, heater, motor or relay state unattended. Only read-only or bounded sweeps may run unattended, and every instrument must have its own hardware overvoltage and overcurrent protection. Software clamps are a second line, not the only one.
- **Resilience to Model Hallucination:** Because the hard logic operates independently, model hallucinations, dropped tokens, or invalid arguments are caught at the Layer 2 schema validation boundary. The underlying physical lab, stockroom database, and firmware toolchain remain completely safe and consistent.

#### 3.13.3 Encrypted Response Vault (at-rest protection)
- **Threat Model (scoped):** Protects stored prompt context and model outputs at rest and after the vault is locked, against offline disk access, backup theft and casual scraping of project files. It does **not** protect against malware running as the same user while the vault is unlocked, because that malware can read decrypted memory and the UI. `mlock` and `zeroize` reduce exposure; they do not remove it.
- **Authenticated Strong Encryption at Rest:** Vault records encrypted using **ChaCha20-Poly1305** or **AES-256-GCM** (AEAD only; XTS is unauthenticated and not used) with per-record nonces, combined with Zstandard (zstd) compression.
- **Air-Gapped Key Isolation Modes:**
  1. *Physical Hardware Key Token:* Decryption key stored exclusively on a physical USB key or YubiKey / FIDO2 hardware token (HMAC-SHA1 / PIV / PKCS#11); unreadable by software without physical touch.
  2. *Argon2id Memory-Hard Passphrase:* Decryption key derived entirely from user memory; never written to disk or swap.
  3. *Isolated MicroVM / Enclave Key Daemon:* Key store isolated inside a dedicated microVM (Firecracker/QEMU) or hardware enclave (TPM 2.0 / Apple Secure Enclave / Android StrongBox). Host application requests record decryption over a strictly authenticated Unix domain socket without ever holding the master private key in host memory.
- **Volatile Memory Protection & Zeroization:** All decrypted plaintexts reside in pinned memory regions (`mlock` prevents paging to disk/swap) and are zeroed out via Rust's `zeroize` trait on drop.
- **Emergency Panic Switch (`Ctrl+Alt+Shift+Z`):** Immediately zeroes all decryption keys in memory, terminates active sessions, and locks the vault.

#### 3.13.4 Conversational Chat Hub, Fluid Local ↔ Cloud Switching & Dual Sandboxes
- **Unified Local & Cloud Conversational Engine:**
  - Dedicated conversational side-panel supporting seamless interaction with local offline models (any installed weight or parameter scale) and cloud APIs, API keys only (Anthropic, OpenAI, Google Gemini, DeepSeek, OpenRouter, and custom OpenAI-compatible endpoints).
  - **Seamless Mid-Conversation Model Switching (`Ctrl+M` / Header Selector):**
    - Users can hot-swap the active reasoning model at any point mid-thread with **zero loss of conversational context**.
    - *Dynamic Workflow Example:* Begin an exploratory turn using a fast local weight (e.g. Qwen 7B or 14B) for code syntax or boilerplate, switch to a frontier reasoning model or OpenAI a reasoning-tier model for complex multi-layer PCB EMI derivation, and switch back to a local 32B/70B model or local SLM for final documentation and commit staging—all within the exact same conversation thread.
  - **Universal Context Normalizer & Token State Bridge:**
    - Intelligently normalizes conversation history, message roles, system prompts, attachment context, and Layer 2 MCP tool definitions across heterogeneous provider formats in real time.
    - Bridges between Anthropic XML/JSON tool schemas, OpenAI function calling schemas, and local ChatML / Llama-3 / DeepSeek Jinja chat templates on the fly without token loss, context drift, or prompt fragmentation.
  - **Per-Message Engine Attribution & Telemetry:**
    - Each chat bubble renders a discrete attribution pill indicating the exact engine that generated it (e.g. `[Local: Qwen-2.5-Coder-14B (Q4_K_M) • 32 t/s]` or `[Cloud: a frontier reasoning model • 1,240 tok]`), along with TTFT, token burn, and latency metrics.
- **Context Chips:** Tag specific assets into the prompt (`@file`, `@cad-model`, `@bom`, `@serial-log`, `@git-diff`, `@schematic`).
- **Dual Human & AI Work Environments:** AI agents operate in isolated ephemeral Git worktrees or isolated sub-workspace sandboxes, ensuring background AI edits never interfere with the human maker's active cursor or open files.
- **Interactive Inline Diff Reviewer:** Proposed AI code changes render as visual diffs with 1-click "Accept", "Reject", or "Partial Cherry-Pick" controls.

#### 3.13.5 Multi-Provider Account Pool & Automatic Failover
- **Model registry:** All model references are `provider/model-id` entries in an updatable registry with capability tags (autocomplete, long-context, reasoning, tool-use). Project config references registry entries or tiers, never hard-coded IDs (§2.5 R11).
- **Credential vault:** Multiple credentials per provider (API keys first-class; OpenRouter and custom OpenAI-compatible endpoints included). Secrets live in the OS keychain or the encrypted vault; `.maker/ai/pool.json` stores only non-secret references and priorities.
- **Live quota telemetry:** Tracks rate-limit headers (`retry-after`, remaining-request/token headers where the provider sends them), token burn rate, and configured daily/monthly ceilings per credential.
- **Failover engine:** On 429, quota exhaustion, or billing cap, the in-flight turn is replayed on the next candidate in the user's fallback matrix. Replay preserves conversation context but **never crosses a privacy boundary**: a request blocked from cloud by the context firewall is never rerouted to a cloud fallback, and a failover to a different provider is shown in the UI, not silent.
- **Tiered fallback matrix:** e.g. `Primary key → Backup key → Second provider → Local offline model`.
- **Cooldown scheduler:** Depleted credentials enter a timed cooldown from vendor reset headers and return to the pool when the window resets.
- **Policy guardrails:** Only API keys and local endpoints are pooled. Consumer subscriptions are not supported as credentials, so the app never rotates them, never reuses their OAuth tokens, and never fails over from one subscription to another account. Credentials are never shared between users or exported (§2.5 R10, §7.4).

#### 3.13.6 Privacy Firewall, Payload Inspector & Optional AI Metadata
- **Context Boundary Firewall:** Per-project allow/deny globs plus a context radius (line, block, file, open files). Deny always wins; enforced in the Rust layer before any prompt is assembled.
- **Sensitive-file masking:** `.env*`, private keys, `*.pem`, credential JSON, `#encrypted` notes, and SSH vault material can never enter any model context, local or cloud.
- **Live AI Payload Inspector:** Shows the exact payload (files, tokens, attachments) about to be sent, for local and cloud calls, with a one-click "block this item".
- **Non-intrusive metadata sidecars:** AI-generated tags/summaries/changelog notes live in `.maker/ai/`; `ai_metadata: false` disables and hides them entirely, leaving files human-authored.

#### 3.13.7 Cybernetic Co-Creation Mode & Real-Time Dynamic Model Router
- **Global Cybernetic Co-Creation Toggle (`Super+Shift+A`):**
  - Master switch located prominently in the application header and status bar.
  - **Co-Creation Active:** Cybernetic agents operate alongside the human maker, providing ghost-text autocompletion, real-time background CAD verification, inline code reviews, and proactive inventory shortage warnings.
  - **Co-Creation Off (Zero-Drain Standby):** Completely halts all background agent threads, loops, and KV caches (`thread::park`). Zero CPU utilization, zero memory churn, zero network requests, and 0% battery impact. Allows the user to switch seamlessly into 100% manual, distraction-free bench work.
- **Cascading Model Ladder (Smallest Viable Intelligence):**
  - Ruthlessly optimizes token expenditure by matching task complexity to the smallest viable intelligence tier:
    - **Level 0 (Zero-Token Hard Logic):** Pure deterministic execution (regex, AST formatters, formula calculators, SQLite queries). Cost: **$0.00**, 0 tokens, <1ms.
    - **Level 1 (Tiny Local SLM — 0.5B to 1.5B):** High-speed local models (Qwen2.5-Coder-0.5B/1.5B) executing locally via `llama.cpp`. Handles boilerplate expansion, variable renames, simple syntax fixes, and commit messages. Cost: **$0.00**, 0 cloud tokens, <25ms.
    - **Level 2 (Mid-Tier Balanced — 7B to 14B / Fast Cloud):** Local 7B–14B weights or fast cloud models (the fast cloud tier (`registry:fast`)) for multi-file lookups, template generation, and standard refactoring. Cost: **<$0.001**.
    - **Level 3 (Frontier Reasoning):** SOTA models (the frontier reasoning tier, Gemini Pro, a reasoning-tier model) reserved strictly for complex architectural design, DSP math, race condition debugging, and high-difficulty engineering tasks.
- **Custom Head Model / Real-Time Task Difficulty Classifier:**
  - Sub-5ms neural classifier (distilled 0.5B model or tiny ONNX classification head) that inspects every incoming prompt, intent, and AST context window.
  - Scores semantic difficulty, AST tree depth, and workspace dependencies to emit real-time routing decisions: `BUMP_DOWN (Level 1 Local)` or `BUMP_UP (Level 2/3 Cloud)`.
- **Hard-Logic Short-Circuit Gate:**
  - Before dispatching any request to an LLM, the router tests against 50+ deterministic hard-logic engines:
    - Formatting code -> dispatches to `rustfmt`, `prettier`, `clang-format`.
    - Resistor/electronics math -> dispatches to native electronic calculator routines.
    - Part searches -> dispatches to SQLite full-text search in `inventory.db`.
    - Unit conversions / radix switching -> dispatches to native math engine.
  - Consumes **0 tokens** whenever hard logic can solve the task.
- **Dynamic Self-Healing Escalation / De-escalation:**
  - If a Level 1 model's output fails a deterministic compiler or linter check (e.g. `arduino-cli compile` error), the system automatically **bumps up** the task to Level 2 or Level 3 with compiler error output attached.
  - Once the complex problem is resolved, downstream documentation, formatting, and commit generation automatically **bump down** back to Level 0/1.

#### 3.13.8 Seamless Local ↔ Cloud Switching for Autocomplete & Speculative Decoding
- **Fluid Autocomplete Provider Switching (`Ctrl+Shift+M` / Status Bar Pill):**
  - The editor autocomplete engine can switch instantaneously between any local model weight and any cloud endpoint without interrupting typing or resetting editor state:
    1. *Ultra-Fast Local Ghost-Text (Sub-20ms):* Lightweight 0.5B–1.5B weights for real-time cursor tracking and typing cadence.
    2. *Deep Context Local Weights:* 7B, 14B, or 32B local weights for multi-line block completions when GPU resources permit.
    3. *Cloud Autocomplete Endpoints:* Low-latency streaming cloud models (the fast cloud tier (`registry:fast`)).
- **Hybrid & Speculative Autocomplete Architecture:**
  - **Speculative Decoding Engine:** An ultra-light local draft model (0.5B) generates candidate token sequences speculatively at 80+ tokens/sec. A larger local weight (7B/14B) or cloud endpoint acts as the verifier model, validating draft candidate tokens in parallel batches. This delivers the depth and correctness of a large model at the near-instant keystroke latency of an SLM.
  - **Cadence-Aware Dual-Speed Completion:** During rapid typing, the engine uses the sub-20ms local model for single-line inline completions. When the maker pauses typing for >750ms, the system seamlessly requests a deeper contextual multi-line proposal from the active higher-tier local weight or cloud model, smoothly previewing the suggestion in ghost-text.
- **Unified Model Management & VRAM Allocation Dialog (`Ctrl+,` -> AI Studio):**
  - Searchable list of all detected local model weights (`.gguf`, `.safetensors`, `.onnx`), custom directories, and cloud API providers.
  - Interactive VRAM/RAM allocation slider with automatic layer-offload calculation (`n_gpu_layers`) based on active GPU hardware.
  - 1-click model benchmark tester measuring real-time TTFT, tokens-per-second, and memory footprint.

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
- **Native Rust decoders:** UART, I2C, SPI and CAN decoders written in-house as state machines. No third-party decoder crate is assumed; candidates must be verified (license, maintenance, scope) before adoption.
- **Licensing constraint:** `libsigrokdecode` is GPLv3+ and upstream treats its decoders as part of the library. It therefore runs as an **isolated sidecar process** (never linked into the main binary) until the project's own licence is decided and reviewed by counsel; the native Rust decoders carry the in-process path (§2.5 R9). Crate names for the native decoders must be re-verified before adoption.

#### 3.14.4 SCPI Instrument Bus over WebSerial & USB
- Interfaces with benchtop multimeters, programmable DC power supplies (Rigol DP832, Siglent, Korad, Owon XDM1241), and electronic loads over standard SCPI (Standard Commands for Programmable Instruments):
  - Sends commands: `*IDN?`, `:MEAS:VOLT:DC?`, `:SOUR:VOLT 5.0`, `:OUTP ON`.
  - Automated voltage/current sweeps and battery discharge curve logging directly into notebook charts.

#### 3.14.5 Virtual Simulation Bridges (Wokwi & Renode)
- **Wokwi CLI & Simulation Runner:** Executes embedded simulation scenarios defined in `diagram.json` and `wokwi.toml`. Simulates ESP32/RP2040/AVR circuits, peripheral buttons, sensors, and displays without physical hardware.
- **Antmicro Renode Integration:** Full-system SoC emulation runner for ARM Cortex-M and RISC-V targets with Robot Framework test assertions and deterministic virtual-time execution.

#### 3.14.6 Universal Bluetooth (BLE) Hardware Bridge, GATT Dissector & Multimeter Protocol Reverse-Engineering Workbench
- **Hardware Reverse-Engineering Context & Problem Statement:**
  - Makers frequently purchase budget or unbranded Bluetooth Low Energy (BLE) multimeters, clamp meters, battery testers, and USB power analyzers (e.g., Aneng AN9002, Owon B35T/B41T, ZT-5566, Mustool, Bside, Brymen with BLE dongle, FNIRSI FNB48/FNB58, RD Tech UM25C/TC66C, Mooshimeter, Pokit Meter).
  - These tools almost universally suffer from abandonware mobile apps, closed proprietary protocols, lack of desktop drivers, and zero open API access.
  - Maker's Notebook provides an embedded, cross-platform **BLE Protocol Dissector & Reverse-Engineering Workbench** to connect, sniff, decode, and capture live telemetry from any arbitrary Bluetooth test instrument.
- **Cross-Platform BLE Subsystem (`btleplug` in Rust + WebBluetooth):**
  - High-performance, native BLE adapter built in Rust via `btleplug`, supporting Linux (BlueZ via D-Bus), macOS (CoreBluetooth), Windows (WinRT Bluetooth APIs), and Android NDK (BluetoothLeScanner).
  - WebBluetooth fallback for Chromium-based PWA environments.
  - Continuous active/passive advertisement scanning with RSSI signal proximity indicators, MAC/UUID discovery, and auto-reconnect on instrument power-cycle.
- **Interactive GATT Explorer & Live Stream Sniffer (`Ctrl+Shift+B`):**
  - **Service & Characteristic Inspection:** Automatically enumerates primary services (`0x1800 Generic Access`, `0x180A Device Information`, and custom 128-bit vendor UUIDs) and characteristics with property flags (`READ`, `WRITE`, `NOTIFY`, `INDICATE`).
  - **1-Click Stream Subscription:** Instantly subscribe to notifications on target measurement characteristics to view streaming payloads in real time.
  - **Differential Stream Inspector:** Hex, ASCII, and binary viewer with millisecond timestamps, packet length counters, Shannon entropy graphs, and differential color highlighting (green for dynamic measurement bytes, dark gray for static sync headers).
  - **Packet Capture Export:** 1-click export of raw capture logs to `.pcapng` (Wireshark-compatible) or `.csv` for external forensics.
- **Automated Protocol Heuristics & Pattern Detection Engine:**
  - **Packet Framing & Delimiter Detector:** Analyzes byte streams to automatically infer packet framing:
    - *Fixed-Stride Detection:* Invariant packet lengths (e.g. 14-byte, 16-byte, 19-byte, or 24-byte frames).
    - *Sync Header Identification:* Automatically detects repeating magic bytes (`0x55 0xAA`, `0xAB 0xCD`, `0xF0 0x0F`, ASCII `\r\n`).
  - **Automated Checksum & CRC Cracker:**
    - Continuously runs streaming packets against 20+ common embedded checksum algorithms in real time: Modulo-256 additive sum, two's complement sum, XOR fold, CRC-8-ATM, CRC-16-CCITT, CRC-16-MODBUS, CRC-16-XMODEM, and inverted tail byte.
    - Highlights the exact byte index that verifies the candidate checksum algorithm.
  - **Visual 7-Segment LCD & BCD Nibble Mapper:**
    - Many budget DMM chipsets (Fortune Semiconductor FS9721/FS9922, DTM0660, HY12P65) transmit raw 7-segment LCD segment drive bytes (`a`, `b`, `c`, `d`, `e`, `f`, `g`, `dp`) or BCD nibbles rather than IEEE floats.
    - Includes an interactive visual 7-segment mapper: drag-and-drop bit indices onto a visual 4-digit / 5-digit LCD screen preview to visually map segments to numerical values.
  - **Measurement Unit, Range & Flag Decoder:**
    - Visual bitfield builder mapping status flags to: Mode (`DC`, `AC`, `RESISTANCE`, `CAPACITANCE`, `CONTINUITY`, `DIODE`, `TEMPERATURE`, `FREQUENCY`, `CURRENT`), Range multiplier ($10^{-6}, 10^{-3}, 10^0, 10^3, 10^6$), and State flags (`AUTO`, `HOLD`, `REL`, `MAX`, `MIN`, `LOW_BATTERY`).
- **Sandboxed Scriptable Parser Engine & AI Protocol Assistant:**
  - **QuickJS / Wasmtime Scripting Sandbox:** Write custom parser functions in TypeScript/JavaScript or Python that transform raw `Uint8Array` packets into clean measurement objects.
  - **AI-Assisted Protocol Cracker:**
    - The maker inputs 5–10 sample readings (e.g. *"Meter displayed 5.02V DC, then 12.04V DC, then 0.00V"*).
    - The AI Chat Hub analyzes byte differences, derives the encoding formula, and auto-generates the complete parser code with 1-click test against the live stream.
- **Reusable Device Driver Package Format (`.maker-ble-driver.json`):**
  - Completely declarative driver schema detailing service UUIDs, characteristic UUIDs, framing rules, CRC formulas, 7-segment bitmasks, and unit conversion expressions.
  - Reusable, shareable, and version-controlled directly inside `.maker/ble_drivers/`.
  - **Bundled Community Driver Registry:** 40+ preconfigured out-of-the-box profiles for popular instruments (Aneng AN9002, Owon B35T+/B41T, ZT-5566, Mustool MT8208, FNIRSI FNB48/FNB58 USB Tester, RD Tech TC66C/UM25C, Mooshimeter, Pokit Pro, Bside ZT-X).
- **Deep Workbench Integration:**
  - Stream parsed BLE multimeter measurements directly into the **Multi-Channel Real-Time Plotter** alongside USB serial data.
  - Embed live multimeter readings into Markdown lab notes via `@ble-meter` tags.
  - Trigger **Visual Flow Automations** based on live voltage/current thresholds (`on_ble_value("voltage", ">", 14.4) -> send_webhook()`).
  - Expose to AI agents via Layer 2 MCP tools: `read_ble_multimeter(device_id)` and `stream_ble_telemetry(device_id, sample_count)`.

#### 3.14.7 Universal OBD-II & Automotive Telemetry Interface (ELM327 / STN11xx / CAN OBD Bridge)
- **Universal Multi-Transport OBD-II Adapter Engine:**
  - Automatic hardware detection and connection across **USB Serial** (FTDI, CH340, CP2102, Prolific), **Bluetooth SPP** (Classic Bluetooth 2.1+ EDR RFCOMM and BLE 4.0/5.0), and **Wi-Fi TCP Sockets** (default port `35000` with configurable IP/port fallback).
  - Chipset auto-probing: ELM327 v1.0–v2.3 (including tolerant handling of budget clone microcontrollers with partial AT command support), STN11xx / STN21xx (OBDLink SX, EX, MX, MX+ with high-speed baud rates up to 10Mbps), Macchina M2, and Linux `SocketCAN` / `vcan` virtual devices.
  - Robust AT initialization pipeline: Handles timing jitter, echo suppression (`ATE0`), linefeed stripping (`ATL0`), space deletion (`ATS0`), automatic protocol negotiation (`ATSP0`), adaptive timing (`ATAT1/ATAT2`), and CAN auto-formatting (`ATCAF1`).
- **Standard SAE J1979 Diagnostic Modes & Live Telemetry Polling:**
  - **Mode 01 (Live Telemetry & Sensors):** Concurrent PID polling scheduler with adaptive rate throttling to prevent vehicle CAN bus congestion. Pre-mapped standard PIDs: Engine RPM, Vehicle Speed, Coolant Temperature, Intake Air Temperature (IAT), Mass Air Flow (MAF), Throttle Position, Fuel Pressure, Intake Manifold Absolute Pressure (MAP), Engine Load, Short/Long Term Fuel Trims, Timing Advance, Fuel Tank Level, Run Time, and Catalyst Temperatures.
  - **Mode 02 (Freeze Frame Data):** Instant snapshot capture of engine sensor parameters recorded when an emission-related fault condition was registered.
  - **Mode 03 & 07 (Diagnostic Trouble Codes - DTCs):** Reads Confirmed and Pending DTCs (`Pxxxx`, `Cxxxx`, `Bxxxx`, `Uxxxx`) with integrated offline definitions library (50,000+ generic SAE and manufacturer-specific fault code descriptions).
  - **Mode 04 (Clear Fault Codes / Reset MIL):** Safe, guarded 2-step confirmation prompt to reset Check Engine Light (MIL) and clear freeze-frame buffers. Allowed only when the vehicle reports 0 km/h; blocked while moving. Clearing codes also resets the emissions readiness monitors.
  - **Mode 06 (On-Board Monitor Testing):** Diagnostic test results for non-continuously monitored systems (catalyst efficiency, evaporative purge, oxygen sensor heaters, EGR, secondary air).
  - **Mode 09 (Vehicle Identification & Calibration):** Queries VIN (Vehicle Identification Number), ECU Calibration IDs (CALID), Calibration Verification Numbers (CVN), and in-use performance tracking counters.
- **Custom & Manufacturer-Specific Enhanced PIDs (`.maker-obd-profile.json`):**
  - Declarative vehicle profile schema supporting custom CAN ECU header arbitration IDs (e.g. `7DF` broadcast vs `7E0`/`7E8` physical ECU addressing), multi-frame ISO-TP (ISO 15765-2) payload assembly, and proprietary manufacturer math formulas.
  - Pre-bundled profiles for major automakers (Toyota/Lexus, GM/Chevrolet, Ford, VAG/Volkswagen-Audi, BMW, Subaru, Honda, Nissan, Hyundai/Kia) and open-source ECUs (Speeduino, MegaSquirt, Haltech).
  - Dynamic math formula evaluator (e.g. `(256*A + B) / 4`, `A - 40`, `(A * 100) / 255`, `bit(C, 3)`) with real-time Metric (km/h, °C, kPa) to Imperial (mph, °F, psi) unit conversion.
  - Electric Vehicle (EV) & Hybrid PID support: High-Voltage Battery Pack State of Charge (SoC), State of Health (SoH), Min/Max individual cell voltages, High-Voltage pack current, battery module thermistors, and regenerative braking power.
- **Automotive Cockpit & Instrumentation UI (`Ctrl+Shift+O`):**
  - **Interactive Cluster Dashboard:** Radial swept dials (RPM, Speed, Boost/Vacuum), horizontal bar gauges, numeric digital readouts, and customizable shift light indicators.
  - **Multi-Channel Real-Time Plotter Integration:** Streams multiple OBD-II sensor channels concurrently with zoom, pan, cursor delta measurements, and peak hold markers.
  - **High-Speed Ring Buffer & CSV/Parquet Data Logger:** Continuous zero-drop telemetry logging with millisecond timestamps; exports to standard `.csv`, Apache `.parquet`, or timestamped markdown tables in lab notes. Supports GPS NMEA sentence correlation when a USB or mobile GNSS receiver is active.
  - **Markdown Telemetry Embedding:** Embed dynamic live sensor pills or sparklines directly in markdown build notes via `@obd-pid("rpm")`, `@obd-pid("coolant_temp")`, or `@obd-dtc-table`.
  - **Visual Flow Automation & Safety Alerts:** Flow nodes (`on_obd_pid_threshold`, `on_dtc_triggered`) to trigger alarms, sound alerts, save snapshots, or activate bench power supplies when parameters exceed safety envelopes.
  - **Layer 2 MCP Tool Surface:** Exposes tools for AI agents: `read_obd_pid(pid_name)`, `scan_vehicle_dtcs()`, `clear_vehicle_dtcs(confirm=True)`, and `start_obd_telemetry_recording(channels, duration_s)`.

#### 3.14.8 Universal Radio Programmer, Codeplug Studio & Open Firmware Flasher (CHIRP-Compatible Memory Channel Editor, Vendor Translation Engine & Bootloader Flasher)
- **Universal Multi-Radio Codeplug Architecture:**
  - Modern, open declarative codeplug standard (`.maker-radio-codeplug.json`) unifying analog FM and digital (DMR, P25, NXDN, C4FM) memory channel configurations into a version-controlled, human-readable format.
  - Full channel parameter modeling: RX/TX frequencies, frequency offsets, duplex direction (`+`, `-`, `split`, `simplex`), power levels (Low, Mid, High, Turbo), bandwidth (12.5 kHz Narrow, 25 kHz Wide), tuning steps (2.5 kHz to 100 kHz), modulation mode, analog CTCSS sub-audible tones (67.0 Hz to 254.1 Hz), digital DCS squelch codes (normal & inverted), DMR Color Codes (0–15), Time Slots (1 or 2), Contact/Talkgroup ID bindings, scan list memberships, busy-channel lockout (BCLO), and 16-character alphanumeric channel tags.
- **Direct Hardware Cable Programming Engine:**
  - Integrated USB Serial programming bridge supporting all common USB-to-UART transceiver programming cables: FTDI FT232R, WCH CH340/CH341, Silicon Labs CP2102/CP2104, and Prolific PL2303.
  - Precise timing state machines for radio handshake sequences, custom baud rates, and pin toggling (DTR/RTS pulse sequencing) required to enter radio clone/read/write modes.
  - CHIRP-compatible memory image drivers (`.img`, `.dat`, `.csv`) and direct binary memory map serializers for amateur, commercial, and marine radios:
    - *Budget & Community Handhelds:* Baofeng (UV-5R, BF-F8HP, UV-82, UV-17 Pro, UV-21R), Quansheng (UV-K5, UV-K6, UV-5R Plus), Tidradio (TD-H3, TD-H8 via USB and BLE), Radtel (RT-890, RT-470), Retevis (RT85, RA685).
    - *Digital Mobile Radio (DMR) Handhelds & Mobiles:* AnyTone (AT-D878UV, D878UVII Plus, D578UV), TYT (MD-380, MD-390, MD-UV380/390), Retevis (RT3S, RT82), BTECH (DMR-6X2, UV-5X3).
    - *Japanese Big-Three Amateur Rigs:* Yaesu (FT-60R, FT-65R, FT-70D, FT-4XR, FTM-300D/400D/500D via SCU/CT serial adapters), Icom (IC-705, ID-51A, ID-52A, IC-2730A, IC-V80), Kenwood (TH-D72A, TH-D74A, TM-V71A).
- **Cross-Vendor Codeplug Migration & Normalization Engine:**
  - 1-click lossless conversion between incompatible vendor architectures: seamlessly translate an AnyTone DMR codeplug into an OpenRTX layout, a Baofeng memory channel list, or a Quansheng memory bank.
  - Frequency boundary and capability clamping: automatically detects target radio band limits (VHF 136–174 MHz, UHF 400–480 MHz, Airband AM 108–136 MHz) and warns if migrated channels exceed hardware capabilities.
  - **Online & Offline Repeater Directory Sync:**
    - Live import from RepeaterBook API, RadioReference, and RFinder with GPS coordinate filtering (queries repeaters within $R$ km of current bench or mobile GPS location).
    - Automated tone, offset, and callsign lookup; 1-click batch insertion into selected radio memory banks.
- **Hackable Radio Bootloader & Custom Firmware Studio:**
  - First-class flashing studio for hackable ARM Cortex-M0/M4 and Beken microcontroller radios (Quansheng UV-K5/K6/Plus):
    - Direct bootloader flash over standard serial cable: flash popular community open-source firmwares (Egzumer, IJV, Fagoci, OEFW) with 1 click.
    - In-app firmware modification studio: expand hardware reception limits (18 MHz to 1300 MHz wideband mod), calibrate battery voltage ADC reference tables, tune RSSI S-meter response curves, and customize boot-up screen graphics using an interactive 128x64 monochrome pixel canvas.
    - TYT OpenRTX firmware flasher with automated DFU recovery mode.

#### 3.14.9 Software Defined Radio (SDR) Lab, Real-Time Waterfall & Multi-Protocol Signal Demodulator/Decoder Suite (RTL-SDR, HackRF, Airspy, DMR, P25, APRS, ADS-B, Weather Satellites, SSTV, FT8, rtl_433)
- **Universal SDR Hardware Transport Layer:**
  - High-performance, zero-overhead Rust bindings for popular Software Defined Radio hardware:
    - *RTL-SDR (R820T/R828D v3/v4 & Blog v4):* 500 kHz to 1.76 GHz, up to 3.2 MSPS.
    - *Great Scott Gadgets HackRF One:* 1 MHz to 6 GHz half-duplex transceiver, up to 20 MSPS.
    - *Airspy (Mini, R2, HF+ Discovery):* High-dynamic-range VHF/UHF and HF receivers.
    - *Adalm-Pluto (PlutoSDR), LimeSDR & bladeRF:* Full-duplex transceivers via LibIIO and native USB.
    - *Remote Network SDR Streaming:* Connects to remote `rtl_tcp` servers and WebSDR instances over TCP for remote antenna site monitoring.
  - Hardware control: center frequency, sample rate, hardware LNA/VGA/mixer gain stages, bias-T active antenna power delivery, frequency PPM correction, and direct sampling Q-branch toggle for HF.
- **60/120fps WebGPU Spectrum & Waterfall Display:**
  - Hardware-accelerated spectral visualization rendering over 2,048 to 16,384 point FFTs computed via SIMD-accelerated Rust (`realfft` with AVX2/NEON) and WebGPU compute shaders.
  - Dynamic color palettes (Viridis, Magma, Turbo, Classic Monochrome Phosphor, Blue-Orange Thermal) with adjustable dynamic range floor (-140 dBm to 0 dBm), peak holding, waterfall speed control, and zoomable frequency ruler.
  - Interactive Band Plan Overlays: Highlights amateur bands (160m–70cm), aviation VHF, marine VHF, ISM (433/868/915 MHz), broadcast FM, and NOAA weather channels.
- **Comprehensive Signal Demodulation & Protocol Decoding Pipeline:**
  - **Analog Demodulators:** AM, Narrow FM (NFM), Wide FM (WFM with RDS/RBDS station metadata decoder), Upper Sideband (USB), Lower Sideband (LSB), and Continuous Wave (CW) with audio filter bandwidth drag handles.
  - **Digital Mobile Radio (DMR) & Public Safety Protocol Decoder:**
    - Decodes DMR Tier I & II (ETSI TS 102 361) 2-slot TDMA streams: extracts Color Code, Time Slot, Talkgroup ID, Source Radio ID, Call Type (Group/Private), and decodes open voice frames via embedded vocoder pipelines.
    - P25 Phase 1 (APCO Project 25): C4FM demodulation, NAC (Network Access Code) extraction, and talkgroup logging.
    - D-STAR (JARL) and Yaesu System Fusion (C4FM) header and callsign decoders.
  - **Aviation & Marine Telemetry:**
    - *ADS-B (1090 MHz Mode S):* Decodes aircraft transponder packets in real time; visualizes aircraft on an interactive polar radar screen and offline OpenStreetMap tile layer with flight callsign, altitude, groundspeed, squawk code, and trajectory vectors.
    - *AIS (Automatic Identification System, 161.975 / 162.025 MHz):* Decodes marine vessel navigation beacons, displaying vessel names, MMSI, ship types, speed over ground, and navigational status on maritime charts.
    - *ACARS & VDL Mode 2:* Decodes aircraft datalink text messages, meteorological reports, and flight plans.
  - **Weather Satellite & Space Downlink Decoders:**
    - *NOAA APT (Automatic Picture Transmission, 137.1 / 137.9125 MHz):* Real-time line-by-line AM demodulator with automated carrier lock, line synchronization, Doppler frequency compensation, and false-color cloud/thermal channel rendering directly into project build logs.
    - *Meteor-M2 LRPT (Low Rate Picture Transmission):* 72k/80k QPSK demodulator with Viterbi and Reed-Solomon forward error correction for high-resolution digital Earth imagery.
    - *ISS & Ham Slow Scan TV (SSTV):* Auto-syncing audio decoder supporting Scottie 1/2, Martin 1/2, Robot 36/72, and Wraase SC2 modes, rendering decoded imagery into notebook notes in real time.
  - **Ham Packet Radio, APRS & Weak Signal Modes:**
    - *APRS (Automatic Packet Reporting System):* 1200 baud Bell 202 AFSK and 9600 baud GFSK AX.25 packet decoder/encoder. Displays received station beacons, weather telemetry, and telemetry packets on an interactive map with bi-directional APRS-IS internet gateway bridging.
    - *FT8 / FT4 DSP Engine:* Co-processes 15-second / 7.5-second weak-signal digital frames with multi-candidate decoding down to -24 dB SNR; automatically populates station logbooks with callsigns and Maidenhead grid locators.
    - *CW Morse Code Decoder:* Adaptive audio peak filter with real-time speed tracking (5 to 50 WPM) and text transcription.
  - **Short-Range ISM RF Sniffer (Integrated `rtl_433` Decoders):**
    - Seamless interface to 200+ reverse-engineered ISM protocol decoders (433.92 MHz, 868 MHz, 915 MHz).
    - Sniffs wireless home weather stations (Acurite, Ambient Weather, Davis), TPMS automotive tire pressure sensors, wireless doorbells, smart electric/gas utility meters, and soil moisture sensors.
    - Raw pulse analyzer: displays digital OOK/ASK/FSK pulse train timings in an oscilloscope-style view for reverse-engineering unknown RF remotes.

#### 3.14.10 Off-Grid LoRa Mesh Radio Workbench (Meshtastic & Reticulum Network Stack)
- **Multi-Transport LoRa Hardware Bridge:**
  - High-speed communication with Meshtastic hardware devices via **USB Serial** (CP210x, CH9102, native USB CDC), **Bluetooth BLE** (using the §3.14.6 BLE engine), and **Wi-Fi / Ethernet TCP sockets**.
  - Supports all major maker LoRa platforms: ESP32 (Heltec WiFi LoRa 32 V2/V3, LilyGO T-Beam, T-Echo, T-Deck), Nordic nRF52840 (RAK Wireless RAK4631 WisBlock, Station G2), and Raspberry Pi RP2040 LoRa nodes across 433 MHz, 868 MHz, and 915 MHz bands.
- **Interactive Mesh Network Topology & Telemetry Cockpit:**
  - **Live Mesh Node Visualizer:** Dynamic force-directed graph illustrating real-time network topology, active repeaters, client nodes, hop counts, and RF link quality metrics (SNR, RSSI).
  - **Offline Vector Map GIS Overlay:** Plots GPS locations of discovered mesh nodes with battery percentage pills, altitude, and telemetry history on cached offline OpenStreetMap vector tiles.
  - **Encrypted Messaging Console:** Tabbed chat terminal for public broadcast channels (Primary `#LongFast`) and 256-bit AES encrypted private group/direct channels. Shows transmission status, packet ACK confirmations, and visual route traceroute diagrams (`Hop 1 -> Hop 2 -> Destination`).
  - **Node Configuration Studio:** Read and write complete device configurations over the air or wire: radio frequency, channel names, preshared keys (PSK), transmit power (dBm), hop limits, telemetry broadcast intervals, and deep-sleep duty cycles.
- **Reticulum Network Stack (RNS) Lab Node:**
  - Integrated client interface for Reticulum—the cryptography-first, nomadic, peer-to-peer networking stack designed for off-grid communications.
  - Enables local Maker's Notebook instances to route markdown documents, codeplugs, and build notes across multi-hop LoRa, packet radio, and ad-hoc Wi-Fi networks with zero IP configuration.

#### 3.14.11 RF Test Bench & Vector Network Analyzer Bridge (NanoVNA & TinySA)
- **NanoVNA Vector Network Analyzer (VNA) Engine:**
  - Direct USB Serial interface to popular open-hardware VNAs: NanoVNA-H, NanoVNA-H4, NanoVNA V2 (S-A-A-2), LiteVNA 64, and LibreVNA (50 kHz to 6 GHz+).
  - Multi-trace real-time sweep visualizer:
    - *S11 Reflection Measurements:* Return loss (dB), Voltage Standing Wave Ratio (VSWR curve with customizable 1.5:1 and 2.0:1 threshold lines), and reflection phase.
    - *S21 Transmission Measurements:* Filter insertion loss, amplifier gain, and stopband attenuation curves.
  - **Interactive Smith Chart Display:**
    - Real-time rendering of complex impedance plane ($R + jX$) with zoom and marker tracking.
    - Visual markers detailing series resistance, reactance, equivalent series capacitance ($C_s$) or inductance ($L_s$), and $Q$ factor at the cursor frequency.
  - **RF Design & Antenna Tuning Workbench:**
    - *Resonant Frequency Tracker:* Automatically detects minima in the VSWR curve and displays antenna center frequency and usable bandwidth.
    - *Automated $L/C$ Matching Network Synthesizer:* Given a measured complex impedance at frequency $f_0$, automatically calculates the required $L$-match, $\pi$-match, or $T$-match inductor and capacitor values to match the load to $50\,\Omega$.
    - *Time Domain Reflectometry (TDR) Cable Fault Locator:* Uses inverse FFT (IFFT) of S11 data to calculate precise physical cable length, locate coax discontinuities (pinched cables, open terminations, shorted connectors), and calculate cable velocity factor ($V_f$).
  - **Touchstone File Support:** 1-click import and export of industry-standard `.s1p` (1-port) and `.s2p` (2-port) Touchstone files; directly embed RF sweeps into project notes via `@rf-sweep("antenna.s1p")`.
- **TinySA Spectrum Analyzer Bridge:**
  - High-speed USB interface to TinySA and TinySA Ultra (100 kHz to 6 GHz).
  - Real-time RF spectrum sweeps with configurable RBW (Resolution Bandwidth), video averaging, and peak detection markers.
  - Lab verification tools: harmonic distortion analyzer (measures 2nd and 3rd harmonic suppression of transmitter low-pass filters), spurious emission compliance checks, and RF field strength survey logging.

#### 3.14.12 Ham Radio Transceiver Rig Control (Hamlib CAT), Satellite Orbit Pass Tracker & Space Weather Logbook
- **Universal Transceiver CAT Control (Hamlib Integration):**
  - Integrated client for `hamlib` (`rigctl` protocol over USB Serial or TCP port 4532), supporting 400+ amateur transceivers (Icom, Yaesu, Kenwood, Elecraft, Xiegu, FlexRadio, Ten-Tec).
  - Interactive Ribbon Rig Bar: VFO A/B frequency control with smooth mouse-wheel tuning, mode selector (USB, LSB, CW, AM, FM, RTTY, DATA), IF filter bandwidth slider, AGC mode, and RF power adjustment.
  - Hardware PTT (Push-to-Talk) control with failsafe software watchdog (automatically releases PTT if communication drops, preventing transmitter burn-out).
  - Split operation & memory channel synchronization: 1-click push of memory channels from the Codeplug Studio directly into active transceiver VFOs.
- **Orbiting Satellite Pass Tracker & Antenna Rotor Automation:**
  - High-precision SGP4/SDP4 satellite orbit propagator predicting real-time passes of Amateur Radio satellites (ISS, AO-91, SO-50, PO-101, RS-44, IO-86) and weather satellites (NOAA 15/18/19, Meteor-M2).
  - Interactive Polar Radar Horizon Plot: Displays azimuth, elevation, range, next AOS (Acquisition of Signal), and LOS (Loss of Signal) times.
  - **Dynamic Doppler Shift VFO Correction:** Automatically tunes transceiver and SDR RX and TX frequencies in real time according to calculated relative velocity.
  - **Automated Antenna Rotor Control:** Interfaces with antenna rotators using Yaesu GS-232, Easycomm, SPID, and DCU-1 protocols over serial/TCP to steer azimuth/elevation antennas during satellite passes.
- **Amateur Station Logbook & Space Weather Telemetry:**
  - Full-featured ADIF 3.x (Amateur Data Interchange Format) logbook: record contacts with callsign, band, mode, signal report (RST), and Maidenhead grid locator with automated great-circle distance and beam heading calculations.
  - Online callsign lookup via QRZ.com XML and HamQTH databases; offline country/prefix lookup via cty.dat.
  - **Live Space Weather & Ionospheric Propagation Widget:**
    - Real-time display of Solar Flux Index (SFI), Sunspot Number (SSN), planetary A-index, and K-index geomagnetic disturbance levels sourced from NOAA SWPC (Space Weather Prediction Center).
    - Maximum Usable Frequency (MUF) propagation predictions for HF bands based on current solar indices.

#### 3.14.13 Audio & Baseband RF Signal Inspector, Offline Decoder & I/Q Recording Forensics (WAV/FLAC Audio Demodulation, SSTV, APRS, NOAA APT, SigMF, and I/Q Playback Engine)
- **Universal Audio & RF Recording Ingest Pipeline:**
  - Import, playback, and analysis of all standard audio and baseband recording formats without external transcoding tools:
    - *Standard Audio Containers:* `.wav` (PCM 8/16/24/32-bit integer, 32/64-bit IEEE float; mono, stereo, multi-channel), `.flac` (lossless), `.ogg` (Vorbis & Opus), `.mp3`, `.m4a` / `.aac`, and raw headerless PCM byte streams.
    - *Stereo I/Q WAV SDR Recordings:* Standard SDR recordings (SDR#, GQRX, HDSDR, WebSDR) where Channel 0 = In-phase (I) and Channel 1 = Quadrature (Q) centered at specified baseband sample rates (e.g. 48 kHz, 96 kHz, 192 kHz, 1.024 MSPS, 2.048 MSPS).
    - *SigMF (Signal Metadata Format):* Native support for open standard `.sigmf-data` (binary I/Q payload) and `.sigmf-meta` (JSON schema containing RF center frequency, sample rate, hardware author, capture timestamp, and geolocation).
    - *Raw Binary SDR Baseband Dumps:* RTL-SDR 8-bit unsigned (`u8`), HackRF 8-bit signed (`i8`), Airspy/LimeSDR 16-bit signed (`i16`), and 32-bit floating point complex (`c64`) captures.
- **Audio-Frequency RF Signal Analysis & Waveform Oscilloscope:**
  - High-precision time-domain waveform scrubber with millisecond cursor deltas, zoom-to-individual-samples, zero-crossing frequency estimation, DC offset removal, and peak/RMS envelope level meters.
  - Interactive Audio Spectrogram (0 Hz to 24/48/96/192 kHz) with configurable FFT window sizes (256 to 16,384 points), selectable windowing functions (Blackman-Harris, Hann, Flat-Top, Kaiser), audio dynamic range gain/floor sliders (-120 dB to 0 dB), and draggable harmonic cursor combs.
  - Variable bandpass audio filtering: interactive high-pass and low-pass drag handles on the spectrogram to isolate noisy signals prior to feeding decoders.
- **Offline Audio Signal Demodulator & Telemetry Decoder Suite:**
  - **Sub-Audible Squelch & Selective Calling Tone Analysis:**
    - *CTCSS Detector:* Continuously scans audio recordings for standard EIA continuous tone-coded squelch frequencies (67.0 Hz to 254.1 Hz); highlights active tone with sub-Hertz accuracy and instantaneous tone-burst transitions.
    - *DCS Digital Squelch Decoder:* Decodes 23-bit Golay encoded digital coded squelch octal codes (e.g. `D023N`, `D731I`) with automatic polarity inversion detection.
    - *DTMF & Selective Calling (Selcall) Forensics:* Decodes Dual-Tone Multi-Frequency touch tones with millisecond timestamped dialing logs; decodes European and US Selcall bursts (CCIR, ZVEI 1/2/3, EEA, EIA, Euro) with caller ID identification.
  - **Telemetry, Packet Radio & Digital Mode Decoders:**
    - *APRS / AX.25 Audio Decoder:* Decodes 1200 baud Bell 202 AFSK audio packets directly from imported audio WAVs; plots sender GPS beacons, weather telemetry charts, and packet routes on the offline map.
    - *Slow Scan Television (SSTV) Demodulator:* Decodes Scottie (1, 2), Martin (1, 2), Robot (36, 72), and Wraase SC2 audio recordings; real-time slant correction; outputs clean PNG/JPEG images directly into lab notes.
    - *NOAA APT Weather Satellite Audio Processor:* Processes recorded 137 MHz AM satellite pass audio WAVs; performs automated 2400 Hz subcarrier synchronization, Doppler compensation, and dual-channel (Visible + Infrared) false-color Earth image generation directly into `build_log.md`.
    - *Morse Code (CW) Audio Transcriber:* Audio bandpass tracking filter with adaptive thresholding; transcribes Morse code audio into text with speed tracking (WPM) and tone pitch readouts.
    - *Weak-Signal Digital Modes (FT8, FT4, JS8Call, RTTY, PSK31):* Decodes recorded HF receiver audio passbands down to negative SNR levels; extracts callsigns, signal reports, and grid squares.
    - *POCSAG & FLEX Pager Audio Decoders:* Decodes numeric and alphanumeric pager dispatches from unfiltered discriminator audio recordings (512, 1200, 2400 bps).
- **I/Q Baseband Signal Playback & Advanced RF Forensics:**
  - **Virtual SDR Playback Engine:**
    - Plays back recorded I/Q files through the §3.14.9 SDR processing pipeline: scrub forward/backward, loop sections, adjust playback speed (0.1× to 2.0×), and tune the virtual VFO across the recorded RF bandwidth.
    - Live demodulation of recorded signals (AM, NFM, WFM, USB, LSB, DMR, P25, ADS-B) as if receiving over the air.
  - **Advanced RF Forensics Tools:**
    - *Interactive I/Q Constellation Diagram:* High-speed WebGPU scatter plot of In-phase vs Quadrature components; visualizes phase-shift keying (BPSK, QPSK, 8-PSK), QAM, and FSK states with EVM (Error Vector Magnitude) calculation.
    - *Occupied Bandwidth (OBW) & Power Spectral Density (PSD):* Precise measurement of 99% occupied bandwidth, -3dB/-20dB signal widths, and channel power.
    - *Frequency Deviation Meter:* Measures peak and RMS frequency deviation for FM/FSK transmitters to verify legal compliance and transmitter alignment.
    - *Bit Slicer & Digital Symbol Extraction:* Demodulates digital FSK/ASK signals into raw bitstreams (`01101...`), with packet preamble hunt and CRC check.

---

### 3.15 Material & Stockroom Inventory Engine (Gridfinity, InvenTree & Automation Webhooks)

#### 3.15.1 Digital Component, Fastener & Material Stockroom
- **Centralized Embedded Stock Database (`inventory.db`):** High-speed SQLite-backed stockroom engine with sub-millisecond query latency, supporting up to 100,000 SKUs without UI hitching.
- **Fastener & Hardware Catalog:** Metric and Imperial specifications (M1.6 to M8 socket head cap screws, button heads, countersunk, hex nuts, nylon lock nuts, brass heat-set inserts, standoffs, washers, O-rings, ball bearings) with thread pitch, length, material (304/316 SS, black oxide, titanium), drive type (hex, Torx), and stock bin mappings.
- **Semiconductor & IC Catalog:** Microcontrollers, ICs, discrete semiconductors (diodes, MOSFETs, BJTs), passives (resistors, capacitors, inductors), sensors, and breakout modules with footprint package types (`0402`, `0603`, `0805`, `SOIC-8`, `QFN-32`, `BGA`), voltage ratings, power dissipation, tolerances, and pin counts.
- **Raw Fabrication Materials:** Sheet metal stock, aluminum extrusions (2020, 2040 V-slot/T-slot), linear rods, acrylic sheets, silicone, and heat-shrink tubing categorized by dimensions and material grade.

#### 3.15.2 Component Parametrics, Footprint Modeling & Equivalent Part Suggester
- **Deep Parametric Search & Filtering:** Filter passives and semiconductors by exact engineering tolerances (e.g., `10uF 0805 X7R >=25V 10%`), dielectric characteristics, operating temperature ranges (-40°C to +125°C), ESR, and slew rate.
- **Pinout-Compatible & Drop-In Replacement Suggester:** Automatic algorithmic cross-referencing for out-of-stock or obsolete components. Analyzes pinouts, package footprints, and parametric thresholds to propose verified pin-compatible alternatives (e.g., suggesting AP2112K-3.3 for XC6206, or AMS1117 variants, pin-compatible op-amps, and substitute MOSFETs with lower \(R_{DS(on)}\)).
- **Component Lifecycle Tracking:** Flags parts marked *Active*, *Not Recommended for New Designs (NRND)*, *End of Life (EOL)*, or *Obsolete* using distributor data feeds to prevent designing unmanufacturable revisions.

#### 3.15.3 Dynamic Project BOM Engine, Kit Buildability & Cost Optimization
- **Markdown-Native BOM Linking:** Link inventory items directly into markdown project notes using `@part-sku(M3-12-SHCS)` or `@part-sku(ESP32-S3-WROOM-1)` with live hover cards showing stock on hand, bin location, and datasheet link.
- **Hierarchical & Multi-Variant BOM Architecture:** Supports sub-assemblies (e.g., `BOM/Core-PCB`, `BOM/Gantry-Mechanics`, `BOM/Enclosure`) and variant tags (e.g., `Variant: Standard (Wi-Fi)` vs `Variant: Pro (Cellular + GNSS)`).
- **"Kit Buildability" Calculator & Shortage Forecaster:** Instant calculation of how many complete project units can be built given current on-hand inventory (e.g., *"Current stock allows building 4 units; bottleneck: 8x M3x12 screws and 2x RP2040 required to build target batch of 10"*).
- **Stock Allocation, Quarantine & Reservation Workflow:** Automatically reserves stock when a project moves into `Prototyping`, moves parts into `Staged/Quarantined` status during assembly, and commits permanent stock deduction when marked `Built`.
- **Batch Cost Optimization & Volume Discount Modeling:** Aggregates project BOMs to compute prototype unit costs, extended volume pricing tiers (1, 10, 100, 1,000 units), and consolidated purchase orders.

#### 3.15.4 Distributor Barcode Ingest, Invoice Parsing & Market Intelligence
- **High-Density 2D DataMatrix (ECC200) & QR Barcode Decoder:** 1-scan receiving for distributor bags from DigiKey, Mouser, LCSC, Arrow, and Element14. Automatically parses Manufacturer Part Number (MPN), internal SKU, quantity, date code, lot code, and customer PO number from the raw 2D barcode string into `inventory.db` with zero manual typing.
- **Distributor Order & Invoice Ingest:** Import packing slips, order CSVs, or forward order confirmation emails to automatically check in delivered parts and update stock quantities.
- **Live Market Availability & Pricing Feeds (Octopart / Nexar / FindChips Integration):** Queries real-time stock levels, factory lead times, minimum order quantities (MOQ), and volume pricing across worldwide distributors.
- **Smart Distributor Cart Bundler:** 1-click generation of optimized distributor shopping carts (e.g., splits a 50-line BOM into lowest-total-cost orders across Mouser, DigiKey, and LCSC, factoring in shipping thresholds).

#### 3.15.5 Physical Bin Indexer, Gridfinity Ecosystem & Visual Pick-to-Light
- **Hierarchical Workshop Storage Tree:** Maps physical storage across the lab:
  - `Room/Lab -> Rack/Cabinet -> Drawer 03 -> Baseplate (5x4) -> Bin C2 (1x2)`
  - Supports ESD-safe component drawers, reel racks, mobile field cases, and chemical storage.
- **Open 42mm Gridfinity Standard Engine:** First-class modeling of Gridfinity baseplates, standard bin heights (1U to 6U), divided compartments (e.g., 1x2 bin with 4 internal cups), and weighted baseplates.
- **Visual "Pick-to-Light" & "Put-to-Light" LED Hardware Bridge:**
  - Network/Serial bridge to addressable RGB LED strips (WLED, WS2812B, SK6812) installed along drawer racks or Gridfinity baseplates.
  - When picking a project BOM, the exact bin lights up green; when putting away scanned inventory, the bin pulses cyan; out-of-stock bins flash red.
- **Automated Label Tape & Snap-In 3D Label Generator:** Generates 12mm/18mm/24mm printable label tape layouts (Brother P-Touch, Dymo) and snap-in dual-color 3D printable labels (`gflabel`) with bold human-readable part names, specs, pinouts, and high-density 2D DataMatrix codes.

#### 3.15.6 SMD Cut-Tape Calculator, Feeder Mapping & USB Counting Scale Bridge
- **SMD Cut-Tape Length-to-Quantity Estimator:** Built-in vision and ruler calculator converting physical strip lengths of 0402, 0603, 0805, 1206 reels into exact component counts based on standard tape pitch (2mm pitch for 0402/0201, 4mm pitch for 0603+).
- **USB Precision Counting Scale Bridge:** Connects to digital bench scales via USB CDC/HID serial with automatic piece-weight tare calibration: place 10 sample screws to calibrate, dump the full bag, and instantly record the total quantity in the database.
- **Pick-and-Place (PnP) Feeder Mapping:** Maps stockroom reels and cut-tape strips directly to OpenPnP feeder slots (`Feeder 04: 100nF 0402`), ensuring feeder setups reflect verified shelf inventory.

#### 3.15.7 Consumables, MSL Moisture Tracking & Chemical Shelf-Life
- **Chemical Shelf-Life & Expiration Timers:** Monitors expiration dates for solder pastes, flux pens, two-part epoxy resins, conformal coatings, cyanoacrylate, and thermal grease.
- **JEDEC J-STD-033 Moisture-Sensitivity Level (MSL) Tracker:** Tracks floor-life exposure timers for MSL 2, 3, 4, 5a components once sealed barrier bags are opened.
- **Baking Cycle & Dry-Cabinet Telemetry:** Logs desiccant baking cycles (temperature, hours) and integrates with dry-cabinet BLE/MQTT humidity sensors to verify safe storage conditions (<5% RH).

#### 3.15.8 Advanced Filament & Resin Spool Lifecycle (RFID/NFC, AMS/MMU Sync & Spoolman)
- **Passive & Active Spool Management:** Tracks material type (PLA, PETG, TPU, ABS, ASA, CF-Nylon, Resin), brand, color hex code, initial weight (grams), remaining weight, and spool tare weight.
- **NFC / RFID Tag Reading & Writing:** Reads and writes NFC/RFID tags (NTAG213, NTAG215, Bambu RFID, OpenSpool standard) via USB desktop NFC readers or mobile phone NFC, immediately identifying a spool upon tap.
- **Multi-Material System Sync (Bambu AMS, Prusa MMU3, Voron ERCF):** Automatically maps stockroom spools to physical multi-material slots, updating spool status and color in the slicer and printer telemetry bar.
- **Spoolman Native Integration & Auto-Deduction:** Bidirectional sync with self-hosted Spoolman servers; automatically decrements exact extruded filament grams from the active spool upon receiving print completion events (`on_print_finish`).

#### 3.15.9 Inbound & Outbound Webhooks, REST/WebSocket API & Automation Integration
- **Outbound Event Webhooks (Signed HMAC-SHA256):**
  - Dispatches secure outbound HTTP POST webhook payloads to external endpoints (Home Assistant, Discord, Slack, n8n, Node-RED, custom web servers) with configurable retry backoff and HMAC-SHA256 signature verification.
  - Webhook Trigger Events:
    - `inventory.stock_changed`: Triggered on any manual or automated quantity mutation.
    - `inventory.low_stock_alert`: Fired when a part falls below its configured minimum reorder threshold.
    - `inventory.bom_reserved`: Emitted when a project reserves or unreserves parts.
    - `inventory.part_scanned`: Fired on physical barcode/QR/NFC scan at the bench.
    - `inventory.spool_depleted`: Fired when a filament spool reaches <50g remaining.
- **Inbound Receiving Webhooks:**
  - Built-in local HTTP webhook listener allowing external systems (warehouse barcode scanners, distributor shipping notifications, InvenTree webhooks, ERP systems) to inject stock updates directly into Maker's Notebook.
- **Real-Time WebSocket & REST Telemetry API:**
  - Exposes an embedded local REST API and WebSocket stream (`ws://127.0.0.1:7130/api/v1/inventory/stream`) for external bench tablets, mobile scanners, and Pick-to-Light controllers to subscribe to real-time inventory events with sub-millisecond propagation.

#### 3.15.10 Cycle Counting Audit, Scrap/Failure Rate Analytics & Ecosystem Sync (InvenTree / PartKeepr)
- **Blind Cycle Counting Audits:** Mobile-optimized audit mode where technicians scan physical bins and enter verified counts without seeing recorded quantities, auto-generating discrepancy reconciliation reports.
- **Prototyping Scrap & "Magic Smoke" Failure Logging:** Logs parts damaged during assembly, rework, soldering bridge errors, or high-voltage overstress tests. Computes component yield rates and prototype defect cost analytics.
- **Bi-Directional InvenTree REST API Sync:** Full two-way synchronization with self-hosted InvenTree servers (categories, parts, stock items, locations, supplier parts), supporting offline staging with automated delta sync when reconnected.
- **PartKeepr Legacy Importer & Portable JSON/CSV Data Hub:** 1-click database migration from legacy PartKeepr installations, alongside automated periodic JSON/CSV stockroom snapshots for transparent git-versioned inventory backups.

#### 3.15.11 Inventory Plugin Adapters & Custom Driver Extensions
- **Modular Distributor Integration Plugins:** Sandboxed plugin interface allowing users and third parties to create custom distributor sourcing and pricing adapters for regional or specialized suppliers (e.g., JLCPCB Parts Library, PCBWay, RS Components, TME, Farnell, SOS Electronic, Reichelt) with automated order cart injection.
- **Custom Hardware Storage & Automated Bins:** Hardware driver plugins for automated vertical carousels, motorized drawer locks, automated smart pick-to-light controllers, and long-range UHF RFID inventory gates.
- **Enterprise ERP & Asset Trackers:** Extension plugins syncing stockroom data with Odoo, ERPNext, SAP, NetSuite, and Snipe-IT.
- **Custom Label Engine Plugins:** Thermal label printer plugins supporting direct native wire protocols: Zebra ZPL II, TSC TSPL/TSPL2, ESC/POS, and Brother b-PAC.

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
- **Automated Visual Build Logs (`on_print_finish` Snapshot Capture):**
  - When Moonraker, OctoPrint, or Bambu Lab emits a print completion event, Maker's Notebook automatically queries the printer's webcam endpoint (`GET /webcam/?action=snapshot`).
  - Downloads the high-resolution photo of the finished part on the build plate to `assets/prints/`.
  - Automatically appends a structured entry into `docs/build_log.md` containing the timestamp, total print duration, layer count, sliced file name, and embedded photo.
- **Spool Inventory Auto-Deduction (Spoolman Integration):**
  - Slicers embed exact filament usage metadata (`filament used [g]`) into the G-code header.
  - When the print finishes, Maker's Notebook captures the extruded weight and automatically decrements the remaining grams from the corresponding spool in the Material Stockroom (§3.15), keeping physical inventory synchronized with zero manual entry.
- **Klipper Remote Lab Configuration & MCU Toolhead Flashing:**
  - In-place editing of `printer.cfg`, macros, and `moonraker.conf` over SFTP/SSH directly in CodeMirror 6 with Klipper syntax highlighting and automated `RESTART` / `FIRMWARE_RESTART` macros.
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
- **Deterministic Hard Logic Execution Model (Hard Logic First):**
  - **Deterministic Hard Logic Nodes (Layer 1):** Execute synchronously or over asynchronous Tokio event channels in pure Rust / WASM / JavaScript. Latency is predictable (<100 microseconds per node hop). Nodes evaluate strict logic (e.g., boolean gates, regex pattern matching, deadband filters, range clamps, formula evaluation, database lookups). These run with 100% determinism on every trigger with zero dependency on AI.
  - **AI Agent Nodes (Layer 3 Tool-Wielding Consumers):** Visually distinguished with an AI badge and border color. AI nodes are asynchronous and non-blocking; they never execute core logic directly. Instead, when an AI node fires, it is passed a structured JSON context and given access to specific declared Layer 2 tools (e.g., `app.inventory.get_stock`, `app.serial.write`) to formulate a plan or generate an output.
  - **Hard Logic Guards & Physical Interlocks:** Wires routed to hardware outputs or state-mutating actions pass through hard-logic guard nodes (e.g., rate limiters, confirmation latches, and clamp filters) that enforce safety invariants regardless of what an AI agent produces.

#### 3.18.2 Universal Event Bus & Deep Trigger Matrix
The program-wide event bus hooks into every lifecycle event in Maker's Notebook:

```
┌───────────────────┬────────────────────────┬─────────────────────┬─────────────────────────────┬───────────────────────┐
│ FILE & WORKSPACE  │ HARDWARE & SERIAL      │ FABRICATION & PRINT │ INVENTORY & STOCKROOM       │ APPLICATION & TIMERS  │
│ • on_file_save    │ • on_serial_data       │ • on_print_start    │ • on_inventory_stock_change │ • on_window_focus     │
│ • on_file_edit    │ • on_serial_regex      │ • on_print_layer    │ • on_inventory_low_stock    │ • on_window_blur      │
│ • on_file_open    │ • on_serial_connect    │ • on_print_finish   │ • on_inventory_part_scan    │ • on_desktop_switch   │
│ • on_vcs_commit   │ • on_serial_disconnect │ • on_print_error    │ • on_inventory_spool_deduct │ • on_app_idle_timeout │
│ • on_vcs_conflict │ • on_scpi_response     │ • on_cad_recompile  │ • on_inventory_bom_reserve  │ • cron_interval_timer │
└───────────────────┴────────────────────────┴─────────────────────┴─────────────────────────────┴───────────────────────┘
```

**Canonical topic registry.** These names are the only ones used across both roadmap files and the Event Bus (built in Phase 1, consumers added per phase): `on_file_create|open|edit|save|close|delete`, `on_window_focus|blur`, `on_column_focus`, `on_desktop_switch`, `on_app_idle_timeout`, `on_serial_data|regex|connect|disconnect`, `on_scpi_response`, `on_mqtt_topic_receive`, `on_ble_advertisement`, `on_ble_value`, `on_thermal_alarm`, `on_print_start|layer|pause|finish|error`, `on_bed_temp_reached`, `on_cad_recompile`, `on_compile_start|success|error`, `on_flash_success|fail`, `on_vcs_commit|push|branch_switch|tag|conflict`, `on_transfer_complete|fail`, `on_inventory_stock_change`, `on_inventory_low_stock`, `on_inventory_part_scan`, `on_inventory_spool_deduct`, `on_inventory_bom_reserve`, `on_webhook_receive` (local inbound webhooks), plus timers, cron, outbound webhooks, and global shortcuts.

#### 3.18.3 Comprehensive Notebook Automation API
Visual flows and automation scripts can invoke any internal functionality through the Automation API:
- `app.ribbon.focus_column(index_or_id)`
- `app.workspace.switch_desktop(desktop_number)`
- `app.notes.create_or_append(path, content)`
- `app.cad.recompute_and_export(scad_path, output_stl)`
- `app.printer.rerun_calibration(printer_id, project_asset_path, auto_start)` — limited to pre-sliced, verified calibration assets from the project, consistent with the slicer boundary in §3.8.1 (new prints are dispatched by the user's slicer)
- `app.serial.send_bytes(port, payload)`
- `app.ai.execute_prompt(prompt, engine)`
- `app.inventory.get_stock(sku)`
- `app.inventory.adjust_stock(sku, delta, reason)`
- `app.inventory.reserve_bom(project_path)`
- `app.inventory.trigger_pick_to_light(sku_or_bin_id, color_rgb)`
- `app.inventory.dispatch_webhook(endpoint_id, payload)`

#### 3.18.3a Automation Security Model
- **Capability permissions:** Every flow, notebook cell, and imported recipe declares capabilities (`fs.read`, `fs.write`, `net`, `shell`, `serial.write`, `power.set`, `printer.rerun`, `ai`, `inventory.read`, `inventory.write`). The user approves them on first run; imported community flows start with none granted.
- **Sandboxed execution:** Interpreter nodes run in separate processes/WASM sandboxes with no ambient filesystem or network access beyond granted capabilities.
- **Local webhook listener:** Off by default, binds to loopback only, requires a per-flow secret token, and is rate-limited.
- **Hardware-affecting capabilities** (`serial.write`, `power.set`) additionally honour the per-device safety profiles from §3.13.2.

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
  - Supports extracting individual files, adding files into existing archives, and repacking with high-ratio Zstandard compression. `.rar` is **read-only** (proprietary format); repack to `.zip`, `.7z`, or `.tar.zst` to modify (§2.5 R12).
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

#### 3.19.3 Universal Tree-Sitter & CodeMirror 6 Syntax Highlighting (100+ Languages)
- Universal syntax highlighting powered by Tree-Sitter grammars and CodeMirror 6:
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
- **Zero Global Contamination:** A drone autopilot project can run `cargo` (Rust embedded) targeting `thumbv7em-none-eabihf` with an offline local `qwen-2.5-coder-7b` model and strict response vaulting, while a separate 3D printed mechanical bracket project runs with `toolchain: "none"`, OpenSCAD Manifold, and a cloud reasoning-tier model from the registry.
- **Portability & Version Control:** The configuration file is pure JSON, designed to be checked into version control so team members and build machines share identical compiler and hardware definitions.

#### 3.20.2 Granular AI Model Selection & Privacy Policy Matrix
Configure active AI models and strict privacy boundaries per project:
- **`ai.autocomplete_model`:** Active model for inline ghost-text completions:
  - Options: Local models (`local:qwen-2.5-coder-0.5b`, `local:qwen-2.5-coder-1.5b`, `local:deepseek-coder-1.3b`, `local:custom-gguf`), Cloud models (`cloud:<provider>/<model-id>` or a registry tier such as `registry:fast`; see §3.13.5), or `disabled`.
  - Configurable max generation tokens (default 32) and temperature (default 0.1).
- **`ai.chat_model`:** Primary reasoning model for the side-panel chat hub and multi-file refactoring:
  - Options: `cloud:<provider>/<model-id>`, a registry tier (`registry:reasoning`, `registry:long-context`), or `local:<gguf-name>` for installed local weights. Model IDs are resolved through the model registry so they can be updated without a release.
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
    - Custom regex patterns to extract error lines, file paths, and column numbers for inline CodeMirror 6 error gutters.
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

### 3.21 Extensible Plugin Architecture, AI-Augmented Plugin Development Studio & Hardened Security Sandbox

#### 3.21.1 Dual-Tier Sandboxed Execution Runtimes (Wasmtime & Isolated QuickJS)
- **Zero Ambient System Access:** Plugins run entirely within sandboxed virtual runtimes. Third-party extensions have zero direct access to the host operating system, raw POSIX/Win32 APIs, native file system root, or system memory.
- **Tier 1: WebAssembly (WASI / Wasmtime Core):** High-performance compiled plugins (written in Rust, C/C++, Zig, Go) execute inside a deterministic WebAssembly runtime powered by Wasmtime on desktop and native browser WASM in web/mobile environments. Provides near-native compute speeds for signal decoders, 3D mesh algorithms, and real-time serial parsing without risking native memory corruption or arbitrary code execution.
- **Tier 2: Isolated Lightweight QuickJS Sandbox:** High-level UI widgets, dashboard panels, and template helper plugins execute inside an isolated QuickJS instance with all dangerous ECMAScript features disabled (`eval`, `Function()` constructor, Web Workers, dynamic module imports, and shared memory buffers are strictly stripped).
- **Structured IPC Message Passing:** All communication between plugins and the Maker's Notebook host core transits across typed, serialized IPC channels with schema validation. Plugins never hold raw object references to application internals.

#### 3.21.2 Zero-Trust Capability Security Architecture & Hardware Safety Interlocks
- **Explicit Capability Declaration (`plugin.json`):** Plugins cannot invoke any host feature without explicitly declaring required capabilities in their manifest. Ambient permissions are denied by default.
  - `cap:inventory.read`: Query stockroom parts, BOM lists, and bin locations.
  - `cap:inventory.write`: Mutate quantities, allocate stock, and log transactions.
  - `cap:serial.read` / `cap:serial.write`: Access connected USB/UART serial streams.
  - `cap:scpi`: Communicate with bench instruments.
  - `cap:net.domains`: HTTP/WebSocket access strictly locked to a manifest-declared array of explicit domains (e.g. `["api.jlcpcb.com", "api.mouser.com"]`). Wildcard `*` domains require elevated user approval.
  - `cap:fs.project_only`: Sandboxed read/write access limited exclusively to the active project folder. Access to system paths, `~/.ssh`, `~/.aws`, `.env`, and credential vaults is cryptographically and path-enforced impossible.
  - `cap:ui.ribbon` / `cap:ui.dashboard`: Render custom columns or card tiles.
- **Hardware Interlock Clamps:** When a plugin requests `cap:serial.write` or `cap:scpi`, it is strictly subordinated to the Hardware Safety Profiles (§3.13.2). Voltage and current limits configured by the maker cannot be overridden by plugin code, and the emergency hardware stop button instantly severs plugin communication.
- **Interactive Permission Approval Modal:** On installation or capability escalation, makers receive an Android/iOS-style granular permission modal displaying exactly what each plugin can access, with the ability to grant or revoke individual capabilities.

#### 3.21.3 Pre-Install Source Code Inspector, Action Reality Check & Automated Static Security Scanner
- **Interactive Pre-Install Source Code & Disassembly Viewer:**
  - Before any plugin is installed, enabled, or executed, makers can inspect the complete contents of the `.maker-plugin` package in a dedicated, read-only security inspection drawer:
    - **Script / UI Plugins:** Syntax-highlighted Tree-Sitter / CodeMirror 6 viewer for all TypeScript, JavaScript, HTML, CSS, JSON schemas, and markdown documentation files.
    - **Compiled WebAssembly Plugins:** Automated live disassembly of WASM binaries into standard WebAssembly Text format (`.wat`), complete with an interactive symbol table inspector displaying all exported functions, global variables, and imported WASI host functions.
    - **Source Map & Origin Cross-Probing:** If the package bundles developer source maps or source archives, makers can view the original Rust, C/C++, or Zig source code side-by-side with the compiled WASM disassembly.
    - **Package File Tree & Asset Inspector:** Complete tree view of every bundled file, image, icon, and license, with SHA-256 hashes and file size audits.
- **Action & Event Hook Reality Check (Declared vs. Actual Code Paths):**
  - **Dynamic Action Manifest:** Automatically scans the plugin codebase and extracts an interactive table of every registered action, event listener, and API call:
    - Registered Event Bus hooks (`on_file_save`, `on_serial_data`, `on_print_finish`, `on_inventory_stock_change`).
    - Automation API methods invoked (`app.inventory.adjust_stock`, `app.serial.write`, `app.cad.recompile`).
    - UI ribbon mount points and dashboard tile identifiers.
    - Outbound network requests and target domain destinations.
  - **Code Path Cross-Referencing:** Clicking any declared action or capability jumps directly to the line of source code or `.wat` instruction where that interaction is constructed.
  - **Capability Mismatch & Over-Permission Detection:**
    - Flags *unused capabilities* (e.g., manifest requests `cap:serial.write` but no serial code exists) to eliminate excessive privileges.
    - Flags *undeclared API attempts* (e.g., code attempts to call an inventory API without declaring `cap:inventory.read`), warning the user that these calls will be blocked and rejected by the sandbox runtime.
- **Pre-Install Static Security Auditing Pipeline:**
  - **Bytecode & WASM Disassembly Audit:** Disassembles WASM binaries to scan for forbidden WASI imports (e.g., raw sockets, process spawning, unmapped memory access).
  - **Static AST Pattern Matching:** Analyzes JavaScript/TypeScript source code to detect obfuscated strings, base64-encoded eval payloads, hidden network beacons, and telemetry scrapers.
  - **Trojan Source & Unicode Exploitation Scanner:** Inspects code for zero-width spaces, bidi directional override characters (`\u202E`), and homoglyph attacks disguising malicious routines.
  - **Hardcoded Secret & IP Address Detector:** Scans for hardcoded external IP addresses, private API tokens, and suspicious exfiltration patterns.
- **Runtime Quotas & Watchdog Supervisor:** Every plugin runs under active resource quotas:
  - Memory ceiling: Configurable max RAM (default 64MB; hard kill at 128MB).
  - Execution time budget: Synchronous execution slices clamped to <10ms to prevent UI frame drops.
  - Watchdog timer: If a plugin worker hangs in an infinite loop, the supervisor terminates the isolate immediately and surfaces a non-intrusive crash notification with error traces.
- **Global Emergency Kill Switch (`Ctrl+Alt+Shift+K`):** Instantly terminates all running plugin workers, unloads untrusted extensions, and reverts the workspace to safe core mode.

#### 3.21.4 Model-of-Choice AI Security Audit & Behavioral Verification Engine
- **User-Selectable AI Model for Security Review:**
  - Makers can dispatch the complete plugin source code, manifest, and action matrix to **any model of their choosing** before installation or execution:
    - **100% Offline Local Model:** Execute the audit using embedded `llama.cpp` (e.g., `local:qwen-2.5-coder-32b`, `local:deepseek-coder-6.7b`, or local fine-tuned security models). Zero bytes leave the machine, guaranteeing complete confidentiality for proprietary, defense, or air-gapped lab environments.
    - **Frontier Cloud Reasoning Models:** Direct routing through the maker's own configured API keys (Anthropic the frontier reasoning tier (`registry:reasoning`), or custom OpenAI-compatible server endpoints).
    - **Privacy Firewall Pre-Flight Gate:** Before any cloud audit is dispatched, the Privacy Firewall displays an exact token count estimate, preview of the payload text, and target provider name with explicit user confirmation.
- **Rigorous AI Security Auditor Prompt & Deep Behavioral Review:**
  - The chosen model is prompted with a specialized, strict security auditing framework that analyzes:
    1. **Plain-English Behavior Summary:** Translates cryptic code into an executive summary of exactly what the plugin will do once installed and activated.
    2. **Supply Chain & Covert Telemetry Scanner:** Evaluates third-party dependencies, obfuscated string lookups, dynamic imports, hidden background timers, and covert exfiltration channels.
    3. **Hardware Interlock Safety Verification:** Audits serial and SCPI command payloads to ensure the plugin cannot bypass voltage/current safety profiles, overdrive motor axes, or cause thermal runaway on connected hardware.
    4. **Permission & Capability Justification:** Evaluates whether each requested capability (`cap:*`) is strictly necessary for the plugin's stated purpose and suggests least-privilege restrictions.
- **Interactive AI Security Report Card Artifact (`plugin.audit.json` / `audit.md`):**
  - Generates an in-depth security report card surfaced in the UI modal and saved to `.maker/plugins/<id>/audit.md`:
    - **Safety Verdict & Risk Level:** Prominent badge — `PASSED (Low Risk)`, `CAUTION (Medium Risk)`, `WARNING (High Risk)`, or `DANGER / CRITICAL (Dangerous / Rejected)`.
    - **Risk Rating Score:** 0–100 numerical risk score with breakdown by category (Code Obfuscation, Network Safety, Hardware Safety, Permission Scope).
    - **Line-by-Line Code Annotations:** Direct clickable links (`file://...#L45`) pointing directly to flagged code snippets in the pre-install source viewer.
- **Enforced Pre-Execution User Approval Gate:**
  - All plugins remain in a quarantined, inert state (`quarantine: true`) until the maker explicitly reviews the source code, action matrix, and AI audit report.
  - Interactive Action Buttons:
    - `Approve & Install`: Grant declared capabilities and activate plugin.
    - `Approve with Restricted Capabilities`: Selectively toggle off individual permissions before running.
    - `Re-Audit with Different Model`: Re-run the security analysis using another local or cloud model.
    - `Reject & Delete`: Permanently discard the package.

#### 3.21.5 AI-Augmented Plugin Development Studio ("AI Plugin Forge")
- **Prompt-to-Plugin Generation Wizard:** Built-in development environment (`Ctrl+Shift+P` -> "AI Plugin Forge") allowing users to create complete, bespoke plugins using natural language:
  - *Example Prompts:*
    - *"Create an inventory supplier adapter for JLCPCB parts library that looks up SMD component stock and price breaks."*
    - *"Build a Pick-to-Light LED driver plugin for my custom ESP32 WLED controller on COM7."*
    - *"Write a custom logic analyzer protocol decoder for our team's proprietary 9-bit UART drone telemetry."*
    - *"Create an interactive live resistance color code solver widget for the ribbon."*
- **Automated Scaffold & Typed Boilerplate Generator:**
  - AI writes the complete typed plugin structure: `plugin.json` manifest with minimal required capabilities, TypeScript or Rust/WASM source files, typed API bindings, and configuration UI form schemas.
  - Generates comprehensive unit tests and mock hardware test fixtures automatically.
- **Sandboxed In-App Testing Workbench & Mock Simulator:**
  - Integrated live test runner within the ribbon: hot-reloads plugin code with sub-second turnaround.
  - Built-in hardware simulator allows testing serial, SCPI, or webhook plugins using mock virtual instruments, virtual USB loopback ports, and simulated inventory databases without touching physical hardware.
- **1-Click Packaging & Local Developer Signing:** Compiles, runs static security audits, packages assets into a `.maker-plugin` archive, and signs the package with the developer's local Ed25519 key.

#### 3.21.6 Single-File Package Format (`.maker-plugin`), Cryptographic Signing & Trust Levels
- **Self-Contained Container (`.maker-plugin`):** High-ratio Zstandard-compressed container bundling `plugin.json`, compiled WASM binary or JS bundle, icon assets, documentation `README.md`, and license.
- **Ed25519 Cryptographic Developer Signing:**
  - Packages contain a detached signature block (`signature.sig`) signed by the developer's private Ed25519 key.
  - Maker's Notebook verifies publisher identity and package checksum integrity before unpacking.
- **Multi-Tier Trust Model:**
  - **Tier 1: Official Core:** Maintained and signed by Maker's Notebook core team.
  - **Tier 2: Verified Community:** Cryptographically signed by verified publishers whose source repositories have passed automated security audits.
  - **Tier 3: Local / Self-Authored:** User-developed or AI-generated plugins; runs in local developer mode with explicit capability prompting.
  - **Tier 4: Untrusted / Unsigned:** Blocked by default; requires explicit developer-mode override with prominent warning banner.

#### 3.21.7 Community & Air-Gapped Federated Plugin Registry
- **In-App Graphical Plugin Marketplace (`Ctrl+Shift+X`):** Clean, searchable marketplace browser categorized into *Inventory & BOM*, *Hardware Drivers*, *CAD & Fabrication*, *Notebook Kernels*, *Automation Nodes*, and *Visual Themes*.
  - Displays version history, developer profile, security audit status badges, required capabilities checklist, and user reviews.
  - 1-click install, auto-update checking with rollback capabilities, and version pinning.
- **Federated & Air-Gapped Registry Architecture:**
  - **Official Static Registry Index:** Lightweight JSON catalog hosted on GitHub/GitLab Pages, cached offline locally.
  - **Self-Hosted & Private Enterprise Registries:** Configure custom registry URLs for corporate, university, or classified hardware labs (`https://plugins.lab.internal/registry.json`).
  - **100% Offline Drag-and-Drop Sideloading:** Drop any `.maker-plugin` file directly onto the ribbon or into `.maker/plugins/` to install immediately on completely air-gapped computers with zero internet connection.

### 3.22 Universal Radio Studio, SDR Signal Decoders & RF Bench

#### 3.22.1 Universal Radio Programmer & Codeplug Studio
- **Declarative Memory Architecture (`.maker-radio-codeplug.json`):** Unified schema abstracting analog FM and digital (DMR Tier I/II, P25 Phase 1, NXDN, C4FM) channels, scan lists, talkgroups, contact lists, and privacy codes.
- **Hardware Bridge & CHIRP Serial Drivers:** Multi-cable USB Serial communication (FTDI, CH340, CP2102, PL2303) supporting 30+ transceiver families (Baofeng, Quansheng, AnyTone, Yaesu, Icom, Kenwood, TYT, Retevis) with automatic band-limit clamping.
- **RepeaterBook & RadioReference Directory Sync:** GPS-aware query of local repeaters within a configurable radius, auto-populating CTCSS/DCS tones, offsets, and DMR color codes.

#### 3.22.2 Hackable Radio Bootloader Flasher & Custom Firmware Studio
- 1-click serial bootloader flashing for open-source transceiver firmwares (Quansheng UV-K5/K6: Egzumer, IJV, Fagoci; TYT OpenRTX).
- Custom 128x64 monochrome boot screen pixel editor, wideband frequency unlock (18–1300 MHz), and battery ADC calibration curve tuner.

#### 3.22.3 Software Defined Radio (SDR) Lab & Real-Time Waterfall
- Native Rust transports for RTL-SDR v3/v4, HackRF One, Airspy, PlutoSDR, LimeSDR, and remote `rtl_tcp` network streams.
- 60/120fps WebGPU waterfall and spectrum analyzer with SIMD-accelerated FFT (2048 to 16384 bins).
- Multi-protocol digital demodulation: DMR Tier I/II, P25, ADS-B aircraft radar (1090 MHz) with offline OSM map overlay, AIS marine vessel tracking, NOAA APT weather satellite false-color imaging, SSTV, APRS AX.25, FT8 weak-signal decoder, and 200+ ISM sensors via isolated `rtl_433` worker.

#### 3.22.4 Off-Grid LoRa Mesh Radio Workbench (Meshtastic & Reticulum RNS)
- Multi-transport hardware bridge (USB Serial, BLE, Wi-Fi/TCP) for Meshtastic nodes (Heltec, T-Beam, RAK4631).
- Force-directed live mesh topology visualizer, offline vector map GIS overlay, tabbed encrypted messaging console with delivery ACK and traceroute.
- Embedded Reticulum Network Stack (RNS) nomadic node for zero-cloud peer-to-peer data transport.

#### 3.22.5 RF Test Bench, NanoVNA Vector Network Analyzer & TinySA Bridge
- High-speed USB serial bridge for NanoVNA (H/H4, V2, LiteVNA) and TinySA spectrum analyzers.
- Real-time S11/S21 sweeps, interactive Smith Chart ($R + jX$), VSWR curves, automated resonance tracker, $L/C$ impedance matching network synthesizer, TDR cable fault locator, and Touchstone `.s1p`/`.s2p` import/export.

#### 3.22.6 Transceiver Rig Control (Hamlib CAT) & Satellite Pass Tracker
- Hamlib `rigctl` USB/TCP client for 400+ radios with interactive VFO dial, watchdog-safe PTT, SGP4/SDP4 satellite orbit predictor with Doppler VFO tuning, automated antenna rotator steering, and ADIF 3.x station logbook.

### 3.23 Universal Internet Protocol Transfer Hub & Local P2P Sharing Engine

#### 3.23.1 Universal Multi-Protocol Transfer Worker Pool
- Asynchronous non-blocking worker pool in Rust supporting HTTP/1.1, HTTP/2, HTTP/3 (QUIC), FTP/FTPS (explicit TLS), SFTP/SCP, WebDAV remote mounts, Rsync delta-transfers, S3 / MinIO object storage, TFTP client/server, MQTT v3.1.1/v5.0, CoAP, BitTorrent, and IPFS gateway client.

#### 3.23.2 Zero-Config Local P2P Discovery & Lan-Drop Engine
- Zero-cloud peer discovery via mDNS/DNS-SD (`_makers-notebook._tcp`), BLE proximity beaconing, and SSDP.
- End-to-end encrypted direct peer transfers using TLS 1.3/Noise Protocol + ChaCha20-Poly1305 with visual SAS PIN / QR-code pairing verification.

### 3.24 Embedded Hardware In-Circuit Debugger & Probe Studio (SWD, JTAG & probe-rs)

#### 3.24.1 Native Hardware Debug Probe Engine (`probe-rs`)
- High-performance native Rust debug probe bridge eliminating GDB/OpenOCD daemon prerequisites.
- Direct hardware probe support: CMSIS-DAP v1/v2 (Picoprobe, DAPLink, micro:bit), Segger J-Link, ST-Link v2/v3, ESP-Prog, and Raspberry Pi Debug Probe.
- Target architecture support: ARM Cortex-M0/M0+/M3/M4/M7/M33, RISC-V (RV32I, RV32E, ESP32-C3/C6), and Xtensa (ESP32, ESP32-S3).
- Debug control primitives: Flash programming with sector-erasure verification, hardware breakpoints, memory watchpoints, step-over/step-into/step-out, and disassembly inspection synchronized with C/C++/Rust source files.
- Non-intrusive live memory inspector: Polling and reading arbitrary target RAM variables while CPU cores execute at full clock speed without halting execution.

#### 3.24.2 Peripheral Register Bitfield Explorer (CMSIS-SVD) & Segger RTT Console
- **CMSIS-SVD Peripheral Visualizer:**
  - Automated indexing of manufacturer CMSIS-SVD files (`.svd`) for STM32, ESP32, RP2040, nRF52, SAMD, and RISC-V targets.
  - Interactive tree of peripherals (RCC, GPIO, TIM, ADC, SPI, I2C, USART) with structured bitfield decoders, human-readable descriptions, live polled values, and bitmask modification tools with safety confirmation.
- **Segger Real-Time Transfer (RTT) Multi-Channel Console:**
  - Zero-overhead logging engine reading directly from circular target RAM buffers at microsecond latencies.
  - Eliminates UART baud-rate bottlenecks, printf serial delays, and dedicated hardware pin requirements.
  - Multi-channel terminal supporting up to 16 virtual I/O channels with ANSI color rendering and CSV plotter stream extraction.

### 3.25 Automotive, Industrial & Robotics Bus Studio (CAN Bus, CAN FD, LIN & Modbus)

#### 3.25.1 CAN & CAN FD Packet Sniffer, DBC Signal Decoder & Transmit Injector
- **Hardware Transports:** Native Linux SocketCAN (`can0`, `vcan0`), Candlelight/CANable (`gs_usb`), PCAN-USB, and serial slcan adapters.
- **High-Throughput Packet Sniffer:** Real-time scrolling packet stream with microsecond delta timestamps, bit-rate switching (CAN FD up to 5 Mbps with 64-byte payload), message ID filtering, and byte-difference highlighting.
- **Vector DBC Signal Decoder (`.dbc`):** Ingests industry-standard DBC databases to translate raw arbitration IDs and bitfields into physical engineering signals (RPM, battery pack voltage, motor inverter temperature, steering angle) with real-time gauges, dials, and ECharts time-series plots.
- **Cyclic Transmit Scheduler & Fuzzing Engine:** Periodic frame injector with configurable intervals (1ms to 10s), dynamic checksum calculators, and rolling counter synthesizers for ECU reverse engineering and test harness automation.

#### 3.25.2 Automotive OBD-II Diagnostic Scanner & Industrial Modbus RTU/TCP
- **OBD-II Diagnostic Engine:** Standard SAE J1979 OBD-II interrogation over CAN; live PID telemetry dashboard (coolant temp, engine load, fuel trim, MAF); read and clear Diagnostic Trouble Codes (DTCs) with offline database of SAE and manufacturer-specific definitions.
- **Industrial Modbus RTU/TCP Master:** Industrial Modbus RTU (RS-485 serial) and Modbus TCP master/client engine with configurable polling tables for holding/input registers and coils, live register visualization, and manual coil toggle workbench.

### 3.26 Radiometric Thermal Imaging, Hotspot Tracker & Optical Inspection Bench

#### 3.26.1 Radiometric Thermal Camera Workbench & Thermal Safety Watchdog
- **Hardware Ingestion:** Direct USB/UVC radiometric streaming supporting FLIR Lepton (via PureThermal), InfiRay P2 Pro / T2L, Seek Thermal Compact/Shot, and MLX90640 $32 \times 24$ sensor arrays.
- **Dynamic Thermal Palettes & Auto-Scaling:** Ironbow, Rainbow, Inferno, Black Hot, and White Hot false-color palettes with auto-scaling or manual min/max temperature window locking.
- **Real-Time Auto-Tracking Spot Crosshairs:** Continuous calculation and display of hottest spot, coldest spot, and center crosshair with instantaneous temperature readout in $^\circ\text{C}$, $^\circ\text{F}$, or $\text{K}$.
- **Measurement Regions of Interest (ROIs):** Draggable spot probes, line temperature gradient profiles (analyzing thermal resistance across heatsink joints), and rectangular bounding boxes with live min/avg/max statistics.
- **Safety-Critical Thermal Watchdog:** Linked to the Maker's Notebook event bus (`on_thermal_alarm`), halting serial power tests, logging timestamped thermal alerts, or triggering an audible alarm if any component exceeds a safe operating temperature threshold.

#### 3.26.2 Digital Soldering Microscope Studio, Calibrated Metrology & SMD Laser OCR
- **High-Frame-Rate UVC Microscope Streaming:** 60fps video capture with digital pan, digital zoom, crosshair reticles, and multi-point calibration for precise micrometric pad pitch / solder fillet measurements.
- **Focus Stacking / Depth-of-Field Synthesis:** Merges multiple macro exposures at different focal planes into an ultra-sharp, all-in-focus inspection photo of dense PCBA assemblies.
- **Golden Sample Comparator:** Split-screen and flicker comparison between a reference design and newly assembled PCB to quickly detect missing parts, backwards polarized tantalum caps, or solder bridges.
- **Macro SMD Laser Marking OCR:** Adaptive contrast filters and local OCR engine paired with an offline SMD package code dictionary to resolve cryptic top-markings (e.g. "A7W", "S4", "1AM") to full manufacturer part numbers, pinouts, and datasheets.

### 3.27 Battery Cycler, Cell Characterization & Automated Lab Power Bench

#### 3.27.1 Automated Battery Capacity Cycler & Degradation Profiler
- **Programmable Electronic Load Integration:** USB/SCPI/Modbus bridge for Rigol DL3000, Siglent SDL1000X, Korad, Atorch DL24, and ZK-4KX electronic loads.
- **Automated Discharge Profiles:** Constant Current (CC), Constant Power (CP), and Constant Resistance (CR) discharge testing with cutoff voltage watchdogs and automatic thermal emergency cutoffs.
- **Coulomb Counter & Energy Integration:** True real-time milliamp-hour (mAh) and watt-hour (Wh) integration; DC pulse internal resistance calculation ($R_{dc} = \Delta V / \Delta I$); and multi-cycle endurance degradation logging ($SOH$ vs. cycle number).

#### 3.27.2 IoT Sleep-Current Profiler & Power Delivery (USB-PD / QC) Protocol Trigger
- **IoT Sub-Microamp Current Profiling:** High dynamic range current measurement integration (Nordic PPK2 / Otii Arc / Joulescope bridges) resolving nanoamp ($nA$) sleep states up to amp ($A$) active RF transmit bursts, calculating total projected battery runtime in days/months.
- **Hardware USB-PD & Quick Charge Trigger:** USB Power Delivery (USB-PD 2.0/3.0/3.1 EPR) and Qualcomm Quick Charge hardware trigger control (via FNB58, KM003C, or CH224K bridges) allowing the workbench to request fixed voltages (5V, 9V, 12V, 15V, 20V, 28V, 48V) and PPS variable voltage steps directly from the UI.

### 3.28 Subtractive Fabrication Workbench: CNC Milling, PCB Isolation & Laser Toolpath Studio

#### 3.28.1 Subtractive CNC Milling & PCB Isolation Routing
- **Motion Controller Bridge:** Universal streaming bridge for GRBL 1.1, FluidNC, Marlin, and LinuxCNC over USB serial or WebSocket/Telnet.
- **Gerber-to-Gcode Isolation Generator:** Direct Gerber (`.gbr`) to isolation milling G-code converter with Voronoi and offset contours, rubout clearing for high-voltage clearances, and Excellon drill-to-Gcode converter.
- **Surface Auto-Leveling Heightmap Matrix:** Probes PCB copper surface irregularities with touch probes and warps Z-coordinates in real-time to guarantee consistent 0.05mm isolation trace depth across uneven FR4 blanks.

#### 3.28.2 Laser Engraving / Cutting Toolpath Studio & 3D CNC Backplotter
- **2D Vector Ingest & Optimization:** Ingests SVG/DXF drawings with layer-based speed, laser power (PWM $S$-value), and pass count assignments; kerf compensation algorithms; and lead-in/lead-out trajectory smoothing.
- **Interactive 3D Backplotter:** Real-time 3D rendered toolhead movement, rapid traverse collision check, stock boundary verification, and emergency soft/hard stop triggers.

### 3.29 TinyML & Edge AI Studio: Sensor Data Harvesting & Microcontroller Model Export

#### 3.29.1 High-Rate Sensor Telemetry Harvester & Dataset Labeling Studio
- Synchronized multi-channel data collection from MCU sensors (accelerometer, gyroscope, microphone, vibration, current) over USB serial or probe-rs RTT directly into structured, timestamped dataset files (`.maker-dataset`).
- Integrated interactive waveform scrubber, segment selector, and class labeling interface (e.g., gesture classes: "shake", "tap", "wave", or machinery states: "normal", "bearing_fault").

#### 3.29.2 Embedded DSP Feature Extractor & C-Array Model Export
- Real-time DSP preprocessing pipeline: Fast Fourier Transform (FFT), Mel-Frequency Cepstral Coefficients (MFCC), filter banks, and peak detection implemented in high-performance Rust/WASM.
- 1-click INT8 quantization and export to lightweight C header arrays (`model_data.h`) ready for TensorFlow Lite for Microcontrollers (TFLite Micro), MicroTVM, and NNoM, with live on-device inference benchmarking (latency in microseconds, SRAM and flash memory usage).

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
│   ├── index.db                    # SQLite FTS5 omnisearch index (rebuildable cache)
│   ├── inventory.db                # Stockroom/BOM database (Phase 9)
│   ├── plugins/                     # Sandboxed project plugins (.maker-plugin)
│   └── ai/                         # Optional sidecar semantic tags & notes
│       └── pool.json               # Non-secret AI account-pool refs & priorities (secrets live in keychain/vault)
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
    "schema_version": { "type": "integer", "default": 1, "description": "Bumped on breaking changes; migrations run on load." },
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
    "schema_version": { "type": "integer", "default": 1, "description": "Bumped on breaking changes; migrations run on load." },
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
          "description": "Model used for inline ghost text: 'local:<gguf-name>', 'cloud:<provider>/<model-id>', 'registry:<tier>', or 'disabled'"
        },
        "autocomplete_max_tokens": { "type": "integer", "default": 32 },
        "autocomplete_temperature": { "type": "number", "default": 0.1 },
        "chat_model": {
          "type": "string",
          "default": "registry:reasoning",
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
        },
        "ai_metadata": { "type": "boolean", "default": true, "description": "false disables and hides all AI sidecar annotations" },
        "pool": {
          "type": "object",
          "description": "References into .maker/ai/pool.json; contains no secrets",
          "properties": {
            "enabled": { "type": "boolean", "default": false },
            "fallback_matrix": { "type": "array", "items": { "type": "string" }, "description": "Ordered credential/provider refs, e.g. ['key:primary','key:backup','local:default']" },
            "allow_subscription_rotation": { "const": false, "description": "Not supported. Consumer subscriptions are never pooled (§3.13.5)." }
          }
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
        "sigrok_sample_rate": { "type": "string", "default": "24MHz" },
        "scpi_instruments": {
          "type": "array",
          "items": {
            "type": "object",
            "properties": {
              "id": { "type": "string" },
              "address": { "type": "string" },
              "safety_profile": { "type": "string", "description": "Per-device interlock limits (§3.13.2)" }
            },
            "required": ["id", "address", "safety_profile"]
          }
        }
      }
    }
  },
  "required": ["schema_version", "project_name", "ai", "build", "cad"]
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

#### 4.2.4 Project Bill of Materials Schema (`bom.json`)
```json
{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "title": "ProjectBillOfMaterials",
  "type": "object",
  "properties": {
    "schema_version": { "type": "integer", "default": 1 },
    "project_name": { "type": "string" },
    "target_batch_quantity": { "type": "integer", "default": 1 },
    "items": {
      "type": "array",
      "items": {
        "type": "object",
        "properties": {
          "sku": { "type": "string" },
          "mpn": { "type": "string" },
          "description": { "type": "string" },
          "category": { "type": "string", "enum": ["semiconductor", "passive", "fastener", "filament", "mechanical", "consumable"] },
          "quantity_per_unit": { "type": "number", "minimum": 0 },
          "reference_designators": { "type": "array", "items": { "type": "string" } },
          "package": { "type": "string" },
          "allocated_status": { "type": "string", "enum": ["unreserved", "reserved", "staged", "deducted"], "default": "unreserved" },
          "unit_cost_usd": { "type": "number" },
          "suppliers": {
            "type": "array",
            "items": {
              "type": "object",
              "properties": {
                "name": { "type": "string" },
                "sku": { "type": "string" },
                "url": { "type": "string" }
              }
            }
          }
        },
        "required": ["sku", "quantity_per_unit"]
      }
    }
  },
  "required": ["schema_version", "items"]
}
```

#### 4.2.5 Stockroom SQLite Schema (`.maker/inventory.db`)
```sql
-- High-speed embedded stockroom tables
CREATE TABLE IF NOT EXISTS inventory_parts (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    sku TEXT UNIQUE NOT NULL,
    mpn TEXT,
    name TEXT NOT NULL,
    category TEXT NOT NULL,
    package TEXT,
    description TEXT,
    datasheet_url TEXT,
    unit_cost_usd REAL DEFAULT 0.0,
    min_stock_alert INTEGER DEFAULT 0,
    msl_level INTEGER DEFAULT 0,
    floor_life_seconds INTEGER,
    created_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP
);

CREATE TABLE IF NOT EXISTS inventory_stock (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    part_id INTEGER NOT NULL REFERENCES inventory_parts(id) ON DELETE CASCADE,
    location_id INTEGER REFERENCES storage_locations(id),
    quantity REAL NOT NULL DEFAULT 0,
    lot_code TEXT,
    date_code TEXT,
    distributor TEXT,
    distributor_order_id TEXT,
    remaining_weight_grams REAL,
    opened_at TIMESTAMP,
    expires_at TIMESTAMP
);

CREATE TABLE IF NOT EXISTS storage_locations (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    path TEXT UNIQUE NOT NULL,
    gridfinity_standard BOOLEAN DEFAULT 1,
    led_index INTEGER,
    qr_code_uuid TEXT UNIQUE
);

CREATE TABLE IF NOT EXISTS stock_transactions (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    part_id INTEGER NOT NULL REFERENCES inventory_parts(id),
    change_delta REAL NOT NULL,
    reason TEXT NOT NULL,
    project_ref TEXT,
    timestamp TIMESTAMP DEFAULT CURRENT_TIMESTAMP
);
```

#### 4.2.6 Inventory Webhook Event Payload Schema (`inventory.webhook.json`)
```json
{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "title": "InventoryWebhookPayload",
  "type": "object",
  "properties": {
    "event_id": { "type": "string", "format": "uuid" },
    "event_type": {
      "type": "string",
      "enum": [
        "inventory.stock_changed",
        "inventory.low_stock_alert",
        "inventory.bom_reserved",
        "inventory.part_scanned",
        "inventory.spool_depleted",
        "inventory.cycle_count_mismatch"
      ]
    },
    "timestamp_iso": { "type": "string", "format": "date-time" },
    "sku": { "type": "string" },
    "mpn": { "type": "string" },
    "previous_quantity": { "type": "number" },
    "new_quantity": { "type": "number" },
    "delta": { "type": "number" },
    "trigger_source": { "type": "string" },
    "location_path": { "type": "string" },
    "signature_hmac_sha256": { "type": "string" }
  },
  "required": ["event_id", "event_type", "timestamp_iso", "sku", "new_quantity"]
}
```

#### 4.2.7 Plugin Manifest Schema (`plugin.json`)
```json
{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "title": "MakerPluginManifest",
  "type": "object",
  "properties": {
    "schema_version": { "type": "integer", "default": 1 },
    "id": { "type": "string", "pattern": "^[a-z0-9-]+(\\.[a-z0-9-]+)+$" },
    "name": { "type": "string" },
    "version": { "type": "string", "pattern": "^[0-9]+\\.[0-9]+\\.[0-9]+$" },
    "description": { "type": "string" },
    "author": {
      "type": "object",
      "properties": {
        "name": { "type": "string" },
        "email": { "type": "string" },
        "url": { "type": "string" },
        "ed25519_pubkey": { "type": "string" }
      },
      "required": ["name", "ed25519_pubkey"]
    },
    "runtime": { "type": "string", "enum": ["wasmtime", "wasm", "quickjs"], "default": "quickjs" },
    "entrypoint": { "type": "string" },
    "capabilities": {
      "type": "array",
      "items": {
        "type": "string",
        "enum": [
          "cap:inventory.read",
          "cap:inventory.write",
          "cap:serial.read",
          "cap:serial.write",
          "cap:scpi",
          "cap:fs.project_only",
          "cap:ui.ribbon",
          "cap:ui.dashboard",
          "cap:event_bus.listen",
          "cap:event_bus.emit"
        ]
      }
    },
    "network_whitelist": {
      "type": "array",
      "items": { "type": "string" },
      "description": "Explicit external domains permitted for HTTP/WebSocket traffic"
    },
    "contributes": {
      "type": "object",
      "properties": {
        "inventory_distributors": { "type": "array", "items": { "type": "object" } },
        "storage_drivers": { "type": "array", "items": { "type": "object" } },
        "ribbon_columns": { "type": "array", "items": { "type": "object" } },
        "flow_nodes": { "type": "array", "items": { "type": "object" } },
        "protocol_decoders": { "type": "array", "items": { "type": "object" } }
      }
    }
  },
  "required": ["schema_version", "id", "name", "version", "runtime", "entrypoint", "capabilities", "author"]
}
```

#### 4.2.8 Plugin Registry Index Schema (`registry.json`)
```json
{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "title": "PluginRegistryIndex",
  "type": "object",
  "properties": {
    "registry_version": { "type": "integer", "default": 1 },
    "updated_at": { "type": "string", "format": "date-time" },
    "plugins": {
      "type": "array",
      "items": {
        "type": "object",
        "properties": {
          "id": { "type": "string" },
          "name": { "type": "string" },
          "latest_version": { "type": "string" },
          "category": { "type": "string", "enum": ["inventory", "hardware", "cad", "notebooks", "automation", "themes"] },
          "trust_tier": { "type": "string", "enum": ["official", "verified", "community"] },
          "download_url": { "type": "string", "format": "uri" },
          "sha256": { "type": "string" },
          "signature_ed25519": { "type": "string" },
          "required_capabilities": { "type": "array", "items": { "type": "string" } }
        },
        "required": ["id", "name", "latest_version", "category", "trust_tier", "download_url", "sha256"]
      }
    }
  },
  "required": ["registry_version", "plugins"]
}
```

#### 4.2.9 Plugin AI Security Audit Report Schema (`plugin.audit.json`)
```json
{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "title": "PluginSecurityAuditReport",
  "type": "object",
  "properties": {
    "plugin_id": { "type": "string" },
    "plugin_version": { "type": "string" },
    "audited_at": { "type": "string", "format": "date-time" },
    "auditor_model": { "type": "string", "description": "Model ID used (e.g. local:qwen-2.5-coder-32b or cloud:<provider>/<model-id>)" },
    "overall_verdict": { "type": "string", "enum": ["PASSED", "CAUTION", "WARNING", "REJECTED"] },
    "risk_score": { "type": "integer", "minimum": 0, "maximum": 100 },
    "executive_summary": { "type": "string" },
    "action_reality_check": {
      "type": "object",
      "properties": {
        "declared_capabilities": { "type": "array", "items": { "type": "string" } },
        "detected_api_calls": { "type": "array", "items": { "type": "string" } },
        "unused_capabilities": { "type": "array", "items": { "type": "string" } },
        "undeclared_api_attempts": { "type": "array", "items": { "type": "string" } }
      },
      "required": ["declared_capabilities", "detected_api_calls"]
    },
    "findings": {
      "type": "array",
      "items": {
        "type": "object",
        "properties": {
          "severity": { "type": "string", "enum": ["INFO", "LOW", "MEDIUM", "HIGH", "CRITICAL"] },
          "category": { "type": "string", "enum": ["hardware_safety", "network_exfiltration", "code_obfuscation", "permission_overreach", "trojan_source"] },
          "description": { "type": "string" },
          "file_path": { "type": "string" },
          "line_number": { "type": "integer" },
          "code_snippet": { "type": "string" }
        },
        "required": ["severity", "category", "description"]
      }
    },
    "user_approval_status": { "type": "string", "enum": ["pending", "approved_full", "approved_restricted", "rejected"], "default": "pending" }
  },
  "required": ["plugin_id", "plugin_version", "audited_at", "auditor_model", "overall_verdict", "risk_score", "user_approval_status"]
}
```

#### 4.2.10 BLE Instrument Driver Definition Schema (`ble_driver.json`)
```json
{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "title": "BleInstrumentDriverDefinition",
  "type": "object",
  "properties": {
    "driver_id": { "type": "string", "pattern": "^[a-z0-9_-]+$" },
    "device_name_pattern": { "type": "string", "description": "Regex matching advertised BLE local name (e.g. '^(AN9002|BDM).*')" },
    "manufacturer": { "type": "string" },
    "model": { "type": "string" },
    "services": {
      "type": "object",
      "properties": {
        "target_service_uuid": { "type": "string" },
        "notification_char_uuid": { "type": "string" },
        "write_char_uuid": { "type": "string" }
      },
      "required": ["target_service_uuid", "notification_char_uuid"]
    },
    "protocol": {
      "type": "object",
      "properties": {
        "framing": {
          "type": "object",
          "properties": {
            "type": { "type": "string", "enum": ["fixed_stride", "delimiter_sync", "variable_length"] },
            "packet_length": { "type": "integer" },
            "sync_header": { "type": "array", "items": { "type": "string", "pattern": "^0x[0-9a-fA-F]{2}$" } }
          },
          "required": ["type"]
        },
        "checksum": {
          "type": "object",
          "properties": {
            "algorithm": { "type": "string", "enum": ["none", "sum_mod256", "twos_complement", "xor_fold", "crc8_atm", "crc16_ccitt", "crc16_modbus", "inverted_byte"] },
            "byte_offset": { "type": "integer" },
            "calculated_range": { "type": "array", "items": { "type": "integer" }, "minItems": 2, "maxItems": 2 }
          },
          "required": ["algorithm"]
        },
        "payload_decoder": {
          "type": "object",
          "properties": {
            "encoding": { "type": "string", "enum": ["ieee_float", "raw_binary_int", "bcd_nibbles", "seven_segment_bitmask", "ascii_decimal", "custom_script"] },
            "custom_script": { "type": "string", "description": "QuickJS / Wasmtime parser script if custom_script is chosen" },
            "seven_segment_map": {
              "type": "object",
              "description": "Bit-to-segment mapping for LCD-driving chipsets (e.g. FS9721, DTM0660)",
              "additionalProperties": { "type": "string" }
            }
          },
          "required": ["encoding"]
        }
      },
      "required": ["framing", "checksum", "payload_decoder"]
    }
  },
  "required": ["driver_id", "device_name_pattern", "services", "protocol"]
}
```

#### 4.2.11 OBD-II Vehicle & Custom PID Definition Schema (`obd_profile.json`)
```json
{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "title": "ObdVehicleProfileDefinition",
  "type": "object",
  "properties": {
    "profile_id": { "type": "string", "pattern": "^[a-z0-9_-]+$" },
    "vehicle": {
      "type": "object",
      "properties": {
        "make": { "type": "string" },
        "model": { "type": "string" },
        "year_range": { "type": "string" },
        "engine": { "type": "string" }
      },
      "required": ["make", "model"]
    },
    "protocol": {
      "type": "object",
      "properties": {
        "preferred_protocol": { "type": "string", "enum": ["AUTO", "ISO15765_4_CAN_11_500K", "ISO15765_4_CAN_29_500K", "ISO15765_4_CAN_11_250K", "ISO14230_4_KWP_FAST", "ISO9141_2", "SAE_J1850_PWM", "SAE_J1850_VPW"] },
        "init_at_commands": { "type": "array", "items": { "type": "string" } },
        "can_header": { "type": "string", "pattern": "^(0x)?[0-9a-fA-F]{3,8}$", "description": "Arbitration ID (e.g. '7DF' broadcast or '7E0' ECM)" },
        "can_filter": { "type": "string", "pattern": "^(0x)?[0-9a-fA-F]{3,8}$" }
      }
    },
    "pids": {
      "type": "array",
      "items": {
        "type": "object",
        "properties": {
          "id": { "type": "string", "pattern": "^[a-z0-9_]+$" },
          "name": { "type": "string" },
          "mode": { "type": "string", "pattern": "^(0[1-9A-Fa-f]|2[12]|3E)$" },
          "pid_hex": { "type": "string", "pattern": "^[0-9A-Fa-f]{2,4}$" },
          "response_bytes": { "type": "integer" },
          "formula": { "type": "string", "description": "Math expression with bytes A, B, C, D (e.g. '(256*A + B) / 4')" },
          "unit": { "type": "string" },
          "min": { "type": "number" },
          "max": { "type": "number" },
          "poll_interval_ms": { "type": "integer", "default": 200 }
        },
        "required": ["id", "name", "mode", "pid_hex", "formula", "unit"]
      }
    }
  },
  "required": ["profile_id", "vehicle", "pids"]
}
```

#### 4.2.12 Calendar Task & AI Token Budget Definition Schema (`calendar_task.json`)
```json
{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "title": "CalendarTaskAndAiBudgetDefinition",
  "type": "object",
  "properties": {
    "task_id": { "type": "string", "pattern": "^[a-z0-9_-]+$" },
    "title": { "type": "string" },
    "project_id": { "type": "string" },
    "markdown_source_file": { "type": "string", "description": "Relative path to originating markdown note (e.g. 'notes/build_log.md#L42')" },
    "due_date": { "type": "string", "format": "date-time" },
    "recurrence": { "type": "string", "enum": ["none", "daily", "weekly", "biweekly", "monthly", "print_hours_200", "days_30"] },
    "priority": { "type": "string", "enum": ["low", "normal", "high", "critical"] },
    "trigger": {
      "type": "object",
      "properties": {
        "enabled": { "type": "boolean" },
        "action": { "type": "string", "enum": ["run_flow", "compile_firmware", "flash_firmware", "scpi_sweep", "vcs_commit", "cad_batch_export", "dispatch_webhook"] },
        "target_identifier": { "type": "string", "description": "Flow ID, script path, or SCPI sweep profile" },
        "safety_interlock": {
          "type": "object",
          "properties": {
            "require_printer_idle": { "type": "boolean" },
            "require_serial_connected": { "type": "boolean" },
            "require_ac_power": { "type": "boolean" }
          }
        }
      },
      "required": ["enabled", "action"]
    },
    "ai_budget": {
      "type": "object",
      "properties": {
        "enabled": { "type": "boolean" },
        "autonomous_dump": { "type": "boolean", "description": "True if eligible for scheduled overnight/idle token dumps" },
        "max_tokens": { "type": "integer", "description": "Strict token ceiling for this task" },
        "cost_ceiling_usd": { "type": "number", "description": "Financial cap in USD" },
        "allowed_model_tiers": {
          "type": "array",
          "items": { "type": "string", "enum": ["level_0_hard_logic", "level_1_local_slm", "level_2_mid_tier", "level_3_reasoning"] }
        },
        "target_deliverables": {
          "type": "array",
          "items": { "type": "string", "enum": ["unit_tests", "refactor_interface", "documentation", "static_audit", "bug_fix"] }
        }
      },
      "required": ["enabled", "max_tokens"]
    }
  },
  "required": ["task_id", "title", "due_date"]
}
```

#### 4.2.13 SQL Project Cache & Search Index Schema (`cache.sql`)
```sql
-- SQLite / SQLCipher Encrypted Cache Schema (.maker/cache.db)
-- Page encryption: AES-256-CBC (SQLCipher) or ChaCha20-Poly1305 (SQLite-MC)
PRAGMA cipher_page_size = 4096;
PRAGMA kdf_iter = 64000;
PRAGMA journal_mode = WAL;
PRAGMA synchronous = NORMAL;

CREATE TABLE IF NOT EXISTS file_cache (
    file_path TEXT PRIMARY KEY,
    blake3_hash TEXT NOT NULL,
    mtime INTEGER NOT NULL,
    size_bytes INTEGER NOT NULL,
    mime_type TEXT NOT NULL,
    indexed_at INTEGER NOT NULL
);

-- Full-Text Search virtual table with trigram tokenizer
CREATE VIRTUAL TABLE IF NOT EXISTS fts_content USING fts5(
    file_path UNINDEXED,
    title,
    content,
    tags,
    tokenize = 'trigram'
);

-- AST Symbol table for instant symbol search & navigation
CREATE TABLE IF NOT EXISTS ast_symbols (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    file_path TEXT NOT NULL,
    symbol_name TEXT NOT NULL,
    symbol_type TEXT NOT NULL, -- function, struct, define, module, class, pin_alias
    line_number INTEGER NOT NULL,
    signature TEXT,
    FOREIGN KEY(file_path) REFERENCES file_cache(file_path) ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS idx_ast_symbol_name ON ast_symbols(symbol_name);

-- Rendered preview and thumbnail cache
CREATE TABLE IF NOT EXISTS preview_blobs (
    file_path TEXT PRIMARY KEY,
    preview_type TEXT NOT NULL, -- cad_thumbnail_png, cad_lod0_mesh, markdown_html, kicad_svg
    data_blob BLOB NOT NULL,
    dimensions TEXT,
    generated_at INTEGER NOT NULL,
    FOREIGN KEY(file_path) REFERENCES file_cache(file_path) ON DELETE CASCADE
);
```

#### 4.2.14 Project Vault Configuration Schema (`vault_config.json`)
```json
{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "title": "ProjectVaultConfiguration",
  "type": "object",
  "properties": {
    "version": { "type": "string", "enum": ["1.0.0"] },
    "vault_path": { "type": "string", "description": "Absolute path to the bulk VHDX file (e.g. /mnt/hdd/makers_project_vault.vhdx)" },
    "vault_format": { "type": "string", "enum": ["vhdx", "vhd", "sparse_img"] },
    "working_tier_path": { "type": "string", "description": "Active SSD projects path (e.g. /home/user/makers-projects)" },
    "auto_archive_idle_days": { "type": "integer", "default": 90, "description": "Suggest archiving projects untouched for N days" },
    "security": {
      "type": "object",
      "properties": {
        "encryption": { "type": "string", "enum": ["disabled", "aes_256_gcm", "chacha20_poly1305"], "default": "disabled" },
        "kdf": { "type": "string", "enum": ["argon2id"], "default": "argon2id" },
        "key_derivation_memory_mb": { "type": "integer", "default": 64 }
      },
      "required": ["encryption"]
    },
    "efficiency": {
      "type": "object",
      "properties": {
        "deduplication": { "type": "string", "enum": ["disabled", "fast_cdc_blake3"], "default": "fast_cdc_blake3" },
        "dedup_chunk_target_kb": { "type": "integer", "default": 64 },
        "compression": { "type": "string", "enum": ["none", "lz4", "zstd"], "default": "zstd" },
        "zstd_level": { "type": "integer", "minimum": 1, "maximum": 19, "default": 3 }
      },
      "required": ["deduplication", "compression"]
    },
    "platform_profile": {
      "type": "object",
      "properties": {
        "target_os": { "type": "string", "enum": ["auto", "windows", "linux", "android", "web"], "default": "auto" },
        "driver_mode": { "type": "string", "enum": ["userland_pure_rust", "os_native_mount", "opfs_wasm"], "default": "userland_pure_rust" },
        "buffer_pool_mb": { "type": "integer", "default": 16, "description": "Memory buffer limit (4MB on Android, 16MB on desktop, 8MB on Web)" }
      },
      "required": ["target_os", "driver_mode"]
    },
    "mirror": {
      "type": "object",
      "properties": {
        "enabled": { "type": "boolean", "default": false },
        "target_path": { "type": "string", "description": "Destination path for redundant vault replica (NAS or external drive)" },
        "sync_mode": { "type": "string", "enum": ["manual", "on_archive", "cron"], "default": "on_archive" },
        "cron_schedule": { "type": "string", "default": "0 3 * * 0" }
      },
      "required": ["enabled"]
    },
    "archived_projects": {
      "type": "array",
      "items": {
        "type": "object",
        "properties": {
          "project_id": { "type": "string" },
          "project_name": { "type": "string" },
          "archived_at": { "type": "string", "format": "date-time" },
          "original_size_bytes": { "type": "integer" },
          "vault_internal_path": { "type": "string" },
          "git_head_sha": { "type": "string" },
          "tags": { "type": "array", "items": { "type": "string" } }
        },
        "required": ["project_id", "project_name", "archived_at", "vault_internal_path"]
      }
    }
  },
  "required": ["version", "vault_path", "vault_format", "working_tier_path", "security", "efficiency", "platform_profile"]
}
```

#### 4.2.15 Project Vault SQLite Database Schema (`vault_index.sql`)
```sql
-- Vault Master Projects Metadata
CREATE TABLE IF NOT EXISTS vault_projects (
    project_id TEXT PRIMARY KEY,
    project_name TEXT NOT NULL,
    archived_at INTEGER NOT NULL,
    size_bytes INTEGER NOT NULL,
    git_head_sha TEXT,
    board_fqbn TEXT,
    summary_md TEXT,
    tags_json TEXT, -- JSON array of tags ["esp32", "drone", "kicad"]
    vault_internal_offset INTEGER, -- byte offset or cluster address inside VHDX
    vault_internal_path TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_vault_projects_name ON vault_projects(project_name);
CREATE INDEX IF NOT EXISTS idx_vault_projects_archived ON vault_projects(archived_at);

-- Comprehensive File Catalog of All Files in All Archived Projects
CREATE TABLE IF NOT EXISTS vault_files (
    file_id INTEGER PRIMARY KEY AUTOINCREMENT,
    project_id TEXT NOT NULL,
    relative_path TEXT NOT NULL,
    file_name TEXT NOT NULL,
    extension TEXT,
    file_size INTEGER NOT NULL,
    content_blake3 TEXT NOT NULL,
    mtime INTEGER NOT NULL,
    mime_type TEXT,
    is_cad BOOLEAN DEFAULT 0,
    is_firmware BOOLEAN DEFAULT 0,
    is_schematic BOOLEAN DEFAULT 0,
    FOREIGN KEY(project_id) REFERENCES vault_projects(project_id) ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS idx_vault_files_proj ON vault_files(project_id);
CREATE INDEX IF NOT EXISTS idx_vault_files_name ON vault_files(file_name);
CREATE INDEX IF NOT EXISTS idx_vault_files_ext ON vault_files(extension);

-- Content-Addressed Block Store for Deduplicated Payload Clusters
CREATE TABLE IF NOT EXISTS vault_blocks (
    block_hash TEXT PRIMARY KEY, -- BLAKE3 256-bit hash hex
    offset_in_vhdx INTEGER NOT NULL,
    uncompressed_size INTEGER NOT NULL,
    compressed_size INTEGER NOT NULL,
    compression_algo TEXT NOT NULL, -- none, lz4, zstd
    cipher_nonce TEXT, -- 96-bit hex nonce if AES-GCM or ChaCha20 enabled
    ref_count INTEGER NOT NULL DEFAULT 1,
    created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_vault_blocks_ref ON vault_blocks(ref_count);

-- Mapping of Project Files to Deduplicated Blocks
CREATE TABLE IF NOT EXISTS vault_file_chunks (
    chunk_id INTEGER PRIMARY KEY AUTOINCREMENT,
    file_id INTEGER NOT NULL,
    chunk_index INTEGER NOT NULL,
    block_hash TEXT NOT NULL,
    FOREIGN KEY(file_id) REFERENCES vault_files(file_id) ON DELETE CASCADE,
    FOREIGN KEY(block_hash) REFERENCES vault_blocks(block_hash)
);
CREATE INDEX IF NOT EXISTS idx_vault_file_chunks_file ON vault_file_chunks(file_id);

-- FTS5 Full-Text Search Virtual Table across all archived markdown notes and source code
CREATE VIRTUAL TABLE IF NOT EXISTS vault_fts USING fts5(
    project_id UNINDEXED,
    relative_path UNINDEXED,
    file_name,
    content,
    tokenize = 'trigram'
);

-- Cached Tree-Sitter AST Symbols for Archived Firmware and OpenSCAD Code
CREATE TABLE IF NOT EXISTS vault_ast_symbols (
    symbol_id INTEGER PRIMARY KEY AUTOINCREMENT,
    project_id TEXT NOT NULL,
    file_path TEXT NOT NULL,
    symbol_name TEXT NOT NULL,
    symbol_type TEXT NOT NULL, -- function, struct, define, pin_alias, module
    line_number INTEGER NOT NULL,
    signature TEXT,
    FOREIGN KEY(project_id) REFERENCES vault_projects(project_id) ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS idx_vault_symbols_name ON vault_ast_symbols(symbol_name);

-- Archived Bill of Materials (BOM) Parts for Cross-Project Component Reuse
CREATE TABLE IF NOT EXISTS vault_bom_parts (
    part_id INTEGER PRIMARY KEY AUTOINCREMENT,
    project_id TEXT NOT NULL,
    part_sku TEXT NOT NULL,
    component_value TEXT, -- e.g. "10k", "100nF", "ESP32-S3-WROOM-1"
    package_footprint TEXT, -- e.g. "0805", "QFN-32", "SOT-23"
    quantity INTEGER NOT NULL,
    designator TEXT, -- e.g. "R1, R2, C5"
    FOREIGN KEY(project_id) REFERENCES vault_projects(project_id) ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS idx_vault_bom_sku ON vault_bom_parts(part_sku);
CREATE INDEX IF NOT EXISTS idx_vault_bom_value ON vault_bom_parts(component_value);

-- Pre-rendered visual preview blobs (LOD0 meshes, thumbnails, KaTeX HTML)
CREATE TABLE IF NOT EXISTS vault_previews (
    preview_id INTEGER PRIMARY KEY AUTOINCREMENT,
    project_id TEXT NOT NULL,
    file_path TEXT NOT NULL,
    preview_type TEXT NOT NULL, -- cad_thumbnail_png, cad_lod0_mesh, markdown_html, kicad_svg
    data_blob BLOB NOT NULL,
    generated_at INTEGER NOT NULL,
    FOREIGN KEY(project_id) REFERENCES vault_projects(project_id) ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS idx_vault_previews_proj ON vault_previews(project_id);
```

#### 4.2.16 Universal Radio Codeplug & Memory Channel Schema (`radio_codeplug.json`)
```json
{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "title": "UniversalRadioCodeplug",
  "type": "object",
  "required": ["version", "radio_target", "channels"],
  "properties": {
    "version": { "type": "string", "const": "1.0.0" },
    "radio_target": {
      "type": "object",
      "required": ["vendor", "model", "firmware_version"],
      "properties": {
        "vendor": { "type": "string", "example": "Quansheng" },
        "model": { "type": "string", "example": "UV-K5" },
        "firmware_version": { "type": "string", "example": "Egzumer 0.22" },
        "band_limits_mhz": {
          "type": "array",
          "items": {
            "type": "object",
            "properties": {
              "band_name": { "type": "string" },
              "rx_min": { "type": "number" },
              "rx_max": { "type": "number" },
              "tx_min": { "type": "number" },
              "tx_max": { "type": "number" }
            }
          }
        }
      }
    },
    "channels": {
      "type": "array",
      "items": {
        "type": "object",
        "required": ["index", "name", "rx_freq_mhz", "tx_freq_mhz", "mode"],
        "properties": {
          "index": { "type": "integer", "minimum": 1, "maximum": 999 },
          "name": { "type": "string", "maxLength": 16 },
          "rx_freq_mhz": { "type": "number" },
          "tx_freq_mhz": { "type": "number" },
          "mode": { "type": "string", "enum": ["FM", "NFM", "AM", "USB", "LSB", "CW", "DMR", "P25", "C4FM"] },
          "power": { "type": "string", "enum": ["LOW", "MID", "HIGH", "TURBO"] },
          "bandwidth_khz": { "type": "number", "enum": [12.5, 25.0] },
          "step_khz": { "type": "number", "enum": [2.5, 5.0, 6.25, 10.0, 12.5, 25.0, 50.0, 100.0] },
          "ctcss_rx_hz": { "type": ["number", "null"] },
          "ctcss_tx_hz": { "type": ["number", "null"] },
          "dcs_rx_code": { "type": ["string", "null"] },
          "dcs_tx_code": { "type": ["string", "null"] },
          "dmr": {
            "type": ["object", "null"],
            "properties": {
              "color_code": { "type": "integer", "minimum": 0, "maximum": 15 },
              "timeslot": { "type": "integer", "enum": [1, 2] },
              "contact_id": { "type": "integer" },
              "call_type": { "type": "string", "enum": ["Group", "Private", "All"] },
              "rx_group_list": { "type": "string" }
            }
          },
          "scan_list": { "type": "integer", "minimum": 0, "maximum": 32 },
          "busy_lockout": { "type": "boolean", "default": false }
        }
      }
    }
  }
}
```

#### 4.2.17 Local P2P Discovery & Lan-Drop Share Packet Schema (`p2p_share.json`)
```json
{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "title": "LanDropSharePacket",
  "type": "object",
  "required": ["sender_id", "session_id", "action", "items"],
  "properties": {
    "sender_id": {
      "type": "object",
      "required": ["node_id", "device_name", "platform", "fingerprint_sha256"],
      "properties": {
        "node_id": { "type": "string", "format": "uuid" },
        "device_name": { "type": "string", "example": "Workbench-Linux-Rig" },
        "platform": { "type": "string", "enum": ["linux", "macos", "windows", "android", "web"] },
        "fingerprint_sha256": { "type": "string", "pattern": "^[a-f0-9]{64}$" }
      }
    },
    "session_id": { "type": "string", "format": "uuid" },
    "auth_pin_sas": { "type": "string", "pattern": "^[0-9]{6}$" },
    "action": { "type": "string", "enum": ["DISCOVER", "TRANSFER_OFFER", "TRANSFER_ACCEPT", "TRANSFER_REJECT", "CHUNK_STREAM", "TRANSFER_FINISH"] },
    "items": {
      "type": "array",
      "items": {
        "type": "object",
        "required": ["relative_path", "size_bytes", "checksum_blake3", "mime_type"],
        "properties": {
          "relative_path": { "type": "string" },
          "size_bytes": { "type": "integer" },
          "checksum_blake3": { "type": "string", "pattern": "^[a-f0-9]{64}$" },
          "mime_type": { "type": "string" },
          "target_category": { "type": "string", "enum": ["project_file", "firmware_bin", "cad_asset", "codeplug", "note", "dataset"] }
        }
      }
    }
  }
}
```

#### 4.2.18 RF Vector Network Analyzer Sweep & Calibration Schema (`rf_sweep.json`)
```json
{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "title": "RfVectorSweep",
  "type": "object",
  "required": ["timestamp", "instrument", "f_start_hz", "f_stop_hz", "points", "s11"],
  "properties": {
    "timestamp": { "type": "integer" },
    "instrument": { "type": "string", "example": "NanoVNA V2 Plus4" },
    "f_start_hz": { "type": "integer", "example": 140000000 },
    "f_stop_hz": { "type": "integer", "example": 150000000 },
    "points": { "type": "integer", "example": 201 },
    "calibration_applied": { "type": "string", "enum": ["CAL_SOLT_50", "RAW_UNCAL"] },
    "s11": {
      "type": "array",
      "items": {
        "type": "object",
        "required": ["freq_hz", "re", "im", "vswr", "return_loss_db"],
        "properties": {
          "freq_hz": { "type": "integer" },
          "re": { "type": "number" },
          "im": { "type": "number" },
          "vswr": { "type": "number" },
          "return_loss_db": { "type": "number" }
        }
      }
    },
    "s21": {
      "type": "array",
      "items": {
        "type": "object",
        "required": ["freq_hz", "magnitude_db", "phase_deg"],
        "properties": {
          "freq_hz": { "type": "integer" },
          "magnitude_db": { "type": "number" },
          "phase_deg": { "type": "number" }
        }
      }
    }
  }
}
```

#### 4.2.19 Software Defined Radio (SDR) Session & Demodulator Profile Schema (`sdr_profile.json`)
```json
{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "title": "SdrSessionProfile",
  "type": "object",
  "required": ["hardware", "center_freq_hz", "sample_rate_hz", "active_demodulator"],
  "properties": {
    "hardware": {
      "type": "object",
      "required": ["driver", "serial_number"],
      "properties": {
        "driver": { "type": "string", "enum": ["rtlsdr", "hackrf", "airspy", "plutosdr", "rtl_tcp"] },
        "serial_number": { "type": "string" },
        "gain_db": { "type": "number" },
        "bias_tee": { "type": "boolean", "default": false },
        "ppm_correction": { "type": "integer", "default": 0 }
      }
    },
    "center_freq_hz": { "type": "integer", "example": 144390000 },
    "sample_rate_hz": { "type": "integer", "example": 2048000 },
    "active_demodulator": {
      "type": "object",
      "required": ["mode", "vfo_offset_hz", "filter_bandwidth_hz"],
      "properties": {
        "mode": { "type": "string", "enum": ["NFM", "WFM", "AM", "USB", "LSB", "CW", "DMR", "P25", "APRS", "ADS_B", "AIS", "NOAA_APT", "SSTV", "FT8", "RTL_433"] },
        "vfo_offset_hz": { "type": "integer", "default": 0 },
        "filter_bandwidth_hz": { "type": "integer", "default": 12500 },
        "squelch_dbm": { "type": "number", "default": -85.0 },
        "audio_output_enabled": { "type": "boolean", "default": true },
        "telemetry_log_path": { "type": "string", "example": "docs/aprs_traffic.csv" }
      }
    }
  }
}
```

#### 4.2.20 Audio RF Analysis & Signal Recording Session Schema (`audio_rf_analysis.json`)
```json
{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "title": "AudioRfAnalysisSession",
  "type": "object",
  "required": ["source_file", "audio_format", "duration_seconds", "detected_signals"],
  "properties": {
    "source_file": { "type": "string", "example": "recordings/noaa_apt_pass_137mhz.wav" },
    "audio_format": {
      "type": "object",
      "required": ["sample_rate_hz", "channels", "bit_depth", "is_iq_baseband"],
      "properties": {
        "sample_rate_hz": { "type": "integer", "example": 48000 },
        "channels": { "type": "integer", "enum": [1, 2] },
        "bit_depth": { "type": "integer", "enum": [8, 16, 24, 32] },
        "is_iq_baseband": { "type": "boolean", "default": false },
        "rf_center_freq_hz": { "type": ["integer", "null"] }
      }
    },
    "duration_seconds": { "type": "number", "example": 420.5 },
    "detected_signals": {
      "type": "array",
      "items": {
        "type": "object",
        "required": ["timestamp_start_s", "timestamp_end_s", "decoder_type"],
        "properties": {
          "timestamp_start_s": { "type": "number" },
          "timestamp_end_s": { "type": "number" },
          "decoder_type": { "type": "string", "enum": ["CTCSS", "DCS", "DTMF", "SELCALL", "APRS_AFSK", "SSTV", "NOAA_APT", "CW_MORSE", "FT8", "POCSAG"] },
          "confidence": { "type": "number", "minimum": 0.0, "maximum": 1.0 },
          "decoded_payload": { "type": "string" },
          "extracted_asset_path": { "type": ["string", "null"] }
        }
      }
    }
  }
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

#### 4.3.3 Radio Programming Serial Handshake & Clone Frame Structure
```
[Handshake]
Notebook  -->  0x02 0x50 0x52 0x4F 0x47 0x52 0x41 0x4D 0x06  (ASCII "PROGRAM" handshake)
Radio     <--  0x06 (ACK)
Radio     <--  0x02 0x56 0x31 0x2E 0x30 0x06  (Model & Version ident: "V1.0")

[Memory Read Command]
Notebook  -->  0x53 <Address_High> <Address_Low> <Length_0x40> (Read 64 bytes)
Radio     <--  0x58 <Address_High> <Address_Low> <Length_0x40> [64 Data Bytes] <Checksum_Mod256>

[Memory Write Command]
Notebook  -->  0x57 <Address_High> <Address_Low> <Length_0x40> [64 Data Bytes] <Checksum_Mod256>
Radio     <--  0x06 (ACK confirm write)
```

#### 4.3.4 SDR I/Q Sample Stream & FFT Demodulator Ring Buffer Structure
```
[Continuous USB Bulk Endpoint Streaming (RTL-SDR / HackRF)]
8-bit unsigned I/Q pairs:  [I_0, Q_0, I_1, Q_1, ..., I_N, Q_N]  (Normalized: I_f = (I - 127.5)/127.5)
16-bit signed I/Q pairs:   [I_0_LSB, I_0_MSB, Q_0_LSB, Q_0_MSB, ...]
                    │
                    ▼  (Zero-Copy Rust `rtrb` SPSC Lock-Free Circular Buffer)
[SIMD DSP Pipeline] -> AVX2/NEON Windowing (Blackman-Harris) -> FFT Compute (2048/4096 pts)
                    ├─> Power Spectral Density (dBm) -> WebGPU Waterfall Texture
                    └─> Decimation & FIR Bandpass Filter -> Quadrature Demodulator -> Audio RingBuffer
```

#### 4.3.5 Meshtastic LoRa Protobuf Wire Format over Serial/BLE
```
[Serial Transport Framing]
Header:   0x94 0xC3  (Sync magic bytes)
MSB/LSB:  <Payload_Length_Uint16>
Payload:  Google Protocol Buffer `meshtastic.ToRadio` / `meshtastic.FromRadio`
          ├── Packet ID: 0x4A12B890
          ├── From Node: 0x2E9A4B12 ("!2e9a4b12")
          ├── To Node:   0xFFFFFFFF (Broadcast Primary)
          ├── HopLimit:  3 / HopStart: 3
          └── Data Payload:
              ├── PortNum: TEXT_MESSAGE_APP (1) / TELEMETRY_APP (67)
              ├── Encrypted Bytes: AES-256-CTR ciphertext
              └── Decrypted String: "Lab repeater online. Battery: 4.18V (94%)"
```

#### 4.3.6 NanoVNA Touchstone Protocol & Complex Vector Sweep Structure
```
[Command Prompt]   Notebook --> "scan 140000000 150000000 101 7\n" (Freq Start, Stop, Points, S11+S21)
[Data Stream]      VNA      <-- 140000000  0.124500  -0.082100  -15.42  124.2  (Freq, S11_Re, S11_Im, S21_dB, S21_Phase)
                                ... (101 lines)
[Touchstone v1.1]  Export   --> "# Hz S RI R 50"
                                140000000  0.124500 -0.082100  0.169430  0.000000
```

#### 4.3.7 Local P2P Discovery (mDNS/BLE) & Lan-Drop Wire Frame Structure
```
[mDNS Announcement]
Service:  _makers-notebook._tcp.local.  Port: 42424
TXT:      node_id=uuid & name=Bench-Rig-Linux & proto=1.0 & tls=true & chacha=true

[Direct Peer-to-Peer TLS 1.3 / Noise Protocol Session Handshake]
Peer A <------------------ Encrypted Handshake Exchange ------------------> Peer B
[Visual SAS PIN Display]  PIN: 8 4 9 2 0 1  (Verified on both physical displays)
[Stream Transfer]
Header:   0x4D 0x4B 0x50 0x32  ("MKP2")
Meta:     Length (4 bytes) + JSON `p2p_share.json` Manifest
Payload:  BLAKE3 Verified Chunk Stream (64KB chunks with incremental authentication)
```

#### 4.3.8 I/Q WAV & SigMF File Structure for Offline Signal Forensics
```
[SigMF Recording Layout]
recording_capture.sigmf-meta  <-- JSON Manifest (datatype: "cf32_le", sample_rate: 2.048e6, frequency: 433.92e6)
recording_capture.sigmf-data  <-- Interleaved Binary I/Q float32 pairs: [I0, Q0, I1, Q1, ...]

[SDR Stereo I/Q WAV (RIFF Format)]
RIFF Header (WAVE) -> fmt chunk (AudioFormat=1 PCM or 3 Float, Channels=2, SampleRate=96000)
Left Channel  --> In-Phase (I) Component
Right Channel --> Quadrature (Q) Component
                   │
                   ▼  (Rust SIMD Stream Parser)
Virtual VFO Tuner -> Quadrature Complex Mixer (e^(-j 2π f_vfo t)) -> Low-Pass Decimation -> Demodulator
```

---

## 5. Phased Implementation Roadmap & Milestones

### 5.0 Release Milestones & Phase Dependency Map

The original plan had twelve phases and no usable product before roughly Phase 7. Milestones now define shippable cuts. Features outside a milestone are explicitly later, not forgotten.

| Milestone | Phases included | What a user can do |
| :--- | :--- | :--- |
| **v0.1 "Bench Alpha"** | 1, 5 (Arduino core), 10 (serial monitor only) | **MVP cut (from the full Phase 1):** one-level `.maker/config.json`; simple horizontal column strip (kinetic physics and vertical sub-splits may slip to v0.1.x); CodeMirror 6 for Markdown and C/C++; plain FTS5 search; read-only Git status; Arduino compile and upload through `arduino-cli --json`; smart serial handoff; serial monitor with basic plotter and CSV log. Desktop only. **Excluded from v0.1:** encryption, Backup Manager, VCS writes, mindmaps, calendar, AI, inventory, OBD-II, BLE, Sigrok, VHDX vault. |
| **v0.2 "Notebook"** | 2, 3 (templating without AI), 6 (Git, jj, Fossil, SSH/SFTP, key vault), 7 | Mindmaps/Kanban, templates, full VCS hub (Git/jj/Fossil), remote lab, OpenSCAD CAD studio with viewer and customizer. |
| **v0.3 "Assistant"** | 4, 8, 9 | Transfer hub, OTA, printer telemetry, AI (local + cloud, privacy firewall, vault, account pool), inventory and BOM. |
| **v1.0** | 10 (full), 11, 12 | Lab instruments, Android + PWA + server + sync, computational notebooks, flow automation. |
| **Post-1.0** | 13 | Encrypted VHD/LUKS workspaces, microVM key enclave, SVN/Perforce/Sapling/Mercurial, Wokwi/Renode, InvenTree. |

**Dependency rules (a phase may not start a checklist item whose dependency is later):**

| Capability | Built in | Needed by |
| :--- | :--- | :--- |
| Read-only Git status (`git2-rs`) | Phase 1 | v0.1 status panel; Phase 6 adapter builds on it |
| Config Engine (`.maker/config.json`, schema versioning, migrations) | Phase 1 | 3, 5, 7, 8, 10 |
| Event Bus core + canonical topic registry (§3.18.2) | Phase 1 | every phase emitting events (4, 5, 6, 7, 10); flow editor in 12 |
| File Engine core (sniffing, encoding, BOM, line endings, Trojan Source) | Phase 1 | 2, 3, 5 |
| `AiProvider` trait (stubbed; returns "no provider configured") | Phase 3 | 8 fills it in |
| SSH/SFTP stack | Phase 6 | SFTP batch queue, remote config editing |
| 3D viewer & G-code parser | Phase 7 | CAD/schematic visual diff, toolpath inspector |
| Inventory database | Phase 9 | Spoolman auto-deduction, BOM template |
| Device drivers (serial, SCPI) | Phase 10 | MCP hardware tools, flow hardware nodes |
| Sync ADR | start of Phase 11 | sync daemon |

---

**Checklist legend:** `[x]` done (any parts left out are named in the status, with the ADR) · `[-]` closed by decision: not built, reason in the cited ADR · `[ ]` open.

### Phase 1: Core Shell, Zero-Latency Window Manager, Config, Event Bus & File Engine Core
- [x] Initialize Tauri 2.0 scaffold with a **WebGL2 baseline renderer**; WebGPU is feature-detected and optional (§2.5 R1–R3). *Status: WebGL2 viewports in the 3D preview and mesh viewer; WebGPU is detected by the graphics self-test and not used yet (Phase 7 item).*
- [x] Configure cross-origin isolation (COOP/COEP) for the Tauri app (`app.security.headers`), the Vite dev server, and a test harness for `crossOriginIsolated` (§2.5 R4). *Status: headers set; `tests/e2e/run.py` asserts `crossOriginIsolated` in the real app and the self-test records it. Finding: WebKitGTK reports isolation but exposes no `SharedArrayBuffer`.*
- [x] First-run graphics self-test with automatic WebKitGTK/NVIDIA fallback (§2.5 R2). *Status: `src/lib/graphics.ts` checks WebGL2 with a pixel readback, WebGPU, isolation and SharedArrayBuffer on first run; `src-tauri/src/graphics.rs` applies safe rendering (`WEBKIT_DISABLE_DMABUF_RENDERER`, `WEBKIT_DISABLE_COMPOSITING_MODE`) before the webview starts: Auto (on for NVIDIA under Wayland or after a failed test), On or Off in Settings → Graphics. Not tried on an NVIDIA machine.*
- [x] **Editor core: CodeMirror 6** (decided, §2.5 R14); implement it with debounced atomic saves and the micro-versioning reverse-delta engine. *Status: CodeMirror 6 with atomic saves, debounced autosave and local file history: every save is a version with diff and restore (`crates/mn-history`, reverse line deltas).*
- [x] Markdown editor core with split source/preview, synchronized scroll, wiki-links and backlinks. *Status: preview beside the source with scroll sync, wiki-links (with create-on-click) and backlinks.*
- [x] Infinite horizontal ribbon layout engine with kinetic scrolling and column virtualization. *Status: momentum panning (middle-drag anywhere or drag the empty strip; `src/lib/kinetic.ts`); columns more than two screens away skip layout and paint (`content-visibility` toggled by an IntersectionObserver). Columns stay mounted so editors keep their state.*
- [x] Dynamic vertical sub-splitting with resizable gutters; column fullscreen (`Super+F`) and drag-reorder. *Status: stack a column under its neighbour (`Ctrl+K ↓`, unstack `Ctrl+K ↑` or double-click the gutter) with a draggable gutter; maximize with `Ctrl+K F` or a double-click on the tab; drag tabs to reorder, `Alt+Shift+←/→` too. `Super+F` unbound pending AUDIT.md decision #3.*
- [x] Multi-project virtual desktop manager (`Super+1..9`) with in-memory state switching (<15 ms) and `.maker/workspace.json` persistence. *Status: project desktops on `Ctrl+K 1`–`9` with persisted layouts (`Super` keys unbound pending AUDIT.md). The <15 ms switch is not measured.*
- [x] **Config Engine:** `.maker/config.json` loader, JSON-schema validation, `schema_version` migrations, per-project isolation; basic Settings Studio (`Ctrl+,`) with live toolchain discovery. *Status: `crates/mn-config`. Settings Studio is a column on `Ctrl+K S` (not `Ctrl+,`, see ADR 0003); toolchain discovery covers `arduino-cli` only.*
- [x] **Event Bus core:** Tokio broadcast bus, canonical topic registry, payload schema (§4.2.3); file and window events wired up. *Status: `crates/mn-events`; file, window, column, serial and compile/flash events wired.*
- [x] **File Engine core:** magic-byte sniffing, encoding auto-detection with override, BOM handling, line-ending detection/normalization, Trojan Source/invisible Unicode scanner, tree-sitter highlighting baseline. *Status: `crates/mn-file-engine`; the editor header has a "Reopen with encoding" picker (invalid UTF-8 is refused, not replaced). Highlighting uses CodeMirror Lezer grammars instead of tree-sitter (follows from §2.5 R14).*
- [x] **Omnisearch engine on plain SQLite FTS5 (§3.4.5):** rebuildable trigram index over notes and code, with no encryption yet. The encrypted `cache.db`, AST cache and preview blobs are scheduled in Phases 7–8. *Status: `crates/mn-search`.*
- [x] Read-only Git status panel via `git2-rs` (needed by v0.1; the full VCS adapter stays in Phase 6). *Status: `crates/mn-vcs`, shown in the file tree and status bar.*
- [x] Backup & Snapshot Manager (`.tar.zst`, pre-action snapshots, point-in-time restore). *Status: snapshots column on `Ctrl+K H` with whole-project and per-file restore (`crates/mn-history::backup`). Automatic snapshots before VCS merges and routing changes, and as a trigger action.*
- [x] Central Project Dashboard (project creation, recent files, template picker stub). *Status: welcome screen with recent projects, recent files, and new projects from templates (with optional Git init).*
- [x] *Moved to Phase 8 and done there:* selective per-note encryption (`#encrypted`).
- [x] **Benchmark harness in CI from day one** for the §2.3 budgets and §7.1 tests. *Status: `crates/mn-bench` measures Rust hot paths; `--check crates/mn-bench/budgets.json` fails CI when a p95 ceiling is exceeded. Ceilings are first values from a developer machine; frontend frame times are not measured. The workflow has not run on GitHub.*

### Phase 2: Visual Workspaces (Markdown Mindmaps & Kanban) & Advanced File Tools
- [x] Bi-directional Markdown AST parser mapping indented lists/headings to mindmap node trees (Markmap/d3). *Status: `mn-markdown::outline` (tree, rename, add, delete, move with re-indenting, cycle checks) and an SVG view (`MindmapColumn.svelte`, layout in `src/lib/mindmap.ts`). No Markmap/d3 dependency: the tidy-tree layout is in-house.*
- [x] Mindmap canvas with zoom, pan, drag-and-drop restructuring, folding, badges, and SVG/PNG/PDF export. *Status: all done and exercised end to end; PDF is a single-page image PDF (`src/lib/pdfwriter.ts`), not vector.*
- [x] Markdown Kanban parser (`## Heading` → column, `- [ ]` → card) with drag-and-drop, heading rewriting, metadata chips, sub-task progress, and board/raw toggle. *Status: `mn-markdown::kanban` plus `KanbanColumn.svelte`: drag-and-drop cards, column rename/reorder, chips, sub-task progress, Source toggle. Unit-tested on text; the drag UI has not been exercised in a window.*
- [x] Multi-project global task aggregator and **Unified Engineering Calendar, Task Studio & Automated Event Triggers (§3.7.3–§3.7.4):** Multi-view planner (Month, Week, Day, Agenda, Gantt/Timeline) bi-directionally synchronized with Markdown `- [ ]` tasks and CalDAV / `.ics` integration; shop maintenance schedulers (3D printer lubrication, desiccant bake, solder paste shelf-life, LiPo conditioning); event triggers are enabled per target as it ships (compile/flash after Phase 5, multi-VCS commits after Phase 6, SCPI sweeps after Phase 10, AI budget actions after Phase 8). Until then only markdown-task reminders run. *Status: task aggregator (`Ctrl+K T`); calendar column (`Ctrl+K C`) with Month, Week, Day, Agenda and Timeline views; `start:`/`🛫` dates give tasks a span in the Timeline; drag a task to another day or edit due/start/done from the calendar (written back to the Markdown line); maintenance with "Done" persisted; `.ics` export and import display; CalDAV two-way sync of dated tasks as VTODO (`crates/mn-planner::caldav`: local edits win unless both sides changed, which is shown as a conflict; new remote items go to `calendar-inbox.md`; password in the OS keychain); triggers (`.maker/triggers.json`: time or event rules → render a template, open a note, notify or snapshot; 30 s scheduler; run log). By the safety invariant, triggers cannot flash, run tools, or change power, heater, motor or relay outputs. Tested against a fake CalDAV server, not a real one.*
- [x] **File Engine tools:** virtual archive inspector (`.zip`, `.tar.*`, `.7z`; `.rar` read-only), hex grid with type inspector, entropy graph and binary diff, virtualized structured-data grid (`.csv`, `.parquet`, `.json`, …). *Status: `crates/mn-file-tools` + `InspectorColumn.svelte`: in-place listing and entry preview for zip, tar, tar.gz, tar.zst, tar.xz and 7z (16 MiB preview cap); `.rar` read-only through an installed `bsdtar` or `7z` (no unrar code bundled; neither installed → a clear error); paged hex view with offset jump; LE/BE type inspector; per-block entropy graph; binary diff with byte-aligned ranges plus an insert/delete-aware edit list for files up to 2 MiB; paged CSV/TSV/JSON/NDJSON/Parquet grid (Parquet via the `parquet` crate, no Arrow).*
- [x] **Document Cleanup Workbench** (`Ctrl+Shift+T`): formatters, whitespace/ANSI sanitizers, line tools, case converters, encoders/radix tools, hash workbench, regex extraction. *Status: `crates/mn-workbench` + `WorkbenchColumn.svelte` on `Ctrl+K B` (ADR 0003 forbids `Ctrl+Shift+T`). Formatters (clang-format, rustfmt, ruff, shfmt) run if installed and show as unavailable otherwise. Editors send their selection with "Clean…".*

### Phase 3: Templating & Report Generator (AI Hooks Stubbed)
- [x] Sandboxed Minijinja engine in the Rust backend with async filter support. *Status: `crates/mn-template`: no loader (no include/import), fuel limit, 1 MiB transclusion cap. Filters are synchronous; renders run on a blocking worker thread so the UI never waits, which covers the purpose of async filters.*
- [x] Interactive input-form generator (`{{ input.x | prompt(...) }}`). *Status: label, `default=` and `choices=`; the dry run collects fields and the playground renders a form.*
- [x] File transclusion (`{{ file.read(...) }}`, `{{ files.match(...) }}`) honoring the context boundary globs. *Status: deny-wins allow/deny globs (default denies `.env*`, keys, `.git`, `.maker/secrets`, `.maker/vault`); path escapes and symlinks out of the root are refused. Also `file.exists`.*
- [x] Define the `AiProvider` trait and register `{{ ai.prompt(...) }}`; until Phase 8 it returns a clear "no AI provider configured" result so templates still render.
- [x] Live template playground with dry-run preview and token-cost estimator (estimates activate once providers exist). *Status: `TemplatesColumn.svelte` on `Ctrl+K R`; dry runs never send AI calls; token estimate is 4 characters per token until providers report counts. Render & save writes the output file; edited templates save to `.maker/templates/`.*
- [x] Built-in templates: firmware API docs, hardware test report, changelog, BOM synthesizer (BOM pricing completes in Phase 9). *Status: BOM totals use a `unit_cost` CSV column until the inventory database exists.*

### Phase 4: Universal Transfer Hub, Wireless MCU OTA & Slicer Ingest
- [x] Central transfer queue drawer with chunked progress, retry, and failure states; `on_transfer_*` events. *Status: Transfers column (`Ctrl+K X`): progress, cancel, retry with resume; `on_transfer_*` events (ADR 0009).*
- [x] **Universal Multi-Protocol Internet Transfer Engine (§3.8.6):** Asynchronous non-blocking transfer worker pool in Rust supporting HTTP/1.1, HTTP/2, HTTP/3 (QUIC), FTP/FTPS (explicit TLS), SFTP/SCP, WebDAV remote mounts, Rsync differential delta-transfers, AWS S3 / MinIO compatible object storage, TFTP client/server for PXE and network recovery, MQTT v3.1.1/v5.0, CoAP, embedded BitTorrent engine, and IPFS gateway client. *Status: `mn-transfer::endpoint`: FTP and explicit FTPS (`suppaftp`), WebDAV, S3/MinIO (in-house SigV4), TFTP client and server, rsync (installed binary), MQTT publish/subscribe (`rumqttc`), HTTP/1.1 and HTTP/2 downloads, `ipfs://` through a gateway. Saved endpoints with browse/get/put in the Transfers column (Remote, MQTT tabs). SFTP/SCP stays in the Remote lab. Cut by ADR 0012: HTTP/3, BitTorrent, CoAP, native IPFS.*
- [x] **Zero-Config Local P2P Discovery & Lan-Drop Sharing Engine (§3.8.7):** mDNS/DNS-SD (`_makers-notebook._tcp`), BLE proximity beaconing, Ed25519 node identities, LocalSend/AirDrop-style end-to-end encrypted direct peer transfers (TLS 1.3/Noise Protocol + ChaCha20-Poly1305), visual SAS PIN / QR-code pairing verification, 1-click ribbon file/project drop, and BitTorrent Local Peer Discovery (LPD) LAN swarming. *Status: `mn-transfer::landrop` + Lan-Drop tab: mDNS `_makers-notebook._tcp` while receiving, Ed25519 identities, signed X25519 handshake, ChaCha20-Poly1305 per direction, 6-digit code on both screens, explicit accept, checksum-verified files into `lan-drop/` (ADR 0012). Instead of TLS 1.3/Noise: an equivalent small handshake. Cut: BLE beacons, SSDP, LPD swarming, QR pairing. Scope: active attackers are caught only when users compare the code.*
- [x] Wireless MCU OTA engine: ESP32 ArduinoOTA/ElegantOTA, RP2040 Pico W, STM32 HTTP boot, mDNS discovery. *Status: native ArduinoOTA (ESP32/ESP8266, password challenge), ElegantOTA v3 and multipart HTTP update pages; mDNS discovery. Pico W and STM32 only through an HTTP bootloader that accepts a multipart POST.*
- [x] Chunked HTTP/HTTPS downloader with pause/resume and SHA-256 verification; background toolchain download and extraction wired to Settings Studio installs. *Status: resume and SHA-256 verification; arduino-cli install verified against the release checksums. Single stream, not segmented.*
- [x] 1-click external slicer launch (`Ctrl+Shift+S`) and slicer output watcher that parses G-code header metadata (print time, filament usage, layers, temps); does not require the Phase 7 viewer. *Status: `Ctrl+Shift+S`; OrcaSlicer, PrusaSlicer, Bambu Studio, SuperSlicer, Cura; header summaries for PrusaSlicer/Orca/Bambu/Cura G-code.*
- [x] Printer telemetry listener (Moonraker / OctoPrint / Bambu MQTT) emitting `on_print_*` events; automated print-finish webcam snapshot into `docs/build_log.md`. *Status: Moonraker and OctoPrint by HTTP polling, Bambu Lab over MQTT/TLS with the certificate pinned on first use (read-only; ADR 0012); `on_print_*` events, webcam snapshot and `docs/build_log.md` entry on finish or stop (Bambu: snapshot only with a configured URL).*
- [x] Optional pre-sliced calibration G-code re-run dispatch (fallback only, honoring the slicer boundary in §3.8.1). *Status: Moonraker and OctoPrint, after a confirmation prompt; refused while printing.*
- *Moved out:* SFTP batch queue and remote config editing → Phase 6 (needs the SSH stack); Spoolman auto-deduction → Phase 9 (needs the inventory database).

### Phase 5: Embedded Code Studio, Arduino CLI & Disassembly
- [-] Embed `arduino-cli` via its gRPC daemon in the Rust backend (§2.5 R15). *Status: closed by decision (ADR 0010): `arduino-cli --json` (`crates/mn-arduino`) covers compile, upload, board, core, library and compilation-database operations without a long-running daemon.*
- [x] Board & port selector with auto-detection; Board Manager and Library Manager with registry search. *Status: `mn-arduino::manage` + Boards & libraries column (`Ctrl+K K`): connected board detection, searchable board picker with menu options (`board details -b <fqbn>`), Board Manager (`core search`/`list`/`install`/`uninstall`), Library Manager (`lib search`/`list`/`install`/`uninstall`), index update.*
- [x] One-click Verify & Upload with structured diagnostics and `on_compile_*` / `on_flash_*` events. *Status: diagnostics open the file at the error line. Tested on an Uno-compatible board (2341:0043) by `crates/mn-arduino/tests/hardware.rs` and the hardware section of `tests/e2e/run.py`. Upload uses `arduino-cli compile --upload`; plain `upload` flashed the last build, which was stale or missing (found by the hardware test).*
- [x] Smart serial handoff: release the serial monitor before upload and reclaim it within 100 ms after. *Status: measured on an Uno: port reclaimed 0.3–0.95 ms after upload returns (three runs); first line from the new firmware about 1.6 s later (bootloader delay). The UI test uploads an edited sketch while monitoring and checks the monitor reconnects to the new firmware. On open, the monitor discards bytes the USB bridge replays from before the open, so no partial lines reach the log or plotter.*
- [x] PlatformIO project detection and task runner (`pio run`, `pio run -t upload`). *Status: `mn-build::pio` detects `platformio.ini` and parses environments, boards and frameworks; `mn-build::plan` runs `pio run` / `-t upload` with environment, custom INI and upload port.*
- [x] Clangd C/C++ LSP over WebSocket/stdio for navigation and diagnostics. *Status: `crates/mn-lsp` (one `clangd` child process per project over stdio) + `src/lib/lsp.ts` CodeMirror 6 extension: live error/warning underlines, hover docs, completion and go-to-definition (`F12` or `Ctrl+click`). For Arduino sketches, `mn_lsp::compdb::rewrite_arduino` rewrites `arduino-cli compile --only-compilation-database` output so `.ino` and sketch files resolve with `Arduino.h`.*
- [x] Embedded host PTY terminal (xterm.js + `portable-pty`) with tabs and ribbon splits. *Status: `crates/mn-pty`; terminals open as tabs in the bottom dock (`Ctrl+K J`), start in the project folder with `$SHELL`, and keep running while the tab is hidden or the dock is minimized. The terminal tab’s up arrow moves the running shell into the ribbon, where it can be stacked and resized. Moving it back keeps its scrollback and process.*
- [x] Compiled binary inspector for `.elf`/`.hex`/`.bin` (memory-section bars, symbol size tree, `objdump` disassembly). *Status: `crates/mn-binary` + `BinaryColumn.svelte`: ELF32/ELF64 section classification and Flash/RAM summary bars, sorted `.symtab` symbol table, Intel HEX segment parser, and `objdump` disassembly per symbol or full file (auto-discovers arch-specific `objdump` on `PATH` and in `~/.arduino15/packages`).*
- [x] Build backends from the Config Engine: `cmake`, `make`, `cargo`, `custom_script` runners with regex error parsing. *Status: `crates/mn-build`: streaming step runner (`build://line`), GCC/Clang text diagnostics, Cargo JSON diagnostics and user `error_regex` with named groups; configurable in Settings (`Ctrl+K S`).*

### Phase 6: Multi-VCS Hub (Git, jj, Fossil) & Remote Lab
- [x] VCS adapter trait; interactive commit graph, staging, stashing, diff inspector, fast branch switcher (`Ctrl+B`), AI commit-message hook (active once Phase 8 lands). *Status: Version control column (`Ctrl+K G`; `Ctrl+B` reserved by ADR 0003): commit graph, staging and stash (Git), undo (jj, Fossil), redo (jj), branches, diff viewer, AI "Suggest message", remotes with fetch/pull/push, tags (Git, Fossil), merge with a conflict panel (ours/theirs/mark resolved/abort; snapshot taken first). Network operations use each engine's CLI, so the SSH agent and credential helpers work; a vault key can be bound per remote URL.*
- [x] Git via `git2-rs`; Jujutsu via a **pinned** `jj-lib` behind the adapter with `jj` CLI fallback (§2.5 R7); auto working-copy commits and `jj op log` undo/redo. *Status: Git on git2; jj through the CLI only (no `jj-lib`: its API is unstable, and machine-readable templates give a stable contract). Tested against jj 0.47.1. Undo and redo use the jj operation log.*
- [x] Fossil via the **`fossil` CLI** (§2.5 R8). *Status: tested against Fossil 2.28. History is read with SQL; free-text fields are hex-encoded because `fossil sql` escapes control characters.*
- [x] Path-based multi-VCS routing engine (`.maker/vcs_routing.json`) and coordinated multi-commit across the enabled engines, with tests for zero metadata cross-contamination. *Status: `mn-vcs::routing`. Parent engines ignore child routes through local, untracked settings (`.git/info/exclude`, jj `snapshot.auto-track`, Fossil `ignore-glob`). Tested Git-root and jj-root layouts at crate level and through the UI. A coordinated commit is not atomic across engines: it preflights every route, then reports each route's result.*
- [x] Embedded SSH terminal (`russh` + xterm.js); SFTP remote browser with CodeMirror 6/CodeMirror live editing; **SFTP batch transfer queue** with resume and conflict handling (moved from Phase 4); SSH port-forward helper. *Status: `crates/mn-remote` + Remote lab column (`Ctrl+K L`). Host keys are checked against the app's own known-hosts file (trust on first use after showing the fingerprint; a changed key is always refused). Saves are atomic and keep file permissions. Tested against a private OpenSSH server (crate test and UI test). Password auth is implemented but untested here (a non-root test sshd cannot check passwords). No SSH agent or jump-host support yet.*
- [x] Encrypted SSH Key Vault: OS keychain/AES-256-GCM vault, Ed25519/RSA generation and import, `ssh-copy-id`, per-host and per-Git-remote key association. *Status: `crates/mn-keyvault`: AES-256-GCM vault under Argon2id, Ed25519/RSA generation, import/export, `ssh-copy-id`, per-host keys, and per-Git-remote keys now used for fetch/pull/push (written to a 0600 temp file for the one command, then wiped). The vault passphrase can be remembered in the OS keychain (opt-in, "Forget keychain" removes it; Secret Service, macOS Keychain, Windows Credential Manager via `keyring`). Scope: anyone using the unlocked login session can read that entry.*
- *Deferred to Phase 13:* SVN and Perforce locking, Sapling, Mercurial.

### Phase 7: Parametric 3D CAD Studio (Manifold Engine & Library Manager)
- [x] OpenSCAD WASM with Manifold in a worker; benchmark threaded vs single-threaded (§2.5 R4–R5). *Status: OpenSCAD 2025.01.19 WASM with `--backend=manifold` in a Web Worker, keyed render queue (ADR 0005). Benchmark finding (ADR 0013): WebKitGTK 2.54 reports `crossOriginIsolated` but has no `SharedArrayBuffer`, so the threaded build cannot run; single-threaded renders the test model in about 150 ms. The e2e suite prints the capability on every run.*
- [x] Three.js viewport (WebGL2 baseline, WebGPU optional) with offscreen rendering and 60 fps budget. *Status: Three.js on WebGL2, render on demand. Measured (ADR 0013): 1,048,578 drawn triangles orbit at p95 7.0 ms against the 16.7 ms budget, checked in the e2e suite, so offscreen (worker) rendering is not needed. WebGPU: not exposed by WebKitGTK 2.54, so no WebGPU path was built or tested; the self-test records it.*
- [x] Parameter Customizer from OpenSCAD annotation comments. *Status: `mn-cad::customizer`: sliders, dropdowns (labelled), checkboxes, numbers, strings with max length, vectors, `/* [Group] */` tabs, `Hidden`. Values persist per file and are passed as `-D` (only known names).*
- [x] Measurement calipers and cross-section clipping planes. *Status: two-click point measurement with Δx/Δy/Δz; X/Y/Z section plane with cut faces shown in a contrasting colour. Clicks within 8 CSS pixels snap to a vertex or edge of the picked triangle. Shift-click measures the exact surface point.*
- [x] Multi-format viewer: STL, 3MF, OBJ; STEP via a lazy-loaded OpenCASCADE WASM module (size-gated). *Status: STL (ASCII/binary), OBJ and 3MF viewer with size, volume and bed check. STEP through `occt-import-js` 0.0.23 (LGPL-2.1) in a worker loaded on first use; 64 MiB gate; not tested on large assemblies.*
- [x] Layer-by-layer G-code toolpath inspector and print-volume bounds checker. *Status: `mn-cad::gcode` (absolute/relative XYZ and E, inches, G92, slicer header metadata); layer slider, travel toggle, bed check against `cad.bed` in `.maker/config.json` (default 220×220×250). G2/G3 preview supports planar and single-turn helical moves in G17/G18/G19, incremental or absolute IJK centers (including full circles), and signed R for minor/major arcs. Extrusion bounds include swept extrema, including dips below the bed. Feed-time estimates use arc or helix length. Parser integration tests cover all three planes, center modes, signed radii, and chord fallback. Invalid geometry and multi-turn arcs fall back to a chord with a warning. The selected layer shows optional negative-E and bare G10 retraction markers and extrusion heatmaps for commanded speed (mm/s) and estimated flow (mm³/s). Flow uses the slicer’s single filament_diameter value and the move length. Unknown samples appear gray.*
- [x] OpenSCAD Library Manager with 1-click install and bundled offline libraries (BOSL2, NopSCADlib, Round-Anything, Catch'n'Hole, Gridfinity, YAPP); library-aware autocomplete/hover. *Status: catalog with 1-click install, library-aware autocomplete/hover, and offline use without bundling (ADR 0013): "Add to project" copies a library into `.maker/libraries/` (searched first, can be committed), and Export/Import bundle moves installed libraries as a `.tar.zst` to machines without internet. Libraries are not shipped inside the app (size, GPL/LGPL licences).*
- [x] Visual 3D CAD diff and KiCad schematic/PCB visual diff (moved from Phase 6; needs the viewer and a VCS to diff against). *Status: `Vcs::file_at`/`file_history` for Git, jj and Fossil; mesh/SCAD overlay diff with delta summary (`mn-cad::meshdiff`); KiCad 6–9 PCB and schematic parser, SVG renderer and reference-keyed diff (`crates/mn-kicad`). For old OpenSCAD renders, the owning VCS adapter supplies the model, transitive literal `include`/`use` files, and literal mesh imports at the selected revision. Relative paths resolve from the including file, followed by the route’s versioned `.maker/libraries` and installed libraries (current versions). Missing dependencies, root escapes and cross-route reads report errors. Git, jj and Fossil repository fixtures cover changed and deleted nested dependencies, a versioned library, a working-tree-only dependency, and parent traversal. Computed import paths are outside this coverage. PCB previews and diffs draw board text, visible footprint text and positioned properties, stored dimension labels, aligned and orthogonal measurement lines and arrows, center marks, and legacy dimension strokes. Leader and radial dimensions show their defining segment. Zones show their boundary and saved polygon fills on the recorded fill layers. The working-tree schematic viewer opens nested sheets relative to their parent, tracks reused sheets by instance path, and disables missing, out-of-project and recursive links. Revision overlays navigate nested and reused schematic instances, comparing the selected sheet against its counterpart in the owning VCS revision. The schematic picker includes the 30 most recent route commits (including child-only edits) plus recent root-file history. The overlay reports changes per selected sheet, supports one-sided roots and instances, and reports broken links and route escapes. Desktop Git fixtures exercise the revision picker, two instances of a shared child, added and removed roots and instances, a missing child file, an external symlink, and a nested VCS route. Copper refilling and exact KiCad text typography remain open.*
- [x] Slicer handoff polish: 3MF export with metadata, using the Phase 4 watcher. *Status: 3MF export with title, source and customizer metadata; the Phase 4 slicer handoff (`Ctrl+Shift+S`) opens it and watches for the G-code.*
- [x] **Visual Box, Bin & Enclosure Studio ("Hinged Box & Bin Maker", §3.12.5):** Direct 3D on-mesh interactive dimension badges (`Width`, `Depth`, `Height`, `Wall`), draggable arrow handles, recursive compartment subdivision (`+ Column`, `+ Cross-divider`) with interactive divider position handles, section removal, and synchronized "Open box", "Closed box", and "Print layout" view modes with bidirectional OpenSCAD code sync. *Status: Box studio (`Ctrl+K Z`, ADR 0011) plus (ADR 0013) draggable Width/Depth/Height/Wall badges on the 3D model that write the parameter block, and custom outlines from SVG or DXF (`$mn_outline`, curves sampled), with dividers clipped to the outline. Open/Closed/Print layout views. Nested divider positions can be dragged in the 3D view. Closed SVG compound paths and closed DXF polylines support one outer boundary with holes and nested islands. Contours that cross or touch are rejected. Earlier single-contour studio files retain their flat point list. The floorplan, shell, lid and dividers follow the same contours.*
- [x] **Composable Stackable Box & Enclosure OpenSCAD Library (`mn_box.scad`, §3.12.6):** Modular preset functions for shells, print-in-place hinges, pinned hinges, tactile snap latches, magnetic pockets, scoop-bottom dividers, and Gridfinity adapters. *Status: `crates/mn-cad/scad/mn_box.scad`, bundled and installed at startup: shells with draft, lids, recursive dividers with scoops, print-in-place and pinned hinges, snap latches, magnet pockets, sliding lid, Gridfinity feet with magnets, gasket channel, insert bosses and label slots; all render as valid 2-manifolds with native OpenSCAD 2021 and the built-in 2025 engine.*

### Phase 8: Dual-Tier AI, Hardware MCP & Hardened Response Vault
- [x] Implement the `AiProvider` trait, **model registry** supporting arbitrary local weights (0.5B to 70B+ MoE, GGUF/SafeTensors/ONNX, CUDA/ROCm/Metal/Vulkan/mmap), and seamless local ↔ cloud switching for chat (`Ctrl+M`) and autocomplete (`Ctrl+Shift+M`) with speculative decoding; wire `{{ ai.prompt(...) }}` from Phase 3. *Status: `AiProvider`, registry (`registry:<alias>`, T1–T3, `provider/model`), discovery, and local ↔ cloud switching for chat and ghost text (`Ctrl+Shift+M`) are done. Weight formats and GPU backends belong to the external local server (Ollama, LM Studio, llama.cpp server, vLLM). Closed by decision (ADR 0006): speculative decoding. `Ctrl+M` stays unbound (ADR 0003 leader keymap; the chat header switches models).*
- [x] Embed `llama.cpp` runtime with model selector/benchmark UI for sub-50 ms ghost-text; TTFT/TPS telemetry sparkline. *Status: TTFT and tokens/s sparklines for recent chat replies and ghost-text suggestions in the chat header (`src/lib/latency.ts`; numbers only, kept per user). Closed by decision (ADR 0006): an embedded `llama.cpp` runtime and its benchmark UI; local models run in an external server, so sub-50 ms ghost text depends on that server.*
- [x] **Privacy Firewall** (deny-wins globs, context radius), sensitive-file masking, and Live Payload Inspector — built before any cloud provider is enabled. *Status: `crates/mn-privacy`; Payload Inspector in the chat column; every request path (chat, ghost text, commit message, summary, templates) goes through it.*
- [x] Cloud chat panel with context chips and inline diff reviewer. *Status: chat column on `Ctrl+K A` with `@file`, `@selection`, `@git-diff`, `@serial-log`, threads, attribution and per-hunk diff review. Exercised end to end against a local mock server.*
- [x] **Account Pool & Failover Engine:** credential vault, quota/rate-limit telemetry, fallback matrix, cooldown scheduler; API keys first-class; subscription rotation opt-in with warning; failover never crosses a privacy boundary (§3.13.5, §2.5 R10). *Status: `mn-ai::pool`. API keys and local endpoints only: subscription rotation is not offered at all, and OAuth-style tokens are rejected. Keys live in the Response Vault. Covered by mock-server tests, not by a real provider.*
- [x] Hardened Response Vault: ChaCha20-Poly1305 + zstd, Argon2id passphrase, FIDO2/YubiKey token, `mlock`, `zeroize`, panic switch, retention/shredding. *Status: `crates/mn-vault`: ChaCha20-Poly1305 over zstd-compressed records (64 MiB decompression cap), Argon2id passphrase and recovery key, best-effort `mlock`, `zeroize`, idle lock, panic lock, retention purge with shredding, opt-in OS keychain unlock. Closed by decision (ADR 0006): FIDO2/YubiKey unlock.*
- [x] Selective note encryption (`#encrypted`) with passphrase, recovery key and in-memory decryption (moved from Phase 1). *Status: ASCII-armored ciphertext on disk, decrypted in memory only, excluded from search, history and AI context.*
- [x] MCP client and MCP hardware server with per-device safety profiles and per-session approval; serial/read-only tools first, SCPI/power tools arrive with their Phase 10 drivers. *Status: `crates/mn-mcp`: gateway with schema validation, safety classes, per-session approval, audit log; stdio server binary and stdio client for external servers. Tools: file read/search, serial capture, VCS diff, toolchain verify, firmware flash. Streamable-HTTP servers and `render_cad_assembly` are not supported.*
- [x] Dual human/AI environments (ephemeral worktrees) with merge inspector; optional `.maker/ai/` metadata sidecars with `ai_metadata: false` kill switch. *Status: built as an overlay sandbox outside the project with a merge inspector (ADR 0007), not VCS worktrees; sandboxed changes cannot be built or run in isolation. `.maker/ai/meta/` sidecars (file summaries) with the `ai_metadata: false` kill switch.*
- [x] **Cybernetic Co-Creation Master Toggle & Cascading Model Router:** Global hardware hotkey (`Super+Shift+A`) and header toggle for instant zero-drain standby (`thread::park`, zero background CPU/RAM overhead); real-time task difficulty router (sub-5ms custom ONNX head classifier / 0.5B routing model); 4-tier cascading model escalation ladder (Level 0 Hard Logic <1ms $0 -> Level 1 Tiny Local SLM 0.5B-1.5B -> Level 2 Mid-Tier 7B-14B -> Level 3 Frontier Reasoning); automated self-healing retry loop (bumps model up on compile/syntax failure, de-escalates to Level 0/1 for formatting/refactoring). *Status: Co-Creation switch with zero-drain standby (`Ctrl+K I`, status bar, Settings: timers stopped, requests cancelled, backend refuses completions) and the hard-logic gate (`mn-calc`, 0 tokens). `Super+Shift+A` unbound pending AUDIT.md. Closed by decision (ADR 0006): the learned difficulty router and automatic escalation ladder; the user picks the model.*
- [-] **AI Token Allocation, Autonomous Project Sprints & "Token Dump" Studio (§3.7.5):** Scheduled overnight and idle-time autonomous AI work sessions with hard project/milestone token and dollar caps (`.maker/ai_budget.json`), token dump ROI optimizer prioritizing high-value deliverables (unit test suites, C++ refactoring, formal reports) while pruning deterministic chores to Layer 0 hard logic, and live token burn-down velocity gauges. *Status: hard daily/monthly token and dollar caps (`.maker/ai_budget.json`), usage ledger, gauges, 90% warning. Closed by decision (ADR 0006): scheduled and autonomous sprints and the dump optimizer, which would run AI work unattended.*
- *Deferred to Phase 13:* microVM / hardware-enclave key daemon.

### Phase 9: Material Inventory, Gridfinity, Webhooks & Camera Scanning
- [x] High-speed stockroom database (`inventory.db`) with parametric passives, semiconductor packages, fastener specs, and raw stock catalogs. *Status: `crates/mn-inventory`; one stockroom per user by default (ADR 0008). Raw-stock catalogues are plain parts with categories; no bundled catalogue data.*
- [x] Project BOM engine with `@part-sku` links, hierarchical sub-assemblies, variant tags, cost optimization, and automated reserve/deduct workflow on `Prototype` → `Built`. *Status: Markdown and CSV BOMs, sub-assemblies, variants, price-break volume costs, builds planned → prototype → built (ADR 0008).*
- [x] **"Kit Buildability" calculator & shortage forecaster** (computes batch buildability count and bottleneck parts). *Status: buildability, bottlenecks and shortages per BOM and per build.*
- [x] **Parametric replacement & drop-in alternative suggester** (pinout-compatible cross-referencing for out-of-stock components). *Status: passives and fasteners by parameters; ICs only within user-declared pin groups (no pinout inference).*
- [x] **Distributor 2D DataMatrix (ECC200) & QR barcode decoder** (instant receiving for DigiKey, Mouser, LCSC bag labels) and packing slip CSV ingest. *Status: scanner text plus images (ADR 0014): `rxing` decodes DataMatrix, QR and 1D codes from a project image or a webcam frame into the scan box; DigiKey/Mouser/LCSC packing-slip CSVs.*
- [x] **Live sourcing intelligence feeds** (Octopart/FindChips API, price breaks, lead times, and lifecycle status: Active/NRND/EOL). *Status: Mouser Search API and Octopart via Nexar with the user's own keys (ADR 0014): stock, MOQ, lead time, lifecycle and price breaks per part ("Prices"), and "use" copies lifecycle, datasheet and unit price into the part. FindChips not built (Nexar aggregates distributors).*
- [x] **Outbound and Inbound Webhooks:** signed HMAC-SHA256 outbound webhooks (`inventory.stock_changed`, `inventory.low_stock_alert`, `inventory.bom_reserved`, `inventory.part_scanned`, `inventory.spool_depleted`) with retry backoff, alongside local HTTP inbound receiving listener and real-time WebSocket telemetry stream. *Status: signed outbound webhooks with retry; local API (ADR 0014, off by default, token required): read-only REST, WebSocket event stream, and HMAC-signed inbound webhooks published as `on_webhook_receive`.*
- [x] **Pick-to-Light & Put-to-Light hardware bridge:** addressable LED strip driver (WLED / WS2812B) for visual bin illumination during BOM picking and stock receiving. *Status: WLED JSON API: "Light" lights the bins holding a part by their LED index, "All off" clears (ADR 0014). Not tried with a real controller.*
- [x] **USB digital counting scale bridge** (piece-weight tare calibration) and SMD cut-tape length-to-count calculator. *Status: serial scale reader with A&D/Kern/Ohaus/generic line formats and unit conversion, plus the cut-tape and count-by-weight calculators (ADR 0014). Tested with a pseudo-terminal, not a physical scale.*
- [x] **Consumables & MSL moisture tracking:** JEDEC J-STD-033 floor-life exposure timers, desiccant bake logs, and chemical expiry alerts (solder paste, epoxy, flux). *Status: MSL open/reseal/bake per lot, expiry alerts. Dry-cabinet sensors not integrated.*
- [x] **Spoolman integration, NFC/RFID spool tags, AMS/MMU slot mapping, and print-finish filament auto-deduction**. *Status: spools, slot mapping and print-finish deduction; Spoolman import with linked usage reports; NFC tag UIDs through any PC/SC reader, loaded at run time (ADR 0014). NFC not tried with a physical reader.*
- [x] Hierarchical storage tree and 42 mm Gridfinity bin model; snap-in dual-color label generator (`gflabel`) and printable tape layouts (Brother P-Touch/Dymo). *Status: storage tree, Gridfinity baseplates and bins with fit checks, SVG tape and bin labels, and printable two-colour 3D labels as OpenSCAD files (gflabel-style; ADR 0014).*
- [x] Camera barcode/QR scanner (desktop webcam; mobile arrives with Phase 11). *Status: webcam capture (`getUserMedia`) or a photo in the project, decoded on this computer with `rxing` (ADR 0014). Camera availability depends on the webview's permission support; mobile waits for Phase 11.*
- [x] Blind cycle counting audit mode and prototyping scrap / "magic smoke" failure rate tracking. *Status: blind count sheets with reconciliation; scrap causes and failure rates.*
- [x] InvenTree bi-directional REST sync adapter and legacy PartKeepr database importer. *Status: InvenTree pull (new parts plus stock, links existing parts, reports count differences) and push (stocktake for linked parts with one stock item); PartKeepr CSV export import. No direct PartKeepr MySQL import (ADR 0014).*

### Phase 10: Hardware Lab Bench, Instruments & Maker Tools
- [x] Native USB serial monitor (DTR/RTS, line endings, timestamps; auto-baud) and real-time multi-channel plotter with CSV logger — **also shipped early for v0.1**. *Status: monitor, DTR reset pulse, DTR and RTS toggles, send line endings, per-line arrival timestamps (shown with the Time toggle), plotter, CSV logger, and Auto baud detection (listens at 9 common rates for 0.7 s each and picks the one whose bytes look like text; it never writes to the device). Auto-baud is tested on a pty, which ignores the rate, so how well it ranks real wrong-rate garbage has only been checked against sample bytes.*
- [x] Universal Bluetooth (BLE) Hardware Bridge & Protocol Dissector (§3.14.6): Cross-platform BLE engine (`btleplug` in Rust + WebBluetooth fallback), interactive GATT Explorer & live notification stream packet sniffer (`Ctrl+Shift+B`), automated framing/CRC/checksum candidate cracker (testing 20+ algorithms concurrently), visual 7-segment LCD / BCD nibble mapper for DMM ASICs (FS9721, DTM0660), sandboxed QuickJS/Wasmtime packet decoder execution, AI-assisted packet reverse-engineering assistant, and community BLE driver registry (`.maker-ble-driver.json`) with 40+ bundled multimeter profiles. *Status (ADR 0015): `mn-ble` on `btleplug` (BlueZ/WinRT/CoreBluetooth); `.maker-ble-driver.json` drivers (`lcd7` segment-LCD meters, `number` binary fields) from project, user folder or built in; the ANENG AN9002 driver verified against a real meter. The Bench devices column (`Ctrl+Shift+E`) has a live readout, plot, min/max/mean and CSV log, plus a GATT explorer for reverse-engineering: raw stream, framing detection (fixed length, sync header), a per-byte static/dynamic map, a checksum cracker over 14 sums and CRC-8/16 variants with byte position and range, and capture CSV export. Readings publish `on_ble_value` and are available to the AI through the read-only MCP tool `read_ble_multimeter`. Read/notify only. **Not built:** WebBluetooth (it arrives with the PWA in Phase 11), writes to devices, advertisement-data parsing (`on_ble_advertisement` stays v1.0), the visual 7-segment drag mapper, sandboxed script parsers, pcapng export and `@ble-meter` note embeds. Only one bundled driver (the AN9002), because unverified drivers for other meters would mis-read.*
- [x] Universal OBD-II & Automotive Telemetry Interface (§3.14.7): Multi-transport adapter bridge (USB Serial, Bluetooth SPP/BLE, Wi-Fi TCP port 35000), ELM327 v1.0–v2.3 & STN11xx/STN21xx auto-probing, SAE J1979 Mode 01–09 diagnostic pipeline, 50,000+ offline DTC library, custom vehicle profiles (`.maker-obd-profile.json`) with math formula decoders, EV/hybrid battery telemetry, interactive cluster HUD (`Ctrl+Shift+O`), and continuous CSV/Parquet data logger with GPS correlation. *Status: `crates/mn-obd`: ELM327/STN over USB serial (including paired Bluetooth SPP ports) or Wi-Fi TCP 35000. Tolerant AT init (ATZ/E0/L0/S0/H0/AT1/SP0), ISO-TP multi-frame joining, 35 standard mode 01 PIDs from the supported-PID bitmaps, VIN (mode 09), confirmed/pending/permanent codes (03/07/0A) with ~60 built-in generic descriptions plus `.maker/obd/dtc.csv`. Mode 04 clear needs two confirmations and is refused unless the car reports 0 km/h. `.maker-obd-profile.json` profiles add read-only PIDs (services 01/09/21/22 only) with an ECU header and a formula run by a sandboxed arithmetic parser. Lab tools → OBD-II has gauges, a chart, imperial units and CSV logging. MCP tools: `read_obd_pid`, `scan_vehicle_dtcs` (read-only) and `clear_vehicle_dtcs` (needs approval). **Not built:** the 50,000-code library (about 60 generic codes plus your CSV instead), bundled automaker profiles, freeze frame (02), mode 06, EV pack PIDs, SocketCAN, GPS correlation, Parquet, the radial cluster and `@obd-pid` note embeds. Tested against a simulated ELM327, not a car.*
- [x] **Universal Radio Programmer, Codeplug Studio & Open Firmware Flasher (§3.14.8):** Declarative codeplug schema (`.maker-radio-codeplug.json`), multi-cable USB Serial programming bridge (FTDI, CH340, CP2102, PL2303), CHIRP-compatible memory image drivers (`.img`, `.dat`, `.csv`) and binary serializers (Baofeng, Quansheng, AnyTone DMR, Yaesu, Icom, Kenwood, TYT, Retevis), cross-vendor codeplug migration engine with capability clamping, live RepeaterBook/RadioReference GPS directory sync, and hackable radio bootloader studio (Quansheng UV-K5/K6 custom firmwares Egzumer/IJV, 18–1300MHz wideband mod, 128x64 boot screen canvas, battery ADC calibrator). *Status: Lab tools → Radio programmer (`crates/mn-radio`). Vendor-neutral codeplug JSON (channel, duplex/offset/split/RX-only, mode, CTCSS/TSQL/DCS, power, skip, comment) in a grid editor with validation (standard tones, octal DCS, duplicates). CHIRP CSV import/export (also opens RepeaterBook's CHIRP exports). Radio profiles (Baofeng UV-5R, Quansheng UV-K5, AnyTone D878, Yaesu FT-60, TYT MD-380) check channel count, name length, RX/TX bands and modes, and show what would change before applying it. Quansheng UV-K5/K6 cable read: framing, XOR obfuscation and CRC-16/XMODEM written from the public protocol description; it saves the raw EEPROM image to `radio/` and decodes frequency, offset, direction, bandwidth and name. **Not built:** any write to a radio, firmware/bootloader flashing (both risk bricking without hardware to verify on), other vendors' clone protocols, the CHIRP `.img` format, live RepeaterBook/RadioReference queries (they need accounts) and DMR zone/contact models. UV-K5 is tested against a simulator built from the same protocol description, not a radio. **Baofeng UV-17Pro family (read-only, cable):** handshake, block reads and the XOR scrambling of the UV-17Pro/UV-21Pro family. It decodes the 32-byte channel records: BCD RX/TX, CTCSS/DCS (including inverted), power, wide/narrow, scan and names. **Verified on a real UV-21Pro:** three identical reads of 623 channels, matching an independent decode. Its Bluetooth LE serial service (FFE0/FFE1) did not answer the cable protocol, so BLE programming is not built until the vendor app's traffic is captured. Test data in the repository is synthetic; the real radio's channel list is never committed.*
- [x] **Software Defined Radio (SDR) Lab, Real-Time Waterfall & Multi-Protocol Decoder Suite (§3.14.9):** Native Rust SDR transports (RTL-SDR v3/v4, HackRF One, Airspy, PlutoSDR, LimeSDR, `rtl_tcp`), 60/120fps WebGPU waterfall and spectrum analyzer with SIMD FFT (2048–16384 pts), dynamic band plan overlays, analog demodulators (AM/NFM/WFM/USB/LSB/CW), DMR Tier I/II TDMA decoder with open vocoder pipeline, P25 Phase 1 C4FM/NAC decoder, ADS-B 1090MHz aircraft radar with OSM map overlay, AIS marine vessel tracker, ACARS/VDL2, NOAA APT false-color satellite image synchronizer, Meteor-M2 LRPT QPSK demodulator, ISS SSTV image decoder, APRS 1200/9600 AX.25 packet decoder/gateway, FT8/FT4 weak-signal engine, and 200+ ISM device decoders via integrated `rtl_433`. *Status: Lab tools → SDR lab (`mn-dsp::sdr` + `src-tauri/src/sdr.rs`).*
  - *Receiver: `rtl_tcp` client (any RTL-SDR v3/v4 through its own server, locally or on a Pi) with live retune of frequency, offset, mode, gain and squelch.*
  - *Display: about 15 spectrum frames a second (1024-bin Hann FFT) drawn as a spectrum line with band-plan overlay plus a scrolling waterfall; click to tune within the band.*
  - *Audio: two-stage channel filtering and NFM, WFM (75 µs de-emphasis), AM and true USB/LSB sideband selection, resampled to 48 kHz and played through WebAudio. Each mode is tested on synthesised signals, including USB passing and LSB rejecting an upper-sideband tone.*
  - *Recording: raw cu8 + SigMF metadata to `signals/`, which the Audio & I/Q inspector opens.*
  - *Decoders: ADS-B aircraft table from a dump1090/readsb SBS feed (port 30003), and `rtl_433` run as a separate program with JSON events.*
  - *Not built: HackRF, Airspy, PlutoSDR and LimeSDR drivers (SoapySDR), WebGPU rendering, DMR/P25 vocoders, AIS, ACARS/VDL2, NOAA APT, Meteor LRPT, SSTV and FT8 live decoding, and an OSM map overlay. Tested against a simulated `rtl_tcp`, SBS feed and `rtl_433`.*
- [x] **Off-Grid LoRa Mesh Radio Workbench (§3.14.10):** Hardware bridge for Meshtastic nodes (USB Serial, BLE, Wi-Fi/TCP across Heltec, T-Beam, T-Echo, RAK4631), live force-directed mesh topology visualizer, offline GIS map overlay with node telemetry, tabbed encrypted messaging console with delivery ACK and traceroute, OTA node configuration studio, and Reticulum Network Stack (RNS) nomadic encrypted peer-to-peer transport node. *Status: Lab tools → LoRa mesh. Meshtastic nodes over USB serial or Wi-Fi/TCP are reached through a bundled bridge script (`mn-meshtastic-bridge.py`), which uses the official `meshtastic` Python package as a separate program and speaks JSON lines; Meshtastic's GPL-3.0 protobuf code is never copied into the app. The tool shows a node table (hardware, hops, SNR, battery/voltage, position, last heard), a topology view by hop count with SNR-coloured direct links, a position inset, per-channel chat and DMs with ✓/✗ delivery acks, and traceroute paths. Reticulum shows `rnstatus` output. **Not built:** node configuration writes (radio, PSK, power), BLE transport, offline map tiles and Reticulum file routing. Tested against a stand-in bridge with the same protocol; the real bridge script is only syntax-checked (no node was available).*
- [x] **RF Test Bench & Vector Network Analyzer Bridge (§3.14.11):** NanoVNA USB Serial bridge (NanoVNA-H/H4, V2, LiteVNA), real-time S11/S21 sweeps, interactive Smith Chart ($R + jX$) with marker tracking, VSWR curves, automated antenna resonance tracker, automated $L/C$ impedance matching network synthesizer, TDR cable fault locator, Touchstone `.s1p`/`.s2p` import/export, and TinySA spectrum analyzer interface with harmonic distortion and spur checks. *Status: `crates/mn-rf`: NanoVNA/TinySA USB shell (`version`, segmented `scan` for 101-point firmware), Touchstone v1 `.s1p`/`.s2p` read (RI/MA/DB, any unit, any Z0) and write. Maths: Z from Γ, VSWR, return loss, series-equivalent L/C, resonance with 2:1 bandwidth, both lossless L-network topologies (each checked back to Z0 in tests), windowed TDR with velocity factor, and spectrum peak search. Lab tools → RF draws a Smith chart with a marker, VSWR/RL/S21 and TDR charts, "match here", TinySA spectrum with a harmonic table (dBc), and saves `rf/sweep-*.s1p`. Calibration (SOL/through) is left to the instrument. NanoVNA V2 binary protocol, LiteVNA-specific commands and the antenna resonance tracker over time are **not built**. Tested against a simulated NanoVNA (Rust pty and e2e), not hardware.*
- [x] **Ham Radio Transceiver Rig Control (Hamlib CAT), Satellite Orbit Pass Tracker & Space Weather Logbook (§3.14.12):** Hamlib `rigctl` client (USB/TCP) for 400+ transceivers with interactive VFO dial and watchdog-safe PTT, SGP4/SDP4 satellite orbit pass predictor with polar radar horizon plot and real-time Doppler shift VFO tuning, automated antenna rotator steering (Yaesu GS-232, Easycomm), ADIF 3.x station logbook with Maidenhead grid distance/bearing calculation and QRZ/HamQTH lookup, and live NOAA SWPC space weather widget (SFI, SSN, A/K index, MUF predictions). *Status: `crates/mn-ham` + Lab tools → Ham station. Rigs and rotators go through Hamlib's `rigctld`/`rotctld` network daemons (any of Hamlib's models; the app does not link Hamlib): frequency, mode, S-meter, tuning, and hold-to-talk PTT. PTT stays keyed only while the window sends keep-alives every 500 ms; a backend watchdog unkeys after 1.5 s without one or 3 minutes of transmit. Rotator moves and satellite tracking (rotator pointing plus Doppler-corrected downlink every 2 s) need a confirmation. SGP4 (`sgp4` crate) gives look angles, Doppler and 24 h AOS/TCA/LOS passes from `.maker/ham/*.tle`, with a one-click Celestrak amateur update. The station has a Maidenhead locator; distance/bearing is shown per QSO. The ADIF 3 logbook is `logs/logbook.adi`. Space weather (Kp, A, SFI, SSN, plain-language HF note) comes from NOAA SWPC JSON; the parsers were checked against live responses on 2026-11-13. **Not built:** QRZ/HamQTH lookups (they need accounts), MUF predictions, the polar pass plot, uplink Doppler, and GS-232/Easycomm direct serial (use rotctld). Tested against a simulated rigctld.*
- [x] **Audio & Baseband RF Signal Inspector, Offline Decoder & I/Q Recording Forensics (§3.14.13):** Import audio (`.wav`, `.flac`, `.ogg`, `.mp3`) and SDR I/Q captures (`.sigmf`, stereo I/Q WAV, raw 8/16-bit I/Q); audio-frequency spectral analyzer (0–96 kHz) and oscilloscope; offline audio decoders (CTCSS/DCS tone detection, DTMF/Selcall, APRS AFSK, SSTV image decoding, NOAA APT satellite image synthesis, CW Morse, FT8/RTTY); I/Q baseband playback engine with scrub/loop, constellation diagram (I/Q scatter), occupied bandwidth (OBW) calculator, and virtual VFO playback through live SDR demodulators. *Status: `crates/mn-dsp` + Lab tools → Audio & I/Q inspector. Loads WAV/FLAC/OGG/MP3 (symphonia, MPL-2.0) with a spectrogram, spectrum and playback. Decoders: DTMF (Goertzel, 40 ms minimum), the 50 EIA CTCSS tones (tells 150.0 from 151.4), CW Morse with tone/WPM detection that ignores other signals in the recording, and APRS (Bell 202 AFSK 1200 → NRZI → HDLC → CRC-16/X.25 → AX.25, TNC2 text). I/Q comes from SigMF, raw cu8/ci8/cs16/cf32 or stereo WAV: centred spectrum, 99 % occupied bandwidth and a constellation. A demo recording (`signals/demo-signals.wav`) exercises the decoders. **Not built:** DCS, Selcall, SSTV, NOAA APT, FT8/RTTY decoders, I/Q playback through live demodulators, and scrubbing beyond the audio element's own controls. Decoders are tested on synthesised signals with noise, not off-air recordings.*
- [x] **Native Hardware In-Circuit Debugger & Probe Studio (§3.24):** `probe-rs` core, SWD/JTAG, CMSIS-DAP, J-Link, ST-Link, hardware breakpoints, live memory viewer, CMSIS-SVD peripheral bitfield explorer, and multi-channel Segger RTT console. *Status: Lab tools → Debug probe. `crates/mn-svd` parses CMSIS-SVD (derivedFrom, dim arrays with dimIndex, clusters, bitOffset/lsb-msb/bitRange fields, enumerated values); the explorer has filter, bit view and decoded fields, and reads live register values from the target. Also: memory viewer (hex + ASCII, 1 s live refresh), RTT console, and flash and reset behind a confirmation. Probe access runs the `probe-rs` command-line tool as a separate program (CMSIS-DAP, ST-Link, J-Link, ESP USB-JTAG), not the `probe-rs` crate, which keeps libusb out of the app build. **Not built:** breakpoints, stepping and watchpoints (use `probe-rs gdb` or an IDE for now) and multi-channel RTT selection. Tested with a stand-in `probe-rs`; no probe was available.*
- [x] **Automotive, Industrial & Robotics Bus Studio (§3.25):** Linux SocketCAN (`can0`), Candlelight/CANable, PCAN, CAN FD 5 Mbps, Vector DBC signal decoder, cyclic frame injector, OBD-II PID scanner/DTC reader, and Modbus RTU/TCP master. *Status: `crates/mn-bus`. CAN runs over slcan serial adapters (CANable/USBtin/Lawicel, listen-only by default) and Linux SocketCAN (raw socket, any `can*`/`vcan*` interface that is up). DBC decoding covers Intel/Motorola, signed, multiplexed signals and VAL_ tables. Lab tools → CAN & Modbus has a per-ID table with count, period and decoded signals, a trace, a candump-style CSV log, and single and cyclic transmit behind a confirmation. The Modbus master supports RTU (CRC-16) and TCP: read coils/inputs/holding/input registers as u16/i16/u32/i32/f32 with word swap, 1 s polling, and coil/register writes behind a confirmation. OBD-II PID scanning and DTCs are the separate OBD-II tool. **Not built:** CAN FD, PCAN and native Candlelight (gs_usb) drivers (gs_usb works through SocketCAN on Linux), and DBC signal plots. SocketCAN is only unit-tested because this machine has no CAN interface; slcan is tested over a pty and Modbus against fake TCP and RTU devices.*
- [x] **Radiometric Thermal Imaging & Hotspot Tracker (§3.26.1):** FLIR Lepton, InfiRay P2 Pro, MLX90640, Ironbow/Inferno palettes, real-time spot crosshairs, ROI thermal gradient probes, and automated `on_thermal_alarm` safety watchdog. *Status: `crates/mn-thermal` + Lab tools → Thermal camera.*
  - *Sources: serial sensors that print one frame per line, sized from the value count (MLX90640 32×24, MLX90641, AMG8833, Lepton 2/3-sized arrays, 256×192), CSV frames, and a demo sensor.*
  - *View: ironbow, rainbow, inferno, black-hot and white-hot palettes with auto or locked scale and °C/°F/K; hottest, coldest and centre crosshairs; up to 6 dragged ROI boxes with min/mean/max; a shift-drag line profile chart; PNG+CSV snapshots to `thermal/`.*
  - *Watchdog: beeps, logs to `logs/thermal-alarms.csv` and publishes the new `on_thermal_alarm` topic (v0.3, rate-limited to every 5 s). Optionally it stops running SCPI sweeps and battery runs through their own Stop, which switches their output off; it never switches anything else.*
  - *Not built: direct UVC radiometric capture (PureThermal Lepton Y16, InfiRay/Topdon, Seek), because the webview cannot read radiometric frames and each camera needs its own USB driver. Tested with a simulated MLX90640 on a pty.*
- [x] **Digital Soldering Microscope Studio & Metrology (§3.26.2):** 60fps UVC video, calibrated measurement reticles (µm/mil pad pitch), focus stacking, Golden Sample PCB diff, and macro SMD laser marking OCR. *Status: Lab tools → Microscope (`src/lib/microscope.ts`). Live view of any UVC/USB microscope (getUserMedia, camera picker, up to 1080p60 if the camera offers it) or images from the project. Captures can be saved as PNG to `microscope/`. Calibration: drag along a known length and get px/mm presets saved in `.maker/microscope.json`; measurement lines show mm, µm and mil. Focus stacking takes, per pixel, the sharpest frame (Laplacian with a wide-context tie-break). Golden-sample comparison does coarse-to-fine translation alignment, then a blurred difference with boxed regions of change. **Not built:** laser-marking OCR (needs an OCR engine), rotation/scale alignment, and circle/angle tools. Tested with generated images (the e2e machine has no camera).*
- [x] **Battery Cycler, Power Bench & USB-PD Trigger (§3.27):** SCPI DC electronic load discharge cycler, Coulomb counter (mAh/Wh), $R_{dc}$ pulse measurement, endurance degradation curves, IoT nanoamp sleep-current profiler (PPK2/Otii), and USB-PD/QC protocol trigger. *Status: Instruments → Battery (`mn-scpi::battery`): with an electronic load, CC/CP/CR discharge to a cutoff (two readings in a row), a time limit and an over-current stop, trapezoid mAh/Wh integration, per-test CSV plus `logs/battery-cells.csv`, which feeds a capacity-per-test (state of health) chart; DC pulse internal resistance (two current steps). With a supply, CC/CV charging of a single lithium cell (CV must be 3.4–4.4 V, so NiMH and lead-acid are refused), ending on current taper. Every run is confirmed and switches the instrument off on end, error or Stop. Automatic charge/discharge cycling across two instruments, Modbus loads (Atorch DL24, ZK-4KX), thermal cutoff, the PPK2/Otii sleep-current profiler and USB-PD/QC triggers are **not built** (ADR 0016). Tested against simulated cells only.*
- [x] **Subtractive Fabrication Workbench (§3.28):** GRBL 1.1 / FluidNC motion bridge, Gerber-to-Gcode PCB isolation milling with auto-leveling heightmap matrix, 2D vector laser toolpath engine (SVG/DXF), and 3D backplotter. *Status: `crates/mn-cnc` + Lab tools → CNC & laser.*
  - *Machine control (GRBL 1.1/FluidNC over USB serial): status DRO with WCO, error and alarm texts, jog pad with cancel, zero XY/Z, console. Hold, Resume and Reset are always on screen.*
  - *Jobs: streamed with character counting into GRBL's 128-byte buffer, with progress. A job pauses on the first error or alarm, and Stop is feed hold followed by a soft reset. Every move, job and probe needs a click or confirmation.*
  - *SVG → laser G-code: paths with all commands including arcs, basic shapes and group transforms; mm units from width/height/viewBox; one layer per stroke colour with power, speed, passes and on/off; nearest-next ordering, M4 dynamic power, and a time estimate.*
  - *Excellon → drilling G-code: KiCad decimal and LZ/TZ integer formats, M0 pause at each tool change.*
  - *Height-map auto-levelling: serpentine G38.2 probe grid, bilinear Z offsets with long moves split. G91, G20 and arcs are refused.*
  - *Previews use the existing G-code toolpath viewer.*
  - ASCII DXF input preserves layer names and supports planar LINE, ARC, CIRCLE and straight-segment LWPOLYLINE entities. Unsupported entities produce an import error.
  - *Not built: Gerber isolation routing (copper offset contours), kerf compensation, lead-ins, Marlin, LinuxCNC and WebSocket/Telnet links, and collision or stock checks. Tested against a simulated GRBL on a pty.*
- [x] **TinyML & Edge AI Studio (§3.29):** High-rate sensor dataset harvester (`.maker-dataset`), interactive labeling canvas, DSP feature extractor (FFT/MFCC), INT8 quantizer, and embedded C array export (TFLite Micro/MicroTVM). *Status: `crates/mn-ml` + Lab tools → TinyML studio. Datasets are plain folders (`datasets/<name>/meta.json` + `<label>/NNNN.csv`). Samples are recorded from the serial monitor's plotter values (the rate is measured from line timestamps), or imported from CSV; you can view, relabel and delete them. Features per channel: mean, std, min, max, RMS, zero-crossing rate and Goertzel band energies. The model is a one-hidden-layer MLP with deterministic SGD; every 5th sample per class is held out, and the app reports train, test and INT8-test accuracy plus a confusion matrix. INT8 weights (one scale per layer) export to a dependency-free C header (`firmware/<name>_model.h`) that does the same feature extraction on the device. A crate test compiles the header with gcc and checks its predictions match Rust's. Uses our own model format instead of TFLite Micro/MicroTVM. **Not built:** MFCC, sliding-window streaming inference, CNN models. Tested with a simulated accelerometer over a pty.*
- [x] Sigrok logic-analyzer bridge using an **isolated sidecar process** (§2.5 R9) plus native Rust bus decoders (I2C, SPI, UART, CAN). *Status: `crates/mn-logic` adds its own UART (5–9 bits, parity, framing errors), I2C (start/repeated start/stop, address R/W, ACK/NACK), SPI (all four modes, CS, 1–32-bit words) and CAN 2.0A/B decoders (bit destuffing, resync, CRC-15 check, ACK). It reads VCD, sigrok `.sr` sessions and CSV. Lab tools → Logic analyzer has zoom/pan waveforms, annotation rows, A/B markers with Δt and frequency, demo signals and CSV export of annotations. Capture runs `sigrok-cli` as a separate program into `captures/*.vcd`; libsigrok is never linked. The e2e test uses a stand-in `sigrok-cli`. No real analyzer was available, and sigrok's protocol-decoder library (libsigrokdecode) is not used.*
- [x] SCPI bridge for DMMs, power supplies, and loads with automated sweeps; unlocks the MCP SCPI/power tools. *Status: `crates/mn-scpi`: TCP (port 5025), USB serial and Linux USBTMC transports, plus declarative `*.maker-scpi.json` profiles (command templates only; built in: generic SCPI supply, DMM and load, Rigol DP800, Korad/Tenma KA3005P with its no-terminator dialect; project profiles go in `.maker/scpi/`). Lab tools → Instruments: connect, `*IDN?` profile match, live readout and chart, supply/load settings and output on behind a confirmation, a console, and attended sweeps. Sweeps take a hard ceiling checked on every step, log to `logs/scpi-sweep-*.csv`, and switch the output off on finish, error or Stop. MCP tools `scpi_measure` (read-only) and `set_power_supply` (Actuating: approval, `.maker/devices/<profile>.json` max_voltage/max_current, never unattended). Readings publish `on_scpi_response`. Tested against simulated instruments only (Rust and e2e). No real Rigol or Korad was available.*
- [x] Oscilloscope capture bridge and USB power profiler. *Status: scopes are a SCPI profile kind (`rigol-ds1000z` built in, matched from `*IDN?`). Instruments → Waveform reads the on-screen trace as an IEEE 488.2 block, scales it with the preamble, charts it (min/max decimated), shows min/max/p-p/mean and saves `captures/scope-chN-*.csv`. **USB power profiler: not built.** No PPK2, Otii or Joulescope was available to check a protocol against, so it is recorded as a cut in ADR 0016. Supply and load current readings (Instruments → Read live) cover milliamp-level profiling only.*
- [x] Engineering calculators (Ohm's law, dividers, LED resistor, battery life, steps/mm, IPC-2152 trace width, RF antenna length). *Status: "Lab tools" column (`Ctrl+Shift+L`) → Calculators: Ohm's law (any two of V/I/R/P), voltage divider plus best E-series pair for a target, LED resistor (series string, next E24 value up), duty-cycle battery life, belt/leadscrew steps per mm plus correction from a test move, trace width with resistance/drop/power for a length, antenna lengths (λ, ½, ¼, ⅝ with velocity factor), RC cutoff, nearest E6–E96 value. Inputs take engineering notation (4k7, 100n, 433MHz). Trace width uses the IPC-2221 formula, because IPC-2152 is published as charts with no closed form; the UI says so.*
- [x] MCU pinout explorer and PDF datasheet annotator. *Status: Lab tools → MCU pinouts: Arduino Nano, Raspberry Pi Pico, ESP32-S3-DevKitC-1, STM32 Black Pill F411 and Teensy 4.1 as header diagrams. Filter by PWM/ADC/DAC/I2C/SPI/UART/CAN/touch/USB and search; click a pin to copy its name. Projects add boards as `.maker/pinouts/*.json`. Pin data is transcribed from the vendor cards, and the UI asks you to check the card before wiring. PDFs open in a datasheet column (pdf.js, Apache-2.0): lazy page rendering, zoom/fit, find text with boxes on the matches, coloured highlight boxes with notes saved as `<file>.pdf.notes.json`, and notes copied as Markdown.*
- [x] KiCad schematic/PCB viewer with BOM cross-probing. *Status: the Phase 6 viewer now cross-probes. Click a symbol or footprint and its sibling view (same file stem) highlights the part and, on the board, every track and via on that part's nets; it works in both directions, and "Show on board/schematic" opens the other file. Schematics have a BOM panel grouped by value, footprint, manufacturer and MPN, natural-sorted, with power symbols, `in_bom no` and multi-unit duplicates dropped and DNP lines kept apart. Clicking a BOM line probes the part; "Save CSV" writes `<stem>-bom.csv`. Nets come from the pads' and tracks' `net` fields (KiCad 6–9 forms). Sheet navigation and breadcrumbs select the working-tree instance. Probing and BOM export use the displayed sheet’s references, including modern project paths and KiCad 6 root symbol-instance tables. Board-to-schematic picks highlight matches on the displayed sheet.*
- [x] Printer telemetry header widget (listener already built in Phase 4). *Status: one chip per configured printer in the top bar: state, progress bar and percent, time left (worked out from elapsed time and progress), nozzle/bed temperatures. Hover shows the file, layer and printer message; click opens Transfers. Fed by the Phase 4 poller (Moonraker, OctoPrint, Bambu); e2e-tested against a fake Moonraker.*
- *Deferred to Phase 13:* Wokwi and Renode simulation bridges.

### Phase 11: Universal PWA, Native Android APK & Optional Server Container
- [x] **Sync ADR first** (§2.5 R16): choose the sync model, define behavior for VCS-tracked paths, and write the conflict policy. *Status (ADR 0017): whole files by BLAKE3 hash through your own server (hub and spoke, one revision order); base manifest per device; conditional uploads (`If-Match`). VCS working trees are owned by the VCS. Sync is off there unless paths that Git ignores are opted in with `sync.include`; jj-only, Mercurial and SVN trees can't opt in yet. Device-local files and secrets never sync. Conflicts: a three-way line merge for text; otherwise keep both (the server's version keeps the name and a conflict copy is synced). An edit beats a delete, and remote deletes go to the project trash.*
- [ ] Android APK via Tauri 2 (USB-OTG host, CameraX/ML Kit scanning); WebGL2 baseline for variable WebView versions. *Status: **not built** (ADR 0018). This machine has no Android SDK/NDK and no `rustup` for the Android targets, so nothing Android-specific was written. The installable PWA (with the WebUSB CDC driver on Android Chrome) covers part of the need.*
- [x] PWA with service-worker caching, OPFS + SQLite WASM, and cross-origin isolation headers. *Status (ADR 0018): `npm run build:web` swaps the Tauri APIs for shims (`src/lib/web/`). Two modes: **server** (projects on your server) or **browser storage** (OPFS, with search through SQLite WASM FTS5 in a worker, the same schema as `mn-search`). Web app manifest. The service worker precaches the client, starts offline, never caches `/api`, and adds COOP/COEP so even static hosts get `crossOriginIsolated`. Tested in Chromium (`tests/web/run.mjs`): install, isolation on a header-less host, OPFS edit/save, SQLite search, offline reload. **Not built:** an offline copy of server projects; kanban/outline/tasks with browser storage only (Rust parsers); non-UTF-8 saves.*
- [x] WebSerial/WebUSB/WebHID drivers behind feature detection; documented Chromium-only matrix with graceful degradation elsewhere. *Status: Web Serial; a WebUSB **CDC-ACM** driver (native-USB boards; not CH340/CP210x/FTDI); a WebHID **CP2110** UART bridge driver (AN434). All are feature-detected, with a "+ device" grant menu; otherwise the app points to the server's serial proxy. Matrix in `docs/browser-support.md`. Tested against mock devices in Chromium (line coding, DTR, CP2110 config reports, length-prefixed data). **No real USB device was attached.** WebBluetooth is not built (ADR 0018).*
- [x] Sealed Docker server (`axum`, multi-arch) with WebSerial WebSocket proxy, RBAC (Admin/Maker/Guest), and passkey/OIDC auth. *Status (ADR 0018, `docker/README.md`): `crates/mn-server`, a `scratch` image cross-compiled for amd64/arm64 (`cargo zigbuild`, musl), running as UID 65532 with a built-in healthcheck. Features:*
  - *serves the PWA with COOP/COEP and a CSP;*
  - *the sync hub;*
  - *a serial proxy over WebSocket (Makers monitor; writes, DTR/RTS and reset need Admin);*
  - *Argon2id passwords with lockout and a first-run setup code;*
  - *passkeys (`webauthn-rs`);*
  - *OIDC code flow with PKCE (`openidconnect`);*
  - *session cookies plus a CSRF header;*
  - *Origin checks on WebSockets;*
  - *hashed device tokens.*

  *Measured on amd64: image 48 MB (target <35 MB, missed because of the bundled CAD WASM), binary 10 MB, idle memory about 13 MB. arm64 was built but not run on arm64 hardware. No TLS in the server (deployer's proxy/Tailscale), and no external security review.*
- [x] Optimistic local-first sync daemon implementing the ADR. *Status: `crates/mn-sync` (rules, scan with a race-safe hash cache, the decision table, three-way merge via `diffy`, the hub store with retention of 20 versions or 30 days, an HTTP client) and `src-tauri/src/sync.rs`. A pass runs every 30 s and 1.5 s after a save. Settings → Sync holds the server, project and device (in `config.local.json`); the token goes to the OS keychain. A status-bar chip shows the state. Files with unsaved edits in an editor are never overwritten and are merged after they are saved. Open editors reload after downloads. Tested by Rust unit tests, a two-client HTTP test, and the desktop e2e against a real server (`MN_E2E_ONLY=sync`).*

### Phase 12: Computational Notebooks, Interpreters & Visual Flow Automation
- [x] Executable cells in Markdown (`python`, `js`, `ts`/`typescript`, `lua`, `bash`, `http` with `{run}`) with persistent kernels and execution badges. *Status (ADR 0023): `crates/mn-notebook`. Outputs are written into the note as `output` fences, with ✓/✗ and time badges in the rendered view; Run, Run all, `Shift+Enter`, Clear outputs and Restart kernels. Desktop cells can persist and render raster images and line plots via `format=image` and `format=plot`.*
- [x] Reactive widget bindings (`@slider`, `@knob`, `@toggle`, `@dropdown`); dashboard grid mode (`Super+D`). The dashboard saves card order and dimensions per project and note.
- [x] Run independent cells in document order or declare dependencies for topological execution. Changing a widget reruns its downstream cells. Duplicate IDs, missing dependencies and cycles are rejected before execution.
- [x] HTTP/API request runner with payload piping. *Status (ADR 0023): `http {run}` cells (request line, headers, body; needs `net`) are built. Dependency payloads are available to Python, JavaScript and TypeScript cells. An HTTP cell can send a declared output as JSON with `{{inputs.cell_id}}` as its request body.*
- [x] Interpreters: Python (Pyodide + venv), JS/TS (QuickJS), Lua (`mlua`), shell bridge — **all behind the capability/permission sandbox** (§3.18.3a). *Status (ADR 0023):*
  - *Capabilities are declared in front matter and approved once per device; hardware capabilities are refused.*
  - *Python (host or the project `.venv`) and bash run as persistent kernels inside bubblewrap: no network without `net`, and the project only with `fs.read`/`fs.write`; `.maker` and VCS folders are always read-only. They refuse to run without bwrap.*
  - *QuickJS and Lua 5.4 run embedded with no host access, 64 MiB and time limits. The panic switch kills all of them.*
  - *PWA: Python (bundled Pyodide and core standard library) and JavaScript/TypeScript run offline in disposable, time-limited workers. Each cell starts fresh. Dashboard widgets and declared dependency outputs pass values between cells. All declared host capabilities are refused. TypeScript uses the bundled transpiler for syntax diagnostics and runs emitted JavaScript in the browser worker. Lua, shell and HTTP execution are unavailable in the PWA.*
  - *Desktop TypeScript cells transpile locally and execute in the note’s QuickJS kernel. Syntax errors appear in the output with cell-relative line and column. macOS/Windows process sandboxes remain open.*
- [ ] Visual flow canvas (Bezier wires, pulses, palette, sub-flows) on top of the Phase 1 Event Bus; complete the trigger catalog as remaining subsystems expose events.
- [ ] Notebook Automation API (§3.18.3) with capability checks and the slicer-boundary-safe printer call.
- [ ] Flow debugger with wire peeking, latency badges, and breakpoints; declarative JSON/YAML storage under `flows/`.
- [ ] **Dual-Tier Plugin Runtime & Hardened Security Sandbox (§3.21.1–3.21.2):** Wasmtime WASI engine + QuickJS isolate with zero-trust capability checks (`cap:*`), hardware safety interlocks, memory quotas, watchdog supervisor, and emergency panic switch (`Ctrl+Alt+Shift+K`). *Desktop status: QuickJS and Wasmtime 46 share capability grants and content-pinned approval. WASI Preview 1 command modules use bounded in-memory stdio, a 32 MiB linear-memory limit and epoch interruption. Browser execution and hardware interlocks remain open.*
- [x] **Pre-install source inspection in Plugins (§3.21.3):** The approval view browses the fingerprinted package by folder, highlights bounded text previews with the editor’s CodeMirror grammars, and disassembles WASM to bounded WAT. Declared actions link to resolved UI files or top-level JS function declarations. WASM exports are listed separately because Wasmtime dispatches actions through WASI stdin. Direct `mn.*` calls, JS event handlers and WASM imports have source locations. Dynamic targets remain unresolved. Source-map cross-probing, per-asset SHA-256 and capability mismatch analysis remain open.
- [ ] **Model-of-Choice AI Security Audit & Approval Gate (§3.21.4):** Interactive security review allowing makers to send plugin source and disassembly to any local (`llama.cpp`) or cloud model with Privacy Firewall safeguards, generating risk scores, behavioral summaries, line annotations, and mandatory user approval prior to execution.
- [ ] **AI-Augmented Plugin Development Studio ("AI Plugin Forge", §3.21.5):** Natural language prompt-to-plugin generator, typed boilerplate scaffolder, sandboxed in-app testing workbench with virtual hardware simulators, and 1-click Ed25519 packaging.
- [ ] **Community & Air-Gapped Plugin Registry (§3.21.7):** In-app Marketplace (`Ctrl+Shift+X`), federated registry client, and offline `.maker-plugin` drag-and-drop sideloading.

### Phase 13: Advanced Isolation & Long-Tail Integrations (Post-1.0)
- [x] Encrypted VHD/LUKS/sparse-bundle workspaces with a minimal privileged helper (§2.5 R13). *Status (ADR 0019): `crates/mn-workspace` plus the welcome-screen card. A LUKS2 image (Argon2id, created as the user), ext4 inside owned by the user, mounted on open and locked on demand, by the panic switch, or before the app lets go of the project. **No custom privileged helper:** udisks2 + polkit perform the loop/dm-crypt/mount steps, and the app never runs as root. Local history and snapshots of workspace projects stay inside the workspace. Tested end to end through udisks2 (create, no plaintext in the image, wrong passphrase refused, reopen, find after restart). **Not built:** macOS sparse bundles (`hdiutil` lines unit-tested only, no Mac) and Windows BitLocker VHDX (needs admin).*
- [x] **Consolidated Project Vault VHD/VHDX & Tiered Archive Engine (§3.4.6):** Single-container dynamic VHDX for consolidated historical projects; user-configurable block-level encryption (AES-256-GCM / ChaCha20-Poly1305 + Argon2id), FastCDC block-level deduplication (BLAKE3), and multi-tier compression (LZ4 / Zstd levels 1–19); cross-platform runtime adaptation profiles for Windows (pure Rust / native `virtdisk.dll`), Linux (pure Rust / zero sudo), Android (scoped storage & SAF with 4MB chunk buffer), and Web (WASM OPFS + WebCrypto); embedded SQLite vault catalog (`vault_index.db`, §4.2.15) enabling <2ms search across all historical files, FTS5 markdown notes, AST symbols, and BOM parts without physical VHD mounting; pure userland zero-elevation archive inspector; 1-click project demotion to vault / promote back to SSD working tree; and asynchronous atomic vault snapshot mirroring. *Status (ADR 0019): `crates/mn-vhdx` (pure-Rust MS-VHDX, cross-checked with `qemu-img`/`qemu-io` in both directions), FAT32 inside (`fatfs`; `fsck.vfat` clean), and `crates/mn-projvault`. The packed layout uses FastCDC + BLAKE3 dedup (keyed when encrypted), LZ4/zstd 1–19, ChaCha20-Poly1305 or AES-256-GCM with Argon2id, and 64 MiB pack files; the plain layout stores ordinary folders. The SQLite catalog (FTS5 over paths, text, symbols and BOM lines) is sealed in the vault and searched in memory without mounting. Archive (optionally skipping build output, and deleting the original only after a byte-for-byte check), revive (atomic, keeps modes/mtimes/symlinks), verify, remove/gc, block-delta atomic mirror, unclean-close detection. Project vault column (`Ctrl+Alt+V`, also on the welcome screen). **Not built:** Windows `virtdisk.dll`/Android SAF/web OPFS profiles, auto-archive after inactivity, a compaction button (the crate has `compact_into`), and VHDX log journaling of our own writes.*
- [x] MicroVM / hardware-enclave key daemon (Firecracker/QEMU, TPM 2.0, Secure Enclave, StrongBox). *Status (ADR 0019): `crates/mn-enclave` boots a QEMU/KVM `microvm` (fallback `q35`) with the host kernel and a generated initramfs whose `/init` is the static `mn-enclaved` daemon, embedded in the app. It boots in about 0.4 s, with no network or disks and seccomp sandboxed; memory is locked when the limit allows, and the status says when it isn't. The channel is virtio-serial over a 0700 Unix socket with HMAC-authenticated, sequenced frames under a per-boot session key. The master key is generated and kept in the VM (exported only wrapped by the passphrase); vault seal/open/chunk-ID run there, so the host never holds it. The panic switch powers the VM off. Tested on real KVM, including a Project Vault whose key lives in the VM, and in the desktop e2e. **Not built:** TPM 2.0 (no access to `/dev/tpmrm0` here), Secure Enclave, StrongBox, Firecracker (QEMU microvm used instead). **Limits:** the passphrase is still typed into the app, and same-user software can ask the unlocked daemon to decrypt.*
- [x] Subversion and Perforce exclusive-lock integration with UI lock chips. *Status (ADR 0020): `mn-vcs::locks` with lock chips in the tree and editor and Lock/Release/Break in the file menu. Subversion via `svn status --xml -u`, `svn:needs-lock` and `svn lock/unlock`; Perforce via `p4 -ztag fstat`, the `+l` type and `p4 edit`+`lock`/`unlock`. Tested against stand-in CLIs only (neither tool is installed here). **Not built:** commit, history or diff for SVN/Perforce.*
- [x] Sapling (`sl`) and Mercurial (`hg`) integration with smartlog. *Status (ADR 0020): one adapter for both (JSON output, `HGPLAIN`): changes, commits, bookmarks, diff, history, shelve, remotes, pull/push, tags, merge/conflict resolution and routing isolation, plus a smartlog view in the version control column. Tested against real Mercurial 7.2.4, including a two-clone merge conflict. Sapling isn't installed here; it shares the adapter, and `sl` must identify itself as Sapling (on this machine it is the steam-locomotive toy).*
- [x] Wokwi CLI and Renode simulation bridges. *Status (ADR 0021): Simulator lab tool (`crates/mn-sim`, `sim.rs`) whose simulated UART feeds the serial monitor and plotter. Wokwi: generated `sim/wokwi/wokwi.toml` plus a starter `diagram.json`, token from the keychain or env, `--expect-text`/`--timeout` pass/fail. Renode: generated `.resc` with the UART on a socket terminal, five board platforms. Tested with stand-in CLIs only (neither is installed here; Wokwi also needs a cloud token). **Not built:** diagram editing, Wokwi scenarios, Robot Framework, GDB.*
- [ ] Deep enterprise InvenTree multi-site sync, automated supplier batch PO generation, and custom ERP connectors. *Saved InvenTree sites support manual part pulls and site-specific stock-count pushes. Supplier batch PO drafts persist locally, use unambiguous supplier links and support review, discard and confirmed creation in InvenTree. Each authenticated site has its own optional 1–1440 minute pull interval for the active desktop stockroom. Site pulls run independently, preserve linked local counts and show count differences on manual review. Custom ERP connections preview a single bearer-authenticated JSON response using configurable JSON Pointers for rows, external ID, SKU, name and stock. Explicit import seeds new parts atomically and preserves existing parts and counts on repeat imports, keyed by endpoint and external ID. Deep multi-site automation remains open.*
- [x] Enterprise private plugin registry and CI signing for version-pinned project imports. The CI CLI validates the packaged manifest and signs its SHA-256 attestation with SSHSIG. A mounted registry or authenticated static HTTPS host serves release files. Offline import checks the pinned signer and stages validated files for the existing capability review. Local fixture tests cover quarantine, preserved grants, duplicate installs, tampering and unknown signers. Marketplace indexing and automatic updates remain open under §3.21.7. [Operator instructions](packaging/plugin-registry/README.md)

---

## 6. Technology Stack Recommendations & Trade-Off Analysis

| Subsystem | Recommended Technology | Evaluated Alternatives | Technical Rationale & Trade-Off Analysis |
| :--- | :--- | :--- | :--- |
| **Desktop Shell** | **Tauri 2.0 (Rust + Web)** | Electron, Flutter, Qt/C++ | Tauri targets ~15MB binaries and ~60MB RAM (estimates, unmeasured; Electron is typically 200MB+). Rust backend provides native thread safety, raw USB CDC speed, and sub-millisecond OS file I/O. |
| **Mobile Deployment**| **Tauri 2.0 Android (NDK/JNI)**| React Native, Kotlin Multiplatform | Direct Rust JNI bridge enables native Android USB Host OTG serial communication without duplicating core business logic. |
| **Web / Browser** | **Universal PWA (OPFS; WebSerial on Chromium only)**| Cloud SaaS, WebSockets-only | 100% client-side execution via WebAssembly and Origin Private File System; hardware APIs exist only in Chromium browsers, so Safari/iOS/Firefox rely on the server serial proxy (§2.5 R6). |
| **Optional Server** | **Rust (`axum` + `tokio`) Docker** | Node.js, Python FastAPI | Extremely low memory footprint (~20MB RAM vs 150MB+ for Node/Python), safe multi-threaded concurrency, single static multi-arch binary. |
| **Window Manager** | **Custom Ribbon Engine (Virtual DOM + Canvas)** | GoldenLayout, FlexLayout, native OS WM | Tiling ribbon offers spatial continuity without cramped tab bars. Virtualized DOM nodes prevent memory leaks during infinite horizontal strips. |
| **Code Editor** | **CodeMirror 6 (decided)** | CodeMirror 6, Ace Editor | CodeMirror 6 has strong LSP and diff support but is not designed for touch/mobile browsers (§2.5 R14). One engine for notes, code and mobile is the simpler choice. |
| **Markdown Engine** | **Milkdown / TipTap (ProseMirror core)**| Marked.js, Showdown | ProseMirror AST architecture enables synchronized dual-pane scrolling, embedded reactive widgets, and live bi-directional Markdown edits. |
| **3D CAD CSG Core** | **OpenSCAD WASM + Emmett Lalish Manifold** | Legacy CGAL, OpenCASCADE, CadQuery | Manifold replaces single-threaded CGAL Nef polyhedra, unlocking 10x-100x multi-threaded speedups and robust, non-crashing boolean operations. |
| **Multi-VCS Engine**| **`git2-rs` + pinned `jj-lib` behind an adapter trait; `fossil` CLI; CLI wrappers for SVN/P4/hg/sl**| CLI shelling for everything, libgit2-only | Library bindings avoid process-spawn latency where the API is usable (Git). `jj-lib` is `0.x`/experimental so it is pinned with CLI fallback; Fossil has no stable programmatic schema so its CLI is used (§2.5 R7, R8). |
| **Hardware Sniffer**| **Native Rust decoders in-process; `libsigrokdecode` as isolated sidecar** | Saleae proprietary, Python-only | Sigrok's 130+ decoders are GPLv3+ and treated upstream as part of the library, so they run out-of-process until licensing is decided (§2.5 R9); Rust decoders cover the fast path. |
| **Local AI Engine** | **`llama.cpp` Rust bindings / WebGPU** | Ollama local daemon, ONNX Runtime | Embedded in-process execution eliminates external daemon dependencies; sub-50ms TTFT achieved via aggressive KV-cache pre-warming. |
| **Response Crypto** | **ChaCha20-Poly1305 + zstd + Argon2id** | AES-256-CBC, SQLite cipher (AEAD preferred) | Modern authenticated AEAD encryption with high-ratio Zstandard compression, memory-pinned zeroization (`mlock`), and air-gapped physical token support. |
| **Notebook Runtime**| **Pyodide WASM + Native Python venv** | Jupyter Server daemon only | Immediate zero-install Python execution in-browser, with transparent fallback to native local `.venv` for heavy NumPy/SciPy computing. |
| **Automation Flow** | **Custom Canvas DAG Engine (Svelte Flow or custom)**| Node-RED Node.js daemon | Zero-dependency browser-native node graph connected directly to Tauri's internal Tokio event bus, executing with sub-millisecond trigger latencies. |

---

## 7. Verification, Quality Assurance & Security Audit Checklist

### 7.1 Performance & Latency Benchmarks
- [ ] **Typing Latency:** Verify input-to-display latency is <8ms at 120Hz/60Hz under continuous typing stress tests in CodeMirror 6.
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
- [ ] **State-Changing MCP Tools:** Verify `set_power_supply` and `flash_firmware_binary` are refused without a live per-session approval, and that approval expires on idle and project switch.

### 7.4 Policy, Privacy & Compliance
- [ ] **Provider Terms Review:** Read the current terms of every supported AI provider before shipping the account pool; confirm API-key pooling is permitted and that subscription rotation is gated, opt-in, per-user, and warned (§2.5 R10).
- [ ] **Failover Privacy Boundary:** Verify a request blocked from cloud by the context firewall is never rerouted to a cloud fallback, and cross-provider failover is visible in the UI.
- [ ] **Firewall Deny-Wins:** Verify `.env*`, private keys, `#encrypted` notes, and SSH vault material never appear in any payload (use the Payload Inspector in automated tests).
- [ ] **Licensing Audit:** Complete a dependency licence scan; resolve the `libsigrokdecode` GPLv3+ question (§2.5 R9) and the app's own licence before Phase 10.

### 7.5 Platform Compatibility & Fallbacks
- [ ] **Renderer Fallback:** Force WebGL2-only on Linux/WebKitGTK, Windows/WebView2, macOS/WKWebView, and a mid-range Android WebView; verify viewport and ribbon meet relaxed budgets.
- [ ] **NVIDIA/DMABUF Self-Test:** Verify the first-run graphics self-test detects the failure and applies the documented fallback.
- [ ] **Cross-Origin Isolation:** Verify `crossOriginIsolated === true` in the Tauri app (dev and prod), the PWA, and the Docker-served client; verify the WASM CSG worker runs threaded and, when isolation is unavailable, single-threaded.
- [ ] **Browser Matrix:** Confirm hardware features degrade cleanly (feature-detected, with a clear message) on Safari, iOS, and Firefox, and route through the server serial proxy.

### 7.6 Automation, Vault & Encryption Audit
- [ ] **Flow Sandbox Escape Tests:** Interpreter nodes cannot read files, open sockets, or spawn processes beyond granted capabilities; imported flows start with zero capabilities.
- [ ] **Webhook Hardening:** Listener is off by default, loopback-only, token-protected, and rate-limited.
- [ ] **SSH Key Vault:** Keys are unreadable without the keychain/master unlock; deleting a host removes its key association; clipboard copies auto-clear.
- [ ] **Selective Encryption Recovery:** Verify the recovery-key flow decrypts `#encrypted` notes after passphrase loss, and that the UI warns before first use that losing both is unrecoverable.
- [ ] **Schema Migration:** Every `.maker/*.json` file loads older `schema_version`s via tested migrations and refuses unknown future versions without data loss.
