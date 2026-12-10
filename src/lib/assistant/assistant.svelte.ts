// The assistant at runtime: status for the status-bar chip, the suggestions
// inbox, briefings, and the UI activity signal (throttled). Suggestions arrive
// as `assistant://suggestion`; scheduled briefings as `assistant://briefing`.
import { listen } from "@tauri-apps/api/event";
import { assistantApi, type BriefingView, type Delivery, type StatusView, type Suggestion } from "./assistantapi";
import { assistantVoice } from "./voice.svelte";
import { speak } from "./voicebus.svelte";
import { assistantSettings } from "./settings.svelte";
import { toast } from "../state.svelte";

export const assistant = $state({
  status: null as StatusView | null,
  inbox: [] as Suggestion[],
  briefing: null as BriefingView | null,
  /** Set when a briefing arrived that has not been opened. */
  briefingUnread: false,
  /** Bumped when memories wait for the user's OK (ask now, or the end-of-day review). */
  memoryTick: 0,
});

export async function refreshAssistant(): Promise<void> {
  try {
    assistant.status = await assistantApi.status();
    assistant.inbox = await assistantApi.inbox();
    // The backend's name is the one the persona uses; keep the voice panel in step.
    if (assistant.status.name && assistantSettings.prefs.name !== assistant.status.name) assistantSettings.set("name", assistant.status.name);
    const down = assistantVoice.mode === "stood_down" || assistantVoice.state.prev === "stood_down";
    if (assistant.status.autonomy === "advise" && !down) assistantVoice.dispatch({ type: "stand_down" });
  } catch {
    assistant.status = null;
  }
}

/** Put a delivered suggestion where it belongs (pure). */
export function placeSuggestion(inbox: Suggestion[], s: Suggestion, d: Delivery): Suggestion[] {
  if (d.delivery === "digest" || d.delivery === "suppressed") return inbox;
  return [s, ...inbox.filter((x) => x.dedupe_key !== s.dedupe_key)].slice(0, 100);
}

let started = false;

/** Listen for suggestions and briefings (once per app). */
export function startAssistant(): () => void {
  if (started) return () => undefined;
  started = true;
  const offs: Promise<() => void>[] = [];
  offs.push(
    listen<{ suggestion: Suggestion; delivery: Delivery }>("assistant://suggestion", (e) => {
      const { suggestion: s, delivery: d } = e.payload;
      assistant.inbox = placeSuggestion(assistant.inbox, s, d);
      if (d.delivery === "interrupt") {
        toast(`${assistant.status?.name ?? "Blade"}: ${s.title}`, s.urgency === "critical" || s.urgency === "high" ? "error" : "info", 8000);
        void speak({ agent: "blade", text: s.spoken || s.title, kind: "alerts" });
      }
      if (assistant.status) assistant.status.inbox = assistant.inbox.length;
    }),
  );
  offs.push(
    listen<{ kind: unknown; view: BriefingView }>("assistant://briefing", (e) => {
      assistant.briefing = e.payload.view;
      assistant.briefingUnread = true;
      toast(`${e.payload.view.briefing.title} is ready in the assistant column.`, "info", 6000);
      void speak({ agent: "blade", text: e.payload.view.text, kind: "briefings" });
    }),
  );
  offs.push(
    listen<{ id: number }>("assistant://memory-ask", () => {
      assistant.memoryTick++;
      toast(`${assistant.status?.name ?? "Blade"} would like to remember something. Check Memory in the assistant column.`, "info", 6000);
    }),
  );
  offs.push(
    listen<{ waiting: number }>("assistant://memory-review", (e) => {
      assistant.memoryTick++;
      void refreshAssistant();
      toast(`End-of-day review: ${e.payload.waiting} memory suggestion(s) wait for your OK.`, "info", 8000);
    }),
  );
  void refreshAssistant();
  return () => {
    started = false;
    for (const o of offs) void o.then((f) => f());
  };
}

// ------------------------------------------------------------ activity

let lastSent = 0;
let lastFocused: boolean | null = null;

/** Throttle rule (pure): send on a focus change, else at most every `everyMs` while typing. */
export function shouldSend(now: number, last: number, focusedChanged: boolean, typing: boolean, everyMs = 5000): boolean {
  return focusedChanged || (typing && now - last >= everyMs);
}

/** Editor typing / focus, throttled; the assistant uses it to hold interruptions while you type. */
export function noteActivity(editorFocused: boolean, typing: boolean): void {
  const now = Date.now();
  const changed = lastFocused !== editorFocused;
  if (!shouldSend(now, lastSent, changed, typing)) return;
  lastSent = now;
  lastFocused = editorFocused;
  void assistantApi.activity(editorFocused, typing).catch(() => undefined);
}
