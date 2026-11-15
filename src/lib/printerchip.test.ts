import { describe, expect, it } from "vitest";
import { chip, duration, eta } from "./printerchip";
import type { PrinterStatus } from "./xferapi";

const st = (o: Partial<PrinterStatus>): PrinterStatus => ({ state: "standby", file: null, progress: null, print_duration_s: null, filament_mm: null, layer: null, total_layers: null, extruder: null, bed: null, message: null, ...o });

describe("printer chip", () => {
  it("formats durations", () => {
    expect(duration(40)).toBe("40 s");
    expect(duration(720)).toBe("12 m");
    expect(duration(3900)).toBe("1 h 05 m");
  });

  it("estimates time left from progress", () => {
    expect(eta(st({ progress: 0.25, print_duration_s: 600 }))).toBe(1800);
    expect(eta(st({ progress: 0.001, print_duration_s: 5 }))).toBeNull();
    expect(eta(st({ progress: 1, print_duration_s: 5 }))).toBeNull();
  });

  it("summarises each state", () => {
    const p = chip("Voron", st({ state: "printing", progress: 0.43, print_duration_s: 4300, extruder: [215.2, 215], bed: [60.1, 60], layer: 12, total_layers: 80, file: "box.gcode" }));
    expect(p.text).toBe("Voron · 43% · 1 h 35 m · 215°/60°");
    expect(p.tone).toBe("busy");
    expect(p.title).toContain("L12/80");
    expect(chip("Voron", st({ state: "paused", progress: 0.5 })).text).toBe("Voron · paused · 50%");
    expect(chip("Voron", st({ state: "standby", extruder: [24, 0], bed: [23, 0] })).text).toBe("Voron · 24°/23°");
    expect(chip("X1", st({ state: "offline" })).tone).toBe("off");
    expect(chip("X1", st({ state: "error", message: "Thermal runaway" })).title).toContain("Thermal runaway");
  });
});
