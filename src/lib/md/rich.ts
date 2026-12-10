// Rich Markdown for notes: colours, badges, swatches, inline controls bound
// to note variables, computed expressions, progress, `path:line` links and
// sketch embeds. Installed into the preview renderer by markdown.ts.
//
// Safety: markdown-it runs with raw HTML off. Every HTML string here is
// built from fixed templates; note text goes through escapeHtml or back
// through markdown-it's own inline parser. Values that end up in `style`
// are either computed numbers or matched by strict colour regexes.

import type { MarkdownIt, StateCore, StateInline, Token } from "markdown-it";
import { fmt } from "../calc";
import { evaluate, ExprError, parseValue } from "./expr";
import { collectVars, parseInput, parseProgress, RESERVED, type InputSpec } from "./fields";
import { COLOR_IN_TEXT, isColorLiteral, paletteName } from "./palette";
import { esc } from "./fences";

export interface RichEnv {
  /** Added to every `data-line` (fragments rendered inside a fence). */
  mnLineOffset?: number;
  /** The note's variables (computed once per render). */
  mnVars?: Map<string, number>;
}

/** Sketch files the preview can open in the sketch pad. */
export const SKETCH_RE = /(?:^|\/)sketch-[\w-]+\.svg$/i;

/** `file.ext:line[:col]` in prose or code spans. Shared and global: reset lastIndex before each use. */
const PATH_REF = /(?<![\w/.:@-])((?:\.{1,2}\/)?(?:[\w.-]+\/)*[\w-][\w.-]*\.([A-Za-z][A-Za-z0-9]{0,7})):(\d+)(?::(\d+))?(?![\w:])/g;
const NOT_PATH_EXT = /^(com|org|net|io|dev|app|local|lan|edu|gov|co|uk|de|fr|nl|eu|xyz|me|tv|ai)$/i;

export function pathHref(path: string, line: string, col?: string): string {
  return `mn-path:${encodeURIComponent(path)}:${line}${col ? `:${col}` : ""}`;
}

/** `mn-path:src%2Fa.c:12:3` → path and position. */
export function parsePathHref(href: string): { path: string; line: number; column: number } | null {
  const m = /^mn-path:([^:]+):(\d+)(?::(\d+))?$/.exec(href);
  if (!m) return null;
  return { path: decodeURIComponent(m[1]), line: Number(m[2]), column: Number(m[3] ?? 1) };
}

interface WidgetMeta {
  html: (line: number, nth: number) => string;
  /** Newlines before the widget inside its inline block. */
  rel: number;
  /** Occurrence of the same kind earlier on its source line. */
  nth: number;
  kind: string;
  base?: number;
}

function lineInfo(state: StateInline, re: RegExp): { rel: number; nth: number } {
  const before = state.src.slice(0, state.pos);
  const rel = before.split("\n").length - 1;
  const seg = before.slice(before.lastIndexOf("\n") + 1);
  return { rel, nth: (seg.match(re) ?? []).length };
}

function pushWidget(state: StateInline, kind: string, re: RegExp, html: WidgetMeta["html"]): void {
  const t = state.push("mn_widget", "", 0);
  t.meta = { html, kind, ...lineInfo(state, re) } satisfies WidgetMeta;
}

function formatNumber(v: number, spec: string): string {
  const s = spec.trim();
  if (/^\d$/.test(s)) return v.toFixed(Number(s));
  if (s) return fmt(v, s);
  return String(+v.toPrecision(6));
}

function inputHtml(spec: InputSpec, line: number): string {
  const a = `data-kind="${spec.kind}" data-name="${esc(spec.name)}" data-line="${line}"`;
  const name = `<span class="mdin-name">${esc(spec.name)}</span>`;
  switch (spec.kind) {
    case "slider": {
      const step = spec.step ?? ((spec.max! - spec.min!) <= 10 ? 0.1 : 1);
      return `<span class="mdin slider" ${a}>${name}<input type="range" min="${spec.min}" max="${spec.max}" step="${step}" value="${esc(spec.value)}" aria-label="${esc(spec.name)}"><output>${esc(spec.value)}</output></span>`;
    }
    case "toggle":
      return `<span class="mdin toggle" ${a}>${name}<input type="checkbox" class="mdswitch" role="switch" aria-label="${esc(spec.name)}"${spec.value === "on" ? " checked" : ""}></span>`;
    case "select": {
      const opts = spec.options!.map((o) => `<option value="${esc(o)}"${o === spec.value ? " selected" : ""}>${esc(o)}</option>`).join("");
      return `<span class="mdin select" ${a}>${name}<select aria-label="${esc(spec.name)}">${opts}</select></span>`;
    }
    case "number": {
      const bad = spec.value && parseValue(spec.value) === null ? " bad" : "";
      return `<span class="mdin number${bad}" ${a}>${name}<input type="text" inputmode="decimal" size="${Math.max(3, Math.min(12, spec.value.length + 1))}" value="${esc(spec.value)}" aria-label="${esc(spec.name)}"></span>`;
    }
  }
}

export function progressHtml(frac: number, label: string, attrs = ""): string {
  const pct = Math.round(Math.min(1, Math.max(0, frac)) * 100);
  return `<span class="mdprog${pct >= 100 ? " full" : ""}"${attrs} role="progressbar" aria-valuemin="0" aria-valuemax="100" aria-valuenow="${pct}"><span class="bar" style="width:${pct}%"></span><span class="ptxt">${esc(label)}</span></span>`;
}

function badgeHtml(color: string | null, text: string): string {
  return `<span class="badge${color ? ` c-${color}` : ""}">${esc(text)}</span>`;
}

function swatch(literal: string): string {
  // isColorLiteral is strict (hex digits, numbers, commas, %), so the value cannot escape the declaration.
  return isColorLiteral(literal) ? `<span class="swatch" style="--sw:${literal}" aria-hidden="true"></span>` : "";
}

/** The sketch-pad overlay around an embedded sketch image. */
export function sketchWrap(img: string, path: string): string {
  return `<span class="mdsketch">${img}<button class="sketch-edit" data-sketch="${esc(path)}" title="Edit this sketch">✎ Edit</button></span>`;
}

export function installRich(md: MarkdownIt): void {
  // ---- {red}(text): coloured text; the inside is normal inline Markdown.
  md.inline.ruler.before("emphasis", "mn_color", (state, silent) => {
    const src = state.src;
    const pos = state.pos;
    if (src.charCodeAt(pos) !== 0x7b || src.charCodeAt(pos + 1) === 0x7b) return false;
    const m = /^\{([A-Za-z]{2,12})\}\(/.exec(src.slice(pos, pos + 16));
    if (!m) return false;
    const name = paletteName(m[1]);
    if (!name) return false;
    let depth = 1;
    let i = pos + m[0].length;
    for (; i < state.posMax; i++) {
      const c = src.charCodeAt(i);
      if (c === 0x5c) i++;
      else if (c === 0x28) depth++;
      else if (c === 0x29 && --depth === 0) break;
    }
    if (i >= state.posMax || i === pos + m[0].length) return false;
    if (!silent) {
      state.push("html_inline", "", 0).content = `<span class="mc c-${name}">`;
      const max = state.posMax;
      state.pos = pos + m[0].length;
      state.posMax = i;
      state.md.inline.tokenize(state);
      state.posMax = max;
      state.push("html_inline", "", 0).content = "</span>";
    }
    state.pos = i + 1;
    return true;
  });

  // ---- {{= expr | unit}}, {{badge:ok|Passed}}, {{draw}}
  md.inline.ruler.before("emphasis", "mn_brace", (state, silent) => {
    const src = state.src;
    const pos = state.pos;
    if (!src.startsWith("{{", pos)) return false;
    const end = src.indexOf("}}", pos + 2);
    if (end < 0 || end > state.posMax) return false;
    const inner = src.slice(pos + 2, end);
    if (inner.includes("\n")) return false;
    let html: string | null = null;
    if (/^\s*draw\s*$/i.test(inner)) {
      if (!silent) pushWidget(state, "draw", /\{\{\s*draw\s*\}\}/gi, (line, nth) => `<button class="mddraw" data-line="${line}" data-nth="${nth}" title="Open the sketch pad; saving replaces this placeholder with the drawing">✎ Draw</button>`);
      state.pos = end + 2;
      return true;
    }
    let m = /^=\s*([^|]+?)\s*(?:\|\s*(.*?)\s*)?$/.exec(inner);
    if (m) {
      const [, expr, spec = ""] = m;
      const vars = (state.env as RichEnv).mnVars ?? new Map();
      try {
        const v = evaluate(expr, vars);
        html = `<span class="mdexpr" title="${esc(expr)}">${esc(formatNumber(v, spec))}</span>`;
      } catch (e) {
        const msg = e instanceof ExprError ? e.message : "error";
        html = `<span class="mdexpr err" title="${esc(msg)}">⚠ ${esc(expr)}</span>`;
      }
    } else if ((m = /^badge:\s*([^|]*?)\s*(?:\|\s*(.*?)\s*)?$/i.exec(inner))) {
      const color = paletteName(m[1]);
      html = color ? badgeHtml(color, m[2] || m[1]) : badgeHtml(null, m[2] ? `${m[1]} ${m[2]}` : m[1]);
    }
    if (html === null) return false;
    if (!silent) state.push("html_inline", "", 0).content = html;
    state.pos = end + 2;
    return true;
  });

  // ---- [kind:: …] inline fields (controls, progress, variables).
  md.inline.ruler.before("link", "mn_field", (state, silent) => {
    const src = state.src;
    const pos = state.pos;
    if (src.charCodeAt(pos) !== 0x5b || src.charCodeAt(pos + 1) === 0x5b) return false;
    const m = /^\[([A-Za-z_][A-Za-z0-9_]*)::[ \t]*([^\]\n]*)\]/.exec(src.slice(pos, state.posMax));
    if (!m) return false;
    const kind = m[1].toLowerCase();
    const body = m[2];
    if (kind === "progress") {
      const p = parseProgress(body);
      if (!p) return false;
      if (!silent) {
        const label = p.percent ? `${p.done}%` : `${p.done}/${p.total}`;
        pushWidget(state, "progress", /\[progress::/gi, (line, nth) => progressHtml(p.frac, label, ` data-kind="progress" data-line="${line}" data-nth="${nth}" title="Click to set"`));
      }
    } else if (RESERVED.has(kind)) {
      const spec = parseInput(kind, body);
      if (!spec) return false;
      if (!silent) pushWidget(state, "input", /\[(?:slider|toggle|select|number)::/gi, (line) => inputHtml(spec, line));
    } else {
      const v = parseValue(body);
      if (v === null) return false; // a Dataview text field: leave it as written
      if (!silent) state.push("html_inline", "", 0).content = `<span class="mdvar"><span class="mdin-name">${esc(m[1])}</span> = ${esc(body.trim())}</span>`;
    }
    state.pos = pos + m[0].length;
    return true;
  });

  md.renderer.rules.mn_widget = (tokens, idx) => {
    const meta = tokens[idx].meta as unknown as WidgetMeta;
    return meta.html(meta.base === undefined ? -1 : meta.base + meta.rel, meta.nth);
  };

  // Variables are collected once per top-level render, before inline parsing.
  md.core.ruler.before("inline", "mn_vars", (state) => {
    const env = state.env as RichEnv;
    env.mnVars ??= collectVars(state.src);
  });

  // Inline code: colour chips and path links.
  const code = md.renderer.rules.code_inline!;
  md.renderer.rules.code_inline = (tokens, idx, options, env, self) => {
    const html = code(tokens, idx, options, env, self);
    const c = tokens[idx].content.trim();
    if (isColorLiteral(c)) return swatch(c) + html;
    PATH_REF.lastIndex = 0;
    const m = PATH_REF.exec(c);
    PATH_REF.lastIndex = 0;
    if (m && m.index === 0 && m[0].length === c.length && !NOT_PATH_EXT.test(m[2])) return `<a href="${pathHref(m[1], m[3], m[4])}" class="pathref">${html}</a>`;
    return html;
  };

  md.core.ruler.push("mn_rich", (state) => postProcess(state));
}

/** Split text children on `re`, replacing each match with tokens from `make` (null keeps the text). */
function splitText(state: StateCore, children: Token[], re: RegExp, make: (m: RegExpMatchArray) => Token[] | null): Token[] {
  const out: Token[] = [];
  let inLink = 0;
  for (const ch of children) {
    if (ch.type === "link_open") inLink++;
    if (ch.type === "link_close") inLink--;
    if (ch.type !== "text" || inLink > 0) {
      out.push(ch);
      continue;
    }
    const text = ch.content;
    let last = 0;
    re.lastIndex = 0; // matchAll starts from the shared regex's lastIndex
    for (const m of text.matchAll(re)) {
      const made = make(m);
      if (!made) continue;
      const at = m.index ?? 0;
      if (at > last) {
        const t = new state.Token("text", "", 0);
        t.content = text.slice(last, at);
        out.push(t);
      }
      out.push(...made);
      last = at + m[0].length;
    }
    if (last === 0) out.push(ch);
    else if (last < text.length) {
      const t = new state.Token("text", "", 0);
      t.content = text.slice(last);
      out.push(t);
    }
  }
  return out;
}

const html = (state: StateCore, content: string) => {
  const t = new state.Token("html_inline", "", 0);
  t.content = content;
  return t;
};

function postProcess(state: StateCore): void {
  const toks = state.tokens;
  const off = (state.env as RichEnv).mnLineOffset ?? 0;
  let rowLine = -1;
  let rowCount: Record<string, number> = {};
  for (let i = 0; i < toks.length; i++) {
    const tok = toks[i];
    if (tok.type === "tr_open") {
      rowLine = tok.map ? tok.map[0] : -1;
      rowCount = {};
    }
    if (tok.type !== "inline" || !tok.children) continue;
    const base = tok.map ? tok.map[0] : rowLine;
    const inCell = !tok.map && rowLine >= 0;
    const seen: Record<string, number> = {};
    for (const ch of tok.children) {
      if (ch.type !== "mn_widget") continue;
      const meta = ch.meta as unknown as WidgetMeta;
      meta.base = base < 0 ? undefined : base + off;
      if (inCell) meta.nth += rowCount[meta.kind] ?? 0;
      seen[meta.kind] = (seen[meta.kind] ?? 0) + 1;
    }
    if (inCell) for (const k in seen) rowCount[k] = (rowCount[k] ?? 0) + seen[k];

    // Table cell colour: a trailing `{.ok}`.
    const open = toks[i - 1];
    if (open && (open.type === "td_open" || open.type === "th_open")) {
      const last = tok.children[tok.children.length - 1];
      const m = last?.type === "text" ? /\s*\{\.([A-Za-z]+)\}\s*$/.exec(last.content) : null;
      const name = m && paletteName(m[1]);
      if (m && name) {
        last.content = last.content.slice(0, m.index);
        open.attrJoin("class", `cell c-${name}`);
      }
    }

    // Linkify turned `main.py:12` into http://main.py:12: make it a path link again.
    for (let k = 0; k + 1 < tok.children.length; k++) {
      const a = tok.children[k];
      if (a.type !== "link_open" || a.markup !== "linkify") continue;
      const text = tok.children[k + 1]?.content ?? "";
      PATH_REF.lastIndex = 0;
      const m = PATH_REF.exec(text);
      PATH_REF.lastIndex = 0;
      if (m && m[0] === text && !NOT_PATH_EXT.test(m[2])) {
        a.attrSet("href", pathHref(m[1], m[3], m[4]));
        a.attrSet("class", "pathref");
      }
    }

    tok.children = splitText(state, tok.children, COLOR_IN_TEXT, (m) => {
      const lit = m[0];
      if (!isColorLiteral(lit)) return null;
      if (lit.startsWith("#") && !/\d/.test(lit) && lit.length < 7 && !/^#(fff|ffff|000)$/i.test(lit)) return null;
      const t = new state.Token("text", "", 0);
      t.content = lit;
      return [html(state, swatch(lit)), t];
    });
    tok.children = splitText(state, tok.children, PATH_REF, (m) => {
      if (NOT_PATH_EXT.test(m[2])) return null;
      const o = new state.Token("link_open", "a", 1);
      o.attrs = [["href", pathHref(m[1], m[3], m[4])], ["class", "pathref"]];
      const t = new state.Token("text", "", 0);
      t.content = m[0];
      return [o, t, new state.Token("link_close", "a", -1)];
    });
  }
  headingProgress(state);
}

/** Headings whose section holds tasks get a small done/total bar. */
function headingProgress(state: StateCore): void {
  const toks = state.tokens;
  const heads: { idx: number; level: number; done: number; total: number }[] = [];
  let listDepth = 0;
  for (let i = 0; i < toks.length; i++) {
    const t = toks[i];
    if (t.type === "bullet_list_open" || t.type === "ordered_list_open") listDepth++;
    if (t.type === "bullet_list_close" || t.type === "ordered_list_close") listDepth--;
    if (t.type === "heading_open") heads.push({ idx: i + 1, level: Number(t.tag.slice(1)), done: 0, total: 0 });
    if (t.type === "inline" && listDepth > 0 && toks[i - 1]?.type === "paragraph_open") {
      const m = /^\[( |x|X)\]\s/.exec(t.content);
      if (!m) continue;
      // Count it for the innermost heading and every enclosing one.
      let level = 7;
      for (let h = heads.length - 1; h >= 0; h--) {
        if (heads[h].level < level) {
          heads[h].total++;
          if (m[1] !== " ") heads[h].done++;
          level = heads[h].level;
        }
      }
    }
  }
  for (const h of heads) {
    if (!h.total) continue;
    const inline = toks[h.idx];
    inline.children ??= [];
    inline.children.push(html(state, ` <span class="hprog" title="${h.done} of ${h.total} tasks done">${progressHtml(h.done / h.total, `${h.done}/${h.total}`)}</span>`));
  }
}
