// Per-direction tone settings for a radio channel: CTCSS (Hz) or DCS (code
// with normal / inverted polarity).

export interface ToneFields {
  tx_tone: number | null;
  rx_tone: number | null;
  tx_dcs: number | null;
  rx_dcs: number | null;
  tx_dcs_inverted?: boolean;
  rx_dcs_inverted?: boolean;
}

export type Dir = "tx" | "rx";

export const CTCSS = [67.0, 69.3, 71.9, 74.4, 77.0, 79.7, 82.5, 85.4, 88.5, 91.5, 94.8, 97.4, 100.0, 103.5, 107.2, 110.9, 114.8, 118.8, 123.0, 127.3, 131.8, 136.5, 141.3, 146.2, 150.0, 151.4, 156.7, 159.8, 162.2, 165.5, 167.9, 171.3, 173.8, 177.3, 179.9, 183.5, 186.2, 189.9, 192.8, 196.6, 199.5, 203.5, 206.5, 210.7, 218.1, 225.7, 229.1, 233.6, 241.8, 250.3];

// Standard DCS codes (octal digits as written).
export const DCS = [
  23, 25, 26, 31, 32, 36, 43, 47, 51, 53, 54, 65, 71, 72, 73, 74, 114, 115, 116, 122, 125, 131, 132, 134, 143, 145, 152, 155, 156, 162, 165, 172, 174, 205, 212, 223, 225, 226, 243, 244, 245, 246, 251, 252, 255,
  261, 263, 265, 266, 271, 274, 306, 311, 315, 325, 331, 332, 343, 346, 351, 356, 364, 365, 371, 411, 412, 413, 423, 431, 432, 445, 446, 452, 454, 455, 462, 464, 465, 466, 503, 506, 516, 523, 526, 532, 546,
  565, 606, 612, 624, 627, 631, 632, 645, 654, 662, 664, 703, 712, 723, 731, 732, 734, 743, 754,
];

/** "" (none), "88.5" (CTCSS Hz) or "D023N" / "D023I" (DCS normal / inverted). */
export function toneText(c: ToneFields, d: Dir): string {
  const dcs = c[`${d}_dcs`];
  if (dcs != null) return `D${String(dcs).padStart(3, "0")}${c[`${d}_dcs_inverted`] ? "I" : "N"}`;
  const t = c[`${d}_tone`];
  return t != null ? t.toFixed(1) : "";
}

/** Set one direction from typed text; false (and nothing changed) if it isn't a standard tone. */
export function setToneText(c: ToneFields, d: Dir, text: string): boolean {
  const v = text.trim().toUpperCase();
  const m = /^D(\d{1,3})([NI])$/.exec(v);
  const hz = Number(v);
  if (v && !m && !(v !== "" && CTCSS.some((t) => Math.abs(t - hz) < 0.05))) return false;
  if (m && !DCS.includes(Number(m[1]))) return false;
  c[`${d}_tone`] = null;
  c[`${d}_dcs`] = null;
  c[`${d}_dcs_inverted`] = false;
  if (m) {
    c[`${d}_dcs`] = Number(m[1]);
    c[`${d}_dcs_inverted`] = m[2] === "I";
  } else if (v) c[`${d}_tone`] = CTCSS.find((t) => Math.abs(t - hz) < 0.05)!;
  return true;
}

/** Suggestions for the tone inputs. */
export const TONE_CHOICES: string[] = [...CTCSS.map((t) => t.toFixed(1)), ...DCS.flatMap((d) => [`D${String(d).padStart(3, "0")}N`, `D${String(d).padStart(3, "0")}I`])];
