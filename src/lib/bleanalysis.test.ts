import { describe, expect, it } from "vitest";
import { captureCsv, crackChecksum, framing, parseHex, variability, ALGOS } from "./bleanalysis";

const modbus = ALGOS.find((a) => a.name === "CRC-16/MODBUS")!.fn;
const sum8 = ALGOS.find((a) => a.name === "sum8 (mod 256)")!.fn;

describe("BLE protocol analysis", () => {
  it("finds framing and static bytes", () => {
    const pkts = [parseHex("55 aa 01 10 20"), parseHex("55aa 02 11 21"), parseHex("55 aa 03 12 22"), parseHex("55 aa 01")];
    const f = framing(pkts);
    expect(f).toEqual({ length: 5, share: 0.75, header: [0x55, 0xaa] });
    expect(variability(pkts.slice(0, 3))).toEqual([1, 1, 3, 3, 3]);
  });

  it("known check values", () => {
    expect(modbus([...new TextEncoder().encode("123456789")])).toBe(0x4b37);
    expect(ALGOS.find((a) => a.name === "CRC-16/XMODEM")!.fn([...new TextEncoder().encode("123456789")])).toBe(0x31c3);
    expect(ALGOS.find((a) => a.name === "CRC-8/MAXIM (1-Wire)")!.fn([...new TextEncoder().encode("123456789")])).toBe(0xa1);
  });

  it("cracks a sum8 tail and a Modbus CRC", () => {
    const mk = (d: number[]) => [0xab, 0xcd, ...d, sum8([0xab, 0xcd, ...d])];
    const pkts = [mk([1, 2, 3, 4]), mk([9, 0, 7, 1]), mk([200, 13, 5, 77]), mk([3, 3, 3, 3])];
    const hits = crackChecksum(pkts);
    expect(hits[0]).toMatchObject({ algo: "sum8 (mod 256)", at: 6, from: 0 });
    // Modbus RTU frame: unit, fn, data, CRC little-endian.
    const rtu = (d: number[]) => { const c = modbus(d); return [...d, c & 0xff, c >> 8]; };
    const frames = [rtu([1, 3, 0, 0, 0, 10]), rtu([1, 3, 0, 4, 0, 2]), rtu([1, 3, 0, 8, 0, 1]), rtu([1, 3, 1, 0, 0, 5])];
    expect(crackChecksum(frames).some((h) => h.algo === "CRC-16/MODBUS" && h.order === "LE" && h.from === 0 && h.at === 6)).toBe(true);
    expect(crackChecksum(frames.slice(0, 2))).toEqual([]);
  });

  it("exports CSV", () => {
    expect(captureCsv([{ ms: 1500, raw: "1b 84 70" }])).toBe("time_s,length,hex\n1.500,3,1b8470\n");
  });
});
