<script lang="ts">
  // The `@` autocomplete for the chat input. The host passes the input's text
  // and caret and forwards keydown to `handleKey` (bind:this); a choice comes
  // back through `onpick` with the new text and caret.
  import { activeMention, applyMention, DEFAULT_VOCABULARY, mentionItems } from "../../agents/mentions";
  import type { MentionName } from "../../agents/types";

  let {
    text,
    caret,
    vocabulary = DEFAULT_VOCABULARY,
    onpick,
  }: { text: string; caret: number; vocabulary?: MentionName[]; onpick: (next: { text: string; caret: number }) => void } = $props();

  let index = $state(0);
  let dismissedAt = $state(-1);

  const active = $derived(activeMention(text, caret));
  const items = $derived(active ? mentionItems(active.query, vocabulary) : []);
  const open = $derived(!!active && items.length > 0 && dismissedAt !== active.start);

  $effect(() => {
    void active?.query;
    index = 0;
  });

  function pick(item: MentionName): void {
    if (!active) return;
    onpick(applyMention(text, active, caret, item));
  }

  /** Call from the input's keydown; true when the menu used the key. */
  export function handleKey(e: KeyboardEvent): boolean {
    if (!open || !active) return false;
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      index = (index + (e.key === "ArrowDown" ? 1 : items.length - 1)) % items.length;
    } else if (e.key === "Enter" || e.key === "Tab") {
      pick(items[index]);
    } else if (e.key === "Escape") {
      dismissedAt = active.start;
    } else {
      return false;
    }
    e.preventDefault();
    return true;
  }
</script>

{#if open}
  <div class="menu" role="listbox" aria-label="Mention an agent or role">
    {#each items as item, i (item.name)}
      <button class="row" class:active={i === index} role="option" aria-selected={i === index} onmousedown={(e) => (e.preventDefault(), pick(item))} onmouseenter={() => (index = i)}>
        <span class="mono">@{item.name}</span>
        <span class="faint">{item.label}</span>
        <span class="spacer"></span>
        <span class="kind">{item.target.type === "role" ? "role" : item.target.value.startsWith("model:") ? "model" : "agent"}</span>
      </button>
    {/each}
  </div>
{/if}

<style>
  .menu {
    position: absolute;
    bottom: calc(100% + 4px);
    left: 0;
    z-index: 30;
    min-width: 260px;
    background: var(--panel);
    border: 1px solid var(--border-strong);
    border-radius: var(--radius);
    box-shadow: var(--shadow);
    padding: 4px;
  }
  .row {
    display: flex;
    gap: 8px;
    align-items: center;
    width: 100%;
    background: none;
    border: 0;
    color: inherit;
    text-align: left;
    padding: 3px 6px;
    border-radius: var(--radius);
  }
  .row.active {
    background: var(--hover);
  }
  .spacer {
    flex: 1;
  }
  .kind {
    font-size: 10px;
    color: var(--fg-faint);
  }
</style>
