<script lang="ts">
  import { onMount } from "svelte";
  import { open } from "@tauri-apps/plugin-dialog";
  import { getCurrentWindow } from "@tauri-apps/api/window";
  import { api, inTauri, onBus, onSecureLocked } from "./lib/api";
  import { applyIdleSetting, onLocked, panicLock, refreshSecure, secure } from "./lib/secure.svelte";
  import PassphraseModal from "./lib/components/PassphraseModal.svelte";
  import ApprovalPrompt from "./lib/components/ApprovalPrompt.svelte";
  import { KeyMatcher, loadKeymap, type Action } from "./lib/keymap";
  import {
    app,
    closeColumn,
    toggleMaximize,
    stackBelow,
    unstack,
    errorText,
    moveColumn,
    moveFocus,
    openFile,
    openProject,
    openSingleton,
    openWorkbench,
    dockAdd,
    flushAll,
    saveWorkspace,
    switchDesktop,
    dockColumn,
    dockToggle,
    undockColumn,
    refreshGit,
    runBuild,
    saveFocused,
    toast,
  } from "./lib/state.svelte";
  import { refreshStatus } from "./lib/ai.svelte";
  import { allColumns } from "./lib/state.svelte";
  import { startSyncStatus, syncApi } from "./lib/syncapi.svelte";
  import { cycleAutocomplete, initAssist, toggleCocreation } from "./lib/assist.svelte";
  import TopBar from "./lib/components/TopBar.svelte";
  import FileTree from "./lib/components/FileTree.svelte";
  import ColumnStrip from "./lib/components/ColumnStrip.svelte";
  import Dock from "./lib/components/Dock.svelte";
  import StatusBar from "./lib/components/StatusBar.svelte";
  import SearchPalette from "./lib/components/SearchPalette.svelte";
  import Welcome from "./lib/components/Welcome.svelte";

  // Persist the column layout (.maker/workspace.json) shortly after it changes.
  let wsTimer: ReturnType<typeof setTimeout> | undefined;
  $effect(() => {
    const sig = app.project ? JSON.stringify(app.columns.map((c) => [c.kind, "path" in c ? c.path : "", c.width ?? 0, c.split ?? 0])) : "";
    void app.focused;
    if (!sig) return;
    clearTimeout(wsTimer);
    wsTimer = setTimeout(() => void saveWorkspace(), 500);
  });
  import Toasts from "./lib/components/Toasts.svelte";
  import ContextMenu from "./lib/components/ContextMenu.svelte";
  import { fieldItems, showMenu, type MenuEntry } from "./lib/contextmenu.svelte";

  const matcher = new KeyMatcher(loadKeymap());

  async function pickProject(): Promise<void> {
    const dir = await open({ directory: true, multiple: false, title: "Open project folder" });
    if (typeof dir === "string") await openProject(dir);
  }

  async function newFile(): Promise<void> {
    if (!app.project) return;
    const name = prompt("New file (path relative to the project):", "notes/untitled.md");
    if (!name) return;
    try {
      await api.createFile(name);
      openFile(name);
      window.dispatchEvent(new CustomEvent("mn:tree-refresh"));
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  const actions: Record<Action, () => unknown> = {
    "file.save": saveFocused,
    "column.focusLeft": () => moveFocus(-1),
    "column.focusRight": () => moveFocus(1),
    "column.moveLeft": () => moveColumn(-1),
    "column.moveRight": () => moveColumn(1),
    "column.close": () => closeColumn(),
    "column.maximize": () => toggleMaximize(),
    "column.stack": () => stackBelow(),
    "column.unstack": () => unstack(),
    "search.open": () => app.project && (app.searchOpen = true),
    "files.toggle": () => (app.filesOpen = !app.filesOpen),
    "file.new": newFile,
    "project.open": pickProject,
    "project.settings": () => app.project && openSingleton("settings"),
    "tasks.open": () => app.project && openSingleton("tasks"),
    "serial.toggle": dockToggle,
    "dock.column": () => {
      const t = app.dock.tabs.find((x) => x.id === app.dock.active);
      const inDock = !!document.activeElement?.closest(".dock");
      if (inDock && t?.kind === "column") undockColumn(t.id);
      else dockColumn();
    },
    "terminal.open": () => app.project && dockAdd("terminal"),
    "notes.open": () => app.project && dockAdd("notes"),
    "backups.open": () => app.project && openSingleton("backups"),
    "chat.open": () => app.project && openSingleton("chat"),
    "inventory.open": () => app.project && openSingleton("inventory"),
    "transfers.open": () => app.project && openSingleton("transfers"),
    "ble.open": () => app.project && openSingleton("ble"),
    "lab.open": () => app.project && openSingleton("lab"),
    "projvault.open": () => openSingleton("projvault"),
    "boards.open": () => app.project && openSingleton("boards"),
    "boxstudio.open": async () => app.project && (await import("./lib/state.svelte")).openBoxStudio(),
    "slicer.open": () => {
      if (!app.project) return;
      const c = app.columns[app.focused] as { path?: string } | undefined;
      if (c?.path && /\.(stl|3mf|obj|step|stp|amf)$/i.test(c.path)) localStorage.setItem("mn.xfer.slice", c.path);
      else toast("Focus an STL, 3MF, OBJ or STEP file first, or pick one in Transfers > Slicer.", "info");
      const i = app.columns.findIndex((x) => x.kind === "transfers");
      if (i >= 0) app.columns.splice(i, 1); // reopen so it picks up the request
      openSingleton("transfers");
    },
    "ai.cocreation": () => app.project && toggleCocreation(),
    "ai.autocomplete": () => app.project && cycleAutocomplete(),
    "secure.panic": () => panicLock(),
    ...(Object.fromEntries(
      [1, 2, 3, 4, 5, 6, 7, 8, 9].map((n) => [`desktop.${n}`, () => switchDesktop(n - 1)]),
    ) as Record<`desktop.${1 | 2 | 3 | 4 | 5 | 6 | 7 | 8 | 9}`, () => unknown>),
    "build.verify": () => runBuild("verify"),
    "build.upload": () => runBuild("upload"),
    "calendar.open": () => app.project && openSingleton("calendar"),
    "workbench.open": () => app.project && openWorkbench(),
    "templates.open": () => app.project && openSingleton("templates"),
    "vcs.open": () => app.project && openSingleton("vcs"),
    "remote.open": () => app.project && openSingleton("remote"),
  };

  // Right-click anywhere no component handled: text fields get edit commands,
  // everything else the app's main actions. Components with their own menus
  // (file tree, editor, columns…) call showMenu, which stops this one.
  function onContextMenu(e: MouseEvent): void {
    if (e.defaultPrevented) return;
    const t = e.target as HTMLElement;
    const field = t.closest<HTMLInputElement | HTMLTextAreaElement>("input:not([type=checkbox]):not([type=radio]):not([type=range]), textarea");
    const keys = loadKeymap();
    const k = (a: Action) => keys[a];
    const run = (a: Action) => () => actions[a]();
    const general: MenuEntry[] = app.project
      ? [
          { label: "Search notes and code…", shortcut: k("search.open"), action: run("search.open") },
          { label: "New file…", shortcut: k("file.new"), action: run("file.new") },
          "separator",
          {
            label: "Open",
            children: [
              { label: "All tasks", shortcut: k("tasks.open"), action: run("tasks.open") },
              { label: "Calendar", shortcut: k("calendar.open"), action: run("calendar.open") },
              { label: "Lab tools", shortcut: k("lab.open"), action: run("lab.open") },
              { label: "Bench devices", shortcut: k("ble.open"), action: run("ble.open") },
              { label: "Version control", shortcut: k("vcs.open"), action: run("vcs.open") },
              { label: "AI chat", shortcut: k("chat.open"), action: run("chat.open") },
              { label: "Inventory", shortcut: k("inventory.open"), action: run("inventory.open") },
              { label: "Transfers", shortcut: k("transfers.open"), action: run("transfers.open") },
              { label: "Workbench", shortcut: k("workbench.open"), action: run("workbench.open") },
              { label: "Templates", shortcut: k("templates.open"), action: run("templates.open") },
              { label: "Remote lab", shortcut: k("remote.open"), action: run("remote.open") },
              { label: "Snapshots", shortcut: k("backups.open"), action: run("backups.open") },
              { label: "Terminal", shortcut: k("terminal.open"), action: run("terminal.open") },
            ],
          },
          "separator",
          { label: "File tree", checked: app.filesOpen, shortcut: k("files.toggle"), action: run("files.toggle") },
          { label: "Bottom dock", checked: app.dock.mode === "open", shortcut: k("serial.toggle"), action: run("serial.toggle") },
          "separator",
          { label: "Project settings", shortcut: k("project.settings"), action: run("project.settings") },
          { label: "Open project…", shortcut: k("project.open"), action: run("project.open") },
        ]
      : [{ label: "Open project…", shortcut: k("project.open"), action: run("project.open") }];
    if (field) showMenu(e, [...fieldItems(field), "separator", ...general.slice(0, 2)]);
    else showMenu(e, general);
  }

  // The notes key belongs to one project: lock it when the project changes.
  $effect(() => {
    void app.project?.root;
    if (inTauri()) void api.secureLock("notes").then(refreshSecure, () => undefined);
  });

  // Sync never overwrites a file an editor holds unsaved edits for (ADR 0017).
  $effect(() => {
    if (!inTauri()) return;
    const held = allColumns().filter((c) => app.dirty[c.id] && "path" in c && c.path).map((c) => (c as { path: string }).path);
    void syncApi.hold([...new Set(held)]).catch(() => undefined);
  });

  // AI state is per project (providers, sandbox); the status bar shows it without the chat open.
  $effect(() => {
    if (app.project?.root && inTauri()) void refreshStatus().then(initAssist);
  });

  function onKey(e: KeyboardEvent): void {
    const r = matcher.handle(e);
    app.leaderArmed = r === "pending";
    if (r === null) return;
    e.preventDefault();
    e.stopPropagation();
    if (r !== "pending") void actions[r]();
  }

  onMount(() => {
    // Capture phase so the leader works inside CodeMirror too.
    window.addEventListener("keydown", onKey, true);
    if (!inTauri() && !import.meta.env.MN_WEB) {
      toast("Running in a plain browser: backend commands are unavailable. Use `npm run tauri dev`, or build the browser version with `npm run build:web`.", "error", 10000);
      return () => window.removeEventListener("keydown", onKey, true);
    }
    api.appInfo().then((i) => (app.info = i));
    // Trigger notifications (calendar "notify" actions).
    void import("@tauri-apps/api/event").then(({ listen }) => listen<{ name: string; text: string }>("trigger://notify", (e) => toast(`${e.payload.name}: ${e.payload.text}`, "info", 10000)));
    // First-run graphics self-test (§2.5 R2); repeated from Settings on demand.
    if (!localStorage.getItem("mn.gfx.tested")) {
      void import("./lib/graphics").then(async ({ selfTest, passed, gfxApi }) => {
        const r = selfTest();
        localStorage.setItem("mn.gfx.tested", "1");
        await gfxApi.saveTest(r).catch(() => undefined);
        if (!passed(r)) toast(`Graphics self-test failed (${r.error}). 3D views may be blank: turn on safe rendering in Settings and restart.`, "error", 15000);
      });
    }
    void applyIdleSetting();
    const unLocked = onSecureLocked(onLocked);
    if (inTauri()) startSyncStatus();
    // Files changed by sync: open editors without unsaved edits reload.
    if (inTauri()) void import("@tauri-apps/api/event").then(({ listen }) =>
      listen<{ paths: string[]; conflicts: [string, string][] }>("sync://changed", (e) => {
        for (const path of e.payload.paths) window.dispatchEvent(new CustomEvent("mn:file-changed", { detail: { path, from: "sync" } }));
        window.dispatchEvent(new CustomEvent("mn:tree-refresh"));
        for (const [p, copy] of e.payload.conflicts) toast(`Sync conflict in ${p}: both sides changed it. Your version is saved as ${copy}.`, "error", 15000);
      }),
    );
    const last = localStorage.getItem("mn.lastProject");
    if (last) void openProject(last);
    let gitTimer: ReturnType<typeof setTimeout> | undefined;
    const unBus = onBus((ev) => {
      if (ev.topic === "on_file_save") {
        clearTimeout(gitTimer);
        gitTimer = setTimeout(refreshGit, 300);
      }
    });
    // Write pending edits before the window closes. If the handler does not
    // prevent the close, Tauri closes the window once it resolves.
    const unClose = getCurrentWindow().onCloseRequested(async () => {
      if (app.autosave.enabled) await flushAll();
    });
    const onFocus = () => void refreshGit();
    window.addEventListener("focus", onFocus);
    return () => {
      window.removeEventListener("keydown", onKey, true);
      window.removeEventListener("focus", onFocus);
      void unBus.then((f) => f());
      void unLocked.then((f) => f());
      void unClose.then((f) => f());
    };
  });
</script>

<div class="shell">
  <TopBar onOpenProject={pickProject} />
  <div class="body">
    {#if app.project}
      {#if app.filesOpen}
        <aside class="rail">
          <FileTree onNewFile={newFile} />
        </aside>
      {/if}
      <main class="work">
        <ColumnStrip />
        <Dock />
      </main>
    {:else}
      <Welcome onOpenProject={pickProject} />
    {/if}
  </div>
  <StatusBar />
  {#if app.searchOpen}
    <SearchPalette />
  {/if}
  {#if secure.prompt}
    <PassphraseModal />
  {/if}
  <ApprovalPrompt />
  <Toasts />
  <ContextMenu />
</div>

<svelte:window oncontextmenu={onContextMenu} />

<style>
  /* overflow: clip (not hidden) also blocks scripted scrolling, so only the
     column strip can scroll sideways; the file tree and dock stay put. */
  .shell {
    overflow: clip;
    display: grid;
    grid-template-rows: var(--bar) 1fr 24px;
    height: 100%;
  }
  .body {
    display: flex;
    min-height: 0;
    min-width: 0;
    overflow: clip;
  }
  .rail {
    width: 260px;
    flex: none;
    border-right: 1px solid var(--border);
    background: var(--panel);
    overflow: hidden;
    display: flex;
    flex-direction: column;
  }
  .work {
    flex: 1;
    min-width: 0;
    overflow: clip;
    display: flex;
    flex-direction: column;
  }
</style>
