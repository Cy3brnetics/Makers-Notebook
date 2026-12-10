// The Scratch-style block view of a flow. The same flow, shown as scripts:
// an event (hat) on top, a stack of blocks below, loops / try / retry as
// C-shaped blocks holding their body, if / switch / approval with one mouth
// per branch. Tree-shaped flows convert both ways losslessly; anything else
// (a merge, a fan-out, a wire into a second input) stays in the node view.
//
// `feeds` marks the end of a loop body: that block's output (or the empty
// branch's port) is wired into the enclosing container's `next` port.
import { continuationPort, firstInput, isLoopBack, outputPorts, spec } from "./catalog";
import { edgesFrom, edgesInto, findNode, parsePort } from "./graph";
import type { BlockShape, Flow, FlowEdge, FlowNode } from "./types";

export interface Mouth {
  port: string;
  label: string;
  blocks: Block[];
  /** Empty branch whose port wires into the loop's next. */
  feeds?: boolean;
}

export interface Block {
  node: string;
  shape: BlockShape;
  mouths: Mouth[];
  feeds?: boolean;
}

export interface Script {
  /** Trigger ids on top ([] for a loose stack). */
  hats: string[];
  blocks: Block[];
}

export type BlockView = { ok: true; scripts: Script[] } | { ok: false; reason: string; at?: string };

const BODY_LABEL: Record<string, string> = {
  "logic.for_each": "for each item",
  "logic.loop_until": "repeat",
  "logic.retry": "attempt",
  "logic.try": "try",
};

export function mouthLabel(n: FlowNode, port: string): string {
  if (port === "body") return BODY_LABEL[n.type] ?? "do";
  if (port === "failed") return "if it still fails";
  if (port === "catch") return "on error";
  if (port === "escalate") return "too hard: escalate";
  return port.replace(/_/g, " ");
}

function mouthPorts(n: FlowNode): string[] {
  const s = spec(n.type);
  if (!s) return [];
  if (s.block === "c") return ["body", ...outputPorts(n).filter((p) => p !== "body" && p !== "done")];
  if (s.block === "if_else" || s.block === "switch") return outputPorts(n);
  return [];
}

/** A fresh block for a node (empty mouths). */
export function newBlock(f: Flow, id: string): Block {
  const n = findNode(f, id);
  if (!n) throw new Error(`unknown node ${id}`);
  const s = spec(n.type);
  return { node: id, shape: s?.block ?? "stack", mouths: mouthPorts(n).map((port) => ({ port, label: mouthLabel(n, port), blocks: [] })) };
}

class NotTree extends Error {
  constructor(
    reason: string,
    public at?: string,
  ) {
    super(reason);
  }
}

/** The flow as scripts, or why it cannot be shown as blocks. */
export function toBlocks(f: Flow): BlockView {
  try {
    return { ok: true, scripts: buildScripts(f) };
  } catch (e) {
    if (e instanceof NotTree) return { ok: false, reason: `${e.message}. Open it in the node view.`, at: e.at };
    throw e;
  }
}

function buildScripts(f: Flow): Script[] {
  const loopBack = (e: FlowEdge) => {
    const t = parsePort(e.to);
    const n = findNode(f, t.node);
    return !!n && isLoopBack(n, t.port ?? "");
  };
  // every output port wires to at most one place
  for (const n of [...f.triggers, ...f.nodes]) {
    for (const p of new Set(edgesFrom(f, n.id).map((e) => parsePort(e.from).port))) {
      if (edgesFrom(f, n.id, p ?? "").length > 1) throw new NotTree(`${n.id}.${p} sends to several places`, n.id);
    }
  }
  // each node has one parent (or only triggers above it, or none)
  const parents = new Map<string, FlowEdge[]>();
  for (const n of f.nodes) {
    const ins = edgesInto(f, n.id).filter((e) => !loopBack(e));
    const fromTriggers = ins.filter((e) => f.triggers.some((t) => t.id === parsePort(e.from).node));
    if (ins.length > 1 && fromTriggers.length !== ins.length) throw new NotTree(`${n.id} has several inputs (it joins branches)`, n.id);
    for (const e of ins) {
      if (parsePort(e.to).port !== firstInput(n)) throw new NotTree(`${n.id} is wired into its ${parsePort(e.to).port} input`, n.id);
    }
    parents.set(n.id, ins);
  }
  const visited = new Set<string>();

  const chain = (start: string, container: string | null): Block[] => {
    const out: Block[] = [];
    let cur: string | null = start;
    while (cur) {
      if (visited.has(cur)) throw new NotTree(`${cur} is reached twice`, cur);
      visited.add(cur);
      const n = findNode(f, cur)!;
      const s = spec(n.type);
      const block: Block = { node: cur, shape: s?.block ?? "stack", mouths: [] };
      for (const port of mouthPorts(n)) {
        const inner = s?.block === "c" && port === "body" ? cur : container;
        const m: Mouth = { port, label: mouthLabel(n, port), blocks: [] };
        const es = edgesFrom(f, cur, port);
        if (es.length) {
          const t = parsePort(es[0].to);
          if (loopBack(es[0])) {
            if (t.node !== inner || port === "body") throw new NotTree(`${cur}.${port} wires into ${t.node}.${t.port}`, cur);
            m.feeds = true;
          } else {
            m.blocks = chain(t.node, inner);
          }
        }
        block.mouths.push(m);
      }
      out.push(block);
      const cport = continuationPort(n);
      const es = cport ? edgesFrom(f, cur, cport) : [];
      if (!cport && edgesFrom(f, cur).some((e) => !mouthPorts(n).includes(parsePort(e.from).port ?? ""))) throw new NotTree(`${cur} has wires the block view cannot show`, cur);
      if (!es.length) break;
      const t = parsePort(es[0].to);
      if (loopBack(es[0])) {
        if (t.node !== container) throw new NotTree(`${cur} wires into ${t.node}.${t.port} from outside its body`, cur);
        block.feeds = true;
        break;
      }
      if ((parents.get(t.node) ?? []).length !== 1) throw new NotTree(`${t.node} has several inputs`, t.node);
      cur = t.node;
    }
    return out;
  };

  const scripts: Script[] = [];
  // hats grouped by the node they start
  const byRoot = new Map<string, string[]>();
  const empty: string[] = [];
  for (const t of [...f.triggers].sort((a, b) => (a.id < b.id ? -1 : 1))) {
    const es = edgesFrom(f, t.id);
    if (!es.length) empty.push(t.id);
    else {
      const root = parsePort(es[0].to).node;
      const fromAll = parents.get(root) ?? [];
      if (fromAll.some((e) => !f.triggers.some((x) => x.id === parsePort(e.from).node))) throw new NotTree(`${root} has several inputs`, root);
      byRoot.set(root, [...(byRoot.get(root) ?? []), t.id]);
    }
  }
  const roots = [...byRoot.entries()].sort((a, b) => (a[1][0] < b[1][0] ? -1 : 1));
  for (const [root, hats] of roots) scripts.push({ hats, blocks: chain(root, null) });
  for (const t of empty) scripts.push({ hats: [t], blocks: [] });
  // loose stacks: nodes with no parent
  for (const n of [...f.nodes].sort((a, b) => (a.id < b.id ? -1 : 1))) {
    if (!visited.has(n.id) && (parents.get(n.id) ?? []).length === 0) scripts.push({ hats: [], blocks: chain(n.id, null) });
  }
  const left = f.nodes.filter((n) => !visited.has(n.id));
  if (left.length) throw new NotTree(`${left[0].id} sits in a cycle`, left[0].id);
  return scripts;
}

/** Rebuild the wires from the scripts. Nodes and triggers that are no
 *  longer in any script are removed; params and positions are kept. */
export function fromBlocks(f: Flow, scripts: Script[]): Flow {
  const edges: FlowEdge[] = [];
  const used = new Set<string>();
  const node = (id: string) => findNode(f, id);
  const into = (id: string) => `${id}.${firstInput(node(id)!) ?? "in"}`;
  const list = (blocks: Block[], container: string | null) => {
    blocks.forEach((b, i) => {
      const n = node(b.node);
      if (!n) return;
      used.add(b.node);
      for (const m of b.mouths) {
        const inner = b.shape === "c" && m.port === "body" ? b.node : container;
        if (m.blocks.length) {
          edges.push({ from: `${b.node}.${m.port}`, to: into(m.blocks[0].node) });
          list(m.blocks, inner);
        } else if (m.feeds && inner && m.port !== "body") {
          edges.push({ from: `${b.node}.${m.port}`, to: `${inner}.next` });
        }
      }
      const cport = continuationPort(n);
      if (!cport) return;
      if (i + 1 < blocks.length) edges.push({ from: `${b.node}.${cport}`, to: into(blocks[i + 1].node) });
      else if (b.feeds && container) edges.push({ from: `${b.node}.${cport}`, to: `${container}.next` });
    });
  };
  for (const s of scripts) {
    for (const h of s.hats) {
      used.add(h);
      if (s.blocks.length && node(s.blocks[0].node)) edges.push({ from: `${h}.out`, to: into(s.blocks[0].node) });
    }
    list(s.blocks, null);
  }
  const key = (e: FlowEdge) => `${e.from}->${e.to}`;
  const unique = [...new Map(edges.map((e) => [key(e), e])).values()].sort((a, b) => (key(a) < key(b) ? -1 : key(a) > key(b) ? 1 : 0));
  return { ...f, triggers: f.triggers.filter((t) => used.has(t.id)), nodes: f.nodes.filter((n) => used.has(n.id)), edges: unique };
}

// ---------------------------------------------------------------- editing

/** Where a list of blocks lives: a script, then (block index, mouth index) pairs. */
export interface Slot {
  script: number;
  path: [number, number][];
  index: number;
}

interface ListRef {
  list: Block[];
  /** The block owning this list (if a mouth), and whether the list is a C body. */
  owner: Block | null;
  mouth: Mouth | null;
}

function listRef(scripts: Script[], script: number, path: [number, number][]): ListRef {
  let list = scripts[script]?.blocks;
  if (!list) throw new Error(`no script ${script}`);
  let owner: Block | null = null;
  let mouth: Mouth | null = null;
  for (const [bi, mi] of path) {
    owner = list[bi];
    mouth = owner?.mouths[mi] ?? null;
    if (!owner || !mouth) throw new Error("bad block path");
    list = mouth.blocks;
  }
  return { list, owner, mouth };
}

/** Inside a loop body (directly or through branches): its end feeds the loop. */
function inBody(scripts: Script[], script: number, path: [number, number][]): boolean {
  let list = scripts[script].blocks;
  let body = false;
  for (const [bi, mi] of path) {
    const b = list[bi];
    const m = b.mouths[mi];
    if (b.shape === "c") body = m.port === "body";
    list = m.blocks;
  }
  return body;
}

const canFeed = (b: Block) => b.shape === "stack" || b.shape === "c";

export function blockAt(scripts: Script[], at: Slot): Block | undefined {
  return listRef(scripts, at.script, at.path).list[at.index];
}

/** Insert a block at a slot. At the end of a loop body it takes over feeding the loop. */
export function insertBlock(scripts: Script[], at: Slot, block: Block): Script[] {
  const out: Script[] = structuredClone(scripts);
  const r = listRef(out, at.script, at.path);
  const b: Block = structuredClone(block);
  delete b.feeds;
  const index = Math.max(0, Math.min(at.index, r.list.length));
  const atEnd = index === r.list.length;
  const last = r.list[r.list.length - 1];
  if (atEnd && last?.feeds && canFeed(b)) {
    delete last.feeds;
    b.feeds = true;
  } else if (atEnd && !last && r.mouth?.feeds && canFeed(b)) {
    delete r.mouth.feeds;
    b.feeds = true;
  } else if (atEnd && !last && inBody(out, at.script, at.path) && r.owner?.shape === "c" && canFeed(b)) {
    b.feeds = true;
  }
  r.list.splice(index, 0, b);
  return out;
}

/** Remove a block (with what is inside it). The previous block takes over feeding the loop. */
export function removeBlock(scripts: Script[], at: Slot): { scripts: Script[]; removed: Block } {
  const out: Script[] = structuredClone(scripts);
  const r = listRef(out, at.script, at.path);
  const [removed] = r.list.splice(at.index, 1);
  if (!removed) throw new Error("no block there");
  if (removed.feeds && at.index === r.list.length) {
    const prev = r.list[r.list.length - 1];
    if (prev && canFeed(prev)) prev.feeds = true;
    else if (!prev && r.mouth && r.owner?.shape !== "c") r.mouth.feeds = true;
  }
  return { scripts: out, removed };
}

/** Move a block to another slot (indexes are read after the removal). */
export function moveBlock(scripts: Script[], from: Slot, to: Slot): Script[] {
  const r = removeBlock(scripts, from);
  return insertBlock(r.scripts, to, r.removed);
}

/** Is slot `to` inside the block at `from`? */
export function slotInside(from: Slot, to: Slot): boolean {
  if (from.script !== to.script || to.path.length <= from.path.length) return false;
  for (let i = 0; i < from.path.length; i++) if (from.path[i][0] !== to.path[i][0] || from.path[i][1] !== to.path[i][1]) return false;
  return to.path[from.path.length][0] === from.index;
}

/** Slot `to` (read before the drag) as it reads once the block at `from` is taken out. */
export function afterRemoval(from: Slot, to: Slot): Slot {
  if (from.script !== to.script) return to;
  const d = from.path.length;
  const prefix = to.path.length >= d && from.path.every((p, i) => p[0] === to.path[i][0] && p[1] === to.path[i][1]);
  if (!prefix) return to;
  if (to.path.length === d) return to.index > from.index ? { ...to, index: to.index - 1 } : to;
  if (to.path[d][0] > from.index) return { ...to, path: to.path.map((p, i): [number, number] => (i === d ? [p[0] - 1, p[1]] : p)) };
  return to;
}

/** Drag and drop: both slots as rendered before the drag. Null when the
 *  block would land inside itself. */
export function dropBlock(scripts: Script[], from: Slot, to: Slot): Script[] | null {
  if (slotInside(from, to)) return null;
  return moveBlock(scripts, from, afterRemoval(from, to));
}

/** Every node id placed in the scripts. */
export function blockNodes(scripts: Script[]): Set<string> {
  const out = new Set<string>();
  const walk = (list: Block[]) =>
    list.forEach((b) => {
      out.add(b.node);
      b.mouths.forEach((m) => walk(m.blocks));
    });
  scripts.forEach((s) => {
    s.hats.forEach((h) => out.add(h));
    walk(s.blocks);
  });
  return out;
}
