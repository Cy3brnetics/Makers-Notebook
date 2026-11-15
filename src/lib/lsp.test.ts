import { describe, expect, it } from "vitest";
import { Text } from "@codemirror/state";
import { offsetOf, toCm } from "./lsp";

describe("LSP positions", () => {
  const doc = Text.of(["int a;", "void f() {", "  x();", "}"]);
  it("maps line/character to offsets, clamping out-of-range values", () => {
    expect(offsetOf(doc, 0, 4)).toBe(4);
    expect(offsetOf(doc, 2, 2)).toBe(7 + 11 + 2);
    expect(offsetOf(doc, 2, 99)).toBe(7 + 11 + 6);
    expect(offsetOf(doc, 99, 0)).toBe(doc.line(4).from);
  });
  it("converts diagnostics", () => {
    const d = toCm(doc, [{ line: 2, character: 2, end_line: 2, end_character: 3, severity: "hint", message: "m", source: null }]);
    expect(d[0]).toMatchObject({ from: 20, to: 21, severity: "info", source: "clangd" });
  });
});
