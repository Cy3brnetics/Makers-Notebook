// AI chat state (Svelte 5 runes). Nothing here is required by the rest of the
// app: with no provider configured the chat column shows a setup hint.
import { aiApi, type AiPreview, type AiStatus, type Attribution, type ChatEvent, type ContextLabel, type ItemRequest, type StoredMessage, type ThreadList } from "./aiapi";
import { record as recordLatency } from "./latency";
import { api, type FileDiff } from "./api";
import { app, errorText, openSingleton, toast } from "./state.svelte";
import { currentFocus, openFiles } from "./editorfocus";
import { assistantVoice } from "./assistant/voice.svelte";
import { speakChatReply } from "./assistant/agentspeech";

export interface Chip {
  id: number;
  kind: "file" | "selection" | "git-diff" | "serial-log";
  label: string;
  items: ItemRequest[];
}

export interface LiveMessage extends Partial<StoredMessage> {
  id: string;
  role: "user" | "assistant";
  text: string;
  streaming?: boolean;
  tool?: string[];
  provider?: string;
  /** Answered by deterministic hard logic (T0): no model, no tokens. */
  hard?: { rule: string; question: string };
  /** The id of the agent run that answers this turn (Claude Code, Antigravity, Codex). */
  agentRun?: string;
  /** The guard replaced the streamed text with its cleaned version. */
  cleaned?: boolean;
}

/** An agent from the picker or a `model:` ref: the chat sends it as the model reference. */
export function isAgentRef(ref: string): boolean {
  return /^(claude-code|claude|antigravity|agy|codex)(:|$)/.test(ref) || ref.startsWith("model:");
}

/** The agent run behind a stored reply (`attribution.credential` = `agent-run:<id>`). */
export function agentRunOf(m: { attribution?: { credential: string } | null }): string | null {
  const c = m.attribution?.credential ?? "";
  return c.startsWith("agent-run:") ? c.slice("agent-run:".length) : null;
}

export const ai = $state({
  status: null as AiStatus | null,
  threads: null as ThreadList | null,
  threadId: "",
  modelRef: "",
  mode: "edit" as "edit" | "read_only",
  unrestricted: false,
  messages: [] as LiveMessage[],
  chips: [] as Chip[],
  blocked: [] as string[],
  preview: null as AiPreview | null,
  previewError: null as string | null,
  busy: false,
  error: null as string | null,
  /** Prompt draft kept here so "Ask AI" can prefill it. */
  draft: "",
});

let chipId = 1;

// Hard-logic exchanges are local to this session; they are merged back in by
// time when a thread is reloaded from the backend.
const hardLog = new Map<string, LiveMessage[]>();

function withHard(threadId: string, stored: LiveMessage[]): LiveMessage[] {
  const extra = hardLog.get(threadId) ?? [];
  if (!extra.length) return stored;
  return [...stored, ...extra].sort((a, b) => (a.ts_ms ?? 0) - (b.ts_ms ?? 0));
}

export async function refreshStatus(): Promise<void> {
  try {
    ai.status = await aiApi.status();
    const usable = ai.status.models.filter((m) => m.usable);
    if (!ai.status.configured) {
      // Preserve an external agent CLI choice when no pool model is configured.
      if (!isAgentRef(ai.modelRef)) {
        ai.modelRef = "";
      }
    } else if (!ai.modelRef || (!isAgentRef(ai.modelRef) && ![...usable.map((m) => m.id), ...ai.status.aliases].includes(ai.modelRef))) {
      ai.modelRef = ai.status.privacy.default_model ?? usable[0]?.id ?? ai.status.aliases[0] ?? "";
    }
  } catch {
    ai.status = null;
  }
}

export async function refreshThreads(): Promise<void> {
  try {
    ai.threads = await aiApi.threads();
  } catch {
    ai.threads = null;
  }
}

export function newThread(): void {
  ai.threadId = "";
  ai.messages = [];
  ai.error = null;
}

export async function selectThread(id: string): Promise<void> {
  const t = await aiApi.thread(id);
  if (!t) return;
  ai.threadId = t.id;
  ai.messages = withHard(t.id, t.messages.map((m) => ({ ...m })));
  if (t.model_ref) ai.modelRef = t.model_ref;
  ai.error = null;
}

export async function deleteThread(id: string): Promise<void> {
  await aiApi.threadDelete(id);
  if (ai.threadId === id) newThread();
  await refreshThreads();
}

// ------------------------------------------------------------------ chips

function addChip(c: Omit<Chip, "id">): void {
  ai.chips.push({ ...c, id: chipId++ });
  ai.blocked = [];
  void refreshPreview();
}

export function removeChip(id: number): void {
  ai.chips = ai.chips.filter((c) => c.id !== id);
  ai.blocked = [];
  void refreshPreview();
}

export function addFileChip(path: string): void {
  if (ai.chips.some((c) => c.kind === "file" && c.label === `@${path}`)) return;
  addChip({ kind: "file", label: `@${path}`, items: [{ kind: "file", path }] });
}

export function addSelectionChip(path: string, text: string, startLine: number): void {
  const lines = text.split("\n").length;
  addChip({
    kind: "selection",
    label: `@selection ${path.split("/").pop()}:${startLine}-${startLine + lines - 1}`,
    items: [{ kind: "selection", path, content: text, cursor_line: startLine }],
  });
}

export function unifiedText(f: FileDiff): string {
  return f.hunks.map((h) => `${h.header}\n${h.lines.map((l) => (l.kind === "add" ? "+" : l.kind === "remove" ? "-" : " ") + l.text).join("\n")}`).join("\n");
}

export async function addGitDiffChip(): Promise<void> {
  try {
    const diffs = (await api.vcsDiff("", null, false)).filter((d) => !d.binary && d.hunks.length);
    if (!diffs.length) return toast("No uncommitted changes to attach.", "info");
    // One item per file so the path policy applies to each (a diff of .env is refused).
    addChip({ kind: "git-diff", label: `@git-diff (${diffs.length} file${diffs.length > 1 ? "s" : ""})`, items: diffs.map((d) => ({ kind: "diff" as const, path: d.path, content: `diff ${d.path}\n${unifiedText(d)}` })) });
  } catch (e) {
    toast(errorText(e), "error");
  }
}

export async function addSerialLogChip(lines = 200): Promise<void> {
  try {
    const text = await aiApi.serialTail(lines);
    if (!text.trim()) return toast("The serial monitor has no lines yet.", "info");
    addChip({ kind: "serial-log", label: `@serial-log (${text.split("\n").length} lines)`, items: [{ kind: "serial_log", content: text }] });
  } catch (e) {
    toast(errorText(e), "error");
  }
}

/** "Ask AI" from the editor: attach the selection (or whole file) and open the chat. */
export function askAi(path: string, text: string, startLine: number, whole: boolean): void {
  openSingleton("chat");
  if (whole) addFileChip(path);
  else addSelectionChip(path, text, startLine);
}

// ---------------------------------------------------------------- preview

let previewSeq = 0;
let previewTimer: ReturnType<typeof setTimeout> | undefined;

export function allItems(): ItemRequest[] {
  return ai.chips.flatMap((c) => $state.snapshot(c.items) as ItemRequest[]);
}

/** Re-run the Payload Inspector (debounced). Pure preview: nothing is sent. */
export function refreshPreview(): Promise<void> {
  clearTimeout(previewTimer);
  return new Promise((resolve) => {
    previewTimer = setTimeout(async () => {
      const seq = ++previewSeq;
      try {
        const p = await aiApi.preview(allItems(), $state.snapshot(ai.blocked), ai.modelRef || null, ai.threadId || null);
        if (seq === previewSeq) {
          ai.preview = p;
          ai.previewError = null;
        }
      } catch (e) {
        if (seq === previewSeq) ai.previewError = errorText(e);
      }
      resolve();
    }, 120);
  });
}

export function blockItem(id: string): void {
  if (!ai.blocked.includes(id)) ai.blocked.push(id);
  void refreshPreview();
}

export function unblockAll(): void {
  ai.blocked = [];
  void refreshPreview();
}

// ------------------------------------------------------------------- send

/**
 * Send a message. Unless `force` is set, a message with no context chips is
 * first offered to the hard-logic gate (T0): a clear calculator question is
 * answered locally with zero tokens and nothing is sent to any model.
 */
export async function send(text: string, force = false): Promise<void> {
  if (ai.busy || !text.trim() || !ai.modelRef) return;
  ai.error = null;
  if (!ai.threadId) ai.threadId = `t-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 6)}`;
  const tid = ai.threadId;
  if (!force && !ai.chips.length) {
    const hit = await aiApi.hardLogic(text).catch(() => null);
    if (hit) {
      const now = Date.now();
      const pair: LiveMessage[] = [
        { id: `hu-${now}`, role: "user", text, ts_ms: now, context: [] },
        { id: `ha-${now}`, role: "assistant", text: hit.text, ts_ms: now + 1, hard: { rule: hit.rule, question: text } },
      ];
      hardLog.set(tid, [...(hardLog.get(tid) ?? []), ...pair]);
      ai.messages.push(...pair);
      return;
    }
  }
  const context: ContextLabel[] = [];
  ai.messages.push({ id: `u-${Date.now()}`, role: "user", text, context });
  const live: LiveMessage = { id: `a-${Date.now()}`, role: "assistant", text: "", streaming: true, notices: [], tool: [] };
  ai.messages.push(live);
  const liveRef = ai.messages[ai.messages.length - 1];
  ai.busy = true;
  const onEvent = (e: ChatEvent): void => {
    switch (e.type) {
      case "accepted":
        context.push(...e.context);
        (liveRef.notices ??= []).push(...e.notices);
        break;
      case "started":
        liveRef.provider = `${e.provider} / ${e.model}`;
        break;
      case "text":
        liveRef.text += e.delta;
        break;
      case "tool":
        liveRef.tool = [...(liveRef.tool ?? []), `${e.name}: ${e.status}${e.detail ? ` ${e.detail}` : ""}`];
        break;
      case "failover":
        (liveRef.notices ??= []).push(`Failover: ${e.from} to ${e.to} (${e.reason})`);
        break;
      case "done": {
        const a = e.attribution as Attribution;
        liveRef.attribution = a;
        recordLatency({ kind: "chat", model: `${a.provider}/${a.model}`, ttft: a.ttft_ms, tps: a.tokens_per_sec });
        break;
      }
      case "cancelled":
        liveRef.cancelled = true;
        break;
      case "error":
        liveRef.error = e.message;
        break;
      case "guard":
        // The cleaned reply replaces what was streamed; notices are shown under it.
        if (typeof e.text === "string") {
          liveRef.text = e.text;
          liveRef.cleaned = true;
        }
        (liveRef.notices ??= []).push(...(e.notices ?? []));
        break;
      case "agent":
        liveRef.agentRun = e.run_id;
        liveRef.provider = e.agent;
        if (e.note) (liveRef.notices ??= []).push(e.note);
        (liveRef.notices ??= []).push(...e.warnings);
        break;
    }
  };
  assistantVoice.dispatch({ type: "think" });
  const mode = ai.mode;
  const unrestricted = ai.unrestricted;
  ai.unrestricted = false;
  try {
    await aiApi.send(tid, ai.modelRef, [{ role: "user", text }], allItems(), $state.snapshot(ai.blocked), onEvent, {
      focus: currentFocus(),
      open_files: openFiles(),
      mode,
      unrestricted,
    });
  } catch (e) {
    // Refused before anything was sent: show the reason, restore the draft.
    ai.error = errorText(e);
    ai.messages.splice(-2, 2); // drop the optimistic user and reply bubbles
    ai.draft = text;
    ai.busy = false;
    assistantVoice.dispatch({ type: "done" });
    return;
  }
  assistantVoice.dispatch({ type: "done" });
  // Spoken through the voice bus, in the model's voice, only when "Replies" is ticked (and not muted).
  // Agent turns are spoken by their own agents://done line instead.
  if (liveRef.text && !liveRef.error && !liveRef.cancelled) {
    assistantVoice.lastLine = liveRef.text.trim();
    if (!liveRef.agentRun) void speakChatReply(ai.modelRef, liveRef.text, liveRef.id);
  }
  liveRef.streaming = false;
  ai.busy = false;
  ai.chips = [];
  ai.blocked = [];
  ai.preview = null;
  await selectThread(tid).catch(() => undefined);
  await Promise.all([refreshThreads(), refreshStatus()]);
}

export async function cancel(): Promise<void> {
  if (ai.threadId) await aiApi.cancel(ai.threadId).catch(() => undefined);
}

export function openChat(): void {
  if (app.project) openSingleton("chat");
}
