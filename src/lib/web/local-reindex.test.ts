import { describe, expect, it } from "vitest";
import { localInvoke } from "./local";

// "Rebuild search index" must not report a fake success when the browser
// index can't be built (here: no project folder is open).
describe("browser backend: reindex", () => {
  it("fails loudly instead of returning a fake zero count", async () => {
    await expect(localInvoke("reindex", {})).rejects.toMatch(/search index/i);
  });
});

describe("browser backend: vault settings", () => {
  it("does not pretend to set an idle lock it doesn't have", async () => {
    await expect(localInvoke("secure_set_idle", { minutes: 15 })).rejects.toMatch(/not available in the browser version/);
  });
});
