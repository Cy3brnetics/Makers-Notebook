<script lang="ts">
  import { summarizeIssues } from "../../circuit/logic";
  import type { Issue, Tab } from "../../circuit/types";

  // ERC and DRC findings; clicking one highlights its parts in the right view.
  let { erc, drc, onShow }: { erc: Issue[]; drc: Issue[]; onShow: (issue: Issue, tab: Tab) => void } = $props();
  let showInfo = $state(false);
  const e = $derived(summarizeIssues(erc));
  const d = $derived(summarizeIssues(drc));
</script>

<div class="checks">
  <label class="small faint"><input type="checkbox" bind:checked={showInfo} /> Show notes</label>
  {#each [["Electrical (ERC)", erc, e, "schematic"], ["Board (DRC)", drc, d, "pcb"]] as [title, list, sum, tab] (title)}
    {@const items = (list as Issue[]).filter((i) => showInfo || i.severity !== "info")}
    <h4>{title} <span class="faint small">{(sum as { errors: number }).errors} errors · {(sum as { warnings: number }).warnings} warnings</span></h4>
    {#if !items.length}
      <p class="faint small">Nothing to report.</p>
    {/if}
    <ul>
      {#each items as i, k (k)}
        <li>
          <button class="item {i.severity}" onclick={() => onShow(i, tab as Tab)}>
            <span class="sev">{i.severity === "error" ? "●" : i.severity === "warning" ? "▲" : "·"}</span>
            <span class="mono small code">{i.code}</span>
            <span>{i.message}</span>
          </button>
        </li>
      {/each}
    </ul>
  {/each}
</div>

<style>
  .checks {
    overflow: auto;
    padding: 6px 8px;
  }
  h4 {
    margin: 10px 0 4px;
    font-size: 13px;
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  .item {
    display: flex;
    gap: 8px;
    align-items: baseline;
    width: 100%;
    text-align: left;
    background: transparent;
    border: none;
    border-radius: var(--radius);
    padding: 3px 4px;
    color: var(--fg);
    cursor: pointer;
  }
  .item:hover,
  .item:focus-visible {
    background: var(--hover);
  }
  .error .sev {
    color: var(--red);
  }
  .warning .sev {
    color: var(--amber, var(--accent-2));
  }
  .code {
    color: var(--fg-dim);
    min-width: 9em;
  }
</style>
