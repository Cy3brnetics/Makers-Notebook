import { describe, expect, it } from "vitest";
import { applyEvent, badge, emptyRun, fromRecord, preview, statusLine } from "./debug";
import type { FlowEvent, RunRecord } from "./types";

const usage = { model_calls: 0, tokens: 0, cost_usd: 0, tool_calls: 0 };

describe("flow debugger state", () => {
  it("follows the event stream", () => {
    const evs: FlowEvent[] = [
      { kind: "started", run_id: "r1", flow_id: "f", trigger: "go", unattended: false },
      { kind: "node_started", node: "go", seq: 1 },
      { kind: "node_finished", node: "go", ms: 0, outputs: ["out"] },
      ...[1, 2, 3, 4, 5, 6, 7].map((i) => ({ kind: "edge" as const, edge: "go.out->a.in", sample: { at_ms: i, value: i, truncated: false } })),
      { kind: "node_started", node: "a", seq: 2 },
      { kind: "usage", usage: { ...usage, model_calls: 1, tokens: 120 } },
      { kind: "node_failed", node: "a", error: "boom", handled_by: null },
    ];
    let v = emptyRun();
    for (const e of evs) v = applyEvent(v, e, 5);
    expect(v.runId).toBe("r1");
    expect(v.nodes.go.state).toBe("done");
    expect(v.nodes.a.state).toBe("error");
    expect(v.nodes.a.error).toBe("boom");
    expect(v.edges["go.out->a.in"].samples.map((s) => s.value)).toEqual([3, 4, 5, 6, 7]);
    expect(v.edges["go.out->a.in"].pulse).toBe(7);
    expect(v.usage.tokens).toBe(120);
    v = applyEvent(v, { kind: "paused", node: "b" });
    expect(v.nodes.b.state).toBe("paused");
    v = applyEvent(v, { kind: "finished", status: { status: "failed", node: "a", error: "boom" } });
    expect(v.status?.status).toBe("failed");
    expect(v.nodes.b.state).toBe("idle");
  });

  it("tracks a waiting approval", () => {
    const req = { id: "x", kind: "approval" as const, flow_id: "f", flow_name: "F", run_id: "r", node: "ask", title: "Pay?", detail: "", choices: [], unattended: true, deadline_ms: null };
    let v = applyEvent(emptyRun(), { kind: "waiting", request: req });
    expect(v.waiting?.title).toBe("Pay?");
    expect(v.nodes.ask.state).toBe("waiting");
    v = applyEvent(v, { kind: "node_finished", node: "ask", ms: 3, outputs: ["approved"] });
    expect(v.waiting).toBeNull();
  });

  it("builds the view from a stored run", () => {
    const rec: RunRecord = {
      schema_version: 1,
      run_id: "r9",
      flow_id: "f",
      flow_name: "F",
      flow_fingerprint: "",
      trigger: "go",
      payload: {},
      unattended: true,
      started_at_ms: 0,
      finished_at_ms: 10,
      status: { status: "done", summary: "ok" },
      usage,
      nodes: { a: { runs: 1, errors: 0, last_ms: 120, total_ms: 120, tokens: 0, model_calls: 0, cost_usd: 0, last_error: null } },
      edges: { "go.out->a.in": [{ at_ms: 1, value: 1, truncated: false }] },
      outputs: {},
      log: [],
      journal: [],
      replay_of: null,
    };
    const v = fromRecord(rec);
    expect(v.nodes.a.state).toBe("done");
    expect(v.nodes.a.stats?.last_ms).toBe(120);
    expect(v.edges["go.out->a.in"].samples.length).toBe(1);
    expect(v.status?.status).toBe("done");
  });

  it("formats badges like the Rust side", () => {
    const s = { runs: 1, errors: 0, last_ms: 120, total_ms: 120, tokens: 0, model_calls: 0, cost_usd: 0, last_error: null };
    expect(badge(s)).toBe("120 ms");
    expect(badge({ ...s, last_ms: 0, tokens: 100 })).toBe("0 ms · 100 tok");
    expect(badge({ ...s, last_ms: 1400, tokens: 2300, cost_usd: 0.12 })).toBe("1.4 s · 2.3k tok · $0.12");
  });

  it("says what happened in one line", () => {
    expect(statusLine({ status: "done", summary: "3 node runs" })).toBe("Done: 3 node runs");
    expect(statusLine({ status: "stopped", reason: "max_cost", detail: "$0.60 of $0.50" })).toBe("Stopped: hit the cost limit ($0.60 of $0.50)");
    expect(statusLine({ status: "failed", node: "a", error: "boom" })).toBe("Failed at a: boom");
    expect(preview({ a: "x".repeat(500) }, 40).length).toBeLessThanOrEqual(41);
    expect(preview("plain", 40)).toBe("plain");
  });
});
