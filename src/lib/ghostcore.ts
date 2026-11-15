// Ghost-text scheduling, free of any editor or DOM dependency so it can be
// tested with fake timers. The CodeMirror glue lives in ghost.ts.
//
// Cadence: one short single-line request after a typing pause, then (only
// when a second "deep" model is configured) a multi-line request after a
// longer pause. Newest wins: every keystroke invalidates what came before.

export interface GhostContext {
  prefix: string;
  suffix: string;
}

export interface GhostOptions {
  /** False (co-creation in standby, no model picked, AI not configured) means: no timers, no requests. */
  enabled: () => boolean;
  /** A second model is configured for multi-line suggestions. */
  deepEnabled: () => boolean;
  /** Ask for a completion. Resolves to null when cancelled or when there is nothing to show. */
  request: (ctx: GhostContext, deep: boolean) => Promise<string | null>;
  /** Cancel the request in flight (the backend slot). */
  cancel: () => void;
  fastDelayMs?: number;
  deepDelayMs?: number;
}

export const FAST_DELAY_MS = 300;
export const DEEP_DELAY_MS = 750;

export class GhostScheduler {
  private seq = 0;
  private timers: ReturnType<typeof setTimeout>[] = [];
  private inflight = 0;

  constructor(
    private readonly o: GhostOptions,
    private readonly show: (text: string) => void,
  ) {}

  /** The user typed. `snapshot` is read when a timer fires, not now. */
  typed(snapshot: () => GhostContext | null): void {
    this.stop();
    if (!this.o.enabled()) return;
    const token = this.seq;
    this.timers.push(setTimeout(() => void this.run(token, false, snapshot), this.o.fastDelayMs ?? FAST_DELAY_MS));
    if (this.o.deepEnabled()) {
      this.timers.push(setTimeout(() => void this.run(token, true, snapshot), this.o.deepDelayMs ?? DEEP_DELAY_MS));
    }
  }

  /** Invalidate everything pending: cursor moved, focus left, standby, editor closed. */
  stop(): void {
    this.seq++;
    for (const t of this.timers) clearTimeout(t);
    this.timers = [];
    if (this.inflight > 0) this.o.cancel();
  }

  /** Timers or requests outstanding (for tests and the standby check). */
  get idle(): boolean {
    return this.timers.length === 0 && this.inflight === 0;
  }

  private async run(token: number, deep: boolean, snapshot: () => GhostContext | null): Promise<void> {
    this.timers.shift();
    if (token !== this.seq || !this.o.enabled()) return;
    const ctx = snapshot();
    if (!ctx || !ctx.prefix.trim()) return;
    this.inflight++;
    try {
      const text = await this.o.request(ctx, deep);
      if (text && token === this.seq && this.o.enabled()) this.show(text);
    } catch {
      // A refused or failed completion is silent: ghost text is optional.
    } finally {
      this.inflight--;
    }
  }
}

/** The next chunk for a partial accept: leading whitespace plus one word or one punctuation mark. */
export function nextWord(text: string): string {
  const m = /^\s*(?:[\p{L}\p{N}_]+|[^\p{L}\p{N}_\s])/u.exec(text);
  return m ? m[0] : text;
}

/**
 * What remains of a suggestion after the user typed `inserted` at its
 * position: the rest when they typed its beginning, otherwise null.
 */
export function typeThrough(suggestion: string, inserted: string): string | null {
  if (!inserted || !suggestion.startsWith(inserted) || suggestion.length === inserted.length) return null;
  return suggestion.slice(inserted.length);
}
