// Shared state of the Claude Code column. It lives outside the component so
// a run keeps streaming while the column is closed, docked or restored.
import { claudeApi, onClaudeDone, onClaudeEvent, type AuditEntry, type ClaudeEvent, type ClaudeSettings, type ClaudeSettingsInput, type ClaudeStatus, type Firewall, type RunRecord, type Verification } from "./claudeapi";
import { addPrompt, applyEvent, countUncommitted, emptyTranscript, finishTranscript, toBriefs, transcriptOf, type Transcript } from "./claude";
import { api, inTauri } from "./api";
import { configuredChecks, runChecks } from "./checks.svelte";
import { errorText, flushAll } from "./state.svelte";

export const claude = $state({
  status: null as ClaudeStatus | null,
  settings: null as ClaudeSettings | null,
  /** Earlier runs of this project, newest first. */
  runs: [] as RunRecord[],
  /** The run on screen: in progress, just finished, or picked from the list. */
  run: null as RunRecord | null,
  transcript: emptyTranscript() as Transcript,
  running: false,
  problem: "",
  /** Uncommitted changes in the project (0 when clean or not under version control). */
  uncommitted: 0,
  /** What a run in this project cannot read or write (the privacy firewall as deny rules). */
  firewall: null as Firewall | null,
  /** The project's audit log of runs, newest first. */
  audit: [] as AuditEntry[],
  /** Whether the run on screen is verified by the project's checks; null while unknown or running. */
  verification: null as Verification | null,
  /** Id of the run whose checks are being run now. */
  checking: null as string | null,
});

let wired = false;
/** Events that arrive while `claude_start` has not returned the run's id yet. */
let early: { run: string; ev: ClaudeEvent }[] | null = null;

/** Tell the file tree and open editors about a file the agent wrote. */
function announce(path: string): void {
  window.dispatchEvent(new CustomEvent("mn:file-changed", { detail: { path, from: "claude" } }));
}

function onEvent(ev: ClaudeEvent): void {
  applyEvent(claude.transcript, ev);
  if (ev.kind === "file_changed") {
    announce(ev.path);
    window.dispatchEvent(new CustomEvent("mn:tree-refresh"));
  }
}

let recheck: ReturnType<typeof setTimeout> | undefined;

/** A file changed somewhere: "verified" may no longer hold. Asked once things are quiet. */
function verificationMayHaveChanged(): void {
  if (!claude.run?.checks || claude.checking) return;
  clearTimeout(recheck);
  recheck = setTimeout(() => void refreshVerification(), 900);
}

/** After a run has ended: today's usage, the audit log, and its checks if they run automatically. */
async function afterRun(rec: RunRecord): Promise<void> {
  void refreshAudit();
  try {
    claude.settings = await claudeApi.settings();
  } catch {
    // The usage line keeps its last value.
  }
  if (claude.settings?.auto_checks && rec.status !== "cancelled" && configuredChecks().length) await verifyRun();
  else await refreshVerification();
}

function wire(): void {
  if (wired || !inTauri()) return;
  wired = true;
  window.addEventListener("mn:file-changed", verificationMayHaveChanged);
  window.addEventListener("mn:tree-refresh", verificationMayHaveChanged);
  void onClaudeEvent((run, ev) => {
    if (run !== claude.run?.id) {
      early?.push({ run, ev });
      return;
    }
    onEvent(ev);
  });
  void onClaudeDone((rec) => {
    claude.runs = [rec, ...claude.runs.filter((r) => r.id !== rec.id)];
    if (rec.id !== claude.run?.id) return;
    claude.run = rec;
    claude.running = false;
    finishTranscript(claude.transcript, rec);
    // Shell commands may have touched files no edit tool reported.
    for (const f of rec.files) announce(f);
    window.dispatchEvent(new CustomEvent("mn:tree-refresh"));
    void refreshUncommitted();
    void afterRun(rec);
  });
}

/** Load what a run in this project cannot read or write. */
export async function refreshFirewall(): Promise<void> {
  if (!inTauri()) return;
  try {
    claude.firewall = await claudeApi.firewall();
  } catch {
    claude.firewall = null;
  }
}

/** Load the project's audit log of runs. */
export async function refreshAudit(): Promise<void> {
  if (!inTauri()) return;
  try {
    claude.audit = await claudeApi.audit(100);
  } catch {
    claude.audit = [];
  }
}

/** Work out whether the run on screen is verified (reads the project; changes nothing). */
export async function refreshVerification(): Promise<void> {
  const run = claude.run;
  if (!inTauri() || !run || claude.running || run.status === "running") {
    claude.verification = null;
    return;
  }
  try {
    const v = await claudeApi.verification(run.id);
    if (claude.run?.id === run.id) claude.verification = v;
  } catch {
    if (claude.run?.id === run.id) claude.verification = null;
  }
}

/**
 * Run every configured check for the run on screen and store the outcome
 * with it. Unsaved editors are saved first, so the checks see what the
 * user sees. The run is verified only if all of them pass and nothing
 * changes afterwards.
 */
export async function verifyRun(): Promise<void> {
  const run = claude.run;
  if (!run || claude.running || claude.checking || run.status === "running") return;
  if (!configuredChecks().length) return refreshVerification();
  claude.checking = run.id;
  claude.problem = "";
  try {
    await flushAll();
    await claudeApi.checksBegin(run.id);
    const summary = await runChecks();
    const out = await claudeApi.checksRecord(run.id, toBriefs(summary.results));
    claude.runs = claude.runs.map((r) => (r.id === out.run.id ? out.run : r));
    if (claude.run?.id === out.run.id) {
      claude.run = out.run;
      claude.verification = out.verification;
    }
    void refreshAudit();
  } catch (e) {
    claude.problem = errorText(e);
  } finally {
    claude.checking = null;
  }
}

/** Count the project's uncommitted changes, for the note shown before a run. Read-only. */
export async function refreshUncommitted(): Promise<void> {
  if (!inTauri()) return;
  try {
    claude.uncommitted = countUncommitted(await api.vcsChanges());
  } catch {
    claude.uncommitted = 0;
  }
}

/** Load status, settings and history for the open project (call on mount and on project change). */
export async function refreshClaude(): Promise<void> {
  if (!inTauri()) return;
  wire();
  claude.problem = "";
  try {
    const [status, settings, runs] = await Promise.all([claudeApi.status(), claudeApi.settings(), claudeApi.runs()]);
    claude.status = status;
    claude.settings = settings;
    claude.runs = runs;
    void refreshUncommitted();
    void refreshFirewall();
    void refreshAudit();
    const live = runs.find((r) => r.id === status.running && r.status === "running");
    if (live && claude.run?.id !== live.id) {
      // A run this window did not start (the view was reloaded): follow it from here.
      claude.run = live;
      claude.transcript = transcriptOf(live);
      claude.running = true;
    } else if (!live && claude.running) {
      claude.running = false;
    }
    // Another project's run is not this project's conversation.
    if (claude.run && !claude.running && !runs.some((r) => r.id === claude.run?.id)) newConversation();
    void refreshVerification();
  } catch (e) {
    claude.problem = errorText(e);
  }
}

export async function recheckClaude(): Promise<void> {
  try {
    claude.status = await claudeApi.status();
  } catch (e) {
    claude.problem = errorText(e);
  }
}

/** Forget the conversation on screen (earlier runs stay in the list). */
export function newConversation(): void {
  if (claude.running) return;
  claude.run = null;
  claude.transcript = emptyTranscript();
  claude.verification = null;
}

/** Show an earlier run; a follow-up then continues its session. */
export function showRun(rec: RunRecord): void {
  if (claude.running) return;
  claude.run = rec;
  claude.transcript = transcriptOf(rec);
  claude.verification = null;
  void refreshVerification();
}

/** Start a run. With `followUp`, continue the session on screen. */
export async function startRun(prompt: string, followUp: boolean): Promise<boolean> {
  if (claude.running || !prompt.trim()) return false;
  claude.problem = "";
  const resume = followUp ? (claude.run?.session_id ?? claude.transcript.sessionId) : null;
  early = [];
  try {
    const rec = await claudeApi.start(prompt, resume);
    if (!resume) claude.transcript = emptyTranscript();
    addPrompt(claude.transcript, rec.prompt);
    claude.run = rec;
    claude.running = true;
    claude.verification = null;
    claude.runs = [rec, ...claude.runs.filter((r) => r.id !== rec.id)];
    for (const e of early) if (e.run === rec.id) onEvent(e.ev);
    return true;
  } catch (e) {
    claude.problem = errorText(e);
    return false;
  } finally {
    early = null;
  }
}

/** A review put files back: tell the tree and open editors. */
export function announceRestored(paths: string[]): void {
  for (const p of paths) announce(p);
  if (paths.length) window.dispatchEvent(new CustomEvent("mn:tree-refresh"));
  void refreshUncommitted();
}

export async function stopRun(): Promise<void> {
  if (!claude.running || !claude.run) return;
  try {
    await claudeApi.cancel(claude.run.id);
  } catch (e) {
    claude.problem = errorText(e);
    void refreshClaude();
  }
}

export async function saveClaudeSettings(settings: ClaudeSettingsInput): Promise<boolean> {
  try {
    claude.settings = await claudeApi.setSettings(settings);
    return true;
  } catch (e) {
    claude.problem = errorText(e);
    return false;
  }
}
