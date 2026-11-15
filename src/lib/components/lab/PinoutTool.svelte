<script lang="ts">
  import { onMount } from "svelte";
  import { api } from "../../api";
  import { BOARDS, CATEGORIES, categories, matches, validateBoard, type Board, type Category, type Pin } from "../../pinouts";
  import { errorText, toast } from "../../state.svelte";

  // MCU pinout explorer: pick a board, filter pins by function, click a pin
  // to copy its code name.
  let boards = $state<Board[]>([...BOARDS]);
  let problems = $state<string[]>([]);
  let boardId = $state(BOARDS[0].id);
  let cats = $state<Category[]>([]);
  let q = $state("");
  let hover = $state<Pin | null>(null);
  const board = $derived(boards.find((b) => b.id === boardId) ?? boards[0]);
  const count = $derived([...board.left, ...board.right].filter((p) => p.macro && matches(p, cats, q)).length);
  const active = $derived(cats.length > 0 || q.trim() !== "");

  onMount(async () => {
    // Project boards: .maker/pinouts/*.json
    try {
      const entries = await api.listDir(".maker/pinouts");
      for (const e of entries.filter((e) => !e.is_dir && e.name.endsWith(".json"))) {
        try {
          const f = await api.readFile(e.path);
          const b = JSON.parse(f.text ?? "");
          const bad = validateBoard(b);
          if (bad.length) problems.push(`${e.name}: ${bad.join("; ")}`);
          else boards = [...boards.filter((x) => x.id !== b.id), { ...b, source: b.source ?? e.path }];
        } catch (err) {
          problems.push(`${e.name}: ${errorText(err)}`);
        }
      }
    } catch {
      // no .maker/pinouts folder
    }
  });

  function toggle(c: Category): void {
    cats = cats.includes(c) ? cats.filter((x) => x !== c) : [...cats, c];
  }

  async function copy(p: Pin): Promise<void> {
    if (!p.macro) return;
    try {
      await navigator.clipboard.writeText(p.macro);
      toast(`Copied ${p.macro}`, "ok", 1500);
    } catch {
      toast(`Pin ${p.macro} (clipboard unavailable)`, "info");
    }
  }

  const tone = (p: Pin) => (p.kind === "gnd" ? "gnd" : p.kind === "power" ? "power" : p.kind === "ctrl" ? "ctrl" : "io");
</script>

<div class="pinout">
  <div class="bar">
    <select bind:value={boardId} aria-label="Board">
      {#each boards as b (b.id)}<option value={b.id}>{b.name}</option>{/each}
    </select>
    <input type="search" placeholder="Search pins (GPIO18, SDA, ADC1…)" bind:value={q} aria-label="Search pins" />
    {#if active}<span class="faint small">{count} pin{count === 1 ? "" : "s"}</span>{/if}
  </div>
  <div class="chips">
    {#each CATEGORIES as c (c)}
      <button class="chip" class:on={cats.includes(c)} onclick={() => toggle(c)}>{c}</button>
    {/each}
    {#if cats.length}<button class="ghost small" onclick={() => (cats = [])}>clear</button>{/if}
  </div>

  {#snippet row(p: Pin, side: "l" | "r")}
    {@const hit = !!p.macro && matches(p, cats, q)}
    <button class="pin {side} {tone(p)}" class:hit={active && hit} class:dim={active && !hit} disabled={!p.macro} onclick={() => copy(p)} onmouseenter={() => (hover = p)} onfocus={() => (hover = p)} title={[p.macro, ...p.fn, p.note].filter(Boolean).join(" · ")}>
      <span class="label mono">{p.label}</span>
      <span class="fns">{#each p.fn.slice(0, 4) as f (f)}<i class="fn c-{categories({ ...p, fn: [f] })[0] ?? 'x'}">{f}</i>{/each}{#if p.fn.length > 4}<i class="fn">+{p.fn.length - 4}</i>{/if}</span>
    </button>
  {/snippet}

  <div class="diagram">
    <div class="side">{#each board.left as p, i (i)}{@render row(p, "l")}{/each}</div>
    <div class="body">
      <div class="usb">USB</div>
      <div class="chip-name mono">{board.mcu}</div>
      <div class="board-name">{board.name}</div>
    </div>
    <div class="side">{#each board.right as p, i (i)}{@render row(p, "r")}{/each}</div>
  </div>

  <div class="detail small">
    {#if hover}
      <b class="mono">{hover.label}</b>{#if hover.macro} · <span class="mono">{hover.macro}</span>{/if}{#if hover.fn.length} · {hover.fn.join(", ")}{/if}{#if hover.note} · <span class="amber">{hover.note}</span>{/if}
    {:else}
      <span class="faint">Hover a pin for details; click to copy its name.</span>
    {/if}
  </div>
  {#if board.note}<p class="small faint">{board.note}</p>{/if}
  {#if board.source}<p class="small faint">Source: {board.source}. Check the board's own pinout card before wiring.</p>{/if}
  {#each problems as p (p)}<p class="small bad">{p}</p>{/each}
</div>

<style>
  .bar,
  .chips {
    display: flex;
    gap: 6px;
    align-items: center;
    flex-wrap: wrap;
    margin-bottom: 6px;
  }
  .bar input {
    flex: 1;
    min-width: 160px;
  }
  .chip {
    font-size: 11px;
    padding: 1px 8px;
    min-height: 0;
    border-radius: 999px;
  }
  .chip.on {
    color: var(--bg, #000);
    background: var(--cyan);
    border-color: var(--cyan);
  }
  .diagram {
    display: grid;
    grid-template-columns: minmax(0, 1fr) 110px minmax(0, 1fr);
    gap: 4px;
  }
  .side {
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .body {
    border: 1px solid var(--border);
    border-radius: 6px;
    background: var(--panel-2);
    display: flex;
    flex-direction: column;
    align-items: center;
    padding-top: 4px;
    gap: 8px;
  }
  .usb {
    font-size: 10px;
    border: 1px solid var(--fg-faint);
    padding: 2px 10px;
    border-radius: 3px;
    color: var(--fg-dim);
  }
  .chip-name {
    font-size: 11px;
    margin-top: 40px;
    padding: 18px 6px;
    background: #111;
    border-radius: 3px;
    color: var(--fg-dim);
    writing-mode: vertical-rl;
  }
  .board-name {
    font-size: 10px;
    color: var(--fg-faint);
    text-align: center;
    padding: 0 4px;
  }
  .pin {
    display: flex;
    gap: 6px;
    align-items: center;
    min-height: 22px;
    padding: 1px 6px;
    font-size: 11px;
    text-align: left;
    border: 1px solid transparent;
    background: none;
    overflow: hidden;
  }
  .pin.r {
    flex-direction: row-reverse;
    text-align: right;
  }
  .pin.r .fns {
    justify-content: flex-end;
  }
  .pin:not(:disabled):hover {
    border-color: var(--border);
  }
  .pin:disabled {
    cursor: default;
    opacity: 1;
  }
  .label {
    min-width: 54px;
    font-weight: 600;
  }
  .pin.r .label {
    text-align: right;
  }
  .power .label {
    color: var(--red);
  }
  .gnd .label {
    color: var(--fg-faint);
  }
  .ctrl .label {
    color: var(--amber);
  }
  .fns {
    display: flex;
    gap: 3px;
    flex-wrap: nowrap;
    overflow: hidden;
    flex: 1;
  }
  .fn {
    font-style: normal;
    font-size: 10px;
    padding: 0 4px;
    border-radius: 3px;
    background: var(--panel-2);
    color: var(--fg-dim);
    white-space: nowrap;
  }
  .c-PWM { color: #a3e635; }
  .c-ADC { color: #f59e0b; }
  .c-DAC { color: #fb923c; }
  .c-I2C { color: #60a5fa; }
  .c-SPI { color: #c084fc; }
  .c-UART { color: #22d3ee; }
  .c-CAN { color: #f472b6; }
  .c-TOUCH { color: #34d399; }
  .c-USB { color: #fbbf24; }
  .hit {
    border-color: var(--cyan);
    background: color-mix(in srgb, var(--cyan) 10%, transparent);
  }
  .dim {
    opacity: 0.3;
  }
  .detail {
    margin-top: 8px;
    min-height: 18px;
  }
  .small {
    font-size: 11px;
  }
  .amber {
    color: var(--amber);
  }
  .bad {
    color: var(--red);
  }
</style>
