// Datasheet annotations (Phase 10): highlight boxes with notes on PDF pages,
// saved next to the PDF as `<file>.pdf.notes.json` so they travel with the
// project and show up in version control. Rects are fractions of the page
// (0–1, origin top left) so they survive any zoom.

export interface PdfNote {
  id: string;
  page: number;
  rect: [number, number, number, number];
  color: string;
  text: string;
  created: string;
}

export interface NotesFile {
  version: 1;
  pdf: string;
  notes: PdfNote[];
}

export const COLORS = ["#facc15", "#22d3ee", "#f472b6", "#a3e635"];

export const notesPath = (pdf: string): string => `${pdf}.notes.json`;

const clamp = (v: number) => Math.min(1, Math.max(0, v));

/** Normalise a drag (any direction) to [x, y, w, h] inside the page; null if it is a click, not a box. */
export function dragRect(x0: number, y0: number, x1: number, y1: number, min = 0.005): [number, number, number, number] | null {
  const [a, b, c, d] = [clamp(Math.min(x0, x1)), clamp(Math.min(y0, y1)), clamp(Math.max(x0, x1)), clamp(Math.max(y0, y1))];
  return c - a < min || d - b < min ? null : [a, b, c - a, d - b];
}

/** Read a notes file, dropping malformed entries rather than failing. */
export function parseNotes(text: string | null | undefined, pdf: string): NotesFile {
  const out: NotesFile = { version: 1, pdf, notes: [] };
  if (!text) return out;
  let j: unknown;
  try {
    j = JSON.parse(text);
  } catch {
    return out;
  }
  const raw = (j as { notes?: unknown })?.notes;
  if (!Array.isArray(raw)) return out;
  for (const n of raw) {
    const r = n?.rect;
    if (typeof n?.page !== "number" || !Array.isArray(r) || r.length !== 4 || !r.every((x: unknown) => typeof x === "number" && Number.isFinite(x))) continue;
    out.notes.push({
      id: typeof n.id === "string" ? n.id : newId(),
      page: Math.max(1, Math.floor(n.page)),
      rect: [clamp(r[0]), clamp(r[1]), clamp(r[2]), clamp(r[3])],
      color: typeof n.color === "string" ? n.color : COLORS[0],
      text: typeof n.text === "string" ? n.text : "",
      created: typeof n.created === "string" ? n.created : "",
    });
  }
  return out;
}

export function serialize(f: NotesFile): string {
  const notes = [...f.notes].sort((a, b) => a.page - b.page || a.rect[1] - b.rect[1] || a.rect[0] - b.rect[0]);
  return JSON.stringify({ version: 1, pdf: f.pdf, notes }, null, 2) + "\n";
}

export function newId(): string {
  return Math.random().toString(36).slice(2, 10);
}

/** Notes as a Markdown list (for pasting into a project note). */
export function toMarkdown(f: NotesFile): string {
  const lines = [`## Notes on ${f.pdf.split("/").pop()}`, ""];
  for (const n of [...f.notes].sort((a, b) => a.page - b.page || a.rect[1] - b.rect[1])) lines.push(`- p.${n.page}: ${n.text.trim() || "(highlight)"}`);
  return lines.join("\n") + "\n";
}
