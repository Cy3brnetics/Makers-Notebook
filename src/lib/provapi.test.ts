import { describe, expect, it } from "vitest";
import { agentHue, originBadge, originLabel, runLink, spanTitle, type Span } from "./provapi";

const span = (o: Partial<Span["by"]>, start = 3, end = 5): Span => ({ start, end, by: { agent_id: "local/qwen", display_name: "qwen3.5-2b", kind: "local_model", model: "qwen", run: "r1-2", signature: "trusted", commit: null, summary: null, uncommitted: true, seq: 4, how: "ledger", ...o } });

describe("provenance helpers", () => {
  it("describes a span for the gutter tooltip", () => {
    expect(spanTitle(span({}))).toBe("L3–5: qwen3.5-2b · model qwen · run r1-2 · uncommitted · signature valid");
    expect(spanTitle(span({ agent_id: null, how: "unknown", uncommitted: true }, 7, 7))).toBe("L7: uncommitted change with no signed record");
    expect(spanTitle(span({ agent_id: "human/Gabe", display_name: "Gabe", model: null, run: null, how: "author", uncommitted: false, commit: "4cc8e41" }))).toContain("commit 4cc8e41 · commit author");
  });
  it("gives each agent a stable colour, humans green", () => {
    expect(agentHue("human/Gabe")).toBe(140);
    expect(agentHue("cloud/anthropic/claude")).toBe(agentHue("cloud/anthropic/claude"));
    expect(agentHue("local/a")).not.toBe(140);
  });
  it("tags manual, AI and mixed work", () => {
    expect(originBadge({ kind: "manual", who: "Gabe" })).toBe("✋");
    expect(originBadge({ kind: "ai", agent_id: "x", display_name: "qwen", model: null })).toBe("🤖");
    expect(originBadge({ kind: "mixed", agents: ["x"] })).toBe("✋🤖");
    expect(originBadge(null)).toBe("");
    expect(originLabel({ kind: "ai", agent_id: "x", display_name: "Claude Code", model: "opus" })).toBe("made by Claude Code (opus)");
  });
  it("links runs to where they can be opened", () => {
    expect(runLink("chat:t9")).toEqual({ kind: "chat", id: "t9" });
    expect(runLink("r1795050301123-0")).toEqual({ kind: "run", id: "r1795050301123-0" });
    expect(runLink("agy-1732050000000-3").kind).toBe("agent");
    expect(runLink("editor").kind).toBe("none");
    expect(runLink(null).kind).toBe("none");
  });
});
