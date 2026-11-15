import { describe, expect, it } from "vitest";
import { passed, selfTest } from "./graphics";

function fakeDoc(gl: unknown) {
  return { createElement: () => ({ width: 0, height: 0, getContext: () => gl }) } as unknown as Document;
}

describe("graphics self-test", () => {
  it("fails cleanly without WebGL2", () => {
    const r = selfTest(fakeDoc(null), {});
    expect(r.webgl2).toBe(false);
    expect(passed(r)).toBe(false);
    expect(r.error).toContain("no WebGL2");
  });
  it("passes when the clear colour reads back", () => {
    const gl = {
      COLOR_BUFFER_BIT: 1, RGBA: 2, UNSIGNED_BYTE: 3, RENDERER: 4,
      getExtension: () => null,
      getParameter: () => "FakeGPU",
      clearColor() {}, clear() {},
      readPixels: (_x: number, _y: number, _w: number, _h: number, _f: number, _t: number, px: Uint8Array) => px.set([51, 102, 153, 255]),
    };
    const r = selfTest(fakeDoc(gl), { gpu: {} });
    expect(passed(r)).toBe(true);
    expect(r.renderer).toBe("FakeGPU");
    expect(r.webgpu).toBe(true);
  });
  it("flags a broken read-back (blank-window drivers)", () => {
    const gl = { COLOR_BUFFER_BIT: 1, RGBA: 2, UNSIGNED_BYTE: 3, RENDERER: 4, getExtension: () => null, getParameter: () => "x", clearColor() {}, clear() {}, readPixels() {} };
    const r = selfTest(fakeDoc(gl), {});
    expect(r.webgl2 && !r.readback).toBe(true);
    expect(r.error).toContain("read back 0,0,0,0");
  });
});
