import { describe, expect, it } from "vitest";
import { AUTONOMY_TEXT, actionLine, queueRows, workerBadge, type ManagerAction, type ManagerWorker, type QueueItem } from "./manager";

const q = (step: number, state: string): QueueItem => ({ plan: "p", step, title: `S${step}`, worker: "Qwen3 4B", why: "cheapest", state });

const worker = (over: Partial<ManagerWorker>): ManagerWorker => ({
  id: "model:engine/qwen3-4b",
  label: "Qwen3 4B",
  kind: "local_model",
  tier: "4b",
  privacy: "private",
  cost: "local",
  est_usd_per_step: 0,
  quota: { state: "ok" },
  usable: true,
  card: null,
  ...over,
});

describe("manager helpers", () => {
  it("words every action in one plain sentence", () => {
    const all: ManagerAction[] = [
      { action: "started", plan: "p", step: 1, worker: "Antigravity", run: "r1", why: "You asked for Antigravity." },
      { action: "proposed", plan: "p", step: 2, worker: "Qwen3 4B", why: "cheapest" },
      { action: "needs_approval", plan: "p", step: 2, worker: "Qwen3 4B", why: "cheapest" },
      { action: "closed", plan: "p", step: 1, evidence: ["check `build` passes"] },
      { action: "reopened", plan: "p", step: 1, reason: "check `test` failed" },
      { action: "escalated", plan: "p", step: 1, from: "4b", reason: "crashed" },
      { action: "handed_to_human", plan: "p", step: 3, reason: "This step touches hardware." },
      { action: "asked_human", plan: "p", step: 4, question: "Is step 4 done?" },
      { action: "waiting", reason: "another agent's run is in progress" },
      { action: "summary", plan: "p", thread: "t", text: "…" },
      { action: "error", plan: null, step: null, message: "no project" },
    ];
    for (const a of all) expect(actionLine(a).length).toBeGreaterThan(8);
    expect(actionLine(all[4])).toBe("Reopened step 1: check `test` failed.");
    expect(actionLine(all[6])).toContain("is yours");
  });

  it("orders the queue: running, waiting for you, approved, ready", () => {
    expect(queueRows([q(1, "ready"), q(2, "running"), q(3, "waiting"), q(4, "ready"), q(5, "approved")]).map((x) => x.step)).toEqual([2, 3, 5, 1, 4]);
  });

  it("badges workers by tier, place, cost and quota", () => {
    expect(workerBadge(worker({}), 0)).toBe("4b · local · free");
    expect(workerBadge(worker({ kind: "cluster_node", tier: "9b" }), 0)).toBe("9b · node · free");
    expect(workerBadge(worker({ kind: "cloud_model", privacy: "cloud", tier: "cloud-small", cost: "metered", est_usd_per_step: 0.05 }), 0)).toBe("cloud-small · cloud · ~$0.05");
    expect(workerBadge(worker({ kind: "agent_cli", privacy: "cloud", tier: "cloud-fast", cost: "free_tier", quota: { state: "cooling_until", until_ms: 100, why: "429" } }), 50)).toBe("cloud-fast · cloud · free tier · out of quota");
    expect(workerBadge(worker({ usable: false }), 0)).toContain("unavailable");
  });

  it("explains every autonomy level", () => {
    for (const a of ["advise", "ask", "act"] as const) expect(AUTONOMY_TEXT[a].text.length).toBeGreaterThan(20);
    expect(AUTONOMY_TEXT.act.text).toContain("Hardware, money and deletion still ask");
  });
});
