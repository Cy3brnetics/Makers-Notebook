import { describe, expect, it } from "vitest";
import { integrityStatus, type WeightRecord } from "./engineapi";

const rec = (p: Partial<WeightRecord>): WeightRecord => ({
  library_id: "default",
  rel: "a/m.gguf",
  path: "/x/a/m.gguf",
  sha256: "ab".repeat(32),
  bytes: 10,
  mtime_ms: 1,
  partial: "p",
  sealed: true,
  state: "verified",
  recorded_ms: 1,
  ...p,
});

describe("integrityStatus", () => {
  it("is unknown with no records (never loaded or verified yet)", () => {
    expect(integrityStatus([]).state).toBe("unknown");
  });
  it("is verified when every file is verified", () => {
    const s = integrityStatus([rec({}), rec({ rel: "a/mm.gguf" })]);
    expect(s.state).toBe("verified");
    expect(s.label).toBe("Verified");
  });
  it("a changed file wins and its problem is shown", () => {
    const s = integrityStatus([rec({}), rec({ rel: "a/mm.gguf", state: "changed", problem: "size differs" })]);
    expect(s.state).toBe("changed");
    expect(s.title).toContain("a/mm.gguf");
    expect(s.title).toContain("size differs");
  });
  it("first-seen files with only a partial hash say so", () => {
    const s = integrityStatus([rec({ state: "first_seen", sha256: "" })]);
    expect(s.state).toBe("first_seen");
    expect(s.title.toLowerCase()).toContain("partial");
  });
});
