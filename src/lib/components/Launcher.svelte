<script lang="ts">
  import { app, errorText, openPluginColumn, toast } from "../state.svelte";
  import { isActive, plugins, pluginsApi } from "../plugins.svelte";
  import type { Action } from "../keymap";
  import { DEFAULT_PINS, parsePins, railLayout, togglePin } from "../rail";

  // The tool launcher: a column of labelled keys on the left edge, in every
  // design. Each design skins the same markup (see the style block): keycaps on
  // Bench, flush icons on Classic, index tabs on Paper, a floating dock on
  // Studio, drafting cells on Blueprint and bare key letters on TTY.
  let { run, keys }: { run: (a: Action) => void; keys: Record<Action, string> } = $props();

  interface Item {
    action: Action;
    label: string;
    /** Short label for the keycap rail. */
    short?: string;
    group: string;
    /** Column or dock-tab kind that marks the item as open. */
    kind?: string;
    /** Other kinds that count as this tool (the CAD part view counts as CAD). */
    also?: string[];
    icon: string;
  }

  const ITEMS: Item[] = [
    { action: "files.toggle", label: "Files", group: "Project", icon: "M4 6h6l2 2h8v10H4z" },
    { action: "tasks.open", label: "Tasks", group: "Plan", kind: "tasks", icon: "M10 6h10M10 12h10M10 18h10M4 6l1.5 1.5L8 5M4 12l1.5 1.5L8 11M4 18l1.5 1.5L8 17" },
    { action: "calendar.open", label: "Calendar", short: "Cal", group: "Plan", kind: "calendar", icon: "M4 6h16v14H4zM4 10h16M8 3v4M16 3v4" },
    { action: "plans.open", label: "Plans", short: "Plans", group: "Plan", kind: "plans", icon: "M4 5h4v14H4zM10 5h4v9h-4zM16 5h4v6h-4z" },
    { action: "wiki.open", label: "Wiki", group: "Plan", kind: "wiki", icon: "M5 4h9l5 5v11H5zM14 4v5h5M8 13h8M8 16.5h6" },
    { action: "templates.open", label: "Templates", short: "Tmpl", group: "Plan", kind: "templates", icon: "M4 4h7v7H4zM13 4h7v7h-7zM4 13h7v7H4zM13 13h7v7h-7z" },
    { action: "web.open", label: "Web", group: "Plan", kind: "web", icon: "M12 3a9 9 0 1 0 0 18a9 9 0 1 0 0-18zM3.5 9h17M3.5 15h17M12 3c-2.4 2.6-3.6 5.6-3.6 9s1.2 6.4 3.6 9M12 3c2.4 2.6 3.6 5.6 3.6 9s-1.2 6.4-3.6 9" },
    { action: "workbench.open", label: "Workbench", short: "Bench", group: "Build", kind: "workbench", icon: "M3 9h18M6 9v11M18 9v11M6 15h12M9 9V5h6v4" },
    { action: "uibuilder.open", label: "UI builder", short: "UI", group: "Build", kind: "uibuilder", icon: "M4 4h16v16H4zM4 9h16M9 9v11M12 13h5M12 16.5h3" },
    { action: "circuit.open", label: "Circuit", short: "Circ", group: "Build", kind: "circuit", icon: "M4 12h4M16 12h4M8 9h8v6H8zM12 4v5M12 15v5" },
    { action: "boards.open", label: "Boards", group: "Build", kind: "boards", icon: "M7 7h10v10H7zM10 3v4M14 3v4M10 17v4M14 17v4M3 10h4M3 14h4M17 10h4M17 14h4" },
    { action: "vcs.open", label: "Versions", short: "VCS", group: "Build", kind: "vcs", icon: "M6 8v8M6 4.5a1.5 1.5 0 1 0 0 3a1.5 1.5 0 1 0 0-3zM6 16.5a1.5 1.5 0 1 0 0 3a1.5 1.5 0 1 0 0-3zM18 4.5a1.5 1.5 0 1 0 0 3a1.5 1.5 0 1 0 0-3zM18 8v1a4 4 0 0 1-4 4H9.5A3.5 3.5 0 0 0 6 16" },
    { action: "terminal.open", label: "Terminal", short: "Term", group: "Build", kind: "terminal", icon: "M4 5h16v14H4zM7 10l3 2-3 2M12 15h5" },
    { action: "chat.open", label: "AI chat", short: "AI", group: "AI", kind: "chat", icon: "M4 5h16v11H10l-4 4v-4H4z" },
    { action: "aicontrols.open", label: "AI controls", short: "AI ctl", group: "AI", kind: "aicontrols", icon: "M12 3l7 3v5c0 4.5-3 8.2-7 10-4-1.8-7-5.5-7-10V6zM9 12l2 2 4-4" },
    { action: "runs.open", label: "Runs", short: "Runs", group: "AI", kind: "runs", icon: "M5 5h3v3H5zM5 11h3v3H5zM5 17h3v3H5zM11 6.5h8M11 12.5h8M11 18.5h5" },
    { action: "flows.open", label: "Flows", short: "Flows", group: "AI", kind: "flow", icon: "M4 6h5v4H4zM15 14h5v4h-5zM9 8h3a2 2 0 0 1 2 2v4a2 2 0 0 0 2 2" },
    { action: "assistant.open", label: "Assistant", short: "Blade", group: "AI", kind: "assistant", icon: "M12 4a8 8 0 1 0 0 16a8 8 0 1 0 0-16zM12 8.5a3.5 3.5 0 1 0 0 7a3.5 3.5 0 1 0 0-7z" },
    { action: "engine.open", label: "Models", short: "Models", group: "AI", kind: "engine", icon: "M12 3l8 4.5v9L12 21l-8-4.5v-9zM12 12l8-4.5M12 12v9M12 12L4 7.5" },
    { action: "claude.open", label: "Claude Code", short: "Agent", group: "AI", kind: "claude", icon: "M12 3v18M4.2 7.5l15.6 9M19.8 7.5l-15.6 9" },
    { action: "checks.open", label: "Checks", short: "Check", group: "Build", kind: "checks", icon: "M12 3.5a8.5 8.5 0 1 0 0 17a8.5 8.5 0 1 0 0-17zM8.5 12.2l2.4 2.4 4.6-5" },
    { action: "squirrel.open", label: "Squirrel", short: "Sqrl", group: "Bench", kind: "squirrel", icon: "M3 9l9-5 9 5v10H3zM3 9l9 5 9-5M12 14v5M7 11.5v5M17 11.5v5" },
    { action: "lab.open", label: "Lab tools", short: "Lab", group: "Bench", kind: "lab", icon: "M3 12h4l2-6 4 12 2-6h6" },
    { action: "ble.open", label: "Devices", short: "Dev", group: "Bench", kind: "ble", icon: "M12 20v-8M12 9.5a1.5 1.5 0 1 0 0 3a1.5 1.5 0 1 0 0-3zM8.5 7.5a5 5 0 0 1 7 0M5.5 4.5a9.2 9.2 0 0 1 13 0" },
    { action: "remote.open", label: "Remote lab", short: "Remote", group: "Bench", kind: "remote", icon: "M4 5h16v10H4zM9 19h6M12 15v4" },
    { action: "design.open", label: "CAD design", short: "CAD", group: "Make", kind: "design", also: ["cad", "mesh", "boxstudio"], icon: "M12 3l8 4.5v9L12 21l-8-4.5v-9zM4 7.5l8 4.5 8-4.5M12 12v9" },
    { action: "library.open", label: "Library", short: "Lib", group: "Make", kind: "library", icon: "M4 4h4v16H4zM10 4h4v16h-4zM16 5l3.5-1 2.5 15-3.5 1z" },
    { action: "inventory.open", label: "Inventory", short: "Parts", group: "Make", kind: "inventory", icon: "M4 8l8-4 8 4v8l-8 4-8-4zM4 8l8 4 8-4M12 12v8" },
    { action: "transfers.open", label: "Transfers", short: "Xfer", group: "Make", kind: "transfers", icon: "M4 8h13l-3-3M20 16H7l3 3" },
    { action: "backups.open", label: "Snapshots", short: "Snap", group: "Keep", kind: "backups", icon: "M12 7v5l3 2M4.5 12a7.5 7.5 0 1 0 2.2-5.3M4 4v4h4" },
    { action: "projvault.open", label: "Vault", group: "Keep", kind: "projvault", icon: "M4 5h16v4H4zM6 9v10h12V9M10 13h4" },
    { action: "keys.open", label: "Keys", group: "Keep", kind: "keys", icon: "M8 15a4 4 0 1 1 0-8a4 4 0 1 1 0 8zM11.5 11H21M18 11v3M15 11v2" },
    { action: "plugins.open", label: "Plugins", short: "Plugins", group: "Keep", kind: "plugins", icon: "M9 4h6v3a2 2 0 1 0 4 0V4h1v6h-3a2 2 0 1 0 0 4h3v6H4V4h5z" },
    { action: "project.settings", label: "Settings", short: "Setup", group: "Keep", kind: "settings", icon: "M4 7h10M18 7h2M4 17h2M10 17h10M16 5v4M8 15v4" },
  ];

  const openKinds = $derived(new Set<string>([...app.columns.flatMap((c) => (c.below ? [c.kind, c.below.kind] : [c.kind])), ...app.dock.tabs.map((t) => (t.kind === "column" ? t.column.kind : t.kind))]));
  const focusedKind = $derived(app.columns[app.focused]?.kind);

  const kindsOf = (it: Item): string[] => (it.kind ? [it.kind, ...(it.also ?? [])] : []);
  const isOn = (it: Item): boolean => (it.action === "files.toggle" ? app.filesOpen : kindsOf(it).some((k) => openKinds.has(k)));
  const isHere = (it: Item): boolean => !!focusedKind && kindsOf(it).includes(focusedKind);

  // Pins live in this browser's storage (a per-viewer convenience).
  const PIN_KEY = "mn.rail.pins";
  let pins = $state<string[]>(DEFAULT_PINS);
  try {
    pins = parsePins(localStorage.getItem(PIN_KEY), ITEMS.map((i) => i.action));
  } catch {
    // storage blocked: defaults
  }
  function pin(a: string): void {
    pins = togglePin(pins, a);
    try {
      localStorage.setItem(PIN_KEY, JSON.stringify(pins));
    } catch {
      // not remembered
    }
  }
  const layout = $derived(railLayout(ITEMS, pins, isOn));

  let fly = $state<{ name: string; top: number; left: number } | null>(null);
  function openFly(name: string, e: MouseEvent): void {
    if (fly?.name === name) {
      fly = null;
      return;
    }
    const r = (e.currentTarget as HTMLElement).getBoundingClientRect();
    fly = { name, top: Math.min(r.top, window.innerHeight - 420), left: r.right + 6 };
  }
  const flyGroup = $derived(fly ? layout.groups.find((g) => g.name === fly!.name) : undefined);
  const GROUP_ICON: Record<string, string> = {
    Project: "M4 6h6l2 2h8v10H4z",
    Plan: "M4 5h4v14H4zM10 5h4v9h-4zM16 5h4v6h-4z",
    Make: "M12 3l8 4.5v9L12 21l-8-4.5v-9zM4 7.5l8 4.5 8-4.5M12 12v9",
    Build: "M3 9h18M6 9v11M18 9v11M6 15h12M9 9V5h6v4",
    AI: "M4 5h16v11H10l-4 4v-4H4z",
    Bench: "M3 12h4l2-6 4 12 2-6h6",
    Keep: "M4 5h16v4H4zM6 9v10h12V9M10 13h4",
  };

  /** "Ctrl+K T" → "T" (the stroke after the leader); other chords compact to C-S-L. */
  function hint(a: Action): string {
    const k = keys[a] ?? "";
    if (k.startsWith("Ctrl+K ")) return k.slice(7);
    return k.replace("Ctrl+", "C-").replace("Shift+", "S-").replace("Alt+", "M-");
  }

  /** Commands contributed by active plugins (ADR 0026 §6), drawn as a last group. */
  const pluginItems = $derived(
    plugins.list
      .filter(isActive)
      .flatMap((p) => (p.contributes?.commands ?? []).map((c) => ({ plugin: p.id, name: p.name, ...c }))),
  );

  async function runPlugin(it: { plugin: string; run: string; title: string }): Promise<void> {
    if (it.run.startsWith("column:")) return openPluginColumn(it.plugin, it.run.slice(7));
    try {
      await pluginsApi.call(it.plugin, it.run.slice(3));
    } catch (e) {
      toast(`${it.title}: ${errorText(e)}`, "error");
    }
  }

</script>

{#snippet entry(it: Item)}
  <button class="it" class:on={isOn(it)} class:here={isHere(it)} onclick={() => run(it.action)} title="{it.label} ({keys[it.action]})" aria-label={it.label} aria-pressed={isOn(it)}>
    <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d={it.icon} /></svg>
    <!-- TTY shows the key instead of the icon. -->
    <span class="k" class:chord={hint(it.action).length > 1} aria-hidden="true">{hint(it.action)}</span>
    <span class="l">{it.short ?? it.label}</span>
  </button>
{/snippet}

<svelte:window onkeydown={(e) => { if (e.key === "Escape") fly = null; }} />
<nav class="launch" aria-label="Tools">
  {#each layout.pinned as it (it.action)}{@render entry(it)}{/each}
  {#if layout.open.length}
    <span class="sep" aria-hidden="true"></span>
    {#each layout.open as it (it.action)}{@render entry(it)}{/each}
  {/if}
  <span class="sep" aria-hidden="true"></span>
  {#each layout.groups.filter((g) => !(g.items.length === 1 && pins.includes(g.items[0].action))) as g (g.name)}
    <button class="it grp" class:on={g.active} class:open={fly?.name === g.name} onclick={(e) => openFly(g.name, e)} title="{g.name}: {g.items.map((i) => i.label).join(', ')}" aria-label="{g.name} tools" aria-expanded={fly?.name === g.name} aria-haspopup="menu">
      <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d={GROUP_ICON[g.name] ?? g.items[0].icon} /></svg>
      <span class="k chord" aria-hidden="true">{g.name.slice(0, 2)}▸</span>
      <span class="l">{g.name} ▸</span>
    </button>
  {/each}
  {#if pluginItems.length}
    <span class="sep" aria-hidden="true"></span>
    {#each pluginItems as it (it.plugin + "/" + it.id)}
      <button class="it" class:here={it.run.startsWith("column:") && app.columns[app.focused]?.kind === "plugin" && (app.columns[app.focused] as { path?: string }).path === `${it.plugin}/${it.run.slice(7)}`} onclick={() => void runPlugin(it)} title="{it.title} (plugin {it.name})" aria-label={it.title}>
        <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d={it.icon || "M5 5h14v14H5z"} /></svg>
        <span class="k" aria-hidden="true">·</span>
        <span class="l">{it.short || it.title.slice(0, 6)}</span>
      </button>
    {/each}
  {/if}
</nav>
{#if fly && flyGroup}
  <div class="fly-scrim" role="presentation" onclick={() => (fly = null)}></div>
  <div class="fly" role="menu" aria-label="{flyGroup.name} tools" style:top="{fly.top}px" style:left="{fly.left}px">
    <div class="fly-h">{flyGroup.name}</div>
    {#each flyGroup.items as it (it.action)}
      <div class="fly-row" class:on={isOn(it)} class:here={isHere(it)}>
        <button class="fly-it" role="menuitem" onclick={() => { fly = null; run(it.action); }}>
          <svg viewBox="0 0 24 24" width="15" height="15" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d={it.icon} /></svg>
          <span class="fly-l">{it.label}</span>
          {#if isOn(it)}<span class="fly-dot" title="open"></span>{/if}
          <span class="fly-k">{keys[it.action] ?? ""}</span>
        </button>
        <button class="fly-pin" class:pinned={pins.includes(it.action)} onclick={() => pin(it.action)} title={pins.includes(it.action) ? "Unpin from the rail" : "Pin to the rail"} aria-label="{pins.includes(it.action) ? 'Unpin' : 'Pin'} {it.label}">{pins.includes(it.action) ? "★" : "☆"}</button>
      </div>
    {/each}
    <div class="fly-f">☆ pins a tool to the rail · open tools always show</div>
  </div>
{/if}

<style>
  .fly-scrim {
    position: fixed;
    inset: 0;
    z-index: 60;
    background: transparent;
    border: none;
    padding: 0;
    cursor: default;
  }
  .fly {
    position: fixed;
    z-index: 61;
    width: 250px;
    max-height: 420px;
    overflow-y: auto;
    padding: 6px;
    background: var(--panel);
    border: 1px solid var(--border-strong);
    border-radius: var(--radius);
    box-shadow: 0 10px 30px rgb(0 0 0 / 0.35);
  }
  .fly-h {
    padding: 4px 8px 6px;
    font: 600 10px/1 var(--mono);
    letter-spacing: 0.08em;
    text-transform: uppercase;
    color: var(--fg-dim);
  }
  .fly-row {
    display: flex;
    align-items: center;
    border-radius: var(--radius);
  }
  .fly-row:hover {
    background: var(--hover, rgb(127 127 127 / 0.12));
  }
  .fly-row.here {
    box-shadow: inset 2px 0 0 var(--accent);
  }
  .fly-it {
    flex: 1;
    min-width: 0;
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 6px 8px;
    color: var(--fg);
    background: transparent;
    border: none;
    text-align: left;
  }
  .fly-l {
    flex: 1;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .fly-dot {
    width: 6px;
    height: 6px;
    border-radius: 50%;
    background: var(--accent);
  }
  .fly-k {
    font: 10px/1 var(--mono);
    color: var(--fg-dim);
  }
  .fly-pin {
    flex: none;
    width: 28px;
    padding: 4px 0;
    color: var(--fg-dim);
    background: transparent;
    border: none;
  }
  .fly-pin.pinned {
    color: var(--accent);
  }
  :is(.fly-it, .fly-pin):hover:not(:disabled) {
    background: transparent;
  }
  .fly-f {
    padding: 6px 8px 2px;
    font-size: 10px;
    color: var(--fg-dim);
  }
  /* Bench: the group whose flyout is open stays pressed down. */
  .it.grp.open {
    color: var(--fg);
    border-color: var(--accent);
    box-shadow: none;
    transform: translateY(2px);
  }
  .fly {
    box-shadow:
      0 3px 0 var(--border-strong),
      0 10px 30px rgb(0 0 0 / 0.35);
  }

  /* Base: Bench's keycap rail. The other designs override below. */
  .launch {
    flex: none;
    display: flex;
    flex-direction: column;
    align-items: stretch;
    gap: 4px;
    width: 66px;
    min-height: 0;
    padding: 7px;
    overflow-y: auto;
    scrollbar-width: none;
    background: var(--panel);
    border-right: 1px solid var(--border-strong);
  }
  .it {
    position: relative;
    flex: none;
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 2px;
    height: 38px;
    padding: 0;
    color: var(--fg-dim);
    background: var(--bg);
    border: 1px solid var(--border-strong);
    border-radius: var(--radius);
    box-shadow: 0 2px 0 var(--border-strong);
  }
  .it:hover {
    color: var(--fg);
  }
  .it:active {
    transform: translateY(2px);
    box-shadow: none;
  }
  .it svg {
    flex: none;
  }
  .k {
    display: none;
  }
  .l {
    max-width: 100%;
    overflow: hidden;
    font: 600 9px/1 var(--mono);
    letter-spacing: 0.06em;
    text-transform: uppercase;
    white-space: nowrap;
  }
  .it.on {
    color: var(--fg);
  }
  /* An open tool lights its LED. */
  .it.on::after {
    content: "";
    position: absolute;
    top: 4px;
    right: 4px;
    width: 5px;
    height: 5px;
    border-radius: 50%;
    background: var(--accent);
  }
  /* The focused column's tool is lit. */
  .it.here {
    background: var(--accent);
    border-color: var(--accent);
    color: var(--on-accent);
  }
  .it.here::after {
    background: var(--on-accent);
  }
  .sep {
    flex: none;
    height: 4px;
  }

  /* ---- Classic: flush icons on the OLED black, a cyan bar marks the focused tool. */
  :global([data-design="classic"]) .launch {
    gap: 1px;
    width: 58px;
    padding: 6px 0;
    background: var(--bg);
    border-right-color: var(--border);
  }
  :global([data-design="classic"]) .it {
    height: 40px;
    gap: 3px;
    margin: 0 5px;
    background: transparent;
    border: none;
    box-shadow: none;
  }
  :global([data-design="classic"]) .it:hover {
    background: var(--hover);
  }
  :global([data-design="classic"]) .it:active {
    transform: none;
  }
  :global([data-design="classic"]) .l {
    font-weight: 500;
    letter-spacing: 0.04em;
  }
  :global([data-design="classic"]) .it.on::after {
    top: 6px;
    right: 6px;
    width: 4px;
    height: 4px;
  }
  :global([data-design="classic"]) .it.here {
    background: var(--cyan-dim);
    color: var(--accent);
  }
  :global([data-design="classic"]) .it.here::before {
    content: "";
    position: absolute;
    left: -5px;
    top: 8px;
    bottom: 8px;
    width: 2px;
    border-radius: 2px;
    background: var(--accent);
  }
  :global([data-design="classic"]) .it.here::after {
    background: var(--accent);
  }
  :global([data-design="classic"]) .it.grp.open {
    color: var(--accent);
    background: var(--hover);
    transform: none;
  }
  :global([data-design="classic"]) .fly {
    background: var(--bg);
    border-color: var(--border);
    border-radius: 8px;
    box-shadow: 0 12px 32px rgb(0 0 0 / 0.6);
  }
  :global([data-design="classic"]) .fly-h {
    font-weight: 500;
    letter-spacing: 0.04em;
  }
  :global([data-design="classic"]) .fly-row.here {
    background: var(--cyan-dim);
    box-shadow: inset 2px 0 0 var(--accent);
  }
  :global([data-design="classic"]) .fly-row.here .fly-l {
    color: var(--accent);
  }
  :global([data-design="classic"]) .sep {
    height: 1px;
    margin: 5px 14px;
    background: var(--border);
  }

  /* ---- Paper: index tabs sticking out of the notebook's edge, labels in the serif. */
  :global([data-design="paper"]) .launch {
    gap: 3px;
    width: 72px;
    padding: 10px 8px 10px 0;
    background: transparent;
    border-right: 1px solid var(--border);
  }
  :global([data-design="paper"]) .it {
    height: 36px;
    gap: 3px;
    background: var(--panel);
    border: 1px solid var(--border);
    border-left: none;
    border-radius: 0 7px 7px 0;
    box-shadow: 1px 1px 0 var(--border);
  }
  :global([data-design="paper"]) .it:active {
    transform: translateX(-2px);
    box-shadow: none;
  }
  :global([data-design="paper"]) .it svg {
    width: 15px;
    height: 15px;
  }
  :global([data-design="paper"]) .l {
    font: italic 11px/1 var(--head-font);
    letter-spacing: 0;
    text-transform: none;
  }
  :global([data-design="paper"]) .it.on {
    color: var(--accent);
  }
  :global([data-design="paper"]) .it.on::after {
    top: 5px;
    right: 6px;
    width: 4px;
    height: 4px;
  }
  /* The open page's tab is pulled out and inked. */
  :global([data-design="paper"]) .it.here {
    margin-right: -9px;
    background: var(--bg);
    border-color: var(--accent);
    color: var(--accent);
    box-shadow: inset 3px 0 0 var(--accent);
  }
  :global([data-design="paper"]) .it.here::after {
    background: var(--accent);
  }
  /* An open group's tab is half pulled out, and its list is a slip of paper. */
  :global([data-design="paper"]) .it.grp.open {
    margin-right: -5px;
    color: var(--accent);
    background: var(--bg);
    border-color: var(--border-strong);
    box-shadow: 1px 1px 0 var(--border);
    transform: none;
  }
  :global([data-design="paper"]) .fly {
    padding: 6px 4px;
    background: var(--bg);
    border-color: var(--border);
    border-radius: 2px 8px 8px 2px;
    box-shadow: 2px 2px 0 var(--border);
  }
  :global([data-design="paper"]) .fly-h {
    font: italic 12px/1 var(--head-font);
    letter-spacing: 0;
    text-transform: none;
    border-bottom: 1px dashed var(--border-strong);
    margin-bottom: 4px;
  }
  :global([data-design="paper"]) .fly-row {
    border-radius: 0;
  }
  :global([data-design="paper"]) .fly-row.here {
    box-shadow: inset 3px 0 0 var(--accent);
  }
  :global([data-design="paper"]) .fly-row.here .fly-l {
    color: var(--accent);
  }
  :global([data-design="paper"]) .fly-f {
    font: italic 11px/1.3 var(--head-font);
  }
  :global([data-design="paper"]) .sep {
    height: 1px;
    margin: 4px 6px 4px 10px;
    border-top: 1px dashed var(--border-strong);
  }

  /* ---- Studio: a floating card of rounded keys, lime for the focused tool. */
  :global([data-design="studio"]) .launch {
    gap: 3px;
    width: 64px;
    margin: 8px 0 8px 8px;
    padding: 6px;
    background: var(--panel);
    border: 1px solid var(--border);
    border-radius: 18px;
    box-shadow: var(--shadow);
  }
  :global([data-design="studio"]) .it {
    height: 36px;
    gap: 3px;
    background: transparent;
    border: none;
    border-radius: 12px;
    box-shadow: none;
    transition:
      transform 0.12s,
      background 0.12s;
  }
  :global([data-design="studio"]) .it:hover {
    background: var(--hover);
    transform: translateX(2px);
  }
  :global([data-design="studio"]) .it:active {
    transform: scale(0.96);
  }
  :global([data-design="studio"]) .l {
    font: 500 9.5px/1 var(--ui-font);
    letter-spacing: 0.01em;
    text-transform: none;
  }
  :global([data-design="studio"]) .it.on::after {
    top: calc(50% - 2px);
    left: 1px;
    right: auto;
    width: 4px;
    height: 4px;
  }
  :global([data-design="studio"]) .it.here {
    background: var(--accent);
    color: var(--on-accent);
  }
  :global([data-design="studio"]) .it.here::after {
    display: none;
  }
  :global([data-design="studio"]) .it.grp.open {
    background: var(--hover);
    color: var(--fg);
    box-shadow: inset 0 0 0 1.5px var(--accent);
    transform: translateX(2px);
  }
  :global([data-design="studio"]) .fly {
    padding: 8px;
    border-color: var(--border);
    border-radius: 16px;
    box-shadow: var(--shadow);
  }
  :global([data-design="studio"]) .fly-h {
    font: 600 11px/1 var(--ui-font);
    letter-spacing: 0.01em;
    text-transform: none;
  }
  :global([data-design="studio"]) .fly-row {
    border-radius: 10px;
  }
  :global([data-design="studio"]) .fly-row.here {
    background: var(--accent);
    box-shadow: none;
  }
  :global([data-design="studio"]) .fly-row.here :is(.fly-it, .fly-k, .fly-pin) {
    color: var(--on-accent);
  }
  :global([data-design="studio"]) .fly-row.here .fly-dot {
    background: var(--on-accent);
  }
  :global([data-design="studio"]) .sep {
    height: 1px;
    margin: 3px 10px;
    background: var(--border);
  }

  /* ---- Blueprint: a column of drafting cells ruled with hairlines, yellow marks the focused tool. */
  :global([data-design="blueprint"]) .launch {
    gap: 0;
    width: 62px;
    padding: 0;
    background: var(--panel);
    border-right: 1px solid var(--border-strong);
  }
  :global([data-design="blueprint"]) .it {
    height: 40px;
    gap: 4px;
    background: transparent;
    border: none;
    border-bottom: 1px solid var(--border);
    border-radius: 0;
    box-shadow: none;
  }
  :global([data-design="blueprint"]) .it:hover {
    background: var(--hover);
  }
  :global([data-design="blueprint"]) .it:active {
    transform: none;
  }
  :global([data-design="blueprint"]) .l {
    font: 8.5px/1 var(--mono);
    letter-spacing: 0.14em;
  }
  :global([data-design="blueprint"]) .it.on {
    color: var(--accent);
  }
  :global([data-design="blueprint"]) .it.on::after {
    top: 0;
    bottom: 0;
    left: 0;
    right: auto;
    width: 2px;
    height: auto;
    border-radius: 0;
  }
  :global([data-design="blueprint"]) .it.here {
    background: transparent;
    color: var(--accent-2);
    box-shadow: inset 0 0 0 1px var(--accent-2);
  }
  :global([data-design="blueprint"]) .it.here::after {
    background: var(--accent-2);
  }
  :global([data-design="blueprint"]) .it.grp.open {
    color: var(--accent);
    background: var(--hover);
    box-shadow: inset 0 0 0 1px var(--accent);
    transform: none;
  }
  /* The flyout is a ruled drafting table: square cells, hairlines, no shadow. */
  :global([data-design="blueprint"]) .fly {
    padding: 0;
    border-color: var(--border-strong);
    border-radius: 0;
    box-shadow: none;
  }
  :global([data-design="blueprint"]) .fly-h {
    padding: 8px;
    font: 8.5px/1 var(--mono);
    letter-spacing: 0.14em;
    border-bottom: 1px solid var(--border-strong);
  }
  :global([data-design="blueprint"]) .fly-row {
    border-radius: 0;
    border-bottom: 1px solid var(--border);
  }
  :global([data-design="blueprint"]) .fly-row.here {
    box-shadow: inset 0 0 0 1px var(--accent-2);
  }
  :global([data-design="blueprint"]) .fly-row.here .fly-l {
    color: var(--accent-2);
  }
  :global([data-design="blueprint"]) .fly-dot {
    border-radius: 0;
  }
  :global([data-design="blueprint"]) .fly-f {
    padding: 6px 8px;
  }
  :global([data-design="blueprint"]) .sep {
    height: 6px;
    border-bottom: 1px solid var(--border-strong);
  }

  /* ---- TTY: no icons, the key you press after Ctrl+K in large type, inverse video when focused. */
  :global([data-design="tty"]) .launch {
    gap: 0;
    width: 54px;
    padding: 4px 0;
    background: var(--bg);
    border-right: 1px solid var(--border);
  }
  :global([data-design="tty"]) .it {
    height: 36px;
    gap: 1px;
    background: transparent;
    border: none;
    border-radius: 0;
    box-shadow: none;
    font-family: var(--mono);
  }
  :global([data-design="tty"]) .it:active {
    transform: none;
  }
  :global([data-design="tty"]) .it svg {
    display: none;
  }
  :global([data-design="tty"]) .k {
    display: block;
    font: 15px/1 var(--mono);
    color: var(--fg);
  }
  :global([data-design="tty"]) .k.chord {
    font-size: 10px;
    letter-spacing: -0.02em;
  }
  :global([data-design="tty"]) .l {
    font: 9px/1 var(--mono);
    letter-spacing: 0.04em;
  }
  :global([data-design="tty"]) .it:hover .l,
  :global([data-design="tty"]) .it.on .l {
    color: var(--accent);
  }
  :global([data-design="tty"]) .it.on::after {
    content: "*";
    top: 3px;
    right: 5px;
    width: auto;
    height: auto;
    border-radius: 0;
    background: none;
    color: var(--accent);
    font: 11px/1 var(--mono);
  }
  :global([data-design="tty"]) .it.here {
    background: var(--accent);
    color: var(--on-accent);
  }
  :global([data-design="tty"]) .it.here .k,
  :global([data-design="tty"]) .it.here .l,
  :global([data-design="tty"]) .it.here::after {
    color: var(--on-accent);
  }
  :global([data-design="tty"]) .it.grp.open {
    background: transparent;
    box-shadow: inset 0 0 0 1px var(--accent);
    transform: none;
  }
  :global([data-design="tty"]) .it.grp.open :is(.k, .l) {
    color: var(--accent);
  }
  /* The flyout is a plain text menu box: square, monospace, inverse video for the focused tool. */
  :global([data-design="tty"]) .fly {
    padding: 4px 0;
    background: var(--bg);
    border-color: var(--border-strong);
    border-radius: 0;
    box-shadow: none;
    font-family: var(--mono);
  }
  :global([data-design="tty"]) .fly-it {
    font-family: var(--mono);
  }
  :global([data-design="tty"]) .fly-it svg {
    display: none;
  }
  :global([data-design="tty"]) .fly-row {
    border-radius: 0;
  }
  :global([data-design="tty"]) .fly-row:hover .fly-l {
    color: var(--accent);
  }
  :global([data-design="tty"]) .fly-row.here {
    background: var(--accent);
    box-shadow: none;
  }
  :global([data-design="tty"]) .fly-row.here :is(.fly-it, .fly-l, .fly-k, .fly-pin) {
    color: var(--on-accent);
  }
  :global([data-design="tty"]) .fly-dot {
    width: auto;
    height: auto;
    border-radius: 0;
    background: none;
  }
  :global([data-design="tty"]) .fly-dot::before {
    content: "*";
    color: var(--accent);
    font: 11px/1 var(--mono);
  }
  :global([data-design="tty"]) .fly-row.here .fly-dot::before {
    color: var(--on-accent);
  }
  :global([data-design="tty"]) .fly-f {
    font-family: var(--mono);
    border-top: 1px dashed var(--border-strong);
    margin-top: 4px;
  }
  :global([data-design="tty"]) .sep {
    height: 1px;
    margin: 4px 8px;
    border-top: 1px dashed var(--border-strong);
  }
</style>
