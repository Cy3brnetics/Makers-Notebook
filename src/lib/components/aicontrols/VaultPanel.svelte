<script lang="ts">
  import { onMount } from "svelte";
  import { api } from "../../api";
  import { changePassphraseProblem, IDLE_CHOICES, purgeDaysProblem } from "../../secure";
  import { panicLock, promptSecure, refreshSecure, secure, setIdleMinutes, type Scope } from "../../secure.svelte";
  import { errorText, toast } from "../../state.svelte";

  // Encrypted notes and the Response Vault (saved AI threads): status,
  // passphrase change, retention purge and the idle lock.
  const SCOPES: { id: Scope; label: string }[] = [
    { id: "vault", label: "Response Vault" },
    { id: "notes", label: "Encrypted notes" },
  ];

  let changing = $state<Scope | null>(null);
  let oldPass = $state("");
  let newPass = $state("");
  let confirmPass = $state("");
  let busy = $state(false);
  let error = $state<string | null>(null);
  let days = $state(90);

  const changeProblem = $derived(changePassphraseProblem(oldPass, newPass, confirmPass));
  const daysProblem = $derived(purgeDaysProblem(days));

  function startChange(s: Scope): void {
    changing = s;
    oldPass = newPass = confirmPass = "";
    error = null;
  }

  async function changePass(): Promise<void> {
    if (!changing || changeProblem || busy) return;
    busy = true;
    error = null;
    try {
      await api.secureChangePassphrase(changing, oldPass, newPass);
      toast("Passphrase changed. Your recovery key still works.", "ok");
      changing = null;
    } catch (e) {
      error = errorText(e);
    } finally {
      oldPass = newPass = confirmPass = "";
      busy = false;
    }
  }

  async function purge(): Promise<void> {
    if (daysProblem) return;
    if (!confirm(`Permanently delete saved AI threads and responses older than ${days} days? Stored API keys are kept. This cannot be undone.`)) return;
    try {
      const n = await api.vaultPurge(days);
      toast(`Deleted ${n} old entr${n === 1 ? "y" : "ies"}.`, "ok");
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  async function setIdle(m: number): Promise<void> {
    await setIdleMinutes(m).catch((e) => toast(errorText(e), "error"));
  }

  onMount(() => void refreshSecure());
</script>

{#if import.meta.env.MN_WEB}
  <div class="notice">Encrypted notes and the Response Vault are not available in the browser version: use the desktop app.</div>
{/if}

<section class="group">
  <div class="head">
    <h4>Vaults</h4>
    <span class="spacer"></span>
    <button class="ghost" disabled={!secure.notes.unlocked && !secure.vault.unlocked} onclick={() => void panicLock()}>Lock everything</button>
  </div>
  <table>
    <tbody>
      {#each SCOPES as s (s.id)}
        {@const st = secure[s.id]}
        <tr>
          <td>{s.label}</td>
          <td class="small">{!st.configured ? "not set up" : st.unlocked ? "unlocked" : "locked"}</td>
          <td class="end">
            {#if !st.configured || !st.unlocked}<button class="ghost" onclick={() => void promptSecure(s.id)}>{st.configured ? "Unlock" : "Set up"}</button>{/if}
            {#if st.configured}<button class="ghost" onclick={() => startChange(s.id)}>Change passphrase…</button>{/if}
          </td>
        </tr>
      {/each}
    </tbody>
  </table>

  {#if changing}
    <div class="box">
      <b>Change passphrase: {SCOPES.find((s) => s.id === changing)?.label}</b>
      <input type="password" placeholder="Current passphrase" bind:value={oldPass} autocomplete="current-password" />
      <input type="password" placeholder="New passphrase" bind:value={newPass} autocomplete="new-password" />
      <input type="password" placeholder="Repeat new passphrase" bind:value={confirmPass} autocomplete="new-password" />
      {#if error ?? (newPass || oldPass ? changeProblem : null)}<div class="err small">{error ?? changeProblem}</div>{/if}
      <div class="row end">
        <button class="ghost" onclick={() => (changing = null)}>Cancel</button>
        <button class="primary" disabled={busy || !!changeProblem} onclick={changePass}>{busy ? "Deriving key…" : "Change"}</button>
      </div>
    </div>
  {/if}
</section>

<section class="group">
  <div class="head"><h4>Retention</h4></div>
  <p class="faint small">Delete Response Vault entries (saved threads and responses) older than a number of days. Works while locked. API keys stored in the vault are never deleted.</p>
  <div class="row">
    <label class="small">Older than <input type="number" min="1" step="1" bind:value={days} class="days" /> days</label>
    <button disabled={!secure.vault.configured || !!daysProblem} onclick={purge}>Purge old entries…</button>
  </div>
  {#if daysProblem}<div class="err small">{daysProblem}</div>{/if}
</section>

<section class="group">
  <div class="head"><h4>Idle lock</h4></div>
  <div class="row">
    <label class="small">
      Lock after
      <select value={secure.idleMinutes} onchange={(e) => void setIdle(Number(e.currentTarget.value))}>
        {#each IDLE_CHOICES as m (m)}<option value={m}>{m} min</option>{/each}
        {#if !IDLE_CHOICES.includes(secure.idleMinutes)}<option value={secure.idleMinutes}>{secure.idleMinutes} min</option>{/if}
      </select>
      without activity
    </label>
  </div>
</section>

<style>
  .group {
    margin-bottom: 14px;
  }
  h4 {
    margin: 0;
    font-size: 13px;
  }
  .head {
    display: flex;
    align-items: center;
    gap: 8px;
    margin-bottom: 4px;
  }
  .spacer {
    flex: 1;
  }
  .small {
    font-size: 11px;
  }
  p {
    margin: 0 0 6px;
  }
  table {
    width: 100%;
    border-collapse: collapse;
    font-size: 12px;
  }
  td {
    padding: 4px;
    border-bottom: 1px solid var(--border);
  }
  td.end {
    text-align: right;
  }
  .box {
    display: flex;
    flex-direction: column;
    gap: 6px;
    max-width: 360px;
    margin-top: 8px;
    padding: 8px 10px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--panel);
  }
  .row {
    display: flex;
    gap: 6px;
    align-items: center;
    flex-wrap: wrap;
  }
  .row.end {
    justify-content: flex-end;
  }
  .days {
    width: 64px;
  }
  .err {
    color: var(--err-fg, var(--red));
  }
</style>
