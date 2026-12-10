// Hands-free voice conversation with Blade (M1).
//
// The backend (voice_conv.rs) listens while a conversation is on, cuts turns
// with voice-activity detection and transcribes them with whisper. Each turn
// lands in `handleTranscript`:
//   1. "hey Claude…", "ask the reviewer…", "Blade…" switch who you talk to
//      (the @mention names from `agents_mentions`);
//   2. navigation and control ("go to line 40", "next error", "stop", "read
//      that again") run from a hard-coded table, no model;
//   3. quick assistant commands ("remember…", "stand down") go to
//      `assistant_command`;
//   4. everything else goes to the normal chat, with the editor focus, so the
//      guard and the constitution see it like a typed message. While a voice
//      turn is in flight every state-changing tool call asks first; Blade
//      reads the one-line summary and applies it only after "yes" or a click.
// Every turn ends up in the chat thread as text. Replies are spoken through
// the voice bus in short form; the full answer stays in the chat.

import type { McpApprovalRequest } from "../api";
import type { OpenTarget, ParsedTurn, SessionEvent, SpokenReply, VoiceIntent } from "./conversationapi";

export type Phase = "off" | "listening" | "hearing" | "thinking" | "speaking";

export interface Target { name: string; label: string }

export interface ConvDeps {
  api: {
    start(pressId: number): Promise<void>;
    stop(): Promise<void>;
    speaking(on: boolean): Promise<void>;
    parse(text: string, assistant: string, names: string[]): Promise<ParsedTurn>;
    spokenReply(text: string): Promise<SpokenReply>;
    turnBegin(): Promise<void>;
    turnEnd(): Promise<void>;
    transcriptAppend(threadId: string, modelRef: string | null, said: string, reply: string): Promise<void>;
  };
  /** The voice bus. */
  speak(req: { agent: string; text: string; priority?: "alert" | "normal" | "low"; kind?: string }): Promise<void>;
  stopAll(): void;
  answerApproval(id: number, approve: boolean): Promise<void>;
  chat: {
    /** A chat model is picked (else the turn cannot be sent). */
    ready(): boolean;
    busy(): boolean;
    /** Send through the normal chat path; resolves to the reply text (null on error). */
    send(text: string): Promise<{ reply: string | null; error: string | null }>;
    cancel(): Promise<void>;
    /** The current thread, created if there is none. */
    threadId(): string;
    modelRef(): string | null;
  };
  /** Model-free quick commands (`assistant_command`); null = not one. */
  command(text: string): Promise<string | null>;
  nav: {
    goToLine(line: number): string | null;
    open(t: OpenTarget): Promise<string | null>;
    /** Move to the next (+1) or previous (-1) build error; returns a line to say. */
    error(dir: 1 | -1): string;
    build(): string;
    checks(): string;
  };
  voice: { rate(): number; setRate(r: number): void };
  names(): Promise<Target[]>;
  assistantName(): string;
}

const SAY_YES = "Say yes to apply it, or no.";

/** First line of an approval summary, short enough to read out. */
export function oneLine(summary: string, tool: string): string {
  const first = (summary || "").split("\n").map((l) => l.trim()).find((l) => l) ?? "";
  const s = first || tool.replace(/_/g, " ");
  return s.length > 140 ? `${s.slice(0, 137).trimEnd()}…` : s;
}

/** The text sent to the chat: an @mention for anyone but Blade. */
export function chatText(text: string, target: Target): string {
  return target.name === "blade" ? text : `@${target.name} ${text}`;
}

export class Conversation {
  active = $state(false);
  hearing = $state(false);
  thinking = $state(false);
  busSpeaking = $state(false);
  level = $state(0);
  lastTranscript = $state("");
  target = $state<Target>({ name: "blade", label: "Blade" });
  pending = $state<{ id: number; summary: string } | null>(null);
  error = $state<string | null>(null);
  lastSpoken = "";
  /** A chat turn started by voice is running. */
  private inFlight = false;
  private names: Target[] = [];

  constructor(private deps: ConvDeps) {}

  get phase(): Phase {
    if (!this.active && !this.inFlight) return "off";
    if (this.busSpeaking) return "speaking";
    if (this.thinking) return "thinking";
    if (this.hearing) return "hearing";
    return "listening";
  }

  /** Start from the conversation key or button (the press id opens the mic). */
  async start(pressId: number): Promise<void> {
    if (this.active) return;
    this.error = null;
    this.target = { name: "blade", label: this.deps.assistantName() };
    try {
      this.names = await this.deps.names();
    } catch {
      this.names = [];
    }
    try {
      await this.deps.api.start(pressId);
      this.active = true;
      await this.deps.api.speaking(this.busSpeaking).catch(() => undefined);
    } catch (e) {
      this.error = String(e);
    }
  }

  async stop(): Promise<void> {
    this.active = false;
    this.hearing = false;
    this.level = 0;
    await this.deps.api.stop().catch(() => undefined);
  }

  async toggle(pressId: number): Promise<void> {
    if (this.active) await this.stop();
    else await this.start(pressId);
  }

  /** Mirror the voice bus so the backend can hear barge-in. */
  syncSpeaking(on: boolean): void {
    if (this.busSpeaking === on) return;
    this.busSpeaking = on;
    if (this.active) void this.deps.api.speaking(on).catch(() => undefined);
  }

  onEvent(e: SessionEvent): void {
    switch (e.type) {
      case "level":
        this.level = e.level;
        this.hearing = e.speech;
        break;
      case "speech_start":
        this.hearing = true;
        break;
      case "barge_in":
        // You talked over Blade: stop at once and listen.
        this.deps.stopAll();
        this.busSpeaking = false;
        this.hearing = true;
        break;
      case "transcribing":
        this.hearing = false;
        this.thinking = true;
        break;
      case "transcript":
        this.thinking = false;
        void this.handleTranscript(e.text);
        break;
      case "error":
        this.thinking = false;
        this.error = e.message;
        break;
      case "ended":
        this.active = false;
        this.hearing = false;
        this.thinking = false;
        this.level = 0;
        if (e.reason === "idle") void this.say("I stopped listening. Press the key to talk again.");
        break;
    }
  }

  /** A tool asks for approval. Read it out only when a voice turn asked for it. */
  onApproval(id: number, r: McpApprovalRequest): void {
    if (!this.inFlight) return;
    const summary = oneLine(r.summary, r.tool);
    this.pending = { id, summary };
    void this.say(`${summary}. ${SAY_YES}`);
  }

  /** The approval was answered elsewhere (a click) or timed out. */
  approvalClosed(id: number): void {
    if (this.pending?.id === id) this.pending = null;
  }

  private async say(text: string, agent = this.target.name === "blade" ? "blade" : this.target.name): Promise<void> {
    if (!text.trim()) return;
    this.lastSpoken = text;
    await this.deps.speak({ agent, text, priority: "normal", kind: "conversation" }).catch(() => undefined);
  }

  private async log(said: string, reply: string): Promise<void> {
    await this.deps.api.transcriptAppend(this.deps.chat.threadId(), this.deps.chat.modelRef(), said, reply).catch(() => undefined);
  }

  async handleTranscript(raw: string): Promise<void> {
    const text = raw.trim();
    if (!text) return;
    this.lastTranscript = text;
    if (!this.names.length) this.names = await this.deps.names().catch(() => []);
    let p: ParsedTurn;
    try {
      p = await this.deps.api.parse(text, this.deps.assistantName(), this.names.map((n) => n.name));
    } catch (e) {
      this.error = String(e);
      return;
    }
    const intent = p.kind.kind === "intent" ? p.kind.intent : null;

    // A change is waiting for a yes: only yes, no and stop count now.
    if (this.pending) {
      const id = this.pending.id;
      if (intent?.intent === "yes" || intent?.intent === "no" || intent?.intent === "stop") {
        const ok = intent.intent === "yes";
        // Keep the question until the answer is delivered, so a failure can be retried.
        try {
          await this.deps.answerApproval(id, ok);
        } catch (e) {
          this.error = `Could not send your answer: ${e instanceof Error ? e.message : String(e)}`;
          await this.say("I couldn't pass that on. Say it again, or use the buttons.");
          return;
        }
        if (this.pending?.id === id) this.pending = null;
        await this.say(ok ? "Applying it." : "OK, I left it as it was.");
        return;
      }
      await this.say(`Still waiting. ${SAY_YES}`);
      return;
    }

    if (p.target) {
      this.target = p.target === "blade" ? { name: "blade", label: this.deps.assistantName() } : this.names.find((n) => n.name === p.target) ?? { name: p.target, label: p.target };
    }
    switch (p.kind.kind) {
      case "empty":
        return;
      case "switch_only":
        await this.say(`Talking to ${this.target.label}.`, "blade");
        return;
      case "intent":
        await this.runIntent(text, p.kind.intent);
        return;
      default:
        await this.toChat(p);
    }
  }

  private async local(said: string, reply: string): Promise<void> {
    await this.say(reply);
    await this.log(said, reply);
  }

  private async runIntent(said: string, it: VoiceIntent): Promise<void> {
    const n = this.deps.nav;
    switch (it.intent) {
      case "go_to_line":
        return this.local(said, n.goToLine(it.line) ?? "Open a file first.");
      case "open":
        return this.local(said, (await n.open(it.open)) ?? "I could not find that.");
      case "next_error":
        return this.local(said, n.error(1));
      case "previous_error":
        return this.local(said, n.error(-1));
      case "run_build":
        return this.local(said, n.build());
      case "run_checks":
        return this.local(said, n.checks());
      case "stop":
        this.deps.stopAll();
        if (this.deps.chat.busy() && this.inFlight) await this.deps.chat.cancel();
        await this.log(said, "Stopped.");
        return;
      case "repeat":
        if (this.lastSpoken) await this.say(this.lastSpoken);
        else await this.say("I have not said anything yet.");
        return;
      case "slower":
      case "faster": {
        const r = Math.min(2, Math.max(0.5, this.deps.voice.rate() + (it.intent === "slower" ? -0.15 : 0.15)));
        this.deps.voice.setRate(Math.round(r * 100) / 100);
        return this.local(said, it.intent === "slower" ? "Slower." : "Faster.");
      }
      case "louder":
      case "quieter":
        return this.local(said, "Use your system volume for that. I can talk slower or faster.");
      case "yes":
      case "no":
        return this.local(said, "Nothing is waiting for an answer.");
      case "end_conversation":
        await this.local(said, "Bye.");
        await this.stop();
        return;
    }
  }

  private async toChat(p: ParsedTurn): Promise<void> {
    const c = this.deps.chat;
    // Quick assistant commands first (no model): remember, stand down, briefing…
    if (p.kind.kind === "chat" && this.target.name === "blade") {
      const reply = await this.deps.command(p.text).catch(() => null);
      if (reply !== null) return this.local(p.text, reply);
    }
    if (!c.ready()) return this.say("Pick a chat model in the chat column first.");
    if (c.busy()) return this.say("I am still working on the last one. Say stop to cancel it.");
    this.thinking = true;
    this.inFlight = true;
    let res: { reply: string | null; error: string | null } = { reply: null, error: null };
    try {
      await this.deps.api.turnBegin().catch(() => undefined);
      res = await c.send(chatText(p.text, this.target));
    } finally {
      this.inFlight = false;
      this.thinking = false;
      this.pending = null;
      await this.deps.api.turnEnd().catch(() => undefined);
    }
    if (res.error) return this.say(`That did not work: ${res.error}`, "blade");
    if (!res.reply) return;
    // Short spoken form; the full answer is in the chat.
    const short = await this.deps.api.spokenReply(res.reply).catch(() => ({ spoken: res.reply!.slice(0, 240), cut: res.reply!.length > 240 }));
    await this.say(short.spoken);
  }
}
