// Typed wrappers for the circuit commands (crate mn-circuit, module `api`;
// registration table in docs/circuits.md). Paths are project-relative.
import { Channel, invoke } from "@tauri-apps/api/core";
import type { ApplyReport, Bundle, CatalogEntry, Op, Origin, RouteProgress, RouteReport } from "./types";

export const circuitApi = {
  catalog: () => invoke<CatalogEntry[]>("circuit_catalog"),
  create: (path: string, name: string) => invoke<Bundle>("circuit_create", { path, name }),
  load: (path: string) => invoke<Bundle>("circuit_load", { path }),
  /** Locked load → apply → save. The backend stamps `actor` (the person at the keyboard) on what the ops create. */
  apply: (path: string, ops: Op[], actor: Origin) => invoke<{ bundle: Bundle; report: ApplyReport }>("circuit_apply", { path, ops, actor }),
  /** Replace the file (undo); the backend keeps origins as they are in `json`. */
  restore: (path: string, json: string) => invoke<Bundle>("circuit_restore", { path, json }),
  autoroute: (path: string, passes: number | null, onProgress: (p: RouteProgress) => void) => {
    const ch = new Channel<RouteProgress>();
    ch.onmessage = onProgress;
    return invoke<{ bundle: Bundle; report: RouteReport }>("circuit_autoroute", { path, passes, onProgress: ch });
  },
  cancelRoute: (path: string) => invoke<void>("circuit_cancel_route", { path }),
  exportFiles: (path: string, kind: string, outDir: string | null = null) => invoke<string[]>("circuit_export", { path, kind, outDir }),
  importNetlist: (netPath: string, out: string) => invoke<Bundle>("circuit_import_netlist", { netPath, out }),
  opsSchema: () => invoke<unknown>("circuit_ops_schema"),
  summary: (path: string) => invoke<string>("circuit_summary", { path }),
};

/** The person using the app. */
export function me(who = "you"): Origin {
  return { kind: "manual", who };
}
