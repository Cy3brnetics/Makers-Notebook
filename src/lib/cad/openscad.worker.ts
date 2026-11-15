// OpenSCAD 2025 (WASM, Manifold backend) in a worker (ADR 0005). Each render
// uses a fresh module instance: an Emscripten program's main runs once.
import { createOpenSCAD } from "openscad-wasm-prebuilt";

export interface RenderRequest {
  id: number;
  main: string;
  files: { path: string; data: string }[];
  args: string[];
  backend: "manifold" | "cgal";
}

export interface RenderResult {
  id: number;
  ok: boolean;
  stl: ArrayBuffer | null;
  log: string[];
  ms: number;
  exit: number | string;
}

function b64(data: string): Uint8Array {
  const s = atob(data);
  const out = new Uint8Array(s.length);
  for (let i = 0; i < s.length; i++) out[i] = s.charCodeAt(i);
  return out;
}

self.onmessage = async (e: MessageEvent<RenderRequest>) => {
  const req = e.data;
  const log: string[] = [];
  const t0 = performance.now();
  try {
    const scad = await createOpenSCAD({ noInitialRun: true, print: (s: string) => log.push(s), printErr: (s: string) => log.push(s) });
    const inst = scad.getInstance();
    const FS = inst.FS;
    const mkdirs = (dir: string) => {
      let cur = "";
      for (const part of dir.split("/").filter(Boolean)) {
        cur += "/" + part;
        try {
          FS.mkdir(cur);
        } catch {
          /* exists */
        }
      }
    };
    for (const f of req.files) {
      mkdirs(f.path.slice(0, f.path.lastIndexOf("/")));
      FS.writeFile(f.path, b64(f.data));
    }
    let exit: number | string;
    try {
      exit = inst.callMain([req.main, "-o", "/out.stl", `--backend=${req.backend}`, "--export-format=binstl", ...req.args]);
    } catch (err) {
      exit = String(err);
    }
    let stl: Uint8Array | null = null;
    try {
      stl = FS.readFile("/out.stl") as Uint8Array;
    } catch {
      stl = null;
    }
    const buf = stl ? (stl.slice().buffer as ArrayBuffer) : null;
    const res: RenderResult = { id: req.id, ok: exit === 0 && !!buf, stl: buf, log, ms: Math.round(performance.now() - t0), exit };
    (self as unknown as Worker).postMessage(res, buf ? [buf] : []);
  } catch (err) {
    (self as unknown as Worker).postMessage({ id: req.id, ok: false, stl: null, log: [...log, String(err)], ms: Math.round(performance.now() - t0), exit: String(err) });
  }
};
