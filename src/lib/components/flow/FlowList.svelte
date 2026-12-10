<script lang="ts">
  import { STARTERS } from "../../flow/catalog";
  import type { FlowEntry } from "../../flow/types";

  // Flows of this project (flows/*.flow.json), starters, import and export.
  let {
    entries,
    current,
    offline,
    oncreate,
    onopen,
    onimport,
    onexport,
    ondelete,
  }: {
    entries: FlowEntry[];
    current: string;
    offline: boolean;
    oncreate: (name: string, starter: string | null) => void;
    onopen: (path: string) => void;
    onimport: (text: string) => void;
    onexport: () => void;
    ondelete: (path: string) => void;
  } = $props();

  let name = $state("");
  let importing = $state(false);
  let text = $state("");
</script>

<div class="flows">
  <form
    class="new"
    onsubmit={(e) => {
      e.preventDefault();
      oncreate(name.trim() || "New flow", null);
      name = "";
    }}
  >
    <input type="text" bind:value={name} placeholder="New flow name" aria-label="New flow name" />
    <button class="primary" type="submit">New</button>
  </form>

  <h4>This project</h4>
  {#if entries.length}
    <ul class="list">
      {#each entries as e (e.path)}
        <li class:current={e.path === current}>
          <button class="open" onclick={() => onopen(e.path)} title={e.error ?? e.description ?? e.path} disabled={!!e.error}>
            <span class="n">{e.name}</span>
            <span class="meta">{e.error ? "unreadable" : `${e.nodes} nodes · ${e.triggers.map((t) => t.replace("trigger.", "")).join(", ") || "no trigger"}`}</span>
          </button>
          <button class="ghost del" aria-label="Delete {e.name}" title="Delete this flow file" onclick={() => confirm(`Delete ${e.path}?`) && ondelete(e.path)}>✕</button>
        </li>
      {/each}
    </ul>
  {:else}
    <p class="small dim">No flows yet{offline ? " (kept in this window until the app's flow commands are available)" : ""}.</p>
  {/if}

  <h4>Starters</h4>
  <ul class="starters">
    {#each STARTERS as s (s.id)}
      <li>
        <div class="st">{s.title}</div>
        <p class="small dim">{s.about}</p>
        <button onclick={() => oncreate(s.title, s.id)}>Use this</button>
      </li>
    {/each}
  </ul>

  <h4>Share</h4>
  <div class="row">
    <button onclick={onexport} disabled={!current} title="Copy this flow as JSON, without its grants or webhook token">Copy as JSON</button>
    <button onclick={() => (importing = !importing)} aria-expanded={importing}>Import…</button>
  </div>
  {#if importing}
    <textarea rows="6" bind:value={text} placeholder="Paste a flow (.flow.json). It arrives with no capabilities." aria-label="Flow JSON to import"></textarea>
    <button
      class="primary"
      disabled={!text.trim()}
      onclick={() => {
        onimport(text);
        text = "";
        importing = false;
      }}>Import</button
    >
  {/if}
</div>

<style>
  .flows {
    display: flex;
    flex-direction: column;
    gap: 6px;
    font-size: 12px;
  }
  .new,
  .row {
    display: flex;
    gap: 4px;
  }
  .new input {
    flex: 1;
    min-width: 0;
  }
  h4 {
    margin: 8px 0 2px;
    font-size: 11px;
    text-transform: uppercase;
    letter-spacing: 0.04em;
    color: var(--fg-dim);
  }
  ul {
    margin: 0;
    padding: 0;
    list-style: none;
    display: flex;
    flex-direction: column;
    gap: 3px;
  }
  .list li {
    display: flex;
    gap: 2px;
  }
  .list li.current .open {
    border-color: var(--accent);
  }
  .open {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: 0;
    padding: 4px 8px;
    height: auto;
    white-space: normal;
    text-align: left;
  }
  .n {
    font-weight: 600;
  }
  .meta {
    font-size: 11px;
    color: var(--fg-faint);
  }
  .starters li {
    padding: 6px 8px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
  }
  .st {
    font-weight: 600;
  }
  .starters p {
    margin: 2px 0 4px;
  }
  textarea {
    width: 100%;
    box-sizing: border-box;
    background: var(--bg);
    border: 1px solid var(--border);
    border-radius: var(--radius);
    color: var(--fg);
    font-family: var(--mono);
    font-size: 11px;
    padding: 4px;
  }
  .small {
    font-size: 11px;
  }
  .dim {
    color: var(--fg-dim);
  }
</style>
