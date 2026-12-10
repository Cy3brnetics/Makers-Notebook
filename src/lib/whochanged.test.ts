import { describe, expect, it } from "vitest";
import { markersFor } from "./editor/whochanged";
import type { Span } from "./provapi";

const by = { agent_id: "local/q", display_name: "q", kind: null, model: null, run: null, signature: "trusted" as const, commit: null, summary: null, uncommitted: true, seq: 1, how: "ledger" as const };

describe("who changed this gutter", () => {
  it("marks every line of a span once, the first line labelled", () => {
    const spans: Span[] = [{ start: 2, end: 3, by }, { start: 5, end: 9, by: { ...by, agent_id: null, how: "unknown" } }];
    const m = markersFor(spans, 6);
    expect(m.map((x) => [x.line, x.first])).toEqual([[2, true], [3, false], [5, true], [6, false]]);
  });
});
