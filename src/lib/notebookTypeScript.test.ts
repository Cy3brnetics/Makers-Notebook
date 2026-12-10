import { expect, it } from "vitest";
import { compileNotebookTypeScript } from "./notebookTypeScript";

it("compiles typed declarations and preserves the final expression", async () => {
  const result = await compileNotebookTypeScript("interface Reading { value: number }\nconst r: Reading = {value: 7};\nr.value");
  expect(result.javascript).not.toMatch(/interface|: Reading/);
  expect(result.javascript?.trim()).toMatch(/r.value;$/);
});

it("reports syntax errors at their position in the original cell", async () => {
  const result = await compileNotebookTypeScript("const n: number = 4;\nconst bad: = 1;");
  expect(result.diagnostic).toMatch(/cell.ts:2:12 TS1110: Type expected/);
  expect(result.javascript).toBeUndefined();
});
