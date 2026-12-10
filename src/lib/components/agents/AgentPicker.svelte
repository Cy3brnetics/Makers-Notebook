<script lang="ts">
  // Unified agent/model picker for the chat header: built-in models grouped
  // Local / Cluster / API, then the agent CLIs. Shows cost class and where
  // the data goes. Entries come from agentsApi.picker().
  import { COST_BADGE, COST_LABEL, CLASS_LABEL, flatPicker, groupPicker, stepUsable, agentLabel } from "../../agents/picker";
  import type { AgentRef, PickerEntry } from "../../agents/types";

  let { entries, value = null, onchange, disabled = false }: { entries: PickerEntry[]; value?: AgentRef | null; onchange: (agent: AgentRef) => void; disabled?: boolean } = $props();

  let open = $state(false);
  let filter = $state("");
  let active = $state(-1);
  let input: HTMLInputElement | undefined = $state();

  const sections = $derived(groupPicker(entries, filter));
  const flat = $derived(flatPicker(sections));
  const current = $derived(entries.find((e) => e.agent === value) ?? null);

  function toggle(): void {
    if (disabled) return;
    open = !open;
    if (open) {
      filter = "";
      active = flat.findIndex((e) => e.agent === value);
      queueMicrotask(() => input?.focus());
    }
  }

  function choose(e: PickerEntry): void {
    if (!e.usable) return;
    onchange(e.agent);
    open = false;
  }

  function onKey(e: KeyboardEvent): void {
    if (e.key === "Escape") {
      open = false;
      e.preventDefault();
    } else if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      const next = stepUsable(flat, active < 0 ? (e.key === "ArrowDown" ? -1 : 0) : active, e.key === "ArrowDown" ? 1 : -1);
      if (next >= 0) active = next;
      e.preventDefault();
    } else if (e.key === "Enter") {
      const pick = flat[active] ?? flat.find((x) => x.usable);
      if (pick) choose(pick);
      e.preventDefault();
    }
  }
</script>

<div class="picker">
  <button class="ghost trigger" onclick={toggle} {disabled} aria-haspopup="listbox" aria-expanded={open} title={current ? `${current.label}: ${COST_LABEL[current.cost]}, ${CLASS_LABEL[current.class]}` : "Pick an agent or model"}>
    {#if current}
      <span class="badge cls-{current.class}">{current.class}</span>
      <span class="lbl">{current.label}</span>
    {:else}
      <span class="lbl">{value ? agentLabel(value) : "Pick a model"}</span>
    {/if}
    <span class="caret" aria-hidden="true">▾</span>
  </button>
  {#if open}
    <!-- svelte-ignore a11y_no_static_element_interactions -->
    <div class="pop" onkeydown={onKey}>
      <input bind:this={input} bind:value={filter} placeholder="Filter models and agents" aria-label="Filter" />
      <div class="list" role="listbox">
        {#each sections as s (s.group)}
          <div class="group">{s.label}</div>
          {#each s.entries as e (e.agent)}
            {@const idx = flat.indexOf(e)}
            <button
              class="item"
              class:active={idx === active}
              class:selected={e.agent === value}
              disabled={!e.usable}
              role="option"
              aria-selected={e.agent === value}
              title={e.problem ?? `${COST_LABEL[e.cost]} · ${CLASS_LABEL[e.class]}${e.acts ? " · edits files and runs commands" : ""}`}
              onclick={() => choose(e)}
              onmouseenter={() => (active = idx)}
            >
              <span class="lbl">{e.label}</span>
              {#if e.acts}<span class="tag">agent</span>{/if}
              <span class="spacer"></span>
              <span class="badge cost">{COST_BADGE[e.cost]}</span>
              <span class="badge cls-{e.class}">{e.class}</span>
            </button>
            {#if e.problem}<div class="problem faint">{e.problem}</div>{/if}
          {/each}
        {:else}
          <div class="faint empty">Nothing matches.</div>
        {/each}
      </div>
    </div>
  {/if}
</div>

<style>
  .picker {
    position: relative;
    display: inline-block;
  }
  .trigger {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    max-width: 260px;
  }
  .lbl {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .caret {
    opacity: 0.6;
  }
  .pop {
    position: absolute;
    z-index: 30;
    top: calc(100% + 4px);
    left: 0;
    width: 320px;
    background: var(--panel);
    border: 1px solid var(--border-strong);
    border-radius: var(--radius);
    box-shadow: var(--shadow);
    padding: 6px;
  }
  .pop input {
    width: 100%;
    box-sizing: border-box;
    margin-bottom: 6px;
  }
  .list {
    max-height: 340px;
    overflow: auto;
  }
  .group {
    font-size: 11px;
    text-transform: uppercase;
    letter-spacing: 0.05em;
    color: var(--fg-faint);
    padding: 6px 4px 2px;
  }
  .item {
    display: flex;
    align-items: center;
    gap: 6px;
    width: 100%;
    text-align: left;
    background: none;
    border: 0;
    padding: 4px 6px;
    border-radius: var(--radius);
    color: inherit;
  }
  .item.active {
    background: var(--hover);
  }
  .item.selected .lbl {
    font-weight: 600;
  }
  .item:disabled {
    opacity: 0.5;
  }
  .spacer {
    flex: 1;
  }
  .badge,
  .tag {
    font-size: 10px;
    padding: 0 4px;
    border-radius: 3px;
    border: 1px solid var(--border);
    color: var(--fg-dim);
    white-space: nowrap;
  }
  .cls-local {
    color: var(--green);
  }
  .cls-cluster {
    color: var(--cyan);
  }
  .cls-cloud {
    color: var(--amber);
  }
  .problem {
    font-size: 11px;
    padding: 0 6px 4px 12px;
  }
  .empty {
    padding: 8px;
  }
</style>
