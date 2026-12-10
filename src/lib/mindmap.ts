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
  label: string;
  badges: Badge[];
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

export const nodeKey = (n: OutlineNode, path: string): string => (n.line === null ? "root" : `L${n.line}`) + path;

interface Badge {
  kind: "part" | "tag" | "wiki" | "image";
  label: string;
  target: string;
  x: number;
  width: number;
}

export function nodeDisplay(text: string, checked: boolean | null = null) {
  const badges: Badge[] = [];
  const tokens = /!\[([^\]]*)\]\(([^()\s]+)\)|(!?)\[\[([^\]]+)\]\]|(?<!\S)([@#][\p{L}\p{N}_-]+)/gu;
  const label = text.replace(tokens, (raw, alt, path, embed, wiki, chip) => {
    const [target, alias] = String(wiki ?? "").split("|");
    const image = path || embed;
    const src = path || target;
    if (image && (!/\.(?:png|jpe?g|gif|webp)$/i.test(src) || /^(?:[a-z]+:|\/\/)/i.test(src))) return raw;
    const kind = image ? "image" : wiki ? "wiki" : chip.startsWith("@") ? "part" : "tag";
    const title = image ? alt || alias || src : wiki ? alias || target : chip;
    badges.push({ kind, target: image ? src : wiki ? target : chip, label: title, x: 0, width: image ? 25 : title.length * CHAR_W + 12 });
    return "";
  }).trim().replace(/\s+/g, " ");
  const display = (checked === null ? "" : checked ? "☑ " : "☐ ") + label;
  let x = 10 + display.length * CHAR_W;
  for (const b of badges) {
    b.x = x + 4;
    x = b.x + b.width;
  }
  return { label: display, badges, width: Math.max(40, x + 10) };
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
  const displays = new Map<OutlineNode, ReturnType<typeof nodeDisplay>>();
  const measure = (n: OutlineNode, d: number): void => {
    const display = nodeDisplay(d === 0 && n.line === null ? rootLabel : n.text, n.checked);
    displays.set(n, display);
    colW[d] = Math.max(colW[d] ?? 0, display.width);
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
      ...displays.get(n)!,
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
