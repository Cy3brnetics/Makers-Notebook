<script lang="ts">
  import FlowBlockList from "./FlowBlockList.svelte";
  import { CATEGORY_VAR, NODE_MIME, nodeTitle, spec, summary } from "../../flow/catalog";
  import { blockAt, dropBlock, fromBlocks, insertBlock, moveBlock, newBlock, removeBlock, toBlocks, type Script, type Slot } from "../../flow/blocks";
  import type { RunView } from "../../flow/debug";
  import { addNode, findNode, layoutNew } from "../../flow/graph";
  import type { Flow } from "../../flow/types";

  // Block mode: the same flow as Scratch-style scripts for beginners. Events
  // sit on top, actions stack below, loops and try/retry are C blocks that
  // hold their body, ifs have a mouth per branch. Drag blocks (or palette
  // items) between blocks; every change is written back as wires.
  let {
    flow,
    run,
    selected,
    readonly = false,
    onchange,
    onselect,
    onopennodes,
  }: {
    flow: Flow;
    run: RunView;
    selected: string | null;
    readonly?: boolean;
    onchange: (f: Flow) => void;
    onselect: (id: string | null) => void;
    onopennodes: () => void;
  } = $props();

  const view = $derived(toBlocks(flow));
  let error = $state("");

  function commit(base: Flow, scripts: Script[]): void {
    onchange(layoutNew(fromBlocks(base, scripts)));
    error = "";
  }

  function fail(e: unknown): void {
    error = e instanceof Error ? e.message : String(e);
    setTimeout(() => (error = ""), 4000);
  }

  /** Add a node from the palette: triggers start a new script, other nodes go
   *  after the selected block (or at the end of the first script). */
  export function addType(type: string): void {
    if (!view.ok || readonly) return;
    try {
      const s = spec(type);
      const created = addNode(flow, type, { at: [0, 0] });
      if (s?.category === "trigger") {
        commit(created.flow, [...view.scripts, { hats: [created.id], blocks: [] }]);
      } else {
        const at = selected ? findSlot(view.scripts, selected) : null;
        const slot: Slot = at ? { ...at, index: at.index + 1 } : { script: 0, path: [], index: view.scripts[0]?.blocks.length ?? 0 };
        const scripts = view.scripts.length ? view.scripts : [{ hats: [], blocks: [] }];
        commit(created.flow, insertBlock(scripts, slot, newBlock(created.flow, created.id)));
      }
      onselect(created.id);
    } catch (e) {
      fail(e);
    }
  }

  function findSlot(scripts: Script[], id: string): Slot | null {
    const walk = (list: Script["blocks"], script: number, path: [number, number][]): Slot | null => {
      for (let i = 0; i < list.length; i++) {
        if (list[i].node === id) return { script, path, index: i };
        for (let m = 0; m < list[i].mouths.length; m++) {
          const r = walk(list[i].mouths[m].blocks, script, [...path, [i, m]]);
          if (r) return r;
        }
      }
      return null;
    };
    for (let s = 0; s < scripts.length; s++) {
      const r = walk(scripts[s].blocks, s, []);
      if (r) return r;
    }
    return null;
  }

  function onDrop(to: Slot, data: { from?: Slot; type?: string }): void {
    if (!view.ok || readonly) return;
    try {
      if (data.from) {
        const moved = dropBlock(view.scripts, data.from, to);
        if (moved) commit(flow, moved);
      } else if (data.type) {
        const created = addNode(flow, data.type, { at: [0, 0] });
        if (spec(data.type)?.category === "trigger") {
          commit(created.flow, [...view.scripts, { hats: [created.id], blocks: [] }]);
        } else {
          commit(created.flow, insertBlock(view.scripts, to, newBlock(created.flow, created.id)));
        }
        onselect(created.id);
      }
    } catch (e) {
      fail(e);
    }
  }

  function onRemove(at: Slot): void {
    if (!view.ok) return;
    try {
      commit(flow, removeBlock(view.scripts, at).scripts);
      onselect(null);
    } catch (e) {
      fail(e);
    }
  }

  function onNudge(at: Slot, dir: -1 | 1): void {
    if (!view.ok) return;
    const target = at.index + dir;
    if (target < 0 || !blockAt(view.scripts, { ...at, index: target })) return;
    try {
      commit(flow, moveBlock(view.scripts, at, { ...at, index: target }));
    } catch (e) {
      fail(e);
    }
  }

  function removeHat(script: number, hat: string): void {
    if (!view.ok || readonly) return;
    commit(
      flow,
      view.scripts.map((s, i) => (i === script ? { ...s, hats: s.hats.filter((h) => h !== hat) } : s)),
    );
    onselect(null);
  }

  function dropOnHat(e: DragEvent, script: number): void {
    const type = e.dataTransfer?.getData(NODE_MIME);
    if (!type || readonly || !view.ok || spec(type)?.category !== "trigger") return;
    e.preventDefault();
    const created = addNode(flow, type, { at: [0, 0] });
    commit(
      created.flow,
      view.scripts.map((s, i) => (i === script ? { ...s, hats: [...s.hats, created.id] } : s)),
    );
  }
</script>

<div class="blocks" role="region" aria-label="Block view">
  {#if !view.ok}
    <div class="nottree">
      <p><b>This flow does not fit in blocks.</b> {view.reason}</p>
      <button class="primary" onclick={onopennodes}>Open in node view</button>
      {#if view.at && findNode(flow, view.at)}<button class="ghost" onclick={() => onselect(view.at ?? null)}>Show {view.at}</button>{/if}
    </div>
  {:else}
    {#if error}<p class="err" role="alert">{error}</p>{/if}
    {#if !view.scripts.length}
      <p class="hint">Empty. Add an event from Triggers in the palette, then stack actions under it.</p>
    {/if}
    {#each view.scripts as sc, si (si)}
      <div class="script">
        {#if sc.hats.length}
          <div
            class="hats"
            role="presentation"
            ondragover={(e) => {
              if (e.dataTransfer?.types.includes(NODE_MIME)) e.preventDefault();
            }}
            ondrop={(e) => dropOnHat(e, si)}
          >
            {#each sc.hats as h (h)}
              {@const t = findNode(flow, h)}
              <div
                class="hat"
                class:selected={selected === h}
                style="--cat: {CATEGORY_VAR.trigger}"
                role="button"
                tabindex="0"
                aria-label="When {t ? nodeTitle(t) : h}. Delete removes it."
                onclick={() => onselect(h)}
                onkeydown={(e) => {
                  if (e.key === "Enter" || e.key === " ") {
                    e.preventDefault();
                    onselect(h);
                  } else if (e.key === "Delete" || e.key === "Backspace") {
                    e.preventDefault();
                    removeHat(si, h);
                  }
                }}
              >
                <span class="when">when</span>
                <span class="name">{t ? nodeTitle(t) : h}</span>
                {#if t}<span class="sum">{summary(t)}</span>{/if}
              </div>
            {/each}
            {#if sc.hats.length > 1}<span class="or">(any of these)</span>{/if}
          </div>
        {:else}
          <div class="loose">no event: runs only as part of a test</div>
        {/if}
        <FlowBlockList blocks={sc.blocks} script={si} path={[]} {flow} {run} {selected} {readonly} ondrop={onDrop} onremove={onRemove} onnudge={onNudge} {onselect} />
      </div>
    {/each}
  {/if}
</div>

<style>
  .blocks {
    flex: 1;
    min-height: 0;
    overflow: auto;
    padding: 16px 16px 40px;
    display: flex;
    flex-wrap: wrap;
    align-content: flex-start;
    gap: 28px 40px;
    background: var(--bg);
  }
  .script {
    display: flex;
    flex-direction: column;
    gap: 2px;
    padding-right: 130px;
  }
  .hats {
    display: flex;
    flex-direction: column;
    gap: 3px;
  }
  .hat {
    align-self: flex-start;
    display: flex;
    gap: 8px;
    align-items: baseline;
    min-width: 200px;
    padding: 12px 12px 8px;
    border-radius: 18px 18px 6px 6px;
    background: var(--cat);
    color: var(--on-accent);
    font-size: 12px;
    font-weight: 600;
    cursor: pointer;
    box-shadow: 0 2px 0 color-mix(in srgb, var(--cat) 60%, #000);
  }
  .hat.selected {
    outline: 3px solid var(--fg);
  }
  .hat:focus-visible {
    outline: 3px solid var(--accent);
  }
  .when {
    font-weight: 400;
    opacity: 0.85;
  }
  .sum {
    font-weight: 400;
    font-family: var(--mono);
    font-size: 11px;
    opacity: 0.9;
  }
  .or,
  .loose {
    font-size: 11px;
    color: var(--fg-faint);
  }
  .nottree,
  .hint {
    max-width: 520px;
    color: var(--fg-dim);
  }
  .nottree {
    padding: 12px;
    border: 1px dashed var(--border-strong);
    border-radius: var(--radius);
    display: flex;
    flex-direction: column;
    gap: 8px;
    align-items: flex-start;
  }
  .err {
    width: 100%;
    margin: 0;
    color: var(--err-fg);
  }
</style>
