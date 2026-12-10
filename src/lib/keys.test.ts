import { describe, expect, it } from "vitest";
import { commitSigText, durationText, toProjectPaths, verdictText, verdictTone } from "./keys.svelte";

describe("keys helpers", () => {
  it("keeps picked files inside the project", () => {
    expect(toProjectPaths("/p/proj", ["/p/proj/release/fw.bin", "/p/proj/a b.txt"])).toEqual(["release/fw.bin", "a b.txt"]);
    expect(() => toProjectPaths("/p/proj", ["/p/project2/x"])).toThrow(/outside/);
  });

  it("describes verdicts and git signature states", () => {
    expect(verdictText({ status: "trusted", name: "gabe", fingerprint: "SHA256:x" })).toBe("Signed by gabe");
    expect(verdictTone({ status: "unknown", fingerprint: "SHA256:abcdefghijklmnopqrstuvwxyz" })).toBe("warn");
    expect(verdictText({ status: "invalid", reason: "changed" })).toBe("Not valid: changed");
    expect(verdictText({ status: "unsigned" })).toBe("Not signed");
    expect(commitSigText("G")).toEqual({ text: "signed", tone: "ok" });
    expect(commitSigText("B").tone).toBe("err");
    expect(commitSigText("N").text).toBe("not signed");
    expect(durationText(28_740)).toBe("7h 59m");
    expect(durationText(300)).toBe("5m");
  });
});
