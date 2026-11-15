# ADR 0015: Bluetooth LE bench devices with declarative drivers

- **Status:** Accepted (2026-11-13).
- **Scope:** `roadmap-detailed.md` Phase 10, "Universal BLE hardware bridge, interactive GATT Explorer & multimeter protocol reverse-engineering workbench (`.maker-ble-driver.json`)". First item of Phase 10 to be built.

## Context

Cheap Bluetooth meters and sensors ship with poor phone apps. Most stream a small packet over a GATT notification. The first target is an ANENG AN9002 multimeter. Its data turned out to be an 11-byte frame XOR-ed with a fixed key, and once unscrambled it is a picture of the LCD: segment bits for four digits and decimal points, plus bits for each unit, AC/DC and button icon.

## Decisions

1. **`btleplug` for the radio** (BlueZ on Linux, WinRT, CoreBluetooth), in a new `mn-ble` crate.
2. **Read and notify only.** The crate has no write path, so a BLE relay or smart plug cannot be switched from the app. That keeps the hardware safety rule simple, and streaming and logging start and stop only on user actions.
3. **Drivers are data** (`*.maker-ble-driver.json`, format 1): name/service match rules, the notify characteristic, frame length and header (used to resynchronise split packets), an XOR key, a check byte, and a decoder:
   - `lcd7`: digit segment bit runs, a segment-pattern table, prefix bits (minus, decimal points), annunciator bits for units in display order, AC/DC bits and named flags (hold, rel, min, max, auto, low_battery, diode, continuity);
   - `number`: fixed binary fields (`u16le` at an offset, times a scale, with a unit).

   Readings carry the shown text, number, unit, base unit, base value, AC/DC, a function name and flags. Drivers load from the project's `.maker/ble-drivers/`, then `<app data>/ble-drivers/`, then the built-in set. A broken driver can only mis-decode; problems are listed in the UI.
4. **How the AN9002 protocol was established.** Packets were captured from a real meter while its screen was read out by hand. The digit layout was found by searching the captures for bit positions that behave like 7-segment digits. The annunciator table was cross-checked against `github.com/blackPantherOS/Aneng-Bluetooth-DMM` (GPL-2.0) and agreed with both capture sessions in every mode: AC/DC V and mV, Ω/kΩ/MΩ, continuity, diode, nF, Hz, %, °C/°F, A/mA/µA AC and DC, REL/MIN/MAX. HOLD and low-battery were not observed. No code was taken from that project: the driver file describes protocol facts, and our decoder is independent. The 119 distinct captured packets are test fixtures.
5. **Replay backend.** `MN_BLE_REPLAY=<file>` swaps the radio for a fake device that plays recorded packets. The e2e suite uses it, and it lets you work on drivers without the hardware.
6. **UI: "Bench devices" (`Ctrl+Shift+E`).** Scan; connect (devices with a driver open straight into the meter view); big readout with unit, AC/DC and flags; a plot of the base value; min/max/mean per mode (they reset when the mode changes); CSV logging to `logs/ble-<device>-<time>.csv`; and a GATT explorer (list characteristics, read, subscribe raw or through any driver) for working out new devices. Readings are published as `on_ble_value` (each change, at least once a second) for triggers and flows. The connection belongs to the column and closes with it. All `Ctrl+K` letters were taken; `Ctrl+Shift+E` is not in AUDIT.md's conflict list.

## Not built (yet)

Writing to characteristics, BLE advertisements as data (`on_ble_advertisement`, still v1.0), several devices at once in one column, Classic Bluetooth (SPP) serial devices, and a driver editor UI.

## Verification

Crate tests: every captured packet decodes with no unknown segments, and specific packets give the readings seen on the screen (122.6 V AC, -145.6 V DC, 14.1 Ω, 70 °F / 21 °C, mA/µA, nF, continuity, diode, REL/MAX, the "Auto" screen, overload). Frame resync over split notifications, driver validation, a `number` driver, and the replay device end to end. `tests/e2e/run.py` runs the column against the replay (scan, driver match, live 122.6 V AC, plot, CSV rows, explorer, disconnect). A live test against the real meter through `btleplug` is `MN_BLE_TEST_DEVICE=<address> cargo test -p mn-ble -- --ignored`.
