// The `/` menu in the Markdown editor: type `/` at the start of a line (or
// after a list marker) to insert a block from the catalog, a sketch, or a colour.

import { autocompletion, type Completion, type CompletionContext, type CompletionResult } from "@codemirror/autocomplete";
import { EditorState, type Extension } from "@codemirror/state";
import type { EditorView } from "@codemirror/view";
import { BLOCKS, renderBlock } from "./blocks";
import { PALETTE } from "./palette";

/** Insert `text` replacing [from, to); block text goes on its own line(s). */
function insertBlock(view: EditorView, text: string, from: number, to: number): void {
  const line = view.state.doc.lineAt(from);
  const before = view.state.sliceDoc(line.from, from);
  const lead = before.trim() ? "\n\n" : "";
  const insert = lead + text;
  view.dispatch({ changes: { from, to, insert }, selection: { anchor: from + insert.length }, userEvent: "input.complete" });
}

export function slashOptions(onDraw?: (view: EditorView) => void): Completion[] {
  const blocks: Completion[] = BLOCKS.map((b) => ({
    label: `/${b.id}`,
    displayLabel: b.title,
    detail: b.id,
    info: b.description,
    type: "keyword",
    section: "Blocks",
    apply: (view, _c, from, to) => insertBlock(view, renderBlock(b.id), from, to),
  }));
  const draw: Completion = {
    label: "/draw",
    displayLabel: "Draw a sketch",
    detail: "{{draw}}",
    info: "Insert a sketch placeholder and open the sketch pad",
    type: "function",
    section: "Insert",
    boost: 10,
    apply: (view, _c, from, to) => {
      view.dispatch({ changes: { from, to, insert: "{{draw}}" }, selection: { anchor: from + 8 }, userEvent: "input.complete" });
      onDraw?.(view);
    },
  };
  const colors: Completion[] = PALETTE.map((c) => ({
    label: `/${c}`,
    displayLabel: `Colour: ${c}`,
    detail: `{${c}}(…)`,
    type: "constant",
    section: "Colour",
    apply: (view, _c, from, to) => {
      const insert = `{${c}}()`;
      view.dispatch({ changes: { from, to, insert }, selection: { anchor: from + insert.length - 1 }, userEvent: "input.complete" });
    },
  }));
  return [draw, ...blocks, ...colors];
}

export function slashSource(onDraw?: (view: EditorView) => void) {
  const options = slashOptions(onDraw);
  return (ctx: CompletionContext): CompletionResult | null => {
    // Only at the start of a line (after indentation or a list marker), so paths in prose don't pop it up.
    const m = ctx.matchBefore(/^\s*(?:[-*+]\s+|>\s*)?\/[\w-]*$/);
    if (!m) return null;
    const from = m.from + m.text.lastIndexOf("/");
    // Not inside a fenced code block.
    const doc = ctx.state.doc;
    const lineNo = doc.lineAt(ctx.pos).number;
    let fence = false;
    for (let i = 1; i < lineNo; i++) if (/^ {0,3}(`{3,}|~{3,})/.test(doc.line(i).text)) fence = !fence;
    if (fence) return null;
    return { from, options, validFor: /^\/[\w-]*$/ };
  };
}

/** The editor extension: autocompletion with the `/` source for Markdown files. */
export function slashMenu(onDraw?: (view: EditorView) => void): Extension {
  return [autocompletion({ activateOnTyping: true, icons: false }), EditorState.languageData.of(() => [{ autocomplete: slashSource(onDraw) }])];
}
