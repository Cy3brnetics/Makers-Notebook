// MCU pinout explorer data (Phase 10, §3.16.2). Header pins as seen from the
// top with the USB connector at the top, left header then right header, both
// listed from the USB end. Function lists come from the vendors' pinout cards
// and datasheets; pins that can be remapped (ESP32 GPIO matrix) list only the
// fixed and default functions. Check the board's own card before wiring.
//
// Projects can add boards as `.maker/pinouts/<id>.json` with the same shape.

export interface Pin {
  /** What is printed on the board: "D3", "GP4", "PB6", "3V3". */
  label: string;
  /** Code name copied on click: "3", "GP4", "PB6", "GPIO18". Missing for power pins. */
  macro?: string;
  /** Functions like "PWM", "ADC1_CH3", "I2C0 SDA", "SPI1 SCK", "UART2 TX", "TOUCH4", "USB D-", "CAN1 TX". */
  fn: string[];
  kind?: "power" | "gnd" | "ctrl";
  note?: string;
}

export interface Board {
  id: string;
  name: string;
  mcu: string;
  left: Pin[];
  right: Pin[];
  note?: string;
  source?: string;
}

export const CATEGORIES = ["PWM", "ADC", "DAC", "I2C", "SPI", "UART", "CAN", "TOUCH", "USB"] as const;
export type Category = (typeof CATEGORIES)[number];

/** Which categories a pin belongs to (from its function names). */
export function categories(p: Pin): Category[] {
  return CATEGORIES.filter((c) => p.fn.some((f) => f === c || f.startsWith(c)));
}

/** Pins matching every chosen category and the search text (label, macro, functions, note). */
export function matches(p: Pin, cats: Category[], q: string): boolean {
  const mine = categories(p);
  if (!cats.every((c) => mine.includes(c))) return false;
  const t = q.trim().toLowerCase();
  if (!t) return true;
  return [p.label, p.macro ?? "", p.note ?? "", ...p.fn].some((s) => s.toLowerCase().includes(t));
}

const pw = (label: string): Pin => ({ label, fn: [], kind: label.includes("GND") ? "gnd" : "power" });
const ctrl = (label: string, note?: string): Pin => ({ label, fn: [], kind: "ctrl", note });

// ---------------------------------------------------------------- Arduino Nano

function nanoD(n: number): Pin {
  const fn: string[] = [];
  if ([3, 5, 6, 9, 10, 11].includes(n)) fn.push("PWM");
  if (n === 0) fn.push("UART0 RX");
  if (n === 1) fn.push("UART0 TX");
  if (n === 2) fn.push("INT0");
  if (n === 3) fn.push("INT1");
  if (n === 10) fn.push("SPI SS");
  if (n === 11) fn.push("SPI MOSI");
  if (n === 12) fn.push("SPI MISO");
  if (n === 13) fn.push("SPI SCK");
  return { label: n <= 1 ? `D${n}/${n ? "TX" : "RX"}` : `D${n}`, macro: String(n), fn, note: n === 13 ? "on-board LED" : undefined };
}

function nanoA(n: number): Pin {
  const fn = [`ADC${n}`];
  if (n === 4) fn.push("I2C SDA");
  if (n === 5) fn.push("I2C SCL");
  return { label: `A${n}`, macro: `A${n}`, fn, note: n >= 6 ? "analog input only" : undefined };
}

const NANO: Board = {
  id: "arduino-nano",
  name: "Arduino Nano",
  mcu: "ATmega328P",
  left: [nanoD(13), pw("3V3"), ctrl("AREF", "ADC reference"), ...[0, 1, 2, 3, 4, 5, 6, 7].map(nanoA), pw("5V"), ctrl("RESET"), pw("GND"), pw("VIN")],
  right: [12, 11, 10, 9, 8, 7, 6, 5, 4, 3, 2].map(nanoD).concat([pw("GND"), ctrl("RESET"), nanoD(0), nanoD(1)]),
  source: "Arduino Nano pinout card (A000005)",
};

// ------------------------------------------------------- Raspberry Pi Pico

function rp(n: number): Pin {
  const fn = [`PWM${(n >> 1) & 7}${n & 1 ? "B" : "A"}`];
  const spi = (n >> 3) & 1;
  fn.push(`SPI${spi} ${["RX", "CSn", "SCK", "TX"][n & 3]}`);
  const uart = [0, 1, 1, 0, 0, 1, 1, 0][(n >> 2) & 7];
  if ((n & 3) < 2) fn.push(`UART${uart} ${n & 1 ? "RX" : "TX"}`);
  else fn.push(`UART${uart} ${n & 1 ? "RTS" : "CTS"}`);
  fn.push(`I2C${(n >> 1) & 1} ${n & 1 ? "SCL" : "SDA"}`);
  if (n >= 26) fn.push(`ADC${n - 26}`);
  return { label: `GP${n}`, macro: String(n), fn };
}

const PICO: Board = {
  id: "rpi-pico",
  name: "Raspberry Pi Pico",
  mcu: "RP2040",
  left: [rp(0), rp(1), pw("GND"), rp(2), rp(3), rp(4), rp(5), pw("GND"), rp(6), rp(7), rp(8), rp(9), pw("GND"), rp(10), rp(11), rp(12), rp(13), pw("GND"), rp(14), rp(15)],
  right: [pw("VBUS"), pw("VSYS"), pw("GND"), ctrl("3V3_EN"), pw("3V3(OUT)"), ctrl("ADC_VREF"), rp(28), pw("AGND"), rp(27), rp(26), ctrl("RUN", "pull low to reset"), rp(22), pw("GND"), rp(21), rp(20), rp(19), rp(18), pw("GND"), rp(17), rp(16)],
  note: "GP25 is the on-board LED (not on the header). Every GPIO can be PWM; the function shown is the fixed slice/channel.",
  source: "Raspberry Pi Pico datasheet, RP2040 datasheet §1.4.3",
};

// --------------------------------------------------- ESP32-S3-DevKitC-1

function s3(n: number, extra: string[] = [], note?: string): Pin {
  const fn = ["PWM"];
  if (n >= 1 && n <= 10) fn.push(`ADC1_CH${n - 1}`);
  if (n >= 11 && n <= 20) fn.push(`ADC2_CH${n - 11}`);
  if (n >= 1 && n <= 14) fn.push(`TOUCH${n}`);
  fn.push(...extra);
  return { label: n === 43 ? "TX" : n === 44 ? "RX" : String(n), macro: `GPIO${n}`, fn, note };
}

const ESP32S3: Board = {
  id: "esp32-s3-devkitc-1",
  name: "ESP32-S3-DevKitC-1",
  mcu: "ESP32-S3",
  left: [pw("3V3"), pw("3V3"), ctrl("RST"), s3(4), s3(5), s3(6), s3(7), s3(15), s3(16), s3(17), s3(18), s3(8, ["I2C SDA (Arduino default)"]), s3(3, [], "strapping pin"), s3(46, [], "strapping pin, input only at boot"), s3(9, ["I2C SCL (Arduino default)"]), s3(10, ["SPI SS (default)"]), s3(11, ["SPI MOSI (default)"]), s3(12, ["SPI SCK (default)"]), s3(13, ["SPI MISO (default)"]), s3(14), pw("5V"), pw("GND")],
  right: [pw("GND"), s3(43, ["UART0 TX"]), s3(44, ["UART0 RX"]), s3(1), s3(2), s3(42, ["JTAG MTMS"]), s3(41, ["JTAG MTDI"]), s3(40, ["JTAG MTDO"]), s3(39, ["JTAG MTCK"]), s3(38, [], "RGB LED on v1.1 boards"), s3(37, [], "used by octal PSRAM on R8 modules"), s3(36, [], "used by octal PSRAM on R8 modules"), s3(35, [], "used by octal PSRAM on R8 modules"), s3(0, [], "BOOT button, strapping pin"), s3(45, [], "strapping pin"), s3(48, [], "RGB LED on v1.0 boards"), s3(47), s3(21), s3(20, ["USB D+"]), s3(19, ["USB D-"]), pw("GND"), pw("GND")],
  note: "I2C, SPI and UART can be routed to almost any GPIO through the GPIO matrix; the defaults are shown. ADC2 is unavailable while Wi-Fi is on.",
  source: "Espressif ESP32-S3-DevKitC-1 user guide, ESP32-S3 datasheet",
};

// ------------------------------------------------ STM32F411 "Black Pill"

const F411: Record<string, string[]> = {
  PA0: ["ADC1_IN0", "PWM TIM2_CH1", "UART2 CTS"],
  PA1: ["ADC1_IN1", "PWM TIM2_CH2", "UART2 RTS"],
  PA2: ["ADC1_IN2", "PWM TIM2_CH3", "UART2 TX"],
  PA3: ["ADC1_IN3", "PWM TIM2_CH4", "UART2 RX"],
  PA4: ["ADC1_IN4", "SPI1 NSS"],
  PA5: ["ADC1_IN5", "SPI1 SCK"],
  PA6: ["ADC1_IN6", "PWM TIM3_CH1", "SPI1 MISO"],
  PA7: ["ADC1_IN7", "PWM TIM3_CH2", "SPI1 MOSI"],
  PB0: ["ADC1_IN8", "PWM TIM3_CH3"],
  PB1: ["ADC1_IN9", "PWM TIM3_CH4"],
  PB2: [],
  PB10: ["PWM TIM2_CH3", "I2C2 SCL", "SPI2 SCK"],
  PB12: ["SPI2 NSS"],
  PB13: ["SPI2 SCK"],
  PB14: ["SPI2 MISO"],
  PB15: ["SPI2 MOSI"],
  PA8: ["PWM TIM1_CH1", "I2C3 SCL"],
  PA9: ["PWM TIM1_CH2", "UART1 TX"],
  PA10: ["PWM TIM1_CH3", "UART1 RX"],
  PA11: ["UART6 TX", "USB D-"],
  PA12: ["UART6 RX", "USB D+"],
  PA15: ["PWM TIM2_CH1", "SPI1 NSS"],
  PB3: ["PWM TIM2_CH2", "SPI1 SCK", "I2C2 SDA"],
  PB4: ["PWM TIM3_CH1", "SPI1 MISO", "I2C3 SDA"],
  PB5: ["PWM TIM3_CH2", "SPI1 MOSI"],
  PB6: ["PWM TIM4_CH1", "I2C1 SCL", "UART1 TX"],
  PB7: ["PWM TIM4_CH2", "I2C1 SDA", "UART1 RX"],
  PB8: ["PWM TIM4_CH3", "I2C1 SCL"],
  PB9: ["PWM TIM4_CH4", "I2C1 SDA"],
  PC13: [],
  PC14: [],
  PC15: [],
};
const stm = (p: string, note?: string): Pin => ({ label: p.slice(1), macro: p, fn: F411[p] ?? [], note });

const BLACKPILL: Board = {
  id: "stm32-blackpill-f411",
  name: "STM32 Black Pill (WeAct F411)",
  mcu: "STM32F411CEU6",
  left: [stm("PB12"), stm("PB13"), stm("PB14"), stm("PB15"), stm("PA8"), stm("PA9"), stm("PA10"), stm("PA11"), stm("PA12"), stm("PA15"), stm("PB3"), stm("PB4"), stm("PB5"), stm("PB6"), stm("PB7"), stm("PB8"), stm("PB9"), pw("5V"), pw("GND"), pw("3V3")],
  right: [pw("VBAT"), stm("PC13", "on-board LED (active low)"), stm("PC14", "32 kHz crystal"), stm("PC15", "32 kHz crystal"), ctrl("NRST"), stm("PA0", "KEY button"), stm("PA1"), stm("PA2"), stm("PA3"), stm("PA4"), stm("PA5"), stm("PA6"), stm("PA7"), stm("PB0"), stm("PB1"), stm("PB2", "BOOT1"), stm("PB10"), pw("3V3"), pw("GND"), pw("5V")],
  note: "SWD (SWDIO PA13, SWCLK PA14) is on the separate 4-pin header. Timer and alternate-function choices beyond the common ones are in the datasheet's AF table.",
  source: "WeAct STM32F411 Black Pill v3 pinout, STM32F411 datasheet table 9",
};

// ------------------------------------------------------------ Teensy 4.1

const T41: Record<number, string[]> = {
  0: ["PWM", "UART1 RX", "CAN2 RX", "SPI1 CS"],
  1: ["PWM", "UART1 TX", "CAN2 TX", "SPI1 MISO"],
  2: ["PWM"], 3: ["PWM"], 4: ["PWM"], 5: ["PWM"], 6: ["PWM"],
  7: ["PWM", "UART2 RX"], 8: ["PWM", "UART2 TX"], 9: ["PWM"],
  10: ["PWM", "SPI CS"], 11: ["PWM", "SPI MOSI"], 12: ["PWM", "SPI MISO"], 13: ["PWM", "SPI SCK"],
  14: ["PWM", "ADC A0", "UART3 TX"], 15: ["PWM", "ADC A1", "UART3 RX"],
  16: ["ADC A2", "UART4 RX", "I2C1 SCL"], 17: ["ADC A3", "UART4 TX", "I2C1 SDA"],
  18: ["PWM", "ADC A4", "I2C0 SDA"], 19: ["PWM", "ADC A5", "I2C0 SCL"],
  20: ["ADC A6", "UART5 TX"], 21: ["ADC A7", "UART5 RX"],
  22: ["PWM", "ADC A8", "CAN1 TX"], 23: ["PWM", "ADC A9", "CAN1 RX"],
  24: ["PWM", "ADC A10", "UART6 TX", "I2C2 SCL"], 25: ["PWM", "ADC A11", "UART6 RX", "I2C2 SDA"],
  26: ["ADC A12", "SPI1 MOSI"], 27: ["ADC A13", "SPI1 SCK"],
  28: ["PWM", "UART7 RX"], 29: ["PWM", "UART7 TX"],
  30: ["CAN3 RX"], 31: ["CAN3 TX"], 32: [],
  33: ["PWM"], 34: ["UART8 RX"], 35: ["UART8 TX"], 36: ["PWM"], 37: ["PWM"],
  38: ["ADC A14", "SPI1 CS"], 39: ["ADC A15", "SPI1 MISO"], 40: ["ADC A16"], 41: ["ADC A17"],
};
const tp = (n: number, note?: string): Pin => ({ label: String(n), macro: String(n), fn: T41[n] ?? [], note });

const TEENSY41: Board = {
  id: "teensy-41",
  name: "Teensy 4.1",
  mcu: "i.MX RT1062",
  left: [pw("GND"), ...[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12].map((n) => tp(n)), pw("3.3V"), ...[24, 25, 26, 27, 28, 29, 30, 31, 32].map((n) => tp(n))],
  right: [pw("VIN"), pw("GND"), pw("3.3V"), ...[23, 22, 21, 20, 19, 18, 17, 16, 15, 14].map((n) => tp(n)), tp(13, "on-board LED"), pw("GND"), ...[41, 40, 39, 38, 37, 36, 35, 34, 33].map((n) => tp(n))],
  note: "Pins are 3.3 V only and not 5 V tolerant. UARTn here is Arduino SerialN; I2C0/1/2 are Wire/Wire1/Wire2.",
  source: "PJRC Teensy 4.1 pinout card",
};

export const BOARDS: Board[] = [NANO, PICO, ESP32S3, BLACKPILL, TEENSY41];

/** Check a project-supplied board file; returns problems (empty when fine). */
export function validateBoard(b: unknown): string[] {
  const out: string[] = [];
  const o = b as Partial<Board>;
  if (!o || typeof o !== "object") return ["not an object"];
  for (const k of ["id", "name", "mcu"] as const) if (typeof o[k] !== "string" || !o[k]) out.push(`missing "${k}"`);
  for (const side of ["left", "right"] as const) {
    if (!Array.isArray(o[side])) out.push(`"${side}" must be a list of pins`);
    else (o[side] as Pin[]).forEach((p, i) => {
      if (typeof p?.label !== "string") out.push(`${side}[${i}]: missing "label"`);
      if (!Array.isArray(p?.fn)) out.push(`${side}[${i}]: "fn" must be a list`);
    });
  }
  return out;
}
