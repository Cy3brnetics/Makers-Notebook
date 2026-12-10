import { describe, expect, it } from "vitest";
import type { ProjectCheck } from "./api";
import type { CheckResult, CheckStatus } from "./checksapi";
import { checkTitle, cleanCheck, diagnosticTarget, formatAgo, formatDuration, missingSuggestions, summarize, summaryText, uniqueId, validateChecks } from "./checks";

const check = (id: string, command = `run ${id}`): ProjectCheck => ({ id, command });

function result(id: string, status: CheckStatus, errors = 0, warnings = 0): CheckResult {
  return { id, label: id, command: `run ${id}`, cwd: ".", status, exit_code: status === "passed" ? 0 : 1, duration_ms: 10, started_ms: 1, finished_ms: 11, errors, warnings, diagnostics: [], output_tail: "", output_truncated: false, error: null };
}

describe("validateChecks", () => {
  const fields = (c: ProjectCheck[]) => validateChecks(c).map((i) => i.field);

  it("accepts what the suggestions produce", () => {
    expect(validateChecks([check("check", "npm run check"), check("cargo-clippy", "cargo clippy --workspace"), { id: "a_b.1", command: "x", cwd: "crates/mn-config", timeout_secs: 900, error_regex: "^(.*)$" }])).toEqual([]);
  });

  it("rejects the same things as mn-config", () => {
    expect(fields([check(""), check("has space"), check("../x"), check(".hidden"), check("-flag"), check("x".repeat(49))])).toEqual(["checks[0].id", "checks[1].id", "checks[2].id", "checks[3].id", "checks[4].id", "checks[5].id"]);
    expect(fields([check("a", ""), check("b", "   ")])).toEqual(["checks[0].command", "checks[1].command"]);
    expect(fields([check("a"), check("b"), check("a")])).toEqual(["checks[2].id"]);
    for (const cwd of ["..", "../other", "a/../../b", "/etc", "C:\\x", "a\\..\\b"]) expect(fields([{ ...check("a"), cwd }]), cwd).toEqual(["checks[0].cwd"]);
    expect(fields([{ ...check("a"), cwd: "sub/dir" }, { ...check("b"), cwd: null }])).toEqual([]);
    for (const timeout_secs of [0, -1, 1.5, 14401]) expect(fields([{ ...check("a"), timeout_secs }]), String(timeout_secs)).toEqual(["checks[0].timeout_secs"]);
    expect(fields([{ ...check("a"), error_regex: "  " }])).toEqual(["checks[0].error_regex"]);
    expect(fields(Array.from({ length: 33 }, (_, i) => check(`c${i}`)))).toEqual(["checks"]);
  });
});

describe("editing helpers", () => {
  it("cleanCheck drops empty and default fields", () => {
    expect(cleanCheck({ id: " test ", label: "  ", command: " npm test ", cwd: "", error_regex: " ", timeout_secs: null })).toEqual({ id: "test", command: "npm test" });
    expect(cleanCheck({ id: "t", label: "t", command: "x", cwd: ".", timeout_secs: 600 })).toEqual({ id: "t", command: "x" });
    expect(cleanCheck({ id: "t", label: "Tests", command: "x", cwd: "web", error_regex: "^e$", timeout_secs: 90.4 })).toEqual({ id: "t", label: "Tests", command: "x", cwd: "web", error_regex: "^e$", timeout_secs: 90 });
  });

  it("missingSuggestions skips configured ids and commands", () => {
    const suggested = [check("check", "npm run check"), check("test", "npm test"), check("cargo-check", "cargo check --workspace")];
    expect(missingSuggestions(suggested, [])).toEqual(suggested);
    expect(missingSuggestions(suggested, [check("check", "npx svelte-check"), check("rust", " cargo check --workspace ")]).map((c) => c.id)).toEqual(["test"]);
  });

  it("uniqueId avoids clashes and stays valid", () => {
    expect(uniqueId("check", [])).toBe("check");
    expect(uniqueId("check", [check("check"), check("check-2")])).toBe("check-3");
    expect(uniqueId("npm run lint!", [])).toBe("npm-run-lint-");
    expect(uniqueId("--", [])).toBe("check");
    expect(validateChecks([check(uniqueId("..weird name", []))])).toEqual([]);
  });

  it("checkTitle falls back to the id", () => {
    expect(checkTitle({ id: "t", label: "Tests" })).toBe("Tests");
    expect(checkTitle({ id: "t", label: " " })).toBe("t");
    expect(checkTitle({ id: "t" })).toBe("t");
  });
});

describe("summarize", () => {
  const list = [check("check"), check("test"), check("clippy")];

  it("is ok only when every check passed", () => {
    const s = summarize(list, { check: result("check", "passed"), test: result("test", "passed", 0, 2), clippy: result("clippy", "passed") });
    expect([s.ok, s.total, s.passed, s.warnings]).toEqual([true, 3, 3, 2]);
    expect(summaryText(s)).toBe("3 checks passed");
    expect(s.results.map((r) => r.id)).toEqual(["check", "test", "clippy"]);
  });

  it("reports failures, missing results and running checks", () => {
    const s = summarize(list, { check: result("check", "passed"), test: result("test", "failed", 2) });
    expect([s.ok, s.passed, s.failed, s.notRun, s.errors]).toEqual([false, 1, ["test"], ["clippy"], 2]);
    expect(summaryText(s)).toBe("1 of 3 checks failed: test");
    for (const status of ["timed_out", "cancelled", "error"] as const) expect(summarize(list, { check: result("check", status) }).failed).toEqual(["check"]);

    const partial = summarize(list, { check: result("check", "passed") });
    expect([partial.ok, summaryText(partial)]).toEqual([false, "1 of 3 checks passed, 2 not run"]);
    expect(summaryText(summarize(list, {}))).toBe("3 checks not run yet");

    // A check that is running is not "passed" on the strength of its previous result.
    const running = summarize(list, { check: result("check", "passed"), test: result("test", "passed"), clippy: result("clippy", "passed") }, ["test"]);
    expect([running.ok, running.running, summaryText(running)]).toEqual([false, ["test"], "running test"]);
  });

  it("can be limited to some ids and handles no checks", () => {
    const s = summarize(list, { check: result("check", "failed"), test: result("test", "passed") }, [], ["test"]);
    expect([s.ok, s.total, summaryText(s)]).toEqual([true, 1, "1 check passed"]);
    const none = summarize([], { old: result("old", "passed") });
    expect([none.ok, none.total, summaryText(none)]).toEqual([false, 0, "no checks configured"]);
  });
});

describe("formatters", () => {
  it("formatDuration", () => {
    expect(formatDuration(0)).toBe("0 ms");
    expect(formatDuration(850)).toBe("850 ms");
    expect(formatDuration(12_340)).toBe("12.3 s");
    expect(formatDuration(125_000)).toBe("2 min 05 s");
  });

  it("formatAgo", () => {
    const now = 1_800_000_000_000;
    expect(formatAgo(now - 5_000, now)).toBe("just now");
    expect(formatAgo(now - 5 * 60_000, now)).toBe("5 min ago");
    expect(formatAgo(now - 3 * 3_600_000, now)).toBe("3 h ago");
    expect(formatAgo(now + 1000, now)).toBe("just now");
  });
});

describe("diagnosticTarget", () => {
  const root = "/home/u/proj";
  it("opens project files at the line", () => {
    expect(diagnosticTarget({ file: "src/a.ts", line: 4, column: 14 }, root)).toEqual({ path: "src/a.ts", reveal: { line: 4, column: 14 } });
    expect(diagnosticTarget({ file: "./src/a.ts", line: 4, column: null }, root)).toEqual({ path: "src/a.ts", reveal: { line: 4, column: 1 } });
    expect(diagnosticTarget({ file: "src/a.ts", line: null, column: null }, root)).toEqual({ path: "src/a.ts", reveal: undefined });
    expect(diagnosticTarget({ file: "/home/u/proj/crates/x/src/lib.rs", line: 2, column: 3 }, root + "/")).toEqual({ path: "crates/x/src/lib.rs", reveal: { line: 2, column: 3 } });
  });
  it("does not open anything outside the project", () => {
    expect(diagnosticTarget({ file: "/usr/include/stdio.h", line: 1, column: 1 }, root)).toBeNull();
    expect(diagnosticTarget({ file: "/home/u/project-other/a.c", line: 1, column: 1 }, root)).toBeNull();
    expect(diagnosticTarget({ file: "../../etc/passwd", line: 1, column: 1 }, root)).toBeNull();
    expect(diagnosticTarget({ file: null, line: null, column: null }, root)).toBeNull();
  });
});
