// Whiteboard geometry: the viewport (pan + zoom), hit tests, edges, and
// freehand strokes. World coordinates are the plan's stored coordinates;
// screen coordinates are CSS pixels relative to the canvas element.
//   screen = world * zoom + pan        world = (screen - pan) / zoom
import { simplify, type Pt } from "../md/sketch";
import { SKETCH_HEX } from "../md/palette";
import type { CanvasEdge, CanvasNode, Rect } from "../plansapi";

export interface Viewport {
  panX: number;
  panY: number;
  zoom: number;
}

export const MIN_ZOOM = 0.1;
export const MAX_ZOOM = 4;

export function toWorld(vp: Viewport, sx: number, sy: number): [number, number] {
  return [(sx - vp.panX) / vp.zoom, (sy - vp.panY) / vp.zoom];
}

export function toScreen(vp: Viewport, wx: number, wy: number): [number, number] {
  return [wx * vp.zoom + vp.panX, wy * vp.zoom + vp.panY];
}

/** Zoom by `factor` keeping the world point under (sx, sy) fixed. */
export function zoomAt(vp: Viewport, sx: number, sy: number, factor: number): Viewport {
  const zoom = Math.min(MAX_ZOOM, Math.max(MIN_ZOOM, vp.zoom * factor));
  const [wx, wy] = toWorld(vp, sx, sy);
  return { zoom, panX: sx - wx * zoom, panY: sy - wy * zoom };
}

/** Wheel delta → zoom factor (smooth, symmetric: in then out returns to the start). */
export function wheelFactor(deltaY: number): number {
  return Math.exp(-deltaY * 0.0015);
}

/** Viewport that shows every rect with a margin, zoom capped at 1. */
export function fitView(rects: Rect[], width: number, height: number, margin = 40): Viewport {
  if (!rects.length || width <= 0 || height <= 0) return { panX: margin, panY: margin, zoom: 1 };
  const x0 = Math.min(...rects.map((r) => r.x));
  const y0 = Math.min(...rects.map((r) => r.y));
  const x1 = Math.max(...rects.map((r) => r.x + r.w));
  const y1 = Math.max(...rects.map((r) => r.y + r.h));
  const zoom = Math.min(1, Math.max(MIN_ZOOM, Math.min((width - 2 * margin) / Math.max(1, x1 - x0), (height - 2 * margin) / Math.max(1, y1 - y0))));
  return { zoom, panX: (width - (x1 - x0) * zoom) / 2 - x0 * zoom, panY: (height - (y1 - y0) * zoom) / 2 - y0 * zoom };
}

export const contains = (r: Rect, x: number, y: number): boolean => x >= r.x && x <= r.x + r.w && y >= r.y && y <= r.y + r.h;

/** Draw order: frames under everything, then by z, steps above board items of equal z. */
export function drawOrder(nodes: CanvasNode[]): CanvasNode[] {
  const layer = (n: CanvasNode) => (n.kind === "frame" ? 0 : n.kind === "stroke" ? 1 : n.kind === "step" ? 3 : 2);
  return [...nodes].sort((a, b) => layer(a) - layer(b) || a.z - b.z || a.id.localeCompare(b.id));
}

/** Distance from a point to a polyline. */
function distToPolyline(pts: Pt[], x: number, y: number): number {
  let best = Infinity;
  for (let i = 1; i < pts.length; i++) {
    const [ax, ay] = pts[i - 1];
    const [bx, by] = pts[i];
    const dx = bx - ax;
    const dy = by - ay;
    const l2 = dx * dx + dy * dy;
    const t = l2 ? Math.max(0, Math.min(1, ((x - ax) * dx + (y - ay) * dy) / l2)) : 0;
    best = Math.min(best, Math.hypot(x - (ax + t * dx), y - (ay + t * dy)));
  }
  return best;
}

export function strokePoints(n: CanvasNode): Pt[] {
  const d = n.data as { points?: unknown } | null;
  return Array.isArray(d?.points) ? (d!.points as Pt[]).filter((p) => Array.isArray(p) && p.length === 2) : [];
}

/** Topmost node at a world point. Strokes hit near their line; frames only on their title bar or border. */
export function hitTest(nodes: CanvasNode[], x: number, y: number, zoom = 1): CanvasNode | null {
  const tol = 6 / zoom;
  const order = drawOrder(nodes).reverse();
  for (const n of order) {
    if (n.kind === "stroke") {
      if (contains({ x: n.rect.x - tol, y: n.rect.y - tol, w: n.rect.w + 2 * tol, h: n.rect.h + 2 * tol }, x, y) && distToPolyline(strokePoints(n), x, y) <= tol + ((n.data as { width?: number })?.width ?? 2)) return n;
      continue;
    }
    if (n.kind === "frame") {
      const r = n.rect;
      const inTitle = contains({ x: r.x, y: r.y, w: r.w, h: 28 / zoom }, x, y);
      const onEdge = contains({ x: r.x - tol, y: r.y - tol, w: r.w + 2 * tol, h: r.h + 2 * tol }, x, y) && !contains({ x: r.x + tol, y: r.y + tol, w: r.w - 2 * tol, h: r.h - 2 * tol }, x, y);
      if (inTitle || onEdge) return n;
      continue;
    }
    if (contains(n.rect, x, y)) return n;
  }
  return null;
}

/** Nodes wholly inside a marquee (world rect, any drag direction). */
export function inMarquee(nodes: CanvasNode[], a: [number, number], b: [number, number]): CanvasNode[] {
  const r = { x: Math.min(a[0], b[0]), y: Math.min(a[1], b[1]), w: Math.abs(a[0] - b[0]), h: Math.abs(a[1] - b[1]) };
  return nodes.filter((n) => n.rect.x >= r.x && n.rect.y >= r.y && n.rect.x + n.rect.w <= r.x + r.w && n.rect.y + n.rect.h <= r.y + r.h);
}

/** Where the line from the centre of `r` towards (tx, ty) leaves `r`. */
export function borderPoint(r: Rect, tx: number, ty: number): [number, number] {
  const cx = r.x + r.w / 2;
  const cy = r.y + r.h / 2;
  const dx = tx - cx;
  const dy = ty - cy;
  if (!dx && !dy) return [cx, cy];
  const sx = dx ? r.w / 2 / Math.abs(dx) : Infinity;
  const sy = dy ? r.h / 2 / Math.abs(dy) : Infinity;
  const s = Math.min(sx, sy);
  return [cx + dx * s, cy + dy * s];
}

/**
 * Arrow ends for an edge. `depends_on` means `from` waits for `to`, so the
 * arrow is drawn from `to` (the prerequisite) to `from`. `parent` points at
 * the parent; `relates` goes from → to.
 */
export function edgeLine(e: CanvasEdge, byId: Map<string, CanvasNode>): { x1: number; y1: number; x2: number; y2: number } | null {
  const a = byId.get(e.kind === "depends_on" ? e.to : e.from);
  const b = byId.get(e.kind === "depends_on" ? e.from : e.to);
  if (!a || !b) return null;
  const [x1, y1] = borderPoint(a.rect, b.rect.x + b.rect.w / 2, b.rect.y + b.rect.h / 2);
  const [x2, y2] = borderPoint(b.rect, a.rect.x + a.rect.w / 2, a.rect.y + a.rect.h / 2);
  return { x1, y1, x2, y2 };
}

/**
 * Freehand stroke ready to save: simplified with the sketch pad's
 * Ramer–Douglas–Peucker (`md/sketch.ts`), with a tolerance of about one screen
 * pixel at the current zoom, and rounded to 0.1 world units.
 */
export function finishStroke(screenPts: Pt[], vp: Viewport): [number, number][] {
  const world = screenPts.map(([x, y]) => toWorld(vp, x, y));
  const r = (v: number) => Math.round(v * 10) / 10;
  return simplify(world, 0.9 / vp.zoom).map(([x, y]) => [r(x), r(y)]);
}

export function pathD(pts: Pt[]): string {
  return pts.map(([x, y], i) => `${i ? "L" : "M"} ${x} ${y}`).join(" ");
}

/** Pen and sticky colours: palette names (stored), drawn with the sketch inks so they read on any design. */
export const INKS = ["black", "red", "orange", "yellow", "green", "teal", "blue", "purple", "pink", "gray"] as const;
export const STICKY_COLORS = ["yellow", "orange", "green", "teal", "blue", "purple", "pink", "gray"] as const;

export function inkHex(name: string | null | undefined): string {
  if (!name) return "var(--fg)";
  if (name === "black") return "var(--fg)";
  return SKETCH_HEX[name] ?? (/^#[0-9a-f]{3,8}$/i.test(name) ? name : "var(--fg)");
}

/** A sticky's background: its ink mixed into the panel colour, so text stays legible in light and dark designs. */
export function stickyFill(name: string | null | undefined): string {
  const hex = SKETCH_HEX[name ?? "yellow"] ?? SKETCH_HEX.yellow;
  return `color-mix(in srgb, ${hex} 28%, var(--panel))`;
}

/** Snap a value to a grid step (used while moving with the keyboard). */
export const snap = (v: number, step = 10): number => Math.round(v / step) * step;
