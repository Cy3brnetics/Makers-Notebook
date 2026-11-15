# Lab tools

**Lab tools** (`Ctrl+Shift+L`) is one column with a tool picker. Bluetooth meters have their own **Bench devices** column (`Ctrl+Shift+E`).

> **How these were tested.** No radios, instruments, CNC machines, cameras or probes were connected during development. Every tool was tested against a simulator or a stand-in program that speaks the real protocol (SCPI over TCP, ELM327, GRBL, rtl_tcp, Modbus TCP, NanoVNA shell…). The one exception is the AN9002 Bluetooth multimeter, whose driver was checked against a real meter. Treat each tool as "should work; please report what doesn't".

![Simulator streaming into the plotter](../images/simulator-plotter.png)

## Measuring and calculating

| Tool | What it does |
| :--- | :--- |
| **Calculators** | Ohm's law, voltage divider (with E-series picks), LED resistor, battery life, steps/mm, PCB trace width (IPC-2221), antenna length, RC filters |
| **MCU pinouts** | Searchable pin maps for common boards, plus your own in `.maker/pinouts/` |
| **Instruments (SCPI)** | Power supplies, electronic loads and multimeters over TCP, USB serial or USBTMC, through declarative profiles (`*.maker-scpi.json`). Covers sweeps with a voltage ceiling, oscilloscope waveform capture, and battery discharge/Rdc/charge tests with a capacity history. |
| **Logic analyzer** | Capture through `sigrok-cli`, view VCD files, decode UART, I²C, SPI and CAN |
| **Thermal camera** | MLX90640-style sensors over serial: palettes, hot/cold spots, boxes, alarms |
| **Microscope** | USB camera or photos, calibrated measurements, focus stacking, comparison with a known-good board |

![Calculators](../images/lab-calculators.png)

## Buses and vehicles

| Tool | What it does |
| :--- | :--- |
| **OBD-II** | ELM327/STN adapters: live PIDs, trouble codes, vehicle profiles. Clearing codes needs two confirmations and the car stopped. |
| **CAN & Modbus** | slcan or SocketCAN with DBC decoding; Modbus RTU/TCP registers and coils. Transmitting and writing are manual only. |
| **Debug probe** | `probe-rs`: CMSIS-SVD register browser with live reads, memory viewer, RTT console, flash and reset |

## Radio

| Tool | What it does |
| :--- | :--- |
| **RF (NanoVNA / TinySA)** | S11/S21 sweeps, Smith chart, VSWR, L-match calculator, TDR, Touchstone files |
| **Ham station** | Rig and rotator control through Hamlib's `rigctld`/`rotctld`, hold-to-talk PTT with a watchdog, satellite passes (SGP4), ADIF log, Maidenhead grid, space weather |
| **Audio & I/Q inspector** | Waveforms and spectrograms, CTCSS/DCS detection, CW, DTMF and APRS decoding, I/Q files |
| **SDR lab** | `rtl_tcp` waterfall, click-to-tune, NFM/WFM/AM/USB/LSB audio, I/Q recording, ADS-B, `rtl_433` sensors. Receive only. |
| **LoRa mesh** | Meshtastic nodes, map, chat with delivery ticks, traceroute; Reticulum status |
| **Radio programmer** | Channel grid, CHIRP CSV in and out, fit checks for a target radio, Quansheng UV-K5 reads (writing to radios is not built) |

## Making

| Tool | What it does |
| :--- | :--- |
| **CNC & laser** | GRBL control with Hold, Resume and Reset always visible, jobs that pause on the first error, SVG laser paths by colour, Excellon drilling, height-map levelling |
| **TinyML studio** | Record labelled samples from the serial plotter, train a small classifier, export a C header (checked against `gcc`) |
| **Simulator** | Run firmware in **Wokwi** (cloud, needs a token) or **Renode** (local). The simulated UART output goes to the serial monitor and plotter. |

## Bluetooth meters

**Bench devices** (`Ctrl+Shift+E`) reads multimeters through `.maker-ble-driver.json` drivers: live readout, plot, min/max/mean and CSV log. A GATT explorer helps reverse-engineer unknown meters: raw packets, framing detection, a byte-change map, and a checksum cracker over common sums and CRCs. The AI can read the meter through the read-only MCP tool `read_ble_multimeter`.

## Programs that run separately

GPL-licensed tools (sigrok, Hamlib, rtl_433, Meshtastic) are run as separate programs and never linked into the app. Each can be pointed elsewhere with an environment variable (`MN_SIGROK_CLI`, `MN_RTL433`, `MN_PROBE_RS`, `MN_RENODE`, `MN_WOKWI_CLI`…), which is also how the tests swap in stand-ins.
