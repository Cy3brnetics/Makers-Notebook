import { describe, expect, it } from "vitest";
import { exportPlan, frameName, frameTimes, pickRecorder } from "./export";

describe("animation export", () => {
  it("prefers WebM through MediaRecorder when the engine has it", () => {
    expect(pickRecorder({ hasRecorder: true, hasCapture: true, isTypeSupported: (m) => m.startsWith("video/webm;codecs=vp9") })).toEqual({ kind: "webm", mime: "video/webm;codecs=vp9" });
    expect(pickRecorder({ hasRecorder: true, hasCapture: true, isTypeSupported: (m) => m === "video/webm" })).toEqual({ kind: "webm", mime: "video/webm" });
    expect(pickRecorder({ hasRecorder: true, hasCapture: true, isTypeSupported: (m) => m === "video/mp4" })).toEqual({ kind: "mp4", mime: "video/mp4" });
  });

  it("falls back to a PNG sequence", () => {
    expect(pickRecorder({ hasRecorder: false, hasCapture: true, isTypeSupported: () => true }).kind).toBe("png");
    expect(pickRecorder({ hasRecorder: true, hasCapture: false, isTypeSupported: () => true }).kind).toBe("png");
    expect(pickRecorder({ hasRecorder: true, hasCapture: true, isTypeSupported: () => false }).kind).toBe("png");
  });

  it("names frames and the renders folder deterministically", () => {
    expect(frameName(7)).toBe("frame_00007.png");
    expect(frameTimes(1, 4)).toEqual([0, 0.25, 0.5, 0.75]);
    expect(exportPlan("cad/robot arm.design.json", "2026-11-20T10:11:12Z")).toEqual({ dir: "renders/robot-arm-20261120-101112", base: "robot-arm" });
  });
});
