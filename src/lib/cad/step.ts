// STEP (.step/.stp) import via a lazily loaded OpenCASCADE WASM build
// (occt-import-js, LGPL-2.1). The engine lives in step.worker.ts and is only
// fetched when a STEP file is opened, so it never touches the main bundle.

/** Files above this are refused: OCCT tessellation memory scales well past file size. */
export const STEP_MAX_BYTES = 64 * 1024 * 1024;

/** The slice of occt-import-js's result that the conversion needs. */
export interface OcctResult {
  success: boolean;
  meshes?: { attributes: { position: { array: ArrayLike<number> } }; index: { array: ArrayLike<number> } }[];
}

export function stepSizeError(bytes: number): string | null {
  if (bytes <= STEP_MAX_BYTES) return null;
  const mib = (n: number) => (n / 1024 / 1024).toFixed(1);
  return `STEP file is ${mib(bytes)} MiB; the in-app STEP engine is limited to ${mib(STEP_MAX_BYTES)} MiB. Export an STL or 3MF from your CAD tool instead.`;
}

/** Indexed OCCT meshes -> flat triangle soup (9 floats per triangle). */
export function occtToPositions(result: OcctResult): Float32Array {
  if (!result.success || !result.meshes?.length) throw new Error("The STEP engine could not read any solids from this file.");
  let tris = 0;
  for (const m of result.meshes) tris += Math.floor(m.index.array.length / 3);
  if (tris === 0) throw new Error("The STEP file contains no triangulable surfaces.");
  const out = new Float32Array(tris * 9);
  let o = 0;
  for (const m of result.meshes) {
    const pos = m.attributes.position.array;
    const idx = m.index.array;
    const n = Math.floor(idx.length / 3) * 3;
    for (let i = 0; i < n; i++) {
      const v = idx[i] * 3;
      out[o++] = pos[v];
      out[o++] = pos[v + 1];
      out[o++] = pos[v + 2];
    }
  }
  return out;
}

export interface StepRequest { id: number; bytes: ArrayBuffer }
export interface StepResult { id: number; ok: boolean; positions: Float32Array | null; error: string | null; ms: number }

/** Tessellate STEP bytes in a fresh worker (terminated afterwards to free the WASM heap). */
export function parseStep(bytes: ArrayBuffer): Promise<Float32Array> {
  const tooBig = stepSizeError(bytes.byteLength);
  if (tooBig) return Promise.reject(new Error(tooBig));
  const worker = new Worker(new URL("./step.worker.ts", import.meta.url), { type: "module" });
  return new Promise((resolve, reject) => {
    worker.onmessage = (e: MessageEvent<StepResult>) => {
      worker.terminate();
      if (e.data.ok && e.data.positions) resolve(e.data.positions);
      else reject(new Error(e.data.error ?? "STEP import failed"));
    };
    worker.onerror = (e) => {
      worker.terminate();
      reject(new Error(e.message || "The STEP engine failed to start"));
    };
    const req: StepRequest = { id: 1, bytes };
    worker.postMessage(req, [bytes]);
  });
}
