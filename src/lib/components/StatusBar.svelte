<script lang="ts">
  import { ai } from "../ai.svelte";
  import { assist, cycleAutocomplete, toggleCocreation } from "../assist.svelte";

  const ghostTitle = $derived(
    [
      "Ghost text model. Click or Ctrl+Shift+M to switch. Tab accepts, Esc dismisses, Ctrl+Right accepts a word.",
      assist.deepModel && assist.deepModel !== assist.autocompleteModel ? `Multi-line model: ${assist.deepModel}` : "",
      assist.last ? `Last: ${assist.last.ms} ms${assist.last.ttft != null ? ` (first token ${assist.last.ttft} ms)` : ""}, ${assist.last.class} ${assist.last.model}` : "",
      assist.lastError ? `Last error: ${assist.lastError}` : "",
    ]
      .filter(Boolean)
      .join("\n"),
  );
  import { app, saveDock, toast } from "../state.svelte";
  import { panicLock, promptSecure, secure } from "../secure.svelte";
  import { sync, since } from "../syncapi.svelte";
  import { openSingleton } from "../state.svelte";
  import { current, cycleDesign } from "../design.svelte";
  import { engineApi, onEngineStatus } from "../engineapi";
  import { isActive, plugins, pluginsApi, statusText } from "../plugins.svelte";
  import type { ServerStatus } from "../engineapi";
  import AssistantAvatar from "./assistant/AssistantAvatar.svelte";
  import { listen } from "@tauri-apps/api/event";
  import { onBus } from "../api";
  import { busRefresh, encodingLabel, eolLabel, notifyCalendar, notifyInventory, triggerNote, webhookNote } from "../appevents";
  import { assistant } from "../assistant/assistant.svelte";

  // Status-bar items from active plugins (ADR 0026 §6), polled at their own interval.
  const pluginStatus = $derived(
    plugins.list.filter(isActive).flatMap((p) => (p.contributes?.statusbar ?? []).map((s) => ({ key: `${p.id}/${s.id}`, plugin: p.id, name: p.name, ...s }))),
  );
  let pluginTexts = $state<Record<string, string>>({});
  $effect(() => {
    const timers = pluginStatus.map((it) => {
      const tick = () =>
        pluginsApi
          .call(it.plugin, it.fn)
          .then((v) => (pluginTexts[it.key] = statusText(v)))
          .catch(() => (pluginTexts[it.key] = "⚠"));
      tick();
      return setInterval(tick, Math.max(2, it.every_s) * 1000);
    });
    return () => timers.forEach(clearInterval);
  });

  // Backend events that refresh other views or deserve a toast. The status
  // bar is always mounted, so it owns these app-wide listeners.
  $effect(() => {
    if (import.meta.env.MN_WEB) return;
    let calTimer: ReturnType<typeof setTimeout> | undefined;
    let invTimer: ReturnType<typeof setTimeout> | undefined;
    // Saves and stock changes come in bursts: one reload per burst.
    const later = (t: ReturnType<typeof setTimeout> | undefined, f: () => void) => (clearTimeout(t), setTimeout(f, 400));
    const offs = [
      onBus((ev) => {
        const r = busRefresh(ev);
        if (r.calendar) calTimer = later(calTimer, notifyCalendar);
        if (r.inventory) invTimer = later(invTimer, notifyInventory);
      }),
      listen<Parameters<typeof triggerNote>[0]>("trigger://ran", (e) => {
        const n = triggerNote(e.payload);
        if (n) toast(n.text, n.kind, n.ms);
        calTimer = later(calTimer, notifyCalendar);
      }),
      listen<{ url: string; error: string; attempts: number }>("inventory://webhook-failed", (e) => {
        const n = webhookNote(e.payload);
        toast(n.text, n.kind, n.ms);
      }),
    ];
    return () => {
      clearTimeout(calTimer);
      clearTimeout(invTimer);
      offs.forEach((p) => void p.then((off) => off()));
    };
  });

  // Only while that editor is the focused column.
  const shownFile = $derived.by(() => {
    const c = app.columns[app.focused];
    return app.activeFile && c?.kind === "editor" && "path" in c && c.path === app.activeFile.path ? app.activeFile : null;
  });
  const fileEnc = $derived(shownFile ? encodingLabel(shownFile.encoding) : "");
  const fileEol = $derived(shownFile ? eolLabel(shownFile.lineEnding) : "");

  const ss = $derived(sync.status);
  const activeDesign = $derived(current());
  let engineStatus: ServerStatus = $state({ state: "stopped" });

  $effect(() => {
    if (import.meta.env.MN_WEB) return;
    let alive = true;
    engineApi
      .status()
      .then((status) => {
        if (alive) engineStatus = status;
      })
      .catch(() => undefined);
    const unlisten = onEngineStatus((status) => {
      engineStatus = status;
    });
    return () => {
      alive = false;
      void unlisten.then((off) => off());
    };
  });
</script>

<footer class="mono">
  {#if app.git}
    <span class="cyan">⎇ {app.git.branch ?? "detached"}</span>
    <span class="faint">{app.git.files.length} changed</span>
  {:else if app.project}
    <span class="faint">not a git repository</span>
  {/if}

  <span class="spacer"></span>

  {#if app.build.running}
    <span class="amber">{app.build.running}…</span>
  {/if}
  {#if app.project && app.dock.mode !== "open"}
    <button
      class="dockbtn"
      onclick={() => {
        app.dock.mode = "open";
        saveDock();
      }}
      title="Show the dock (Ctrl+K M)">▴ dock{app.dock.mode === "hidden" ? ` (${app.dock.tabs.length})` : ""}</button>
  {/if}
  {#if app.project && !import.meta.env.MN_WEB}
    <button
      class="dockbtn"
      class:amber={secure.notes.unlocked || secure.vault.unlocked}
      onclick={() => (secure.notes.unlocked || secure.vault.unlocked ? panicLock() : secure.notes.configured ? promptSecure("notes") : toast("Use Encrypt in a note to set up encryption.", "info"))}
      title={secure.notes.unlocked || secure.vault.unlocked
        ? `Unlocked (auto-locks after ${secure.idleMinutes} min idle). Click or Ctrl+Alt+Shift+Z to lock everything.`
        : "Locked. Click to unlock encrypted notes."}>{secure.notes.unlocked || secure.vault.unlocked ? "unlocked" : "locked"}</button>
  {/if}
  {#if app.project && ss && ss.state !== "off"}
    <button
      class="dockbtn"
      class:amber={ss.conflicts.length > 0 || ss.state === "inactive"}
      class:bad={ss.state === "error"}
      data-sync-chip={ss.state}
      onclick={() => openSingleton("settings")}
      title={ss.state === "error" ? `Sync: ${ss.error}` : ss.state === "inactive" ? "Sync is waiting: this project is under version control (Settings → Sync)" : `Sync with ${ss.server} (${ss.project}) as ${ss.device}. Last synced ${since(ss.last_ok)}.`}
      >{ss.state === "syncing" ? "syncing…" : ss.state === "error" ? "sync error" : ss.conflicts.length ? `sync: ${ss.conflicts.length} conflict${ss.conflicts.length === 1 ? "" : "s"}` : ss.state === "inactive" ? "sync: VCS" : `synced ${since(ss.last_ok)}`}</button
    >
  {/if}
  {#if app.project && !import.meta.env.MN_WEB}
    <button
      class="dockbtn chip"
      data-assistant-chip
      onclick={() => openSingleton("assistant")}
      title={`${assistant.status?.name ?? "Blade"}, the AI assistant in BLADE${assistant.inbox.length ? ` · ${assistant.inbox.length} suggestion(s)` : ""}${assistant.status?.pending_memories ? ` · ${assistant.status.pending_memories} memory approval(s)` : ""}. Click to open.`}
    >
      <AssistantAvatar size="small" />
      {#if assistant.inbox.length || assistant.briefingUnread}<span class="amber">{assistant.inbox.length || "•"}</span>{/if}
    </button>
  {/if}
  {#if shownFile && (fileEnc || fileEol)}
    <span class="faint" data-active-file title={`${shownFile.path}: ${fileEnc}${fileEol ? `, ${fileEol} line endings` : ""}${shownFile.findings ? ` · ${shownFile.findings} suspicious Unicode character(s)` : ""}`}
      >{[fileEnc, fileEol].filter(Boolean).join(" · ")}{#if shownFile.findings}<span class="amber"> · ⚠ {shownFile.findings}</span>{/if}</span
    >
  {/if}
  <span class={app.serialConnected ? "ok" : "faint"}>{app.serialConnected ? `serial ${app.port}` : "serial off"}</span>
  {#if ai.status?.configured}
    {#if assist.staged.length}
      <span class="amber" title="AI changes staged in the sandbox, waiting for your merge. Open the AI chat (Ctrl+K A) to review them.">sandbox {assist.staged.length}</span>
    {/if}
    {#if assist.cocreation}
      <button class="dockbtn" class:cyan={!!assist.autocompleteModel} onclick={cycleAutocomplete} title={ghostTitle}>ghost: {assist.autocompleteModel ? assist.autocompleteModel.split("/").slice(1).join("/") || assist.autocompleteModel : "off"}</button>
    {/if}
    <button
      class="dockbtn"
      class:ok={assist.cocreation}
      onclick={toggleCocreation}
      title={assist.cocreation
        ? "Co-creation is on: background AI (ghost text) may run. Click or Ctrl+K I for standby."
        : "Standby: no background AI requests, timers or tokens. Chat still answers when you press Send. Click or Ctrl+K I to resume."}>{assist.cocreation ? "AI on" : "AI standby"}</button>
  {:else}
    <span class="faint" title="AI is optional. Configure providers in Settings > AI.">AI: {ai.status ? "off" : (app.info?.ai ?? "…")}</span>
  {/if}
  {#each pluginStatus as it (it.key)}
    {#if pluginTexts[it.key]}<span class="faint" data-plugin-status={it.key} title="{it.name} (plugin)">{pluginTexts[it.key]}</span>{/if}
  {/each}
  {#if engineStatus.state !== "stopped" && engineStatus.state !== "failed"}
    <button
      class="dockbtn"
      data-engine-chip={engineStatus.state}
      onclick={() => openSingleton("engine")}
      title={engineStatus.state === "starting" ? "Engine starting…" : `Engine: ${engineStatus.model}`}
      class:amber={engineStatus.state === "starting"}>{engineStatus.state === "starting" ? "engine: starting…" : `engine: ${engineStatus.model}`}</button>
  {/if}
  <button
    class="dockbtn"
    data-design-chip={activeDesign.id}
    onclick={() => cycleDesign()}
    title={`Interface design: ${activeDesign.name}. Click or Ctrl+K . to switch to the next design.`}>{activeDesign.name}</button>
  <span class="faint">{app.info ? `${app.info.milestone} · v${app.info.version}` : ""}</span>
</footer>

<style>
  footer {
    flex: none;
    height: var(--status);
    display: flex;
    align-items: center;
    gap: 14px;
    padding: 0 10px;
    font-size: 11px;
    border-top: 1px solid var(--border);
    background: var(--panel);
    min-width: 0;
    white-space: nowrap;
    overflow: hidden;
  }
  .spacer {
    flex: 1;
  }
  .dockbtn {
    min-height: 0;
    height: 18px;
    padding: 0 6px;
    font: inherit;
    font-size: 11px;
  }
  .chip {
    display: inline-flex;
    align-items: center;
    gap: 3px;
    padding: 0 3px;
  }
  .cyan {
    color: var(--cyan);
  }
  .ok {
    color: var(--green);
  }
  .amber {
    color: var(--amber);
  }
</style>
