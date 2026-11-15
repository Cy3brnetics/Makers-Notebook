// OpenCASCADE (occt-import-js) in a worker. Imported dynamically so the
// ~7.5 MB WASM and its loader are only fetched when a STEP file is opened.
import type { OcctResult, StepRequest, StepResult } from "./step";
import { occtToPositions } from "./step";

interface Occt {
  ReadStepFile(content: Uint8Array, params: null): OcctResult;
}

self.onmessage = async (e: MessageEvent<StepRequest>) => {
  const t0 = performance.now();
  const { id, bytes } = e.data;
  try {
    const [{ default: init }, { default: wasmUrl }] = await Promise.all([
      import("occt-import-js"),
      import("occt-import-js/dist/occt-import-js.wasm?url"),
    ]);
    const occt = (await (init as unknown as (o: { locateFile: () => string }) => Promise<Occt>)({ locateFile: () => wasmUrl })) as Occt;
    const positions = occtToPositions(occt.ReadStepFile(new Uint8Array(bytes), null));
    const res: StepResult = { id, ok: true, positions, error: null, ms: performance.now() - t0 };
    (self as unknown as Worker).postMessage(res, [positions.buffer]);
  } catch (err) {
    const res: StepResult = { id, ok: false, positions: null, error: err instanceof Error ? err.message : String(err), ms: performance.now() - t0 };
    (self as unknown as Worker).postMessage(res);
  }
};
