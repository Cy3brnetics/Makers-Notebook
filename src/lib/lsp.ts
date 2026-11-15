// clangd in CodeMirror: diagnostics, completion, hover, go to definition (F12 / Ctrl+click).
// One shared listener routes `lsp://diagnostics` to the editor showing that file.
import { autocompletion, type CompletionContext, type CompletionResult } from "@codemirror/autocomplete";
import { setDiagnostics, lintGutter, type Diagnostic } from "@codemirror/lint";
import type { Extension } from "@codemirror/state";
import { EditorView, ViewPlugin, hoverTooltip, keymap, type ViewUpdate } from "@codemirror/view";
import { codeApi, onLspDiagnostics, type LspDiagnostic } from "./codeapi";

const views = new Map<string, EditorView>();
const pending = new Map<string, LspDiagnostic[]>();
let listening = false;

/** LSP line/character (UTF-16) to a document offset. */
export function offsetOf(doc: { lines: number; line(n: number): { from: number; length: number } }, line: number, character: number): number {
  const l = doc.line(Math.min(Math.max(1, line + 1), doc.lines));
  return l.from + Math.min(character, l.length);
}

export function toCm(doc: Parameters<typeof offsetOf>[0], d: LspDiagnostic[]): Diagnostic[] {
  return d.map((x) => {
    const from = offsetOf(doc, x.line, x.character);
    const to = Math.max(from, offsetOf(doc, x.end_line, x.end_character));
    return { from, to, severity: x.severity === "hint" ? "info" : x.severity, message: x.message, source: x.source ?? "clangd" };
  });
}

function apply(path: string): void {
  const v = views.get(path);
  const d = pending.get(path);
  if (!v || !d) return;
  v.dispatch(setDiagnostics(v.state, toCm(v.state.doc, d)));
}

function ensureListener(): void {
  if (listening) return;
  listening = true;
  void onLspDiagnostics((path, d) => {
    pending.set(path, d);
    apply(path);
  });
}

function position(view: EditorView, pos: number): { line: number; character: number } {
  const l = view.state.doc.lineAt(pos);
  return { line: l.number - 1, character: pos - l.from };
}

export interface LspOptions {
  path: string;
  /** Jump to a definition (project-relative or absolute path, 1-based line/column). */
  open: (path: string, line: number, column: number) => void;
}

export function clangd(o: LspOptions): Extension {
  ensureListener();
  let timer: ReturnType<typeof setTimeout> | undefined;
  const sync = (view: EditorView): void => {
    clearTimeout(timer);
    timer = setTimeout(() => void codeApi.lspSync(o.path, view.state.doc.toString()).catch(() => undefined), 300);
  };
  const plugin = ViewPlugin.fromClass(
    class {
      constructor(readonly view: EditorView) {
        views.set(o.path, view);
        void codeApi.lspSync(o.path, view.state.doc.toString()).catch(() => undefined);
        apply(o.path);
      }
      update(u: ViewUpdate): void {
        if (u.docChanged) sync(u.view);
      }
      destroy(): void {
        clearTimeout(timer);
        if (views.get(o.path) === this.view) views.delete(o.path);
        void codeApi.lspClose(o.path).catch(() => undefined);
      }
    },
  );
  const complete = async (ctx: CompletionContext): Promise<CompletionResult | null> => {
    const word = ctx.matchBefore(/[\w]+/);
    const trigger = ctx.matchBefore(/(\.|->|::)$/);
    if (!word && !trigger && !ctx.explicit) return null;
    // Send the current text first so the server completes what is on screen.
    clearTimeout(timer);
    await codeApi.lspSync(o.path, ctx.state.doc.toString()).catch(() => undefined);
    const l = ctx.state.doc.lineAt(ctx.pos);
    const items = await codeApi.lspCompletion(o.path, l.number - 1, ctx.pos - l.from).catch(() => []);
    if (!items.length) return null;
    return {
      from: word ? word.from : ctx.pos,
      options: items.map((i) => ({ label: i.label, apply: i.insert, detail: i.detail ?? undefined, type: i.kind === 3 || i.kind === 2 ? "function" : i.kind === 6 ? "variable" : i.kind === 7 || i.kind === 22 ? "class" : undefined })),
      validFor: /^\w*$/,
    };
  };
  const hover = hoverTooltip(async (view, pos) => {
    const p = position(view, pos);
    const text = await codeApi.lspHover(o.path, p.line, p.character).catch(() => null);
    if (!text) return null;
    return {
      pos,
      create: () => {
        const dom = document.createElement("pre");
        dom.className = "cm-mn-lsp-hover";
        dom.textContent = text.replace(/^---$/gm, "").replace(/```\w*\n?/g, "").trim();
        return { dom };
      },
    };
  });
  const goto = async (view: EditorView, pos: number): Promise<boolean> => {
    const p = position(view, pos);
    const locs = await codeApi.lspDefinition(o.path, p.line, p.character).catch(() => []);
    if (!locs.length) return false;
    o.open(locs[0].path, locs[0].line + 1, locs[0].character + 1);
    return true;
  };
  return [
    plugin,
    lintGutter(),
    autocompletion({ override: [complete], activateOnTyping: true }),
    hover,
    keymap.of([{ key: "F12", run: (v) => (void goto(v, v.state.selection.main.head), true) }]),
    EditorView.domEventHandlers({
      mousedown: (e, view) => {
        if (!(e.ctrlKey || e.metaKey) || e.button !== 0) return false;
        const pos = view.posAtCoords({ x: e.clientX, y: e.clientY });
        if (pos == null) return false;
        e.preventDefault();
        void goto(view, pos);
        return true;
      },
    }),
    EditorView.baseTheme({ ".cm-mn-lsp-hover": { margin: 0, padding: "4px 8px", maxWidth: "70ch", maxHeight: "18em", overflow: "auto", whiteSpace: "pre-wrap", fontFamily: "var(--mono)", fontSize: "12px" } }),
  ];
}

const KEY = "mn.lsp.enabled";
export function lspEnabled(): boolean {
  return globalThis.localStorage?.getItem(KEY) !== "0";
}
export function setLspEnabled(on: boolean): void {
  globalThis.localStorage?.setItem(KEY, on ? "1" : "0");
  if (!on) void codeApi.lspStop().catch(() => undefined);
}
