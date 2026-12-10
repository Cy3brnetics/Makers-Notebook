// Syntax colours. One table drives both the editor (CodeMirror highlight
// styles) and rendered Markdown code blocks (class names plus a generated
// stylesheet), so a token has the same colour in both. Every colour is a
// design token (src/app.css, src/designs.css), so all designs and light/dark
// schemes follow automatically.
import { HighlightStyle } from "@codemirror/language";
import { Tag, tagHighlighter, tags as t, type Highlighter } from "@lezer/highlight";

/** Tags only the standard-syntax highlighter (./generic.ts) emits. */
export const genericTags = {
  /** `[section]` headers in INI/TOML-like files. */
  section: Tag.define("section"),
};

interface Rule {
  tag: Tag | readonly Tag[];
  /** Class used in rendered Markdown (`hl-` is prepended). */
  cls: string;
  color?: string;
  fontStyle?: string;
  fontWeight?: string;
  textDecoration?: string;
  /** Editor only: rendered code blocks keep one size. */
  fontSize?: string;
}

/** The base style for every editor (Markdown, C/C++, OpenSCAD use only this). */
const BASE: Rule[] = [
  { tag: [t.keyword, t.controlKeyword, t.moduleKeyword], cls: "kw", color: "var(--syn-keyword)" },
  { tag: [t.typeName, t.className, t.namespace], cls: "ty", color: "var(--syn-type)" },
  { tag: [t.string, t.special(t.string), t.character], cls: "str", color: "var(--syn-string)" },
  { tag: [t.number, t.bool, t.null, t.atom], cls: "num", color: "var(--syn-number)" },
  { tag: [t.comment, t.lineComment, t.blockComment], cls: "com", color: "var(--syn-comment)", fontStyle: "italic" },
  { tag: [t.function(t.variableName), t.function(t.propertyName), t.macroName], cls: "fn", color: "var(--syn-func)" },
  { tag: [t.processingInstruction, t.meta], cls: "meta", color: "var(--syn-meta)" },
  { tag: [t.operator, t.punctuation, t.bracket], cls: "punct", color: "var(--syn-punct)" },
  { tag: t.definition(t.variableName), cls: "def", color: "var(--fg)" },
  { tag: t.heading1, cls: "h1", color: "var(--syn-heading)", fontWeight: "700", fontSize: "1.3em" },
  { tag: t.heading2, cls: "h2", color: "var(--syn-heading)", fontWeight: "700", fontSize: "1.15em" },
  { tag: [t.heading3, t.heading4, t.heading5, t.heading6], cls: "h3", color: "var(--syn-heading-2)", fontWeight: "700" },
  { tag: t.strong, cls: "strong", fontWeight: "700", color: "var(--syn-strong)" },
  { tag: t.emphasis, cls: "em", fontStyle: "italic" },
  { tag: t.strikethrough, cls: "strike", textDecoration: "line-through" },
  { tag: [t.link, t.url], cls: "link", color: "var(--syn-link)", textDecoration: "underline" },
  { tag: t.monospace, cls: "mono", color: "var(--syn-string)" },
  { tag: t.quote, cls: "quote", color: "var(--syn-punct)", fontStyle: "italic" },
  { tag: t.list, cls: "list", color: "var(--syn-link)" },
  { tag: t.invalid, cls: "bad", color: "var(--red)" },
];

/** Tags the lazily loaded grammars emit that BASE leaves at the text colour. */
const NESTED: Rule[] = [
  { tag: [t.propertyName, t.attributeName], cls: "prop", color: "var(--syn-prop, var(--syn-link))" },
  { tag: [t.function(t.propertyName), t.function(t.definition(t.variableName))], cls: "fn", color: "var(--syn-func)" },
  { tag: [t.standard(t.variableName), t.special(t.variableName)], cls: "fn", color: "var(--syn-func)" },
  { tag: [t.self, t.modifier], cls: "kw", color: "var(--syn-keyword)" },
  { tag: [t.color, t.constant(t.variableName)], cls: "num", color: "var(--syn-number)" },
  { tag: t.annotation, cls: "meta", color: "var(--syn-meta)" },
  { tag: t.inserted, cls: "ins", color: "var(--green)" },
  { tag: t.deleted, cls: "del", color: "var(--red)" },
  { tag: t.changed, cls: "chg", color: "var(--amber)" },
];
/** Link labels: coloured beside lazy grammars, but not in Markdown (fence info, `[label]`). */
const LABEL: Rule = { tag: t.labelName, cls: "meta", color: "var(--syn-meta)" };

/** Standard-syntax extras. */
const GENERIC: Rule[] = [{ tag: genericTags.section, cls: "sec", color: "var(--syn-heading-2)", fontWeight: "700" }];

const style = (rules: Rule[]) => HighlightStyle.define(rules.map(({ cls: _cls, ...spec }) => spec));

/** Every editor. */
export const baseHighlight = style(BASE);
/** Beside lazily loaded grammars, so the bundled ones keep their exact colours. */
export const lazyHighlight = style([...NESTED, LABEL]);
/** In the Markdown editor, for the grammars of fenced code blocks. */
export const codeBlockHighlight = style(NESTED);
/** Beside the standard-syntax language. */
export const genericHighlight = style(GENERIC);

const PREVIEW: Rule[] = [...BASE, ...NESTED, ...GENERIC];

/** Class names for rendered code blocks (`hl-kw`, `hl-str` …). */
export const previewHighlighter: Highlighter = tagHighlighter(PREVIEW.map((r) => ({ tag: r.tag, class: `hl-${r.cls}` })));

/** The stylesheet for those classes, one rule per class, sizes left out. */
export function codeHighlightCss(): string {
  const seen = new Map<string, string>();
  for (const r of PREVIEW) {
    if (seen.has(r.cls)) continue;
    const decl = [
      r.color && `color:${r.color}`,
      r.fontStyle && `font-style:${r.fontStyle}`,
      r.fontWeight && `font-weight:${r.fontWeight}`,
      r.textDecoration && `text-decoration:${r.textDecoration}`,
    ].filter(Boolean);
    seen.set(r.cls, `.hl-${r.cls}{${decl.join(";")}}`);
  }
  return [...seen.values()].join("\n");
}
