<script lang="ts">
  import { api } from "../api";
  import { errorText, toast } from "../state.svelte";
  import { looksLikeRecoveryKey, passphraseProblem } from "../secure";
  import { refreshSecure, secure } from "../secure.svelte";

  const req = $derived(secure.prompt);
  const scope = $derived(req?.scope ?? "notes");
  const configured = $derived(scope === "notes" ? secure.notes.configured : secure.vault.configured);
  const label = $derived(scope === "notes" ? "encrypted notes" : "Response Vault");

  let pass = $state("");
  let confirmPass = $state("");
  let useRecovery = $state(false);
  let busy = $state(false);
  let error = $state<string | null>(null);
  // After setup: the recovery key, shown once.
  let recovery = $state<string | null>(null);
  let saved = $state(false);

  const problem = $derived(configured ? null : passphraseProblem(pass, confirmPass));

  function finish(ok: boolean): void {
    const r = secure.prompt;
    pass = confirmPass = "";
    recovery = null;
    saved = false;
    error = null;
    useRecovery = false;
    secure.prompt = null;
    r?.resolve(ok);
  }

  async function submit(): Promise<void> {
    if (busy || !req) return;
    error = null;
    busy = true;
    try {
      if (!configured) {
        if (problem) {
          error = problem;
          return;
        }
        recovery = await api.secureSetup(scope, pass);
        pass = confirmPass = "";
        await refreshSecure();
      } else {
        if (useRecovery && !looksLikeRecoveryKey(pass)) {
          error = "A recovery key is 32 letters and digits, e.g. ABCD-EFGH-…";
          return;
        }
        await api.secureUnlock(scope, pass, useRecovery);
        await refreshSecure();
        finish(true);
      }
    } catch (e) {
      error = errorText(e);
    } finally {
      busy = false;
    }
  }

  async function copyKey(): Promise<void> {
    if (!recovery) return;
    await navigator.clipboard.writeText(recovery).catch(() => undefined);
    toast("Recovery key copied. Paste it somewhere safe, then clear the clipboard.", "info", 5000);
  }

  function onKey(e: KeyboardEvent): void {
    if (e.key === "Escape" && !recovery) finish(false);
    else if (e.key === "Enter" && !recovery) void submit();
  }
</script>

<div class="scrim" role="presentation">
  <div class="box" role="dialog" aria-label="Passphrase" tabindex="-1" onkeydown={onKey}>
    {#if recovery}
      <h3>Save your recovery key</h3>
      <p class="small">
        This is the only time it is shown. If you lose <strong>both</strong> the passphrase and this key, the {label} cannot be
        recovered by anyone. That is by design.
      </p>
      <div class="key mono">{recovery}</div>
      <div class="row">
        <button onclick={copyKey}>Copy</button>
        <button onclick={() => window.print()}>Print</button>
      </div>
      <label class="check"><input type="checkbox" bind:checked={saved} /> I have stored the recovery key safely</label>
      <div class="row end">
        <button class="primary" disabled={!saved} onclick={() => finish(true)}>Continue</button>
      </div>
    {:else if !configured}
      <h3>Set up {label}</h3>
      <p class="small">
        Choose a passphrase. A recovery key will be generated next. <strong>If you lose both, the data is unrecoverable by design.</strong>
        Locks after {secure.idleMinutes} min idle. Protects data at rest and when locked, not against malware running as you while unlocked.
      </p>
      <!-- svelte-ignore a11y_autofocus -->
      <input type="password" placeholder="Passphrase" bind:value={pass} autocomplete="new-password" autofocus />
      <input type="password" placeholder="Repeat passphrase" bind:value={confirmPass} autocomplete="new-password" />
      {#if error ?? (pass ? problem : null)}<div class="err small">{error ?? problem}</div>{/if}
      <div class="row end">
        <button class="ghost" onclick={() => finish(false)}>Cancel</button>
        <button class="primary" disabled={busy || !!problem} onclick={submit}>{busy ? "Deriving key…" : "Create"}</button>
      </div>
    {:else}
      <h3>Unlock {label}</h3>
      <!-- svelte-ignore a11y_autofocus -->
      <input type="password" placeholder={useRecovery ? "Recovery key" : "Passphrase"} bind:value={pass} autocomplete="current-password" autofocus />
      {#if error}<div class="err small">{error}</div>{/if}
      <label class="check"><input type="checkbox" bind:checked={useRecovery} /> Use recovery key instead</label>
      <div class="row end">
        <button class="ghost" onclick={() => finish(false)}>Cancel</button>
        <button class="primary" disabled={busy || !pass} onclick={submit}>{busy ? "Unlocking…" : "Unlock"}</button>
      </div>
    {/if}
  </div>
</div>

<style>
  .scrim {
    position: fixed;
    inset: 0;
    background: rgba(0, 0, 0, 0.6);
    display: flex;
    justify-content: center;
    align-items: flex-start;
    padding-top: 14vh;
    z-index: 60;
  }
  .box {
    width: min(460px, 92vw);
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
  .err {
    color: var(--red, #ff6b6b);
  }
  .key {
    font-size: 16px;
    letter-spacing: 0.06em;
    padding: 10px;
    border: 1px dashed var(--amber);
    border-radius: 6px;
    user-select: all;
    text-align: center;
    word-break: break-all;
  }
  .row {
    display: flex;
    gap: 8px;
  }
  .end {
    justify-content: flex-end;
  }
  .check {
    display: flex;
    align-items: center;
    gap: 6px;
    font-size: 12px;
  }
</style>
