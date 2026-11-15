// CodeMirror 6 setup (decided in §2.5 R14): Markdown and C/C++ for v0.1.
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
} from "@codemirror/view";
import { defaultKeymap, history, historyKeymap, indentWithTab } from "@codemirror/commands";
import {
  bracketMatching,
  foldGutter,
  foldKeymap,
  indentOnInput,
  syntaxHighlighting,
  HighlightStyle,
} from "@codemirror/language";
import { searchKeymap, highlightSelectionMatches } from "@codemirror/search";
import { closeBrackets, closeBracketsKeymap } from "@codemirror/autocomplete";
import { markdown } from "@codemirror/lang-markdown";
import { cpp } from "@codemirror/lang-cpp";
import { tags as t } from "@lezer/highlight";
import type { Finding } from "./api";
import { scadExtension, type ScadSymbols } from "./scad";

export type LanguageId = "markdown" | "cpp" | "scad" | "plain";

export function languageFor(path: string): LanguageId {
  const ext = path.toLowerCase().split(".").pop() ?? "";
  if (["md", "markdown", "mdx"].includes(ext)) return "markdown";
  if (ext === "scad") return "scad";
  if (["ino", "pde", "c", "cc", "cpp", "cxx", "h", "hh", "hpp", "hxx"].includes(ext)) return "cpp";
  return "plain";
}

function languageExtension(id: LanguageId, scad?: ScadSymbols): Extension {
  switch (id) {
    case "scad":
      // OpenSCAD has no CodeMirror grammar; the C++ one highlights it well enough.
      return scad ? [cpp(), scadExtension(scad)] : cpp();
    case "markdown":
      return markdown();
    case "cpp":
      return cpp();
    default:
      return [];
  }
}

const oledTheme = EditorView.theme(
  {
    "&": { color: "var(--fg)", backgroundColor: "var(--bg)", height: "100%", fontSize: "var(--code-size)" },
    ".cm-scroller": { fontFamily: "var(--mono)", lineHeight: "1.55" },
    ".cm-content": { caretColor: "var(--cyan)", padding: "8px 0" },
    ".cm-cursor, .cm-dropCursor": { borderLeftColor: "var(--cyan)", borderLeftWidth: "2px" },
    "&.cm-focused .cm-selectionBackground, .cm-selectionBackground, ::selection": {
      backgroundColor: "rgba(6, 182, 212, 0.22) !important",
    },
    ".cm-gutters": { backgroundColor: "var(--bg)", color: "var(--fg-faint)", border: "none" },
    ".cm-activeLineGutter": { backgroundColor: "transparent", color: "var(--amber)" },
    ".cm-activeLine": { backgroundColor: "rgba(255,255,255,0.025)" },
    ".cm-foldPlaceholder": { backgroundColor: "var(--panel-2)", border: "none", color: "var(--fg-dim)" },
    ".cm-matchingBracket": { backgroundColor: "rgba(245,158,11,0.18)", outline: "1px solid rgba(245,158,11,0.5)" },
    ".cm-searchMatch": { backgroundColor: "rgba(245,158,11,0.25)" },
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

const oledHighlight = HighlightStyle.define([
  { tag: [t.keyword, t.controlKeyword, t.moduleKeyword], color: "#22d3ee" },
  { tag: [t.typeName, t.className, t.namespace], color: "#fbbf24" },
  { tag: [t.string, t.special(t.string), t.character], color: "#a3e635" },
  { tag: [t.number, t.bool, t.null, t.atom], color: "#f59e0b" },
  { tag: [t.comment, t.lineComment, t.blockComment], color: "#71717a", fontStyle: "italic" },
  { tag: [t.function(t.variableName), t.function(t.propertyName), t.macroName], color: "#67e8f9" },
  { tag: [t.processingInstruction, t.meta], color: "#c084fc" },
  { tag: [t.operator, t.punctuation, t.bracket], color: "#a1a1aa" },
  { tag: t.definition(t.variableName), color: "#e4e4e7" },
  { tag: t.heading1, color: "#f59e0b", fontWeight: "700", fontSize: "1.3em" },
  { tag: t.heading2, color: "#f59e0b", fontWeight: "700", fontSize: "1.15em" },
  { tag: [t.heading3, t.heading4, t.heading5, t.heading6], color: "#fbbf24", fontWeight: "700" },
  { tag: t.strong, fontWeight: "700", color: "#fafafa" },
  { tag: t.emphasis, fontStyle: "italic" },
  { tag: t.strikethrough, textDecoration: "line-through" },
  { tag: [t.link, t.url], color: "#06b6d4", textDecoration: "underline" },
  { tag: t.monospace, color: "#a3e635" },
  { tag: t.quote, color: "#a1a1aa", fontStyle: "italic" },
  { tag: t.list, color: "#06b6d4" },
  { tag: t.invalid, color: "#ef4444" },
]);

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
  /** Symbol store for `.scad` autocomplete and hover. */
  scad?: ScadSymbols;
  parent: HTMLElement;
  onChange: (doc: string) => void;
  /** Optional extras (ghost text). Placed first so their key bindings win. */
  extra?: Extension;
}

export function createEditor(opts: EditorOptions): { view: EditorView; language: Compartment } {
  const language = new Compartment();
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
      syntaxHighlighting(oledHighlight),
      bracketMatching(),
      closeBrackets(),
      rectangularSelection(),
      crosshairCursor(),
      highlightActiveLine(),
      highlightSelectionMatches(),
      keymap.of([...closeBracketsKeymap, ...defaultKeymap, ...searchKeymap, ...historyKeymap, ...foldKeymap, indentWithTab]),
      language.of(languageExtension(opts.language, opts.scad)),
      EditorView.lineWrapping,
      oledTheme,
      threatField,
      EditorView.updateListener.of((u) => {
        if (u.docChanged) opts.onChange(u.state.doc.toString());
      }),
    ],
  });
  return { view: new EditorView({ state, parent: opts.parent }), language };
}

/** Move the cursor to a 1-based line/column and scroll it into view. */
export function revealLine(view: EditorView, line: number, column = 1): void {
  const l = view.state.doc.line(Math.max(1, Math.min(line, view.state.doc.lines)));
  const pos = Math.min(l.from + Math.max(0, column - 1), l.to);
  view.dispatch({ selection: { anchor: pos }, effects: EditorView.scrollIntoView(pos, { y: "center" }) });
  view.focus();
}
