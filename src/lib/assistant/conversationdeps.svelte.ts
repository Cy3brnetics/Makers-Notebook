// The app's conversation: the controller wired to the real chat, editor,
// build, voice bus and approvals. Kept apart from conversation.svelte.ts so
// the controller can be tested with fakes.
import { api, onMcpApproval, onMcpApprovalClosed, type Diagnostic } from "../api";
import { ai, cancel as chatCancel, send as chatSend } from "../ai.svelte";
import { setVoiceTurn } from "./agentspeech";
import { app, dockAdd, openCircuit, openDesign, openFile, openPlans, openSingleton, runBuild } from "../state.svelte";
import { currentFocus } from "../editorfocus";
import { diagnosticTarget, summaryText } from "../checks";
import { runChecks } from "../checks.svelte";
import { agentsApi } from "../agents/api";
import { DEFAULT_VOCABULARY } from "../agents/mentions";
import { assistantApi } from "./assistantapi";
import { assistantSettings } from "./settings.svelte";
import { speak, stopAll } from "./voicebus.svelte";
import { convApi, type OpenTarget } from "./conversationapi";
import { Conversation, type ConvDeps, type Target } from "./conversation.svelte";

const base = (p: string) => p.split("/").pop() ?? p;

/** Build errors first, then warnings, in file order (pure). */
export function errorList(diags: Diagnostic[]): Diagnostic[] {
  const rank = { error: 0, warning: 1, note: 2 } as const;
  return diags.filter((d) => d.file && d.line && d.severity !== "note").sort((a, b) => rank[a.severity] - rank[b.severity]);
}

/** Pick the project file a spoken name means ("main.cpp", "readme"). */
export function pickFile(name: string, paths: string[]): string | null {
  const want = name.toLowerCase();
  const exact = paths.filter((p) => base(p).toLowerCase() === want);
  if (exact.length) return exact.sort((a, b) => a.length - b.length)[0];
  const stem = paths.filter((p) => base(p).toLowerCase().split(".")[0] === want.split(".")[0]);
  return stem.sort((a, b) => a.length - b.length)[0] ?? null;
}

let errorIndex = -1;

/** What Blade says when a build ends (pure). */
export function buildText(success: boolean, errors: number): string {
  if (success) return "The build passed.";
  if (!errors) return "The build failed. The log is in the build column.";
  return `The build failed with ${errors} error${errors === 1 ? "" : "s"}. Say next error to go to the first one.`;
}

function announce(text: string): Promise<void> {
  return speak({ agent: "blade", text, priority: "normal", kind: "conversation" }).catch(() => undefined);
}

export function realDeps(): ConvDeps {
  return {
    api: convApi,
    speak,
    stopAll,
    answerApproval: (id, approve) => api.mcpAnswerApproval(id, approve),
    chat: {
      ready: () => !!ai.modelRef,
      busy: () => ai.busy,
      async send(text) {
        openSingleton("chat");
        setVoiceTurn(true);
        try {
          await chatSend(text);
        } finally {
          setVoiceTurn(false);
        }
        if (ai.error) return { reply: null, error: ai.error };
        const last = [...ai.messages].reverse().find((m) => m.role === "assistant");
        return { reply: last?.text || null, error: last?.error ?? null };
      },
      cancel: chatCancel,
      threadId() {
        if (!ai.threadId) ai.threadId = `t-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 6)}`;
        return ai.threadId;
      },
      modelRef: () => ai.modelRef || null,
    },
    async command(text) {
      const r = await assistantApi.command(text);
      if (r.kind === "handled") return r.reply;
      if (r.kind === "refused") return `I can't do that: ${r.why}`;
      return null;
    },
    nav: {
      goToLine(line) {
        const f = currentFocus();
        if (!f?.path) return null;
        openFile(f.path, { line, column: 1 });
        return `Line ${line}.`;
      },
      async open(t: OpenTarget) {
        if (!app.project) return "Open a project first.";
        switch (t.target) {
          case "circuit":
            openCircuit();
            return "The circuit.";
          case "plans":
            openPlans();
            return "Plans.";
          case "cad":
            openDesign();
            return "The design.";
          case "chat":
            openSingleton("chat");
            return "The chat.";
          case "checks":
            openSingleton("checks");
            return "Checks.";
          case "terminal":
            dockAdd("terminal");
            return "The terminal.";
          case "assistant":
            openSingleton("assistant");
            return "Here.";
          case "file": {
            const r = await api.search(t.name).catch(() => null);
            const paths = r?.status === "ready" ? r.hits.map((h) => h.path) : [];
            const p = pickFile(t.name, paths);
            if (!p) return `I could not find ${t.name}.`;
            openFile(p);
            return `${base(p)}.`;
          }
        }
      },
      error(dir) {
        const list = errorList(app.build.result?.diagnostics ?? []);
        if (!list.length) return app.build.result ? "No errors in the last build." : "There is no build yet. Say run the build.";
        errorIndex = (errorIndex + dir + list.length) % list.length;
        const d = list[errorIndex];
        const target = app.project ? diagnosticTarget(d, app.project.root) : null;
        if (target) openFile(target.path, target.reveal);
        return `${d.severity === "error" ? "Error" : "Warning"} ${errorIndex + 1} of ${list.length}, ${base(d.file ?? "")} line ${d.line}: ${d.message}`;
      },
      build() {
        if (app.build.running) return "A build is already running.";
        if (!app.project?.build_actions) return "Build is off for this project.";
        errorIndex = -1;
        // Say how it went when it ends.
        void runBuild("verify").then(() => {
          const r = app.build.result;
          if (r) void announce(buildText(r.success, errorList(r.diagnostics ?? []).filter((d) => d.severity === "error").length));
        });
        return "Building.";
      },
      checks() {
        void runChecks().then((s) => announce(`Checks: ${summaryText(s)}`), () => undefined);
        return "Running the checks.";
      },
    },
    voice: { rate: () => assistantSettings.prefs.rate, setRate: (r) => assistantSettings.set("rate", r) },
    async names(): Promise<Target[]> {
      const list = await agentsApi.mentions().catch(() => DEFAULT_VOCABULARY);
      return list.map((m) => ({ name: m.name, label: m.label }));
    },
    assistantName: () => assistantSettings.prefs.name && assistantSettings.prefs.name !== "Assistant" ? assistantSettings.prefs.name : "Blade",
  };
}

export const conversation = new Conversation(realDeps());

let started = false;

/** Listen for session events and approvals (once per app). */
export function startConversation(): () => void {
  if (started) return () => undefined;
  started = true;
  const offs = [
    convApi.onEvent((e) => conversation.onEvent(e)),
    onMcpApproval((e) => conversation.onApproval(e.id, e.request)),
    onMcpApprovalClosed((id) => conversation.approvalClosed(id)),
  ];
  return () => {
    started = false;
    for (const o of offs) void o.then((f) => f());
  };
}
