// Subversion / Perforce exclusive locks (Phase 13): who holds what, and which
// files must be locked before editing. Refreshed on project open, after lock
// changes and when the tree refreshes.
import { invoke } from "@tauri-apps/api/core";
import { errorText, toast } from "./state.svelte";

export interface LockRow { path: string; owner: string; mine: boolean; comment: string }

export const locks = $state<{ system: "svn" | "perforce" | null; by: Record<string, LockRow>; needs: string[] }>({ system: null, by: {}, needs: [] });

export async function refreshLocks(): Promise<void> {
  try {
    const r = await invoke<{ system: "svn" | "perforce" | null; locks: LockRow[]; needs_lock: string[] }>("vcs_locks");
    locks.system = r.system;
    locks.by = Object.fromEntries(r.locks.map((l) => [l.path, l]));
    locks.needs = r.needs_lock;
  } catch {
    locks.system = null;
    locks.by = {};
    locks.needs = [];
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
