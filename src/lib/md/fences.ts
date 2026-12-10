// Rich fenced blocks: ```tabs, ```pinout, ```wiring, ```bom and simple
// ```mermaid flowcharts. Each renderer gets the fence body and returns HTML
// built here with every piece of note text escaped (or rendered by
// markdown-it with raw HTML off). In other editors the fences show as code,
// which is still readable.

import { BOARDS, type Board, type Pin } from "../pinouts";
import { HUES, paletteName, WIRE_HEX } from "./palette";

export const esc = (s: string) => s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;").replace(/'/g, "&#39;");

export interface FenceCtx {
  /** 0-based source line of the opening fence. */
  line: number;
  /** Render a Markdown fragment whose first line is source line `firstLine`. */
  render: (src: string, firstLine: number) => string;
  renderInline: (src: string) => string;
}

// ------------------------------------------------------------------ tabs

/** ```tabs: `--- Tab name` lines start each tab; the content is Markdown. */
export function renderTabs(body: string, ctx: FenceCtx): string {
  const lines = body.replace(/\n$/, "").split("\n");
  const tabs: { name: string; start: number; lines: string[] }[] = [];
  lines.forEach((l, i) => {
    const m = /^---+\s+(.+?)\s*$/.exec(l);
    if (m) tabs.push({ name: m[1], start: i + 1, lines: [] });
    else if (tabs.length) tabs[tabs.length - 1].lines.push(l);
    else if (l.trim()) tabs.push({ name: "Tab 1", start: i, lines: [l] });
  });
  if (!tabs.length) return `<div class="mdtabs empty" data-line="${ctx.line}">Empty tabs block: start each tab with <code>--- Name</code>.</div>`;
  const bar = tabs.map((t, i) => `<button class="mdtab${i ? "" : " on"}" role="tab" data-tab="${i}" aria-selected="${!i}">${esc(t.name)}</button>`).join("");
  const panels = tabs
    .map((t, i) => `<div class="mdtabpanel" role="tabpanel" data-tab="${i}"${i ? " hidden" : ""}>${ctx.render(t.lines.join("\n"), ctx.line + 1 + t.start)}</div>`)
    .join("");
  return `<div class="mdtabs" data-line="${ctx.line}"><div class="mdtabbar" role="tablist">${bar}</div>${panels}</div>\n`;
}

// ---------------------------------------------------------------- pinout

const BOARD_ALIAS: [RegExp, string][] = [
  [/esp32/i, "esp32-s3-devkitc-1"],
  [/(?:^|[^a-z])(?:nano|uno|arduino|atmega)(?![a-z])/i, "arduino-nano"],
  [/pico|rp2040/i, "rpi-pico"],
  [/black\s*pill|stm32|f411/i, "stm32-blackpill-f411"],
  [/teensy/i, "teensy-41"],
];

export function findBoard(name: string): { board: Board; exact: boolean } | null {
  const n = name.trim().toLowerCase();
  const exact = BOARDS.find((b) => b.id === n || b.name.toLowerCase() === n);
  if (exact) return { board: exact, exact: true };
  const alias = BOARD_ALIAS.find(([re]) => re.test(n));
  const b = alias && BOARDS.find((x) => x.id === alias[1]);
  return b ? { board: b, exact: false } : null;
}

function pinMatches(p: Pin, want: string): boolean {
  const w = want.trim().toUpperCase();
  const names = [p.label, p.macro ?? "", (p.macro ?? "").replace(/^GPIO/i, ""), p.label.replace(/^D(?=\d)/, "")].map((s) => s.toUpperCase());
  return !!w && (names.includes(w) || names.includes(w.replace(/^GPIO(?=\d)/, "")));
}

interface Assign { signal: string; pin: string; color: string; used: boolean }

/** ```pinout: `board: esp32-s3` and `SIGNAL: pin [colour]` pairs (comma or newline separated). */
export function renderPinout(body: string, ctx: FenceCtx): string {
  let boardName = "";
  const assigns: Assign[] = [];
  for (const part of body.split(/[\n,]/)) {
    const m = /^\s*([^:]+?)\s*:\s*(\S+)(?:\s+([A-Za-z]+))?\s*$/.exec(part);
    if (!m) continue;
    if (/^board$/i.test(m[1])) boardName = m[2] + (m[3] ? ` ${m[3]}` : "");
    else assigns.push({ signal: m[1], pin: m[2], color: paletteName(m[3] ?? "") ?? HUES[assigns.length % HUES.length], used: false });
  }
  const found = boardName ? findBoard(boardName) : null;
  if (!found) {
    const list = assigns.map((a) => `<li><span class="ptag c-${a.color}">${esc(a.signal)}</span> <span class="plabel">${esc(a.pin)}</span></li>`).join("");
    return `<div class="mdpinout unknown" data-line="${ctx.line}"><div class="pohead">${esc(boardName || "No board")} <span class="faint">(no built-in pinout; known: ${BOARDS.map((b) => esc(b.id)).join(", ")})</span></div><ul class="polist">${list}</ul></div>\n`;
  }
  const { board, exact } = found;
  const row = (p: Pin, side: "l" | "r") => {
    const a = assigns.find((x) => !x.used && pinMatches(p, x.pin));
    if (a) a.used = true;
    const cls = ["pin", p.kind ?? "", a ? `on c-${a.color}` : ""].filter(Boolean).join(" ");
    const tag = a ? `<span class="ptag c-${a.color}">${esc(a.signal)}</span>` : `<span class="ptag none"></span>`;
    const label = `<span class="plabel" title="${esc([p.macro, ...p.fn, p.note].filter(Boolean).join(" · "))}">${esc(p.label)}</span>`;
    return `<li class="${cls}">${side === "l" ? tag + label : label + tag}<span class="pdot"></span></li>`;
  };
  const left = board.left.map((p) => row(p, "l")).join("");
  const right = board.right.map((p) => row(p, "r")).join("");
  const missing = assigns.filter((a) => !a.used);
  const note = missing.length ? `<div class="ponote warn">Not on this board: ${missing.map((a) => `${esc(a.signal)} → ${esc(a.pin)}`).join(", ")}</div>` : "";
  const shown = exact ? "" : ` <span class="faint">(closest built-in board for “${esc(boardName)}”)</span>`;
  return `<div class="mdpinout" data-line="${ctx.line}"><div class="pohead">${esc(board.name)} · ${esc(board.mcu)}${shown}</div><div class="pobody"><ol class="pocol l">${left}</ol><div class="pochip"><span>${esc(board.mcu)}</span></div><ol class="pocol r">${right}</ol></div>${note}</div>\n`;
}

// ---------------------------------------------------------------- tables

/** Split a Markdown table (or `a | b` lines); drops the `---` separator row. */
export function tableRows(body: string): string[][] {
  const rows: string[][] = [];
  for (const raw of body.split("\n")) {
    const l = raw.trim();
    if (!l || !l.includes("|")) continue;
    const cells = l.replace(/^\|/, "").replace(/\|$/, "").split("|").map((c) => c.trim());
    if (cells.every((c) => /^:?-{2,}:?$/.test(c))) continue;
    rows.push(cells);
  }
  return rows;
}

// ---------------------------------------------------------------- wiring

function wireStyle(color: string): string | null {
  const parts = color.toLowerCase().split(/[/+]/).map((c) => WIRE_HEX[c.trim()]).filter(Boolean);
  if (!parts.length) return null;
  // Fixed hex values only, so this is safe in a style attribute.
  return parts.length === 1 ? `--w:${parts[0]}` : `--w:${parts[0]};--w2:${parts[1]}`;
}

/** ```wiring: `from -> to : colour  # note` lines, or a table `| From | To | Colour | Note |`. */
export function renderWiring(body: string, ctx: FenceCtx): string {
  type Wire = { from: string; to: string; color: string; note: string };
  const wires: Wire[] = [];
  if (body.includes("|")) {
    const rows = tableRows(body);
    const head = rows[0]?.map((c) => c.toLowerCase()) ?? [];
    const col = (re: RegExp, d: number) => {
      const i = head.findIndex((h) => re.test(h));
      return i >= 0 ? i : d;
    };
    const hasHead = head.some((h) => /^(from|to|colou?r|wire|note)/.test(h));
    const [f, t, c, n] = [col(/^from|^source|^pin/, 0), col(/^to\b|^dest|^target/, 1), col(/colou?r|wire/, 2), col(/note|comment/, 3)];
    for (const r of rows.slice(hasHead ? 1 : 0)) wires.push({ from: r[f] ?? "", to: r[t] ?? "", color: r[c] ?? "", note: r[n] ?? "" });
  } else {
    for (const l of body.split("\n")) {
      const m = /^\s*(.+?)\s*(?:->|→|—|--)\s*(.+?)(?:\s*:\s*([A-Za-z/+]+))?(?:\s+#\s*(.*))?\s*$/.exec(l);
      if (m) wires.push({ from: m[1], to: m[2], color: m[3] ?? "", note: m[4] ?? "" });
    }
  }
  const rows = wires
    .map((w) => {
      const st = wireStyle(w.color);
      const chip = st ? `<span class="wire${st.includes("--w2") ? " striped" : ""}" style="${st}"></span>` : `<span class="wire none"></span>`;
      return `<tr><td>${ctx.renderInline(w.from)}</td><td class="wcell">${chip}<span class="wname">${esc(w.color)}</span></td><td>${ctx.renderInline(w.to)}</td><td>${ctx.renderInline(w.note)}</td></tr>`;
    })
    .join("");
  return `<table class="mdwiring" data-line="${ctx.line}"><thead><tr><th>From</th><th>Wire</th><th>To</th><th>Note</th></tr></thead><tbody>${rows}</tbody></table>\n`;
}

// ------------------------------------------------------------------- bom

/** Price-like text → number and currency symbol. */
export function money(s: string): { v: number; cur: string } | null {
  const m = /^\s*([$€£¥]?)\s*(\d+(?:[.,]\d+)?)\s*([$€£¥]?)\s*$/.exec(s.replace(/\s*(USD|EUR|GBP)$/i, ""));
  if (!m) return null;
  return { v: Number(m[2].replace(",", ".")), cur: m[1] || m[3] };
}

/** ```bom: a Markdown table with Qty and (unit) Price columns; adds line totals and a grand total. */
export function renderBom(body: string, ctx: FenceCtx): string {
  const rows = tableRows(body);
  if (rows.length < 1) return `<div class="mdbom empty" data-line="${ctx.line}">Empty BOM: write a table with Qty, Part and Price columns.</div>\n`;
  const head = rows[0];
  const lower = head.map((h) => h.toLowerCase());
  const qi = lower.findIndex((h) => /^(qty|quantity|count|#|n)$/.test(h));
  const pi = lower.findIndex((h) => /price|cost|each|unit/.test(h) && !/total/.test(h));
  const ti = lower.findIndex((h) => /total/.test(h));
  let cur = "";
  let sum = 0;
  let parts = 0;
  const body2 = rows.slice(1).map((r) => {
    const q = qi >= 0 ? Number((r[qi] ?? "").replace(/x$/i, "")) : 1;
    const p = pi >= 0 ? money(r[pi] ?? "") : null;
    if (p?.cur) cur ||= p.cur;
    const line = p && Number.isFinite(q) ? q * p.v : null;
    if (line !== null) sum += line;
    if (Number.isFinite(q)) parts += q;
    return { r, line };
  });
  const fmt = (v: number) => `${cur}${v.toFixed(2)}`;
  const showTotal = pi >= 0;
  const th = head.map((h) => `<th>${ctx.renderInline(h)}</th>`).join("") + (showTotal && ti < 0 ? "<th>Total</th>" : "");
  const trs = body2
    .map(({ r, line }) => {
      const tds = head.map((_, i) => (i === ti && line !== null ? `<td class="num">${fmt(line)}</td>` : `<td${i === qi || i === pi ? ' class="num"' : ""}>${ctx.renderInline(r[i] ?? "")}</td>`)).join("");
      return `<tr>${tds}${showTotal && ti < 0 ? `<td class="num">${line === null ? "" : fmt(line)}</td>` : ""}</tr>`;
    })
    .join("");
  const cols = head.length + (showTotal && ti < 0 ? 1 : 0);
  const foot = `<tr><td colspan="${Math.max(1, cols - 1)}">${body2.length} lines${qi >= 0 ? `, ${parts} parts` : ""}</td><td class="num total">${showTotal ? fmt(sum) : ""}</td></tr>`;
  return `<table class="mdbom" data-line="${ctx.line}"><thead><tr>${th}</tr></thead><tbody>${trs}</tbody><tfoot>${foot}</tfoot></table>\n`;
}
