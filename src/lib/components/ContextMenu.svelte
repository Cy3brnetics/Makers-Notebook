<script lang="ts">
  import { tick } from "svelte";
  import { closeMenu, menu, type MenuEntry, type MenuItem } from "../contextmenu.svelte";

  // Renders `menu` at the pointer, kept inside the window. Arrow keys move,
  // Right/Enter opens a submenu or runs an item, Left/Escape go back.
  let root: HTMLDivElement | undefined = $state();
  let pos = $state({ x: 0, y: 0 });
  let active = $state(-1);
  let sub = $state<{ index: number; x: number; y: number; active: number } | null>(null);
  let subEl: HTMLDivElement | undefined = $state();

  const items = $derived(menu.items);
  const usable = (list: MenuEntry[]) => list.map((it, i) => (it !== "separator" && !it.disabled ? i : -1)).filter((i) => i >= 0);

  $effect(() => {
    if (!menu.open) return;
    active = -1;
    sub = null;
    pos = { x: menu.x, y: menu.y };
    void tick().then(() => {
      if (!root) return;
      const r = root.getBoundingClientRect();
      pos = { x: Math.max(4, Math.min(menu.x, window.innerWidth - r.width - 4)), y: Math.max(4, Math.min(menu.y, window.innerHeight - r.height - 4)) };
      root.focus();
    });
  });

  async function openSub(i: number, el: HTMLElement): Promise<void> {
    const r = el.getBoundingClientRect();
    sub = { index: i, x: r.right - 2, y: r.top - 4, active: -1 };
    await tick();
    if (subEl) {
      const s = subEl.getBoundingClientRect();
      const x = s.right > window.innerWidth ? r.left - s.width + 2 : sub.x;
      const y = Math.min(sub.y, window.innerHeight - s.height - 4);
      sub = { ...sub, x, y };
    }
  }

  function run(it: MenuItem): void {
    if (it.disabled || it.children) return;
    closeMenu();
    void it.action?.();
  }

  function onKey(e: KeyboardEvent): void {
    const list = sub ? ((items[sub.index] as MenuItem).children ?? []) : items;
    const ok = usable(list);
    const cur = sub ? sub.active : active;
    const step = (d: number) => {
      const k = ok.indexOf(cur);
      const n = ok[(k + d + ok.length) % ok.length] ?? -1;
      if (sub) sub = { ...sub, active: n };
      else active = n;
    };
    if (e.key === "Escape") {
      e.preventDefault();
      if (sub) sub = null;
      else closeMenu();
    } else if (e.key === "ArrowDown") {
      e.preventDefault();
      step(1);
    } else if (e.key === "ArrowUp") {
      e.preventDefault();
      step(-1);
    } else if (e.key === "ArrowLeft" && sub) {
      e.preventDefault();
      sub = null;
    } else if (e.key === "ArrowRight" || e.key === "Enter") {
      e.preventDefault();
      const it = list[cur];
      if (!it || it === "separator") return;
      if (it.children && !sub) {
        const el = root?.querySelectorAll<HTMLElement>("[data-i]")[cur];
        if (el) void openSub(cur, el).then(() => sub && (sub = { ...sub, active: usable(it.children!)[0] ?? -1 }));
      } else if (e.key === "Enter") run(it);
    }
  }

  function onWindowDown(e: PointerEvent): void {
    if (!menu.open) return;
    const t = e.target as Node;
    if (root?.contains(t) || subEl?.contains(t)) return;
    closeMenu();
  }
</script>

<svelte:window onpointerdown={onWindowDown} onblur={closeMenu} onresize={closeMenu} />

{#snippet list(entries: MenuEntry[], isSub: boolean)}
  {#each entries as it, i (i)}
    {#if it === "separator"}
      <div class="sep" role="separator"></div>
    {:else}
      <button
        class="item"
        class:on={isSub ? sub?.active === i : active === i || sub?.index === i}
        class:danger={it.danger}
        role="menuitem"
        data-i={i}
        disabled={it.disabled}
        onpointerenter={(e) => {
          if (isSub) {
            if (sub) sub = { ...sub, active: i };
          } else {
            active = i;
            if (it.children) void openSub(i, e.currentTarget as HTMLElement);
            else sub = null;
          }
        }}
        onclick={(e) => (it.children && !isSub ? void openSub(i, e.currentTarget as HTMLElement) : run(it))}
      >
        <span class="check">{it.checked ? "✓" : ""}</span>
        <span class="label">{it.label}</span>
        {#if it.shortcut}<span class="kbd">{it.shortcut}</span>{/if}
        {#if it.children}<span class="arrow">▸</span>{/if}
      </button>
    {/if}
  {/each}
{/snippet}

{#if menu.open}
  <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
  <div class="menu" role="menu" tabindex="-1" bind:this={root} style:left="{pos.x}px" style:top="{pos.y}px" onkeydown={onKey} oncontextmenu={(e) => e.preventDefault()}>
    {@render list(items, false)}
  </div>
  {#if sub && items[sub.index] !== "separator"}
    <div class="menu" role="menu" tabindex="-1" bind:this={subEl} style:left="{sub.x}px" style:top="{sub.y}px" oncontextmenu={(e) => e.preventDefault()}>
      {@render list((items[sub.index] as MenuItem).children ?? [], true)}
    </div>
  {/if}
{/if}

<style>
  .menu {
    position: fixed;
    z-index: 1000;
    min-width: 200px;
    max-width: 360px;
    max-height: calc(100vh - 8px);
    overflow-y: auto;
    padding: 4px;
    background: var(--panel);
    border: 1px solid var(--border);
    border-radius: 6px;
    box-shadow: 0 8px 24px #000a;
    outline: none;
  }
  .item {
    display: flex;
    align-items: center;
    gap: 6px;
    width: 100%;
    min-height: 24px;
    padding: 2px 8px 2px 2px;
    border: none;
    border-radius: 4px;
    background: transparent;
    text-align: left;
    font-size: 12px;
    color: var(--fg);
  }
  .item.on:not(:disabled) {
    background: var(--cyan-dim);
  }
  .item:disabled {
    color: var(--fg-faint);
    opacity: 1;
  }
  .item.danger {
    color: var(--red);
  }
  .check {
    width: 14px;
    text-align: center;
    color: var(--cyan);
    flex: none;
  }
  .label {
    flex: 1;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .kbd {
    color: var(--fg-faint);
    font-size: 11px;
    font-family: var(--mono);
  }
  .arrow {
    color: var(--fg-faint);
  }
  .sep {
    height: 1px;
    background: var(--border);
    margin: 4px 6px;
  }
</style>
