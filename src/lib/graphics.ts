// First-run graphics self-test (§2.5 R2): can the webview make a WebGL2
// context, draw, and read the pixel back? Is WebGPU present? The result is
// stored by the backend, and a failure offers WebKitGTK's safe rendering.
import { invoke } from "@tauri-apps/api/core";

export interface GfxResult {
  webgl2: boolean;
  readback: boolean;
  renderer: string | null;
  webgpu: boolean;
  isolated: boolean;
  /** SharedArrayBuffer exposed (needed by threaded WASM builds). */
  sab: boolean;
  error: string | null;
  ts: number;
}

/** `doc` is injectable for tests. */
export function selfTest(doc: Pick<Document, "createElement"> = document, nav: unknown = globalThis.navigator): GfxResult {
  const r: GfxResult = { webgl2: false, readback: false, renderer: null, webgpu: !!(nav as { gpu?: unknown } | undefined)?.gpu, isolated: !!globalThis.crossOriginIsolated, sab: typeof SharedArrayBuffer === "function", error: null, ts: Date.now() };
  try {
    const c = doc.createElement("canvas") as HTMLCanvasElement;
    c.width = c.height = 4;
    const gl = c.getContext("webgl2", { preserveDrawingBuffer: true }) as WebGL2RenderingContext | null;
    if (!gl) {
      r.error = "no WebGL2 context";
      return r;
    }
    r.webgl2 = true;
    const dbg = gl.getExtension("WEBGL_debug_renderer_info");
    r.renderer = dbg ? String(gl.getParameter(dbg.UNMASKED_RENDERER_WEBGL)) : String(gl.getParameter(gl.RENDERER));
    gl.clearColor(0.2, 0.4, 0.6, 1);
    gl.clear(gl.COLOR_BUFFER_BIT);
    const px = new Uint8Array(4);
    gl.readPixels(1, 1, 1, 1, gl.RGBA, gl.UNSIGNED_BYTE, px);
    r.readback = Math.abs(px[0] - 51) <= 2 && Math.abs(px[1] - 102) <= 2 && Math.abs(px[2] - 153) <= 2;
    if (!r.readback) r.error = `read back ${Array.from(px).join(",")} instead of 51,102,153`;
  } catch (e) {
    r.error = String(e);
  }
  return r;
}

export const passed = (r: GfxResult): boolean => r.webgl2 && r.readback;

export interface GfxStatus { active: boolean; prefs: { safe: boolean | null; last_test: GfxResult | null }; nvidia_wayland: boolean }

export const gfxApi = {
  status: () => invoke<GfxStatus>("graphics_status"),
  saveTest: (test: GfxResult) => invoke<void>("graphics_set", { test }),
  setSafe: (mode: "auto" | "on" | "off") => invoke<void>("graphics_set", { safe: mode }),
};
