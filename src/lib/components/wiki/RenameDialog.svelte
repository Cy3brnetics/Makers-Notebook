<script lang="ts">
  // Rename/move or promote a page: always a dry run first, showing every file
  // that would change, grouped by project and source; sources that do not
  // allow writes are listed (their links will break) but never touched.
  import { onMount } from "svelte";
  import { errorText, toast } from "../../state.svelte";
  import { wikiApi } from "../../wiki/api";
  import { diffSegments, summarize, targetPath, validateName } from "../../wiki/rename";
  import type { PageRef, Plan, PromoteRequest, RenameRequest, Tree } from "../../wiki/types";

  let { mode, page, trees, onclose, ondone }: { mode: "rename" | "promote"; page: PageRef; trees: Tree[]; onclose: () => void; ondone: (to: PageRef | null) => void } = $props();

  const tree = $derived(trees.find((t) => t.source === page.source));
  const initialName = () => page.path.split("/").pop()!.replace(/\.md$/i, "");
  let name = $state(initialName());
  let retitle = $state(true);
  let stub = $state(false);
  let dest = $state("");
  let folder = $state("");
  let pmode = $state<"move" | "copy">("move");
  let plan = $state<Plan | null>(null);
  let error = $state("");
  let busy = $state(false);
  let inputEl: HTMLInputElement | undefined = $state();

  const vaults = $derived(trees.filter((t) => t.kind === "Vault" && t.source !== page.source));
  const nameError = $derived(mode === "rename" ? validateName(name) : null);
  const summary = $derived(plan ? summarize(plan) : null);

  function renameReq(): RenameRequest {
    return { from: page, to: { source: page.source, path: targetPath(page.path, name, tree?.github_style ?? false) }, retitle, leave_stub: stub };
  }
  function promoteReq(): PromoteRequest {
    return { page, dest_source: dest, folder: folder.trim() || null, mode: pmode };
  }

  async function previewPlan(): Promise<void> {
    if (nameError || (mode === "promote" && !dest)) return;
    busy = true;
    try {
      plan = mode === "rename" ? await wikiApi.renamePreview(renameReq()) : await wikiApi.promotePreview(promoteReq());
      error = "";
    } catch (e) {
      plan = null;
      error = errorText(e);
    } finally {
      busy = false;
    }
  }

  async function apply(): Promise<void> {
    if (!plan) return;
    busy = true;
    try {
      const r = mode === "rename" ? await wikiApi.renameApply(renameReq(), plan.fingerprint) : await wikiApi.promoteApply(promoteReq(), plan.fingerprint);
      toast(`${mode === "rename" ? "Renamed" : "Promoted"}: ${r.edited.length} file(s) updated${r.skipped.length ? `, ${r.skipped.length} left unchanged (writes not allowed)` : ""}`, "ok", 6000);
      ondone(r.moved[0] ?? r.created[0] ?? null);
    } catch (e) {
      error = errorText(e);
      plan = null;
    } finally {
      busy = false;
    }
  }

  function keydown(e: KeyboardEvent): void {
    if (e.key === "Escape") {
      e.stopPropagation();
      onclose();
    } else if (e.key === "Enter" && (e.ctrlKey || e.metaKey) && plan) {
      e.preventDefault();
      void apply();
    }
  }

  onMount(() => {
    dest = vaults[0]?.source ?? "";
    inputEl?.focus();
    inputEl?.select();
  });
</script>

<div class="backdrop" role="presentation" onclick={(e) => e.target === e.currentTarget && onclose()}>
  <div class="dlg" role="dialog" aria-modal="true" aria-labelledby="rd-title" tabindex="-1" onkeydown={keydown}>
    <h2 id="rd-title">{mode === "rename" ? "Rename page" : "Promote to a shared wiki"}</h2>
    <p class="faint small">{page.source}:{page.path}</p>
    {#if mode === "rename"}
      <div class="row">
        <label for="rd-name" class="dim">New name</label>
        <input id="rd-name" class="wide" bind:this={inputEl} bind:value={name} oninput={() => (plan = null)} onkeydown={(e) => e.key === "Enter" && !e.ctrlKey && (e.preventDefault(), previewPlan())} />
      </div>
      <p class="faint small">→ {targetPath(page.path, name, tree?.github_style ?? false)} &nbsp; (a name with “/” moves it)</p>
      {#if nameError}<p class="bad small">{nameError}</p>{/if}
      <div class="row">
        <label class="small"><input type="checkbox" bind:checked={retitle} onchange={() => (plan = null)} /> update the page title</label>
        <label class="small"><input type="checkbox" bind:checked={stub} onchange={() => (plan = null)} /> leave a stub at the old name</label>
      </div>
    {:else}
      {#if !vaults.length}<p class="notice warn">Add a shared folder (Sources → Add folder) to promote pages into.</p>{/if}
      <div class="row">
        <label for="rd-dest" class="dim">Shared wiki</label>
        <select id="rd-dest" bind:value={dest} onchange={() => (plan = null)}>
          {#each vaults as v (v.source)}<option value={v.source}>{v.name}</option>{/each}
        </select>
        <label for="rd-folder" class="dim">Folder</label>
        <input id="rd-folder" bind:value={folder} placeholder="(top level)" oninput={() => (plan = null)} />
      </div>
      <div class="row small">
        <label><input type="radio" bind:group={pmode} value="move" onchange={() => (plan = null)} /> Move (links rewritten, stub left behind)</label>
        <label><input type="radio" bind:group={pmode} value="copy" onchange={() => (plan = null)} /> Copy (original keeps a “Shared copy” link)</label>
      </div>
    {/if}
    {#if error}<p class="notice err">{error}</p>{/if}
    {#if plan && summary}
      <div class="plan">
        <p><strong>{plan.summary}</strong></p>
        <p class="small">
          {summary.files} file(s), {summary.links} link(s) will change{summary.projects > 1 ? ` across ${summary.projects} projects/wikis` : ""}.
          {#if summary.blockedFiles}<span class="bad">{summary.blockedFiles} file(s) with {summary.blockedLinks} link(s) in sources without write permission stay unchanged.</span>{/if}
        </p>
        {#each plan.moves as m (m.from.path)}<div class="small mono">move {m.from.source}:{m.from.path} → {m.to.source}:{m.to.path}{m.stub ? " (stub left)" : ""}</div>{/each}
        {#each plan.creates as c (c.at.path)}<div class="small mono">create {c.at.source}:{c.at.path}</div>{/each}
        {#each summary.groups as g (g.key)}
          <details open={!g.blocked}>
            <summary class:bad={g.blocked}>{g.project ? `${g.project} · ` : ""}{g.sourceName} — {g.files.length} file(s), {g.links} link(s){g.blocked ? " — writes not allowed, not changed" : ""}</summary>
            {#each g.files as f (f.path)}
              <div class="file">
                <div class="mono small">{f.path}</div>
                {#each f.changes as c (c.line)}
                  {@const d = diffSegments(c)}
                  <div class="ln"><span class="no">{c.line}</span><span class="del">−{#each d.before as s, k (k)}<span class:hl={s.kind !== "same"}>{s.text}</span>{/each}</span></div>
                  <div class="ln"><span class="no"></span><span class="add">+{#each d.after as s, k (k)}<span class:hl={s.kind !== "same"}>{s.text}</span>{/each}</span></div>
                {/each}
              </div>
            {/each}
          </details>
        {/each}
        {#each plan.warnings as w, i (i)}<p class="amber small">⚠ {w}</p>{/each}
      </div>
    {/if}
    <div class="row end">
      <button class="ghost" onclick={onclose}>Cancel</button>
      <button onclick={previewPlan} disabled={busy || !!nameError || (mode === "promote" && !dest)}>Preview changes</button>
      <button class="primary" onclick={apply} disabled={busy || !plan || !summary?.canApply} title="Ctrl+Enter">Apply</button>
    </div>
  </div>
</div>

<style>
  .backdrop {
    position: fixed;
    inset: 0;
    background: rgb(0 0 0 / 0.4);
    display: grid;
    place-items: center;
    z-index: 50;
  }
  .dlg {
    width: min(760px, 94vw);
    max-height: 88vh;
    overflow: auto;
    background: var(--panel);
    border: 1px solid var(--border);
    border-radius: var(--radius-lg, 8px);
    padding: 14px 16px;
    box-shadow: var(--shadow, 0 8px 30px rgb(0 0 0 / 0.3));
  }
  h2 {
    font-size: 15px;
    margin: 0 0 2px;
  }
  .wide {
    flex: 1;
  }
  .small {
    font-size: 12px;
  }
  .plan {
    margin-top: 10px;
    border-top: 1px solid var(--border);
    padding-top: 6px;
  }
  .file {
    margin: 4px 0 8px 10px;
  }
  .ln {
    font-family: var(--mono);
    font-size: 11.5px;
    white-space: pre-wrap;
    word-break: break-all;
    display: flex;
    gap: 6px;
  }
  .no {
    width: 32px;
    text-align: right;
    color: var(--fg-faint);
    flex: none;
  }
  .del {
    color: var(--red);
  }
  .add {
    color: var(--green);
  }
  .hl {
    background: color-mix(in srgb, currentColor 18%, transparent);
    border-radius: 2px;
  }
  .mono {
    font-family: var(--mono);
  }
  .end {
    justify-content: flex-end;
    margin-top: 12px;
  }
  summary {
    cursor: pointer;
    font-size: 12.5px;
    margin-top: 6px;
  }
</style>
