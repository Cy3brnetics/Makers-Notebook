# Doorbell

An ESP32 doorbell: a push button rings a piezo buzzer and lights a red LED.
Later it gets a PIR motion sensor and deep sleep on battery.

- Firmware: `sketch/doorbell/` (Arduino, ESP32 DevKitC).
- Pins: `sketch/doorbell/config.h`.
- Wiring: `circuits/doorbell.circuit.json`.
- Enclosure: `cad/enclosure.scad` (OpenSCAD, customizer variables at the top).
- Plan: `plans/doorbell.md`.
