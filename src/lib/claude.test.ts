import { describe, expect, it } from "vitest";
import { settingsInput, type ClaudeSettings } from "./claudeapi";
import {
  VERIFY_LABEL,
  auditLine,
  capsEqual,
  capsSummary,
  capText,
  diagnosticPlace,
  fixPrompt,
  parseCap,
  parseCaps,
  storedChecksLabel,
  toBriefs,
  addPrompt,
  applyEvent,
  countUncommitted,
  dirtyTreeNote,
  emptyTranscript,
  finishTranscript,
  formatCost,
  formatDuration,
  kindMark,
  parseAllowText,
  rejectAllSummary,
  rejectBlocked,
  reviewStateLabel,
  reviewTotals,
  runSummary,
  shortPath,
  toFileDiff,
  toolDetail,
  toolTitle,
  transcriptOf,
  type Entry,
} from "./claude";
import type { AuditEntry, CheckBrief, ClaudeEvent, ReviewFile, ReviewFileDetail, RunRecord } from "./claudeapi";

const CWD = "/home/u/proj";
const init: ClaudeEvent = { kind: "init", session_id: "s-1", model: "claude-x", cwd: CWD, permission_mode: "acceptEdits", version: "2.1.0", tools: 30, mcp_servers: [{ name: "makers-notebook", status: "connected" }] };
const result = (over: Partial<Extract<ClaudeEvent, { kind: "result" }>> = {}): ClaudeEvent => ({ kind: "result", session_id: "s-1", subtype: "success", is_error: false, text: "done", turns: 3, duration_ms: 6500, cost_usd: 0.0123, denials: [], ...over });
const record = (over: Partial<RunRecord> = {}): RunRecord => ({
  id: "run-1",
  prompt: "rename it",
  session_id: "s-1",
  resumed: null,
  status: "ok",
  started_ms: 1000,
  finished_ms: 8000,
  turns: 3,
  duration_ms: 6500,
  cost_usd: 0.0123,
  model: "claude-x",
  result: "done",
  error: null,
  files: ["src/a.ts"],
  denials: [],
  asked: true,
  ...over,
});
const fold = (events: ClaudeEvent[]) => events.reduce(applyEvent, addPrompt(emptyTranscript(), "rename it"));
const tools = (entries: Entry[]) => entries.filter((e): e is Extract<Entry, { type: "tool" }> => e.type === "tool");

describe("claude transcript", () => {
  it("folds a run into prompt, tool calls with their results, and the answer", () => {
    const t = fold([
      init,
      { kind: "text", text: "I'll rename it.", parent: null },
      { kind: "tool_use", id: "t1", name: "Read", input: { file_path: `${CWD}/src/a.ts` }, parent: null },
      { kind: "tool_result", id: "t1", content: "1\tfoo", is_error: false },
      { kind: "tool_use", id: "t2", name: "Edit", input: { file_path: `${CWD}/src/a.ts`, old_string: "foo", new_string: "bar" }, parent: null },
      { kind: "tool_result", id: "t2", content: "updated", is_error: false },
      { kind: "file_changed", path: "src/a.ts" },
      { kind: "file_changed", path: "src/a.ts" },
      { kind: "text", text: "done", parent: null },
      result(),
    ]);
    expect(t.entries.map((e) => e.type)).toEqual(["prompt", "text", "tool", "tool", "text"]);
    expect(tools(t.entries).map((e) => [e.title, e.done, e.error, e.result])).toEqual([
      ["Read src/a.ts", true, false, "1\tfoo"],
      ["Edit src/a.ts", true, false, "updated"],
    ]);
    expect(tools(t.entries)[1].detail).toBe("- foo\n+ bar");
    expect(t.files).toEqual(["src/a.ts"]);
    expect([t.sessionId, t.model, t.cwd]).toEqual(["s-1", "claude-x", CWD]);
  });

  it("marks a failed tool call and keeps a call without a result open", () => {
    const t = fold([
      init,
      { kind: "tool_use", id: "t1", name: "Bash", input: { command: "npm install left-pad" }, parent: null },
      { kind: "tool_result", id: "t1", content: "The user declined this action", is_error: true },
      { kind: "tool_use", id: "t2", name: "Bash", input: { command: "cargo test" }, parent: null },
      { kind: "tool_result", id: "unknown", content: "x", is_error: false },
    ]);
    const [a, b] = tools(t.entries);
    expect([a.done, a.error, a.result]).toEqual([true, true, "The user declined this action"]);
    expect([b.done, b.error, b.result]).toEqual([false, false, null]);
    finishTranscript(t, record({ status: "cancelled", files: [] }));
    expect([b.done, b.error, b.result]).toEqual([true, true, "Stopped before it finished."]);
    expect(t.entries.at(-1)).toEqual({ type: "notice", text: "Stopped." });
  });

  it("shows the final result only when it adds to the last answer", () => {
    expect(fold([init, { kind: "text", text: "done\n", parent: null }, result()]).entries.filter((e) => e.type === "text")).toHaveLength(1);
    const t = fold([init, { kind: "text", text: "working on it", parent: null }, result({ text: "All finished." })]);
    expect(t.entries.filter((e) => e.type === "text").map((e) => (e.type === "text" ? e.text : ""))).toEqual(["working on it", "All finished."]);
    // A subagent saying the same words is not the answer.
    expect(fold([init, { kind: "text", text: "done", parent: "toolu_p" }, result()]).entries.filter((e) => e.type === "text")).toHaveLength(2);
  });

  it("marks errors: error results, stderr, and a run that died without a result", () => {
    const t = fold([init, result({ is_error: true, subtype: "error_max_turns", text: "" })]);
    expect(t.entries.at(-1)).toEqual({ type: "error", text: "Claude Code stopped (error max turns)" });
    // The record repeats that error; it is not shown twice.
    finishTranscript(t, record({ status: "error", error: "Claude Code reported an error", files: [] }));
    expect(t.entries.filter((e) => e.type === "error")).toHaveLength(1);

    const dead = fold([{ kind: "stderr", text: "error: not logged in" }]);
    finishTranscript(dead, record({ status: "error", error: "error: not logged in", session_id: null, files: [] }));
    expect(dead.entries.filter((e) => e.type === "error")).toEqual([{ type: "error", text: "error: not logged in" }]);

    const silent = finishTranscript(fold([]), record({ status: "error", error: "Claude Code ended without a result", files: [] }));
    expect(silent.entries.at(-1)).toEqual({ type: "error", text: "Claude Code ended without a result" });
  });

  it("a follow-up keeps the conversation and restarts the changed-file list", () => {
    const t = fold([init, { kind: "file_changed", path: "a.ts" }, result()]);
    finishTranscript(t, record({ files: ["a.ts"] }));
    addPrompt(t, "now the tests");
    expect(t.files).toEqual([]);
    expect(t.sessionId).toBe("s-1");
    applyEvent(t, { kind: "file_changed", path: "a.test.ts" });
    expect(t.files).toEqual(["a.test.ts"]);
    expect(t.entries.filter((e) => e.type === "prompt")).toHaveLength(2);
    // An error in the earlier run does not hide a new one.
    const u = fold([init, result({ is_error: true, text: "first failed" })]);
    addPrompt(u, "again");
    finishTranscript(u, record({ status: "error", error: "second failed", files: [] }));
    expect(u.entries.at(-1)).toEqual({ type: "error", text: "second failed" });
  });

  it("reports MCP servers that did not connect, notices and subagent output", () => {
    const t = fold([
      { ...init, mcp_servers: [{ name: "makers-notebook", status: "failed" }, { name: "other", status: "connected" }] } as ClaudeEvent,
      { kind: "notice", text: "Usage limit: rejected (five hour)" },
      { kind: "thinking", text: "plan" },
      { kind: "tool_use", id: "s1", name: "Grep", input: { pattern: "foo", path: `${CWD}/src` }, parent: "toolu_p" },
    ]);
    expect(t.entries.slice(1)).toMatchObject([
      { type: "notice", text: "MCP server makers-notebook: failed" },
      { type: "notice", text: "Usage limit: rejected (five hour)" },
      { type: "thinking", text: "plan" },
      { type: "tool", title: "Grep foo in src", sub: true },
    ]);
  });

  it("rebuilds what is kept of an earlier run", () => {
    const t = transcriptOf(record({ status: "error", result: "", error: "boom" }));
    expect(t.entries).toEqual([
      { type: "prompt", text: "rename it" },
      { type: "error", text: "boom" },
    ]);
    expect([t.sessionId, t.files]).toEqual(["s-1", ["src/a.ts"]]);
    expect(transcriptOf(record()).entries[1]).toEqual({ type: "text", text: "done", sub: false });
  });
});

describe("claude labels", () => {
  it("titles tool calls in one line", () => {
    expect(toolTitle("Edit", { file_path: `${CWD}/src/foo.ts` }, CWD)).toBe("Edit src/foo.ts");
    expect(toolTitle("Write", { file_path: "/etc/hosts" }, CWD)).toBe("Write /etc/hosts");
    expect(toolTitle("NotebookEdit", { notebook_path: `${CWD}/n.ipynb` }, CWD)).toBe("NotebookEdit n.ipynb");
    expect(toolTitle("Bash", { command: "cargo test -p mn-claude\necho done", description: "Run tests" })).toBe("Bash cargo test -p mn-claude");
    expect(toolTitle("Bash", { command: "x".repeat(300) }).length).toBeLessThanOrEqual(105);
    expect(toolTitle("Glob", { pattern: "**/*.rs" })).toBe("Glob **/*.rs");
    expect(toolTitle("WebFetch", { url: "https://docs.rs", prompt: "p" })).toBe("WebFetch https://docs.rs");
    expect(toolTitle("mcp__makers-notebook__read_file", { path: "a" })).toBe("makers-notebook: read_file");
    expect(toolTitle("TodoWrite", { todos: [] })).toBe("Update the to-do list");
    expect(toolTitle("Mystery", null)).toBe("Mystery");
    expect(toolTitle("Bash", {})).toBe("Bash");
  });

  it("shortens paths only inside the working directory", () => {
    expect(shortPath("/home/u/proj/a/b.ts", "/home/u/proj/")).toBe("a/b.ts");
    expect(shortPath("/home/u/project2/a.ts", "/home/u/proj")).toBe("/home/u/project2/a.ts");
    expect(shortPath("a.ts", "")).toBe("a.ts");
  });

  it("details commands and writes as text, the rest as JSON", () => {
    expect(toolDetail("Bash", { command: "ls -la", description: "List" })).toBe("ls -la");
    expect(toolDetail("Write", { file_path: "a", content: "hello\n" })).toBe("hello\n");
    expect(JSON.parse(toolDetail("Grep", { pattern: "x" }))).toEqual({ pattern: "x" });
    expect(toolDetail("Odd", undefined)).toBe("{}");
  });

  it("formats the run footer", () => {
    expect(formatDuration(900)).toBe("1 s");
    expect(formatDuration(24_000)).toBe("24 s");
    expect(formatDuration(125_000)).toBe("2 min 5 s");
    expect(formatDuration(3_780_000)).toBe("1 h 3 min");
    expect(formatCost(0.19)).toBe("$0.19");
    expect(formatCost(0.0025)).toBe("$0.0025");
    expect(formatCost(null)).toBe("");
    expect(runSummary(record({ turns: 6, duration_ms: 24_000, cost_usd: 0.19 }))).toBe("6 turns · 24 s · $0.19 · claude-x");
    expect(runSummary(record({ turns: 1, duration_ms: 0, cost_usd: null, model: null }))).toBe("1 turn");
  });

  it("reads the allow-list one rule per line", () => {
    expect(parseAllowText("  Bash(cargo test:*)\n\n Bash(npm run check:*) \n")).toEqual(["Bash(cargo test:*)", "Bash(npm run check:*)"]);
    expect(parseAllowText("")).toEqual([]);
  });
});

describe("review of one run", () => {
  const file = (over: Partial<ReviewFile> = {}): ReviewFile => ({
    path: "src/a.ts",
    kind: "modified",
    binary: false,
    too_large: false,
    restorable: true,
    problem: null,
    added: 3,
    removed: 1,
    hunks: 2,
    rejected: 0,
    state: "applied",
    edited: false,
    accepted: false,
    ...over,
  });

  it("maps a reviewed file onto the shared diff view's shape", () => {
    const detail: ReviewFileDetail = {
      ...file(),
      before: "a\n",
      after: "b\n",
      diff: [{ index: 0, header: "@@ -1,1 +1,1 @@", state: "applied", accepted: false, lines: [{ kind: "remove", old: 1, new: null, text: "a" }, { kind: "add", old: null, new: 1, text: "b" }] }],
    };
    const [d] = toFileDiff(detail);
    expect(d).toMatchObject({ path: "src/a.ts", old_path: null, binary: false, added: 3, removed: 1 });
    expect(d.hunks).toEqual([{ header: "@@ -1,1 +1,1 @@", lines: detail.diff[0].lines }]);
  });

  it("totals count what can still be put back", () => {
    const t = reviewTotals([file(), file({ path: "b", state: "rejected" }), file({ path: "c", restorable: false, added: 0, removed: 0 }), file({ path: "d", state: "partial", rejected: 1 })]);
    expect(t).toEqual({ files: 4, added: 9, removed: 3, rejected: 1, unrestorable: 1, rejectable: 2 });
    expect(reviewTotals([])).toEqual({ files: 0, added: 0, removed: 0, rejected: 0, unrestorable: 0, rejectable: 0 });
  });

  it("labels say what happened to a file since the run", () => {
    expect(reviewStateLabel(file())).toBe("");
    expect(reviewStateLabel(file({ accepted: true }))).toBe("accepted");
    expect(reviewStateLabel(file({ state: "partial", rejected: 1 }))).toBe("1 of 2 rejected");
    expect(reviewStateLabel(file({ state: "rejected", kind: "added" }))).toBe("rejected (removed)");
    expect(reviewStateLabel(file({ state: "rejected", kind: "deleted" }))).toBe("rejected (restored)");
    expect(reviewStateLabel(file({ edited: true }))).toBe("edited since");
    expect(reviewStateLabel(file({ restorable: false }))).toBe("not restorable");
    expect([kindMark("added"), kindMark("modified"), kindMark("deleted")]).toEqual(["A", "M", "D"]);
  });

  it("a rejection is blocked before it reaches the disk when it cannot be safe", () => {
    expect(rejectBlocked(file(), false)).toBeNull();
    expect(rejectBlocked(file(), true)).toContain("unsaved edits");
    expect(rejectBlocked(file({ restorable: false, problem: "was not saved" }), false)).toBe("was not saved");
    expect(rejectBlocked(file({ state: "rejected" }), false)).toBe("Already rejected.");
  });

  it("the dirty-tree note appears only when there is uncommitted work", () => {
    expect(dirtyTreeNote(0)).toBeNull();
    expect(dirtyTreeNote(1)).toMatch(/^1 uncommitted change in this project\. .*reject them per hunk/);
    expect(dirtyTreeNote(200)).toContain("200 uncommitted changes");
    const routes = [
      { route: { path: "" }, changes: [{ path: "a" }, { path: "a" }, { path: "b" }] },
      { route: { path: "hw" }, changes: [{ path: "a" }] },
    ];
    expect(countUncommitted(routes)).toBe(3);
    expect(countUncommitted([])).toBe(0);
  });

  it("reject all reports what was left alone", () => {
    expect(rejectAllSummary(3, 0)).toBe("3 files put back.");
    expect(rejectAllSummary(1, 2)).toBe("1 file put back; 2 left as they are (see below).");
  });
});

describe("guardrails (S6)", () => {
  const brief = (over: Partial<CheckBrief> = {}): CheckBrief => ({ id: "test", label: "Tests", status: "passed", errors: 0, warnings: 0, duration_ms: 1200, diagnostics: [], error: null, ...over });

  it("keeps only what a run stores from a check result", () => {
    const full = {
      ...brief({ status: "failed", errors: 1, diagnostics: [{ severity: "error" as const, message: "boom", file: "src/a.ts", line: 3, column: 7 }] }),
      command: "npm test",
      cwd: ".",
      exit_code: 1,
      started_ms: 1,
      finished_ms: 2,
      output_tail: "a very long log",
      output_truncated: false,
    };
    const [b] = toBriefs([full]);
    expect(b).toEqual(brief({ status: "failed", errors: 1, diagnostics: [{ severity: "error", message: "boom", file: "src/a.ts", line: 3, column: 7 }] }));
    expect(Object.keys(b)).not.toContain("output_tail");
  });

  it("labels the stored checks of an earlier run without calling it verified", () => {
    expect(storedChecksLabel({ checks: null })).toBe("");
    expect(storedChecksLabel({})).toBe("");
    const outcome = (results: CheckBrief[]) => ({ checks: { started_ms: 1, finished_ms: 2, fingerprint: "f", results } });
    expect(storedChecksLabel(outcome([]))).toBe("");
    expect(storedChecksLabel(outcome([brief(), brief({ id: "lint" })]))).toBe("checks passed");
    expect(storedChecksLabel(outcome([brief(), brief({ id: "lint", status: "timed_out" })]))).toBe("1 of 2 checks failed");
    expect(storedChecksLabel(outcome([brief({ status: "failed" })]))).toBe("1 of 1 check failed");
    expect(Object.values(VERIFY_LABEL)).toEqual(["Verified", "Checks failed", "Not verified", "No checks configured"]);
  });

  it("turns failing diagnostics into a follow-up prompt", () => {
    expect(fixPrompt([brief()])).toBe("");
    const text = fixPrompt([
      brief(),
      brief({
        id: "check",
        status: "failed",
        errors: 2,
        diagnostics: [
          { severity: "warning", message: "unused", file: "src/b.ts", line: 1, column: null },
          { severity: "error", message: "Type 'string' is not assignable to type 'number'.", file: "src/a.ts", line: 12, column: 3 },
          { severity: "error", message: "no position", file: null, line: null, column: null },
        ],
      }),
      brief({ id: "slow", status: "timed_out", error: "timed out after 600 s" }),
      brief({ id: "odd", status: "failed" }),
    ]);
    const lines = text.split("\n");
    expect(lines[0]).toContain("did not pass");
    expect(lines).toContain('Check "check" (failed, 2 errors):');
    // Errors only when there are any; warnings would be noise.
    expect(lines).toContain("- src/a.ts:12:3 Type 'string' is not assignable to type 'number'.");
    expect(lines).toContain("- no position");
    expect(text).not.toContain("unused");
    expect(lines).toContain('Check "slow" (timed out):');
    expect(lines).toContain("- timed out after 600 s");
    expect(lines).toContain('- No file positions were found in its output. Use the read_diagnostics tool for "odd" to see what failed.');
    expect(text).not.toContain('"test"');
  });

  it("caps a long list of diagnostics and says how many are left", () => {
    const diagnostics = Array.from({ length: 30 }, (_, i) => ({ severity: "error" as const, message: `e${i}`, file: "a.ts", line: i + 1, column: null }));
    const text = fixPrompt([brief({ id: "a", status: "failed", errors: 90, diagnostics }), brief({ id: "b", status: "failed", errors: 30, diagnostics })]);
    expect(text.split("\n").filter((l) => l.startsWith("- a.ts:")).length).toBe(40);
    expect(text).toContain('- (60 more; the read_diagnostics tool for "a" lists them)');
    expect(text).toContain('- (20 more; the read_diagnostics tool for "b" lists them)');
    expect(diagnosticPlace({ file: "a.ts", line: null, column: 4 })).toBe("a.ts");
    expect(diagnosticPlace({ file: null, line: 1, column: 1 })).toBe("");
  });

  it("reads limits from text boxes", () => {
    expect(parseCap("", "usd")).toBeNull();
    expect(parseCap("  ", "turns")).toBeNull();
    expect(parseCap("2.50", "usd")).toBe(2.5);
    expect(parseCap("$5", "usd")).toBe(5);
    expect(parseCap("40", "turns")).toBe(40);
    for (const bad of ["0", "-1", "abc", "1e3", "2,5", "10001"]) expect(parseCap(bad, "usd")).toBeUndefined();
    for (const bad of ["0", "2.5", "501", "ten"]) expect(parseCap(bad, "turns")).toBeUndefined();
    expect(parseCaps({ run_usd: "2", run_turns: "", day_usd: "10", day_turns: "200" })).toEqual({ run_usd: 2, run_turns: null, day_usd: 10, day_turns: 200 });
    expect(parseCaps({ run_usd: "x", run_turns: "", day_usd: "", day_turns: "" })).toBeNull();
    expect(capText(null)).toBe("");
    expect(capText(2.5)).toBe("2.5");
    const none = { run_usd: null, run_turns: null, day_usd: null, day_turns: null };
    expect(capsEqual(none, { ...none })).toBe(true);
    expect(capsEqual(none, { ...none, day_turns: 5 })).toBe(false);
    expect(capsSummary(none)).toBe("no limits");
    expect(capsSummary({ run_usd: 2, run_turns: 40, day_usd: 10, day_turns: null })).toBe("per run $2.00, 40 turns · per day $10.00");
    expect(capsSummary({ ...none, day_turns: 300 })).toBe("per day 300 turns");
  });

  it("summarizes an audit entry in one line", () => {
    const entry: AuditEntry = {
      ts_ms: 1,
      run: "run-1",
      session_id: "s",
      resumed: null,
      model: "claude-x",
      prompt: "add a chip",
      outcome: "ok",
      error: null,
      cost_usd: 0.19,
      turns: 6,
      duration_ms: 24000,
      files: ["a.ts", "b.ts"],
      files_total: 2,
      permissions: [
        { ts_ms: 1, tool: "Bash", summary: "npm install", allowed: false },
        { ts_ms: 2, tool: "Bash", summary: "npm test", allowed: true },
      ],
      denials: ["Read: .env"],
      deny_rules: 90,
      strict_mcp: true,
      max_turns: null,
      max_usd: null,
      checks: [{ id: "test", status: "passed", errors: 0, warnings: 0, duration_ms: 5 }],
      verified: "verified",
      checks_ms: 9,
    };
    expect(auditLine(entry)).toBe("Done · 6 turns · $0.19 · 2 files · 2 requests · 2 refused · verified");
    expect(auditLine({ ...entry, outcome: "cancelled", turns: 0, cost_usd: null, files_total: 0, permissions: [], denials: [], verified: null })).toBe("Stopped");
    expect(auditLine({ ...entry, outcome: "error", turns: 1, cost_usd: null, files_total: 1, permissions: [], denials: [], verified: "checks_failed" })).toBe("Failed · 1 turn · 1 file · checks failed");
  });
});

describe("Claude settings input", () => {
  const base: ClaudeSettings = {
    allow: ["Bash(npm test:*)"],
    ask: true,
    model: null,
    strict_mcp: true,
    auto_checks: false,
    teach_plugins: false,
    caps: { run_usd: null, run_turns: null, day_usd: null, day_turns: null },
    default_allow: [],
    rejected: [],
    usage: { day: 0, usd: 0, turns: 0, runs: 0 },
    usage_text: "",
  };

  it("keeps teach_plugins (and every other saved field) unless the form changes it", () => {
    const i = settingsInput(base, { ask: false });
    expect(i).toEqual({ allow: ["Bash(npm test:*)"], ask: false, model: null, strict_mcp: true, auto_checks: false, caps: base.caps, teach_plugins: false });
    expect(settingsInput(base, { teach_plugins: true }).teach_plugins).toBe(true);
  });
});
