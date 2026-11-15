// Protocol reverse-engineering helpers for captured BLE packets: framing
// (fixed length, sync header), per-byte variability, and a checksum cracker
// that tries common algorithms against every candidate byte position.

export function parseHex(s: string): number[] {
  return (s.match(/[0-9a-fA-F]{2}/g) ?? []).map((h) => parseInt(h, 16));
}

export interface Framing {
  /** Most common packet length and how many packets have it. */
  length: number | null;
  share: number;
  /** Leading bytes identical in (nearly) every packet. */
  header: number[];
}

export function framing(pkts: number[][]): Framing {
  if (!pkts.length) return { length: null, share: 0, header: [] };
  const counts = new Map<number, number>();
  for (const p of pkts) counts.set(p.length, (counts.get(p.length) ?? 0) + 1);
  const [length, n] = [...counts.entries()].sort((a, b) => b[1] - a[1])[0];
  const header: number[] = [];
  for (let i = 0; i < Math.min(...pkts.map((p) => p.length)); i++) {
    const v = pkts[0][i];
    if (pkts.filter((p) => p[i] === v).length / pkts.length >= 0.95) header.push(v);
    else break;
  }
  return { length, share: n / pkts.length, header };
}

/** For each byte index: how many distinct values were seen (1 = static). */
export function variability(pkts: number[][]): number[] {
  const len = Math.max(0, ...pkts.map((p) => p.length));
  return Array.from({ length: len }, (_, i) => new Set(pkts.filter((p) => p.length > i).map((p) => p[i])).size);
}

type Algo = { name: string; width: 1 | 2; fn: (d: number[]) => number };

function crc(d: number[], width: 8 | 16, poly: number, init: number, refIn: boolean, refOut: boolean, xorOut: number): number {
  const top = 1 << (width - 1), mask = (1 << width) - 1;
  const rev = (v: number, bits: number) => { let r = 0; for (let i = 0; i < bits; i++) if (v & (1 << i)) r |= 1 << (bits - 1 - i); return r; };
  let c = init;
  for (let b of d) {
    if (refIn) b = rev(b, 8);
    c ^= width === 8 ? b : b << 8;
    for (let k = 0; k < 8; k++) c = c & top ? ((c << 1) ^ poly) & mask : (c << 1) & mask;
  }
  if (refOut) c = rev(c, width);
  return (c ^ xorOut) & mask;
}

export const ALGOS: Algo[] = [
  { name: "sum8 (mod 256)", width: 1, fn: (d) => d.reduce((a, b) => a + b, 0) & 0xff },
  { name: "two's complement of sum8", width: 1, fn: (d) => -d.reduce((a, b) => a + b, 0) & 0xff },
  { name: "one's complement of sum8", width: 1, fn: (d) => ~d.reduce((a, b) => a + b, 0) & 0xff },
  { name: "xor8", width: 1, fn: (d) => d.reduce((a, b) => a ^ b, 0) },
  { name: "CRC-8 (ATM, poly 0x07)", width: 1, fn: (d) => crc(d, 8, 0x07, 0, false, false, 0) },
  { name: "CRC-8/MAXIM (1-Wire)", width: 1, fn: (d) => crc(d, 8, 0x31, 0, true, true, 0) },
  { name: "CRC-8/SAE-J1850", width: 1, fn: (d) => crc(d, 8, 0x1d, 0xff, false, false, 0xff) },
  { name: "sum16 (little-endian)", width: 2, fn: (d) => d.reduce((a, b) => a + b, 0) & 0xffff },
  { name: "CRC-16/MODBUS", width: 2, fn: (d) => crc(d, 16, 0x8005, 0xffff, true, true, 0) },
  { name: "CRC-16/ARC (IBM)", width: 2, fn: (d) => crc(d, 16, 0x8005, 0, true, true, 0) },
  { name: "CRC-16/XMODEM", width: 2, fn: (d) => crc(d, 16, 0x1021, 0, false, false, 0) },
  { name: "CRC-16/CCITT-FALSE", width: 2, fn: (d) => crc(d, 16, 0x1021, 0xffff, false, false, 0) },
  { name: "CRC-16/KERMIT", width: 2, fn: (d) => crc(d, 16, 0x1021, 0, true, true, 0) },
  { name: "CRC-16/X-25", width: 2, fn: (d) => crc(d, 16, 0x1021, 0xffff, true, true, 0xffff) },
];

export interface ChecksumHit {
  algo: string;
  /** Index of the checksum byte (first byte for 16-bit). */
  at: number;
  /** Data covered: bytes [from, at). */
  from: number;
  /** "LE" / "BE" for 16-bit checksums. */
  order?: "LE" | "BE";
  matched: number;
}

/**
 * Try every algorithm with the checksum at each position near the end
 * (last 4 bytes) over data starting at 0..header length. A hit must match
 * every packet (at least 3 packets of the same length).
 */
export function crackChecksum(pkts: number[][], maxFrom = 4): ChecksumHit[] {
  const f = framing(pkts);
  const same = pkts.filter((p) => p.length === f.length);
  if (same.length < 3 || !f.length) return [];
  const len = f.length;
  const hits: ChecksumHit[] = [];
  const static_ = variability(same).map((v) => v === 1);
  for (const a of ALGOS) {
    for (let at = Math.max(1, len - 4); at <= len - a.width; at++) {
      if (static_[at] && (a.width === 1 || static_[at + 1])) continue; // a constant byte can't tell us anything
      for (let from = 0; from <= Math.min(maxFrom, at - 1); from++) {
        for (const order of a.width === 2 ? (["LE", "BE"] as const) : ([undefined] as const)) {
          const ok = same.every((p) => {
            const v = a.fn(p.slice(from, at));
            if (a.width === 1) return p[at] === v;
            const got = order === "LE" ? p[at] | (p[at + 1] << 8) : (p[at] << 8) | p[at + 1];
            return got === v;
          });
          if (ok) hits.push({ algo: a.name, at, from, order, matched: same.length });
        }
      }
    }
  }
  // Prefer covering more data (smaller `from`), then simpler algorithms (list order).
  return hits.sort((x, y) => x.from - y.from).slice(0, 8);
}

/** CSV of captured packets: time, length, hex. */
export function captureCsv(rows: { ms: number; raw: string }[]): string {
  return "time_s,length,hex\n" + rows.map((r) => `${(r.ms / 1000).toFixed(3)},${parseHex(r.raw).length},${r.raw.replace(/\s+/g, "")}`).join("\n") + "\n";
}
