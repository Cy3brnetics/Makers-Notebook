import { describe as group, expect, it } from "vitest";
import { describe, firstEdge, fmtTime, levelAt } from "./logicapi";

group("logic analyzer helpers", () => {
  it("finds levels and edges", () => {
    const c = { name: "D0", initial: true, edges: [5, 10, 20], truncated: false };
    expect([0, 4, 5, 9, 10, 19, 20, 100].map((i) => levelAt(c, i))).toEqual([true, true, false, false, true, true, false, false]);
    expect(firstEdge(c.edges, 0)).toBe(0);
    expect(firstEdge(c.edges, 6)).toBe(1);
    expect(firstEdge(c.edges, 21)).toBe(3);
  });

  it("formats times and decoders", () => {
    expect(fmtTime(12.5e-6)).toBe("12.5 µs");
    expect(fmtTime(0.0032)).toBe("3.2 ms");
    expect(fmtTime(250e-9)).toBe("250 ns");
    expect(describe({ type: "uart", ch: 0, baud: 9600, bits: 8, parity: "none", invert: false }, ["TX"])).toBe("UART 9600 baud on TX");
    expect(describe({ type: "spi", sck: 1, mosi: 2, miso: null, cs: null, cpol: true, cpha: true, bits: 8, lsb_first: false }, ["a", "SCK"])).toBe("SPI mode 3 SCK SCK");
  });
});

import { sohSeries } from "./scpiapi";
group("battery log", () => {
  it("builds a capacity-per-test series for one cell", () => {
    const csv = "time,cell,mode,setpoint,cutoff_v,mah,wh,seconds,reason,log\nt,A1,Cc,1,3,2400.5,9,1,cutoff,l\nt,B2,Cc,1,3,1000,3,1,cutoff,l\nt,A1,Cc,1,3,500,2,1,time,l\nt,A1,Cc,1,3,2350,8.8,1,cutoff,l\n";
    expect(sohSeries(csv, "A1")).toEqual([[1, 2400.5], [2, 2350]]);
  });
});
