<script lang="ts">
  import { routeSquirrelAlerts } from "./lib/squirrel/api";
  import { onMount } from "svelte";
  import { listen } from "@tauri-apps/api/event";
  import { open } from "@tauri-apps/plugin-dialog";
  import { getCurrentWindow } from "@tauri-apps/api/window";
  import { api, inTauri, onBus, onSecureLocked } from "./lib/api";
  import { applyIdleSetting, onLocked, panicLock, refreshSecure, secure } from "./lib/secure.svelte";
  import PassphraseModal from "./lib/components/PassphraseModal.svelte";
  import ApprovalPrompt from "./lib/components/ApprovalPrompt.svelte";
  import ConversationBar from "./lib/components/assistant/ConversationBar.svelte";
  import { conversation } from "./lib/assistant/conversationdeps.svelte";
  import NotebookCapsPrompt from "./lib/components/NotebookCapsPrompt.svelte";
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
    openPluginColumn,
    pluginColumnTitles,
    openWorkbench,
    openWiki,
    openPlans,
    openAiControls,
    openFlow,
    openAgentColumn,
    openUiBuilder,
    openCircuit,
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
  import { noteActivity, startAssistant } from "./lib/assistant/assistant.svelte";
  import { startActivityReport } from "./lib/flow/topics";
  import TopBar from "./lib/components/TopBar.svelte";
  import FileTree from "./lib/components/FileTree.svelte";
  import ColumnStrip from "./lib/components/ColumnStrip.svelte";
  import Dock from "./lib/components/Dock.svelte";
  import StatusBar from "./lib/components/StatusBar.svelte";
  import SearchPalette from "./lib/components/SearchPalette.svelte";
  import Welcome from "./lib/components/Welcome.svelte";
  import Launcher from "./lib/components/Launcher.svelte";
  import { plugins, pluginsApi, startPlugins } from "./lib/plugins.svelte";
  import { startWeb } from "./lib/web.svelte";
  import { startKeys } from "./lib/keys.svelte";
  import { libraryApi } from "./lib/library.svelte";
  import { DESIGNS, current, cycleDesign, design, setDesign } from "./lib/design.svelte";
  import { bootOpen } from "./lib/upgradeboot";
  import { WIKI_COMMANDS } from "./lib/wiki/commands";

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

  const keymap = loadKeymap();
  const matcher = new KeyMatcher(keymap);
  // The active design decides which side the file tree is on.
  const look = $derived(current());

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
    "project.close": async () => (await import("./lib/state.svelte")).closeProject(),
    "project.settings": () => app.project && openSingleton("settings"),
    "tasks.open": () => app.project && openSingleton("tasks"),
    "serial.toggle": dockToggle,
    "dock.column": () => {
      const t = app.dock.tabs.find((x) => x.id === app.dock.active);
      const inDock = !!document.activeElement?.closest(".dock");
      if (inDock && (t?.kind === "column" || t?.kind === "terminal")) undockColumn(t.id);
      else dockColumn();
    },
    "terminal.open": () => app.project && dockAdd("terminal"),
    "notes.open": () => app.project && dockAdd("notes"),
    "backups.open": () => app.project && openSingleton("backups"),
    "chat.open": () => app.project && openSingleton("chat"),
    "engine.open": () => app.project && openSingleton("engine"),
    "plugins.open": () => app.project && openSingleton("plugins"),
    "web.open": () => app.project && openSingleton("web"),
    "keys.open": () => openSingleton("keys"),
    "library.open": () => app.project && openSingleton("library"),
    "notes.daily": () => {
      if (!app.project) return;
      void libraryApi.daily().then((r) => {
        window.dispatchEvent(new CustomEvent("mn:tree-refresh"));
        openFile(r.path);
      }).catch((e) => toast(errorText(e), "error"));
    },
    "plugins.kill": () => {
      void pluginsApi.killSwitch().then(() => toast("All plugins are off until the next start.", "info"));
    },
    "claude.open": () => app.project && openSingleton("claude"),
    "checks.open": () => app.project && openSingleton("checks"),
    "inventory.open": () => app.project && openSingleton("inventory"),
    "transfers.open": () => app.project && openSingleton("transfers"),
    "ble.open": () => app.project && openSingleton("ble"),
    "lab.open": () => app.project && openSingleton("lab"),
    "projvault.open": () => openSingleton("projvault"),
    "boards.open": () => app.project && openSingleton("boards"),
    "boxstudio.open": async () => app.project && (await import("./lib/state.svelte")).openBoxStudio(),
    "design.open": async () => app.project && (await import("./lib/state.svelte")).openDesign(),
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
    "design.next": () => {
      const d = cycleDesign();
      toast(`Design: ${d.name}`, "info", 1500);
    },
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
    "plans.open": () => app.project && openPlans(),
    "aicontrols.open": () => app.project && openAiControls(),
    "runs.open": () => app.project && openSingleton("runs"),
    "flows.open": () => app.project && openFlow(),
    "assistant.open": () => app.project && openSingleton("assistant"),
    // Hands-free voice conversation (docs/integration.md §30); the key press opens the mic.
    "voice.conversation": () => conversation.toggle(Date.now()),
    "agent.open": () => app.project && openAgentColumn("antigravity"),
    "uibuilder.open": () => app.project && openUiBuilder(),
    "circuit.open": () => app.project && openCircuit(),
    "squirrel.open": () => openSingleton("squirrel"),
    // Wiki palette commands: each opens the Wiki column on a tab or with an action.
    ...(Object.fromEntries(
      WIKI_COMMANDS.filter((c) => c.id in keymap).map((c) => [c.id, () => app.project && openWiki({ tab: c.tab, action: c.action })]),
    ) as Record<Extract<Action, `wiki.${string}`>, () => unknown>),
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
    const designMenu: MenuEntry = { label: "Interface design", children: DESIGNS.map((d) => ({ label: d.name, checked: d.id === design.id, action: () => setDesign(d.id) })) };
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
              { label: "Models", shortcut: k("engine.open"), action: run("engine.open") },
              { label: "Plugins", shortcut: k("plugins.open"), action: run("plugins.open") },
              { label: "Web", shortcut: k("web.open"), action: run("web.open") },
              { label: "Keys", shortcut: k("keys.open"), action: run("keys.open") },
              { label: "Library", shortcut: k("library.open"), action: run("library.open") },
              { label: "Today's note", shortcut: k("notes.daily"), action: run("notes.daily") },
              { label: "Claude Code", shortcut: k("claude.open"), action: run("claude.open") },
              { label: "Checks", shortcut: k("checks.open"), action: run("checks.open") },
              { label: "Inventory", shortcut: k("inventory.open"), action: run("inventory.open") },
              { label: "Transfers", shortcut: k("transfers.open"), action: run("transfers.open") },
              { label: "Workbench", shortcut: k("workbench.open"), action: run("workbench.open") },
              { label: "Templates", shortcut: k("templates.open"), action: run("templates.open") },
              { label: "Remote lab", shortcut: k("remote.open"), action: run("remote.open") },
              { label: "Snapshots", shortcut: k("backups.open"), action: run("backups.open") },
              { label: "Plans", shortcut: k("plans.open"), action: run("plans.open") },
              { label: "Wiki", shortcut: k("wiki.open"), action: run("wiki.open") },
              { label: "UI builder", shortcut: k("uibuilder.open"), action: run("uibuilder.open") },
              { label: "CAD (assembly + render)", shortcut: k("design.open"), action: run("design.open") },
              { label: "Circuit", shortcut: k("circuit.open"), action: run("circuit.open") },
              { label: "Squirrel (containers)", shortcut: k("squirrel.open"), action: run("squirrel.open") },
              { label: "AI controls", shortcut: k("aicontrols.open"), action: run("aicontrols.open") },
              { label: "Runs", shortcut: k("runs.open"), action: run("runs.open") },
              { label: "Flows", shortcut: k("flows.open"), action: run("flows.open") },
              { label: "Assistant", shortcut: k("assistant.open"), action: run("assistant.open") },
              { label: "Talk with Blade (voice)", shortcut: k("voice.conversation"), action: run("voice.conversation") },
              { label: "Antigravity (agent)", shortcut: k("agent.open"), action: run("agent.open") },
              { label: "Terminal", shortcut: k("terminal.open"), action: run("terminal.open") },
            ],
          },
          "separator",
          { label: "File tree", checked: app.filesOpen, shortcut: k("files.toggle"), action: run("files.toggle") },
          { label: "Bottom dock", checked: app.dock.mode === "open", shortcut: k("serial.toggle"), action: run("serial.toggle") },
          "separator",
          designMenu,
          { label: "Project settings", shortcut: k("project.settings"), action: run("project.settings") },
          { label: "Open project…", shortcut: k("project.open"), action: run("project.open") },
          { label: "Close project", shortcut: k("project.close"), action: run("project.close") },
        ]
      : [designMenu, { label: "Open project…", shortcut: k("project.open"), action: run("project.open") }];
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

  // Plugins (ADR 0026): UI actions plugin code asks for, and column titles.
  function onPluginUi(e: Record<string, unknown>): void {
    const plugin = String(e.plugin ?? "");
    switch (e.action) {
      case "toast":
        toast(`${plugin}: ${String(e.text ?? "")}`, e.kind === "error" ? "error" : e.kind === "ok" ? "ok" : "info");
        break;
      case "open_file":
        void openFile(String(e.path ?? ""));
        break;
      case "open_column":
        openPluginColumn(plugin, String(e.column ?? "main"));
        break;
      case "file_written":
        window.dispatchEvent(new CustomEvent("mn:file-changed", { detail: { path: e.path, from: "plugin" } }));
        window.dispatchEvent(new CustomEvent("mn:tree-refresh"));
        break;
    }
  }
  $effect(() => {
    for (const p of plugins.list) for (const c of p.contributes?.columns ?? []) pluginColumnTitles.set(`${p.id}/${c.id}`, c.title);
  });

  onMount(() => {
    // Every agent speaks through the voice bus, each in its own voice (docs/integration.md §31).
    if (inTauri()) void import("./lib/assistant/agentspeech").then((m) => m.startAgentVoices());
    // Squirrel container alerts (exit, unhealthy, restart loop, OOM) become toasts.
    if (inTauri()) void routeSquirrelAlerts((text, kind, ms) => toast(text, kind, ms));
    // Provenance: a ledger that failed its check at project open blocks agent signing until quarantined.
    if (inTauri()) void listen<{ check: { error: string | null } }>("provenance://damaged", (e) => {
      toast(`The provenance ledger failed its check: ${e.payload.check.error ?? "damaged"}. Open AI controls > Provenance to quarantine it.`, "error", 12000);
      if (app.project) openAiControls("provenance");
    });
    // Flow notifications (human.notify nodes).
    if (inTauri()) void listen<{ flow_name: string; title: string; body: string; level: string }>("flow://notify", (e) => {
      const n = e.payload;
      toast(`${n.flow_name}: ${n.title}${n.body ? ` · ${n.body}` : ""}`, n.level === "error" ? "error" : n.level === "success" ? "ok" : "info", 8000);
    });
    // Capture phase so the leader works inside CodeMirror too.
    window.addEventListener("keydown", onKey, true);
    if (!inTauri() && !import.meta.env.MN_WEB) {
      toast("Running in a plain browser: backend commands are unavailable. Use `npm run tauri dev`, or build the browser version with `npm run build:web`.", "error", 10000);
      return () => window.removeEventListener("keydown", onKey, true);
    }
    const stopPlugins = startPlugins(onPluginUi);
    // Downloads list and magnet links anywhere in the app (ADR 0027).
    const stopWeb = startWeb(() => app.project && openSingleton("web"));
    // Signatures git asked for, and code-protected share events (ADR 0028).
    const stopKeys = startKeys((text) => toast(text, "info", 6000));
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
    // Development UI tools for agents (debug builds or MN_UI_TOOLS=1); a no-op otherwise.
    if (inTauri()) void import("./lib/uiinspect").then((m) => m.startUiInspect(actions));
    void applyIdleSetting();
    // The assistant: suggestions, briefings, and the activity signal (editor typing/focus).
    const stopAssistant = inTauri() ? startAssistant() : () => undefined;
    // Flows: input resets the idle timer behind `on_app_idle_timeout`.
    const stopActivity = inTauri() ? startActivityReport() : () => undefined;
    const inEditor = (t: EventTarget | null) => !!(t as HTMLElement | null)?.closest?.(".cm-editor");
    const onType = (e: KeyboardEvent) => {
      if (inEditor(e.target)) noteActivity(true, true);
    };
    const onEditorFocus = (e: FocusEvent) => noteActivity(inEditor(e.target), false);
    if (inTauri()) {
      window.addEventListener("keydown", onType, true);
      window.addEventListener("focusin", onEditorFocus, true);
    }
    const unLocked = onSecureLocked(onLocked);
    if (inTauri()) startSyncStatus();
    // Files changed outside the app (another editor, git, an agent): editors without unsaved edits reload.
    if (inTauri()) void import("@tauri-apps/api/event").then(({ listen }) =>
      listen<{ paths: string[]; structure: boolean }>("fs://changed", (e) => {
        for (const path of e.payload.paths) window.dispatchEvent(new CustomEvent("mn:file-changed", { detail: { path, from: "disk" } }));
        if (e.payload.structure) window.dispatchEvent(new CustomEvent("mn:tree-refresh"));
      }),
    );
    // Files changed by sync: open editors without unsaved edits reload.
    if (inTauri()) void import("@tauri-apps/api/event").then(({ listen }) =>
      listen<{ paths: string[]; conflicts: [string, string][] }>("sync://changed", (e) => {
        for (const path of e.payload.paths) window.dispatchEvent(new CustomEvent("mn:file-changed", { detail: { path, from: "sync" } }));
        window.dispatchEvent(new CustomEvent("mn:tree-refresh"));
        for (const [p, copy] of e.payload.conflicts) toast(`Sync conflict in ${p}: both sides changed it. Your version is saved as ${copy}.`, "error", 15000);
      }),
    );
    // Opens the last project. An instance started as a self-test, as the new build
    // after a self-upgrade, or for live reload opens the project it was given and reports.
    void bootOpen(localStorage.getItem("mn.lastProject"));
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
      stopPlugins();
      stopWeb();
      stopKeys();
      window.removeEventListener("keydown", onKey, true);
      window.removeEventListener("focus", onFocus);
      window.removeEventListener("keydown", onType, true);
      window.removeEventListener("focusin", onEditorFocus, true);
      stopAssistant();
      stopActivity();
      void unBus.then((f) => f());
      void unLocked.then((f) => f());
      void unClose.then((f) => f());
    };
  });
</script>

<div class="shell" class:tree-right={look.tree === "right"}>
  <TopBar onOpenProject={pickProject} designKey={keymap["design.next"]} />
  <div class="body">
    {#if app.project}
      <Launcher run={(a) => void actions[a]()} keys={keymap} />
      {#if app.filesOpen}
        <aside class="rail">
          <FileTree onNewFile={newFile} />
        </aside>
      {/if}
      <main class="work">
        <ColumnStrip />
        <Dock />
      </main>
    {:else if !app.booting}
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
  {#if inTauri()}<ConversationBar shortcut={keymap["voice.conversation"]} />{/if}
  <NotebookCapsPrompt />
  <Toasts />
  <ContextMenu />
</div>

<svelte:window oncontextmenu={onContextMenu} />

<style>
  /* overflow: clip (not hidden) also blocks scripted scrolling, so only the
     column strip can scroll sideways; the file tree and dock stay put. */
  .shell {
    overflow: clip;
    display: flex;
    flex-direction: column;
    height: 100%;
    background: var(--chassis);
  }
  .body {
    flex: 1;
    display: flex;
    min-height: 0;
    min-width: 0;
    overflow: clip;
  }
  .tree-right .rail {
    order: 2;
    border-right: none;
    border-left: 1px solid var(--border);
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
