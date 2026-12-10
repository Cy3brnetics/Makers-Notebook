import { describe, expect, it } from "vitest";
import { blockAt, dropBlock, fromBlocks, insertBlock, moveBlock, newBlock, removeBlock, toBlocks, type Block, type Script } from "./blocks";
import { STARTERS } from "./catalog";
import { addNode, connect, newFlow } from "./graph";
import type { Flow } from "./types";

const edgeSet = (f: Flow) => f.edges.map((e) => `${e.from}->${e.to}`).sort();
const ids = (f: Flow) => [...f.triggers, ...f.nodes].map((n) => n.id).sort();
const names = (list: Block[]) => list.map((b) => b.node);

function scripts(f: Flow): Script[] {
  const v = toBlocks(f);
  if (!v.ok) throw new Error(v.reason);
  return v.scripts;
}

describe("Scratch-style block view", () => {
  it("round-trips every starter losslessly", () => {
    for (const s of STARTERS) {
      const v = toBlocks(s.flow);
      expect(v.ok, `${s.id}: ${v.ok ? "" : v.reason}`).toBe(true);
      if (!v.ok) continue;
      const back = fromBlocks(s.flow, v.scripts);
      expect(edgeSet(back), s.id).toEqual(edgeSet(s.flow));
      expect(ids(back), s.id).toEqual(ids(s.flow));
      expect(back.nodes.find((n) => n.id === s.flow.nodes[0].id)).toEqual(s.flow.nodes.find((n) => n.id === s.flow.nodes[0].id));
    }
  });

  it("shows events on top, stacks below, loops as C blocks", () => {
    const f = STARTERS.find((s) => s.id === "find_one_fix_one")!.flow;
    const sc = scripts(f);
    expect(sc.length).toBe(1);
    expect(sc[0].hats).toEqual(["on_fail", "on_save"]);
    expect(names(sc[0].blocks)).toEqual(["rounds", "report"]);
    const loop = sc[0].blocks[0];
    expect(loop.shape).toBe("c");
    expect(loop.mouths.map((m) => m.port)).toEqual(["body"]);
    expect(names(loop.mouths[0].blocks)).toEqual(["sweep", "verify", "result"]);
    expect(loop.mouths[0].blocks[2].feeds).toBe(true);
  });

  it("puts branches in mouths, an empty mouth can feed the loop", () => {
    let f = newFlow("b");
    f = addNode(f, "trigger.manual", { id: "go" }).flow;
    f = addNode(f, "logic.loop_until", { id: "again" }).flow;
    f = addNode(f, "logic.if", { id: "check", params: { condition: "msg.ok" } }).flow;
    f = addNode(f, "data.compute", { id: "fix", params: { expr: "msg" } }).flow;
    for (const [a, b] of [["go.out", "again.in"], ["again.body", "check.in"], ["check.then", "fix.in"], ["fix.out", "again.next"], ["check.else", "again.next"]]) f = connect(f, a, b);
    const sc = scripts(f);
    const check = sc[0].blocks[0].mouths[0].blocks[0];
    expect(check.shape).toBe("if_else");
    expect(check.mouths.map((m) => [m.port, names(m.blocks), !!m.feeds])).toEqual([["then", ["fix"], false], ["else", [], true]]);
    expect(edgeSet(fromBlocks(f, sc))).toEqual(edgeSet(f));
  });

  it("refuses graphs that are not trees, with a reason", () => {
    let f = newFlow("join");
    f = addNode(f, "trigger.manual", { id: "go" }).flow;
    for (const id of ["a", "b"]) f = addNode(f, "data.compute", { id, params: { expr: "1" } }).flow;
    f = addNode(f, "logic.merge", { id: "join", params: { mode: "all" } }).flow;
    for (const [x, y] of [["go.out", "a.in"], ["go.out", "b.in"], ["a.out", "join.in1"], ["b.out", "join.in2"]]) f = connect(f, x, y);
    const v = toBlocks(f);
    expect(v.ok).toBe(false);
    if (!v.ok) expect(v.reason).toMatch(/node view/);
  });

  it("keeps loose chains as scripts without an event", () => {
    let f = newFlow("loose");
    f = addNode(f, "data.compute", { id: "x", params: { expr: "1" } }).flow;
    f = addNode(f, "human.notify", { id: "y" }).flow;
    f = connect(f, "x", "y");
    const sc = scripts(f);
    expect(sc).toEqual([{ hats: [], blocks: [{ node: "x", shape: "stack", mouths: [] }, { node: "y", shape: "stack", mouths: [] }] }]);
  });

  it("edits blocks and turns them back into wires", () => {
    const base = STARTERS.find((s) => s.id === "find_one_fix_one")!.flow;
    // remove verify from the loop body: sweep now feeds result directly
    const r = removeBlock(scripts(base), { script: 0, path: [[0, 0]], index: 1 });
    expect(r.removed.node).toBe("verify");
    let f = fromBlocks(base, r.scripts);
    expect(edgeSet(f)).toContain("sweep.out->result.in");
    expect(ids(f)).not.toContain("verify");
    // a new block from the palette goes after report
    let before = scripts(f);
    f = addNode(f, "human.notify", { id: "also" }).flow;
    let sc = insertBlock(before, { script: 0, path: [], index: 2 }, newBlock(f, "also"));
    f = fromBlocks(f, sc);
    expect(edgeSet(f)).toContain("report.out->also.in");
    // the end of a loop body keeps feeding the loop when a block is added after it
    before = scripts(f);
    f = addNode(f, "human.notify", { id: "more" }).flow;
    sc = insertBlock(before, { script: 0, path: [[0, 0]], index: 2 }, newBlock(f, "more"));
    f = fromBlocks(f, sc);
    expect(edgeSet(f)).toContain("result.out->more.in");
    expect(edgeSet(f)).toContain("more.out->rounds.next");
    expect(edgeSet(f)).not.toContain("result.out->rounds.next");
    // move sweep out of the loop, between report and also
    sc = moveBlock(scripts(f), { script: 0, path: [[0, 0]], index: 0 }, { script: 0, path: [], index: 2 });
    f = fromBlocks(f, sc);
    expect(edgeSet(f)).toContain("rounds.body->result.in");
    expect(edgeSet(f)).toContain("report.out->sweep.in");
    expect(edgeSet(f)).toContain("sweep.out->also.in");
    expect(blockAt(sc, { script: 0, path: [], index: 2 })!.feeds).toBeFalsy();
  });
});

describe("drag and drop between blocks", () => {
  const nightly = () => STARTERS.find((s) => s.id === "nightly_sweep_cleanup")!.flow;
  const fix = () => STARTERS.find((s) => s.id === "find_one_fix_one")!.flow;

  it("reads the drop slot as it was before the drag", () => {
    // nightly: [sweep, leftovers, any_left{then: [approve{...}], else: [clean]}]
    const sc = scripts(nightly());
    expect(names(sc[0].blocks)).toEqual(["sweep", "leftovers", "any_left"]);
    // drag leftovers (index 1) into the else mouth of any_left (index 2, mouth 1), before clean
    const out = dropBlock(sc, { script: 0, path: [], index: 1 }, { script: 0, path: [[2, 1]], index: 0 })!;
    expect(names(out[0].blocks)).toEqual(["sweep", "any_left"]);
    expect(names(out[0].blocks[1].mouths[1].blocks)).toEqual(["leftovers", "clean"]);
    // same list, moving down: the gap after any_left (index 3 before the drag)
    const down = dropBlock(sc, { script: 0, path: [], index: 0 }, { script: 0, path: [], index: 3 })!;
    expect(names(down[0].blocks)).toEqual(["leftovers", "any_left", "sweep"]);
    // into a loop body: report goes between sweep and verify
    const body = dropBlock(scripts(fix()), { script: 0, path: [], index: 1 }, { script: 0, path: [[0, 0]], index: 1 })!;
    expect(names(body[0].blocks)).toEqual(["rounds"]);
    expect(names(body[0].blocks[0].mouths[0].blocks)).toEqual(["sweep", "report", "verify", "result"]);
  });

  it("refuses to drop a block into itself", () => {
    expect(dropBlock(scripts(fix()), { script: 0, path: [], index: 0 }, { script: 0, path: [[0, 0]], index: 0 })).toBeNull();
    const sc = scripts(nightly());
    expect(dropBlock(sc, { script: 0, path: [], index: 2 }, { script: 0, path: [[2, 0]], index: 0 })).toBeNull();
    expect(dropBlock(sc, { script: 0, path: [], index: 2 }, { script: 0, path: [[2, 0], [0, 0]], index: 0 })).toBeNull();
  });
});
