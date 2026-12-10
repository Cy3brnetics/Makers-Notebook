// Typed wrappers for the SCPI instrument commands (src-tauri/src/scpi.rs).
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

export type Transport = { type: "tcp"; addr: string } | { type: "serial"; port: string; baud: number } | { type: "usbtmc"; path: string };
export interface ScpiProfile { id: string; name: string; kind: "psu" | "dmm" | "load" | "scope"; channels: number; about: string; baud: number | null; cmd: Record<string, string>; source: string }
export interface Connected { id: number; idn: string; profile: ScpiProfile | null; transport: string }
/** An instrument connection the backend holds open (`scpi_list`); `profile` is the profile id. */
export interface OpenInstrument { id: number; idn: string; transport: string; profile: string | null }
export interface Plan { channel: number; start: number; stop: number; step: number; dwell_ms: number; limit: number | null; ceiling: number }
export interface SweepPoint { ms: number; set: number; volts: number | null; amps: number | null }

export const scpiApi = {
  profiles: () => invoke<{ profiles: ScpiProfile[]; problems: string[] }>("scpi_profiles"),
  connect: (transport: Transport, profileId: string | null) => invoke<Connected>("scpi_connect", { transport, profileId }),
  setProfile: (id: number, profileId: string) => invoke<ScpiProfile>("scpi_set_profile", { id, profileId }),
  disconnect: (id: number) => invoke<void>("scpi_disconnect", { id }),
  list: () => invoke<OpenInstrument[]>("scpi_list"),
  console: (id: number, line: string) => invoke<string | null>("scpi_console", { id, line }),
  measure: (id: number, channel: number, fn: string | null) => invoke<Record<string, number>>("scpi_measure", { id, channel, function: fn }),
  /** `confirmed` must reflect a person's explicit OK in the UI. */
  set: (id: number, channel: number, action: "set_voltage" | "set_current" | "output_on" | "output_off", value: number | null, confirmed: boolean) => invoke<void>("scpi_set", { id, channel, action, value, confirmed }),
  sweep: (id: number, plan: Plan, confirmed: boolean) => invoke<string>("scpi_sweep", { id, plan, confirmed }),
  sweepStop: (id: number) => invoke<void>("scpi_sweep_stop", { id }),
};

export const onSweepPoint = (f: (id: number, p: SweepPoint) => void): Promise<UnlistenFn> => listen<{ id: number; point: SweepPoint }>("scpi://point", (e) => f(e.payload.id, e.payload.point));
export const onSweepDone = (f: (id: number, ok: boolean, error: string | null, log: string) => void): Promise<UnlistenFn> =>
  listen<{ id: number; ok: boolean; error: string | null; log: string }>("scpi://done", (e) => f(e.payload.id, e.payload.ok, e.payload.error, e.payload.log));

/** Parse "host[:port]", a serial port name or a /dev/usbtmcN path into a transport. */
export function guessTransport(addr: string, baud: number): Transport | null {
  const a = addr.trim();
  if (!a) return null;
  if (/^\/dev\/usbtmc\d+$/.test(a)) return { type: "usbtmc", path: a };
  if (/^(\/dev\/tty|COM\d+$)/i.test(a)) return { type: "serial", port: a, baud };
  return { type: "tcp", addr: a };
}

export interface Wave { channel: number; points: number; dt: number; t0: number; min: number; max: number; mean: number; trace: [number, number][] }
export interface BatSample { s: number; volts: number; amps: number; mah: number; wh: number }
export type BatteryJob =
  | { kind: "discharge"; channel: number; mode: "cc" | "cp" | "cr"; setpoint: number; cutoff_v: number; max_s: number; sample_ms: number; max_current: number }
  | { kind: "charge"; channel: number; cv_volts: number; cc_amps: number; term_amps: number; max_s: number; sample_ms: number }
  | { kind: "resistance"; channel: number; i1: number; i2: number; settle_ms: number; max_current: number };

export const scopeApi = {
  wave: (id: number, channel: number, save: string | null) => invoke<Wave>("scpi_wave", { id, channel, save }),
  battery: (id: number, job: BatteryJob, cell: string, confirmed: boolean) => invoke<string>("scpi_battery", { id, job, cell, confirmed }),
};

export const onBattery = (f: (id: number, s: BatSample) => void): Promise<UnlistenFn> => listen<{ id: number; sample: BatSample }>("scpi://battery", (e) => f(e.payload.id, e.payload.sample));
export const onBatteryDone = (f: (id: number, result: Record<string, unknown> | null, error: string | null, log: string) => void): Promise<UnlistenFn> =>
  listen<{ id: number; result: Record<string, unknown> | null; error: string | null; log: string }>("scpi://battery-done", (e) => f(e.payload.id, e.payload.result, e.payload.error, e.payload.log));

/** Rows of logs/battery-cells.csv for one cell: [test number, mAh]. */
export function sohSeries(csv: string, cell: string): [number, number][] {
  const rows = csv.trim().split("\n").slice(1).map((l) => l.split(","));
  return rows.filter((r) => r[1] === cell && r[8] === "cutoff").map((r, i) => [i + 1, Number(r[5])] as [number, number]).filter((p) => Number.isFinite(p[1]));
}
