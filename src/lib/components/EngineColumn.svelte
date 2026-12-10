<script lang="ts">
  import { open as pickFolder } from "@tauri-apps/plugin-dialog";
  import ClusterPanel from "./ClusterPanel.svelte";
  import { ai, refreshStatus } from "../ai.svelte";
  import {
    benchLine,
    driveLabel,
    engineApi,
    engineChatModelRef,
    fitBadge,
    formatBytes,
    integrityStatus,
    formatHardwareLine,
    loadModeLabel,
    modelKey,
    onEngineProgress,
    onEngineStatus,
    progressPercent,
    type CatalogModel,
    type LibraryView,
    type LoadMode,
    type RunOverrides,
    type RunPlanView,
    type TransferMode,
    type FullCheckRow,
    type WeightRecord,
    type EngineProgress,
    type EngineSettings,
    type HardwareInfo,
    type ImportCandidate,
    type InstalledModel,
    type RuntimeInstallMethod,
    type RuntimePreference,
    type RuntimeStatus,
    type ServerStatus,
  } from "../engineapi";
  import { app, closeColumn, errorText, openSingleton, toast } from "../state.svelte";

  // Built-in local model engine column (ADR 0024 §10): hardware summary, runtime
  // installation, running server supervision, installed models, external cache
  // import, and Unsloth GGUF catalog downloads.
  let { index = 0, embedded = false }: { index?: number; embedded?: boolean } = $props();

  let hw = $state<HardwareInfo | null>(null);
  let runtime = $state<RuntimeStatus | null>(null);
  let status = $state<ServerStatus>({ state: "stopped" });
  let installed = $state<InstalledModel[]>([]);
  let imports = $state<ImportCandidate[]>([]);
  let catalog = $state<CatalogModel[]>([]);
  let serverLog = $state<string[]>([]);
  let runtimeLog = $state<string[]>([]);
  let settings = $state<EngineSettings | null>(null);
  let showSettings = $state(false);
  let savingSettings = $state(false);
  let loading = $state(false);
  let error = $state<string | null>(null);

  /** Active pull progress keyed by catalog/model id. */
  let pulls = $state<Record<string, { done: number; total: number; line: string | null }>>({});
  /** Models currently being imported, keyed by candidate path. */
  let importing = $state<Record<string, boolean>>({});
  /** Optional vision projector toggle per catalog id. */
  let includeMmproj = $state<Record<string, boolean>>({});
  let startingModel = $state<string | null>(null);
  let stopping = $state(false);

  // Model libraries on other drives (ADR 0024, "Model libraries on other drives").
  let libraries = $state<LibraryView[]>([]);
  let addReadOnly = $state(false);
  let addingLibrary = $state(false);
  /** Library id → running action ("scan" | "bench"). */
  let libBusy = $state<Record<string, string>>({});
  let benchWrite = $state<Record<string, boolean>>({});
  let benchProgress = $state<Record<string, { done: number; total: number; line: string | null }>>({});
  /** Copy/move progress keyed by model key (`<library>:<path>`). */
  let transfers = $state<Record<string, { done: number; total: number; line: string | null }>>({});
  /** Chosen destination library per model key. */
  let moveTarget = $state<Record<string, string>>({});
  /** Model key whose run options panel is open. */
  let planOpen = $state<string | null>(null);
  let planView = $state<RunPlanView | null>(null);
  let planOverrides = $state<RunOverrides>({});
  let planBusy = $state(false);
  /** Integrity records per model key; the open integrity panel; last full check. */
  let integrity = $state<Record<string, WeightRecord[]>>({});
  let integrityOpen = $state<string | null>(null);
  let integrityBusy = $state<string | null>(null);
  let integrityCheck = $state<Record<string, FullCheckRow[]>>({});
  /** Download destination library ("" = the library marked default for new downloads). */
  let downloadLibrary = $state("");

  const hwLine = $derived(formatHardwareLine(hw));
  const installedIds = $derived(new Set(installed.map((m) => m.id)));
  const installedUniqueIds = $derived([...installedIds]);
  const runningModel = $derived(status.state === "running" ? status.model : null);
  const writableLibraries = $derived(libraries.filter((l) => l.online && !l.effective_read_only));
  const libraryById = $derived(new Map(libraries.map((l) => [l.id, l])));

  async function refreshAll(): Promise<void> {
    loading = true;
    try {
      const [st, h, rt, mods, cat, imp, logs, cfg, libs] = await Promise.all([
        engineApi.status().catch(() => ({ state: "stopped" }) as ServerStatus),
        engineApi.hardware().catch(() => null),
        engineApi.runtimeStatus().catch(() => null),
        engineApi.models().catch(() => [] as InstalledModel[]),
        engineApi.catalog().catch(() => [] as CatalogModel[]),
        engineApi.importScan().catch(() => [] as ImportCandidate[]),
        engineApi.log(80).catch(() => [] as string[]),
        engineApi.settingsGet().catch(() => null),
        engineApi.libraries().catch(() => [] as LibraryView[]),
      ]);
      libraries = libs;
      status = st;
      if (h) hw = h;
      if (rt) {
        runtime = rt;
        if (rt.log.length) runtimeLog = rt.log;
      }
      installed = mods;
      void loadIntegrity(mods);
      catalog = cat;
      imports = imp;
      serverLog = logs;
      if (cfg && !showSettings) settings = cfg;
    } finally {
      loading = false;
    }
  }

  function handleProgress(e: EngineProgress): void {
    if (e.op === "pull") {
      if (e.done > 0 && e.total > 0 && e.done >= e.total && e.line?.startsWith("installed ")) {
        const next = { ...pulls };
        delete next[e.id];
        pulls = next;
      } else {
        pulls = {
          ...pulls,
          [e.id]: {
            done: e.done,
            total: e.total,
            line: e.line ?? pulls[e.id]?.line ?? null,
          },
        };
      }
    } else if (e.op === "runtime_install" && e.line) {
      runtimeLog = [...runtimeLog.slice(-399), e.line];
    } else if (e.op === "transfer" && transfers[e.id]) {
      const prev = transfers[e.id];
      transfers = {
        ...transfers,
        [e.id]: { done: e.total > 1 ? e.done : prev.done, total: e.total > 1 ? e.total : prev.total, line: e.line ?? prev.line },
      };
    } else if (e.op === "bench" && libBusy[e.id]) {
      benchProgress = { ...benchProgress, [e.id]: { done: e.done, total: e.total, line: e.line } };
    }
  }

  async function loadIntegrity(mods: InstalledModel[]): Promise<void> {
    const rows = await Promise.all(
      mods.map(async (m) => [modelKey(m), await engineApi.integrity(m.id, m.library_id).catch(() => null)] as const),
    );
    const next: Record<string, WeightRecord[]> = {};
    for (const [k, r] of rows) if (r) next[k] = r;
    integrity = next;
  }

  async function verifyModel(m: InstalledModel): Promise<void> {
    const key = modelKey(m);
    integrityBusy = key;
    error = null;
    try {
      const rows = await engineApi.integrityVerify(m.id, m.library_id);
      integrityCheck = { ...integrityCheck, [key]: rows };
      const bad = rows.filter((r) => !r.check.ok).length;
      toast(bad ? `${m.id}: ${bad} file${bad === 1 ? "" : "s"} differ from the record` : `${m.id}: all files match`, bad ? "error" : "ok", 4000);
    } catch (e) {
      error = errorText(e);
      toast(error, "error", 6000);
    } finally {
      integrityBusy = null;
      integrity = { ...integrity, [key]: await engineApi.integrity(m.id, m.library_id).catch(() => integrity[key] ?? []) };
    }
  }

  async function reapproveModel(m: InstalledModel): Promise<void> {
    const ok = confirm(
      `Re-approve ${m.id}?\n\nIts files no longer match the hash recorded when they were installed or first verified. ` +
        `Re-approving hashes them as they are now and trusts that version: the model loads again, and only a later change is caught. ` +
        `Only do this if you changed the file yourself (re-downloaded, re-quantised, edited metadata) or otherwise trust where it came from.`,
    );
    if (!ok) return;
    const key = modelKey(m);
    integrityBusy = key;
    error = null;
    try {
      integrity = { ...integrity, [key]: await engineApi.integrityReapprove(m.id, m.library_id) };
      const next = { ...integrityCheck };
      delete next[key];
      integrityCheck = next;
      toast(`${m.id} re-approved; it can load again`, "ok", 3000);
    } catch (e) {
      error = errorText(e);
      toast(error, "error", 6000);
    } finally {
      integrityBusy = null;
    }
  }

  async function archiveModel(m: InstalledModel): Promise<void> {
    if (!confirm(`Archive ${m.id}? It is moved (copied, verified, then deleted here) to a connected external or network library, so it no longer takes space on this drive.`)) return;
    await runTransfer(m, () => engineApi.modelArchive(m.library_id, m.path), "archive to");
  }

  async function refreshLibraries(): Promise<void> {
    const [libs, mods] = await Promise.all([
      engineApi.libraries().catch(() => libraries),
      engineApi.models().catch(() => installed),
    ]);
    libraries = libs;
    installed = mods;
    void loadIntegrity(mods);
  }

  async function addLibrary(): Promise<void> {
    error = null;
    const picked = await pickFolder({ directory: true, multiple: false, title: "Choose a folder for models (any drive)" }).catch(() => null);
    const path = Array.isArray(picked) ? picked[0] : picked;
    if (!path) return;
    addingLibrary = true;
    try {
      const res = await engineApi.libraryAdd(path, null, addReadOnly);
      const n = res.scan?.added ?? 0;
      toast(`Added ${res.library.name} (${driveLabel(res.library.drive, res.library.removable)}), ${n} model${n === 1 ? "" : "s"} found`, "ok");
      if (res.scan_error) toast(res.scan_error, "error", 6000);
      await refreshLibraries();
    } catch (e) {
      error = errorText(e);
      toast(error, "error", 6000);
    } finally {
      addingLibrary = false;
    }
  }

  async function libraryAction(id: string, kind: "scan" | "bench"): Promise<void> {
    error = null;
    libBusy = { ...libBusy, [id]: kind };
    try {
      if (kind === "scan") {
        const r = await engineApi.libraryScan(id);
        toast(`Scan: ${r.added} new, ${r.updated} changed, ${r.removed} gone`, "ok", 2500);
      } else {
        const r = await engineApi.libraryBench(id, !!benchWrite[id]);
        toast(`Benchmark: ${benchLine(r)}`, "ok", 4000);
      }
      await refreshLibraries();
    } catch (e) {
      error = errorText(e);
      toast(error, "error", 6000);
    } finally {
      const next = { ...libBusy };
      delete next[id];
      libBusy = next;
      const bp = { ...benchProgress };
      delete bp[id];
      benchProgress = bp;
    }
  }

  async function updateLibrary(id: string, patch: { readOnly?: boolean; preferredForNew?: boolean }): Promise<void> {
    error = null;
    try {
      await engineApi.libraryUpdate(id, patch);
      await refreshLibraries();
    } catch (e) {
      error = errorText(e);
      toast(error, "error");
    }
  }

  async function removeLibrary(lib: LibraryView): Promise<void> {
    if (!confirm(`Forget the library "${lib.name}"? Its files stay on the drive; the app just stops listing them.`)) return;
    try {
      await engineApi.libraryRemove(lib.id);
      toast(`Removed ${lib.name} from the library list`, "info", 2000);
      await refreshLibraries();
    } catch (e) {
      error = errorText(e);
      toast(error, "error");
    }
  }

  async function runTransfer(m: InstalledModel, job: () => Promise<{ library_name: string }>, verb: string): Promise<void> {
    const key = modelKey(m);
    error = null;
    transfers = { ...transfers, [key]: { done: 0, total: m.bytes * 2, line: verb } };
    try {
      const out = await job();
      toast(`${m.id}: ${verb} ${out.library_name} done (verified)`, "ok");
      await refreshLibraries();
    } catch (e) {
      const msg = errorText(e);
      error = msg;
      toast(msg, msg.toLowerCase().includes("cancel") ? "info" : "error", 6000);
    } finally {
      const next = { ...transfers };
      delete next[key];
      transfers = next;
    }
  }

  function transferTo(m: InstalledModel, mode: TransferMode): void {
    const to = moveTarget[modelKey(m)];
    if (!to) return;
    void runTransfer(m, () => engineApi.modelTransfer(m.library_id, m.path, to, mode), mode === "move" ? "move to" : "copy to");
  }

  function pinFast(m: InstalledModel): void {
    void runTransfer(m, () => engineApi.modelPinFast(m.library_id, m.path), "pin to");
  }

  async function openPlan(m: InstalledModel): Promise<void> {
    const key = modelKey(m);
    if (planOpen === key) {
      planOpen = null;
      return;
    }
    planOpen = key;
    planView = null;
    planOverrides = { ...(settings?.run_overrides?.[m.id] ?? {}) };
    await previewPlan(m);
  }

  async function previewPlan(m: InstalledModel): Promise<void> {
    planBusy = true;
    try {
      planView = await engineApi.runPlan(m.id, m.library_id, $state.snapshot(planOverrides) as RunOverrides);
    } catch (e) {
      error = errorText(e);
    } finally {
      planBusy = false;
    }
  }

  function cleanOverrides(o: RunOverrides): RunOverrides | null {
    const out: RunOverrides = {};
    if (o.load_mode) out.load_mode = o.load_mode;
    if (o.gpu_layers && o.gpu_layers.trim()) out.gpu_layers = o.gpu_layers.trim();
    if (o.n_cpu_moe !== null && o.n_cpu_moe !== undefined && Number.isFinite(o.n_cpu_moe)) out.n_cpu_moe = o.n_cpu_moe;
    if (o.cpu_moe) out.cpu_moe = true;
    return Object.keys(out).length ? out : null;
  }

  async function savePlanOverrides(m: InstalledModel): Promise<void> {
    try {
      settings = await engineApi.runOverridesSet(m.id, cleanOverrides($state.snapshot(planOverrides) as RunOverrides));
      toast(`Run options saved for ${m.id}`, "ok", 1500);
    } catch (e) {
      error = errorText(e);
    }
  }

  $effect(() => {
    void refreshAll();
    const unProgress = onEngineProgress(handleProgress);
    const unStatus = onEngineStatus((st) => {
      status = st;
      void engineApi.log(80).then((l) => (serverLog = l), () => undefined);
      if (st.state === "running") {
        void refreshStatus();
      }
    });
    return () => {
      void unProgress.then((f) => f());
      void unStatus.then((f) => f());
    };
  });

  // Poll server logs while starting or running so the log tail stays fresh.
  $effect(() => {
    if (status.state !== "starting" && status.state !== "running") return;
    const timer = setInterval(() => {
      void engineApi.log(80).then((l) => (serverLog = l), () => undefined);
    }, 1500);
    return () => clearInterval(timer);
  });

  // While a model runs, poll the status too: a server that died (for example
  // because its drive was unplugged) is then reported right away.
  $effect(() => {
    if (status.state !== "running") return;
    const timer = setInterval(() => {
      void engineApi.status().then((st) => {
        if (st.state !== status.state) status = st;
      }, () => undefined);
    }, 3000);
    return () => clearInterval(timer);
  });

  async function installRuntime(method: RuntimeInstallMethod): Promise<void> {
    error = null;
    runtimeLog = [];
    if (runtime) runtime = { ...runtime, installing: true };
    try {
      const rt = await engineApi.runtimeInstall(method);
      runtime = rt;
      if (rt.log.length) runtimeLog = rt.log;
      toast(`Runtime (${rt.tag} ${rt.backend}) installed`, "ok");
    } catch (e) {
      error = errorText(e);
      toast(error, "error", 6000);
      await engineApi.runtimeStatus().then((rt) => (runtime = rt), () => undefined);
    }
  }

  async function startModel(modelId: string, library: string | null = null, overrides: RunOverrides | null = null): Promise<void> {
    error = null;
    startingModel = library ? `${library}:${modelId}` : modelId;
    try {
      status = await engineApi.start(modelId, null, null, library, overrides);
      installed = await engineApi.models().catch(() => installed);
      serverLog = await engineApi.log(80).catch(() => []);
      await refreshStatus();
      toast(`Model ${modelId} is running`, "ok");
    } catch (e) {
      error = errorText(e);
      if (error.includes("re-approve")) {
        const m = installed.find((x) => x.id === modelId && (!library || x.library_id === library));
        if (m) {
          integrityOpen = modelKey(m);
          integrity = { ...integrity, [modelKey(m)]: await engineApi.integrity(m.id, m.library_id).catch(() => []) };
        }
      }
      status = await engineApi.status().catch(() => ({ state: "failed", message: error ?? "start failed" }));
      serverLog = await engineApi.log(80).catch(() => []);
      toast(error, "error", 6000);
    } finally {
      startingModel = null;
    }
  }

  async function stopServer(): Promise<void> {
    error = null;
    stopping = true;
    try {
      status = await engineApi.stop();
      toast("Engine stopped", "info", 1500);
    } catch (e) {
      error = errorText(e);
    } finally {
      stopping = false;
    }
  }

  async function useInAiChat(modelId: string): Promise<void> {
    const ref = engineChatModelRef(modelId);
    ai.modelRef = ref;
    openSingleton("chat");
    await refreshStatus();
    ai.modelRef = ref;
  }

  async function deleteInstalled(modelId: string): Promise<void> {
    error = null;
    try {
      await engineApi.deleteModel(modelId);
      toast(`Deleted ${modelId}`, "info", 2000);
      await refreshAll();
    } catch (e) {
      error = errorText(e);
      toast(error, "error");
    }
  }

  async function importOne(cand: ImportCandidate): Promise<void> {
    error = null;
    importing = { ...importing, [cand.path]: true };
    try {
      const entry = await engineApi.importModel(cand, !!includeMmproj[cand.path]);
      toast(`Imported ${entry.id}`, "ok");
      await refreshAll();
    } catch (e) {
      error = errorText(e);
      toast(error, "error", 6000);
    } finally {
      const next = { ...importing };
      delete next[cand.path];
      importing = next;
    }
  }

  async function pullCatalogModel(entry: CatalogModel): Promise<void> {
    error = null;
    pulls = {
      ...pulls,
      [entry.id]: { done: 0, total: entry.bytes, line: `downloading ${entry.file}` },
    };
    try {
      await engineApi.pull(entry.id, !!includeMmproj[entry.id], downloadLibrary || null);
      toast(`Downloaded ${entry.id}`, "ok");
      await refreshAll();
    } catch (e) {
      const msg = errorText(e);
      if (!msg.toLowerCase().includes("cancel")) {
        error = msg;
        toast(msg, "error", 6000);
      } else {
        toast(`Cancelled ${entry.id}`, "info", 2000);
      }
    } finally {
      const next = { ...pulls };
      delete next[entry.id];
      pulls = next;
    }
  }

  async function cancelPull(id: string): Promise<void> {
    await engineApi.pullCancel(id).catch(() => false);
  }

  async function saveEngineSettings(): Promise<void> {
    if (!settings || savingSettings) return;
    savingSettings = true;
    error = null;
    try {
      settings = await engineApi.settingsSet($state.snapshot(settings) as EngineSettings);
      runtime = await engineApi.runtimeStatus().catch(() => runtime);
      toast("Engine settings saved", "ok", 1500);
      showSettings = false;
    } catch (e) {
      error = errorText(e);
    } finally {
      savingSettings = false;
    }
  }
</script>

<section class="col" class:embedded onfocusin={() => { if (!embedded) app.focused = index; }}>
  <header>
    {#if !embedded}<span class="name">Models</span>{/if}
    {#if status.state === "running"}
      <span class="sum ok" role="status">Running {status.model}</span>
    {:else if status.state === "starting"}
      <span class="sum amber" role="status">Starting {status.model}…</span>
    {:else if status.state === "failed"}
      <span class="sum bad" role="status">Failed</span>
    {:else}
      <span class="sum faint" role="status">Stopped</span>
    {/if}
    <span class="spacer"></span>
    <button class="ghost" class:on={showSettings} onclick={() => (showSettings = !showSettings)} title="Engine settings (port, context, threads, runtime)">Settings</button>
    <button class="ghost" onclick={refreshAll} disabled={loading} title="Refresh hardware, models and import scan">Refresh</button>
    {#if !embedded}<button class="ghost col-close" onclick={() => closeColumn(index)} aria-label="Close" title="Close (Ctrl+K W)">✕</button>{/if}
  </header>

  {#if error}<div class="notice err">{error}</div>{/if}

  <div class="col-body">
    {#if showSettings && settings}
      <section class="card">
        <div class="sec-head">
          <h4>Settings</h4>
          <span class="faint small mono">settings.json</span>
        </div>
        <div class="grid2">
          <label>
            <span>Port</span>
            <input type="number" min="1024" max="65535" bind:value={settings.port} />
          </label>
          <label>
            <span>Runtime</span>
            <select value={settings.runtime} onchange={(e) => settings && (settings.runtime = e.currentTarget.value as RuntimePreference)}>
              <option value="auto">auto</option>
              <option value="vulkan">vulkan</option>
              <option value="cpu">cpu</option>
              <option value="cuda">cuda</option>
            </select>
          </label>
          <label>
            <span>Context (ctx)</span>
            <input
              type="number"
              min="512"
              step="512"
              placeholder="auto (up to 16384)"
              value={settings.ctx ?? ""}
              oninput={(e) => settings && (settings.ctx = e.currentTarget.value ? Number(e.currentTarget.value) : null)}
            />
          </label>
          <label>
            <span>Threads</span>
            <input
              type="number"
              min="1"
              max="256"
              placeholder="physical cores"
              value={settings.threads ?? ""}
              oninput={(e) => settings && (settings.threads = e.currentTarget.value ? Number(e.currentTarget.value) : null)}
            />
          </label>
        </div>
        <label class="stack-f">
          <span>Server binary path (optional)</span>
          <input
            type="text"
            class="mono"
            placeholder="default: installed llama-server"
            value={settings.server_path ?? ""}
            oninput={(e) => settings && (settings.server_path = e.currentTarget.value.trim() || null)}
          />
        </label>
        <label class="stack-f">
          <span>Auto-start model</span>
          <select
            value={settings.auto_start_model ?? ""}
            onchange={(e) => settings && (settings.auto_start_model = e.currentTarget.value || null)}
          >
            <option value="">off</option>
            {#each installedUniqueIds as id (id)}<option value={id}>{id}</option>{/each}
          </select>
        </label>
        <label class="row" title="Off starts llama-server with --reasoning off. Thinking models then answer straight away instead of spending minutes on hidden reasoning on a modest GPU.">
          <input type="checkbox" checked={!!settings.thinking} onchange={(e) => settings && (settings.thinking = e.currentTarget.checked)} />
          <span>Let thinking models reason first (slower; applies at the next start)</span>
        </label>
        <div class="row end">
          <button class="ghost" onclick={() => (showSettings = false)}>Cancel</button>
          <button class="primary" onclick={saveEngineSettings} disabled={savingSettings}>Save settings</button>
        </div>
      </section>
    {/if}

    <!-- 1. Hardware -->
    <section class="card" aria-label="Hardware">
      <div class="sec-head">
        <h4>1. Hardware</h4>
      </div>
      <div class="hw-line mono">{hwLine}</div>
    </section>

    <!-- 2. Runtime -->
    <section class="card" aria-label="Runtime">
      <div class="sec-head">
        <h4>2. Runtime</h4>
        {#if runtime}
          <span class="badge" class:ok={runtime.installed} class:amber={runtime.installing} class:dim={!runtime.installed && !runtime.installing}>
            {runtime.installing ? "installing…" : runtime.installed ? `installed (${runtime.source ?? "installed"})` : "not installed"}
          </span>
        {/if}
        <span class="spacer"></span>
        <button
          class="primary"
          onclick={() => installRuntime("download")}
          disabled={runtime?.installing}
          title="Download prebuilt llama-server release archive and verify SHA-256"
        >
          {runtime?.installing ? "Installing…" : "Download"}
        </button>
        <button
          onclick={() => installRuntime("build")}
          disabled={runtime?.installing}
          title="Clone and build llama-server from source with CMake (Unsloth recipe)"
        >
          Build
        </button>
      </div>
      {#if runtime}
        <div class="meta-line small">
          <span>Tag: <b class="mono">{runtime.tag}</b></span>
          <span>Backend: <b class="mono">{runtime.backend}</b></span>
          {#if runtime.binary}<span class="faint mono trunc" title={runtime.binary}>{runtime.binary}</span>{/if}
        </div>
      {/if}
      {#if runtime?.installing || runtimeLog.length}
        <pre class="log mono">{runtimeLog.slice(-120).join("\n")}</pre>
      {/if}
    </section>

    <!-- 3. Running -->
    <section class="card" aria-label="Running">
      <div class="sec-head">
        <h4>3. Running</h4>
        {#if status.state === "running"}
          {@const activeModel = status.model}
          <span class="mono small ok">{status.base_url}</span>
          <span class="spacer"></span>
          <button class="primary" onclick={() => useInAiChat(activeModel)} title="Open AI chat with engine/{activeModel} selected">
            Use in AI chat
          </button>
          <button onclick={stopServer} disabled={stopping}>Stop</button>
        {:else if status.state === "starting"}
          <span class="amber small">Loading {status.model}…</span>
          <span class="spacer"></span>
          <button onclick={stopServer} disabled={stopping}>Stop</button>
        {/if}
      </div>

      {#if status.state === "running"}
        <div class="meta-line small">
          <span>Model: <b class="mono">{status.model}</b></span>
          <span>Port: <b class="mono">{status.port}</b></span>
          <span>Chat ID: <b class="mono">{engineChatModelRef(status.model)}</b></span>
        </div>
      {:else if status.state === "starting"}
        <p class="dim small">Waiting for <span class="mono">GET /health</span> on <b class="mono">{status.model}</b>…</p>
      {:else if status.state === "failed"}
        <div class="notice err small mono pre-err">{status.message}</div>
      {:else}
        <p class="faint small">No model is currently running. Start an installed model below.</p>
      {/if}

      {#if serverLog.length}
        <details open={status.state === "running" || status.state === "starting" || status.state === "failed"}>
          <summary class="faint small">Server log ({serverLog.length} lines)</summary>
          <pre class="log mono">{serverLog.slice(-80).join("\n")}</pre>
        </details>
      {/if}
    </section>

    <!-- 4. Libraries & installed models -->
    <section class="card" aria-label="Libraries and installed models">
      <div class="sec-head">
        <h4>4. Libraries &amp; models</h4>
        <span class="faint small">{installed.length} model{installed.length === 1 ? "" : "s"} · {libraries.length} librar{libraries.length === 1 ? "y" : "ies"}</span>
        <span class="spacer"></span>
        <label class="mmproj-toggle small faint" title="Never write into this folder (for example LM Studio's own folder or a shared drive)">
          <input type="checkbox" bind:checked={addReadOnly} /> read-only
        </label>
        <button onclick={addLibrary} disabled={addingLibrary} title="Use a folder on any drive (internal, USB/Thunderbolt SSD, NAS) as a model library; models are indexed in place">
          {addingLibrary ? "Adding…" : "Add library…"}
        </button>
      </div>

      <ul class="list libs" aria-label="Libraries">
        {#each libraries as lib (lib.id)}
          {@const busy = libBusy[lib.id]}
          {@const bp = benchProgress[lib.id]}
          <li class="item lib-item" class:offline={!lib.online}>
            <div class="item-row">
              <div class="item-main">
                <div class="item-title">
                  <span class="bold">{lib.name}</span>
                  <span class="badge drive {lib.drive}" title={lib.drive_info?.model ?? lib.fs_type ?? ""}>{driveLabel(lib.drive, lib.removable)}</span>
                  {#if !lib.online}<span class="badge bad">not connected</span>{/if}
                  {#if lib.effective_read_only}<span class="chip">read-only</span>{/if}
                  {#if lib.preferred_for_new}<span class="chip ok-chip" title="New downloads go here">downloads</span>{/if}
                </div>
                <div class="item-sub faint small">
                  <span class="mono trunc" title={lib.resolved_path ?? lib.path}>{lib.resolved_path ?? lib.path}</span>
                  {#if lib.online}<span>· {formatBytes(lib.free_bytes)} free</span>{/if}
                  <span>· {lib.model_count} model{lib.model_count === 1 ? "" : "s"}</span>
                  <span>· {benchLine(lib.bench)}</span>
                </div>
                {#if lib.note}<div class="small amber">{lib.note}</div>{/if}
              </div>
              <div class="item-actions wrap">
                {#if lib.id !== "default"}
                  <button class="ghost small" onclick={() => libraryAction(lib.id, "scan")} disabled={!!busy || !lib.online} title="Find GGUF files in this folder (LM Studio / Ollama layouts too) without copying">
                    {busy === "scan" ? "Scanning…" : "Scan"}
                  </button>
                {/if}
                <button class="ghost small" onclick={() => libraryAction(lib.id, "bench")} disabled={!!busy || !lib.online} title="Read speed test (≤ 1 GB, ≤ 10 s) using a model file; never writes unless 'write test' is ticked">
                  {busy === "bench" ? "Testing…" : "Benchmark"}
                </button>
                {#if !lib.effective_read_only}
                  <label class="mmproj-toggle small faint" title="Also write (then delete) a temporary 256 MB file in this folder">
                    <input type="checkbox" bind:checked={benchWrite[lib.id]} /> write test
                  </label>
                {/if}
                {#if !lib.preferred_for_new && !lib.effective_read_only && lib.online}
                  <button class="ghost small" onclick={() => updateLibrary(lib.id, { preferredForNew: true })} title="Make this the default destination for downloads">Use for downloads</button>
                {/if}
                {#if lib.id !== "default"}
                  <button class="ghost small" onclick={() => updateLibrary(lib.id, { readOnly: !lib.read_only })} title="Toggle read-only">
                    {lib.read_only ? "Allow writes" : "Make read-only"}
                  </button>
                  <button class="ghost small" onclick={() => removeLibrary(lib)} title="Stop listing this library (files are not touched)">Forget</button>
                {/if}
              </div>
            </div>
            {#if bp}
              <div class="progress-wrap">
                <div class="progress-bar"><div class="progress-fill" style="width: {progressPercent(bp.done, bp.total)}%"></div></div>
                <div class="progress-text small mono faint"><span>{bp.line ?? "testing"}</span></div>
              </div>
            {/if}
          </li>
        {/each}
      </ul>

      {#if !installed.length}
        <p class="faint small">No models yet. Add a library that already holds GGUF files, import from a cache, or download from the catalog below.</p>
      {:else}
        <ul class="list">
          {#each installed as m (modelKey(m))}
            {@const badge = fitBadge(m.verdict)}
            {@const key = modelKey(m)}
            {@const isRunning = m.running ?? runningModel === m.id}
            {@const isStarting = startingModel === `${m.library_id}:${m.id}` || (status.state === "starting" && status.model === m.id)}
            {@const tr = transfers[key]}
            {@const targets = writableLibraries.filter((l) => l.id !== m.library_id)}
            {@const lib = libraryById.get(m.library_id)}
            {@const integ = integrityStatus(integrity[key] ?? [])}
            <li class="item catalog-item" class:offline={!m.online}>
              <div class="item-row">
                <div class="item-main">
                  <div class="item-title">
                    <span class="mono bold">{m.id}</span>
                    <span class="badge {badge.tone}" title={badge.title}>{badge.label}</span>
                    <span class="badge drive {m.on_drive.type}" title="Library: {m.library_name}">{m.library_name} · {driveLabel(m.on_drive.type, m.on_drive.removable)}</span>
                    {#if !m.online}<span class="badge bad">on drive {m.on_drive.label ?? m.library_name} — not connected</span>{/if}
                    <span class="chip mono">{m.source}</span>
                    {#if m.mmproj}<span class="chip">vision</span>{/if}
                    {#if (m.gguf?.expert_count ?? 0) > 0}<span class="chip">MoE</span>{/if}
                    {#if integ.state === "changed"}<span class="badge bad" title={integ.title}>integrity: changed</span>{/if}
                  </div>
                  <div class="item-sub faint small">
                    <span>{formatBytes(m.bytes)}</span>
                    <span>·</span>
                    <span class="mono trunc" title={m.abs_path}>{m.repo}/{m.file}</span>
                  </div>
                </div>
                <div class="item-actions">
                  {#if isRunning}
                    <button class="primary" onclick={() => useInAiChat(m.id)}>Use in AI chat</button>
                    <button onclick={stopServer} disabled={stopping}>Stop</button>
                  {:else}
                    <button
                      class="primary"
                      onclick={() => startModel(m.id, m.library_id)}
                      disabled={!m.online || isStarting || status.state === "starting"}
                      title={m.online ? `Run from ${m.library_name}` : "Connect the drive first"}
                    >
                      {isStarting ? "Starting…" : "Start"}
                    </button>
                  {/if}
                  <button class="ghost" class:on={planOpen === key} onclick={() => openPlan(m)} disabled={!m.online} title="How this model will be loaded from its drive (mmap, mlock, GPU layers, MoE offload)">Run options</button>
                  <button class="ghost" class:on={integrityOpen === key} onclick={() => (integrityOpen = integrityOpen === key ? null : key)} title="SHA-256 integrity of this model's files: {integ.label}">Integrity</button>
                  {#if m.online && !m.read_only && !isRunning && lib?.kind === "internal"}
                    <button class="ghost" onclick={() => archiveModel(m)} disabled={!!tr} title="Move to a connected external or network library to free space here">Archive</button>
                  {/if}
                  {#if m.library_id === "default"}
                    <button class="ghost" onclick={() => deleteInstalled(m.id)} title="Delete {m.id} from disk">Delete</button>
                  {/if}
                </div>
              </div>

              {#if m.online && !tr && targets.length}
                <div class="row transfer-row small">
                  <select
                    value={moveTarget[key] ?? ""}
                    onchange={(e) => (moveTarget = { ...moveTarget, [key]: e.currentTarget.value })}
                    aria-label="Destination library"
                  >
                    <option value="">Copy or move to…</option>
                    {#each targets as t (t.id)}
                      <option value={t.id}>{t.name} ({driveLabel(t.drive, t.removable)}, {formatBytes(t.free_bytes)} free)</option>
                    {/each}
                  </select>
                  <button class="ghost small" disabled={!moveTarget[key]} onclick={() => transferTo(m, "copy")} title="Copy (verified with SHA-256), keep this copy">Copy</button>
                  <button class="ghost small" disabled={!moveTarget[key] || m.read_only || isRunning} onclick={() => transferTo(m, "move")} title={m.read_only ? "This library is read-only" : isRunning ? "Stop the model first" : "Copy, verify, then delete this copy"}>Move</button>
                  <button class="ghost small" onclick={() => pinFast(m)} title="Copy to your fastest library (by benchmark, else by drive type)">Pin to fast drive</button>
                </div>
              {/if}

              {#if tr}
                {@const pct = progressPercent(tr.done, tr.total)}
                <div class="progress-wrap">
                  <div class="progress-bar"><div class="progress-fill" style="width: {pct}%"></div></div>
                  <div class="progress-text small mono faint">
                    <span>{pct}%</span>
                    {#if tr.line}<span>· {tr.line}</span>{/if}
                    <span class="spacer"></span>
                    <button class="ghost small" onclick={() => engineApi.transferCancel(key)}>Cancel</button>
                  </div>
                </div>
              {/if}

              {#if integrityOpen === key}
                {@const recs = integrity[key] ?? []}
                {@const checks = integrityCheck[key] ?? []}
                <div class="plan small" aria-label="Integrity">
                  <p class="plan-expl" class:amber={integ.state === "changed"}>
                    <b>Integrity: {integ.label}.</b>
                    {#if integ.state === "changed"}
                      A file changed since it was verified, so the engine refuses to load it. Re-approve only if you trust the file as it is now.
                    {:else if integ.state === "unknown"}
                      No record yet: one is made at the first load. Verify hashes the files in full now.
                    {:else}
                      Every load does a quick size and partial-hash check against this record; Verify hashes the files in full.
                    {/if}
                  </p>
                  {#if recs.length}
                    <ul class="plan-why">
                      {#each recs as r (r.rel)}
                        {@const ck = checks.find((c) => c.rel === r.rel)}
                        <li>
                          <span class="mono">{r.rel}</span>
                          · <b class:bad={r.state === "changed"} class:ok={r.state === "verified"}>{r.state.replace("_", " ")}</b>
                          {#if r.sealed}· read-only{/if}
                          · <span class="mono faint" title={r.sha256 || "partial hash only"}>{r.sha256 ? r.sha256.slice(0, 16) + "…" : "partial hash"}</span>
                          {#if r.approved_ms}· re-approved {new Date(r.approved_ms).toLocaleString()}{/if}
                          {#if r.problem}<div class="bad">{r.problem}</div>{/if}
                          {#if ck}<div class:ok={ck.check.ok} class:bad={!ck.check.ok}>full check: {ck.check.ok ? "matches" : `now ${ck.check.actual.slice(0, 16)}…`}</div>{/if}
                        </li>
                      {/each}
                    </ul>
                  {/if}
                  <div class="row end">
                    <button class="ghost small" onclick={() => verifyModel(m)} disabled={integrityBusy === key || !m.online} title="Hash every file of this model in full (reads the whole file)">
                      {integrityBusy === key ? "Working…" : "Verify"}
                    </button>
                    {#if integ.state === "changed"}
                      <button class="primary small" onclick={() => reapproveModel(m)} disabled={integrityBusy === key || !m.online} title="Trust the files as they are now so the model loads again">Re-approve</button>
                    {/if}
                  </div>
                </div>
              {/if}

              {#if planOpen === key}
                <div class="plan small">
                  {#if planBusy && !planView}
                    <p class="faint">Working out how to load it from {lib?.name ?? "its drive"}…</p>
                  {:else if planView}
                    {@const p = planView.plan}
                    <p class="plan-expl" class:amber={p.streaming}>{p.explanation}</p>
                    <ul class="plan-why">
                      <li><b>Load:</b> {p.load_mode_reason}</li>
                      <li><b>GPU:</b> {p.gpu_layers_reason}</li>
                      {#if p.moe_managed}<li><b>MoE:</b> {p.moe_reason}</li>{/if}
                      {#if p.est_tok_s}<li><b>Estimate:</b> load ≈ {p.est_load_secs.toFixed(0)} s, then ≈ {p.est_tok_s.toFixed(1)} tok/s ({p.speed_source === "benchmark" ? "from your benchmark" : "typical drive speed"})</li>{/if}
                    </ul>
                    {#each p.warnings as w (w)}<div class="notice warn">{w}</div>{/each}
                    <div class="mono faint">flags: {p.args.length ? p.args.join(" ") : "(runtime defaults)"}{planView.runtime_checked ? " · checked against llama-server --help" : " · runtime not installed: flags unchecked"}</div>
                    {#each p.skipped as sk (sk)}<div class="faint">not available in this runtime: {sk}</div>{/each}
                    <div class="grid2 plan-grid">
                      <label>
                        <span>Load mode</span>
                        <select
                          value={planOverrides.load_mode ?? ""}
                          onchange={(e) => (planOverrides = { ...planOverrides, load_mode: (e.currentTarget.value || null) as LoadMode | null })}
                        >
                          <option value="">auto ({loadModeLabel(p.load_mode)})</option>
                          <option value="mmap">{loadModeLabel("mmap")}</option>
                          <option value="no_mmap">{loadModeLabel("no_mmap")}</option>
                          <option value="mlock">{loadModeLabel("mlock")}</option>
                          <option value="direct_io">{loadModeLabel("direct_io")}</option>
                        </select>
                      </label>
                      <label>
                        <span>GPU layers</span>
                        <input
                          type="text"
                          placeholder="auto"
                          value={planOverrides.gpu_layers ?? ""}
                          oninput={(e) => (planOverrides = { ...planOverrides, gpu_layers: e.currentTarget.value || null })}
                        />
                      </label>
                      {#if p.moe_managed}
                        <label>
                          <span>Experts off GPU (first N layers)</span>
                          <input
                            type="number"
                            min="0"
                            placeholder={p.n_cpu_moe != null ? String(p.n_cpu_moe) : "auto"}
                            value={planOverrides.n_cpu_moe ?? ""}
                            oninput={(e) => (planOverrides = { ...planOverrides, n_cpu_moe: e.currentTarget.value === "" ? null : Number(e.currentTarget.value) })}
                          />
                        </label>
                        <label class="row">
                          <input
                            type="checkbox"
                            checked={!!planOverrides.cpu_moe}
                            onchange={(e) => (planOverrides = { ...planOverrides, cpu_moe: e.currentTarget.checked || null })}
                          />
                          <span>All experts in RAM / on the drive</span>
                        </label>
                      {/if}
                    </div>
                    <div class="row end">
                      <button class="ghost small" onclick={() => previewPlan(m)} disabled={planBusy}>Preview</button>
                      <button class="ghost small" onclick={() => savePlanOverrides(m)}>Save for this model</button>
                      <button
                        class="primary small"
                        onclick={() => startModel(m.id, m.library_id, cleanOverrides($state.snapshot(planOverrides) as RunOverrides))}
                        disabled={status.state === "starting"}
                      >
                        Start with these
                      </button>
                    </div>
                  {/if}
                </div>
              {/if}
            </li>
          {/each}
        </ul>
      {/if}
    </section>

    <!-- 5. Import -->
    <section class="card" aria-label="Import">
      <div class="sec-head">
        <h4>5. Import</h4>
        <span class="faint small">LM Studio · Hugging Face · llama.cpp caches</span>
        <span class="spacer"></span>
        <button class="ghost small" onclick={() => engineApi.importScan().then((c) => (imports = c), () => undefined)}>Rescan</button>
      </div>
      {#if !imports.length}
        <p class="faint small">No external GGUF models (≥ 50 MB) found in local caches.</p>
      {:else}
        <ul class="list">
          {#each imports as c (c.path)}
            {@const already = installedIds.has(c.id)}
            {@const busy = !!importing[c.path]}
            <li class="item">
              <div class="item-main">
                <div class="item-title">
                  <span class="mono bold">{c.id}</span>
                  <span class="chip mono">{c.origin}</span>
                  {#if c.mmproj_path}<span class="chip">mmproj</span>{/if}
                </div>
                {#if c.mmproj_path && !already}
                  <label class="mmproj-toggle small faint" title="Also copy the vision projector. It takes VRAM when the model runs.">
                    <input type="checkbox" bind:checked={includeMmproj[c.path]} /> with vision projector
                  </label>
                {/if}
                <div class="item-sub faint small">
                  <span>{formatBytes(c.bytes)}</span>
                  <span>·</span>
                  <span class="mono trunc" title={c.path}>{c.file}</span>
                </div>
              </div>
              <div class="item-actions">
                {#if already}
                  <span class="faint small">Installed</span>
                {:else}
                  <button onclick={() => importOne(c)} disabled={busy}>
                    {busy ? "Importing…" : "Import"}
                  </button>
                {/if}
              </div>
            </li>
          {/each}
        </ul>
      {/if}
    </section>

    <!-- 6. Catalog -->
    <section class="card" aria-label="Catalog">
      <div class="sec-head">
        <h4>6. Catalog</h4>
        <span class="faint small">Unsloth GGUF (UD-Q4_K_XL)</span>
        <span class="spacer"></span>
        {#if writableLibraries.length > 1}
          <label class="small faint dl-target">
            Save to
            <select bind:value={downloadLibrary} aria-label="Download destination library">
              <option value="">{libraries.find((l) => l.preferred_for_new)?.name ?? "default"} (default)</option>
              {#each writableLibraries as l (l.id)}
                <option value={l.id}>{l.name} · {driveLabel(l.drive, l.removable)} · {formatBytes(l.free_bytes)} free</option>
              {/each}
            </select>
          </label>
        {/if}
      </div>
      <ul class="list">
        {#each catalog as entry (entry.id)}
          {@const badge = fitBadge(entry.verdict)}
          {@const pull = pulls[entry.id]}
          {@const isInstalled = entry.installed || installedIds.has(entry.id)}
          {@const pct = pull ? progressPercent(pull.done, pull.total || entry.bytes) : 0}
          <li class="item catalog-item">
            <div class="item-row">
              <div class="item-main">
                <div class="item-title">
                  <span class="bold">{entry.name}</span>
                  <span class="mono faint small">{entry.id}</span>
                  <span class="badge {badge.tone}" title="{badge.title} (need ~{formatBytes(entry.fit.need_bytes)})">{badge.label}</span>
                  {#if entry.moe}<span class="chip">MoE</span>{/if}
                  {#each entry.tags as tag (tag)}<span class="chip">{tag}</span>{/each}
                </div>
                <div class="item-sub small dim">
                  <span>{formatBytes(entry.bytes)}</span>
                  <span>·</span>
                  <span>{entry.params_b}B params</span>
                  <span>·</span>
                  <span>ctx {entry.ctx.toLocaleString()}</span>
                  <span>·</span>
                  <span>{entry.notes}</span>
                </div>
              </div>
              <div class="item-actions">
                {#if pull}
                  <button onclick={() => cancelPull(entry.id)}>Cancel</button>
                {:else if isInstalled}
                  <span class="ok small">Installed</span>
                  {#if runningModel !== entry.id}
                    <button onclick={() => startModel(entry.id)} disabled={status.state === "starting"}>Start</button>
                  {/if}
                {:else}
                  {#if entry.mmproj}
                    <label class="mmproj-toggle small faint" title="Also download vision projector ({entry.mmproj})">
                      <input type="checkbox" bind:checked={includeMmproj[entry.id]} />
                      vision
                    </label>
                  {/if}
                  <button class="primary" onclick={() => pullCatalogModel(entry)}>Download</button>
                {/if}
              </div>
            </div>
            {#if pull}
              <div class="progress-wrap">
                <div class="progress-bar">
                  <div class="progress-fill" style="width: {pct}%"></div>
                </div>
                <div class="progress-text small mono faint">
                  <span>{formatBytes(pull.done)} / {formatBytes(pull.total || entry.bytes)} ({pct}%)</span>
                  {#if pull.line}<span>· {pull.line}</span>{/if}
                </div>
              </div>
            {/if}
          </li>
        {/each}
      </ul>
    </section>

    <!-- 7. Cluster (ADR 0025): borrow other machines' GPUs over SSH -->
    <ClusterPanel localInstalled={installed} {catalog} />
  </div>
</section>

<style>
  .small {
    font-size: 12px;
  }
  .bold {
    font-weight: 600;
  }
  .sum {
    font-size: 12px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .card {
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--panel);
    padding: 10px 12px;
    margin-bottom: 10px;
  }
  .sec-head {
    display: flex;
    align-items: center;
    gap: 8px;
    margin-bottom: 6px;
  }
  .sec-head h4 {
    margin: 0;
    font-size: 13px;
    font-weight: 600;
  }
  .hw-line {
    font-size: 12px;
    color: var(--fg);
    padding: 4px 0 2px;
    overflow-wrap: anywhere;
  }
  .meta-line {
    display: flex;
    flex-wrap: wrap;
    gap: 12px;
    color: var(--fg-dim);
    margin: 4px 0;
  }
  .trunc {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    max-width: 280px;
  }
  .badge {
    display: inline-flex;
    align-items: center;
    padding: 1px 6px;
    border-radius: var(--radius);
    border: 1px solid var(--border-strong);
    font-family: var(--mono);
    font-size: 11px;
    color: var(--fg-dim);
    background: var(--panel-2);
  }
  .badge.ok {
    color: var(--green);
    border-color: var(--green);
  }
  .badge.amber {
    color: var(--amber);
    border-color: var(--amber);
    background: var(--amber-dim);
  }
  .badge.bad {
    color: var(--red);
    border-color: var(--red);
  }
  .badge.dim {
    color: var(--fg-dim);
  }
  .chip {
    display: inline-flex;
    align-items: center;
    padding: 0 6px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    font-size: 11px;
    color: var(--fg-dim);
    background: var(--bg);
  }
  .list {
    list-style: none;
    padding: 0;
    margin: 6px 0 0;
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .item {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    padding: 8px 10px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--bg);
  }
  .catalog-item {
    flex-direction: column;
    align-items: stretch;
  }
  .item-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
  }
  .item-main {
    flex: 1;
    min-width: 0;
  }
  .item-title {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 6px;
  }
  .item-sub {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 6px;
    margin-top: 3px;
  }
  .item-actions {
    display: flex;
    align-items: center;
    gap: 6px;
    flex: none;
  }
  .mmproj-toggle {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    cursor: pointer;
  }
  .progress-wrap {
    margin-top: 6px;
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .progress-bar {
    width: 100%;
    height: 6px;
    background: var(--panel-2);
    border-radius: var(--radius);
    overflow: hidden;
  }
  .progress-fill {
    height: 100%;
    background: var(--cyan);
  }
  .progress-text {
    display: flex;
    gap: 6px;
  }
  .log {
    max-height: 220px;
    overflow: auto;
    margin: 6px 0 0;
    padding: 6px 8px;
    font-size: 11px;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    color: var(--fg-dim);
    background: var(--panel-2);
    border: 1px solid var(--border);
    border-radius: var(--radius);
  }
  .pre-err {
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
  .grid2 {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 8px;
    margin-bottom: 8px;
  }
  .grid2 label,
  .stack-f {
    display: flex;
    flex-direction: column;
    gap: 4px;
    font-size: 12px;
  }
  .grid2 label > span,
  .stack-f > span {
    color: var(--fg-dim);
  }
  .stack-f {
    margin-bottom: 8px;
  }
  .row {
    display: flex;
    align-items: center;
    gap: 8px;
  }
  .row.end {
    justify-content: flex-end;
  }
  .item-actions.wrap {
    flex-wrap: wrap;
    justify-content: flex-end;
    max-width: 55%;
  }
  .libs {
    margin-bottom: 10px;
  }
  .lib-item {
    flex-direction: column;
    align-items: stretch;
  }
  .offline {
    opacity: 0.7;
    border-style: dashed;
  }
  .badge.drive.nvme,
  .badge.drive.ssd {
    color: var(--cyan);
    border-color: var(--cyan);
    background: var(--cyan-dim);
  }
  .badge.drive.usb,
  .badge.drive.hdd,
  .badge.drive.network {
    color: var(--amber);
    border-color: var(--amber);
  }
  .ok-chip {
    color: var(--green);
    border-color: var(--green);
  }
  .amber {
    color: var(--amber);
  }
  .transfer-row {
    margin-top: 6px;
    flex-wrap: wrap;
  }
  .transfer-row select {
    max-width: 320px;
  }
  .dl-target {
    display: inline-flex;
    align-items: center;
    gap: 6px;
  }
  .dl-target select {
    max-width: 260px;
  }
  .plan {
    margin-top: 8px;
    padding: 8px 10px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--panel-2);
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .plan-expl {
    margin: 0;
    color: var(--fg);
  }
  .plan-why {
    margin: 0;
    padding-left: 16px;
    color: var(--fg-dim);
  }
  .plan-grid {
    margin: 4px 0 0;
  }
  .notice.warn {
    color: var(--warn-fg);
    background: var(--amber-dim);
    border: 1px solid var(--amber);
    border-radius: var(--radius);
    padding: 4px 8px;
  }
  .col.embedded {
    border: 0;
    width: 100%;
    min-width: 0;
    max-width: none;
    height: 100%;
    flex: 1;
    background: transparent;
  }
</style>
