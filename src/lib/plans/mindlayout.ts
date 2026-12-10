// Deterministic mind-map layout for a plan tree (`plans_mindmap`).
//
// The goal sits at (0, 0). First-level branches go right or left (the
// backend's `side` hint, alternating), deeper levels continue outward. Each
// subtree gets a vertical band as tall as its leaves need, so siblings never
// overlap. Same tree + same collapsed set → same coordinates.
import type { MindNode, MindTree, Owner } from "../plansapi";

export interface LaidNode {
  id: string;
  title: string;
  parent: string | null;
  depth: number;
  side: "left" | "right" | "root";
  x: number;
  y: number;
  w: number;
  h: number;
  who: Owner | null;
  state: string | null;
  childCount: number;
  collapsed: boolean;
}

export interface LaidLink {
  from: string;
  to: string;
  /** SVG path ("M … C …"). */
  d: string;
}

export interface MindLayout {
  nodes: LaidNode[];
  links: LaidLink[];
  bounds: { x: number; y: number; w: number; h: number };
}

export const NODE_H = 30;
const ROW_GAP = 12;
const COL_GAP = 48;

/** Width from the title length (monospace-ish estimate, deterministic). */
export function nodeWidth(title: string, depth: number): number {
  const per = depth === 0 ? 8.2 : 7.2;
  return Math.round(Math.min(depth === 0 ? 300 : 240, Math.max(70, title.length * per + 28)));
}

/** Collapsed: the user's choice when set, else the backend's hint (finished branch). */
export function isCollapsed(n: MindNode, user: Map<string, boolean>): boolean {
  return n.children.length > 0 && (user.get(n.id) ?? n.collapsed) && n.depth > 0;
}

export function layoutMind(tree: MindTree, user: Map<string, boolean> = new Map()): MindLayout {
  const nodes: LaidNode[] = [];
  const links: LaidLink[] = [];
  const visible = (n: MindNode) => (isCollapsed(n, user) ? [] : n.children);

  const bandHeight = (n: MindNode): number => {
    const kids = visible(n);
    if (!kids.length) return NODE_H + ROW_GAP;
    return Math.max(NODE_H + ROW_GAP, kids.reduce((a, c) => a + bandHeight(c), 0));
  };

  const place = (n: MindNode, parent: LaidNode, side: "left" | "right", top: number): void => {
    const band = bandHeight(n);
    const w = nodeWidth(n.title, n.depth);
    const x = side === "right" ? parent.x + parent.w + COL_GAP : parent.x - COL_GAP - w;
    const y = top + band / 2 - NODE_H / 2;
    const me: LaidNode = { id: n.id, title: n.title, parent: parent.id, depth: n.depth, side, x, y, w, h: NODE_H, who: n.who, state: n.state, childCount: n.children.length, collapsed: isCollapsed(n, user) };
    nodes.push(me);
    const px = side === "right" ? parent.x + parent.w : parent.x;
    const cx = side === "right" ? x : x + w;
    const py = parent.y + parent.h / 2;
    const cy = y + NODE_H / 2;
    const mid = (px + cx) / 2;
    links.push({ from: parent.id, to: n.id, d: `M ${px} ${py} C ${mid} ${py}, ${mid} ${cy}, ${cx} ${cy}` });
    let t = top;
    for (const c of visible(n)) {
      place(c, me, side, t);
      t += bandHeight(c);
    }
  };

  const r = tree.root;
  const rw = nodeWidth(r.title, 0);
  const root: LaidNode = { id: r.id, title: r.title, parent: null, depth: 0, side: "root", x: -rw / 2, y: -NODE_H / 2, w: rw, h: NODE_H, who: r.who, state: r.state, childCount: r.children.length, collapsed: false };
  nodes.push(root);
  const right = r.children.filter((c, i) => (c.side ?? (i % 2 === 0 ? "right" : "left")) === "right");
  const left = r.children.filter((c, i) => (c.side ?? (i % 2 === 0 ? "right" : "left")) === "left");
  for (const [side, kids] of [["right", right], ["left", left]] as const) {
    const total = kids.reduce((a, c) => a + bandHeight(c), 0);
    let t = -total / 2;
    for (const c of kids) {
      place(c, root, side, t);
      t += bandHeight(c);
    }
  }
  const x0 = Math.min(...nodes.map((n) => n.x));
  const y0 = Math.min(...nodes.map((n) => n.y));
  const x1 = Math.max(...nodes.map((n) => n.x + n.w));
  const y1 = Math.max(...nodes.map((n) => n.y + n.h));
  return { nodes, links, bounds: { x: x0, y: y0, w: x1 - x0, h: y1 - y0 } };
}

/** Parent, children and siblings of a node, for keyboard navigation. */
export function neighbours(l: MindLayout, id: string): { parent: string | null; firstChild: string | null; prev: string | null; next: string | null } {
  const me = l.nodes.find((n) => n.id === id);
  if (!me) return { parent: null, firstChild: null, prev: null, next: null };
  const kids = l.nodes.filter((n) => n.parent === id);
  const sibs = l.nodes.filter((n) => n.parent === me.parent && n.side === me.side);
  const i = sibs.findIndex((n) => n.id === id);
  return { parent: me.parent, firstChild: kids[0]?.id ?? null, prev: sibs[i - 1]?.id ?? null, next: sibs[i + 1]?.id ?? null };
}
