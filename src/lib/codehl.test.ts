// Code blocks in the rendered Markdown get the editor's colours.
import { describe, expect, it } from "vitest";
import { codeHighlightCss, highlightToHtml, preloadCodeLanguage } from "./editor/codehl";
import { createRenderer } from "./markdown";

const md = createRenderer();
/** Text of the spans with the given class. */
const spans = (html: string, cls: string) => [...html.matchAll(new RegExp(`<span class="${cls}">([^<]*)</span>`, "g"))].map((m) => m[1]);
/** No active content may come out of the renderer. */
const expectSafe = (h: string) => expect(h).not.toMatch(/<script|<img[^>]*onerror|\son\w+="|javascript:|<iframe|<object/i);
const unescape = (h: string) => h.replace(/<[^>]+>/g, "").replace(/&lt;/g, "<").replace(/&gt;/g, ">").replace(/&quot;/g, '"').replace(/&#39;/g, "'").replace(/&amp;/g, "&");

describe("highlightToHtml", () => {
  it("uses the real grammar for bundled languages", () => {
    const h = highlightToHtml("int x = 42; // count", "c");
    expect(spans(h, "hl-ty")).toContain("int");
    expect(spans(h, "hl-num")).toContain("42");
    expect(spans(h, "hl-com")).toContain("// count");
    expect(unescape(h)).toBe("int x = 42; // count");
  });

  it("uses lazily loaded grammars once they are in", async () => {
    await preloadCodeLanguage("python");
    const h = highlightToHtml("def area(r):\n    return 3.14 * r  # m²\n", "py");
    expect(spans(h, "hl-kw")).toEqual(expect.arrayContaining(["def", "return"]));
    expect(spans(h, "hl-num")).toContain("3.14");
    expect(h).not.toContain("hl-wait");
  });

  it("colours a grammar that is still loading with standard syntax, then upgrades", async () => {
    const first = highlightToHtml("fun main() { val x = 42 }", "kotlin");
    expect(first).toContain('<span class="hl-wait" data-hl-lang="kotlin">');
    expect(spans(first, "hl-num")).toContain("42");
    await preloadCodeLanguage("kotlin");
    const second = highlightToHtml("fun main() { val x = 42 }", "kotlin");
    expect(second).not.toContain("hl-wait");
    expect(spans(second, "hl-kw")).toContain("fun");
  });

  it("uses standard syntax for unknown info strings", () => {
    const h = highlightToHtml('proc greet(name: string) =\n  echo "hi " & name  # say hi\n', "nim");
    expect(spans(h, "hl-kw")).toContain("proc");
    expect(spans(h, "hl-str")).toContain("&quot;hi &quot;");
    expect(spans(h, "hl-com")).toContain("# say hi");
  });

  it("detects unlabeled code, else standard syntax", () => {
    expect(spans(highlightToHtml("#include <Arduino.h>\nvoid setup() {}\n", ""), "hl-ty")).toContain("void");
    const g = highlightToHtml("rpm: 3000\nname: motor\n", "");
    expect(spans(g, "hl-prop")).toEqual(["rpm", "name"]);
  });

  it("leaves text fences plain and escaped", () => {
    expect(highlightToHtml('if <b> & "q"', "text")).toBe("if &lt;b&gt; &amp; &quot;q&quot;");
  });

  it("escapes everything", () => {
    for (const [code, lang] of [
      ["</code></pre><script>alert(1)</script>", "js"],
      ['<img src=x onerror="alert(1)">', "html"],
      ['" onmouseover="alert(1)" x="', "nim"],
      ["<script>x</script>", ""],
      ["javascript&colon;alert(1)", "text"],
    ] as const) {
      const h = highlightToHtml(code, lang);
      expect(h).not.toMatch(/<(?!\/?span[ >])/);
      expect(h).not.toMatch(/"[^"]*\son\w+="/);
      expect(unescape(h)).toBe(code);
    }
  });

  it("is fast on a 2 MB line and keeps every character", () => {
    const line = "x=1;y='a';function f(z){return z*2}/*c*/ ".repeat(52_000);
    const t = performance.now();
    const h = highlightToHtml(line, "");
    expect(performance.now() - t).toBeLessThan(2500);
    expect(unescape(h)).toBe(line);
  });

  it("emits CSS mapped to the theme variables", () => {
    const css = codeHighlightCss();
    expect(css).toContain(".hl-kw{color:var(--syn-keyword)}");
    expect(css).toContain(".hl-com{color:var(--syn-comment);font-style:italic}");
    expect(css).toContain(".hl-prop{color:var(--syn-prop, var(--syn-link))}");
    expect(css).not.toContain("font-size");
  });
});

describe("Markdown preview code blocks", () => {
  it("keeps the copy button and the language class", () => {
    const h = md.render("```c\nint x;\n```\n");
    expect(h).toMatch(/<div class="codewrap" data-line="0"><button class="mdcopy"[^>]*>Copy<\/button><pre><code class="language-c"><span class="hl-ty">int<\/span> x;/);
  });

  it("keeps {run} cells working", () => {
    const h = md.render("```python {run}\nprint(1)\n```\n\n```output {of=ab ok=true ms=12}\n1 2 3\n```\n");
    expect(h).toContain('class="nbcell" data-line="0"');
    expect(h).toContain('data-cell-line="0"');
    expect(h).toContain('class="language-python"');
    expect(h).toContain('class="nbout ok" data-line="4"');
    const out = h.slice(h.indexOf("nbout"));
    expect(out).not.toContain("hl-");
  });

  it("escapes code in every block kind", () => {
    for (const src of [
      "```js\n</code></pre><script>alert(1)</script>\n```\n",
      "```js {run}\n</div><script>x</script>\n```\n",
      '```\n<img src=x onerror="alert(1)">\n```\n',
      "```nim\n\" onclick=\"alert(1)\n```\n",
      "```mermaid\nsequenceDiagram\nA->>B: <script>hi</script>\n```\n",
      "    <script>indented</script>\n",
    ]) {
      expectSafe(md.render(src));
    }
  });

  it("colours indented code blocks too", () => {
    const h = md.render("Text\n\n    x = 42\n");
    expect(h).toContain('<span class="hl-num">42</span>');
  });
});
