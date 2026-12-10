<script lang="ts">
  import Self from "./FlowBlockList.svelte";
  import { CATEGORY_VAR, NODE_MIME, nodeTitle, spec, summary } from "../../flow/catalog";
  import type { Block, Slot } from "../../flow/blocks";
  import type { RunView } from "../../flow/debug";
  import { findNode } from "../../flow/graph";
  import type { Flow } from "../../flow/types";

  // One list of blocks (a script's stack, or the inside of a mouth), with
  // drop slots between blocks. Recursive for C blocks and branches.

  let {
    blocks,
    script,
    path,
    flow,
    run,
    selected,
    readonly,
    ondrop,
    onremove,
    onnudge,
    onselect,
  }: {
    blocks: Block[];
    script: number;
    path: [number, number][];
    flow: Flow;
    run: RunView;
    selected: string | null;
    readonly: boolean;
    ondrop: (to: Slot, data: { from?: Slot; type?: string }) => void;
    onremove: (at: Slot) => void;
    onnudge: (at: Slot, dir: -1 | 1) => void;
    onselect: (id: string | null) => void;
  } = $props();

  let over = $state<number | null>(null);
  const slot = (index: number): Slot => ({ script, path, index });

  function dragStart(e: DragEvent, i: number): void {
    e.stopPropagation();
    e.dataTransfer?.setData("application/x-mn-flow-block", JSON.stringify(slot(i)));
    if (e.dataTransfer) e.dataTransfer.effectAllowed = "move";
  }

  function accepts(e: DragEvent): boolean {
    const t = e.dataTransfer?.types ?? [];
    return t.includes("application/x-mn-flow-block") || t.includes(NODE_MIME);
  }

  function drop(e: DragEvent, index: number): void {
    over = null;
    if (readonly || !accepts(e)) return;
    e.preventDefault();
    e.stopPropagation();
    const raw = e.dataTransfer?.getData("application/x-mn-flow-block");
    const type = e.dataTransfer?.getData(NODE_MIME);
    if (raw) ondrop(slot(index), { from: JSON.parse(raw) as Slot });
    else if (type) ondrop(slot(index), { type });
  }

  function key(e: KeyboardEvent, i: number, id: string): void {
    if (e.target !== e.currentTarget) return;
    if ((e.key === "Delete" || e.key === "Backspace") && !readonly) {
      e.preventDefault();
      onremove(slot(i));
    } else if (e.altKey && (e.key === "ArrowUp" || e.key === "ArrowDown") && !readonly) {
      e.preventDefault();
      onnudge(slot(i), e.key === "ArrowUp" ? -1 : 1);
    } else if (e.key === "Enter" || e.key === " ") {
      e.preventDefault();
      onselect(id);
    }
  }
</script>

{#snippet gap(index: number)}
  <div
    class="gap"
    class:over={over === index}
    role="presentation"
    ondragover={(e) => {
      if (accepts(e) && !readonly) {
        e.preventDefault();
        over = index;
      }
    }}
    ondragleave={() => (over = null)}
    ondrop={(e) => drop(e, index)}
  ></div>
{/snippet}

<div class="list">
  {#each blocks as b, i (b.node)}
    {@render gap(i)}
    {@const n = findNode(flow, b.node)}
    {@const s = n ? spec(n.type) : undefined}
    {@const st = run.nodes[b.node]?.state ?? "idle"}
    <div
      class="block {b.shape} {st}"
      class:selected={selected === b.node}
      class:disabled={n?.disabled}
      style="--cat: {s ? CATEGORY_VAR[s.category] : 'var(--fg-faint)'}"
      draggable={!readonly}
      ondragstart={(e) => dragStart(e, i)}
      role="button"
      tabindex="0"
      aria-pressed={selected === b.node}
      aria-label="{n ? nodeTitle(n) : b.node} block{st !== 'idle' ? `, ${st}` : ''}. Alt+Up or Alt+Down moves it, Delete removes it."
      onclick={(e) => {
        e.stopPropagation();
        onselect(b.node);
      }}
      onkeydown={(e) => key(e, i, b.node)}
    >
      <div class="face">
        <span class="name">{n ? nodeTitle(n) : b.node}</span>
        {#if n}<span class="sum">{summary(n)}</span>{/if}
        {#if s?.category === "ai"}<span class="ai">AI</span>{/if}
      </div>
      {#each b.mouths as m, mi (m.port)}
        <div class="mouth">
          <div class="mlabel">{m.label}</div>
          <div class="inner">
            <Self blocks={m.blocks} {script} path={[...path, [i, mi]]} {flow} {run} {selected} {readonly} {ondrop} {onremove} {onnudge} {onselect} />
            {#if m.feeds}<span class="feeds" title="This branch's end is the loop's result">↩ back to the loop</span>{/if}
          </div>
        </div>
      {/each}
      {#if b.mouths.length}<div class="foot"></div>{/if}
      {#if b.feeds}<span class="feeds" title="This block's result goes back into the loop (next round / collected)">↩ back to the loop</span>{/if}
    </div>
  {/each}
  {@render gap(blocks.length)}
</div>

<style>
  .list {
    display: flex;
    flex-direction: column;
    min-width: 160px;
  }
  .gap {
    height: 6px;
    margin: 1px 0;
    border-radius: 3px;
  }
  .gap.over {
    height: 14px;
    background: color-mix(in srgb, var(--accent) 35%, transparent);
  }
  .block {
    position: relative;
    display: flex;
    flex-direction: column;
    align-self: flex-start;
    min-width: 200px;
    max-width: 520px;
    border-radius: var(--flow-radius, 6px);
    background: var(--cat);
    color: var(--on-accent);
    cursor: grab;
    box-shadow: 0 2px 0 color-mix(in srgb, var(--cat) 60%, #000);
  }
  .block::before {
    /* the notch a block snaps into */
    content: "";
    position: absolute;
    left: 18px;
    top: 0;
    width: 22px;
    height: 5px;
    border-radius: 0 0 5px 5px;
    background: color-mix(in srgb, var(--bg) 70%, transparent);
  }
  .block.cap {
    border-bottom-left-radius: 2px;
    border-bottom-right-radius: 2px;
  }
  .block.selected {
    outline: 3px solid var(--fg);
    outline-offset: 1px;
  }
  .block:focus-visible {
    outline: 3px solid var(--accent);
    outline-offset: 2px;
  }
  .block.disabled {
    opacity: 0.55;
  }
  .block.running {
    box-shadow: 0 0 0 3px color-mix(in srgb, var(--flow-pulse) 60%, transparent);
  }
  .block.error {
    outline: 2px solid var(--red);
  }
  .block.paused,
  .block.waiting {
    outline: 2px dashed var(--accent-2);
  }
  .face {
    display: flex;
    align-items: baseline;
    gap: 8px;
    padding: 8px 10px 7px;
    font-weight: 600;
    font-size: 12px;
  }
  .sum {
    font-weight: 400;
    opacity: 0.9;
    font-family: var(--mono);
    font-size: 11px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    max-width: 300px;
  }
  .ai {
    font-size: 9px;
    padding: 0 4px;
    border-radius: 3px;
    background: color-mix(in srgb, #000 25%, transparent);
  }
  .mouth {
    display: flex;
    flex-direction: column;
  }
  .mlabel {
    padding: 0 10px 2px;
    font-size: 11px;
    opacity: 0.9;
  }
  .inner {
    margin-left: 14px;
    padding: 4px 6px 6px;
    min-height: 28px;
    background: var(--bg);
    border-radius: 0 6px 6px 0;
    color: var(--fg);
  }
  .foot {
    height: 10px;
  }
  .feeds {
    display: inline-block;
    margin: 2px 0 0 4px;
    font-size: 10px;
    font-weight: 600;
    color: var(--fg-dim);
  }
  .block > .feeds {
    position: absolute;
    right: -128px;
    top: 8px;
    width: 120px;
  }
</style>
