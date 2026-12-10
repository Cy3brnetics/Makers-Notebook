// Structure tints: faint bands for functions, classes and Markdown sections.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { EditorSelection, EditorState, type Extension } from "@codemirror/state";
import { ensureSyntaxTree } from "@codemirror/language";
import { languageExtension, resolveEditorLanguage, type LanguageId } from "./editor";
import {
  codeBlocks,
  cursorBlock,
  markdownOutline,
  readTintLevel,
  setStructureTintLevel,
  structureLineClasses,
  structureTintLevel,
  TINT_KEY,
} from "./editor/structure";

async function stateFor(id: LanguageId, doc: string, cursorLine = 1): Promise<EditorState> {
  const ext: Extension = await resolveEditorLanguage(id, { doc });
  let state = EditorState.create({ doc, extensions: ext });
  const line = state.doc.line(Math.min(cursorLine, state.doc.lines));
  state = state.update({ selection: EditorSelection.cursor(line.from + Math.min(2, line.length)) }).state;
  ensureSyntaxTree(state, state.doc.length, 20_000);
  return state;
}
const blocks = (s: EditorState) => codeBlocks(s, 1, s.doc.lines).map((b) => [b.startLine, b.endLine, b.depth]);
const all = (s: EditorState) => [{ from: 0, to: s.doc.length }];
const classesOf = (m: Map<number, string>, line: number) => (m.get(line) ?? "").split(" ").filter(Boolean);

describe("blocks from the syntax tree", () => {
  it("JavaScript", async () => {
    const s = await stateFor("javascript", "function outer() {\n  class Inner {\n    method() {\n      return 1;\n    }\n  }\n}\nconst f = () => 1;\n");
    expect(blocks(s)).toEqual([
      [1, 7, 1],
      [2, 6, 2],
      [3, 5, 3],
    ]);
  });

  it("Python, with decorators kept on their function", async () => {
    const s = await stateFor("python", "class A:\n    def f(self):\n        return 1\n\n@dec\ndef g():\n    return 2\n");
    expect(blocks(s)).toEqual([
      [1, 3, 1],
      [2, 3, 2],
      [5, 7, 1],
    ]);
  });

  it("C++", async () => {
    const s = await stateFor("cpp", "namespace n {\nstruct S {\n  int f() {\n    return 1;\n  }\n};\n}\n");
    expect(blocks(s)).toEqual([
      [1, 7, 1],
      [2, 6, 2],
      [3, 5, 3],
    ]);
  });

  it("Rust", async () => {
    const s = await stateFor("rust", "mod m {\n    impl S {\n        fn f() {\n            let x = 1;\n        }\n    }\n}\n");
    expect(blocks(s)).toEqual([
      [1, 7, 1],
      [2, 6, 2],
      [3, 5, 3],
    ]);
  });

  it("caps the depth at three", async () => {
    const doc = "function a() {\n function b() {\n  function c() {\n   function d() {\n    function e() {\n     x();\n    }\n   }\n  }\n }\n}\n";
    const s = await stateFor("javascript", doc);
    const m = structureLineClasses(s, all(s), "subtle");
    expect(classesOf(m, 6)).toContain("cm-mn-b3");
    expect([...m.values()].join(" ")).not.toMatch(/cm-mn-b[4-9]/);
  });
});

describe("blocks by heuristics", () => {
  const braces = "public class A {\n  void f() {\n    if (x) {\n      y();\n    }\n  }\n}\n";

  it("brace languages: only definitions count", async () => {
    expect(blocks(await stateFor("plain", braces))).toEqual([
      [1, 7, 1],
      [2, 6, 2],
    ]);
    expect(blocks(await stateFor("java", braces))).toEqual([
      [1, 7, 1],
      [2, 6, 2],
    ]);
  });

  it("Allman braces", async () => {
    expect(blocks(await stateFor("plain", "void f()\n{\n  x();\n}\n"))).toEqual([[1, 4, 1]]);
  });

  it("ignores braces in strings and comments", async () => {
    const s = await stateFor("plain", 'void f() {\n  s = "}";\n  // }\n}\nint g() {\n  return 1;\n}\n');
    expect(blocks(s)).toEqual([
      [1, 4, 1],
      [5, 7, 1],
    ]);
  });

  it("indentation languages", async () => {
    const s = await stateFor("plain", "proc f() =\n  echo 1\n  if x:\n    y\n\nproc g() =\n  z\n");
    expect(blocks(s)).toEqual([
      [1, 4, 1],
      [6, 7, 1],
    ]);
  });

  it("begin…end languages", async () => {
    const doc = "def f\n  if x\n    y\n  end\nend\nputs 1\n";
    expect(blocks(await stateFor("plain", doc))).toEqual([[1, 5, 1]]);
    expect(blocks(await stateFor("ruby", doc))).toEqual([[1, 5, 1]]);
  });

  it("[sections] in config files", async () => {
    expect(blocks(await stateFor("plain", "[a]\nk = 1\n\n[b]\nk = 2\n"))).toEqual([
      [1, 2, 1],
      [4, 5, 1],
    ]);
  });
});

describe("Markdown structure", () => {
  const doc = "# A\ntext\n## B\nmore\n### C\nx\n## D\ny\n# E\nz\n";

  it("sections run to the next heading of the same or higher level", async () => {
    const s = await stateFor("markdown", doc);
    expect(markdownOutline(s).sections.map((x) => [x.level, x.startLine, x.endLine])).toEqual([
      [1, 1, 8],
      [2, 3, 6],
      [3, 5, 6],
      [2, 7, 8],
      [1, 9, 10],
    ]);
    const m = structureLineClasses(s, all(s), "subtle");
    expect(classesOf(m, 2)).toContain("cm-mn-s1");
    expect(classesOf(m, 4)).toContain("cm-mn-s2");
    expect(classesOf(m, 6)).toContain("cm-mn-s3");
    expect(classesOf(m, 8)).toContain("cm-mn-s2");
    expect(classesOf(m, 10)).toContain("cm-mn-s1");
    expect(classesOf(m, 3)).toContain("cm-mn-h2");
  });

  it("tells block kinds apart", async () => {
    const src = "---\ntitle: x\n---\nPara one\nline two\n\n- item\n- item\n\n> quote\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n```js\nx\n```\n\n$$\nx\n$$\n";
    const s = await stateFor("markdown", src);
    expect(markdownOutline(s).blocks.map((b) => [b.kind, b.startLine, b.endLine])).toEqual([
      ["front", 1, 3],
      ["p", 4, 5],
      ["list", 7, 8],
      ["quote", 10, 10],
      ["table", 12, 14],
      ["code", 16, 18],
      ["math", 20, 22],
    ]);
    const m = structureLineClasses(s, all(s), "subtle");
    expect(classesOf(m, 13)).toContain("cm-mn-m-table");
    expect(classesOf(m, 17)).toContain("cm-mn-m-code");
  });

  it("emphasises the section and block under the cursor", async () => {
    const s = await stateFor("markdown", doc, 4);
    const m = structureLineClasses(s, all(s), "subtle");
    for (const l of [3, 4, 5, 6]) expect(classesOf(m, l)).toContain("cm-mn-scur");
    for (const l of [1, 2, 7, 8]) expect(classesOf(m, l)).not.toContain("cm-mn-scur");
    expect(classesOf(m, 4)).toContain("cm-mn-mcur");
    expect(classesOf(m, 6)).not.toContain("cm-mn-mcur");
  });
});

describe("the cursor's block", () => {
  it("is the innermost block around the cursor", async () => {
    const s = await stateFor("javascript", "function outer() {\n  class Inner {\n    method() {\n      return 1;\n    }\n  }\n}\n", 4);
    expect(cursorBlock(s)).toMatchObject({ startLine: 3, endLine: 5 });
    const m = structureLineClasses(s, all(s), "subtle");
    for (const l of [3, 4, 5]) expect(classesOf(m, l)).toContain("cm-mn-bcur");
    for (const l of [1, 2, 6, 7]) expect(classesOf(m, l)).not.toContain("cm-mn-bcur");
  });

  it("works for heuristic blocks too", async () => {
    const s = await stateFor("plain", "void f() {\n  a();\n}\nvoid g() {\n  b();\n}\n", 5);
    expect(cursorBlock(s)).toMatchObject({ startLine: 4, endLine: 6 });
  });
});

describe("decorations", () => {
  it("cover only the visible ranges", async () => {
    const doc = Array.from({ length: 300 }, (_, i) => `function f${i}() {\n  return ${i};\n}`).join("\n");
    for (const id of ["javascript", "plain"] as const) {
      const s = await stateFor(id, doc);
      const from = s.doc.line(100).from;
      const to = s.doc.line(120).to;
      const m = structureLineClasses(s, [{ from, to }], "subtle");
      expect(m.size).toBeGreaterThan(0);
      expect(Math.min(...m.keys())).toBeGreaterThanOrEqual(100);
      expect(Math.max(...m.keys())).toBeLessThanOrEqual(120);
    }
  });

  it("are off when the setting is off", async () => {
    const s = await stateFor("javascript", "function a() {\n  return 1;\n}\n", 2);
    expect(structureLineClasses(s, all(s), "off").size).toBe(0);
    const md = await stateFor("markdown", "# A\ntext\n", 2);
    expect(structureLineClasses(md, all(md), "off").size).toBe(0);
  });

  it("leave truly plain text alone", async () => {
    const s = await stateFor("text", "void f() {\n  a();\n}\n");
    expect(structureLineClasses(s, all(s), "medium").size).toBe(0);
  });
});

describe("the setting", () => {
  const store = new Map<string, string>();
  beforeEach(() => {
    store.clear();
    vi.stubGlobal("localStorage", { getItem: (k: string) => store.get(k) ?? null, setItem: (k: string, v: string) => void store.set(k, v) });
  });
  afterEach(() => vi.unstubAllGlobals());

  it("defaults to subtle and is stored under mn.editor.structureTints", () => {
    expect(TINT_KEY).toBe("mn.editor.structureTints");
    expect(readTintLevel()).toBe("subtle");
    setStructureTintLevel("medium");
    expect(store.get(TINT_KEY)).toBe("medium");
    expect(structureTintLevel()).toBe("medium");
    expect(readTintLevel()).toBe("medium");
    store.set(TINT_KEY, "loud");
    expect(readTintLevel()).toBe("subtle");
    setStructureTintLevel("subtle");
  });

  it("survives storage that throws", () => {
    const bad = {
      getItem: () => {
        throw new Error("denied");
      },
    };
    expect(readTintLevel(bad)).toBe("subtle");
    vi.stubGlobal("localStorage", {
      getItem: bad.getItem,
      setItem: () => {
        throw new Error("denied");
      },
    });
    expect(() => setStructureTintLevel("off")).not.toThrow();
    expect(structureTintLevel()).toBe("off");
    setStructureTintLevel("subtle");
  });
});

describe("performance on a 20k-line file", () => {
  const timed = (f: () => unknown) => {
    const t = performance.now();
    f();
    return performance.now() - t;
  };
  const viewport = (s: EditorState, first: number) => [{ from: s.doc.line(first).from, to: s.doc.line(first + 60).to }];

  it("JavaScript (syntax tree)", async () => {
    const doc = Array.from({ length: 5000 }, (_, i) => `function f${i}(a) {\n  if (a) {\n    return a + ${i};\n  }\n}`).join("\n");
    const s = await stateFor("javascript", doc);
    expect(s.doc.lines).toBeGreaterThanOrEqual(20_000);
    structureLineClasses(s, viewport(s, 100), "subtle");
    expect(timed(() => structureLineClasses(s, viewport(s, 19_000), "subtle"))).toBeLessThan(10);
  });

  it("standard syntax (heuristics), cold and warm", async () => {
    const doc = Array.from({ length: 5000 }, (_, i) => `void f${i}(int a) {\n  if (a) {\n    g("}", ${i}); // }\n  }\n}`).join("\n");
    const s = await stateFor("plain", doc);
    expect(timed(() => structureLineClasses(s, viewport(s, 19_000), "subtle"))).toBeLessThan(60);
    expect(timed(() => structureLineClasses(s, viewport(s, 18_900), "subtle"))).toBeLessThan(10);
    expect(blocks(s).length).toBe(5000);
  });

  it("Markdown", async () => {
    const doc = Array.from({ length: 4000 }, (_, i) => `## Part ${i}\n\nSome text for part ${i}.\n- a\n- b`).join("\n");
    let s = await stateFor("markdown", doc);
    expect(s.doc.lines).toBeGreaterThanOrEqual(20_000);
    structureLineClasses(s, viewport(s, 100), "subtle");
    expect(timed(() => structureLineClasses(s, viewport(s, 19_000), "subtle"))).toBeLessThan(10);
    // After an edit the tree is new, so the section index is rebuilt.
    for (let k = 0; k < 2; k++) {
      s = s.update({ changes: { from: s.doc.line(18_990).from, insert: "x" } }).state;
      ensureSyntaxTree(s, s.doc.length, 20_000);
    }
    s = s.update({ changes: { from: s.doc.line(18_990).from, insert: "y" } }).state;
    ensureSyntaxTree(s, s.doc.length, 20_000);
    expect(timed(() => structureLineClasses(s, viewport(s, 19_000), "subtle"))).toBeLessThan(10);
  });
});

describe("the cursor on a closing line", () => {
  it("belongs to the block that line closes", async () => {
    const s = await stateFor("plain", "class A {\n  void f() {\n    a();\n  }\n  void g() {\n  }\n}\n", 4);
    expect(cursorBlock(s)).toMatchObject({ startLine: 2, endLine: 4 });
  });
});
