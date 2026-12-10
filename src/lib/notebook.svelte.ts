// Executable Markdown cells (Phase 12, ADR 0023): run a cell, ask the user to
// approve a note's capabilities, keep track of which cells are running.
import { compileNotebookTypeScript } from "./notebookTypeScript";
import { executionOrder } from "./notebookGraph";
import { invoke } from "@tauri-apps/api/core";
import { errorText, toast } from "./state.svelte";

export interface NbCell { index: number; deps: string[]; id: string; lang: string; code: string; line: number; end: number; output: [number, number] | null; timeout: number | null }
export interface NbKnownCap { cap: string; meaning: string; refused: boolean }
export interface NbInfo { cells: NbCell[]; declared: string[]; approved: string[] | null; known: NbKnownCap[]; sandbox: boolean; running: string[] }
type Check =
  | { kind: "ok" }
  | { kind: "needs_approval"; caps: string[] }
  | { kind: "missing"; cap: string }
  | { kind: "unknown"; cap: string }
  | { kind: "refused"; cap: string };
export interface NbRunResult { check: Check; output: { ok: boolean; ms: number; text: string } | null; text: string | null; cell_id: string | null }

export const nbApi = {
  info: (path: string, text: string) => invoke<NbInfo>("nb_info", { path, text }),
  run: (path: string, text: string, index: number, compiled?: Awaited<ReturnType<typeof compileNotebookTypeScript>>) => invoke<NbRunResult>("nb_run", { path, text, index, compiled }),
  approve: (path: string, caps: string[]) => invoke<void>("nb_approve", { path, caps }),
  revoke: (path: string) => invoke<void>("nb_revoke", { path }),
  restart: (path: string) => invoke<void>("nb_restart", { path }),
  clear: (text: string) => invoke<string>("nb_clear", { text }),
};

/** The capability prompt (NotebookCapsPrompt.svelte shows the first one). */
export const capsPrompt = $state<{ queue: { note: string; caps: NbKnownCap[]; resolve: (ok: boolean) => void }[] }>({ queue: [] });

export function askCaps(note: string, caps: string[], known: NbKnownCap[]): Promise<boolean> {
  return new Promise((resolve) => {
    const list = caps.map((c) => known.find((k) => k.cap === c) ?? { cap: c, meaning: "unknown capability", refused: true });
    capsPrompt.queue = [...capsPrompt.queue, { note, caps: list, resolve }];
  });
}

export function answerCaps(ok: boolean): void {
  const [first, ...rest] = capsPrompt.queue;
  capsPrompt.queue = rest;
  first?.resolve(ok);
}

/** Lines of cells currently running, per note (for the Run buttons). */
export const nbRunning = $state<Record<string, number[]>>({});

const why: Record<string, (c: string) => string> = {
  missing: (c) => `This cell needs the \`${c}\` capability. Add it to the note's front matter: caps: [${c}]`,
  unknown: (c) => `\`${c}\` is not a capability this app knows.`,
  refused: (c) => `\`${c}\` can't be granted to notebook cells: automation never drives hardware outputs.`,
};

/**
 * Run the cell whose fence starts at `line`. `get`/`set` read and replace
 * the editor's text (the output is written into the note).
 */
export async function runCellAt(path: string, line: number, get: () => string, set: (t: string) => void): Promise<boolean> {
  const text = get();
  let info: NbInfo;
  try {
    info = await nbApi.info(path, text);
  } catch (e) {
    toast(errorText(e), "error", 8000);
    return false;
  }
  const cell = info.cells.find((c) => c.line === line);
  if (!cell) {
    toast("This block is not a runnable cell here (cells inside lists or quotes don't run).", "error");
    return false;
  }
  return runSequence(path, info, text, get, set, cell.index);
}

export async function runCell(path: string, index: number, info: NbInfo, get: () => string, set: (t: string) => void): Promise<boolean> {
  const line = info.cells[index]?.line ?? -1;
  nbRunning[path] = [...(nbRunning[path] ?? []), line];
  try {
    const source = get();
    const cell = info.cells[index];
    const compiled = !import.meta.env.MN_WEB && cell && ["ts", "typescript"].includes(cell.lang) ? await compileNotebookTypeScript(cell.code) : undefined;
    let r = await nbApi.run(path, source, index, compiled);
    if (r.check.kind === "needs_approval") {
      if (!(await askCaps(path, r.check.caps, info.known))) return false;
      if (get() !== source) throw Error("Note changed during approval.");
      await nbApi.approve(path, r.check.caps);
      r = await nbApi.run(path, source, index, compiled);
    }
    if (r.check.kind !== "ok") {
      toast(r.check.kind === "needs_approval" ? "Not approved." : why[r.check.kind](r.check.cap), "error", 10000);
      return false;
    }
    if (get() !== source) throw Error("Note changed during execution. Run the cell again.");
    if (r.text != null) set(r.text);
    return r.output?.ok ?? false;
  } catch (e) {
    toast(errorText(e), "error", 10000);
    return false;
  } finally {
    nbRunning[path] = (nbRunning[path] ?? []).filter((l) => l !== line);
  }
}

async function runSequence(path: string, first: NbInfo, source: string, get: () => string, set: (t: string) => void, start?: number): Promise<boolean> {
  try {
    const order = executionOrder(first.cells, start);
    let current = source;
    for (const i of order) {
      const info = current === source ? first : await nbApi.info(path, current);
      if (get() !== current) throw Error("Note changed during execution.");
      if (!(await runCell(path, i, info, get, t => { current = t; set(t); }))) return false;
    }
    return true;
  } catch (e) {
    toast(errorText(e), "error");
    return false;
  }
}

export async function runAll(path: string, get: () => string, set: (t: string) => void): Promise<void> {
  const source = get();
  const info = await nbApi.info(path, source);
  if (await runSequence(path, info, source, get, set)) toast(`Ran ${info.cells.length} cells.`, "ok");
}
