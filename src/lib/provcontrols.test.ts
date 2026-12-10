import { beforeEach, describe, expect, it, vi } from "vitest";

const calls: { cmd: string; args: unknown }[] = [];
vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(async (cmd: string, args?: unknown) => {
    calls.push({ cmd, args });
    return null;
  }),
}));

import { commitVerdict, provApi, type CommitReport } from "./provapi";

describe("provenance settings, export, context", () => {
  beforeEach(() => (calls.length = 0));

  it("calls the backend commands with their arguments", async () => {
    await provApi.storeBlobsGet();
    await provApi.storeBlobsSet(false);
    await provApi.exportSigned(7, "/tmp/out");
    await provApi.exportSigned(8);
    await provApi.context(["src/a.c"], 1500);
    expect(calls).toEqual([
      { cmd: "provenance_store_blobs_get", args: undefined },
      { cmd: "provenance_store_blobs_set", args: { on: false } },
      { cmd: "provenance_export_signed", args: { seq: 7, dir: "/tmp/out" } },
      { cmd: "provenance_export_signed", args: { seq: 8, dir: null } },
      { cmd: "provenance_context", args: { paths: ["src/a.c"], budget: 1500 } },
    ]);
  });

  it("sums up one verified commit", () => {
    const r = (o: Partial<CommitReport>): CommitReport => ({
      id: "abc",
      short: "abc",
      summary: "s",
      agent: null,
      model: null,
      run: null,
      signature: { state: "trusted", signer: "human/Gabe", human: true },
      issues: [],
      ok: true,
      ...o,
    });
    expect(commitVerdict(r({}))).toBe("✓ abc: signature valid, by human/Gabe");
    expect(commitVerdict(r({ ok: false, agent: "local/q", signature: { state: "invalid", signer: null, human: false }, issues: [{ severity: "error", code: "x", message: "m", path: null, lines: null }] }))).toBe("✗ abc: signature INVALID, by local/q, 1 issue");
  });
});
