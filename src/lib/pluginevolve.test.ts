import { describe, expect, it } from "vitest";
import { canApply, diffLines, testSummary, type Proposal, type TestReport } from "./pluginevolve";

const green: TestReport = { ran: true, passed: 3, failed: 0, results: [], hash: "h" };
const prop = (over: Partial<Proposal> = {}): Proposal => ({
  number: 1,
  id: "word-count",
  summary: "tabs",
  base_hash: "h",
  files: {},
  diff: "",
  tests: green,
  widened_caps: [],
  state: "pending",
  author: { origin: "ai", actor: "local/qwen" },
  at_ms: 0,
  ...over,
});

describe("plugin proposals in the UI", () => {
  it("summarises test reports", () => {
    expect(testSummary(green)).toBe("3/3 tests pass");
    expect(testSummary({ ...green, passed: 1, failed: 1, results: [{ name: "a", ok: true }, { name: "tabs", ok: false, error: "x" }] })).toBe("1 failed: tabs");
    expect(testSummary({ ran: false, passed: 0, failed: 0, results: [], error: "no tests.js", hash: "" })).toBe("no tests.js");
    expect(testSummary({ ...green, error: "main.js: SyntaxError" })).toBe("main.js: SyntaxError");
  });

  it("offers Apply only for pending, green proposals whose new capabilities are ticked", () => {
    expect(canApply(prop(), [])).toEqual({ ok: true });
    expect(canApply(prop({ state: "applied" }), []).ok).toBe(false);
    expect(canApply(prop({ tests: { ...green, failed: 1 } }), []).why).toMatch(/tests/);
    expect(canApply(prop({ widened_caps: ["cap:net.domains:example.com"] }), []).why).toMatch(/cap:net.domains:example.com/);
    expect(canApply(prop({ widened_caps: ["cap:net.domains:example.com"] }), ["cap:net.domains:example.com"])).toEqual({ ok: true });
  });

  it("classifies diff lines for colouring", () => {
    expect(diffLines("--- a/x\n+++ b/x\n@@ -1 +1 @@\n-old\n+new\n same").map((l) => l.kind)).toEqual(["head", "head", "hunk", "del", "add", "ctx"]);
  });
});
