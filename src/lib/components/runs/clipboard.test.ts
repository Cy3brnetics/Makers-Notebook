import { describe, expect, it } from "vitest";
import { copyText } from "./clipboard";

describe("copyText", () => {
  it("says whether the clipboard took the text", async () => {
    let got = "";
    expect(await copyText("hi", { writeText: async (t: string) => void (got = t) })).toBe(true);
    expect(got).toBe("hi");
    expect(await copyText("hi", { writeText: async () => Promise.reject(new Error("denied")) })).toBe(false);
    expect(await copyText("hi", undefined)).toBe(false);
  });
});
