// Phase 8f state: the Co-Creation switch, ghost-text models and the AI sandbox.
//
// The switch itself is stored by the backend (per user, app data dir) because
// the backend enforces it. Model picks are per user in localStorage: with no
// autocomplete model picked, ghost text never runs.
import { aiApi, type SandboxEntry } from "./aiapi";
import { record as recordLatency } from "./latency";
import { ai } from "./ai.svelte";
import type { GhostOptions } from "./ghostcore";
import { errorText, toast } from "./state.svelte";

const KEY = "mn.ai.assist.v1";

interface Saved {
  autocompleteModel: string;
  deepModel: string;
  commitModel: string;
  sandbox: boolean;
}

function load(): Saved {
  const d: Saved = { autocompleteModel: "", deepModel: "", commitModel: "", sandbox: false };
  try {
    const raw = JSON.parse(globalThis.localStorage?.getItem(KEY) ?? "{}") as Partial<Saved>;
    return {
      autocompleteModel: typeof raw.autocompleteModel === "string" ? raw.autocompleteModel : "",
      deepModel: typeof raw.deepModel === "string" ? raw.deepModel : "",
      commitModel: typeof raw.commitModel === "string" ? raw.commitModel : "",
      sandbox: raw.sandbox === true,
    };
  } catch {
    return d;
  }
}

export const assist = $state({
  /** Background AI allowed. False = standby: no ghost-text timers, requests or tokens. */
  cocreation: true,
  ...load(),
  /** Last ghost-text round trip, for the status bar tooltip. */
  last: null as null | { ms: number; ttft: number | null; model: string; class: string; deep: boolean },
  lastError: null as string | null,
  staged: [] as SandboxEntry[],
});

function persist(): void {
  const s: Saved = { autocompleteModel: assist.autocompleteModel, deepModel: assist.deepModel, commitModel: assist.commitModel, sandbox: assist.sandbox };
  try {
    globalThis.localStorage?.setItem(KEY, JSON.stringify(s));
  } catch {
    // storage unavailable: the picks last for this session only
  }
}

export function setAssist(patch: Partial<Saved>): void {
  Object.assign(assist, patch);
  persist();
  if (!assist.autocompleteModel) void aiApi.completeCancel().catch(() => undefined);
}

export async function initAssist(): Promise<void> {
  try {
    assist.cocreation = await aiApi.cocreationGet();
  } catch {
    assist.cocreation = true;
  }
  await refreshSandbox();
}

export async function setCocreation(on: boolean): Promise<void> {
  try {
    // The backend cancels background requests in flight when this goes off.
    assist.cocreation = await aiApi.cocreationSet(on);
    toast(on ? "Co-creation on: ghost text may run." : "Co-creation in standby: no background AI requests.", "info", 2500);
  } catch (e) {
    toast(errorText(e), "error");
  }
}

export const toggleCocreation = (): Promise<void> => setCocreation(!assist.cocreation);

/** Model refs that let a role pick the model (Settings › Agents › Roles). */
export const AUTOCOMPLETE_ROLE = "role:autocomplete";
export const QUICK_ROLE = "role:quick";

/** Models offered for ghost text: tagged `autocomplete` first, then the other usable ones. */
export function autocompleteChoices(): string[] {
  const usable = (ai.status?.models ?? []).filter((m) => m.usable);
  return [...usable.filter((m) => m.autocomplete), ...usable.filter((m) => !m.autocomplete)].map((m) => m.id);
}

/** Status-bar pill and Ctrl+Shift+M: off, then each model in turn. */
export function cycleAutocomplete(): void {
  const choices = ["", AUTOCOMPLETE_ROLE, ...autocompleteChoices()];
  if (choices.length === 1) return toast("No usable model yet. Add a provider under Settings > AI.", "info");
  const next = choices[(choices.indexOf(assist.autocompleteModel) + 1) % choices.length];
  setAssist({ autocompleteModel: next });
  assist.last = null;
  assist.lastError = null;
  toast(next ? `Ghost text: ${next === AUTOCOMPLETE_ROLE ? "Autocomplete role" : next}` : "Ghost text off", "info", 2000);
}

export function ghostActive(): boolean {
  return assist.cocreation && !!assist.autocompleteModel && !!ai.status?.configured;
}

// A file the privacy firewall refused once is not asked about again this session.
const refused = new Set<string>();

/** Editor wiring for one file. */
export function ghostOptions(path: string): GhostOptions {
  return {
    enabled: () => ghostActive() && !refused.has(path),
    deepEnabled: () => !!assist.deepModel && assist.deepModel !== assist.autocompleteModel,
    cancel: () => void aiApi.completeCancel().catch(() => undefined),
    request: async (ctx, deep) => {
      const model = deep ? assist.deepModel : assist.autocompleteModel;
      const t0 = performance.now();
      try {
        const r = await aiApi.complete(path, ctx.prefix, ctx.suffix, model, deep);
        if (!r) return null;
        assist.last = { ms: Math.round(performance.now() - t0), ttft: r.attribution.ttft_ms, model: `${r.attribution.provider}/${r.attribution.model}`, class: r.attribution.class, deep };
        recordLatency({ kind: "ghost", model: assist.last.model, ttft: r.attribution.ttft_ms ?? assist.last.ms, tps: r.attribution.tokens_per_sec });
        assist.lastError = null;
        return r.text;
      } catch (e) {
        const msg = errorText(e);
        assist.lastError = msg;
        if (/privacy|protected|encrypted|must stay local|not allowed|denied/i.test(msg)) refused.add(path);
        return null;
      }
    },
  };
}

// ---------------------------------------------------------------- sandbox

export async function refreshSandbox(): Promise<void> {
  try {
    assist.staged = await aiApi.sandboxList();
  } catch {
    assist.staged = [];
  }
}

export async function discardSandbox(): Promise<void> {
  try {
    const n = await aiApi.sandboxDiscard();
    toast(`Discarded ${n} staged file${n === 1 ? "" : "s"}.`, "info");
  } catch (e) {
    toast(errorText(e), "error");
  }
  await refreshSandbox();
}
