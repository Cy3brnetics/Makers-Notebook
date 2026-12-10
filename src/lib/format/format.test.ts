import { describe, expect, it } from "vitest";
import { beautify, minify, tokenize } from "./clike";
import { beautifyJson, minifyJson } from "./json";
import { beautifyMarkup, minifyMarkup } from "./xml";
import { detectIndent, minPath, runBuiltin, toolsFor } from "./index";
import { detectLanguage, fromContent, fromModeline, fromShebang } from "../langdetect";

const PHP = `<?php
// Logs the source IP whenever a request matches the known attack shapes.
function security_trap_ini_bytes(string $val): int {
    $val = trim($val);
    if ($val === '') {
        return 0;
    }
    $unit = strtolower(substr($val, -1));
    $num = (int)$val;
    switch ($unit) {
        case 'g': return $num * 1024 * 1024 * 1024; # gigabytes
        case 'm': return $num * 1024 * 1024;
        default:  return (int)$val;
    }
}
$msg = <<<EOT
  keep   this   exactly // not a comment
EOT;
echo "a // b", $x - -$y, 1 . 2;
?>
<p>inline   html stays</p>
`;

describe("C-family minify and beautify", () => {
  it("minifies PHP without touching strings, heredocs or inline HTML", () => {
    const m = minify(PHP, "php");
    expect(m.startsWith("<?php function security_trap_ini_bytes(")).toBe(true);
    expect(m).not.toContain("Logs the source IP");
    expect(m).not.toContain("gigabytes");
    expect(m).toContain("$num*1024*1024*1024;");
    expect(m).toContain("<<<EOT\n  keep   this   exactly // not a comment\nEOT;");
    // `1 .2` would read as the float .2: both spaces are needed.
    expect(m).toContain('echo"a // b",$x- -$y,1 . 2;');
    expect(m).toContain("?>\n<p>inline   html stays</p>\n");
    expect(m.length).toBeLessThan(PHP.length * 0.75);
  });

  it("beautifies minified PHP back into indented lines, and is stable", () => {
    const b = beautify(minify(PHP, "php") + " ".repeat(0), "php");
    expect(b).toContain("function security_trap_ini_bytes(string $val): int {");
    expect(b).toMatch(/\n {4}\$val = trim\(\$val\);\n/);
    expect(b).toMatch(/\n {4}if \(\$val === ''\) \{\n {8}return 0;\n {4}\}/);
    // Re-minifying the beautified text gives the same shipped file.
    expect(minify(b, "php")).toBe(minify(PHP, "php"));
  });

  it("re-indents badly indented code without reflowing it", () => {
    const messy = "function f() {\nif (x) {\n        return 1;\n  }\n}\n";
    expect(beautify(messy, "js")).toBe("function f() {\n    if (x) {\n        return 1;\n    }\n}\n");
  });

  it("keeps JavaScript behaviour: ASI newlines, regex literals, templates", () => {
    const js = `
      const re = /\\/\\/ not a comment [/]/g; // real comment
      function f(a, b) {
        const t = \`sum: \${a + b} // \${"}"}\`;
        let c = a
        ++b
        return [t, a / b / 2, re.test("// x [/]"), c, b]
      }
      function g() {
        return
        42
      }
      /*! keep me */
      var out = [f(6, 1), g()];`;
    const m = minify(js, "js");
    expect(m).toContain("/*! keep me */");
    expect(m).not.toContain("real comment");
    const run = (src: string) => new Function(`${src}; return JSON.stringify(out);`)();
    expect(run(m)).toBe(run(js));
    expect(run(beautify(m, "js"))).toBe(run(js));
  });

  it("minifies CSS safely", () => {
    const css = `/* header */
a::before , .b > .c   :hover { margin : 0 -1px ; width: calc(100% - 2 * 10px); color: #FFF !important; }
@media screen and (max-width: 600px) { .x { padding: 1px 2px } }
.d .e{font-family:"Open Sans", sans-serif;}`;
    expect(minify(css, "css")).toBe(
      'a::before,.b>.c :hover{margin:0 -1px;width:calc(100% - 2 * 10px);color:#FFF!important}@media screen and (max-width:600px){.x{padding:1px 2px}}.d .e{font-family:"Open Sans",sans-serif}',
    );
    expect(beautify(minify(css, "css") + "\n".repeat(0), "css")).toContain("    margin: 0 -1px;");
  });

  it("keeps C preprocessor lines whole", () => {
    const c = "#include <stdio.h>\n#define SQ(x) ((x) * (x))\nint main() { // hi\n  return SQ(2);\n}\n";
    expect(minify(c, "c")).toBe("#include <stdio.h>\n#define SQ(x) ((x) * (x))\nint main(){return SQ(2);}");
    expect(tokenize("x = 1.5e-3;", "c").map((t) => t.v)).toContain("1.5e-3");
  });
});

describe("JSON and markup", () => {
  it("keeps key order, numbers and escapes exactly", () => {
    const src = '{"b":1.50,"a":[1e3,true,null,"\\u00e9\\n"],"e":{}}';
    expect(beautifyJson(src)).toBe('{\n  "b": 1.50,\n  "a": [\n    1e3,\n    true,\n    null,\n    "\\u00e9\\n"\n  ],\n  "e": {}\n}\n');
    expect(minifyJson(beautifyJson(src))).toBe(src);
    expect(() => minifyJson("{oops}")).toThrow();
  });

  it("formats XML and HTML, leaving pre and script contents alone and squeezing them on minify", () => {
    const xml = '<?xml version="1.0"?>\n<a>\n      <b x="1">text</b>\n<!-- c -->\n<d/></a>';
    expect(beautifyMarkup(xml, false)).toBe('<?xml version="1.0"?>\n<a>\n  <b x="1">text</b>\n  <!-- c -->\n  <d/>\n</a>\n');
    expect(minifyMarkup(xml, false)).toBe('<?xml version="1.0"?><a><b x="1">text</b><d/></a>');
    const html = '<div>\n  <pre>  keep\n    this</pre>\n  <script>\n    // hi\n    const a = 1;\n  </script>\n  <p>Hello <b>world</b> !</p>\n</div>';
    const m = minifyMarkup(html, true);
    expect(m).toContain("<pre>  keep\n    this</pre>");
    expect(m).toContain("<script>const a=1;</script>");
    expect(m).toContain("<p>Hello <b>world</b> !</p>");
  });
});

describe("registry", () => {
  it("prefers installed tools and falls back to built-ins", () => {
    expect(toolsFor("php", "minify", new Set()).map((t) => t.id)).toEqual(["builtin"]);
    expect(toolsFor("php", "minify", new Set(["php"])).map((t) => t.id)).toEqual(["php", "builtin"]);
    expect(toolsFor("rust", "beautify", new Set(["rustfmt"])).map((t) => t.id)).toEqual(["rustfmt", "builtin"]);
    expect(toolsFor("python", "minify", new Set())).toEqual([]);
    expect(minPath("web/app.js")).toBe("web/app.min.js");
    expect(runBuiltin("json", "minify", '{ "a": 1 }')).toBe('{"a":1}');
    expect(detectIndent(PHP)).toBe("    ");
    expect(detectIndent("a {\n  b {\n    c\n  }\n}\n")).toBe("  ");
    expect(detectIndent("x {\n\ty\n\t{\n\t\tz\n}\n")).toBe("\t");
    expect(detectIndent("one line")).toBe("    ");
  });
});

describe("language detection", () => {
  it("uses the name first, then shebang, modeline and content", () => {
    expect(detectLanguage("trap.php", "")).toEqual({ id: "php", by: "extension" });
    expect(detectLanguage("bin/tool", "#!/usr/bin/env python3 -u\nprint(1)")).toEqual({ id: "python", by: "shebang" });
    expect(fromShebang("#!/bin/bash")).toBe("shell");
    expect(fromShebang("#!/usr/bin/env -S node --no-warnings")).toBe("javascript");
    expect(fromModeline("x\n# vim: set ft=lua :")).toBe("lua");
    expect(fromModeline("// -*- mode: c++ -*-")).toBe("cpp");
    expect(fromContent("<?php echo 1;")).toBe("php");
    expect(fromContent('  {"a": [1, 2]}')).toBe("json");
    expect(fromContent('<?xml version="1.0"?><a/>')).toBe("xml");
    expect(fromContent("#include <Arduino.h>\nvoid setup() {}")).toBe("cpp");
    expect(detectLanguage("notes.txt", "just words here")).toEqual({ id: "plain", by: "none" });
  });
});
