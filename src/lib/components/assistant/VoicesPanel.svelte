<!--
  Voices: who speaks and how. Per-agent voice identities (backend, voice,
  rate, pitch, mute, Preview), voice-bus settings (read-aloud length, whole
  reply or summary, quiet hours, ducking, which agent lines), the Piper voice
  catalogue (size shown before any download), optional engines (Kitten) and
  the optional cloud voice (off by default) and the voice cache. Self-contained;
  needs no props.
-->
<script lang="ts">
  import { onMount } from "svelte";
  import { listen } from "@tauri-apps/api/event";
  import { DEFAULT_VOICES, VOICE_KEYS, loadAgentVoices, loadBusPolicy, resetAgentVoice, saveAgentVoice, saveBusPolicy, type AgentVoice, type AgentVoiceKey, type VoiceBackend } from "../../assistant/agentvoices";
  import { speak, stopAll, voiceBus } from "../../assistant/voicebus.svelte";
  import { AGENT_KINDS, type BusPolicy } from "../../assistant/voicequeue";
  import { voiceApi, type BackendKind, type DownloadPlan, type DownloadProgress, type VoiceInfo } from "../../assistant/voiceapi";
  import { QUALITY_LABEL, filterCatalog, voicesApi, type CatalogVoice, type CloudConfig, type CloudSettings, type CloudView, type EngineInfo } from "../../assistant/voicesapi";

  let voices = $state<Record<AgentVoiceKey, AgentVoice>>(loadAgentVoices());
  let policy = $state<BusPolicy>(loadBusPolicy());
  let backendVoices = $state<Partial<Record<VoiceBackend, VoiceInfo[]>>>({});
  let catalog = $state<CatalogVoice[]>([]);
  let catalogError = $state<string | null>(null);
  let query = $state("");
  let quality = $state<CatalogVoice["quality"] | "">("");
  let installedOnly = $state(false);
  let engines = $state<EngineInfo[]>([]);
  let cloud = $state<CloudView | null>(null);
  let offer = $state<{ plan: DownloadPlan; run: () => Promise<void>; after?: () => void } | null>(null);
  let busy = $state<string | null>(null);
  let progress = $state<DownloadProgress | null>(null);
  let note = $state<string | null>(null);
  let cloudSettings = $state<CloudSettings | null>(null);
  let cloudDraft = $state<CloudConfig | null>(null);
  let cloudKey = $state("");
  let cloudNote = $state<string | null>(null);
  let cacheBytes = $state<number | null>(null);

  const mb = (n: number) => (n < 1024 * 1024 ? `${Math.max(1, Math.round(n / 1024))} KB` : `${(n / 1024 / 1024).toFixed(1)} MB`);

  async function loadCloud() {
    try {
      cloudSettings = await voicesApi.cloudGet();
      cloudDraft = { ...cloudSettings.config };
      cloud = await voicesApi.cloudQuote("The build passed.");
    } catch (e) {
      cloudNote = String(e);
    }
  }

  async function saveCloud() {
    if (!cloudDraft) return;
    cloudNote = null;
    try {
      cloudSettings = await voicesApi.cloudSet(cloudDraft, cloudKey.trim() || null);
      cloudDraft = { ...cloudSettings.config };
      cloudKey = "";
      cloud = await voicesApi.cloudQuote("The build passed.");
      cloudNote = "Saved.";
    } catch (e) {
      cloudNote = `Not saved: ${String(e)}`;
    }
  }

  async function forgetCloudKey() {
    try {
      cloudSettings = await voicesApi.cloudForgetKey();
      cloudNote = "The key was removed from the key vault.";
    } catch (e) {
      cloudNote = String(e);
    }
  }

  async function testCloud() {
    cloudNote = null;
    try {
      const r = await voiceApi.speak("This is the cloud voice. The build passed.", { backend: "cloud", purpose: "test" });
      playWav(r);
      cloudNote = r.cloud_refused ? `Spoke locally instead: ${r.cloud_refused}` : "Spoken by the cloud voice.";
    } catch (e) {
      cloudNote = String(e);
    }
  }

  async function loadCache() {
    cacheBytes = await voiceApi.status().then((s) => s.cache_bytes).catch(() => null);
  }

  async function clearCache() {
    try {
      await voiceApi.cacheClear();
      note = "The voice cache was cleared.";
    } catch (e) {
      note = `Could not clear the cache: ${String(e)}`;
    }
    await loadCache();
  }

  const BACKENDS: { id: VoiceBackend; label: string }[] = [
    { id: "inherit", label: "Same as Blade" },
    { id: "espeak_ng", label: "espeak-ng" },
    { id: "piper", label: "Piper" },
    { id: "kitten", label: "Kitten" },
    { id: "auto", label: "Best available" },
    { id: "noop", label: "Silent" },
  ];
  const KIND_LABEL: Record<string, string> = { finished: "Finished", blocked: "Blocked", approval: "Needs approval", question: "Question" };

  const shown = $derived(filterCatalog(catalog, query, quality, installedOnly));
  const installedCount = $derived(catalog.filter((v) => v.installed).length);

  async function loadVoices(b: VoiceBackend) {
    if (b === "inherit" || b === "auto" || b === "noop" || backendVoices[b]) return;
    try {
      backendVoices[b] = await voiceApi.voices(b as BackendKind);
    } catch {
      backendVoices[b] = [];
    }
  }

  function edit(key: AgentVoiceKey, patch: Partial<AgentVoice>) {
    voices[key] = saveAgentVoice(key, patch);
    if (patch.backend) void loadVoices(patch.backend);
  }

  function reset(key: AgentVoiceKey) {
    voices[key] = resetAgentVoice(key);
  }

  function setPolicy(p: Partial<BusPolicy>) {
    policy = saveBusPolicy(p);
  }

  function toggle<T>(list: T[], v: T, on: boolean): T[] {
    return on ? [...new Set([...list, v])] : list.filter((x) => x !== v);
  }

  function preview(key: AgentVoiceKey) {
    void speak({ agent: key, text: `This is ${voices[key].label}. The build passed, and two files changed.`, kind: "preview", priority: "alert" });
  }

  async function loadCatalog(refresh = false) {
    catalogError = null;
    try {
      catalog = await voicesApi.catalog(refresh);
    } catch (e) {
      catalogError = `Could not load the voice list (${String(e).slice(0, 100)}).`;
    }
  }

  /** Preview a catalogue voice: speak with it if installed, else show its size and offer the download. */
  async function previewVoice(v: CatalogVoice) {
    const sayIt = () => void voiceApi.speak(`Hello. This is the ${v.name} voice.`, { backend: "piper", voice: v.id }).then(playWav).catch((e) => (note = String(e)));
    if (v.installed) return sayIt();
    busy = v.id;
    try {
      const plan = await voicesApi.catalogPlan(v.id);
      offer = {
        plan,
        run: async () => {
          await voicesApi.catalogInstall(v.id);
          await loadCatalog();
          backendVoices.piper = undefined;
          void loadVoices("piper");
        },
        after: sayIt,
      };
    } catch (e) {
      note = `Could not plan ${v.id}: ${String(e).slice(0, 120)}`;
    } finally {
      busy = null;
    }
  }

  function playWav(r: { wav_b64: string }) {
    if (typeof Audio === "undefined") return;
    const bin = atob(r.wav_b64);
    const bytes = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i);
    const url = URL.createObjectURL(new Blob([bytes], { type: "audio/wav" }));
    const a = new Audio(url);
    a.onended = () => URL.revokeObjectURL(url);
    void a.play().catch(() => URL.revokeObjectURL(url));
  }

  async function removeVoice(v: CatalogVoice) {
    await voicesApi.catalogRemove(v.id).catch((e) => (note = String(e)));
    await loadCatalog();
    backendVoices.piper = undefined;
  }

  async function offerKitten() {
    try {
      const plan = await voicesApi.kittenPlan();
      offer = {
        plan,
        run: async () => {
          await voicesApi.kittenInstall();
          engines = await voicesApi.engines();
          backendVoices.kitten = undefined;
          void loadVoices("kitten");
        },
      };
    } catch (e) {
      note = String(e);
    }
  }

  async function runOffer() {
    const o = offer;
    if (!o) return;
    offer = null;
    busy = o.plan.id;
    note = null;
    try {
      await o.run();
      note = `${o.plan.title} is installed and checked.`;
      o.after?.();
    } catch (e) {
      note = `Download failed: ${String(e).slice(0, 160)}`;
    } finally {
      busy = null;
      progress = null;
    }
  }

  onMount(() => {
    for (const k of VOICE_KEYS) void loadVoices(voices[k].backend);
    void loadCatalog();
    voicesApi.engines().then((e) => (engines = e)).catch(() => {});
    void loadCloud();
    void loadCache();
    let un: (() => void) | undefined;
    listen<DownloadProgress>("voice://download", (e) => (progress = e.payload))
      .then((f) => (un = f))
      .catch(() => {});
    return () => un?.();
  });
</script>

<section class="voices">
  <div class="status row">
    <span class="dim" aria-live="polite">
      {#if voiceBus.speaking}Speaking: {voiceBus.agent}{#if voiceBus.queue} ({voiceBus.queue} waiting){/if}{:else}Quiet{/if}
    </span>
    <span class="spacer"></span>
    <button class="ghost" onclick={stopAll} disabled={!voiceBus.speaking && !voiceBus.queue}>Stop talking</button>
  </div>

  <h4>Agent voices</h4>
  <p class="dim small">Each agent has its own voice, so you can tell who is talking. Blade uses the voice set above.</p>
  <table class="agents">
    <thead><tr><th>Agent</th><th>Engine</th><th>Voice</th><th>Speed</th><th>Pitch</th><th>On</th><th></th></tr></thead>
    <tbody>
      {#each VOICE_KEYS as key (key)}
        {@const v = voices[key]}
        {@const list = backendVoices[v.backend] ?? []}
        {#if key === "blade"}
          <tr>
            <td>{v.label}</td>
            <td colspan="4" class="dim small">Uses the voice set in the panel above.</td>
            <td><input type="checkbox" aria-label="Blade speaks" checked={!policy.mutedAgents.includes(key)} onchange={(e) => setPolicy({ mutedAgents: toggle(policy.mutedAgents, key, !e.currentTarget.checked) })} /></td>
            <td class="acts"><button class="ghost" onclick={() => preview(key)}>Preview</button></td>
          </tr>
        {:else}
        <tr>
          <td>{v.label}</td>
          <td>
            <select aria-label="{v.label} engine" value={v.backend} onchange={(e) => edit(key, { backend: e.currentTarget.value as VoiceBackend })}>
              {#each BACKENDS as b (b.id)}<option value={b.id}>{b.label}</option>{/each}
            </select>
          </td>
          <td>
            {#if v.backend === "inherit" || v.backend === "auto" || v.backend === "noop"}
              <span class="faint">—</span>
            {:else if list.length}
              <select aria-label="{v.label} voice" value={v.voice} onchange={(e) => edit(key, { voice: e.currentTarget.value })}>
                {#if !list.some((x) => x.id === v.voice)}<option value={v.voice}>{v.voice || "Default"}</option>{/if}
                {#each list as x (x.id)}<option value={x.id}>{x.name || x.id}</option>{/each}
              </select>
            {:else}
              <input aria-label="{v.label} voice id" value={v.voice} maxlength="64" onchange={(e) => edit(key, { voice: e.currentTarget.value.trim() })} />
            {/if}
          </td>
          <td><input aria-label="{v.label} speed" type="range" min="0.5" max="2" step="0.05" value={v.rate} disabled={v.backend === "inherit"} onchange={(e) => edit(key, { rate: +e.currentTarget.value })} /></td>
          <td><input aria-label="{v.label} pitch" type="range" min="0.5" max="1.5" step="0.05" value={v.pitch} disabled={v.backend === "inherit"} onchange={(e) => edit(key, { pitch: +e.currentTarget.value })} /></td>
          <td><input type="checkbox" aria-label="{v.label} speaks" checked={!policy.mutedAgents.includes(key)} onchange={(e) => setPolicy({ mutedAgents: toggle(policy.mutedAgents, key, !e.currentTarget.checked) })} /></td>
          <td class="acts">
            <button class="ghost" onclick={() => preview(key)}>Preview</button>
            {#if JSON.stringify(v) !== JSON.stringify(DEFAULT_VOICES[key])}<button class="ghost" onclick={() => reset(key)} title="Back to the default voice">Reset</button>{/if}
          </td>
        </tr>
        {/if}
      {/each}
    </tbody>
  </table>

  <h4>What is read aloud</h4>
  <div class="grid">
    <span class="lbl">Agents</span>
    <span class="checks">
      <label><input type="checkbox" checked={policy.agentsSpeak} onchange={(e) => setPolicy({ agentsSpeak: e.currentTarget.checked })} /> Agents speak</label>
      {#each AGENT_KINDS as k (k)}
        <label><input type="checkbox" disabled={!policy.agentsSpeak} checked={policy.agentKinds.includes(k)} onchange={(e) => setPolicy({ agentKinds: toggle(policy.agentKinds, k, e.currentTarget.checked) })} /> {KIND_LABEL[k]}</label>
      {/each}
    </span>
    <span class="lbl">Replies</span>
    <span class="checks">
      <label><input type="radio" name="vp-read" checked={policy.readMode === "whole"} onchange={() => setPolicy({ readMode: "whole" })} /> Whole reply</label>
      <label><input type="radio" name="vp-read" checked={policy.readMode === "summary"} onchange={() => setPolicy({ readMode: "summary" })} /> First sentence only</label>
    </span>
    <label for="vp-len">Longest line</label>
    <span class="slider"><input id="vp-len" type="range" min="60" max="1200" step="20" value={policy.maxChars} onchange={(e) => setPolicy({ maxChars: +e.currentTarget.value })} /><output>{policy.maxChars} characters</output></span>
    <span class="lbl">Quiet hours</span>
    <span class="checks">
      <label><input type="checkbox" checked={policy.quietHours.enabled} onchange={(e) => setPolicy({ quietHours: { ...policy.quietHours, enabled: e.currentTarget.checked } })} /> On</label>
      <input type="time" aria-label="Quiet from" value={policy.quietHours.start} onchange={(e) => setPolicy({ quietHours: { ...policy.quietHours, start: e.currentTarget.value } })} />
      to
      <input type="time" aria-label="Quiet until" value={policy.quietHours.end} onchange={(e) => setPolicy({ quietHours: { ...policy.quietHours, end: e.currentTarget.value } })} />
      <label><input type="checkbox" checked={policy.quietHours.allowAlerts} onchange={(e) => setPolicy({ quietHours: { ...policy.quietHours, allowAlerts: e.currentTarget.checked } })} /> Still say approvals and questions</label>
    </span>
    <span class="lbl">Ducking</span>
    <span class="checks">
      <label><input type="checkbox" checked={policy.ducking} onchange={(e) => setPolicy({ ducking: e.currentTarget.checked })} /> Lower other sound in the app while a line plays</label>
      <span class="faint small">Music in other apps is not lowered.</span>
    </span>
  </div>

  {#if offer}
    <div class="offer">
      <strong>{offer.plan.title}</strong>
      <ul class="small">
        {#each offer.plan.items as it (it.name)}<li><span class="mono">{it.name}</span> {(it.size / 1e6).toFixed(1)} MB</li>{/each}
      </ul>
      <p class="dim small">{offer.plan.note}</p>
      <div class="row">
        <button class="primary" onclick={runOffer}>Download {offer.plan.total_human}</button>
        <button class="ghost" onclick={() => (offer = null)}>Not now</button>
      </div>
    </div>
  {/if}
  {#if busy && progress}<p class="dim small">Downloading {progress.name}: {Math.round((progress.done / Math.max(1, progress.total)) * 100)}%</p>{/if}
  {#if note}<p class="note small">{note}</p>{/if}

  <h4>Piper voices</h4>
  {#if catalogError}
    <p class="note small">{catalogError} <button class="ghost" onclick={() => loadCatalog(true)}>Try again</button></p>
  {:else}
    <p class="dim small">{catalog.length} voices, {installedCount} installed. Preview shows the size first, then downloads only that voice.</p>
  {/if}
  <div class="row filters">
    <input placeholder="Language, country or name" aria-label="Filter voices" bind:value={query} />
    <select aria-label="Quality" bind:value={quality}>
      <option value="">Any quality</option>
      {#each Object.entries(QUALITY_LABEL) as [q, l] (q)}<option value={q}>{l}</option>{/each}
    </select>
    <label class="small"><input type="checkbox" bind:checked={installedOnly} /> Installed</label>
  </div>
  <div class="catalog">
    {#each shown.slice(0, 200) as v (v.id)}
      <div class="voice">
        <span class="who"><strong>{v.name.replace(/_/g, " ")}</strong> <span class="dim">{v.language_name} ({v.country})</span></span>
        <span class="small dim">{QUALITY_LABEL[v.quality]}{v.speakers > 1 ? `, ${v.speakers} speakers` : ""}</span>
        <span class="small mono">{v.size_human}</span>
        <span class="acts">
          <button class="ghost" disabled={busy !== null} onclick={() => previewVoice(v)}>{busy === v.id ? "…" : v.installed ? "Preview" : "Preview…"}</button>
          {#if v.installed}<button class="ghost" onclick={() => removeVoice(v)}>Remove</button>{/if}
        </span>
      </div>
    {/each}
  </div>

  <h4>Other engines</h4>
  {#each engines as e (e.id)}
    <div class="row engine">
      <span><strong>{e.label}</strong> <span class="faint small">{e.license}</span></span>
      <span class="dim small">{e.detail}</span>
      {#if e.id === "kitten" && !e.available && e.download}<button class="ghost" disabled={busy !== null} onclick={offerKitten}>Get Kitten ({e.download})…</button>{/if}
    </div>
  {/each}

  <h4>Cloud voice</h4>
  <p class="dim small">
    Off unless you switch it on. It works with any server that offers an OpenAI-style <span class="mono">/v1/audio/speech</span>.
    It only gets lines that pass the privacy firewall, never code or secrets, and project news only when the assistant may send project data to the cloud.
    When it is refused or fails, the local voice speaks instead. Choose "Cloud voice" as Blade's voice to use it.
    {#if cloud?.quote}A short line costs about {cloud.quote.text}.{:else if cloud?.refused}{cloud.refused}{/if}
  </p>
  {#if cloudDraft && cloudSettings}
    <div class="cloud">
      <label class="small"><input type="checkbox" bind:checked={cloudDraft.enabled} /> Use the cloud voice</label>
      <label class="small">Server <input bind:value={cloudDraft.base_url} placeholder="https://api.openai.com" spellcheck="false" /></label>
      <label class="small">Model <input bind:value={cloudDraft.model} placeholder="gpt-4o-mini-tts" spellcheck="false" /></label>
      <label class="small">Voice
        <input bind:value={cloudDraft.voice} list="cloud-voices" spellcheck="false" />
        <datalist id="cloud-voices">{#each cloudSettings.voices as v (v)}<option value={v}></option>{/each}</datalist>
      </label>
      <label class="small">US$ per million characters <input type="number" min="0" step="0.5" bind:value={cloudDraft.usd_per_million_chars} /></label>
      <label class="small">API key
        <input type="password" bind:value={cloudKey} autocomplete="off" placeholder={cloudSettings.has_key ? "stored in the key vault" : cloudSettings.has_key === null ? "key vault unavailable" : "not set"} />
      </label>
      <div class="row">
        <button onclick={saveCloud}>Save</button>
        <button class="ghost" disabled={!cloudSettings.config.enabled} onclick={testCloud}>Test</button>
        {#if cloudSettings.has_key}<button class="ghost" onclick={forgetCloudKey}>Forget key</button>{/if}
      </div>
      {#if cloudNote}<p class="small dim" aria-live="polite">{cloudNote}</p>{/if}
    </div>
  {/if}

  <h4>Voice cache</h4>
  <div class="row">
    <span class="dim small">Spoken lines are kept so repeats play at once. {cacheBytes != null ? `Using ${mb(cacheBytes)}.` : ""}</span>
    <button class="ghost" disabled={!cacheBytes} onclick={clearCache}>Clear voice cache</button>
  </div>
</section>

<style>
  .voices {
    display: flex;
    flex-direction: column;
    gap: 8px;
    padding: 12px;
    font-size: var(--ui-size, 13px);
    color: var(--fg);
    overflow: auto;
  }
  h4 {
    margin: 10px 0 0;
  }
  .cloud {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(220px, 1fr));
    gap: 6px 10px;
  }
  .cloud label {
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .cloud .row,
  .cloud p {
    grid-column: 1 / -1;
  }
  .row {
    display: flex;
    gap: 6px;
    align-items: center;
    flex-wrap: wrap;
  }
  .spacer {
    flex: 1;
  }
  .agents {
    border-collapse: collapse;
    width: 100%;
  }
  .agents th {
    text-align: left;
    font-weight: normal;
    color: var(--fg-dim);
    padding: 2px 4px;
  }
  .agents td {
    padding: 2px 4px;
    vertical-align: middle;
  }
  .agents select,
  .agents input:not([type]) {
    max-width: 11em;
  }
  .agents input[type="range"] {
    width: 5.5em;
  }
  .acts {
    white-space: nowrap;
  }
  .grid {
    display: grid;
    grid-template-columns: max-content 1fr;
    gap: 6px 10px;
    align-items: center;
  }
  .grid > label,
  .lbl {
    color: var(--fg-dim);
  }
  .checks {
    display: flex;
    flex-wrap: wrap;
    gap: 4px 12px;
    align-items: center;
  }
  .slider {
    display: flex;
    align-items: center;
    gap: 8px;
  }
  .offer {
    border: 1px solid var(--border, #444);
    border-radius: 6px;
    padding: 8px 10px;
  }
  .offer ul {
    margin: 4px 0;
    padding-left: 18px;
  }
  .catalog {
    display: flex;
    flex-direction: column;
    max-height: 22em;
    overflow: auto;
    border: 1px solid var(--border, #444);
    border-radius: 6px;
  }
  .voice {
    display: grid;
    grid-template-columns: 1fr auto auto auto;
    gap: 8px;
    align-items: center;
    padding: 3px 8px;
  }
  .voice:nth-child(odd) {
    background: color-mix(in srgb, var(--fg) 4%, transparent);
  }
  .engine {
    justify-content: space-between;
  }
  .dim {
    color: var(--fg-dim);
  }
  .faint {
    opacity: 0.6;
  }
  .small {
    font-size: 12px;
  }
  .mono {
    font-family: var(--mono);
  }
  .note {
    color: var(--amber);
  }
  @media (max-width: 520px) {
    .voice {
      grid-template-columns: 1fr auto;
    }
  }
</style>
