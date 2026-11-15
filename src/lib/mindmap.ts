// Tidy horizontal tree layout for the Markdown mindmap.
// Leaves get consecutive rows; a parent is centred on its visible children.
import type { OutlineNode } from "./api";

export interface LaidOut {
  key: string;
  node: OutlineNode;
  depth: number;
  x: number;
  y: number;
  width: number;
  hiddenChildren: number;
  parentKey: string | null;
}

export interface Layout {
  nodes: LaidOut[];
  edges: { from: LaidOut; to: LaidOut }[];
  width: number;
  height: number;
}

export const ROW_H = 34;
export const COL_GAP = 48;
const CHAR_W = 7.2;
const PAD = 20;

export const nodeKey = (n: OutlineNode, path: string): string => (n.line === null ? "root" : `L${n.line}`) + path;

export function textWidth(text: string): number {
  return Math.min(320, Math.max(40, text.length * CHAR_W + PAD));
}

/** Count all descendants of a node. */
export function descendants(n: OutlineNode): number {
  return n.children.reduce((s, c) => s + 1 + descendants(c), 0);
}

export function layout(root: OutlineNode, folded: Set<number>, rootLabel = "root"): Layout {
  const nodes: LaidOut[] = [];
  const edges: { from: LaidOut; to: LaidOut }[] = [];
  // Max label width per depth, so columns line up.
  const colW: number[] = [];
  const measure = (n: OutlineNode, d: number): void => {
    colW[d] = Math.max(colW[d] ?? 0, textWidth(d === 0 && n.line === null ? rootLabel : n.text));
    if (n.line === null || !folded.has(n.line)) n.children.forEach((c) => measure(c, d + 1));
  };
  measure(root, 0);
  const colX: number[] = [];
  colW.forEach((w, i) => (colX[i] = i === 0 ? 0 : colX[i - 1] + colW[i - 1] + COL_GAP));

  let row = 0;
  const place = (n: OutlineNode, d: number, parent: LaidOut | null, path: string): LaidOut => {
    const isFolded = n.line !== null && folded.has(n.line);
    const kids = isFolded ? [] : n.children;
    const me: LaidOut = {
      key: nodeKey(n, path),
      node: n,
      depth: d,
      x: colX[d],
      y: 0,
      width: textWidth(d === 0 && n.line === null ? rootLabel : n.text),
      hiddenChildren: isFolded ? descendants(n) : 0,
      parentKey: parent?.key ?? null,
    };
    nodes.push(me);
    if (!kids.length) {
      me.y = row++ * ROW_H;
    } else {
      const placed = kids.map((c, i) => place(c, d + 1, me, `${path}.${i}`));
      me.y = (placed[0].y + placed[placed.length - 1].y) / 2;
      placed.forEach((c) => edges.push({ from: me, to: c }));
    }
    return me;
  };
  place(root, 0, null, "");
  const width = colX.length ? colX[colX.length - 1] + colW[colW.length - 1] : 0;
  return { nodes, edges, width, height: Math.max(1, row) * ROW_H };
}

/** True if `ancestor` contains the node at `line` (or is it). Prevents dropping a node into itself. */
export function contains(ancestor: OutlineNode, line: number): boolean {
  if (ancestor.line === line) return true;
  return ancestor.children.some((c) => contains(c, line));
}
