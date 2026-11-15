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
  import { createEditor, languageFor, markFindings, revealLine } from "../editor";
  import { app, discarding, errorText, mdDefault, openCad, openFile, openInspector, openKanban, openMindmap, openWorkbench, savers, setMdDefault, toast, type Column, type MdMode, closeColumn } from "../state.svelte";
  import { ai, askAi } from "../ai.svelte";
  import { aiApi, type FileMeta } from "../aiapi";
  import { ghostOptions } from "../assist.svelte";
  import { ghostText } from "../ghost";
  import { partHover } from "../parthover";
  import { clangd, lspEnabled } from "../lsp";
  import { isCFamily } from "../codeapi";
  import { Debouncer } from "../autosave";
  import { lockNotes, promptSecure, registerDecrypted, secure, unregisterDecrypted } from "../secure.svelte";
  import { makeThrottle } from "../secure";
  import { ScadSymbols } from "../scad";
  import DiffView from "./DiffView.svelte";
  import { classifyHref, createRenderer, resolveRelative } from "../markdown";
  import type { FileDiff, HistoryVersion } from "../api";

  let { column, index }: { column: Extract<Column, { kind: "editor" }>; index: number } = $props();

  let host: HTMLDivElement | undefined = $state();
  let scad: ScadSymbols | undefined;
  let view: EditorView | undefined = $state.raw();
  let file = $state<FileView | null>(null);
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
    if (!view || (e.target as HTMLElement).closest("a, input, button")) return;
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

  async function onPreviewClick(e: MouseEvent): Promise<void> {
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
    ]);
  }

  function previewKey(e: KeyboardEvent): void {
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
      isCFamily(column.path) && lspEnabled() && { label: "Go to definition", shortcut: "F12", action: () => (v.focus(), v.contentDOM.dispatchEvent(new KeyboardEvent("keydown", { key: "F12", bubbles: true }))) },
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
      error = `Binary file (${f.kind}, ${f.size.toLocaleString()} bytes). The hex viewer ships in a later phase.`;
      return;
    }
    if (f.encoding === "latin-1") {
      toast(`${column.path} is not valid UTF-8; opened as Latin-1 so it can be saved back unchanged.`, "info", 6000);
    }
    if (!host) return;
    const lang = languageFor(column.path);
    if (lang === "scad") {
      scad = new ScadSymbols((src) => api.cadSymbols(column.path, src));
      void scad.refresh(f.text);
    }
    const created = createEditor({
      doc: f.text,
      language: lang,
      scad,
      // Ghost text never runs in an encrypted note (the backend refuses it as well).
      extra: [
        ...(encrypted
        ? []
        : [
            ghostText(ghostOptions(column.path)),
            ...(lang === "markdown" ? [partHover()] : []),
            ...(isCFamily(column.path) && lspEnabled() ? [clangd({ path: column.path, open: (p, line, col) => (p.startsWith("/") ? toast(`Defined outside the project: ${p}:${line}`, "info", 6000) : openFile(p, { line, column: col })) })] : []),
          ]),
        mdKeys(),
        EditorView.domEventHandlers({ contextmenu: (e, v) => (editorMenu(e, v), true) }),
      ],
      parent: host,
      onChange: (doc) => {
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
    // Markdown opens rendered unless asked otherwise, it is empty, or a search hit points into it.
    if (isMd) {
      const want = column.mode ?? (column.reveal || !f.text?.trim() ? "edit" : mdDefault());
      if (want !== "edit") void setMode(want);
    }
    view.scrollDOM.addEventListener("scroll", syncScroll, { passive: true });
    markFindings(view, f.findings);
    savers.set(column.id, (silent?: boolean) => save(silent));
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
    savers.delete(column.id);
    delete app.dirty[column.id];
    unregisterDecrypted(column.id);
    view?.destroy();
  });
</script>

<section class="col" class:focused style:--col-w="{column.path.endsWith('.md') ? 560 : 680}px" onfocusin={() => (app.focused = index)} onfocusout={onFocusOut}>
  <header>
    <span class="name" title={column.path}>{name}{dirty ? " •" : ""}</span>
    {#if file && file.text !== null}
      <select class="enc-pick faint" value={file.encoding} onchange={(e) => reopenAs(e.currentTarget.value)} title="Detected encoding. Pick another to reopen the file with it; saving keeps the chosen encoding." aria-label="Encoding">
        {#each [["utf-8", "UTF-8"], ["utf-8-bom", "UTF-8 BOM"], ["utf-16le", "UTF-16 LE"], ["utf-16be", "UTF-16 BE"], ["latin-1", "Latin-1"]] as [id, label] (id)}<option value={id}>{label}</option>{/each}
        {#if !["utf-8", "utf-8-bom", "utf-16le", "utf-16be", "latin-1"].includes(file.encoding)}<option value={file.encoding}>{file.encoding_label}</option>{/if}
      </select>
      <span class="faint">{file.line_ending.toUpperCase()}</span>
    {/if}
    <span class="spacer"></span>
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
    <div class="notice err">{error}</div>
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
    <div class="host" class:hidden={isMd && mdMode === "read"} bind:this={host}></div>
    {#if preview}
      <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
      <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
      <div class="preview" class:full={mdMode === "read"} tabindex="0" bind:this={previewEl} onclick={onPreviewClick} ondblclick={editAt} oncontextmenu={previewMenu} onkeydown={previewKey} title={mdMode === "read" ? "Double-click to edit" : undefined}>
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
</style>
