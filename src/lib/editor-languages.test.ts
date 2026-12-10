// Which grammar an editor gets: real grammars for known languages, the
// standard-syntax fallback for everything else, and per-block grammars in
// Markdown fences.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { EditorState, type Extension } from "@codemirror/state";
import { ensureSyntaxTree, language, syntaxTree } from "@codemirror/language";
import { isLazyLanguage, LANGUAGE_NAMES, languageExtension, languageFor, loadLanguage, resolveEditorLanguage, withGenericFallback } from "./editor";
import { fenceLanguage, resolveFence, type FenceTarget } from "./editor/fences";
import { COMMON_LANGUAGES, detectLanguage, resolveLanguage, setOverride } from "./langdetect";

const stateWith = (ext: Extension, doc = "x = 1") => EditorState.create({ doc, extensions: ext });
const nameOf = (ext: Extension, doc?: string) => stateWith(ext, doc).facet(language)?.name ?? null;

describe("fallback selection", () => {
  it("gives unknown files the standard-syntax language", () => {
    expect(languageFor("firmware/notes.weird")).toBe("plain");
    expect(detectLanguage("notes.txt", "just words here")).toEqual({ id: "plain", by: "none" });
    expect(nameOf(languageExtension("plain", { doc: "# comment\nkey = 1\n" }))).toBe("generic");
    expect(LANGUAGE_NAMES.plain).toBe("Standard syntax");
  });

  it("keeps a Plain text choice truly plain", () => {
    expect(LANGUAGE_NAMES.text).toBe("Plain text");
    expect(isLazyLanguage("text")).toBe(false);
    expect(nameOf(languageExtension("text"))).toBeNull();
    expect(COMMON_LANGUAGES[0]).toBe("text");
    expect(COMMON_LANGUAGES).toContain("plain");
  });

  it("keeps real grammars for known languages", async () => {
    expect(nameOf(languageExtension("cpp"))).toBe("cpp");
    expect(nameOf(languageExtension("scad"))).toBe("cpp");
    expect(nameOf(languageExtension("markdown"))).toBe("markdown");
    expect(nameOf(await resolveEditorLanguage("rust"))).toBe("rust");
    expect(nameOf(await resolveEditorLanguage("python"))).toBe("python");
    expect(nameOf(await resolveEditorLanguage("plain", { doc: "a = 1" }))).toBe("generic");
    expect(nameOf(await resolveEditorLanguage("text"))).toBeNull();
    const ext = await loadLanguage("go");
    expect(nameOf(ext)).toBe("go");
  });

  it("falls back to standard syntax when a grammar cannot load", async () => {
    const warn = vi.spyOn(console, "warn").mockImplementation(() => undefined);
    expect(nameOf(await withGenericFallback(Promise.reject(new Error("chunk offline")), { doc: "x" }))).toBe("generic");
    warn.mockRestore();
  });

  describe("with the chip's override", () => {
    const store = new Map<string, string>();
    beforeEach(() => {
      store.clear();
      vi.stubGlobal("localStorage", {
        getItem: (k: string) => store.get(k) ?? null,
        setItem: (k: string, v: string) => void store.set(k, String(v)),
        removeItem: (k: string) => void store.delete(k),
      });
    });
    afterEach(() => vi.unstubAllGlobals());

    it("respects setOverride", () => {
      const path = "notes/scope.weird";
      setOverride(path, "text");
      expect(resolveLanguage(path, "a = 1")).toEqual({ id: "text", by: "override" });
      expect(nameOf(languageExtension(resolveLanguage(path, "a = 1").id))).toBeNull();
      setOverride(path, "plain");
      expect(resolveLanguage(path, "a = 1")).toEqual({ id: "plain", by: "override" });
      expect(nameOf(languageExtension("plain", { doc: "a = 1" }))).toBe("generic");
      setOverride(path, "rust");
      expect(resolveLanguage(path, "a = 1").id).toBe("rust");
      setOverride(path, null);
      expect(resolveLanguage(path, "a = 1")).toEqual({ id: "plain", by: "none" });
    });
  });
});

describe("Markdown fence info strings", () => {
  const cases: [string, FenceTarget][] = [
    ["js", { kind: "lang", id: "javascript" }],
    ["javascript", { kind: "lang", id: "javascript" }],
    ["ts", { kind: "lang", id: "typescript" }],
    ["tsx", { kind: "lang", id: "tsx" }],
    ["py", { kind: "lang", id: "python" }],
    ["python", { kind: "lang", id: "python" }],
    ["Python", { kind: "lang", id: "python" }],
    ["python {run}", { kind: "lang", id: "python" }],
    ["python{run}", { kind: "lang", id: "python" }],
    ["{.python .numberLines}", { kind: "lang", id: "python" }],
    ["c", { kind: "lang", id: "cpp" }],
    ["cpp", { kind: "lang", id: "cpp" }],
    ["c++", { kind: "lang", id: "cpp" }],
    ["ino", { kind: "lang", id: "cpp" }],
    ["arduino", { kind: "lang", id: "cpp" }],
    ["rs", { kind: "lang", id: "rust" }],
    ["rust", { kind: "lang", id: "rust" }],
    ["sh", { kind: "lang", id: "shell" }],
    ["bash", { kind: "lang", id: "shell" }],
    ["zsh", { kind: "lang", id: "shell" }],
    ["shell", { kind: "lang", id: "shell" }],
    ["console", { kind: "lang", id: "shell" }],
    ["json", { kind: "lang", id: "json" }],
    ["yaml", { kind: "lang", id: "yaml" }],
    ["yml", { kind: "lang", id: "yaml" }],
    ["toml", { kind: "lang", id: "toml" }],
    ["ini", { kind: "lang", id: "ini" }],
    ["html", { kind: "lang", id: "html" }],
    ["css", { kind: "lang", id: "css" }],
    ["svelte", { kind: "lang", id: "svelte" }],
    ["scad", { kind: "lang", id: "scad" }],
    ["openscad", { kind: "lang", id: "scad" }],
    ["sql", { kind: "lang", id: "sql" }],
    ["diff", { kind: "lang", id: "diff" }],
    ["patch", { kind: "lang", id: "diff" }],
    ["lua", { kind: "lang", id: "lua" }],
    ["go", { kind: "lang", id: "go" }],
    ["java", { kind: "lang", id: "java" }],
    ["kotlin", { kind: "lang", id: "kotlin" }],
    ["kt", { kind: "lang", id: "kotlin" }],
    ["cmake", { kind: "lang", id: "cmake" }],
    ["dockerfile", { kind: "lang", id: "dockerfile" }],
    ["markdown", { kind: "lang", id: "markdown" }],
    ["md", { kind: "lang", id: "markdown" }],
    ["tabs", { kind: "lang", id: "markdown" }],
    ["makefile", { kind: "generic", hint: "makefile" }],
    ["nim", { kind: "generic", hint: "nim" }],
    ["mermaid", { kind: "generic", hint: "mermaid" }],
    ["gcode", { kind: "generic", hint: "gcode" }],
    ["", { kind: "auto" }],
    ["text", { kind: "plain" }],
    ["txt", { kind: "plain" }],
    ["plaintext", { kind: "plain" }],
    ["output", { kind: "plain" }],
  ];
  it.each(cases)("%s", (info, want) => {
    expect(resolveFence(info)).toEqual(want);
  });

  it("maps each to a parser for the editor", () => {
    expect(fenceLanguage("cpp")?.name).toBe("cpp");
    expect(fenceLanguage("py")?.name).toBe("python");
    expect(fenceLanguage("text")?.name).toBe("text");
    expect(fenceLanguage("nim")?.name).toBe("generic");
  });
});

describe("Markdown editor, by blocks", () => {
  const md = (doc: string) => {
    const state = stateWith(languageExtension("markdown"), doc);
    ensureSyntaxTree(state, state.doc.length, 5000);
    return state;
  };
  const nodeAt = (state: EditorState, word: string) => syntaxTree(state).resolveInner(state.doc.toString().indexOf(word) + 1, 1).name;

  it("highlights known languages with their own grammar", () => {
    const s = md("Text\n\n```cpp\nint main() { return 0; }\n```\n");
    expect(nodeAt(s, "int")).toBe("PrimitiveType");
  });

  it("loads lazy grammars for their fences", async () => {
    await loadLanguage("python");
    const s = md("```python\ndef area(r):\n    return 3.14 * r\n```\n");
    expect(nodeAt(s, "def")).toBe("def");
    expect(nodeAt(s, "3.14")).toBe("Number");
  });

  it("uses standard syntax for unknown info strings", () => {
    const s = md("```nim\nproc greet() = echo \"hi\" # note\n```\n");
    expect(nodeAt(s, "proc")).toMatch(/Keyword$/);
    expect(nodeAt(s, '"hi"')).toBe("string");
    expect(nodeAt(s, "# note")).toBe("lineComment");
  });

  it("detects unlabeled fences from their content, else standard syntax", () => {
    const c = md("```\n#include <stdio.h>\nint main(void) {}\n```\n");
    expect(nodeAt(c, "int")).toBe("PrimitiveType");
    const g = md("```\nwhile ready do step(42)\n```\n");
    expect(nodeAt(g, "while")).toBe("controlKeyword");
    expect(nodeAt(g, "42")).toBe("number");
  });

  it("leaves text fences plain", () => {
    const s = md("```text\nif this were code = 42\n```\n");
    expect(["Document", "CodeText", "FencedCode"]).toContain(nodeAt(s, "if"));
  });

  it("styles YAML front matter and $$ math $$ blocks", () => {
    const s = md("---\ntitle: Motor driver\nrpm: 3000\n---\n# Heading\n\n$$\nE = mc^2 \\cdot k\n$$\n");
    const top: string[] = [];
    for (let c = syntaxTree(s).topNode.firstChild; c; c = c.nextSibling) top.push(c.name);
    expect(top).toEqual(["FrontMatter", "ATXHeading1", "MathBlock"]);
    expect(nodeAt(s, "title")).toBe("propertyName");
    expect(nodeAt(s, "3000")).toBe("number");
    expect(nodeAt(s, "\\cdot")).toBe("keyword");
    const rule = md("---\nJust a rule above some text\n");
    expect(syntaxTree(rule).topNode.firstChild?.name).toBe("HorizontalRule");
  });
});
