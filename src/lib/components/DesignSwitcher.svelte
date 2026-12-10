<script lang="ts">
  import { DESIGNS, design, setDesign, type Design } from "../design.svelte";

  // Top-bar button that opens a picker of interface designs. Each card is a
  // small schematic of that design's layout drawn in its own colours.
  let { shortcut }: { shortcut: string } = $props();
  let open = $state(false);
  let root: HTMLDivElement | undefined = $state();

  const active = $derived(DESIGNS.find((d) => d.id === design.id) ?? DESIGNS[0]);

  function pick(d: Design): void {
    setDesign(d.id);
  }

  function onKey(e: KeyboardEvent): void {
    if (e.key === "Escape") {
      open = false;
      root?.querySelector<HTMLButtonElement>(".trigger")?.focus();
      return;
    }
    const dir = e.key === "ArrowRight" || e.key === "ArrowDown" ? 1 : e.key === "ArrowLeft" || e.key === "ArrowUp" ? -1 : 0;
    if (!dir) return;
    e.preventDefault();
    const cards = [...(root?.querySelectorAll<HTMLButtonElement>(".card") ?? [])];
    const i = cards.indexOf(document.activeElement as HTMLButtonElement);
    cards[(i + dir + cards.length) % cards.length]?.focus();
  }
</script>

<svelte:window onpointerdown={(e) => open && !root?.contains(e.target as Node) && (open = false)} />

<div class="ds" bind:this={root}>
  <button class="ghost trigger" onclick={() => (open = !open)} title="Interface design: {active.name}. {shortcut} switches to the next one." aria-haspopup="dialog" aria-expanded={open} data-design-switch>
    <span class="chips" aria-hidden="true">
      <i style:background={active.swatch[3]}></i><i style:background={active.swatch[4]}></i><i style:background={active.swatch[2]}></i>
    </span>
    <span class="nm">{active.name}</span>
  </button>

  {#if open}
    <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
    <div class="pop" role="dialog" aria-label="Interface design" tabindex="-1" onkeydown={onKey}>
      <div class="hd">
        <strong>Interface design</strong>
        <span class="faint"><kbd>{shortcut}</kbd> next</span>
      </div>
      <div class="cards">
        {#each DESIGNS as d (d.id)}
          {@const [bg, panel, fg, a1, a2] = d.swatch}
          {@const cards = d.id !== "classic" && d.id !== "tty"}
          <button class="card" class:on={d.id === design.id} onclick={() => pick(d)} aria-pressed={d.id === design.id} data-design-id={d.id}>
            <span class="thumb" class:tree-right={d.tree === "right"} style:background={bg} style:color={fg} style:--p={panel} style:--a={a1} style:--b={a2} style:--r={d.id === "studio" ? "3px" : d.id === "paper" ? "1.5px" : "0px"}>
              <span class="t-top"><i class="dot"></i><i class="bar"></i>{#if d.id === "studio"}<i class="pill"></i>{/if}</span>
              <span class="t-body" class:gaps={cards}>
                <span class="t-rail {d.id}"><i></i><i></i><i></i><i></i></span>
                <span class="t-tree">
                  <i class="ln"></i><i class="ln s"></i><i class="ln s"></i><i class="ln"></i>
                </span>
                <span class="t-col"><i class="h"></i><i class="ln"></i><i class="ln s"></i><i class="ln"></i></span>
                <span class="t-col"><i class="h on"></i><i class="ln s"></i><i class="ln"></i><i class="ln s"></i></span>
              </span>
            </span>
            <span class="meta">
              <strong>{d.name}</strong>
              <span class="tag">{d.scheme}</span>
            </span>
            <span class="about">{d.about}</span>
          </button>
        {/each}
      </div>
    </div>
  {/if}
</div>

<style>
  .ds {
    position: relative;
    flex: none;
  }
  .trigger {
    gap: 7px;
    padding: 0 8px;
  }
  .chips {
    display: flex;
  }
  .chips i {
    width: 9px;
    height: 9px;
    margin-left: -3px;
    border-radius: 50%;
    border: 1px solid var(--panel);
  }
  .chips i:first-child {
    margin-left: 0;
  }
  .nm {
    font-size: 12px;
    color: var(--fg-dim);
  }
  .pop {
    position: absolute;
    top: calc(100% + 8px);
    right: 0;
    z-index: 70;
    width: min(560px, calc(100vw - 16px));
    padding: 12px;
    background: var(--panel);
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-lg);
    box-shadow: var(--shadow);
  }
  .hd {
    display: flex;
    align-items: baseline;
    justify-content: space-between;
    margin-bottom: 10px;
    font-size: 12px;
  }
  .cards {
    display: grid;
    grid-template-columns: repeat(3, 1fr);
    gap: 8px;
  }
  .card {
    flex-direction: column;
    align-items: stretch;
    gap: 5px;
    min-height: 0;
    padding: 7px;
    text-align: left;
    white-space: normal;
    background: var(--bg);
    border: 1px solid var(--border);
    border-radius: var(--radius);
  }
  .card.on {
    border-color: var(--accent);
    box-shadow: 0 0 0 1px var(--accent);
  }
  .meta {
    display: flex;
    align-items: baseline;
    justify-content: space-between;
    font-size: 13px;
  }
  .tag {
    font: 10px var(--mono);
    color: var(--fg-faint);
  }
  .about {
    font-size: 11px;
    line-height: 1.35;
    color: var(--fg-dim);
  }

  /* Thumbnails use literal design colours, so they look the same whichever design is active. */
  .thumb {
    display: flex;
    flex-direction: column;
    height: 84px;
    border-radius: 4px;
    overflow: hidden;
    border: 1px solid rgb(128 128 128 / 0.35);
  }
  .thumb i {
    display: block;
    flex: none;
  }
  .t-top {
    display: flex;
    align-items: center;
    gap: 3px;
    height: 9px;
    padding: 0 4px;
    background: var(--p);
  }
  .t-top .dot {
    width: 4px;
    height: 4px;
    border-radius: 50%;
    background: var(--a);
  }
  .t-top .bar {
    width: 22px;
    height: 2px;
    background: currentColor;
    opacity: 0.45;
  }
  .t-top .pill {
    width: 34px;
    height: 4px;
    margin: 0 auto;
    border-radius: 2px;
    background: currentColor;
    opacity: 0.18;
  }
  .t-body {
    flex: 1;
    display: flex;
    gap: 1px;
    min-height: 0;
  }
  .t-body.gaps {
    gap: 3px;
    padding: 3px;
  }
  .t-rail {
    display: flex;
    flex-direction: column;
    gap: 2px;
    width: 9px;
    padding: 2px 1.5px;
    background: var(--p);
  }
  .t-rail i {
    height: 6px;
    border: 1px solid currentColor;
    border-radius: 1px;
    opacity: 0.55;
  }
  .t-rail i:nth-child(2) {
    background: var(--a);
    border-color: var(--a);
    opacity: 1;
  }
  /* Each design's rail in miniature. */
  .t-rail.classic i,
  .t-rail.tty i {
    border-color: transparent;
    background: currentColor;
    opacity: 0.3;
  }
  .t-rail.classic,
  .t-rail.tty {
    background: transparent;
  }
  .t-rail.paper i {
    border-left: none;
    border-radius: 0 2px 2px 0;
  }
  .t-rail.studio {
    margin: 1px 0;
    border-radius: 4px;
  }
  .t-rail.studio i {
    border: none;
    border-radius: 2px;
    background: currentColor;
    opacity: 0.25;
  }
  .t-rail.blueprint {
    gap: 0;
  }
  .t-rail.blueprint i {
    height: 7px;
    border: none;
    border-bottom: 1px solid currentColor;
    border-radius: 0;
    opacity: 0.4;
  }
  .t-rail.classic i:nth-child(2),
  .t-rail.tty i:nth-child(2),
  .t-rail.studio i:nth-child(2) {
    background: var(--a);
    opacity: 1;
  }
  .t-rail.blueprint i:nth-child(2) {
    background: none;
    border: 1px solid var(--b);
    opacity: 1;
  }
  .t-tree,
  .t-col {
    display: flex;
    flex-direction: column;
    gap: 3px;
    padding: 4px 3px;
    background: var(--p);
    border-radius: var(--r);
  }
  .t-tree {
    width: 22px;
  }
  .tree-right .t-tree {
    order: 3;
  }
  .t-col {
    flex: 1;
    padding-top: 0;
    background: color-mix(in srgb, var(--p) 55%, transparent);
  }
  .gaps .t-col {
    background: var(--p);
    box-shadow: 0 0 0 0.5px rgb(128 128 128 / 0.5);
  }
  .t-col .h {
    height: 5px;
    margin: 0 -3px 1px;
    border-bottom: 1px solid rgb(128 128 128 / 0.4);
  }
  .t-col .h.on {
    border-top: 1.5px solid var(--a);
  }
  .ln {
    height: 2px;
    width: 100%;
    background: currentColor;
    opacity: 0.35;
  }
  .ln.s {
    width: 60%;
  }
  .ln.a {
    background: var(--a);
    opacity: 1;
  }
  .t-col .ln:nth-of-type(3) {
    background: var(--b);
    opacity: 0.8;
  }
  @media (max-width: 560px) {
    .cards {
      grid-template-columns: repeat(2, 1fr);
    }
  }
</style>
