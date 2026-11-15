<script lang="ts">
  import { onMount } from "svelte";
  import { app, openBinary, openFile , closeColumn } from "../state.svelte";
  import { onBuildLine } from "../codeapi";
  import type { Diagnostic } from "../api";

  let { index }: { index: number } = $props();

  const r = $derived(app.build.result);
  const maxFlash = $derived(r?.sizes.find((s) => s.name === "text")?.max_size ?? 0);

  function basename(p: string): string {
    return p.split(/[\\/]/).pop() ?? p;
  }

  /** Open a diagnostic's file in the editor. Absolute compiler paths are made project-relative. */
  function jump(d: Diagnostic): void {
    if (!d.file || !app.project) return;
    const root = app.project.root.replace(/\/$/, "") + "/";
    const abs = d.file.startsWith("/") || /^[A-Za-z]:/.test(d.file);
    if (abs && !d.file.startsWith(root)) return;
    openFile(abs ? d.file.slice(root.length) : d.file, d.line ? { line: d.line, column: d.column ?? 1 } : undefined);
  }

  // Live output of non-Arduino toolchains.
  let logEl: HTMLPreElement | undefined = $state();
  onMount(() => {
    const off = onBuildLine((l) => {
      app.build.log.push(l);
      if (app.build.log.length > 4000) app.build.log.splice(0, 1000);
      queueMicrotask(() => logEl && (logEl.scrollTop = logEl.scrollHeight));
    });
    return () => void off.then((f) => f());
  });
</script>

<section class="col" onfocusin={() => (app.focused = index)}>
  <header>
    <span class="name">Build</span>
    {#if app.build.running}<span class="amber">{app.build.running === "verify" ? "compiling…" : "uploading…"}</span>{/if}
    <span class="spacer"></span>
    {#if r?.success && app.project?.loaded.config.build.toolchain === "arduino-cli"}<button class="ghost" onclick={() => openBinary("")} title="Flash/RAM use, symbols and disassembly of the firmware">Inspect binary</button>{/if}
      <button class="ghost col-close" onclick={() => closeColumn(index)} aria-label="Close" title="Close (Ctrl+K W)">✕</button>
  </header>

  <div class="col-body">
    {#if app.build.running && app.build.log.length}
      <pre class="live mono" bind:this={logEl}>{app.build.log.join("\n")}</pre>
    {/if}
    {#if !r}
      <p class="faint">No build yet. Ctrl+K V compiles, Ctrl+K U compiles and uploads.</p>
    {:else}
      <p class={r.success ? "ok" : "bad"}>
        {r.success ? "Success" : "Failed"}{r.error ? `: ${r.error}` : ""}
      </p>

      {#if r.sizes.length}
        <table class="sizes mono">
          <tbody>
            {#each r.sizes as s (s.name)}
              <tr>
                <td>{s.name}</td>
                <td>{s.size.toLocaleString()} B</td>
                <td class="faint">of {s.max_size.toLocaleString()} B ({s.max_size ? Math.round((s.size / s.max_size) * 100) : 0}%)</td>
              </tr>
            {/each}
          </tbody>
        </table>
        {#if maxFlash && r.sizes[0]?.size / maxFlash > 0.9}
          <p class="amber">Flash is above 90% full.</p>
        {/if}
      {/if}

      {#if r.diagnostics.length}
        <ul class="diags">
          {#each r.diagnostics as d, i (i)}
            <li class={d.severity}>
              {#if d.file}
                <button class="ghost loc mono" onclick={() => jump(d)}>{basename(d.file)}:{d.line ?? "?"}:{d.column ?? "?"}</button>
              {/if}
              <span>{d.message}</span>
            </li>
          {/each}
        </ul>
      {:else if !r.success && r.stderr}
        <pre class="mono">{r.stderr}</pre>
      {/if}

      {#if r.success && r.stdout}
        <details>
          <summary class="faint">compiler output</summary>
          <pre class="mono">{r.stdout}</pre>
        </details>
      {/if}
    {/if}
  </div>
</section>

<style>
  .live {
    max-height: 260px;
    overflow: auto;
    font-size: 11px;
    background: var(--panel-2);
    padding: 4px;
  }
  .spacer {
    flex: 1;
  }
  .sizes {
    margin: 8px 0 12px;
    border-collapse: collapse;
  }
  .sizes td {
    padding: 2px 16px 2px 0;
  }
  .diags {
    list-style: none;
    padding: 0;
    margin: 0;
  }
  .diags li {
    padding: 6px 8px;
    border-left: 2px solid var(--red);
    margin-bottom: 6px;
    background: rgba(239, 68, 68, 0.06);
  }
  .diags li.warning {
    border-color: var(--amber);
    background: var(--amber-dim);
  }
  .diags li.note {
    border-color: var(--fg-faint);
    background: transparent;
  }
  .loc {
    min-height: auto;
    padding: 0 4px;
    margin-right: 6px;
    color: var(--cyan);
    border: none;
  }
  pre {
    white-space: pre-wrap;
    font-size: 12px;
    color: var(--fg-dim);
  }
</style>
