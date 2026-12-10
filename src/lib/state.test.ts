import { describe, expect, it } from "vitest";
import { app, columnLabel, columnsFrom, isFlowFile, isUiDesign, openAiControls, openFile, openFlow, openPlans, openSingleton, openUiBuilder, openWiki } from "./state.svelte";
import { SINGLETON_KINDS } from "./uiinspect";
import { DEFAULT_KEYMAP } from "./keymap";
import { WIKI_COMMANDS } from "./wiki/commands";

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
    expect(columnLabel(cols[5])).toBe("enclosure · CAD");
    expect(columnLabel(cols[6])).toBe("Settings");
    expect(columnLabel(cols[7])).toBe("Build");
    expect(columnLabel(cols[8])).toBe("last build");
  });

  it("restores and labels the wiki, UI builder, plan board and AI controls", () => {
    const cols = columnsFrom({
      version: 1,
      focused: 0,
      columns: [{ kind: "wiki" }, { kind: "uibuilder", path: "ui/dashboard.ui.json" }, { kind: "uibuilder" }, { kind: "plans" }, { kind: "aicontrols" }],
    });
    // A UI builder column needs its design path.
    expect(cols.map((c) => c.kind)).toEqual(["wiki", "uibuilder", "plans", "aicontrols"]);
    expect(cols.map(columnLabel)).toEqual(["Wiki", "dashboard · UI builder", "Plans", "AI controls"]);
  });
});

describe("the flow column", () => {
  it("opens *.flow.json files and the flow list once", () => {
    app.columns = [];
    app.focused = 0;
    expect(isFlowFile("flows/nightly.flow.json")).toBe(true);
    expect(isFlowFile("flows/nightly.json")).toBe(false);
    openFile("flows/nightly.flow.json");
    expect(app.columns.at(-1)).toMatchObject({ kind: "flow", path: "flows/nightly.flow.json" });
    expect(columnLabel(app.columns.at(-1)!)).toBe("nightly · flow");
    openFlow();
    openFlow();
    expect(app.columns.filter((c) => c.kind === "flow" && !("path" in c && c.path))).toHaveLength(1);
    expect(columnLabel({ id: 1, kind: "flow" })).toBe("Flows");
  });
});

describe("opening the new columns", () => {
  it("opens UI designs in the UI builder and seeded singletons once", () => {
    app.columns = [];
    app.focused = 0;
    expect(isUiDesign("ui/panel.ui.json")).toBe(true);
    expect(isUiDesign("ui.json")).toBe(false);
    openFile("ui/panel.ui.json");
    expect(app.columns.at(-1)).toMatchObject({ kind: "uibuilder", path: "ui/panel.ui.json" });
    openUiBuilder();
    expect(app.columns.at(-1)).toMatchObject({ kind: "uibuilder", path: "ui/dashboard.ui.json" });

    openPlans();
    openSingleton("plans");
    expect(app.columns.filter((c) => c.kind === "plans")).toHaveLength(1);

    openWiki();
    const wiki = app.columns.find((c) => c.kind === "wiki")!;
    wiki.width = 700;
    // Asking for a view replaces the column in place (it reads its seed on mount), keeping its width.
    openWiki({ tab: "graph" });
    const again = app.columns.filter((c) => c.kind === "wiki");
    expect(again).toHaveLength(1);
    expect(again[0]).toMatchObject({ tab: "graph", width: 700 });
    expect(again[0].id).not.toBe(wiki.id);
    expect(app.columns[app.focused].kind).toBe("wiki");
    // Without a seed an open column is only focused.
    const id = again[0].id;
    openWiki();
    expect(app.columns.find((c) => c.kind === "wiki")!.id).toBe(id);

    openAiControls("guard");
    expect(app.columns.find((c) => c.kind === "aicontrols")).toMatchObject({ tab: "guard" });
    app.columns = [];
  });

  it("registers the new kinds for the UI tools and the keymap", () => {
    for (const k of ["wiki", "plans", "aicontrols"]) expect(SINGLETON_KINDS).toContain(k);
    for (const a of ["plans.open", "aicontrols.open", "uibuilder.open"] as const) expect(DEFAULT_KEYMAP[a]).toMatch(/^Ctrl\+Alt\+[A-Z]$/);
    // Every wiki palette command has a binding except rename (Shift+F2 stays inside the column).
    const bound = WIKI_COMMANDS.filter((c) => c.id in DEFAULT_KEYMAP).map((c) => c.id);
    expect(bound).toHaveLength(WIKI_COMMANDS.length - 1);
    expect(bound).not.toContain("wiki.rename");
  });
});
