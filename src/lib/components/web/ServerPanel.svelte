<script lang="ts">
  import { backend, passkeyRegister, serverJson } from "../../web/backend";
  import { errorText, toast } from "../../state.svelte";

  // Account and server administration for the browser version: sign out,
  // passkeys, device tokens for desktop sync, and (admins) users.
  let { onclose }: { onclose: () => void } = $props();
  const me = backend.me!;
  type Tok = { id: string; user: string; device: string; created: number };
  type U = { name: string; role: string; password: boolean; passkeys: number; oidc: boolean };
  let tokens = $state<Tok[]>([]);
  let users = $state<U[]>([]);
  let device = $state("");
  let fresh = $state<string | null>(null);
  let nu = $state({ name: "", role: "maker", password: "" });
  let passkeys = $state(me.passkeys);

  async function load(): Promise<void> {
    tokens = await serverJson<Tok[]>("GET", "/api/tokens").catch(() => []);
    if (me.role === "admin") users = await serverJson<U[]>("GET", "/api/users").catch(() => []);
  }
  void load();

  async function g(f: () => Promise<unknown>): Promise<void> {
    try {
      await f();
      await load();
    } catch (e) {
      toast(errorText(e), "error", 8000);
    }
  }
  const newToken = () => g(async () => (fresh = (await serverJson<{ token: string }>("POST", "/api/tokens", { device: device.trim() })).token));
  const addPasskey = () => g(async () => {
    passkeys = await passkeyRegister();
    toast("Passkey added. You can sign in with it next time.", "ok");
  });
  const addUser = () => g(async () => {
    await serverJson("POST", "/api/users", { name: nu.name.trim(), role: nu.role, password: nu.password || null });
    nu = { name: "", role: "maker", password: "" };
  });
  async function signOut(): Promise<void> {
    await serverJson("POST", "/api/logout").catch(() => undefined);
    location.reload();
  }
</script>

<svelte:window onkeydown={(e) => e.key === "Escape" && onclose()} />
<div class="overlay" role="presentation" onclick={(e) => e.target === e.currentTarget && onclose()}>
  <div class="panel" role="dialog" aria-label="Server account" tabindex="-1">
    <header><strong>{me.name}</strong> <span class="faint">({me.role})</span><span class="spacer"></span><button class="ghost" onclick={signOut}>Sign out</button><button class="ghost" onclick={onclose} aria-label="Close">✕</button></header>

    <h4>Passkeys</h4>
    <p class="faint small">{passkeys ? `${passkeys} registered.` : "None yet."} A passkey signs you in with your fingerprint, face or device PIN instead of the password.</p>
    <button onclick={addPasskey}>Add a passkey</button>

    <h4>Device tokens</h4>
    <p class="faint small">The desktop app syncs a project with this server using a token (Settings → Sync). Each token is shown once.</p>
    <div class="row"><input placeholder="laptop" bind:value={device} aria-label="Device name" /><button onclick={newToken} disabled={!device.trim() || me.role === "guest"}>Create token</button></div>
    {#if fresh}<p class="mono token" data-token>{fresh}</p>{/if}
    <ul>{#each tokens as t (t.id)}<li><span>{t.device}</span> <span class="faint small">{t.user} · {new Date(t.created * 1000).toLocaleDateString()}</span> <button class="ghost tiny" onclick={() => g(() => serverJson("DELETE", `/api/tokens/${t.id}`))}>Revoke</button></li>{/each}</ul>

    {#if me.role === "admin"}
      <h4>Users</h4>
      <ul>
        {#each users as u (u.name)}
          <li>
            <span>{u.name}</span>
            <select value={u.role} onchange={(e) => g(() => serverJson("POST", `/api/users/${encodeURIComponent(u.name)}/role`, { role: e.currentTarget.value }))} aria-label="Role of {u.name}">
              <option value="admin">Admin</option><option value="maker">Maker</option><option value="guest">Guest</option>
            </select>
            <span class="faint small">{[u.password && "password", u.passkeys && `${u.passkeys} passkey`, u.oidc && "SSO"].filter(Boolean).join(", ")}</span>
            {#if u.name !== me.name}<button class="ghost tiny" onclick={() => confirm(`Delete ${u.name}?`) && g(() => serverJson("DELETE", `/api/users/${encodeURIComponent(u.name)}`))}>Delete</button>{/if}
          </li>
        {/each}
      </ul>
      <div class="row">
        <input placeholder="name" bind:value={nu.name} aria-label="New user name" />
        <select bind:value={nu.role} aria-label="New user role"><option value="maker">Maker</option><option value="guest">Guest</option><option value="admin">Admin</option></select>
        <input type="password" placeholder="password (8+)" bind:value={nu.password} aria-label="New user password" />
        <button onclick={addUser} disabled={!nu.name.trim()}>Add user</button>
      </div>
      <p class="faint small">Admin: everything, including writing to serial ports. Maker: edit files, sync, monitor serial ports. Guest: read only.</p>
    {/if}
  </div>
</div>

<style>
  .overlay {
    position: fixed;
    inset: 0;
    background: rgb(0 0 0 / 0.45);
    display: grid;
    place-items: center;
    z-index: 50;
  }
  .panel {
    width: min(560px, 94vw);
    max-height: 86vh;
    overflow: auto;
    background: var(--panel);
    border: 1px solid var(--border);
    border-radius: 10px;
    padding: 14px 18px;
  }
  header {
    display: flex;
    gap: 6px;
    align-items: center;
  }
  .spacer {
    flex: 1;
  }
  h4 {
    margin: 14px 0 6px;
    font-size: 11px;
    text-transform: uppercase;
    letter-spacing: 0.05em;
  }
  .row {
    display: flex;
    gap: 6px;
    flex-wrap: wrap;
  }
  .small {
    font-size: 11px;
  }
  ul {
    list-style: none;
    padding: 0;
    margin: 6px 0;
  }
  li {
    display: flex;
    gap: 8px;
    align-items: center;
    padding: 2px 0;
  }
  .token {
    user-select: all;
    word-break: break-all;
    background: var(--panel-2);
    padding: 6px;
    border-radius: 4px;
  }
  button.tiny {
    min-height: 0;
    padding: 0 6px;
  }
</style>
