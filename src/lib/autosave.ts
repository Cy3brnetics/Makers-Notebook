// Editor autosave: on by default. Settings are per user (localStorage),
// not per project.

export interface AutosaveSettings {
  enabled: boolean;
  /** Pause after the last keystroke before saving. */
  delayMs: number;
}

export const AUTOSAVE_DEFAULTS: AutosaveSettings = { enabled: true, delayMs: 1000 };
export const AUTOSAVE_DELAYS = [500, 1000, 2000, 5000];
const KEY = "mn.autosave.v1";

export function loadAutosave(storage: Pick<Storage, "getItem"> | undefined = globalThis.localStorage): AutosaveSettings {
  try {
    const v = JSON.parse(storage?.getItem(KEY) ?? "null");
    if (v && typeof v === "object") {
      return {
        enabled: typeof v.enabled === "boolean" ? v.enabled : AUTOSAVE_DEFAULTS.enabled,
        delayMs: AUTOSAVE_DELAYS.includes(v.delayMs) ? v.delayMs : AUTOSAVE_DEFAULTS.delayMs,
      };
    }
  } catch {
    /* defaults */
  }
  return { ...AUTOSAVE_DEFAULTS };
}

export function saveAutosave(s: AutosaveSettings, storage: Pick<Storage, "setItem"> | undefined = globalThis.localStorage): void {
  storage?.setItem(KEY, JSON.stringify(s));
}

/** Runs `fn` once, `delay()` ms after the last `schedule()`. */
export class Debouncer {
  private timer: ReturnType<typeof setTimeout> | null = null;
  constructor(
    private fn: () => void,
    private delay: () => number,
  ) {}

  schedule(): void {
    this.cancel();
    this.timer = setTimeout(() => {
      this.timer = null;
      this.fn();
    }, this.delay());
  }

  get pending(): boolean {
    return this.timer !== null;
  }

  /** Run now if scheduled. */
  flush(): void {
    if (this.timer === null) return;
    this.cancel();
    this.fn();
  }

  cancel(): void {
    if (this.timer !== null) clearTimeout(this.timer);
    this.timer = null;
  }
}
