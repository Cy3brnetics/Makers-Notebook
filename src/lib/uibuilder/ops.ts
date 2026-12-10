// The editor's op reducer: the same JSON ops as the Rust crate (which stays
// the authority: validation, the AI's batches and generation run there), so
// edits are instant and undo/redo is a simple log of snapshots.

import type { Catalog, Component, Design, Json, Op, UiNode } from "./types";

export function clone<T>(v: T): T {
  return JSON.parse(JSON.stringify(v)) as T;
}

export function allNodes(d: Design): UiNode[] {
  const out: UiNode[] = [];
  const walk = (n: UiNode) => {
    out.push(n);
    n.children?.forEach(walk);
  };
  d.pages.forEach((p) => walk(p.root));
  Object.values(d.shell ?? {}).forEach(walk);
  return out;
}

/** Page roots and layout slots. */
export const isRoot = (d: Design, id: string): boolean => d.pages.some((p) => p.root.id === id) || Object.values(d.shell ?? {}).some((n) => n.id === id);

/** A page's route (same rule as Rust). */
export function routeOf(d: Design, pageId: string): string {
  const p = d.pages.find((x) => x.id === pageId);
  if (!p) return "/";
  if (p.path) return p.path;
  return d.pages[0]?.id === p.id ? "/" : "/" + p.id.replace(/_/g, "-");
}
export const isRoute = (p: string): boolean => p === "/" || /^(\/([a-z0-9_-]+|:[a-z_][a-z0-9_]*))+$/.test(p);

export function findNode(d: Design, id: string): UiNode | undefined {
  return allNodes(d).find((n) => n.id === id);
}

/** The parent node and the index of `id` in it. */
export function parentOf(d: Design, id: string): { parent: UiNode; index: number } | undefined {
  for (const n of allNodes(d)) {
    const i = n.children?.findIndex((c) => c.id === id) ?? -1;
    if (i >= 0) return { parent: n, index: i };
  }
  return undefined;
}

/** Is `inner` the node `outer` or inside it? */
export function contains(outer: UiNode, inner: string): boolean {
  return outer.id === inner || !!outer.children?.some((c) => contains(c, inner));
}

/** Next free `<base>_<n>` among nodes, pages and handlers (same rule as Rust). */
export function freshId(d: Design, base: string, taken = new Set<string>()): string {
  for (const n of allNodes(d)) taken.add(n.id);
  d.pages.forEach((p) => taken.add(p.id));
  d.handlers.forEach((h) => taken.add(h.id));
  for (let i = 1; ; i++) if (!taken.has(`${base}_${i}`)) return `${base}_${i}`;
}

export const isIdent = (s: string): boolean => /^[a-z_][a-z0-9_]{0,47}$/.test(s);

function comp(cat: Catalog | null, type: string): Component | undefined {
  return cat?.components.find((c) => c.id === type);
}

function fail(msg: string): never {
  throw new Error(msg);
}

/** Apply one op to a copy of the design. Throws with a readable message on a mistake. */
export function applyOp(design: Design, op: Op, cat: Catalog | null = null): Design {
  const d = clone(design);
  const node = (id: string) => findNode(d, id) ?? fail(`no node ${id}`);
  switch (op.op) {
    case "add_node": {
      const c = comp(cat, op.type);
      if (cat && !c) fail(`unknown component type ${op.type}`);
      if (op.type === "page" || op.type === "slot") fail("add pages with add_page and layout slots with set_shell");
      const p = node(op.parent);
      if (cat && !comp(cat, p.type)?.container) fail(`${p.id} is a ${p.type} and cannot hold children`);
      if (op.id && (!isIdent(op.id) || findNode(d, op.id))) fail(`id ${op.id} is not a free lower_snake_case name`);
      const n: UiNode = { id: op.id || freshId(d, op.type), type: op.type };
      if (op.props && Object.keys(op.props).length) n.props = { ...op.props };
      p.children = p.children ?? [];
      p.children.splice(Math.min(op.index ?? p.children.length, p.children.length), 0, n);
      return d;
    }
    case "remove_node": {
      if (isRoot(d, op.id)) fail("a page root or layout slot cannot be removed; remove the page or turn the slot off");
      const at = parentOf(d, op.id) ?? fail(`no node ${op.id}`);
      at.parent.children!.splice(at.index, 1);
      return d;
    }
    case "move_node": {
      const n = node(op.id);
      if (n.type === "page" || n.type === "slot") fail("pages and layout slots cannot be moved");
      if (contains(n, op.parent)) fail(`cannot move ${op.id} into itself or its own children`);
      const p = node(op.parent);
      if (cat && !comp(cat, p.type)?.container) fail(`${p.id} cannot hold children`);
      const from = parentOf(d, op.id)!;
      let at = op.index ?? Number.MAX_SAFE_INTEGER;
      if (from.parent.id === op.parent && at > from.index && op.index !== undefined) at -= 1;
      from.parent.children!.splice(from.index, 1);
      p.children = p.children ?? [];
      p.children.splice(Math.min(at, p.children.length), 0, n);
      return d;
    }
    case "duplicate_node": {
      const at = parentOf(d, op.id) ?? fail(`no node ${op.id}`);
      const copy = clone(at.parent.children![at.index]);
      const taken = new Set<string>();
      const reid = (n: UiNode) => {
        n.id = freshId(d, n.type, taken);
        taken.add(n.id);
        n.children?.forEach(reid);
      };
      reid(copy);
      at.parent.children!.splice(at.index + 1, 0, copy);
      return d;
    }
    case "set_prop": {
      const n = node(op.id);
      const c = comp(cat, n.type);
      if (cat && !c?.props.some((p) => p.name === op.prop)) fail(`${n.type} has no prop ${op.prop}`);
      n.props = n.props ?? {};
      if (op.value === null) delete n.props[op.prop];
      else n.props[op.prop] = op.value;
      if (!Object.keys(n.props).length) delete n.props;
      return d;
    }
    case "set_style": {
      const n = node(op.id);
      const tokens = cat?.style.find(([k]) => k === op.key)?.[1];
      if (cat && !tokens) fail(`unknown style key ${op.key}`);
      if (cat && op.value && !tokens!.includes(op.value) && !(op.key === "width" && /^\d+px$/.test(op.value))) fail(`${op.value} is not a ${op.key} token`);
      n.style = n.style ?? {};
      if (op.value) n.style[op.key] = op.value;
      else delete n.style[op.key];
      if (!Object.keys(n.style).length) delete n.style;
      return d;
    }
    case "bind": {
      const n = node(op.id);
      if (op.var && !d.state.some((v) => v.name === op.var)) fail(`no variable ${op.var}`);
      n.bindings = n.bindings ?? {};
      if (op.var) n.bindings[op.prop] = op.var;
      else delete n.bindings[op.prop];
      if (!Object.keys(n.bindings).length) delete n.bindings;
      return d;
    }
    case "add_state": {
      if (!isIdent(op.name)) fail(`variable name ${op.name} must be lower_snake_case`);
      if (d.state.some((v) => v.name === op.name)) fail(`variable ${op.name} already exists`);
      const def: Json = op.default ?? (op.type === "bool" ? false : op.type === "string" ? "" : 0);
      d.state.push({ name: op.name, type: op.type, default: def });
      return d;
    }
    case "remove_state": {
      d.state = d.state.filter((v) => v.name !== op.name);
      for (const n of allNodes(d)) {
        if (!n.bindings) continue;
        for (const [k, v] of Object.entries(n.bindings)) if (v === op.name) delete n.bindings[k];
        if (!Object.keys(n.bindings).length) delete n.bindings;
      }
      return d;
    }
    case "add_handler": {
      if (cat && !cat.handler_kinds.some((k) => k.kind === op.kind)) fail(`unknown handler kind ${op.kind}`);
      const i = op.id ? d.handlers.findIndex((h) => h.id === op.id) : -1;
      const id = i >= 0 ? op.id! : op.id && isIdent(op.id) ? op.id : freshId(d, "h");
      const h = { id, kind: op.kind, params: { ...op.params } };
      if (i >= 0) d.handlers[i] = h;
      else d.handlers.push(h);
      return d;
    }
    case "remove_handler": {
      d.handlers = d.handlers.filter((h) => h.id !== op.id);
      for (const n of allNodes(d)) {
        if (!n.events) continue;
        for (const [k, v] of Object.entries(n.events)) if (v === op.id) delete n.events[k];
        if (!Object.keys(n.events).length) delete n.events;
      }
      return d;
    }
    case "connect": {
      const n = node(op.id);
      if (cat && !comp(cat, n.type)?.events.includes(op.event)) fail(`${n.type} has no ${op.event} event`);
      if (op.handler && !d.handlers.some((h) => h.id === op.handler)) fail(`no handler ${op.handler}`);
      n.events = n.events ?? {};
      if (op.handler) n.events[op.event] = op.handler;
      else delete n.events[op.event];
      if (!Object.keys(n.events).length) delete n.events;
      return d;
    }
    case "add_page": {
      const id = op.id && isIdent(op.id) ? op.id : freshId(d, "page");
      const root = freshId(d, `${id}_root`);
      d.pages.push({ id, title: op.title, layout: true, root: { id: root, type: "page", props: { title: op.title } } });
      return d;
    }
    case "remove_page": {
      if (d.pages.length === 1) fail("a design needs at least one page");
      d.pages = d.pages.filter((p) => p.id !== op.id);
      return d;
    }
    case "set_theme": {
      for (const k of ["preset", "mode", "accent", "radius", "font"] as const) if (op[k] !== undefined) d.theme[k] = op[k]!;
      if (op.hue !== undefined) {
        if (op.hue < 0 || op.hue > 360) fail("hue must be 0-360");
        d.theme.hue = op.hue;
      }
      return d;
    }
    case "set_target":
      d.target = op.target;
      return d;
    case "set_backend":
      if (op.backend) d.backend = op.backend;
      else delete d.backend;
      return d;
    case "set_page": {
      const p = d.pages.find((x) => x.id === op.id) ?? fail(`no page ${op.id}`);
      if (op.path !== undefined && op.path !== "") {
        if (!isRoute(op.path)) fail(`path ${op.path} must look like /about or /items/:id`);
        if (d.pages.some((o) => o.id !== op.id && routeOf(d, o.id) === op.path)) fail(`another page already uses ${op.path}`);
      }
      if (op.title !== undefined) p.title = op.title;
      if (op.path !== undefined) p.path = op.path;
      if (op.layout !== undefined) p.layout = op.layout;
      if (op.description !== undefined) p.description = op.description;
      if (op.hidden !== undefined) p.hidden = op.hidden;
      return d;
    }
    case "set_shell": {
      if (cat && !cat.slots.includes(op.slot)) fail(`unknown layout slot ${op.slot}`);
      d.shell = d.shell ?? {};
      if (op.enabled) d.shell[op.slot] = d.shell[op.slot] ?? { id: "shell_" + op.slot, type: "slot" };
      else delete d.shell[op.slot];
      if (!Object.keys(d.shell).length) delete d.shell;
      return d;
    }
    case "set_responsive": {
      const n = node(op.id);
      const tokens = cat?.responsive.find(([k]) => k === op.key)?.[1];
      if (cat && !cat.breakpoints.includes(op.bp)) fail(`unknown breakpoint ${op.bp}`);
      if (cat && !tokens) fail(`unknown responsive key ${op.key}`);
      if (cat && op.value && !tokens!.includes(op.value)) fail(`${op.value} is not a ${op.key} token`);
      n.responsive = n.responsive ?? {};
      const m = (n.responsive[op.bp] = n.responsive[op.bp] ?? {});
      if (op.value) m[op.key] = op.value;
      else delete m[op.key];
      if (!Object.keys(m).length) delete n.responsive[op.bp];
      if (!Object.keys(n.responsive).length) delete n.responsive;
      return d;
    }
    case "add_collection": {
      if (!isIdent(op.name)) fail(`collection name ${op.name} must be lower_snake_case`);
      d.collections = d.collections ?? [];
      if (d.collections.some((c) => c.name === op.name)) fail(`collection ${op.name} already exists`);
      d.collections.push({ name: op.name, label: op.label || undefined, fields: op.fields.map((f) => ({ ...f })) });
      return d;
    }
    case "remove_collection":
      d.collections = (d.collections ?? []).filter((c) => c.name !== op.name);
      return d;
    case "add_field": {
      const c = d.collections?.find((x) => x.name === op.collection) ?? fail(`no collection ${op.collection}`);
      if (!isIdent(op.field.name) || op.field.name === "id") fail(`field name ${op.field.name} must be lower_snake_case and not id`);
      if (op.field.type === "enum" && !op.field.options?.length) fail(`enum field ${op.field.name} needs options`);
      const i = c.fields.findIndex((f) => f.name === op.field.name);
      if (i >= 0) c.fields[i] = { ...op.field };
      else c.fields.push({ ...op.field });
      return d;
    }
    case "remove_field": {
      const c = d.collections?.find((x) => x.name === op.collection) ?? fail(`no collection ${op.collection}`);
      c.fields = c.fields.filter((f) => f.name !== op.name);
      c.seed?.forEach((r) => delete r[op.name]);
      return d;
    }
    case "set_seed": {
      const c = d.collections?.find((x) => x.name === op.collection) ?? fail(`no collection ${op.collection}`);
      c.seed = op.records.map((r) => ({ ...r }));
      return d;
    }
  }
}

/** The created node's id for add/duplicate ops (to select it afterwards). */
export function createdId(before: Design, after: Design): string | null {
  const old = new Set(allNodes(before).map((n) => n.id));
  return allNodes(after).find((n) => !old.has(n.id))?.id ?? null;
}

/** Undo/redo as snapshots around each op. */
export class History {
  private past: { op: Op; before: Design }[] = [];
  private future: { op: Op; after: Design }[] = [];
  constructor(private limit = 200) {}

  /** Apply an op; returns the new design (unchanged history on error: it throws). */
  apply(d: Design, op: Op, cat: Catalog | null = null): Design {
    const next = applyOp(d, op, cat);
    this.past.push({ op, before: d });
    if (this.past.length > this.limit) this.past.shift();
    this.future = [];
    return next;
  }
  /** Record an externally produced change (e.g. ops the AI applied in Rust) as one step. */
  record(before: Design, op: Op): void {
    this.past.push({ op, before });
    this.future = [];
  }
  undo(current: Design): Design | null {
    const last = this.past.pop();
    if (!last) return null;
    this.future.push({ op: last.op, after: current });
    return last.before;
  }
  redo(current: Design): Design | null {
    const next = this.future.pop();
    if (!next) return null;
    this.past.push({ op: next.op, before: current });
    return next.after;
  }
  get canUndo(): boolean {
    return this.past.length > 0;
  }
  get canRedo(): boolean {
    return this.future.length > 0;
  }
  /** The ops applied so far, oldest first. */
  get log(): Op[] {
    return this.past.map((p) => p.op);
  }
  clear(): void {
    this.past = [];
    this.future = [];
  }
}
