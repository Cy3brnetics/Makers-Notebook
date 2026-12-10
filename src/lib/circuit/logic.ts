// Pure helpers for the circuit column (no DOM, no Tauri): coordinates,
// snapping, net highlight, origin badges and filters, palette search, undo.
import type { CatalogEntry, HoleModel, Issue, OpResult, Origin, OriginFilter, P } from "./types";

export interface ViewBox { x: number; y: number; w: number; h: number }
export interface ScreenRect { left: number; top: number; width: number; height: number }

/** Scale and letterbox offsets for an SVG with preserveAspectRatio="xMidYMid meet". */
export function fitScale(view: ViewBox, rect: ScreenRect): { s: number; ox: number; oy: number } {
  const s = Math.min(rect.width / view.w, rect.height / view.h);
  return { s, ox: (rect.width - view.w * s) / 2, oy: (rect.height - view.h * s) / 2 };
}

export function screenToWorld(view: ViewBox, rect: ScreenRect, cx: number, cy: number): P {
  const { s, ox, oy } = fitScale(view, rect);
  return [view.x + (cx - rect.left - ox) / s, view.y + (cy - rect.top - oy) / s];
}

/** Zoom by `k` (<1 zooms in) keeping world point `at` fixed. */
export function zoomAt(view: ViewBox, at: P, k: number): ViewBox {
  return { x: at[0] - (at[0] - view.x) * k, y: at[1] - (at[1] - view.y) * k, w: view.w * k, h: view.h * k };
}

export function fitBounds(b: [number, number, number, number]): ViewBox {
  return { x: b[0], y: b[1], w: Math.max(b[2] - b[0], 1), h: Math.max(b[3] - b[1], 1) };
}

/** The hole nearest to `p` within `reach` pitches. */
export function nearestHole(holes: HoleModel[], p: P, reach = 0.6): HoleModel | null {
  let best: HoleModel | null = null;
  let d = reach;
  for (const h of holes) {
    const e = Math.hypot(h.x - p[0], h.y - p[1]);
    if (e <= d) [best, d] = [h, e];
  }
  return best;
}

/** Ids of everything on `net` (holes, pins, wires) for hover highlight. */
export function litBy(net: string | null, ...lists: { id: string; net: string | null }[][]): Set<string> {
  const out = new Set<string>();
  if (!net) return out;
  for (const l of lists) for (const x of l) if (x.net === net) out.add(x.id);
  return out;
}

export function badge(o: Origin): string {
  if (o.kind === "manual") return o.who;
  if (o.kind === "ai") return o.model || o.agent_id;
  return o.name;
}

export function originKind(o: Origin): "manual" | "ai" | "tool" {
  return o.kind;
}

export function filterByOrigin<T extends { origin: Origin }>(items: T[], f: OriginFilter): T[] {
  return f === "all" ? items : items.filter((x) => x.origin.kind === f);
}

/** Dimmed when it does not match the origin filter. */
export function dimmed(o: Origin, f: OriginFilter): boolean {
  return f !== "all" && o.kind !== f;
}

/** Palette groups in catalog order; every query word must match. */
export function groupCatalog(entries: CatalogEntry[], query: string): { label: string; items: CatalogEntry[] }[] {
  const words = query.toLowerCase().split(/\s+/).filter(Boolean);
  const hit = (e: CatalogEntry) => {
    const hay = [e.id, e.name, e.description, ...e.keywords].join(" ").toLowerCase();
    return words.every((w) => hay.includes(w));
  };
  const out: { label: string; items: CatalogEntry[] }[] = [];
  for (const e of entries) {
    if (!hit(e)) continue;
    let g = out.find((x) => x.label === e.category_label);
    if (!g) out.push((g = { label: e.category_label, items: [] }));
    g.items.push(e);
  }
  return out;
}

export function nextRot(r: number, dir: 1 | -1 = 1): number {
  return (((r + dir * 90) % 360) + 360) % 360;
}

/** Undo snapshots of the circuit file, valid only while nobody else changed it. */
export class UndoStack {
  private items: { before: string; revAfter: number }[] = [];
  push(before: string, revAfter: number): void {
    this.items.push({ before, revAfter });
    if (this.items.length > 100) this.items.shift();
  }
  canUndo(currentRev: number): boolean {
    const top = this.items.at(-1);
    return !!top && top.revAfter === currentRev;
  }
  /** The snapshot to restore, or null when the top entry is stale or there is none. */
  pop(currentRev: number): string | null {
    if (!this.canUndo(currentRev)) return null;
    return this.items.pop()!.before;
  }
  clear(): void {
    this.items = [];
  }
  get size(): number {
    return this.items.length;
  }
}

export function summarizeIssues(list: Issue[]): { errors: number; warnings: number; infos: number } {
  return {
    errors: list.filter((i) => i.severity === "error").length,
    warnings: list.filter((i) => i.severity === "warning").length,
    infos: list.filter((i) => i.severity === "info").length,
  };
}

/** Wire colours (same names as the Markdown ```wiring block). */
export const wireColors = ["black", "red", "orange", "yellow", "green", "teal", "blue", "purple", "pink", "white", "brown", "grey"];

export const WIRE_HEX: Record<string, string> = {
  black: "#1f2328", red: "#d1242f", orange: "#d97706", yellow: "#ca8a04", green: "#1a7f37", teal: "#0f8b8d", cyan: "#0f8b8d",
  blue: "#0969da", purple: "#8250df", violet: "#8250df", pink: "#bf3989", white: "#e8e8e8", brown: "#8b5a2b", grey: "#6e7781", gray: "#6e7781",
};

/** SVG path data for a polyline. */
export function pathOf(pts: P[], closed = false): string {
  return pts.map((p, i) => `${i ? "L" : "M"}${p[0]} ${p[1]}`).join(" ") + (closed ? " Z" : "");
}

/** Points of a prim for hit-testing bounds. */
export function primPoints(p: { t: string } & Record<string, unknown>): P[] {
  switch (p.t) {
    case "line": return [p.a as P, p.b as P];
    case "rect": return [p.a as P, p.b as P];
    case "circle": { const c = p.c as P; const r = p.r as number; return [[c[0] - r, c[1] - r], [c[0] + r, c[1] + r]]; }
    case "poly": return p.pts as P[];
    case "arc": return [p.a as P, p.m as P, p.b as P];
    default: return [p.at as P];
  }
}

/** Where to print each pin's name on a breadboard part: just inside the body, facing inwards. Skips parts with few pins and names that only repeat the number. */
export function pinLabels(part: { pins: { num: string; name: string; x: number; y: number }[]; bounds: [number, number, number, number] }, minPins = 4): { num: string; text: string; at: P; anchor: "start" | "end" | "middle"; vertical: boolean }[] {
  if (part.pins.length < minPins) return [];
  const [x0, y0, x1, y1] = part.bounds;
  const cx = (x0 + x1) / 2;
  const cy = (y0 + y1) / 2;
  const wide = x1 - x0 >= y1 - y0;
  const out: { num: string; text: string; at: P; anchor: "start" | "end" | "middle"; vertical: boolean }[] = [];
  for (const q of part.pins) {
    const text = q.name.trim();
    if (!text || text === q.num) continue;
    // Rows along the long side: a tall part (pins in two columns) labels left/right; a wide part labels above/below, written vertically.
    if (!wide) {
      const left = q.x < cx;
      out.push({ num: q.num, text, at: [q.x + (left ? 0.45 : -0.45), q.y], anchor: left ? "start" : "end", vertical: false });
    } else {
      const top = q.y < cy;
      out.push({ num: q.num, text, at: [q.x, q.y + (top ? 0.45 : -0.45)], anchor: top ? "start" : "end", vertical: true });
    }
  }
  return out;
}

/** A file picked in the OS dialog as a project-relative path, or null when it is outside the project. */
export function projectRelative(root: string, abs: string): string | null {
  const base = root.endsWith("/") ? root : `${root}/`;
  return abs.startsWith(base) && abs.length > base.length ? abs.slice(base.length) : null;
}

/** Where an imported netlist's circuit goes: circuits/<netlist name>.circuit.json. */
export function netlistTarget(netPath: string): string {
  const stem = (netPath.split("/").pop() ?? "").replace(/\.net$/i, "");
  const slug = stem.toLowerCase().replace(/[^a-z0-9]+/g, "_").replace(/^_+|_+$/g, "");
  return `circuits/${slug || "imported"}.circuit.json`;
}

/** Warning text when a PCB conversion parked parts beside a board too small for them. */
export function offBoardWarning(results: OpResult[] | undefined): string | null {
  const off = (results ?? []).flatMap((r) => {
    const o = (r.report as { off_board?: unknown } | undefined)?.off_board;
    return Array.isArray(o) ? o.map(String) : [];
  });
  if (!off.length) return null;
  return `${off.length} part${off.length === 1 ? "" : "s"} did not fit on the board and ${off.length === 1 ? "is" : "are"} parked beside it: ${off.join(", ")}. Make the board bigger and re-place.`;
}
