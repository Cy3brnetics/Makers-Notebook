import { describe, expect, it } from "vitest";
import { classifyHref, createRenderer, resolveRelative } from "./markdown";

const md = createRenderer();

describe("markdown preview", () => {
  it("escapes raw HTML", () => {
    const html = md.render("<script>alert(1)</script>\n\n<img src=x onerror=alert(1)>");
    expect(html).not.toContain("<script>");
    expect(html).not.toContain("<img");
    expect(html).toContain("&lt;script&gt;");
  });

  it("renders wiki links and source lines", () => {
    const html = md.render("# Title\n\nSee [[Motor Driver|the driver]] and [[plan]].\n");
    expect(html).toContain('<h1 data-line="0">Title</h1>');
    expect(html).toContain('href="mn-wiki:Motor%20Driver" class="wiki">the driver</a>');
    expect(html).toContain('href="mn-wiki:plan" class="wiki">plan</a>');
    expect(html).toContain('<p data-line="2">');
  });

  it("renders task checkboxes", () => {
    const html = md.render("- [ ] open\n- [x] done\n");
    expect(html).toContain('<input type="checkbox" class="task" tabindex="-1"> open');
    expect(html).toContain('<input type="checkbox" class="task" tabindex="-1" checked> done');
  });

  it("classifies and resolves links", () => {
    expect(classifyHref("javascript:alert(1)")).toBe("blocked");
    expect(classifyHref("https://x.y")).toBe("external");
    expect(classifyHref("../docs/spec.md")).toBe("note");
    expect(resolveRelative("notes/day/log.md", "../../docs/spec.md#x")).toBe("docs/spec.md");
  });
});

describe("executable cells", () => {
  const md = createRenderer();
  it("adds a run button to {run} fences and a badge to outputs", () => {
    const h = md.render("```python {run}\nprint(1)\n```\n\n```output {of=ab ok=true ms=12}\n1\n```\n");
    expect(h).toContain('class="nbcell" data-line="0"');
    expect(h).toContain('data-cell-line="0"');
    expect(h).toContain('class="language-python"');
    expect(h).toContain('class="nbout ok" data-line="4"');
    expect(h).toContain("✓ 12 ms");
  });
  it("escapes cell content and leaves plain fences alone", () => {
    const h = md.render("```js {run}\n</div><script>x</script>\n```\n```js\nplain\n```\n");
    expect(h).not.toContain("<script>");
    expect(h.match(/nbcell/g)?.length).toBe(1);
    expect(md.render("```output {ok=false}\nboom\n```\n")).toContain('class="nbout err"');
  });
});

describe("front matter", () => {
  const md = createRenderer();
  it("renders as a muted block, not a heading", () => {
    const h = md.render("---\ncaps: [fs.read]\ntitle: <b>x</b>\n---\n# Real\n");
    expect(h).toContain('<div class="frontmatter" data-line="0">caps: [fs.read]\ntitle: &lt;b&gt;x&lt;/b&gt;</div>');
    expect(h).not.toContain("<h2");
    expect(h).toContain('<h1 data-line="4">Real</h1>');
  });
  it("leaves a rule later in the note alone", () => {
    expect(md.render("text\n\n---\n")).toContain("<hr");
    expect(md.render("---\nno close\n")).toContain("<hr");
  });
});

it("renders opted-in notebook images and plots and escapes fallback text", () => {
  const render = (attrs: string, value: string) => md.render(`\x60\x60\x60output {${attrs}}\n${value}\n\x60\x60\x60`);
  expect(render("ok=true format=image", "data:image/png;base64,aGVsbG8=")).toContain('<img alt="Cell output"');
  expect(render("ok=true format=plot", "[1,2,1]")).toContain('points="4.00,156.00 200.00,4.00 396.00,156.00"');
  expect(render("ok=false format=plot", "[1,2]")).not.toContain("<svg");
  expect(render("ok=true", "[1,2]")).toContain("<code>[1,2]");
  expect(render("ok=true format=image", "<img onerror=x>")).toContain("&lt;img");
});
