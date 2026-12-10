import { describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn() }));
const { summaryRows } = await import("./xferapi");

const empty = { slicer: null, print_time_s: null, filament_mm: null, filament_g: null, layers: null, nozzle_temp: null, bed_temp: null, layer_height: null, material: null };

describe("summaryRows", () => {
  it("shows time, filament and layers from the slicer's header", () => {
    const rows = summaryRows({ ...empty, slicer: "PrusaSlicer 2.7.1", print_time_s: 5400, filament_mm: 12345, filament_g: 36.8, layers: 120, layer_height: 0.2, nozzle_temp: 215, bed_temp: 60, material: "PLA" });
    expect(rows).toEqual([
      ["slicer", "PrusaSlicer 2.7.1"],
      ["print time", "1 h 30 min"],
      ["filament", "12.35 m · 36.8 g"],
      ["layers", "120 × 0.2 mm"],
      ["temperatures", "215 / 60 °C"],
      ["material", "PLA"],
    ]);
  });

  it("leaves out what the slicer did not write instead of inventing it", () => {
    expect(summaryRows(empty)).toEqual([]);
    expect(summaryRows({ ...empty, filament_g: 10, nozzle_temp: 200 })).toEqual([
      ["filament", "10 g"],
      ["temperatures", "200 / ? °C"],
    ]);
  });
});
