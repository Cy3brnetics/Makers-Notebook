// Manual / AI tags for files (✋ / 🤖), from signed provenance: the origin of
// each file's last change. Shown in the file tree when turned on (tree menu).
import { provApi, type Origin } from "./provapi";

const KEY = "mn.tree.origins";

function readShow(): boolean {
  try {
    return globalThis.localStorage?.getItem(KEY) === "1";
  } catch {
    return false;
  }
}

export const origins = $state<{ show: boolean; map: Record<string, Origin | null> }>({ show: readShow(), map: {} });

export function setShowOrigins(on: boolean): void {
  origins.show = on;
  try {
    globalThis.localStorage?.setItem(KEY, on ? "1" : "0");
  } catch {
    /* private window */
  }
  if (!on) origins.map = {};
}

let queue = new Set<string>();
let timer: ReturnType<typeof setTimeout> | undefined;

/** Ask for a file's origin (batched; one backend call per 150 ms). */
export function wantOrigin(path: string, fetcher: (paths: string[]) => Promise<{ path: string; last: Origin | null }[]> = (p) => provApi.origins(p)): void {
  if (!origins.show || path in origins.map || queue.has(path)) return;
  queue.add(path);
  clearTimeout(timer);
  timer = setTimeout(() => {
    const batch = [...queue];
    queue = new Set();
    void fetcher(batch).then(
      (rows) => {
        for (const p of batch) origins.map[p] = rows.find((r) => r.path === p)?.last ?? null;
      },
      () => {
        for (const p of batch) origins.map[p] = null;
      },
    );
  }, 150);
}

/** Forget cached origins (after saves and agent runs). */
export function clearOrigins(paths?: string[]): void {
  if (!paths) origins.map = {};
  else for (const p of paths) delete origins.map[p];
}
