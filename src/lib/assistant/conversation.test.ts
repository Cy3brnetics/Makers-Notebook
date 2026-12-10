import { describe, expect, it, vi } from "vitest";
import { Conversation, chatText, oneLine, type ConvDeps } from "./conversation.svelte";
import { buildText, errorList, pickFile } from "./conversationdeps.svelte";
import type { ParsedTurn, TurnKind } from "./conversationapi";
import type { Diagnostic } from "../api";

vi.mock("../api", () => ({ api: {}, onMcpApproval: vi.fn(), onMcpApprovalClosed: vi.fn() }));
vi.mock("../ai.svelte", () => ({ ai: {}, send: vi.fn(), cancel: vi.fn() }));
vi.mock("../state.svelte", () => ({ app: {}, dockAdd: vi.fn(), openCircuit: vi.fn(), openDesign: vi.fn(), openFile: vi.fn(), openPlans: vi.fn(), openSingleton: vi.fn(), runBuild: vi.fn() }));
vi.mock("../checks.svelte", () => ({ runChecks: vi.fn() }));
vi.mock("./voicebus.svelte", () => ({ speak: vi.fn(), stopAll: vi.fn() }));
vi.mock("./assistantapi", () => ({ assistantApi: {} }));
vi.mock("../agents/api", () => ({ agentsApi: {} }));

/** A tiny stand-in for the backend parser (the real table is tested in Rust). */
function parse(text: string): ParsedTurn {
  const t = text.toLowerCase().replace(/[.,!?]/g, "").trim();
  let target: string | null = null;
  let rest = text;
  const m = /^(hey claude|ask the reviewer to|blade)\s*,?\s*(.*)$/i.exec(text.trim());
  if (m) {
    target = m[1].toLowerCase().includes("claude") ? "claude" : m[1].toLowerCase().includes("reviewer") ? "reviewer" : "blade";
    rest = m[2];
  }
  const r = rest.toLowerCase().replace(/[.,!?]/g, "").trim();
  let kind: TurnKind;
  if (!r) kind = target ? { kind: "switch_only" } : { kind: "empty" };
  else if (r === "yes") kind = { kind: "intent", intent: { intent: "yes" } };
  else if (r === "no") kind = { kind: "intent", intent: { intent: "no" } };
  else if (r === "stop") kind = { kind: "intent", intent: { intent: "stop" } };
  else if (r === "read that again") kind = { kind: "intent", intent: { intent: "repeat" } };
  else if (r === "slower") kind = { kind: "intent", intent: { intent: "slower" } };
  else if (r === "next error") kind = { kind: "intent", intent: { intent: "next_error" } };
  else if (r.startsWith("go to line ")) kind = { kind: "intent", intent: { intent: "go_to_line", line: Number(r.slice(11)) } };
  else if (/^(delete|rename|add)\b/.test(r)) kind = { kind: "edit", verb: r.split(" ")[0] };
  else if (/^(what|why|how)\b/.test(r)) kind = { kind: "question" };
  else kind = { kind: "chat" };
  void t;
  return { target, text: rest, kind };
}

function setup(over: { reply?: string; ready?: boolean; command?: string | null; answerFails?: boolean } = {}) {
  const calls: string[] = [];
  const spoken: { agent: string; text: string }[] = [];
  const sent: string[] = [];
  const logged: [string, string][] = [];
  const answers: [number, boolean][] = [];
  let rate = 1;
  let conv!: Conversation;
  const deps: ConvDeps = {
    api: {
      start: async () => void calls.push("start"),
      stop: async () => void calls.push("stop"),
      speaking: async (on) => void calls.push(`speaking:${on}`),
      parse: async (text) => parse(text),
      spokenReply: async (text) => ({ spoken: text.length > 40 ? `${text.slice(0, 40)}. The full answer is in the chat.` : text, cut: text.length > 40 }),
      turnBegin: async () => void calls.push("turnBegin"),
      turnEnd: async () => void calls.push("turnEnd"),
      transcriptAppend: async (_t, _m, said, reply) => void logged.push([said, reply]),
    },
    speak: async (r) => void spoken.push({ agent: r.agent, text: r.text }),
    stopAll: () => void calls.push("stopAll"),
    answerApproval: async (id, ok) => {
      if (over.answerFails) throw new Error("the approval timed out");
      answers.push([id, ok]);
    },
    chat: {
      ready: () => over.ready ?? true,
      busy: () => false,
      send: async (text) => {
        sent.push(text);
        // The model tries to delete the file: the gateway asks first.
        if (/delete/i.test(text)) conv.onApproval(7, { tool: "delete_file", device: null, safety: "state_changing", origin: "chat", args: {}, summary: "Delete main.cpp (it goes to the project trash and can be restored from the file tree)\nmore" });
        return { reply: over.reply ?? "It blinks the LED.", error: null };
      },
      cancel: async () => void calls.push("cancel"),
      threadId: () => "t-1",
      modelRef: () => "engine/qwen",
    },
    command: async () => over.command ?? null,
    nav: {
      goToLine: (n) => `Line ${n}.`,
      open: async () => "Opened.",
      error: (d) => (d === 1 ? "Error 1 of 2, main.cpp line 12: x was not declared" : "previous"),
      build: () => "Building.",
      checks: () => "Running the checks.",
    },
    voice: { rate: () => rate, setRate: (r) => (rate = r) },
    names: async () => [
      { name: "claude", label: "Claude Code" },
      { name: "reviewer", label: "Reviewer" },
    ],
    assistantName: () => "Blade",
  };
  conv = new Conversation(deps);
  return { conv, calls, spoken, sent, logged, answers, rate: () => rate };
}

describe("voice conversation", () => {
  it("starts from a key press and stops", async () => {
    const s = setup();
    await s.conv.start(1);
    expect(s.conv.active).toBe(true);
    expect(s.conv.phase).toBe("listening");
    await s.conv.toggle(2);
    expect(s.conv.active).toBe(false);
    expect(s.calls).toEqual(["start", "speaking:false", "stop"]);
  });

  it("a voice edit asks for a yes and never applies on its own", async () => {
    const s = setup();
    await s.conv.start(1);
    const turn = s.conv.handleTranscript("Delete main.cpp.");
    await turn;
    // The change went through the normal chat, inside a voice turn.
    expect(s.sent).toEqual(["Delete main.cpp."]);
    expect(s.calls).toContain("turnBegin");
    expect(s.calls).toContain("turnEnd");
    // Blade read a one-line summary and asked; nothing was approved.
    expect(s.spoken.some((l) => l.text.startsWith("Delete main.cpp (it goes to the project trash") && l.text.endsWith("Say yes to apply it, or no."))).toBe(true);
    expect(s.answers).toEqual([]);
  });

  it("a spoken yes approves the waiting change, and no denies it", async () => {
    const s = setup();
    await s.conv.start(1);
    s.conv["inFlight"] = true; // a voice turn is running in the chat
    s.conv.onApproval(5, { tool: "edit_file", device: null, safety: "state_changing", origin: "chat", args: {}, summary: "Edit main.cpp: rename ledpin to ledPin" });
    await s.conv.handleTranscript("go to line 3"); // not an answer
    expect(s.answers).toEqual([]);
    expect(s.spoken.at(-1)?.text).toMatch(/^Still waiting/);
    await s.conv.handleTranscript("yes");
    expect(s.answers).toEqual([[5, true]]);
    s.conv.onApproval(6, { tool: "circuit_apply_ops", device: null, safety: "state_changing", origin: "chat", args: {}, summary: "Add R1 220 ohm" });
    await s.conv.handleTranscript("no");
    expect(s.answers).toEqual([[5, true], [6, false]]);
    expect(s.conv.pending).toBeNull();
  });

  it("a spoken yes that fails to reach the tool keeps the question and says so", async () => {
    const s = setup({ answerFails: true });
    await s.conv.start(1);
    s.conv["inFlight"] = true;
    s.conv.onApproval(5, { tool: "edit_file", device: null, safety: "state_changing", origin: "chat", args: {}, summary: "Edit main.cpp" });
    await s.conv.handleTranscript("yes");
    expect(s.conv.pending?.id).toBe(5);
    expect(s.conv.error).toMatch(/timed out/);
    expect(s.spoken.at(-1)?.text).not.toBe("Applying it.");
  });

  it("approvals from typed turns are not read out", () => {
    const s = setup();
    s.conv.onApproval(9, { tool: "write_file", device: null, safety: "state_changing", origin: "chat", args: {}, summary: "x" });
    expect(s.conv.pending).toBeNull();
    expect(s.spoken).toEqual([]);
  });

  it("a click closes the waiting approval", () => {
    const s = setup();
    s.conv["inFlight"] = true;
    s.conv.onApproval(4, { tool: "edit_file", device: null, safety: "state_changing", origin: "chat", args: {}, summary: "x" });
    s.conv.approvalClosed(4);
    expect(s.conv.pending).toBeNull();
  });

  it("navigation runs with no model and is written to the thread", async () => {
    const s = setup();
    await s.conv.handleTranscript("Go to line 40");
    await s.conv.handleTranscript("next error");
    expect(s.sent).toEqual([]);
    expect(s.logged).toEqual([
      ["Go to line 40", "Line 40."],
      ["next error", "Error 1 of 2, main.cpp line 12: x was not declared"],
    ]);
  });

  it("read that again, slower, stop", async () => {
    const s = setup();
    await s.conv.handleTranscript("go to line 9");
    await s.conv.handleTranscript("read that again");
    expect(s.spoken.at(-1)?.text).toBe("Line 9.");
    await s.conv.handleTranscript("slower");
    expect(s.rate()).toBe(0.85);
    await s.conv.handleTranscript("stop");
    expect(s.calls).toContain("stopAll");
  });

  it("routes by name and keeps talking to that agent", async () => {
    const s = setup();
    await s.conv.handleTranscript("Hey Claude, why is this failing?");
    expect(s.sent).toEqual(["@claude why is this failing?"]);
    expect(s.conv.target.label).toBe("Claude Code");
    expect(s.spoken.at(-1)?.agent).toBe("claude");
    await s.conv.handleTranscript("what does setup do");
    expect(s.sent.at(-1)).toBe("@claude what does setup do");
    await s.conv.handleTranscript("Blade");
    expect(s.spoken.at(-1)?.text).toBe("Talking to Blade.");
    await s.conv.handleTranscript("what does loop do");
    expect(s.sent.at(-1)).toBe("what does loop do");
  });

  it("speaks the short form and leaves the full answer in the chat", async () => {
    const s = setup({ reply: "The loop reads the button, debounces it for fifty milliseconds, then toggles the LED and logs the state." });
    await s.conv.handleTranscript("what does loop do");
    expect(s.spoken.at(-1)?.text).toMatch(/The full answer is in the chat\.$/);
  });

  it("quick commands skip the model", async () => {
    const s = setup({ command: "Noted." });
    await s.conv.handleTranscript("remember the speaker is on pin 9");
    expect(s.sent).toEqual([]);
    expect(s.logged.at(-1)).toEqual(["remember the speaker is on pin 9", "Noted."]);
  });

  it("asks for a model when none is picked", async () => {
    const s = setup({ ready: false });
    await s.conv.handleTranscript("why is this failing");
    expect(s.sent).toEqual([]);
    expect(s.spoken.at(-1)?.text).toMatch(/Pick a chat model/);
  });

  it("barge-in stops the bus at once", async () => {
    const s = setup();
    await s.conv.start(1);
    s.conv.syncSpeaking(true);
    expect(s.conv.phase).toBe("speaking");
    s.conv.onEvent({ type: "barge_in", onset_ms: 2000, at_ms: 2120 });
    expect(s.calls).toContain("stopAll");
    expect(s.conv.phase).toBe("hearing");
    s.conv.onEvent({ type: "level", level: 0.2, speech: true });
    expect(s.conv.level).toBe(0.2);
    s.conv.onEvent({ type: "ended", reason: "idle" });
    expect(s.conv.active).toBe(false);
  });
});

describe("helpers", () => {
  it("oneLine and chatText", () => {
    expect(oneLine("Delete a.cpp\nsecond line", "delete_file")).toBe("Delete a.cpp");
    expect(oneLine("", "circuit_apply_ops")).toBe("circuit apply ops");
    expect(oneLine("x".repeat(200), "t").length).toBe(138);
    expect(chatText("hi", { name: "blade", label: "Blade" })).toBe("hi");
    expect(chatText("hi", { name: "reviewer", label: "Reviewer" })).toBe("@reviewer hi");
  });

  it("errorList puts errors first", () => {
    const d = (severity: Diagnostic["severity"], line: number): Diagnostic => ({ severity, message: "m", file: "a.cpp", line, column: 1 });
    expect(errorList([d("warning", 1), d("note", 2), d("error", 3)]).map((x) => x.line)).toEqual([3, 1]);
  });

  it("pickFile matches spoken names", () => {
    const paths = ["src/main.cpp", "lib/x/main.cpp", "README.md", "src/player.h"];
    expect(pickFile("main.cpp", paths)).toBe("src/main.cpp");
    expect(pickFile("readme", paths)).toBe("README.md");
    expect(pickFile("nothing.c", paths)).toBeNull();
  });

  it("buildText", () => {
    expect(buildText(true, 0)).toBe("The build passed.");
    expect(buildText(false, 1)).toMatch(/1 error\. Say next error/);
  });
});
