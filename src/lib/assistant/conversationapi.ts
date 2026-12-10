// Typed wrappers for the voice conversation commands (src-tauri/src/voice_conv.rs).
// See docs/integration.md §30 and docs/assistant-voice-avatar.md.
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

export type OpenTarget =
  | { target: "file"; name: string }
  | { target: "circuit" | "plans" | "cad" | "chat" | "checks" | "terminal" | "assistant" };

export type VoiceIntent =
  | { intent: "go_to_line"; line: number }
  | { intent: "open"; open: OpenTarget }
  | {
      intent:
        | "next_error"
        | "previous_error"
        | "run_build"
        | "run_checks"
        | "stop"
        | "repeat"
        | "louder"
        | "quieter"
        | "slower"
        | "faster"
        | "yes"
        | "no"
        | "end_conversation";
    };

export type TurnKind =
  | { kind: "intent"; intent: VoiceIntent }
  | { kind: "edit"; verb: string }
  | { kind: "question" }
  | { kind: "chat" }
  | { kind: "switch_only" }
  | { kind: "empty" };

export interface ParsedTurn {
  /** Mention name the turn was addressed to (`blade` = the assistant itself). */
  target: string | null;
  text: string;
  kind: TurnKind;
}

export interface SpokenReply { spoken: string; cut: boolean }

export type SessionEvent =
  | { type: "level"; level: number; speech: boolean }
  | { type: "speech_start" }
  | { type: "barge_in"; onset_ms: number; at_ms: number }
  | { type: "transcribing"; start_ms: number; end_ms: number }
  | { type: "transcript"; text: string; start_ms: number; end_ms: number; stt_ms: number }
  | { type: "error"; message: string }
  | { type: "ended"; reason: string };

export interface WhisperBench { audio_ms: number; wall_ms: number; speed_x: number; at_unix: number; threads: number }
export interface WhisperModelInfo { kind: string; file: string; label: string; size: number; installed: boolean; selected: boolean; bench: WhisperBench | null }
export interface WhisperBuildInfo { tag: string; repo: string; download_human: string; missing_tools: string[]; installed: boolean; target: string }

export const convApi = {
  /** From the conversation key or button only (the mic opens on this press). */
  start: (pressId: number) => invoke<void>("voice_conv_start", { pressId }),
  stop: () => invoke<void>("voice_conv_stop"),
  speaking: (on: boolean) => invoke<void>("voice_conv_speaking", { on }),
  active: () => invoke<boolean>("voice_conv_active"),
  parse: (text: string, assistant: string, names: string[]) => invoke<ParsedTurn>("voice_turn_parse", { text, assistant, names }),
  spokenReply: (text: string, maxChars?: number) => invoke<SpokenReply>("voice_spoken_reply", { text, maxChars: maxChars ?? null }),
  turnBegin: () => invoke<void>("voice_turn_begin"),
  turnEnd: () => invoke<void>("voice_turn_end"),
  transcriptAppend: (threadId: string, modelRef: string | null, said: string, reply: string) =>
    invoke<void>("voice_transcript_append", { threadId, modelRef, said, reply }),
  whisperModels: () => invoke<WhisperModelInfo[]>("voice_whisper_models"),
  whisperSelect: (file: string) => invoke<void>("voice_whisper_select", { file }),
  whisperBench: (file: string) => invoke<WhisperBench>("voice_whisper_bench", { file }),
  whisperBuildInfo: () => invoke<WhisperBuildInfo>("voice_whisper_build_info"),
  whisperBuild: () => invoke<string>("voice_whisper_build"),
  onEvent: (cb: (e: SessionEvent) => void): Promise<UnlistenFn> => listen<SessionEvent>("voice://conv", (e) => cb(e.payload)),
  onBuild: (cb: (line: string) => void): Promise<UnlistenFn> => listen<{ line: string }>("voice://build", (e) => cb(e.payload.line)),
};
