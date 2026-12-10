import { describe, expect, it } from "vitest";
import { CATALOG, STARTERS, CATEGORY_VAR, casePort, fits, inputPorts, isLoopBack, outputPorts, param, paletteGroups, portType, spec } from "./catalog";
import type { FlowNode } from "./types";

const node = (type: string, params: FlowNode["params"] = {}, id = "n"): FlowNode => ({ id, type, params, position: [0, 0] });

describe("flow catalog (generated from mn-flow)", () => {
  it("ships every node type with a category colour", () => {
    expect(CATALOG.nodes.length).toBeGreaterThan(35);
    for (const s of CATALOG.nodes) expect(CATEGORY_VAR[s.category]).toMatch(/^var\(--flow-/);
    expect(spec("ai.sweep")?.category).toBe("ai");
    expect(spec("nope")).toBeUndefined();
  });

  it("names switch outputs after their cases, like the Rust side", () => {
    expect(casePort("Build Failed")).toBe("build_failed");
    expect(casePort("1x")).toBe("case_1x");
    expect(casePort("  ")).toBe("case");
    expect(outputPorts(node("logic.switch", { cases: ["warning", "Build Failed", "1x"] }))).toEqual(["warning", "build_failed", "case_1x", "default"]);
    expect(outputPorts(node("logic.if"))).toEqual(["then", "else"]);
    expect(outputPorts(node("logic.stop"))).toEqual([]);
  });

  it("knows ports, loop-backs and type fits", () => {
    expect(inputPorts(node("logic.loop_until")).map((p) => p.name)).toEqual(["in", "next"]);
    expect(isLoopBack(node("logic.for_each"), "next")).toBe(true);
    expect(isLoopBack(node("logic.for_each"), "in")).toBe(false);
    expect(portType(node("logic.for_each"), "done", "out")).toBe("list");
    expect(fits("event", "object")).toBe(true);
    expect(fits("list", "number")).toBe(false);
    expect(fits("number", "text")).toBe(true);
  });

  it("falls back to param defaults", () => {
    expect(param(node("logic.loop_until"), "max_iterations")).toBe(5);
    expect(param(node("logic.loop_until", { max_iterations: 3 }), "max_iterations")).toBe(3);
  });

  it("groups the palette by category and hides sub-flow internals", () => {
    const groups = paletteGroups("");
    expect(groups.map((g) => g.category)).toEqual(["trigger", "ai", "tool", "logic", "data", "human", "code"]);
    expect(groups.flatMap((g) => g.items).some((s) => s.type === "flow.input")).toBe(false);
    const found = paletteGroups("sweep find");
    expect(found.flatMap((g) => g.items.map((s) => s.type))).toEqual(["ai.sweep"]);
  });

  it("ships the six starter flows with nothing granted", () => {
    expect(STARTERS.map((s) => s.id)).toEqual(["find_one_fix_one", "nightly_sweep_cleanup", "build_failed_explain", "serial_error_log", "webhook_plan_step", "research_note"]);
    for (const s of STARTERS) {
      expect(s.flow.capabilities).toEqual([]);
      for (const n of [...s.flow.triggers, ...s.flow.nodes]) expect(spec(n.type), n.type).toBeDefined();
    }
  });
});
