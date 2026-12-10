<script lang="ts">
  import { listen } from "@tauri-apps/api/event";
  import { ai } from "../ai.svelte";
  import { errorText, openSingleton, toast } from "../state.svelte";
  import { canApply, diffLines, evolveApi, testSummary, type EvolveInfo, type Proposal, type TestReport } from "../pluginevolve";

  // Plugins Blade wrote and improves (docs/cad-design.md §8): proposals with
  // their diff and test results, apply / reject, versions with rollback, the
  // plugin's own tests, local usage with thumbs up/down, and "suggest one
  // small improvement" (on demand or on a schedule).
  let { id, onchanged }: { id: string; onchanged: () => void } = $props();

  let info = $state<EvolveInfo | null>(null);
  let tests = $state<TestReport | null>(null);
  let open = $state<number | null>(null);
  let grant = $state<Record<string, boolean>>({});
  let busy = $state(false);

  async function load(): Promise<void> {
    try {
      info = await evolveApi.info(id);
      const pending = info.proposals.filter((p) => p.state === "pending");
      if (open === null && pending.length) open = pending[pending.length - 1].number;
    } catch (e) {
      info = null;
      toast(errorText(e), "error");
    }
  }

  $effect(() => {
    void id;
    open = null;
    tests = null;
    void load();
  });

  // Blade's new proposals and scheduled suggestions show up without a refresh.
  $effect(() => {
    const offs: Promise<() => void>[] = [];
    for (const ev of ["plugins:proposal", "plugins:suggestion"]) {
      try {
        offs.push(listen<{ id: string }>(ev, (e) => e.payload?.id === id && void load()));
      } catch {
        /* outside the app (browser build): no events */
      }
    }
    return () => offs.forEach((o) => o.then((f) => f()).catch(() => {}));
  });

  async function act(fn: () => Promise<unknown>, ok?: string): Promise<void> {
    busy = true;
    try {
      await fn();
      if (ok) toast(ok, "ok");
      await load();
      onchanged();
    } catch (e) {
      toast(errorText(e), "error", 8000);
    } finally {
      busy = false;
    }
  }

  const granted = (p: Proposal) => p.widened_caps.filter((c) => grant[c]);

  function askBlade(prompt: string): void {
    ai.draft = prompt;
    openSingleton("chat");
  }

  async function suggest(): Promise<void> {
    try {
      const s = await evolveApi.suggest(id);
      await load();
      if (s.kind === "none") toast("Nothing small to improve right now", "info", 4000);
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  const when = (ms: number) => new Date(ms).toLocaleString();
  const usageRows = $derived(Object.entries(info?.usage.commands ?? {}));
</script>

{#if info}
  <div class="evo">
    <h4>
      Blade {info.authored_by_blade ? "· written by AI 🤖" : ""}
      <span class="spacer"></span>
      <button class="ghost small" disabled={busy} onclick={async () => (tests = await evolveApi.runTests(id).catch((e) => ({ ran: false, passed: 0, failed: 0, results: [], error: errorText(e), hash: "" })))}>Run tests</button>
    </h4>
    {#if tests}
      <div class="small" class:okline={tests.ran && !tests.failed && !tests.error && tests.passed > 0} class:warnline={!!tests.failed || !!tests.error || !tests.ran}>{testSummary(tests)}</div>
      {#each tests.results.filter((r) => !r.ok) as r (r.name)}<div class="small mono warnline">✗ {r.name}: {r.error}</div>{/each}
    {/if}

    {#if info.usage.pending}
      <div class="sugg small">
        <strong>Suggested improvement</strong> ({info.usage.pending.kind.replace("_", " ")}): {info.usage.pending.detail}
        <button class="ghost small" onclick={() => askBlade(info!.usage.pending!.prompt)} title="Open the AI chat with the fixed instruction; Blade answers with a proposal you review here">Ask Blade to fix</button>
      </div>
    {/if}
    <div class="row small">
      <button class="ghost small" disabled={busy} onclick={suggest} title="Find one small thing to improve (failing test, errors, a disliked command, missing tests, a TODO)">Suggest one improvement</button>
      <label>
        every
        <select value={String(info.usage.schedule_days ?? "")} onchange={(e) => act(() => evolveApi.schedule(id, e.currentTarget.value ? +e.currentTarget.value : null))} aria-label="Suggestion schedule">
          <option value="">never (on demand)</option>
          <option value="1">day</option>
          <option value="7">week</option>
          <option value="30">month</option>
        </select>
      </label>
      <span class="faint">Suggestions only find the issue; nothing changes until you apply a proposal.</span>
    </div>

    {#if info.proposals.length}
      <h4>Proposals</h4>
      {#each [...info.proposals].reverse() as p (p.number)}
        {@const verdict = canApply(p, granted(p))}
        <div class="prop" class:pending={p.state === "pending"}>
          <button class="phead" onclick={() => (open = open === p.number ? null : p.number)}>
            <span class="mono">#{p.number}</span>
            <span class="psum">{p.summary || "(no summary)"}</span>
            <span class="badge {p.state}">{p.state}</span>
            <span class="small" class:okline={p.tests.ran && !p.tests.failed && !p.tests.error} class:warnline={!!p.tests.failed || !!p.tests.error || !p.tests.ran}>{testSummary(p.tests)}</span>
          </button>
          {#if open === p.number}
            <div class="small faint">by {p.author.actor} ({p.author.origin === "ai" ? "AI 🤖" : "manual"}) · {when(p.at_ms)} · {Object.keys(p.files).join(", ")}</div>
            {#if p.widened_caps.length}
              <div class="small warnline">Asks for new capabilities. Tick only what you allow:</div>
              {#each p.widened_caps as c (c)}<label class="small cap"><input type="checkbox" bind:checked={grant[c]} /> <code>{c}</code></label>{/each}
            {/if}
            <pre class="diff mono">{#each diffLines(p.diff) as l, i (i)}<span class={l.kind}>{l.text}</span>
{/each}</pre>
            {#if p.state === "pending"}
              <div class="row">
                <button class="primary small" disabled={busy || !verdict.ok} title={verdict.why ?? "Write these files into the plugin; signed as the AI that wrote them. An approved plugin stays approved with exactly the capabilities shown."} onclick={() => act(() => evolveApi.apply(id, p.number, granted(p)), `Applied proposal #${p.number}`)}>Apply</button>
                <button class="ghost small" disabled={busy} onclick={() => act(() => evolveApi.reject(id, p.number))}>Reject</button>
                {#if !verdict.ok}<span class="small warnline">{verdict.why}</span>{/if}
              </div>
            {/if}
          {/if}
        </div>
      {/each}
    {/if}

    {#if info.history.length}
      <h4>History</h4>
      {#each [...info.history].reverse() as v (v.version)}
        <div class="hist small">
          <span class="mono">v{v.version}</span>
          <span>{v.summary}</span>
          <span class="faint">{v.origin === "ai" ? "🤖" : "✋"} {v.actor} · {when(v.at_ms)}</span>
          {#if v.version !== info.history[info.history.length - 1].version}
            <button class="ghost small" disabled={busy} onclick={() => confirm(`Roll ${id} back to version ${v.version}? The current files are kept in the history.`) && act(() => evolveApi.rollback(id, v.version), `Rolled back to v${v.version}`)}>Roll back</button>
          {/if}
        </div>
      {/each}
    {/if}

    {#if usageRows.length}
      <h4>Usage <span class="faint small">(this machine only)</span></h4>
      {#each usageRows as [cmd, u] (cmd)}
        <div class="hist small">
          <code>{cmd}</code>
          <span>{u.calls} calls{u.errors ? `, ${u.errors} errors` : ""}</span>
          <button class="ghost small" title="This worked well" onclick={() => act(() => evolveApi.feedback(id, cmd, true))}>👍 {u.up}</button>
          <button class="ghost small" title="This was not helpful (Blade's suggestions will look at it)" onclick={() => act(() => evolveApi.feedback(id, cmd, false))}>👎 {u.down}</button>
          {#if u.last_error}<span class="warnline mono" title={u.last_error}>{u.last_error.slice(0, 60)}</span>{/if}
        </div>
      {/each}
    {/if}
  </div>
{/if}

<style>
  .evo {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  h4 {
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .spacer {
    flex: 1;
  }
  .row {
    display: flex;
    gap: 6px;
    align-items: center;
    flex-wrap: wrap;
  }
  .sugg {
    border: 1px solid var(--border);
    border-radius: var(--radius);
    padding: 4px 6px;
  }
  .prop {
    border: 1px solid var(--border);
    border-radius: var(--radius);
    padding: 3px 6px;
  }
  .prop.pending {
    border-color: var(--accent);
  }
  .phead {
    display: flex;
    gap: 8px;
    align-items: center;
    width: 100%;
    background: transparent;
    border: none;
    padding: 2px 0;
    text-align: left;
    min-height: 0;
  }
  .psum {
    flex: 1;
  }
  .badge {
    font-size: 10px;
    padding: 0 6px;
    border-radius: 999px;
    border: 1px solid var(--border-strong);
  }
  .diff {
    max-height: 320px;
    overflow: auto;
    font-size: 11px;
    margin: 4px 0;
    white-space: pre;
  }
  .diff .add {
    color: #4ade80;
  }
  .diff .del {
    color: #f87171;
  }
  .diff .hunk {
    color: var(--cyan, #22d3ee);
  }
  .diff .head {
    color: var(--fg-dim, #9ca3af);
  }
  .hist {
    display: flex;
    gap: 8px;
    align-items: center;
    flex-wrap: wrap;
  }
  .cap {
    display: flex;
    gap: 6px;
    align-items: center;
  }
  .okline {
    color: var(--ok-fg, #4ade80);
  }
  .warnline {
    color: var(--warn-fg, #f59e0b);
  }
  .small {
    font-size: 11px;
  }
</style>
