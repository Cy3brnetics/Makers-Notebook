import { describe, expect, it } from "vitest";
import { BLOCKS, blocksCatalog, blocksToolSchema, normalizeParams, renderBlock } from "./md/blocks";
import { slashOptions } from "./md/slash";
import { createRenderer } from "./markdown";

const md = createRenderer();

describe("block catalog", () => {
  it("is plain JSON with unique ids and typed params", () => {
    const cat = blocksCatalog();
    const json = JSON.parse(JSON.stringify(cat));
    expect(json).toEqual(cat);
    const ids = cat.blocks.map((b) => b.id);
    expect(new Set(ids).size).toBe(ids.length);
    for (const id of ["status-table", "test-log", "pinout", "wiring", "bom", "decision", "experiment", "measurement-log", "checklist", "color-legend", "sketch", "tabs"]) expect(ids).toContain(id);
    for (const b of cat.blocks) for (const p of b.params) expect(["string", "number", "boolean", "enum", "list", "rows"]).toContain(p.type);
    expect(cat.palette.semantic).toContain("ok");
    expect(blocksToolSchema().input_schema).toMatchObject({ required: ["id"] });
  });

  it("every block renders with defaults into Markdown the renderer understands", () => {
    for (const b of BLOCKS) {
      const text = renderBlock(b.id);
      expect(text.length, b.id).toBeGreaterThan(5);
      const h = md.render(text);
      expect(h, b.id).not.toMatch(/<script|onerror|javascript:/i);
      expect(h, b.id).not.toContain("mdexpr err");
    }
    expect(md.render(renderBlock("pinout"))).toContain('class="mdpinout"');
    expect(md.render(renderBlock("wiring"))).toContain('class="mdwiring"');
    expect(md.render(renderBlock("bom"))).toContain('class="num total"');
    expect(md.render(renderBlock("tabs"))).toContain('class="mdtabs"');
    expect(md.render(renderBlock("status-table"))).toContain('class="badge c-ok"');
    expect(md.render(renderBlock("checklist", { items: ["a", "b"], done: 1 }))).toContain('title="1 of 2 tasks done"');
    expect(md.render(renderBlock("controls"))).toContain(">300 Ω<");
    expect(md.render(renderBlock("flowchart"))).toContain('class="mdflow"');
    expect(md.render(renderBlock("measurement-log"))).toContain('class="cell c-error"');
    expect(md.render(renderBlock("sketch"))).toContain("mddraw");
  });

  it("coerces params and keeps hostile values inside their syntax", () => {
    expect(normalizeParams(BLOCKS.find((b) => b.id === "decision")!, { status: "bogus" }).status).toBe("proposed");
    const t = renderBlock("status-table", { rows: [{ item: "A|B", status: "pass", note: "<script>alert(1)</script>" }] });
    expect(t).toContain("A\\|B");
    expect(md.render(t)).not.toContain("<script>");
    const p = renderBlock("pinout", { board: "nano\n```\n<script>", pins: [["LED, X: 1", "13", "red"]] });
    expect(p.match(/```/g)?.length).toBe(2);
    expect(() => renderBlock("nope")).toThrow(/unknown block/);
  });

  it("feeds the / menu", () => {
    const labels = slashOptions().map((o) => o.label);
    expect(labels).toContain("/draw");
    expect(labels).toContain("/bom");
    expect(labels).toContain("/red");
  });
});
