<script lang="ts">
  import { api, type ProjectConfig } from "../api";
  import { app, errorText, toast , closeColumn } from "../state.svelte";
  import { AUTOSAVE_DELAYS, saveAutosave } from "../autosave";
  import { setStructureTintLevel, structureTintLevel, TINT_LEVELS, type TintLevel } from "../editor/structure";
  import ContainerRuntime from "./containers/ContainerRuntime.svelte";
  // One setting for every editor and the rendered view (also in the editor menu).
  let tints = $state<TintLevel>(structureTintLevel());
  const TINT_LABELS: Record<TintLevel, string> = { off: "Off", subtle: "Subtle", medium: "Medium" };
  function setTints(l: TintLevel): void {
    tints = l;
    setStructureTintLevel(l);
  }
  import AiSettings from "./AiSettings.svelte";
  import ProvidersPanel from "./ProvidersPanel.svelte";
  import { DESIGNS, design, setDesign, type DesignId } from "../design.svelte";
  import SyncSettings from "./SyncSettings.svelte";
  import ChannelsPanel from "./ChannelsPanel.svelte";
  import { codeApi, type LspStatus, type PioProject } from "../codeapi";
  import { lspEnabled, setLspEnabled } from "../lsp";
  import { gfxApi, passed, selfTest, type GfxStatus } from "../graphics";
  let gfx = $state<GfxStatus | null>(null);
  $effect(() => {
    void gfxApi.status().then((g) => (gfx = g), () => undefined);
  });
  async function retest(): Promise<void> {
    const r = selfTest();
    await gfxApi.saveTest(r);
    gfx = await gfxApi.status();
    toast(passed(r) ? `Graphics OK: ${r.renderer ?? "WebGL2"}` : `Graphics self-test failed: ${r.error}`, passed(r) ? "ok" : "error", 6000);
  }
  async function setSafe(mode: "auto" | "on" | "off"): Promise<void> {
    await gfxApi.setSafe(mode);
    gfx = await gfxApi.status();
    toast("Takes effect when the app restarts.", "info");
  }
  import { openSingleton } from "../state.svelte";

  let lspOn = $state(lspEnabled());
  let lspInfo = $state<LspStatus | null>(null);
  let pio = $state<PioProject | null>(null);
  let planText = $state<string[]>([]);
  $effect(() => {
    void app.project?.root;
    void codeApi.lspStatus().then((s) => (lspInfo = s), () => undefined);
    void codeApi.pioProject().then((p) => (pio = p), () => undefined);
  });
  $effect(() => {
    void app.project?.loaded.config.build.toolchain;
    void codeApi.buildPlan("verify", null).then((p) => (planText = p), () => (planText = []));
  });
  async function prepareArduino(): Promise<void> {
    try {
      const p = await codeApi.lspPrepareArduino();
      toast(`clangd database written to ${p}`, "ok");
      lspInfo = await codeApi.lspStatus();
    } catch (e) {
      toast(errorText(e), "error", 8000);
    }
  }
  const extra = (k: string): string => ((draft?.build as Record<string, unknown> | undefined)?.[k] as string | undefined) ?? "";
  function setExtra(k: string, v: string): void {
    edit((d) => {
      const b = d.build as Record<string, unknown>;
      if (v.trim()) b[k] = v;
      else delete b[k];
    });
  }

  // Editor preferences apply to every project and take effect immediately.
  function setAutosave(patch: Partial<typeof app.autosave>): void {
    Object.assign(app.autosave, patch);
    saveAutosave($state.snapshot(app.autosave));
  }

  let { index }: { index: number } = $props();

  // Standard rates. The backend accepts a wider list; this is the common UI subset.
  const BAUDS = [9600, 19200, 38400, 57600, 115200, 230400, 250000, 460800, 500000, 921600, 1000000, 2000000];

  // Start from a plain snapshot so edits do not touch the live store until saved.
  let draft = $state<ProjectConfig | null>(null);
  let dirty = $state(false);
  let problem = $state<string | null>(null);

  $effect(() => {
    if (!draft && app.project) draft = $state.snapshot(app.project.loaded.config) as ProjectConfig;
  });

  async function save(): Promise<void> {
    if (!draft) return;
    try {
      // The checks list is edited in the Checks column: keep what is saved, not this draft's copy.
      if (app.project) draft.checks = $state.snapshot(app.project.loaded.config.checks);
      app.project = await api.saveConfig(draft);
      draft = $state.snapshot(app.project.loaded.config) as ProjectConfig;
      dirty = false;
      problem = null;
      toast("Settings saved", "ok", 1500);
    } catch (e) {
      problem = errorText(e);
    }
  }

  function edit(fn: (d: ProjectConfig) => void): void {
    if (!draft) return;
    fn(draft);
    dirty = true;
  }
</script>

<section class="col" onfocusin={() => (app.focused = index)}>
  <header>
    <span class="name">Project settings</span>
    <span class="spacer"></span>
    {#if app.project}<span class="faint mono">.maker/config.json</span>{/if}
      <button class="ghost col-close" onclick={() => closeColumn(index)} aria-label="Close" title="Close (Ctrl+K W)">✕</button>
  </header>

  {#if problem}<div class="notice err">{problem}</div>{/if}

  {#if draft}
    <div class="col-body">
      <h4>Editor <span class="faint small">(all projects, applies immediately)</span></h4>
      <label class="field">
        <span>Autosave</span>
        <input type="checkbox" checked={app.autosave.enabled} onchange={(e) => setAutosave({ enabled: e.currentTarget.checked })} aria-label="Autosave" />
      </label>
      <label class="field">
        <span>Save after</span>
        <select value={app.autosave.delayMs} onchange={(e) => setAutosave({ delayMs: +e.currentTarget.value })} disabled={!app.autosave.enabled} aria-label="Autosave delay">
          {#each AUTOSAVE_DELAYS as d (d)}<option value={d}>{d < 1000 ? `${d} ms` : `${d / 1000} s`} pause</option>{/each}
        </select>
      </label>
      <p class="hint">Files also save when you leave the editor, close it, build, switch project or close the window. Remote files (SSH) are saved by hand.</p>
      <label class="field">
        <span>Structure tints</span>
        <select value={tints} onchange={(e) => setTints(e.currentTarget.value as TintLevel)} aria-label="Structure tints">
          {#each TINT_LEVELS as l (l)}<option value={l}>{TINT_LABELS[l]}</option>{/each}
        </select>
      </label>
      <p class="hint">Faint background tints for code blocks, functions and Markdown sections, in every editor and the rendered view (this device).</p>

      <label class="field">
        <span>Interface design</span>
        <select value={design.id} onchange={(e) => setDesign(e.currentTarget.value as DesignId)} aria-label="Interface design">
          {#each DESIGNS as d (d.id)}<option value={d.id}>{d.name} ({d.scheme})</option>{/each}
        </select>
      </label>
      <p class="hint">{DESIGNS.find((d) => d.id === design.id)?.about} Also in the top bar; Ctrl+K . switches to the next one.</p>

      <h4>Project</h4>
      <label class="field">
        <span>Name</span>
        <input type="text" value={draft.project_name} oninput={(e) => edit((d) => (d.project_name = e.currentTarget.value))} />
      </label>
      <label class="field">
        <span>Virtual desktop</span>
        <input type="number" min="1" max="9" value={draft.virtual_desktop} oninput={(e) => edit((d) => (d.virtual_desktop = +e.currentTarget.value))} />
      </label>
      <p class="hint">The project opens on this desktop (Ctrl+K 1–9) when that desktop is free; otherwise on the current one.</p>

      <h4>Build</h4>
      <label class="field">
        <span>Enabled</span>
        <input type="checkbox" checked={draft.build.enabled} onchange={(e) => edit((d) => (d.build.enabled = e.currentTarget.checked))} />
      </label>
      <label class="field">
        <span>Toolchain</span>
        <select value={draft.build.toolchain} onchange={(e) => edit((d) => (d.build.toolchain = e.currentTarget.value as ProjectConfig["build"]["toolchain"]))}>
          <option value="none">none</option>
          <option value="arduino-cli">arduino-cli</option>
          <option value="platformio">PlatformIO</option>
          <option value="cmake">CMake</option>
          <option value="make">Make</option>
          <option value="cargo">Cargo (Rust)</option>
          <option value="custom_script">custom script</option>
          {#if draft.build.toolchain === "unsupported"}<option value="unsupported" disabled>unknown (from another version)</option>{/if}
        </select>
      </label>
      {#if draft.build.toolchain === "platformio"}
        <label class="field"><span>Environment</span>
          <select value={extra("environment")} onchange={(e) => setExtra("environment", e.currentTarget.value)}>
            <option value="">default ({pio?.default_envs.join(", ") || "all"})</option>
            {#each pio?.envs ?? [] as env (env.name)}<option value={env.name}>{env.name} ({env.board ?? "?"})</option>{/each}
          </select>
        </label>
        {#if !pio}<p class="hint">No platformio.ini at the project root.</p>{/if}
      {:else if draft.build.toolchain === "cmake"}
        <label class="field"><span>Generator</span><input class="mono" value={extra("generator")} placeholder="Ninja" oninput={(e) => setExtra("generator", e.currentTarget.value)} /></label>
        <label class="field"><span>Build type</span><input class="mono" value={extra("build_type")} placeholder="Debug" oninput={(e) => setExtra("build_type", e.currentTarget.value)} /></label>
        <label class="field"><span>Toolchain file</span><input class="mono" value={extra("toolchain_file")} placeholder="cmake/arm-none-eabi.cmake" oninput={(e) => setExtra("toolchain_file", e.currentTarget.value)} /></label>
        <label class="field"><span>Flash target</span><input class="mono" value={extra("flash_target")} placeholder="flash" oninput={(e) => setExtra("flash_target", e.currentTarget.value)} /></label>
      {:else if draft.build.toolchain === "make"}
        <label class="field"><span>Target</span><input class="mono" value={extra("target")} placeholder="(default)" oninput={(e) => setExtra("target", e.currentTarget.value)} /></label>
        <label class="field"><span>Flash target</span><input class="mono" value={extra("flash_target")} placeholder="flash" oninput={(e) => setExtra("flash_target", e.currentTarget.value)} /></label>
      {:else if draft.build.toolchain === "cargo"}
        <label class="field"><span>Target triple</span><input class="mono" value={extra("target")} placeholder="thumbv7em-none-eabihf" oninput={(e) => setExtra("target", e.currentTarget.value)} /></label>
        <label class="field"><span>Features</span><input class="mono" value={extra("features")} placeholder="defmt" oninput={(e) => setExtra("features", e.currentTarget.value)} /></label>
        <label class="field"><span>Flash runner</span><input class="mono" value={extra("runner")} placeholder="probe-rs run --chip STM32F401CCUx target/…" oninput={(e) => setExtra("runner", e.currentTarget.value)} /></label>
      {:else if draft.build.toolchain === "custom_script"}
        <label class="field"><span>Build command</span><input class="mono" value={extra("custom_build_command")} placeholder="./tools/build.sh" oninput={(e) => setExtra("custom_build_command", e.currentTarget.value)} /></label>
        <label class="field"><span>Flash command</span><input class="mono" value={extra("custom_flash_command")} placeholder={"./tools/flash.sh {port}"} oninput={(e) => setExtra("custom_flash_command", e.currentTarget.value)} /></label>
        <label class="field"><span>Error regex</span><input class="mono" value={extra("error_regex")} placeholder="(?P<file>…):(?P<line>\d+): (?P<message>.*)" oninput={(e) => setExtra("error_regex", e.currentTarget.value)} /></label>
        <p class="hint">Runs through the system shell, only when you press Verify or Upload.</p>
      {/if}
      {#if planText.length && !dirty}<p class="hint">Verify runs: <span class="mono">{planText.join(" && ")}</span></p>{/if}
      <label class="field">
        <span>Board (FQBN)</span>
        <input type="text" class="mono" placeholder="arduino:avr:uno" value={draft.build.fqbn ?? ""} oninput={(e) => edit((d) => (d.build.fqbn = e.currentTarget.value || null))} />
      </label>
      <p class="hint">vendor:arch:board. <button class="ghost" onclick={() => openSingleton("boards")}>Pick a board…</button> (Ctrl+K K)</p>
      <label class="field">
        <span>Sketch folder</span>
        <input type="text" class="mono" value={draft.build.sketch} oninput={(e) => edit((d) => (d.build.sketch = e.currentTarget.value))} />
      </label>
      <p class="hint">Relative to the project. Must stay inside it.</p>

      <h4>Graphics</h4>
      {#if gfx}
        {@const t = gfx.prefs.last_test}
        <p class="hint">
          {#if t}{passed(t) ? "Self-test passed" : `Self-test failed: ${t.error}`} · {t.renderer ?? "no renderer"} · WebGPU {t.webgpu ? "available" : "not available"} · cross-origin isolated {t.isolated ? "yes" : "no"} · SharedArrayBuffer {t.sab ? "yes" : "no"}{:else}No self-test yet.{/if}
          <button class="ghost" onclick={retest}>Run self-test</button>
        </p>
        <label class="field" title="Disables WebKitGTK's DMA-BUF renderer and compositing (fixes blank windows on some NVIDIA/Wayland setups). Applied at the next start.">
          <span>Safe rendering</span>
          <select value={gfx.prefs.safe === null ? "auto" : gfx.prefs.safe ? "on" : "off"} onchange={(e) => setSafe(e.currentTarget.value as "auto" | "on" | "off")}>
            <option value="auto">automatic{gfx.nvidia_wayland ? " (on: NVIDIA + Wayland)" : ""}</option>
            <option value="on">on</option>
            <option value="off">off</option>
          </select>
        </label>
        <p class="hint">Active now: {gfx.active ? "yes" : "no"}. MN_SAFE_GRAPHICS=1 forces it on.</p>
      {/if}

      <h4>Code intelligence</h4>
      <label class="field" title="Diagnostics, completion, hover and go to definition from the language servers installed on this machine: clangd (C/C++), rust-analyzer, typescript-language-server, svelte-language-server">
        <span>Language servers</span>
        <input type="checkbox" checked={lspOn} onchange={(e) => { lspOn = e.currentTarget.checked; setLspEnabled(lspOn); }} />
      </label>
      {#if lspInfo}
        <ul class="lsp-servers" data-lsp-servers>
          {#each lspInfo.servers as s (s.id)}
            <li data-lsp-server={s.id} data-available={s.available} title={s.program ?? s.install}>
              <span class="mono">{s.id}</span>
              <span class="faint">{s.label} (.{s.extensions.join(", .")})</span>
              <span class={s.error ? "bad" : s.available ? "" : "faint"}>
                {#if s.error}{s.error}
                {:else if s.running}running{s.roots.some((r) => r !== ".") ? ` in ${s.roots.join(", ")}` : ""}
                {:else if s.available}found, starts when a file is opened
                {:else}not installed: {s.install}{/if}
              </span>
            </li>
          {/each}
        </ul>
        <p class="hint">
          {lspInfo.available ? "clangd found." : "clangd is not on PATH."}
          {lspInfo.compile_db ? `Compile database: ${lspInfo.compile_db}.` : "No compile_commands.json yet."}
          {#if draft.build.toolchain === "arduino-cli" && draft.build.fqbn}<button class="ghost" onclick={prepareArduino}>Generate for this sketch</button>{/if}
          {#if draft.build.toolchain === "cmake"}CMake writes one to build/ on Verify.{/if}
          {#if draft.build.toolchain === "platformio"}Run <span class="mono">pio run -t compiledb</span> once.{/if}
          Reopen C/C++ files after changing it.
          <button class="ghost" onclick={() => void codeApi.lspStatus().then((s) => (lspInfo = s), () => undefined)}>Refresh</button>
        </p>
      {/if}

      <h4>Serial</h4>
      <label class="field">
        <span>Baud rate</span>
        <select value={draft.serial.baud} onchange={(e) => edit((d) => (d.serial.baud = +e.currentTarget.value))}>
          {#each BAUDS as b (b)}<option value={b}>{b}</option>{/each}
        </select>
      </label>
      <label class="field">
        <span>Send line ending</span>
        <select value={draft.serial.line_ending} onchange={(e) => edit((d) => (d.serial.line_ending = e.currentTarget.value as "lf" | "crlf"))}>
          <option value="lf">LF</option>
          <option value="crlf">CRLF</option>
        </select>
      </label>
      <label class="field">
        <span>Release port for upload</span>
        <input type="checkbox" checked={draft.serial.auto_handoff} onchange={(e) => edit((d) => (d.serial.auto_handoff = e.currentTarget.checked))} />
      </label>
      <p class="hint">{draft.serial.auto_handoff ? "Upload closes the serial monitor on the upload port and reconnects it afterwards." : "Upload is refused while the serial monitor holds the upload port; disconnect it first."}</p>

      {#if !import.meta.env.MN_WEB}
        <h4>Containers <span class="faint small">(sandbox for AI-written code, Wolfi templates)</span></h4>
        <ContainerRuntime />
      {/if}
      {#if !import.meta.env.MN_WEB}<SyncSettings />{/if}
      {#if !import.meta.env.MN_WEB}<ChannelsPanel />{/if}

      <AiSettings onconfig={() => { if (draft && app.project) (draft as Record<string, unknown>).ai = $state.snapshot(app.project.loaded.config).ai; }} />

      <h4>Providers</h4>
      <ProvidersPanel showUsageHubs={false} />

      <div class="footer">
        <button class="primary" onclick={save} disabled={!dirty}>Save settings</button>
        {#if dirty}<span class="amber">unsaved changes</span>{/if}
      </div>
    </div>
  {:else}
    <div class="col-body"><p class="faint">Open a project first.</p></div>
  {/if}
</section>

<style>
  .small {
    font-size: 11px;
    font-weight: normal;
  }
  h4 {
    margin: 14px 0 8px;
    font-size: 11px;
    letter-spacing: 0.08em;
    text-transform: uppercase;
    color: var(--fg-dim);
  }
  h4:first-child {
    margin-top: 0;
  }
  .lsp-servers {
    list-style: none;
    margin: 4px 0 6px;
    padding: 0;
    font-size: 12px;
  }
  .lsp-servers li {
    display: flex;
    flex-wrap: wrap;
    gap: 2px 8px;
    padding: 2px 0;
  }
  .footer {
    display: flex;
    align-items: center;
    gap: 12px;
    margin-top: 16px;
  }
</style>
