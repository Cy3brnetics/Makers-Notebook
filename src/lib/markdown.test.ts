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
