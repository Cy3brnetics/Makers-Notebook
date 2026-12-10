import { describe, expect, it } from "vitest";
import { exportLocal, missingCommand, sanitizeImported, slug } from "./api";
import { STARTERS } from "./catalog";
import type { Flow } from "./types";

function withToken(): Flow {
  const f: Flow = structuredClone(STARTERS.find((s) => s.id === "webhook_plan_step")!.flow);
  f.capabilities = ["triggers", "webhook", "tools.plans"];
  f.triggers[0].params = { ...f.triggers[0].params, token_sha256: "ab".repeat(32) };
  return f;
}

describe("flow sharing in the browser fallback", () => {
  it("exports without grants or token hashes", () => {
    const text = exportLocal(withToken());
    expect(text).not.toContain("token_sha256");
    expect(JSON.parse(text).capabilities).toEqual([]);
  });

  it("imports with a new id, no grants and no token", () => {
    const src = withToken();
    const f = sanitizeImported(JSON.parse(JSON.stringify(src)));
    expect(f.id).not.toBe(src.id);
    expect(f.capabilities).toEqual([]);
    expect(f.triggers[0].params?.token_sha256).toBeUndefined();
    expect(() => sanitizeImported({ nope: 1 })).toThrow(/not a flow/);
  });

  it("recognises a missing command and makes file names", () => {
    expect(missingCommand("Command flow_list not found")).toBe(true);
    expect(missingCommand(new TypeError("Cannot read properties of undefined (reading 'invoke')"))).toBe(true);
    expect(missingCommand("the flow has a cycle")).toBe(false);
    expect(slug("  Nightly: sweep → cleanup ")).toBe("nightly-sweep-cleanup");
    expect(slug("***")).toBe("flow");
  });
});
