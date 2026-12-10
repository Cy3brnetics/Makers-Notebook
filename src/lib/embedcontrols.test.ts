import { beforeEach, describe, expect, it, vi } from "vitest";

const calls: { cmd: string; args: unknown }[] = [];
vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(async (cmd: string, args?: unknown) => {
    calls.push({ cmd, args });
    return null;
  }),
}));

import { aiControlsApi, pathVerdictText } from "./aicontrols";

describe("embeddings server controls", () => {
  beforeEach(() => (calls.length = 0));

  it("stops the embeddings server", async () => {
    await aiControlsApi.embedStop();
    expect(calls).toEqual([{ cmd: "engine_embed_stop", args: undefined }]);
  });
});

describe("privacy path check", () => {
  beforeEach(() => (calls.length = 0));

  it("asks the firewall about one path", async () => {
    await aiControlsApi.checkPath("secrets/.env");
    expect(calls).toEqual([{ cmd: "privacy_check_path", args: { path: "secrets/.env" } }]);
  });

  it("words a verdict", () => {
    expect(pathVerdictText({ path: "a.c", allowed: true, local_only: false, reason: null })).toBe("a.c can go to any model");
    expect(pathVerdictText({ path: "notes/p.md", allowed: true, local_only: true, reason: "local_only: notes/**" })).toBe("notes/p.md goes to local models only (local_only: notes/**)");
    expect(pathVerdictText({ path: ".env", allowed: false, reason: "secret file", local_only: false })).toBe(".env is never sent to a model (secret file)");
  });
});
