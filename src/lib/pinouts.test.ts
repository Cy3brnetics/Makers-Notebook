import { describe, expect, it } from "vitest";
import { BOARDS, categories, matches, validateBoard, type Pin } from "./pinouts";

const pin = (board: string, macro: string): Pin => {
  const b = BOARDS.find((x) => x.id === board)!;
  return [...b.left, ...b.right].find((p) => p.macro === macro)!;
};

describe("pinouts", () => {
  it("has the right header sizes", () => {
    const n = Object.fromEntries(BOARDS.map((b) => [b.id, [b.left.length, b.right.length]]));
    expect(n["arduino-nano"]).toEqual([15, 15]);
    expect(n["rpi-pico"]).toEqual([20, 20]);
    expect(n["esp32-s3-devkitc-1"]).toEqual([22, 22]);
    expect(n["stm32-blackpill-f411"]).toEqual([20, 20]);
    expect(n["teensy-41"]).toEqual([24, 24]);
    for (const b of BOARDS) expect(validateBoard(b)).toEqual([]);
  });

  it("derives RP2040 functions from the GPIO number", () => {
    expect(pin("rpi-pico", "0").fn).toEqual(["PWM0A", "SPI0 RX", "UART0 TX", "I2C0 SDA"]);
    expect(pin("rpi-pico", "4").fn).toContain("UART1 TX");
    expect(pin("rpi-pico", "13").fn).toEqual(["PWM6B", "SPI1 CSn", "UART0 RX", "I2C0 SCL"]);
    expect(pin("rpi-pico", "26").fn).toContain("ADC0");
    expect(pin("rpi-pico", "27").fn).toContain("I2C1 SCL");
  });

  it("filters by category and text", () => {
    const a4 = pin("arduino-nano", "A4");
    expect(categories(a4)).toEqual(["ADC", "I2C"]);
    expect(matches(a4, ["I2C"], "")).toBe(true);
    expect(matches(a4, ["I2C", "PWM"], "")).toBe(false);
    expect(matches(a4, [], "sda")).toBe(true);
    const nanoPwm = BOARDS[0].left.concat(BOARDS[0].right).filter((p) => matches(p, ["PWM"], "")).map((p) => p.macro).sort();
    expect(nanoPwm).toEqual(["10", "11", "3", "5", "6", "9"]);
    expect(categories(pin("esp32-s3-devkitc-1", "GPIO4"))).toEqual(["PWM", "ADC", "TOUCH"]);
    expect(matches(pin("teensy-41", "22"), ["CAN"], "")).toBe(true);
  });

  it("rejects malformed board files", () => {
    expect(validateBoard({ id: "x", name: "X", mcu: "Y", left: [{ label: "1" }], right: [] })).toEqual(['left[0]: "fn" must be a list']);
    expect(validateBoard(null)).toEqual(["not an object"]);
  });
});
