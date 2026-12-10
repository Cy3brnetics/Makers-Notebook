import { describe, expect, it } from "vitest";
import { hit, moved, parseSketch, simplify, toSvg, type Pt, type Sketch } from "./md/sketch";

describe("sketch files", () => {
  it("simplifies strokes with Ramer–Douglas–Peucker", () => {
    const line: Pt[] = Array.from({ length: 50 }, (_, i) => [i, i * 0.5 + (i % 2 ? 0.1 : -0.1)]);
    expect(simplify(line, 0.8)).toEqual([line[0], line[49]]);
    const corner: Pt[] = [[0, 0], [5, 0], [10, 0], [10, 5], [10, 10]];
    expect(simplify(corner, 0.5)).toEqual([[0, 0], [10, 0], [10, 10]]);
    expect(simplify([[1, 1]])).toEqual([[1, 1]]);
  });

  it("writes small SVG with one-decimal numbers and reads it back", () => {
    const sk: Sketch = {
      width: 400,
      height: 200,
      shapes: [
        { t: "path", pts: Array.from({ length: 30 }, (_, i) => [10 + i * 3.33333, 20 + i * 1.66666] as Pt), c: "#d1242f", w: 2 },
        { t: "line", x1: 0, y1: 0, x2: 100, y2: 50, c: "#0969da", w: 3, arrow: true },
        { t: "rect", x: 10, y: 10, w: 50, h: 20, c: "#1f2328", sw: 2 },
        { t: "ellipse", cx: 200, cy: 100, rx: 30, ry: 20, c: "#1a7f37", sw: 1 },
        { t: "text", x: 5, y: 190, text: "R1 <10k> & \"C\"", c: "#8250df", size: 16 },
        { t: "path", pts: [[1, 1], [50, 50]], c: "#ca8a04", w: 8, o: 0.4 },
      ],
    };
    const svg = toSvg(sk);
    expect(svg).not.toMatch(/\d\.\d\d/); // one decimal at most
    expect(svg.match(/<path d="M10 20L[^"]*"/)?.[0].split(" ").length).toBeLessThan(6); // 30 collinear points → 2
    expect(svg).toContain("R1 &lt;10k&gt; &amp; &quot;C&quot;");
    expect(svg.length).toBeLessThan(1500);
    const back = parseSketch(svg)!;
    expect(back.width).toBe(400);
    expect(back.shapes.map((s) => s.t)).toEqual(["path", "line", "rect", "ellipse", "text", "path"]);
    expect(back.shapes[1]).toMatchObject({ t: "line", arrow: true, x2: 100 });
    expect(back.shapes[4]).toMatchObject({ text: 'R1 <10k> & "C"' });
    expect(back.shapes[5]).toMatchObject({ o: 0.4, w: 8 });
    expect(toSvg(back)).toBe(svg); // stable round trip
  });

  it("never writes or keeps anything active", () => {
    const evil: Sketch = { width: 100, height: 100, shapes: [{ t: "text", x: 0, y: 10, text: "<script>alert(1)</script>", c: "javascript:alert(1)", size: 12 }, { t: "path", pts: [[0, 0], [5, 5]], c: "url(#x)", w: 1 }] };
    const svg = toSvg(evil);
    expect(svg).not.toMatch(/<script|javascript:|url\(|on\w+=/i);
    const hostile = `<svg viewBox="0 0 10 10" onload="alert(1)"><script>alert(1)</script><foreignObject><div>x</div></foreignObject>
      <path d="M0 0L5 5" stroke="#ff0000" onclick="alert(1)"/><image href="javascript:alert(1)"/><path d="M0 0 C 1 1 2 2 3 3" stroke="red"/>
      <line x1="0" y1="0" x2="1" y2="1" stroke="javascript:alert(1)" style="background:url(x)"/><a href="javascript:alert(1)"><text x="1" y="1">hi</text></a></svg>`;
    const parsed = parseSketch(hostile)!;
    expect(parsed.shapes.map((s) => s.t)).toEqual(["path", "line", "text"]);
    const out = toSvg(parsed);
    expect(out).not.toMatch(/script|onload|onclick|javascript|foreignObject|<image|<a |style=/i);
    expect(out).toContain('stroke="#ff0000"');
    expect(parseSketch("not svg")).toBeNull();
  });

  it("hit-tests and moves shapes", () => {
    const l = { t: "line" as const, x1: 0, y1: 0, x2: 100, y2: 0, c: "#000000", w: 2 };
    expect(hit(l, 50, 3)).toBe(true);
    expect(hit(l, 50, 30)).toBe(false);
    expect(moved(l, 10, 5)).toMatchObject({ x1: 10, y1: 5, x2: 110, y2: 5 });
    const r = { t: "rect" as const, x: 0, y: 0, w: 100, h: 50, c: "#000000", sw: 2 };
    expect(hit(r, 0, 25)).toBe(true);
    expect(hit(r, 50, 25)).toBe(false); // inside, away from the outline
  });
});
