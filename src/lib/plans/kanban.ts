// Kanban drag logic for the plan board. The backend (`move_card`) takes the
// target column and an index among that column's *other* cards, so the index
// computed here never counts the dragged card itself.
import type { Board, CardMove, GroupBy, Owner } from "../plansapi";

/**
 * Where a card dropped at `y` lands in a column: the number of cards (other
 * than the dragged one) whose vertical midpoint is above `y`.
 * `cards` are the column's cards in order with their measured rects.
 */
export function dropIndex(cards: { n: number; top: number; height: number }[], y: number, dragged: number): number {
  let i = 0;
  for (const c of cards) {
    if (c.n === dragged) continue;
    if (c.top + c.height / 2 < y) i++;
    else break;
  }
  return i;
}

/** Position of card `n` among the other cards of column `col` (or -1 when it is not there). */
export function indexAmongOthers(board: Board, col: string, n: number): number {
  const c = board.columns.find((x) => x.id === col);
  if (!c) return -1;
  return c.cards.findIndex((x) => x.n === n);
}

/** The move to send, or null when the card would land where it already is. */
export function cardMove(board: Board, n: number, from: string, to: string, index: number): CardMove | null {
  if (from === to && indexAmongOthers(board, to, n) === index) return null;
  return { n, from, to, index };
}

/**
 * Keyboard move: card `n` in column `from` one step in a direction.
 * Left/right go to the neighbouring column (keeping the row where possible),
 * up/down reorder within the column.
 */
export function keyMove(board: Board, n: number, from: string, dir: "left" | "right" | "up" | "down"): CardMove | null {
  const ci = board.columns.findIndex((c) => c.id === from);
  if (ci < 0) return null;
  const at = board.columns[ci].cards.findIndex((c) => c.n === n);
  if (at < 0) return null;
  if (dir === "up" || dir === "down") {
    const others = board.columns[ci].cards.length - 1;
    const to = dir === "up" ? at - 1 : at + 1;
    if (to < 0 || to > others) return null;
    return { n, from, to: from, index: to };
  }
  const cj = ci + (dir === "left" ? -1 : 1);
  const target = board.columns[cj];
  if (!target) return null;
  return { n, from, to: target.id, index: Math.min(at, target.cards.filter((c) => c.n !== n).length) };
}

/** Apply a move to a local copy for an optimistic redraw (the reply replaces it). */
export function applyLocal(board: Board, mv: CardMove): Board {
  const cols = board.columns.map((c) => ({ ...c, cards: [...c.cards] }));
  const src = cols.find((c) => c.id === mv.from) ?? cols.find((c) => c.cards.some((x) => x.n === mv.n));
  const dst = cols.find((c) => c.id === mv.to);
  if (!src || !dst) return board;
  const i = src.cards.findIndex((c) => c.n === mv.n);
  if (i < 0) return board;
  const [card] = src.cards.splice(i, 1);
  dst.cards.splice(Math.min(mv.index, dst.cards.length), 0, card);
  return { ...board, columns: cols };
}

/** Owner badge text: the human is "you". */
export function ownerBadge(who: Owner | null | undefined): string {
  return who === "ai" ? "AI" : who === "both" ? "both" : who === "human" ? "you" : "";
}

export const GROUPS: { id: GroupBy; label: string }[] = [
  { id: "state", label: "State" },
  { id: "owner", label: "Owner" },
  { id: "tag", label: "Tag" },
];
