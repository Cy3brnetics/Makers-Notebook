// Language servers in CodeMirror: diagnostics, completion, hover, go to definition (F12 / Ctrl+click).
// The backend picks the server per file (clangd, rust-analyzer, typescript-language-server,
// svelte-language-server); a server that is not installed just answers nothing.
// One shared listener routes `lsp://diagnostics` to the editor showing that file.
import { autocompletion, type CompletionContext, type CompletionResult } from "@codemirror/autocomplete";
import { setDiagnostics, lintGutter, type Diagnostic } from "@codemirror/lint";
import type { Extension } from "@codemirror/state";
import { EditorView, ViewPlugin, hoverTooltip, keymap, type ViewUpdate } from "@codemirror/view";
import { codeApi, languageServerFor, onLspDiagnostics, type LspDiagnostic } from "./codeapi";

const views = new Map<string, EditorView>();
const pending = new Map<string, LspDiagnostic[]>();
let listening = false;

/** LSP line/character (UTF-16) to a document offset. */
export function offsetOf(doc: { lines: number; line(n: number): { from: number; length: number } }, line: number, character: number): number {
  const l = doc.line(Math.min(Math.max(1, line + 1), doc.lines));
  return l.from + Math.min(character, l.length);
}

/** `server` names the source of diagnostics that do not name their own. */
export function toCm(doc: Parameters<typeof offsetOf>[0], d: LspDiagnostic[], server = "clangd"): Diagnostic[] {
  return d.map((x) => {
    const from = offsetOf(doc, x.line, x.character);
    const to = Math.max(from, offsetOf(doc, x.end_line, x.end_character));
    return { from, to, severity: x.severity === "hint" ? "info" : x.severity, message: x.message, source: x.source ?? server };
  });
}

function apply(path: string): void {
  const v = views.get(path);
  const d = pending.get(path);
  if (!v || !d) return;
  v.dispatch(setDiagnostics(v.state, toCm(v.state.doc, d, languageServerFor(path) ?? "lsp")));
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

/** Whether an editor for this file should attach the language server client. */
export function hasLanguageServer(path: string): boolean {
  return languageServerFor(path) !== null;
}

/** The word before the cursor and whether a member-access trigger was just typed. */
export function completionPrefix(before: string): { word: string; trigger: boolean } {
  return { word: /[\w$]+$/.exec(before)?.[0] ?? "", trigger: /(\.|->|::)$/.test(before) };
}

export function languageServer(o: LspOptions): Extension {
  ensureListener();
  let timer: ReturnType<typeof setTimeout> | undefined;
  const sync = (view: EditorView): void => {
    clearTimeout(timer);
    timer = setTimeout(() => void codeApi.lspSync(o.path, view.state.doc.toString()).catch(() => undefined), 300);
  };
  const plugin = ViewPlugin.fromClass(
    class {
      // The editor announces a completed save with this event. Servers that
      // check on save (rust-analyzer runs cargo check) need to hear about it.
      readonly saved = (e: Event): void => {
        const d = (e as CustomEvent<{ path?: string; from?: string }>).detail;
        if (d?.path !== o.path || d.from !== "editor") return;
        clearTimeout(timer);
        void codeApi.lspSync(o.path, this.view.state.doc.toString(), true).catch(() => undefined);
      };
      constructor(readonly view: EditorView) {
        views.set(o.path, view);
        void codeApi.lspSync(o.path, view.state.doc.toString()).catch(() => undefined);
        apply(o.path);
        globalThis.addEventListener?.("mn:file-changed", this.saved);
      }
      update(u: ViewUpdate): void {
        if (u.docChanged) sync(u.view);
      }
      destroy(): void {
        clearTimeout(timer);
        globalThis.removeEventListener?.("mn:file-changed", this.saved);
        if (views.get(o.path) === this.view) views.delete(o.path);
        void codeApi.lspClose(o.path).catch(() => undefined);
      }
    },
  );
  const complete = async (ctx: CompletionContext): Promise<CompletionResult | null> => {
    const line = ctx.state.doc.lineAt(ctx.pos);
    const { word: typed, trigger } = completionPrefix(line.text.slice(0, ctx.pos - line.from));
    const word = typed ? { from: ctx.pos - typed.length } : null;
    if (!word && !trigger && !ctx.explicit) return null;
    // Send the current text first so the server completes what is on screen.
    clearTimeout(timer);
    await codeApi.lspSync(o.path, ctx.state.doc.toString()).catch(() => undefined);
    const items = await codeApi.lspCompletion(o.path, line.number - 1, ctx.pos - line.from, typed).catch(() => []);
    if (!items.length) return null;
    return {
      from: word ? word.from : ctx.pos,
      options: items.map((i) => ({ label: i.label, apply: i.insert, detail: i.detail ?? undefined, type: i.kind === 3 || i.kind === 2 ? "function" : i.kind === 6 ? "variable" : i.kind === 7 || i.kind === 22 ? "class" : undefined })),
      validFor: /^[\w$]*$/,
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
