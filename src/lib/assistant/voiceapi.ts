// Typed wrappers for the assistant voice commands (crates/mn-voice, wired in
// src-tauri by the lead). Command names and payloads are listed in
// docs/assistant-voice-avatar.md; keep the two in step.
import { invoke } from "@tauri-apps/api/core";

export type BackendKind = "espeak_ng" | "piper" | "noop" | "whisper_cpp" | "kitten" | "cloud";

export interface BackendInfo { kind: BackendKind; available: boolean; program: string | null; detail: string }
export interface VoiceInfo { id: string; name: string; language: string }
export interface SttStatus { recorder: "pw_record" | "arecord" | null; whisper: BackendInfo; ready: boolean }
export interface VoiceStatus { backends: BackendInfo[]; stt: SttStatus; cache_bytes: number }

export interface SpeakResult {
  spoken: string;
  /** RMS per frame, 0..1. */
  envelope: number[];
  frame_ms: number;
  duration_ms: number;
  sample_rate: number;
  cached: boolean;
  /** The WAV file, base64. */
  wav_b64: string;
  /** Set when the cloud voice was asked for but not used (spoken locally instead). */
  cloud_refused?: string | null;
}

export type DownloadKind = "piper" | "whisper_tiny_en_q5" | "whisper_base_en_q5";
export interface Artifact { name: string; url: string; size: number; digest: { kind: "sha256" | "git_blob_sha1"; hex: string } }
export interface DownloadPlan { id: string; title: string; items: Artifact[]; total_bytes: number; total_human: string; note: string }
export interface DownloadProgress { plan: string; name: string; done: number; total: number }
export interface PttResult { transcript: string; duration_ms: number }

/** What a line is for; the backend checks it against the assistant's speech policy. */
export type SpeakPurpose = "replies" | "alerts" | "briefings" | "conversation" | "test";
export interface SpeakArgs { backend?: BackendKind | null; voice?: string | null; rate?: number; pitch?: number; purpose?: SpeakPurpose | null }

export const voiceApi = {
  status: () => invoke<VoiceStatus>("voice_status"),
  voices: (backend: BackendKind | null = null) => invoke<VoiceInfo[]>("voice_voices", { backend }),
  speak: (text: string, a: SpeakArgs = {}) =>
    invoke<SpeakResult>("voice_speak", { text, backend: a.backend ?? null, voice: a.voice ?? null, rate: a.rate ?? 1, pitch: a.pitch ?? 1, purpose: a.purpose ?? null }),
  downloadPlan: (kind: DownloadKind) => invoke<DownloadPlan>("voice_download_plan", { kind }),
  /** Runs the plan; progress arrives as `voice://download` events. */
  download: (kind: DownloadKind) => invoke<void>("voice_download", { kind }),
  cacheClear: () => invoke<void>("voice_cache_clear"),
  /** Call from the talk button's pointerdown only. */
  pttStart: (pressId: number) => invoke<void>("voice_ptt_start", { pressId }),
  pttLevel: () => invoke<number>("voice_ptt_level"),
  pttStop: () => invoke<PttResult>("voice_ptt_stop"),
  pttCancel: () => invoke<void>("voice_ptt_cancel"),
};

/** The speech-policy purpose for a voice-bus line kind. Agent news
 *  (finished, blocked, question, approval) counts as an alert. */
export function purposeFor(kind: string | null | undefined): SpeakPurpose {
  switch (kind) {
    case "replies":
    case "alerts":
    case "briefings":
    case "conversation":
    case "test":
      return kind;
    case "finished":
    case "blocked":
    case "question":
    case "approval":
      return "alerts";
    default:
      return "replies";
  }
}

/** The backend refused a line by the assistant's speech policy (spoken
 *  replies off, quiet hours): stay silent, no browser fallback. */
export function isPolicyRefusal(e: unknown): boolean {
  return String(e).includes("speaking is not allowed");
}

export function base64ToBytes(b64: string): Uint8Array {
  const bin = atob(b64);
  const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
  return out;
}

export function wavBlob(b64: string): Blob {
  return new Blob([base64ToBytes(b64) as BlobPart], { type: "audio/wav" });
}

/** "Piper TTS (natural)" etc. for the voice picker. */
export function backendLabel(k: BackendKind): string {
  return { piper: "Piper (natural)", espeak_ng: "eSpeak NG", noop: "Silent", whisper_cpp: "whisper.cpp", kitten: "Kitten TTS", cloud: "Cloud voice" }[k];
}
