import { describe, expect, it } from "vitest";
import { fileMatches, pluginForFile } from "./pluginFiles";

const plugin = (id: string, state: string, files: { ext: string[]; column: string; match?: string | null }[]) => ({
  id,
  state: { state } as never,
  contributes: { columns: [{ id: "main", title: `${id} view`, ui: "ui/index.html" }], commands: [], statusbar: [], tools: [], files },
});

describe("plugin file associations", () => {
  it("matches by extension and/or pattern", () => {
    expect(fileMatches({ ext: ["h"], column: "main", match: "board\\.h$" }, "src/board.h")).toBe(true);
    expect(fileMatches({ ext: ["h"], column: "main", match: "board\\.h$" }, "src/main.h")).toBe(false);
    expect(fileMatches({ ext: [".CSV"], column: "main" }, "data/log.csv")).toBe(true);
    expect(fileMatches({ ext: [], column: "main", match: "(?i)^pins/" }, "PINS/a.txt")).toBe(true);
    expect(fileMatches({ ext: [], column: "main" }, "anything")).toBe(false);
    expect(fileMatches({ ext: [], column: "main", match: "([" }, "x")).toBe(false);
  });

  it("only active plugins with a real column take the file", () => {
    const list = [
      plugin("off", "quarantined", [{ ext: ["csv"], column: "main" }]),
      plugin("broken", "approved", [{ ext: ["csv"], column: "missing" }]),
      plugin("csvview", "approved", [{ ext: ["csv"], column: "main" }]),
      plugin("later", "dev_mode", [{ ext: ["csv"], column: "main" }]),
    ];
    expect(pluginForFile("log.csv", list as never)).toEqual({ plugin: "csvview", column: "main", title: "csvview view" });
    expect(pluginForFile("log.txt", list as never)).toBeNull();
  });
});
