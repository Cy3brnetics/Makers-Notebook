import { describe, expect, it } from "vitest";
import { Text } from "@codemirror/state";
import { completionPrefix, hasLanguageServer, offsetOf, toCm } from "./lsp";
import { languageServerFor } from "./codeapi";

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
  it("names the file's server on diagnostics without a source, and keeps a given one", () => {
    const base = { line: 0, character: 0, end_line: 0, end_character: 3, severity: "error" as const, message: "m" };
    const d = toCm(doc, [{ ...base, source: null }, { ...base, source: "rustc" }], "rust-analyzer");
    expect(d.map((x) => x.source)).toEqual(["rust-analyzer", "rustc"]);
  });
});

describe("language server per file", () => {
  it("picks the server by extension", () => {
    expect(languageServerFor("src/main.c")).toBe("clangd");
    expect(languageServerFor("sketch/Blink.ino")).toBe("clangd");
    expect(languageServerFor("src-tauri/src/ai.rs")).toBe("rust-analyzer");
    expect(languageServerFor("src/lib/lsp.ts")).toBe("typescript-language-server");
    expect(languageServerFor("src/lib/state.svelte.ts")).toBe("typescript-language-server");
    expect(languageServerFor("vite.config.MJS")).toBe("typescript-language-server");
    expect(languageServerFor("src/App.svelte")).toBe("svelte-language-server");
    expect(languageServerFor("notes/todo.md")).toBeNull();
    expect(languageServerFor("some.rs/readme")).toBeNull();
    expect(languageServerFor(".rs")).toBeNull();
    expect(hasLanguageServer("src/App.svelte")).toBe(true);
    expect(hasLanguageServer("Makefile")).toBe(false);
  });
  it("finds the word to complete and member-access triggers", () => {
    expect(completionPrefix("  let x = spawn_bl")).toEqual({ word: "spawn_bl", trigger: false });
    expect(completionPrefix("  foo.")).toEqual({ word: "", trigger: true });
    expect(completionPrefix("  std::")).toEqual({ word: "", trigger: true });
    expect(completionPrefix("  p->")).toEqual({ word: "", trigger: true });
    expect(completionPrefix("  $state")).toEqual({ word: "$state", trigger: false });
    expect(completionPrefix("  x = ")).toEqual({ word: "", trigger: false });
  });
});
