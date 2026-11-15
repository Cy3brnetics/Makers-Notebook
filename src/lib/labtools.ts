// The tools in the Lab tools column, in menu order.
export const LAB_TOOLS = [
  { id: "calc", label: "Calculators" },
  { id: "pinout", label: "MCU pinouts" },
  { id: "scpi", label: "Instruments (SCPI)" },
  { id: "logic", label: "Logic analyzer" },
  { id: "obd", label: "OBD-II (car)" },
  { id: "bus", label: "CAN & Modbus" },
  { id: "rf", label: "RF (NanoVNA / TinySA)" },
  { id: "ham", label: "Ham station" },
  { id: "signal", label: "Audio & I/Q inspector" },
  { id: "cnc", label: "CNC & laser" },
  { id: "tinyml", label: "TinyML studio" },
  { id: "thermal", label: "Thermal camera" },
  { id: "microscope", label: "Microscope" },
  { id: "probe", label: "Debug probe (SWD/JTAG)" },
  { id: "sdr", label: "SDR lab" },
  { id: "mesh", label: "LoRa mesh (Meshtastic)" },
  { id: "radio", label: "Radio programmer" },
  { id: "sim", label: "Simulator (Wokwi / Renode)" },
] as const;

export type LabTool = (typeof LAB_TOOLS)[number]["id"];
