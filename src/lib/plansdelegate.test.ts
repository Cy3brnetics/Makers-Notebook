import { describe, expect, it } from "vitest";
import { delegateTask, delegationOf, roleFor, runsByStep } from "./plansdelegate";

describe("plan delegation", () => {
  it("round-trips the marker through the task text", () => {
    const t = delegateTask("p-7", 3, "Do step 3: write the driver.");
    expect(t).toContain("Do step 3: write the driver.");
    expect(t).toMatch(/set step 3 to done/);
    expect(delegationOf(t)).toEqual({ plan: "p-7", n: 3 });
    expect(delegationOf("just a chat message")).toBeNull();
  });

  it("keeps the newest run per step of one plan", () => {
    const runs = [
      { id: "a", task: delegateTask("p", 1, "x"), status: "error" as const, started_ms: 1 },
      { id: "b", task: delegateTask("p", 1, "x"), status: "running" as const, started_ms: 5 },
      { id: "c", task: delegateTask("q", 1, "x"), status: "ok" as const, started_ms: 9 },
      { id: "d", task: delegateTask("p", 2, "x"), status: "ok" as const, started_ms: 2 },
    ];
    const m = runsByStep(runs, "p");
    expect([...m.entries()].map(([n, r]) => [n, r.id])).toEqual([
      [1, "b"],
      [2, "d"],
    ]);
  });

  it("uses the coder role only for agent CLIs that may edit", () => {
    expect(roleFor("claude-code", "edit")).toBe("coder");
    expect(roleFor("antigravity:gemini-3", "edit")).toBe("coder");
    expect(roleFor("claude-code", "read_only")).toBe("chat");
    expect(roleFor("model:qwen3.5-9b", "edit")).toBe("chat");
  });
});
