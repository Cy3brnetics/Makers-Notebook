// CodeMirror 6 setup (decided in §2.5 R14): Markdown and C/C++ are bundled;
// the other grammars load on demand (./editor/loaders.ts). Files no grammar
// knows are coloured by standard syntax (./editor/generic.ts), Markdown
// fences get a grammar per block (./editor/fences.ts), and structure tints
// show where functions and sections begin and end (./editor/structure.ts).
import { EditorState, StateField, StateEffect, type Extension, Compartment, RangeSetBuilder } from "@codemirror/state";
import {
  EditorView,
  Decoration,
  type DecorationSet,
  keymap,
  lineNumbers,
  highlightActiveLine,
  highlightActiveLineGutter,
  highlightSpecialChars,
  drawSelection,
  dropCursor,
  rectangularSelection,
  crosshairCursor,
  ViewPlugin,
} from "@codemirror/view";
import { defaultKeymap, history, historyKeymap, indentWithTab } from "@codemirror/commands";
import { bracketMatching, foldGutter, foldKeymap, indentOnInput, syntaxHighlighting } from "@codemirror/language";
import { searchKeymap, highlightSelectionMatches } from "@codemirror/search";
import { closeBrackets, closeBracketsKeymap } from "@codemirror/autocomplete";
import { cpp } from "@codemirror/lang-cpp";
import type { Finding } from "./api";
import { scadExtension, type ScadSymbols } from "./scad";
import { markdownSupport } from "./editor/fences";
import { genericLanguageFor } from "./editor/generic";
import { baseHighlight, codeBlockHighlight, genericHighlight, lazyHighlight } from "./editor/highlight";
import type { LanguageId } from "./editor/languages";
import { isLazyLanguage, loadLanguage } from "./editor/loaders";
import { structureTints } from "./editor/structure";

export { LANGUAGE_NAMES, languageFor, type EagerLanguageId, type LanguageId, type LazyLanguageId } from "./editor/languages";
export { isLazyLanguage, loadLanguage } from "./editor/loaders";

export interface LanguageOptions {
  /** The document: standard syntax guesses comment styles from it. */
  doc?: string;
  /** The file's path or name, a hint for the same. */
  path?: string;
  /** Symbol store for `.scad` autocomplete and hover. */
  scad?: ScadSymbols;
}

/** Standard syntax for a file no grammar knows. */
function genericExtension(o: LanguageOptions): Extension {
  const doc = o.doc ?? "";
  return [genericLanguageFor(doc.length > 65_536 ? doc.slice(0, 65_536) : doc, o.path ?? ""), syntaxHighlighting(lazyHighlight), syntaxHighlighting(genericHighlight)];
}

/**
 * The language extension available right away. `plain` (nothing matched) is
 * standard syntax; `text` (the chip's Plain text) is no colours at all. Lazy
 * grammars start empty: see resolveEditorLanguage.
 */
export function languageExtension(id: LanguageId, o: LanguageOptions = {}): Extension {
  switch (id) {
    case "scad":
      // OpenSCAD has no CodeMirror grammar; the C++ one highlights it well enough.
      return o.scad ? [cpp(), scadExtension(o.scad)] : cpp();
    case "markdown":
      // The extra styles colour the grammars of fenced code blocks.
      return [markdownSupport(), syntaxHighlighting(codeBlockHighlight), syntaxHighlighting(genericHighlight)];
    case "cpp":
      return cpp();
    case "plain":
      return genericExtension(o);
    default:
      return [];
  }
}

/** `p`, or standard syntax when the grammar cannot load. */
export function withGenericFallback(p: Promise<Extension>, o: LanguageOptions = {}): Promise<Extension> {
  return p.catch((e) => {
    console.warn("A grammar failed to load; using standard syntax.", e);
    return genericExtension(o);
  });
}

/** The full language extension, lazy grammars included. */
export function resolveEditorLanguage(id: LanguageId, o: LanguageOptions = {}): Promise<Extension> {
  return isLazyLanguage(id) ? withGenericFallback(loadLanguage(id), o) : Promise.resolve(languageExtension(id, o));
}

const oledTheme = EditorView.theme(
  {
    "&": { color: "var(--fg)", backgroundColor: "var(--bg)", height: "100%", fontSize: "var(--code-size)" },
    ".cm-scroller": { fontFamily: "var(--mono)", lineHeight: "1.55" },
    ".cm-content": { caretColor: "var(--cyan)", padding: "8px 0" },
    ".cm-cursor, .cm-dropCursor": { borderLeftColor: "var(--cyan)", borderLeftWidth: "2px" },
    "&.cm-focused .cm-selectionBackground, .cm-selectionBackground, ::selection": {
      backgroundColor: "color-mix(in srgb, var(--accent) 22%, transparent) !important",
    },
    ".cm-gutters": { backgroundColor: "var(--bg)", color: "var(--fg-faint)", border: "none" },
    ".cm-activeLineGutter": { backgroundColor: "transparent", color: "var(--amber)" },
    ".cm-activeLine": { backgroundColor: "var(--active-line)" },
    ".cm-foldPlaceholder": { backgroundColor: "var(--panel-2)", border: "none", color: "var(--fg-dim)" },
    ".cm-matchingBracket": { backgroundColor: "color-mix(in srgb, var(--accent-2) 18%, transparent)", outline: "1px solid color-mix(in srgb, var(--accent-2) 50%, transparent)" },
    ".cm-searchMatch": { backgroundColor: "color-mix(in srgb, var(--accent-2) 25%, transparent)" },
    ".cm-panels": { backgroundColor: "var(--panel)", color: "var(--fg)" },
    ".cm-specialChar": { color: "var(--red)", fontWeight: "700" },
    ".cm-tooltip": { backgroundColor: "var(--panel)", color: "var(--fg)", border: "1px solid var(--border, #3f3f46)" },
    ".cm-mn-scad-info code": { fontFamily: "var(--mono)", color: "var(--cyan)" },
    ".cm-mn-scad-info pre": { margin: "4px 0 0", whiteSpace: "pre-wrap", fontFamily: "var(--mono)", color: "var(--fg-dim)", maxWidth: "60ch", maxHeight: "16em", overflow: "auto" },
    ".cm-mn-scad-src": { marginTop: "4px", color: "var(--fg-faint)", fontSize: "0.85em" },
    ".cm-mn-scad-hover": { padding: "4px 8px" },
    ".cm-mn-threat": {
      backgroundColor: "rgba(239,68,68,0.25)",
      outline: "1px solid var(--red)",
      borderRadius: "2px",
    },
  },
  { dark: true },
);

// Invisible and bidi characters the default set misses (§3.19.2).
const extraSpecial = /[­͏؜ᅟᅠ᠎⁠-⁤ㅤﾠ]/;

const setThreats = StateEffect.define<DecorationSet>();
const threatField = StateField.define<DecorationSet>({
  create: () => Decoration.none,
  update(deco, tr) {
    deco = deco.map(tr.changes);
    for (const e of tr.effects) if (e.is(setThreats)) deco = e.value;
    return deco;
  },
  provide: (f) => EditorView.decorations.from(f),
});

/** Mark each finding (homoglyphs and invisible chars) in the document. */
export function markFindings(view: EditorView, findings: Finding[]): void {
  const b = new RangeSetBuilder<Decoration>();
  const len = view.state.doc.length;
  const sorted = [...findings].sort((a, z) => a.offset_utf16 - z.offset_utf16);
  for (const f of sorted) {
    const from = Math.min(f.offset_utf16, len);
    const to = Math.min(from + (f.codepoint > "U+FFFF" ? 2 : 1), len);
    if (to > from)
      b.add(from, to, Decoration.mark({ class: "cm-mn-threat", attributes: { title: `${f.threat} ${f.codepoint}` } }));
  }
  view.dispatch({ effects: setThreats.of(b.finish()) });
}

export interface EditorOptions {
  doc: string;
  language: LanguageId;
  /** The file's path or name: standard syntax uses it to guess comment styles. */
  path?: string;
  /** Symbol store for `.scad` autocomplete and hover. */
  scad?: ScadSymbols;
  parent: HTMLElement;
  onChange: (doc: string) => void;
  /** Optional extras (ghost text). Placed first so their key bindings win. */
  extra?: Extension;
}

/** The path each editor was opened with, for later language switches. */
const paths = new WeakMap<EditorView, string>();

export function createEditor(opts: EditorOptions): { view: EditorView; language: Compartment } {
  const language = new Compartment();
  const langOpts: LanguageOptions = { doc: opts.doc, path: opts.path, scad: opts.scad };
  // Set when the view is destroyed, so a grammar arriving late is dropped.
  let closed = false;
  const state = EditorState.create({
    doc: opts.doc,
    extensions: [
      opts.extra ?? [],
      lineNumbers(),
      highlightActiveLineGutter(),
      highlightSpecialChars({ addSpecialChars: extraSpecial }),
      history(),
      foldGutter(),
      drawSelection(),
      dropCursor(),
      EditorState.allowMultipleSelections.of(true),
      indentOnInput(),
      syntaxHighlighting(baseHighlight),
      bracketMatching(),
      closeBrackets(),
      rectangularSelection(),
      crosshairCursor(),
      highlightActiveLine(),
      highlightSelectionMatches(),
      keymap.of([...closeBracketsKeymap, ...defaultKeymap, ...searchKeymap, ...historyKeymap, ...foldKeymap, indentWithTab]),
      language.of(languageExtension(opts.language, langOpts)),
      structureTints(),
      EditorView.lineWrapping,
      oledTheme,
      threatField,
      ViewPlugin.define(() => ({ destroy: () => void (closed = true) })),
      EditorView.updateListener.of((u) => {
        if (u.docChanged) opts.onChange(u.state.doc.toString());
      }),
    ],
  });
  const view = new EditorView({ state, parent: opts.parent });
  if (opts.path) paths.set(view, opts.path);
  if (isLazyLanguage(opts.language)) {
    // Lazy grammars arrive a moment later; one that cannot load falls back to standard syntax.
    void withGenericFallback(loadLanguage(opts.language), langOpts).then((ext) => {
      if (!closed) view.dispatch({ effects: language.reconfigure(ext) });
    });
  }
  return { view, language };
}

/** Move the cursor to a 1-based line/column and scroll it into view. */
export function revealLine(view: EditorView, line: number, column = 1): void {
  const l = view.state.doc.line(Math.max(1, Math.min(line, view.state.doc.lines)));
  const pos = Math.min(l.from + Math.max(0, column - 1), l.to);
  view.dispatch({ selection: { anchor: pos }, effects: EditorView.scrollIntoView(pos, { y: "center" }) });
  view.focus();
}


/** Switch an open editor to another language (the chip's override). */
export function setEditorLanguage(view: EditorView, compartment: Compartment, id: LanguageId): void {
  const o: LanguageOptions = { doc: view.state.doc.sliceString(0, 65_536), path: paths.get(view) };
  if (isLazyLanguage(id)) {
    view.dispatch({ effects: compartment.reconfigure([]) });
    void withGenericFallback(loadLanguage(id), o).then((ext) => view.dispatch({ effects: compartment.reconfigure(ext) }));
  } else {
    view.dispatch({ effects: compartment.reconfigure(languageExtension(id, o)) });
  }
}
