<script lang="ts">
  import { ai } from "../ai.svelte";
  import { app, closeColumn, errorText, openPluginColumn, openSingleton, toast } from "../state.svelte";
  import { isActive, plugins, pluginsApi, refreshPlugins, stateBadge, type PluginDetail, type PluginView } from "../plugins.svelte";
  import PluginInspector from "./PluginInspector.svelte";
  import PluginEvolve from "./PluginEvolve.svelte";

  // Plugins (ADR 0026 §3): every plugin a project or the user has, its state,
  // and the review that activates it. Nothing here runs a quarantined plugin;
  // approving pins the exact files reviewed and the capabilities ticked.
  let { index }: { index: number } = $props();

  let selected = $state<string | null>(null);
  let detail = $state<PluginDetail | null>(null);
  let granted = $state<Record<string, boolean>>({});
  let logs = $state<string[]>([]);
  let busy = $state(false);

  const current = $derived(plugins.list.find((p) => p.id === selected) ?? null);

  async function load(id: string): Promise<void> {
    selected = id;
    try {
      const result = await pluginsApi.get(id);
      if (id !== selected) return;
      detail = result;
      const g: Record<string, boolean> = {};
      for (const c of detail.capabilities) g[c.cap] = isActive(detail) ? c.granted : true;
      granted = g;
      logs = await pluginsApi.logs(id);
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  async function act(fn: () => Promise<unknown>, ok?: string): Promise<void> {
    busy = true;
    try {
      await fn();
      await refreshPlugins();
      if (selected) await load(selected);
      if (ok) toast(ok, "ok");
    } catch (e) {
      toast(errorText(e), "error");
    } finally {
      busy = false;
    }
  }

  const approve = () => act(() => pluginsApi.approve(detail!.id, detail!.hash, Object.keys(granted).filter((k) => granted[k])), "Plugin approved");
  const devMode = (on: boolean) => act(() => pluginsApi.devMode(selected!, on));

  async function reject(): Promise<void> {
    if (!detail || !confirm(`Delete the plugin folder ${detail.dir}? This cannot be undone.`)) return;
    await act(() => pluginsApi.reject(detail!.id), "Plugin deleted");
    selected = null;
    detail = null;
  }

  async function killSwitch(): Promise<void> {
    await act(() => pluginsApi.killSwitch(), "All plugins are off until the next start");
  }

  async function installSkill(): Promise<void> {
    try {
      const r = await pluginsApi.installSkill(["agents", "gemini"]);
      toast(
        r.written.length
          ? `Wrote the plugin skill for terminal agents (${r.written.length} files)${r.skipped.length ? `; kept ${r.skipped.length} edited file(s)` : ""}.`
          : r.skipped.length
            ? `Kept ${r.skipped.length} edited skill file(s); nothing written.`
            : "The plugin skill is already in this project.",
        "ok",
      );
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  function askAi(): void {
    if (!detail) return;
    const files = detail.files
      .filter((f) => f.text !== null)
      .map((f) => `--- file ${f.path} ---\n${f.text}`)
      .join("\n\n");
    ai.draft = `Review this Maker's Notebook plugin before I approve it. Report:
1. In plain English, what it will do once active.
2. Anything covert: hidden network use, obfuscated strings, data sent elsewhere, timers or loops that run without being asked.
3. Hardware safety: anything that could drive serial ports, instruments, power or motion (plugins should have no such access).
4. Whether each requested capability is necessary for its stated purpose, and which could be dropped.
Finish with a verdict: low, medium or high risk.

Facts about the sandbox, so you judge what the code can really do:
- Selected runtime: ${detail.runtime}. For Wasmtime, readable .wasm previews contain static WAT disassembly. Flag omitted files as unverified. WASI uses in-memory stdio and capability-checked host calls.
- main.js runs in QuickJS (32 MB, 2 s per call) with no Node, no network and no file access except the mn.* APIs its capabilities grant.
- ui/index.html runs in a sandboxed iframe (scripts only, no access to the app's page) whose Content-Security-Policy blocks all network requests. It can only call plugin logic through mn.call(). Script in that page is normal and expected.
- mn.project.root() returns the project folder's path. Showing it in the plugin's own column is not a leak.
- Risk comes from capabilities (file writes, inventory writes, agent tools) and from what plugin logic does with them.

Requested capabilities: ${detail.capabilities.map((c) => c.cap).join(", ") || "none"}

${files}`;
    openSingleton("chat");
  }

  const canDev = $derived(!!current && (current.state.state === "approved" || current.state.state === "dev_mode" || (current.state.state === "quarantined" && /changed|new capabilities/.test(current.state.reason))));

  $effect(() => {
    void refreshPlugins();
  });

  // Keep the open review in step with hot reloads.
  $effect(() => {
    void plugins.list;
    if (selected) void load(selected);
  });

  function badgeClass(p: PluginView): string {
    return `badge ${stateBadge(p).tone}`;
  }
</script>

<section class="col" onfocusin={() => (app.focused = index)}>
  <header>
    <span class="name">Plugins</span>
    <span class="faint small">{plugins.list.length} found</span>
    <span class="spacer"></span>
    <button class="ghost" onclick={() => void refreshPlugins()} title="Look for new or changed plugins">Refresh</button>
    <button class="ghost" onclick={installSkill} title="Write the maker-plugin skill into .agents/skills and .gemini/skills so terminal agents (Antigravity, Gemini) know how to write plugins">Add plugin skill</button>
    <button class="ghost warn" onclick={killSwitch} title="Turn every plugin off until the next start (Ctrl+Alt+Shift+K)">Kill switch</button>
    <button class="ghost col-close" onclick={() => closeColumn(index)} aria-label="Close" title="Close (Ctrl+K W)">✕</button>
  </header>
  <div class="col-body body">
    <div class="list">
      {#if !plugins.list.length}
        <p class="faint small pad">
          No plugins yet. Ask an agent to write one: they know how (the maker-plugin skill). Project plugins live in <code>.maker/plugins/&lt;id&gt;</code>.
        </p>
      {/if}
      {#each plugins.list as p (p.id)}
        <button class="row" class:on={p.id === selected} onclick={() => load(p.id)}>
          <span class="title">{p.name}</span>
          <span class={badgeClass(p)}>{stateBadge(p).text}</span>
          <span class="faint small meta">{p.id} · {p.scope} · v{p.version}</span>
        </button>
      {/each}
    </div>

    {#if detail && current && detail.id === selected}
      <div class="detail">
        <div class="dhead">
          <strong>{detail.name}</strong>
          <span class={badgeClass(current)}>{stateBadge(current).text}</span>
          <span class="faint small">{detail.dir}</span>
          {#if detail.runtime}<span class="small">{detail.runtime === "wasmtime" ? "Wasmtime · main.wasm" : "QuickJS · main.js"}</span>{/if}
        </div>
        {#if detail.description}<p class="small">{detail.description}</p>{/if}
        {#if current.state.state === "quarantined" || current.state.state === "invalid"}
          <p class="small warnline">{current.state.reason}</p>
        {/if}
        {#if detail.errors.length}
          <ul class="errs small">
            {#each detail.errors as e (e.path + e.message)}<li><code>{e.path || "plugin"}</code> {e.message}</li>{/each}
          </ul>
        {/if}

        {#key detail.hash}<PluginInspector {detail} />{/key}

        <h4>Capabilities</h4>
        {#if !detail.capabilities.length}<p class="faint small">None: it can only show its own UI.</p>{/if}
        {#each detail.capabilities as c (c.cap)}
          <label class="cap small">
            <input type="checkbox" bind:checked={granted[c.cap]} />
            <span>{c.text}</span>
            <code class="faint">{c.cap}</code>
          </label>
        {/each}

        <div class="actions">
          <button class="primary" disabled={busy || detail.id !== selected || detail.errors.length > 0} onclick={approve} title="Activate exactly these files with the ticked capabilities">
            {isActive(current) ? "Update approval" : "Approve"}
          </button>
          <button disabled={busy} onclick={askAi} title="Open AI chat with the readable files and a security review prompt">Ask AI to review</button>
          <label class="small dev" title="Saved changes reload automatically with the same capabilities. Asking for a new capability still needs review.">
            <input type="checkbox" checked={current.dev_mode} disabled={busy || !canDev} onchange={(e) => devMode(e.currentTarget.checked)} /> Dev mode
          </label>
          {#if isActive(current)}
            {#each current.contributes?.columns ?? [] as col (col.id)}
              <button onclick={() => openPluginColumn(current.id, col.id)}>Open {col.title}</button>
            {/each}
          {/if}
          <span class="spacer"></span>
          <button class="ghost warn" disabled={busy} onclick={reject} title="Delete the plugin folder">Reject…</button>
        </div>

        <PluginEvolve id={detail.id} onchanged={() => { void refreshPlugins(); if (selected) void load(selected); }} />

        <h4>Log <button class="ghost small" onclick={async () => (logs = await pluginsApi.logs(detail!.id))}>refresh</button></h4>
        <pre class="log mono small">{logs.length ? logs.join("\n") : "(empty)"}</pre>
      </div>
    {/if}
  </div>
</section>

<style>
  .body {
    display: flex;
    flex-direction: column;
    gap: 8px;
    padding: 8px 10px;
    overflow: auto;
  }
  .list {
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .row {
    display: grid;
    grid-template-columns: 1fr auto;
    gap: 0 8px;
    padding: 6px 8px;
    text-align: left;
    background: transparent;
    border: 1px solid var(--border);
    border-radius: var(--radius);
  }
  .row.on {
    border-color: var(--accent);
    background: var(--hover);
  }
  .row .meta {
    grid-column: 1 / -1;
  }
  .title {
    font-weight: 600;
  }
  .badge {
    font-size: 11px;
    padding: 0 6px;
    border-radius: 999px;
    border: 1px solid var(--border-strong);
    align-self: center;
  }
  .badge.ok {
    color: var(--ok-fg, var(--accent));
    border-color: currentColor;
  }
  .badge.warn {
    color: var(--warn-fg, var(--accent-2));
    border-color: currentColor;
  }
  .badge.err {
    color: var(--err-fg, var(--accent-2));
    border-color: currentColor;
  }
  .detail {
    display: flex;
    flex-direction: column;
    gap: 6px;
    border-top: 1px solid var(--border);
    padding-top: 8px;
  }
  .dhead {
    display: flex;
    gap: 8px;
    align-items: baseline;
    flex-wrap: wrap;
  }
  h4 {
    margin: 8px 0 2px;
    font-size: 12px;
    color: var(--fg-dim);
  }
  .cap {
    display: grid;
    grid-template-columns: auto 1fr;
    gap: 0 6px;
    align-items: baseline;
  }
  .cap code {
    grid-column: 2;
  }
  .actions {
    display: flex;
    gap: 6px;
    align-items: center;
    flex-wrap: wrap;
  }
  .dev {
    display: inline-flex;
    gap: 4px;
    align-items: center;
  }
  .log {
    margin: 0;
    padding: 6px 8px;
    max-height: 360px;
    overflow: auto;
    font-size: 12px;
    background: var(--panel);
    border: 1px solid var(--border);
    border-radius: var(--radius);
    white-space: pre-wrap;
    word-break: break-word;
  }
  .log {
    max-height: 160px;
  }
  .errs {
    margin: 0;
    padding-left: 18px;
    color: var(--err-fg, var(--accent-2));
  }
  .warnline {
    color: var(--warn-fg, var(--accent-2));
    margin: 0;
  }
  .warn {
    color: var(--warn-fg, var(--accent-2));
  }
  .small {
    font-size: 12px;
  }
  .pad {
    margin: 0;
    padding: 4px 2px;
  }
  .spacer {
    flex: 1;
  }
</style>
