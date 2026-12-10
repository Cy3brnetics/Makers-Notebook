// Drag and drop on the canvas and the outline: where a drop lands.
// Pure geometry so it can be tested without a DOM.

export interface Rect {
  left: number;
  top: number;
  width: number;
  height: number;
}

export type Flow = "column" | "row" | "grid";

/**
 * The index a dragged item is inserted at among a container's children,
 * given their rectangles (in order) and the pointer. Columns compare y with
 * each child's middle, rows compare x, grids go by row then by x.
 */
export function dropIndex(flow: Flow, children: Rect[], x: number, y: number): number {
  if (!children.length) return 0;
  if (flow === "column") {
    const i = children.findIndex((r) => y < r.top + r.height / 2);
    return i < 0 ? children.length : i;
  }
  if (flow === "row") {
    const i = children.findIndex((r) => x < r.left + r.width / 2);
    return i < 0 ? children.length : i;
  }
  // grid: the first child on the pointer's row (or a later row) the pointer is before
  for (let i = 0; i < children.length; i++) {
    const r = children[i];
    if (y < r.top) return i; // above this row
    if (y <= r.top + r.height && x < r.left + r.width / 2) return i;
  }
  return children.length;
}

/** Where to draw the insertion line for `index` (in the container's coordinates). */
export function indicator(flow: Flow, children: Rect[], index: number, box: Rect): { x: number; y: number; w: number; h: number } {
  const vertical = flow !== "column";
  if (!children.length) return vertical ? { x: box.left + 4, y: box.top + 4, w: 2, h: Math.max(16, box.height - 8) } : { x: box.left + 4, y: box.top + 4, w: box.width - 8, h: 2 };
  const before = children[index];
  const after = children[index - 1];
  if (vertical) {
    const r = before ?? after!;
    const x = before ? before.left - 3 : after!.left + after!.width + 1;
    return { x, y: r.top, w: 2, h: r.height };
  }
  const y = before ? before.top - 3 : after!.top + after!.height + 1;
  return { x: box.left + 4, y, w: box.width - 8, h: 2 };
}

/**
 * Outline (tree) drops: on a row's top quarter = before it, bottom quarter =
 * after it, the middle = inside it when it is a container.
 */
export function treeDrop(rowTop: number, rowHeight: number, y: number, container: boolean): "before" | "inside" | "after" {
  const f = (y - rowTop) / Math.max(1, rowHeight);
  if (container && f > 0.25 && f < 0.75) return "inside";
  return f < 0.5 ? "before" : "after";
}

/**
 * Keyboard reorder: the new (parent-relative) index for moving an item up or
 * down among `count` siblings, or null when it cannot move.
 */
export function nudge(index: number, count: number, delta: -1 | 1): number | null {
  const next = index + delta;
  if (next < 0 || next >= count) return null;
  // move_node indexes count the item itself: moving down means inserting after the next sibling.
  return delta > 0 ? next + 1 : next;
}
