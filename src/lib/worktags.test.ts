import { describe, expect, it } from "vitest";
import { matchesWho, normalizeWorkTags, stepOrigins, workTag } from "./worktags";

describe("manual and AI tags", () => {
  it("reads @manual / @ai and the planner's @who(...) chips", () => {
    expect(workTag("Solder the header @manual")).toBe("manual");
    expect(workTag("Write the PWM driver @ai")).toBe("ai");
    expect(workTag("Calibrate @who(human)")).toBe("manual");
    expect(workTag("Review @who(both)")).toBe("both");
    expect(workTag("Plain step")).toBeNull();
    expect(workTag("email me@ai.example")).toBeNull();
    expect(workTag("x", ["ai"])).toBe("ai");
    expect(workTag("x", ["manual"])).toBe("manual");
  });
  it("filters: manual = the human must do it, ai = the AI may do it", () => {
    expect(matchesWho("any", null)).toBe(true);
    expect(matchesWho("manual", "manual")).toBe(true);
    expect(matchesWho("manual", "both")).toBe(true);
    expect(matchesWho("ai", "both")).toBe(true);
    expect(matchesWho("ai", "manual")).toBe(false);
    expect(matchesWho("untagged", null)).toBe(true);
    expect(matchesWho("untagged", "ai")).toBe(false);
  });
  it("keeps outlines compatible with the planner's owner chips", () => {
    expect(normalizeWorkTags("Solder @manual")).toBe("Solder @who(human)");
    expect(normalizeWorkTags("Driver @ai and @who(both)")).toBe("Driver @who(ai) and @who(both)");
    expect(normalizeWorkTags("mail a@ai.dev")).toBe("mail a@ai.dev");
  });
  it("finds who last edited or completed each plan step", () => {
    const h = [
      { seq: 1, plan: "p", at: "", actor: "human" as const, op: { op: "create" }, undone: false },
      { seq: 2, plan: "p", at: "", actor: "ai" as const, op: { op: "set_state", n: 2, state: "done" }, undone: false },
      { seq: 3, plan: "p", at: "", actor: "human" as const, op: { op: "note", step: 2, text: "ok" }, undone: false },
      { seq: 4, plan: "p", at: "", actor: "ai" as const, op: { op: "set_state", n: 3, state: "done" }, undone: true },
      { seq: 5, plan: "p", at: "", actor: "ai" as const, op: { op: "batch", ops: [{ op: "edit", n: 4 }] }, undone: false },
    ];
    const o = stepOrigins(h);
    expect(o.get(2)).toEqual({ last: "human", done: "ai" });
    expect(o.has(3)).toBe(false);
    expect(o.get(4)).toEqual({ last: "ai", done: null });
  });
});
