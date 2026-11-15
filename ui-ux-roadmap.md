# Maker's Notebook — UI/UX Experience Roadmap & Design Architecture

> **The Cockpit for Physical Computing & Cybernetic Co-Creation:** A radical departure from 2015-era generic text IDEs. Reimagining workbench creation as a **tactile laboratory console** inspired by precision hardware synthesizers (Teenage Engineering, Dieter Rams) and aerospace mission telemetry. Harmonizing markdown prose, parametric spatial CAD, tactile benchtop instrumentation, and neural co-creation across an infinite, kinetic **magnetic ribbon track (Niri / MangoWC style)**. The design language summarised here is the reference for UI work. The original design-source file is not in this repository.

> [!NOTE]
> This document specifies the complete **User Interface (UI) & User Experience (UX) Roadmap**, detailing the ergonomic foundation, spatial layout engine, interaction physics, multi-form-factor adaptations, component design system, and release-aligned UX phases corresponding directly to [`roadmap.md`](roadmap.md) and [`roadmap-detailed.md`](roadmap-detailed.md).

---

## 1. Executive UX Vision & Design Axioms

Physical computing happens at the collision point between the digital screen and the physical workbench. Makers hold soldering irons, calipers, USB logic probes, and wire strippers in their hands while navigating schematics, writing firmware, monitoring serial streams, adjusting parametric 3D enclosures, and tracking fastener bins.

The user experience of **Maker's Notebook** is built upon five foundational UX Axioms:

```
┌─────────────────────────────────────────────────────────────────────────────────────────────────┐
│                                   MAKER'S NOTEBOOK UX AXIOMS                                    │
├──────────────────────────┬──────────────────────────┬───────────────────────────────────────────┤
│ 1. Zero-Latency Ergonomics│ 2. Spatial Continuity    │ 3. Multi-Faceted Workbench Density        │
│ • Sub-8ms keystroke loop │ • Infinite ribbon canvas │ • Micro-interactions over heavy modals   │
│ • Sub-50ms ghost text    │ • Kinetic panning physics│ • Unified hardware status pills          │
│ • 60/120fps CAD & canvas │ • Zero tab clutter       │ • Glanceable instrument telemetry        │
├──────────────────────────┼──────────────────────────┼───────────────────────────────────────────┤
│ 4. Workbench Environment │ 5. Keyboard & Touch Fluidity                                         │
│ • High-contrast OLED dark│ • Complete keyboard navigation (`Super+...`, Vim mode)               │
│ • Solar/bench light mode │ • 48px touch targets for mobile bin scanning & dirty shop fingers    │
│ • Subtle auditory cues   │ • Universal Command Palette (`Ctrl+K`) & Omnisearch (`Ctrl+Shift+F`) │
└──────────────────────────┴──────────────────────────┴───────────────────────────────────────────┘
```

1. **Zero-Latency Ergonomics (Perceived & Real Speed):** The UI must never stall, hitch, or display spinner wheels on the main interaction thread. Every keystroke is immediately echoed (<8ms); local AI ghost text renders in real-time (<50ms); heavy operations (OpenSCAD Manifold CSG, `arduino-cli` compilation, FTS5 search) stream feedback smoothly through subtle progress indicators and asynchronous non-blocking views.
2. **Spatial Continuity over Tab Clutter:** Tabs conceal context. Maker's Notebook replaces traditional cramped tab bars with an **infinite horizontal ribbon canvas** inspired by modern scrollable window compositors (Niri and MangoWC). Documents, code files, 3D CAD models, terminals, and logic analyzers sit side-by-side on a continuous layout strip. Navigating between notes and code is a smooth, continuous camera pan.
3. **Multi-Faceted Workbench Density:** Hardware projects combine disparate data modalities: notes, pinouts, 3D viewports, hex dumps, waveforms, and component counts. The interface maximizes usable information density without cognitive clutter, using collapsible sub-split panes, HUD overlays, and unified telemetry pills.
4. **Resilience to Workbench Environments:** Makers work in dim labs, brightly lit garages, and dusty workshop environments. The design system features high-contrast themes (OLED Lab Dark, Workbench Amber, Sunlight High-Contrast Light, and E-Ink Mono), large touch targets for greasy shop hands, and subtle non-jarring audio feedback for long operations (compile finished, print layer alert, OTA flash success).
5. **Keyboard-First & Touch Fluidity:** Every single workflow—from opening a project to toggling serial ports, scrubbing CAD revisions, or switching virtual desktops—is instantly accessible via muscle-memory keyboard shortcuts (`Super+H/L`, `Super+1..9`, `Super+F`, `Ctrl+K`), while providing natural trackpad gestures and mobile touch navigation.

---

## 2. Spatial Window Architecture: The Ribbon Experience

### 2.1 The Ribbon Interaction Model (Niri / MangoWC Inspired)

Instead of squishing windows into smaller and smaller split panes or hiding them behind tabs, windows in Maker's Notebook tile horizontally across an infinite 1D ribbon track:

```
◄── Previous Virtual Desktop [Super+1]                                Next Virtual Desktop [Super+3] ──►
══════════════════════════════════════════════════════════════════════════════════════════════════════════
 [Col 1: Notes]       [Col 2: C++ Firmware]    [Col 3: 3D CAD Preview]      [Col 4: Logic Analyzer]
 Width: 720px         Width: 900px             Width: 1024px                Width: 1100px
 ┌──────────────────┐ ┌──────────────────────┐ ┌──────────────────────────┐ ┌──────────────────────────┐
 │ # Build Log      │ │ #include <pins.h>    │ │ ┌──────────────────────┐ │ │ Ch0: I2C_SDA             │
 │ ESP32-S3 Board   │ │ void setup() {       │ │ │                      │ │ │ ───┐ ┌───┐ ┌─────────────│
 │ • Pin 12: SDA    │ │   Wire.begin();      │ │ │   3D Parametric      │ │ │    └─┘   └─┘             │
 │ • Pin 13: SCL    │ │ }                    │ │ │   Enclosure Model    │ │ │ Ch1: I2C_SCL             │
 │                  │ ├──────────────────────┤ │ │   (WebGPU 60fps)     │ │ │ ─┐ ┌─┐ ┌─┐ ┌─┐ ┌─────────│
 │                  │ │ [Sub-Split: Serial]  │ │ │                      │ │ │  └─┘ └─┘ └─┘ └─┘         │
 │                  │ │ [115200] Sensor OK   │ │ └──────────────────────┘ │ │ Decoded: [0x48 ACK]      │
 └──────────────────┘ └──────────────────────┘ └──────────────────────────┘ └──────────────────────────┘
══════════════════════════════════════════════════════════════════════════════════════════════════════════
 ◀────────────────────────────── Viewport Window Display Area ────────────────────────────────▶
```

### 2.2 Ribbon Navigation Physics & Gestures
- **Trackpad:** Two-finger fluid horizontal panning with natural momentum decay and subtle rubber-banding at the ribbon boundaries.
- **Mouse Wheel:** `Shift + Mouse Wheel` glides smoothly along the ribbon; regular scroll scrolls the active column vertically.
- **Keyboard Navigation:**
  - `Super+H` / `Super+L` (or `Alt+Left` / `Alt+Right`): Snap viewport column-by-column to center the focused pane.
  - `Super+Shift+H` / `Super+Shift+L`: Drag and reorder the active column along the ribbon.
  - `Super+J` / `Super+K`: Navigate vertical sub-splits within the active column.
  - `Super+F`: Fullscreen / Column Zoom toggle. Smoothly expands the active column to fill 100% of the screen width; pressing again restores its original ribbon width.
- **Minimap / Ribbon Progress Bar:** A subtle 4px track at the bottom of the screen indicates the total ribbon width, the active viewport frame, and color-coded column types. Dragging the thumb scrubs the ribbon with zero lag.

### 2.3 Dynamic Vertical Column Sub-Splitting
Any column on the ribbon can be divided into 2, 3, or 4 vertical stacked panes:
- **Typical Use Cases:**
  - Firmware source code on top, live USB serial monitor on bottom.
  - OpenSCAD script on top, 3D parameter customizer in middle, G-code toolpath viewer on bottom.
  - Markdown build log on top, embedded logic analyzer trace on bottom.
- **Ergonomics:** Draggable split handles with double-click reset to even distribution (50/50, 33/33/33).

### 2.4 Multi-Project Virtual Desktops (`Super+1..9`)
- Projects exist in isolated virtual desktops. Switching desktops (`Super+1` through `Super+9`) executes a high-speed camera pan across the canvas.
- **Spatial State Persistence:** Returning to a project restores the exact horizontal scroll offset, column sequence, vertical split heights, active cursor positions, and 3D camera orientation.
- **Bird's-Eye Overview Matrix (`Super+W`):** Zooms out to a visual grid showing thumbnails of all active virtual desktops and their open columns for rapid spatial jumping.

---

## 3. Responsive Multi-Form-Factor Experience Matrix

Makers move constantly between different physical environments. The interface adapts cleanly across three primary device tiers:

```
┌─────────────────────────────────────────────────────────────────────────────────────────────────┐
│                                   MULTI-FORM-FACTOR ADAPTATION                                  │
├──────────────────────────┬──────────────────────────┬───────────────────────────────────────────┤
│ Native Desktop (Lab PC)  │ Workbench Tablet (iPad/PWA)│ Workshop Mobile (Android/PWA)           │
├──────────────────────────┼──────────────────────────┼───────────────────────────────────────────┤
│ • Full horizontal ribbon │ • Adaptive 2-column view │ • Single-column stacked ribbon            │
│ • Multi-monitor support  │ • Touch ribbon glide     │ • Bottom navigation sheet                 │
│ • Dense toolbars & PTY   │ • Stylus annotations     │ • Camera HUD barcode/QR scanner           │
│ • Full hotkey matrix     │ • Soft knobs & sliders   │ • Quick stock deduction & pinout checks   │
│ • WebGPU 60-120fps       │ • WebGL2 baseline        │ • Thumb-optimized 48px touch controls     │
└──────────────────────────┴──────────────────────────┴───────────────────────────────────────────┘
```

### 3.1 Native Desktop Cockpit (Linux, macOS, Windows)
- **Primary Role:** The command center for heavy CAD design, multi-file firmware engineering, multi-channel instrument decoding, and multi-project orchestration.
- **Ergonomics:** Maximized horizontal real estate, support for ultrawide and multi-monitor setups, native PTY host terminals, and granular keyboard shortcuts.

### 3.2 Workbench Tablet Cockpit (PWA / Android Tablet)
- **Primary Role:** Positioned on the electronics bench next to the soldering station, power supply, and 3D printer.
- **Ergonomics:**
  - Responsive two-column ribbon viewport with smooth touch flicking.
  - Large reactive touch sliders, dials, and toggles for computational notebooks.
  - Stylus support for marking up PDF datasheets, circling PCB traces in the KiCad viewer, and drawing hand-written engineering notes.

### 3.3 Workshop Mobile Experience (Android APK & Universal PWA)
- **Primary Role:** Mobile stockroom inventory management, physical bin locating, camera QR/barcode scanning, and quick lab checks.
- **Ergonomics:**
  - Single-column ribbon with swipe-up bottom drawers.
  - Camera HUD overlay for scanning Gridfinity drawer labels with instantaneous haptic/audio confirmation.
  - Quick-action modal for deducting parts or updating spool weights without unlocking a workstation.
  - Responsive pinout search with high-contrast pin badges.

---

## 4. Domain-Specific Experience Cockpits

### 4.1 Knowledge & Visual Documentation UX
- **Dual-Pane Split-View:** Real-time synchronized smooth scrolling between raw Markdown and rich rendered output with zero cursor jump.
- **Bi-Directional Wiki-Links & Backlink Panel:** Hovering `[[Part-Spec]]` reveals a rich preview card; backlinks panel exposes full project relationship graphs.
- **Markdown-Native Mindmaps:** Indented bullet lists transform into interactive SVG/canvas node trees with 1-click view toggle; drag-and-drop node reparenting updates Markdown bullets in real time.
- **Markdown-Native Kanban:** `## Headings` automatically render as kanban columns and `- [ ]` tasks as cards. Dragging cards across columns rewrites heading levels in the underlying `.md` file.
- **Quick Global Scratchpad (`Super+N`):** Instant slide-over notepad from the right edge for transient resistor values, pin notes, or calculator snippets without creating files.

### 4.2 Embedded Firmware & Lab IDE UX
- **Header Hardware Bar:** Integrated status bar displaying detected microcontroller, active board FQBN, USB port (`/dev/ttyACM0`), and baud rate.
- **1-Click Verify & Flash:** Prominent Verify (checkmark) and Flash (arrow) action buttons with animated compile status rings and non-blocking diagnostic popovers.
- **Smart Serial Handoff Animation:** Visual transition when uploading firmware: the serial monitor shows a graceful "Port released for flashing..." indicator and seamlessly resumes live streaming within 100ms of flash completion.
- **Clangd C/C++ LSP Gutters:** Non-intrusive diagnostic squiggles, inline type hints, and hover documentation for register addresses and peripheral functions.
- **Binary Size Treemap:** Graphical visualization of compiled `.elf`/`.bin` files showing flash and RAM section consumption with warning thresholds.

### 4.3 Parametric 3D CAD & Fabrication Studio UX
- **Hardware-Accelerated 3D Viewport:** WebGL2/WebGPU Three.js viewport rendering OpenSCAD models with smooth orbit, pan, and zoom controls.
- **Live Parameter Customizer Panel:** Inspects OpenSCAD variables and automatically populates reactive UI controls (sliders for dimensions, toggles for screw holes, dropdowns for connector types).
- **Interactive 3D Calipers & Cut-Planes:** Point-to-point measurement tape with vertex snapping; draggable cross-section plane gizmos to inspect internal clearances and snap-fit joints.
- **Visual 3D CAD Diff:** Side-by-side or overlaid color-coded geometry comparison across Git/VCS revisions (Green = Added, Red = Deleted, Amber = Modified).
- **Slicer & Toolpath Ingest:** 1-click external slicer launcher (`Ctrl+Shift+S`); layer-by-layer G-code previewer showing print time, nozzle temperatures, and filament estimates against the machine's build volume wireframe.

### 4.4 Hardware Lab Bench & Instrumentation UX
- **Multi-Channel Real-Time Serial Plotter:** Canvas-based 60fps graph plotting streaming telemetry (ADC values, temperatures, IMU data) with auto-scaling, pause-and-scrub timeline, and CSV export.
- **Protocol Packet Sniffer:** Visual packet stream decoding I2C, SPI, UART, and CAN packets into clean expandable cards showing device address, register, payload bytes, and ACK/NACK flags.
- **Oscilloscope & Logic Analyzer Viewer:** Multi-trace digital waveform viewer with configurable sample rates, edge triggers, and timing cursors.
- **Live 3D Printer Header Bar:** Ambient telemetry pill displaying hotend/bed temperatures, completion percentage ring, and live webcam hover preview.

### 4.5 Material Stockroom & Physical Reality UX
- **Gridfinity Visual Map:** Interactive 2D drawer layout showing 42mm Gridfinity bin matrices with glowing visual highlights pointing to the exact bin location of a requested part.
- **Dynamic Markdown BOM Chips:** Typing `@part-sku` in project notes generates an interactive chip displaying live stock levels, bin location, and unit price with automatic project build total rollups.
- **Camera Barcode & QR HUD:** Real-time viewfinder with auto-focus, bounding box targeting, and instant stock deduction sliders.
- **Interactive MCU Pinout Explorer:** Visual pinout diagrams for ESP32-S3, RP2040, Arduino Nano, and STM32 with searchable pin functions (PWM, ADC, I2C, SPI) and copy-to-clipboard pin constants.

### 4.6 Computational Notebooks & Visual Flow Automation UX
- **Executable Markdown Cells:** Inline executable blocks (````python {run}````, ````js {run}````, ````lua {run}````) with execution play buttons, duration badges, and stateful memory persistence.
- **Reactive Markdown UI Widgets:** Inline `@slider`, `@knob`, `@toggle`, and `@dropdown` controls embedded directly inside notebook prose that update variables in real-time.
- **Dashboard Grid View (`Super+D`):** 1-click transformation of notebook cells into modular, draggable dashboard card tiles (gauges, metric cards, switchboards, charts).
- **Visual Node Flow Canvas:** Node-RED style visual automation canvas with animated Bezier wires, real-time message packet pulses, wire breakpoints, and inline payload inspection bubbles.

### 4.7 Dual-Tier AI & Security Experience UX
- **Zero-Latency Ghost-Text Autocomplete:** Non-intrusive muted gray inline completions (<50ms) with `Tab` to accept and `Alt+]` to cycle proposals.
- **Side-by-Side Diff Reviewer:** AI-proposed code modifications presented in clean split or inline diffs with 1-click "Accept", "Reject", or "Edit" controls.
- **Privacy Firewall Modal & Live Token Inspector:** Transparent modal displaying exactly which files and tokens are shared with AI models, with visual exclusion tags for `.env` and sensitive credentials.
- **Multi-Credential Pool & Failover Manager UX (API keys only):** Visual account cards, active provider pill, live rate-limit quota meters, and smooth failover notification toast when auto-rotating on HTTP 429 without dropping conversation context.
- **Physical Panic Switch & Vault Lock:** Prominent lock button and hotkey (`Ctrl+Alt+Shift+Z`) to instantly zeroize all in-memory keys and lock the encrypted response vault.

### 4.8 Universal File Engine & Document Cleanup Workbench UX (`Ctrl+Shift+T`)
- **Interactive Hex Grid & Byte Inspector:** Dual-pane hex grid with address offsets, ASCII/UTF-8 column, dynamic byte-type color coding (printable ASCII in cyan, nulls in muted gray, control characters in amber), and a live variable inspector panel decoding byte selections into `int8`..`float64`.
- **Shannon Entropy Heatmap Sparkline:** Contiguous color-coded entropy bar across the top of binary files highlighting encrypted/compressed sections (high entropy red/orange) vs structured code or zero-padded blocks (low entropy blue/green).
- **In-Place Virtual Archive Inspector:** Virtual tree view navigating compressed `.zip`, `.tar.zst`, and `.7z` archives without disk extraction, with 1-click extraction of single files directly into the active project workspace.
- **Virtualized Structured Data Grid:** Rapid tabular viewer for `.csv`, `.tsv`, `.parquet`, `.jsonl`, `.yaml`, and `.toml` with sticky headers, multi-column sorting, regex search, and automatic type inference chips (`# integer`, `Aa string`, `$ currency`).
- **Trojan & Malicious Unicode Security Alert Banner:** Prominent warning strip appearing above documents containing invisible zero-width characters (`\u200B`), Cyrillic homoglyphs, or bi-directional text overrides (`\u202E`), with line-by-line highlight markers and a 1-click "Sanitize & Strip" button.
- **Cleanup Utilities Drawer:** One-click tools for ANSI color code stripping from serial logs, duplicate line removal, case conversions, and Base64/Hex/Radix transformations.

### 4.9 Project Configuration Studio UX (`Ctrl+,` -> Config Studio)
- **Visual Settings Cascade Indicator:** Graphical indicator displaying whether each setting is inherited from *System Defaults*, *Global Config* (`~/.config/makers-notebook/config.json`), *Project Config* (`.maker/config.json`), *Local Overrides* (`.maker/config.local.json`), or *Environment Variables*.
- **AI Model Registry Selector:** Interactive dropdown selecting model aliases (`tier:autocomplete_fast`, `tier:chat_deep`, or custom weights) with live provider ping badges and VRAM budget estimation.
- **Toolchain & Compiler Profile Picker:** Visual switchboard for `arduino-cli`, `cmake`, `cargo`, and custom build scripts, featuring automatic local toolchain detection checkmarks (`✓ arduino-cli 0.35.0 detected`).
- **CAD & Slicer Machine Bounds Setup:** 3D wireframe preview of the active printer's build envelope (`[x, y, z]`) with live nozzle diameter and filament density settings.

### 4.10 Automotive Telemetry Cockpit & BLE Multimeter Dissector UX
- **Universal OBD-II Live Instrument Cluster (`Ctrl+Shift+O`):** Dark OLED digital dashboard featuring swept radial dials (Engine RPM, Vehicle Speed, Manifold Boost/Vacuum), horizontal bar gauges for coolant/intake temperatures, real-time DTC fault code reader with 50,000+ offline definitions and 1-click clear, and continuous CSV/Parquet logger with GPS speed correlation.
- **Universal Bluetooth (BLE) GATT Dissector & Multimeter HUD (`Ctrl+Shift+B`):**
  - Interactive GATT Service & Characteristic Explorer with live notification stream sniffer.
  - Candidate CRC Cracker testing 20+ algorithms concurrently with real-time match percentage badges.
  - Visual 7-segment LCD drag-and-drop bitmask mapper HUD for decoding digital multimeter ASICs (FS9721, DTM0660) directly into engineering units with live autoranging dials.

### 4.11 Universal Radio Studio, RF Instrumentation & SDR Cockpit UX
- **Universal Radio Programmer & Memory Channel Studio:**
  - Tabular spreadsheet grid for memory channels with inline typeahead filtering, drag-and-drop channel reordering, and color-coded band tags (VHF cyan, UHF purple, Airband amber).
  - 1-click codeplug migration modal with radio model selection and visual band-limit capability warnings.
  - RepeaterBook / RadioReference GPS map overlay: visual radius circle query (`r=50km`) with 1-click "Add to Channel Bank" batch button.
  - Hackable Radio Firmware Studio: 1-click bootloader flasher for Quansheng UV-K5/K6 custom firmwares, interactive 128x64 monochrome pixel canvas boot-logo editor, and battery ADC calibration curve tuner.
- **Software Defined Radio (SDR) WebGPU Waterfall & Telemetry HUD:**
  - Full-width 60/120fps WebGPU waterfall with interactive zoomable frequency ruler, mouse-wheel tuning, and draggable filter passband handles.
  - Color map themes: Viridis, Thermal Amber, Phosphor Green, Cyberpunk Neon, and Deep Ocean.
  - Aviation radar polar scope (ADS-B 1090 MHz) with vector velocity tags and offline OpenStreetMap tile overlay.
  - Live satellite image viewer decoding NOAA APT line-by-line imagery with real-time false-color cloud and infrared enhancement overlays.
  - APRS packet telemetry map: live station beacon markers, telemetry graphs, and bi-directional message chat bubbles.
- **Audio & Baseband RF Signal Inspector & Offline Decoder UX:**
  - Synchronized dual-pane time-domain waveform scrubber and audio-rate spectrogram with logarithmic frequency axis (0–24 kHz).
  - Sub-audio CTCSS tone and DCS digital squelch auto-detector banner displaying decoded sub-carrier frequency (e.g. `88.5 Hz [Tone 08]`) and 1-click "Apply to Channel" button.
  - Decoded media galleries: SSTV line-by-line rasterizer canvas showing live scanline decoding with slant correction slider; NOAA APT satellite image preview with false-color composite toggles; and APRS packet stream console with message payload inspector.
  - Baseband I/Q playback buffer control bar: loop scrubbing, time-stretch pitch preservation, center frequency tuning slider, and direct re-injection to SDR demodulators.
- **Off-Grid LoRa Mesh Radio Visualizer (Meshtastic & Reticulum):**
  - Interactive force-directed node graph with link SNR/RSSI edge badges, hop counters, and offline vector map GPS positioning.
  - Tabbed encrypted messaging console with packet ACK checkmarks and visual route traceroute diagrams (`Hop 1 -> Hop 2 -> Destination`).
- **RF Test Bench & Vector Network Analyzer Cockpit (NanoVNA & TinySA):**
  - Multi-trace sweep canvas with S11 return loss (dB), VSWR curve (with 1.5:1 / 2.0:1 limit lines), and interactive complex Smith Chart ($R + jX$) with series $L/C$ readouts.
  - 1-click $L/C$ impedance matching network calculator and TDR coax cable length fault locator.
- **Ham Radio Rig Control Bar & Satellite Pass Horizon Radar:**
  - Hamlib CAT toolbar pill with weighted VFO tuning dial, mode pills (USB, LSB, CW, FM, DATA), filter slider, and failsafe PTT button.
  - Polar satellite pass horizon tracker with AOS/LOS countdown timers, azimuth/elevation rotor angles, and real-time Doppler shift VFO correction.

### 4.12 Universal Multi-Protocol Transfer Hub & Local P2P Lan-Drop UX
- **Unified Transfer Tray & Progress Cockpit:**
  - Non-blocking slide-out drawer displaying concurrent segmented transfers across HTTP/3, FTPS, SFTP, WebDAV, Rsync, S3, TFTP, MQTT, and BitTorrent.
  - Speed gauges, chunk checksum verification indicators, retry controls, and post-transfer action dropdowns.
- **Local P2P Lan-Drop Sharing Radar:**
  - Animated radial proximity radar discovering nearby workbench machines, shop tablets, and laptops over mDNS and BLE.
  - Device avatar pills with platform icons (Linux, macOS, Windows, Android) and verified Ed25519 node badges.
  - Visual SAS PIN / QR-code pairing modal for instantaneous MitM-proof trust establishment.
  - 1-click ribbon file/project drop: drag any file onto a discovered peer avatar to dispatch high-speed gigabit LAN transfers.

---

## 5. Design System & Ergonomic Specification

```
┌─────────────────────────────────────────────────────────────────────────────────────────────────┐
│                                    DESIGN SYSTEM FOUNDATION                                     │
├────────────────────────────┬────────────────────────────┬───────────────────────────────────────┤
│ Color & Theme Palette      │ Typography System          │ Component Densities                   │
├────────────────────────────┼────────────────────────────┼───────────────────────────────────────┤
│ • High-Contrast OLED Dark  │ • UI: Geist / Inter Sans   │ • Compact (Desktop Lab Bench)         │
│ • Workbench Warm Amber     │ • Code: JetBrains Mono     │ • Comfortable (Tablet Workbench)      │
│ • Solar High-Contrast Light│ • Math: KaTeX TeX Fonts    │ • Touch-Target (Mobile Shop Floor)    │
│ • E-Ink Monochromatic     │ • Optical size adjustments │ • 48px minimum touch buttons          │
└────────────────────────────┴────────────────────────────┴───────────────────────────────────────┘
```

### 5.1 Color Themes & Ergonomic Palettes
- **OLED Lab Dark (Default):** Deep true blacks (`#0a0a0c`), slate borders (`#27272a`), cyan accent (`#06b6d4`), amber warnings (`#f59e0b`), emerald successes (`#10b981`). Minimizes eye strain during late-night soldering and debugging.
- **Workbench Warm Amber:** Dark charcoal background with soothing amber phosphor accents (`#f59e0b` / `#fbbf24`), optimized for reduced blue-light exposure in shop environments.
- **Solar High-Contrast Light:** Crisp white/gray background with deep charcoal typography and saturated color chips, designed for daytime readability in sunlit workshops and outdoor flight-line testing.
- **E-Ink Monochromatic:** 1-bit high-contrast black-and-white theme with dithering patterns, engineered for ultra-low-power e-paper displays on custom lab monitors.

### 5.2 Typography & Information Architecture
- **UI & Controls:** *Geist Sans* or *Inter* (12px–14px, high x-height, clear numeric tabular figures for specs and tolerances).
- **Code, Data & Instruments:** *JetBrains Mono* with programming ligatures, distinct `0`/`O` and `1`/`l`/`I` glyphs, and tabular figures for hex dumps, serial logs, and pin lists.
- **Mathematical Formulations:** KaTeX TeX font rendering for electrical equations, Ohm's law formulas, and thermal resistance models.

### 5.3 Auditory & Haptic Feedback Architecture
- **Non-Jarring Audio Cues:** Optional discreet auditory chimes for long asynchronous operations:
  - Firmware upload complete (soft high chime).
  - Compilation error (subtle low double-knock).
  - 3D print layer alert or finish (melodic chime).
  - Emergency panic switch / vault zeroized (firm mechanical click).
- **Haptic Patterns:** Haptic vibration impulses on mobile devices during barcode/QR scan detection and part deduction confirmations.

---

## 6. Phased UI/UX Implementation Roadmap

The UI/UX roadmap maps directly to the five engineering milestones defined in [`roadmap-detailed.md` §5.0](roadmap-detailed.md#50-release-milestones--phase-dependency-map). Each milestone establishes explicit UI deliverables, design artifacts, interaction contracts, and user testing benchmarks.

```mermaid
flowchart LR
    M1["Milestone v0.1<br/><b>Bench Alpha</b><br/>Ribbon + Code + Serial"] --> M2["Milestone v0.2<br/><b>Notebook</b><br/>Visual Spaces + CAD + VCS"]
    M2 --> M3["Milestone v0.3<br/><b>Assistant</b><br/>Transfer + AI + Inventory"]
    M3 --> M4["Milestone v1.0<br/><b>Universal Lab</b><br/>Instruments + Mobile + Automation"]
    M4 --> M5["Post-1.0<br/><b>Enterprise & Deep Isolation</b><br/>VHDs + MicroVMs + Sim Bridges"]
```

---

### Milestone v0.1: "Bench Alpha" — Core Ribbon & Embedded Workbench
*Corresponds to Engineering Phases 1, 5 (Arduino core), and 10 (Serial monitor).*

#### Focus
Deliver a zero-latency, distraction-free desktop cockpit for firmware development and hardware logging with a functional horizontal ribbon.

#### UI/UX Deliverables
1. **Ribbon Window Manager Core:**
   - Smooth 1D horizontal panning ribbon with kinetic trackpad physics and mouse wheel scroll.
   - Column resizing, reordering, and full-width expand/restore (`Super+F`).
   - Dynamic vertical sub-splitting (e.g. editor on top, serial monitor on bottom).
   - Multi-project virtual desktops (`Super+1..9`) with workspace switching transitions (<15ms).
2. **Editor & Note Experience:**
   - Markdown split-view editor with synchronized scrolling, wiki-links, and KaTeX math formulas.
   - CodeMirror 6 code editor with embedded C/C++ syntax highlighting, line numbers, and LSP diagnostics.
   - Reverse-delta time-machine slider at the top of the editor for scrubbing historical file changes.
3. **Embedded Lab Bench UI:**
   - Prominent header bar with target board FQBN selector, USB port picker, and Verify/Upload buttons.
   - Native USB serial monitor pane with baud rate dropdown, autoscroll lock, line ending selector, and DTR/RTS reset toggles.
   - Smart serial handoff animation during microcontroller firmware flashing.
4. **Project Hub & Global Omnisearch (`Ctrl+Shift+F`):**
   - Clean project card launcher displaying recent hardware projects, tags, and last-edited timestamps.
   - High-speed fuzzy search modal for instant file and note navigation.
5. **Selective Note Encryption UI** *(moved to v0.3 with Phase 8)*:**
   - `#encrypted` frontmatter badge with password prompt modal and key recovery notice.

#### UX Success Metrics
- Keystroke-to-screen latency strictly <8ms.
- Virtual desktop hotkey switch latency <15ms.
- 100% crash-free ribbon virtualization with 20+ columns open.

---

### Milestone v0.2: "Notebook" — Visual Workspaces, Multi-VCS & Parametric CAD
*Corresponds to Engineering Phases 2, 3 (Templating without AI), 6 (Git/jj/Fossil, SSH/SFTP), and 7 (CAD Studio).*

#### Focus
Expand the notebook into a multi-modal engineering canvas with visual mindmaps, Kanban task boards, parametric 3D CAD modeling, and multi-VCS version control.

#### UI/UX Deliverables
1. **Markdown-Native Visual Workspaces:**
   - Bi-directional Markdown Mindmap canvas with smooth pan, zoom, branch folding, and SVG/PDF export.
   - Markdown Kanban board with drag-and-drop card interaction, column status chips, and instant 1-click toggle to raw Markdown text.
   - Global task aggregator aggregating open `- [ ]` tasks across all projects on a virtual desktop.
   - **Unified Engineering Calendar, Task Studio & Timeline/Gantt View (`Ctrl+Shift+C`):** Multi-view interactive planner (Month, Week, Day, Agenda, Timeline/Gantt) bi-directionally synchronized with Markdown `- [ ]` tasks and CalDAV / `.ics` integration. Automated shop maintenance alerts (3D printer lubrication, desiccant bake, solder paste shelf-life, LiPo conditioning). Active event triggers executing automated compilation/flashing, overnight lab bench SCPI sweeps, and multi-VCS snapshot commits.
2. **Parametric 3D CAD Studio:**
   - WebGL2/WebGPU 3D viewport rendering OpenSCAD models at 60fps with orbit, pan, and zoom gizmos.
   - Reactive Parameter Customizer sidebar automatically parsing OpenSCAD code into UI sliders and toggles.
   - Interactive 3D measurement calipers with snap-to-vertex tape and cross-section clipping plane sliders.
   - Multi-format 3D viewer for STL, 3MF, STEP, and OBJ models.
   - Visual 3D CAD diff inspector showing geometric differences in color-coded overlays (Green/Red/Amber).
3. **Multi-VCS Hub Experience:**
   - Interactive visual commit tree graph displaying Git, Jujutsu (`jj`), and Fossil SCM branches and revisions.
   - Fast branch switcher dropdown (`Ctrl+B`) with fuzzy search.
   - Side-by-side visual diff inspector with chunk staging and discard controls.
   - 1-click Coordinated Multi-Commit dialog committing code to Git and lab notes to Fossil simultaneously.
4. **Remote Lab & SSH Vault UI:**
   - Remote target manager for lab Raspberry Pis, 3D printer hosts, and servers.
   - Embedded SSH terminal panes and SFTP remote directory browser with live file editing.
   - Encrypted SSH Key Vault modal for key generation, OS keychain binding, and 1-click deployment.
5. **Document Analysis & Cleanup Workbench (`Ctrl+Shift+T`):**
   - Comprehensive utility drawer for code formatting, ANSI sequence scrubbing, line sorting, Base64/Hex/Radix conversions, and cryptographic hash verification.
6. **Templating Studio:**
   - Template browser and interactive form generator modal (`{{ input.voltage | prompt(...) }}`).
   - Live dry-run template preview with variable substitution.

#### UX Success Metrics
- 3D CAD viewport maintains steady 60fps during orbit and pan operations.
- Bi-directional Markdown ↔ Mindmap/Kanban edits reflect with zero desynchronization or cursor jumping.
- Branch switcher (`Ctrl+B`) renders commit tree in <30ms.

---

### Milestone v0.3: "Assistant" — Transfer Hub, Dual-Tier AI & Stockroom Inventory
*Corresponds to Engineering Phases 4 (Transfers & Slicer Ingest), 8 (Dual-Tier AI & Hardened Vault), and 9 (Material Inventory).*

#### Focus
Supercharge the workbench with automated file transfers, local and cloud AI assistance, strict privacy controls, and physical stockroom inventory management.

#### UI/UX Deliverables
1. **Universal Transfer Hub, Multi-Protocol Engine & Local P2P Lan-Drop:**
   - Multi-protocol transfer drawer monitoring concurrent transfers across HTTP/3, FTPS, SFTP, WebDAV, Rsync deltas, S3/MinIO, TFTP, MQTT, and BitTorrent.
   - Local P2P Lan-Drop Sharing Radar: animated radial discovery of nearby workbench nodes (mDNS/BLE), Ed25519 identity avatars, SAS PIN / QR pairing modal, and 1-click drag-and-drop file/project sharing.
   - Wireless microcontroller OTA flash manager (ESP32/Pico W/STM32) and toolchain background downloads.
   - 1-click external slicer launch button (`Ctrl+Shift+S`) with G-code metadata watcher.
   - Ambient 3D printer telemetry status pill in the header with live nozzle/bed temperatures and completion ring.
   - Automated post-print snapshot card inserted into the project build log.
2. **Dual-Tier AI & Cybernetic Co-Creation Experience:**
   - **Cybernetic Co-Creation Master Toggle (`Super+Shift+A`):** Header switch and status bar indicator allowing instantaneous toggling between active cybernetic co-creation (glowing cyan badge) and zero-drain standby (dim gray pill, `thread::park`, 0 background CPU/RAM usage).
   - **Unified Chat Model Switcher (`Ctrl+M` / Header Dropdown):** Instantaneous mid-conversation model switching between local models (any scale: 0.5B, 7B, 14B, 32B, 70B, 120B, MoE) and cloud providers (a frontier reasoning model, a frontier reasoning model, a frontier reasoning model, a reasoning-tier model) with zero context drop, universal context translation, and per-message model attribution badges.
   - **Unified Autocomplete Switcher (`Ctrl+Shift+M` / Status Bar Pill):** Fluid switcher between sub-20ms local ghost-text, deep contextual local weights (7B/14B), and cloud streaming endpoints, with a live **Speculative Decoding** status badge.
   - **AI Model & VRAM Manager (`Ctrl+,` -> AI Studio):** Graphical manager for local weights (`.gguf`, `.safetensors`, `.onnx`), custom disk path browser, 1-click Hugging Face Hub downloads, local server bridges (Ollama, LM Studio, vLLM), and interactive GPU layer-offload slider (`n_gpu_layers`) with live VRAM budget calculation.
   - **Smallest-Viable-Model Router & Tier Badge:** Real-time header/status badge indicating current task tier (`L0 Hard Logic`, `L1 Tiny Local 0.5B`, `L2 Fast Cloud 7B`, `L3 Frontier Reasoning`) with task difficulty rating (0.00–1.00) and live token savings counter.
   - **Hard-Logic Short-Circuit Notification Chip:** Subtle toast/chip when tasks are resolved purely via deterministic Layer 1 native Rust/WASM code ("Resolved via Hard Logic — 0 tokens consumed, 0.4ms").
   - Sub-50ms local ghost-text autocomplete with non-intrusive gray typography.
   - Cloud API AI side-panel with rich markdown rendering, math formulas, and interactive code blocks.
   - Inline code diff reviewer displaying AI-suggested modifications with "Accept", "Reject", and "Edit" buttons.
   - Context attachment chips (`@file`, `@cad-model`, `@bom`, `@terminal`, `@git-diff`).
   - Multi-account failover indicator displaying active credential status and automatic failover notifications.
   - **AI Token Allocation, Autonomous Sprints & "Token Dump" Studio (`.maker/ai_budget.json`):** Dedicated token budgeting HUD allowing makers to schedule overnight or idle-time autonomous AI sprints with hard project/milestone token and dollar caps, visual token burn-down gauges, and intelligent ROI optimization algorithms prioritizing high-value deliverables (comprehensive unit test suites, C++ refactoring, formal reports) while pruning deterministic tasks to Layer 0 hard logic.
3. **Privacy Firewall & Security Vault UX:**
   - Granular privacy firewall configuration modal showing exact file whitelist/blacklist boundaries.
   - Real-time AI Token Payload Inspector displaying the exact payload sent to models.
   - Hardened Encrypted Response Vault management UI with physical YubiKey/FIDO2 hardware token pairing.
   - Emergency Zeroize Panic Switch button and hotkey (`Ctrl+Alt+Shift+Z`) for instantaneous memory wipe.
4. **Material Inventory, Gridfinity & Webhook Engine:**
   - Stockroom database browser with parametric passives filter, semiconductor package chips, and fastener spec selector.
   - Interactive 42mm Gridfinity drawer bin visualizer highlighting component physical storage locations with 1-click visual "Pick-to-Light" LED triggering.
   - Camera QR, Code 128, and high-density 2D DataMatrix (ECC200) scanner modal for webcam/desktop instant receiving and stock deduction.
   - Distributor order ingest dialog parsing DigiKey/Mouser/LCSC bag labels and packing slips.
   - Kit Buildability shortage visualizer card displaying exact bottleneck components and batch build capacity.
   - Parametric replacement & drop-in alternative suggester popover with live Octopart/FindChips price break indicators.
   - USB precision digital counting scale live weight/piece-count HUD widget.
   - Spoolman integration panel with remaining spool weight bars, NFC/RFID tag reader/writer status, and AMS/MMU slot indicators.
   - Dynamic BOM generator linking `@part-sku` chips directly to cost calculations and automated reserve/deduct workflows.
   - Webhook & API integration console for managing signed outbound HTTP event webhooks (HMAC-SHA256), monitoring delivery logs with retry controls, and viewing the real-time WebSocket telemetry stream.

#### UX Success Metrics
- Ghost-text autocomplete latency <50ms.
- Zero private file leaks: Privacy firewall visually intercepts and flags 100% of blacklisted files.
- Barcode/QR scan-to-stock lookup response <200ms.

---

### Milestone v1.0: "Universal Lab" — Hardware Instruments, Mobile APK & Reactive Flows
*Corresponds to Engineering Phases 10 (Full Hardware Bench), 11 (Android, PWA & Sync), and 12 (Notebooks & Flow Automation).*

#### Focus
Deliver the complete physical computing experience across all platforms with live benchtop instrumentation, mobile Android APK, interactive computational notebooks, and visual flow logic.

#### UI/UX Deliverables
1. **Complete Hardware Bench, Radio Lab & Instrument UI:**
   - Multi-channel real-time serial plotter with trigger cursors, split axis views, and CSV export.
   - **Universal Radio Programmer & Memory Channel Studio:** Spreadsheet-like channel editor, 1-click cross-vendor codeplug migration, RepeaterBook GPS radius queries, and Quansheng UV-K5/K6 custom firmware bootloader flasher with 128x64 boot-screen canvas.
   - **Software Defined Radio (SDR) WebGPU Waterfall & Decoders:** 60/120fps hardware-accelerated spectral waterfall, interactive band plan overlays, analog demodulators, DMR Tier I/II, P25, ADS-B aircraft polar radar, AIS marine tracker, NOAA APT false-color satellite weather image stream, SSTV, APRS map, FT8, and 200+ ISM device decoders.
   - **Audio & Baseband RF Signal Inspector & Offline Decoder:** Dual-pane waveform and audio spectrogram scrubber, CTCSS sub-audio tone / DCS detector, offline demodulators (SSTV image gallery with slant correction, NOAA APT satellite image preview, APRS packet console), and baseband I/Q playback buffer with loop scrubbing.
   - **Off-Grid LoRa Mesh Radio Visualizer:** Dynamic force-directed network graph (Meshtastic & Reticulum), offline vector map GIS overlay, and encrypted tabbed messaging terminal.
   - **RF Test Bench & Vector Network Analyzer Cockpit:** NanoVNA S11/S21 real-time sweep visualizer, interactive complex Smith Chart ($R + jX$), VSWR curves, $L/C$ tuner, TDR coax cable length fault locator, Touchstone `.s1p`/`.s2p` import/export, and TinySA spectrum analyzer.
   - **Ham Radio Rig Control Bar & Satellite Pass Horizon Radar:** Hamlib CAT rig control pill with weighted VFO tuning dial, polar satellite pass horizon plot with Doppler shift VFO tuning, antenna rotator steering, ADIF 3.x logbook, and live NOAA SWPC space weather widget.
   - Universal Bluetooth (BLE) GATT Explorer & Multimeter Dissector modal (`Ctrl+Shift+B`) with live notification sniffer, automated CRC candidate cracker, and visual 7-segment LCD drag-and-drop bitmask mapper HUD.
   - Universal OBD-II & Automotive Telemetry Cockpit (`Ctrl+Shift+O`): Radial swept dials (RPM, Speed, Boost/Vacuum), horizontal bar gauges, live multi-channel sensor plotter, DTC fault code reader with 50,000+ offline definitions and 1-click clear, and continuous CSV/Parquet logger with GPS correlation.
   - Libsigrok logic analyzer visualizer and I2C/SPI/CAN protocol packet sniffer cards.
   - SCPI instrument control dashboard for benchtop power supplies, digital multimeters, and electronic loads.
   - Oscilloscope waveform capture viewer with 1-click embed into markdown build notes.
   - Interactive electronic engineering calculators (Ohm's law, voltage dividers, steps/mm, IPC-2152 trace widths, RF antenna length).
   - MCU Pinout Explorer with searchable visual pinout graphics for ESP32-S3, RP2040, STM32, and Arduino.
2. **Universal Mobile & PWA Experience:**
   - Standalone Native Android APK with direct USB-OTG serial connection and CameraX barcode scanning.
   - Universal Installable PWA with 100% offline persistence via Origin Private File System (OPFS).
   - Touch-optimized responsive ribbon layout with swipe-up drawers and 48px touch targets.
   - Optional sealed Docker server web client with WebSerial WebSocket proxy and passkey (WebAuthn) login.
   - Optimistic local-first multi-device background sync engine.
3. **Computational Notebooks & Dashboards:**
   - Executable Markdown cells (Python, JavaScript, Lua, Bash) with persistent kernel memory badges.
   - Reactive UI widgets (`@slider`, `@knob`, `@toggle`, `@dropdown`) embedded inside markdown text.
   - Dashboard Grid View (`Super+D`) transforming notebooks into interactive card cockpits.
   - Embedded HTTP/API request runner with JSON tree inspector and variable piping.
4. **Visual Automation Flow Editor (Node-RED Style):**
   - Infinite visual automation canvas with drag-and-drop nodes and animated Bezier wires showing live data pulses.
   - Comprehensive trigger palette (`on_file_save`, `on_serial_data`, `on_print_finish`, timers, webhooks).
   - Flow debugger with wire inspection bubbles, execution latency badges, and pause breakpoints.
5. **Extensible Plugin Marketplace, AI Plugin Forge & Security Sandbox UI:**
   - **Pre-Install Source Code & Disassembly Inspector:** Full-width inspection drawer opening prior to plugin installation or execution, providing read-only Tree-Sitter syntax highlighting for TypeScript/JavaScript/JSON and live WebAssembly Text format (`.wat`) disassembly for compiled WASM with exported/imported symbol table navigation.
   - **Action Reality Check & Event Matrix Tab:** Interactive table mapping every registered Event Bus trigger, Automation API method, UI ribbon injection, and outbound HTTP domain directly to exact source code lines, visually alerting makers to unused permissions or undeclared API attempts.
   - **Model-of-Choice AI Security Audit Dialog:** Model selector dropdown allowing users to dispatch plugin code to any local offline model (`local:qwen-2.5-coder-32b` via `llama.cpp`) or frontier cloud model (the frontier reasoning tier (`registry:reasoning`)) with Privacy Firewall pre-flight token previews. Surfaces an interactive Security Report Card with risk rating (0–100), plain-English behavioral summary, clickable line annotations, and mandatory user approval gate (`Approve & Install`, `Approve Restricted`, `Reject`).
   - **Graphical Plugin Marketplace (`Ctrl+Shift+X`):** Clean ribbon catalog with categories (Inventory, Drivers, CAD, Kernels, Themes), verified trust badges (Official Core, Verified Community, Local Author, Untrusted), version history, changelogs, and 1-click install/rollback.
   - **Granular Capability Permission Modal:** Android/iOS-style security prompt disclosing explicit declared capabilities (`cap:inventory.*`, `cap:serial.*`, `cap:scpi`, `cap:net.domains`, `cap:fs.project_only`) with per-permission toggle switches.
   - **AI Plugin Forge Studio (`Ctrl+Shift+P` -> "AI Plugin Forge"):** Natural-language conversational plugin development wizard, live prompt-to-code synthesis pane, and sandboxed in-app testing workbench with virtual hardware fixtures and 1-click Ed25519 packaging.
   - **Emergency Kill Switch (`Ctrl+Alt+Shift+K`):** Global visual safety status pill in status bar with instant panic stop for all running plugins.

#### UX Success Metrics
- Mobile Android USB-OTG serial stream renders at 60fps with zero frame drops.
- Computational notebook slider-to-plot update latency <16ms.
- Visual flow canvas routes 1,000 events/sec without UI stutter.
- Plugin sandbox instantiation latency <25ms; AI Plugin Forge hot-reloads test builds in <500ms.

---

### Milestone Post-1.0: "Enterprise & Deep Isolation" — Virtual Hard Disks & Simulation
*Corresponds to Engineering Phase 13 (Advanced Isolation & Long-Tail Integrations).*

#### Focus
Enterprise-grade isolation, confidential hardware design, multi-team binary locking, and virtual circuit simulation.

#### UI/UX Deliverables
1. **Encrypted VHD Workspaces:**
   - Dedicated wizard to create, mount, and manage Encrypted Virtual Hard Disks (`.vhd`, `.vhdx`, LUKS containers) with OS privilege helpers.
   - Visual container mount status pill in the header with auto-lock inactivity timer.
2. **Consolidated Project Vault & Tiered Storage Cockpit (§3.4.6):**
   - **Interactive Vault Creation & Reconfiguration Wizard (`Ctrl+,` -> Storage & Vault):**
     - *Encryption Selector:* Segmented toggle: `Disabled (Raw Speed)` | `AES-256-GCM (Hardware Accelerated)` | `ChaCha20-Poly1305 (Mobile / Low-Power ARM)`. Secure master passphrase input with real-time entropy meter and Argon2id memory-cost slider (16MB–256MB).
     - *Block-Level Deduplication:* FastCDC toggle with live duplicate detection telemetry (`"FastCDC + BLAKE3: 43% estimated disk savings across shared SDKs & KiCad 3D models"`).
     - *Compression Selector & Slider:* Segmented choice: `None` | `LZ4 (Ultra-Fast 4GB/s, Mobile Friendly)` | `Zstd (Zstandard)`. For Zstd, an interactive slider tunes Levels 1–19 with real-time trade-off tooltips (Level 1–3 for general use, Level 9–15 for high density, Level 19 for cold archives).
     - *Platform Runtime Profile Selector:* Choice between `Auto-Detect` | `Windows (Pure Rust / Drive V:)` | `Linux (Pure Rust / Zero-Sudo)` | `Android (Scoped Storage SAF with 4MB streaming buffer)` | `Web Browser (WASM OPFS Direct I/O)`.
     - *1-Click "Compact Vault" Button:* Runs zero-block hole-punching and TRIM deallocation to instantly shrink host `.vhdx` file size after project purges.
   - **Project Vault Archive Manager:** Right-click context menu on any project card: *"Archive to Project Vault"*. Packs inactive builds into the single `makers_project_vault.vhdx` on bulk storage with animated packing progress bar.
   - **Zero-Elevation Userland Vault Browser:** Browse historical projects directly inside the Project Hub without mounting the virtual disk or typing administrator/root passwords. Search old notes, inspect schematics, view 3D STL thumbnails, and extract individual files via drag-and-drop.
   - **Instant SQL Catalog Search & BOM Cross-Referencing:** Omnisearch (`Ctrl+Shift+F`) queries across the entire `vault_index.db` catalog in <2ms, displaying historical projects, code functions, and BOM parts without mounting the VHDX. Clicking *"Where did I use this?"* on any component in the inventory shows every archived project that ever used that part with its wiring and code.
   - **1-Click "Revive to SSD" Action:** Instantly unpacks an archived project from the bulk vault back onto the high-speed NVMe working tree for active editing.
   - **Tier Status & Storage Telemetry Pills:** Header status pill displaying active SSD working set capacity (e.g., `SSD: 12.4 GB (4 active builds)`) vs. Cold Bulk Vault capacity (`Vault: 148 GB (42 archived builds)`).
   - **Vault Snapshot Mirroring Status:** Background backup status indicator showing replication state to secondary drive or home NAS (`✓ Mirror synced 2h ago`).
3. **MicroVM & Hardware Enclave UI:**
   - Integration modal for Firecracker microVM key daemons, TPM 2.0 chips, and Apple Secure Enclave.
4. **Enterprise Multi-VCS Binary Locking:**
   - Visual file lock chips in the ribbon headers and file tree for SVN (`svn lock`) and Perforce Helix Core (`p4 edit`).
   - Real-time lock ownership avatars and collision alerts for shared CAD and PCB assets.
   - Sapling (`sl`) and Mercurial (`hg`) interactive smartlog graph visualizations.
5. **Virtual Hardware Simulation Bridges:**
   - Wokwi CLI and Renode simulation viewer panes embedded directly on the ribbon for testing firmware without physical hardware.
6. **Enterprise Inventory Sync:**
   - Multi-site InvenTree REST synchronization, automated purchase order generation, and ERP connectors.

---

## 7. Interaction Contract & UX Verification Checklist

Every new feature added to Maker's Notebook must fulfill this UX Verification Checklist prior to merging:

- [ ] **Performance SLA Verified:** Feature runs within its designated latency budget (§2.3 of `roadmap-detailed.md`).
- [ ] **Ribbon Integration Compliant:** Window pane behaves properly inside the infinite horizontal ribbon, supporting kinetic scroll, column resize, vertical sub-splits, and fullscreen zoom (`Super+F`).
- [ ] **Spatial State Persisted:** Pane state, cursor position, and zoom levels serialize cleanly into `.maker/workspace.json`.
- [ ] **Theme & Contrast Validated:** Tested across OLED Lab Dark, Workbench Warm Amber, and Solar High-Contrast Light themes.
- [ ] **Keyboard Accessible:** Operable 100% via keyboard shortcuts without requiring mouse interaction.
- [ ] **Responsive & Touch Safe:** Touch targets meet the 48×48px minimum on mobile/tablet viewports; no hover-only dependency.
- [ ] **Offline First:** Operates fully without active internet connectivity or external server daemons.
- [ ] **Privacy Honored:** Honors the project's Privacy Firewall boundaries; zero sensitive data leak into AI payloads.
