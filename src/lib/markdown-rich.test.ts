import { describe, expect, it } from "vitest";
import { classifyHref, createRenderer } from "./markdown";
import { parsePathHref } from "./md/rich";
import { renderFlow } from "./md/flow";

const md = createRenderer();
const r = (s: string) => md.render(s);

/** No active content may come out of the renderer. */
function expectSafe(h: string): void {
  expect(h).not.toMatch(/<script|<img[^>]*onerror|\son\w+="|javascript:|<iframe|<object/i);
}

describe("colour", () => {
  it("colours text with {name}(…), keeping inline Markdown inside", () => {
    expect(r("{red}(hot **wire**)")).toContain('<span class="mc c-red">hot <strong>wire</strong></span>');
    expect(r("{ok}(passed) {grey}(alias)")).toContain('<span class="mc c-gray">alias</span>');
    expect(r("{nope}(x)")).toContain("{nope}(x)");
    expect(r("{red}(a (nested) b)")).toContain('<span class="mc c-red">a (nested) b</span>');
    expect(r("{red}()")).not.toContain("mc c-red");
  });

  it("escapes HTML inside colours", () => {
    const h = r("{red}(<img src=x onerror=alert(1)>) {blue}(<script>alert(1)</script>)");
    expectSafe(h);
    expect(h).toContain("&lt;img src=x onerror=alert(1)&gt;");
  });

  it("colours highlights with ==name:text== and keeps plain highlights", () => {
    expect(r("==green:all good== and ==plain==")).toContain('<mark class="c-green">all good</mark> and <mark>plain</mark>');
    expect(r("==Note: this==")).toContain("<mark>Note: this</mark>");
  });

  it("renders badges", () => {
    expect(r("{{badge:ok|Passed}}")).toContain('<span class="badge c-ok">Passed</span>');
    expect(r("{{badge:wip}}")).toContain('<span class="badge">wip</span>');
    expectSafe(r('{{badge:ok|<img src=x onerror="alert(1)">}}'));
  });

  it("shows swatches for colour literals in prose and code, not for tags", () => {
    const h = r("Use #ff8800, `#0af` and rgb(10, 20, 30) or `hsl(200 50% 40%)`; tag #bad stays.");
    expect(h).toContain('<span class="swatch" style="--sw:#ff8800" aria-hidden="true"></span>#ff8800');
    expect(h).toContain('style="--sw:#0af"');
    expect(h).toContain('style="--sw:rgb(10, 20, 30)"');
    expect(h).toContain('style="--sw:hsl(200 50% 40%)"');
    expect(h).toContain('href="mn-tag:bad"');
    expect(h).not.toContain("mn-tag:ff8800");
    // Anything that is not a strict colour literal never reaches a style attribute.
    const hostile = r("rgb(1,2,3);background:url(javascript:alert(1)) `rgb(1,2,3)\"><script>`");
    expect(hostile).not.toContain("<script");
    for (const m of hostile.matchAll(/style="([^"]*)"/g)) expect(m[1]).toMatch(/^--sw:rgb\(1,2,3\)$/);
    expect(r("`rgb(1,2,3);x`")).not.toContain("swatch");
  });

  it("colours table cells with a trailing {.name}", () => {
    const h = r("| a | b |\n|---|---|\n| ok {.ok} | bad {.error} |\n| {.nope} | x |\n");
    expect(h).toContain('<td class="cell c-ok">ok</td>');
    expect(h).toContain('<td class="cell c-error">bad</td>');
    expect(h).toContain("<td>{.nope}</td>");
  });

  it("colours callouts with [!type|colour] or a palette type", () => {
    expect(r("> [!note|purple] Hi\n> x\n")).toContain('class="callout callout-note c-purple"');
    expect(r("> [!teal] Hi\n> x\n")).toContain('class="callout callout-note c-teal"');
    expect(r("> [!warning] W\n> x\n")).toContain('class="callout callout-warning"');
  });
});

describe("interactive elements", () => {
  it("renders controls bound to variables and evaluates expressions", () => {
    const h = r("[number:: vs = 5] [number:: vf = 2] [slider:: i_ma 1..30 = 10]\n\nR = {{= led_r(vs, vf, i_ma / 1000) | Ω}}, raw {{= vs * 2}}, fixed {{= 1/3 | 2}}\n");
    expect(h).toContain('<span class="mdexpr" title="led_r(vs, vf, i_ma / 1000)">300 Ω</span>');
    expect(h).toContain(">10</span>");
    expect(h).toContain(">0.33</span>");
    expect(h).toContain('type="range" min="1" max="30" step="1" value="10"');
  });

  it("shows expression errors without evaluating anything else", () => {
    const h = r("{{= constructor.constructor('alert(1)')()}} {{= nope + 1}} {{= <img onerror=x>}}");
    expect(h.match(/mdexpr err/g)?.length).toBe(3);
    expectSafe(h);
  });

  it("escapes control parameters", () => {
    const h = r('[slider:: x 0..1 = "><script>alert(1)</script>] [select:: m a|<b>|"q" = <b>] [number:: n = "><img src=x onerror=alert(1)>]');
    expectSafe(h);
    expect(h).toContain("<option value=\"&lt;b&gt;\" selected>&lt;b&gt;</option>");
    expect(h).toContain("[number:: n = &quot;&gt;&lt;img src=x onerror=alert(1)&gt;]"); // not a valid field: stays escaped text
  });

  it("leaves Dataview text fields alone and shows numeric fields as variables", () => {
    expect(r("[author:: Ada]")).toContain("[author:: Ada]");
    expect(r("[vin:: 5]")).toContain('<span class="mdvar"><span class="mdin-name">vin</span> = 5</span>');
  });

  it("adds progress to headings with tasks and renders explicit progress", () => {
    const h = r("# Build\n\n- [x] a\n- [ ] b\n\n## Sub\n\n- [x] c\n\n# Other\n\nNo tasks [progress:: 30%]\n");
    expect(h).toContain('title="2 of 3 tasks done"');
    expect(h).toContain('title="1 of 1 tasks done"');
    expect(h.match(/class="hprog"/g)?.length).toBe(2);
    expect(h).toContain('aria-valuenow="30"');
  });

  it("links path:line references in prose and code", () => {
    const h = r("See src/main.cpp:42 and `lib/a.py:7:3`, not 3.3:1 or example.com:8080.\n");
    expect(h).toContain('<a href="mn-path:src%2Fmain.cpp:42" class="pathref">src/main.cpp:42</a>');
    expect(h).toContain('<a href="mn-path:lib%2Fa.py:7:3" class="pathref"><code>lib/a.py:7:3</code></a>');
    expect(h).not.toContain("mn-path:3.3");
    expect(h).not.toContain("mn-path:example.com");
    expect(classifyHref("mn-path:a.c:1")).toBe("path");
    expect(parsePathHref("mn-path:src%2Fmain.cpp:42:5")).toEqual({ path: "src/main.cpp", line: 42, column: 5 });
    expect(r("main.py:12")).toContain('href="mn-path:main.py:12"');
  });

  it("puts copy buttons on code blocks and not on cells", () => {
    expect(r("```c\nint x;\n```\n")).toMatch(/<div class="codewrap" data-line="0"><button class="mdcopy"[^>]*>Copy<\/button><pre><code class="language-c">(?:<span class="hl-ty">)?int(?:<\/span>)? x;/);
    expect(r("```py {run}\n1\n```\n")).not.toContain("mdcopy");
  });

  it("renders a draw placeholder and an edit overlay on sketches", () => {
    expect(r("{{draw}}")).toContain('<button class="mddraw" data-line="0" data-nth="0"');
    expect(r("![sketch](attachments/sketch-ab1.svg)")).toContain('<button class="sketch-edit" data-sketch="attachments/sketch-ab1.svg"');
    expect(r("![[attachments/sketch-ab1.svg]]")).toContain('data-sketch="attachments/sketch-ab1.svg"');
    expect(r("![x](photo.svg)")).not.toContain("sketch-edit");
  });
});

describe("rich fences", () => {
  it("renders tabs with Markdown inside and absolute source lines", () => {
    const h = r("intro\n\n```tabs\n--- Arduino\n- [ ] flash it\n--- <b>Py</b>\n**bold**\n```\n");
    expect(h).toContain('<div class="mdtabs" data-line="2">');
    expect(h).toContain('data-tab="0" aria-selected="true">Arduino</button>');
    expect(h).toContain("&lt;b&gt;Py&lt;/b&gt;");
    expect(h).toContain('<ul data-line="4">');
    expect(h).toContain("<strong>bold</strong>");
    expect(h).toMatch(/data-tab="1" hidden>/);
    expectSafe(r("```tabs\n--- x\n<script>alert(1)</script>\n```\n"));
  });

  it("draws simple Mermaid flowcharts and falls back to code for the rest", () => {
    const h = r("```mermaid\nflowchart TD\nA[Start] --> B{OK?}\nB -- yes --> C(Run)\nB -->|no| D((Stop))\n```\n");
    expect(h).toContain('<svg class="mdflow"');
    expect(h).toContain(">Start</text>");
    expect(h).toContain(">yes</text>");
    expect(h).toContain("<polygon");
    expect(h).toContain("<circle");
    expect(r("```mermaid\nsequenceDiagram\nA->>B: hi\n```\n")).toContain('class="language-mermaid"');
    expectSafe(r('```mermaid\ngraph LR\nA["<img src=x onerror=alert(1)>"] --> B\n```\n'));
    expect(renderFlow("graph LR\nA --> B --> C")).toContain("<line");
    expect(renderFlow("not a graph")).toBeNull();
  });

  it("renders a pinout with highlighted pins", () => {
    const h = r("```pinout\nboard: esp32-devkit\nLED: 2, SERVO: GPIO9 blue, X: 99\n```\n");
    expect(h).toContain("ESP32-S3-DevKitC-1");
    expect(h).toMatch(/<li class="pin on c-red">[^]*?>LED<\/span>/);
    expect(h).toContain('<span class="ptag c-blue">SERVO</span>');
    expect(h).toContain("Not on this board: X → 99");
    expect(r("```pinout\nboard: arduino-nano\nPWM: D9\n```\n")).toContain('<span class="ptag c-red">PWM</span>');
    expect(r("```pinout\nboard: unobtainium\nA: 1\n```\n")).toContain("no built-in pinout");
    expectSafe(r("```pinout\nboard: <script>\n<img onerror=x>: 1\n```\n"));
  });

  it("renders wiring as coloured wire chips", () => {
    const h = r("```wiring\nGPIO2 -> LED+ : red  # 220R\nGND -> LED- : black\n5V -> Servo : red/white\n```\n");
    expect(h).toContain('<span class="wire" style="--w:#d1242f"></span>');
    expect(h).toContain('class="wire striped" style="--w:#d1242f;--w2:#ffffff"');
    expect(h).toContain("<td>220R</td>");
    const t = r("```wiring\n| From | To | Colour |\n|---|---|---|\n| A | B | green |\n| C | D | url(x) |\n```\n");
    expect(t).toContain("--w:#1a7f37");
    expect(t).toContain('<span class="wire none"></span>');
    expect(t).not.toMatch(/style="[^"]*url/);
  });

  it("totals a BOM", () => {
    const h = r("```bom\n| Qty | Part | Price |\n|---|---|---|\n| 2 | LED | $0.10 |\n| 1 | ESP32 | $4.50 |\n| 3 | Screw | |\n```\n");
    expect(h).toContain('<td class="num">$0.20</td>');
    expect(h).toContain('<td class="num total">$4.70</td>');
    expect(h).toContain("3 lines, 6 parts");
  });
});
