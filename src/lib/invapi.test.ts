import { describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
const { parseNfcUid } = await import("./invapi");

describe("parseNfcUid", () => {
  it("accepts 4, 7 and 10 byte ISO 14443 UIDs and 8 byte ISO 15693 UIDs", () => {
    expect(parseNfcUid("04a1b2c3")).toEqual({ uid: "04A1B2C3" });
    expect(parseNfcUid("04:A1:B2:C3:D4:E5:F6")).toEqual({ uid: "04A1B2C3D4E5F6" });
    expect(parseNfcUid("04 a1 b2 c3 d4 e5 f6 07 08 09")).toEqual({ uid: "04A1B2C3D4E5F6070809" });
    expect(parseNfcUid("E0-04-01-50-12-34-56-78")).toEqual({ uid: "E004015012345678" });
  });

  it("matches the backend's normalisation (upper case, no separators)", () => {
    expect(parseNfcUid("  de:ad:be:ef  ")).toEqual({ uid: "DEADBEEF" });
  });

  it("rejects non-hex characters", () => {
    expect(parseNfcUid("04G1B2C3")).toHaveProperty("error");
    expect(parseNfcUid("hello!")).toHaveProperty("error");
  });

  it("rejects odd digit counts and unusual lengths", () => {
    expect(parseNfcUid("04A1B2C")).toHaveProperty("error");
    expect(parseNfcUid("04A1B2")).toHaveProperty("error");
    expect(parseNfcUid("04A1B2C3D4")).toHaveProperty("error");
    expect(parseNfcUid("00".repeat(11))).toHaveProperty("error");
  });

  it("treats empty input as an error (clearing is a separate action)", () => {
    expect(parseNfcUid("")).toHaveProperty("error");
    expect(parseNfcUid(" : ")).toHaveProperty("error");
  });
});
