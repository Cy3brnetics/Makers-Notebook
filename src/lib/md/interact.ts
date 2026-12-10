// Preview-side behaviour for rich Markdown: clicks, control changes and the
// view-only state (folded headings, chosen tabs) that survives re-renders.
// EditorColumn.svelte supplies a PreviewHost; every change to the note goes
// through host.setLine so it is one undoable, one-line edit.

import { copyText } from "../contextmenu.svelte";
import { parseValue } from "./expr";
import { setInputValue, setProgress } from "./fields";
import { parsePathHref } from "./rich";

export interface PreviewHost {
  lineCount(): number;
  lineText(n: number): string;
  setLine(n: number, text: string): void;
  openPath(path: string, line: number, column: number): void;
  editSketch(src: string): void;
  drawAt(line: number, nth: number): void;
}

/** View-only state kept across re-renders of the same note. */
export interface PreviewUi {
  folded: Set<string>;
  tabs: Map<string, number>;
}

export const newPreviewUi = (): PreviewUi => ({ folded: new Set(), tabs: new Map() });

/** Handle a click on a rich element. Returns true when it was one. */
export function richClick(e: MouseEvent, host: PreviewHost, ui: PreviewUi): boolean {
  const t = e.target as HTMLElement;
  const copy = t.closest<HTMLButtonElement>("button.mdcopy");
  if (copy) {
    e.preventDefault();
    const code = copy.parentElement?.querySelector("pre code, pre");
    void copyText(code?.textContent ?? "");
    copy.textContent = "Copied";
    setTimeout(() => (copy.textContent = "Copy"), 1200);
    return true;
  }
  const tab = t.closest<HTMLButtonElement>("button.mdtab");
  if (tab) {
    e.preventDefault();
    const box = tab.closest<HTMLElement>(".mdtabs");
    if (box) {
      const i = Number(tab.dataset.tab);
      selectTab(box, i);
      ui.tabs.set(box.dataset.line ?? "", i);
    }
    return true;
  }
  const fold = t.closest<HTMLButtonElement>("button.hfold");
  if (fold) {
    e.preventDefault();
    const h = fold.parentElement as HTMLElement;
    const key = headingKey(h);
    if (ui.folded.has(key)) ui.folded.delete(key);
    else ui.folded.add(key);
    applyFolds(h.parentElement as HTMLElement, ui);
    return true;
  }
  const prog = t.closest<HTMLElement>(".mdprog[data-kind=progress]");
  if (prog) {
    e.preventDefault();
    const r = prog.getBoundingClientRect();
    const frac = Math.round(((e.clientX - r.left) / Math.max(1, r.width)) * 20) / 20; // 5 % steps
    const n = Number(prog.dataset.line);
    if (n >= 0 && n < host.lineCount()) {
      const next = setProgress(host.lineText(n), Number(prog.dataset.nth ?? 0), frac);
      if (next !== null) host.setLine(n, next);
    }
    return true;
  }
  const edit = t.closest<HTMLButtonElement>("button.sketch-edit");
  if (edit) {
    e.preventDefault();
    host.editSketch(edit.dataset.sketch ?? "");
    return true;
  }
  const draw = t.closest<HTMLButtonElement>("button.mddraw");
  if (draw) {
    e.preventDefault();
    host.drawAt(Number(draw.dataset.line), Number(draw.dataset.nth ?? 0));
    return true;
  }
  const ref = t.closest<HTMLAnchorElement>("a.pathref");
  if (ref) {
    e.preventDefault();
    const p = parsePathHref(ref.getAttribute("href") ?? "");
    if (p) host.openPath(p.path, p.line, p.column);
    return true;
  }
  // Controls handle themselves (change events); don't treat the click as anything else.
  return !!t.closest(".mdin");
}

/** Slider drags show the value live; the note is written on release. */
export function richInput(e: Event): void {
  const el = e.target as HTMLInputElement;
  if (el.type !== "range") return;
  const out = el.parentElement?.querySelector("output");
  if (out) out.textContent = el.value;
}

/** A control changed: write its value into its own `= value`. */
export function richChange(e: Event, host: PreviewHost): void {
  const el = e.target as HTMLInputElement | HTMLSelectElement;
  const box = el.closest<HTMLElement>(".mdin");
  if (!box) return;
  const kind = box.dataset.kind ?? "";
  const name = box.dataset.name ?? "";
  let value: string;
  if (kind === "toggle") value = (el as HTMLInputElement).checked ? "on" : "off";
  else value = el.value.trim();
  if (kind === "number" && parseValue(value) === null) {
    box.classList.add("bad");
    return;
  }
  const n = Number(box.dataset.line);
  const tryLine = (i: number) => {
    const next = setInputValue(host.lineText(i), kind, name, value);
    if (next === null) return false;
    if (next !== host.lineText(i)) host.setLine(i, next);
    return true;
  };
  if (n >= 0 && n < host.lineCount() && tryLine(n)) return;
  // The mapping missed (unusual nesting): the first control with that name.
  for (let i = 0; i < host.lineCount(); i++) if (tryLine(i)) return;
}

function selectTab(box: HTMLElement, i: number): void {
  for (const b of box.querySelectorAll<HTMLButtonElement>(":scope > .mdtabbar > .mdtab")) {
    const on = Number(b.dataset.tab) === i;
    b.classList.toggle("on", on);
    b.setAttribute("aria-selected", String(on));
  }
  for (const p of box.querySelectorAll<HTMLElement>(":scope > .mdtabpanel")) p.hidden = Number(p.dataset.tab) !== i;
}

const headingKey = (h: HTMLElement) => `${h.tagName}:${(h.textContent ?? "").replace(/^[▾▸]\s*/, "").replace(/\s*\d+\/\d+$/, "").trim()}`;
const level = (el: Element) => (/^H[1-6]$/.test(el.tagName) ? Number(el.tagName[1]) : 0);

function applyFolds(root: HTMLElement, ui: PreviewUi): void {
  const kids = Array.from(root.children) as HTMLElement[];
  for (const el of kids) {
    if (!el.dataset.mnFoldHidden) continue;
    el.hidden = false;
    delete el.dataset.mnFoldHidden;
  }
  let hideBelow = 0; // hide siblings until a heading at or above this level
  for (const el of kids) {
    const lv = level(el);
    if (lv && hideBelow && lv <= hideBelow) hideBelow = 0;
    if (hideBelow) {
      if (!el.hidden) {
        el.hidden = true;
        el.dataset.mnFoldHidden = "1";
      }
      continue;
    }
    if (!lv) continue;
    const folded = ui.folded.has(headingKey(el));
    el.classList.toggle("folded", folded);
    const btn = el.querySelector<HTMLButtonElement>(":scope > button.hfold");
    if (btn) {
      btn.textContent = folded ? "▸" : "▾";
      btn.setAttribute("aria-expanded", String(!folded));
    }
    if (folded) hideBelow = lv;
  }
}

/** After each render: fold carets on top-level headings, restore folds and chosen tabs. */
export function decorate(root: HTMLElement, ui: PreviewUi): void {
  const kids = Array.from(root.children);
  kids.forEach((h, i) => {
    if (!level(h) || h.querySelector(":scope > button.hfold")) return;
    const next = kids[i + 1];
    if (!next || (level(next) && level(next) <= level(h))) return; // nothing to fold
    const b = document.createElement("button");
    b.className = "hfold";
    b.tabIndex = -1;
    b.title = "Fold or unfold this section (view only; the note is not changed)";
    b.textContent = "▾";
    h.prepend(b);
  });
  applyFolds(root, ui);
  for (const box of root.querySelectorAll<HTMLElement>(".mdtabs")) {
    const i = ui.tabs.get(box.dataset.line ?? "");
    if (i !== undefined) selectTab(box, i);
  }
}
