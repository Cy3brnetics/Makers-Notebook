// Code blocks in rendered Markdown, coloured like the editor: the same
// grammars (Lezer parsers already in the bundle, lazy ones once loaded), the
// same standard-syntax fallback, and class names whose stylesheet is built
// from the editor's own colour table (./highlight.ts).
//
// Output is escaped text and <span class="hl-…"> only. A grammar that is
// still loading is drawn with standard syntax inside
// <span class="hl-wait" data-hl-lang="…">, which is redrawn in place when it
// arrives; the next render uses it directly.
import type { Language } from "@codemirror/language";
import { cppLanguage } from "@codemirror/lang-cpp";
import { highlightCode } from "@lezer/highlight";
import { fromContent } from "../langdetect";
import { markdownSupport, resolveFence } from "./fences";
import { genericLanguage, guessGenericOptions } from "./generic";
import { codeHighlightCss, previewHighlighter } from "./highlight";
import type { LanguageId, LazyLanguageId } from "./languages";
import { isLazyLanguage, loadedLanguage, loadRawLanguage } from "./loaders";

export { codeHighlightCss };

/** Larger blocks are shown escaped but uncoloured. */
const MAX_CODE = 512 * 1024;
/** Detection looks at this much of an unlabeled block. */
const SAMPLE = 64 * 1024;
const CACHE_SIZE = 300;
const CACHE_MAX_CODE = 100 * 1024;

const ESC: Record<string, string> = { "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" };
export const escapeHtml = (s: string) => s.replace(/[&<>"]/g, (c) => ESC[c]);

const cache = new Map<string, string>();

function generic(code: string, hint: string): Language {
  return genericLanguage(guessGenericOptions(code.length > SAMPLE ? code.slice(0, SAMPLE) : code, hint));
}

/** A parser-ready language for `id`, or the lazy grammar to wait for. */
function pick(id: LanguageId): { lang: Language | null; wait: LazyLanguageId | null } {
  if (id === "cpp" || id === "scad") return { lang: cppLanguage, wait: null };
  if (id === "markdown") return { lang: markdownSupport().language, wait: null };
  if (!isLazyLanguage(id)) return { lang: null, wait: null };
  const lang = loadedLanguage(id);
  if (lang) return { lang, wait: null };
  void loadRawLanguage(id).then(
    () => upgrade(id),
    () => undefined,
  );
  return { lang: null, wait: id };
}

function render(code: string, lang: Language): string {
  const tree = lang.parser.parse(code);
  let out = "";
  highlightCode(
    code,
    tree,
    previewHighlighter,
    (text, classes) => {
      out += classes ? `<span class="${classes}">${escapeHtml(text)}</span>` : escapeHtml(text);
    },
    () => {
      out += "\n";
    },
  );
  return out;
}

/** HTML for a code block's content (no <pre>/<code>), given the fence's info string. */
export function highlightToHtml(code: string, info: string): string {
  if (!code) return "";
  const target = resolveFence(info);
  if (target.kind === "plain" || code.length > MAX_CODE) return escapeHtml(code);
  const key = `${target.kind === "lang" ? target.id : target.kind === "generic" ? `g:${target.hint}` : "auto"}\u0000${code}`;
  const hit = cache.get(key);
  if (hit !== undefined) {
    cache.delete(key);
    cache.set(key, hit);
    return hit;
  }
  let lang: Language | null = null;
  let wait: LazyLanguageId | null = null;
  if (target.kind === "lang") {
    ({ lang, wait } = pick(target.id));
    lang ??= generic(code, target.id);
  } else if (target.kind === "generic") {
    lang = generic(code, target.hint);
  } else {
    const id = fromContent(code.length > SAMPLE ? code.slice(0, SAMPLE) : code);
    if (id) ({ lang, wait } = pick(id));
    lang ??= generic(code, "");
  }
  ensureStyles();
  const html = render(code, lang);
  if (wait) return `<span class="hl-wait" data-hl-lang="${wait}">${html}</span>`;
  if (code.length <= CACHE_MAX_CODE) {
    cache.set(key, html);
    if (cache.size > CACHE_SIZE) cache.delete(cache.keys().next().value!);
  }
  return html;
}

/** Redraw blocks that were waiting for `id` (rendered Markdown already on screen). */
function upgrade(id: LazyLanguageId): void {
  if (typeof document === "undefined") return;
  for (const el of document.querySelectorAll<HTMLElement>(`span.hl-wait[data-hl-lang="${id}"]`)) {
    el.outerHTML = highlightToHtml(el.textContent ?? "", id);
  }
}

/** Load a grammar ahead of rendering (tests, or a caller that knows what is coming). */
export async function preloadCodeLanguage(id: LazyLanguageId): Promise<void> {
  await loadRawLanguage(id);
}

let styled = false;
/** The class stylesheet, added to the page once. */
function ensureStyles(): void {
  if (styled || typeof document === "undefined") return;
  styled = true;
  const el = document.createElement("style");
  el.dataset.mn = "code-highlight";
  el.textContent = codeHighlightCss();
  document.head.appendChild(el);
}
