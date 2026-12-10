import { describe, expect, it } from "vitest";
import { fileVersionView, formatBytes } from "./fileversion";

const b64 = (bytes: number[] | Uint8Array) => btoa(String.fromCharCode(...bytes));
const utf8 = (s: string) => b64(new TextEncoder().encode(s));

describe("fileVersionView", () => {
  it("reports a file missing at the revision", () => {
    expect(fileVersionView({ exists: false, data: null })).toEqual({ kind: "missing" });
  });

  it("decodes UTF-8 text", () => {
    expect(fileVersionView({ exists: true, data: utf8("héllo\nwörld\n") })).toEqual({ kind: "text", text: "héllo\nwörld\n", size: 14, truncated: false });
  });

  it("treats an empty file as empty text", () => {
    expect(fileVersionView({ exists: true, data: "" })).toEqual({ kind: "text", text: "", size: 0, truncated: false });
  });

  it("flags NUL bytes as binary and gives the size", () => {
    expect(fileVersionView({ exists: true, data: b64([0x89, 0x50, 0x4e, 0x47, 0, 0, 0, 13]) })).toEqual({ kind: "binary", size: 8 });
  });

  it("flags invalid UTF-8 as binary", () => {
    expect(fileVersionView({ exists: true, data: b64([0x41, 0xff, 0xfe, 0x42]) })).toEqual({ kind: "binary", size: 4 });
  });

  it("truncates very large text and says so", () => {
    const v = fileVersionView({ exists: true, data: utf8("a".repeat(50)) }, 10);
    expect(v).toEqual({ kind: "text", text: "a".repeat(10), size: 50, truncated: true });
  });
});

describe("formatBytes", () => {
  it("uses binary units", () => {
    expect(formatBytes(0)).toBe("0 B");
    expect(formatBytes(1023)).toBe("1023 B");
    expect(formatBytes(1536)).toBe("1.5 KiB");
    expect(formatBytes(3 * 1024 * 1024)).toBe("3.0 MiB");
  });
});
