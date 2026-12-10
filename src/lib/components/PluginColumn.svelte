<script lang="ts">
  import { app, closeColumn, errorText, openFileAs } from "../state.svelte";
  import { isActive, pluginUrl, plugins, pluginsApi, splitColumnPath, themeVars } from "../plugins.svelte";

  // A plugin's column (ADR 0026 §5): its ui/ page in a sandboxed iframe with an
  // opaque origin. The page reaches the app only through postMessage; every
  // request goes to the backend bridge, which checks the plugin's capabilities.
  // `file`: a project file this column was opened for (the plugin's file association).
  let { path, index, file }: { path: string; index: number; file?: string } = $props();

  const target = $derived(splitColumnPath(path));
  const plugin = $derived(plugins.list.find((p) => p.id === target.plugin));
  const def = $derived(plugin?.contributes?.columns.find((c) => c.id === target.column));
  const active = $derived(!!plugin && isActive(plugin));
  let frame = $state<HTMLIFrameElement | null>(null);
  let reloadKey = $state(0);
  let lastError = $state("");

  function post(msg: Record<string, unknown>): void {
    frame?.contentWindow?.postMessage({ __mn: 1, ...msg }, "*");
  }

  function sendTheme(): void {
    post({ type: "theme", vars: themeVars() });
  }

  async function onMessage(ev: MessageEvent): Promise<void> {
    if (!frame || ev.source !== frame.contentWindow) return;
    const m = ev.data as { __mn?: number; type?: string; id?: number } | null;
    if (!m || m.__mn !== 1 || typeof m.type !== "string") return;
    if (m.type === "hello") {
      sendTheme();
      if (file) post({ type: "file", path: file });
      return;
    }
    try {
      const value = await pluginsApi.uiRequest(target.plugin, m);
      if (m.type === "req") post({ type: "res", id: m.id, ok: true, value });
    } catch (e) {
      lastError = errorText(e);
      if (m.type === "req") post({ type: "res", id: m.id, ok: false, error: lastError });
    }
  }

  $effect(() => {
    const onMsg = (ev: MessageEvent) => void onMessage(ev);
    const onDesign = () => sendTheme();
    window.addEventListener("message", onMsg);
    window.addEventListener("mn:design", onDesign);
    return () => {
      window.removeEventListener("message", onMsg);
      window.removeEventListener("mn:design", onDesign);
    };
  });

  // Hand a newly opened file to a page that is already running.
  let sentFile = "";
  $effect(() => {
    if (file && file !== sentFile && frame) post({ type: "file", path: file });
    sentFile = file ?? "";
  });

  // Reload the page when the plugin's files change (dev mode hot reload).
  let lastSeen = "";
  $effect(() => {
    const sig = plugin ? `${plugin.version}:${JSON.stringify(plugin.state)}` : "";
    if (lastSeen && sig !== lastSeen) reloadKey++;
    lastSeen = sig;
  });
</script>

<section class="col plugin-col" onfocusin={() => (app.focused = index)}>
  <header>
    <span class="name">{def?.title ?? target.column}</span>
    <span class="faint small">plugin · {target.plugin}</span>
    {#if file}<span class="faint small mono file" title={file}>{file}</span>{/if}
    <span class="spacer"></span>
    {#if file}<button class="ghost" onclick={() => file && openFileAs(file, "edit")} title="Open this file in the text editor instead">Open as text</button>{/if}
    {#if active}
      <button class="ghost" onclick={() => reloadKey++} title="Reload this plugin column">Reload</button>
    {/if}
    <button class="ghost col-close" onclick={() => closeColumn(index)} aria-label="Close" title="Close (Ctrl+K W)">✕</button>
  </header>
  <div class="col-body body">
    {#if !plugin}
      <p class="faint pad">{plugins.loaded ? `No plugin "${target.plugin}" in this project or your plugins folder.` : "Loading…"}</p>
    {:else if !active}
      <p class="faint pad">
        {plugin.name} is not active ({plugin.state.state === "quarantined" || plugin.state.state === "invalid" ? plugin.state.reason : plugin.state.state}). Review it in Plugins (Ctrl+K ').
      </p>
    {:else if !def}
      <p class="faint pad">{plugin.name} has no column "{target.column}".</p>
    {:else}
      {#key reloadKey}
        <iframe bind:this={frame} title={def.title} sandbox="allow-scripts" src={pluginUrl(plugin.id, def.ui)} data-plugin={plugin.id}></iframe>
      {/key}
      {#if lastError}<p class="err small pad" title={lastError}>Last request failed: {lastError}</p>{/if}
    {/if}
  </div>
</section>

<style>
  .body {
    display: flex;
    flex-direction: column;
    padding: 0;
  }
  iframe {
    flex: 1;
    width: 100%;
    min-height: 0;
    border: 0;
    background: var(--bg);
  }
  .pad {
    padding: 10px 12px;
    margin: 0;
  }
  .small {
    font-size: 12px;
  }
  .err {
    color: var(--err-fg, var(--accent-2));
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .spacer {
    flex: 1;
  }
  .file {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
</style>
