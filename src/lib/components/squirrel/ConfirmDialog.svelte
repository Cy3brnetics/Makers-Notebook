<script lang="ts">
  // Confirmation for destructive actions. Remove/kill/down/volume and
  // network removal require typing the exact name; the hub checks it again
  // before it hands out a single-use token.
  import { squirrel } from "../../squirrel/store.svelte";
  import { typedMatches } from "../../squirrel/confirm";

  let typed = $state("");
  let option = $state(false);
  let error = $state("");
  let busy = $state(false);
  let input: HTMLInputElement | undefined = $state();
  let okBtn: HTMLButtonElement | undefined = $state();

  const p = $derived(squirrel.pending);
  const ready = $derived(!!p && (!p.typing || typedMatches(typed, p.target)));

  $effect(() => {
    if (p) {
      typed = "";
      option = false;
      error = "";
      queueMicrotask(() => (p.typing ? input?.focus() : okBtn?.focus()));
    }
  });

  async function ok(): Promise<void> {
    if (!ready || busy) return;
    busy = true;
    error = (await squirrel.answer(typed, option)) ?? "";
    busy = false;
  }

  function cancel(): void {
    void squirrel.answer(null, false);
  }
</script>

{#if p}
  <div class="backdrop" role="presentation" onclick={cancel}>
    <div class="box" role="alertdialog" aria-modal="true" aria-labelledby="sq-confirm-title" tabindex="-1" onclick={(e) => e.stopPropagation()} onkeydown={(e) => e.key === "Escape" && cancel()}>
      <h3 id="sq-confirm-title">{p.title}</h3>
      {#if p.detail}<p class="detail">{p.detail}</p>{/if}
      <p class="faint small">Host: <span class="mono">{p.host}</span></p>
      {#if p.option}
        <label class="opt"><input type="checkbox" bind:checked={option} /> {p.option}</label>
      {/if}
      {#if p.typing}
        <label class="field-col">
          <span>Type <strong class="mono">{p.target}</strong> to confirm</span>
          <input bind:this={input} type="text" class="mono" bind:value={typed} autocomplete="off" spellcheck="false" onkeydown={(e) => e.key === "Enter" && ok()} />
        </label>
      {/if}
      {#if error}<p class="err small">{error}</p>{/if}
      <div class="row">
        <span class="spacer"></span>
        <button class="ghost" onclick={cancel}>Cancel</button>
        <button bind:this={okBtn} class="warn" disabled={!ready || busy} onclick={ok}>Confirm</button>
      </div>
    </div>
  </div>
{/if}

<style>
  .backdrop {
    position: fixed;
    inset: 0;
    background: rgb(0 0 0 / 0.45);
    display: grid;
    place-items: center;
    z-index: 70;
  }
  .box {
    width: min(440px, 92vw);
    background: var(--panel);
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-lg);
    box-shadow: var(--shadow);
    padding: 16px 18px;
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  h3 {
    margin: 0;
    font-size: 14px;
    font-family: var(--head-font);
  }
  .detail {
    margin: 0;
    color: var(--fg-dim);
  }
  .small {
    font-size: 11px;
    margin: 0;
  }
  .field-col {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .opt {
    display: flex;
    gap: 6px;
    align-items: center;
  }
  .err {
    color: var(--err-fg);
  }
  .row {
    display: flex;
    gap: 6px;
  }
  .spacer {
    flex: 1;
  }
</style>
