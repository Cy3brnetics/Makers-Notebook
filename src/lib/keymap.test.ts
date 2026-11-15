import { describe, expect, it } from "vitest";
import { DEFAULT_KEYMAP, KeyMatcher, conflicts, keyString, resolveKeymap } from "./keymap";

const ev = (key: string, mods: Partial<Record<"ctrlKey" | "altKey" | "shiftKey" | "metaKey", boolean>> = {}) => ({
  key,
  ctrlKey: false,
  altKey: false,
  shiftKey: false,
  metaKey: false,
  ...mods,
});

describe("keymap", () => {
  it("formats key strings", () => {
    expect(keyString(ev("s", { ctrlKey: true }))).toBe("Ctrl+S");
    expect(keyString(ev("ArrowLeft", { altKey: true, shiftKey: true }))).toBe("Alt+Shift+ArrowLeft");
    expect(keyString(ev("Control", { ctrlKey: true }))).toBe("Ctrl");
  });

  it("has no conflicts and avoids the AUDIT.md reserved keys", () => {
    expect(conflicts(DEFAULT_KEYMAP)).toEqual([]);
    const reserved = ["Ctrl+B", "Ctrl+T", "Ctrl+Shift+T", "Ctrl+Shift+B", "Ctrl+Shift+C", "Ctrl+Shift+P", "Ctrl+Shift+F", "Ctrl+,"];
    for (const k of Object.values(DEFAULT_KEYMAP)) {
      expect(reserved).not.toContain(k);
      expect(k).not.toMatch(/Meta|Super/);
    }
  });

  it("matches direct bindings and leader chords", () => {
    const m = new KeyMatcher(DEFAULT_KEYMAP);
    expect(m.handle(ev("s", { ctrlKey: true }))).toBe("file.save");
    expect(m.handle(ev("k", { ctrlKey: true }))).toBe("pending");
    expect(m.handle(ev("v"))).toBe("build.verify");
    expect(m.handle(ev("k", { ctrlKey: true }))).toBe("pending");
    expect(m.handle(ev("u", { ctrlKey: true }))).toBe("build.upload");
    expect(m.handle(ev("x"))).toBeNull();
  });

  it("disarms the leader after the timeout", () => {
    let t = 0;
    const m = new KeyMatcher(DEFAULT_KEYMAP, 1000, () => t);
    t = 1;
    m.handle(ev("k", { ctrlKey: true }));
    t = 2000;
    expect(m.handle(ev("v"))).toBeNull();
  });

  it("applies overrides and ignores unknown actions", () => {
    const map = resolveKeymap({ "build.verify": "Alt+V", bogus: "Ctrl+Q" });
    expect(map["build.verify"]).toBe("Alt+V");
    expect("bogus" in map).toBe(false);
  });
});
