// Local, immutable edits of a flow for the canvas (drag, connect, params).
// The backend validates and normalises on save (`flow_save`); these checks
// mirror the Rust ones so the editor can refuse a bad wire immediately.
import { CATALOG, inputPorts, isLoopBack, outputPorts, spec } from "./catalog";
import type { Flow, FlowEdge, FlowNode, Json, Starter } from "./types";

export function newId(prefix: string): string {
  const b = new Uint8Array(8);
  crypto.getRandomValues(b);
  return prefix + [...b].map((x) => x.toString(16).padStart(2, "0")).join("");
}

export function newFlow(name: string): Flow {
  return { schema_version: 1, id: newId("f_"), name: name.trim() || "New flow", capabilities: [], limits: { ...CATALOG.limits }, triggers: [], nodes: [], edges: [] };
}

export function allNodes(f: Flow): FlowNode[] {
  return [...f.triggers, ...f.nodes];
}

export function findNode(f: Flow, id: string): FlowNode | undefined {
  return f.triggers.find((n) => n.id === id) ?? f.nodes.find((n) => n.id === id);
}

export function isTrigger(f: Flow, id: string): boolean {
  return f.triggers.some((n) => n.id === id);
}

export function parsePort(s: string): { node: string; port: string | null } {
  const i = s.indexOf(".");
  return i < 0 ? { node: s.trim(), port: null } : { node: s.slice(0, i).trim(), port: s.slice(i + 1).trim() };
}

export const edgeKey = (e: FlowEdge): string => `${e.from}->${e.to}`;

export function edgesFrom(f: Flow, id: string, port?: string): FlowEdge[] {
  return f.edges.filter((e) => parsePort(e.from).node === id && (port === undefined || parsePort(e.from).port === port));
}

export function edgesInto(f: Flow, id: string, port?: string): FlowEdge[] {
  return f.edges.filter((e) => parsePort(e.to).node === id && (port === undefined || parsePort(e.to).port === port));
}

const cmp = (a: string, b: string) => (a < b ? -1 : a > b ? 1 : 0);

/** Canonical order (as the Rust side saves it). */
export function sortFlow(f: Flow): Flow {
  const byId = (a: FlowNode, b: FlowNode) => cmp(a.id, b.id);
  const edges = [...new Map(f.edges.map((e) => [edgeKey(e), e])).values()].sort((a, b) => cmp(a.from, b.from) || cmp(a.to, b.to));
  return { ...f, triggers: [...f.triggers].sort(byId), nodes: [...f.nodes].sort(byId), edges };
}

function freshId(f: Flow, type: string): string {
  let base = (type.split(".").pop() ?? "node").replace(/[^a-z0-9_]/g, "");
  if (!/^[a-z]/.test(base)) base = "node";
  for (let i = 1; ; i++) if (!findNode(f, `${base}_${i}`)) return `${base}_${i}`;
}

function freeSpot(f: Flow, x: number, y: number): [number, number] {
  for (let k = 0; k < 50; k++) {
    if (!allNodes(f).some((n) => Math.abs(n.position[0] - x) < 60 && Math.abs(n.position[1] - y) < 60)) break;
    y += 110;
    if (y > 2000) {
      y = 80;
      x += 240;
    }
  }
  return [x, y];
}

export interface AddOpts {
  id?: string;
  params?: Record<string, Json>;
  at?: [number, number];
  label?: string;
}

/** Add a node (trigger types go to triggers). Throws on an unknown type or a taken id. */
export function addNode(f: Flow, type: string, opts: AddOpts = {}): { flow: Flow; id: string } {
  const s = spec(type);
  if (!s) throw new Error(`unknown node type ${type}`);
  if (s.hidden) throw new Error(`${type} only exists inside sub-flows`);
  const id = opts.id ?? freshId(f, type);
  if (!/^[a-z][a-z0-9_]{0,47}$/.test(id)) throw new Error(`id '${id}' must be lower_snake_case`);
  if (findNode(f, id)) throw new Error(`id '${id}' is already used`);
  const trigger = s.category === "trigger";
  const pos = opts.at ?? (trigger ? freeSpot(f, 40, 80) : freeSpot(f, Math.max(-200, ...allNodes(f).map((n) => n.position[0])) + 240, 80));
  const n: FlowNode = { id, type, params: { ...(opts.params ?? {}) }, position: [Math.round(pos[0]), Math.round(pos[1])] };
  if (opts.label) n.label = opts.label;
  const flow = trigger ? { ...f, triggers: [...f.triggers, n] } : { ...f, nodes: [...f.nodes, n] };
  return { flow: sortFlow(flow), id };
}

function mapNode(f: Flow, id: string, fn: (n: FlowNode) => FlowNode): Flow {
  return { ...f, triggers: f.triggers.map((n) => (n.id === id ? fn(n) : n)), nodes: f.nodes.map((n) => (n.id === id ? fn(n) : n)) };
}

export function removeNode(f: Flow, id: string): Flow {
  return { ...f, triggers: f.triggers.filter((n) => n.id !== id), nodes: f.nodes.filter((n) => n.id !== id), edges: f.edges.filter((e) => parsePort(e.from).node !== id && parsePort(e.to).node !== id) };
}

export function moveNode(f: Flow, id: string, pos: [number, number]): Flow {
  return mapNode(f, id, (n) => ({ ...n, position: [Math.round(pos[0]), Math.round(pos[1])] }));
}

export function setLabel(f: Flow, id: string, label: string): Flow {
  return mapNode(f, id, (n) => {
    const m: FlowNode = { ...n, label: label.trim() };
    if (!m.label) delete m.label;
    return m;
  });
}

export function toggleDisabled(f: Flow, id: string): Flow {
  return mapNode(f, id, (n) => {
    const m: FlowNode = { ...n, disabled: !n.disabled };
    if (!m.disabled) delete m.disabled;
    return m;
  });
}

/** `null` resets the param to its default. Switch cases that disappear take their wires with them. */
export function setParam(f: Flow, id: string, name: string, value: Json | null): Flow {
  let out = mapNode(f, id, (n) => {
    const params = { ...(n.params ?? {}) };
    if (value === null) delete params[name];
    else params[name] = value;
    return { ...n, params };
  });
  const n = findNode(out, id);
  if (n && spec(n.type)?.dynamic_outputs === name) {
    const ports = outputPorts(n);
    out = { ...out, edges: out.edges.filter((e) => parsePort(e.from).node !== id || ports.includes(parsePort(e.from).port ?? "")) };
  }
  return out;
}

export function duplicateNode(f: Flow, id: string): { flow: Flow; id: string } {
  const n = findNode(f, id);
  if (!n) throw new Error(`unknown node ${id}`);
  return addNode(f, n.type, { params: structuredClone(n.params ?? {}), at: [n.position[0] + 30, n.position[1] + 30], label: n.label });
}

/** Nodes reachable from `node.port`, never entering `stop`. */
function reach(f: Flow, node: string, port: string, stop: string): Set<string> {
  const seen = new Set<string>();
  const stack = edgesFrom(f, node, port).map((e) => parsePort(e.to).node);
  while (stack.length) {
    const n = stack.pop()!;
    if (n === stop || seen.has(n)) continue;
    seen.add(n);
    for (const e of edgesFrom(f, n)) stack.push(parsePort(e.to).node);
  }
  return seen;
}

function forwardReach(f: Flow, from: string): Set<string> {
  const seen = new Set<string>();
  const stack = [from];
  while (stack.length) {
    const n = stack.pop()!;
    if (seen.has(n)) continue;
    seen.add(n);
    for (const e of edgesFrom(f, n)) {
      const t = parsePort(e.to);
      const tn = findNode(f, t.node);
      if (tn && isLoopBack(tn, t.port ?? "")) continue;
      stack.push(t.node);
    }
  }
  return seen;
}

/** Resolve both ends (default ports) and check the wire. Throws with a reason. */
export function resolveEdge(f: Flow, from: string, to: string): FlowEdge {
  const a = parsePort(from);
  const b = parsePort(to);
  const fa = findNode(f, a.node);
  const fb = findNode(f, b.node);
  if (!fa) throw new Error(`unknown node ${a.node}`);
  if (!fb) throw new Error(`unknown node ${b.node}`);
  const outs = outputPorts(fa);
  const ap = a.port ?? outs[0];
  if (!ap || !outs.includes(ap)) throw new Error(outs.length ? `${fa.id} has no output '${a.port}' (outputs: ${outs.join(", ")})` : `${fa.id} has no outputs`);
  if (isTrigger(f, fb.id)) throw new Error(`${fb.id} is a trigger: nothing can wire into it`);
  const ins = inputPorts(fb).map((p) => p.name);
  const bp = b.port ?? ins[0];
  if (!bp || !ins.includes(bp)) throw new Error(ins.length ? `${fb.id} has no input '${b.port}' (inputs: ${ins.join(", ")})` : `${fb.id} has no inputs`);
  if (isLoopBack(fb, bp)) {
    if (fa.id !== fb.id && !reach(f, fb.id, "body", fb.id).has(fa.id)) throw new Error(`${fb.id}.${bp} is a loop-back port: only nodes inside ${fb.id}'s body can wire into it`);
  } else if (fa.id === fb.id || forwardReach(f, fb.id).has(fa.id)) {
    throw new Error("that would make a loop: use loop until (wire the end of its body into next)");
  }
  return { from: `${fa.id}.${ap}`, to: `${fb.id}.${bp}` };
}

/** Add a wire (`node.port` or `node` for its first output / input). */
export function connect(f: Flow, from: string, to: string): Flow {
  const e = resolveEdge(f, from, to);
  if (f.edges.some((x) => x.from === e.from && x.to === e.to)) return f;
  return sortFlow({ ...f, edges: [...f.edges, e] });
}

export function disconnect(f: Flow, e: FlowEdge): Flow {
  return { ...f, edges: f.edges.filter((x) => !(x.from === e.from && x.to === e.to)) };
}

/** A new flow from a starter: fresh id, nothing granted. */
export function fromStarter(s: Starter, name?: string): Flow {
  const f: Flow = structuredClone(s.flow);
  f.id = newId("f_");
  f.capabilities = [];
  if (name?.trim()) f.name = name.trim();
  return f;
}

/** Give nodes still at the origin (new, imported, added in block view) a place: depth left to right. */
export function layoutNew(f: Flow): Flow {
  const nodes = allNodes(f);
  const unplaced = new Set(nodes.filter((n) => n.position[0] === 0 && n.position[1] === 0).map((n) => n.id));
  if (!unplaced.size) return f;
  const depth = new Map<string, number>();
  const visit = (id: string, d: number, guard: number) => {
    if (guard > 200 || (depth.get(id) ?? -1) >= d) return;
    depth.set(id, d);
    for (const e of edgesFrom(f, id)) {
      const t = parsePort(e.to);
      const tn = findNode(f, t.node);
      if (tn && !isLoopBack(tn, t.port ?? "")) visit(t.node, d + 1, guard + 1);
    }
  };
  const roots = nodes.filter((n) => !edgesInto(f, n.id).some((e) => !isLoopBack(n, parsePort(e.to).port ?? "")));
  for (const r of roots) visit(r.id, 0, 0);
  const rows = new Map<number, number>();
  let out = f;
  for (const n of [...nodes].sort((a, b) => (depth.get(a.id) ?? 0) - (depth.get(b.id) ?? 0) || cmp(a.id, b.id))) {
    if (!unplaced.has(n.id)) continue;
    const d = depth.get(n.id) ?? 0;
    const row = rows.get(d) ?? 0;
    rows.set(d, row + 1);
    out = moveNode(out, n.id, [40 + d * 260, 60 + row * 140]);
  }
  return out;
}
