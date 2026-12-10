import { describe, expect, it } from "vitest";
import { findingLocation, sortedFindings, verdictLabel } from "./run";
import type { Finding, Findings } from "./types";

const f = (severity: Finding["severity"], file: string | null, line: number | null, title: string): Finding => ({ severity, file, line, title, detail: "", suggestion: "" });

describe("reviewer findings", () => {
  const r: Findings = { verdict: "changes_requested", summary: "", findings: [f("nit", null, null, "a"), f("blocker", "src/a.rs", 3, "b"), f("major", "src/b.rs", null, "c")] };

  it("sorts most severe first", () => {
    expect(sortedFindings(r).map((x) => x.title)).toEqual(["b", "c", "a"]);
  });

  it("shows file:line", () => {
    expect(r.findings.map(findingLocation)).toEqual(["", "src/a.rs:3", "src/b.rs"]);
  });

  it("labels the verdict", () => {
    expect(verdictLabel(r)).toBe("Changes requested");
    expect(verdictLabel({ ...r, verdict: "approve" })).toBe("Approved");
  });
});
