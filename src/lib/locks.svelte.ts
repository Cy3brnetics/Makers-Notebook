// Subversion / Perforce exclusive locks (Phase 13): who holds what, and which
// files must be locked before editing. Refreshed on project open, after lock
// changes and when the tree refreshes.
import { invoke } from "@tauri-apps/api/core";
import { errorText, toast } from "./state.svelte";

export interface LockRow { path: string; owner: string; mine: boolean; comment: string }

export const locks = $state<{ system: "svn" | "perforce" | null; by: Record<string, LockRow>; needs: string[]; broken: string[] }>({ system: null, by: {}, needs: [], broken: [] });

export async function refreshLocks(): Promise<void> {
  try {
    const r = await invoke<{ system: "svn" | "perforce" | null; locks: LockRow[]; needs_lock: string[]; broken?: string[] }>("vcs_locks");
    locks.system = r.system;
    locks.by = Object.fromEntries(r.locks.map((l) => [l.path, l]));
    locks.needs = r.needs_lock;
    // Subversion: a lock we held was broken or stolen at the server. Say so
    // once per path, since an edit made under it can no longer be committed.
    const broken = r.broken ?? [];
    const fresh = broken.filter((p) => !locks.broken.includes(p));
    locks.broken = broken;
    if (fresh.length) toast(`Your lock on ${fresh.join(", ")} was broken at the server. Release it (or run svn cleanup) and lock again.`, "error", 10000);
  } catch {
    locks.system = null;
    locks.by = {};
    locks.needs = [];
    locks.broken = [];
  }
}

export async function lockPaths(paths: string[], comment = ""): Promise<void> {
  try {
    await invoke("vcs_lock", { paths, comment });
    toast(`Locked ${paths.join(", ")}`, "ok");
  } catch (e) {
    toast(errorText(e), "error", 8000);
  }
  await refreshLocks();
}

export async function unlockPaths(paths: string[], force = false): Promise<void> {
  try {
    await invoke("vcs_unlock", { paths, force });
    toast(`Released ${paths.join(", ")}`, "ok");
  } catch (e) {
    toast(errorText(e), "error", 8000);
  }
  await refreshLocks();
}

/** What the UI should say about a file: free, needs a lock, yours, or someone else's. */
export function lockState(path: string): { kind: "none" | "needs" | "mine" | "other"; owner?: string } {
  const l = locks.by[path];
  if (l) return l.mine ? { kind: "mine" } : { kind: "other", owner: l.owner };
  return locks.needs.includes(path) ? { kind: "needs" } : { kind: "none" };
}
