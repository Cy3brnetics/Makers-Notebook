// Bus topics the webview publishes for flows (`emit_ui_event`) and the UI
// activity signal behind `on_app_idle_timeout`. Payload shapes: docs/flows.md.
import { invoke } from "@tauri-apps/api/core";

/** `on_desktop_switch`: which desktop (1-based, as in Ctrl+K 1…9) and its project. */
export function desktopSwitchPayload(from: number, to: number, project: string | null): Record<string, unknown> {
  return { from: from + 1, to: to + 1, project, parsed_json: { from: from + 1, to: to + 1, project } };
}

/** `on_cad_recompile`: a render finished (WASM worker or native OpenSCAD). */
export function cadRecompilePayload(file: string, ok: boolean, ms: number, engine: string, triangles: number, error: string | null): Record<string, unknown> {
  return { file, ok, ms, engine, triangles, error };
}

/** At most one report per `everyMs` (the backend only needs a coarse timestamp). */
export function throttle(everyMs: number, now: () => number = Date.now): () => boolean {
  let last = -Infinity;
  return () => {
    const t = now();
    if (t - last < everyMs) return false;
    last = t;
    return true;
  };
}

/** Report keyboard, pointer and wheel input to the flows idle timer. Returns a stop function. */
export function startActivityReport(everyMs = 20_000): () => void {
  const due = throttle(everyMs);
  const on = () => {
    if (due()) void invoke("flow_activity").catch(() => undefined);
  };
  const opts = { capture: true, passive: true } as const;
  const kinds = ["keydown", "pointerdown", "wheel"] as const;
  for (const k of kinds) window.addEventListener(k, on, opts);
  on();
  return () => {
    for (const k of kinds) window.removeEventListener(k, on, opts);
  };
}
