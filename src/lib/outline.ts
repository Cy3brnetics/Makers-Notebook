// Custom box outlines for Box studio (§3.12.5): read the first closed shape
// of an SVG or DXF file and turn it into polygon points in 0..1 of the
// bounding box, y up (as in OpenSCAD). The box is then scaled to the
// studio's width and depth.

export type Pt = [number, number];

/** Drop points closer than `eps` to the previous one, and a closing duplicate. */
export function dedupe(pts: Pt[], eps: number): Pt[] {
  const out: Pt[] = [];
  for (const p of pts) {
    const q = out[out.length - 1];
    if (!q || Math.hypot(p[0] - q[0], p[1] - q[1]) > eps) out.push(p);
  }
  if (out.length > 2) {
    const [a, z] = [out[0], out[out.length - 1]];
    if (Math.hypot(a[0] - z[0], a[1] - z[1]) <= eps) out.pop();
  }
  return out;
}

/** Twice the signed area (positive = counter-clockwise). */
export function area2(pts: Pt[]): number {
  let s = 0;
  for (let i = 0; i < pts.length; i++) {
    const [x1, y1] = pts[i];
    const [x2, y2] = pts[(i + 1) % pts.length];
    s += x1 * y2 - x2 * y1;
  }
  return s;
}

/**
 * Fit to 0..1 (each axis on its own: the studio's width and depth set the
 * real size), flip y when the source is y-down, make it counter-clockwise,
 * and round to 4 decimals. Throws on degenerate input.
 */
export function normalize(raw: Pt[], yDown: boolean): Pt[] {
  if (raw.length < 3) throw new Error("the outline needs at least 3 points");
  const xs = raw.map((p) => p[0]);
  const ys = raw.map((p) => p[1]);
  const [x0, x1, y0, y1] = [Math.min(...xs), Math.max(...xs), Math.min(...ys), Math.max(...ys)];
  if (!(x1 - x0 > 0) || !(y1 - y0 > 0)) throw new Error("the outline has no area");
  let pts: Pt[] = raw.map(([x, y]) => [(x - x0) / (x1 - x0), yDown ? (y1 - y) / (y1 - y0) : (y - y0) / (y1 - y0)]);
  pts = dedupe(pts.map(([x, y]) => [Math.round(x * 1e4) / 1e4, Math.round(y * 1e4) / 1e4] as Pt), 1e-4);
  if (pts.length < 3 || Math.abs(area2(pts)) < 1e-6) throw new Error("the outline has no area");
  if (area2(pts) < 0) pts.reverse();
  return pts;
}

/** Aspect ratio (width / depth) of the source, to suggest a matching box size. */
export function aspect(raw: Pt[]): number {
  const xs = raw.map((p) => p[0]);
  const ys = raw.map((p) => p[1]);
  return (Math.max(...xs) - Math.min(...xs)) / Math.max(1e-9, Math.max(...ys) - Math.min(...ys));
}

/**
 * Sample the first closed shape of an SVG (path, polygon, rect, circle,
 * ellipse) in the webview: curves are followed with `getPointAtLength`, so
 * arcs and Béziers come out as fine polylines. Transforms on the element are applied.
 */
export function svgPoints(svgText: string, samples = 240): Pt[] {
  const doc = new DOMParser().parseFromString(svgText, "image/svg+xml");
  if (doc.querySelector("parsererror")) throw new Error("not a valid SVG file");
  const host = document.createElementNS("http://www.w3.org/2000/svg", "svg");
  host.setAttribute("style", "position:absolute;left:-10000px;top:0;width:10px;height:10px;visibility:hidden");
  document.body.appendChild(host);
  try {
    const src = doc.querySelector("path, polygon, rect, circle, ellipse, polyline");
    if (!src) throw new Error("the SVG has no path, polygon, rect, circle or ellipse");
    const el = document.importNode(src, true) as unknown as SVGGeometryElement;
    host.appendChild(el);
    const len = el.getTotalLength();
    if (!(len > 0)) throw new Error("the SVG shape is empty");
    const m = el.getCTM?.() ?? null;
    const local = host.getCTM?.() ?? null;
    const inv = local ? local.inverse() : null;
    const out: Pt[] = [];
    for (let i = 0; i < samples; i++) {
      let p = el.getPointAtLength((len * i) / samples) as DOMPoint;
      if (m && inv) p = new DOMPoint(p.x, p.y).matrixTransform(inv.multiply(m));
      out.push([p.x, p.y]);
    }
    return out;
  } finally {
    host.remove();
  }
}

/**
 * Vertices of the first LWPOLYLINE (or old-style POLYLINE) in an ASCII DXF.
 * Bulges (arcs) are approximated with 8 segments each.
 */
export function dxfPoints(text: string): Pt[] {
  const lines = text.split(/\r?\n/).map((l) => l.trim());
  const pairs: [number, string][] = [];
  for (let i = 0; i + 1 < lines.length; i += 2) pairs.push([parseInt(lines[i], 10), lines[i + 1]]);
  const start = pairs.findIndex(([c, v]) => c === 0 && (v === "LWPOLYLINE" || v === "POLYLINE"));
  if (start < 0) throw new Error("no LWPOLYLINE or POLYLINE in the DXF");
  const verts: { x: number; y: number; bulge: number }[] = [];
  let cur: { x: number; y: number; bulge: number } | null = null;
  for (let i = start + 1; i < pairs.length; i++) {
    const [c, v] = pairs[i];
    if (c === 0 && v !== "VERTEX") break;
    if (c === 10) {
      if (cur) verts.push(cur);
      cur = { x: parseFloat(v), y: 0, bulge: 0 };
    } else if (c === 20 && cur) cur.y = parseFloat(v);
    else if (c === 42 && cur) cur.bulge = parseFloat(v);
  }
  if (cur) verts.push(cur);
  const out: Pt[] = [];
  for (let i = 0; i < verts.length; i++) {
    const a = verts[i];
    const b = verts[(i + 1) % verts.length];
    out.push([a.x, a.y]);
    if (a.bulge) {
      // Arc from a to b with included angle 4·atan(bulge).
      const th = 4 * Math.atan(a.bulge);
      const [dx, dy] = [b.x - a.x, b.y - a.y];
      const chord = Math.hypot(dx, dy);
      const r = chord / (2 * Math.sin(th / 2));
      const [mx, my] = [(a.x + b.x) / 2, (a.y + b.y) / 2];
      const h = r * Math.cos(th / 2);
      const [cx, cy] = [mx - (h * dy) / chord, my + (h * dx) / chord];
      const a0 = Math.atan2(a.y - cy, a.x - cx);
      for (let k = 1; k < 8; k++) {
        const t = a0 + (th * k) / 8;
        out.push([cx + Math.abs(r) * Math.cos(t), cy + Math.abs(r) * Math.sin(t)]);
      }
    }
  }
  return out;
}

/** Read an SVG or DXF file's text into normalized points plus its aspect ratio. */
export function outlineFrom(name: string, text: string): { points: Pt[]; aspect: number } {
  const raw = /\.dxf$/i.test(name) ? dxfPoints(text) : svgPoints(text);
  return { points: normalize(raw, !/\.dxf$/i.test(name)), aspect: aspect(raw) };
}
