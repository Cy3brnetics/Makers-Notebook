<script lang="ts">
  import { refreshLocks } from "../locks.svelte";
  import { onMount } from "svelte";
  import { api } from "../api";
  import { app, refreshGit } from "../state.svelte";
  import TreeNode from "./TreeNode.svelte";
  import { showMenu } from "../contextmenu.svelte";
  import { newFileIn, newFolderIn, undoDeleteItem } from "../filemenu";
  import { clearOrigins, origins, setShowOrigins } from "../origins.svelte";

  let { onNewFile }: { onNewFile: () => void } = $props();
  let version = $state(0);

  /** path → one-letter status, for files and (rolled up) their parent dirs. */
  const marks = $derived.by(() => {
    const m = new Map<string, string>();
    for (const f of app.git?.files ?? []) {
      const c = f.unstaged ?? f.staged;
      const letter =
        c === "new" ? (f.staged ? "A" : "U") : c === "deleted" ? "D" : c === "conflicted" ? "!" : c === "renamed" ? "R" : "M";
      m.set(f.path, letter);
      const parts = f.path.split("/");
      for (let i = 1; i < parts.length; i++) {
        const dir = parts.slice(0, i).join("/");
        if (!m.has(dir)) m.set(dir, "•");
      }
    }
    return m;
  });

  function refresh(): void {
    version++;
    clearOrigins();
    void refreshGit();
  }

  onMount(() => {
    window.addEventListener("mn:tree-refresh", refresh);
    window.addEventListener("mn:tree-refresh", refreshLocks);
    return () => {
      window.removeEventListener("mn:tree-refresh", refresh);
      window.removeEventListener("mn:tree-refresh", refreshLocks);
    };
  });
</script>

<div class="head">
  <span class="title">Files</span>
  <span class="spacer"></span>
  <button class="ghost" onclick={onNewFile} title="New file (Ctrl+K N)">＋</button>
  <button class="ghost" onclick={refresh} title="Refresh">⟳</button>
</div>

{#if app.git}
  <div class="git mono" title={app.git.upstream ?? "no upstream"}>
    <span class="branch">⎇ {app.git.branch ?? "detached"}</span>
    {#if app.git.ahead}<span title="ahead">↑{app.git.ahead}</span>{/if}
    {#if app.git.behind}<span title="behind">↓{app.git.behind}</span>{/if}
    <span class="faint">{app.git.files.length} changed</span>
  </div>
{/if}

<!-- svelte-ignore a11y_no_static_element_interactions -->
<div
  class="tree"
  oncontextmenu={(e) =>
    showMenu(e, [
      { label: "New file…", action: () => newFileIn("") },
      { label: "New folder…", action: () => newFolderIn("") },
      undoDeleteItem(),
      "separator",
      { label: "Show manual / AI tags (✋ / 🤖)", checked: origins.show, action: () => setShowOrigins(!origins.show) },
      { label: "Refresh", action: refresh },
    ])}
>
  <!-- Keyed on the project too: switching projects keeps this component
       mounted, and the listing must not survive into the next project. -->
  {#key `${app.project?.root ?? ""}\u0000${version}`}
    {#await api.listDir("") then entries}
      {#each entries as e (e.path)}
        <TreeNode entry={e} depth={0} {marks} />
      {/each}
    {:catch err}
      <p class="faint pad">{err}</p>
    {/await}
  {/key}
</div>

<style>
  .head {
    display: flex;
    align-items: center;
    padding: 4px 6px 4px 12px;
    border-bottom: 1px solid var(--border);
    min-height: var(--bar);
  }
  .title {
    font-size: 11px;
    letter-spacing: 0.08em;
    text-transform: uppercase;
    color: var(--fg-dim);
  }
  .spacer {
    flex: 1;
  }
  .git {
    display: flex;
    gap: 8px;
    padding: 6px 12px;
    font-size: 12px;
    border-bottom: 1px solid var(--border);
  }
  .branch {
    color: var(--cyan);
  }
  .tree {
    flex: 1;
    overflow: auto;
    padding: 4px 0;
  }
  .pad {
    padding: 8px 12px;
  }
</style>
