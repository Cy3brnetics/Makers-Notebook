// Animation export choices: WebM (or MP4) through MediaRecorder when the
// engine has it, otherwise a PNG sequence. WebKitGTK's MediaRecorder support
// depends on the build (GStreamer plugins), so it is detected, not assumed.

export interface RecorderEnv {
  hasRecorder: boolean;
  hasCapture: boolean;
  isTypeSupported: (mime: string) => boolean;
}

export type RecorderPick = { kind: "webm" | "mp4"; mime: string } | { kind: "png"; mime: "image/png" };

const CANDIDATES: { kind: "webm" | "mp4"; mime: string }[] = [
  { kind: "webm", mime: "video/webm;codecs=vp9" },
  { kind: "webm", mime: "video/webm;codecs=vp8" },
  { kind: "webm", mime: "video/webm" },
  { kind: "mp4", mime: "video/mp4" },
];

export function pickRecorder(env: RecorderEnv): RecorderPick {
  if (env.hasRecorder && env.hasCapture) {
    for (const c of CANDIDATES) {
      try {
        if (env.isTypeSupported(c.mime)) return c;
      } catch {
        /* some engines throw for unknown types */
      }
    }
  }
  return { kind: "png", mime: "image/png" };
}

/** What this engine offers (in the app). */
export function recorderEnv(canvas: HTMLCanvasElement | null): RecorderEnv {
  const MR = (globalThis as { MediaRecorder?: { isTypeSupported?: (m: string) => boolean } }).MediaRecorder;
  return {
    hasRecorder: !!MR,
    hasCapture: !!canvas && typeof (canvas as HTMLCanvasElement & { captureStream?: unknown }).captureStream === "function",
    isTypeSupported: (m) => !!MR?.isTypeSupported?.(m),
  };
}

export const frameName = (i: number): string => `frame_${String(i).padStart(5, "0")}.png`;

/** Sample times for `duration` seconds at `fps` (end exclusive, so a loop has no doubled frame). */
export function frameTimes(duration: number, fps: number): number[] {
  const n = Math.max(1, Math.round(duration * fps));
  return Array.from({ length: n }, (_, i) => i / fps);
}

/** `renders/<design>-<yyyymmdd-hhmmss>` under the project. */
export function exportPlan(designPath: string, isoNow: string): { dir: string; base: string } {
  const file = designPath.split("/").pop() ?? designPath;
  const base =
    file
      .replace(/\.design\.json$/i, "")
      .toLowerCase()
      .replace(/[^a-z0-9]+/g, "-")
      .replace(/^-|-$/g, "") || "design";
  const stamp = isoNow.replace(/[-:]/g, "").replace("T", "-").slice(0, 15);
  return { dir: `renders/${base}-${stamp}`, base };
}
