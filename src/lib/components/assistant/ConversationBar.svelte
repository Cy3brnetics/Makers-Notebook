<!--
  Voice conversation bar: shown while a conversation is on (it is also the
  microphone indicator the constitution requires). Listening / hearing /
  thinking / speaking, the live mic level, the last thing heard, who you are
  talking to, and a waiting change that needs a yes.
-->
<script lang="ts">
  import { onMount } from "svelte";
  import { conversation, startConversation } from "../../assistant/conversationdeps.svelte";
  import { voiceBus } from "../../assistant/voicebus.svelte";
  import { assistantVoice } from "../../assistant/voice.svelte";
  import { api } from "../../api";

  interface Props {
    /** Shown in the tooltip, e.g. "Ctrl+Alt+K". */
    shortcut?: string;
  }
  let { shortcut = "" }: Props = $props();

  const c = conversation;
  const LABEL = { off: "Off", listening: "Listening", hearing: "Hearing you", thinking: "Thinking", speaking: "Speaking" } as const;

  onMount(() => startConversation());

  // Mirror the voice bus so talking over Blade can stop it.
  $effect(() => {
    c.syncSpeaking(voiceBus.speaking || assistantVoice.mode === "speaking");
  });

  // Listening ripples on the avatar follow the conversation mic.
  $effect(() => {
    if (c.active) assistantVoice.micLevel = c.level;
  });

  const bars = $derived(Math.min(10, Math.round(Math.sqrt(c.level) * 22)));

  let answering = $state(false);
  // Keep the question up until the answer is delivered, so a failure can be retried.
  async function answer(ok: boolean) {
    const p = c.pending;
    if (!p || answering) return;
    answering = true;
    try {
      await api.mcpAnswerApproval(p.id, ok);
      if (c.pending?.id === p.id) c.pending = null;
      c.error = null;
    } catch (e) {
      c.error = `Could not send your answer: ${e instanceof Error ? e.message : String(e)}`;
    } finally {
      answering = false;
    }
  }
</script>

{#if c.phase !== "off" || c.error}
  <div class="convbar" class:on={c.active} role="status" aria-live="polite" aria-label="Voice conversation">
    <span class="dot {c.phase}" aria-hidden="true"></span>
    <span class="phase">{LABEL[c.phase]}</span>
    <span class="meter" aria-label="Microphone level" title="Microphone level">
      {#each Array(10) as _, i (i)}<i class:lit={i < bars}></i>{/each}
    </span>
    <span class="who" title="Who you are talking to. Say a name to switch, like 'hey Claude' or 'Blade'.">→ {c.target.label}</span>
    <span class="heard" title={c.lastTranscript}>{c.lastTranscript ? `“${c.lastTranscript}”` : "Say something, or 'goodbye' to stop."}</span>
    {#if c.pending}
      <span class="ask">{c.pending.summary}</span>
      <button class="primary" disabled={answering} onclick={() => answer(true)}>Yes, apply</button>
      <button disabled={answering} onclick={() => answer(false)}>No</button>
    {/if}
    {#if c.error}<span class="err">{c.error}</span>{/if}
    <button class="ghost" onclick={() => (c.active ? c.stop() : (c.error = null))} title={c.active ? `Stop the conversation${shortcut ? ` (${shortcut})` : ""}` : "Close"}>
      {c.active ? "Stop" : "✕"}
    </button>
  </div>
{/if}

<style>
  .convbar {
    position: fixed;
    left: 50%;
    bottom: 34px;
    transform: translateX(-50%);
    z-index: 900;
    display: flex;
    align-items: center;
    gap: 8px;
    max-width: min(920px, calc(100vw - 32px));
    padding: 6px 10px;
    border: 1px solid var(--border);
    border-radius: var(--radius, 6px);
    background: var(--bg-2, var(--bg));
    color: var(--fg);
    font-size: 12px;
    box-shadow: 0 4px 18px rgb(0 0 0 / 0.25);
  }
  .convbar.on {
    border-color: var(--amber);
  }
  .dot {
    width: 9px;
    height: 9px;
    border-radius: 50%;
    background: var(--fg-faint);
    flex: none;
  }
  .dot.listening {
    background: var(--amber);
  }
  .dot.hearing {
    background: var(--amber);
    box-shadow: 0 0 0 3px color-mix(in srgb, var(--amber) 35%, transparent);
  }
  .dot.thinking {
    background: var(--accent, var(--amber));
    animation: pulse 0.9s ease-in-out infinite alternate;
  }
  .dot.speaking {
    background: var(--ok, var(--amber));
  }
  @keyframes pulse {
    to {
      opacity: 0.35;
    }
  }
  @media (prefers-reduced-motion: reduce) {
    .dot.thinking {
      animation: none;
    }
  }
  .phase {
    min-width: 6.5em;
    font-weight: 600;
  }
  .meter {
    display: inline-flex;
    gap: 2px;
    align-items: flex-end;
    height: 12px;
  }
  .meter i {
    width: 3px;
    height: 12px;
    background: var(--border);
    border-radius: 1px;
  }
  .meter i.lit {
    background: var(--amber);
  }
  .who {
    color: var(--fg-dim);
    white-space: nowrap;
  }
  .heard {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-family: var(--mono);
    color: var(--fg-dim);
  }
  .ask {
    color: var(--amber);
    max-width: 22em;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .err {
    color: var(--red, var(--amber));
    max-width: 24em;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  @media (max-width: 640px) {
    .heard,
    .meter {
      display: none;
    }
  }
</style>
