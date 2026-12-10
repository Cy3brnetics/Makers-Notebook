<script lang="ts">
  import { onMount } from "svelte";
  import { aiControlsApi, GUARD_HELP, guardSourceText, guardTime, SEVERITY_LABEL, type GuardLogEntry, type GuardSettings } from "../../aicontrols";
  import { errorText, toast } from "../../state.svelte";

  // The guard between the app and the model (crate mn-guard): what it cleans,
  // flags and limits, and a log of what it caught. Deterministic rules only.
  let settings = $state<GuardSettings | null>(null);
  let saved = $state("");
  let log = $state.raw<GuardLogEntry[]>([]);
  let error = $state("");
  let hosts = $state("");
  let shell = $state("");
  let onlyNotable = $state(true);

  async function load(): Promise<void> {
    try {
      settings = await aiControlsApi.guardGet();
      saved = JSON.stringify(settings);
      hosts = settings.allowed_url_hosts.join("\n");
      shell = settings.shell_deny.join("\n");
      error = "";
    } catch (e) {
      error = errorText(e);
    }
    await loadLog();
  }

  async function loadLog(): Promise<void> {
    try {
      log = [...(await aiControlsApi.guardLog(300))].sort((a, b) => (b.ts_ms ?? 0) - (a.ts_ms ?? 0));
    } catch {
      log = [];
    }
  }

  onMount(() => void load());

  const lines = (t: string) => [...new Set(t.split(/\r?\n/).map((l) => l.trim()).filter(Boolean))];
  const draft = $derived(settings ? { ...settings, allowed_url_hosts: lines(hosts), shell_deny: lines(shell) } : null);
  const dirty = $derived(!!draft && JSON.stringify(draft) !== saved);

  async function save(): Promise<void> {
    if (!draft) return;
    try {
      const r = await aiControlsApi.guardSet($state.snapshot(draft) as GuardSettings);
      settings = r ?? draft;
      saved = JSON.stringify(settings);
      toast("Guard settings saved.", "ok", 2000);
    } catch (e) {
      toast(errorText(e), "error", 6000);
    }
  }

  const bools: (keyof GuardSettings)[] = ["redact_secrets", "strip_hidden", "flag_injection", "block_on_injection", "taint_requires_approval"];
  const nums: (keyof GuardSettings)[] = ["max_inbound_chars", "max_tool_calls_per_turn", "max_calls_per_tool_per_turn"];
  const shown = $derived(onlyNotable ? log.filter((e) => e.severity !== "info") : log);
</script>

{#if error}<div class="notice err">{error}</div>{/if}

{#if settings}
  <section class="group">
    <h4>Guard settings</h4>
    <p class="dim small">The guard checks everything sent to the model and everything it sends back, with fixed rules (no AI involved). Untrusted content (web pages, tool results, downloads, plugins) is always wrapped and cleaned.</p>
    {#each bools as k (k)}
      {@const locked = k === "strip_hidden"}
      <label class="switch">
        <input type="checkbox" bind:checked={settings[k] as boolean} />
        <span>
          <strong>{GUARD_HELP[k].label}</strong>
          <span class="dim small">{GUARD_HELP[k].help}</span>
          {#if locked}<span class="lock small" title="Cannot be turned off for untrusted sources">🔒 Always on for web pages, tool results, downloads and plugins{settings.strip_hidden ? "" : "; off only for what you type and your project files"}.</span>{/if}
        </span>
      </label>
    {/each}
    {#each nums as k (k)}
      <div class="field">
        <span>{GUARD_HELP[k].label}</span>
        <input type="number" min="0" bind:value={settings[k] as number} aria-describedby="h-{k}" />
      </div>
      <p class="hint" id="h-{k}">{GUARD_HELP[k].help}</p>
    {/each}
    <label class="area">
      <span><strong>{GUARD_HELP.allowed_url_hosts.label}</strong> <span class="faint">{GUARD_HELP.allowed_url_hosts.help}</span></span>
      <textarea rows="3" class="mono" bind:value={hosts} placeholder="github.com"></textarea>
    </label>
    <label class="area">
      <span><strong>{GUARD_HELP.shell_deny.label}</strong> <span class="faint">{GUARD_HELP.shell_deny.help}</span></span>
      <textarea rows="3" class="mono" bind:value={shell} placeholder="^sudo\b"></textarea>
    </label>
    <div class="row end">
      <button class="ghost" onclick={() => void load()} disabled={!dirty}>Revert</button>
      <button class="primary" onclick={() => void save()} disabled={!dirty}>Save</button>
    </div>
  </section>
{/if}

<section class="group">
  <div class="head">
    <h4>Guard log</h4>
    <label class="small dim"><input type="checkbox" bind:checked={onlyNotable} /> Warnings and high only</label>
    <span class="spacer"></span>
    <button class="ghost" onclick={() => void loadLog()}>Refresh</button>
  </div>
  <table>
    <thead><tr><th>Time</th><th>Severity</th><th>Rule</th><th>Source</th><th>Detail</th></tr></thead>
    <tbody>
      {#each shown as e, i (i)}
        <tr>
          <td class="small mono">{guardTime(e)}</td>
          <td><span class="sev sev-{e.severity}">{SEVERITY_LABEL[e.severity] ?? e.severity}</span></td>
          <td class="mono small">{e.rule}{e.count && e.count > 1 ? ` ×${e.count}` : ""}</td>
          <td class="small">{guardSourceText(e.source)}{e.stage ? ` (${e.stage})` : ""}</td>
          <td class="small">{e.detail ?? ""}</td>
        </tr>
      {:else}
        <tr><td colspan="5" class="faint small">Nothing caught{onlyNotable ? " at warning level or above" : ""}.</td></tr>
      {/each}
    </tbody>
  </table>
</section>

<style>
  .group {
    margin-bottom: 14px;
  }
  h4 {
    margin: 0 0 6px;
    font-size: 13px;
  }
  .head {
    display: flex;
    align-items: center;
    gap: 8px;
  }
  .head h4 {
    margin: 0;
  }
  .spacer {
    flex: 1;
  }
  .small {
    font-size: 11px;
  }
  .switch {
    display: flex;
    gap: 8px;
    align-items: flex-start;
    margin-bottom: 8px;
  }
  .switch > span {
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .lock {
    color: var(--fg-dim);
  }
  .area {
    display: flex;
    flex-direction: column;
    gap: 3px;
    font-size: 12px;
    margin-bottom: 8px;
  }
  textarea {
    font-size: 12px;
    background: var(--bg);
    color: var(--fg);
    border: 1px solid var(--border);
    border-radius: var(--radius);
    padding: 4px 6px;
  }
  .row {
    display: flex;
    gap: 6px;
  }
  .row.end {
    justify-content: flex-end;
  }
  table {
    width: 100%;
    border-collapse: collapse;
    margin-top: 6px;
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
    vertical-align: top;
    padding: 4px;
    border-bottom: 1px solid var(--border);
  }
  .sev {
    font-size: 10px;
    font-weight: 600;
    padding: 1px 6px;
    border-radius: 8px;
    border: 1px solid var(--border-strong);
    color: var(--fg-dim);
    white-space: nowrap;
  }
  .sev-warn {
    color: var(--warn-fg);
    background: var(--amber-dim);
    border-color: color-mix(in srgb, var(--accent-2) 45%, transparent);
  }
  .sev-high {
    color: var(--err-fg, var(--red));
    background: color-mix(in srgb, var(--red) 14%, transparent);
    border-color: color-mix(in srgb, var(--red) 50%, transparent);
  }
</style>
