<script lang="ts">
  import { api } from "../../api";
  import { buildTarget, checkTag, containersApi, lintCounts, pinnedWrite, projectTotals, sortRules, type LintRule, type PinMode, type PinOutcome, type ProjectLint } from "../../containersapi";
  import { errorText, toast } from "../../state.svelte";

  // Containers → the project's own Dockerfiles: lint them all (with the rule
  // list), pin one to digests (reviewed, then saved through the normal write
  // path) and build an image from a folder. Pin and Build need the network
  // and ask first.
  let rules = $state<LintRule[]>([]);
  let report = $state<ProjectLint | null>(null);
  let pinMode = $state<PinMode>("missing_only");
  // The pin under review: the file text it was based on and the outcome.
  let pinned = $state<{ path: string; before: string; lineEnding: string; encoding: string; out: PinOutcome } | null>(null);
  let bDir = $state("");
  let bFile = $state("Dockerfile");
  let bTag = $state("");
  let log = $state<{ ok: boolean; text: string } | null>(null);
  let busy = $state<string | null>(null);
  let problem = $state<string | null>(null);
  const totals = $derived(report ? projectTotals(report) : null);
  const tagProblem = $derived(bTag ? checkTag(bTag) : null);

  $effect(() => {
    void containersApi.lintRules().then((r) => (rules = sortRules(r)), () => undefined);
  });

  async function lintAll(): Promise<void> {
    problem = null;
    busy = "Linting the project's Dockerfiles…";
    try {
      report = await containersApi.lintProject();
    } catch (e) {
      problem = errorText(e);
    } finally {
      busy = null;
    }
  }

  async function pin(path: string): Promise<void> {
    if (!confirm(`Pin ${path}? Each base image is resolved to its digest over the network. Nothing is written until you save.`)) return;
    problem = null;
    busy = `Pinning ${path}…`;
    try {
      const view = await api.readFile(path);
      const out = await containersApi.pin(path, pinMode);
      pinned = { path, before: view.text ?? "", lineEnding: view.line_ending, encoding: view.encoding, out };
    } catch (e) {
      problem = errorText(e);
    } finally {
      busy = null;
    }
  }

  async function savePin(): Promise<void> {
    if (!pinned) return;
    const p = pinned;
    try {
      // Refuse if the file changed since it was pinned (the pin was based on the old text).
      const now = await api.readFile(p.path);
      if ((now.text ?? "") !== p.before) {
        problem = `${p.path} changed since it was pinned. Pin it again.`;
        pinned = null;
        return;
      }
      const w = pinnedWrite(p.out.text, p.lineEnding);
      await api.writeFile(p.path, w.text, p.encoding, w.lineEnding);
      toast(`Saved ${p.path} (${p.out.changes.length} reference(s) pinned)`, "ok");
      pinned = null;
      await lintAll();
    } catch (e) {
      problem = errorText(e);
    }
  }

  function useForBuild(path: string): void {
    const t = buildTarget(path);
    bDir = t.dir;
    bFile = t.dockerfile;
    if (!bTag) bTag = `${(t.dir.split("/").pop() || "app").toLowerCase()}:dev`;
  }

  async function build(): Promise<void> {
    const bad = checkTag(bTag);
    if (bad) {
      problem = bad;
      return;
    }
    const file = bFile.trim() || "Dockerfile";
    if (!confirm(`Build ${bTag.trim().toLowerCase()} from ${bDir.trim() || "the project root"}/${file}? This can take a long time and downloads base images and packages (network).`)) return;
    problem = null;
    log = null;
    busy = "Building… (the log appears when the build ends)";
    try {
      log = { ok: true, text: await containersApi.build(bDir, bTag, file) };
      toast(`Built ${bTag.trim().toLowerCase()}`, "ok");
    } catch (e) {
      log = { ok: false, text: errorText(e) };
    } finally {
      busy = null;
    }
  }
</script>

<h4>This project's Dockerfiles</h4>
{#if problem}<div class="notice err">{problem}</div>{/if}
{#if busy}<div class="notice">{busy}</div>{/if}
<div class="row">
  <button onclick={lintAll} disabled={!!busy}>Lint project</button>
  <label class="small">Pin mode
    <select bind:value={pinMode}>
      <option value="missing_only">only unpinned images</option>
      <option value="refresh">re-resolve all (update)</option>
    </select>
  </label>
</div>
{#if rules.length}
  <details>
    <summary class="small">Lint rules ({rules.length})</summary>
    {#each rules as r (r.id)}
      <div class="small rule"><span class={r.severity}>{r.severity}</span> <span class="mono">{r.id}</span>: {r.title}<div class="faint">{r.help}</div></div>
    {/each}
    <p class="small faint">Suppress a rule for the next instruction with <span class="mono"># mn-lint ignore=rule -- why</span>, or for the file with <span class="mono"># mn-lint global ignore=rule -- why</span>.</p>
  </details>
{/if}
{#if report && totals}
  {#if !report.files.length}
    <p class="small faint">No Dockerfile or Containerfile in this project.</p>
  {:else}
    <p class="small">{totals.files} file(s): {totals.error} error(s), {totals.warning} warning(s), {totals.info} advice</p>
    {#each report.files as f (f.path)}
      {@const c = lintCounts(f.report)}
      <details open={c.error + c.warning > 0}>
        <summary class="small"><span class="mono">{f.path}</span> — {c.error} error(s), {c.warning} warning(s){#if f.report.ignored}, {f.report.ignored} ignored{/if}</summary>
        <div class="row">
          <button class="small" onclick={() => pin(f.path)} disabled={!!busy}>Pin…</button>
          <button class="ghost small" onclick={() => useForBuild(f.path)}>Use for build</button>
        </div>
        {#each f.report.findings as x (x.rule + x.line)}
          <div class="small mono" title={x.help ?? ""}><span class={x.severity}>{x.severity}</span> L{x.line} {x.rule}: {x.message}</div>
        {/each}
      </details>
    {/each}
  {/if}
{/if}

{#if pinned}
  <h4>Pin <span class="mono small">{pinned.path}</span></h4>
  {#if !pinned.out.changes.length}<p class="small faint">Nothing to pin.</p>{/if}
  {#each pinned.out.changes as ch (ch.line + ch.from)}
    <div class="small mono">L{ch.line} {ch.from} → {ch.to}</div>
  {/each}
  {#each pinned.out.failures as [r, why] (r)}
    <div class="small mono"><span class="error">not pinned</span> {r}: {why}</div>
  {/each}
  <details><summary class="small">New text</summary><pre class="mono small">{pinned.out.text}</pre></details>
  <div class="row">
    <button class="primary" onclick={savePin} disabled={!pinned.out.changes.length}>Save pinned file</button>
    <button class="ghost" onclick={() => (pinned = null)}>Discard</button>
  </div>
{/if}

<h4>Build an image</h4>
<div class="row">
  <input bind:value={bDir} placeholder="folder (empty: project root)" spellcheck="false" />
  <input bind:value={bFile} placeholder="Dockerfile" spellcheck="false" />
  <input bind:value={bTag} placeholder="tag, e.g. myapp:dev" spellcheck="false" />
  <button onclick={build} disabled={!!busy || !bTag.trim() || !!tagProblem}>Build…</button>
</div>
{#if tagProblem}<p class="small warning">{tagProblem}</p>{/if}
{#if log}
  <details open><summary class="small">{log.ok ? "Build log" : "Build failed (last lines)"}</summary><pre class="mono small" class:error={!log.ok}>{log.text}</pre></details>
{/if}

<style>
  .row { display: flex; gap: 6px; flex-wrap: wrap; align-items: center; margin: 6px 0; }
  .rule { margin: 4px 0; }
  pre { white-space: pre-wrap; max-height: 300px; overflow: auto; }
  .error { color: var(--err-fg, #d44); }
  .warning { color: var(--warn-fg, #c80); }
  .info { color: var(--cyan, #39c); }
</style>
