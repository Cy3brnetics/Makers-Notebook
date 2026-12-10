import { beforeEach, describe, expect, it, vi } from "vitest";

const calls: { cmd: string; args: unknown }[] = [];
const plan = {
  id: "gripper",
  title: "Gripper",
  goal: "Open and close",
  status: "active",
  created: null,
  steps: [
    { n: 1, title: "Pick a servo", who: "human", state: "done", after: [], tools: [], ctx: [], check: null, risk: null, needs: [], done_when: null, notes: [], result: null, parent: null, pos: null },
    { n: 2, title: "Write driver", who: "ai", state: "todo", after: [1], tools: [], ctx: [], check: null, risk: null, needs: [], done_when: null, notes: [], result: null, parent: null, pos: null },
    { n: 3, title: "Flash", who: "human", state: { blocked: { reason: "no 5V" } }, after: [2], tools: [], ctx: [], check: null, risk: "hardware", needs: [], done_when: null, notes: [], result: null, parent: null, pos: null },
    { n: 4, title: "Measure", who: "both", state: "todo", after: [], tools: [], ctx: [], check: null, risk: null, needs: [], done_when: null, notes: [], result: null, parent: null, pos: null },
  ],
  log: [],
  questions: [],
  links: [],
  board: [],
};
const view = { plan, next_human: [], next_ai: [{ n: 2, title: "Write driver", who: "ai", state: "todo", readiness: { kind: "ready" }, line: "your turn: step 2" }], progress: null, problems: [] };

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(async (cmd: string, args?: unknown) => {
    calls.push({ cmd, args });
    if (cmd === "plans_create" || cmd === "plans_import_md" || cmd === "plans_get" || cmd === "plans_undo") return view;
    if (cmd === "plans_handoff") return { plan: "gripper", step: 2, text: "Step 2: write the driver" };
    if (cmd === "plans_export_md") return "# Gripper";
    return [];
  }),
}));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(async () => () => undefined) }));

import { blockedReason, changeText, handoffText, nextUp, normalizeDetail, plansApi, stateName, summaryPercent, type Plan } from "./plansapi";

describe("plans api wrapper", () => {
  beforeEach(() => (calls.length = 0));

  it("names every command and passes the documented arguments", async () => {
    expect(await plansApi.create("Open and close", ["Pick a servo", "  ", "Flash"])).toBe("gripper");
    await plansApi.list();
    await plansApi.get("gripper");
    await plansApi.apply("gripper", [{ op: "set_state", n: 2, state: "done" }]);
    await plansApi.undo("gripper");
    await plansApi.history("gripper", 5);
    await plansApi.kanban("gripper", "owner");
    await plansApi.kanbanMove("gripper", "state", { n: 2, from: "todo", to: "doing", index: 0 });
    await plansApi.mindmap("gripper");
    await plansApi.mindmapEdit("gripper", { edit: "add_child", parent: "goal", title: "Buy parts" });
    await plansApi.whiteboard("gripper");
    await plansApi.canvasEdit("gripper", { edit: "move", id: "s2", x: 10, y: 20 });
    expect(await plansApi.handoff("gripper", 2, "ai")).toBe("Step 2: write the driver");
    expect(await plansApi.exportMd("gripper")).toBe("# Gripper");
    expect(await plansApi.importMd("---\nplan: x\n---")).toBe("gripper");
    await plansApi.delete("gripper");
    expect(calls.map((c) => c.cmd)).toEqual([
      "plans_create",
      "plans_list",
      "plans_get",
      "plans_apply",
      "plans_undo",
      "plans_history",
      "plans_kanban",
      "plans_kanban_move",
      "plans_mindmap",
      "plans_mindmap_edit",
      "plans_whiteboard",
      "plans_canvas_edit",
      "plans_handoff",
      "plans_export_md",
      "plans_import_md",
      "plans_delete",
    ]);
    const a = calls.map((c) => c.args as Record<string, unknown>);
    expect(a[0]).toEqual({ goal: "Open and close", outline: ["Pick a servo", "Flash"] });
    expect(a[1]).toBeUndefined();
    expect(a[3]).toEqual({ id: "gripper", ops: [{ op: "set_state", n: 2, state: "done" }] });
    expect(a[5]).toEqual({ id: "gripper", since: 5 });
    // Multi-word keys go out in both spellings (Tauri's default camelCase and snake_case).
    expect(a[6]).toEqual({ id: "gripper", group_by: "owner", groupBy: "owner" });
    expect(a[7]).toMatchObject({ id: "gripper", group_by: "state", mv: { n: 2, from: "todo", to: "doing", index: 0 } });
    expect(a[9]).toEqual({ id: "gripper", edit: { edit: "add_child", parent: "goal", title: "Buy parts" } });
    expect(a[11]).toEqual({ id: "gripper", edit: { edit: "move", id: "s2", x: 10, y: 20 } });
    expect(a[12]).toEqual({ id: "gripper", step: 2, to: "ai" });
    expect(a[14]).toEqual({ text: "---\nplan: x\n---" });
    expect(a[15]).toEqual({ id: "gripper" });
  });

  it("drops an empty outline", async () => {
    await plansApi.create("Goal", ["", "  "]);
    expect(calls[0].args).toEqual({ goal: "Goal" });
  });
});

describe("plan helpers", () => {
  it("reads step states", () => {
    expect(stateName("doing")).toBe("doing");
    expect(stateName({ blocked: { reason: "x" } })).toBe("blocked");
    expect(blockedReason({ blocked: { reason: "no 5V" } })).toBe("no 5V");
    expect(blockedReason("todo")).toBeNull();
  });

  it("normalises a plan view and a bare plan", () => {
    const d = normalizeDetail(view);
    expect(d.plan.id).toBe("gripper");
    expect(d.next_ai.map((r) => r.n)).toEqual([2]);
    // A bare plan: next-up computed locally (finished prerequisites, not blocked).
    const bare = normalizeDetail(plan);
    expect(bare.next_ai.map((r) => r.n)).toEqual([2, 4]);
    expect(bare.next_human.map((r) => r.n)).toEqual([4]);
    expect(bare.problems).toEqual([]);
  });

  it("computes next-up by owner", () => {
    const { human, ai } = nextUp(plan as unknown as Plan);
    expect(ai.map((r) => r.n)).toEqual([2, 4]);
    expect(human.map((r) => r.n)).toEqual([4]);
  });

  it("extracts handoff text from strings and objects", () => {
    expect(handoffText("x")).toBe("x");
    expect(handoffText({ text: "brief", step: 1 })).toBe("brief");
    expect(handoffText({ human: "h" })).toBe("h");
  });

  it("describes changes for the history", () => {
    const c = (op: Record<string, unknown>) => ({ seq: 1, plan: "p", at: "2026-11-19T10:00:00", actor: "ai" as const, op, undone: false });
    expect(changeText(c({ op: "set_state", n: 2, state: "done" }))).toBe("set step 2 to done");
    expect(changeText(c({ op: "create" }))).toBe("created the plan");
    expect(changeText(c({ op: "undo", of: 7 }))).toBe("undid change #7");
    expect(changeText(c({ op: "batch", ops: [1, 2, 3] }))).toBe("3 changes");
    expect(changeText(c({ op: "place", node: "s1" }))).toBe("place");
  });

  it("computes summary progress from either shape", () => {
    expect(summaryPercent({ id: "a", goal: "g", status: "active", progress: 40 })).toBe(40);
    expect(summaryPercent({ id: "a", goal: "g", status: "active", steps: 4, finished: 1 })).toBe(25);
    expect(summaryPercent({ id: "a", goal: "g", status: "active" })).toBe(0);
  });
});
