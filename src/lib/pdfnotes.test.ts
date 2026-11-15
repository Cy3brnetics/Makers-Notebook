import { describe, expect, it } from "vitest";
import { dragRect, notesPath, parseNotes, serialize, toMarkdown } from "./pdfnotes";

describe("datasheet notes", () => {
  it("normalises drags", () => {
    expect(dragRect(0.5, 0.6, 0.2, 0.1)).toEqual([0.2, 0.1, 0.3, 0.5]);
    expect(dragRect(0.9, 0.9, 1.4, 1.2)).toEqual([0.9, 0.9, 0.09999999999999998, 0.09999999999999998]);
    expect(dragRect(0.5, 0.5, 0.501, 0.7)).toBeNull();
  });

  it("round-trips and drops bad entries", () => {
    const f = parseNotes(JSON.stringify({ notes: [
      { id: "b", page: 3, rect: [0.1, 0.5, 0.2, 0.1], color: "#fff", text: "Vdd max 3.6 V", created: "x" },
      { id: "a", page: 1, rect: [0.1, 0.2, 0.2, 0.1], text: "pinout" },
      { page: "2", rect: [0, 0, 1, 1] },
      { page: 2, rect: [0, 0, 1] },
    ] }), "docs/ds.pdf");
    expect(f.notes.map((n) => n.id)).toEqual(["b", "a"]);
    const again = parseNotes(serialize(f), "docs/ds.pdf");
    expect(again.notes.map((n) => n.page)).toEqual([1, 3]);
    expect(toMarkdown(again)).toBe("## Notes on ds.pdf\n\n- p.1: pinout\n- p.3: Vdd max 3.6 V\n");
    expect(parseNotes("not json", "x").notes).toEqual([]);
    expect(notesPath("a/b.pdf")).toBe("a/b.pdf.notes.json");
  });
});
