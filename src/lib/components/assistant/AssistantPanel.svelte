<!--
  Self-contained assistant voice panel: large avatar, last line spoken,
  push-to-talk and hands-free conversation (both need speech input), mute,
  voice picker, rate/pitch, avatar picker, Test voice, the optional natural
  voice download, and speech input: build whisper-cli, download a model
  (size shown first), pick one and see how fast it runs on this machine.
  Mount it in a column or the dock; it needs no props.
-->
<script lang="ts">
  import { onMount } from "svelte";
  import { listen } from "@tauri-apps/api/event";
  import AssistantAvatar from "./AssistantAvatar.svelte";
  import { assistantSettings, type BackendChoice, type SpeakKind } from "../../assistant/settings.svelte";
  import { assistantVoice } from "../../assistant/voice.svelte";
  import { backendLabel, voiceApi, type DownloadKind, type DownloadPlan, type DownloadProgress, type VoiceInfo, type VoiceStatus } from "../../assistant/voiceapi";
  import { convApi, type WhisperBuildInfo, type WhisperModelInfo } from "../../assistant/conversationapi";
  import { conversation } from "../../assistant/conversationdeps.svelte";

  interface Props {
    /** Receives what was said on push-to-talk release. */
    ontranscript?: (text: string) => void;
  }
  let { ontranscript }: Props = $props();

  const s = assistantSettings;
  const prefs = $derived(s.prefs);
  let status = $state<VoiceStatus | null>(null);
  let voices = $state<VoiceInfo[]>([]);
  let note = $state<string | null>(null);
  let plan = $state<DownloadPlan | null>(null);
  let progress = $state<DownloadProgress | null>(null);
  let greet = $state(false);

  const pttReady = $derived(!!status?.stt.ready);
  const pttTip = $derived(
    pttReady ? "Hold to talk (Space while focused)" : status ? `Speech input is not installed yet: ${status.stt.whisper.detail}` : "Speech input is not available",
  );
  const piper = $derived(status?.backends.find((b) => b.kind === "piper"));
  const activeBackend = $derived.by(() => {
    const avail = status?.backends.filter((b) => b.available) ?? [];
    const want = prefs.backend === "auto" ? avail[0] : avail.find((b) => b.kind === prefs.backend) ?? avail[0];
    return want ? backendLabel(want.kind) : "browser speech";
  });

  // Speech input (whisper.cpp): build the CLI, download models, time them.
  let models = $state<WhisperModelInfo[]>([]);
  let build = $state<WhisperBuildInfo | null>(null);
  let buildOffer = $state(false);
  let buildLine = $state<string | null>(null);
  let wPlan = $state<{ kind: string; plan: DownloadPlan } | null>(null);
  let timing = $state<string | null>(null);
  const cliReady = $derived(!!build?.installed || !!status?.stt.whisper.program);

  async function refreshSpeech() {
    try {
      [models, build] = await Promise.all([convApi.whisperModels(), convApi.whisperBuildInfo()]);
    } catch {
      models = [];
      build = null;
    }
  }

  async function runBuild() {
    buildOffer = false;
    buildLine = "Starting…";
    try {
      await convApi.whisperBuild();
      note = "Speech recognition is built.";
    } catch (e) {
      note = `Build failed: ${String(e)}`;
    } finally {
      buildLine = null;
      await refresh();
    }
  }

  async function offerModel(kind: string) {
    try {
      wPlan = { kind, plan: await voiceApi.downloadPlan(kind as DownloadKind) };
    } catch (e) {
      note = String(e);
    }
  }

  async function downloadModel() {
    if (!wPlan) return;
    const { kind, plan: p } = wPlan;
    wPlan = null;
    try {
      await voiceApi.download(kind as DownloadKind);
      note = `${p.title} installed.`;
      await refresh();
      const m = models.find((x) => x.kind === kind);
      if (m) await timeModel(m.file);
    } catch (e) {
      note = `Download failed: ${String(e)}`;
    } finally {
      progress = null;
    }
  }

  async function timeModel(file: string) {
    timing = file;
    try {
      await convApi.whisperBench(file);
    } catch (e) {
      note = String(e);
    } finally {
      timing = null;
      await refreshSpeech();
    }
  }

  async function useModel(file: string) {
    try {
      await convApi.whisperSelect(file);
    } catch (e) {
      note = String(e);
    }
    await refresh();
  }

  async function refresh() {
    void refreshSpeech();
    try {
      status = await voiceApi.status();
      voices = await voiceApi.voices(prefs.backend === "auto" ? null : prefs.backend);
    } catch (e) {
      status = null;
      voices = [];
      note = `Voice engine unavailable (${String(e).slice(0, 80)}); using browser speech.`;
    }
  }

  onMount(() => {
    void refresh();
    let un: (() => void) | undefined;
    listen<DownloadProgress>("voice://download", (e) => (progress = e.payload))
      .then((f) => (un = f))
      .catch(() => {});
    let unBuild: (() => void) | undefined;
    convApi
      .onBuild((l) => (buildLine = l))
      .then((f) => (unBuild = f))
      .catch(() => {});
    return () => {
      un?.();
      unBuild?.();
    };
  });

  // The egg's caption appears once, the first time the panel shows it.
  $effect(() => {
    if (prefs.avatar === "subway" && s.takeGreeting()) greet = true;
  });

  function setBackend(v: BackendChoice) {
    s.set("backend", v);
    s.set("voice", "");
    void refresh();
  }

  function toggleKind(k: SpeakKind, on: boolean) {
    const set = new Set(prefs.speakOn);
    if (on) set.add(k);
    else set.delete(k);
    s.set("speakOn", [...set]);
  }

  async function offerPiper() {
    try {
      plan = await voiceApi.downloadPlan("piper");
    } catch (e) {
      note = String(e);
    }
  }

  async function runDownload() {
    if (!plan) return;
    plan = null;
    try {
      await voiceApi.download("piper");
      note = "Natural voice installed.";
      setBackend("piper");
    } catch (e) {
      note = `Download failed: ${String(e)}`;
    } finally {
      progress = null;
    }
  }

  // Push-to-talk: the mic opens on press and closes on release, never otherwise.
  let talking = $state(false);
  let levelTimer: ReturnType<typeof setInterval> | undefined;
  async function pressTalk() {
    if (!pttReady || talking) return;
    talking = true;
    assistantVoice.stop();
    assistantVoice.dispatch({ type: "listen" });
    try {
      await voiceApi.pttStart(Date.now());
      levelTimer = setInterval(async () => {
        try {
          assistantVoice.micLevel = await voiceApi.pttLevel();
        } catch {
          /* ignore */
        }
      }, 60);
    } catch (e) {
      note = String(e);
      releaseTalk(true);
    }
  }
  async function releaseTalk(cancel = false) {
    if (!talking) return;
    talking = false;
    clearInterval(levelTimer);
    assistantVoice.micLevel = 0;
    assistantVoice.dispatch({ type: "think" });
    try {
      if (cancel) {
        await voiceApi.pttCancel();
      } else {
        const r = await voiceApi.pttStop();
        if (r.transcript) ontranscript?.(r.transcript);
      }
    } catch (e) {
      note = String(e);
    } finally {
      assistantVoice.dispatch({ type: "done" });
    }
  }
  function talkKey(e: KeyboardEvent, down: boolean) {
    if (e.key !== " " || e.repeat) return;
    e.preventDefault();
    if (down) void pressTalk();
    else void releaseTalk();
  }

  function toggleMute() {
    s.set("muted", !prefs.muted);
    if (prefs.muted) assistantVoice.stop();
  }

  const mb = (n: number) => `${(n / 1_000_000).toFixed(1)} MB`;
  const speed = (m: WhisperModelInfo) => (m.bench ? `${m.bench.speed_x.toFixed(1)}× real time (${(m.bench.wall_ms / 1000).toFixed(1)} s for ${(m.bench.audio_ms / 1000).toFixed(1)} s of speech)` : "not timed yet");
</script>

<section class="assistant-panel">
  <div class="stage">
    <AssistantAvatar size="large" {greet} />
    <p class="line" aria-live="polite">{assistantVoice.lastLine || "—"}</p>
  </div>

  <div class="row controls">
    <button
      class="talk"
      class:on={talking}
      disabled={!pttReady}
      title={pttTip}
      onpointerdown={pressTalk}
      onpointerup={() => releaseTalk()}
      onpointerleave={() => releaseTalk()}
      onpointercancel={() => releaseTalk(true)}
      onkeydown={(e) => talkKey(e, true)}
      onkeyup={(e) => talkKey(e, false)}
    >
      {talking ? "Listening…" : "Hold to talk"}
    </button>
    <button class:primary={!prefs.muted} aria-pressed={prefs.muted} onclick={toggleMute}>
      {prefs.muted ? "Unmute" : "Mute"}
    </button>
    <button
      class:on={conversation.active}
      disabled={!pttReady}
      title={pttReady ? "Talk hands-free: Blade listens until you stop or say goodbye (Ctrl+Alt+K)" : pttTip}
      onclick={() => conversation.toggle(Date.now())}
    >
      {conversation.active ? "End conversation" : "Conversation"}
    </button>
    <button onclick={() => assistantVoice.speakNow("Voice check. Build passed, rail at 3.3V, all quiet.")} disabled={prefs.muted}>Test voice</button>
  </div>

  <div class="grid">
    <label for="as-name">Name</label>
    <input id="as-name" value={prefs.name} maxlength="64" onchange={(e) => s.set("name", e.currentTarget.value)} />

    <label for="as-backend">Engine</label>
    <select id="as-backend" value={prefs.backend} onchange={(e) => setBackend(e.currentTarget.value as BackendChoice)}>
      <option value="auto">Automatic ({activeBackend})</option>
      {#each status?.backends.filter((b) => b.kind !== "noop") ?? [] as b (b.kind)}
        <option value={b.kind} disabled={!b.available}>{backendLabel(b.kind)}{b.available ? "" : " (not installed)"}</option>
      {/each}
      <option value="cloud">Cloud voice (set up under Voices; local when refused)</option>
      <option value="noop">Silent</option>
    </select>

    <label for="as-voice">Voice</label>
    <select id="as-voice" value={prefs.voice} onchange={(e) => s.set("voice", e.currentTarget.value)}>
      <option value="">Default</option>
      {#each voices as v (v.id)}
        <option value={v.id}>{v.name}</option>
      {/each}
    </select>

    <label for="as-rate">Rate</label>
    <span class="slider"><input id="as-rate" type="range" min="0.5" max="2" step="0.05" value={prefs.rate} oninput={(e) => s.set("rate", +e.currentTarget.value)} /><output>{prefs.rate.toFixed(2)}×</output></span>

    <label for="as-pitch">Pitch</label>
    <span class="slider"><input id="as-pitch" type="range" min="0.5" max="1.5" step="0.05" value={prefs.pitch} oninput={(e) => s.set("pitch", +e.currentTarget.value)} /><output>{prefs.pitch.toFixed(2)}</output></span>

    <span class="lbl">Speak</span>
    <span class="checks">
      {#each [["briefings", "Briefings"], ["alerts", "Alerts"], ["replies", "Replies"]] as [k, label] (k)}
        <label><input type="checkbox" checked={prefs.speakOn.includes(k as SpeakKind)} onchange={(e) => toggleKind(k as SpeakKind, e.currentTarget.checked)} /> {label}</label>
      {/each}
    </span>

    <span class="lbl">Avatar</span>
    <span class="checks">
      <label><input type="radio" name="as-avatar" checked={prefs.avatar === "orb"} onchange={() => s.set("avatar", "orb")} /> Orb</label>
      {#if prefs.unlocked}
        <label><input type="radio" name="as-avatar" checked={prefs.avatar === "subway"} onchange={() => s.set("avatar", "subway")} /> The car</label>
      {/if}
      <label><input type="checkbox" checked={prefs.hud} onchange={(e) => s.set("hud", e.currentTarget.checked)} /> HUD frame</label>
    </span>
  </div>

  {#if piper && !piper.available}
    <div class="offer">
      {#if plan}
        <p><b>{plan.title}</b>: {plan.total_human}</p>
        <ul>
          {#each plan.items as a (a.name)}<li><code>{a.name}</code> {mb(a.size)}</li>{/each}
        </ul>
        <p class="dim">{plan.note}</p>
        <button class="primary" onclick={runDownload}>Download {plan.total_human}</button>
        <button class="ghost" onclick={() => (plan = null)}>Not now</button>
      {:else if progress && !progress.name.startsWith("ggml-")}
        <p>Downloading {progress.name}… {Math.round((100 * progress.done) / Math.max(1, progress.total))}%</p>
        <progress max={progress.total} value={progress.done}></progress>
      {:else}
        <button class="ghost" onclick={offerPiper}>Get a natural voice (Piper)…</button>
        <span class="dim">{piper.detail}</span>
      {/if}
    </div>
  {/if}

  <details class="offer speech" open={!pttReady}>
    <summary>Speech input {pttReady ? "(ready)" : "(not installed)"}</summary>
    {#if !cliReady}
      {#if buildLine}
        <p class="dim">Building whisper-cli… {buildLine}</p>
      {:else if buildOffer && build}
        <p>Build <b>whisper-cli</b> {build.tag} from source. It downloads {build.download_human} and takes a few minutes.</p>
        {#if build.missing_tools.length}<p class="note">Missing: {build.missing_tools.join(", ")}. Install them first.</p>{/if}
        <button class="primary" disabled={build.missing_tools.length > 0} onclick={runBuild}>Build ({build.download_human})</button>
        <button class="ghost" onclick={() => (buildOffer = false)}>Not now</button>
      {:else}
        <button class="ghost" onclick={() => (buildOffer = true)}>Install speech recognition…</button>
      {/if}
    {/if}
    <table class="models">
      <tbody>
        {#each models as m (m.file)}
          <tr>
            <td><label><input type="radio" name="as-whisper" checked={m.selected} disabled={!m.installed} onchange={() => useModel(m.file)} /> {m.label}</label></td>
            <td class="dim">{mb(m.size)}</td>
            <td class="dim">{m.installed ? (timing === m.file ? "timing…" : speed(m)) : "not downloaded"}</td>
            <td>
              {#if m.installed}
                <button class="ghost" disabled={!cliReady || !!timing} onclick={() => timeModel(m.file)}>Time it</button>
              {:else}
                <button class="ghost" disabled={!!progress} onclick={() => offerModel(m.kind)}>Download…</button>
              {/if}
            </td>
          </tr>
        {/each}
      </tbody>
    </table>
    {#if wPlan}
      <p><b>{wPlan.plan.title}</b>: {wPlan.plan.total_human}. Checked against its SHA-256 before it is used.</p>
      <button class="primary" onclick={downloadModel}>Download {wPlan.plan.total_human}</button>
      <button class="ghost" onclick={() => (wPlan = null)}>Not now</button>
    {:else if progress && progress.name.startsWith("ggml-")}
      <p>Downloading {progress.name}… {Math.round((100 * progress.done) / Math.max(1, progress.total))}%</p>
      <progress max={progress.total} value={progress.done}></progress>
    {/if}
  </details>

  {#if note || assistantVoice.error}
    <p class="note">{note ?? assistantVoice.error}</p>
  {/if}
</section>

<style>
  .assistant-panel {
    display: flex;
    flex-direction: column;
    gap: 12px;
    padding: 12px;
    font-size: var(--ui-size, 13px);
    color: var(--fg);
    overflow: auto;
  }
  .stage {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 10px;
  }
  .line {
    margin: 0;
    max-width: 36em;
    min-height: 2.6em;
    text-align: center;
    color: var(--fg-dim);
    font-family: var(--mono);
    font-size: 12px;
    line-height: 1.3;
  }
  .row {
    display: flex;
    gap: 6px;
    justify-content: center;
    flex-wrap: wrap;
  }
  .talk {
    min-width: 9em;
    touch-action: none;
    user-select: none;
  }
  .talk.on {
    border-color: var(--amber);
    color: var(--amber);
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
  .slider {
    display: flex;
    align-items: center;
    gap: 8px;
  }
  .slider input {
    flex: 1;
  }
  output {
    font-family: var(--mono);
    font-size: 11px;
    min-width: 3.5em;
    color: var(--fg-dim);
  }
  .checks {
    display: flex;
    flex-wrap: wrap;
    gap: 4px 12px;
  }
  .checks label {
    display: inline-flex;
    gap: 4px;
    align-items: center;
  }
  .offer {
    border: 1px solid var(--border);
    border-radius: var(--radius);
    padding: 8px 10px;
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
    align-items: center;
  }
  .offer p,
  .offer ul {
    margin: 0;
    width: 100%;
  }
  .offer ul {
    padding-left: 1.2em;
    font-size: 12px;
  }
  .dim,
  .note {
    color: var(--fg-faint);
    font-size: 12px;
  }
  .note {
    margin: 0;
  }
  progress {
    width: 100%;
  }
  .speech summary {
    cursor: pointer;
    width: 100%;
  }
  .models {
    width: 100%;
    font-size: 12px;
    border-collapse: collapse;
  }
  .models td {
    padding: 2px 6px 2px 0;
  }
  button.on {
    border-color: var(--amber);
    color: var(--amber);
  }
</style>
