<script lang="ts">
  import { onMount } from "svelte";
  import { api, type McpApproval, type McpAuditRecord, type McpServerStatus, type McpToolInfo } from "../../api";
  import { auditMatches, clientConfig, expiresText, groupTools, SAFETY_LABEL } from "../../mcpui";
  import { errorText, toast } from "../../state.svelte";
  import { invoke } from "@tauri-apps/api/core";

  // MCP management: session grants (with revoke), external MCP servers
  // (connect / disconnect), the tools they bring, recent calls, and how to
  // point an outside MCP client at this app. Tool modes live in the Tools tab.
  let tools = $state.raw<McpToolInfo[]>([]);
  let grants = $state.raw<McpApproval[]>([]);
  let servers = $state.raw<McpServerStatus[]>([]);
  let configErrors = $state.raw<string[]>([]);
  let audit = $state.raw<McpAuditRecord[]>([]);
  let info = $state<{ endpoint_file: string; command: string; args: string[] } | null>(null);
  let auditFilter = $state("");
  let busy = $state<Record<string, boolean>>({});
  let error = $state("");
  let openServer = $state<Record<string, boolean>>({});

  const groups = $derived(groupTools(tools));
  const shownAudit = $derived(audit.filter((r) => auditMatches(r, auditFilter)));

  async function load(): Promise<void> {
    try {
      const [t, g, s, a, i] = await Promise.all([api.mcpTools(), api.mcpApprovals(), api.mcpServers(), api.mcpAudit(100), api.mcpConnectionInfo()]);
      tools = t;
      grants = g;
      servers = s.servers;
      configErrors = s.config_errors;
      audit = [...a].reverse();
      info = i;
      error = "";
    } catch (e) {
      error = errorText(e);
    }
  }

  async function refreshGrants(): Promise<void> {
    grants = await api.mcpApprovals().catch(() => grants);
  }

  async function revoke(g: McpApproval): Promise<void> {
    try {
      // "" targets the tool-wide grant only; null would revoke every device.
      await api.mcpRevoke(g.tool, g.device ?? "");
      await refreshGrants();
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  async function revokeAll(): Promise<void> {
    if (!confirm(`Revoke all ${grants.length} grants? Agents will ask again before each tool call.`)) return;
    try {
      const n = await api.mcpRevoke();
      toast(`Revoked ${n} grant${n === 1 ? "" : "s"}.`, "ok");
      await refreshGrants();
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  // Remote servers: the bearer token goes to the OS keychain, bound to the URL.
  let tokenFor = $state<string | null>(null);
  let tokenText = $state("");
  async function saveToken(s: McpServerStatus, clear = false): Promise<void> {
    if (!s.token_key) return;
    try {
      await invoke("keychain_set", { name: s.token_key, secret: clear ? null : tokenText.trim() || null });
      toast(clear ? `${s.name}: token removed.` : `${s.name}: token saved in the OS keychain.`, "ok");
      tokenFor = null;
      tokenText = "";
    } catch (e) {
      toast(errorText(e), "error");
    } finally {
      await load();
    }
  }

  async function connect(s: McpServerStatus): Promise<void> {
    const what = s.url ? `Connect to "${s.name}" at\n\n${s.url}\n\nfrom the project config?${s.has_token ? " Your saved token is sent to it." : ""}` : `Start "${s.name}"? This runs:\n\n${s.command}\n\nfrom the project config, as you.`;
    if (!confirm(what)) return;
    busy = { ...busy, [s.name]: true };
    try {
      const n = await api.mcpServerConnect(s.name);
      toast(`${s.name}: ${n} tool${n === 1 ? "" : "s"}`, "ok");
    } catch (e) {
      toast(`${s.name}: ${errorText(e)}`, "error");
    } finally {
      busy = { ...busy, [s.name]: false };
      await load();
    }
  }

  async function disconnect(s: McpServerStatus): Promise<void> {
    busy = { ...busy, [s.name]: true };
    try {
      await api.mcpServerDisconnect(s.name);
    } catch (e) {
      toast(errorText(e), "error");
    } finally {
      busy = { ...busy, [s.name]: false };
      await load();
    }
  }

  async function copy(text: string): Promise<void> {
    await navigator.clipboard.writeText(text).then(
      () => toast("Copied.", "ok"),
      () => toast("Could not copy to the clipboard.", "error"),
    );
  }

  const fmtTime = (ms: number): string => new Date(ms).toLocaleTimeString();

  onMount(() => {
    void load();
    // Grants expire after idle time: keep the countdown honest.
    const t = setInterval(() => void refreshGrants(), 15_000);
    return () => clearInterval(t);
  });
</script>

{#if error}<div class="notice err">{error}</div>{/if}

<section class="group">
  <div class="head">
    <h4>Session grants</h4>
    <span class="spacer"></span>
    <button class="ghost" onclick={() => void load()}>Refresh</button>
    <button class="ghost" disabled={!grants.length} onclick={revokeAll}>Revoke all</button>
  </div>
  <p class="faint small">Tools pre-approved for this session (e.g. "Pre-approve" in Checks). They lapse after idle time or a project switch.</p>
  <table>
    <thead><tr><th>Tool</th><th>Device / target</th><th>Expires</th><th></th></tr></thead>
    <tbody>
      {#each grants as g (g.tool + "\u0000" + (g.device ?? ""))}
        <tr>
          <td class="mono">{g.tool}</td>
          <td class="small">{g.device ?? "any"}</td>
          <td class="small">{expiresText(g.expires_in_secs)}</td>
          <td class="end"><button class="ghost" onclick={() => void revoke(g)}>Revoke</button></td>
        </tr>
      {:else}
        <tr><td colspan="4" class="faint small">No active grants: every non-read-only call asks first.</td></tr>
      {/each}
    </tbody>
  </table>
</section>

<section class="group">
  <div class="head"><h4>External MCP servers</h4></div>
  <p class="faint small">Configured in the project config under <code>ai.mcp_servers</code>: local servers with <code>name</code>, <code>command</code>, <code>args</code>, <code>env</code>; remote servers with <code>name</code>, <code>url</code>, optional <code>headers</code> and <code>transport</code> (<code>http</code> or <code>sse</code>); both take <code>read_only_tools</code>. They never start on their own. A remote server's token is kept in the OS keychain, not in the config.</p>
  {#each configErrors as c (c)}<div class="notice err small">{c}</div>{/each}
  {#each servers as s (s.name)}
    {@const own = groups.find((g) => g.source === s.name)?.tools ?? []}
    <div class="srv">
      <div class="head">
        <b class="mono">{s.name}</b>
        <span class="state st-{s.state}">{s.state}</span>
        {#if s.state === "connected"}<span class="faint small">{s.tools} tool{s.tools === 1 ? "" : "s"} · {s.transport}</span>{/if}
        <span class="spacer"></span>
        {#if s.token_key}<button class="ghost" aria-expanded={tokenFor === s.name} onclick={() => { tokenFor = tokenFor === s.name ? null : s.name; tokenText = ""; }}>{s.has_token ? "Token ✓" : "Token"}</button>{/if}
        {#if own.length}<button class="ghost" aria-expanded={!!openServer[s.name]} onclick={() => (openServer = { ...openServer, [s.name]: !openServer[s.name] })}>Tools</button>{/if}
        {#if s.state === "connected"}
          <button class="ghost" disabled={busy[s.name]} onclick={() => void disconnect(s)}>Disconnect</button>
        {:else}
          <button disabled={busy[s.name]} onclick={() => void connect(s)}>{busy[s.name] ? "Starting…" : "Connect"}</button>
        {/if}
      </div>
      <div class="faint small mono cmd" title={s.command}>{s.command}</div>
      {#if s.error}<div class="err small">{s.error}</div>{/if}
      {#if tokenFor === s.name}
        <div class="head">
          <input type="password" class="grow" placeholder="Bearer token" autocomplete="off" bind:value={tokenText} aria-label="Bearer token for {s.name}" onkeydown={(e) => e.key === "Enter" && void saveToken(s)} />
          <button disabled={!tokenText.trim()} onclick={() => void saveToken(s)}>Save</button>
          {#if s.has_token}<button class="ghost" onclick={() => void saveToken(s, true)}>Remove</button>{/if}
        </div>
      {/if}
      {#if openServer[s.name]}
        <ul class="tools">
          {#each own as t (t.name)}<li><span class="mono">{t.name}</span> <span class="faint small">{SAFETY_LABEL[t.safety]}{t.description ? ` · ${t.description}` : ""}</span></li>{/each}
        </ul>
      {/if}
    </div>
  {:else}
    <p class="faint small">No external servers configured.</p>
  {/each}
</section>

<section class="group">
  <div class="head"><h4>Tools</h4><span class="faint small">{tools.length} available · modes are set in the Tools tab</span></div>
  {#each groups as g (g.source)}
    <details>
      <summary>{g.source} <span class="faint small">({g.tools.length})</span></summary>
      <ul class="tools">
        {#each g.tools as t (t.name)}<li><span class="mono">{t.name}</span> <span class="faint small">{SAFETY_LABEL[t.safety]}</span></li>{/each}
      </ul>
    </details>
  {/each}
</section>

<section class="group">
  <div class="head">
    <h4>Recent calls</h4>
    <span class="spacer"></span>
    <input class="filter" placeholder="Filter" bind:value={auditFilter} aria-label="Filter calls" />
  </div>
  <table class="audit">
    <thead><tr><th>Time</th><th>Tool</th><th>From</th><th>Decision</th><th>Status</th></tr></thead>
    <tbody>
      {#each shownAudit as a, i (a.ts_ms + a.tool + i)}
        <tr>
          <td class="small mono">{fmtTime(a.ts_ms)}</td>
          <td class="mono" title={a.args}>{a.tool}{#if a.device} <span class="faint">on {a.device}</span>{/if}</td>
          <td class="small">{a.origin}</td>
          <td class="small" class:bad={/denied|refused|invalid|unknown/.test(a.decision)}>{a.decision.replace(/_/g, " ")}</td>
          <td class="small" title={a.detail ?? ""} class:bad={a.status === "error"}>{a.status.replace(/_/g, " ")}</td>
        </tr>
      {:else}
        <tr><td colspan="5" class="faint small">{audit.length ? "No call matches." : "No tool calls recorded."}</td></tr>
      {/each}
    </tbody>
  </table>
</section>

{#if info}
  <section class="group">
    <div class="head"><h4>Connect an MCP client</h4></div>
    <p class="faint small">Outside clients (Claude Desktop, Claude Code, editors) reach this app's tools through the stdio bridge below. Calls they make go through the same approvals.</p>
    <pre class="mono snippet">{clientConfig(info)}</pre>
    <div class="row">
      <button class="ghost" onclick={() => info && void copy(clientConfig(info))}>Copy config</button>
      <button class="ghost" onclick={() => info && void copy([info.command, ...info.args].join(" "))}>Copy command</button>
    </div>
    <div class="faint small">Endpoint file: <span class="mono">{info.endpoint_file}</span></div>
  </section>
{/if}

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
    flex-wrap: wrap;
    margin-bottom: 4px;
  }
  .spacer {
    flex: 1;
  }
  .grow {
    flex: 1;
    min-width: 140px;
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
  th {
    text-align: left;
    font-weight: 600;
    color: var(--fg-dim);
    font-size: 11px;
    border-bottom: 1px solid var(--border);
    padding: 3px 4px;
  }
  td {
    padding: 4px;
    border-bottom: 1px solid var(--border);
    vertical-align: top;
  }
  td.end {
    text-align: right;
  }
  .audit td {
    white-space: nowrap;
  }
  .bad,
  .err {
    color: var(--err-fg, var(--red));
  }
  .srv {
    border: 1px solid var(--border);
    border-radius: var(--radius);
    padding: 6px 8px;
    margin-bottom: 6px;
    background: var(--panel);
  }
  .srv .head {
    margin: 0;
  }
  .cmd {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .state {
    font-size: 10px;
    font-weight: 600;
    padding: 1px 6px;
    border-radius: 8px;
    border: 1px solid var(--border-strong);
    color: var(--fg-dim);
  }
  .st-connected {
    color: var(--ok-fg, var(--green));
  }
  .st-error,
  .st-exited {
    color: var(--err-fg, var(--red));
  }
  .tools {
    margin: 4px 0 0;
    padding-left: 16px;
    font-size: 12px;
  }
  summary {
    cursor: pointer;
    font-size: 12px;
  }
  .filter {
    width: 160px;
  }
  .snippet {
    font-size: 11px;
    background: var(--bg);
    border: 1px solid var(--border);
    border-radius: var(--radius);
    padding: 6px 8px;
    margin: 0 0 6px;
    overflow-x: auto;
  }
  .row {
    display: flex;
    gap: 6px;
    margin-bottom: 4px;
  }
  code {
    font-family: var(--mono);
    font-size: 11px;
  }
</style>
