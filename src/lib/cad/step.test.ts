import { describe, expect, it } from "vitest";
import boxStep from "../../../tests/fixtures/box-10x20x30.step?raw";
import { occtToPositions, STEP_MAX_BYTES, stepSizeError, type OcctResult } from "./step";

describe("occtToPositions", () => {
  it("expands indexed meshes into a triangle soup", () => {
    const r: OcctResult = {
      success: true,
      meshes: [
        { attributes: { position: { array: [0, 0, 0, 1, 0, 0, 0, 1, 0, 1, 1, 0] } }, index: { array: [0, 1, 2, 2, 1, 3] } },
        { attributes: { position: { array: [5, 5, 5, 6, 5, 5, 5, 6, 5] } }, index: { array: [0, 1, 2] } },
      ],
    };
    const p = occtToPositions(r);
    expect(p.length).toBe(27);
    expect(Array.from(p.slice(0, 9))).toEqual([0, 0, 0, 1, 0, 0, 0, 1, 0]);
    expect(Array.from(p.slice(18, 27))).toEqual([5, 5, 5, 6, 5, 5, 5, 6, 5]);
  });
  it("rejects failed or empty results", () => {
    expect(() => occtToPositions({ success: false })).toThrow(/could not read/);
    expect(() => occtToPositions({ success: true, meshes: [{ attributes: { position: { array: [] } }, index: { array: [] } }] })).toThrow(/no triangulable/);
  });
});

describe("stepSizeError", () => {
  it("gates at the limit", () => {
    expect(stepSizeError(STEP_MAX_BYTES)).toBeNull();
    expect(stepSizeError(STEP_MAX_BYTES + 1)).toMatch(/limited to 64\.0 MiB/);
  });
});

describe("real OpenCASCADE import", () => {
  it("tessellates the box fixture", async () => {
    const { default: init } = await import("occt-import-js");
    const occt = (await (init as unknown as () => Promise<{ ReadStepFile(b: Uint8Array, p: null): OcctResult }>)());
    const p = occtToPositions(occt.ReadStepFile(new TextEncoder().encode(boxStep), null));
    expect(p.length / 9).toBe(12);
    const min = [Infinity, Infinity, Infinity];
    const max = [-Infinity, -Infinity, -Infinity];
    for (let i = 0; i < p.length; i++) {
      min[i % 3] = Math.min(min[i % 3], p[i]);
      max[i % 3] = Math.max(max[i % 3], p[i]);
    }
    expect(max.map((v, k) => v - min[k])).toEqual([10, 20, 30]);
  });
});
