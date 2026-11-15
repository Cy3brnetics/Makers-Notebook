// Front end for the OpenSCAD worker: one render at a time; a newer render
// for the same column cancels its older one (the worker is restarted).
import type { RenderRequest, RenderResult } from "./openscad.worker";

export type { RenderResult };

export interface Diagnostic {
  severity: "error" | "warning";
  message: string;
  file: string | null;
  line: number | null;
}

let worker: Worker | null = null;
let seq = 0;

interface Job {
  id: number;
  key: string;
  req: Omit<RenderRequest, "id">;
  resolve: (r: RenderResult) => void;
}

let running: Job | null = null;
const queue: Job[] = [];

const cancelled = (id: number): RenderResult => ({ id, ok: false, stl: null, log: ["cancelled: superseded by a newer render"], ms: 0, exit: "cancelled" });

function spawn(): Worker {
  const w = new Worker(new URL("./openscad.worker.ts", import.meta.url), { type: "module" });
  w.onmessage = (e: MessageEvent<RenderResult>) => {
    if (running && e.data.id === running.id) {
      const j = running;
      running = null;
      j.resolve(e.data);
      pump();
    }
  };
  return w;
}

function pump(): void {
  if (running) return;
  const next = queue.shift();
  if (!next) return;
  running = next;
  worker ??= spawn();
  worker.postMessage({ ...next.req, id: next.id });
}

/**
 * Render on the shared worker. A new render cancels an older one with the
 * same `key` (one per 3D column: the latest edit wins), while renders for
 * other keys wait their turn instead of being cancelled.
 */
export function render(req: Omit<RenderRequest, "id">, key = "default"): Promise<RenderResult> {
  for (let i = queue.length - 1; i >= 0; i--) {
    if (queue[i].key === key) {
      const [old] = queue.splice(i, 1);
      old.resolve(cancelled(old.id));
    }
  }
  if (running?.key === key) {
    // Abandon the running render: restart the worker.
    worker?.terminate();
    worker = null;
    const j = running;
    running = null;
    j.resolve(cancelled(j.id));
  }
  return new Promise((resolve) => {
    queue.push({ id: ++seq, key, req, resolve });
    pump();
  });
}

/** OpenSCAD log lines -> diagnostics with file and line where given. */
export function diagnostics(log: string[]): Diagnostic[] {
  const out: Diagnostic[] = [];
  for (const l of log) {
    const m = /^(ERROR|WARNING|TRACE):\s*(.*)$/.exec(l.trim());
    if (!m || m[1] === "TRACE") continue;
    const loc = /in file ([^,]+), line (\d+)/.exec(m[2]);
    out.push({
      severity: m[1] === "ERROR" ? "error" : "warning",
      message: m[2].replace(/\s*in file [^,]+, line \d+\.?/, "").trim(),
      file: loc ? loc[1].trim() : null,
      line: loc ? Number(loc[2]) : null,
    });
  }
  return out;
}

/** Engine path (/project/x.scad) -> project-relative path, or null for libraries. */
export function projectPath(enginePath: string | null): string | null {
  if (!enginePath) return null;
  const p = enginePath.replace(/^"|"$/g, "");
  return p.startsWith("/project/") ? p.slice("/project/".length) : null;
}
