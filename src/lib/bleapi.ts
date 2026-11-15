// Typed wrappers for the Bluetooth LE bench-device commands (src-tauri/src/ble.rs).
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

export interface BleDevice { id: string; name: string | null; rssi: number | null; services: string[]; driver: string | null }
export interface BleChar { service: string; uuid: string; properties: string[] }
export interface BleDriver { id: string; name: string; source: string; notify: string }
export interface Reading { name: string; text: string; value: number | null; unit: string; base_unit: string; base_value: number | null; acdc: string; function: string; overload: boolean; flags: string[] }
export interface BleData { session: number; ms: number; raw: string; readings: Reading[] }

export const bleApi = {
  drivers: () => invoke<{ drivers: BleDriver[]; problems: string[] }>("ble_drivers"),
  scan: (seconds?: number) => invoke<BleDevice[]>("ble_scan", { seconds: seconds ?? null }),
  connect: (id: string) => invoke<{ session: number; device: BleDevice; characteristics: BleChar[] }>("ble_connect", { id }),
  read: (session: number, uuid: string) => invoke<string>("ble_read", { session, uuid }),
  stream: (session: number, uuid: string, driverId: string | null) => invoke<void>("ble_stream", { session, uuid, driverId }),
  log: (session: number, enable: boolean, path: string | null) => invoke<string | null>("ble_log", { session, enable, path }),
  stop: (session: number) => invoke<void>("ble_stop", { session }),
  disconnect: (session: number) => invoke<void>("ble_disconnect", { session }),
};

export const onBleData = (f: (d: BleData) => void): Promise<UnlistenFn> => listen<BleData>("ble://data", (e) => f(e.payload));
export const onBleClosed = (f: (session: number, error: string | null) => void): Promise<UnlistenFn> =>
  listen<{ session: number; error: string | null }>("ble://closed", (e) => f(e.payload.session, e.payload.error));

/** Running min / max / mean of a reading's base value; resets when the unit or mode changes. */
export class Stats {
  key = "";
  n = 0;
  min = Infinity;
  max = -Infinity;
  sum = 0;

  add(r: Reading): boolean {
    const key = `${r.base_unit}|${r.acdc}|${r.function}`;
    let reset = false;
    if (key !== this.key) {
      this.reset();
      this.key = key;
      reset = true;
    }
    if (r.base_value != null && Number.isFinite(r.base_value)) {
      this.n++;
      this.min = Math.min(this.min, r.base_value);
      this.max = Math.max(this.max, r.base_value);
      this.sum += r.base_value;
    }
    return reset;
  }

  reset(): void {
    this.key = "";
    this.n = 0;
    this.min = Infinity;
    this.max = -Infinity;
    this.sum = 0;
  }

  get mean(): number | null {
    return this.n ? this.sum / this.n : null;
  }
}

/** Format a base-unit value with an engineering prefix: 0.0123 V → "12.30 mV". */
export function eng(v: number | null, unit: string): string {
  if (v == null || !Number.isFinite(v)) return "–";
  if (!["V", "A", "Ω", "F", "Hz"].includes(unit)) return `${+v.toPrecision(5)} ${unit}`.trim();
  const a = Math.abs(v);
  const [f, p] = a === 0 ? [1, ""] : a >= 1e6 ? [1e-6, "M"] : a >= 1e3 ? [1e-3, "k"] : a >= 1 ? [1, ""] : a >= 1e-3 ? [1e3, "m"] : a >= 1e-6 ? [1e6, "µ"] : [1e9, "n"];
  const num = a === 0 ? "0" : (v * f).toFixed(3).replace(/\.?0+$/, "");
  return `${num} ${p}${unit}`;
}
