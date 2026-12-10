<script lang="ts">
  import { closeProject, switchDesktop } from "../state.svelte";
  import { api } from "../api";
  import { app, errorText, refreshPorts, runBuild, toast } from "../state.svelte";
  import PrinterChips from "./PrinterChips.svelte";
  import { menu, showMenu } from "../contextmenu.svelte";
  import DesignSwitcher from "./DesignSwitcher.svelte";

  // Browser version only: grant USB devices to the page, and the account panel.
  const WEB = import.meta.env.MN_WEB;
  let ServerPanel = $state<typeof import("./web/ServerPanel.svelte").default | null>(null);
  let account = $state(false);
  let who = $state<string | null>(null);
  let storage = $state<string | null>(null);
  if (WEB) {
    void import("../web/backend").then(({ backend }) => {
      who = backend.me ? `${backend.me.name} (${backend.me.role})` : null;
      storage = backend.mode === "local" ? "browser storage" : null;
    });
  }
  async function openAccount(): Promise<void> {
    ServerPanel ??= (await import("./web/ServerPanel.svelte")).default;
    account = true;
  }
  async function addDevice(e: MouseEvent): Promise<void> {
    const { webHardware, requestDevice } = await import("../web/serial");
    const hw = webHardware();
    const grant = (k: "serial" | "usb" | "hid") => async () => {
      try {
        await requestDevice(k);
        await refreshPorts();
      } catch (err) {
        if (!String(err).includes("No port selected") && !String(err).includes("No device selected")) toast(errorText(err), "error");
      }
    };
    const items = [
      hw.serial && { label: "USB serial port (Web Serial)…", action: grant("serial") },
      hw.usb && { label: "USB board with native USB (WebUSB CDC)…", action: grant("usb") },
      hw.hid && { label: "CP2110 USB-UART bridge (WebHID)…", action: grant("hid") },
    ].filter(Boolean) as { label: string; action: () => void }[];
    if (!items.length) {
      toast(hw.secure ? "This browser can't reach USB devices (Chrome or Edge can). Use ports on the server instead, or the desktop app." : "USB access needs a secure page (HTTPS or localhost).", "info", 8000);
      return;
    }
    showMenu(e, items);
  }

  let { onOpenProject, designKey }: { onOpenProject: () => void; designKey: string } = $props();

  const cfg = $derived(app.project?.loaded.config);

  // Narrow windows: the nine desktop buttons fold into one button with a menu.
  function desksMenu(e: MouseEvent): void {
    const r = (e.currentTarget as HTMLElement).getBoundingClientRect();
    showMenu(
      e,
      app.desktops.map((d, i) => ({
        label: `Desktop ${i + 1}: ${d ? d.split("/").pop() : "empty"}`,
        shortcut: `Ctrl+K ${i + 1}`,
        checked: i === app.desktop,
        action: () => switchDesktop(i),
      })).concat(app.project ? [{ label: `Close project ${app.project.name}`, shortcut: "Ctrl+K Shift+W", checked: false, action: () => closeProject() }] : []),
    );
    // Drop down from the button (a keyboard click has no pointer position).
    menu.x = r.left;
    menu.y = r.bottom + 4;
  }

  /** Right-click a desktop: close its project (the current one) or unbind it (another one). */
  function deskMenu(e: MouseEvent, i: number): void {
    e.preventDefault();
    const d = app.desktops[i];
    if (!d) return;
    showMenu(e, [
      {
        label: i === app.desktop ? `Close project ${d.split("/").pop()}` : `Remove ${d.split("/").pop()} from desktop ${i + 1}`,
        action: () => {
          if (i === app.desktop) void closeProject();
          else {
            app.desktops[i] = null;
            localStorage.setItem("mn.desktops.v1", JSON.stringify(app.desktops));
          }
        },
      },
    ]);
  }

  async function choosePort(e: Event): Promise<void> {
    app.port = (e.target as HTMLSelectElement).value;
    try {
      // The port is machine-specific, so it goes in config.local.json.
      app.project = await api.saveLocalConfig({ serial: { port: app.port } });
    } catch (err) {
      toast(errorText(err), "error");
    }
  }
</script>

<header>
  <div class="brand">
    <img src="/icon.svg" alt="" width="18" height="18" />
    <button class="ghost crumb" onclick={onOpenProject} title="Open project (Ctrl+K O)">
      <span class="dim">projects</span>
      <span class="faint">/</span>
      <strong>{app.project?.name ?? "none"}</strong>
    </button>
    {#if app.project}<button class="ghost close-proj" onclick={() => void closeProject()} title="Close this project (Ctrl+K Shift+W): saves the layout and frees this desktop" aria-label="Close project">✕</button>{/if}
  </div>

  <nav class="desks" aria-label="Desktops">
    {#each app.desktops as d, i (i)}
      <button
        class="desk"
        class:on={i === app.desktop}
        class:bound={!!d}
        onclick={() => switchDesktop(i)}
        oncontextmenu={(e) => deskMenu(e, i)}
        title={d ? `Desktop ${i + 1}: ${d.split("/").pop()} (Ctrl+K ${i + 1})` : `Desktop ${i + 1}: empty (Ctrl+K ${i + 1})`}>{i + 1}</button>
    {/each}
  </nav>
  <button class="ghost desk-menu" onclick={desksMenu} aria-haspopup="menu" title={`Desktop ${app.desktop + 1} of ${app.desktops.length}. Switch desktop (Ctrl+K 1…${app.desktops.length})`}>
    <span class="desk on">{app.desktop + 1}</span>
    <span class="faint" aria-hidden="true">▾</span>
  </button>

  {#if app.project}
    <div class="board">
      {#if app.project.build_actions}
        <span class="chip mono" title={cfg?.build.toolchain === "arduino-cli" ? "build.fqbn" : "build.toolchain"}>{cfg?.build.toolchain === "arduino-cli" ? cfg?.build.fqbn : cfg?.build.toolchain}</span>
      {:else}
        <span class="chip faint" title="Build is off for this project (Settings, Ctrl+K S)">no toolchain</span>
      {/if}
      <select value={app.port} onchange={choosePort} onfocus={refreshPorts} title="Serial / upload port">
        {#if !app.ports.length}<option value="">no ports</option>{/if}
        {#each app.ports as p (p.name)}
          <option value={p.name}>{p.name}{p.product ? ` · ${p.product}` : ""}</option>
        {/each}
        {#if app.port && !app.ports.some((p) => p.name === app.port)}
          <option value={app.port}>{app.port} (not connected)</option>
        {/if}
      </select>
      {#if WEB}<button class="ghost" onclick={addDevice} title="Give this page access to a USB device">+ device</button>{/if}
    </div>

    <div class="actions">
      {#if app.project.build_actions}
        <button onclick={() => runBuild("verify")} disabled={!!app.build.running} title="Compile (Ctrl+K V)">
          <span class="ic" aria-hidden="true">{app.build.running === "verify" ? "…" : "✓"}</span>
          <span class="lbl">{app.build.running === "verify" ? "Compiling…" : "Verify"}</span>
        </button>
        <button class="primary" onclick={() => runBuild("upload")} disabled={!!app.build.running || !app.port} title="Compile and upload (Ctrl+K U)">
          <span class="ic" aria-hidden="true">{app.build.running === "upload" ? "…" : "→"}</span>
          <span class="lbl">{app.build.running === "upload" ? "Uploading…" : "Upload"}</span>
        </button>
      {/if}
    </div>

    <div class="printers"><PrinterChips /></div>

    <button class="search" onclick={() => (app.searchOpen = true)} title="Search notes and code (Ctrl+K P)" aria-label="Search notes and code">
      <span class="faint" aria-hidden="true">⌕</span>
      <span class="dim lbl">Search notes and code…</span>
      <kbd>Ctrl+K P</kbd>
    </button>
  {/if}
  <span class="end" class:push={!app.project}><DesignSwitcher shortcut={designKey} /></span>
  {#if WEB && who}<button class="ghost who" onclick={openAccount} title="Account, passkeys, device tokens" data-account><span>{who}</span></button>{/if}
  {#if WEB && storage}<span class="chip faint store" title="Projects are stored in this browser (OPFS). Back them up by connecting to a server or exporting files.">{storage}</span>{/if}
  {#if account && ServerPanel}<ServerPanel onclose={() => (account = false)} />{/if}
  {#if app.leaderArmed}
    <span class="leader mono">Ctrl+K …</span>
  {/if}
</header>

<style>
  .close-proj {
    min-height: 0;
    padding: 0 6px;
    font-size: 11px;
    color: var(--fg-dim);
  }
  .close-proj:hover {
    color: var(--red, #e55);
  }

  /* Width strategy. Nothing in the bar wraps. The search box gives up its
     width first, then the printer chips, then the project name, toolchain chip and port select truncate.
     Below fixed widths the bar also swaps to compact forms: see the media
     queries at the end. The bar spans the window, so viewport queries match
     its own width. (Not a container query: containment on the header would
     trap the fixed-position account panel and the design picker's z-index.) */
  header {
    flex: none;
    height: var(--bar);
    display: flex;
    align-items: center;
    gap: 12px;
    padding: 0 10px;
    border-bottom: 1px solid var(--border);
    background: var(--panel);
    min-width: 0;
    white-space: nowrap;
  }
  header > :global(*) {
    flex-shrink: 0;
  }
  .brand {
    display: flex;
    align-items: center;
    gap: 6px;
    flex: 0 1 auto;
    min-width: 0;
  }
  .brand img {
    flex: none;
  }
  .crumb {
    gap: 6px;
    flex: 0 1 auto;
    min-width: 0;
  }
  .crumb strong {
    flex: 0 1 auto;
    min-width: 3ch;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .desks {
    display: flex;
    gap: 2px;
    margin: 0 6px;
  }
  .desk {
    display: inline-flex;
    align-items: center;
    flex: none;
    min-height: 0;
    width: 18px;
    height: 18px;
    padding: 0;
    font-size: 10px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: transparent;
    color: var(--fg-faint);
    justify-content: center;
  }
  .desk.bound {
    color: var(--fg-dim);
    border-color: var(--border-strong);
  }
  .desk.on {
    color: var(--on-accent);
    background: var(--cyan);
    border-color: var(--cyan);
  }
  .desk-menu {
    display: none;
    gap: 4px;
    padding: 0 6px;
  }
  .board {
    display: flex;
    align-items: center;
    gap: 8px;
    flex: 0 1 auto;
    min-width: 0;
  }
  .board > button {
    flex: none;
  }
  .board select {
    flex: 0 1 auto;
    min-width: 76px;
    max-width: 240px;
    text-overflow: ellipsis;
  }
  .chip {
    flex: 0 1 auto;
    min-width: 5ch;
    overflow: hidden;
    text-overflow: ellipsis;
    padding: 2px 8px;
    border: 1px solid var(--border);
    border-radius: 999px;
    font-size: 12px;
    color: var(--amber);
  }
  .printers {
    display: flex;
    gap: 4px;
    flex: 0 1000 auto;
    min-width: 0;
    overflow: hidden;
  }
  .printers:empty {
    display: none;
  }
  .actions {
    display: flex;
    gap: 6px;
  }
  .actions:empty {
    display: none;
  }
  .search {
    margin-left: auto;
    /* The huge factor makes this strict: nothing else loses a pixel (and so
       shows an ellipsis) until the search box is down to its icon. */
    flex: 0 1000000 var(--search-w, 260px);
    min-width: min-content;
    justify-content: flex-start;
    background: var(--bg);
  }
  /* Zero basis: the label fills what is left and adds nothing to the
     button's min-content width, which is then the icon plus the shortcut. */
  .search .lbl {
    flex: 1 1 0;
    width: 0;
    min-width: 0;
    text-align: left;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .search kbd {
    flex: none;
  }
  .end.push {
    margin-left: auto;
  }
  .who {
    flex: 0 1 auto;
    min-width: 5ch;
  }
  .who span {
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .store {
    flex: none;
  }
  .leader {
    color: var(--amber);
    font-size: 12px;
  }

  /* 1: the search box becomes an icon; the design switcher keeps its swatch. */
  @media (max-width: 1100px) {
    .search {
      flex: none;
      justify-content: center;
    }
    .search .lbl,
    .search kbd,
    .end :global(.nm) {
      display: none;
    }
  }
  /* 2: nine desktop buttons become one with a menu; the crumb is the name
     alone; the browser version drops its storage note. */
  @media (max-width: 1000px) {
    .desks,
    .crumb .dim,
    .crumb .faint,
    .store {
      display: none;
    }
    .desk-menu {
      display: inline-flex;
    }
  }
  /* 3: tighter spacing, icon-only Verify / Upload. */
  @media (max-width: 720px) {
    header {
      gap: 6px;
      padding: 0 6px;
    }
    .board {
      gap: 6px;
    }
    .actions .lbl {
      display: none;
    }
    .leader {
      position: absolute;
      top: calc(var(--bar) + 4px);
      right: 6px;
      z-index: 60;
      padding: 2px 8px;
      background: var(--panel);
      border: 1px solid var(--border);
      border-radius: var(--radius);
    }
  }
</style>
