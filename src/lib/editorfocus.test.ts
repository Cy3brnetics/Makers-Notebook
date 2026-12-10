import { beforeEach, describe, expect, it } from "vitest";
import { _resetEditorFocus, currentFocus, MAX_SELECTION, noteEditorFocus, openFiles, registerEditor, unregisterEditor } from "./editorfocus";
import { tauriArgs } from "./tauriargs";

describe("editor focus for the AI", () => {
  beforeEach(() => _resetEditorFocus());

  it("reports the most recently focused editor and the other open files", () => {
    registerEditor(1, () => ({ path: "a.cpp", cursor_line: 3, selection: null }));
    registerEditor(2, () => ({ path: "b.h", cursor_line: 1, selection: "x".repeat(MAX_SELECTION + 10) }));
    expect(currentFocus()?.path).toBe("a.cpp");
    noteEditorFocus(2);
    const f = currentFocus();
    expect(f?.path).toBe("b.h");
    expect(f?.selection?.length).toBe(MAX_SELECTION);
    expect(openFiles()).toEqual(["a.cpp"]);
    unregisterEditor(2);
    expect(currentFocus()?.path).toBe("a.cpp");
    expect(openFiles()).toEqual([]);
  });

  it("skips editors that offer nothing (encrypted notes)", () => {
    registerEditor(1, () => ({ path: "a.md" }));
    registerEditor(2, () => null);
    noteEditorFocus(2);
    expect(currentFocus()?.path).toBe("a.md");
  });
});

describe("tauri argument keys", () => {
  it("adds camelCase aliases for snake_case keys and drops undefined", () => {
    expect(tauriArgs({ id: "x", group_by: "tag", lease_s: 60, gone: undefined })).toEqual({ id: "x", group_by: "tag", groupBy: "tag", lease_s: 60, leaseS: 60 });
  });
});
