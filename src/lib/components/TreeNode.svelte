<script lang="ts" module>
  /** Open folders survive tree refreshes, per project (keys are `root\0path`). */
  const openDirs = new Set<string>();
</script>

<script lang="ts">
  import { onMount } from "svelte";
  import { api, type DirEntry } from "../api";
  import { app, openFile } from "../state.svelte";
  import { showMenu } from "../contextmenu.svelte";
  import { deleteEntry, pathItems, renameEntry } from "../filemenu";
  import { locks, lockPaths, lockState, unlockPaths } from "../locks.svelte";
  import Self from "./TreeNode.svelte";

  import { origins, wantOrigin } from "../origins.svelte";
  import { originBadge, originLabel } from "../provapi";
  let { entry, depth, marks }: { entry: DirEntry; depth: number; marks: Map<string, string> } = $props();
  let expanded = $state(false);
  let children = $state<DirEntry[] | null>(null);
  const dirKey = $derived(`${app.project?.root ?? ""}\u0000${entry.path}`);

  onMount(async () => {
    if (entry.is_dir && openDirs.has(dirKey)) {
      children = await api.listDir(entry.path).catch(() => []);
      expanded = true;
    }
  });

  function menu(e: MouseEvent): void {
    const ls = lockState(entry.path);
    const lockItems = !entry.is_dir && locks.system
      ? [
          "separator" as const,
          ls.kind === "mine"
            ? { label: "Release lock", action: () => unlockPaths([entry.path]) }
            : ls.kind === "other"
              ? { label: `Locked by ${ls.owner}: break lock…`, action: () => confirm(`Break ${ls.owner}'s lock on ${entry.path}? They may lose work.`) && unlockPaths([entry.path], true) }
              : { label: "Lock for editing", action: () => lockPaths([entry.path], prompt("Lock comment (optional)") ?? "") },
        ]
      : [];
    showMenu(e, [
      entry.is_dir && { label: expanded ? "Collapse" : "Expand", action: toggle },
      ...pathItems(entry.path, entry.is_dir, mark),
      ...lockItems,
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
  // Manual / AI tag of the file's last change (tree menu toggle).
  const origin = $derived(origins.show && !entry.is_dir ? origins.map[entry.path] : undefined);
  $effect(() => {
    if (origins.show && !entry.is_dir) wantOrigin(entry.path);
  });
  const lk = $derived(entry.is_dir ? { kind: "none" as const } : lockState(entry.path));

  async function toggle(): Promise<void> {
    if (!entry.is_dir) return openFile(entry.path);
    expanded = !expanded;
    if (expanded) openDirs.add(dirKey);
    else openDirs.delete(dirKey);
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
  {#if lk.kind !== "none"}<span class="lock" class:mine={lk.kind === "mine"} class:other={lk.kind === "other"} data-lock={lk.kind} title={lk.kind === "mine" ? "Locked by you" : lk.kind === "other" ? `Locked by ${lk.owner}` : "Needs a lock before editing"}>{lk.kind === "needs" ? "⊘" : "🔒"}</span>{/if}
  {#if origin}<span class="origin" title={originLabel(origin)}>{originBadge(origin)}</span>{/if}
  {#if mark}<span class="mark mono" data-m={mark}>{mark}</span>{/if}
</button>

{#if expanded && children}
  {#each children as c (c.path)}
    <Self entry={c} depth={depth + 1} {marks} />
  {/each}
{/if}

<style>
  .lock {
    font-size: 10px;
    margin-left: auto;
    opacity: 0.8;
  }
  .lock.mine {
    color: var(--green);
  }
  .lock.other {
    color: var(--red);
  }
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
  .origin {
    font-size: 0.8em;
    margin-left: 4px;
    opacity: 0.85;
  }
</style>
