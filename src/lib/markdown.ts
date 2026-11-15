// Markdown preview renderer. Raw HTML is disabled (escaped), so a note
// cannot inject scripts into the app. Block elements carry `data-line`
// (0-based source line) for scroll sync; `[[Wiki links]]` become
// `mn-wiki:` links the editor resolves to notes.
import markdownit, { type MarkdownIt, type StateInline } from "markdown-it";

export function createRenderer(): MarkdownIt {
  const md = markdownit({ html: false, linkify: true, typographer: false });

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

  md.core.ruler.push("source_lines", (state) => {
    for (const tok of state.tokens) {
      if (tok.map && tok.nesting === 1) tok.attrSet("data-line", String(tok.map[0]));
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

  return md;
}

/** Only these link targets are followed from the preview. */
export function classifyHref(href: string): "wiki" | "note" | "external" | "anchor" | "blocked" {
  if (href.startsWith("mn-wiki:")) return "wiki";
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
