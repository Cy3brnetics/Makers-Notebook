<script lang="ts" module>
  /** Open folders survive tree refreshes. */
  const openDirs = new Set<string>();
</script>

<script lang="ts">
  import { onMount } from "svelte";
  import { api, type DirEntry } from "../api";
  import { app, openFile } from "../state.svelte";
  import { showMenu } from "../contextmenu.svelte";
  import { deleteEntry, pathItems, renameEntry } from "../filemenu";
  import Self from "./TreeNode.svelte";

  let { entry, depth, marks }: { entry: DirEntry; depth: number; marks: Map<string, string> } = $props();
  let expanded = $state(false);
  let children = $state<DirEntry[] | null>(null);

  onMount(async () => {
    if (entry.is_dir && openDirs.has(entry.path)) {
      children = await api.listDir(entry.path).catch(() => []);
      expanded = true;
    }
  });

  function menu(e: MouseEvent): void {
    showMenu(e, [
      entry.is_dir && { label: expanded ? "Collapse" : "Expand", action: toggle },
      ...pathItems(entry.path, entry.is_dir, mark),
    ]);
  }

  function key(e: KeyboardEvent): void {
    if (e.key === "F2") {
      e.preventDefault();
      void renameEntry(entry.path);
    } else if (e.key === "Delete") {
      e.preventDefault();
      void deleteEntry(entry.path, entry.is_dir);
    } else if (e.key === "ContextMenu" || (e.shiftKey && e.key === "F10")) {
      const r = (e.currentTarget as HTMLElement).getBoundingClientRect();
      menu(new MouseEvent("contextmenu", { clientX: r.left + 24, clientY: r.bottom }));
    }
  }

  const active = $derived.by(() => {
    const c = app.columns[app.focused];
    return c?.kind === "editor" && c.path === entry.path;
  });
  const mark = $derived(marks.get(entry.path));

  async function toggle(): Promise<void> {
    if (!entry.is_dir) return openFile(entry.path);
    expanded = !expanded;
    if (expanded) openDirs.add(entry.path);
    else openDirs.delete(entry.path);
    if (expanded && !children) children = await api.listDir(entry.path);
  }
</script>

<button
  class="row"
  class:active
  style:padding-left="{10 + depth * 14}px"
  onclick={toggle}
  oncontextmenu={menu}
  onkeydown={key}
  title={entry.path}
>
  <span class="icon">{entry.is_dir ? (expanded ? "▾" : "▸") : ""}</span>
  <span class="name" class:dir={entry.is_dir}>{entry.name}</span>
  {#if mark}<span class="mark mono" data-m={mark}>{mark}</span>{/if}
</button>

{#if expanded && children}
  {#each children as c (c.path)}
    <Self entry={c} depth={depth + 1} {marks} />
  {/each}
{/if}

<style>
  .row {
    width: 100%;
    border: none;
    border-radius: 0;
    background: transparent;
    gap: 4px;
    padding-right: 10px;
    min-height: 24px;
    justify-content: flex-start;
  }
  @media (pointer: coarse) {
    .row {
      min-height: var(--row);
    }
  }
  .row:hover {
    background: var(--panel-2);
  }
  .row.active {
    background: var(--cyan-dim);
    box-shadow: inset 2px 0 0 var(--cyan);
  }
  .icon {
    width: 12px;
    color: var(--fg-faint);
    flex: none;
  }
  .name {
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .dir {
    color: var(--fg);
  }
  .mark {
    margin-left: auto;
    font-size: 11px;
    color: var(--amber);
  }
  .mark[data-m="U"],
  .mark[data-m="A"] {
    color: var(--green);
  }
  .mark[data-m="D"],
  .mark[data-m="!"] {
    color: var(--red);
  }
  .mark[data-m="•"] {
    color: var(--fg-faint);
  }
</style>
