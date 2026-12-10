<script lang="ts">
  import { lockPaths, lockState, unlockPaths } from "../locks.svelte";
  import { can } from "../webcaps";
  import { onDestroy, onMount, tick } from "svelte";
  import { EditorView, keymap } from "@codemirror/view";
  import { searchPanelOpen } from "@codemirror/search";
  import { redo, selectAll, toggleComment, undo } from "@codemirror/commands";
  import { showMenu, copyText, type MenuInput } from "../contextmenu.svelte";
  import { pathItems } from "../filemenu";
  import { headingLevel, linkAt, locate, setHeading, table, taskState, toggleTask, toggleWrap } from "../mdedit";
  import { api, type FileView } from "../api";
  import { createEditor, LANGUAGE_NAMES, markFindings, revealLine, setEditorLanguage, type LanguageId } from "../editor";
  import { COMMON_LANGUAGES, detectLanguage, resolveLanguage, setOverride, type Detection } from "../langdetect";
  import { setStructureTintLevel, structureTintLevel, TINT_LEVELS } from "../editor/structure"; // mn hook: structure tints menu
  import { showWhoChanged, whoChanged } from "../editor/whochanged";
  import { provApi, runLink } from "../provapi";
  import { detectIndent, formatBytes, gzipSize, minPath, runBuiltin, toolsFor, type FormatAction, type FormatTool } from "../format/index";
  import { formatApi } from "../format/api";
  import type { Compartment } from "@codemirror/state";
  import { indentUnit } from "@codemirror/language";
  import { app, discarding, errorText, mdDefault, openCad, openFile, openInspector, openKanban, openMindmap, openSingleton, openWorkbench, savers, setMdDefault, toast, type Column, type MdMode, closeColumn } from "../state.svelte";
  import { insertionChanges, library, type InsertDetail } from "../library.svelte";
  import { ai, askAi } from "../ai.svelte";
  import { aiApi, type FileMeta } from "../aiapi";
  import { ghostOptions } from "../assist.svelte";
  import { ghostText } from "../ghost";
  import { partHover } from "../parthover";
  import { hasLanguageServer, languageServer, lspEnabled } from "../lsp";
  import { Debouncer } from "../autosave";
  import { lockNotes, promptSecure, registerDecrypted, secure, unregisterDecrypted } from "../secure.svelte";
  import { makeThrottle } from "../secure";
  import { ScadSymbols } from "../scad";
  import DiffView from "./DiffView.svelte";
  import { classifyHref, createRenderer, resolveRelative } from "../markdown";
  import { decorate, newPreviewUi, richChange, richClick, richInput, type PreviewHost } from "../md/interact";
  import { replaceDraw } from "../md/fields";
  import { parseSketch, sketchId, type Sketch } from "../md/sketch";
  import { slashMenu } from "../md/slash";
  import SketchPad from "./md/SketchPad.svelte";
  import NotebookDashboard from "./NotebookDashboard.svelte";
  import { nbApi, nbRunning, runAll, runCellAt } from "../notebook.svelte";
  import type { FileDiff, HistoryVersion } from "../api";
  import { noteEditorFocus, registerEditor, unregisterEditor } from "../editorfocus";

  let { column, index }: { column: Extract<Column, { kind: "editor" }>; index: number } = $props();

  let host: HTMLDivElement | undefined = $state();
  let scad: ScadSymbols | undefined;
  let view: EditorView | undefined = $state.raw();
  // "Who changed this" overlay (signed provenance), toggled from the editor menu.
  let who = $state(false);
  async function refreshWho(): Promise<void> {
    if (!view) return;
    if (!who) return showWhoChanged(view, null);
    try {
      showWhoChanged(view, await provApi.whoChanged(column.path));
    } catch (e) {
      who = false;
      showWhoChanged(view, null);
      toast(`Who changed this: ${errorText(e)}`, "error", 6000);
    }
  }
  // Language: detected from the name, shebang, modeline or content; the chip overrides it.
  let detection = $state<Detection | null>(null);
  let langCompartment: Compartment | undefined;
  let installedTools = $state<Set<string>>(new Set());
  void formatApi.tools().then((t) => (installedTools = t));
  let file = $state<FileView | null>(null);
  let hexOffer = $state(false);
  let error = $state<string | null>(null);
  let dirty = $state(false);
  let saving = $state(false);
  let lastReveal = 0;
  // Set while the document is replaced from disk, so it does not count as an edit.
  let reloading = false;
  // Encrypted note: saves go through the encrypted path only; `awaitingKey` = still locked.
  let encrypted = $state(false);
  let awaitingKey = $state(false);
  const touchOk = makeThrottle(10_000);

  function askSelection(): void {
    if (!view) return;
    const sel = view.state.selection.main;
    if (sel.empty) return askAi(column.path, "", 1, true);
    askAi(column.path, view.state.sliceDoc(sel.from, sel.to), view.state.doc.lineAt(sel.from).number, false);
  }

  // ---- AI summary sidecar (.maker/ai/meta/, never written into the file)
  let meta = $state<FileMeta | null>(null);
  let showMeta = $state(false);
  let summarizing = $state(false);

  async function toggleSummary(): Promise<void> {
    showMeta = !showMeta;
    if (showMeta && !meta) await summarize();
  }

  async function summarize(): Promise<void> {
    const model = ai.status?.privacy.default_model || ai.modelRef;
    if (!model) return toast("Pick a model in the AI chat first.", "info");
    if (dirty) await save(true);
    summarizing = true;
    try {
      meta = await aiApi.summarize(column.path, model);
    } catch (e) {
      toast(errorText(e), "error", 6000);
    } finally {
      summarizing = false;
    }
  }

  const name = $derived(column.path.split("/").pop() ?? column.path);
  const focused = $derived(app.columns[app.focused]?.id === column.id);
  // The focused editor's file details for the status bar.
  $effect(() => {
    if (focused && file && file.text !== null) app.activeFile = { path: column.path, encoding: file.encoding, lineEnding: file.line_ending, findings: file.findings.length };
  });

  $effect(() => {
    app.dirty[column.id] = dirty;
  });

  // Jump to a line when a search result or diagnostic opens this file.
  $effect(() => {
    const r = column.reveal;
    if (r && view && r.nonce !== lastReveal) {
      lastReveal = r.nonce;
      if (mdMode === "read") void setMode("edit");
      revealLine(view, r.line, r.column);
    }
  });

  // Set when edits arrive during a save, so another save follows.
  let again = false;
  let savedAt = $state(0);
  let saveError = $state<string | null>(null);
  const auto = new Debouncer(() => void save(true), () => app.autosave.delayMs);

  /** Save the buffer. `silent` (autosave) reports errors in the header instead of a toast. */
  async function save(silent = false): Promise<void> {
    if (!view || !file || file.text === null) return;
    if (saving) {
      again = true;
      return;
    }
    auto.cancel();
    saving = true;
    // Read the text before the await: the view may be destroyed meanwhile.
    const text = view.state.doc.toString();
    try {
      // The editor works in LF. Restore the file's own style on write.
      const eol = file.line_ending === "crlf" ? "crlf" : file.line_ending === "cr" ? "cr" : "lf";
      if (encrypted) await api.noteSave(column.path, text);
      else await api.writeFile(column.path, text, file.encoding, eol);
      // Clean only if nothing was typed while the save was in flight.
      dirty = view ? view.state.doc.toString() !== text : false;
      savedAt = Date.now();
      saveError = null;
      window.dispatchEvent(new CustomEvent("mn:file-changed", { detail: { path: column.path, from: "editor" } }));
      if (who) void refreshWho();
      if (!silent) toast(`Saved ${column.path}`, "ok", 1500);
    } catch (e) {
      saveError = errorText(e);
      if (!silent) toast(saveError, "error", 6000);
    } finally {
      saving = false;
      if (again) {
        again = false;
        if (dirty) void save(true);
      } else if (dirty && app.autosave.enabled) {
        auto.schedule();
      }
    }
  }

  // ---- markdown preview
  const isMd = $derived(/\.(md|markdown)$/i.test(column.path));
  // Markdown opens rendered ("read"); double-click a block to edit it there.
  let mdMode = $state<MdMode>("edit");
  // Escape returns to the rendered view only when editing started from it.
  let cameFromRead = false;
  const preview = $derived(isMd && mdMode !== "edit");
  let html = $state("");
  let backlinks = $state<{ file: string; line: number; text: string }[]>([]);
  let previewEl: HTMLDivElement | undefined = $state();
  let renderer: ReturnType<typeof createRenderer> | null = null;
  let renderTimer: ReturnType<typeof setTimeout> | undefined;

  function renderPreview(): void {
    if (!preview || !view) return;
    renderer ??= createRenderer();
    html = renderer.render(view.state.doc.toString());
    void tick().then(() => {
      void loadImages();
      const article = previewEl?.querySelector<HTMLElement>("article.md");
      if (article) decorate(article, previewUi);
    });
  }

  // ---- rich Markdown (docs/markdown.md): controls, tabs, folds, path links, sketches
  const previewUi = newPreviewUi();
  const noteDir = () => (column.path.includes("/") ? column.path.slice(0, column.path.lastIndexOf("/") + 1) : "");
  const previewHost: PreviewHost = {
    lineCount: () => view?.state.doc.lines ?? 0,
    lineText: (n) => view?.state.doc.line(n + 1).text ?? "",
    setLine: (n, text) => setLine(n, text),
    openPath: (p, line, col) => openFile(p.startsWith("./") || p.startsWith("../") ? resolveRelative(column.path, p) : p, { line, column: col }),
    editSketch: (src) => void editSketch(src),
    drawAt: (line, nth) => (sketch = { path: `${noteDir()}attachments/sketch-${sketchId()}.svg`, initial: null, line, nth }),
  };
  /** The open sketch pad: the file it saves to, and for a new sketch the `{{draw}}` it replaces. */
  let sketch = $state<{ path: string; initial: Sketch | null; line?: number; nth?: number } | null>(null);
  async function editSketch(src: string): Promise<void> {
    for (const p of [resolveRelative(column.path, src), src.replace(/^\/+/, "")]) {
      try {
        const f = await api.readFile(p);
        const initial = f.text ? parseSketch(f.text) : null;
        if (!initial) toast("That SVG is not a sketch made here; starting a blank drawing will replace it on save.", "info", 6000);
        sketch = { path: p, initial };
        return;
      } catch {
        continue;
      }
    }
    sketch = { path: resolveRelative(column.path, src), initial: null };
  }
  /** Ctrl+Alt+D or `/draw`: a `{{draw}}` at the cursor, then the pad. */
  function drawAtCursor(v: EditorView, inserted = false): void {
    if (!inserted) {
      const { from, to } = v.state.selection.main;
      v.dispatch({ changes: { from, to, insert: "{{draw}}" }, selection: { anchor: from + 8 } });
    }
    const head = v.state.selection.main.head;
    const line = v.state.doc.lineAt(head);
    const nth = (line.text.slice(0, Math.max(0, head - line.from - 8)).match(/\{\{\s*draw\s*\}\}/g) ?? []).length;
    previewHost.drawAt(line.number - 1, nth);
  }
  async function saveSketch(svg: string): Promise<void> {
    if (!sketch || !view) return;
    const { path, line, nth } = sketch;
    try {
      await api.createFile(path).catch(() => undefined); // creates attachments/ the first time
      await api.writeFile(path, svg, "utf-8", "lf");
    } catch (e) {
      toast(`Could not save the sketch: ${errorText(e)}`, "error");
      return;
    }
    const old = imageUrls.get(path);
    if (old) URL.revokeObjectURL(old);
    imageUrls.delete(path);
    if (line !== undefined) {
      const dir = noteDir();
      const rel = path.startsWith(dir) ? path.slice(dir.length) : path;
      const link = `![sketch](${rel.split("/").map(encodeURIComponent).join("/")})`;
      const lines = view.state.doc.lines;
      const at = line >= 0 && line < lines && replaceDraw(view.state.doc.line(line + 1).text, nth ?? 0, link) !== null ? line : [...Array(lines).keys()].find((i) => replaceDraw(view!.state.doc.line(i + 1).text, 0, link) !== null);
      if (at !== undefined) setLine(at, replaceDraw(view.state.doc.line(at + 1).text, at === line ? (nth ?? 0) : 0, link)!);
      else insert(`\n${link}\n`);
      window.dispatchEvent(new CustomEvent("mn:tree-refresh"));
    }
    sketch = null;
    html = ""; // same Markdown, new file: force the image to reload
    await tick();
    renderPreview();
  }

  // Project images in the preview (`![](img.png)`, `![[img.png]]`): read through the app, shown as blob URLs.
  const imageUrls = new Map<string, string>();
  async function loadImages(): Promise<void> {
    const imgs = previewEl?.querySelectorAll<HTMLImageElement>("img[data-mn-src]") ?? [];
    for (const img of imgs) {
      const src = img.dataset.mnSrc ?? "";
      const tries = [resolveRelative(column.path, src), src.replace(/^\/+/, "")];
      for (const p of tries) {
        let url = imageUrls.get(p);
        if (!url) {
          try {
            const bytes = await api.readBytes(p);
            url = URL.createObjectURL(new Blob([bytes]));
            imageUrls.set(p, url);
          } catch {
            continue;
          }
        }
        img.src = url;
        img.removeAttribute("data-mn-src");
        break;
      }
      if (img.dataset.mnSrc) img.classList.add("missing");
    }
  }

  // Library inserts (ADR 0029): text at the cursor, missing includes at the top, one undo step.
  function onInsert(e: Event): void {
    const d = (e as CustomEvent<InsertDetail>).detail;
    if (!view || d.path !== column.path || d.handled) return;
    d.handled = true;
    const doc = view.state.doc.toString();
    const changes = insertionChanges(doc, view.state.selection.main.head, d.text, d.includes ?? []);
    view.dispatch({ changes, scrollIntoView: true, userEvent: "input.paste" });
    view.focus();
  }

  async function setMode(m: MdMode, focusEditor = false): Promise<void> {
    if (!isMd) return;
    const was = mdMode;
    mdMode = m;
    column.mode = m;
    if (m === "edit" && was === "read") cameFromRead = true;
    if (m === "read") cameFromRead = false;
    await tick();
    if (m !== "read" && view) {
      view.requestMeasure();
      if (focusEditor) view.focus();
    }
    if (m !== "edit") {
      renderPreview();
      if (was === "edit" || !backlinks.length) backlinks = await api.mdBacklinks(column.path).catch(() => []);
      if (m === "read") previewEl?.focus();
    }
  }

  // openFileAs() or a reopened workspace asks for a mode.
  $effect(() => {
    const m = column.mode;
    if (m && view && m !== mdMode) void setMode(m);
  });

  /** Double-click in the rendered view: edit at that spot. */
  async function editAt(e: MouseEvent): Promise<void> {
    if (!view || (e.target as HTMLElement).closest("a, input, button, select, .mdin, .mdtabbar, .mdprog")) return;
    const block = (e.target as HTMLElement).closest<HTMLElement>("[data-line]");
    const from = block ? Number(block.dataset.line) : 0;
    const blocks = [...(previewEl?.querySelectorAll<HTMLElement>("[data-line]") ?? [])].map((b) => Number(b.dataset.line));
    const to = blocks.find((n) => n > from) ?? from + 1;
    const word = window.getSelection()?.toString() ?? "";
    window.getSelection()?.removeAllRanges();
    const lines = view.state.doc.toString().split("\n");
    const at = locate(lines, from, to, word);
    await setMode(mdMode === "split" ? "split" : "edit", true);
    revealLine(view, at.line + 1, at.col + 1);
    if (word.trim() && view) {
      const l = view.state.doc.line(at.line + 1);
      view.dispatch({ selection: { anchor: l.from + at.col, head: Math.min(l.to, l.from + at.col + word.trim().length) } });
    }
  }

  /** Replace one source line (0-based). */
  function setLine(n: number, text: string): void {
    if (!view) return;
    const l = view.state.doc.line(n + 1);
    view.dispatch({ changes: { from: l.from, to: l.to, insert: text } });
  }

  function toggleTaskAt(n: number): void {
    if (!view || n < 0 || n >= view.state.doc.lines) return;
    const text = view.state.doc.line(n + 1).text;
    if (taskState(text)) setLine(n, toggleTask(text));
  }

  /** Keep the preview at the block the editor shows at its top. */
  function syncScroll(): void {
    if (!preview || !view || !previewEl) return;
    const top = view.lineBlockAtHeight(view.scrollDOM.scrollTop).from;
    const line = view.state.doc.lineAt(top).number - 1;
    let best: HTMLElement | null = null;
    for (const el of previewEl.querySelectorAll<HTMLElement>("[data-line]")) {
      if (Number(el.dataset.line) <= line) best = el;
      else break;
    }
    previewEl.scrollTop = best ? best.offsetTop - previewEl.offsetTop : 0;
  }

  // ---- executable cells (Phase 12)
  let dashboard = $state(false);
  let notebookText = $state("");
  const hasCells = (): boolean => !!view && /^ {0,3}(`{3,}|~{3,})[^\n]*\{[^}\n]*\brun\b/m.test(view.state.doc.toString());
  const docText = (): string => view?.state.doc.toString() ?? "";
  /** Replace the note's text, touching only the changed middle (keeps the cursor and undo sane). */
  function setDocText(t: string): void {
    if (!view) return;
    const old = view.state.doc.toString();
    if (old === t) return;
    let a = 0;
    while (a < old.length && a < t.length && old[a] === t[a]) a++;
    let b = 0;
    while (b < old.length - a && b < t.length - a && old[old.length - 1 - b] === t[t.length - 1 - b]) b++;
    view.dispatch({ changes: { from: a, to: old.length - b, insert: t.slice(a, t.length - b) } });
  }
  const runLine = (line: number) => runCellAt(column.path, line, docText, setDocText);
  /** Shift+Enter in the source: run the cell the cursor is in. */
  function runCellAtCursor(v: EditorView): boolean {
    if (!isMd) return false;
    const cur = v.state.doc.lineAt(v.state.selection.main.head).number - 1;
    void nbApi.info(column.path, v.state.doc.toString()).then((info) => {
      const c = info.cells.find((c) => cur >= c.line && cur < c.end);
      if (c) void runLine(c.line);
    });
    return hasCells();
  }
  // Show which cells are running on their buttons.
  $effect(() => {
    const lines = nbRunning[column.path] ?? [];
    void html;
    for (const b of previewEl?.querySelectorAll<HTMLButtonElement>("button.nbrun") ?? []) {
      const busy = lines.includes(Number(b.dataset.cellLine));
      b.disabled = busy;
      b.textContent = busy ? "Running…" : "▶ Run";
    }
  });
  function notebookItems() {
    if (!isMd || !hasCells()) return [];
    return [
      "separator" as const,
      { label: "Run all cells", action: () => runAll(column.path, docText, setDocText) },
      { label: "Clear outputs", action: async () => setDocText(await nbApi.clear(docText())) },
      { label: "Restart kernels", action: async () => (await nbApi.restart(column.path), toast("Kernels restarted: variables are cleared.", "ok")) },
      { label: "Forget capability approval", action: async () => (await nbApi.revoke(column.path), toast("Approval removed; the next run asks again.", "ok")) },
    ];
  }

  async function onPreviewClick(e: MouseEvent): Promise<void> {
    const run = (e.target as HTMLElement).closest<HTMLButtonElement>("button.nbrun");
    if (run) {
      e.preventDefault();
      e.stopPropagation();
      void runLine(Number(run.dataset.cellLine));
      return;
    }
    if (richClick(e, previewHost, previewUi)) return;
    const box = (e.target as HTMLElement).closest<HTMLInputElement>("input.task");
    if (box) {
      e.preventDefault();
      const n = Number(box.closest<HTMLElement>("[data-line]")?.dataset.line ?? -1);
      toggleTaskAt(n);
      return;
    }
    const a = (e.target as HTMLElement).closest("a");
    if (!a) return;
    e.preventDefault();
    const href = a.getAttribute("href") ?? "";
    switch (classifyHref(href)) {
      case "wiki": {
        const target = decodeURIComponent(href.slice("mn-wiki:".length));
        const found = await api.mdResolve(target);
        if (found) return openFile(found);
        const dir = column.path.includes("/") ? column.path.slice(0, column.path.lastIndexOf("/") + 1) : "";
        const path = `${dir}${target}.md`;
        if (confirm(`No note named "${target}". Create ${path}?`)) {
          await api.createFile(path);
          await api.writeFile(path, `# ${target}\n\n`, "utf-8", "lf");
          window.dispatchEvent(new CustomEvent("mn:tree-refresh"));
          openFile(path);
        }
        return;
      }
      case "tag":
        library.tab = "notes";
        library.tag = decodeURIComponent(href.slice("mn-tag:".length));
        return openSingleton("library");
      case "note":
        return openFile(resolveRelative(column.path, href));
      case "external":
        await navigator.clipboard.writeText(href).catch(() => undefined);
        toast(`Link copied: ${href}`, "info");
        return;
      case "anchor":
      case "blocked":
        return;
    }
  }

  // ---- local history
  let showHistory = $state(false);
  let versions = $state<HistoryVersion[]>([]);
  let picked = $state<number | null>(null);
  let pickedDiff = $state<FileDiff[]>([]);

  async function toggleHistory(): Promise<void> {
    showHistory = !showHistory;
    if (!showHistory) return;
    if (dirty) await save(true);
    picked = null;
    try {
      versions = await api.historyVersions(column.path);
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  async function pick(i: number): Promise<void> {
    picked = i;
    pickedDiff = await api.historyDiff(column.path, i).catch(() => []);
  }

  /** Replace the buffer with an old version; autosave writes it as a new version. */
  async function restore(i: number): Promise<void> {
    if (!view) return;
    const text = await api.historyGet(column.path, i);
    view.dispatch({ changes: { from: 0, to: view.state.doc.length, insert: text } });
    toast(`Restored the version from ${ago(versions[i].ts)}`, "ok");
    showHistory = false;
    if (!app.autosave.enabled) toast("Autosave is off: press Ctrl+S to keep it.", "info");
  }

  function ago(ms: number): string {
    const s = Math.round((Date.now() - ms) / 1000);
    if (s < 60) return `${s}s ago`;
    if (s < 3600) return `${Math.round(s / 60)} min ago`;
    if (s < 86400) return `${Math.round(s / 3600)} h ago`;
    return new Date(ms).toLocaleString();
  }

  /** Focus left this column: save now instead of waiting for the pause. */
  function onFocusOut(e: FocusEvent): void {
    const to = e.relatedTarget as Node | null;
    if (to && (e.currentTarget as HTMLElement).contains(to)) return;
    if (dirty && app.autosave.enabled) void save(true);
  }

  /** Another view (the Kanban board) rewrote this file: pick up its text unless we hold unsaved edits. */
  async function onChanged(e: Event): Promise<void> {
    const d = (e as CustomEvent<{ path: string; from: string }>).detail;
    if (d.path !== column.path || d.from === "editor" || dirty || !view) return;
    try {
      const f = await api.readFile(column.path);
      if (f.text === null || dirty || !view) return;
      // Our own save coming back from the watcher: nothing to do (and no cursor jump).
      if (f.text === view.state.doc.toString()) return;
      reloading = true;
      view.dispatch({ changes: { from: 0, to: view.state.doc.length, insert: f.text } });
      reloading = false;
      file = f;
      markFindings(view, f.findings);
    } catch (err) {
      reloading = false;
      toast(errorText(err), "error");
    }
  }

  /** Reopen with a chosen encoding (the file engine's override). */
  async function reopenAs(enc: string): Promise<void> {
    if (!view || !file) return;
    if (dirty && !confirm("Reopening discards unsaved edits. Continue?")) {
      file = { ...file };
      return;
    }
    try {
      const f = await api.readFile(column.path, enc);
      if (f.text === null) throw `${column.path} cannot be shown as ${enc}`;
      reloading = true;
      view.dispatch({ changes: { from: 0, to: view.state.doc.length, insert: f.text } });
      reloading = false;
      file = f;
      dirty = false;
      markFindings(view, f.findings);
      toast(`Reopened as ${f.encoding_label}`, "info", 2000);
    } catch (e) {
      reloading = false;
      file = { ...file };
      toast(errorText(e), "error", 6000);
    }
  }

  /** Build the editor for text we hold in memory. */
  /** Esc (when editing started from the rendered view) and Ctrl+E switch back.
   *  Runs before the default keymap (whose Esc only collapses the selection),
   *  after ghost text, and never while the search panel is open. */
  function mdKeys() {
    return keymap.of([
      { key: "Escape", run: (v) => (isMd && cameFromRead && mdMode === "edit" && !searchPanelOpen(v.state) ? (void setMode("read"), true) : false) },
      { key: "Mod-e", run: () => (isMd ? (void setMode(mdMode === "edit" ? "read" : "edit"), true) : false) },
      { key: "Shift-Enter", run: (v) => runCellAtCursor(v) },
      { key: "Mod-Alt-d", run: (v) => (isMd ? (drawAtCursor(v), true) : false) },
    ]);
  }

  function previewKey(e: KeyboardEvent): void {
    if ((e.target as HTMLElement).closest("input, select, textarea")) return; // typing into a note control
    if ((e.key === "e" || e.key === "Enter") && !e.ctrlKey && !e.metaKey && !e.altKey && mdMode === "read") {
      e.preventDefault();
      void setMode("edit", true);
    } else if (e.key === "e" && (e.ctrlKey || e.metaKey)) {
      e.preventDefault();
      void setMode(mdMode === "edit" ? "read" : "edit", true);
    }
  }

  /** Apply a function to the selected text (or the word at the cursor). */
  function wrapSel(mark: string): void {
    if (!view) return;
    let { from, to } = view.state.selection.main;
    if (from === to) {
      const w = view.state.wordAt(from);
      if (w) ({ from, to } = w);
    }
    const out = toggleWrap(view.state.sliceDoc(from, to), mark);
    view.dispatch({ changes: { from, to, insert: out }, selection: { anchor: from, head: from + out.length } });
    view.focus();
  }

  function insert(text: string): void {
    if (!view) return;
    const { from, to } = view.state.selection.main;
    view.dispatch({ changes: { from, to, insert: text }, selection: { anchor: from + text.length } });
    view.focus();
  }

  async function followLink(target: string, kind: "wiki" | "md" | "url"): Promise<void> {
    if (kind === "url") return void window.open(target, "_blank");
    if (kind === "wiki") {
      const found = await api.mdResolve(target);
      if (found) return openFile(found);
      return toast(`No note named "${target}"`, "info");
    }
    if (classifyHref(target) === "note") openFile(resolveRelative(column.path, target));
    else if (classifyHref(target) === "external") window.open(target, "_blank");
  }

  function fileSection(): MenuInput[] {
    return [
      { label: "Save", shortcut: "Ctrl+S", disabled: !dirty, action: () => save() },
      { label: "Local history", checked: showHistory, action: toggleHistory },
      { label: "File", children: pathItems(column.path, false).filter((x): x is Exclude<MenuInput, false | null | undefined | ""> => !!x && x !== "separator" && !["Open", "Open as"].includes(x.label)) as never },
    ];
  }

  /** Right-click in the source editor. */
  function editorMenu(e: MouseEvent, v: EditorView): void {
    const pos = v.posAtCoords({ x: e.clientX, y: e.clientY });
    const sel = v.state.selection.main;
    // Right-clicking outside the selection moves the cursor there first.
    if (pos != null && (sel.empty || pos < sel.from || pos > sel.to)) v.dispatch({ selection: { anchor: pos } });
    const s2 = v.state.selection.main;
    const text = v.state.sliceDoc(s2.from, s2.to);
    const line = v.state.doc.lineAt(s2.head);
    const link = isMd ? linkAt(line.text, s2.head - line.from) : null;
    const task = isMd ? taskState(line.text) : null;
    const level = isMd ? headingLevel(line.text) : 0;
    const ro = encrypted && !view;
    const short = text.length > 30 ? `${text.slice(0, 30)}…` : text;
    showMenu(e, [
      link && { label: `Open link: ${link.target.length > 40 ? link.target.slice(0, 40) + "…" : link.target}`, action: () => followLink(link.target, link.kind) },
      link && { label: "Copy link", action: () => copyText(link.target) },
      link && "separator",
      task && { label: task === "open" ? "Mark task done" : "Mark task not done", action: () => setLine(line.number - 1, toggleTask(line.text)) },
      { label: "Undo", shortcut: "Ctrl+Z", action: () => undo(v) },
      { label: "Redo", shortcut: "Ctrl+Shift+Z", action: () => redo(v) },
      "separator",
      { label: "Cut", shortcut: "Ctrl+X", disabled: !text || ro, action: async () => (await copyText(text), v.dispatch({ changes: { from: s2.from, to: s2.to, insert: "" } })) },
      { label: "Copy", shortcut: "Ctrl+C", disabled: !text, action: () => copyText(text) },
      { label: "Paste", shortcut: "Ctrl+V", disabled: ro, action: async () => insert(await navigator.clipboard.readText().catch(() => "")) },
      { label: "Select all", shortcut: "Ctrl+A", action: () => selectAll(v) },
      text && "separator",
      text && { label: `Search the project for "${short}"`, action: () => ((app.searchSeed = text.slice(0, 200)), (app.searchOpen = true)) },
      text && !encrypted && { label: "Ask AI about the selection", action: askSelection },
      text && { label: "Clean up in the Workbench", action: () => openWorkbench(text) },
      text && isMd && { label: "Copy as code block", action: () => copyText("```\n" + text + "\n```") },
      "separator",
      isMd && {
        label: "Format",
        children: [
          { label: "Bold", action: () => wrapSel("**") },
          { label: "Italic", action: () => wrapSel("*") },
          { label: "Strikethrough", action: () => wrapSel("~~") },
          { label: "Inline code", action: () => wrapSel("`") },
          { label: "Link", action: () => (text ? insert(`[${text}](url)`) : insert("[text](url)")) },
          { label: "Heading 1", checked: level === 1, action: () => setLine(line.number - 1, setHeading(line.text, level === 1 ? 0 : 1)) },
          { label: "Heading 2", checked: level === 2, action: () => setLine(line.number - 1, setHeading(line.text, level === 2 ? 0 : 2)) },
          { label: "Heading 3", checked: level === 3, action: () => setLine(line.number - 1, setHeading(line.text, level === 3 ? 0 : 3)) },
          { label: task ? "Remove task box" : "Make a task", action: () => setLine(line.number - 1, task ? line.text.replace(/\[( |x|X)\]\s?/, "") : toggleTask(line.text)) },
          { label: "Quote", action: () => setLine(line.number - 1, line.text.startsWith("> ") ? line.text.slice(2) : `> ${line.text}`) },
        ],
      },
      isMd && {
        label: "Insert",
        children: [
          { label: "Task", action: () => insert("\n- [ ] ") },
          { label: "Table", action: () => insert("\n" + table(3, 2) + "\n") },
          { label: "Code block", action: () => insert("\n```\n\n```\n") },
          { label: "Wiki link", action: () => insert("[[]]") },
          { label: "Horizontal rule", action: () => insert("\n---\n") },
          { label: "Today's date", action: () => insert(new Date().toISOString().slice(0, 10)) },
        ],
      },
      !isMd && { label: "Toggle comment", shortcut: "Ctrl+/", action: () => toggleComment(v) },
      hasLanguageServer(column.path) && lspEnabled() && { label: "Go to definition", shortcut: "F12", action: () => (v.focus(), v.contentDOM.dispatchEvent(new KeyboardEvent("keydown", { key: "F12", bubbles: true }))) },
      // mn hook: structure tints (src/lib/editor/structure.ts), one setting for every editor and the rendered view
      { label: "Who changed this", checked: who, action: () => ((who = !who), void refreshWho()) },
      { label: "Structure tints", children: TINT_LEVELS.map((l) => ({ label: l[0].toUpperCase() + l.slice(1), checked: structureTintLevel() === l, action: () => setStructureTintLevel(l) })) },
      ...notebookItems(),
      isMd && { label: "Show rendered", shortcut: "Ctrl+E", action: () => setMode("read") },
      isMd && { label: mdMode === "split" ? "Hide rendered" : "Show rendered beside", action: () => setMode(mdMode === "split" ? "edit" : "split") },
      "separator",
      ...fileSection(),
    ]);
  }

  /** Right-click in the rendered Markdown. */
  function previewMenu(e: MouseEvent): void {
    const t = e.target as HTMLElement;
    const a = t.closest("a");
    const box = t.closest<HTMLInputElement>("input.task");
    const n = Number((box ?? t).closest<HTMLElement>("[data-line]")?.dataset.line ?? -1);
    const sel = window.getSelection()?.toString() ?? "";
    const href = a?.getAttribute("href") ?? "";
    const wiki = href.startsWith("mn-wiki:") ? decodeURIComponent(href.slice(8)) : null;
    const taskLine = view && n >= 0 ? view.state.doc.line(n + 1).text : "";
    showMenu(e, [
      a && { label: "Open link", action: () => (wiki ? followLink(wiki, "wiki") : followLink(href, classifyHref(href) === "external" ? "url" : "md")) },
      a && { label: "Copy link", action: () => copyText(wiki ?? href) },
      a && "separator",
      taskState(taskLine) && { label: taskState(taskLine) === "open" ? "Mark task done" : "Mark task not done", action: () => toggleTaskAt(n) },
      { label: "Edit here", shortcut: "double-click", action: () => editAt(e) },
      sel && { label: "Copy", shortcut: "Ctrl+C", action: () => copyText(sel) },
      sel && { label: `Search the project for "${sel.length > 30 ? sel.slice(0, 30) + "…" : sel}"`, action: () => ((app.searchSeed = sel.slice(0, 200)), (app.searchOpen = true)) },
      sel && !encrypted && { label: "Ask AI about this", action: () => askAi(column.path, sel, n + 1, false) },
      { label: "Copy all as Markdown", action: () => view && copyText(view.state.doc.toString()) },
      ...notebookItems(),
      "separator",
      { label: "Read", checked: mdMode === "read", action: () => setMode("read") },
      { label: "Edit", checked: mdMode === "edit", shortcut: "Ctrl+E", action: () => setMode("edit", true) },
      { label: "Split", checked: mdMode === "split", action: () => setMode("split") },
      { label: "Open Markdown as", children: [
        { label: "Rendered (default)", checked: mdDefault() === "read", action: () => setMdDefault("read") },
        { label: "Source", checked: mdDefault() === "edit", action: () => setMdDefault("edit") },
      ] },
      "separator",
      { label: "Board view", action: () => openKanban(column.path) },
      { label: "Mindmap view", action: () => openMindmap(column.path) },
      ...fileSection(),
    ]);
  }

  async function begin(f: FileView): Promise<void> {
    if (f.text === null) {
      error = `Binary file (${f.kind}, ${f.size.toLocaleString()} bytes): not shown as text.`;
      hexOffer = true;
      return;
    }
    if (f.encoding === "latin-1") {
      toast(`${column.path} is not valid UTF-8; opened as Latin-1 so it can be saved back unchanged.`, "info", 6000);
    }
    if (!host) return;
    detection = resolveLanguage(column.path, f.text);
    const lang = detection.id;
    if (lang === "scad") {
      scad = new ScadSymbols((src) => api.cadSymbols(column.path, src));
      void scad.refresh(f.text);
    }
    const created = createEditor({
      doc: f.text,
      language: lang,
      path: column.path, // mn hook: lets standard syntax pick comment styles by extension
      scad,
      // Ghost text never runs in an encrypted note (the backend refuses it as well).
      extra: [
        ...(encrypted
        ? []
        : [
            ghostText(ghostOptions(column.path)),
            ...(lang === "markdown" ? [partHover()] : []),
            ...(hasLanguageServer(column.path) && lspEnabled() ? [languageServer({ path: column.path, open: (p, line, col) => (p.startsWith("/") ? toast(`Defined outside the project: ${p}:${line}`, "info", 6000) : openFile(p, { line, column: col })) })] : []),
          ]),
        mdKeys(),
        whoChanged((sp) => {
          const l = runLink(sp.by.run);
          if (l.kind === "chat") openSingleton("chat");
          else if (l.kind === "run") openSingleton("runs");
          else if (l.kind === "agent") openSingleton("claude");
          toast(`${sp.by.display_name}${sp.by.run ? ` · run ${sp.by.run}` : ""}${sp.by.commit ? ` · commit ${sp.by.commit}` : ""}`, "info", 5000);
        }),
        ...(lang === "markdown" ? [slashMenu((v) => drawAtCursor(v, true))] : []),
        keymap.of([{ key: "Shift-Alt-f", run: () => (void formatBest("beautify"), true) }]),
        EditorView.domEventHandlers({ contextmenu: (e, v) => (editorMenu(e, v), true) }),
      ],
      parent: host,
      onChange: (doc) => {
        if (isMd) notebookText = doc;
        scad?.schedule(doc);
        if (preview) {
          clearTimeout(renderTimer);
          renderTimer = setTimeout(renderPreview, 120);
        }
        if (reloading) return;
        dirty = true;
        if (encrypted && touchOk()) void api.secureTouch();
        if (app.autosave.enabled) auto.schedule();
      },
    });
    view = created.view;
    if (isMd) notebookText = docText();
    langCompartment = created.language;
    // Markdown opens rendered unless asked otherwise, it is empty, or a search hit points into it.
    if (isMd) {
      const want = column.mode ?? (column.reveal || !f.text?.trim() ? "edit" : mdDefault());
      if (want !== "edit") void setMode(want);
    }
    view.scrollDOM.addEventListener("scroll", syncScroll, { passive: true });
    markFindings(view, f.findings);
    savers.set(column.id, (silent?: boolean) => save(silent));
    // Focus for the AI (chat turns, context preview). Encrypted notes are never offered.
    registerEditor(column.id, () => {
      if (!view || encrypted || awaitingKey) return null;
      const sel = view.state.selection.main;
      return { path: column.path, cursor_line: view.state.doc.lineAt(sel.head).number, selection: sel.empty ? null : view.state.sliceDoc(sel.from, sel.to) };
    });
  }

  // ---- language chip and Format menu

  function chooseLanguage(id: LanguageId | null): void {
    setOverride(column.path, id);
    detection = resolveLanguage(column.path, view?.state.doc.toString() ?? "");
    if (view && langCompartment) setEditorLanguage(view, langCompartment, detection.id);
  }

  function languageMenu(e: MouseEvent): void {
    const auto = detectLanguage(column.path, view?.state.doc.toString() ?? "");
    const how = auto.by === "none" ? "nothing matched" : `from the ${auto.by}`;
    showMenu(e, [
      { label: `Auto: ${LANGUAGE_NAMES[auto.id]} (${how})`, checked: detection?.by !== "override", action: () => chooseLanguage(null) },
      "separator",
      ...COMMON_LANGUAGES.map((id) => ({ label: LANGUAGE_NAMES[id], checked: detection?.by === "override" && detection.id === id, action: () => chooseLanguage(id) })),
    ]);
  }

  function baseName(p: string): string {
    return p.split("/").pop() ?? p;
  }

  async function runFormat(action: FormatAction, tool: FormatTool, mode: "in-place" | "copy"): Promise<void> {
    if (!view || !detection || !file) return;
    const lang = detection.id;
    const text = view.state.doc.toString();
    try {
      const unit = detectIndent(text, view.state.facet(indentUnit).length >= 2 ? "    " : view.state.facet(indentUnit));
      const out = tool.kind === "builtin" ? runBuiltin(lang, action, text, unit) : await formatApi.external(tool.id, action, lang, column.path, text);
      const before = new TextEncoder().encode(text).length;
      const after = new TextEncoder().encode(out).length;
      const pct = before ? Math.round(((after - before) * 100) / before) : 0;
      const sizes = `${formatBytes(before)} → ${formatBytes(after)} (${pct > 0 ? "+" : ""}${pct}%)`;
      if (mode === "copy") {
        const target = minPath(column.path);
        await api.writeFile(target, out, "utf-8", "lf");
        window.dispatchEvent(new CustomEvent("mn:tree-refresh"));
        const gz = await gzipSize(out).catch(() => null);
        toast(`Wrote ${baseName(target)} with ${tool.label}: ${sizes}${gz !== null ? `, ${formatBytes(gz)} gzipped` : ""}. The source is unchanged.`, "ok", 8000);
        return;
      }
      if (out === text) {
        toast(action === "beautify" ? "Already formatted." : "Nothing left to minify.", "info");
        return;
      }
      const head = Math.min(view.state.selection.main.head, out.length);
      view.dispatch({ changes: { from: 0, to: view.state.doc.length, insert: out }, selection: { anchor: head }, userEvent: "input.format", scrollIntoView: true });
      toast(`${action === "beautify" ? "Beautified" : "Minified"} with ${tool.label}: ${sizes}. Ctrl+Z undoes it.`, "ok", 6000);
    } catch (e) {
      toast(`${tool.label}: ${errorText(e)}`, "error", 9000);
    }
  }

  /** Shift+Alt+F: the best available tool. */
  async function formatBest(action: FormatAction): Promise<void> {
    const tools = toolsFor(detection?.id ?? "plain", action, installedTools);
    if (!tools.length) {
      toast(`No ${action === "beautify" ? "formatter" : "minifier"} for ${LANGUAGE_NAMES[detection?.id ?? "plain"]}. Pick the language from the chip if it is wrong.`, "info", 6000);
      return;
    }
    await runFormat(action, tools[0], "in-place");
  }

  function formatMenu(e: MouseEvent): void {
    const id = detection?.id ?? "plain";
    const name = LANGUAGE_NAMES[id];
    const b = toolsFor(id, "beautify", installedTools);
    const m = toolsFor(id, "minify", installedTools);
    const target = baseName(minPath(column.path));
    showMenu(e, [
      b.length
        ? { label: `Beautify: readable (${b[0].label})`, shortcut: "Shift+Alt+F", action: () => runFormat("beautify", b[0], "in-place") }
        : { label: `Beautify: no formatter for ${name}`, disabled: true },
      b.length > 1 && { label: "Beautify with", children: b.map((t) => ({ label: t.label, action: () => runFormat("beautify", t, "in-place") })) },
      "separator",
      m.length
        ? { label: `Minify to ${target}: for shipping (${m[0].label})`, action: () => runFormat("minify", m[0], "copy") }
        : { label: id === "plain" ? "Minify: pick a language first" : `Minify: not offered for ${name}`, disabled: true },
      m.length > 0 && { label: `Minify in place (${m[0].label})`, action: () => runFormat("minify", m[0], "in-place") },
      m.length > 1 && { label: "Minify with", children: m.map((t) => ({ label: t.label, action: () => runFormat("minify", t, "copy") })) },
    ]);
  }

  /** Encrypted note: ask for the passphrase, decrypt in memory, then open the editor. */
  async function unlockNote(): Promise<void> {
    if (!file) return;
    error = null;
    try {
      if (!secure.notes.unlocked && !(await promptSecure("notes"))) {
        awaitingKey = true;
        return;
      }
      const text = await api.noteOpen(column.path);
      awaitingKey = false;
      file = { ...file, text, kind: "Markdown", mime: "text/markdown" };
      registerDecrypted(column.id);
      await begin(file);
    } catch (e) {
      awaitingKey = true;
      error = errorText(e);
    }
  }

  async function encryptNow(): Promise<void> {
    if (!view || !file || encrypted || saving) return;
    if (!confirm(`Encrypt ${column.path}?\n\nIt is replaced on disk by ciphertext, and its local history and search entry are erased. Older project snapshots may still contain the plaintext. Losing both the passphrase and the recovery key makes it unrecoverable.`)) return;
    if (!secure.notes.unlocked && !(await promptSecure("notes"))) return;
    auto.cancel();
    saving = true;
    try {
      await api.noteEncrypt(column.path, view.state.doc.toString());
      encrypted = true;
      dirty = false;
      showHistory = false;
      registerDecrypted(column.id);
      window.dispatchEvent(new CustomEvent("mn:file-changed", { detail: { path: column.path, from: "editor" } }));
      toast(`Encrypted ${column.path}`, "ok");
    } catch (e) {
      toast(errorText(e), "error", 6000);
    } finally {
      saving = false;
    }
  }

  async function decryptNow(): Promise<void> {
    if (!encrypted || saving) return;
    if (!confirm(`Remove encryption from ${column.path}?\n\nThe plaintext is written to disk and the note is indexed, versioned and visible to AI context again.`)) return;
    try {
      if (dirty) await save(true);
      await api.noteDecrypt(column.path);
      encrypted = false;
      unregisterDecrypted(column.id);
      toast(`${column.path} is plaintext again.`, "info");
    } catch (e) {
      toast(errorText(e), "error", 6000);
    }
  }

  onMount(async () => {
    window.addEventListener("mn:file-changed", onChanged);
    window.addEventListener("mn:insert", onInsert);
    try {
      const f = await api.readFile(column.path);
      file = f;
      if (f.kind === "EncryptedNote") {
        encrypted = true;
        await unlockNote();
        return;
      }
      await begin(f);
      if (f.text !== null) meta = await aiApi.metaGet(column.path).catch(() => null);
    } catch (e) {
      error = errorText(e);
      // Too large for the text editor: the hex view pages through any size.
      hexOffer = /hex view/i.test(error);
    }
  });

  onDestroy(() => {
    clearTimeout(renderTimer);
    scad?.dispose();
    // Closing or moving the column: write pending edits (the text is read
    // synchronously, so destroying the view below is safe).
    if (dirty && app.autosave.enabled && !discarding.has(column.id)) void save(true);
    discarding.delete(column.id);
    auto.cancel();
    window.removeEventListener("mn:file-changed", onChanged);
    window.removeEventListener("mn:insert", onInsert);
    for (const u of imageUrls.values()) URL.revokeObjectURL(u);
    savers.delete(column.id);
    unregisterEditor(column.id);
    delete app.dirty[column.id];
    unregisterDecrypted(column.id);
    if (app.activeFile?.path === column.path) app.activeFile = null;
    view?.destroy();
  });
</script>

<svelte:window onkeydown={e => { if (focused && isMd && hasCells() && e.metaKey && e.key.toLowerCase() === "d") { e.preventDefault(); dashboard = !dashboard; } }} />
<section class="col" class:focused style:--col-w="{column.path.endsWith('.md') ? 560 : 680}px" onfocusin={() => ((app.focused = index), noteEditorFocus(column.id))} onfocusout={onFocusOut}>
  <header>
    <span class="name" title={column.path}>{name}{dirty ? " •" : ""}</span>
    {#if file && file.text !== null}
      <select class="enc-pick faint" value={file.encoding} onchange={(e) => reopenAs(e.currentTarget.value)} title="Detected encoding. Pick another to reopen the file with it; saving keeps the chosen encoding." aria-label="Encoding">
        {#each [["utf-8", "UTF-8"], ["utf-8-bom", "UTF-8 BOM"], ["utf-16le", "UTF-16 LE"], ["utf-16be", "UTF-16 BE"], ["latin-1", "Latin-1"]] as [id, label] (id)}<option value={id}>{label}</option>{/each}
        {#if !["utf-8", "utf-8-bom", "utf-16le", "utf-16be", "latin-1"].includes(file.encoding)}<option value={file.encoding}>{file.encoding_label}</option>{/if}
      </select>
      <span class="faint">{file.line_ending.toUpperCase()}</span>
      {#if detection}
        <button class="ghost lang-chip" data-lang={detection.id} onclick={languageMenu} title="Language {detection.by === "override" ? "(chosen by you)" : `(detected from the ${detection.by === "none" ? "fallback" : detection.by})`}. Click to change.">
          {LANGUAGE_NAMES[detection.id]}{#if detection.by !== "extension" && detection.by !== "override"}<span class="faint"> · auto</span>{/if}
        </button>
      {/if}
    {/if}
    {#if isMd && view && /\{[^}\n]*\brun\b/.test(notebookText)}
      <button class="ghost" aria-pressed={dashboard} onclick={() => dashboard = !dashboard}>Dashboard</button>
    {/if}
    <span class="spacer"></span>
    {#if file && file.text !== null && view}
      <button class="ghost" onclick={formatMenu} data-format-menu title="Beautify (readable) or minify (for shipping). Shift+Alt+F beautifies.">Format</button>
    {/if}
    {#if column.path.toLowerCase().endsWith(".md") && !encrypted && can("markdownViews")}
      <button class="ghost" onclick={() => openKanban(column.path)} title="Show as Kanban board (## columns, - [ ] cards)">Board</button>
      <button class="ghost" onclick={() => openMindmap(column.path)} title="Show headings and lists as a mindmap">Map</button>
    {/if}
    {#if /\.scad$/i.test(column.path)}
      <button class="ghost" onclick={() => openCad(column.path)} title="Live 3D preview with customizer">3D</button>
    {/if}
    {#if /\.(csv|tsv|json|jsonl|ndjson)$/i.test(column.path)}
      <button class="ghost" onclick={() => openInspector(column.path, "grid")} title="Show as a table">Grid</button>
    {/if}
    {#if encrypted}
      <span class="enc" title="Encrypted on disk (ChaCha20-Poly1305). Decrypted in memory only.">encrypted</span>
      {#if view}
        <button class="ghost" onclick={decryptNow} title="Remove encryption and store this note as plaintext">Decrypt…</button>
        <button class="ghost" onclick={lockNotes} title="Lock: clear keys and close decrypted notes (Ctrl+Alt+Shift+Z locks everything)">Lock</button>
      {/if}
    {:else if file && file.text === null}
      <button class="ghost" onclick={() => openInspector(column.path)} title="Hex view, entropy and type inspector">Inspect</button>
    {:else if file && can("desktopTools")}
      <button class="ghost" onclick={() => view && openWorkbench(view.state.sliceDoc(view.state.selection.main.from, view.state.selection.main.to) || view.state.doc.toString())} title="Send the selection (or the file) to the Cleanup Workbench">Clean…</button>
      {#if !encrypted}<button class="ghost" onclick={askSelection} title="Attach the selection (or the file) to the AI chat. Nothing is sent until you press Send in the chat.">Ask AI</button>{/if}
      {#if !encrypted && (meta || ai.status?.configured)}<button class="ghost" class:on={showMeta} onclick={toggleSummary} title="AI summary and tags for this file, kept in .maker/ai/meta/ (the file itself is not changed). Sends the file to the model when there is no summary yet.">Summary</button>{/if}
    {/if}
    {#if isMd && file && file.text !== null}
      <span class="seg" role="group" aria-label="Markdown view">
        <button class="ghost" class:on={mdMode === "read"} onclick={() => setMode("read")} title="Rendered (double-click text to edit it; Ctrl+E switches)">Read</button>
        <button class="ghost" class:on={mdMode === "edit"} onclick={() => setMode("edit", true)} title="Source only (Esc or Ctrl+E goes back to rendered)">Edit</button>
        <button class="ghost" class:on={mdMode === "split"} onclick={() => setMode("split")} title="Source and rendered side by side">Split</button>
      </span>
    {/if}
    {#if file && file.text !== null && !encrypted && can("desktopTools")}
      <button class="ghost" onclick={encryptNow} title="Encrypt this note on disk (#encrypted): passphrase plus recovery key">Encrypt…</button>
    {/if}
    {#if file && file.text !== null && !encrypted && can("desktopTools")}
      <button class="ghost" class:on={showHistory} onclick={toggleHistory} title="Local history: every save is a version">History</button>
    {/if}
    {#if lockState(column.path).kind === "needs"}<button class="ghost lockchip" data-lockchip="needs" onclick={() => lockPaths([column.path])} title="This file must be locked before editing (svn:needs-lock / Perforce +l)">⊘ lock to edit</button>
    {:else if lockState(column.path).kind === "other"}<span class="lockchip other" data-lockchip="other" title="Your edits can't be committed while they hold the lock">🔒 locked by {lockState(column.path).owner}</span>
    {:else if lockState(column.path).kind === "mine"}<button class="ghost lockchip mine" data-lockchip="mine" onclick={() => unlockPaths([column.path])} title="You hold the lock; click to release it">🔒 yours</button>{/if}
    {#if app.autosave.enabled}<span class="auto faint" title="Autosave is on (Settings, Ctrl+K S)">auto</span>{/if}
    <button class="ghost" onclick={() => save()} disabled={!dirty || saving} title="Save now (Ctrl+S)">
      {saving ? "Saving…" : dirty ? "Save" : savedAt ? "Saved" : "Save"}
    </button>
      <button class="ghost col-close" onclick={() => closeColumn(index)} aria-label="Close" title="Close (Ctrl+K W)">✕</button>
  </header>

  {#if file && file.findings.length}
    <div class="notice warn">
      ⚠ {file.findings.length} invisible or deceptive Unicode character{file.findings.length === 1 ? "" : "s"} highlighted in red.
      Check them before you trust this code.
    </div>
  {/if}
  {#if error}
    <div class="notice err">
      {error}
      {#if hexOffer}<button class="ghost" onclick={() => openInspector(column.path, "hex")} title="Hex view, entropy and type inspector">Open in hex view</button>{/if}
    </div>
  {/if}
  {#if awaitingKey}
    <div class="notice warn">
      Encrypted note. <button class="ghost" onclick={unlockNote}>Unlock…</button>
    </div>
  {/if}
  {#if saveError}
    <div class="notice err">Not saved: {saveError}</div>
  {/if}
  {#if showMeta}
    <div class="notice meta">
      {#if summarizing}
        <span class="faint">Summarising…</span>
      {:else if meta}
        <div>{meta.summary}</div>
        <div class="faint">
          {#each meta.tags as t (t)}<span class="tag">#{t}</span>{/each}
          {meta.class} {meta.model}{meta.stale ? " · the file changed since this was written" : ""}
          <button class="ghost" onclick={summarize} title="Send the file to the model again">Refresh</button>
        </div>
      {:else}
        <span class="faint">No summary.</span>
      {/if}
    </div>
  {/if}
  <div class="body">
    <div class="host" class:hidden={dashboard || (isMd && mdMode === "read")} bind:this={host}></div>
    {#if dashboard && view && !awaitingKey}
      <NotebookDashboard path={column.path} text={notebookText} change={setDocText} run={runLine} />
    {:else if preview}
      <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
      <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
      <div class="preview" class:full={mdMode === "read"} tabindex="0" bind:this={previewEl} onclick={onPreviewClick} ondblclick={editAt} oncontextmenu={previewMenu} onkeydown={previewKey} oninput={richInput} onchange={(e) => richChange(e, previewHost)} title={mdMode === "read" ? "Double-click to edit" : undefined}>
        <article class="md">{@html html}</article>
        {#if backlinks.length}
          <section class="backlinks">
            <h4>Linked from</h4>
            {#each backlinks as b (b.file + b.line)}
              <button class="bl" onclick={() => openFile(b.file, { line: b.line + 1, column: 1 })}>
                <span class="mono">{b.file}</span> <span class="faint">{b.text}</span>
              </button>
            {/each}
          </section>
        {/if}
      </div>
    {/if}
    {#if showHistory}
      <aside class="hist">
        <div class="hhead">
          <strong>Local history</strong>
          <span class="faint small">{versions.length} version{versions.length === 1 ? "" : "s"}</span>
          <span class="spacer"></span>
          <button class="ghost tiny" onclick={() => (showHistory = false)}>✕</button>
        </div>
        {#each versions as v (v.index)}
          <button class="ver" class:sel={picked === v.index} onclick={() => pick(v.index)}>
            <span>{v.index === 0 ? "current" : ago(v.ts)}</span><span class="faint small">{v.size.toLocaleString()} B</span>
          </button>
        {:else}
          <p class="faint small">No versions yet. Each save adds one (saves within 30 s merge).</p>
        {/each}
        {#if picked !== null && picked > 0}
          <div class="hact"><button class="primary" onclick={() => restore(picked!)}>Restore this version</button></div>
          <DiffView diff={pickedDiff} empty="Same as the current file." />
        {/if}
      </aside>
    {/if}
  </div>
  {#if sketch}
    <SketchPad initial={sketch.initial} title={sketch.path.split("/").pop()?.replace(/\.svg$/, "") ?? "sketch"} onsave={saveSketch} oncancel={() => (sketch = null)} />
  {/if}
</section>

<style>
  .lockchip {
    font-size: 11px;
  }
  .lockchip.other {
    color: var(--red);
  }
  .lockchip.mine {
    color: var(--green);
  }
  .enc-pick {
    min-height: 0;
    height: 20px;
    padding: 0 2px;
    font-size: 11px;
    background: transparent;
    border: none;
  }
  .meta .tag {
    margin-right: 8px;
    color: var(--cyan);
  }
  .enc {
    font-size: 10px;
    text-transform: uppercase;
    letter-spacing: 0.06em;
    color: var(--amber);
  }
  .auto {
    font-size: 10px;
    text-transform: uppercase;
    letter-spacing: 0.06em;
  }
  .body {
    flex: 1;
    min-height: 0;
    display: flex;
  }
  .host {
    flex: 1;
    min-width: 0;
    min-height: 0;
    overflow: hidden;
  }
  .host.hidden {
    display: none;
  }
  .seg {
    display: inline-flex;
    border: 1px solid var(--border);
    border-radius: 4px;
    overflow: hidden;
  }
  .seg button {
    border-radius: 0;
    min-height: 20px;
    padding: 0 8px;
  }
  .preview.full {
    border-left: none;
    padding: 16px 28px;
    cursor: text;
  }
  .preview.full .md {
    max-width: 820px;
    margin: 0 auto;
    display: block;
  }
  .preview:focus {
    outline: none;
  }
  .md :global(li:has(> input.task)),
  .md :global(li:has(> p > input.task)) {
    list-style: none;
    margin-left: -1.2em;
  }
  .md :global(.frontmatter) {
    white-space: pre-wrap;
    font-family: var(--mono, monospace);
    font-size: 11px;
    color: var(--fg-dim);
    border-left: 2px solid var(--border-strong);
    padding: 2px 8px;
    margin-bottom: 0.8em;
  }
  /* Executable cells (Phase 12) */
  .md :global(.nbcell) {
    border: 1px solid var(--border-strong);
    border-radius: 6px;
    margin: 0.8em 0 0.3em;
    overflow: hidden;
  }
  .md :global(.nbcell pre) {
    margin: 0;
    border: none;
    border-radius: 0;
  }
  .md :global(.nbbar) {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 2px 4px 2px 10px;
    background: var(--panel-2);
    border-bottom: 1px solid var(--border-strong);
    font-size: 11px;
    color: var(--fg-dim);
  }
  .md :global(button.nbrun) {
    font-size: 11px;
    padding: 1px 8px;
  }
  .md :global(.nbout) {
    position: relative;
    margin: 0 0 0.8em;
    border-left: 3px solid var(--green);
  }
  .md :global(.nbout.err) {
    border-left-color: var(--red);
  }
  .md :global(.nbout pre) {
    margin: 0;
    max-height: 360px;
    overflow: auto;
  }
  .md :global(.nbbadge) {
    position: absolute;
    top: 2px;
    right: 6px;
    font-size: 10px;
    color: var(--green);
  }
  .md :global(.nbout.err .nbbadge) {
    color: var(--red);
  }
  .md :global(input.task) {
    cursor: pointer;
    margin-right: 4px;
  }
  .preview {
    flex: 1;
    min-width: 0;
    overflow: auto;
    border-left: 1px solid var(--border);
    padding: 12px 18px;
    position: relative;
  }
  .md :global(h1),
  .md :global(h2),
  .md :global(h3) {
    color: var(--amber);
    margin: 0.8em 0 0.4em;
  }
  .md :global(a) {
    color: var(--cyan);
    text-decoration: underline;
    cursor: pointer;
  }
  .md :global(a.wiki) {
    text-decoration-style: dotted;
  }
  /* Obsidian-style callouts, tags, highlights and embeds (ADR 0029) */
  .md :global(.callout) {
    --c: var(--accent);
    margin: 10px 0;
    padding: 6px 10px 6px 12px;
    border: 1px solid color-mix(in srgb, var(--c) 35%, transparent);
    border-left: 3px solid var(--c);
    border-radius: var(--radius);
    background: color-mix(in srgb, var(--c) 8%, transparent);
    color: inherit;
    font-style: normal;
  }
  .md :global(.callout-info),
  .md :global(.callout-note) {
    --c: var(--accent);
  }
  .md :global(.callout-tip),
  .md :global(.callout-success) {
    --c: var(--ok-fg, #4caf50);
  }
  .md :global(.callout-warning),
  .md :global(.callout-question) {
    --c: var(--warn-fg, #e0a020);
  }
  .md :global(.callout-danger) {
    --c: var(--err-fg, #e05050);
  }
  .md :global(.callout-example),
  .md :global(.callout-abstract),
  .md :global(.callout-quote) {
    --c: var(--fg-dim);
  }
  .md :global(.callout-title) {
    font-weight: 600;
    color: var(--c);
    margin-bottom: 2px;
  }
  .md :global(summary.callout-title) {
    cursor: pointer;
  }
  .md :global(.callout > p:last-child) {
    margin-bottom: 2px;
  }
  .md :global(a.tag) {
    font-size: 0.9em;
    padding: 0 6px;
    border-radius: 999px;
    background: color-mix(in srgb, var(--accent) 14%, transparent);
    color: var(--accent);
    text-decoration: none;
  }
  .md :global(mark) {
    background: color-mix(in srgb, var(--warn-fg, #e0c020) 35%, transparent);
    color: inherit;
    padding: 0 2px;
    border-radius: 2px;
  }
  .md :global(a.wiki.embed) {
    display: inline-block;
    padding: 2px 8px;
    border: 1px dashed var(--border-strong);
    border-radius: var(--radius);
  }
  .md :global(img) {
    max-width: 100%;
    border-radius: var(--radius);
  }
  .md :global(img.missing) {
    min-width: 120px;
    min-height: 40px;
    border: 1px dashed var(--err-fg, var(--border-strong));
  }
  .md :global(code) {
    font-family: var(--mono);
    background: var(--panel-2);
    padding: 0 3px;
    border-radius: 3px;
  }
  .md :global(pre) {
    background: var(--panel);
    padding: 8px;
    overflow: auto;
  }
  .md :global(li) {
    margin: 2px 0;
  }
  .md :global(table) {
    border-collapse: collapse;
  }
  .md :global(td),
  .md :global(th) {
    border: 1px solid var(--border);
    padding: 2px 6px;
  }
  .backlinks {
    margin-top: 24px;
    border-top: 1px solid var(--border);
    padding-top: 8px;
  }
  .backlinks h4 {
    margin: 0 0 6px;
    font-size: 12px;
    color: var(--fg-dim);
  }
  .bl {
    display: block;
    width: 100%;
    text-align: left;
    border: none;
    background: transparent;
    min-height: 0;
    padding: 3px 0;
    font-size: 12px;
    white-space: normal;
  }
  .hist {
    width: 340px;
    flex: none;
    border-left: 1px solid var(--border);
    overflow: auto;
    padding: 6px;
    font-size: 12px;
    background: var(--panel);
  }
  .hhead {
    display: flex;
    align-items: center;
    gap: 6px;
    margin-bottom: 6px;
  }
  .spacer {
    flex: 1;
  }
  .ver {
    width: 100%;
    justify-content: space-between;
    border: none;
    background: transparent;
    min-height: 24px;
  }
  .ver.sel {
    background: var(--cyan-dim);
  }
  .hact {
    margin: 8px 0;
  }
  .small {
    font-size: 11px;
  }
  .tiny {
    min-height: 0;
    padding: 1px 6px;
  }
  .on {
    color: var(--cyan);
  }
  .host :global(.cm-editor) {
    height: 100%;
  }
  .lang-chip {
    padding: 0 6px;
    font-size: 11px;
    border: 1px solid var(--border);
    border-radius: 999px;
    white-space: nowrap;
  }
  /* ---- rich Markdown (src/lib/md/, docs/markdown.md). Palette names map to a
     hue; text and fills mix it with the design's own tokens, so every colour
     follows the active design and its light or dark scheme. */
  .md :global(.c-red) { --hue: #e5484d; }
  .md :global(.c-orange) { --hue: #f76b15; }
  .md :global(.c-yellow) { --hue: #e2a336; }
  .md :global(.c-green) { --hue: #30a46c; }
  .md :global(.c-teal) { --hue: #12a594; }
  .md :global(.c-blue) { --hue: #0090ff; }
  .md :global(.c-purple) { --hue: #8e4ec6; }
  .md :global(.c-pink) { --hue: #d6409f; }
  .md :global(.c-gray) { --hue: #8b8d98; }
  .md :global(.c-ok) { --hue: var(--green); }
  .md :global(.c-warn) { --hue: var(--amber); }
  .md :global(.c-error) { --hue: var(--red); }
  .md :global(.c-info) { --hue: var(--accent); }
  .md :global(.c-muted) { --hue: var(--fg-dim); }
  .md :global(.mc) {
    color: color-mix(in srgb, var(--hue) 75%, var(--fg));
  }
  .md :global(mark[class*="c-"]) {
    background: color-mix(in srgb, var(--hue) 30%, transparent);
    color: inherit;
  }
  .md :global(.callout[class*=" c-"]) {
    --c: color-mix(in srgb, var(--hue) 80%, var(--fg));
  }
  .md :global(td.cell),
  .md :global(th.cell) {
    background: color-mix(in srgb, var(--hue) 16%, transparent);
  }
  .md :global(.badge) {
    display: inline-block;
    padding: 0 7px;
    border-radius: 999px;
    font-size: 0.82em;
    line-height: 1.55;
    font-weight: 600;
    vertical-align: 0.05em;
    background: color-mix(in srgb, var(--hue, var(--fg-dim)) 18%, transparent);
    color: color-mix(in srgb, var(--hue, var(--fg-dim)) 70%, var(--fg));
    border: 1px solid color-mix(in srgb, var(--hue, var(--fg-dim)) 40%, transparent);
  }
  .md :global(.swatch) {
    display: inline-block;
    width: 0.85em;
    height: 0.85em;
    margin-right: 3px;
    border-radius: 3px;
    vertical-align: -0.1em;
    background: var(--sw);
    box-shadow: 0 0 0 1px var(--border-strong);
  }
  .md :global(.mdprog) {
    position: relative;
    display: inline-flex;
    width: 120px;
    height: 16px;
    font-size: 12px;
    font-weight: normal;
    vertical-align: middle;
    overflow: hidden;
    border-radius: 999px;
    border: 1px solid var(--border-strong);
    background: var(--panel-2);
  }
  .md :global(.mdprog[data-kind="progress"]) {
    cursor: pointer;
  }
  .md :global(.mdprog .bar) {
    position: absolute;
    inset: 0 auto 0 0;
    background: color-mix(in srgb, var(--accent) 45%, transparent);
  }
  .md :global(.mdprog.full .bar) {
    background: color-mix(in srgb, var(--green) 55%, transparent);
  }
  .md :global(.mdprog .ptxt) {
    position: relative;
    margin: auto;
    padding: 0 6px;
    font-size: 0.72em;
    line-height: 1.6;
    color: var(--fg);
    font-family: var(--mono);
  }
  .md :global(.hprog) {
    font-size: 12px;
    font-weight: normal;
    margin-left: 6px;
  }
  .md :global(.hprog .mdprog) {
    width: 72px;
  }
  .md :global(button.hfold) {
    width: 1.1em;
    margin-left: -1.1em;
    padding: 0;
    border: 0;
    background: none;
    color: var(--fg-faint);
    font-size: 0.6em;
    vertical-align: middle;
    cursor: pointer;
    opacity: 0.5;
  }
  .md :global(:is(h1, h2, h3, h4, h5, h6):hover > button.hfold),
  .md :global(.folded > button.hfold) {
    opacity: 1;
  }
  .md :global(.mdin),
  .md :global(.mdvar) {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    padding: 1px 8px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--panel-2);
    font-size: 0.9em;
    vertical-align: middle;
  }
  .md :global(.mdin.bad) {
    border-color: var(--red);
  }
  .md :global(.mdin-name) {
    font-family: var(--mono);
    color: var(--fg-dim);
  }
  .md :global(.mdin input[type="range"]) {
    width: 140px;
    accent-color: var(--accent);
  }
  .md :global(.mdin output) {
    min-width: 2.5em;
    font-family: var(--mono);
    text-align: right;
  }
  .md :global(.mdin input[type="text"]),
  .md :global(.mdin select) {
    padding: 1px 4px;
    border: 1px solid var(--border);
    border-radius: 4px;
    background: var(--bg);
    color: var(--fg);
    font-family: var(--mono);
    font-size: inherit;
  }
  .md :global(input.mdswitch) {
    appearance: none;
    position: relative;
    width: 28px;
    height: 16px;
    margin: 0;
    border-radius: 999px;
    background: var(--border-strong);
    cursor: pointer;
    transition: background 0.15s;
  }
  .md :global(input.mdswitch::before) {
    content: "";
    position: absolute;
    top: 2px;
    left: 2px;
    width: 12px;
    height: 12px;
    border-radius: 50%;
    background: var(--fg);
    transition: transform 0.15s;
  }
  .md :global(input.mdswitch:checked) {
    background: var(--green);
  }
  .md :global(input.mdswitch:checked::before) {
    transform: translateX(12px);
    background: var(--on-accent);
  }
  .md :global(.mdexpr) {
    padding: 0 4px;
    border-radius: 4px;
    font-family: var(--mono);
    background: var(--cyan-dim);
    color: var(--accent-fg);
  }
  .md :global(.mdexpr.err) {
    background: color-mix(in srgb, var(--red) 15%, transparent);
    color: var(--red);
  }
  .md :global(a.pathref) {
    font-family: var(--mono);
    font-size: 0.92em;
  }
  .md :global(.codewrap) {
    position: relative;
  }
  .md :global(button.mdcopy),
  .md :global(button.sketch-edit) {
    position: absolute;
    top: 6px;
    right: 6px;
    padding: 2px 8px;
    border: 1px solid var(--border-strong);
    border-radius: var(--radius);
    background: var(--panel);
    color: var(--fg-dim);
    font-size: 11px;
    cursor: pointer;
    opacity: 0;
    transition: opacity 0.12s;
  }
  .md :global(.codewrap:hover > button.mdcopy),
  .md :global(.mdsketch:hover > button.sketch-edit),
  .md :global(button.mdcopy:focus-visible),
  .md :global(button.sketch-edit:focus-visible) {
    opacity: 1;
  }
  .md :global(.mdsketch) {
    position: relative;
    display: inline-block;
    max-width: 100%;
  }
  .md :global(button.mddraw) {
    padding: 10px 18px;
    border: 1px dashed var(--border-strong);
    border-radius: var(--radius);
    background: var(--panel-2);
    color: var(--fg-dim);
    cursor: pointer;
  }
  .md :global(.mdtabs) {
    margin: 0.8em 0;
    border: 1px solid var(--border-strong);
    border-radius: var(--radius);
    overflow: hidden;
  }
  .md :global(.mdtabbar) {
    display: flex;
    flex-wrap: wrap;
    gap: 2px;
    border-bottom: 1px solid var(--border);
    background: var(--panel-2);
  }
  .md :global(button.mdtab) {
    padding: 5px 12px;
    border: 0;
    border-bottom: 2px solid transparent;
    background: none;
    color: var(--fg-dim);
    cursor: pointer;
  }
  .md :global(button.mdtab.on) {
    color: var(--fg);
    border-bottom-color: var(--accent);
  }
  .md :global(.mdtabpanel) {
    padding: 2px 12px;
  }
  .md :global(.mdflowwrap) {
    margin: 0.8em 0;
    overflow-x: auto;
  }
  .md :global(svg.mdflow) {
    max-width: 100%;
    height: auto;
  }
  .md :global(.fl-node) {
    fill: var(--panel-2);
    stroke: var(--accent);
    stroke-width: 1.4;
  }
  .md :global(.fl-label) {
    fill: var(--fg);
    font: 12px var(--ui-font);
    text-anchor: middle;
  }
  .md :global(.fl-edge) {
    fill: none;
    stroke: var(--fg-dim);
    stroke-width: 1.4;
  }
  .md :global(.fl-edge.dashed) {
    stroke-dasharray: 5 4;
  }
  .md :global(.fl-head) {
    fill: var(--fg-dim);
  }
  .md :global(.fl-lbg) {
    fill: var(--panel);
  }
  .md :global(.fl-elabel) {
    fill: var(--fg-dim);
    font: 11px var(--ui-font);
    text-anchor: middle;
  }
  .md :global(.mdpinout) {
    display: inline-block;
    max-width: 100%;
    margin: 0.8em 0;
    padding: 8px 10px;
    overflow-x: auto;
    border: 1px solid var(--border-strong);
    border-radius: var(--radius);
    background: var(--panel-2);
    font-size: 12px;
  }
  .md :global(.pohead) {
    margin-bottom: 6px;
    font-weight: 600;
  }
  .md :global(.pobody) {
    display: flex;
  }
  .md :global(.pocol),
  .md :global(.polist) {
    margin: 0;
    padding: 0;
    list-style: none;
  }
  .md :global(.pocol li) {
    display: flex;
    align-items: center;
    gap: 6px;
    height: 19px;
  }
  .md :global(.pocol.l li) {
    justify-content: flex-end;
  }
  .md :global(.pocol.r .pdot) {
    order: -1;
  }
  .md :global(.pochip) {
    display: grid;
    place-items: center;
    width: 64px;
    margin: 0 6px;
    border-radius: 4px;
    background: color-mix(in srgb, var(--fg) 10%, var(--panel));
    color: var(--fg-dim);
    font-size: 11px;
    writing-mode: vertical-rl;
  }
  .md :global(.pdot) {
    flex: none;
    width: 9px;
    height: 9px;
    border-radius: 50%;
    background: var(--border-strong);
  }
  .md :global(.pin.on .pdot) {
    background: var(--hue);
    box-shadow: 0 0 0 2px color-mix(in srgb, var(--hue) 35%, transparent);
  }
  .md :global(.plabel) {
    min-width: 2.6em;
    font-family: var(--mono);
    text-align: center;
  }
  .md :global(.pin.power .plabel) {
    color: var(--red);
  }
  .md :global(.pin.gnd .plabel),
  .md :global(.pin.ctrl .plabel) {
    color: var(--fg-faint);
  }
  .md :global(.ptag:not(.none)) {
    padding: 0 6px;
    border-radius: 999px;
    font-weight: 600;
    background: color-mix(in srgb, var(--hue) 22%, transparent);
    color: color-mix(in srgb, var(--hue) 75%, var(--fg));
  }
  .md :global(.ponote.warn) {
    margin-top: 6px;
    color: var(--red);
  }
  .md :global(.wire) {
    display: inline-block;
    width: 34px;
    height: 8px;
    margin-right: 6px;
    border-radius: 4px;
    vertical-align: middle;
    background: var(--w);
    box-shadow: 0 0 0 1px color-mix(in srgb, var(--fg) 25%, transparent);
  }
  .md :global(.wire.striped) {
    background: repeating-linear-gradient(45deg, var(--w) 0 5px, var(--w2) 5px 10px);
  }
  .md :global(.wire.none) {
    background: transparent;
    box-shadow: inset 0 0 0 1px var(--border-strong);
  }
  .md :global(.wname) {
    color: var(--fg-dim);
    font-size: 0.9em;
  }
  .md :global(table.mdwiring),
  .md :global(table.mdbom) {
    margin: 0.8em 0;
  }
  .md :global(.mdbom .num) {
    text-align: right;
    font-variant-numeric: tabular-nums;
  }
  .md :global(.mdbom tfoot td) {
    font-weight: 600;
    border-top: 2px solid var(--border-strong);
  }
</style>
