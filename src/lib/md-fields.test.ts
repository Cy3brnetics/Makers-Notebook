import { describe, expect, it } from "vitest";
import { collectVars, parseInput, parseProgress, replaceDraw, setInputValue, setProgress } from "./md/fields";
import { createRenderer } from "./markdown";

/** Apply a one-line write-back the way the editor does, and return the diff. */
function writeBack(doc: string, line: number, f: (s: string) => string | null): { doc: string; changed: number[] } {
  const lines = doc.split("\n");
  const next = f(lines[line]);
  if (next === null) throw new Error("not found");
  const out = lines.slice();
  out[line] = next;
  return { doc: out.join("\n"), changed: out.map((l, i) => (l === lines[i] ? -1 : i)).filter((i) => i >= 0) };
}

describe("inline field grammar", () => {
  it("parses each control kind", () => {
    expect(parseInput("slider", "servo_angle 0..180 = 90")).toEqual({ kind: "slider", name: "servo_angle", value: "90", min: 0, max: 180, step: undefined });
    expect(parseInput("slider", "x 0..1 step 0.1 = 0.5")?.step).toBe(0.1);
    expect(parseInput("slider", "x 0..10 = 99")?.value).toBe("10"); // clamped
    expect(parseInput("slider", "x 5..1 = 2")).toBeNull();
    expect(parseInput("toggle", "led = on")?.value).toBe("on");
    expect(parseInput("toggle", "led = maybe")?.value).toBe("off");
    expect(parseInput("select", "mode a|b|c = b")?.options).toEqual(["a", "b", "c"]);
    expect(parseInput("select", "mode a|b = z")?.value).toBe("a");
    expect(parseInput("number", "r1 = 4k7")?.value).toBe("4k7");
    expect(parseInput("number", "1bad = 3")).toBeNull();
    expect(parseInput("other", "x = 1")).toBeNull();
    expect(parseProgress("40/100")?.frac).toBe(0.4);
    expect(parseProgress("75%")?.frac).toBe(0.75);
    expect(parseProgress("lots")).toBeNull();
  });

  it("collects variables, skipping fenced code", () => {
    const v = collectVars("[slider:: a 0..10 = 4] [toggle:: led = on] [number:: r = 4k7] [vin:: 5]\n```\n[vin:: 99]\n```\n[note:: hello] [select:: m x|y = x]");
    expect(Object.fromEntries(v)).toEqual({ a: 4, led: 1, r: 4700, vin: 5 });
  });
});

describe("write-back edits", () => {
  const doc = "# Servo\n\nAngle [slider:: servo_angle 0..180 = 90] and [toggle:: led = on]\n\nDone [progress:: 4/10]\n";

  it("slider: only the value on its own line changes", () => {
    const r = writeBack(doc, 2, (l) => setInputValue(l, "slider", "servo_angle", "120"));
    expect(r.changed).toEqual([2]);
    expect(r.doc.split("\n")[2]).toBe("Angle [slider:: servo_angle 0..180 = 120] and [toggle:: led = on]");
  });

  it("toggle: flips its own field, not a similarly named one", () => {
    const line = "[toggle:: led2 = on] [toggle:: led = on]";
    expect(setInputValue(line, "toggle", "led", "off")).toBe("[toggle:: led2 = on] [toggle:: led = off]");
    expect(setInputValue("[toggle:: led]", "toggle", "led", "on")).toBe("[toggle:: led = on]");
    expect(setInputValue("nothing here", "toggle", "led", "on")).toBeNull();
  });

  it("values cannot break out of the field", () => {
    expect(setInputValue("[number:: r = 1]", "number", "r", "2] [x:: 3")).toBe("[number:: r = 2 [x:: 3]");
    expect(setInputValue("[number:: r = 1]", "number", "r.*", "2")).toBeNull();
  });

  it("progress: keeps its form and picks the n-th bar on the line", () => {
    const r = writeBack(doc, 4, (l) => setProgress(l, 0, 0.7));
    expect(r.changed).toEqual([4]);
    expect(r.doc.split("\n")[4]).toBe("Done [progress:: 7/10]");
    expect(setProgress("[progress:: 10%] [progress:: 20%]", 1, 0.55)).toBe("[progress:: 10%] [progress:: 55%]");
    expect(setProgress("[progress:: 10%]", 3, 0.5)).toBeNull();
  });

  it("draw placeholders are replaced by the sketch link", () => {
    expect(replaceDraw("a {{draw}} b {{ draw }}", 1, "![sketch](attachments/sketch-x.svg)")).toBe("a {{draw}} b ![sketch](attachments/sketch-x.svg)");
    expect(replaceDraw("none", 0, "x")).toBeNull();
  });

  it("the rendered controls point at the right source lines", () => {
    const md = createRenderer();
    const src = "intro\n\n- item [toggle:: a = on]\n- two\n  [slider:: b 0..5 = 1]\n\n> [!note] T\n> x\n> [number:: c = 3]\n\n| k | v |\n|---|---|\n| p | [progress:: 1/2] [progress:: 2/2] |\n\n```tabs\n--- One\n[toggle:: d = off]\n```\n";
    const h = md.render(src);
    const lines = src.split("\n");
    for (const [name, kind] of [["a", "toggle"], ["b", "slider"], ["c", "number"], ["d", "toggle"]]) {
      const m = new RegExp(`data-kind="${kind}" data-name="${name}" data-line="(\\d+)"`).exec(h);
      expect(m, name).not.toBeNull();
      expect(lines[Number(m![1])]).toContain(`[${kind}:: ${name}`);
    }
    const bars = [...h.matchAll(/data-kind="progress" data-line="(\d+)" data-nth="(\d+)"/g)].map((m) => [Number(m[1]), Number(m[2])]);
    expect(bars).toEqual([[12, 0], [12, 1]]);
  });
});
