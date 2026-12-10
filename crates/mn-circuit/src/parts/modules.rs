//! Boards, breakouts, motors and power modules. Pin maps were checked
//! against the sources cited on each part (vendor schematics/Eagle files,
//! datasheets, KiCad module footprints); where the board is also in the
//! pinout explorer (src/lib/pinouts.ts) a test cross-checks the two.

use super::{base, gfx, kw, row};
use crate::library::*;
use crate::units::ValueKind;

/// Footprint from the breadboard grid (pads at bb × 2.54 mm from pin 1).
fn grid_fp(kicad: &str, pins: &[PinDef], size: f64, drill: f64, body: [f64; 4]) -> FootprintDef {
    footprint(
        kicad,
        grid_pads(pins, size, drill),
        Some(body.map(|v| v * 2.54)),
    )
}

fn left_right(
    pins: &[PinDef],
    left: std::ops::RangeInclusive<usize>,
    right: impl Iterator<Item = usize>,
) -> (Vec<String>, Vec<String>) {
    let _ = pins;
    (
        left.map(|k| k.to_string()).collect(),
        right.map(|k| k.to_string()).collect(),
    )
}

fn opt(v: &[String]) -> Vec<Option<&str>> {
    v.iter().map(|s| Some(s.as_str())).collect()
}

pub(super) fn parts() -> Vec<PartDef> {
    let mut v = vec![
        esp32_devkitc(),
        feather(false),
        feather(true),
        nano(),
        uno(),
        pico(),
    ];
    v.extend(breakouts());
    v.extend(motion_power_heat());
    v
}

// ------------------------------------------------------------ ESP32-DevKitC

fn esp32_devkitc() -> PartDef {
    // Espressif ESP32-DevKitC V4 user guide, header blocks J2/J3; rows
    // 25.40 mm apart and 27.94 mm wide (esp32_devkitc_v4_dimensions.dxf).
    let g = |n: &str, gpio: u32, silk: &str| {
        io(n, &format!("GPIO{gpio}"), 3.6, 3.3).alias(&[
            silk,
            &format!("IO{gpio}"),
            &format!("D{gpio}"),
        ])
    };
    let j2 = vec![
        pwr_out("1", "3V3", "3V3", 3.3, 500.0).note("AMS1117 output; ~500 mA left for peripherals"),
        inp("2", "EN", 3.6).alias(&["RST", "CHIP_PU"]),
        inp("3", "GPIO36", 3.6)
            .alias(&["VP", "SENSOR_VP", "IO36"])
            .func(&["adc", "input_only"]),
        inp("4", "GPIO39", 3.6)
            .alias(&["VN", "SENSOR_VN", "IO39"])
            .func(&["adc", "input_only"]),
        inp("5", "GPIO34", 3.6)
            .alias(&["IO34"])
            .func(&["adc", "input_only"]),
        inp("6", "GPIO35", 3.6)
            .alias(&["IO35"])
            .func(&["adc", "input_only"]),
        g("7", 32, "IO32").func(&["adc", "touch"]),
        g("8", 33, "IO33").func(&["adc", "touch"]),
        g("9", 25, "IO25").func(&["adc", "dac"]),
        g("10", 26, "IO26").func(&["adc", "dac"]),
        g("11", 27, "IO27").func(&["adc", "touch"]),
        g("12", 14, "IO14").func(&["adc", "touch"]),
        g("13", 12, "IO12").func(&["adc", "touch", "strap"]),
        gnd_out("14"),
        g("15", 13, "IO13").func(&["adc", "touch"]),
        io("16", "GPIO9", 3.6, 3.3).alias(&["SD2"]).func(&["flash"]),
        io("17", "GPIO10", 3.6, 3.3)
            .alias(&["SD3"])
            .func(&["flash"]),
        io("18", "GPIO11", 3.6, 3.3)
            .alias(&["CMD"])
            .func(&["flash"]),
        pwr_out("19", "5V", "5V", 5.0, 500.0).note("USB 5 V when powered over USB"),
    ];
    let j3 = vec![
        gnd_out("20"),
        g("21", 23, "IO23").func(&["spi_mosi"]),
        g("22", 22, "IO22").func(&["i2c_scl"]),
        io("23", "GPIO1", 3.6, 3.3)
            .alias(&["TX", "TXD0", "IO1"])
            .func(&["uart_tx"]),
        io("24", "GPIO3", 3.6, 3.3)
            .alias(&["RX", "RXD0", "IO3"])
            .func(&["uart_rx"]),
        g("25", 21, "IO21").func(&["i2c_sda"]),
        gnd_out("26"),
        g("27", 19, "IO19").func(&["spi_miso"]),
        g("28", 18, "IO18").func(&["spi_sck"]),
        g("29", 5, "IO5").func(&["spi_cs", "strap"]),
        g("30", 17, "IO17"),
        g("31", 16, "IO16"),
        g("32", 4, "IO4").func(&["adc", "touch"]),
        g("33", 0, "IO0")
            .func(&["adc", "touch", "strap"])
            .note("BOOT button"),
        g("34", 2, "IO2").func(&["adc", "touch", "strap"]),
        g("35", 15, "IO15").func(&["adc", "touch", "strap"]),
        io("36", "GPIO8", 3.6, 3.3).alias(&["SD1"]).func(&["flash"]),
        io("37", "GPIO7", 3.6, 3.3).alias(&["SD0"]).func(&["flash"]),
        io("38", "GPIO6", 3.6, 3.3)
            .alias(&["CLK", "SCK_FLASH"])
            .func(&["flash"]),
    ];
    let mut pins: Vec<PinDef> = j2
        .into_iter()
        .enumerate()
        .map(|(i, p)| p.at(0.0, i as f64))
        .collect();
    pins.extend(
        j3.into_iter()
            .enumerate()
            .map(|(i, p)| p.at(10.0, i as f64)),
    );
    let (l, r) = left_right(&pins, 1..=19, 20..=38);
    let body = [-0.75, -1.2, 10.75, 20.2];
    PartDef {
        keywords: kw(&["esp32", "devkit", "devkitc", "wroom", "wifi", "bluetooth", "mcu", "microcontroller"]),
        description: "Espressif ESP32-DevKitC V4 (38 pins, WROOM-32). 3.3 V logic, not 5 V tolerant. Rows are 1 in apart: on one breadboard only one row of holes stays free.".into(),
        default_value: "ESP32-DevKitC".into(),
        mcu: true,
        self_powered: true,
        est_ma: 240.0,
        breadboard_friendly: true,
        sku_hints: kw(&["ESP32-DEVKITC-32E", "ESP32-DEVKITC", "esp32-devkitc-v4"]),
        source: "Espressif ESP32-DevKitC V4 user guide, header blocks J2/J3; dimensions DXF (rows 25.40 mm apart)".into(),
        ..base("esp32-devkitc", "ESP32-DevKitC V4 (38-pin)", Category::Module, "U", pins.clone(), gfx(BodyStyle::Module, body, "#1d1d1f", "ESP32-DevKitC"), sym_box("mn:ESP32-DevKitC", &pins, &opt(&l), &opt(&r), &[], &[]), grid_fp("mn:ESP32-DevKitC-V4", &pins, 1.7, 1.0, body))
    }
}

// ------------------------------------------------------------ Feathers

fn feather(reverse: bool) -> PartDef {
    // Adafruit Eagle schematics (Adafruit-ESP32-S3-Reverse-TFT-Feather-PCB,
    // Adafruit-Feather-ESP32-S3-PCB): JP1 16 pins RESET 3.3V 3.3V GND A0-A5
    // SCK MOSI MISO RX TX TXD0, JP3 12 pins VBAT EN VBUS D13 D12 D11 D10 D9 D6
    // D5 SCL SDA; GPIOs from espressif/arduino-esp32 variants pins_arduino.h.
    // Numbering is KiCad's Module:Adafruit_Feather (1-16 long header from
    // the USB end, 17-28 back up the short header).
    let s3 = |n: &str, name: &str, gpio: u32| {
        io(n, name, 3.6, 3.3).alias(&[&format!("GPIO{gpio}"), &format!("IO{gpio}")])
    };
    let pins = vec![
        inp("1", "RST", 3.6).alias(&["RESET"]),
        pwr_out("2", "3V3", "3V3", 3.3, 500.0)
            .alias(&["3V", "3.3V"])
            .group("3V3"),
        pwr_out("3", "3V3", "3V3", 3.3, 500.0)
            .alias(&["3V", "3.3V"])
            .group("3V3"),
        gnd_out("4"),
        s3("5", "A0", 18).func(&["adc"]),
        s3("6", "A1", 17).func(&["adc"]),
        s3("7", "A2", 16).func(&["adc"]),
        s3("8", "A3", 15).func(&["adc"]),
        s3("9", "A4", 14).func(&["adc"]),
        s3("10", "A5", 8).func(&["adc"]),
        s3("11", "SCK", 36).func(&["spi_sck"]),
        s3("12", "MO", 35).alias(&["MOSI"]).func(&["spi_mosi"]),
        s3("13", "MI", 37).alias(&["MISO"]).func(&["spi_miso"]),
        s3("14", "RX", 38).func(&["uart_rx"]),
        s3("15", "TX", 39).func(&["uart_tx"]),
        out("16", "DB", 3.6, 3.3)
            .alias(&["DEBUG", "TXD0", "GPIO43"])
            .note("debug UART TX"),
        s3("17", "SDA", 3).func(&["i2c_sda"]),
        s3("18", "SCL", 4).func(&["i2c_scl"]),
        s3("19", "D5", 5),
        s3("20", "D6", 6),
        s3("21", "D9", 9),
        s3("22", "D10", 10),
        s3("23", "D11", 11),
        s3("24", "D12", 12),
        s3("25", "D13", 13).note("red LED"),
        pwr_out("26", "USB", "VBUS", 5.0, 500.0)
            .alias(&["VBUS", "5V"])
            .note("USB 5 V when plugged in"),
        inp("27", "EN", 5.5).note("pull low to turn the 3.3 V regulator off"),
        pwr_out("28", "BAT", "VBAT", 4.2, 1000.0)
            .alias(&["VBAT"])
            .note("LiPo voltage"),
    ];
    let side = if reverse { -8.0 } else { 8.0 };
    // Pins 1-16 down the long header; 17-28 back up the short one (y 15 → 4).
    let pins: Vec<PinDef> = pins
        .into_iter()
        .enumerate()
        .map(|(i, p)| {
            if i < 16 {
                p.at(0.0, i as f64)
            } else {
                p.at(side, (31 - i) as f64)
            }
        })
        .collect();
    let (l, r) = left_right(&pins, 1..=16, (17..=28).rev());
    let body = if reverse {
        [-8.5, -2.5, 0.5, 17.5]
    } else {
        [-0.5, -2.5, 8.5, 17.5]
    };
    let (id, name, pid) = if reverse {
        (
            "feather-esp32s3-reverse-tft",
            "Feather ESP32-S3 Reverse TFT (5691)",
            "5691",
        )
    } else {
        ("feather-esp32s3", "Feather ESP32-S3 (5477)", "5477")
    };
    PartDef {
        keywords: kw(&["feather", "esp32", "esp32-s3", "s3", "adafruit", "mcu", "microcontroller", pid, if reverse { "tft" } else { "lipo" }]),
        description: if reverse {
            "Adafruit ESP32-S3 Reverse TFT Feather (5691): 240×135 TFT on the back, so with the display facing up the long header is on the right. 3.3 V logic; LiPo charger, I2C pull-ups.".into()
        } else {
            "Adafruit Feather ESP32-S3 4MB flash/2MB PSRAM (5477). 3.3 V logic; LiPo charger, I2C pull-ups.".into()
        },
        default_value: if reverse { "Feather ESP32-S3 Rev TFT".into() } else { "Feather ESP32-S3".into() },
        mcu: true,
        self_powered: true,
        i2c_pullups: true,
        est_ma: 120.0,
        sku_hints: vec![format!("ADA-{pid}"), pid.to_string()],
        source: format!("Adafruit Eagle schematic/board (github.com/adafruit/{}), arduino-esp32 variants pins_arduino.h; KiCad Module:Adafruit_Feather numbering", if reverse { "Adafruit-ESP32-S3-Reverse-TFT-Feather-PCB" } else { "Adafruit-Feather-ESP32-S3-PCB" }),
        ..base(id, name, Category::Module, "U", pins.clone(), gfx(BodyStyle::Module, body, "#1b1b1b", if reverse { "S3 Rev TFT" } else { "Feather S3" }), sym_box(if reverse { "mn:Feather_ESP32-S3_Reverse_TFT" } else { "mn:Feather_ESP32-S3" }, &pins, &opt(&l), &opt(&r), &[], &[]), grid_fp(if reverse { "mn:Adafruit_Feather_Reverse" } else { "Module:Adafruit_Feather" }, &pins, 1.7, 1.0, body))
    }
}

// ------------------------------------------------------------ Arduino Nano / Uno

fn nano() -> PartDef {
    // KiCad MCU_Module:Arduino_Nano_v3.x / Module:Arduino_Nano numbering;
    // labels as in the pinout explorer (src/lib/pinouts.ts, Arduino A000005 card).
    let d = |n: &str, k: u32| {
        let mut p = io(n, &format!("D{k}"), 5.5, 5.0).alias(&[&k.to_string()]);
        if [3, 5, 6, 9, 10, 11].contains(&k) {
            p = p.func(&["pwm"]);
        }
        match k {
            10 => p.func(&["spi_cs"]),
            11 => p.func(&["spi_mosi"]),
            12 => p.func(&["spi_miso"]),
            13 => p.func(&["spi_sck"]),
            _ => p,
        }
    };
    let a = |n: &str, k: u32| {
        let p = if k >= 6 {
            inp(n, &format!("A{k}"), 5.5)
        } else {
            io(n, &format!("A{k}"), 5.5, 5.0)
        };
        let p = p.func(&["adc"]);
        match k {
            4 => p.func(&["i2c_sda"]).alias(&["SDA"]),
            5 => p.func(&["i2c_scl"]).alias(&["SCL"]),
            _ => p,
        }
    };
    let mut pins = vec![
        io("1", "D1/TX", 5.5, 5.0)
            .alias(&["D1", "TX", "1"])
            .func(&["uart_tx"]),
        io("2", "D0/RX", 5.5, 5.0)
            .alias(&["D0", "RX", "0"])
            .func(&["uart_rx"]),
        inp("3", "RESET", 5.5).group("RESET"),
        gnd_out("4"),
    ];
    for k in 2..=12u32 {
        pins.push(d(&(k + 3).to_string(), k));
    }
    pins.push(d("16", 13));
    pins.push(pwr_out("17", "3V3", "3V3", 3.3, 50.0).note("from the USB chip, ~50 mA"));
    pins.push(pas("18", "AREF"));
    for k in 0..=7u32 {
        pins.push(a(&(19 + k).to_string(), k));
    }
    pins.push(pwr_out("27", "5V", "5V", 5.0, 400.0).note("USB 5 V or the on-board regulator"));
    pins.push(inp("28", "RESET", 5.5).group("RESET"));
    pins.push(gnd_out("29"));
    pins.push(pwr_in("30", "VIN", 20.0).note("7–12 V in"));
    let pins: Vec<PinDef> = pins
        .into_iter()
        .enumerate()
        .map(|(i, p)| {
            if i < 15 {
                p.at(0.0, i as f64)
            } else {
                p.at(6.0, (29 - i) as f64)
            }
        })
        .collect();
    let (l, r) = left_right(&pins, 1..=15, (16..=30).rev());
    let body = [-0.75, -1.0, 6.75, 16.7];
    PartDef {
        keywords: kw(&[
            "arduino",
            "nano",
            "atmega328p",
            "mcu",
            "microcontroller",
            "5v",
        ]),
        description: "Arduino Nano (ATmega328P), 5 V logic. 0.6 in wide: straddles the channel."
            .into(),
        default_value: "Arduino Nano".into(),
        mcu: true,
        self_powered: true,
        est_ma: 20.0,
        sku_hints: kw(&["A000005", "ARDUINO-NANO"]),
        source:
            "Arduino Nano A000005 pinout card; KiCad Module:Arduino_Nano (USB end at pins 15/16)"
                .into(),
        ..base(
            "arduino-nano",
            "Arduino Nano",
            Category::Module,
            "U",
            pins.clone(),
            gfx(BodyStyle::Module, body, "#0f6b9b", "NANO"),
            sym_box("mn:Arduino_Nano", &pins, &opt(&l), &opt(&r), &[], &[]),
            grid_fp("Module:Arduino_Nano", &pins, 1.6, 1.0, body),
        )
    }
}

fn uno() -> PartDef {
    // KiCad Module:Arduino_UNO_R3 pad positions (mm) and MCU_Module:Arduino_UNO_R3 numbering.
    let mut pins = vec![
        pas("1", "NC"),
        pwr_out("2", "IOREF", "IOREF", 5.0, 50.0),
        inp("3", "RESET", 5.5),
        pwr_out("4", "3V3", "3V3", 3.3, 50.0),
        pwr_out("5", "5V", "5V", 5.0, 400.0),
        gnd_out("6"),
        gnd_out("7"),
        pwr_in("8", "VIN", 20.0),
    ];
    for k in 0..=5u32 {
        let mut p = io(&(9 + k).to_string(), &format!("A{k}"), 5.5, 5.0).func(&["adc"]);
        if k == 4 {
            p = p.group("SDA").func(&["i2c_sda"]);
        }
        if k == 5 {
            p = p.group("SCL").func(&["i2c_scl"]);
        }
        pins.push(p);
    }
    pins.push(io("15", "D0/RX", 5.5, 5.0).alias(&["D0", "RX"]));
    pins.push(io("16", "D1/TX", 5.5, 5.0).alias(&["D1", "TX"]));
    for k in 2..=13u32 {
        let p = io(&(15 + k).to_string(), &format!("D{k}"), 5.5, 5.0);
        let p = match k {
            10 => p.func(&["spi_cs"]),
            11 => p.func(&["spi_mosi"]),
            12 => p.func(&["spi_miso"]),
            13 => p.func(&["spi_sck"]),
            _ => p,
        };
        pins.push(p);
    }
    pins.push(gnd_out("29"));
    pins.push(pas("30", "AREF"));
    pins.push(io("31", "SDA", 5.5, 5.0).group("SDA").func(&["i2c_sda"]));
    pins.push(io("32", "SCL", 5.5, 5.0).group("SCL").func(&["i2c_scl"]));
    let mm = |k: usize| -> [f64; 2] {
        match k {
            1..=8 => [2.54 * (k - 1) as f64, 0.0],
            9..=14 => [22.86 + 2.54 * (k - 9) as f64, 0.0],
            15..=22 => [35.56 - 2.54 * (k - 15) as f64, 48.26],
            _ => [13.72 - 2.54 * (k - 23) as f64, 48.26],
        }
    };
    let pins: Vec<PinDef> = pins
        .into_iter()
        .enumerate()
        .map(|(i, p)| {
            let [x, y] = mm(i + 1);
            p.at(x / 2.54, y / 2.54)
        })
        .collect();
    let pads: Vec<PadDef> = (1..=32)
        .map(|k| {
            let [x, y] = mm(k);
            PadDef {
                num: k.to_string(),
                at: [x, y],
                shape: if k == 1 {
                    PadShape::Rect
                } else {
                    PadShape::Oval
                },
                size: [1.6, 1.6],
                drill: Some(1.0),
                rot: 90.0,
            }
        })
        .collect();
    let (l, r) = left_right(&pins, 1..=14, (15..=32).rev());
    let body = [-5.5, -1.5, 16.0, 20.5];
    PartDef {
        keywords: kw(&["arduino", "uno", "atmega328p", "mcu", "shield", "5v"]),
        description: "Arduino Uno R3, 5 V logic. Not breadboard-pluggable: wire to it; as a PCB this footprint makes a shield.".into(),
        default_value: "Arduino Uno R3".into(),
        mcu: true,
        self_powered: true,
        est_ma: 50.0,
        breadboard_friendly: false,
        sku_hints: kw(&["A000066", "ARDUINO-UNO"]),
        source: "KiCad Module:Arduino_UNO_R3 pad positions, MCU_Module:Arduino_UNO_R3 numbering; Arduino A000066 pinout".into(),
        ..base("arduino-uno", "Arduino Uno R3 (shield)", Category::Module, "U", pins.clone(), gfx(BodyStyle::Module, body, "#0f6b9b", "UNO R3"), sym_box("mn:Arduino_UNO_R3", &pins, &opt(&l), &opt(&r), &[], &[]), footprint("Module:Arduino_UNO_R3", pads, Some(body.map(|v| v * 2.54))))
    }
}

fn pico() -> PartDef {
    // Raspberry Pi Pico datasheet pinout; same as the pinout explorer; KiCad
    // Module:RaspberryPi_Pico_Common_THT (rows 17.78 mm apart).
    let gp = |n: &str, k: u32| {
        let mut p = io(n, &format!("GP{k}"), 3.6, 3.3).alias(&[&format!("GPIO{k}")]);
        if k >= 26 {
            p = p.func(&["adc"]);
        }
        if k.is_multiple_of(4) && k < 22 {
            p = p.func(&["i2c_sda"]);
        }
        if k % 4 == 1 && k < 22 {
            p = p.func(&["i2c_scl"]);
        }
        p
    };
    let g = |n: &str| gnd_out(n);
    let left = vec![
        gp("1", 0),
        gp("2", 1),
        g("3"),
        gp("4", 2),
        gp("5", 3),
        gp("6", 4),
        gp("7", 5),
        g("8"),
        gp("9", 6),
        gp("10", 7),
        gp("11", 8),
        gp("12", 9),
        g("13"),
        gp("14", 10),
        gp("15", 11),
        gp("16", 12),
        gp("17", 13),
        g("18"),
        gp("19", 14),
        gp("20", 15),
    ];
    let right_from_usb = vec![
        pwr_out("40", "VBUS", "VBUS", 5.0, 500.0),
        pwr_in("39", "VSYS", 5.5).note("1.8–5.5 V in (or VBUS minus a diode)"),
        g("38"),
        inp("37", "3V3_EN", 3.6),
        pwr_out("36", "3V3(OUT)", "3V3", 3.3, 300.0).alias(&["3V3"]),
        pas("35", "ADC_VREF"),
        gp("34", 28),
        pin("33", "AGND", PinType::PowerOut)
            .vout(0.0)
            .hint("GND")
            .group("GND"),
        gp("32", 27),
        gp("31", 26),
        inp("30", "RUN", 3.6).note("pull low to reset"),
        gp("29", 22),
        g("28"),
        gp("27", 21),
        gp("26", 20),
        gp("25", 19),
        gp("24", 18),
        g("23"),
        gp("22", 17),
        gp("21", 16),
    ];
    let mut pins: Vec<PinDef> = left
        .into_iter()
        .enumerate()
        .map(|(i, p)| p.at(0.0, i as f64))
        .collect();
    let mut right: Vec<PinDef> = right_from_usb
        .into_iter()
        .enumerate()
        .map(|(i, p)| p.at(7.0, i as f64))
        .collect();
    right.reverse();
    pins.extend(right);
    let (l, r) = left_right(&pins, 1..=20, (21..=40).rev());
    let body = [-0.6, -1.0, 7.6, 19.5];
    PartDef {
        keywords: kw(&[
            "pico",
            "raspberry pi pico",
            "rp2040",
            "mcu",
            "microcontroller",
        ]),
        description: "Raspberry Pi Pico (RP2040), 3.3 V logic, 0.7 in wide.".into(),
        default_value: "Raspberry Pi Pico".into(),
        mcu: true,
        self_powered: true,
        est_ma: 30.0,
        sku_hints: kw(&["SC0915", "RPI-PICO"]),
        source: "Raspberry Pi Pico datasheet §2.1 pinout; KiCad Module:RaspberryPi_Pico_Common_THT"
            .into(),
        ..base(
            "rpi-pico",
            "Raspberry Pi Pico",
            Category::Module,
            "U",
            pins.clone(),
            gfx(BodyStyle::Module, body, "#1e7a3b", "Pico"),
            sym_box("mn:RaspberryPi_Pico", &pins, &opt(&l), &opt(&r), &[], &[]),
            grid_fp("Module:RaspberryPi_Pico_Common_THT", &pins, 1.6, 1.0, body),
        )
    }
}

// ------------------------------------------------------------ breakouts

fn breakouts() -> Vec<PartDef> {
    let mut v = Vec::new();
    // Adafruit UDA1334A (3678), Eagle schematic/board: JP3 VIN 3.3V GND
    // WORDSEL DATA BITCLK OUTL AGND OUTR along one edge, JP1 SYSCLK SF1 MUTE
    // SF0 PLL_IN DEEM 0.8 in away; board 38.1 × 25.4 mm.
    let l5 = |n: &str, name: &str| inp(n, name, 5.5);
    let jp3 = vec![
        pwr_in("1", "VIN", 5.5).req().note("3–5 V"),
        pwr_out("2", "3Vo", "3V3", 3.3, 100.0),
        gnd_in("3"),
        l5("4", "WSEL")
            .alias(&["WS", "LRCLK", "LRC"])
            .func(&["i2s_ws"]),
        l5("5", "DIN").alias(&["DATA", "SD"]).func(&["i2s_din"]),
        l5("6", "BCLK")
            .alias(&["BITCLK", "SCK_I2S"])
            .func(&["i2s_bclk"]),
        pin("7", "LOUT", PinType::Output),
        pas("8", "AGND"),
        pin("9", "ROUT", PinType::Output),
    ];
    let jp1 = vec![
        l5("10", "SCLK").alias(&["SYSCLK", "MCLK"]),
        l5("11", "SF1"),
        l5("12", "MUTE"),
        l5("13", "SF0"),
        l5("14", "PLLIN"),
        l5("15", "DEEM"),
    ];
    let mut pins: Vec<PinDef> = jp3
        .into_iter()
        .enumerate()
        .map(|(i, p)| p.at(i as f64, 0.0))
        .collect();
    pins.extend(
        jp1.into_iter()
            .enumerate()
            .map(|(i, p)| p.at(i as f64 + 1.0, -8.0)),
    );
    let body = [-3.0, -9.0, 12.0, 1.0];
    let left: Vec<String> = (1..=9).map(|k| k.to_string()).collect();
    let right: Vec<String> = (10..=15).map(|k| k.to_string()).collect();
    v.push(PartDef {
        keywords: kw(&["dac", "i2s", "audio", "uda1334a", "adafruit", "3678", "headphone"]),
        description: "Adafruit I2S stereo DAC UDA1334A (3678): 3–5 V power and logic, line/headphone out.".into(),
        default_value: "UDA1334A".into(),
        est_ma: 10.0,
        sku_hints: kw(&["ADA-3678", "3678"]),
        source: "Adafruit Eagle schematic/board github.com/adafruit/Adafruit-UDA1334A-I2S-Stereo-DAC-PCB (JP3, JP1)".into(),
        ..base("uda1334a", "UDA1334A I2S DAC (3678)", Category::Audio, "U", pins.clone(), gfx(BodyStyle::Module, body, "#1d3f8f", "I2S DAC"), sym_box("mn:Adafruit_UDA1334A", &pins, &opt(&left), &opt(&right), &[], &[]), grid_fp("mn:Adafruit_UDA1334A", &pins, 1.778, 1.0, body))
    });
    // Adafruit microSD SPI/SDIO breakout (4682), Eagle: JP1 3.3V GND SCLK DO DI CS DAT1 DAT2 CARDDET; 3 V only.
    let pins = row(vec![
        pwr_in("1", "3V", 3.6)
            .req()
            .alias(&["3V3", "VCC"])
            .hint("3V3"),
        gnd_in("2"),
        inp("3", "CLK", 3.6)
            .alias(&["SCK", "SCLK"])
            .func(&["spi_sck"]),
        out("4", "SO", 3.6, 3.3)
            .alias(&["DO", "MISO"])
            .func(&["spi_miso"]),
        inp("5", "SI", 3.6)
            .alias(&["DI", "MOSI"])
            .func(&["spi_mosi"]),
        inp("6", "CS", 3.6).func(&["spi_cs"]),
        io("7", "DAT1", 3.6, 3.3),
        io("8", "DAT2", 3.6, 3.3),
        out("9", "DET", 3.6, 3.3).alias(&["CD", "CARDDET"]),
    ]);
    let body = [-1.0, -8.0, 9.0, 1.0];
    v.push(PartDef {
        keywords: kw(&["sd", "microsd", "card", "storage", "spi", "sdio", "adafruit", "4682"]),
        description: "Adafruit microSD SPI/SDIO breakout (4682). 3 V ONLY: no regulator, no level shifting.".into(),
        default_value: "microSD 3V".into(),
        est_ma: 100.0,
        sku_hints: kw(&["ADA-4682", "4682"]),
        source: "Adafruit Eagle schematic github.com/adafruit/Adafruit-MicroSD-SPI-or-SDIO-card-breakout-PCB (JP1)".into(),
        ..base("microsd-breakout", "microSD breakout 3V (4682)", Category::Storage, "U", pins.clone(), gfx(BodyStyle::Module, body, "#1d3f8f", "microSD"), sym_conn("mn:Adafruit_microSD_4682", &pins), grid_fp("mn:Adafruit_microSD_4682", &pins, 1.778, 1.0, body))
    });
    // 0.96 in SSD1306 I2C OLED, the common 4-pin GND VCC SCL SDA module.
    let pins = row(vec![
        gnd_in("1"),
        pwr_in("2", "VCC", 5.5).req().alias(&["VDD"]),
        inp("3", "SCL", 5.5).alias(&["SCK"]).func(&["i2c_scl"]),
        pin("4", "SDA", PinType::Bidirectional)
            .vmax(5.5)
            .func(&["i2c_sda"]),
    ]);
    let body = [-3.9, -0.7, 6.9, 10.0];
    v.push(PartDef {
        keywords: kw(&["oled", "ssd1306", "display", "i2c", "0.96", "128x64"]),
        description: "0.96 in 128×64 SSD1306 OLED, I2C (address 0x3C), 3.3–5 V with on-board regulator and pull-ups. Check your module's pin order: some swap GND and VCC.".into(),
        default_value: "SSD1306 0.96\"".into(),
        i2c_pullups: true,
        est_ma: 20.0,
        sku_hints: kw(&["OLED-096-I2C", "SSD1306"]),
        source: "Common 4-pin SSD1306 I2C module silk (GND VCC SCL SDA); SSD1306 datasheet".into(),
        ..base("ssd1306-oled", "OLED 0.96\" SSD1306 (I2C)", Category::Display, "U", pins.clone(), gfx(BodyStyle::Module, body, "#123a6b", "OLED"), sym_conn("mn:SSD1306_I2C_Module", &pins), grid_fp("mn:SSD1306_I2C_Module", &pins, 1.7, 1.0, body))
    });
    // Adafruit 1.14 in 240×135 ST7789 (4383), Eagle JP1: VIN 3.3V GND SCK MISO MOSI TFTCS RST DC SDCS BACKLIGHT; pin 1 on the right.
    let pins: Vec<PinDef> = vec![
        pwr_in("1", "Vin", 5.5).req().alias(&["VIN", "VCC"]),
        pwr_out("2", "3Vo", "3V3", 3.3, 100.0),
        gnd_in("3"),
        inp("4", "SCK", 5.5).func(&["spi_sck"]),
        out("5", "MISO", 5.5, 3.3).func(&["spi_miso"]),
        inp("6", "MOSI", 5.5).alias(&["SDA"]).func(&["spi_mosi"]),
        inp("7", "TCS", 5.5).alias(&["CS"]).func(&["spi_cs"]),
        inp("8", "RST", 5.5).alias(&["RESET"]),
        inp("9", "DC", 5.5).alias(&["D/C"]),
        inp("10", "SDCS", 5.5),
        inp("11", "Lite", 5.5).alias(&["BL", "BACKLIGHT"]),
    ]
    .into_iter()
    .enumerate()
    .map(|(i, p)| p.at(-(i as f64), 0.0))
    .collect();
    let body = [-11.25, -10.0, 1.25, 0.95];
    v.push(PartDef {
        keywords: kw(&["tft", "st7789", "display", "spi", "1.14", "240x135", "adafruit", "4383"]),
        description: "Adafruit 1.14 in 240×135 ST7789 TFT (4383) with microSD; 3–5 V power and logic.".into(),
        default_value: "ST7789 1.14\"".into(),
        est_ma: 40.0,
        sku_hints: kw(&["ADA-4383", "4383"]),
        source: "Adafruit Eagle schematic/board github.com/adafruit/Adafruit-1.14-inch-240x135-TFT-PCB (JP1)".into(),
        ..base("st7789-tft-114", "TFT 1.14\" ST7789 (4383)", Category::Display, "U", pins.clone(), gfx(BodyStyle::Module, body, "#1d3f8f", "1.14\" TFT"), sym_conn("mn:Adafruit_ST7789_114", &pins), grid_fp("mn:Adafruit_ST7789_114", &pins, 1.7, 1.0, body))
    });
    // Generic 1.3 in 240×240 ST7789 7-pin module (no CS; 3.3 V only).
    let l3 = |n: &str, name: &str| inp(n, name, 3.6);
    let pins = row(vec![
        gnd_in("1"),
        pwr_in("2", "VCC", 3.6).req(),
        l3("3", "SCL").alias(&["SCK"]).func(&["spi_sck"]),
        l3("4", "SDA").alias(&["MOSI"]).func(&["spi_mosi"]),
        l3("5", "RES").alias(&["RST"]),
        l3("6", "DC"),
        l3("7", "BLK").alias(&["BL"]),
    ]);
    let body = [-2.5, -0.7, 8.5, 12.5];
    v.push(PartDef {
        keywords: kw(&["tft", "st7789", "display", "spi", "1.3", "240x240"]),
        description: "Generic 1.3 in 240×240 ST7789 IPS module, 7 pins (GND VCC SCL SDA RES DC BLK), no CS (SPI mode 3), 3.3 V only.".into(),
        default_value: "ST7789 1.3\"".into(),
        est_ma: 40.0,
        sku_hints: kw(&["TFT-13-ST7789"]),
        source: "Common 1.3 in ST7789 240×240 module silk (GND VCC SCL SDA RES DC BLK); ST7789 datasheet".into(),
        ..base("st7789-tft-13", "TFT 1.3\" ST7789 (7-pin)", Category::Display, "U", pins.clone(), gfx(BodyStyle::Module, body, "#1a1a1a", "1.3\" TFT"), sym_conn("mn:ST7789_240x240_7pin", &pins), grid_fp("mn:ST7789_240x240_7pin", &pins, 1.7, 1.0, body))
    });
    v
}

// ------------------------------------------------------------ motors, power, heat

fn stepstick(
    id: &str,
    name: &str,
    left: [&str; 8],
    right_top_down: [&str; 8],
    vm_max: f64,
    source: &str,
    desc: &str,
) -> PartDef {
    // StepStick footprint: 2 × 8 pins, rows 0.5 in apart, pin 1 (EN) opposite the motor supply.
    let mut pins: Vec<PinDef> = Vec::new();
    for (i, n) in left.iter().enumerate() {
        let p = inp(&(i + 1).to_string(), n, 5.5);
        let p = if matches!(*n, "STEP" | "DIR") {
            p.req()
        } else {
            p
        };
        pins.push(p.at(0.0, i as f64));
    }
    // DIP numbering: 9 opposite 8 (bottom right) up to 16 opposite 1.
    for (j, n) in right_top_down.iter().enumerate().rev() {
        let num = (16 - j).to_string();
        let p = match *n {
            "GND" => gnd_in(&num),
            "VMOT" | "VM" => pwr_in(&num, n, vm_max).req(),
            "VDD" | "VCC_IO" => pwr_in(&num, n, 5.5).req(),
            _ => pin(&num, n, PinType::Output),
        };
        pins.push(p.at(5.0, j as f64));
    }
    pins.sort_by_key(|p| p.num.parse::<u32>().unwrap());
    let l: Vec<String> = (1..=8).map(|k| k.to_string()).collect();
    let r: Vec<String> = (9..=16).rev().map(|k| k.to_string()).collect();
    let body = [-0.75, -0.75, 5.75, 7.75];
    PartDef {
        keywords: kw(&[
            "stepper",
            "stepper driver",
            "driver",
            "stepstick",
            "motor",
            id,
        ]),
        description: desc.into(),
        default_value: name.split(' ').next().unwrap().into(),
        est_ma: 8.0,
        sku_hints: vec![id.to_uppercase()],
        source: source.into(),
        ..base(
            id,
            name,
            Category::Motor,
            "U",
            pins.clone(),
            gfx(
                BodyStyle::Module,
                body,
                "#2a5d2a",
                name.split(' ').next().unwrap(),
            ),
            sym_box(
                &format!("mn:{}", id.to_uppercase()),
                &pins,
                &opt(&l),
                &opt(&r),
                &[],
                &[],
            ),
            grid_fp("mn:StepStick_2x8_W12.7mm", &pins, 1.7, 1.0, body),
        )
    }
}

fn motion_power_heat() -> Vec<PartDef> {
    let mut v = Vec::new();
    let pins = row(vec![
        gnd_in("1").alias(&["brown", "-"]),
        pwr_in("2", "V+", 6.0).req().alias(&["VCC", "red", "+"]),
        inp("3", "PWM", 5.5)
            .req()
            .alias(&["SIG", "signal", "orange"]),
    ]);
    v.push(PartDef {
        keywords: kw(&["servo", "sg90", "micro servo", "motor", "pwm"]),
        description: "SG90 micro servo, 3-wire lead: brown GND, red V+ (4.8–6 V), orange PWM (50 Hz). Up to ~650 mA at stall: power it from 5 V, not the 3.3 V pin.".into(),
        default_value: "SG90".into(),
        est_ma: 250.0,
        sku_hints: kw(&["SG90"]),
        source: "TowerPro SG90 datasheet (brown GND, red +, orange PWM)".into(),
        ..base("sg90-servo", "SG90 servo", Category::Motor, "M", pins.clone(), gfx(BodyStyle::Header, [-0.5, -0.5, 2.5, 0.5], "#2a2a2a", "SG90"), sym_conn("mn:Servo_SG90", &pins), footprint("Connector_PinHeader_2.54mm:PinHeader_1x03_P2.54mm_Vertical", (1..=3).map(|k| pad(&k.to_string(), 0.0, (k - 1) as f64 * 2.54, if k == 1 { PadShape::Rect } else { PadShape::Circle }, 1.7, 1.0)).collect(), None))
    });
    v.push(stepstick(
        "a4988",
        "A4988 stepper driver",
        ["EN", "MS1", "MS2", "MS3", "RST", "SLP", "STEP", "DIR"],
        ["VMOT", "GND", "2B", "2A", "1A", "1B", "VDD", "GND"],
        35.0,
        "Pololu A4988 carrier (1182) pinout: EN MS1 MS2 MS3 RST SLP STEP DIR | VMOT GND 2B 2A 1A 1B VDD GND",
        "A4988 StepStick driver: VDD 3–5.5 V logic, VMOT 8–35 V, ~1 A/phase without a heatsink. Tie RST to SLP; 100 µF on VMOT.",
    ));
    v.push(stepstick(
        "tmc2209",
        "TMC2209 stepper driver",
        ["EN", "MS1", "MS2", "PDN_UART", "PDN", "CLK", "STEP", "DIR"],
        ["VM", "GND", "A2", "A1", "B1", "B2", "VCC_IO", "GND"],
        28.0,
        "BIGTREETECH TMC2209 V1.2/V1.3 wiki: J1 EN MS1 MS2 PDN(UART) PDN CLK STEP DIR, J2 VM GND A2 A1 B1 B2 VCC_IO GND",
        "TMC2209 StepStick driver (BTT layout): quiet StealthChop, UART on PDN, VCC_IO 3.3–5 V, VM 4.75–28 V.",
    ));
    let pins = row(vec![
        pas("1", "A+").req().alias(&["1A", "A1", "black"]),
        pas("2", "A-").req().alias(&["1B", "A2", "green"]),
        pas("3", "B+").req().alias(&["2A", "B1", "red"]),
        pas("4", "B-").req().alias(&["2B", "B2", "blue"]),
    ]);
    v.push(PartDef {
        keywords: kw(&["nema17", "stepper", "motor", "17hs4401", "bipolar"]),
        description: "NEMA 17 bipolar stepper on a 4-pin lead: coil A = A+/A−, coil B = B+/B−. Wire colours vary by maker: check coil pairs with a meter.".into(),
        default_value: "NEMA17".into(),
        sku_hints: kw(&["NEMA17", "17HS4401"]),
        source: "Bipolar stepper wiring (coil A, coil B); common 17HS4401 colours black/green, red/blue".into(),
        ..base("nema17", "NEMA 17 stepper (4-wire)", Category::Motor, "M", pins.clone(), gfx(BodyStyle::Header, [-0.5, -0.5, 3.5, 0.5], "#444444", "NEMA17"), sym_conn("mn:Stepper_Bipolar_4wire", &pins), footprint("Connector_PinHeader_2.54mm:PinHeader_1x04_P2.54mm_Vertical", (1..=4).map(|k| pad(&k.to_string(), 0.0, (k - 1) as f64 * 2.54, if k == 1 { PadShape::Rect } else { PadShape::Circle }, 1.7, 1.0)).collect(), None))
    });
    let pins = row(vec![
        pwr_out("1", "+", "VBAT", 4.2, 2000.0)
            .req()
            .alias(&["BAT+", "VBAT"]),
        pin("2", "-", PinType::PowerOut)
            .vout(0.0)
            .hint("GND")
            .req()
            .alias(&["BAT-", "GND"]),
    ]);
    v.push(PartDef {
        keywords: kw(&["battery", "18650", "holder", "li-ion", "cell"]),
        description:
            "18650 Li-ion cell holder with leads: 3.0–4.2 V. Protect the cell; no reverse polarity."
                .into(),
        default_value: "18650".into(),
        sku_hints: kw(&["BAT-18650-HOLDER", "18650"]),
        source: "Li-ion 18650 cell, 3.6 V nominal 4.2 V full".into(),
        ..base(
            "battery-18650",
            "18650 battery holder",
            Category::Power,
            "BT",
            pins.clone(),
            gfx(BodyStyle::Box, [-0.5, -3.5, 1.5, -0.5], "#3a6ea5", "18650"),
            sym_two("Device:Battery_Cell", BodyStyle::Resistor, &pins),
            footprint(
                "Connector_PinHeader_2.54mm:PinHeader_1x02_P2.54mm_Vertical",
                vec![
                    pad("1", 0.0, 0.0, PadShape::Rect, 1.7, 1.0),
                    pad("2", 0.0, 2.54, PadShape::Circle, 1.7, 1.0),
                ],
                None,
            ),
        )
    });
    let pins = row(vec![
        pin("1", "-", PinType::PowerOut)
            .vout(0.0)
            .hint("GND")
            .req()
            .alias(&["GND", "BAT-"]),
        pwr_out("2", "+", "VBAT", 4.2, 1000.0)
            .req()
            .alias(&["BAT+", "VBAT"]),
    ]);
    v.push(PartDef {
        keywords: kw(&["lipo", "battery", "lipoly", "jst", "cell", "1s"]),
        description:
            "1S LiPo cell on a JST-PH plug (Adafruit polarity: pin 1 −, pin 2 +), 3.7 V nominal."
                .into(),
        default_value: "LiPo 3.7V".into(),
        sku_hints: kw(&["LIPO-1S", "ADA-258"]),
        source: "Adafruit LiPo batteries: JST-PH, pin 1 GND, pin 2 VBAT (Feather schematic X1)"
            .into(),
        ..base(
            "lipo-jst",
            "LiPo battery (JST-PH)",
            Category::Power,
            "BT",
            pins.clone(),
            gfx(BodyStyle::Box, [-0.7, -6.0, 1.7, -0.6], "#b8b8b8", "LiPo"),
            sym_two("Device:Battery_Cell", BodyStyle::Resistor, &pins),
            footprint(
                "Connector_JST:JST_PH_B2B-PH-K_1x02_P2.00mm_Vertical",
                vec![
                    PadDef {
                        num: "1".into(),
                        at: [0.0, 0.0],
                        shape: PadShape::RoundRect,
                        size: [1.2, 1.75],
                        drill: Some(0.75),
                        rot: 0.0,
                    },
                    PadDef {
                        num: "2".into(),
                        at: [2.0, 0.0],
                        shape: PadShape::Oval,
                        size: [1.2, 1.75],
                        drill: Some(0.75),
                        rot: 0.0,
                    },
                ],
                Some([-1.95, -1.7, 3.95, 2.8]),
            ),
        )
    });
    let pins = vec![
        pwr_in("1", "IN+", 28.0)
            .req()
            .alias(&["VIN", "IN"])
            .at(0.0, 0.0),
        gnd_in("2").alias(&["IN-"]).at(0.0, 7.0),
        pwr_out("3", "OUT+", "VOUT", 5.0, 3000.0)
            .alias(&["VOUT", "OUT"])
            .at(8.0, 0.0),
        pin("4", "OUT-", PinType::PowerOut)
            .vout(0.0)
            .hint("GND")
            .group("GND")
            .at(8.0, 7.0),
    ];
    v.push(PartDef {
        keywords: kw(&["buck", "step-down", "dc-dc", "mp1584", "converter", "regulator"]),
        description: "MP1584EN-style mini buck module: 4.5–28 V in, adjustable out (value = set voltage), 3 A peak. Set the voltage before connecting a load. Pads rounded to the 0.1 in grid.".into(),
        value_kind: ValueKind::Text,
        default_value: "5V".into(),
        est_ma: 5.0,
        sku_hints: kw(&["MP1584EN", "BUCK-MINI"]),
        source: "MP1584EN datasheet; common 22×17 mm module pad layout (IN+ IN− / OUT+ OUT−)".into(),
        ..base("buck-module", "Buck converter module", Category::Power, "U", pins.clone(), gfx(BodyStyle::Module, [-0.6, -0.6, 8.6, 7.6], "#1f4fa0", "BUCK"), sym_box("mn:Buck_Module", &pins, &[Some("1"), Some("2")], &[Some("3"), Some("4")], &[], &[]), grid_fp("mn:Buck_Module_MP1584", &pins, 2.0, 1.0, [-0.6, -0.6, 8.6, 7.6]))
    });
    let pins = vec![
        pas("1", "1").req().at(0.0, 0.0),
        pas("2", "2").req().at(3.0, 0.0),
    ];
    v.push(PartDef {
        keywords: kw(&["thermistor", "ntc", "100k", "temperature", "3950", "hotend"]),
        description: "100 kΩ NTC thermistor (B3950). Read it as a divider with a 4.7 kΩ pull-up to the ADC reference.".into(),
        default_value: "100k NTC".into(),
        sku_hints: kw(&["NTC-100K-3950"]),
        source: "Generic 100k B3950 NTC (3D printer hotend thermistor)".into(),
        bb: BbGraphic { stretch: Some(Stretch { default: 3, min: 1, max: 8 }), ..gfx(BodyStyle::Diode, [1.2, -0.3, 1.8, 0.3], "#5b3a1a", "") },
        ..base("thermistor-ntc-100k", "Thermistor 100k NTC", Category::Thermal, "TH", pins.clone(), gfx(BodyStyle::Diode, [0.0; 4], "", ""), sym_two("Device:Thermistor_NTC", BodyStyle::Resistor, &pins), footprint("Resistor_THT:R_Axial_DIN0204_L3.6mm_D1.6mm_P5.08mm_Horizontal", vec![pad("1", 0.0, 0.0, PadShape::Circle, 1.4, 0.7), pad("2", 5.08, 0.0, PadShape::Circle, 1.4, 0.7)], None))
    });
    let pins = vec![
        pas("1", "1").req().at(0.0, 0.0),
        pas("2", "2").req().at(2.0, 0.0),
    ];
    v.push(PartDef {
        keywords: kw(&["heater", "cartridge", "hotend", "40w", "heating"]),
        description: "Heater cartridge (e.g. 12/24 V 40 W, ~3.3 A at 12 V) on a 5.08 mm screw terminal. Switch it with a MOSFET board, never a GPIO.".into(),
        default_value: "12V 40W".into(),
        est_ma: 3300.0,
        sku_hints: kw(&["HEATER-40W"]),
        source: "Generic 6×20 mm heater cartridge, 2 wires".into(),
        ..base("heater-cartridge", "Heater cartridge", Category::Thermal, "HT", pins.clone(), gfx(BodyStyle::Header, [-0.6, -0.8, 2.6, 0.8], "#2f8f3f", "HEAT"), sym_two("mn:Heater", BodyStyle::Resistor, &pins), footprint("TerminalBlock:TerminalBlock_bornier-2_P5.08mm", vec![pad("1", 0.0, 0.0, PadShape::Rect, 3.0, 1.3), pad("2", 5.08, 0.0, PadShape::Circle, 3.0, 1.3)], Some([-2.6, -4.2, 7.7, 4.2])))
    });
    let pins = row(vec![
        inp("1", "PWM", 20.0).req().alias(&["TRIG", "SIG", "IN"]),
        gnd_in("2"),
        pwr_in("3", "VIN+", 36.0).req().group("VP"),
        pin("4", "VIN-", PinType::PowerIn)
            .hint("GND")
            .group("GND")
            .req(),
        pas("5", "OUT+").group("VP"),
        pas("6", "OUT-").req(),
    ]);
    v.push(PartDef {
        keywords: kw(&["mosfet", "heater", "driver", "d4184", "pwm", "switch", "high current"]),
        description: "Dual-MOSFET (D4184/AOD4184) PWM switch board: trigger 3.3–20 V, load 5–36 V up to ~15 A. Low-side switch: OUT− is switched, OUT+ is VIN+.".into(),
        default_value: "D4184".into(),
        sku_hints: kw(&["D4184-MODULE"]),
        source: "Common D4184 dual-MOSFET trigger module (PWM GND | VIN+ VIN− | OUT+ OUT−)".into(),
        ..base("mosfet-heater-board", "MOSFET heater board", Category::Thermal, "U", pins.clone(), gfx(BodyStyle::Module, [-0.6, -3.0, 5.6, 0.6], "#1f4fa0", "MOSFET"), sym_box("mn:MOSFET_Switch_Module", &pins, &[Some("1"), Some("2")], &[Some("3"), Some("4"), Some("5"), Some("6")], &[], &[]), grid_fp("mn:MOSFET_Switch_Module", &pins, 2.0, 1.1, [-0.6, -3.0, 5.6, 0.6]))
    });
    v
}
