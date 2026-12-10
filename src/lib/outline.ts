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

/** Split closed subpaths before sampling so moveto never becomes a polygon edge. */
function subpaths(data: string): string[] {
  const paths = data.trim().match(/[Mm][^Mm]*/g) ?? [];
  let x = 0, y = 0;
  return paths.map(path => {
    const start = /^([Mm])\s*([-+]?(?:\d*\.\d+|\d+\.?\d*)(?:e[-+]?\d+)?)\s*,?\s*([-+]?(?:\d*\.\d+|\d+\.?\d*)(?:e[-+]?\d+)?)/i.exec(path);
    if (!start || !/[zZ]\s*$/.test(path)) throw new Error("SVG paths must be closed");
    const relative = start[1] === "m";
    x = Number(start[2]) + (relative ? x : 0);
    y = Number(start[3]) + (relative ? y : 0);
    const rest = path.slice(start[0].length).trim().replace(/^,\s*/, "");
    const implicitLine = /^[+.\-\d]/.test(rest) ? (relative ? "l" : "L") : "";
    return `M${x} ${y} ${implicitLine}${rest}`;
  });
}

function svgRings(text: string): Pt[][] {
  const doc = new DOMParser().parseFromString(text, "image/svg+xml");
  if (doc.querySelector("parsererror")) throw new Error("not a valid SVG file");
  const ns = "http://www.w3.org/2000/svg";
  const host = document.createElementNS(ns, "svg");
  host.style.cssText = "position:absolute;visibility:hidden";
  document.body.appendChild(host);
  const rings: Pt[][] = [];
  try {
    for (const src of doc.querySelectorAll("path,polygon,polyline,rect,circle,ellipse")) {
      if (src.closest("defs,clipPath,mask,symbol,pattern,marker")) continue;
      const transforms = [];
      for (let node: Element | null = src; node; node = node.parentElement) {
        if (node.hasAttribute("transform")) transforms.unshift(node.getAttribute("transform"));
      }
      const el = document.createElementNS(ns, src.localName) as SVGGeometryElement;
      for (const key of ["x","y","width","height","rx","ry","cx","cy","r","points"]) {
        if (src.hasAttribute(key)) el.setAttribute(key, src.getAttribute(key)!);
      }
      el.setAttribute("transform", transforms.join(" "));
      host.appendChild(el);
      for (const path of src.localName === "path" ? subpaths(src.getAttribute("d") ?? "") : [null]) {
        if (path !== null) el.setAttribute("d", path);
        const matrix = host.getCTM()!.inverse().multiply(el.getCTM()!);
        let points: DOMPoint[];
        if (src.localName === "polygon" || src.localName === "polyline") {
          points = Array.from((el as SVGPolygonElement).points, p => new DOMPoint(p.x, p.y));
          if (src.localName === "polyline" && (points[0]?.x !== points.at(-1)?.x || points[0]?.y !== points.at(-1)?.y)) throw new Error("SVG polyline must be closed");
        } else {
          const length = el.getTotalLength();
          points = Array.from({length: 240}, (_, i) => el.getPointAtLength(length * i / 240));
        }
        rings.push(points.map(p => { const q = p.matrixTransform(matrix); return [q.x, q.y]; }));
      }
      el.remove();
    }
    return rings;
  } finally { host.remove(); }
}

function dxfRings(text: string): Pt[][] {
  const lines = text.trim().split(/\r?\n/).map(l => l.trim());
  const pairs: [number, string][] = [];
  for (let i = 0; i + 1 < lines.length; i += 2) pairs.push([Number(lines[i]), lines[i + 1]]);
  const rings: Pt[][] = [];
  const hasSections = pairs.some(([code, value]) => code === 0 && value === "SECTION");
  let inEntities = !hasSections;
  for (let i = 0; i < pairs.length; i++) {
    const [code, entity] = pairs[i];
    if (code === 0 && entity === "SECTION") {
      inEntities = pairs[i + 1]?.[0] === 2 && pairs[i + 1][1] === "ENTITIES";
    }
    if (code === 0 && entity === "ENDSEC") inEntities = false;
    if (!inEntities) continue;
    if (code !== 0 || !["POLYLINE","LWPOLYLINE"].includes(entity)) continue;
    let end = i + 1;
    while (end < pairs.length && (pairs[end][0] !== 0 || pairs[end][1] === "VERTEX")) end++;
    const body = pairs.slice(i + 1, end);
    const vertex = body.findIndex(([c]) => c === 0);
    const header = vertex < 0 ? body : body.slice(0, vertex);
    const ring = dxfVertices(vertex < 0 ? body : body.slice(vertex));
    const flags = Number(header.find(([c]) => c === 70)?.[1] ?? 0);
    if (!(flags & 1) && (ring[0]?.[0] !== ring.at(-1)?.[0] || ring[0]?.[1] !== ring.at(-1)?.[1])) throw new Error("DXF polyline must be closed");
    rings.push(ring);
    i = end - 1;
  }
  return rings;
}

export function dxfPoints(text: string): Pt[] {
  return dxfRings(text)[0] ?? [];
}

function dxfVertices(pairs: [number, string][]): Pt[] {
  const verts: { x: number; y: number; bulge: number }[] = [];
  let cur: { x: number; y: number; bulge: number } | null = null;
  for (let i = 0; i < pairs.length; i++) {
    const [c, v] = pairs[i];
    if (c === 0 && v !== "VERTEX") break;
    if (c === 10) {
      if (cur) verts.push(cur);
      cur = { x: parseFloat(v), y: NaN, bulge: 0 };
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

export type Outline = Pt[] | Pt[][];
export function contours(outline: Outline): Pt[][] {
  if (!outline.length) return [];
  return Array.isArray(outline[0][0]) ? outline as Pt[][] : [outline as Pt[]];
}

function cross(a: Pt, b: Pt, c: Pt): number {
  return (b[0]-a[0])*(c[1]-a[1]) - (b[1]-a[1])*(c[0]-a[0]);
}

function intersects(a: Pt, b: Pt, c: Pt, d: Pt): boolean {
  for (const i of [0, 1]) {
    if (Math.max(a[i], b[i]) < Math.min(c[i], d[i]) || Math.max(c[i], d[i]) < Math.min(a[i], b[i])) return false;
  }
  return cross(a,b,c)*cross(a,b,d) <= 0 && cross(c,d,a)*cross(c,d,b) <= 0;
}

function inside([x,y]: Pt, ring: Pt[]): boolean {
  let hit = false;
  ring.forEach(([ax,ay], i) => {
    const [bx,by] = ring[(i+1)%ring.length];
    if ((ay > y) !== (by > y) && x < ax + (y-ay)*(bx-ax)/(by-ay)) hit = !hit;
  });
  return hit;
}

export function outlineFrom(name: string, text: string): { points: Outline; aspect: number } {
  const svg = /\.svg$/i.test(name.trim());
  if (!svg && !/\.dxf$/i.test(name.trim())) throw new Error("Choose an SVG or DXF outline");
  const raw = svg ? svgRings(text) : dxfRings(text);
  const all = raw.flat();
  if (!all.length || all.length > 4000) throw new Error("An outline needs 3 to 4000 points");
  const xs = all.map(p => p[0]), ys = all.map(p => p[1]);
  const x0 = Math.min(...xs), y0 = Math.min(...ys);
  const w = Math.max(...xs)-x0, h = Math.max(...ys)-y0;
  const rings = raw.map(r => dedupe(r.map(([x,y]) => [
    Math.round((x-x0)/w*10000), Math.round((svg ? 1-(y-y0)/h : (y-y0)/h)*10000)
  ]), 0));
  rings.sort((a,b) => Math.abs(area2(b))-Math.abs(area2(a)));
  const edges: [Pt,Pt,number,number][] = [];
  rings.forEach((ring, r) => {
    if (ring.length < 3 || !Number.isFinite(area2(ring)) || !area2(ring)) throw new Error("Contour has no area");
    ring.forEach((a,i) => {
      const b = ring[(i+1)%ring.length], prev = ring[(i+ring.length-1)%ring.length];
      if (!cross(prev,a,b) && (prev[0]-a[0])*(b[0]-a[0])+(prev[1]-a[1])*(b[1]-a[1]) > 0) throw new Error("Overlapping contour edges");
      for (const [c,d,s,j] of edges) {
        if (s === r && (j === i-1 || (j === 0 && i === ring.length-1))) continue;
        if (intersects(a,b,c,d)) throw new Error("Contour edges cross or touch");
      }
      edges.push([a,b,r,i]);
    });
    if (r && !inside(ring[0], rings[0])) throw new Error("Expected one outer contour");
    const depth = rings.slice(0,r).filter(parent => inside(ring[0], parent)).length;
    if ((area2(ring) > 0) !== (depth % 2 === 0)) ring.reverse();
  });
  const normalized = rings.map(r => r.map(([x,y]): Pt => [x/10000,y/10000]));
  return { points: normalized.length === 1 ? normalized[0] : normalized, aspect: w/h };
}
