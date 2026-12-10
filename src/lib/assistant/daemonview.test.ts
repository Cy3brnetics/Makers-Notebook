import { describe, expect, it } from "vitest";
import { pendingDetail, waitingItems, type PendingItem } from "./daemonview";

const item = (n: number, status: PendingItem["status"], what: PendingItem["what"]): PendingItem => ({ n, project: "/p", what, summary: `item ${n}`, origin: "manager", created_ms: n, status, result: null, decided_ms: null });

describe("background service view", () => {
  it("lists only waiting items, newest first", () => {
    const all = [item(1, "waiting", { type: "tool", name: "x", args: {} }), item(2, "applied", { type: "tool", name: "y", args: {} }), item(3, "waiting", { type: "tool", name: "z", args: {} })];
    expect(waitingItems(all).map((i) => i.n)).toEqual([3, 1]);
  });

  it("says what each kind of item will do", () => {
    expect(pendingDetail(item(1, "waiting", { type: "edit", path: "src/main.cpp", content: "", append: true }))).toBe("Append to src/main.cpp");
    expect(pendingDetail(item(1, "waiting", { type: "message", channel: "email", recipient: "boss@example.org", text: "hi" }))).toBe("Send an email to boss@example.org");
    expect(pendingDetail(item(1, "waiting", { type: "flow_wait", flow_path: "f.json", flow_id: "nightly", run_id: "r" }))).toBe("Continue flow nightly");
    expect(pendingDetail(item(1, "waiting", { type: "tool", name: "flash", args: {} }))).toBe("Run flash in the app");
  });
});
