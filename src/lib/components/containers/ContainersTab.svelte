<script lang="ts">
  import { containersApi, groupTemplates, parseParams, pinsFromText, type AddFile, type LintReport, type ProfilesView, type Rendered, type TemplateInfo } from "../../containersapi";
  import { errorText, toast } from "../../state.svelte";
  import ContainerRuntime from "./ContainerRuntime.svelte";
  import ProjectDockerfiles from "./ProjectDockerfiles.svelte";

  // Library → Containers: hardened Wolfi templates (preview, params, lint, pin,
  // add to the project through a reviewed plan) and the sandbox images.
  let list = $state<TemplateInfo[]>([]);
  let sel = $state<TemplateInfo | null>(null);
  let paramsText = $state("");
  let rendered = $state<Rendered | null>(null);
  let declarative = $state<Rendered | null>(null);
  let lint = $state<LintReport | null>(null);
  let pins = $state<Record<string, string>>({});
  let dir = $state("");
  let plan = $state<AddFile[] | null>(null);
  let chosen = $state<Record<string, boolean>>({});
  let profiles = $state<ProfilesView | null>(null);
  let busy = $state<string | null>(null);
  let problem = $state<string | null>(null);
  const groups = $derived(groupTemplates(list));

  $effect(() => {
    void containersApi.templates().then((l) => (list = l), (e) => (problem = errorText(e)));
    void containersApi.profiles().then((p) => (profiles = p), () => undefined);
  });

  async function pick(t: TemplateInfo): Promise<void> {
    sel = t;
    paramsText = JSON.stringify(t.defaults, null, 2);
    rendered = null;
    declarative = null;
    lint = null;
    plan = null;
    pins = {};
    await resetParams(t);
  }

  // Prefill the params form with the template's defaults (asked fresh from the
  // backend; the catalog copy stays in place if that fails).
  async function resetParams(t: TemplateInfo): Promise<void> {
    try {
      const d = await containersApi.templateDefaults(t.id);
      if (sel?.id !== t.id) return;
      paramsText = JSON.stringify(d, null, 2);
    } catch (e) {
      problem = errorText(e);
    }
    declarative = null;
    await preview();
  }

  async function showDeclarative(): Promise<void> {
    const p = params();
    if (!p) return;
    problem = null;
    try {
      declarative = await containersApi.renderDeclarative(p);
    } catch (e) {
      declarative = null;
      problem = errorText(e);
    }
  }

  function params(): Record<string, unknown> | null {
    const p = parseParams(paramsText);
    if (typeof p === "string") {
      problem = p;
      return null;
    }
    return p;
  }

  async function preview(): Promise<void> {
    const p = params();
    if (!p) return;
    problem = null;
    try {
      rendered = await containersApi.render(p, pins);
      const df = rendered.files.find((f) => f.path === "Dockerfile");
      lint = df ? await containersApi.lint(df.text) : null;
    } catch (e) {
      problem = errorText(e);
    }
  }

  async function pin(): Promise<void> {
    const df = rendered?.files.find((f) => f.path === "Dockerfile");
    if (!df || !confirm("Pin resolves each base image to its digest over the network. Continue?")) return;
    busy = "Pinning…";
    try {
      const out = await containersApi.pinText(df.text);
      // Turn the new references into pins for the renderer (image → digest).
      Object.assign(pins, pinsFromText(out.text));
      if (out.failures.length) toast(`Not pinned: ${out.failures.map((f) => f[0]).join(", ")}`, "error");
      await preview();
    } catch (e) {
      problem = errorText(e);
    } finally {
      busy = null;
    }
  }

  async function makePlan(): Promise<void> {
    const p = params();
    if (!p) return;
    try {
      plan = await containersApi.addPlan(p, dir, pins);
      chosen = Object.fromEntries(plan.map((f) => [f.path, f.status === "new"]));
    } catch (e) {
      problem = errorText(e);
    }
  }

  async function apply(): Promise<void> {
    const p = params();
    if (!p || !plan) return;
    const paths = plan.filter((f) => chosen[f.path] && f.status !== "unchanged").map((f) => f.path);
    if (!paths.length) return;
    try {
      const w = await containersApi.addApply(p, dir, paths, pins);
      toast(`Added ${w.length} file(s): ${w.join(", ")}`, "ok");
      plan = null;
    } catch (e) {
      problem = errorText(e);
    }
  }

  async function resetCaches(): Promise<void> {
    if (!confirm("Delete this project's sandbox cache volumes (pip, npm, cargo, …)? The next sandbox runs download those packages again.")) return;
    busy = "Removing cache volumes…";
    try {
      const n = await containersApi.resetCaches();
      toast(n.length ? `Removed ${n.length} cache volume(s).` : "No cache volumes for this project.", "ok");
    } catch (e) {
      toast(errorText(e), "error");
    } finally {
      busy = null;
    }
  }

  async function removeImages(): Promise<void> {
    if (!confirm("Remove every sandbox image (mn-sandbox-*)? Sandbox runs need Prepare again, which downloads Wolfi packages (network).")) return;
    busy = "Removing sandbox images…";
    try {
      const n = await containersApi.removeImages();
      toast(n.length ? `Removed ${n.join(", ")}` : "No sandbox images to remove.", "ok");
      profiles = await containersApi.profiles();
    } catch (e) {
      toast(errorText(e), "error");
    } finally {
      busy = null;
    }
  }

  async function prepare(stack: string): Promise<void> {
    if (!confirm(`Build the ${stack} sandbox image? It downloads Wolfi packages once (network).`)) return;
    busy = `Building the ${stack} sandbox image…`;
    try {
      const r = await containersApi.prepare(stack);
      toast(r.built ? `Built ${r.tag}` : `${r.tag} is already there`, "ok");
      profiles = await containersApi.profiles();
    } catch (e) {
      toast(errorText(e), "error");
    } finally {
      busy = null;
    }
  }
</script>

<section class="group">
  <ContainerRuntime />
  {#if problem}<div class="notice err">{problem}</div>{/if}
  {#if busy}<div class="notice">{busy}</div>{/if}

  {#snippet cards(items: TemplateInfo[])}
    <div class="cards">
      {#each items as t (t.id)}
        <button class="card" class:on={sel?.id === t.id} onclick={() => void pick(t)}>
          <strong>{t.name}</strong>{#if t.declarative}<span class="badge">{t.declarative}</span>{/if}
          <span class="small faint">{t.summary}</span>
          <span class="small mono faint">runs on {t.runtime_image}</span>
        </button>
      {/each}
    </div>
  {/snippet}
  <h4>App templates</h4>
  {@render cards(groups.app)}
  <h4>Sandbox image templates</h4>
  {@render cards(groups.sandbox)}

  {#if profiles}
    <h4>Sandbox images <span class="faint small">(this project: {profiles.auto.stack})</span></h4>
    <div class="row">
      {#each profiles.profiles as p (p.stack)}
        <span class="chip">{p.stack}: {profiles.images[p.stack] ? "built" : "not built"}
          {#if !profiles.images[p.stack]}<button class="ghost small" onclick={() => prepare(p.stack)}>Prepare</button>{/if}</span>
      {/each}
    </div>
    <div class="row">
      <button class="ghost small" onclick={resetCaches} disabled={!!busy} title="Delete this project's package cache volumes">Reset caches…</button>
      <button class="ghost small" onclick={removeImages} disabled={!!busy} title="Delete all built sandbox images">Remove sandbox images…</button>
    </div>
  {/if}

  <ProjectDockerfiles />

  {#if sel}
    <h4>{sel.name}</h4>
    {#each sel.notes as n (n)}<p class="small faint">• {n}</p>{/each}
    <label class="field col"><span>Params</span><textarea class="mono" rows="10" bind:value={paramsText} spellcheck="false"></textarea></label>
    <div class="row">
      <button onclick={preview}>Preview</button>
      <button class="ghost" onclick={() => sel && void resetParams(sel)} title="Replace the params with this template's defaults">Defaults</button>
      {#if sel.declarative}<button onclick={showDeclarative} title="The same image as {sel.declarative} config">{sel.declarative} config</button>{/if}
      <button onclick={pin} disabled={!rendered}>Pin</button>
      <input bind:value={dir} placeholder="folder in the project (empty: root)" spellcheck="false" />
      <button class="primary" onclick={makePlan}>Add to project…</button>
    </div>
    {#if lint}
      <p class="small">Lint: {lint.findings.filter((f) => f.severity === "error").length} error(s), {lint.findings.filter((f) => f.severity === "warning").length} warning(s)</p>
      {#each lint.findings as f (f.rule + f.line)}<div class="small mono"><span class={f.severity}>{f.severity}</span> L{f.line} {f.rule}: {f.message}</div>{/each}
    {/if}
    {#if plan}
      <h4>Plan</h4>
      {#each plan as f (f.path)}
        <label class="small"><input type="checkbox" bind:checked={chosen[f.path]} disabled={f.status === "unchanged"} /> <span class="mono">{f.path}</span> ({f.status})</label>
        {#if f.status === "changed"}<details><summary class="small">current file differs</summary><pre class="mono small">{f.old}</pre></details>{/if}
      {/each}
      <div class="row"><button class="primary" onclick={apply}>Write the chosen files</button><button class="ghost" onclick={() => (plan = null)}>Cancel</button></div>
    {/if}
    {#if declarative}
      <h4>{sel.declarative ?? "Declarative"} config <button class="ghost small" onclick={() => (declarative = null)}>Hide</button></h4>
      {#each declarative.notes as n (n)}<p class="small faint">• {n}</p>{/each}
      {#each declarative.files as f (f.path)}
        <details open><summary class="mono small">{f.path}</summary><pre class="mono small">{f.text}</pre></details>
      {/each}
    {/if}
    {#if rendered}
      {#each rendered.files as f (f.path)}
        <details open={f.path === "Dockerfile"}><summary class="mono small">{f.path}</summary><pre class="mono small">{f.text}</pre></details>
      {/each}
    {/if}
  {/if}
</section>

<style>
  .cards { display: grid; grid-template-columns: repeat(auto-fill, minmax(220px, 1fr)); gap: 8px; }
  .card { display: flex; flex-direction: column; align-items: flex-start; gap: 2px; text-align: left; padding: 8px; }
  .card.on { outline: 2px solid var(--cyan, #39c); }
  .badge { font-size: 0.75em; margin-left: 6px; opacity: 0.8; }
  .row { display: flex; gap: 6px; flex-wrap: wrap; align-items: center; margin: 6px 0; }
  .chip { display: inline-flex; gap: 4px; align-items: center; padding: 2px 6px; border: 1px solid var(--line, #444); border-radius: 4px; }
  pre { white-space: pre-wrap; max-height: 300px; overflow: auto; }
  .error { color: var(--err-fg, #d44); }
  .warning { color: var(--warn-fg, #c80); }
</style>
