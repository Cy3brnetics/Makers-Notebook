// Who is talking: one voice identity per agent kind and model tier, so the
// user can tell agents apart without looking. Blade keeps the assistant's own
// voice (settings.svelte.ts). Overrides live in localStorage:
//
//   mn.voice.agents   JSON  { [key]: Partial<AgentVoice> }   per-agent edits
//   mn.voice.bus      JSON  Partial<BusPolicy>              bus settings (voicequeue.ts)
//
// Every read and write is wrapped in try/catch; junk falls back to defaults.

import { DEFAULT_POLICY, AGENT_KINDS, type BusPolicy } from "./voicequeue";

export type AgentVoiceKey =
  | "blade"
  | "builtin_tiny"
  | "builtin_small"
  | "builtin_large"
  | "builtin_cloud"
  | "claude_code"
  | "antigravity"
  | "codex"
  | "run"
  | "flow"
  | "subagent";

/** `inherit` = use Blade's backend, voice, rate and pitch. */
export type VoiceBackend = "inherit" | "auto" | "espeak_ng" | "piper" | "kitten" | "noop";

export interface AgentVoice {
  key: AgentVoiceKey;
  label: string;
  backend: VoiceBackend;
  voice: string;
  rate: number;
  pitch: number;
}

export const AGENTS_KEY = "mn.voice.agents";
export const BUS_KEY = "mn.voice.bus";

export const VOICE_KEYS: AgentVoiceKey[] = ["blade", "builtin_tiny", "builtin_small", "builtin_large", "builtin_cloud", "claude_code", "antigravity", "codex", "run", "flow", "subagent"];

// espeak-ng ships with the app's base install, so every default works out of
// the box. Voice + variant + rate + pitch keep them apart.
export const DEFAULT_VOICES: Record<AgentVoiceKey, AgentVoice> = {
  blade: { key: "blade", label: "Blade", backend: "inherit", voice: "", rate: 1, pitch: 1 },
  builtin_tiny: { key: "builtin_tiny", label: "Tiny local model", backend: "espeak_ng", voice: "en-us+f4", rate: 1.15, pitch: 1.3 },
  builtin_small: { key: "builtin_small", label: "Small local model", backend: "espeak_ng", voice: "en-us+f2", rate: 1.05, pitch: 1.15 },
  builtin_large: { key: "builtin_large", label: "Large local model", backend: "espeak_ng", voice: "en-gb+m4", rate: 0.95, pitch: 0.9 },
  builtin_cloud: { key: "builtin_cloud", label: "Cloud model", backend: "espeak_ng", voice: "en-gb+f3", rate: 1, pitch: 1.05 },
  claude_code: { key: "claude_code", label: "Claude Code", backend: "espeak_ng", voice: "en-us+m3", rate: 1, pitch: 0.8 },
  antigravity: { key: "antigravity", label: "Antigravity", backend: "espeak_ng", voice: "en-gb-x-rp+f5", rate: 1.05, pitch: 1.2 },
  codex: { key: "codex", label: "Codex", backend: "espeak_ng", voice: "en-us+m7", rate: 1.1, pitch: 0.95 },
  run: { key: "run", label: "Runs", backend: "espeak_ng", voice: "en-gb-scotland+m2", rate: 1, pitch: 0.9 },
  flow: { key: "flow", label: "Flows", backend: "espeak_ng", voice: "en-029+f1", rate: 1, pitch: 1.1 },
  subagent: { key: "subagent", label: "Sub-agents", backend: "espeak_ng", voice: "en-us+m1", rate: 1.2, pitch: 1.1 },
};

export type ModelTier = "tiny" | "small" | "large" | "cloud";

const CLOUD_HINT = /(^|[/:@])(cloud|anthropic|claude|openai|gpt|gemini|google|mistral|groq|openrouter|deepseek-api|xai|grok)/i;

/** Tier of a built-in model ref (`model:engine/qwen3.5-2b`, `@local`, `anthropic/claude-haiku`, …). */
export function tierOf(ref: string): ModelTier {
  const r = ref.replace(/^model:/, "");
  if (/^@cloud\b/.test(r) || CLOUD_HINT.test(r)) return "cloud";
  if (/^@cluster\b/.test(r)) return "large";
  if (/^@(small|local)\b/.test(r)) return "small";
  const b = /(\d+(?:\.\d+)?)\s*b(?![a-z])/i.exec(r);
  if (b) {
    const n = Number(b[1]);
    return n <= 2.5 ? "tiny" : n <= 9 ? "small" : "large";
  }
  return "small";
}

/**
 * The voice key for an agent name as the bus receives it: an agent ref
 * (`claude-code:opus`, `antigravity:…`, `codex`, `model:…`), or one of the
 * bus prefixes `run:`, `flow:`, `subagent`, `blade`.
 */
export function agentKeyFor(agent: string): AgentVoiceKey {
  const a = agent.trim().toLowerCase();
  if (a === "" || a === "blade" || a === "assistant") return "blade";
  if (/^claude-code(:|$)|^claude_code/.test(a)) return "claude_code";
  if (/^antigravity(:|$)|^agy(:|$)/.test(a)) return "antigravity";
  if (/^codex(:|$)/.test(a)) return "codex";
  if (/^run(:|$)/.test(a)) return "run";
  if (/^flow(:|$)/.test(a)) return "flow";
  if (/^(subagent|sub-agent|delegate)(:|$)/.test(a)) return "subagent";
  if ((VOICE_KEYS as string[]).includes(a)) return a as AgentVoiceKey;
  return `builtin_${tierOf(a)}` as AgentVoiceKey;
}

const VOICE_ID = /^[A-Za-z0-9._+-]{0,64}$/;
const BACKENDS: VoiceBackend[] = ["inherit", "auto", "espeak_ng", "piper", "kitten", "noop"];
const clamp = (v: unknown, lo: number, hi: number, d: number) => (typeof v === "number" && Number.isFinite(v) ? Math.min(hi, Math.max(lo, v)) : d);

function readJson(key: string): unknown {
  try {
    const raw = globalThis.localStorage?.getItem(key);
    return raw ? JSON.parse(raw) : null;
  } catch {
    return null;
  }
}

function writeJson(key: string, v: unknown): void {
  try {
    globalThis.localStorage?.setItem(key, JSON.stringify(v));
  } catch {
    /* storage unavailable: keep the in-memory value */
  }
}

/** Validate one stored override on top of the default. */
export function mergeVoice(d: AgentVoice, o: unknown): AgentVoice {
  if (!o || typeof o !== "object") return { ...d };
  const x = o as Record<string, unknown>;
  const voice = typeof x.voice === "string" && VOICE_ID.test(x.voice) && !x.voice.startsWith("-") ? x.voice : d.voice;
  return {
    key: d.key,
    label: d.label,
    backend: BACKENDS.includes(x.backend as VoiceBackend) ? (x.backend as VoiceBackend) : d.backend,
    voice,
    rate: clamp(x.rate, 0.5, 2, d.rate),
    pitch: clamp(x.pitch, 0.5, 1.5, d.pitch),
  };
}

export function loadAgentVoices(): Record<AgentVoiceKey, AgentVoice> {
  const stored = readJson(AGENTS_KEY);
  const o = stored && typeof stored === "object" ? (stored as Record<string, unknown>) : {};
  const out = {} as Record<AgentVoiceKey, AgentVoice>;
  for (const k of VOICE_KEYS) out[k] = mergeVoice(DEFAULT_VOICES[k], o[k]);
  return out;
}

export function voiceFor(agent: string): AgentVoice {
  return loadAgentVoices()[agentKeyFor(agent)];
}

/** Save one agent's voice (only the fields that differ from the default are kept). */
export function saveAgentVoice(key: AgentVoiceKey, patch: Partial<Omit<AgentVoice, "key" | "label">>): AgentVoice {
  const stored = (readJson(AGENTS_KEY) as Record<string, unknown> | null) ?? {};
  const next = mergeVoice(DEFAULT_VOICES[key], { ...(stored[key] as object), ...patch });
  const d = DEFAULT_VOICES[key];
  const diff: Partial<AgentVoice> = {};
  if (next.backend !== d.backend) diff.backend = next.backend;
  if (next.voice !== d.voice) diff.voice = next.voice;
  if (next.rate !== d.rate) diff.rate = next.rate;
  if (next.pitch !== d.pitch) diff.pitch = next.pitch;
  stored[key] = diff;
  writeJson(AGENTS_KEY, stored);
  return next;
}

export function resetAgentVoice(key: AgentVoiceKey): AgentVoice {
  const stored = (readJson(AGENTS_KEY) as Record<string, unknown> | null) ?? {};
  delete stored[key];
  writeJson(AGENTS_KEY, stored);
  return { ...DEFAULT_VOICES[key] };
}

const HHMM = /^([01]?\d|2[0-3]):[0-5]\d$/;

/** Bus settings (everything but `muted`, which is the assistant's mute switch). */
export function loadBusPolicy(): BusPolicy {
  const raw = readJson(BUS_KEY);
  const x = raw && typeof raw === "object" ? (raw as Record<string, unknown>) : {};
  const d = DEFAULT_POLICY;
  const q = x.quietHours && typeof x.quietHours === "object" ? (x.quietHours as Record<string, unknown>) : {};
  const strs = (v: unknown, allowed?: readonly string[]) => (Array.isArray(v) ? v.filter((s): s is string => typeof s === "string" && (!allowed || allowed.includes(s))) : null);
  return {
    muted: false,
    mutedAgents: strs(x.mutedAgents, VOICE_KEYS) ?? [...d.mutedAgents],
    agentsSpeak: typeof x.agentsSpeak === "boolean" ? x.agentsSpeak : d.agentsSpeak,
    agentKinds: strs(x.agentKinds, AGENT_KINDS) ?? [...d.agentKinds],
    quietHours: {
      enabled: typeof q.enabled === "boolean" ? q.enabled : d.quietHours.enabled,
      start: typeof q.start === "string" && HHMM.test(q.start) ? q.start : d.quietHours.start,
      end: typeof q.end === "string" && HHMM.test(q.end) ? q.end : d.quietHours.end,
      allowAlerts: typeof q.allowAlerts === "boolean" ? q.allowAlerts : d.quietHours.allowAlerts,
    },
    maxChars: Math.round(clamp(x.maxChars, 60, 1200, d.maxChars)),
    readMode: x.readMode === "summary" ? "summary" : "whole",
    maxQueue: Math.round(clamp(x.maxQueue, 1, 32, d.maxQueue)),
    ducking: typeof x.ducking === "boolean" ? x.ducking : d.ducking,
  };
}

export function saveBusPolicy(p: Partial<BusPolicy>): BusPolicy {
  const cur = loadBusPolicy();
  const next = { ...cur, ...p, quietHours: { ...cur.quietHours, ...(p.quietHours ?? {}) } };
  const { muted: _m, ...keep } = next;
  writeJson(BUS_KEY, keep);
  return loadBusPolicy();
}
