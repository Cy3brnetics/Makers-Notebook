// The fixed colour vocabulary for notes. Names, not hex codes: the preview
// maps each name to CSS variables that follow the active design and its
// light/dark scheme (EditorColumn.svelte, `.md` rules). Humans and small AI
// models pick from this list instead of inventing colours.
//
// Sketch files (SVG on disk) need literal colours that read on any page, so
// they use SKETCH_HEX below.

export const HUES = ["red", "orange", "yellow", "green", "teal", "blue", "purple", "pink", "gray"] as const;
export const SEMANTIC = ["ok", "warn", "error", "info", "muted"] as const;
export const PALETTE = [...HUES, ...SEMANTIC] as const;
export type PaletteName = (typeof PALETTE)[number];

const NAMES = new Set<string>(PALETTE);
/** A few spellings people (and models) reach for. */
const ALIAS: Record<string, PaletteName> = {
  grey: "gray", cyan: "teal", violet: "purple", magenta: "pink",
  success: "ok", pass: "ok", passed: "ok", good: "ok",
  warning: "warn", caution: "warn",
  err: "error", fail: "error", failed: "error", danger: "error", bad: "error",
  note: "info", dim: "muted",
};

/** Normalise a colour name; null when it is not in the palette. */
export function paletteName(s: string): PaletteName | null {
  const k = s.trim().toLowerCase();
  if (NAMES.has(k)) return k as PaletteName;
  return ALIAS[k] ?? null;
}

/** Mid-tone inks that read on white paper and in a dark page (sketch files). */
export const SKETCH_HEX: Record<string, string> = {
  black: "#1f2328",
  red: "#d1242f",
  orange: "#d97706",
  yellow: "#ca8a04",
  green: "#1a7f37",
  teal: "#0f8b8d",
  blue: "#0969da",
  purple: "#8250df",
  pink: "#bf3989",
  gray: "#6e7781",
  white: "#ffffff",
};

/** Wire insulation colours for ```wiring (palette names plus the usual cable colours). */
export const WIRE_HEX: Record<string, string> = {
  ...SKETCH_HEX,
  brown: "#8b5a2b",
  grey: "#6e7781",
  violet: "#8250df",
  cyan: "#0f8b8d",
};

const HEX = /^#(?:[0-9a-f]{3}|[0-9a-f]{4}|[0-9a-f]{6}|[0-9a-f]{8})$/i;
const NUM = String.raw`[+-]?(?:\d+\.?\d*|\.\d+)(?:deg|%)?`;
const FUNC = new RegExp(String.raw`^(?:rgba?|hsla?)\(\s*${NUM}(?:\s*[,\s]\s*${NUM}){2}(?:\s*[,/]\s*${NUM})?\s*\)$`, "i");

/** Is `s` exactly one CSS colour literal we can show as a chip? Strict, so it is safe in a style attribute. */
export function isColorLiteral(s: string): boolean {
  return HEX.test(s) || FUNC.test(s);
}

/** Finds colour literals in prose. Hex needs a digit or 6+ digits, so `#bad` stays a tag. */
export const COLOR_IN_TEXT = new RegExp(
  String.raw`#(?:[0-9a-fA-F]{8}|[0-9a-fA-F]{6}|[0-9a-fA-F]{3,4})(?![\w-])|\b(?:rgba?|hsla?)\(\s*${NUM}(?:\s*[,\s]\s*${NUM}){2}(?:\s*[,/]\s*${NUM})?\s*\)`,
  "gi",
);

/** Should this `#word` be a colour chip rather than a tag? */
export function hexLooksLikeColor(s: string): boolean {
  if (!HEX.test(s)) return false;
  const body = s.slice(1);
  return body.length >= 6 || /\d/.test(body) || /^(f{3,4}|0{3,4})$/i.test(body);
}
