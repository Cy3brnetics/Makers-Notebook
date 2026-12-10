// Shared state for the Squirrel column: the current host, the confirm
// dialog (promise based) and running progress streams.
import { sq, onSq, SQ_EVENTS } from "./api";
import { needsTyping } from "./confirm";
import type { HostView } from "./types";

export interface ConfirmAsk {
  host: string;
  action: string;
  target: string;
  title: string;
  detail?: string;
  /** Extra checkbox shown in the dialog (e.g. "also remove anonymous volumes"). */
  option?: string;
}

interface Pending extends ConfirmAsk {
  typing: boolean;
  resolve: (r: { token: string; option: boolean } | null) => void;
}

export interface ProgressRow {
  stream: number;
  label: string;
  lines: string[];
  done: boolean;
  ok?: boolean;
  message?: string;
  bytes?: number;
  result?: unknown;
}

class SquirrelStore {
  hosts = $state<HostView[]>([]);
  host = $state("local");
  pending = $state<Pending | null>(null);
  progress = $state<ProgressRow[]>([]);
  private listening = false;

  get current(): HostView | undefined {
    return this.hosts.find((h) => h.id === this.host);
  }

  get readOnly(): boolean {
    return this.current?.read_only ?? false;
  }

  async loadHosts(): Promise<void> {
    this.hosts = await sq.hostsList();
    if (!this.hosts.some((h) => h.id === this.host)) this.host = "local";
  }

  /** Ask the person; returns a confirm token from the hub, or null. */
  confirm(ask: ConfirmAsk): Promise<{ token: string; option: boolean } | null> {
    return new Promise((resolve) => {
      this.pending?.resolve(null);
      this.pending = { ...ask, typing: needsTyping(ask.action), resolve };
    });
  }

  async answer(typed: string | null, option: boolean): Promise<string | null> {
    const p = this.pending;
    if (!p) return null;
    if (typed === null) {
      this.pending = null;
      p.resolve(null);
      return null;
    }
    try {
      const t = await sq.confirm(p.host, p.action, p.target, p.typing ? typed : undefined);
      this.pending = null;
      p.resolve({ token: t.token, option });
      return null;
    } catch (e) {
      return typeof e === "string" ? e : String(e);
    }
  }

  /** Track a progress stream (compose, pull, build, backup) until done. */
  track(stream: number, label: string): Promise<ProgressRow> {
    this.listen();
    this.progress = [{ stream, label, lines: [], done: false }, ...this.progress].slice(0, 12);
    return new Promise((resolve) => {
      const check = () => {
        const r = this.progress.find((p) => p.stream === stream);
        if (!r || r.done) resolve(r ?? { stream, label, lines: [], done: true, ok: false });
        else setTimeout(check, 250);
      };
      check();
    });
  }

  private listen(): void {
    if (this.listening) return;
    this.listening = true;
    void onSq<{ stream: number; line?: string; progress?: { status?: string; id?: string; progress?: string }; bytes?: number; done?: boolean; ok?: boolean; message?: string; result?: unknown }>(SQ_EVENTS.progress, (p) => {
      const r = this.progress.find((x) => x.stream === p.stream);
      if (!r) return;
      if (p.line != null) r.lines = [...r.lines, p.line].slice(-400);
      if (p.progress) {
        const pr = p.progress;
        const line = [pr.id, pr.status, pr.progress].filter(Boolean).join(" ");
        if (line) r.lines = [...r.lines.filter((l) => !(pr.id && l.startsWith(pr.id + " "))), line].slice(-400);
      }
      if (p.bytes != null) r.bytes = p.bytes;
      if (p.done) {
        r.done = true;
        r.ok = p.ok;
        r.message = p.message;
        r.result = p.result;
      }
    });
  }
}

export const squirrel = new SquirrelStore();
