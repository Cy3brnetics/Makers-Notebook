import { describe, expect, it } from "vitest";
import { agentRunOf, isAgentRef } from "./ai.svelte";

describe("agent turns in the chat", () => {
  it("recognises agent refs from the picker", () => {
    for (const r of ["claude-code", "claude-code:opus", "antigravity:gemini-4-argon-high", "codex", "model:engine/qwen3.5-9b"]) expect(isAgentRef(r)).toBe(true);
    for (const r of ["engine/qwen3.5-9b", "registry:fast", "anthropic/claude-sonnet-5-5"]) expect(isAgentRef(r)).toBe(false);
  });

  it("finds the run behind a stored reply", () => {
    expect(agentRunOf({ attribution: { credential: "agent-run:agy-1-2" } })).toBe("agy-1-2");
    expect(agentRunOf({ attribution: { credential: "vault:x" } })).toBeNull();
    expect(agentRunOf({ attribution: null })).toBeNull();
  });
});
