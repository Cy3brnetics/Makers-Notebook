<script lang="ts">
  import { makeHunks } from "../../hunks";
  import type { Catalog, Plan } from "../../uibuilder/types";

  // The result of uib_generate: files with their status, a diff against what
  // is on disk, notes on how to build/run, and the button that writes them.
  let { plan, catalog, busy, write, close }: { plan: Plan; catalog: Catalog; busy: boolean; write: () => void; close: () => void } = $props();
  let open = $state<string | null>(null);
  const changed = $derived(plan.files.filter((f) => f.status === "new" || f.status === "changed"));
  const target = $derived(catalog.targets.find((t) => t.id === plan.target));
  const file = $derived(plan.files.find((f) => f.path === open));
  const hunks = $derived(file && file.old !== null && file.status === "changed" ? makeHunks(file.old, file.new, 2) : []);
</script>

<div class="gen">
  <div class="bar">
    <strong>{target?.title ?? plan.target}</strong>
    <span class="faint small">→ {plan.out_dir}/</span>
    <span class="spacer"></span>
    <button class="primary small" disabled={busy || !changed.length} onclick={write}>{changed.length ? `Write ${changed.length} file${changed.length > 1 ? "s" : ""}` : "Up to date"}</button>
    <button class="ghost small" onclick={close} aria-label="Close">✕</button>
  </div>
  {#if target}<p class="faint small">{target.about} <em>Verified: {target.verified}.</em></p>{/if}
  {#each plan.problems as p, i (i)}<p class="small" class:err={p.severity === "error"} class:warn={p.severity === "warning"}>{p.at ? `${p.at}: ` : ""}{p.message}</p>{/each}
  <ul class="files">
    {#each plan.files as f (f.path)}
      <li>
        <button class="link" class:on={open === f.path} onclick={() => (open = open === f.path ? null : f.path)}>{f.path.slice(plan.out_dir.length + 1)}</button>
        <span class="st st-{f.status}">{f.status === "kept" ? "kept (yours)" : f.status}</span>
        {#if f.kept_regions.length}<span class="faint small" title={f.kept_regions.join(", ")}>keeps {f.kept_regions.length} user region{f.kept_regions.length > 1 ? "s" : ""}</span>{/if}
        {#if Object.keys(f.orphans).length}<span class="warn small" title="Saved to {f.path}.orphaned.txt on write">{Object.keys(f.orphans).length} orphaned region(s)</span>{/if}
      </li>
    {/each}
  </ul>
  {#if file}
    {#if hunks.length}
      <div class="diff mono hunks">
        {#each hunks as h (h.id)}
          <div class="hunk">
            <div class="faint">@@ line {h.oldStart + 1}</div>
            {#each h.before as l, i (i)}<div class="ctx"> {l}</div>{/each}
            {#each h.oldLines as l, i (i)}<div class="del">-{l}</div>{/each}
            {#each h.newLines as l, i (i)}<div class="add">+{l}</div>{/each}
            {#each h.after as l, i (i)}<div class="ctx"> {l}</div>{/each}
          </div>
        {/each}
      </div>
    {:else}
      <pre class="diff mono">{file.new.startsWith("\u0000") ? "(binary file)" : file.status === "kept" ? file.old : file.new}</pre>
    {/if}
  {/if}
  {#each plan.notes as n, i (i)}<p class="small note">{n}</p>{/each}
</div>

<style>
  .gen {
    display: flex;
    flex-direction: column;
    gap: 4px;
    font-size: 12px;
    border-top: 1px solid var(--border);
    padding-top: 6px;
  }
  .bar {
    display: flex;
    gap: 6px;
    align-items: center;
    flex-wrap: wrap;
  }
  .spacer {
    flex: 1;
  }
  .files {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .files li {
    display: flex;
    gap: 6px;
    align-items: center;
  }
  .link {
    background: none;
    border: none;
    padding: 0;
    color: var(--accent);
    cursor: pointer;
    font-family: var(--mono, monospace);
  }
  .link.on {
    text-decoration: underline;
  }
  .st {
    font-size: 10px;
    padding: 0 6px;
    border-radius: 999px;
    border: 1px solid var(--border-strong);
    color: var(--fg-dim);
  }
  .st-new {
    color: var(--green, #3ecf8e);
    border-color: var(--green, #3ecf8e);
  }
  .st-changed {
    color: var(--accent);
    border-color: var(--accent);
  }
  .diff {
    margin: 0;
    max-height: 320px;
    overflow: auto;
    background: var(--bg);
    border: 1px solid var(--border);
    border-radius: var(--radius);
    padding: 4px 6px;
    font-size: 11px;
    white-space: pre-wrap;
    word-break: break-word;
  }
  .hunks {
    white-space: normal;
  }
  .mono {
    font-family: var(--mono, monospace);
  }
  .hunk {
    margin-bottom: 6px;
  }
  .del {
    color: var(--red, #e5534b);
    white-space: pre-wrap;
  }
  .add {
    color: var(--green, #3ecf8e);
    white-space: pre-wrap;
  }
  .ctx {
    color: var(--fg-dim);
    white-space: pre-wrap;
  }
  .small {
    font-size: 12px;
    margin: 0;
  }
  .note {
    color: var(--fg-dim);
  }
  .err {
    color: var(--err-fg, var(--red, #e5534b));
  }
  .warn {
    color: var(--warn-fg, var(--accent-2));
  }
</style>
