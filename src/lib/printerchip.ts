// Top-bar printer widget (Phase 10): one short line per configured printer,
// from the Phase 4 telemetry poller.
import type { PrinterStatus } from "./xferapi";

export interface Chip { text: string; tone: "idle" | "busy" | "ok" | "bad" | "off"; title: string; progress: number | null }

/** "1 h 05 m", "12 m", "40 s" */
export function duration(s: number): string {
  s = Math.max(0, Math.round(s));
  if (s < 60) return `${s} s`;
  const m = Math.floor(s / 60);
  if (m < 60) return `${m} m`;
  return `${Math.floor(m / 60)} h ${String(m % 60).padStart(2, "0")} m`;
}

/** Remaining time from elapsed print time and progress (0–1); null when it can't be told yet. */
export function eta(st: PrinterStatus): number | null {
  const p = st.progress, d = st.print_duration_s;
  if (p == null || d == null || p < 0.01 || p >= 1) return null;
  return (d * (1 - p)) / p;
}

const temp = (t: [number, number] | null) => (t ? `${Math.round(t[0])}°` : null);

export function chip(name: string, st: PrinterStatus): Chip {
  const pct = st.progress != null ? Math.round(st.progress * 100) : null;
  const temps = [temp(st.extruder), temp(st.bed)].filter(Boolean).join("/");
  const left = eta(st);
  const layer = st.layer != null ? `L${st.layer}${st.total_layers ? `/${st.total_layers}` : ""}` : null;
  const title = [name, st.state, st.file, layer, temps && `nozzle/bed ${temps}`, left != null && `${duration(left)} left`, st.message].filter(Boolean).join(" · ");
  switch (st.state) {
    case "printing":
    case "paused":
      return { text: [name, st.state === "paused" ? "paused" : null, pct != null ? `${pct}%` : null, left != null && st.state === "printing" ? duration(left) : null, temps || null].filter(Boolean).join(" · "), tone: st.state === "paused" ? "idle" : "busy", title, progress: st.progress };
    case "complete":
      return { text: `${name} · done`, tone: "ok", title, progress: 1 };
    case "error":
    case "cancelled":
      return { text: `${name} · ${st.state}`, tone: "bad", title, progress: null };
    case "standby":
      return { text: temps ? `${name} · ${temps}` : `${name} · idle`, tone: "idle", title, progress: null };
    default:
      return { text: `${name} · offline`, tone: "off", title, progress: null };
  }
}
