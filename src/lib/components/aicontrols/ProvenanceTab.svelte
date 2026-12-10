<script lang="ts">
  import { open as pickFolder } from "@tauri-apps/plugin-dialog";
  import { agentHue, commitVerdict, provApi, SIG_LABEL, type CommitReport, type IdentityCard, type OriginSummary, type RangeReport, type SignedExport, type StatusView } from "../../provapi";
  import { errorText, toast } from "../../state.svelte";

  // Who did what, by cryptography: agents with keys, the signed ledger, and
  // verification of commits on the current branch.
  let status = $state<StatusView | null>(null);
  let cards = $state<IdentityCard[]>([]);
  let summary = $state<OriginSummary | null>(null);
  let days = $state(7);
  let range = $state("HEAD~20..HEAD");
  let report = $state<RangeReport | null>(null);
  let busy = $state(false);
  let problem = $state<string | null>(null);
  let storeBlobs = $state<boolean | null>(null);
  let rev = $state("HEAD");
  let one = $state<CommitReport | null>(null);
  let seq = $state<number | null>(null);
  let exported = $state<SignedExport | null>(null);
  let ctxPath = $state("");
  let ctxText = $state<string | null>(null);

  async function setBlobs(on: boolean): Promise<void> {
    try {
      storeBlobs = await provApi.storeBlobsSet(on);
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  async function verifyOne(): Promise<void> {
    one = null;
    try {
      one = await provApi.verifyCommit(rev.trim() || "HEAD");
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  async function exportRecord(toFolder: boolean): Promise<void> {
    if (seq === null || !Number.isFinite(seq)) return;
    let dir: string | null = null;
    if (toFolder) {
      const picked = await pickFolder({ directory: true, multiple: false, title: "Folder for the record and its signature" }).catch(() => null);
      dir = Array.isArray(picked) ? picked[0] : picked;
      if (!dir) return;
    }
    try {
      exported = await provApi.exportSigned(seq, dir);
      if (exported.files.length) toast(`Wrote ${exported.files.join(" and ")}`, "ok", 5000);
    } catch (e) {
      exported = null;
      toast(errorText(e), "error");
    }
  }

  async function showContext(): Promise<void> {
    const paths = ctxPath.split(/[\n,]/).map((p) => p.trim()).filter(Boolean);
    if (!paths.length) return;
    try {
      ctxText = await provApi.context(paths, 2000);
    } catch (e) {
      ctxText = null;
      toast(errorText(e), "error");
    }
  }

  async function load(): Promise<void> {
    problem = null;
    busy = true;
    try {
      [status, cards] = await Promise.all([provApi.status(), provApi.agents()]);
      storeBlobs = await provApi.storeBlobsGet().catch(() => null);
      summary = await provApi.summary(Date.now() - days * 86_400_000);
    } catch (e) {
      problem = errorText(e);
    } finally {
      busy = false;
    }
  }

  async function quarantine(): Promise<void> {
    if (!confirm("Move the damaged ledger aside (it is kept as evidence) and start a new one?")) return;
    try {
      const r = await provApi.quarantine();
      status = r.status;
      toast(`The old ledger was kept at ${r.kept}`, "ok", 8000);
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  async function verify(): Promise<void> {
    report = null;
    try {
      report = await provApi.verifyRange(range.trim());
    } catch (e) {
      // A short history: verify everything reachable from HEAD instead.
      try {
        report = await provApi.verifyRange("HEAD");
      } catch {
        toast(errorText(e), "error");
      }
    }
  }

  $effect(() => {
    void load();
  });
</script>

<section class="prov">
  {#if problem}<div class="notice err">{problem}</div>{/if}

  {#if summary}
    <div class="card">
      <b>Manual and AI work</b>
      <select bind:value={days} onchange={load} aria-label="Period">
        <option value={1}>today</option><option value={7}>this week</option><option value={30}>this month</option><option value={3650}>all time</option>
      </select>
      <div>{summary.headline}</div>
      {#if summary.total_lines > 0}
        <div class="bar" role="img" aria-label={summary.headline}>
          <span style:width="{(summary.human_lines / summary.total_lines) * 100}%" style:background="hsl(140 45% 45%)" title="manual"></span>
          {#each summary.agents as a (a.agent_id)}<span style:width="{a.share * 100}%" style:background="hsl({agentHue(a.agent_id)} 55% 55%)" title="{a.display_name} {Math.round(a.share * 100)}%"></span>{/each}
        </div>
        <div class="faint small">{summary.total_lines} changed lines with a signed record ({summary.human_lines} manual, {summary.ai_lines} AI)</div>
      {/if}
    </div>
  {/if}

  <h4>Ledger <button class="ghost small" onclick={load} disabled={busy}>Verify again</button></h4>
  {#if status}
    <p class:ok={status.report.ok} class:bad={!status.report.ok}>
      {status.report.ok ? "✓ chain, hashes and signatures verify" : "✗ the ledger does not verify"} · {status.report.entries} record(s)
    </p>
    {#if status.startup.error}<p class="small faint">{status.startup.error}</p>{/if}
    {#if !status.startup.ok || !status.report.ok}
      {#each status.report.problems.slice(0, 20) as p, i (i)}<div class="small mono">{p.seq !== null ? `#${p.seq}` : ""} {p.code}: {p.message}</div>{/each}
      <button class="primary" onclick={quarantine}>Quarantine ledger</button>
    {/if}
    {#if status.keys_error}<p class="notice err small">Agent signing is off: {status.keys_error}</p>{/if}
    {#if status.errors.length}
      <details class="small"><summary>Signing problems ({status.errors.length})</summary>
        {#each status.errors as e, i (i)}<div>{new Date(e.at_ms).toLocaleTimeString()} · {e.agent} · {e.what}: {e.error}</div>{/each}
      </details>
    {/if}
    <p class="faint small">Kept out of git: {status.ledger}. Commit <span class="mono">.maker/agents/allowed_signers</span> so others can verify agent commits.</p>
  {/if}
  {#if storeBlobs !== null}
    <label class="small check" title="Off: tamper checks of an edit can only compare hashes, not show which lines changed">
      <input type="checkbox" checked={storeBlobs} onchange={(e) => void setBlobs(e.currentTarget.checked)} />
      Keep the before/after contents of signed edits as git blobs (exact line checks until <span class="mono">git gc</span> prunes them; never in the working tree or a branch)
    </label>
  {/if}

  <h4>Export a record</h4>
  <p class="faint small">The exact signed bytes and signature of one ledger record, to check it with OpenSSH alone.</p>
  <div class="row">
    <input type="number" min="0" placeholder="record #" bind:value={seq} aria-label="Record number" class="num" />
    <button onclick={() => exportRecord(false)} disabled={seq === null}>Show</button>
    <button onclick={() => exportRecord(true)} disabled={seq === null}>Save to folder…</button>
  </div>
  {#if exported}
    <div class="small">#{exported.seq} by <span class="mono">{exported.agent_id}</span></div>
    <pre class="mono small out">{exported.payload}</pre>
    <pre class="mono small out">{exported.sig}</pre>
    <div class="faint small">Check it (in the project folder, files next to you): <span class="mono">{exported.verify_command}</span></div>
  {/if}

  <h4>Agents with keys ({cards.length})</h4>
  <table class="small">
    <thead><tr><th></th><th>Agent</th><th>Kind</th><th>Key</th><th>Records</th></tr></thead>
    <tbody>
      {#each cards as c (c.agent_id)}
        <tr>
          <td><span class="sw" style:background="hsl({agentHue(c.agent_id)} 55% 55%)"></span></td>
          <td title={c.agent_id}>{c.display_name}{c.model ? ` · ${c.model}` : ""}</td>
          <td>{c.kind}</td>
          <td class="mono" title={c.pubkey}>{c.fingerprint.slice(0, 18)}…{c.retired?.length ? ` (+${c.retired.length} retired)` : ""}</td>
          <td>{status?.report.per_agent[c.agent_id] ?? 0}</td>
        </tr>
      {/each}
    </tbody>
  </table>

  <h4>Verify one commit</h4>
  <div class="row">
    <input class="mono" bind:value={rev} aria-label="Commit" placeholder="HEAD, a hash or a branch" />
    <button onclick={verifyOne}>Verify</button>
  </div>
  {#if one}
    <p class:ok={one.ok} class:bad={!one.ok}>{commitVerdict(one)}</p>
    <div class="small">{one.summary}{one.model ? ` · model ${one.model}` : ""}{one.run ? ` · run ${one.run}` : ""}</div>
    {#each one.issues as is, i (i)}<div class="small {is.severity}">{is.severity}: {is.code}: {is.message}{is.path ? ` (${is.path}${is.lines ? ` L${is.lines[0]}–${is.lines[1]}` : ""})` : ""}</div>{/each}
  {/if}

  <h4>What the AI is told</h4>
  <p class="faint small">The "who last changed these lines" note an AI gets with a file in its context.</p>
  <div class="row">
    <input class="mono" bind:value={ctxPath} aria-label="Project paths" placeholder="src/main.cpp, notes/plan.md" />
    <button onclick={showContext} disabled={!ctxPath.trim()}>Show</button>
  </div>
  {#if ctxText !== null}<pre class="mono small out">{ctxText.trim() || "(no signed changes in these files)"}</pre>{/if}

  <h4>Verify commits</h4>
  <div class="row">
    <input class="mono" bind:value={range} aria-label="Commit range" />
    <button onclick={verify}>Verify</button>
  </div>
  {#if report}
    <p class:ok={report.ok} class:bad={!report.ok}>{report.commits.length} commit(s): {report.errors} error(s), {report.warnings} warning(s)</p>
    {#each report.commits as c (c.id)}
      <details class="small">
        <summary><span class="mono">{c.short}</span> {c.ok ? "✓" : "✗"} {c.summary} <span class="faint">{c.agent ? `🤖 ${c.agent}` : "✋"} · {SIG_LABEL[c.signature.state]}</span></summary>
        {#each c.issues as is, i (i)}<div class={is.severity}>{is.severity}: {is.code}: {is.message}{is.path ? ` (${is.path}${is.lines ? ` L${is.lines[0]}–${is.lines[1]}` : ""})` : ""}</div>{/each}
      </details>
    {/each}
  {/if}
</section>

<style>
  .card { border: 1px solid var(--line, #444); padding: 8px; border-radius: 6px; display: flex; flex-direction: column; gap: 4px; }
  .bar { display: flex; height: 10px; border-radius: 4px; overflow: hidden; }
  .row { display: flex; gap: 6px; flex-wrap: wrap; }
  .row input { flex: 1; min-width: 0; }
  .row input.num { flex: 0 0 110px; }
  .check { display: flex; gap: 6px; align-items: flex-start; margin: 6px 0; }
  .out { white-space: pre-wrap; word-break: break-all; max-height: 160px; overflow: auto; border: 1px solid var(--line, #444); border-radius: 4px; padding: 4px 6px; margin: 4px 0; }
  .sw { display: inline-block; width: 10px; height: 10px; border-radius: 2px; }
  .ok { color: var(--ok, #3a3); }
  .bad, .error { color: var(--err, #d44); }
  .warning { color: var(--warn, #c80); }
  table { border-collapse: collapse; width: 100%; }
  td, th { text-align: left; padding: 2px 6px; }
</style>
