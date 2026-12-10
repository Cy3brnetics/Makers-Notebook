<script lang="ts">
  // Live engine events (newest first).
  import type { EngineEvent } from "../../squirrel/types";
  let { events, onclear }: { events: EngineEvent[]; onclear: () => void } = $props();
  let filter = $state("");
  const view = $derived(filter ? events.filter((e) => `${e.type} ${e.action} ${e.name}`.toLowerCase().includes(filter.toLowerCase())) : events);
  const time = (t: number | null) => (t ? new Date(t * 1000).toLocaleTimeString() : "");
</script>

<div class="wrap">
  <div class="sq-toolbar">
    <input type="search" placeholder="Filter events" bind:value={filter} aria-label="Filter events" style="flex:1" />
    <span class="faint small">{events.length} events since this column opened</span>
    <button class="ghost" onclick={onclear}>Clear</button>
  </div>
  <div class="scroll" role="log" aria-live="polite">
    <table class="sq-t">
      <tbody>
        {#each view as e, i (i)}
          <tr>
            <td class="small faint">{time(e.time)}</td>
            <td class="small">{e.type}</td>
            <td class="small mono" class:bad={/die|oom|kill|unhealthy|destroy/.test(e.action)}>{e.action}</td>
            <td class="small mono">{e.name || e.id.slice(0, 12)}</td>
            <td class="small faint mono">{Object.entries(e.attributes).filter(([k]) => k !== "name").map(([k, v]) => `${k}=${v}`).join(" ")}</td>
          </tr>
        {:else}<tr><td class="faint">Waiting for events…</td></tr>{/each}
      </tbody>
    </table>
  </div>
</div>

<style>
  .wrap {
    display: flex;
    flex-direction: column;
    height: 100%;
    min-height: 0;
  }
  .scroll {
    flex: 1;
    overflow: auto;
  }
  .small {
    font-size: 11px;
  }
</style>
