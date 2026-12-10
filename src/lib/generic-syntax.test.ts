// Standard-syntax highlighting: the tokenizer used when no grammar knows the file.
import { describe, expect, it } from "vitest";
import { commentsForName, genericLanguage, guessGenericOptions, type GenericOptions } from "./editor/generic";

/** Leaf tokens as [text, token name], in document order. */
function toks(code: string, opts: Partial<GenericOptions> = {}): [string, string][] {
  const o = { ...guessGenericOptions(code), ...opts };
  const tree = genericLanguage(o).parser.parse(code);
  const out: [string, string][] = [];
  tree.iterate({
    enter: (n) => {
      if (!n.type.isTop && n.name) out.push([code.slice(n.from, n.to), n.name]);
    },
  });
  return out;
}
/** Token name of the first token whose text is exactly `text`. */
const kind = (code: string, text: string, opts?: Partial<GenericOptions>) => toks(code, opts).find(([s]) => s === text)?.[1];
const KEYWORDS = /^(keyword|controlKeyword|definitionKeyword|moduleKeyword|operatorKeyword|modifier|self)$/;

const C_LIKE: Partial<GenericOptions> = { line: ["//"], block: [["/*", "*/"]], lineStart: [], prose: false };
const HASH: Partial<GenericOptions> = { line: ["#"], block: [], lineStart: [], prose: false };

describe("strings", () => {
  it.each([
    ["x = 'single' + 1", "'single'"],
    ['x = "double"', '"double"'],
    ["x = `back`", "`back`"],
    ['say("esc \\"q\\" ok")', '"esc \\"q\\" ok"'],
    ['p = r"C:\\raw"', 'r"C:\\raw"'],
    ["b = b'bytes'", "b'bytes'"],
  ])("%s", (code, str) => {
    expect(kind(code, str, C_LIKE)).toBe("string");
  });

  it("spans lines with triple quotes", () => {
    const t = toks('a = """first\nsecond"""\nb = 1', C_LIKE);
    expect(t).toContainEqual(['"""first', "string"]);
    expect(t).toContainEqual(['second"""', "string"]);
    expect(t).toContainEqual(["1", "number"]);
    expect(toks("x = '''one\ntwo'''", C_LIKE)).toContainEqual(["two'''", "string"]);
  });

  it("does not open a string on an apostrophe inside a word or an unclosed quote", () => {
    expect(toks("if it's ok then", C_LIKE).some(([, k]) => k === "string")).toBe(false);
    expect(toks("fn f<'a>(x: &'a str)", C_LIKE).some(([, k]) => k === "string")).toBe(false);
  });
});

describe("numbers", () => {
  it.each(["42", "3.14", ".5", "0x1F", "0xdead_BEEF", "0b1010", "0o17", "1e-3", "6.02E23", "1_000_000", "4k7", "2M2", "1R5", "100n", "3.3V", "10uF", "16MHz", "2.2kΩ", "47k", "115200", "100UL", "1.0f", "42i32", "3.14f64", "25°C", "50%"])(
    "%s",
    (n) => {
      expect(kind(`x = ${n} + y`, n, C_LIKE)).toBe("number");
    },
  );

  it("leaves identifiers with digits alone", () => {
    expect(kind("x1 = y2", "x1", C_LIKE)).not.toBe("number");
    expect(toks("v2 = abc123", C_LIKE).some(([, k]) => k === "number")).toBe(false);
  });
});

describe("comments by style", () => {
  it.each<[string, string, Partial<GenericOptions>, string]>([
    ["//", "x = 1 // note", C_LIKE, "// note"],
    ["/* */ inline", "a /* note */ b", C_LIKE, "/* note */"],
    ["#", "x = 1 # note", HASH, "# note"],
    ["# at line start", "#note\nx", HASH, "#note"],
    ["--", "select 1 -- note", { line: ["--"], block: [], lineStart: [] }, "-- note"],
    [";", "mov ax, 1 ; note", { line: [";"], block: [], lineStart: [] }, "; note"],
    ["%", "x = 1 % note", { line: ["%"], block: [], lineStart: [] }, "% note"],
    ["<!-- -->", "a <!-- note --> b", { line: [], block: [["<!--", "-->"]], lineStart: [] }, "<!-- note -->"],
    ["(* *)", "x := 1 (* note *)", { line: [], block: [["(*", "*)"]], lineStart: [] }, "(* note *)"],
    ["REM", "REM note here\necho", { line: [], block: [], lineStart: ["REM", "::"] }, "REM note here"],
    [":: batch", ":: note\necho", { line: [], block: [], lineStart: ["REM", "::"] }, ":: note"],
    ["* SPICE", "* note\nR1 1 2 1k", { line: [";"], block: [], lineStart: ["*"] }, "* note"],
  ])("%s", (_name, code, opts, comment) => {
    const t = toks(code, { prose: false, ...opts });
    const hit = t.find(([s]) => s === comment);
    expect(hit?.[1]).toMatch(/Comment$/);
  });

  it("carries block comments across lines", () => {
    const t = toks("a /* one\ntwo */ b", C_LIKE);
    expect(t.filter(([, k]) => /Comment/.test(k))).toEqual([
      ["/* one", "blockComment"],
      ["two */", "blockComment"],
    ]);
  });

  it("keeps decrement, URLs, globs and hex colours out of comments", () => {
    expect(toks("x-- ; y = --z", { line: ["--"], block: [], lineStart: [] }).some(([, k]) => /Comment/.test(k))).toBe(false);
    expect(kind("see https://example.com/a", "https://example.com/a", C_LIKE)).toBe("url");
    expect(toks("rm build/*.o", C_LIKE).some(([, k]) => /Comment/.test(k))).toBe(false);
    expect(toks("color: #ff8800;", HASH).some(([, k]) => /Comment/.test(k))).toBe(false);
  });
});

describe("words", () => {
  it("knows keywords across languages", () => {
    for (const w of ["if", "else", "elif", "for", "while", "return", "function", "func", "fn", "def", "class", "struct", "enum", "interface", "impl", "trait", "import", "from", "export", "package", "module", "use", "const", "let", "var", "static", "pub", "match", "case", "switch", "break", "continue", "try", "catch", "finally", "throw", "raise", "yield", "async", "await", "new", "delete", "typeof", "self", "this"]) {
      expect(kind(`${w} x`, w, C_LIKE), w).toMatch(KEYWORDS);
    }
  });

  it("colours atoms, types, constants, calls and definitions", () => {
    expect(kind("x = true", "true", C_LIKE)).toBe("bool");
    expect(kind("x = False", "False", C_LIKE)).toBe("bool");
    for (const n of ["null", "nil", "None", "undefined"]) expect(kind(`x = ${n}`, n, C_LIKE)).toBe("null");
    expect(kind("int x", "int", C_LIKE)).toBe("typeName.standard");
    expect(kind("let m = HashMap.new", "HashMap", C_LIKE)).toBe("typeName");
    expect(kind("x = MAX_SIZE * 2", "MAX_SIZE", C_LIKE)).toBe("variableName.constant");
    expect(kind("y = compute(1)", "compute", C_LIKE)).toBe("variableName.function");
    expect(kind("def area(r)", "area", C_LIKE)).toBe("variableName.function.definition");
    expect(kind("class Motor", "Motor", C_LIKE)).toBe("typeName.definition");
  });

  it("marks decorators, directives, shebangs and shell variables", () => {
    expect(kind("@cached\ndef f()", "@cached", C_LIKE)).toBe("annotation");
    expect(kind("#include <stdio.h>\nint x;", "#include", C_LIKE)).toBe("processingInstruction");
    expect(kind("#include <stdio.h>\nint x;", "<stdio.h>", C_LIKE)).toBe("string");
    expect(kind("#define LED 13", "#define", HASH)).toBe("processingInstruction");
    expect(kind("#!/bin/sh\necho hi", "#!/bin/sh", HASH)).toBe("meta");
    for (const v of ["$HOME", "${PATH}", "$1", "$@", "$(CC)"]) expect(kind(`echo ${v} done`, v, HASH), v).toBe("variableName.special");
    expect(kind("echo %USERPROFILE% x", "%USERPROFILE%", { line: [], block: [], lineStart: ["REM"] })).toBe("variableName.special");
  });

  it("reads config lines: key: value, key = value, [section]", () => {
    expect(kind("name: motor\nrpm: 3000", "name", HASH)).toBe("propertyName");
    expect(kind("name: motor\nrpm: 3000", "3000", HASH)).toBe("number");
    expect(kind("baud = 115200", "baud", HASH)).toBe("propertyName");
    expect(kind("  board.led-pin = 13", "board.led-pin", HASH)).toBe("propertyName");
    expect(kind("[env:esp32]\nboard = x", "[env:esp32]", { line: [";"], block: [], lineStart: [] })).toBe("section");
    expect(kind("[[bin]]\nname = 'x'", "[[bin]]", HASH)).toBe("section");
    expect(kind("[1, 2, 3]", "[1, 2, 3]", HASH)).toBeUndefined();
    expect(kind("x == 5", "x", C_LIKE)).not.toBe("propertyName");
  });

  it("finds URLs and paths", () => {
    expect(kind("docs at https://x.org/a?b=1.", "https://x.org/a?b=1", HASH)).toBe("url");
    for (const p of ["/usr/local/bin", "./build.sh", "../lib/a.c", "~/notes/today.md", "src/lib/editor.ts", "C:\\Users\\me\\x.txt"]) {
      expect(kind(`open ${p} now`, p, HASH), p).toBe("string.special");
    }
    expect(toks("a = b / c", C_LIKE).some(([, k]) => k === "string.special")).toBe(false);
  });

  it("tells operators, punctuation and brackets apart", () => {
    const t = toks("if (a == b && c->d) { x[0] = y; }", C_LIKE);
    expect(t).toContainEqual(["==", "operator"]);
    expect(t).toContainEqual(["&&", "operator"]);
    expect(t).toContainEqual(["->", "operator"]);
    expect(t.find(([s]) => s === "(" || s.startsWith("("))?.[1]).toBe("paren");
    expect(t.find(([s]) => s.startsWith("{"))?.[1]).toBe("brace");
    expect(t.find(([s]) => s.startsWith("["))?.[1]).toBe("squareBracket");
    expect(t.find(([s]) => s.startsWith(";"))?.[1]).toBe("punctuation");
  });
});

describe("modes", () => {
  it("colours little in prose", () => {
    const text = "I will return the book if you have time for this, then we can talk about it.\nThe class starts at 9 and costs 20 dollars, see https://x.org for more.\nIt's fine if you're late; we'll wait for you while the room is open.\n";
    const opts = guessGenericOptions(text);
    expect(opts.prose).toBe(true);
    const t = toks(text);
    expect(t.some(([, k]) => KEYWORDS.test(k))).toBe(false);
    expect(t.some(([, k]) => k === "string")).toBe(false);
    expect(t).toContainEqual(["9", "number"]);
    expect(t).toContainEqual(["https://x.org", "url"]);
  });

  it("colours tags in markup and commands in TeX", () => {
    const m = toks('<div class="x">hi</div>', { markup: true, prose: false, line: [], block: [["<!--", "-->"]], lineStart: [] });
    expect(m).toContainEqual(["div", "tagName"]);
    expect(m).toContainEqual(["class", "attributeName"]);
    expect(m).toContainEqual(['"x"', "string"]);
    const tex = toks("\\frac{a}{b} % half", { tex: true, prose: false, line: ["%"], block: [], lineStart: [] });
    expect(tex).toContainEqual(["\\frac", "keyword"]);
    expect(tex).toContainEqual(["% half", "lineComment"]);
  });
});

describe("guessing comment styles", () => {
  const style = (text: string, hint?: string) => {
    const o = guessGenericOptions(text, hint);
    return { line: [...o.line].sort(), block: o.block.map(([a]) => a).sort(), start: [...o.lineStart].sort() };
  };

  it("reads them from the text", () => {
    expect(style("# comment\nkey = 1\n").line).toContain("#");
    expect(style("; comment\nkey=1\n; more\n").line).toContain(";");
    expect(style("// one\nx = 1;\n/* two */\n")).toMatchObject({ line: ["//"], block: ["/*"] });
    expect(style("-- query\nselect 1;\n").line).toContain("--");
    const tex = guessGenericOptions("% preamble\n\\begin{document}\n\\section{A}\n\\end{document}\n");
    expect(tex.line).toContain("%");
    expect(tex.tex).toBe(true);
    expect(style("@echo off\nREM build\n:: note\n").start).toEqual(["::", "REM"]);
    expect(style("<!-- a -->\n<x/>\n").block).toContain("<!--");
    expect(style("(* note *)\nlet x = 1\n").block).toContain("(*");
  });

  it("does not take C directives or Rust attributes for # comments", () => {
    expect(style("#include <x.h>\n#define N 3\nint a;\n").line).not.toContain("#");
    expect(style("#[derive(Debug)]\nstruct S;\n").line).not.toContain("#");
  });

  it("uses the extension or info string when given", () => {
    expect(style("", "part.gcode")).toMatchObject({ line: [";"], block: ["("] });
    expect(style("", "nim").line).toEqual(["#"]);
    expect(style("", "x.zig").line).toEqual(["//"]);
    expect(style("", "build.bat").start).toContain("REM");
    expect(style("", "x.tex").line).toEqual(["%"]);
    expect(style("", "cir.spice").start).toContain("*");
    expect(commentsForName("Makefile")?.line).toEqual(["#"]);
    expect(commentsForName("weird-thing")).toBeNull();
  });

  it("falls back to //, # and /* */", () => {
    expect(style("just values 1 2 3\n")).toMatchObject({ line: ["#", "//"], block: ["/*"] });
  });
});

describe("safety", () => {
  it("stays fast on a 2 MB single line", () => {
    const line = "var a=1;function b(c){return c*2+'x'}/*k*/".repeat(50_000);
    expect(line.length).toBeGreaterThan(2_000_000);
    let t = performance.now();
    const opts = guessGenericOptions(line);
    expect(performance.now() - t).toBeLessThan(300);
    t = performance.now();
    const tree = genericLanguage(opts).parser.parse(line);
    expect(performance.now() - t).toBeLessThan(1500);
    expect(tree.length).toBe(line.length);
  });

  it("never stalls on hostile input", () => {
    const parts = ["'", '"', "`", "/*", "*/", "//", "#", "--", "<!--", "(*", "$", "${", "\\", "[", "]", "{", "}", "@", "%", "0x", "1e", ".", "\n", " ", "é", "😀", "a", "Z", "::", "=", ":"];
    let seed = 7;
    const rnd = () => ((seed = (seed * 1103515245 + 12345) % 2 ** 31), seed / 2 ** 31);
    for (let n = 0; n < 200; n++) {
      let s = "";
      for (let i = 0; i < 60; i++) s += parts[Math.floor(rnd() * parts.length)];
      const styles: Partial<GenericOptions>[] = [C_LIKE, HASH, { line: ["--", ";", "%"], block: [["(*", "*)"], ["<!--", "-->"]], lineStart: ["REM", "*"], markup: true, tex: true }];
      for (const opts of styles) {
        expect(() => genericLanguage({ ...guessGenericOptions(s), ...opts }).parser.parse(s)).not.toThrow();
      }
    }
  });
});
