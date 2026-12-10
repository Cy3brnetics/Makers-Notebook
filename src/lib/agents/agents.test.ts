import { describe, expect, it } from "vitest";
import { agentLabel, cardState, flatPicker, groupPicker, quotaReset, stepUsable } from "./picker";
import { activeMention, applyMention, DEFAULT_VOCABULARY, mentionItems, parseMentions } from "./mentions";
import { addCandidate, blockedByPrivacy, dropIndex, effectivePrivacy, moveCandidate, parseCap, removeCandidate, sameRoles, setBudget, setCondition, setPrivacy, setSecondOpinion } from "./roles";
import { applyAgentEvent, byline, emptySummary, offersFallback, usageLine } from "./run";
import type { AgentEvent, Detection, PickerEntry, RoleAssignments } from "./types";

const entry = (label: string, group: PickerEntry["group"], usable = true): PickerEntry => ({
  agent: group === "agents" ? label.toLowerCase().replace(" ", "-") : `model:p/${label}`,
  label,
  group,
  cost: group === "local" || group === "cluster" ? "local" : group === "api" ? "api" : "subscription",
  class: group === "agents" || group === "api" ? "cloud" : (group as "local" | "cluster"),
  usable,
  problem: usable ? null : "offline",
  acts: group === "agents",
});

describe("picker", () => {
  const entries = [entry("Codex", "agents", false), entry("qwen", "local", false), entry("sonnet", "api"), entry("gemma", "local"), entry("Claude Code", "agents"), entry("qwen-27b", "cluster")];

  it("groups Local / Cluster / API / Agents with usable first", () => {
    const s = groupPicker(entries);
    expect(s.map((x) => x.label)).toEqual(["Local", "Cluster", "API", "Agents"]);
    expect(s[0].entries.map((e) => e.label)).toEqual(["gemma", "qwen"]);
    expect(s[3].entries.map((e) => e.label)).toEqual(["Claude Code", "Codex"]);
  });

  it("filters and drops empty groups", () => {
    const s = groupPicker(entries, "qw");
    expect(s.map((x) => x.group)).toEqual(["local", "cluster"]);
    expect(groupPicker(entries, "zzz")).toEqual([]);
  });

  it("keyboard steps skip unusable entries and wrap", () => {
    const flat = flatPicker(groupPicker(entries));
    expect(flat.map((e) => e.label)).toEqual(["gemma", "qwen", "qwen-27b", "sonnet", "Claude Code", "Codex"]);
    expect(stepUsable(flat, 0, 1)).toBe(2);
    expect(stepUsable(flat, 4, 1)).toBe(0);
    expect(stepUsable(flat, 0, -1)).toBe(4);
    expect(stepUsable([entry("x", "local", false)], 0, 1)).toBe(-1);
  });

  it("labels and card states", () => {
    expect(agentLabel("claude-code")).toBe("Claude Code");
    expect(agentLabel("antigravity:gemini-4-argon-high")).toBe("Antigravity (gemini-4-argon-high)");
    expect(agentLabel("model:engine/qwen3.5-9b")).toBe("qwen3.5-9b");
    expect(agentLabel("model:@local")).toBe("Best local model");
    const d = (over: Partial<Detection>): Detection => ({ installed: true, path: "/usr/bin/agy", version: "1.5.11", logged_in: true, auth_method: null, quota: { state: "unknown" }, models: [], problem: null, ...over });
    expect(cardState(null)).toBe("unknown");
    expect(cardState(d({ installed: false }))).toBe("missing");
    expect(cardState(d({ version: null }))).toBe("broken");
    expect(cardState(d({ logged_in: false }))).toBe("logged_out");
    expect(cardState(d({ quota: { state: "exhausted", until_ms: 10 * 3600_000, message: "q" } }))).toBe("quota");
    expect(cardState(d({}))).toBe("ready");
    expect(quotaReset(d({ quota: { state: "exhausted", until_ms: 3 * 3600_000, message: "q" } }), 0)).toBe("resets in 3 h");
    expect(quotaReset(d({}), 0)).toBeNull();
  });
});

describe("mention menu", () => {
  it("finds the mention at the caret only after a boundary and outside code", () => {
    expect(activeMention("ask @cl", 7)).toEqual({ start: 4, query: "cl" });
    expect(activeMention("@", 1)).toEqual({ start: 0, query: "" });
    expect(activeMention("mail a@b", 8)).toBeNull();
    expect(activeMention("`@cl", 4)).toBeNull();
    expect(activeMention("ask @cl now", 11)).toBeNull();
    expect(activeMention("(@rev", 5)).toEqual({ start: 1, query: "rev" });
  });

  it("suggests prefix matches, collapses aliases, hides non-chat roles", () => {
    const names = mentionItems("c").map((i) => i.name);
    expect(names.slice(0, 4)).toEqual(["cc", "cad", "chat", "cloud"]);
    expect(names).not.toContain("claude");
    expect(mentionItems("cl").map((i) => i.name)).toEqual(["cloud", "claude", "cluster"]);
    expect(mentionItems("emb")).toEqual([]);
    expect(mentionItems("gem")[0].target).toEqual({ type: "agent", value: "antigravity" });
    expect(mentionItems("google").length).toBe(0);
    expect(mentionItems("rev")[0].name).toBe("reviewer");
    expect(mentionItems("", DEFAULT_VOCABULARY, 3).length).toBe(3);
  });

  it("applies a choice replacing the typed part", () => {
    const text = "please @cl fix it";
    const a = activeMention(text, 10)!;
    const r = applyMention(text, a, 10, mentionItems("cl").find((i) => i.name === "claude")!);
    expect(r.text).toBe("please @claude fix it");
    expect(r.text.slice(0, r.caret)).toBe("please @claude ");
    const r2 = applyMention("@rev", activeMention("@rev", 4)!, 4, mentionItems("rev")[0]);
    expect(r2.text).toBe("@reviewer ");
  });

  it("parses mentions like the backend", () => {
    const m = parseMentions("@claude refactor, then @reviewer and @gemini:gemini-4-neon-high. Ask @local. a@b.com `@codex`");
    expect(m.map((x) => x.target)).toEqual([
      { type: "agent", value: "claude-code" },
      { type: "role", value: "reviewer" },
      { type: "agent", value: "antigravity:gemini-4-neon-high" },
      { type: "agent", value: "model:@local" },
    ]);
    expect(m[3].raw).toBe("@local");
    expect(parseMentions("@claude:--yolo @local:x @nobody")).toEqual([]);
  });
});

describe("role matrix edits", () => {
  const base: RoleAssignments = { version: 2, roles: { coder: { candidates: [{ agent: "claude-code" }, { agent: "antigravity", when: "on_limit" }, { agent: "model:@local", when: "offline" }] } } };

  it("reorders by drag and never mutates the input", () => {
    const r = moveCandidate(base, "coder", 2, 0);
    expect(r.roles.coder!.candidates.map((c) => c.agent)).toEqual(["model:@local", "claude-code", "antigravity"]);
    expect(base.roles.coder!.candidates[0].agent).toBe("claude-code");
    expect(moveCandidate(base, "coder", 0, 9)).toBe(base);
    expect(moveCandidate(base, "coder", 1, 1)).toBe(base);
    expect(dropIndex(0, 2, true)).toBe(2);
    expect(dropIndex(2, 0, false)).toBe(0);
    expect(dropIndex(0, 1, false)).toBe(0);
  });

  it("adds, removes and sets conditions", () => {
    let r = addCandidate(base, "reviewer", "antigravity");
    r = addCandidate(r, "reviewer", "antigravity");
    expect(r.roles.reviewer!.candidates).toEqual([{ agent: "antigravity" }]);
    r = addCandidate(r, "reviewer", "codex", 0);
    expect(r.roles.reviewer!.candidates[0].agent).toBe("codex");
    r = removeCandidate(r, "reviewer", 0);
    expect(r.roles.reviewer!.candidates.map((c) => c.agent)).toEqual(["antigravity"]);
    r = setCondition(base, "coder", 1, "always");
    expect(r.roles.coder!.candidates[1]).toEqual({ agent: "antigravity" });
    r = setCondition(r, "coder", 0, "offline");
    expect(r.roles.coder!.candidates[0].when).toBe("offline");
  });

  it("budgets, privacy and second opinion", () => {
    expect(parseCap("")).toBeUndefined();
    expect(parseCap("$1.50")).toBe(1.5);
    expect(parseCap("-2")).toBeNull();
    expect(parseCap("abc")).toBeNull();
    let r = setBudget(base, "coder", { max_usd_per_run: 0.5, max_usd_per_day: 0 });
    expect(r.roles.coder!.budget).toEqual({ max_usd_per_run: 0.5 });
    r = setBudget(r, "coder", {});
    expect(r.roles.coder!.budget).toBeUndefined();
    r = setPrivacy(base, "chat", "local_only");
    expect(r.roles.chat!.privacy).toBe("local_only");
    expect(setPrivacy(r, "chat", "any").roles.chat!.privacy).toBeUndefined();
    expect(effectivePrivacy({ candidates: [], privacy: "any" }, { default_privacy: "private" })).toBe("private");
    expect(effectivePrivacy({ candidates: [], privacy: "local_only" }, { default_privacy: "private" })).toBe("local_only");
    expect(setSecondOpinion(base, "reviewer", true).roles.reviewer!.second_opinion).toBe(true);
    const cloud = new Set(["anthropic/claude-sonnet-5-5"]);
    expect(blockedByPrivacy("claude-code", "private", cloud)).toBe(true);
    expect(blockedByPrivacy("model:anthropic/claude-sonnet-5-5", "private", cloud)).toBe(true);
    expect(blockedByPrivacy("model:@cluster", "local_only", cloud)).toBe(true);
    expect(blockedByPrivacy("model:@local", "local_only", cloud)).toBe(false);
    expect(blockedByPrivacy("claude-code", "any", cloud)).toBe(false);
    expect(sameRoles(base, JSON.parse(JSON.stringify(base)))).toBe(true);
    expect(sameRoles(base, moveCandidate(base, "coder", 0, 1))).toBe(false);
  });
});

describe("run card fold", () => {
  it("folds events like the backend", () => {
    const evs: AgentEvent[] = [
      { kind: "started", model: "gemini-4-argon-high", session_id: "c", tools: 10 },
      { kind: "text", delta: "Adding" },
      { kind: "tool_use", id: "s2", name: "write_to_file", summary: "notes/a.md" },
      { kind: "file_edit", path: "notes/a.md" },
      { kind: "file_edit", path: "notes/a.md" },
      { kind: "tool_result", id: "s2", ok: true, summary: "" },
      { kind: "tool_use", id: "s3", name: "run_command", summary: "ls" },
      { kind: "usage", input_tokens: 1200, output_tokens: 40, cost_usd: null },
      { kind: "done", ok: true, summary: "Adding", session_id: null, turns: 2, duration_ms: 4500 },
    ];
    const s = evs.reduce(applyAgentEvent, emptySummary());
    expect(s.files).toEqual(["notes/a.md"]);
    expect(s.tools.map((t) => t.ok)).toEqual([true, false]);
    expect(s.session_id).toBe("c");
    expect(usageLine(s)).toBe("1.2k tokens · 1 file");
    const e = [{ kind: "error", error: "quota", message: "Individual quota reached", retry_after_ms: 1000 } as AgentEvent].reduce(applyAgentEvent, emptySummary());
    expect(e.error).toEqual(["quota", "Individual quota reached"]);
    expect(offersFallback(e.error?.[0])).toBe(true);
    expect(offersFallback("denied")).toBe(false);
  });

  it("bylines match the backend's", () => {
    expect(
      byline({ run_id: "r", agent: "claude-code", agent_label: "Claude Code", model: "claude-sonnet-5-5", role: "coder", ok: true, body: "", input_tokens: 12000, output_tokens: 300, cost_usd: 0.042, files_changed: ["a", "b"], review_run: "r", error: null, duration_ms: 1 }),
    ).toBe("Claude Code (claude-sonnet-5-5) · coder · 12.3k tokens · $0.04 · 2 files");
  });
});

describe("review adapter", () => {
  it("maps an agent run to a Claude run record for ClaudeReview", async () => {
    const { toClaudeRun } = await import("./run");
    const r = toClaudeRun({ id: "agy-1-1", agent: "antigravity", role: "coder", task: "t", status: "ok", started_ms: 1, finished_ms: 2, summary: { ...emptySummary(), files: ["a"] }, changed: ["a", "b"], unrestricted: false, note: null, thread_id: null });
    expect(r.id).toBe("agy-1-1");
    expect(r.changed).toBe(2);
    expect(r.model).toBe("antigravity");
  });
});
