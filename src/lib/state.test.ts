import { describe, expect, it } from "vitest";
import { columnLabel, columnsFrom } from "./state.svelte";

describe("columnsFrom and columnLabel", () => {
  it("restores singleton columns without undefined path properties and labels them safely", () => {
    const layout = {
      version: 1 as const,
      focused: 0,
      columns: [
        { kind: "editor", path: "cad/enclosure.scad" },
        { kind: "editor", path: "README.md" },
        { kind: "workbench" },
        { kind: "mindmap", path: "README.md" },
        { kind: "kanban", path: "README.md" },
        { kind: "cad", path: "cad/enclosure.scad" },
        { kind: "settings" },
        { kind: "build" },
        { kind: "binary" },
      ],
    };
    const cols = columnsFrom(layout);
    expect(cols).toHaveLength(9);
    const workbench = cols[2];
    expect(workbench.kind).toBe("workbench");
    expect("path" in workbench).toBe(false);
    expect(columnLabel(workbench)).toBe("Workbench");

    expect(columnLabel(cols[0])).toBe("enclosure.scad");
    expect(columnLabel(cols[3])).toBe("README.md · map");
    expect(columnLabel(cols[4])).toBe("README.md · board");
    expect(columnLabel(cols[5])).toBe("enclosure.scad · 3D");
    expect(columnLabel(cols[6])).toBe("Settings");
    expect(columnLabel(cols[7])).toBe("Build");
    expect(columnLabel(cols[8])).toBe("last build");
  });
});
