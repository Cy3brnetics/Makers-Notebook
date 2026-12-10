import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { DESIGNS, designById, nextDesign, resolveDesign } from "./design.svelte";

describe("designs", () => {
  it("falls back to classic for unknown or missing stored values", () => {
    expect(resolveDesign(null)).toBe("classic");
    expect(resolveDesign("nope")).toBe("classic");
    expect(resolveDesign(3)).toBe("classic");
    expect(resolveDesign("paper")).toBe("paper");
  });

  it("has unique ids and classic first", () => {
    const ids = DESIGNS.map((d) => d.id);
    expect(new Set(ids).size).toBe(ids.length);
    expect(ids[0]).toBe("classic");
    expect(designById("blueprint").tree).toBe("right");
  });

  it("cycles in both directions and wraps", () => {
    const first = DESIGNS[0].id;
    const last = DESIGNS[DESIGNS.length - 1].id;
    expect(nextDesign(first)).toBe(DESIGNS[1].id);
    expect(nextDesign(last)).toBe(first);
    expect(nextDesign(first, -1)).toBe(last);
  });

  it("preboot.js knows every design, its scheme and its chassis colour", () => {
    const js = readFileSync(new URL("../../public/preboot.js", import.meta.url), "utf8");
    const table = (name: string) => js.match(new RegExp(`var ${name} = \\{([^}]*)\\}`))![1];
    for (const d of DESIGNS) {
      const entry = new RegExp(`\\b${d.id}: "${d.swatch[0]}"`);
      expect(table(d.scheme === "light" ? "light" : "bg"), d.id).toMatch(entry);
    }
  });
});
