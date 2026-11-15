<script lang="ts">
  import { backend, passkeyLogin, serverJson } from "../../web/backend";

  // Sign-in for the browser version on a server: password, passkey, or the
  // configured OIDC provider. First run: the setup code from the server log
  // creates the admin account.
  const h = backend.health!;
  let name = $state("");
  let password = $state("");
  let code = $state("");
  let error = $state<string | null>(null);
  let busy = $state(false);
  const setup = h.setup_needed;

  async function run(f: () => Promise<unknown>): Promise<void> {
    if (busy) return;
    busy = true;
    error = null;
    try {
      await f();
      location.reload();
    } catch (e) {
      error = String(e);
      busy = false;
    }
  }

  const submit = (e: SubmitEvent) => {
    e.preventDefault();
    void run(() => (setup ? serverJson("POST", "/api/setup", { code, name, password }) : serverJson("POST", "/api/login", { name, password })));
  };
  const passkey = () => run(() => passkeyLogin(name.trim()));
</script>

<main class="login">
  <form class="box" onsubmit={submit} aria-label={setup ? "Create the admin account" : "Sign in"}>
    <img src="/icon.svg" alt="" width="40" height="40" />
    <h1>Maker's Notebook</h1>
    {#if setup}
      <p class="faint">First run. Enter the setup code printed in the server log, then choose the admin account's name and password.</p>
      <label>Setup code <input class="mono" bind:value={code} autocomplete="one-time-code" required aria-label="Setup code" /></label>
    {:else}
      <p class="faint">Sign in to this server.</p>
    {/if}
    <label>User name <input bind:value={name} autocomplete="username" required aria-label="User name" /></label>
    <label>Password <input type="password" bind:value={password} autocomplete={setup ? "new-password" : "current-password"} minlength={setup ? 8 : undefined} required={setup} aria-label="Password" /></label>
    {#if error}<p class="err" role="alert">{error}</p>{/if}
    <button class="primary" type="submit" disabled={busy}>{setup ? "Create admin account" : "Sign in"}</button>
    {#if !setup}
      {#if h.auth.passkey}<button type="button" onclick={passkey} disabled={busy || !name.trim()}>Sign in with a passkey</button>{/if}
      {#if h.auth.oidc}<a class="button" href="/api/oidc/start">Sign in with single sign-on</a>{/if}
    {/if}
    {#if location.protocol === "http:" && !["localhost", "127.0.0.1"].includes(location.hostname)}
      <p class="warn">This connection is not encrypted. Ask whoever runs the server to put HTTPS in front of it.</p>
    {/if}
  </form>
</main>

<style>
  .login {
    display: grid;
    place-items: center;
    min-height: 100vh;
  }
  .box {
    display: flex;
    flex-direction: column;
    gap: 10px;
    width: min(360px, 92vw);
    padding: 24px;
    border: 1px solid var(--border);
    border-radius: 10px;
    background: var(--panel);
  }
  h1 {
    margin: 0;
    font-size: 18px;
  }
  label {
    display: flex;
    flex-direction: column;
    gap: 4px;
    font-size: 12px;
  }
  .err {
    color: var(--red);
    margin: 0;
  }
  .warn {
    color: var(--amber);
    font-size: 11px;
    margin: 0;
  }
  a.button {
    text-align: center;
    padding: 6px 10px;
    border: 1px solid var(--border);
    border-radius: 6px;
    color: inherit;
    text-decoration: none;
  }
</style>
