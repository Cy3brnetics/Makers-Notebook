import { describe, expect, it } from "vitest";
import { localInvoke } from "./local";

// The browser build has no SSH, key vault or VCS engine: these commands must
// fail loudly instead of pretending to succeed.
describe("browser backend: desktop-only commands", () => {
  for (const [cmd, args] of [
    ["vcs_file_at", { path: "a.txt", rev: null }],
    ["remote_exec", { session: 1, command: "uname -a" }],
    ["vault_export_private", { id: "k", passphrase: "long enough pass", save: false }],
  ] as const) {
    it(`${cmd} is reported as not available`, async () => {
      await expect(localInvoke(cmd, { ...args })).rejects.toMatch(/not available in the browser version/);
    });
  }
});
