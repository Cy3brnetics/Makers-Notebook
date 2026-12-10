// Pure helpers for the vault / encrypted-note UI (no runes, unit-tested).

export const MIN_PASSPHRASE = 8;
export const IDLE_MINUTES_DEFAULT = 15;
export const IDLE_CHOICES = [5, 15, 30, 60];
const IDLE_KEY = "mn.secure.idle.v1";

/** Reason a new passphrase is not acceptable, or null. */
export function passphraseProblem(pass: string, confirm: string): string | null {
  if ([...pass].length < MIN_PASSPHRASE) return `Use at least ${MIN_PASSPHRASE} characters.`;
  if (pass !== confirm) return "The two entries do not match.";
  return null;
}

/** Reason a passphrase change can't go ahead, or null. */
export function changePassphraseProblem(old: string, next: string, confirm: string): string | null {
  if (!old) return "Enter the current passphrase.";
  const p = passphraseProblem(next, confirm);
  if (p) return p;
  if (old === next) return "The new passphrase must be different.";
  return null;
}

/** Reason a retention period (days) is not acceptable, or null. */
export function purgeDaysProblem(days: number): string | null {
  if (!Number.isInteger(days)) return "Use a whole number of days.";
  if (days < 1) return "Keep at least 1 day.";
  return null;
}

/** Recovery keys are shown as XXXX-XXXX-...; accept any spacing or case when typed back. */
export function normalizeRecoveryKey(s: string): string {
  return s.replace(/[\s-]/g, "").toUpperCase();
}

export function looksLikeRecoveryKey(s: string): boolean {
  return /^[A-Z2-7]{32}$/.test(normalizeRecoveryKey(s));
}

export function loadIdleMinutes(storage: Pick<Storage, "getItem"> | undefined = globalThis.localStorage): number {
  const n = Number(storage?.getItem(IDLE_KEY));
  return IDLE_CHOICES.includes(n) ? n : IDLE_MINUTES_DEFAULT;
}

export function saveIdleMinutes(m: number, storage: Pick<Storage, "setItem"> | undefined = globalThis.localStorage): void {
  storage?.setItem(IDLE_KEY, String(m));
}

interface Col<T> {
  id: number;
  below?: T;
}

/** Remove the columns whose ids are in `ids` from a strip; a stacked column takes its parent's place. */
export function removeColumns<T extends Col<T>>(cols: T[], ids: ReadonlySet<number>): T[] {
  const out: T[] = [];
  for (const c of cols) {
    let cur: T | undefined = c;
    while (cur && ids.has(cur.id)) cur = cur.below;
    if (!cur) continue;
    if (cur.below && ids.has(cur.below.id)) {
      let b: T | undefined = cur.below;
      while (b && ids.has(b.id)) b = b.below;
      cur = { ...cur, below: b };
    }
    out.push(cur);
  }
  return out;
}

/** Throttle for activity pings: true at most once per `everyMs`. */
export function makeThrottle(everyMs: number, now: () => number = Date.now): () => boolean {
  let last = -Infinity;
  return () => {
    const t = now();
    if (t - last < everyMs) return false;
    last = t;
    return true;
  };
}
