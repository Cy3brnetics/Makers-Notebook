import { describe, expect, it } from "vitest";
import { addNode, connect, disconnect, duplicateNode, edgesFrom, edgesInto, findNode, fromStarter, layoutNew, moveNode, newFlow, removeNode, setParam, setLabel, toggleDisabled } from "./graph";
import { STARTERS } from "./catalog";
import type { Flow } from "./types";

function chain(): Flow {
  let f = newFlow("t");
  f = addNode(f, "trigger.manual", { id: "go" }).flow;
  f = addNode(f, "data.compute", { id: "a", params: { expr: "1" } }).flow;
  f = addNode(f, "human.notify", { id: "b" }).flow;
  return f;
}

describe("flow graph editing", () => {
  it("creates empty, versioned flows with nothing granted", () => {
    const f = newFlow("My flow");
    expect(f.schema_version).toBe(1);
    expect(f.capabilities).toEqual([]);
    expect(f.limits.max_cost_usd).toBe(0);
    expect(f.id).toMatch(/^f_[0-9a-f]{16}$/);
    expect(newFlow("x").id).not.toBe(f.id);
  });

  it("adds nodes with readable ids, triggers go to triggers", () => {
    let f = newFlow("t");
    const a = addNode(f, "ai.sweep");
    f = a.flow;
    expect(a.id).toBe("sweep_1");
    const b = addNode(f, "ai.sweep");
    expect(b.id).toBe("sweep_2");
    expect(b.flow.nodes.find((n) => n.id === "sweep_2")!.position[0]).toBeGreaterThan(b.flow.nodes.find((n) => n.id === "sweep_1")!.position[0]);
    const t = addNode(b.flow, "trigger.schedule");
    expect(t.flow.triggers.map((n) => n.id)).toEqual(["schedule_1"]);
    expect(() => addNode(f, "logic.nope")).toThrow(/unknown node type/);
    const at = addNode(f, "logic.if", { at: [500, 300] });
    expect(findNode(at.flow, at.id)!.position).toEqual([500, 300]);
  });

  it("connects ports with checks", () => {
    let f = chain();
    f = connect(f, "go", "a");
    expect(f.edges).toEqual([{ from: "go.out", to: "a.in" }]);
    f = connect(f, "a.out", "b.in");
    expect(connect(f, "a.out", "b.in").edges.length).toBe(2);
    expect(() => connect(f, "a.out", "go")).toThrow(/trigger/);
    expect(() => connect(f, "a.oot", "b.in")).toThrow(/output/);
    expect(() => connect(f, "b.out", "a.in")).toThrow(/loop until/);
    expect(edgesFrom(f, "a").length).toBe(1);
    expect(edgesInto(f, "b").length).toBe(1);
    f = disconnect(f, { from: "a.out", to: "b.in" });
    expect(f.edges.length).toBe(1);
  });

  it("allows cycles only through a loop-back port from inside the body", () => {
    let f = newFlow("loop");
    f = addNode(f, "trigger.manual", { id: "go" }).flow;
    f = addNode(f, "logic.loop_until", { id: "again" }).flow;
    f = addNode(f, "data.compute", { id: "inc", params: { expr: "msg + 1" } }).flow;
    f = connect(f, "go.out", "again.in");
    f = connect(f, "again.body", "inc.in");
    f = connect(f, "inc.out", "again.next");
    expect(f.edges.length).toBe(3);
    expect(() => connect(f, "go.out", "again.next")).toThrow(/loop-back/);
  });

  it("removes nodes with their edges, sets params and labels", () => {
    let f = connect(connect(chain(), "go", "a"), "a", "b");
    f = setParam(f, "a", "expr", "2 + 2");
    expect(findNode(f, "a")!.params!.expr).toBe("2 + 2");
    f = setParam(f, "a", "expr", null);
    expect(findNode(f, "a")!.params!.expr).toBeUndefined();
    f = setLabel(f, "a", "Sum");
    expect(findNode(f, "a")!.label).toBe("Sum");
    f = toggleDisabled(f, "a");
    expect(findNode(f, "a")!.disabled).toBe(true);
    f = moveNode(f, "a", [10.6, 20.2]);
    expect(findNode(f, "a")!.position).toEqual([11, 20]);
    f = removeNode(f, "a");
    expect(findNode(f, "a")).toBeUndefined();
    expect(f.edges).toEqual([]);
  });

  it("duplicates a node without its edges", () => {
    const f = connect(chain(), "go", "a");
    const d = duplicateNode(f, "a");
    expect(d.id).toBe("compute_1");
    expect(findNode(d.flow, d.id)!.params).toEqual({ expr: "1" });
    expect(d.flow.edges.length).toBe(1);
  });

  it("instantiates starters as new flows", () => {
    const s = STARTERS[0];
    const f = fromStarter(s, "Mine");
    expect(f.name).toBe("Mine");
    expect(f.id).not.toBe(s.flow.id);
    expect(f.capabilities).toEqual([]);
    expect(f.nodes.length).toBe(s.flow.nodes.length);
  });

  it("lays out nodes that have no position yet, left to right", () => {
    let f = connect(connect(chain(), "go", "a"), "a", "b");
    f = { ...f, triggers: f.triggers.map((n) => ({ ...n, position: [0, 0] })), nodes: f.nodes.map((n) => ({ ...n, position: [0, 0] })) };
    const l = layoutNew(f);
    const x = (id: string) => findNode(l, id)!.position[0];
    expect(x("go")).toBeLessThan(x("a"));
    expect(x("a")).toBeLessThan(x("b"));
  });
});
