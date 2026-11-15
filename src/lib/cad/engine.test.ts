import { describe, expect, it } from "vitest";
import { diagnostics, projectPath } from "./engine";

describe("OpenSCAD diagnostics", () => {
  it("parses errors and warnings with locations", () => {
    const d = diagnostics([
      "Parsing design (AST generation)...",
      "ERROR: Parser error: syntax error in file /project/cad/case.scad, line 12",
      "WARNING: Ignoring unknown module 'peg' in file /project/cad/case.scad, line 3",
      "WARNING: Can't open library 'BOSL2/std.scad'. in file /project/cad/case.scad, line 1",
      "TRACE: called by 'x'",
    ]);
    expect(d).toHaveLength(3);
    expect(d[0]).toEqual({ severity: "error", message: "Parser error: syntax error", file: "/project/cad/case.scad", line: 12 });
    expect(d[1].message).toBe("Ignoring unknown module 'peg'");
    expect(projectPath(d[2].file)).toBe("cad/case.scad");
    expect(projectPath("/libraries/BOSL2/std.scad")).toBeNull();
  });
});

describe("render queue", () => {
  it("cancels only renders of the same column", async () => {
    // A fake Worker that answers each request on the next tick.
    const sent: number[] = [];
    class FakeWorker {
      onmessage: ((e: MessageEvent) => void) | null = null;
      postMessage(m: { id: number }) {
        sent.push(m.id);
        setTimeout(() => this.onmessage?.({ data: { id: m.id, ok: true, stl: null, log: [], ms: 1, exit: "ok" } } as MessageEvent), 0);
      }
      terminate() {}
    }
    (globalThis as unknown as { Worker: unknown }).Worker = FakeWorker;
    const { render } = await import("./engine");
    const req = { main: "/project/a.scad", files: [], args: [], backend: "manifold" } as never;
    const a1 = render(req, "a");
    const b1 = render(req, "b");
    const a2 = render(req, "a");
    const [ra1, rb1, ra2] = await Promise.all([a1, b1, a2]);
    expect(ra1.exit).toBe("cancelled");
    expect(rb1.exit).toBe("ok");
    expect(ra2.exit).toBe("ok");
  });
});
