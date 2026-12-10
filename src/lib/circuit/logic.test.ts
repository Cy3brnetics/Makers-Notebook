import { describe, expect, it } from "vitest";
import { readFileSync } from "node:fs";
import { BOARDS } from "../pinouts";
import {
  UndoStack,
  badge,
  filterByOrigin,
  groupCatalog,
  litBy,
  nearestHole,
  nextRot,
  pinLabels,
  originKind,
  screenToWorld,
  summarizeIssues,
  wireColors,
  zoomAt,
  netlistTarget,
  offBoardWarning,
  projectRelative,
} from "./logic";
import type { CatalogEntry, HoleModel, Issue, Origin } from "./types";

const you: Origin = { kind: "manual", who: "you" };
const qwen: Origin = { kind: "ai", agent_id: "blade", model: "qwen3.5-9b" };
const router: Origin = { kind: "tool", name: "router" };

describe("circuit view helpers", () => {
  it("maps screen points to world coordinates with letterboxing", () => {
    const view = { x: 0, y: 0, w: 100, h: 50 };
    const rect = { left: 10, top: 20, width: 400, height: 400 };
    // 400 px wide → 4 px per unit; 200 px of content centred vertically (100 px bars).
    expect(screenToWorld(view, rect, 10, 120)).toEqual([0, 0]);
    expect(screenToWorld(view, rect, 410, 320)).toEqual([100, 50]);
    const z = zoomAt(view, [50, 25], 0.5);
    expect(z).toEqual({ x: 25, y: 12.5, w: 50, h: 25 });
  });

  it("snaps to the nearest hole within reach", () => {
    const holes: HoleModel[] = [
      { id: "a1", x: 1, y: 4, group: "c1t", net: "~bb1/c1t" },
      { id: "a2", x: 2, y: 4, group: "c2t", net: "N1" },
    ];
    expect(nearestHole(holes, [1.9, 4.2])?.id).toBe("a2");
    expect(nearestHole(holes, [5, 9])).toBeNull();
  });

  it("highlights everything on a hovered net", () => {
    const lit = litBy("N1", [{ id: "a2", net: "N1" }, { id: "a3", net: "N2" }], [{ id: "w1", net: "N1" }]);
    expect([...lit]).toEqual(["a2", "w1"]);
    expect(litBy(null, [{ id: "a2", net: "N1" }], []).size).toBe(0);
  });

  it("badges and filters by who made things", () => {
    expect(badge(you)).toBe("you");
    expect(badge(qwen)).toBe("qwen3.5-9b");
    expect(badge(router)).toBe("router");
    expect(originKind(qwen)).toBe("ai");
    const items = [{ origin: you }, { origin: qwen }, { origin: router }];
    expect(filterByOrigin(items, "all")).toHaveLength(3);
    expect(filterByOrigin(items, "ai")).toEqual([{ origin: qwen }]);
    expect(filterByOrigin(items, "tool")).toEqual([{ origin: router }]);
  });

  it("groups and searches the palette", () => {
    const e = (id: string, name: string, category_label: string, keywords: string[] = []): CatalogEntry => ({ id, name, category: "passive", category_label, prefix: "R", description: "", keywords, default_value: "", breadboard_friendly: true, pins: [], body: [], source: "" });
    const cat = [e("resistor", "Resistor (axial)", "Passives", ["ohm"]), e("led-5mm", "LED 5 mm", "LEDs & buzzers"), e("uda1334a", "UDA1334A I2S DAC (3678)", "Audio", ["dac", "i2s"])];
    expect(groupCatalog(cat, "").map((g) => g.label)).toEqual(["Passives", "LEDs & buzzers", "Audio"]);
    expect(groupCatalog(cat, "i2s dac")).toEqual([{ label: "Audio", items: [cat[2]] }]);
    expect(groupCatalog(cat, "ohm")[0].items[0].id).toBe("resistor");
  });

  it("rotates in quarter turns", () => {
    expect(nextRot(0)).toBe(90);
    expect(nextRot(270)).toBe(0);
    expect(nextRot(90, -1)).toBe(0);
  });

  it("undoes only its own last change", () => {
    const u = new UndoStack();
    u.push("{v:1}", 2);
    u.push("{v:2}", 3);
    expect(u.canUndo(3)).toBe(true);
    expect(u.canUndo(4)).toBe(false); // someone (Blade) changed the file since
    expect(u.pop(3)).toBe("{v:2}");
    expect(u.pop(2)).toBe("{v:1}");
    expect(u.pop(1)).toBeNull();
  });

  it("summarizes checks for the tab badge", () => {
    const i = (severity: Issue["severity"]): Issue => ({ code: "x", severity, message: "", at: [], nets: [] });
    expect(summarizeIssues([i("error"), i("warning"), i("warning"), i("info")])).toEqual({ errors: 1, warnings: 2, infos: 1 });
  });

  it("offers the wire palette of the ```wiring block", () => {
    expect(wireColors).toContain("black");
    expect(wireColors).toContain("red");
    expect(wireColors.length).toBeGreaterThanOrEqual(10);
  });
});

describe("part library vs the pinout explorer", () => {
  // Written by the Rust library test (crates/mn-circuit/tests/library.rs).
  const fixture = JSON.parse(readFileSync(new URL("./pinouts.fixture.json", import.meta.url), "utf8")) as Record<string, { left: string[]; right: string[] }>;
  for (const id of ["arduino-nano", "rpi-pico"]) {
    it(`${id} has the same header order in both`, () => {
      const board = BOARDS.find((b) => b.id === id)!;
      expect(board).toBeTruthy();
      expect(fixture[id].left).toEqual(board.left.map((p) => p.label));
      expect(fixture[id].right).toEqual(board.right.map((p) => p.label));
    });
  }
});

describe("pinLabels", () => {
  const nano = {
    bounds: [0, 0, 6, 15] as [number, number, number, number],
    pins: [
      { num: "1", name: "D1/TX", x: 0.5, y: 1 },
      { num: "16", name: "A0", x: 5.5, y: 1 },
      { num: "3", name: "3", x: 0.5, y: 2 },
      { num: "4", name: "GND", x: 0.5, y: 3 },
    ],
  };
  it("labels a tall module's pins inwards and skips number-only names", () => {
    const l = pinLabels(nano);
    expect(l.map((x) => [x.text, x.anchor])).toEqual([
      ["D1/TX", "start"],
      ["A0", "end"],
      ["GND", "start"],
    ]);
    expect(l[0].at[0]).toBeGreaterThan(0.5);
    expect(l[1].at[0]).toBeLessThan(5.5);
  });
  it("writes a wide part's labels vertically and leaves two-pin parts alone", () => {
    const wide = { bounds: [0, 0, 15, 6] as [number, number, number, number], pins: nano.pins.map((p) => ({ ...p, x: p.y, y: p.x })) };
    expect(pinLabels(wide).every((x) => x.vertical)).toBe(true);
    expect(pinLabels({ bounds: [0, 0, 1, 3], pins: nano.pins.slice(0, 2) })).toEqual([]);
  });
});

describe("netlist import", () => {
  it("turns a picked absolute path into a project-relative one", () => {
    expect(projectRelative("/home/me/proj", "/home/me/proj/kicad/amp.net")).toBe("kicad/amp.net");
    expect(projectRelative("/home/me/proj/", "/home/me/proj/amp.net")).toBe("amp.net");
    expect(projectRelative("/home/me/proj", "/home/me/project2/amp.net")).toBeNull();
    expect(projectRelative("/home/me/proj", "/etc/amp.net")).toBeNull();
  });
  it("names the circuit after the netlist", () => {
    expect(netlistTarget("kicad/Audio Amp.net")).toBe("circuits/audio_amp.circuit.json");
    expect(netlistTarget("x.NET")).toBe("circuits/x.circuit.json");
    expect(netlistTarget("weird/.net")).toBe("circuits/imported.circuit.json");
  });
});

describe("PCB conversion warnings", () => {
  it("says which parts did not fit on the board", () => {
    const results = [{ created: [], message: "ok" }, { created: ["R1"], message: "converted", report: { off_board: ["R5", "R6"] } }];
    const w = offBoardWarning(results);
    expect(w).toContain("R5, R6");
    expect(w).toMatch(/2 parts/);
  });
  it("is silent when everything fit or there is no report", () => {
    expect(offBoardWarning([{ created: [], message: "x" }, { created: [], message: "y", report: { routed: [] } }])).toBeNull();
    expect(offBoardWarning(undefined)).toBeNull();
  });
});
