import { describe, expect, it } from "vitest";
import { parseProposals, safeRelPath } from "./codefence";

describe("parseProposals", () => {
  it("reads path= from the info string", () => {
    const p = parseProposals("Here:\n```cpp path=src/main.cpp\nint x;\n```\ndone");
    expect(p).toEqual([{ path: "src/main.cpp", lang: "cpp", content: "int x;", index: 0 }]);
  });
  it("reads a // file: first line and strips it", () => {
    const p = parseProposals("```c\n// file: lib/a.c\nint a;\nint b;\n```");
    expect(p[0].path).toBe("lib/a.c");
    expect(p[0].content).toBe("int a;\nint b;");
  });
  it("supports # and html comment markers and quoted paths", () => {
    expect(parseProposals("```py\n# file: tools/x.py\nprint(1)\n```")[0].path).toBe("tools/x.py");
    expect(parseProposals("```html\n<!-- file: a/index.html -->\n<p>\n```")[0].path).toBe("a/index.html");
    expect(parseProposals('```md path="notes/my file.md"\nhi\n```')[0].path).toBe("notes/my file.md");
  });
  it("ignores blocks without a path and unclosed (streaming) blocks", () => {
    expect(parseProposals("```cpp\nint x;\n```")).toEqual([]);
    expect(parseProposals("```cpp path=a.cpp\nint x;")).toEqual([]);
  });
  it("rejects unsafe paths", () => {
    for (const bad of ["../x", "/etc/passwd", "a/../b", "C:/x", "", "a//b"]) expect(safeRelPath(bad)).toBeNull();
    expect(parseProposals("```c path=../../etc/passwd\nx\n```")).toEqual([]);
    expect(safeRelPath("./src/a.c")).toBe("src/a.c");
  });
  it("finds several blocks and handles longer fences", () => {
    const p = parseProposals("````md path=a.md\n```\ninner\n```\n````\n```c path=b.c\nx\n```");
    expect(p.map((x) => x.path)).toEqual(["a.md", "b.c"]);
    expect(p[0].content).toBe("```\ninner\n```");
  });
});
