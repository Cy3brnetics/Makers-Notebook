// A small flowchart renderer for ```mermaid fences that hold a simple
// `flowchart`/`graph` (the subset people write by hand):
//
//   flowchart TD            (TD, TB, LR, RL, BT)
//   A[Power on] --> B{Battery ok?}
//   B -- yes --> C(Run)
//   B -->|no| D((Sleep))
//   C --- E                 (line without arrow), chains: A --> B --> C
//
// GitHub and Obsidian render the same fence with real Mermaid, so the note
// stays portable; here it is drawn without the 2 MB Mermaid bundle. Layout is
// a longest-path layering with one barycentre pass: good enough for the 5–20
// node diagrams notes contain. Anything else returns null (shown as code).

const esc = (s: string) => s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");

type Shape = "rect" | "round" | "diamond" | "circle";
interface FNode { id: string; label: string; shape: Shape; rank: number; order: number; x: number; y: number; w: number; h: number }
interface FEdge { from: string; to: string; label: string; arrow: boolean; dashed: boolean }
export interface Flow { dir: "TD" | "LR" | "BT" | "RL"; nodes: Map<string, FNode>; edges: FEdge[] }

const NODE = /^([A-Za-z0-9_]+)\s*(\(\((.*?)\)\)|\(\[(.*?)\]\)|\[(.*?)\]|\((.*?)\)|\{(.*?)\})?/;
const EDGE = /^(?:--\s+([^-|>][^>]*?)\s+-->|-->|---|-\.->|==>|-\.-)\s*(?:\|([^|]*)\|)?/;

export function parseFlow(src: string): Flow | null {
  const lines = src.split("\n").map((l) => l.replace(/%%.*$/, "").trim()).filter(Boolean);
  if (!lines.length) return null;
  const head = /^(?:flowchart|graph)\s*(TD|TB|LR|RL|BT)?\s*;?$/i.exec(lines[0]);
  if (!head) return null;
  const d = (head[1] ?? "TD").toUpperCase();
  const flow: Flow = { dir: d === "TB" ? "TD" : (d as Flow["dir"]), nodes: new Map(), edges: [] };
  const node = (id: string, label?: string, shape?: Shape) => {
    let n = flow.nodes.get(id);
    if (!n) flow.nodes.set(id, (n = { id, label: id, shape: "rect", rank: 0, order: 0, x: 0, y: 0, w: 0, h: 0 }));
    if (label !== undefined) {
      n.label = label.replace(/^"(.*)"$/, "$1");
      n.shape = shape ?? "rect";
    }
    return n;
  };
  for (const raw of lines.slice(1)) {
    if (/^(classDef|class|style|linkStyle|click|subgraph|end|direction)\b/.test(raw)) continue;
    let rest = raw.replace(/;$/, "");
    let prev: string | null = null;
    let pending: Omit<FEdge, "from" | "to"> | null = null;
    while (rest) {
      const m = NODE.exec(rest);
      if (!m) return null;
      const [label, shape]: [string | undefined, Shape | undefined] =
        m[3] !== undefined ? [m[3], "circle"] : m[4] !== undefined ? [m[4], "round"] : m[5] !== undefined ? [m[5], "rect"] : m[6] !== undefined ? [m[6], "round"] : m[7] !== undefined ? [m[7], "diamond"] : [undefined, undefined];
      node(m[1], label, shape);
      if (prev && pending) flow.edges.push({ from: prev, to: m[1], ...pending });
      prev = m[1];
      rest = rest.slice(m[0].length).trim();
      if (!rest) break;
      const e = EDGE.exec(rest);
      if (!e) return null;
      const tok = e[0];
      pending = { label: (e[1] ?? e[2] ?? "").trim(), arrow: tok.includes(">"), dashed: tok.includes(".") };
      rest = rest.slice(tok.length).trim();
    }
  }
  if (!flow.nodes.size || flow.nodes.size > 200) return null;
  return flow;
}

function layout(f: Flow): { w: number; h: number } {
  const nodes = [...f.nodes.values()];
  const out = new Map<string, string[]>();
  for (const e of f.edges) out.set(e.from, [...(out.get(e.from) ?? []), e.to]);
  // Longest path from the sources; back edges (cycles) are ignored.
  const state = new Map<string, 1 | 2>();
  const rank = (id: string, r: number, depth: number): void => {
    const n = f.nodes.get(id)!;
    if (state.get(id) === 1 || depth > 200) return;
    if (state.get(id) === 2 && n.rank >= r) return;
    n.rank = Math.max(n.rank, r);
    state.set(id, 1);
    for (const t of out.get(id) ?? []) rank(t, n.rank + 1, depth + 1);
    state.set(id, 2);
  };
  const hasIn = new Set(f.edges.map((e) => e.to));
  for (const n of nodes) if (!hasIn.has(n.id)) rank(n.id, 0, 0);
  for (const n of nodes) if (!state.has(n.id)) rank(n.id, 0, 0);
  const ranks: FNode[][] = [];
  for (const n of nodes) (ranks[n.rank] ??= []).push(n);
  ranks.forEach((r) => r.forEach((n, i) => (n.order = i)));
  // One barycentre pass so children sit under their parents.
  for (let i = 1; i < ranks.length; i++) {
    const r = ranks[i] ?? [];
    const bary = (n: FNode) => {
      const ps = f.edges.filter((e) => e.to === n.id).map((e) => f.nodes.get(e.from)!).filter((p) => p.rank === i - 1);
      return ps.length ? ps.reduce((s, p) => s + p.order, 0) / ps.length : n.order;
    };
    r.sort((a, b) => bary(a) - bary(b)).forEach((n, k) => (n.order = k));
  }
  for (const n of nodes) {
    const len = [...n.label].length;
    n.w = Math.max(n.shape === "circle" ? 44 : 64, len * 7.2 + 28);
    n.h = n.shape === "diamond" ? 48 : 34;
    if (n.shape === "circle") n.h = n.w = Math.max(n.w, 44);
    if (n.shape === "diamond") n.w += 24;
  }
  const horiz = f.dir === "LR" || f.dir === "RL";
  const gapMain = horiz ? 60 : 50;
  const gapCross = horiz ? 22 : 28;
  let main = 16;
  let cross = 0;
  const rows = ranks.map((r) => r ?? []);
  const mainSize = rows.map((r) => Math.max(0, ...r.map((n) => (horiz ? n.w : n.h))));
  const crossSize = rows.map((r) => r.reduce((s, n) => s + (horiz ? n.h : n.w), 0) + gapCross * Math.max(0, r.length - 1));
  const maxCross = Math.max(0, ...crossSize);
  rows.forEach((r, i) => {
    let c = 16 + (maxCross - crossSize[i]) / 2;
    for (const n of r) {
      const sz = horiz ? n.h : n.w;
      if (horiz) {
        n.x = main + mainSize[i] / 2;
        n.y = c + sz / 2;
      } else {
        n.y = main + mainSize[i] / 2;
        n.x = c + sz / 2;
      }
      c += sz + gapCross;
    }
    main += mainSize[i] + gapMain;
    cross = Math.max(cross, c);
  });
  const total = main - gapMain + 16;
  const w = horiz ? total : maxCross + 32;
  const h = horiz ? maxCross + 32 : total;
  if (f.dir === "BT") for (const n of nodes) n.y = h - n.y;
  if (f.dir === "RL") for (const n of nodes) n.x = w - n.x;
  return { w, h };
}

/** Where the segment from n's centre towards (tx, ty) leaves n's box. */
function clip(n: FNode, tx: number, ty: number): [number, number] {
  const dx = tx - n.x;
  const dy = ty - n.y;
  if (!dx && !dy) return [n.x, n.y];
  const hw = n.w / 2 + 2;
  const hh = n.h / 2 + 2;
  const s = n.shape === "diamond" ? 1 / (Math.abs(dx) / hw + Math.abs(dy) / hh) : n.shape === "circle" ? hw / Math.hypot(dx, dy) : Math.min(hw / Math.abs(dx || 1e-9), hh / Math.abs(dy || 1e-9));
  return [n.x + dx * s, n.y + dy * s];
}

const r1 = (v: number) => Math.round(v * 10) / 10;
let seq = 0;

/** Render a parsed flow as inline SVG (styled by the preview's CSS variables). */
export function renderFlow(src: string): string | null {
  const f = parseFlow(src);
  if (!f) return null;
  const { w, h } = layout(f);
  const id = `mnfa${++seq}`;
  const parts: string[] = [];
  let pad = 0;
  parts.push(`<defs><marker id="${id}" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="7" markerHeight="7" orient="auto-start-reverse"><path d="M0 0L10 5L0 10z" class="fl-head"/></marker></defs>`);
  for (const e of f.edges) {
    const a = f.nodes.get(e.from)!;
    const b = f.nodes.get(e.to)!;
    // Edges that run backwards (or share their pair with a reverse edge) bow out so both stay visible.
    const bow = b.rank <= a.rank || f.edges.some((o) => o.from === e.to && o.to === e.from) ? 26 : 0;
    if (bow) pad = 30;
    const len = Math.hypot(b.x - a.x, b.y - a.y) || 1;
    const nx = (-(b.y - a.y) / len) * bow;
    const ny = ((b.x - a.x) / len) * bow;
    const [x1, y1] = clip(a, b.x + nx, b.y + ny);
    const [x2, y2] = clip(b, a.x + nx, a.y + ny);
    const cls = `fl-edge${e.dashed ? " dashed" : ""}"${e.arrow ? ` marker-end="url(#${id})"` : ""}`;
    let mx = (x1 + x2) / 2;
    let my = (y1 + y2) / 2;
    if (bow) {
      const cx = mx + nx * 1.6;
      const cy = my + ny * 1.6;
      parts.push(`<path d="M${r1(x1)} ${r1(y1)}Q${r1(cx)} ${r1(cy)} ${r1(x2)} ${r1(y2)}" class="${cls}/>`);
      mx = (mx + cx) / 2;
      my = (my + cy) / 2;
    } else {
      parts.push(`<line x1="${r1(x1)}" y1="${r1(y1)}" x2="${r1(x2)}" y2="${r1(y2)}" class="${cls}/>`);
    }
    if (e.label) {
      const lw = [...e.label].length * 6.4 + 10;
      parts.push(`<rect x="${r1(mx - lw / 2)}" y="${r1(my - 9)}" width="${r1(lw)}" height="18" rx="4" class="fl-lbg"/><text x="${r1(mx)}" y="${r1(my + 4)}" class="fl-elabel">${esc(e.label)}</text>`);
    }
  }
  for (const n of f.nodes.values()) {
    const { x, y } = n;
    const hw = n.w / 2;
    const hh = n.h / 2;
    if (n.shape === "diamond") parts.push(`<polygon points="${r1(x)},${r1(y - hh)} ${r1(x + hw)},${r1(y)} ${r1(x)},${r1(y + hh)} ${r1(x - hw)},${r1(y)}" class="fl-node"/>`);
    else if (n.shape === "circle") parts.push(`<circle cx="${r1(x)}" cy="${r1(y)}" r="${r1(hw)}" class="fl-node"/>`);
    else parts.push(`<rect x="${r1(x - hw)}" y="${r1(y - hh)}" width="${r1(n.w)}" height="${r1(n.h)}" rx="${n.shape === "round" ? 16 : 4}" class="fl-node"/>`);
    parts.push(`<text x="${r1(x)}" y="${r1(y + 4.5)}" class="fl-label">${esc(n.label)}</text>`);
  }
  return `<svg class="mdflow" viewBox="${-pad} ${-pad} ${r1(w + 2 * pad)} ${r1(h + 2 * pad)}" width="${r1(w + 2 * pad)}" height="${r1(h + 2 * pad)}" role="img" aria-label="Flowchart">${parts.join("")}</svg>`;
}
