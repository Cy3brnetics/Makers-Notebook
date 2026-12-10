import { renderNotebookOutput } from "./notebookOutput";
// Markdown preview renderer. Raw HTML is disabled (escaped), so a note
// cannot inject scripts into the app. Block elements carry `data-line`
// (0-based source line) for scroll sync; `[[Wiki links]]` become
// `mn-wiki:` links the editor resolves to notes. Colours, controls, rich
// fences and sketches live in ./md/ (see docs/markdown.md).
import markdownit, { type MarkdownIt, type StateInline } from "markdown-it";
import { renderBom, renderPinout, renderTabs, renderWiring, type FenceCtx } from "./md/fences";
import { renderFlow } from "./md/flow";
import { hexLooksLikeColor, paletteName } from "./md/palette";
import { installRich, SKETCH_RE, sketchWrap, type RichEnv } from "./md/rich";
import { highlightToHtml } from "./editor/codehl";

export function createRenderer(): MarkdownIt {
  // Code blocks are coloured like the editor (escaped spans only; see editor/codehl.ts).
  const md = markdownit({ html: false, linkify: true, typographer: false, highlight: (code, lang) => highlightToHtml(code, lang) });

  // Indented code blocks too, with the language guessed from their content.
  md.renderer.rules.code_block = (tokens, idx, _options, _env, self) => {
    const tok = tokens[idx];
    return `<pre${self.renderAttrs(tok)}><code>${highlightToHtml(tok.content, "") || md.utils.escapeHtml(tok.content)}</code></pre>\n`;
  };

  // Obsidian embeds: `![[image.png]]` shows the image, `![[note]]` links to the note.
  md.inline.ruler.before("image", "wiki_embed", (state: StateInline, silent: boolean) => {
    const src = state.src;
    const start = state.pos;
    if (src.charCodeAt(start) !== 0x21 || !src.startsWith("[[", start + 1)) return false;
    const end = src.indexOf("]]", start + 3);
    if (end < 0) return false;
    const inner = src.slice(start + 3, end);
    if (!inner.trim() || inner.includes("\n")) return false;
    if (!silent) {
      const [target, label] = inner.split("|").map((x) => x.trim());
      const esc = state.md.utils.escapeHtml;
      if (/\.(png|jpe?g|gif|webp|svg|bmp)$/i.test(target)) {
        const t = state.push("html_inline", "", 0);
        const width = label && /^\d+$/.test(label) ? ` width="${label}"` : "";
        const img = `<img class="embed" data-mn-src="${esc(target)}" alt="${esc(label && !width ? label : target)}"${width}>`;
        t.content = SKETCH_RE.test(target) ? sketchWrap(img, target) : img;
      } else {
        const open = state.push("link_open", "a", 1);
        open.attrs = [
          ["href", `mn-wiki:${encodeURIComponent(target)}`],
          ["class", "wiki embed"],
        ];
        const t = state.push("text", "", 0);
        t.content = `↪ ${label ?? target}`;
        state.push("link_close", "a", -1);
      }
    }
    state.pos = end + 2;
    return true;
  });

  md.inline.ruler.before("link", "wiki_link", (state: StateInline, silent: boolean) => {
    const src = state.src;
    const start = state.pos;
    if (src.charCodeAt(start) !== 0x5b || src.charCodeAt(start + 1) !== 0x5b) return false;
    const end = src.indexOf("]]", start + 2);
    if (end < 0) return false;
    const inner = src.slice(start + 2, end);
    if (!inner.trim() || inner.includes("\n")) return false;
    if (!silent) {
      const [target, label] = inner.split("|");
      const open = state.push("link_open", "a", 1);
      open.attrs = [
        ["href", `mn-wiki:${encodeURIComponent(target.trim())}`],
        ["class", "wiki"],
      ];
      const t = state.push("text", "", 0);
      t.content = (label ?? target).trim();
      state.push("link_close", "a", -1);
    }
    state.pos = end + 2;
    return true;
  });

  // YAML front matter (`---` ... `---` at the very top) is metadata, not a
  // rule plus a heading: show it as a small muted block.
  md.block.ruler.before("hr", "front_matter", (state, startLine, endLine, silent) => {
    if (startLine !== 0 || state.sCount[0] !== 0) return false;
    const lineText = (n: number) => state.src.slice(state.bMarks[n] + state.tShift[n], state.eMarks[n]);
    if (lineText(0).trimEnd() !== "---") return false;
    let end = 1;
    while (end < endLine && !/^(---|\.\.\.)\s*$/.test(lineText(end))) end++;
    if (end >= endLine) return false;
    if (silent) return true;
    const body = [];
    for (let i = 1; i < end; i++) body.push(lineText(i));
    const tok = state.push("html_block", "", 0);
    tok.map = [0, end + 1];
    tok.content = `<div class="frontmatter" data-line="0">${state.md.utils.escapeHtml(body.join("\n"))}</div>\n`;
    state.line = end + 1;
    return true;
  });

  const image = md.renderer.rules.image!;
  md.renderer.rules.image = (tokens, idx, options, env, self) => {
    const tok = tokens[idx];
    const src = String(tok.attrGet("src") ?? "");
    if (src && !/^[a-z][a-z0-9+.-]*:/i.test(src) && !src.startsWith("//")) {
      tok.attrSet("data-mn-src", decodeURIComponent(src));
      tok.attrSet("src", "");
      const out = image(tokens, idx, options, env, self);
      return SKETCH_RE.test(src) ? sketchWrap(out, decodeURIComponent(src)) : out;
    }
    return image(tokens, idx, options, env, self);
  };

  // Callouts: `> [!note] Title`, `> [!warning]-` (folded) or `+` (foldable, open).
  md.core.ruler.push("callouts", (state) => {
    const toks = state.tokens;
    for (let i = 0; i < toks.length; i++) {
      if (toks[i].type !== "blockquote_open") continue;
      const inline = toks[i + 2];
      if (toks[i + 1]?.type !== "paragraph_open" || inline?.type !== "inline") continue;
      const [first, ...rest] = inline.content.split("\n");
      // `[!type|colour]` (Obsidian callout metadata) or a palette name as the type.
      const m = /^\[!([A-Za-z-]+)(?:\|([A-Za-z-]+))?\]([+-]?)\s*(.*)$/.exec(first);
      if (!m) continue;
      const type = m[1].toLowerCase();
      const color = paletteName(m[2] ?? "") ?? (CALLOUT_KIND[type] ? null : paletteName(type));
      const kind = CALLOUT_KIND[type] ?? "note";
      const title = m[4].trim() || type[0].toUpperCase() + type.slice(1);
      let depth = 0;
      let j = i;
      for (; j < toks.length; j++) {
        if (toks[j].type === "blockquote_open") depth++;
        else if (toks[j].type === "blockquote_close" && --depth === 0) break;
      }
      toks[i].attrJoin("class", `callout callout-${kind}${color ? ` c-${color}` : ""}`);
      toks[i].attrSet("data-callout", type);
      const fold = m[3];
      if (fold) {
        toks[i].tag = "details";
        toks[j].tag = "details";
        if (fold === "+") toks[i].attrSet("open", "");
      }
      const esc = state.md.utils.escapeHtml;
      const head = new state.Token("html_block", "", 0);
      const titleHtml = `<span class="callout-icon">${CALLOUT_ICON[kind]}</span> ${esc(title)}`;
      head.content = fold ? `<summary class="callout-title">${titleHtml}</summary>` : `<div class="callout-title">${titleHtml}</div>`;
      const body = rest.join("\n");
      if (body.trim()) {
        inline.content = body;
        inline.children = [];
        // The body now starts on the line after the marker (widgets count lines from here).
        if (inline.map) inline.map = [inline.map[0] + 1, inline.map[1]];
        state.md.inline.parse(body, state.md, state.env, inline.children);
        toks.splice(i + 1, 0, head);
      } else {
        toks.splice(i + 1, 3, head); // the marker line was the whole paragraph
      }
    }
  });

  // `#tags` become links to the tag view; `==text==` is highlighted.
  md.core.ruler.push("tags_marks", (state) => {
    const re = /(==[^=\n]+==)|((?:^|(?<=[\s(,]))#[A-Za-z_][\w/-]*)/g;
    for (const tok of state.tokens) {
      if (tok.type !== "inline" || !tok.children?.length) continue;
      const out: typeof tok.children = [];
      let inLink = 0;
      for (const ch of tok.children) {
        if (ch.type === "link_open") inLink++;
        if (ch.type === "link_close") inLink--;
        if (ch.type !== "text" || inLink > 0 || !/[#=]/.test(ch.content)) {
          out.push(ch);
          continue;
        }
        let last = 0;
        const text = ch.content;
        for (const m of text.matchAll(re)) {
          const at = m.index ?? 0;
          const piece = m[0];
          const tag = piece.startsWith("#") ? piece.slice(1).replace(/[/-]+$/, "") : "";
          if (piece.startsWith("#") && (/^[\d_]+$/.test(tag) || hexLooksLikeColor(piece))) continue;
          if (at > last) {
            const t = new state.Token("text", "", 0);
            t.content = text.slice(last, at);
            out.push(t);
          }
          if (piece.startsWith("==")) {
            // `==red:text==` is a coloured highlight; plain `==text==` stays yellow.
            const inner = piece.slice(2, -2);
            const cm = /^([A-Za-z]{2,12}):(?=\S)/.exec(inner);
            const color = cm ? paletteName(cm[1]) : null;
            const o = new state.Token("html_inline", "", 0);
            o.content = color ? `<mark class="c-${color}">` : "<mark>";
            const t = new state.Token("text", "", 0);
            t.content = color ? inner.slice(cm![0].length) : inner;
            const c = new state.Token("html_inline", "", 0);
            c.content = "</mark>";
            out.push(o, t, c);
            last = at + piece.length;
          } else {
            const o = new state.Token("link_open", "a", 1);
            o.attrs = [
              ["href", `mn-tag:${encodeURIComponent(tag)}`],
              ["class", "tag"],
            ];
            const t = new state.Token("text", "", 0);
            t.content = `#${tag}`;
            out.push(o, t, new state.Token("link_close", "a", -1));
            last = at + 1 + tag.length;
          }
        }
        if (last === 0) {
          out.push(ch);
          continue;
        }
        if (last < text.length) {
          const t = new state.Token("text", "", 0);
          t.content = text.slice(last);
          out.push(t);
        }
      }
      tok.children = out;
    }
  });

  md.core.ruler.push("source_lines", (state) => {
    const off = (state.env as RichEnv).mnLineOffset ?? 0;
    for (const tok of state.tokens) {
      if (tok.map && tok.nesting === 1) tok.attrSet("data-line", String(tok.map[0] + off));
    }
  });

  // Task list checkboxes. Clicking one in the rendered view toggles the
  // task in the source (the editor handles the click via `data-line`).
  md.core.ruler.push("task_lists", (state) => {
    for (const tok of state.tokens) {
      if (tok.type !== "inline" || !tok.children?.length) continue;
      const first = tok.children[0];
      const m = /^\[( |x|X)\]\s/.exec(first.content);
      if (first.type === "text" && m) {
        first.content = first.content.slice(m[0].length);
        const box = new state.Token("html_inline", "", 0);
        box.content = `<input type="checkbox" class="task" tabindex="-1"${m[1] === " " ? "" : " checked"}> `;
        tok.children.unshift(box);
      }
    }
  });

  installRich(md);

  // Executable cells (Phase 12): a ```lang {run} fence gets a header with a
  // Run button, and its ```output fence a status badge. Content is escaped
  // by markdown-it's own fence renderer; only our wrapper is HTML.
  const fence = md.renderer.rules.fence!;
  md.renderer.rules.fence = (tokens, idx, options, env, self) => {
    const tok = tokens[idx];
    const info = tok.info.trim();
    const lang = (info.split(/[\s{]/)[0] ?? "").toLowerCase();
    const attrs = /\{([^}]*)\}/.exec(info)?.[1] ?? "";
    const line = tok.map ? tok.map[0] + ((env as RichEnv).mnLineOffset ?? 0) : -1;
    const esc = md.utils.escapeHtml;
    const ctx: FenceCtx = {
      line,
      render: (src, firstLine) => {
        const sub = { ...env, mnLineOffset: firstLine };
        return md.renderer.render(md.parse(src, sub), md.options, sub);
      },
      renderInline: (src) => md.renderInline(src, { ...env, mnLineOffset: undefined }),
    };
    if (lang === "tabs") return renderTabs(tok.content, ctx);
    if (lang === "pinout") return renderPinout(tok.content, ctx);
    if (lang === "wiring") return renderWiring(tok.content, ctx);
    if (lang === "bom") return renderBom(tok.content, ctx);
    if (lang === "mermaid" || lang === "flow") {
      const svg = renderFlow(lang === "flow" && !/^\s*(flowchart|graph)\b/.test(tok.content) ? `flowchart TD\n${tok.content}` : tok.content);
      if (svg) return `<div class="mdflowwrap" data-line="${line}">${svg}</div>\n`;
    }
    if (lang === "output") {
      const ok = /\bok=true\b/.test(attrs);
      const ms = /\bms=(\d+)/.exec(attrs)?.[1];
      tok.info = "";
      // A program's output is shown as printed, without code colours.
      const body = (ok && renderNotebookOutput(attrs, tok.content)) || fence(tokens, idx, { ...options, highlight: null }, env, self);
      const badge = `${ok ? "✓" : "✗"}${ms ? ` ${esc(ms)} ms` : ""}`;
      return `<div class="nbout ${ok ? "ok" : "err"}" data-line="${line}"><span class="nbbadge">${badge}</span>${body}</div>`;
    }
    if (lang && /(^|\s)\.?run(\s|$)/.test(attrs)) {
      tok.info = lang;
      const body = fence(tokens, idx, options, env, self);
      return `<div class="nbcell" data-line="${line}"><div class="nbbar"><span class="nblang">${esc(lang)}</span><button class="nbrun" data-cell-line="${line}" title="Run this cell (Shift+Enter in the source)">▶ Run</button></div>${body}</div>`;
    }
    // Plain code blocks get a copy button (the editor copies the code's text).
    return `<div class="codewrap" data-line="${line}"><button class="mdcopy" tabindex="-1" title="Copy code">Copy</button>${fence(tokens, idx, options, env, self)}</div>`;
  };

  return md;
}

/** Obsidian callout types and their aliases → the style used. */
const CALLOUT_KIND: Record<string, string> = {
  note: "note", info: "info", todo: "info",
  tip: "tip", hint: "tip", important: "tip",
  success: "success", check: "success", done: "success",
  question: "question", help: "question", faq: "question",
  warning: "warning", caution: "warning", attention: "warning",
  failure: "danger", fail: "danger", missing: "danger", danger: "danger", error: "danger", bug: "danger",
  example: "example", quote: "quote", cite: "quote",
  abstract: "abstract", summary: "abstract", tldr: "abstract",
};

const CALLOUT_ICON: Record<string, string> = {
  note: "✎", info: "ℹ", tip: "💡", success: "✓", question: "?", warning: "⚠", danger: "⚡", example: "▤", quote: "❝", abstract: "≡",
};

/** Only these link targets are followed from the preview. */
export function classifyHref(href: string): "wiki" | "tag" | "path" | "note" | "external" | "anchor" | "blocked" {
  if (href.startsWith("mn-wiki:")) return "wiki";
  if (href.startsWith("mn-path:")) return "path";
  if (href.startsWith("mn-tag:")) return "tag";
  if (href.startsWith("#")) return "anchor";
  if (/^(https?:|mailto:)/i.test(href)) return "external";
  if (/^[a-z][a-z0-9+.-]*:/i.test(href)) return "blocked"; // javascript:, file:, data: …
  return "note";
}

/** Resolve a relative link written in note `from`. */
export function resolveRelative(from: string, target: string): string {
  const parts = from.split("/");
  parts.pop();
  for (const seg of decodeURIComponent(target.split("#")[0]).split("/")) {
    if (seg === "" || seg === ".") continue;
    if (seg === "..") parts.pop();
    else parts.push(seg);
  }
  return parts.join("/");
}
