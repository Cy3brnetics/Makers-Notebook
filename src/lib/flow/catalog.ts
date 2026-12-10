// The node catalog and starters, generated from crate mn-flow
// (`MN_FLOW_UPDATE_SNAPSHOTS=1 cargo test -p mn-flow`; a Rust test fails when
// these copies drift). Shipping them lets the palette, inspector and block
// view work without a backend. Helpers here mirror the Rust ones.
import catalogText from "./catalog.generated.json?raw";
import startersText from "./starters.generated.json?raw";
import type { Catalog, Category, FlowNode, Json, NodeSpec, PortSpec, PortType, Starter } from "./types";

export const CATALOG: Catalog = JSON.parse(catalogText);
export const STARTERS: Starter[] = JSON.parse(startersText);

/** Drag-and-drop type for palette items (a node type as text). */
export const NODE_MIME = "application/x-mn-flow-node";

const BY_TYPE = new Map(CATALOG.nodes.map((s) => [s.type, s]));

export function spec(type: string): NodeSpec | undefined {
  return BY_TYPE.get(type);
}

/** Category colours: CSS variables set per design by FlowColumn (from the design's own tokens). */
export const CATEGORY_VAR: Record<Category, string> = {
  trigger: "var(--flow-trigger)",
  ai: "var(--flow-ai)",
  tool: "var(--flow-tool)",
  logic: "var(--flow-logic)",
  data: "var(--flow-data)",
  human: "var(--flow-human)",
  code: "var(--flow-code)",
};

export const CATEGORY_TITLE: Record<Category, string> = Object.fromEntries(CATALOG.categories.map((c) => [c.id, c.title])) as Record<Category, string>;

/** Port name for a switch case (same rule as `catalog::case_port`). */
export function casePort(c: string): string {
  let s = [...c.trim().toLowerCase()].map((ch) => (/^[a-z0-9]$/.test(ch) ? ch : "_")).join("");
  while (s.includes("__")) s = s.replaceAll("__", "_");
  s = s.replace(/^_+|_+$/g, "");
  s = !s ? "case" : /^[0-9]/.test(s) ? `case_${s}` : s;
  return [...s].slice(0, 40).join("");
}

/** The param value, or the catalog default. */
export function param(node: FlowNode, name: string): Json {
  const v = node.params?.[name];
  if (v !== undefined) return v;
  return spec(node.type)?.params.find((p) => p.name === name)?.default ?? null;
}

const text = (v: Json): string => (v === null ? "" : typeof v === "string" ? v : typeof v === "object" ? JSON.stringify(v) : String(v));

export function paramList(node: FlowNode, name: string): string[] {
  const v = param(node, name);
  if (Array.isArray(v)) return v.map(text);
  if (typeof v === "string" && v) return [v];
  return [];
}

export function inputPorts(node: FlowNode): PortSpec[] {
  if (node.type === "flow.output") return [{ name: "in", type: "any", about: "" }];
  return spec(node.type)?.inputs ?? [];
}

/** Output port names: switch cases first, then the static ones. */
export function outputPorts(node: FlowNode): string[] {
  const s = spec(node.type);
  if (!s) return [];
  const out: string[] = [];
  if (s.dynamic_outputs) {
    for (const c of paramList(node, s.dynamic_outputs)) {
      const p = casePort(c);
      if (!out.includes(p)) out.push(p);
    }
  }
  for (const p of s.outputs) if (!out.includes(p.name)) out.push(p.name);
  return out;
}

export function isLoopBack(node: FlowNode, port: string): boolean {
  return !!spec(node.type)?.inputs.find((p) => p.name === port)?.loop_back;
}

export function portType(node: FlowNode, port: string, side: "in" | "out"): PortType {
  const s = spec(node.type);
  const list = side === "in" ? s?.inputs : s?.outputs;
  return list?.find((p) => p.name === port)?.type ?? "any";
}

/** Same rule as `PortType::fits`. */
export function fits(a: PortType, b: PortType): boolean {
  if (a === "any" || b === "any" || a === b) return true;
  if ((a === "event" || a === "result") && b === "object") return true;
  if (b === "text" && ["number", "bool", "object", "list", "result", "event"].includes(a)) return true;
  return false;
}

export function firstInput(node: FlowNode): string | undefined {
  return inputPorts(node)[0]?.name;
}

/** The port a block continues from in the Scratch view (stack: its output; C: done). */
export function continuationPort(node: FlowNode): string | null {
  const s = spec(node.type);
  if (!s) return null;
  if (s.block === "c") return "done";
  if (s.block === "stack" || s.block === "hat") return outputPorts(node)[0] ?? null;
  return null;
}

export function nodeTitle(node: FlowNode): string {
  return node.label || spec(node.type)?.title || node.type;
}

export interface PaletteGroup {
  category: Category;
  title: string;
  items: NodeSpec[];
}

/** Palette entries grouped by category, filtered by every word of `q`. */
export function paletteGroups(q: string): PaletteGroup[] {
  const words = q.trim().toLowerCase().split(/\s+/).filter(Boolean);
  const out: PaletteGroup[] = [];
  for (const c of CATALOG.categories) {
    const items = CATALOG.nodes.filter((s) => s.category === c.id && !s.hidden && words.every((w) => `${s.type} ${s.title} ${s.about} ${s.category}`.toLowerCase().includes(w)));
    if (items.length) out.push({ category: c.id, title: c.title, items });
  }
  return out;
}

const GROUP_ABOUT = new Map(CATALOG.tool_groups.map((g) => [g.group, g.about]));

/** A capability in plain words (same wording as `Capability::describe`). */
export function describeCapability(cap: string): string {
  if (cap.startsWith("tools.")) {
    const g = cap.slice(6);
    return `use ${g} tools (${GROUP_ABOUT.get(g) ?? "tools of this group"})`;
  }
  if (cap.startsWith("unattended.")) return `change things with ${cap.slice(11)} tools when it starts by itself`;
  switch (cap) {
    case "triggers":
      return "start by itself when one of its triggers fires";
    case "webhook":
      return "listen for its webhook on 127.0.0.1 (needs the token, rate-limited)";
    case "ai.local":
      return "use local models";
    case "ai.paid":
      return "use paid models, up to the flow's cost limit per run";
    case "delegate":
      return "hand work to other agents";
    case "script":
      return "run sandboxed scripts (no network, no files beyond what they are given)";
    default:
      return cap;
  }
}

const KEY_PARAMS: Record<string, string[]> = {
  "trigger.file": ["glob", "events"],
  "trigger.build": ["on"],
  "trigger.check": ["check", "on"],
  "trigger.schedule": ["cron"],
  "trigger.serial": ["pattern"],
  "trigger.plan_step": ["owner"],
  "trigger.assistant": ["kind"],
  "trigger.event": ["topic"],
  "ai.model": ["objective"],
  "ai.loop": ["recipe"],
  "ai.sweep": ["look_for", "scope"],
  "ai.cleanup": ["check"],
  "ai.delegate": ["to", "task"],
  "ai.route": ["escalate_at"],
  "tool.call": ["tool"],
  "logic.if": ["condition"],
  "logic.switch": ["value"],
  "logic.for_each": ["items"],
  "logic.loop_until": ["until", "max_iterations"],
  "logic.wait": ["ms"],
  "logic.merge": ["mode"],
  "logic.rate_limit": ["per_minute"],
  "logic.retry": ["max_attempts"],
  "logic.stop": ["message"],
  "data.set": ["fields"],
  "data.template": ["template"],
  "data.pick": ["path"],
  "data.regex": ["pattern"],
  "data.compute": ["expr"],
  "human.approval": ["title"],
  "human.ask": ["question"],
  "human.notify": ["title"],
  "code.script": ["language"],
  "flow.subflow": ["subflow"],
};

/** The node's key params in one short line (block labels, tooltips). */
export function summary(node: FlowNode, max = 64): string {
  const keys = KEY_PARAMS[node.type] ?? spec(node.type)?.params.filter((p) => p.required).map((p) => p.name) ?? [];
  const parts = keys
    .map((k) => {
      const v = param(node, k);
      if (v === null || v === "" || (typeof v === "object" && !Array.isArray(v) && !Object.keys(v).length)) return "";
      const t = typeof v === "object" ? (Array.isArray(v) ? v.map(text).join(", ") : Object.keys(v).join(", ")) : text(v);
      return keys.length > 1 ? `${k.replace(/_/g, " ")} ${t}` : t;
    })
    .filter(Boolean);
  const s = parts.join(" · ").replace(/\s+/g, " ");
  return s.length > max ? `${s.slice(0, max - 1)}…` : s;
}
