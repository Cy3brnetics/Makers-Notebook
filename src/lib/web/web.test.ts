import { describe, expect, it } from "vitest";
import { LineFramer, cp2110Config, lineCoding, parsePlotLine, cdcInterfaces } from "./serial";
import { encodeText, fileView, lineEnding, scanUnicode } from "./fileview";
import { checkRel } from "./local";

describe("serial helpers", () => {
  it("parses plotter lines like mn-serial", () => {
    expect(parsePlotLine("temp:21.5,hum:40")).toEqual([{ label: "temp", value: 21.5 }, { label: "hum", value: 40 }]);
    expect(parsePlotLine("1 2\t3")).toHaveLength(3);
    expect(parsePlotLine("hello 1")).toEqual([]);
    expect(parsePlotLine("0x10")).toEqual([]);
    expect(parsePlotLine("")).toEqual([]);
  });
  it("frames lines across chunks and strips CR", () => {
    const f = new LineFramer();
    const e = new TextEncoder();
    expect(f.push(e.encode("ab"))).toEqual([]);
    expect(f.push(e.encode("c\r\nde\n"))).toEqual(["abc", "de"]);
  });
  it("builds CDC line coding and CP2110 config", () => {
    expect([...lineCoding(115200)]).toEqual([0x00, 0xc2, 0x01, 0x00, 0, 0, 8]);
    expect([...cp2110Config(9600)]).toEqual([0, 0, 0x25, 0x80, 0, 0, 3, 0]);
  });
  it("finds the CDC data interface", () => {
    const dev = { configuration: { interfaces: [
      { interfaceNumber: 0, alternates: [{ interfaceClass: 2, endpoints: [] }] },
      { interfaceNumber: 1, alternates: [{ interfaceClass: 10, endpoints: [{ endpointNumber: 3, direction: "in", type: "bulk", packetSize: 64 }, { endpointNumber: 4, direction: "out", type: "bulk", packetSize: 64 }] }] },
    ] } };
    expect(cdcInterfaces(dev)).toEqual({ comm: 0, data: 1, epIn: 3, epOut: 4, packet: 64 });
    expect(cdcInterfaces({ configuration: { interfaces: [] } })).toBeNull();
  });
});

describe("browser file view", () => {
  it("detects text, line endings, BOM and binary", () => {
    const e = new TextEncoder();
    const v = fileView("a.txt", e.encode("one\r\ntwo\r\n"));
    expect(v.line_ending).toBe("crlf");
    expect(v.text).toBe("one\ntwo\n");
    expect(fileView("b.txt", new Uint8Array([0xef, 0xbb, 0xbf, 0x41])).encoding).toBe("utf-8-bom");
    expect(fileView("c.png", new Uint8Array([0x89, 0x50, 0x4e, 0x47, 0, 1])).kind).toBe("Png");
    expect(fileView("d.bin", new Uint8Array([0xff, 0xfe, 0xfd, 0x00, 0x80])).text).toBeNull();
    expect(fileView("n.md", e.encode("-----BEGIN MAKER ENCRYPTED NOTE-----\nx")).kind).toBe("EncryptedNote");
  });
  it("flags Trojan Source characters and round-trips encodings", () => {
    expect(scanUnicode("a‮b")[0]).toMatchObject({ threat: "BidiControl", codepoint: "U+202E", line: 1, column: 2 });
    expect(lineEnding("a\nb\r\n")).toBe("mixed");
    expect([...encodeText("a\nb", "utf-8-bom", "crlf")]).toEqual([0xef, 0xbb, 0xbf, 0x61, 0x0d, 0x0a, 0x62]);
    expect(() => encodeText("x", "latin-1", "lf")).toThrow();
  });
  it("refuses paths outside the project", () => {
    expect(checkRel("notes/a.md")).toEqual(["notes", "a.md"]);
    for (const bad of ["../x", "/etc", "a/../b", "a\\b"]) expect(() => checkRel(bad)).toThrow();
  });
});
