// Ready-made Markdown blocks: a fixed, typed vocabulary that people pick
// from the `/` menu and AI models call as a tool ("insert block X with
// params") instead of writing markup themselves. Every block renders to
// plain Markdown that uses only the syntax in docs/markdown.md.
//
// blocksCatalog() is the JSON a model sees; renderBlock(id, params) fills in
// defaults, checks types and returns the Markdown to insert.

import { HUES, PALETTE, SEMANTIC } from "./palette";

export type ParamType = "string" | "number" | "boolean" | "enum" | "list" | "rows";

export interface ParamSpec {
  name: string;
  type: ParamType;
  description: string;
  default: unknown;
  /** For `enum`, and the allowed item values of a `list`. */
  options?: readonly string[];
  /** For `rows`: the column names of each row (an array of string arrays). */
  columns?: readonly string[];
  required?: boolean;
}

export interface Block {
  id: string;
  title: string;
  description: string;
  /** Words the `/` menu matches besides the id and title. */
  keywords?: string[];
  params: ParamSpec[];
  render: (p: Record<string, unknown>) => string;
}

const s = (v: unknown) => String(v ?? "").replace(/\r?\n/g, " ").trim();
/** Text that goes into a table cell or a field must not break its syntax. */
const cell = (v: unknown) => s(v).replace(/\|/g, "\\|");
const field = (v: unknown) => s(v).replace(/[\]\n=`]/g, "");
const ident = (v: unknown, d: string) => {
  const t = s(v).replace(/[^A-Za-z0-9_]/g, "_").replace(/^(\d)/, "_$1");
  return t || d;
};
const rows = (v: unknown): string[][] => (Array.isArray(v) ? v.filter(Array.isArray).map((r) => (r as unknown[]).map(cell)) : []);
const list = (v: unknown): string[] => (Array.isArray(v) ? v.map(s).filter(Boolean) : s(v) ? s(v).split(/\s*[,;]\s*/) : []);
const table = (head: string[], body: string[][]) =>
  [`| ${head.join(" | ")} |`, `|${head.map(() => "---").join("|")}|`, ...body.map((r) => `| ${head.map((_, i) => r[i] ?? "").join(" | ")} |`)].join("\n");
const today = () => new Date().toISOString().slice(0, 10);
const STATUS_COLOR: Record<string, string> = { pass: "ok", passed: "ok", ok: "ok", done: "ok", fail: "error", failed: "error", blocked: "error", wip: "warn", pending: "muted", todo: "muted", skip: "muted" };
/** A status badge for a table cell (the `|` is escaped so it does not split the cell). */
const statusBadge = (v: string) => {
  const t = v.replace(/\\?\|/g, "").replace(/[{}]/g, "");
  return t ? `{{badge:${STATUS_COLOR[t.toLowerCase()] ?? "info"}\\|${t}}}` : "";
};

export const BLOCKS: Block[] = [
  {
    id: "status-table",
    title: "Status table",
    description: "Components or subsystems with a coloured status badge and a note each.",
    keywords: ["status", "table", "badges"],
    params: [
      { name: "title", type: "string", description: "Heading above the table", default: "Status" },
      { name: "rows", type: "rows", columns: ["item", "status", "note"], description: "One row per item; status is pass, fail, wip, blocked, todo or done", default: [["Power", "pass", "5 V rail stable"], ["Motor", "wip", ""]] },
    ],
    render: (p) => `## ${s(p.title)}\n\n${table(["Item", "Status", "Note"], rows(p.rows).map(([a, b, c]) => [a, statusBadge(b ?? ""), c ?? ""]))}\n`,
  },
  {
    id: "test-log",
    title: "Test log",
    description: "Dated test runs with result badges and a pass-rate progress bar.",
    keywords: ["test", "log", "results"],
    params: [
      { name: "title", type: "string", description: "Heading", default: "Test log" },
      { name: "rows", type: "rows", columns: ["date", "test", "result", "note"], description: "Runs; result is pass or fail", default: [[today(), "Boot", "pass", ""], [today(), "Wi-Fi join", "fail", "timeout"]] },
    ],
    render: (p) => {
      const r = rows(p.rows);
      const pass = r.filter((x) => /^pass/i.test(x[2] ?? "")).length;
      return `## ${s(p.title)}\n\nPassing: [progress:: ${pass}/${Math.max(1, r.length)}]\n\n${table(["Date", "Test", "Result", "Note"], r.map(([d, t, res, n]) => [d, t, statusBadge(res ?? ""), n ?? ""]))}\n`;
    },
  },
  {
    id: "pinout",
    title: "Pinout",
    description: "Board header diagram with your signals highlighted on their pins.",
    keywords: ["pins", "gpio", "board", "header"],
    params: [
      { name: "board", type: "string", description: "Board id or name: esp32-s3-devkitc-1, arduino-nano, rpi-pico, stm32-blackpill-f411, teensy-41 (close names work)", default: "esp32-s3-devkitc-1" },
      { name: "pins", type: "rows", columns: ["signal", "pin", "colour"], description: "Signal name, pin as printed or GPIO number, optional palette colour", default: [["LED", "2", "red"], ["SERVO", "9", "blue"]] },
    ],
    render: (p) => `\`\`\`pinout\nboard: ${field(p.board)}\n${rows(p.pins).map(([sig, pin, c]) => `${field(sig).replace(/[:,]/g, "")}: ${field(pin).replace(/[\s,]/g, "")}${c ? ` ${field(c)}` : ""}`).join("\n")}\n\`\`\`\n`,
  },
  {
    id: "wiring",
    title: "Wiring table",
    description: "Connections with coloured wire chips.",
    keywords: ["wires", "connections", "harness"],
    params: [{ name: "rows", type: "rows", columns: ["from", "to", "colour", "note"], description: "Wire colour is a palette name, black, white or brown; two colours as red/white", default: [["ESP32 GPIO2", "LED +", "red", "via 220 Ω"], ["ESP32 GND", "LED −", "black", ""]] }],
    render: (p) => `\`\`\`wiring\n${table(["From", "To", "Colour", "Note"], rows(p.rows))}\n\`\`\`\n`,
  },
  {
    id: "bom",
    title: "Bill of materials",
    description: "Parts table with quantities and prices; totals are computed.",
    keywords: ["parts", "cost", "shopping"],
    params: [
      { name: "currency", type: "string", description: "Currency symbol", default: "$" },
      { name: "rows", type: "rows", columns: ["qty", "part", "price", "source"], description: "Quantity, part, unit price (number), where to buy", default: [["1", "ESP32-S3 DevKit", "8.00", ""], ["2", "LED 5 mm", "0.10", ""]] },
    ],
    render: (p) => {
      const cur = s(p.currency).slice(0, 3);
      return `\`\`\`bom\n${table(["Qty", "Part", "Price", "Source"], rows(p.rows).map(([q, part, price, src]) => [q, part, price ? `${cur}${price.replace(/^[^\d.]+/, "")}` : "", src ?? ""]))}\n\`\`\`\n`;
    },
  },
  {
    id: "decision",
    title: "Decision record",
    description: "Context, options considered, decision and consequences.",
    keywords: ["adr", "choice", "tradeoff"],
    params: [
      { name: "title", type: "string", description: "What was decided", default: "Choose the motor driver" },
      { name: "status", type: "enum", options: ["proposed", "accepted", "rejected", "superseded"], description: "Decision status", default: "proposed" },
      { name: "options", type: "list", description: "Options considered", default: ["DRV8833", "TB6612FNG"] },
      { name: "decision", type: "string", description: "The choice and why", default: "" },
    ],
    render: (p) => {
      const st = s(p.status) || "proposed";
      const col = { proposed: "info", accepted: "ok", rejected: "error", superseded: "muted" }[st] ?? "info";
      return `## Decision: ${s(p.title)}\n\n{{badge:${col}|${st}}} · ${today()}\n\n### Context\n\n\n### Options\n\n${list(p.options).map((o) => `- ${o}`).join("\n") || "- "}\n\n### Decision\n\n${s(p.decision)}\n\n### Consequences\n\n`;
    },
  },
  {
    id: "experiment",
    title: "Experiment",
    description: "Hypothesis, setup, steps as tasks, results and conclusion, with progress.",
    keywords: ["hypothesis", "trial", "lab"],
    params: [
      { name: "title", type: "string", description: "What is being tested", default: "Does the cap fix the brown-out?" },
      { name: "hypothesis", type: "string", description: "Expected outcome", default: "" },
      { name: "steps", type: "list", description: "Steps (become tasks)", default: ["Build the setup", "Measure", "Record results"] },
    ],
    render: (p) => `## Experiment: ${s(p.title)}\n\n> [!question] Hypothesis\n> ${s(p.hypothesis) || "…"}\n\n### Steps\n\n${list(p.steps).map((x) => `- [ ] ${x}`).join("\n")}\n\n### Results\n\n\n### Conclusion\n\n`,
  },
  {
    id: "measurement-log",
    title: "Measurement log",
    description: "Readings with expected value and tolerance; each row is coloured ok or error.",
    keywords: ["readings", "multimeter", "values"],
    params: [
      { name: "unit", type: "string", description: "Unit for the readings", default: "V" },
      { name: "rows", type: "rows", columns: ["point", "expected", "measured"], description: "Test point, expected value, measured value", default: [["TP1 3V3", "3.3", "3.28"], ["TP2 5V", "5.0", "4.71"]] },
      { name: "tolerance", type: "number", description: "Allowed deviation in percent", default: 5 },
    ],
    render: (p) => {
      const tol = Number(p.tolerance) || 5;
      const u = cell(p.unit);
      const body = rows(p.rows).map(([pt, exp, got]) => {
        const e = Number(exp);
        const g = Number(got);
        const ok = Number.isFinite(e) && Number.isFinite(g) && e !== 0 ? Math.abs(g - e) / Math.abs(e) * 100 <= tol : null;
        return [pt, `${exp} ${u}`.trim(), `${got} ${u}`.trim() + (ok === null ? "" : ok ? " {.ok}" : " {.error}")];
      });
      return `${table(["Point", "Expected", "Measured"], body)}\n\nTolerance ±${tol} %.\n`;
    },
  },
  {
    id: "checklist",
    title: "Checklist with progress",
    description: "A heading and tasks; the heading shows done/total automatically.",
    keywords: ["tasks", "todo", "progress"],
    params: [
      { name: "title", type: "string", description: "Heading", default: "Checklist" },
      { name: "items", type: "list", description: "Tasks", default: ["Order parts", "Solder", "Test"] },
      { name: "done", type: "number", description: "How many of the first items are already done", default: 0 },
    ],
    render: (p) => {
      const n = Math.max(0, Number(p.done) || 0);
      return `## ${s(p.title)}\n\n${list(p.items).map((x, i) => `- [${i < n ? "x" : " "}] ${x}`).join("\n")}\n`;
    },
  },
  {
    id: "color-legend",
    title: "Colour legend",
    description: "What each colour means in this note, as coloured badges.",
    keywords: ["legend", "key", "colours"],
    params: [{ name: "rows", type: "rows", columns: ["colour", "meaning"], description: `Palette colour (${PALETTE.join(", ")}) and its meaning`, default: [["ok", "Working"], ["warn", "Needs attention"], ["error", "Broken"]] }],
    render: (p) => `${rows(p.rows).map(([c, m]) => `- {{badge:${(c ?? "").replace(/[|}]/g, "")}|${(c ?? "").replace(/[|}]/g, "")}} ${m ?? ""}`).join("\n")}\n`,
  },
  {
    id: "sketch",
    title: "Sketch",
    description: "A drawing placeholder; click Draw in the rendered note to open the sketch pad.",
    keywords: ["draw", "drawing", "diagram", "doodle"],
    params: [{ name: "caption", type: "string", description: "Caption under the sketch", default: "" }],
    render: (p) => `{{draw}}${s(p.caption) ? `\n*${s(p.caption)}*` : ""}\n`,
  },
  {
    id: "tabs",
    title: "Tabs",
    description: "Tabbed sections; each tab holds Markdown.",
    keywords: ["tabbed", "variants"],
    params: [{ name: "tabs", type: "rows", columns: ["name", "content"], description: "Tab name and its Markdown content", default: [["Arduino", "```cpp\ndigitalWrite(2, HIGH);\n```"], ["MicroPython", "```python\nPin(2, Pin.OUT).on()\n```"]] }],
    // Content keeps its newlines but must not close the outer fence.
    render: (p) => {
      const tabs = Array.isArray(p.tabs) ? (p.tabs as unknown[][]) : [];
      const body = tabs.map((t) => `--- ${s(t[0]) || "Tab"}\n${String(t[1] ?? "").replace(/^````+/gm, "```")}`).join("\n");
      return `\`\`\`\`tabs\n${body}\n\`\`\`\`\n`;
    },
  },
  {
    id: "controls",
    title: "Controls and calculation",
    description: "Inline inputs bound to variables plus a computed result (e.g. an LED resistor).",
    keywords: ["slider", "calculator", "inputs", "formula"],
    params: [
      { name: "supply", type: "number", description: "Supply voltage", default: 5 },
      { name: "forward", type: "number", description: "LED forward voltage", default: 2 },
      { name: "current_ma", type: "number", description: "LED current in mA", default: 10 },
    ],
    render: (p) => `[number:: vs = ${Number(p.supply) || 5}] V · [number:: vf = ${Number(p.forward) || 2}] V · [slider:: i_ma 1..30 = ${Number(p.current_ma) || 10}] mA\n\nResistor: **{{= led_r(vs, vf, i_ma / 1000) | Ω}}**\n`,
  },
  {
    id: "flowchart",
    title: "Flowchart",
    description: "A simple flowchart (Mermaid syntax; GitHub and Obsidian render it too).",
    keywords: ["mermaid", "diagram", "flow", "graph"],
    params: [
      { name: "direction", type: "enum", options: ["TD", "LR"], description: "Top-down or left-right", default: "TD" },
      { name: "edges", type: "rows", columns: ["from", "to", "label"], description: "Edges between node labels", default: [["Start", "Ready?", ""], ["Ready?", "Run", "yes"], ["Ready?", "Wait", "no"]] },
    ],
    render: (p) => {
      const ids = new Map<string, string>();
      const id = (label: string) => {
        if (!ids.has(label)) ids.set(label, `n${ids.size + 1}`);
        return ids.get(label)!;
      };
      const node = (label: string) => `${id(label)}[${label.replace(/[[\]{}()|]/g, "")}]`;
      const lines = rows(p.edges).map(([a, b, l]) => `${node((a ?? "").replace(/\\\|/g, ""))} -->${l ? `|${l.replace(/\\\|/g, "")}|` : ""} ${node((b ?? "").replace(/\\\|/g, ""))}`);
      return `\`\`\`mermaid\nflowchart ${s(p.direction) === "LR" ? "LR" : "TD"}\n${lines.join("\n")}\n\`\`\`\n`;
    },
  },
];

/** Fill defaults and coerce types; unknown params are ignored. */
export function normalizeParams(b: Block, params: Record<string, unknown> = {}): Record<string, unknown> {
  const out: Record<string, unknown> = {};
  for (const p of b.params) {
    const v = Object.prototype.hasOwnProperty.call(params, p.name) ? params[p.name] : undefined;
    if (v === undefined || v === null) out[p.name] = p.default;
    else if (p.type === "number") out[p.name] = Number.isFinite(Number(v)) ? Number(v) : p.default;
    else if (p.type === "boolean") out[p.name] = v === true || v === "true";
    else if (p.type === "enum") out[p.name] = p.options?.includes(String(v)) ? String(v) : p.default;
    else if (p.type === "list") out[p.name] = Array.isArray(v) ? v.map(String) : String(v).split(/\s*[,;]\s*/);
    else if (p.type === "rows") out[p.name] = Array.isArray(v) ? v.map((r) => (Array.isArray(r) ? r.map((c) => String(c ?? "")) : typeof r === "object" && r ? (p.columns ?? []).map((c) => String((r as Record<string, unknown>)[c] ?? "")) : [String(r)])) : p.default;
    else out[p.name] = String(v);
  }
  return out;
}

export function findBlock(id: string): Block | undefined {
  return BLOCKS.find((b) => b.id === id);
}

/** The Markdown for block `id`; throws on an unknown id. */
export function renderBlock(id: string, params: Record<string, unknown> = {}): string {
  const b = findBlock(id);
  if (!b) throw new Error(`unknown block "${id}" (known: ${BLOCKS.map((x) => x.id).join(", ")})`);
  return b.render(normalizeParams(b, params));
}

export interface CatalogEntry {
  id: string;
  title: string;
  description: string;
  params: Omit<ParamSpec, never>[];
}

/** The catalog as plain JSON for an AI tool definition. */
export function blocksCatalog(): { version: 1; palette: { hues: string[]; semantic: string[] }; blocks: CatalogEntry[] } {
  return {
    version: 1,
    palette: { hues: [...HUES], semantic: [...SEMANTIC] },
    blocks: BLOCKS.map((b) => ({ id: b.id, title: b.title, description: b.description, params: b.params.map((p) => JSON.parse(JSON.stringify(p))) })),
  };
}

/** A JSON-Schema tool definition ("insert_block") a model can call. */
export function blocksToolSchema(): { name: string; description: string; input_schema: Record<string, unknown> } {
  return {
    name: "insert_block",
    description: `Insert a ready-made Markdown block into the note. Pick an id and fill its params. Blocks: ${BLOCKS.map((b) => `${b.id} (${b.description})`).join("; ")}`,
    input_schema: {
      type: "object",
      properties: {
        id: { type: "string", enum: BLOCKS.map((b) => b.id) },
        params: { type: "object", description: "Parameters for the chosen block; see blocksCatalog() for each block's params. Missing ones use defaults." },
      },
      required: ["id"],
    },
  };
}
