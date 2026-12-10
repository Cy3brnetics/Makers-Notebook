import { describe, expect, it } from "vitest";
import { allNodes, applyOp, createdId, findNode, History, routeOf } from "./ops";
import { catalog, design } from "./fixtures";
import type { Op } from "./types";

const run = (ops: Op[]) => ops.reduce((d, op) => applyOp(d, op, catalog), design());

describe("ui builder ops", () => {
  it("adds nodes with deterministic ids and keeps the input unchanged", () => {
    const d0 = design();
    const d1 = applyOp(d0, { op: "add_node", parent: "page_1", type: "button" }, catalog);
    expect(d0.pages[0].root.children).toBeUndefined();
    expect(d1.pages[0].root.children!.map((n) => n.id)).toEqual(["button_1"]);
    const d2 = applyOp(d1, { op: "add_node", parent: "page_1", type: "button", index: 0 }, catalog);
    expect(d2.pages[0].root.children!.map((n) => n.id)).toEqual(["button_2", "button_1"]);
    expect(createdId(d1, d2)).toBe("button_2");
  });

  it("rejects mistakes the way the Rust side does", () => {
    const d = run([{ op: "add_node", parent: "page_1", type: "button", id: "b" }]);
    expect(() => applyOp(d, { op: "add_node", parent: "b", type: "text" }, catalog)).toThrow(/cannot hold children/);
    expect(() => applyOp(d, { op: "add_node", parent: "page_1", type: "buton" }, catalog)).toThrow(/unknown component/);
    expect(() => applyOp(d, { op: "set_prop", id: "b", prop: "lable", value: "x" }, catalog)).toThrow(/no prop/);
    expect(() => applyOp(d, { op: "set_style", id: "b", key: "gap", value: "huge" }, catalog)).toThrow(/token/);
    expect(applyOp(d, { op: "set_style", id: "b", key: "width", value: "120px" }, catalog).pages[0].root.children![0].style).toEqual({ width: "120px" });
    expect(() => applyOp(d, { op: "remove_node", id: "page_1" }, catalog)).toThrow();
    expect(() => applyOp(d, { op: "connect", id: "b", event: "change", handler: "" }, catalog)).toThrow(/no change event/);
  });

  it("moves within a parent using indexes from before the removal, and never into itself", () => {
    const d = run([
      { op: "add_node", parent: "page_1", type: "stack", id: "a" },
      { op: "add_node", parent: "page_1", type: "text", id: "t1" },
      { op: "add_node", parent: "page_1", type: "text", id: "t2" },
      { op: "add_node", parent: "a", type: "button", id: "inner" },
    ]);
    const moved = applyOp(d, { op: "move_node", id: "t1", parent: "page_1", index: 3 }, catalog);
    expect(moved.pages[0].root.children!.map((n) => n.id)).toEqual(["a", "t2", "t1"]);
    expect(() => applyOp(d, { op: "move_node", id: "a", parent: "inner" }, catalog)).toThrow(/itself/);
    const into = applyOp(d, { op: "move_node", id: "t2", parent: "a", index: 0 }, catalog);
    expect(findNode(into, "a")!.children!.map((n) => n.id)).toEqual(["t2", "inner"]);
  });

  it("duplicates with fresh ids, and unbinds/disconnects on removal of state and handlers", () => {
    let d = run([
      { op: "add_node", parent: "page_1", type: "stack", id: "a" },
      { op: "add_node", parent: "a", type: "slider", id: "s" },
      { op: "add_state", name: "level", type: "int", default: 3 },
      { op: "bind", id: "s", prop: "value", var: "level" },
      { op: "add_handler", kind: "gpio_write", params: { pin: 4, mode: "pwm", var: "level" } },
      { op: "connect", id: "s", event: "change", handler: "h_1" },
    ]);
    d = applyOp(d, { op: "duplicate_node", id: "a" }, catalog);
    const copy = d.pages[0].root.children![1];
    expect(copy.id).toBe("stack_1");
    expect(copy.children![0]).toMatchObject({ id: "slider_1", bindings: { value: "level" } });
    d = applyOp(d, { op: "remove_state", name: "level" }, catalog);
    expect(findNode(d, "s")!.bindings).toBeUndefined();
    d = applyOp(d, { op: "remove_handler", id: "h_1" }, catalog);
    expect(findNode(d, "s")!.events).toBeUndefined();
    expect(() => applyOp(d, { op: "add_state", name: "Bad", type: "bool" }, catalog)).toThrow(/lower_snake_case/);
  });

  it("undoes and redoes through the history, and a failed op leaves it alone", () => {
    const h = new History();
    let d = design();
    d = h.apply(d, { op: "add_node", parent: "page_1", type: "button", id: "b" }, catalog);
    d = h.apply(d, { op: "set_prop", id: "b", prop: "label", value: "Go" }, catalog);
    expect(() => h.apply(d, { op: "set_prop", id: "nope", prop: "label", value: "x" }, catalog)).toThrow();
    expect(h.log.map((o) => o.op)).toEqual(["add_node", "set_prop"]);
    d = h.undo(d)!;
    expect(findNode(d, "b")!.props).toBeUndefined();
    d = h.undo(d)!;
    expect(findNode(d, "b")).toBeUndefined();
    expect(h.undo(d)).toBeNull();
    expect(h.canRedo).toBe(true);
    d = h.redo(d)!;
    d = h.redo(d)!;
    expect(findNode(d, "b")!.props).toEqual({ label: "Go" });
    expect(h.redo(d)).toBeNull();
    // A new op after an undo drops the redo branch.
    d = h.undo(d)!;
    d = h.apply(d, { op: "set_prop", id: "b", prop: "variant", value: "danger" }, catalog);
    expect(h.canRedo).toBe(false);
  });

  it("adds pages with their own root", () => {
    const d = applyOp(design(), { op: "add_page", title: "Settings" }, catalog);
    expect(d.pages[1]).toMatchObject({ id: "page_2", title: "Settings", root: { id: "page_2_root_1", type: "page" } });
    expect(() => applyOp(design(), { op: "remove_page", id: "main" }, catalog)).toThrow(/at least one/);
  });
});

describe("ui builder app ops", () => {
  it("edits routes and refuses bad or duplicate paths", () => {
    let d = applyOp(design(), { op: "add_page", title: "Item" }, catalog);
    expect(routeOf(d, "main")).toBe("/");
    expect(routeOf(d, "page_2")).toBe("/page-2");
    d = applyOp(d, { op: "set_page", id: "page_2", path: "/items/:id", hidden: true, layout: false }, catalog);
    expect(d.pages[1]).toMatchObject({ path: "/items/:id", hidden: true, layout: false });
    expect(() => applyOp(d, { op: "set_page", id: "main", path: "items" }, catalog)).toThrow(/must look like/);
    expect(() => applyOp(d, { op: "set_page", id: "main", path: "/items/:id" }, catalog)).toThrow(/already uses/);
    expect(() => applyOp(d, { op: "set_page", id: "main", path: "/<x>" }, catalog)).toThrow();
  });

  it("turns layout slots on and off; their nodes join the tree", () => {
    let d = applyOp(design(), { op: "set_shell", slot: "header", enabled: true }, catalog);
    expect(d.shell?.header).toEqual({ id: "shell_header", type: "slot" });
    d = applyOp(d, { op: "add_node", parent: "shell_header", type: "button", id: "menu_btn" }, catalog);
    expect(allNodes(d).map((n) => n.id)).toContain("menu_btn");
    expect(() => applyOp(d, { op: "remove_node", id: "shell_header" }, catalog)).toThrow(/layout slot/);
    expect(() => applyOp(d, { op: "set_shell", slot: "aside", enabled: true }, catalog)).toThrow(/unknown layout slot/);
    d = applyOp(d, { op: "set_shell", slot: "header", enabled: false }, catalog);
    expect(d.shell).toBeUndefined();
  });

  it("sets and clears responsive tokens", () => {
    let d = applyOp(design(), { op: "add_node", parent: "page_1", type: "stack", id: "s" }, catalog);
    d = applyOp(d, { op: "set_responsive", id: "s", bp: "sm", key: "direction", value: "column" }, catalog);
    expect(findNode(d, "s")!.responsive).toEqual({ sm: { direction: "column" } });
    expect(() => applyOp(d, { op: "set_responsive", id: "s", bp: "xl", key: "direction", value: "row" }, catalog)).toThrow(/breakpoint/);
    expect(() => applyOp(d, { op: "set_responsive", id: "s", bp: "sm", key: "direction", value: "diagonal" }, catalog)).toThrow(/token/);
    d = applyOp(d, { op: "set_responsive", id: "s", bp: "sm", key: "direction", value: "" }, catalog);
    expect(findNode(d, "s")!.responsive).toBeUndefined();
  });

  it("edits collections, fields and seed", () => {
    let d = applyOp(design(), { op: "add_collection", name: "parts", fields: [{ name: "name", type: "text", required: true }] }, catalog);
    expect(() => applyOp(d, { op: "add_collection", name: "parts", fields: [] }, catalog)).toThrow(/already exists/);
    expect(() => applyOp(d, { op: "add_collection", name: "Bad Name", fields: [] }, catalog)).toThrow(/lower_snake_case/);
    d = applyOp(d, { op: "add_field", collection: "parts", field: { name: "qty", type: "int", min: 0 } }, catalog);
    expect(() => applyOp(d, { op: "add_field", collection: "parts", field: { name: "kind", type: "enum" } }, catalog)).toThrow(/needs options/);
    expect(() => applyOp(d, { op: "add_field", collection: "parts", field: { name: "id", type: "int" } }, catalog)).toThrow();
    d = applyOp(d, { op: "set_seed", collection: "parts", records: [{ name: "R1", qty: 5 }] }, catalog);
    d = applyOp(d, { op: "remove_field", collection: "parts", name: "qty" }, catalog);
    expect(d.collections![0]).toEqual({ name: "parts", fields: [{ name: "name", type: "text", required: true }], seed: [{ name: "R1" }] });
    d = applyOp(d, { op: "set_backend", backend: "node-express" }, catalog);
    expect(d.backend).toBe("node-express");
    d = applyOp(d, { op: "set_theme", preset: "brand", hue: 120, mode: "auto" }, catalog);
    expect(d.theme).toMatchObject({ preset: "brand", hue: 120, mode: "auto" });
    expect(() => applyOp(d, { op: "set_theme", hue: 400 }, catalog)).toThrow(/hue/);
  });
});
