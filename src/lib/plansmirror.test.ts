import { beforeEach, describe, expect, it, vi } from "vitest";

const calls: { cmd: string; args: unknown }[] = [];
vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(async (cmd: string, args?: unknown) => {
    calls.push({ cmd, args });
    if (cmd === "plans_mirror_status") return { enabled: true, status: { kind: "conflict", path: "plans/a.md" } };
    if (cmd === "plans_mirror_import") return { imported: true, status: { kind: "unchanged" } };
    return { enabled: true, written: [] };
  }),
}));

import { canImport, mirrorApi, mirrorText } from "./plansmirror";

describe("plans mirror", () => {
  beforeEach(() => (calls.length = 0));

  it("calls the mirror commands with their arguments", async () => {
    expect((await mirrorApi.status("a")).status).toEqual({ kind: "conflict", path: "plans/a.md" });
    await mirrorApi.status();
    await mirrorApi.set(true);
    expect((await mirrorApi.importChanges("a")).imported).toBe(true);
    expect(calls).toEqual([
      { cmd: "plans_mirror_status", args: { id: "a" } },
      { cmd: "plans_mirror_status", args: {} },
      { cmd: "plans_mirror_set", args: { on: true } },
      { cmd: "plans_mirror_import", args: { id: "a" } },
    ]);
  });

  it("explains each state and only offers import for hand edits", () => {
    expect(mirrorText({ kind: "conflict", path: "plans/a.md" })).toContain("edited outside the app");
    expect(mirrorText({ kind: "missing", path: "plans/a.md" })).toContain("missing");
    expect(mirrorText({ kind: "unchanged" })).toContain("matches");
    expect(mirrorText(null)).toContain("Off");
    expect(canImport({ kind: "conflict", path: "x" })).toBe(true);
    expect(canImport({ kind: "unchanged" })).toBe(false);
  });
});
