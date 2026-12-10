<script lang="ts">
  import { tick } from "svelte";
  import { plansApi, type MindEdit, type MindTree } from "../../plansapi";
  import { layoutMind, neighbours, type LaidNode } from "../../plans/mindlayout";
  import { ownerBadge } from "../../plans/kanban";
  import { fitView, wheelFactor, zoomAt, type Viewport } from "../../plans/canvas";
  import { errorText, toast } from "../../state.svelte";

  // Mind-map projection: the goal in the middle, steps as branches, sub-steps
  // under their parent. Edits go back as MindEdits (add child, rename, move,
  // remove). Collapsing is a view choice and is kept in this column only.
  let { planId, version, onPick }: { planId: string; version: number; onPick: (n: number) => void } = $props();

  let tree = $state.raw<MindTree | null>(null);
  let error = $state("");
  let collapsed = $state(new Map<string, boolean>());
  let selected = $state<string>("goal");
  let editing = $state<{ id: string; text: string; mode: "rename" | "child" | "sibling" } | null>(null);
  let vp = $state<Viewport>({ panX: 0, panY: 0, zoom: 1 });
  let host: HTMLDivElement | undefined = $state();
  let fitted = false;

  const layout = $derived(tree ? layoutMind(tree, collapsed) : null);
  const sel = $derived(layout?.nodes.find((n) => n.id === selected) ?? null);

  async function load(): Promise<void> {
    try {
      tree = await plansApi.mindmap(planId);
      error = "";
      if (!fitted) {
        fitted = true;
        await tick();
        fit();
      }
    } catch (e) {
      error = errorText(e);
    }
  }

  $effect(() => {
    void version;
    void load();
  });
  $effect(() => {
    void planId;
    fitted = false;
    selected = "goal";
  });

  function fit(): void {
    if (!layout || !host) return;
    const r = host.getBoundingClientRect();
    vp = fitView([layout.bounds], r.width, r.height, 30);
  }

  async function edit(e: MindEdit): Promise<void> {
    try {
      await plansApi.mindmapEdit(planId, e);
    } catch (err) {
      toast(errorText(err), "error", 7000);
    }
    await load();
  }

  function startEdit(mode: "rename" | "child" | "sibling"): void {
    if (!sel) return;
    if (mode === "sibling" && !sel.parent) mode = "child";
    editing = { id: sel.id, text: mode === "rename" ? sel.title : "", mode };
    void tick().then(() => host?.querySelector<HTMLInputElement>(".inline")?.select());
  }

  async function commit(): Promise<void> {
    const e = editing;
    editing = null;
    if (!e || !e.text.trim()) return host?.focus();
    const node = layout?.nodes.find((n) => n.id === e.id);
    if (!node) return;
    if (e.mode === "rename") {
      if (e.text.trim() !== node.title) await edit({ edit: "rename", id: e.id, title: e.text.trim() });
    } else {
      const parent = e.mode === "child" ? e.id : (node.parent ?? "goal");
      if (e.mode === "child") collapsed = new Map(collapsed).set(e.id, false);
      await edit({ edit: "add_child", parent, title: e.text.trim() });
    }
    host?.focus();
  }

  function toggle(id: string): void {
    const n = layout?.nodes.find((x) => x.id === id);
    if (!n || !n.childCount || n.depth === 0) return;
    collapsed = new Map(collapsed).set(id, !n.collapsed);
  }

  async function remove(): Promise<void> {
    if (!sel || sel.depth === 0) return;
    if (!confirm(`Remove step "${sel.title}" from the plan?`)) return;
    const next = sel.parent ?? "goal";
    await edit({ edit: "remove", id: sel.id });
    selected = next;
  }

  async function shift(dir: -1 | 1): Promise<void> {
    if (!sel || !sel.parent || !layout) return;
    const sibs = layout.nodes.filter((n) => n.parent === sel.parent);
    const at = sibs.findIndex((n) => n.id === sel.id);
    const to = at + dir;
    if (to < 0 || to >= sibs.length) return;
    await edit({ edit: "move", id: sel.id, parent: sel.parent, index: to });
  }

  async function outdent(): Promise<void> {
    if (!sel || !layout || sel.depth < 2) return;
    const parent = layout.nodes.find((n) => n.id === sel.parent);
    if (!parent?.parent) return;
    const sibs = layout.nodes.filter((n) => n.parent === parent.parent);
    await edit({ edit: "move", id: sel.id, parent: parent.parent, index: sibs.findIndex((n) => n.id === parent.id) + 1 });
  }

  function onKey(e: KeyboardEvent): void {
    if (editing || !layout || !sel) return;
    const nb = neighbours(layout, sel.id);
    const outward = sel.side === "left" ? "ArrowLeft" : "ArrowRight";
    const inward = sel.side === "left" ? "ArrowRight" : "ArrowLeft";
    let to: string | null = null;
    if (e.altKey && (e.key === "ArrowUp" || e.key === "ArrowDown")) {
      e.preventDefault();
      void shift(e.key === "ArrowUp" ? -1 : 1);
      return;
    }
    switch (e.key) {
      case "ArrowUp":
        to = nb.prev;
        break;
      case "ArrowDown":
        to = nb.next;
        break;
      case "ArrowLeft":
      case "ArrowRight":
        if (sel.depth === 0) to = layout.nodes.find((n) => n.parent === sel.id && n.side === (e.key === "ArrowLeft" ? "left" : "right"))?.id ?? null;
        else if (e.key === outward) to = nb.firstChild;
        else if (e.key === inward) to = nb.parent;
        break;
      case "Tab":
        e.preventDefault();
        if (e.shiftKey) void outdent();
        else startEdit("child");
        return;
      case "Enter":
        e.preventDefault();
        startEdit("sibling");
        return;
      case "F2":
        e.preventDefault();
        startEdit("rename");
        return;
      case " ":
        e.preventDefault();
        toggle(sel.id);
        return;
      case "Delete":
      case "Backspace":
        e.preventDefault();
        void remove();
        return;
      default:
        return;
    }
    e.preventDefault();
    if (to) selected = to;
  }

  // ---- pan / zoom
  let pan: { x: number; y: number; px: number; py: number } | null = null;
  function onDown(e: PointerEvent): void {
    if ((e.target as HTMLElement).closest(".node, input")) return;
    host?.focus();
    pan = { x: e.clientX, y: e.clientY, px: vp.panX, py: vp.panY };
    (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
  }
  function onMove(e: PointerEvent): void {
    if (!pan) return;
    vp = { ...vp, panX: pan.px + e.clientX - pan.x, panY: pan.py + e.clientY - pan.y };
  }
  function onWheel(e: WheelEvent): void {
    e.preventDefault();
    const r = host!.getBoundingClientRect();
    vp = zoomAt(vp, e.clientX - r.left, e.clientY - r.top, wheelFactor(e.deltaY));
  }

  function nodeClick(n: LaidNode): void {
    selected = n.id;
    host?.focus();
  }

  const stepNo = (id: string): number | null => (/^s(\d+)$/.test(id) ? Number(id.slice(1)) : null);
</script>

<div class="mm">
  <div class="bar">
    <button onclick={() => startEdit("child")} disabled={!sel} title="Add a sub-step (Tab)">+ Child</button>
    <button onclick={() => startEdit("sibling")} disabled={!sel || sel.depth === 0} title="Add a step next to this one (Enter)">+ Sibling</button>
    <button onclick={() => startEdit("rename")} disabled={!sel} title="Rename (F2)">Rename</button>
    <button onclick={() => sel && toggle(sel.id)} disabled={!sel || !sel.childCount || sel.depth === 0} title="Collapse or expand (Space)">{sel?.collapsed ? "Expand" : "Collapse"}</button>
    <button onclick={() => void shift(-1)} disabled={!sel?.parent} title="Move up (Alt+↑)" aria-label="Move up">↑</button>
    <button onclick={() => void shift(1)} disabled={!sel?.parent} title="Move down (Alt+↓)" aria-label="Move down">↓</button>
    <button onclick={() => void outdent()} disabled={!sel || sel.depth < 2} title="Move out one level (Shift+Tab)">Outdent</button>
    <button class="warn" onclick={() => void remove()} disabled={!sel || sel.depth === 0} title="Remove the step (Delete)">Remove</button>
    {#if sel && stepNo(sel.id) !== null}
      <button class="ghost" onclick={() => onPick(stepNo(sel.id)!)}>Briefing</button>
    {/if}
    <span class="spacer"></span>
    <button class="ghost" onclick={fit} title="Fit to view">Fit</button>
  </div>
  {#if error}<div class="notice err">{error}</div>{/if}
  <div
    class="stage"
    bind:this={host}
    tabindex="0"
    role="tree"
    aria-label="Plan mind map. Arrows move, Tab adds a child, Enter a sibling, F2 renames, Space collapses."
    aria-activedescendant={sel ? `mm-${sel.id}` : undefined}
    onkeydown={onKey}
    onpointerdown={onDown}
    onpointermove={onMove}
    onpointerup={() => (pan = null)}
    onwheel={onWheel}
  >
    {#if layout}
      <div class="world" style="transform: translate({vp.panX}px, {vp.panY}px) scale({vp.zoom})">
        <svg class="links" aria-hidden="true">
          {#each layout.links as l (l.from + ">" + l.to)}<path d={l.d} />{/each}
        </svg>
        {#each layout.nodes as n (n.id)}
          <div
            id="mm-{n.id}"
            class="node d{Math.min(n.depth, 2)} st-{n.state ?? 'goal'}"
            class:sel={n.id === selected}
            style="left:{n.x}px;top:{n.y}px;width:{n.w}px;height:{n.h}px"
            role="treeitem"
            aria-selected={n.id === selected}
            aria-expanded={n.childCount ? !n.collapsed : undefined}
            tabindex="-1"
            onclick={() => nodeClick(n)}
            ondblclick={() => {
              selected = n.id;
              startEdit("rename");
            }}
            onkeydown={() => undefined}
          >
            {#if editing && editing.id === n.id && editing.mode === "rename"}
              <input
                class="inline"
                bind:value={editing.text}
                aria-label="Rename"
                onkeydown={(e) => {
                  e.stopPropagation();
                  if (e.key === "Enter") void commit();
                  if (e.key === "Escape") {
                    editing = null;
                    host?.focus();
                  }
                }}
                onblur={() => void commit()}
              />
            {:else}
              {#if n.who}<span class="who who-{n.who}">{ownerBadge(n.who)}</span>{/if}
              <span class="t">{n.title}</span>
              {#if n.childCount && n.depth > 0}
                <button class="tog ghost" onclick={(e) => (e.stopPropagation(), toggle(n.id))} aria-label={n.collapsed ? "Expand" : "Collapse"} tabindex="-1">{n.collapsed ? `+${n.childCount}` : "−"}</button>
              {/if}
            {/if}
          </div>
          {#if editing && editing.id === n.id && editing.mode !== "rename"}
            <input
              class="inline new"
              style="left:{n.side === 'left' ? n.x - 200 : n.x + n.w + 16}px;top:{editing.mode === 'child' ? n.y : n.y + n.h + 8}px"
              bind:value={editing.text}
              placeholder={editing.mode === "child" ? "New sub-step" : "New step"}
              aria-label={editing.mode === "child" ? "New sub-step title" : "New step title"}
              onkeydown={(e) => {
                e.stopPropagation();
                if (e.key === "Enter") void commit();
                if (e.key === "Escape") {
                  editing = null;
                  host?.focus();
                }
              }}
              onblur={() => void commit()}
            />
          {/if}
        {/each}
      </div>
    {/if}
  </div>
</div>

<style>
  .mm {
    display: flex;
    flex-direction: column;
    height: 100%;
    min-height: 0;
  }
  .bar {
    display: flex;
    gap: 4px;
    flex-wrap: wrap;
    align-items: center;
    padding: 8px 10px;
    border-bottom: 1px solid var(--border);
  }
  .spacer {
    flex: 1;
  }
  .stage {
    position: relative;
    flex: 1;
    min-height: 0;
    overflow: hidden;
    background: var(--bg);
    cursor: grab;
    touch-action: none;
  }
  .stage:focus-visible {
    outline: 2px solid var(--cyan);
    outline-offset: -2px;
  }
  .world {
    position: absolute;
    left: 0;
    top: 0;
    transform-origin: 0 0;
  }
  .links {
    position: absolute;
    left: 0;
    top: 0;
    width: 1px;
    height: 1px;
    overflow: visible;
  }
  .links path {
    fill: none;
    stroke: var(--border-strong);
    stroke-width: 1.5;
  }
  .node {
    position: absolute;
    display: flex;
    align-items: center;
    gap: 5px;
    padding: 0 8px;
    font-size: 12px;
    background: var(--panel);
    border: 1px solid var(--border-strong);
    border-radius: 15px;
    cursor: pointer;
    white-space: nowrap;
    color: var(--fg);
  }
  .node.d0 {
    font-weight: 600;
    background: var(--cyan-dim);
    color: var(--accent-fg);
    border-color: var(--accent);
    justify-content: center;
  }
  .node.st-done,
  .node.st-skipped {
    color: var(--fg-dim);
    text-decoration: line-through;
    text-decoration-color: var(--fg-faint);
  }
  .node.st-blocked {
    border-color: var(--red);
  }
  .node.st-doing {
    border-color: var(--accent);
  }
  .node.sel {
    outline: 2px solid var(--cyan);
    outline-offset: 1px;
  }
  .t {
    overflow: hidden;
    text-overflow: ellipsis;
    flex: 1;
  }
  .who {
    font-size: 9px;
    font-weight: 600;
    padding: 0 4px;
    border-radius: 6px;
    border: 1px solid var(--border-strong);
    color: var(--fg-dim);
    text-decoration: none;
  }
  .who-ai {
    color: var(--accent-fg);
    background: var(--cyan-dim);
  }
  .who-both {
    color: var(--warn-fg);
    background: var(--amber-dim);
  }
  .tog {
    min-height: 0;
    height: 18px;
    padding: 0 4px;
    font-size: 10px;
  }
  .inline {
    width: 100%;
    min-height: 22px;
    font-size: 12px;
  }
  .inline.new {
    position: absolute;
    width: 190px;
    z-index: 2;
  }
</style>
