import { describe, expect, it } from "vitest";
import { classifyHref, createRenderer } from "./markdown";

const md = createRenderer();
const r = (s: string) => md.render(s);

describe("Obsidian-style markdown", () => {
  it("renders callouts, with titles, aliases and folding", () => {
    const h = r("> [!warning] Mind the polarity\n> The barrel jack is centre-negative.\n");
    expect(h).toContain('class="callout callout-warning"');
    expect(h).toContain('<div class="callout-title"><span class="callout-icon">⚠</span> Mind the polarity</div>');
    expect(h).toContain("<p");
    expect(h).toContain("The barrel jack is centre-negative.</p>");
    expect(h).not.toContain("[!warning]");
    expect(r("> [!tldr]\n> short\n")).toContain("callout-abstract");
    expect(r("> [!bug]\n> x\n")).toContain("callout-danger");
    const folded = r("> [!faq]- How?\n> Like this.\n");
    expect(folded).toContain("<details");
    expect(folded).toContain('<summary class="callout-title"><span class="callout-icon">?</span> How?</summary>');
    expect(folded).not.toContain(" open");
    expect(r("> [!tip]+ Open\n> body\n")).toMatch(/<details[^>]* open/);
    const titleOnly = r("> [!note] Just a title\n");
    expect(titleOnly).toContain("Just a title</div>");
    expect(titleOnly).not.toContain("<p");
    expect(r("> plain quote\n")).not.toContain("callout");
    expect(r("> [!note] <script>x</script>\n> y\n")).toContain("&lt;script&gt;");
  });

  it("links #tags and highlights ==text==, but not headings, code or urls", () => {
    const h = r("Working on #motor-driver and #esp32/i2s, see ==this==.\n\n# Heading\n\n`#code` http://x.org/#anchor #123\n");
    expect(h).toContain('<a href="mn-tag:motor-driver" class="tag">#motor-driver</a>');
    expect(h).toContain('<a href="mn-tag:esp32%2Fi2s" class="tag">#esp32/i2s</a>');
    expect(h).toContain("<mark>this</mark>");
    expect(h).not.toContain("mn-tag:Heading");
    expect(h).not.toContain("mn-tag:code");
    expect(h).not.toContain("mn-tag:anchor");
    expect(h).not.toContain("mn-tag:123");
    expect(classifyHref("mn-tag:x")).toBe("tag");
  });

  it("embeds images and links embedded notes; project images load through the app", () => {
    expect(r("![[photos/board.jpg]]\n")).toContain('<img class="embed" data-mn-src="photos/board.jpg" alt="photos/board.jpg">');
    expect(r("![[board.png|300]]\n")).toContain('width="300"');
    expect(r("![[Motor driver]]\n")).toContain('<a href="mn-wiki:Motor%20driver" class="wiki embed">↪ Motor driver</a>');
    const img = r("![wiring](img/wiring%20v2.png) ![logo](https://example.org/l.png)\n");
    expect(img).toContain('data-mn-src="img/wiring v2.png"');
    expect(img).toContain('src="https://example.org/l.png"');
  });
});
