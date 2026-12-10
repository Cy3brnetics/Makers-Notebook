<script lang="ts">
  import { answerCaps, capsPrompt } from "../notebook.svelte";

  // Asks once per device before a note's cells may use what it declares.
  // Changing the note's `caps:` asks again.
  const current = $derived(capsPrompt.queue[0]);
  const refused = $derived(current?.caps.some((c) => c.refused) ?? false);

  function onKey(e: KeyboardEvent): void {
    if (e.key === "Escape") answerCaps(false);
  }
</script>

{#if current}
  <div class="scrim" role="presentation">
    <div class="box" role="alertdialog" aria-label="Notebook capabilities" tabindex="-1" onkeydown={onKey}>
      <h3>Allow this note's cells to…</h3>
      <p class="small mono">{current.note}</p>
      <ul>
        {#each current.caps as c (c.cap)}
          <li class:refused={c.refused}><span class="mono">{c.cap}</span> — {c.meaning}{c.refused ? " (can't be granted)" : ""}</li>
        {/each}
      </ul>
      <p class="small">
        Python and shell cells run in a sandbox that sees only what is granted here. JavaScript and Lua cells never get file or network access.
        {#if current.caps.some((c) => c.cap === "fs.write")}<br /><strong>fs.write</strong> can change any project file, including build scripts that run later; <span class="mono">.maker/</span> and version-control folders stay read-only.{/if}
      </p>
      <p class="small">This is remembered on this device until the note's capabilities change.</p>
      <div class="row end">
        <!-- svelte-ignore a11y_autofocus -->
        <button class="ghost" autofocus onclick={() => answerCaps(false)}>Don't allow</button>
        <button class="primary" disabled={refused} onclick={() => answerCaps(true)}>Allow</button>
      </div>
    </div>
  </div>
{/if}

<style>
  .scrim {
    position: fixed;
    inset: 0;
    background: rgba(0, 0, 0, 0.6);
    display: flex;
    justify-content: center;
    align-items: flex-start;
    padding-top: 14vh;
    z-index: 70;
  }
  .box {
    width: min(500px, 92vw);
    display: flex;
    flex-direction: column;
    gap: 8px;
    padding: 14px 16px;
    background: var(--panel);
    border: 1px solid var(--border-strong);
    border-radius: 10px;
    box-shadow: 0 20px 60px rgba(0, 0, 0, 0.6);
  }
  h3 {
    margin: 0;
    color: var(--amber);
    font-size: 14px;
  }
  .small {
    font-size: 12px;
    margin: 0;
    color: var(--fg-dim);
  }
  ul {
    margin: 0;
    padding-left: 18px;
    font-size: 13px;
  }
  li.refused {
    color: var(--red, #e66);
  }
  .row {
    display: flex;
    gap: 8px;
  }
  .end {
    justify-content: flex-end;
  }
</style>
