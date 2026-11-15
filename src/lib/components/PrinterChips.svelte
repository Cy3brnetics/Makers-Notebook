<script lang="ts">
  import { onMount } from "svelte";
  import { chip } from "../printerchip";
  import { onPrinterStatus, xferApi, type PrinterStatus } from "../xferapi";
  import { openSingleton } from "../state.svelte";

  // Printer telemetry in the top bar (Phase 10). Only shows printers the user
  // added in Transfers; click one to open the Transfers column.
  let statuses = $state<Record<string, PrinterStatus>>({});
  const chips = $derived(Object.entries(statuses).sort(([a], [b]) => a.localeCompare(b)).map(([n, s]) => ({ name: n, ...chip(n, s) })));

  onMount(() => {
    xferApi.printerStatus().then((s) => (statuses = s)).catch(() => {});
    const un = onPrinterStatus((name, s) => (statuses[name] = s));
    // A removed printer stops reporting; drop it on the next full refresh.
    const t = setInterval(() => xferApi.printerStatus().then((s) => (statuses = s)).catch(() => {}), 30000);
    return () => {
      clearInterval(t);
      un.then((f) => f());
    };
  });
</script>

{#each chips as c (c.name)}
  <button class="printer chip mono {c.tone}" title={c.title} onclick={() => openSingleton("transfers")}>
    {#if c.progress != null}<i class="bar" style:width="{Math.round(c.progress * 100)}%"></i>{/if}
    <span>{c.text}</span>
  </button>
{/each}

<style>
  .printer {
    position: relative;
    overflow: hidden;
    max-width: 260px;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-size: 11px;
    padding: 1px 8px;
    min-height: 0;
  }
  .printer span {
    position: relative;
  }
  .bar {
    position: absolute;
    inset: 0 auto 0 0;
    background: color-mix(in srgb, var(--cyan) 18%, transparent);
  }
  .busy {
    color: var(--cyan);
  }
  .ok {
    color: var(--green);
  }
  .bad {
    color: var(--red);
  }
  .off {
    color: var(--fg-faint);
  }
</style>
