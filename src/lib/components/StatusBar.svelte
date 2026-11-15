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
  const ss = $derived(sync.status);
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
  <span class="faint">{app.info ? `${app.info.milestone} · v${app.info.version}` : ""}</span>
</footer>

<style>
  footer {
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
