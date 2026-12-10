//! Part library integrity and vendor pin maps (written before the library).

use mn_circuit::library::{library, Category, PinType};
use std::collections::BTreeSet;

#[test]
fn every_required_part_is_in_the_library() {
    let lib = library();
    for id in [
        "resistor",
        "capacitor-ceramic",
        "capacitor-electrolytic",
        "led-3mm",
        "led-5mm",
        "diode",
        "npn-to92",
        "pnp-to92",
        "mosfet-n-to220",
        "button-6mm",
        "slide-switch",
        "potentiometer",
        "buzzer",
        "header-1x4",
        "header-2x5",
        "jst-ph-2",
        "dip-8",
        "dip-14",
        "dip-16",
        "ne555",
        "lm7805",
        "ams1117-3v3",
        "esp32-devkitc",
        "feather-esp32s3-reverse-tft",
        "feather-esp32s3",
        "arduino-nano",
        "arduino-uno",
        "rpi-pico",
        "uda1334a",
        "microsd-breakout",
        "ssd1306-oled",
        "st7789-tft-114",
        "st7789-tft-13",
        "sg90-servo",
        "a4988",
        "tmc2209",
        "nema17",
        "battery-18650",
        "lipo-jst",
        "buck-module",
        "thermistor-ntc-100k",
        "heater-cartridge",
        "mosfet-heater-board",
    ] {
        assert!(lib.get(id).is_some(), "missing {id}");
    }
    // Parametric headers.
    assert_eq!(lib.get("header-1x12").unwrap().pins.len(), 12);
    assert_eq!(lib.get("header-2x20").unwrap().pins.len(), 40);
    assert!(lib.get("header-1x0").is_none());
}

#[test]
fn every_part_is_self_consistent() {
    for p in library().all() {
        let nums: BTreeSet<_> = p.pins.iter().map(|x| x.num.as_str()).collect();
        assert_eq!(nums.len(), p.pins.len(), "{}: pin numbers unique", p.id);
        let pads: BTreeSet<_> = p
            .footprint
            .pads
            .iter()
            .filter(|d| !d.num.is_empty())
            .map(|d| d.num.as_str())
            .collect();
        for pin in &p.pins {
            assert!(
                pads.contains(pin.pad.as_str()),
                "{}: pin {} has pad {} on the footprint",
                p.id,
                pin.num,
                pin.pad
            );
            assert!(
                p.symbol.pins.iter().any(|s| s.pad == pin.pad),
                "{}: pad {} on the symbol",
                p.id,
                pin.pad
            );
        }
        for d in &pads {
            assert!(
                p.pins.iter().any(|x| x.pad == *d),
                "{}: footprint pad {d} belongs to a pin",
                p.id
            );
        }
        // Symbol pins sit on the 100 mil grid so KiCad wires connect.
        for s in &p.symbol.pins {
            for v in s.at {
                assert!(
                    ((v / 1.27).round() * 1.27 - v).abs() < 1e-6,
                    "{}: symbol pin {} at {:?} off the 50 mil grid",
                    p.id,
                    s.pad,
                    s.at
                );
            }
        }
        assert!(
            !p.footprint.kicad.is_empty() && p.footprint.kicad.contains(':'),
            "{}: KiCad footprint name",
            p.id
        );
        assert!(!p.symbol.kicad.is_empty(), "{}: KiCad symbol", p.id);
        assert!(!p.source.is_empty(), "{}: cite a source", p.id);
        // Breadboard-friendly parts have every pin on the 0.1 in grid.
        if p.breadboard_friendly {
            for pin in &p.pins {
                if let Some([x, y]) = pin.bb {
                    assert!(
                        (x - x.round()).abs() < 1e-9 && (y - y.round()).abs() < 1e-9,
                        "{}: pin {} off grid",
                        p.id,
                        pin.num
                    );
                }
            }
        }
        assert_eq!(
            p.pins[0].bb,
            Some([0.0, 0.0]),
            "{}: breadboard offsets are relative to pin 1",
            p.id
        );
    }
}

fn names(id: &str) -> Vec<String> {
    library()
        .get(id)
        .unwrap()
        .pins
        .iter()
        .map(|p| p.name.clone())
        .collect()
}

#[test]
fn feather_esp32s3_reverse_tft_matches_the_adafruit_schematic() {
    // KiCad Module:Adafruit_Feather numbering: 1-16 down the long header from
    // the USB end, 17-28 back up the short header (Adafruit Eagle JP1/JP3).
    let n = names("feather-esp32s3-reverse-tft");
    assert_eq!(
        n,
        [
            "RST", "3V3", "3V3", "GND", "A0", "A1", "A2", "A3", "A4", "A5", "SCK", "MO", "MI",
            "RX", "TX", "DB", "SDA", "SCL", "D5", "D6", "D9", "D10", "D11", "D12", "D13", "USB",
            "EN", "BAT"
        ]
    );
    let p = library().get("feather-esp32s3-reverse-tft").unwrap();
    let gpio = |name: &str| {
        p.pins
            .iter()
            .find(|x| x.name == name)
            .unwrap()
            .alias
            .clone()
    };
    assert!(gpio("A0").contains(&"GPIO18".to_string()));
    assert!(gpio("A5").contains(&"GPIO8".to_string()));
    assert!(gpio("SCK").contains(&"GPIO36".to_string()));
    assert!(gpio("MO").contains(&"GPIO35".to_string()));
    assert!(gpio("MI").contains(&"GPIO37".to_string()));
    assert!(gpio("SDA").contains(&"GPIO3".to_string()));
    assert!(gpio("D13").contains(&"GPIO13".to_string()));
    // Display side up: the long header is on the right, mirrored from the regular Feather.
    let normal = library().get("feather-esp32s3").unwrap();
    let x17 = |q: &mn_circuit::library::PartDef| {
        q.pins.iter().find(|x| x.num == "17").unwrap().bb.unwrap()[0]
    };
    assert_eq!(x17(normal), 8.0);
    assert_eq!(x17(p), -8.0);
    assert_eq!(names("feather-esp32s3"), n);
}

#[test]
fn esp32_devkitc_matches_espressif_header_tables() {
    let n = names("esp32-devkitc");
    let j2 = [
        "3V3", "EN", "GPIO36", "GPIO39", "GPIO34", "GPIO35", "GPIO32", "GPIO33", "GPIO25",
        "GPIO26", "GPIO27", "GPIO14", "GPIO12", "GND", "GPIO13", "GPIO9", "GPIO10", "GPIO11", "5V",
    ];
    let j3 = [
        "GND", "GPIO23", "GPIO22", "GPIO1", "GPIO3", "GPIO21", "GND", "GPIO19", "GPIO18", "GPIO5",
        "GPIO17", "GPIO16", "GPIO4", "GPIO0", "GPIO2", "GPIO15", "GPIO8", "GPIO7", "GPIO6",
    ];
    assert_eq!(&n[..19], &j2);
    assert_eq!(&n[19..], &j3);
    let p = library().get("esp32-devkitc").unwrap();
    // Rows 25.40 mm apart (Espressif dimension drawing).
    assert_eq!(p.pins[19].bb.unwrap(), [10.0, 0.0]);
    let pin = |name: &str| p.pins.iter().find(|x| x.name == name).unwrap();
    assert_eq!(pin("GPIO34").kind, PinType::Input, "input-only pin");
    assert_eq!(pin("GPIO2").v_max, Some(3.6));
    assert!(pin("GPIO36").alias.contains(&"VP".to_string()));
}

#[test]
fn breakouts_match_vendor_schematics() {
    assert_eq!(
        names("uda1334a"),
        [
            "VIN", "3Vo", "GND", "WSEL", "DIN", "BCLK", "LOUT", "AGND", "ROUT", "SCLK", "SF1",
            "MUTE", "SF0", "PLLIN", "DEEM"
        ]
    );
    assert_eq!(
        names("microsd-breakout"),
        ["3V", "GND", "CLK", "SO", "SI", "CS", "DAT1", "DAT2", "DET"]
    );
    assert_eq!(
        names("st7789-tft-114"),
        ["Vin", "3Vo", "GND", "SCK", "MISO", "MOSI", "TCS", "RST", "DC", "SDCS", "Lite"]
    );
    assert_eq!(
        names("tmc2209"),
        [
            "EN", "MS1", "MS2", "PDN_UART", "PDN", "CLK", "STEP", "DIR", "GND", "VCC_IO", "B2",
            "B1", "A1", "A2", "GND", "VM"
        ]
    );
    assert_eq!(
        names("a4988"),
        [
            "EN", "MS1", "MS2", "MS3", "RST", "SLP", "STEP", "DIR", "GND", "VDD", "1B", "1A", "2A",
            "2B", "GND", "VMOT"
        ]
    );
    assert_eq!(names("sg90-servo"), ["GND", "V+", "PWM"]);
    assert_eq!(
        names("ne555"),
        ["GND", "TRIG", "OUT", "RESET", "CTRL", "THR", "DIS", "VCC"]
    );
    assert_eq!(names("lm7805"), ["IN", "GND", "OUT"]);
    assert_eq!(names("ams1117-3v3")[..3], ["GND", "VO", "VI"]);
    // The 4682 is 3 V only.
    let sd = library().get("microsd-breakout").unwrap();
    assert!(sd.pins.iter().all(|p| p.v_max.unwrap_or(0.0) <= 3.6));
}

#[test]
fn search_and_categories() {
    let lib = library();
    assert_eq!(lib.search("5691")[0].id, "feather-esp32s3-reverse-tft");
    assert_eq!(
        lib.search("stepper driver")
            .iter()
            .take(2)
            .map(|p| p.id.as_str())
            .collect::<BTreeSet<_>>(),
        ["a4988", "tmc2209"].into_iter().collect()
    );
    assert!(lib.search("i2s dac").iter().any(|p| p.id == "uda1334a"));
    let mods = lib.all().filter(|p| p.category == Category::Module).count();
    assert!(mods >= 6);
    let err = lib.resolve("resistr").unwrap_err();
    assert!(err.suggestions.contains(&"resistor".to_string()), "{err}");
}

/// Boards that are also in the pinout explorer (src/lib/pinouts.ts) must
/// agree with it; the frontend test reads this same fixture.
#[test]
fn pinout_explorer_fixture_is_current() {
    let want = mn_circuit::library::pinout_fixture();
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../src/lib/circuit/pinouts.fixture.json"
    );
    let have = std::fs::read_to_string(path).unwrap_or_default();
    if have.trim() != want.trim() {
        if std::env::var("MN_UPDATE_FIXTURES").is_ok() {
            std::fs::write(path, &want).unwrap();
        } else {
            panic!("{path} is stale; run with MN_UPDATE_FIXTURES=1\n{want}");
        }
    }
}
