<script lang="ts">
  // The assistant column: the avatar and voice panel, first-run naming, the
  // suggestions inbox, consented memory, sources (all off until you switch
  // them on), autonomy, briefings, the constitution and the audit log.
  import { onMount } from "svelte";
  import AssistantPanel from "./AssistantPanel.svelte";
  import ManagerPanel from "./ManagerPanel.svelte";
  import VoicesPanel from "./VoicesPanel.svelte";
  import { assistant, refreshAssistant } from "../../assistant/assistant.svelte";
  import { assistantSettings } from "../../assistant/settings.svelte";
  import { assistantVoice } from "../../assistant/voice.svelte";
  import { speak } from "../../assistant/voicebus.svelte";
  import {
    AUTONOMY_HELP,
    assistantApi,
    hhmm,
    minutesOf,
    uiTarget,
    validName,
    type AuditCheck,
    type AuditEntry,
    type Autonomy,
    type BriefingView,
    type ConstitutionView,
    type MemoryItem,
    type MemoryKind,
    type MicPolicy,
    type Prefs,
    afterFeedback,
    type Persona,
    type SettingsView,
    type SourceView,
    type Suggestion,
  } from "../../assistant/assistantapi";
  import { createRenderer } from "../../markdown";
  import { app, closeColumn, dockAdd, errorText, openSingleton, toast, type SingletonKind } from "../../state.svelte";
  import { send as chatSend, ai } from "../../ai.svelte";

  let { index = 0, embedded = false, onopenchat }: { index?: number; embedded?: boolean; onopenchat?: () => void } = $props();

  type Tab = "overview" | "manager" | "inbox" | "memory" | "sources" | "briefing" | "constitution" | "audit" | "voices";
  const TABS: { id: Tab; label: string }[] = [
    { id: "overview", label: "Overview" },
    { id: "manager", label: "Manager" },
    { id: "inbox", label: "Inbox" },
    { id: "memory", label: "Memory" },
    { id: "sources", label: "Sources" },
    { id: "briefing", label: "Briefing" },
    { id: "constitution", label: "Constitution" },
    { id: "audit", label: "Audit" },
    { id: "voices", label: "Voices" },
  ];
  let tab = $state<Tab>("overview");
  const md = createRenderer();

  let settings = $state<SettingsView | null>(null);
  let persona = $state<Persona | null>(null);
  let nameDraft = $state("Blade");
  let sources = $state<SourceView[]>([]);
  let memories = $state<MemoryItem[]>([]);
  let pending = $state<MemoryItem[]>([]);
  let constitution = $state<ConstitutionView | null>(null);
  let audit = $state<AuditEntry[]>([]);
  let check = $state<AuditCheck | null>(null);
  let briefing = $state<BriefingView | null>(null);
  let command = $state("");
  let reply = $state("");
  let editing = $state<Record<number, string>>({});
  let newMemory = $state("");
  let newKind = $state<MemoryKind>("fact");
  let newProjectOnly = $state(false);
  let forgetTopic = $state("");
  let error = $state("");

  async function load(): Promise<void> {
    try {
      [settings, persona, sources] = await Promise.all([assistantApi.settingsGet(), assistantApi.personaGet(), assistantApi.sourcesGet()]);
      nameDraft = persona.name;
      error = "";
    } catch (e) {
      error = errorText(e);
    }
    await refreshAssistant();
  }

  async function loadMemory(): Promise<void> {
    try {
      [memories, pending] = await Promise.all([assistantApi.memoryList(), assistantApi.memoryPending()]);
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  onMount(() => void load());

  // The voice panel's Name field renames the assistant too (when it is a valid name).
  let renameTimer: ReturnType<typeof setTimeout> | undefined;
  $effect(() => {
    const n = assistantSettings.prefs.name.trim();
    if (!persona || n === persona.name || !validName(n)) return;
    clearTimeout(renameTimer);
    renameTimer = setTimeout(() => {
      if (persona && n !== persona.name) {
        nameDraft = n;
        void saveName();
      }
    }, 900);
  });

  $effect(() => {
    // Reload when the assistant asks to remember something or the end-of-day review comes round.
    void assistant.memoryTick;
    if (tab === "memory") void loadMemory();
    if (tab === "constitution" && !constitution) void assistantApi.constitution().then((c) => (constitution = c));
    if (tab === "audit") void loadAudit();
    if (tab === "briefing") {
      assistant.briefingUnread = false;
      if (!briefing) briefing = assistant.briefing;
    }
  });

  async function loadAudit(): Promise<void> {
    try {
      audit = await assistantApi.audit(300);
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  async function saveName(): Promise<void> {
    if (!persona || !validName(nameDraft)) return toast("Use letters, digits, spaces, hyphens or apostrophes (up to 24).", "error");
    try {
      persona = await assistantApi.personaSet({ ...persona, name: nameDraft.trim() });
      assistantSettings.set("name", persona.name);
      await load();
      toast(`Hello, I'm ${persona.name}.`, "ok", 3000);
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  async function savePersona(p: Persona): Promise<void> {
    try {
      persona = await assistantApi.personaSet(p);
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  async function setAutonomy(a: Autonomy): Promise<void> {
    if (!settings) return;
    try {
      settings = await assistantApi.settingsSet({ ...settings.settings, autonomy: a });
      assistantVoice.dispatch({ type: a === "advise" ? "stand_down" : "resume" });
      await refreshAssistant();
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  async function standDown(): Promise<void> {
    settings = await assistantApi.standDown();
    assistantVoice.dispatch({ type: "stand_down" });
    await refreshAssistant();
  }

  async function saveConstitutionSettings(patch: Partial<SettingsView["settings"]>): Promise<void> {
    if (!settings) return;
    try {
      settings = await assistantApi.settingsSet({ ...settings.settings, ...patch });
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  async function saveBriefingTimes(morning: string, evening: string): Promise<void> {
    if (!settings) return;
    const m = morning.trim() ? (minutesOf(morning) != null ? morning.trim() : null) : null;
    const ev = evening.trim() ? (minutesOf(evening) != null ? evening.trim() : null) : null;
    try {
      settings = await assistantApi.prefsSet({ ...settings.prefs, morning_briefing: m, evening_briefing: ev });
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  async function saveMic(patch: Partial<MicPolicy>): Promise<void> {
    if (!settings) return;
    try {
      settings = await assistantApi.prefsSet(null, { ...settings.mic, ...patch });
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  async function saveConsent(patch: Partial<Prefs>): Promise<void> {
    if (!settings) return;
    try {
      settings = await assistantApi.prefsSet({ ...settings.prefs, ...patch });
      await loadMemory();
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  async function toggleSource(s: SourceView, on: boolean): Promise<void> {
    try {
      sources = await assistantApi.sourcesSet(s.id, on);
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  function openUi(tool: string): void {
    const t = uiTarget(tool);
    if (t?.singleton === "serial") dockAdd("serial");
    else if (t?.singleton) openSingleton(t.singleton as SingletonKind);
    else toast(`Open: ${tool}`, "info");
  }

  async function act(s: Suggestion, i: number, confirmed = false): Promise<void> {
    try {
      const r = await assistantApi.action(s.id, i, confirmed);
      if (r.status === "needs_confirmation") {
        if (confirm(`Confirm exactly this?\n\n${r.describe}\n\n${r.why}`)) await act(s, i, true);
        return;
      }
      if (r.status === "refused") return toast(`Refused: ${r.why}`, "error", 6000);
      if (r.status === "ui") openUi(r.tool);
      if (r.status === "done") toast("Done.", "ok", 2000);
      await refreshAssistant();
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  async function feedback(s: Suggestion, f: "dismissed" | "snooze" | "never"): Promise<void> {
    // Only hide the card once the assistant has stored the feedback, so a failure does not lose it.
    try {
      await assistantApi.feedback(s.id, s.kind, f, f === "snooze" ? 3600 : undefined);
      assistant.inbox = afterFeedback(assistant.inbox, s, f);
    } catch (e) {
      toast(`Could not save that: ${errorText(e)}`, "error", 6000);
    }
  }

  async function runCommand(text = command): Promise<void> {
    const t = text.trim();
    if (!t) return;
    command = "";
    try {
      const r = await assistantApi.command(t);
      if (r.kind === "unmatched") {
        // Not a quick command: hand it to the chat.
        if (embedded && onopenchat) onopenchat();
        else openSingleton("chat");
        if (ai.modelRef) await chatSend(r.text);
        else ai.draft = r.text;
        return;
      }
      if (r.kind === "refused") reply = `I can't do that: ${r.why}`;
      else if (r.kind === "handled") {
        reply = r.reply;
        if (r.briefing) {
          briefing = r.briefing;
          tab = "briefing";
        }
      } else {
        reply = r.verdict.verdict === "ask_user" ? `Needs your go-ahead: ${r.verdict.why}` : `On it: ${String(r.intent.intent).replace(/_/g, " ")}`;
        if (r.verdict.verdict !== "refuse") openUi(String(r.intent.intent === "run_checks" ? "checks.open" : r.intent.intent === "build" ? "build.run" : r.intent.intent === "whats_next" ? "plan.open" : ""));
      }
      void speak({ agent: "blade", text: reply, kind: "replies" });
      await load();
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  async function loadBriefing(kind: "morning" | "evening" | "what_i_did"): Promise<void> {
    briefing = await assistantApi.briefing(kind);
  }

  async function verify(): Promise<void> {
    check = await assistantApi.auditVerify();
  }

  async function exportMemory(): Promise<void> {
    try {
      const json = await assistantApi.memoryExport();
      if (!navigator.clipboard) throw new Error("the clipboard is not available here");
      await navigator.clipboard.writeText(json);
      toast("Memories copied to the clipboard as JSON.", "ok", 3000);
    } catch (e) {
      toast(`Could not copy the memories: ${errorText(e)}`, "error", 6000);
    }
  }

  async function addMemory(): Promise<void> {
    if (!newMemory.trim()) return;
    try {
      const r = await assistantApi.memoryAdd(newMemory.trim(), newKind, newProjectOnly);
      newMemory = "";
      toast(r.outcome === "duplicate" ? "Already remembered." : "Remembered.", "ok", 2000);
      await loadMemory();
    } catch (e) {
      toast(errorText(e), "error", 6000);
    }
  }

  async function mem(f: () => Promise<unknown>): Promise<void> {
    try {
      await f();
      await loadMemory();
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  const named = $derived(!!settings?.prefs.named);
  const autonomy = $derived(settings?.settings.autonomy ?? "assist");
  const when = (unix: number) => new Date(unix * 1000).toLocaleString();
  const quiet = $derived(settings?.settings.quiet_hours);
</script>

<section class="col" class:embedded style:--col-w={embedded ? undefined : "560px"} onfocusin={() => { if (!embedded) app.focused = index; }}>
  {#if !embedded}
    <header>
      <span class="name">{persona?.name ?? "Blade"} · assistant</span>
      <span class="faint small">BLADE</span>
      <span class="spacer"></span>
      {#if autonomy !== "advise"}
        <button class="ghost" onclick={standDown} title="Drop to Advise at once: suggestions only, every action is a click">Stand down</button>
      {/if}
      <button class="ghost col-close" onclick={() => closeColumn(index)} aria-label="Close" title="Close (Ctrl+K W)">✕</button>
    </header>
  {/if}
  <div class="tabs" role="tablist" aria-label="Assistant">
    {#each TABS as t (t.id)}
      <button class="ghost" role="tab" aria-selected={tab === t.id} class:on={tab === t.id} onclick={() => (tab = t.id)}
        >{t.label}{#if t.id === "inbox" && assistant.inbox.length} ({assistant.inbox.length}){/if}{#if t.id === "memory" && assistant.status?.pending_memories} ({assistant.status.pending_memories}){/if}{#if t.id === "briefing" && assistant.briefingUnread} •{/if}</button
      >
    {/each}
  </div>
  <div class="col-body">
    {#if error}<div class="notice err">{error}</div>{/if}
    {#if settings && !settings.audit.ok}
      <div class="notice err">The audit log failed its integrity check at startup ({settings.audit.error}). It is not written to until you look at it under Audit.</div>
    {/if}

    {#if tab === "overview"}
      {#if !named}
        <div class="firstrun">
          <h4>Name your assistant</h4>
          <p class="dim small">It is an AI inside BLADE, and always says so. You can rename it later.</p>
          <form
            class="row"
            onsubmit={(e) => {
              e.preventDefault();
              void saveName();
            }}
          >
            <input bind:value={nameDraft} maxlength="24" aria-label="Assistant name" />
            <button type="submit" class="primary" disabled={!validName(nameDraft)}>Use this name</button>
          </form>
        </div>
      {/if}
      <AssistantPanel ontranscript={(t) => void runCommand(t)} />
      <form
        class="row cmd"
        onsubmit={(e) => {
          e.preventDefault();
          void runCommand();
        }}
      >
        <input bind:value={command} placeholder={`Ask ${persona?.name ?? "Blade"}: "run the checks", "what's next", "remember …"`} aria-label="Command" />
        <button type="submit" disabled={!command.trim()}>Go</button>
      </form>
      {#if reply}<p class="reply">{reply}</p>{/if}

      <h4>Autonomy</h4>
      <div class="autonomy" role="radiogroup" aria-label="Autonomy">
        {#each ["advise", "assist", "delegate"] as const as a (a)}
          <label class="opt" class:on={autonomy === a}>
            <input type="radio" name="autonomy" checked={autonomy === a} onchange={() => void setAutonomy(a)} />
            <b>{AUTONOMY_HELP[a].label}</b>
            <span class="dim small">{AUTONOMY_HELP[a].text}</span>
          </label>
        {/each}
      </div>
      {#if settings}
        <h4>Interruptions</h4>
        <div class="grid">
          <label for="as-iph">Per hour (max 12)</label>
          <input id="as-iph" type="number" min="0" max="12" value={settings.settings.interruptions_per_hour} onchange={(e) => void saveConstitutionSettings({ interruptions_per_hour: Math.max(0, Math.min(12, +e.currentTarget.value)) })} />
          <label for="as-quiet">Quiet hours</label>
          <span class="row">
            <input id="as-quiet" type="time" value={quiet ? hhmm(quiet.start_minute) : ""} onchange={(e) => void saveConstitutionSettings({ quiet_hours: minutesOf(e.currentTarget.value) != null ? { start_minute: minutesOf(e.currentTarget.value) ?? 0, end_minute: quiet?.end_minute ?? 420 } : null })} />
            to
            <input type="time" aria-label="Quiet hours end" value={quiet ? hhmm(quiet.end_minute) : ""} onchange={(e) => void saveConstitutionSettings({ quiet_hours: { start_minute: quiet?.start_minute ?? 1320, end_minute: minutesOf(e.currentTarget.value) ?? 420 } })} />
          </span>
          <label for="as-cloud">Cloud</label>
          <label><input id="as-cloud" type="checkbox" checked={settings.settings.cloud_send_allowed} onchange={(e) => void saveConstitutionSettings({ cloud_send_allowed: e.currentTarget.checked })} /> The assistant may send project data to cloud models (your privacy settings still apply)</label>
          <label for="as-ptt">Microphone</label>
          <label title="The assistant only listens while you hold the talk key or are in a voice conversation you started. A wake word is not built yet."><input id="as-ptt" type="checkbox" checked={settings.mic.push_to_talk} onchange={(e) => void saveMic({ push_to_talk: e.currentTarget.checked })} /> Listen only when I press to talk</label>
          <label for="as-speak">Speaking</label>
          <span class="col-opts">
            <label><input id="as-speak" type="checkbox" checked={settings.mic.speak_replies} onchange={(e) => void saveMic({ speak_replies: e.currentTarget.checked })} /> Speak replies aloud</label>
            <label><input type="checkbox" checked={settings.mic.silent_in_quiet_hours} onchange={(e) => void saveMic({ silent_in_quiet_hours: e.currentTarget.checked })} /> Stay silent in quiet hours (alerts, replies and briefings)</label>
          </span>
          <label for="as-scopes">Delegate scopes</label>
          <input id="as-scopes" value={settings.settings.delegate_scopes.join(", ")} onchange={(e) => void saveConstitutionSettings({ delegate_scopes: e.currentTarget.value.split(",").map((x) => x.trim()).filter(Boolean) })} title="Tool groups Delegate mode may change without asking. Scopes touching hardware, money, permissions, the guard or the audit log are removed." />
        </div>
      {/if}
      {#if persona}
        <h4>Style</h4>
        <div class="grid">
          <label for="as-detail">Detail</label>
          <input id="as-detail" type="range" min="0" max="4" value={persona.detail} onchange={(e) => persona && void savePersona({ ...persona, detail: +e.currentTarget.value })} />
          <label for="as-form">Formality</label>
          <input id="as-form" type="range" min="0" max="4" value={persona.formality} onchange={(e) => persona && void savePersona({ ...persona, formality: +e.currentTarget.value })} />
          <label for="as-wit">Wit</label>
          <select id="as-wit" value={persona.wit} onchange={(e) => persona && void savePersona({ ...persona, wit: e.currentTarget.value as Persona["wit"] })}>
            <option value="off">Off</option><option value="light">Light</option><option value="on">On</option>
          </select>
          {#if named}
            <label for="as-rename">Name</label>
            <span class="row"><input id="as-rename" bind:value={nameDraft} maxlength="24" /><button class="ghost" onclick={saveName} disabled={!validName(nameDraft) || nameDraft === persona.name}>Rename</button></span>
          {/if}
        </div>
      {/if}
    {:else if tab === "inbox"}
      {#each assistant.inbox as s (s.id)}
        <article class="sugg u-{s.urgency}">
          <div class="row"><b>{s.title}</b><span class="spacer"></span><span class="faint small">{when(s.created)}</span></div>
          {#if s.body}<p class="small">{s.body}</p>{/if}
          <details class="small dim"><summary>Why?</summary>{s.why}</details>
          <div class="row wrap">
            {#each s.actions as a, i (i)}<button onclick={() => void act(s, i)}>{a.label}</button>{/each}
            <span class="spacer"></span>
            <button class="ghost small" onclick={() => void feedback(s, "snooze")} title="Hide suggestions like this for an hour">Snooze</button>
            <button class="ghost small" onclick={() => void feedback(s, "never")} title="Never suggest this kind again (safety alerts still show)">Never</button>
            <button class="ghost small" onclick={() => void feedback(s, "dismissed")}>Dismiss</button>
          </div>
          {#if s.refused_actions.length}<p class="faint small">Not offered: {s.refused_actions.map(([a, p]) => `${a} (${p})`).join(", ")}</p>{/if}
        </article>
      {:else}
        <p class="faint">Nothing waiting. Suggestions come from the sources you switch on under Sources.</p>
      {/each}
    {:else if tab === "memory"}
      {#if settings}
        <div class="row wrap small">
          <label>New memories <select value={settings.prefs.memory_consent ?? "always_ask"} onchange={(e) => void saveConsent({ memory_consent: e.currentTarget.value as Prefs["memory_consent"] })}>
            <option value="always_ask">ask me each time</option>
            <option value="batch_end_of_day">wait for an end-of-day review</option>
          </select></label>
          {#if settings.prefs.memory_consent === "batch_end_of_day"}
            <label>Review at <input type="time" value={settings.prefs.memory_review_at ?? "18:00"} onchange={(e) => minutesOf(e.currentTarget.value) != null && void saveConsent({ memory_review_at: e.currentTarget.value })} /></label>
          {/if}
        </div>
      {/if}
      {#if pending.length}
        <h4>Waiting for your approval</h4>
        {#each pending as m (m.id)}
          <div class="mem pending">
            <span>{m.text}</span>
            <button class="primary small" onclick={() => mem(() => assistantApi.memoryConfirm(m.id))}>Keep</button>
            <button class="ghost small" onclick={() => mem(() => assistantApi.memoryReject(m.id))}>Don't keep</button>
          </div>
        {/each}
      {/if}
      <h4>Remembered ({memories.length})</h4>
      <p class="dim small">Only what you told it to remember or approved. Secrets are never stored.</p>
      {#each memories as m (m.id)}
        <div class="mem">
          {#if editing[m.id] !== undefined}
            <input bind:value={editing[m.id]} maxlength="500" aria-label="Memory text" />
            <button class="small" onclick={() => mem(async () => {
              await assistantApi.memoryEdit(m.id, editing[m.id]);
              delete editing[m.id];
            })}>Save</button>
          {:else}
            <span class:pinned={m.pinned}>{m.text}</span>
            <span class="faint small">{m.kind}{m.scope.scope === "project" ? " · this project" : ""}</span>
            <button class="ghost small" onclick={() => (editing[m.id] = m.text)}>Edit</button>
            <button class="ghost small" onclick={() => mem(() => assistantApi.memoryPin(m.id, !m.pinned))}>{m.pinned ? "Unpin" : "Pin"}</button>
            <button class="ghost small" onclick={() => mem(() => assistantApi.memoryDelete(m.id))} aria-label="Delete memory">×</button>
          {/if}
        </div>
      {/each}
      <form
        class="row wrap"
        onsubmit={(e) => {
          e.preventDefault();
          void addMemory();
        }}
      >
        <input bind:value={newMemory} placeholder="Remember…" maxlength="500" aria-label="New memory" />
        <select bind:value={newKind} aria-label="Kind"><option value="fact">fact</option><option value="preference">preference</option><option value="project">project</option></select>
        <label class="small"><input type="checkbox" bind:checked={newProjectOnly} /> this project only</label>
        <button type="submit" disabled={!newMemory.trim()}>Add</button>
      </form>
      <div class="row wrap">
        <input bind:value={forgetTopic} placeholder="Forget everything about…" aria-label="Forget topic" />
        <button class="ghost" disabled={!forgetTopic.trim()} onclick={() => mem(async () => toast(`Forgot ${await assistantApi.memoryForgetAbout(forgetTopic)} memories.`, "ok", 3000))}>Forget</button>
        <button class="ghost" onclick={() => mem(async () => toast(`Forgot ${await assistantApi.memoryForgetSession()} memories from this session.`, "ok", 3000))}>Forget this session</button>
        <button class="ghost" onclick={exportMemory}>Export</button>
      </div>
    {:else if tab === "sources"}
      <p class="dim small">The assistant only sees what you switch on here. Turning a source off deletes what it kept from it.</p>
      {#each sources as s (s.id)}
        <label class="src"><input type="checkbox" checked={s.enabled} onchange={(e) => void toggleSource(s, e.currentTarget.checked)} /> {s.label} <span class="faint small">kept {Math.round(s.retention_secs / 3600)} h</span></label>
      {/each}
    {:else if tab === "manager"}
      <ManagerPanel />
    {:else if tab === "briefing"}
      <div class="row wrap">
        <button onclick={() => loadBriefing("morning")}>Morning briefing</button>
        <button onclick={() => loadBriefing("evening")}>Evening wrap-up</button>
        <button onclick={() => loadBriefing("what_i_did")}>What did you do?</button>
        {#if briefing}<button class="ghost" onclick={() => briefing && assistantVoice.speakNow(briefing.text)}>Read aloud</button>{/if}
      </div>
      {#if settings}
        <div class="row wrap small">
          <label>Morning at <input type="time" value={settings.prefs.morning_briefing ?? ""} onchange={(e) => settings && void saveBriefingTimes(e.currentTarget.value, settings.prefs.evening_briefing ?? "")} /></label>
          <label>Evening at <input type="time" value={settings.prefs.evening_briefing ?? ""} onchange={(e) => settings && void saveBriefingTimes(settings.prefs.morning_briefing ?? "", e.currentTarget.value)} /></label>
        </div>
      {/if}
      {#if briefing}
        <div class="md">{@html md.render(briefing.markdown)}</div>
      {:else}
        <p class="faint">No briefing yet today.</p>
      {/if}
    {:else if tab === "constitution"}
      {#if constitution}
        <p class="dim small">Version {constitution.version}. Compiled in: no setting can switch a hard rule off. Enforced outside the model, on every tool call.</p>
        <ol class="principles">
          {#each constitution.principles as p (p.id)}
            <li><b>{p.title}</b>{#if !p.hard} <span class="faint small">(bounds adjustable)</span>{/if}<br /><span class="small">{p.text}</span></li>
          {/each}
        </ol>
      {:else}
        <p class="faint">Loading…</p>
      {/if}
    {:else if tab === "voices"}
      <VoicesPanel />
    {:else if tab === "audit"}
      <div class="row">
        <button onclick={verify}>Verify chain</button>
        {#if check}<span class={check.ok ? "ok-t" : "err-t"}>{check.ok ? `Intact: ${check.entries} entries` : `Broken: ${check.error}`}</span>{/if}
        <span class="spacer"></span>
        <button class="ghost" onclick={loadAudit}>Refresh</button>
      </div>
      <table class="audit small">
        <thead><tr><th>#</th><th>When</th><th>Who</th><th>What</th><th>Verdict</th></tr></thead>
        <tbody>
          {#each audit as e (e.seq)}
            <tr>
              <td class="mono">{e.seq}</td>
              <td>{when(e.at)}</td>
              <td>{e.actor}{e.autonomous ? " (on its own)" : ""}</td>
              <td><span class="mono">{e.kind}</span> {e.summary}</td>
              <td>{e.verdict ? e.verdict.verdict.replace("_", " ") : ""}</td>
            </tr>
          {/each}
        </tbody>
      </table>
    {/if}
  </div>
</section>

<style>
  .col.embedded {
    border: 0;
    width: 100%;
    min-width: 0;
    max-width: none;
    height: 100%;
    flex: 1;
    background: transparent;
  }
  .tabs {
    display: flex;
    flex-wrap: wrap;
    gap: 2px;
    padding: 2px 6px;
    border-bottom: 1px solid var(--border);
  }
  .tabs .on {
    background: var(--cyan-dim);
    color: var(--accent-fg);
  }
  .spacer {
    flex: 1;
  }
  .small {
    font-size: 11px;
  }
  .row {
    display: flex;
    gap: 6px;
    align-items: center;
  }
  .row.wrap {
    flex-wrap: wrap;
  }
  .cmd {
    margin: 8px 0 4px;
  }
  .cmd input {
    flex: 1;
  }
  .reply {
    background: var(--panel-2);
    padding: 6px 8px;
  }
  .firstrun {
    border: 1px solid var(--accent-2);
    padding: 8px;
    margin-bottom: 8px;
  }
  .autonomy {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .opt {
    display: grid;
    grid-template-columns: auto auto 1fr;
    gap: 6px;
    align-items: baseline;
    padding: 4px 6px;
    border: 1px solid var(--border);
  }
  .opt.on {
    border-color: var(--cyan);
  }
  .grid {
    display: grid;
    grid-template-columns: 140px 1fr;
    gap: 4px 8px;
    align-items: center;
  }
  .col-opts {
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .sugg {
    border-left: 3px solid var(--border-strong);
    padding: 4px 8px;
    margin-bottom: 6px;
    background: var(--panel-2);
  }
  .sugg.u-high,
  .sugg.u-critical {
    border-left-color: var(--accent-2);
  }
  .mem {
    display: flex;
    gap: 6px;
    align-items: center;
    padding: 2px 0;
  }
  .mem > span:first-child,
  .mem input {
    flex: 1;
  }
  .mem.pending {
    background: var(--amber-dim);
  }
  .pinned {
    font-weight: 600;
  }
  .src {
    display: block;
    padding: 2px 0;
  }
  .principles li {
    margin-bottom: 6px;
  }
  .audit {
    width: 100%;
    border-collapse: collapse;
  }
  .audit td,
  .audit th {
    border-bottom: 1px solid var(--border);
    padding: 2px 4px;
    text-align: left;
    vertical-align: top;
  }
  .ok-t {
    color: var(--green);
  }
  .err-t {
    color: var(--warn-fg);
  }
  .md :global(pre) {
    overflow: auto;
  }
</style>
