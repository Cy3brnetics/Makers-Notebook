<script lang="ts">
  import { plansApi, type Board, type Card, type CardMove, type GroupBy, type Owner } from "../../plansapi";
  import { applyLocal, cardMove, dropIndex, GROUPS, keyMove, ownerBadge } from "../../plans/kanban";
  import { errorText, toast } from "../../state.svelte";
  import { matchesWho, stepOrigins, workTag, type WhoFilter, type WorkTag } from "../../worktags";

  // Kanban projection of a plan. Dragging a card (pointer, or Alt+arrows on a
  // focused card) sends a CardMove; the backend turns it into a state change,
  // reassignment or tag swap plus a reorder, with the usual permission checks.
  let { planId, version, onPick }: { planId: string; version: number; onPick: (n: number) => void } = $props();

  const GROUP_KEY = "mn.plans.groupBy";
  let groupBy = $state<GroupBy>((globalThis.localStorage?.getItem(GROUP_KEY) as GroupBy) || "state");
  let board = $state.raw<Board | null>(null);
  // Manual / AI: explicit tags (`@manual`, `@ai`, the owner) and who changed / completed each step.
  let whoFilter = $state<WhoFilter>("any");
  let origin = $state.raw(new Map<number, { last: "human" | "ai"; done: "human" | "ai" | null }>());
  $effect(() => {
    void version;
    void plansApi.history(planId).then((h) => (origin = stepOrigins(h)), () => undefined);
  });
  const tagOf = (card: Card): WorkTag => workTag(card.title, card.tags) ?? (card.who === "human" ? "manual" : card.who === "ai" ? "ai" : "both");
  let error = $state("");
  let newTitle = $state("");
  let newWho = $state<Owner>("human");
  let host: HTMLDivElement | undefined = $state();

  async function load(): Promise<void> {
    try {
      board = await plansApi.kanban(planId, groupBy);
      error = "";
    } catch (e) {
      error = errorText(e);
    }
  }

  $effect(() => {
    void planId;
    void version;
    void groupBy;
    void load();
  });

  function setGroup(g: GroupBy): void {
    groupBy = g;
    try {
      localStorage.setItem(GROUP_KEY, g);
    } catch {
      /* preference only */
    }
  }

  async function send(mv: CardMove): Promise<void> {
    if (!board) return;
    const before = board;
    board = applyLocal(board, mv);
    try {
      await plansApi.kanbanMove(planId, groupBy, mv);
    } catch (e) {
      board = before;
      toast(errorText(e), "error", 7000);
    }
    await load();
  }

  async function addStep(): Promise<void> {
    const title = newTitle.trim();
    if (!title) return;
    try {
      await plansApi.apply(planId, [{ op: "add_step", title, who: newWho }]);
      newTitle = "";
      await load();
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  // ---- pointer drag
  let drag = $state<null | { card: Card; from: string; x: number; y: number; dx: number; dy: number; w: number; over: string | null; index: number; started: boolean; sx: number; sy: number }>(null);

  function onCardDown(e: PointerEvent, card: Card, col: string): void {
    if (e.button !== 0 || (e.target as HTMLElement).closest("button, input, select")) return;
    const el = e.currentTarget as HTMLElement;
    const r = el.getBoundingClientRect();
    drag = { card, from: col, x: e.clientX, y: e.clientY, dx: e.clientX - r.left, dy: e.clientY - r.top, w: r.width, over: col, index: 0, started: false, sx: e.clientX, sy: e.clientY };
    el.setPointerCapture(e.pointerId);
  }

  function onCardMove(e: PointerEvent): void {
    if (!drag) return;
    if (!drag.started && Math.hypot(e.clientX - drag.sx, e.clientY - drag.sy) < 5) return;
    drag.started = true;
    drag.x = e.clientX;
    drag.y = e.clientY;
    const under = document.elementsFromPoint(e.clientX, e.clientY).find((n) => (n as HTMLElement).dataset?.col !== undefined) as HTMLElement | undefined;
    drag.over = under?.dataset.col ?? null;
    if (under && drag.over) {
      const cards = [...under.querySelectorAll<HTMLElement>("[data-n]")].map((c) => {
        const r = c.getBoundingClientRect();
        return { n: Number(c.dataset.n), top: r.top, height: r.height };
      });
      drag.index = dropIndex(cards, e.clientY, drag.card.n);
    }
  }

  function onCardUp(): void {
    const d = drag;
    drag = null;
    if (!d || !board) return;
    if (!d.started) return onPick(d.card.n);
    if (!d.over) return;
    const mv = cardMove(board, d.card.n, d.from, d.over, d.index);
    if (mv) void send(mv);
  }

  function onCardKey(e: KeyboardEvent, card: Card, col: string): void {
    if (!board) return;
    if (e.key === "Enter" || e.key === " ") {
      e.preventDefault();
      return onPick(card.n);
    }
    const dirs: Record<string, "left" | "right" | "up" | "down"> = { ArrowLeft: "left", ArrowRight: "right", ArrowUp: "up", ArrowDown: "down" };
    const dir = dirs[e.key];
    if (!dir) return;
    e.preventDefault();
    if (e.altKey) {
      const mv = keyMove(board, card.n, col, dir);
      if (mv)
        void send(mv).then(() => requestAnimationFrame(() => host?.querySelector<HTMLElement>(`[data-n="${card.n}"]`)?.focus()));
      return;
    }
    // Plain arrows move the keyboard focus between cards.
    const cols = [...(host?.querySelectorAll<HTMLElement>("[data-col]") ?? [])];
    const ci = cols.findIndex((c) => c.dataset.col === col);
    const list = (c: HTMLElement | undefined) => [...(c?.querySelectorAll<HTMLElement>("[data-n]") ?? [])];
    const mine = list(cols[ci]);
    const at = mine.findIndex((c) => Number(c.dataset.n) === card.n);
    if (dir === "up") mine[at - 1]?.focus();
    else if (dir === "down") mine[at + 1]?.focus();
    else {
      const other = list(cols[ci + (dir === "left" ? -1 : 1)]);
      other[Math.min(at, other.length - 1)]?.focus();
    }
  }

  const ghostStyle = $derived(drag?.started ? `left:${drag.x - drag.dx}px;top:${drag.y - drag.dy}px;width:${drag.w}px` : "");
</script>

<div class="kb" bind:this={host}>
  <div class="bar">
    <span class="faint small">Group by</span>
    <div class="seg" role="group" aria-label="Group cards by">
      {#each GROUPS as g (g.id)}
        <button class="ghost" class:on={groupBy === g.id} aria-pressed={groupBy === g.id} onclick={() => setGroup(g.id)}>{g.label}</button>
      {/each}
    </div>
    <select bind:value={whoFilter} aria-label="Show steps by manual or AI tag" title="@manual / @who(human): a person must do it · @ai / @who(ai): the AI may do it">
      <option value="any">All steps</option><option value="manual">✋ manual</option><option value="ai">🤖 AI</option>
    </select>
    <span class="spacer"></span>
    <form
      class="add"
      onsubmit={(e) => {
        e.preventDefault();
        void addStep();
      }}
    >
      <input type="text" bind:value={newTitle} placeholder="New step…" aria-label="New step title" />
      <select bind:value={newWho} aria-label="Who does it">
        <option value="human">you</option>
        <option value="ai">AI</option>
        <option value="both">both</option>
      </select>
      <button type="submit" disabled={!newTitle.trim()}>Add</button>
    </form>
  </div>
  {#if error}<div class="notice err">{error}</div>{/if}
  <p class="faint small help">Drag cards between columns, or focus a card and press Alt+arrows. Enter shows its briefing.</p>
  {#if board}
    <div class="lanes">
      {#each board.columns as col (col.id)}
        <section class="lane" class:over={drag?.started && drag.over === col.id} data-col={col.id} aria-label="{col.title} ({col.cards.length})">
          <h4>{col.title} <span class="faint">{col.cards.length}</span></h4>
          {#each col.cards.filter((c) => matchesWho(whoFilter, tagOf(c))) as card, ci (card.id + col.id)}
            {#if drag?.started && drag.over === col.id && drag.index === col.cards.filter((c) => c.n !== drag?.card.n).findIndex((c) => c.n === card.n)}
              <div class="drop-line" aria-hidden="true"></div>
            {/if}
            <div
              class="card st-{card.state}"
              class:dragging={drag?.started && drag.card.n === card.n}
              class:notready={!card.ready}
              data-n={card.n}
              role="button"
              tabindex={ci === 0 ? 0 : -1}
              aria-label="Step {card.n}: {card.title}, {ownerBadge(card.who)}, {card.state}"
              onpointerdown={(e) => onCardDown(e, card, col.id)}
              onpointermove={onCardMove}
              onpointerup={onCardUp}
              onpointercancel={() => (drag = null)}
              onkeydown={(e) => onCardKey(e, card, col.id)}
            >
              <div class="top">
                <span class="num mono">#{card.n}</span>
                <span class="who who-{card.who}">{ownerBadge(card.who)}</span>
                {#if card.risk}<span class="risk" title="Risky step: the AI cannot close it">⚠ {card.risk}</span>{/if}
              </div>
              <div class="title">{card.title}</div>
              {#if origin.get(card.n)}{@const o = origin.get(card.n)!}<div class="faint small" title="from the plan's change log">{o.done ? `${o.done === "ai" ? "🤖" : "✋"} completed` : `${o.last === "ai" ? "🤖" : "✋"} last edited`}</div>{/if}
              {#if card.blocked_reason}<div class="blocked small">Blocked: {card.blocked_reason}</div>{/if}
              {#if card.waiting}<div class="faint small">{card.waiting}</div>{/if}
              {#if card.tags.length}
                <div class="tags">{#each card.tags as t (t)}<span class="tag">#{t}</span>{/each}</div>
              {/if}
            </div>
          {/each}
          {#if drag?.started && drag.over === col.id && drag.index >= col.cards.filter((c) => c.n !== drag?.card.n).length}
            <div class="drop-line" aria-hidden="true"></div>
          {/if}
          {#if !col.cards.length}<div class="empty faint small">Empty</div>{/if}
        </section>
      {/each}
    </div>
  {:else if !error}
    <p class="faint small help">Loading…</p>
  {/if}
  {#if drag?.started}
    <div class="card ghost-card st-{drag.card.state}" style={ghostStyle} aria-hidden="true">
      <div class="top"><span class="num mono">#{drag.card.n}</span><span class="who who-{drag.card.who}">{ownerBadge(drag.card.who)}</span></div>
      <div class="title">{drag.card.title}</div>
    </div>
  {/if}
</div>

<style>
  .kb {
    display: flex;
    flex-direction: column;
    min-height: 0;
    height: 100%;
  }
  .bar {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
    padding: 8px 10px;
    border-bottom: 1px solid var(--border);
  }
  .spacer {
    flex: 1;
  }
  .small {
    font-size: 11px;
  }
  .help {
    margin: 6px 10px 0;
  }
  .seg {
    display: inline-flex;
    gap: 2px;
  }
  .seg .on {
    background: var(--cyan-dim);
    color: var(--accent-fg);
    border-color: color-mix(in srgb, var(--accent) 45%, transparent);
  }
  .add {
    display: flex;
    gap: 4px;
  }
  .add input {
    width: 200px;
  }
  .lanes {
    flex: 1;
    min-height: 0;
    display: flex;
    gap: 10px;
    padding: 10px;
    overflow: auto;
    align-items: flex-start;
  }
  .lane {
    flex: 0 0 220px;
    display: flex;
    flex-direction: column;
    gap: 6px;
    padding: 8px;
    background: var(--panel);
    border: 1px solid var(--border);
    border-radius: var(--radius);
    min-height: 120px;
  }
  .lane.over {
    border-color: var(--accent);
  }
  h4 {
    margin: 0 0 2px;
    font-size: 12px;
    font-weight: 600;
  }
  .card {
    padding: 6px 8px;
    background: var(--bg);
    border: 1px solid var(--border);
    border-left: 3px solid var(--border-strong);
    border-radius: var(--radius);
    cursor: grab;
    touch-action: none;
    user-select: none;
    font-size: 12px;
  }
  .card:focus-visible {
    outline: 2px solid var(--cyan);
  }
  .card.st-doing {
    border-left-color: var(--accent);
  }
  .card.st-blocked {
    border-left-color: var(--red);
  }
  .card.st-done,
  .card.st-skipped {
    border-left-color: var(--green);
    opacity: 0.8;
  }
  .card.notready .title {
    color: var(--fg-dim);
  }
  .card.dragging {
    opacity: 0.35;
  }
  .ghost-card {
    position: fixed;
    z-index: 80;
    pointer-events: none;
    box-shadow: 0 8px 24px rgba(0, 0, 0, 0.35);
    cursor: grabbing;
  }
  .top {
    display: flex;
    align-items: center;
    gap: 6px;
    margin-bottom: 2px;
  }
  .num {
    color: var(--fg-faint);
    font-size: 11px;
  }
  .who {
    font-size: 10px;
    font-weight: 600;
    padding: 0 5px;
    border-radius: 8px;
    border: 1px solid var(--border-strong);
    color: var(--fg-dim);
  }
  .who-ai {
    color: var(--accent-fg);
    background: var(--cyan-dim);
    border-color: color-mix(in srgb, var(--accent) 45%, transparent);
  }
  .who-both {
    color: var(--warn-fg);
    background: var(--amber-dim);
    border-color: color-mix(in srgb, var(--accent-2) 45%, transparent);
  }
  .risk {
    font-size: 10px;
    color: var(--warn-fg);
    background: var(--amber-dim);
    padding: 0 5px;
    border-radius: 8px;
  }
  .title {
    color: var(--fg);
    overflow-wrap: anywhere;
  }
  .blocked {
    color: var(--err-fg, var(--red));
  }
  .tags {
    display: flex;
    flex-wrap: wrap;
    gap: 3px;
    margin-top: 3px;
  }
  .tag {
    font-size: 10px;
    color: var(--fg-dim);
    background: var(--panel-2);
    padding: 0 4px;
    border-radius: 4px;
  }
  .drop-line {
    height: 3px;
    border-radius: 2px;
    background: var(--accent);
  }
  .empty {
    padding: 8px 0;
    text-align: center;
  }
</style>
