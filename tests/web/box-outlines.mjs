// Exercise the browser SVG geometry APIs used by the studio importer.
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { chromium } from "playwright";
import ts from "typescript";

const source = await readFile(new URL("../../src/lib/outline.ts", import.meta.url), "utf8");
const { outputText } = ts.transpileModule(source, {
  compilerOptions: { module: ts.ModuleKind.ESNext, target: ts.ScriptTarget.ES2022 },
});
const browser = await chromium.launch();
try {
  const page = await browser.newPage();
  const result = await page.evaluate(async url => {
    const { outlineFrom, area2 } = await import(url);
    const svg = '<svg xmlns="http://www.w3.org/2000/svg"><rect width="100" height="50"/>' +
      '<g transform="translate(10 5)"><path d="M0 0h80v40h-80z m20 10h40v20h-40z"/></g></svg>';
    const { points, aspect } = outlineFrom("compound.svg", svg);
    return { aspect, areas: points.map(area2), bounds: points.map(ring => [
      Math.min(...ring.map(p => p[0])), Math.min(...ring.map(p => p[1])),
    ]) };
  }, "data:text/javascript;base64," + Buffer.from(outputText).toString("base64"));
  assert.equal(result.aspect, 2);
  assert.deepEqual(result.areas.map(Math.sign), [1, -1, 1]);
  assert.deepEqual(result.bounds, [[0, 0], [0.1, 0.1], [0.3, 0.3]]);
} finally {
  await browser.close();
}
