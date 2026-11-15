// Typed wrappers for the logic analyzer commands (src-tauri/src/logic.rs).
import { invoke } from "@tauri-apps/api/core";

export interface ChannelEdges { name: string; initial: boolean; edges: number[]; truncated: boolean }
export interface Overview { samplerate: number; length: number; channels: ChannelEdges[] }
export interface Opened { id: number; path: string | null; overview: Overview }
export interface Ann { start: number; end: number; text: string; value: number | null; error: boolean }
export type Decoder =
  | { type: "uart"; ch: number; baud: number; bits: number; parity: "none" | "even" | "odd"; invert: boolean }
  | { type: "i2c"; sda: number; scl: number }
  | { type: "spi"; sck: number; mosi: number | null; miso: number | null; cs: number | null; cpol: boolean; cpha: boolean; bits: number; lsb_first: boolean }
  | { type: "can"; ch: number; bitrate: number };

export const logicApi = {
  open: (path: string, rate: number | null) => invoke<Opened>("logic_open", { path, rate }),
  demo: () => invoke<Opened>("logic_demo"),
  decode: (id: number, decoder: Decoder) => invoke<{ row: string; anns: Ann[] }[]>("logic_decode", { id, decoder }),
  exportCsv: (id: number, decoders: Decoder[], out: string) => invoke<string>("logic_export", { id, decoders, out }),
  scan: () => invoke<string[]>("logic_scan"),
  capture: (driver: string, samplerate: string, samples: number, channels: string | null) => invoke<Opened>("logic_capture", { driver, samplerate, samples, channels }),
};

/** Level of a channel at sample `i` from its edge list (binary search). */
export function levelAt(c: ChannelEdges, i: number): boolean {
  let lo = 0, hi = c.edges.length;
  while (lo < hi) {
    const m = (lo + hi) >> 1;
    if (c.edges[m] <= i) lo = m + 1;
    else hi = m;
  }
  return lo % 2 === 0 ? c.initial : !c.initial;
}

/** Index of the first edge at or after sample `i`. */
export function firstEdge(edges: number[], i: number): number {
  let lo = 0, hi = edges.length;
  while (lo < hi) {
    const m = (lo + hi) >> 1;
    if (edges[m] < i) lo = m + 1;
    else hi = m;
  }
  return lo;
}

/** "12.5 µs", "3.2 ms", "1.05 s" */
export function fmtTime(s: number): string {
  const a = Math.abs(s);
  if (a === 0) return "0 s";
  if (a < 1e-6) return `${+(s * 1e9).toPrecision(4)} ns`;
  if (a < 1e-3) return `${+(s * 1e6).toPrecision(4)} µs`;
  if (a < 1) return `${+(s * 1e3).toPrecision(4)} ms`;
  return `${+s.toPrecision(4)} s`;
}

export function describe(d: Decoder, names: string[]): string {
  const n = (i: number | null) => (i == null ? "–" : (names[i] ?? `#${i}`));
  switch (d.type) {
    case "uart": return `UART ${d.baud} baud on ${n(d.ch)}`;
    case "i2c": return `I2C SDA ${n(d.sda)} SCL ${n(d.scl)}`;
    case "spi": return `SPI mode ${(+d.cpol << 1) | +d.cpha} SCK ${n(d.sck)}`;
    case "can": return `CAN ${d.bitrate / 1000} kbit/s on ${n(d.ch)}`;
  }
}
