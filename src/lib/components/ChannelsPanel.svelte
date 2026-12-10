<script lang="ts">
  import { invoke } from "@tauri-apps/api/core";
  import { onDestroy, onMount } from "svelte";
  import { errorText, toast } from "../state.svelte";

  // Settings → Phone (docs/integration.md §33). The bot token goes into the
  // key vault; this panel never shows it again.
  type Allowed = { id: string; name: string; paired_at_ms: number };
  type ChEvent = { at_ms: number; channel: string; dir: string; sender: string | null; text: string };
  type Telegram = {
    running?: boolean;
    busy?: boolean;
    paired?: Allowed[];
    code?: string | null;
    code_expires_ms?: number | null;
    voice_notes?: boolean;
    last_error?: string | null;
    events?: ChEvent[];
  };
  type Security = "tls" | "start_tls" | "plain";
  type EmailConfig = { enabled: boolean; host: string; port: number; security: Security; username: string; from: string; to: string; to_self: boolean; every_hours: number };
  type EmailView = { running?: boolean; waiting_lines?: number; last_sent_ms?: number | null; awaiting_approval?: boolean; last_error?: string | null; sent?: number };
  type Matrix = { config: { enabled: boolean; homeserver: string; room: string; start_without_app: boolean }; has_token: boolean | null; view: Telegram | null };
  type Signal = { config: { enabled: boolean; account: string; start_without_app: boolean }; installed: boolean; install_hint: string; view: Telegram | null };
  type Email = { config: EmailConfig; start_without_app: boolean; has_password: boolean | null; view: EmailView | null };
  type Status = {
    service: boolean;
    has_token: boolean | null;
    vault_unlocked: boolean;
    start_without_app: boolean;
    chat_model: string;
    telegram: Telegram | null;
    matrix?: Matrix;
    signal?: Signal;
    email?: Email;
  };

  let st = $state<Status | null>(null);
  let token = $state("");
  let model = $state("");
  let busy = $state(false);
  let now = $state(Date.now());
  let timer: ReturnType<typeof setInterval> | undefined;

  const tg = $derived(st?.telegram ?? null);

  // Matrix, Signal and the email digest. Drafts are filled from the saved settings once.
  let mx = $state({ homeserver: "", room: "", token: "", start_without_app: false });
  let sg = $state({ account: "", start_without_app: false });
  let em = $state<EmailConfig & { password: string; start_without_app: boolean }>({ enabled: false, host: "", port: 465, security: "tls", username: "", from: "", to: "", to_self: true, every_hours: 24, password: "", start_without_app: false });
  let drafted = false;
  function fillDrafts(s: Status): void {
    if (drafted) return;
    drafted = true;
    if (s.matrix) mx = { ...mx, homeserver: s.matrix.config.homeserver, room: s.matrix.config.room, start_without_app: s.matrix.config.start_without_app };
    if (s.signal) sg = { account: s.signal.config.account, start_without_app: s.signal.config.start_without_app };
    if (s.email) em = { ...s.email.config, password: "", start_without_app: s.email.start_without_app };
  }
  type SetResult = { message?: string | null; status: Status };
  const after = (r: SetResult, ok: string) => {
    st = r.status;
    toast(r.message || ok, r.message ? "info" : "ok", 8000);
  };
  const saveMatrix = () =>
    guard(async () => {
      const r = await invoke<SetResult>("channels_matrix_set", { homeserver: mx.homeserver, room: mx.room, token: mx.token.trim() || null, startWithoutApp: mx.start_without_app });
      mx.token = "";
      after(r, "Matrix started.");
    });
  const saveSignal = () => guard(async () => after(await invoke<SetResult>("channels_signal_set", { account: sg.account, startWithoutApp: sg.start_without_app }), "Signal started."));
  const saveEmail = () =>
    guard(async () => {
      const { password, start_without_app, ...config } = em;
      const r = await invoke<SetResult>("channels_email_set", { config: { ...config, port: Number(config.port), every_hours: Number(config.every_hours) }, password: password || null, startWithoutApp: start_without_app });
      em.password = "";
      after(r, "Email digest on.");
    });
  const sendDigest = () =>
    guard(async () => {
      const r = await invoke<{ message?: string }>("channels_email_send_now");
      toast(r.message ?? "Done.", "info", 8000);
      await refresh();
    });
  const channelOff = (channel: string) => guard(async () => void (st = await invoke<Status>("channels_channel_off", { channel })));
  const pairOn = (channel: string) =>
    guard(async () => {
      await invoke("channels_pair_code", { channel });
      await refresh();
    });
  const unpairOn = (channel: string, id: string) =>
    guard(async () => {
      await invoke("channels_unpair", { id, channel });
      await refresh();
    });
  const testOn = (channel: string) =>
    guard(async () => {
      const r = await invoke<{ sent: number }>("channels_test", { channel });
      toast(`Test message sent to ${r.sent} chat${r.sent === 1 ? "" : "s"}.`, "ok");
    });
  const left = (v: Telegram | null) => (v?.code && v.code_expires_ms ? Math.max(0, Math.round((v.code_expires_ms - now) / 1000)) : 0);
  const codeLeft = $derived(tg?.code && tg.code_expires_ms ? Math.max(0, Math.round((tg.code_expires_ms - now) / 1000)) : 0);

  async function refresh(): Promise<void> {
    try {
      st = await invoke<Status>("channels_status");
      if (!model) model = st.chat_model;
      fillDrafts(st);
    } catch {
      st = null;
    }
  }

  async function guard(f: () => Promise<void>): Promise<void> {
    if (busy) return;
    busy = true;
    try {
      await f();
    } catch (e) {
      toast(errorText(e), "error", 8000);
    } finally {
      busy = false;
    }
  }

  const saveToken = () =>
    guard(async () => {
      st = await invoke<Status>("channels_set_token", { token: token.trim() });
      token = "";
      toast("Token saved in the key vault. Telegram started.", "ok");
    });
  const start = () => guard(async () => void (st = await invoke<Status>("channels_start")));
  const stop = () => guard(async () => void (st = await invoke<Status>("channels_stop")));
  const forget = () =>
    guard(async () => {
      st = await invoke<Status>("channels_forget_token");
      toast("Token removed from the key vault.", "info");
    });
  const pair = () =>
    guard(async () => {
      await invoke("channels_pair_code");
      await refresh();
    });
  const unpair = (id: string) =>
    guard(async () => {
      await invoke("channels_unpair", { id });
      await refresh();
    });
  const test = () =>
    guard(async () => {
      const r = await invoke<{ sent: number }>("channels_test");
      toast(`Test message sent to ${r.sent} phone${r.sent === 1 ? "" : "s"}.`, "ok");
    });
  const setBackground = (on: boolean) => guard(async () => void (st = await invoke<Status>("channels_settings_set", { startWithoutApp: on, chatModel: null })));
  const saveModel = () => guard(async () => void (st = await invoke<Status>("channels_settings_set", { startWithoutApp: null, chatModel: model.trim() })));

  const time = (ms: number) => new Date(ms).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });

  onMount(() => {
    void refresh();
    timer = setInterval(() => {
      now = Date.now();
      void refresh();
    }, 3000);
  });
  onDestroy(() => clearInterval(timer));
</script>

<h4>Phone <span class="faint small">(Telegram)</span></h4>
<p class="hint">
  Reach Blade from your phone: status, standup, blocked, approve or deny waiting items, start a plan step. Only phones you pair are answered. Changes always ask you to confirm with a button.
</p>
{#if st}
  <p class="hint" data-channels-service>
    {#if st.service}The background service runs the bot, so it keeps working when this window is closed.
    {:else}The bot runs inside the app. It stops when you close the window. Turn on the background service to keep it running (see the docs).{/if}
  </p>

  <ol class="hint steps">
    <li>In Telegram, talk to <span class="mono">@BotFather</span>, send <span class="mono">/newbot</span>, and copy the token.</li>
    <li>Paste it below. It is stored in the key vault, not in a file.</li>
    <li>Make a pairing code, then send <span class="mono">/start CODE</span> to your bot.</li>
  </ol>

  {#if !st.vault_unlocked}
    <p class="hint warn">Unlock the key vault (Settings, Keys) to save or use the token.</p>
  {/if}
  <label class="field">
    <span>Bot token</span>
    <input type="password" autocomplete="off" placeholder={st.has_token ? "saved in the key vault" : "123456789:AA…"} bind:value={token} aria-label="Telegram bot token" />
  </label>
  <div class="row">
    <button class="primary" onclick={saveToken} disabled={busy || !token.trim()}>Save and start</button>
    {#if tg?.running}
      <button onclick={stop} disabled={busy}>Stop</button>
    {:else if st.has_token}
      <button onclick={start} disabled={busy}>Start</button>
    {/if}
    {#if st.has_token}<button class="ghost" onclick={forget} disabled={busy}>Forget token</button>{/if}
  </div>
  <p class="hint" data-channels-state>
    Telegram: {tg?.running ? "running" : "stopped"}.
    {#if tg?.last_error}<span class="err-text">{tg.last_error}</span>{/if}
    {#if tg && !tg.voice_notes} Voice notes need whisper and ffmpeg.{/if}
  </p>

  <h5>Pairing</h5>
  {#if tg?.code && codeLeft > 0}
    <p class="code mono" data-pair-code>{tg.code}</p>
    <p class="hint">Send <span class="mono">/start {tg.code}</span> to your bot. Works once. Expires in {Math.floor(codeLeft / 60)}:{String(codeLeft % 60).padStart(2, "0")}.</p>
  {:else}
    <button onclick={pair} disabled={busy}>Make a pairing code</button>
  {/if}

  <h5>Paired phones</h5>
  {#if tg?.paired?.length}
    <ul class="list">
      {#each tg.paired as p (p.id)}
        <li><span>{p.name || "Telegram user"} <span class="faint mono">{p.id}</span></span> <button class="ghost" onclick={() => unpair(p.id)} disabled={busy}>Remove</button></li>
      {/each}
    </ul>
    <button onclick={test} disabled={busy || !tg?.running}>Send a test message</button>
  {:else}
    <p class="hint">None yet.</p>
  {/if}

  <h5>Settings</h5>
  <label class="field check">
    <span>Start the bot without the app</span>
    <input type="checkbox" checked={st.start_without_app} onchange={(e) => setBackground(e.currentTarget.checked)} disabled={busy} />
  </label>
  <p class="hint">The background service then unlocks the key vault with the passphrase saved in the OS keychain. Leave it off to start the bot only from here.</p>
  <label class="field">
    <span>Model for phone chat</span>
    <input class="mono" placeholder="e.g. local/qwen3-4b" bind:value={model} aria-label="Model for phone chat" onchange={saveModel} />
  </label>

  <h5>Last events</h5>
  {#if tg?.events?.length}
    <ul class="events" data-channel-events>
      {#each tg.events.slice(0, 20) as ev, i (i)}
        <li class={ev.dir}><span class="faint">{time(ev.at_ms)}</span> <span class="dir">{ev.dir}</span> {ev.text}</li>
      {/each}
    </ul>
  {:else}
    <p class="hint">Nothing yet.</p>
  {/if}

  {#snippet pairing(channel: string, v: Telegram | null, how: string)}
    {#if v?.running}
      {#if v.code && left(v) > 0}
        <p class="code mono">{v.code}</p>
        <p class="hint">{how} <span class="mono">/start {v.code}</span>. Works once. Expires in {Math.floor(left(v) / 60)}:{String(left(v) % 60).padStart(2, "0")}.</p>
      {:else}
        <button onclick={() => pairOn(channel)} disabled={busy}>Make a pairing code</button>
      {/if}
      {#if v.paired?.length}
        <ul class="list">
          {#each v.paired as p (p.id)}
            <li><span>{p.name || "user"} <span class="faint mono">{p.id}</span></span> <button class="ghost" onclick={() => unpairOn(channel, p.id)} disabled={busy}>Remove</button></li>
          {/each}
        </ul>
        <button onclick={() => testOn(channel)} disabled={busy}>Send a test message</button>
      {/if}
      {#if v.last_error}<p class="hint err-text">{v.last_error}</p>{/if}
    {/if}
  {/snippet}

  {#if st.matrix}
    <h4>Matrix</h4>
    <p class="hint">
      Use a separate bot account and a room with just you and the bot. Only unencrypted rooms work for now (end-to-end encryption is not supported), so do not use a room you rely on for privacy.
      The access token goes into the key vault.
    </p>
    <label class="field"><span>Homeserver</span><input class="mono" placeholder="https://matrix.example.org" bind:value={mx.homeserver} aria-label="Matrix homeserver" /></label>
    <label class="field"><span>Room id</span><input class="mono" placeholder="!abc123:example.org" bind:value={mx.room} aria-label="Matrix room id" /></label>
    <label class="field"><span>Access token</span><input type="password" autocomplete="off" placeholder={st.matrix.has_token ? "saved in the key vault" : "syt_…"} bind:value={mx.token} aria-label="Matrix access token" /></label>
    <label class="field check"><span>Start without the app</span><input type="checkbox" bind:checked={mx.start_without_app} /></label>
    <div class="row">
      <button class="primary" onclick={saveMatrix} disabled={busy || !mx.homeserver.trim() || !mx.room.trim()}>Save and start</button>
      {#if st.matrix.config.enabled}<button onclick={() => channelOff("matrix")} disabled={busy}>Turn off</button>{/if}
    </div>
    <p class="hint">Matrix: {st.matrix.view?.running ? "running" : "stopped"}.</p>
    {@render pairing("matrix", st.matrix.view, "In the room, send")}
  {/if}

  {#if st.signal}
    <h4>Signal</h4>
    <p class="hint">
      Runs through <span class="mono">signal-cli</span>, linked to a number you control (best a second number). Signal's keys stay with signal-cli.
      {#if !st.signal.installed}<span class="warn">{st.signal.install_hint}</span>{/if}
    </p>
    <label class="field"><span>Account number</span><input class="mono" placeholder="+15551234567" bind:value={sg.account} aria-label="Signal account number" /></label>
    <label class="field check"><span>Start without the app</span><input type="checkbox" bind:checked={sg.start_without_app} /></label>
    <div class="row">
      <button class="primary" onclick={saveSignal} disabled={busy || !sg.account.trim() || !st.signal.installed}>Save and start</button>
      {#if st.signal.config.enabled}<button onclick={() => channelOff("signal")} disabled={busy}>Turn off</button>{/if}
    </div>
    <p class="hint">Signal: {st.signal.view?.running ? "running" : "stopped"}. Buttons arrive as numbered choices; reply with the number.</p>
    {@render pairing("signal", st.signal.view, "From your phone, send")}
  {/if}

  {#if st.email}
    <h4>Email digest</h4>
    <p class="hint">
      A summary of what happened, sent by your own mail server at most every few hours. Outgoing only: replies are not read.
      If the address is not yours, every digest waits for your approval first. The password goes into the key vault.
    </p>
    <label class="field"><span>SMTP server</span><input class="mono" placeholder="smtp.example.org" bind:value={em.host} aria-label="SMTP server" /></label>
    <label class="field"><span>Port</span><input type="number" min="1" max="65535" bind:value={em.port} aria-label="SMTP port" /></label>
    <label class="field">
      <span>Security</span>
      <select bind:value={em.security} aria-label="SMTP security">
        <option value="tls">TLS (port 465)</option>
        <option value="start_tls">STARTTLS (port 587)</option>
        <option value="plain">None (local relay only)</option>
      </select>
    </label>
    <label class="field"><span>User name</span><input class="mono" autocomplete="off" bind:value={em.username} aria-label="SMTP user name" /></label>
    <label class="field"><span>Password</span><input type="password" autocomplete="off" placeholder={st.email.has_password ? "saved in the key vault" : ""} bind:value={em.password} aria-label="SMTP password" /></label>
    <label class="field"><span>From</span><input class="mono" placeholder="bench@example.org" bind:value={em.from} aria-label="From address" /></label>
    <label class="field"><span>To</span><input class="mono" placeholder="me@example.org" bind:value={em.to} aria-label="To address" /></label>
    <label class="field check"><span>This is my own address</span><input type="checkbox" bind:checked={em.to_self} /></label>
    <label class="field"><span>At most every (hours)</span><input type="number" min="1" max="168" bind:value={em.every_hours} aria-label="Hours between digests" /></label>
    <label class="field check"><span>Send without the app</span><input type="checkbox" bind:checked={em.start_without_app} /></label>
    <div class="row">
      <button class="primary" onclick={saveEmail} disabled={busy || !em.host.trim() || !em.to.trim() || !em.from.trim()}>Save and start</button>
      {#if st.email.view?.running}<button onclick={sendDigest} disabled={busy}>Send now</button>{/if}
      {#if st.email.config.enabled}<button onclick={() => channelOff("email")} disabled={busy}>Turn off</button>{/if}
    </div>
    <p class="hint">
      Email: {st.email.view?.running ? "on" : "off"}.
      {#if st.email.view?.running}{st.email.view.waiting_lines ?? 0} line(s) waiting, {st.email.view.sent ?? 0} sent{#if st.email.view.last_sent_ms}, last at {time(st.email.view.last_sent_ms)}{/if}.{/if}
      {#if st.email.view?.awaiting_approval}<span class="warn">A digest waits for your approval.</span>{/if}
      {#if st.email.view?.last_error}<span class="err-text">{st.email.view.last_error}</span>{/if}
    </p>
  {/if}
{:else}
  <p class="hint">Loading…</p>
{/if}

<style>
  .row {
    display: flex;
    gap: 6px;
    flex-wrap: wrap;
    margin: 6px 0;
  }
  .small {
    font-size: 11px;
    font-weight: normal;
  }
  .steps {
    margin: 4px 0;
    padding-left: 18px;
  }
  .warn,
  .err-text {
    color: var(--red);
  }
  .code {
    font-size: 20px;
    letter-spacing: 2px;
    margin: 4px 0;
  }
  .list,
  .events {
    list-style: none;
    margin: 4px 0;
    padding: 0;
  }
  .list li {
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: 6px;
  }
  .events li {
    font-size: 12px;
    padding: 1px 0;
    overflow-wrap: anywhere;
  }
  .events .dir {
    display: inline-block;
    min-width: 54px;
    opacity: 0.7;
  }
  .events li.dropped {
    opacity: 0.6;
  }
  h5 {
    margin: 10px 0 4px;
  }
</style>
