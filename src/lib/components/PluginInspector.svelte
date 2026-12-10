<script lang="ts">
  import { tick } from "svelte";
  import type { PluginDetail } from "../plugins.svelte";
  import { pluginActions } from "../pluginActions";
  import { highlightToHtml } from "../editor/codehl";
  let { detail }: { detail: PluginDetail } = $props();
  let path = $state("plugin.json");
  let folder = $state("");
  let line = $state(1);
  let viewer = $state<HTMLPreElement>();
  const action = $derived(pluginActions(detail));
  const asset = $derived(detail.files.find(f => f.path === path));
  const entries = $derived([...new Set(detail.files.filter(f => f.path.startsWith(folder)).map(f => {
    const rest = f.path.slice(folder.length);
    const slash = rest.indexOf("/");
    return slash < 0 ? rest : rest.slice(0, slash + 1);
  }))]);
  async function open(file: string, at = 1) {
    path = file;
    folder = file.slice(0, file.lastIndexOf("/") + 1);
    line = at;
    await tick();
    if (viewer) viewer.scrollTop = (at - 1) * parseFloat(getComputedStyle(viewer).lineHeight);
  }
</script>

<h4>Action manifest</h4>
<table><thead><tr><th>Action</th><th>Target</th><th>Source</th></tr></thead><tbody>
  {#each action.rows as row}
    <tr><td>{row.kind} · {row.name}</td><td>{row.target}</td><td>
      {#if row.evidence}<button onclick={() => open(row.evidence!.path, row.evidence!.line)}>{row.evidence.path} L{row.evidence.line}</button>
      {:else}Unresolved{/if}
    </td></tr>
  {:else}<tr><td colspan="3">No declared actions or statically identified calls.</td></tr>{/each}
</tbody></table>
{#if action.clipped}<small>Showing the first 500 actions.</small>{/if}
<h4>Package files</h4>
<nav aria-label="Package files">
  {#if folder}<button onclick={() => folder = folder.replace(/[^/]+\/$/, "")}>↑ {folder}</button>{/if}
  {#each entries as entry}
    <button aria-current={folder + entry === path ? "page" : undefined} onclick={() => entry.endsWith("/") ? folder += entry : open(folder + entry)}>{entry}</button>
  {/each}
</nav>
{#if asset}
  <small>{asset.path}{asset.path.endsWith(".wasm") ? " · WAT" : ""} · {asset.bytes} bytes · L{line}</small>
  {#key asset.path}
  <pre bind:this={viewer}>{#if asset.text === null}{asset.notice}{:else if asset.text.length <= 65536}{@html highlightToHtml(asset.text, asset.path.endsWith(".wasm") ? "wat" : asset.path.split(".").pop() ?? "")}{:else}{asset.text}{/if}</pre>
  {/key}
{/if}
<style>
  nav { display:flex; flex-wrap:wrap; gap:4px; margin-bottom:.5rem }
  [aria-current="page"] { font-weight:bold; text-decoration:underline }
  pre { overflow:auto; max-height:22rem; line-height:1.5em; white-space:pre; user-select:text }
  table { text-align:left; font-size:.85em; overflow-wrap:anywhere }
</style>
