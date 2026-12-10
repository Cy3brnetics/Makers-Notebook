import { describe, expect, it } from "vitest";
import type { Board, Card } from "../plansapi";
import { applyLocal, cardMove, dropIndex, keyMove, ownerBadge } from "./kanban";

const card = (n: number, state = "todo"): Card => ({ id: `s${n}`, n, title: `Step ${n}`, who: "human", state, tags: [], ready: true, waiting: null, blocked_reason: null, risk: null });
const board: Board = {
  group_by: "state",
  columns: [
    { id: "todo", title: "Todo", cards: [card(1), card(2), card(3)] },
    { id: "doing", title: "Doing", cards: [card(4, "doing")] },
    { id: "done", title: "Done", cards: [] },
  ],
};
// Cards 40px tall, stacked from y=100.
const rects = [1, 2, 3].map((n, i) => ({ n, top: 100 + i * 40, height: 40 }));

describe("kanban drop index", () => {
  it("counts the other cards above the pointer", () => {
    expect(dropIndex(rects, 90, 9)).toBe(0);
    expect(dropIndex(rects, 125, 9)).toBe(1);
    expect(dropIndex(rects, 300, 9)).toBe(3);
  });

  it("never counts the dragged card", () => {
    // Dragging card 1 down past card 2's midpoint: index among [2, 3] is 1.
    expect(dropIndex(rects, 165, 1)).toBe(1);
    // Card 2 dropped where it is: card 1 above, so index 1 = unchanged.
    expect(dropIndex(rects, 150, 2)).toBe(1);
  });

  it("turns a drop into a move, or nothing when unchanged", () => {
    expect(cardMove(board, 2, "todo", "todo", 1)).toBeNull();
    expect(cardMove(board, 2, "todo", "todo", 0)).toEqual({ n: 2, from: "todo", to: "todo", index: 0 });
    expect(cardMove(board, 2, "todo", "doing", 1)).toEqual({ n: 2, from: "todo", to: "doing", index: 1 });
  });

  it("moves with the keyboard", () => {
    expect(keyMove(board, 2, "todo", "up")).toEqual({ n: 2, from: "todo", to: "todo", index: 1 - 1 });
    expect(keyMove(board, 2, "todo", "down")).toEqual({ n: 2, from: "todo", to: "todo", index: 2 });
    expect(keyMove(board, 3, "todo", "down")).toBeNull();
    expect(keyMove(board, 1, "todo", "left")).toBeNull();
    // Row kept where possible, clamped to the target's length.
    expect(keyMove(board, 3, "todo", "right")).toEqual({ n: 3, from: "todo", to: "doing", index: 1 });
    expect(keyMove(board, 4, "doing", "right")).toEqual({ n: 4, from: "doing", to: "done", index: 0 });
  });

  it("applies a move locally for an optimistic redraw", () => {
    const b = applyLocal(board, { n: 1, from: "todo", to: "doing", index: 0 });
    expect(b.columns[0].cards.map((c) => c.n)).toEqual([2, 3]);
    expect(b.columns[1].cards.map((c) => c.n)).toEqual([1, 4]);
    // The original is untouched.
    expect(board.columns[0].cards.map((c) => c.n)).toEqual([1, 2, 3]);
    const within = applyLocal(board, { n: 1, from: "todo", to: "todo", index: 2 });
    expect(within.columns[0].cards.map((c) => c.n)).toEqual([2, 3, 1]);
  });

  it("labels owners from the human's side", () => {
    expect(ownerBadge("human")).toBe("you");
    expect(ownerBadge("ai")).toBe("AI");
    expect(ownerBadge("both")).toBe("both");
    expect(ownerBadge(null)).toBe("");
  });
});
