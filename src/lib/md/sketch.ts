// Sketch model and SVG file format.
//
// A sketch is saved as a plain SVG file next to the note
// (`attachments/sketch-<id>.svg`) and embedded with a normal image link,
// `![sketch](attachments/sketch-<id>.svg)`, so it shows in GitHub, Obsidian
// and any Markdown viewer. The SVG *is* the editable document: it holds
// only path/line/rect/ellipse/text elements with literal attributes, and
// parseSketch() reads those back through an allow-list (anything else,
// including scripts, event handlers and external references, is dropped).

import { SKETCH_HEX } from "./palette";

export type Pt = [number, number];

export type Shape =
  | { t: "path"; pts: Pt[]; c: string; w: number; o?: number }
  | { t: "line"; x1: number; y1: number; x2: number; y2: number; c: string; w: number; arrow?: boolean }
  | { t: "rect"; x: number; y: number; w: number; h: number; c: string; sw: number }
  | { t: "ellipse"; cx: number; cy: number; rx: number; ry: number; c: string; sw: number }
  | { t: "text"; x: number; y: number; text: string; c: string; size: number };

export interface Sketch {
  width: number;
  height: number;
  shapes: Shape[];
}

export const r1 = (v: number) => Math.round(v * 10) / 10;

/** Ramer–Douglas–Peucker: drop points closer than `eps` to the simplified line. */
export function simplify(pts: Pt[], eps = 0.8): Pt[] {
  if (pts.length < 3) return pts.slice();
  const keep = new Uint8Array(pts.length);
  keep[0] = keep[pts.length - 1] = 1;
  const stack: [number, number][] = [[0, pts.length - 1]];
  while (stack.length) {
    const [a, b] = stack.pop()!;
    const [ax, ay] = pts[a];
    const [bx, by] = pts[b];
    const dx = bx - ax;
    const dy = by - ay;
    const len = Math.hypot(dx, dy);
    let best = -1;
    let idx = -1;
    for (let i = a + 1; i < b; i++) {
      const [px, py] = pts[i];
      const d = len ? Math.abs(dy * px - dx * py + bx * ay - by * ax) / len : Math.hypot(px - ax, py - ay);
      if (d > best) {
        best = d;
        idx = i;
      }
    }
    if (best > eps && idx > 0) {
      keep[idx] = 1;
      stack.push([a, idx], [idx, b]);
    }
  }
  return pts.filter((_, i) => keep[i]);
}

const xmlEsc = (s: string) => s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");
const HEX = /^#[0-9a-f]{6}$/i;
const color = (c: string) => (HEX.test(c) ? c.toLowerCase() : SKETCH_HEX.black);
const num = (v: number, lo = -1e5, hi = 1e5) => r1(Number.isFinite(v) ? Math.min(hi, Math.max(lo, v)) : 0);

/** The arrow head for a line, as path data. */
function arrowHead(x1: number, y1: number, x2: number, y2: number, w: number): string {
  const a = Math.atan2(y2 - y1, x2 - x1);
  const s = 6 + w * 2.5;
  const p = (da: number): string => `${num(x2 - s * Math.cos(a + da))} ${num(y2 - s * Math.sin(a + da))}`;
  return `M${p(0.45)}L${num(x2)} ${num(y2)}L${p(-0.45)}`;
}

/** Path data for a stroke (simplified, one decimal). */
export function pathData(pts: Pt[]): string {
  const s = simplify(pts.map(([x, y]) => [num(x), num(y)] as Pt));
  if (!s.length) return "";
  if (s.length === 1) return `M${s[0][0]} ${s[0][1]}l0 0`;
  return `M${s[0][0]} ${s[0][1]}L${s.slice(1).map(([x, y]) => `${x} ${y}`).join(" ")}`;
}

/** Serialise to a small, script-free SVG document. */
export function toSvg(sk: Sketch): string {
  const W = num(sk.width, 16, 8000);
  const H = num(sk.height, 16, 8000);
  const out: string[] = [];
  out.push(`<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 ${W} ${H}" width="${W}" height="${H}" data-mn-sketch="1">`);
  out.push(`<rect width="${W}" height="${H}" fill="#ffffff" data-bg="1"/>`);
  const round = `fill="none" stroke-linecap="round" stroke-linejoin="round"`;
  for (const s of sk.shapes) {
    switch (s.t) {
      case "path": {
        const d = pathData(s.pts);
        if (!d) break;
        const o = s.o !== undefined && s.o < 1 ? ` stroke-opacity="${num(s.o, 0.05, 1)}"` : "";
        out.push(`<path d="${d}" stroke="${color(s.c)}" stroke-width="${num(s.w, 0.5, 80)}"${o} ${round}/>`);
        break;
      }
      case "line": {
        const a = s.arrow ? ` data-arrow="1"` : "";
        out.push(`<line x1="${num(s.x1)}" y1="${num(s.y1)}" x2="${num(s.x2)}" y2="${num(s.y2)}" stroke="${color(s.c)}" stroke-width="${num(s.w, 0.5, 80)}" stroke-linecap="round"${a}/>`);
        if (s.arrow) out.push(`<path d="${arrowHead(s.x1, s.y1, s.x2, s.y2, s.w)}" stroke="${color(s.c)}" stroke-width="${num(s.w, 0.5, 80)}" ${round} data-head="1"/>`);
        break;
      }
      case "rect":
        out.push(`<rect x="${num(Math.min(s.x, s.x + s.w))}" y="${num(Math.min(s.y, s.y + s.h))}" width="${num(Math.abs(s.w), 0)}" height="${num(Math.abs(s.h), 0)}" stroke="${color(s.c)}" stroke-width="${num(s.sw, 0.5, 80)}" fill="none" rx="2"/>`);
        break;
      case "ellipse":
        out.push(`<ellipse cx="${num(s.cx)}" cy="${num(s.cy)}" rx="${num(Math.abs(s.rx), 0)}" ry="${num(Math.abs(s.ry), 0)}" stroke="${color(s.c)}" stroke-width="${num(s.sw, 0.5, 80)}" fill="none"/>`);
        break;
      case "text":
        if (s.text.trim()) out.push(`<text x="${num(s.x)}" y="${num(s.y)}" fill="${color(s.c)}" font-size="${num(s.size, 6, 200)}" font-family="sans-serif">${xmlEsc(s.text.slice(0, 500))}</text>`);
        break;
    }
  }
  out.push(`</svg>`);
  return out.join("\n") + "\n";
}

// ---------------------------------------------------------------- reading

const unXml = (s: string) => s.replace(/&lt;/g, "<").replace(/&gt;/g, ">").replace(/&quot;/g, '"').replace(/&#39;/g, "'").replace(/&amp;/g, "&");

function attrs(src: string): Map<string, string> {
  const m = new Map<string, string>();
  for (const a of src.matchAll(/([A-Za-z_:][\w:.-]*)\s*=\s*"([^"]*)"/g)) m.set(a[1].toLowerCase(), a[2]);
  return m;
}

/**
 * Read a sketch back from SVG text. Only the elements and attributes the
 * serialiser writes are understood; everything else is ignored, so a
 * hostile file can at worst produce an empty or odd drawing.
 */
export function parseSketch(svg: string): Sketch | null {
  const root = /<svg\b([^>]*)>/i.exec(svg);
  if (!root) return null;
  const ra = attrs(root[1]);
  const vb = (ra.get("viewbox") ?? "").split(/[\s,]+/).map(Number);
  const width = num(Number(ra.get("width")) || vb[2] || 800, 16, 8000);
  const height = num(Number(ra.get("height")) || vb[3] || 450, 16, 8000);
  const shapes: Shape[] = [];
  const n = (a: Map<string, string>, k: string, d = 0) => {
    const v = Number(a.get(k));
    return Number.isFinite(v) ? num(v) : d;
  };
  const re = /<(path|line|rect|ellipse|text)\b([^>]*?)(?:\/>|>([^<]*)<\/text>|>)/gi;
  for (const m of svg.slice(root.index + root[0].length).matchAll(re)) {
    const tag = m[1].toLowerCase();
    const a = attrs(m[2]);
    if (a.get("data-bg") || a.get("data-head")) continue;
    const c = color(a.get("stroke") ?? a.get("fill") ?? "");
    const w = n(a, "stroke-width", 2);
    if (tag === "path") {
      const d = a.get("d") ?? "";
      if (!/^[ML\d\s.,-]+[l0\s]*$/i.test(d)) continue; // only our M/L polylines
      const nums = d.replace(/l0 0$/, "").match(/-?\d+(?:\.\d+)?/g)?.map(Number) ?? [];
      const pts: Pt[] = [];
      for (let i = 0; i + 1 < nums.length; i += 2) pts.push([num(nums[i]), num(nums[i + 1])]);
      if (!pts.length) continue;
      const o = a.has("stroke-opacity") ? n(a, "stroke-opacity", 1) : undefined;
      shapes.push({ t: "path", pts, c, w, ...(o !== undefined ? { o } : {}) });
    } else if (tag === "line") {
      shapes.push({ t: "line", x1: n(a, "x1"), y1: n(a, "y1"), x2: n(a, "x2"), y2: n(a, "y2"), c, w, ...(a.get("data-arrow") ? { arrow: true } : {}) });
    } else if (tag === "rect") {
      shapes.push({ t: "rect", x: n(a, "x"), y: n(a, "y"), w: n(a, "width"), h: n(a, "height"), c, sw: w });
    } else if (tag === "ellipse") {
      shapes.push({ t: "ellipse", cx: n(a, "cx"), cy: n(a, "cy"), rx: n(a, "rx"), ry: n(a, "ry"), c, sw: w });
    } else if (tag === "text" && m[3] !== undefined) {
      shapes.push({ t: "text", x: n(a, "x"), y: n(a, "y"), text: unXml(m[3]).slice(0, 500), c: color(a.get("fill") ?? ""), size: n(a, "font-size", 16) });
    }
  }
  return { width, height, shapes };
}

// ------------------------------------------------------------ geometry

export function bounds(s: Shape): { x0: number; y0: number; x1: number; y1: number } {
  switch (s.t) {
    case "path": {
      const xs = s.pts.map((p) => p[0]);
      const ys = s.pts.map((p) => p[1]);
      return { x0: Math.min(...xs), y0: Math.min(...ys), x1: Math.max(...xs), y1: Math.max(...ys) };
    }
    case "line":
      return { x0: Math.min(s.x1, s.x2), y0: Math.min(s.y1, s.y2), x1: Math.max(s.x1, s.x2), y1: Math.max(s.y1, s.y2) };
    case "rect":
      return { x0: Math.min(s.x, s.x + s.w), y0: Math.min(s.y, s.y + s.h), x1: Math.max(s.x, s.x + s.w), y1: Math.max(s.y, s.y + s.h) };
    case "ellipse":
      return { x0: s.cx - Math.abs(s.rx), y0: s.cy - Math.abs(s.ry), x1: s.cx + Math.abs(s.rx), y1: s.cy + Math.abs(s.ry) };
    case "text":
      return { x0: s.x, y0: s.y - s.size, x1: s.x + s.text.length * s.size * 0.6, y1: s.y + s.size * 0.25 };
  }
}

function segDist(px: number, py: number, ax: number, ay: number, bx: number, by: number): number {
  const dx = bx - ax;
  const dy = by - ay;
  const l2 = dx * dx + dy * dy;
  const t = l2 ? Math.max(0, Math.min(1, ((px - ax) * dx + (py - ay) * dy) / l2)) : 0;
  return Math.hypot(px - (ax + t * dx), py - (ay + t * dy));
}

/** Is (x, y) within `tol` of the shape's ink? */
export function hit(s: Shape, x: number, y: number, tol = 6): boolean {
  switch (s.t) {
    case "path":
      if (s.pts.length === 1) return Math.hypot(x - s.pts[0][0], y - s.pts[0][1]) <= tol + s.w / 2;
      for (let i = 1; i < s.pts.length; i++) if (segDist(x, y, ...s.pts[i - 1], ...s.pts[i]) <= tol + s.w / 2) return true;
      return false;
    case "line":
      return segDist(x, y, s.x1, s.y1, s.x2, s.y2) <= tol + s.w / 2;
    case "rect": {
      const b = bounds(s);
      const inX = x >= b.x0 - tol && x <= b.x1 + tol;
      const inY = y >= b.y0 - tol && y <= b.y1 + tol;
      const nearEdge = Math.abs(x - b.x0) <= tol || Math.abs(x - b.x1) <= tol || Math.abs(y - b.y0) <= tol || Math.abs(y - b.y1) <= tol;
      return inX && inY && nearEdge;
    }
    case "ellipse": {
      const rx = Math.abs(s.rx) || 1;
      const ry = Math.abs(s.ry) || 1;
      const d = Math.hypot((x - s.cx) / rx, (y - s.cy) / ry);
      return Math.abs(d - 1) * Math.min(rx, ry) <= tol;
    }
    case "text": {
      const b = bounds(s);
      return x >= b.x0 - tol && x <= b.x1 + tol && y >= b.y0 - tol && y <= b.y1 + tol;
    }
  }
}

/** A copy of `s` moved by (dx, dy). */
export function moved(s: Shape, dx: number, dy: number): Shape {
  switch (s.t) {
    case "path":
      return { ...s, pts: s.pts.map(([x, y]) => [r1(x + dx), r1(y + dy)] as Pt) };
    case "line":
      return { ...s, x1: r1(s.x1 + dx), y1: r1(s.y1 + dy), x2: r1(s.x2 + dx), y2: r1(s.y2 + dy) };
    case "rect":
      return { ...s, x: r1(s.x + dx), y: r1(s.y + dy) };
    case "ellipse":
      return { ...s, cx: r1(s.cx + dx), cy: r1(s.cy + dy) };
    case "text":
      return { ...s, x: r1(s.x + dx), y: r1(s.y + dy) };
  }
}

/** A short random id for a new sketch file. */
export function sketchId(now = Date.now()): string {
  return `${now.toString(36)}${Math.floor(Math.random() * 1296).toString(36).padStart(2, "0")}`;
}
