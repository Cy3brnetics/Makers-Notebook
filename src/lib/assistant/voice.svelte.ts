// The assistant's voice at runtime: one shared avatar state (mode, last
// line, task, mic level) and `say()`, which synthesises through mn-voice,
// plays the WAV from a blob and exposes the amplitude envelope so the
// avatars pulse in sync. Integration: call `assistantVoice.say(text, kind)`
// for replies/briefings/alerts and `assistantVoice.dispatch(...)` for
// thinking/listening/stand-down.

import { ALERT_MS, INITIAL, envelopeAt, nextState, syntheticEnvelope, type AvatarEvent, type AvatarState } from "./avatar";
import { assistantSettings, type AssistantSettings, type SpeakKind } from "./settings.svelte";
import { isPolicyRefusal, purposeFor, voiceApi, wavBlob, type SpeakPurpose, type SpeakResult } from "./voiceapi";

/** The bits of HTMLAudioElement playback uses (fakeable in tests). */
export interface AudioLike {
  currentTime: number;
  play(): Promise<void>;
  pause(): void;
  onended: (() => void) | null;
  onerror: (() => void) | null;
}

export interface VoiceDeps {
  api: Pick<typeof voiceApi, "speak">;
  settings: AssistantSettings;
  makeAudio: (src: Blob) => { audio: AudioLike; revoke: () => void } | null;
  now: () => number;
}

const browserAudio = (blob: Blob) => {
  if (typeof Audio === "undefined" || typeof URL === "undefined") return null;
  const url = URL.createObjectURL(blob);
  const audio = new Audio(url) as unknown as AudioLike;
  return { audio, revoke: () => URL.revokeObjectURL(url) };
};

interface Playback {
  envelope: number[];
  frameMs: number;
  startedAt: number;
  durationMs: number;
  audio: AudioLike | null;
}

export class AssistantVoice {
  state = $state<AvatarState>(INITIAL);
  lastLine = $state("");
  task = $state<string | null>(null);
  micLevel = $state(0);
  error = $state<string | null>(null);

  private playback: Playback | null = null;
  private alertTimer: ReturnType<typeof setTimeout> | null = null;
  private endTimer: ReturnType<typeof setTimeout> | null = null;
  private stopCurrent: (() => void) | null = null;
  private seq = 0;
  private deps: VoiceDeps;

  constructor(deps: Partial<VoiceDeps> = {}) {
    this.deps = {
      api: voiceApi,
      settings: assistantSettings,
      makeAudio: browserAudio,
      now: () => (typeof performance !== "undefined" ? performance.now() : Date.now()),
      ...deps,
    };
  }

  get mode() {
    return this.state.mode;
  }

  dispatch(e: AvatarEvent): void {
    this.state = nextState(this.state, e);
    if (e.type === "alert") {
      if (this.alertTimer) clearTimeout(this.alertTimer);
      this.alertTimer = setTimeout(() => {
        this.alertTimer = null;
        this.state = nextState(this.state, { type: "alert_end" });
      }, ALERT_MS);
    }
  }

  /** Current speech level 0..1 for the avatars (call from a draw loop). */
  level(now = this.deps.now()): number {
    const p = this.playback;
    if (!p) return 0;
    const ms = p.audio ? p.audio.currentTime * 1000 : now - p.startedAt;
    return envelopeAt(p.envelope, p.frameMs, ms);
  }

  /** Speak a line if settings allow it for `kind`; always records it as the last line. */
  async say(text: string, kind: SpeakKind = "replies"): Promise<void> {
    const t = text.trim();
    if (!t) return;
    this.lastLine = t;
    if (kind === "alerts") this.dispatch({ type: "alert" });
    const s = this.deps.settings;
    if (!s.shouldSpeak(kind)) return;
    await this.speakNow(t, purposeFor(kind));
  }

  /** Speak regardless of the per-kind switches (Test voice, Read aloud);
   *  still honours mute and the backend's speech policy for `purpose`. */
  async speakNow(text: string, purpose: SpeakPurpose = "test"): Promise<void> {
    const s = this.deps.settings;
    if (s.prefs.muted) return;
    this.stop();
    const my = ++this.seq;
    const p = s.prefs;
    let r: SpeakResult | null = null;
    try {
      r = await this.deps.api.speak(text, { backend: p.backend === "auto" ? null : p.backend, voice: p.voice || null, rate: p.rate, pitch: p.pitch, purpose });
      this.error = r?.cloud_refused ?? null;
    } catch (e) {
      // Kept silent on purpose (spoken replies off, quiet hours): no fallback voice.
      if (isPolicyRefusal(e)) {
        this.error = null;
        return;
      }
      this.error = String(e);
    }
    if (my !== this.seq) return; // superseded
    if (r) {
      this.lastLine = r.spoken || text;
      this.play(r.envelope, r.frame_ms, r.duration_ms, wavBlob(r.wav_b64));
    } else {
      this.browserFallback(text);
    }
  }

  private play(envelope: number[], frameMs: number, durationMs: number, blob: Blob | null): void {
    const made = blob ? this.deps.makeAudio(blob) : null;
    const audio = made?.audio ?? null;
    this.playback = { envelope, frameMs, startedAt: this.deps.now(), durationMs, audio };
    this.dispatch({ type: "speak" });
    const finish = () => {
      if (this.stopCurrent !== finish) return;
      this.stopCurrent = null;
      if (this.endTimer) clearTimeout(this.endTimer);
      this.endTimer = null;
      audio?.pause();
      made?.revoke();
      this.playback = null;
      if (this.state.mode === "speaking") this.dispatch({ type: "done" });
    };
    this.stopCurrent = finish;
    if (audio) {
      audio.onended = finish;
      audio.onerror = finish;
      audio.play().catch(finish);
    }
    // Safety net (and the only end signal without audio).
    this.endTimer = setTimeout(finish, durationMs + 400);
  }

  private browserFallback(text: string): void {
    const p = this.deps.settings.prefs;
    const env = syntheticEnvelope(text, 20, p.rate);
    const synth = (globalThis as { speechSynthesis?: SpeechSynthesis }).speechSynthesis;
    if (synth && typeof SpeechSynthesisUtterance !== "undefined") {
      const u = new SpeechSynthesisUtterance(text);
      u.rate = p.rate;
      u.pitch = p.pitch;
      synth.cancel();
      synth.speak(u);
    }
    this.play(env, 20, env.length * 20, null);
  }

  stop(): void {
    this.seq++;
    this.stopCurrent?.();
    (globalThis as { speechSynthesis?: SpeechSynthesis }).speechSynthesis?.cancel();
  }
}

export const assistantVoice = new AssistantVoice();
