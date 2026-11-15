# Safety rules

One rule overrides convenience everywhere in the app:

> **No AI, flow or scheduled task may change a power-supply output, heater, motor or relay state unattended.**

How each tool keeps it:

| Tool | What can change hardware | What is required |
| :--- | :--- | :--- |
| Instruments (SCPI) | Output on/off, set voltage/current, sweeps | A click plus a confirmation dialog. Sweeps check a ceiling you choose on every step and switch the output off on finish, error or Stop. |
| AI / MCP | `set_power_supply` | Per-session approval, a device safety profile with limits, never in unattended sessions |
| CNC & laser | Motion, jobs, homing, probing | A click or confirmation. Hold, Resume and Reset always work; jobs pause on the first error. |
| CAN & Modbus | Transmit, register/coil writes | A confirmation dialog; no automation path |
| Ham station | PTT | Hold-to-talk; a watchdog unkeys on a missed keep-alive or after 3 minutes |
| Mesh / radio | Sending | Only on Send; radio writes aren't built |
| OBD-II | Clearing codes | Two confirmations, and only with the car stopped |
| MQTT | Publishing (can switch plugs) | Only the Publish button |
| Printers | Starting a print | A click and a confirmation |
| Calendar triggers | Notify or build only | No hardware actions available |
| Serial proxy (server) | Writing to a port | The Admin role, typing in the monitor |
| Thermal alarm | Stopping a running instrument test | Uses that test's own Stop; switches nothing else |

Software limits are a second line of defence. Every instrument should have its own hardware over-voltage and over-current protection.
