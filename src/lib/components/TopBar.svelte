<script lang="ts">
  import { switchDesktop } from "../state.svelte";
  import { api } from "../api";
  import { app, errorText, refreshPorts, runBuild, toast } from "../state.svelte";
  import PrinterChips from "./PrinterChips.svelte";
  import { showMenu } from "../contextmenu.svelte";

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

  let { onOpenProject }: { onOpenProject: () => void } = $props();

  const cfg = $derived(app.project?.loaded.config);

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
  </div>

  <nav class="desks" aria-label="Desktops">
    {#each app.desktops as d, i (i)}
      <button
        class="desk"
        class:on={i === app.desktop}
        class:bound={!!d}
        onclick={() => switchDesktop(i)}
        title={d ? `Desktop ${i + 1}: ${d.split("/").pop()} (Ctrl+K ${i + 1})` : `Desktop ${i + 1}: empty (Ctrl+K ${i + 1})`}>{i + 1}</button>
    {/each}
  </nav>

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
          {app.build.running === "verify" ? "Compiling…" : "✓ Verify"}
        </button>
        <button class="primary" onclick={() => runBuild("upload")} disabled={!!app.build.running || !app.port} title="Compile and upload (Ctrl+K U)">
          {app.build.running === "upload" ? "Uploading…" : "→ Upload"}
        </button>
      {/if}
    </div>

    <div class="printers"><PrinterChips /></div>

    <button class="search" onclick={() => (app.searchOpen = true)} title="Search notes and code (Ctrl+K P)">
      <span class="faint">⌕</span>
      <span class="dim">Search notes and code…</span>
      <kbd>Ctrl+K P</kbd>
    </button>
  {/if}
  {#if WEB && who}<button class="ghost" onclick={openAccount} title="Account, passkeys, device tokens" data-account>{who}</button>{/if}
  {#if WEB && storage}<span class="chip faint" title="Projects are stored in this browser (OPFS). Back them up by connecting to a server or exporting files.">{storage}</span>{/if}
  {#if account && ServerPanel}<ServerPanel onclose={() => (account = false)} />{/if}
  {#if app.leaderArmed}
    <span class="leader mono">Ctrl+K …</span>
  {/if}
</header>

<style>
  .desks {
    display: flex;
    gap: 2px;
    margin: 0 6px;
  }
  .desk {
    min-height: 0;
    width: 18px;
    height: 18px;
    padding: 0;
    font-size: 10px;
    border: 1px solid var(--border);
    background: transparent;
    color: var(--fg-faint);
    justify-content: center;
  }
  .desk.bound {
    color: var(--fg-dim);
    border-color: var(--border-strong);
  }
  .desk.on {
    color: var(--bg);
    background: var(--cyan);
    border-color: var(--cyan);
  }
  header {
    display: flex;
    align-items: center;
    gap: 12px;
    padding: 0 10px;
    border-bottom: 1px solid var(--border);
    background: var(--panel);
    min-width: 0;
  }
  .brand {
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .crumb {
    gap: 6px;
  }
  .board {
    display: flex;
    align-items: center;
    gap: 8px;
  }
  .chip {
    padding: 2px 8px;
    border: 1px solid var(--border);
    border-radius: 999px;
    font-size: 12px;
    color: var(--amber);
  }
  .printers {
    display: flex;
    gap: 4px;
    min-width: 0;
    overflow: hidden;
  }
  .actions {
    display: flex;
    gap: 6px;
  }
  .search {
    margin-left: auto;
    min-width: 260px;
    justify-content: flex-start;
    background: var(--bg);
  }
  .search kbd {
    margin-left: auto;
  }
  .leader {
    color: var(--amber);
    font-size: 12px;
  }
</style>
