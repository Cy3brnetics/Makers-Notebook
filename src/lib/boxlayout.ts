// Compartment trees for Box studio: [] is one compartment, ["x"|"y", f, A, B] splits it.
export type Layout = [] | ["x" | "y", number, Layout, Layout];
export type Pathx = number[]; // child indexes (2 = A, 3 = B) from the root

export interface Cell { path: Pathx; x: number; y: number; w: number; h: number }
export interface Divider { path: Pathx; axis: "x" | "y"; at: number; span: number; fraction: number; x: number; y: number; w: number; h: number }

/** Cells and divider lines inside [x, y, w, h] (divider thickness t, same units). */
export function walk(node: Layout, x: number, y: number, w: number, h: number, t: number, path: Pathx = [], cells: Cell[] = [], divs: Divider[] = []): { cells: Cell[]; divs: Divider[] } {
  if (node.length !== 4) {
    cells.push({ path, x, y, w, h });
    return { cells, divs };
  }
  const [axis, f, a, b] = node;
  if (axis === "x") {
    const xs = x + w * f;
    divs.push({ path, axis, at: xs, span: w, fraction: f, x: xs - t / 2, y, w: t, h });
    walk(a, x, y, xs - x - t / 2, h, t, [...path, 2], cells, divs);
    walk(b, xs + t / 2, y, x + w - xs - t / 2, h, t, [...path, 3], cells, divs);
  } else {
    const ys = y + h * f;
    divs.push({ path, axis, at: ys, span: h, fraction: f, x, y: ys - t / 2, w, h: t });
    walk(a, x, y, w, ys - y - t / 2, t, [...path, 2], cells, divs);
    walk(b, x, ys + t / 2, w, y + h - ys - t / 2, t, [...path, 3], cells, divs);
  }
  return { cells, divs };
}

function clone(n: Layout): Layout {
  return JSON.parse(JSON.stringify(n)) as Layout;
}

function at(root: Layout, path: Pathx): Layout {
  let n: Layout = root;
  for (const i of path) n = (n as Layout[])[i] as Layout;
  return n;
}

function replace(root: Layout, path: Pathx, value: Layout): Layout {
  if (!path.length) return value;
  const r = clone(root);
  const parent = at(r, path.slice(0, -1)) as unknown as Layout[];
  parent[path[path.length - 1]] = value;
  return r;
}

/** Split a compartment in two (`x` = side by side, `y` = front/back). */
export function split(root: Layout, path: Pathx, axis: "x" | "y", f = 0.5): Layout {
  return replace(root, path, [axis, f, [], []]);
}

/** Remove a compartment: its sibling takes over the parent's space. */
export function remove(root: Layout, path: Pathx): Layout {
  if (!path.length) return root;
  const parentPath = path.slice(0, -1);
  const parent = at(root, parentPath);
  if (parent.length !== 4) return root;
  const sibling = path[path.length - 1] === 2 ? parent[3] : parent[2];
  return replace(root, parentPath, clone(sibling));
}

/** Move a divider to fraction f (clamped to 0.05-0.95). */
export function move(root: Layout, path: Pathx, f: number): Layout {
  const n = at(root, path);
  if (n.length !== 4) return root;
  const fraction = Math.round(Math.min(0.95, Math.max(0.05, f)) * 1000) / 1000;
  return fraction === n[1] ? root : replace(root, path, [n[0], fraction, n[2], n[3]]);
}

export function count(root: Layout): number {
  return root.length === 4 ? count(root[2]) + count(root[3]) : 1;
}
