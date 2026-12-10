//! Passives, discretes, switches, connectors, ICs and regulators.
//! Pad positions and sizes are copied from the KiCad standard footprints
//! named in each part; pin numbering follows the KiCad standard symbols.

use super::{base, gfx, kw, row};
use crate::library::*;
use crate::units::ValueKind;

fn two_pin_fp(
    kicad: &str,
    pitch: f64,
    size: f64,
    drill: f64,
    first_rect: bool,
    body: Option<[f64; 4]>,
) -> FootprintDef {
    footprint(
        kicad,
        vec![
            pad(
                "1",
                0.0,
                0.0,
                if first_rect {
                    PadShape::Rect
                } else {
                    PadShape::Circle
                },
                size,
                drill,
            ),
            pad("2", pitch, 0.0, PadShape::Circle, size, drill),
        ],
        body,
    )
}

fn stretch(span: i32, min: i32, max: i32) -> Option<Stretch> {
    Some(Stretch {
        default: span,
        min,
        max,
    })
}

pub(super) fn parts() -> Vec<PartDef> {
    let mut v = Vec::new();

    // ------------------------------------------------------------ passives
    let pins = vec![
        pas("1", "1").req().at(0.0, 0.0),
        pas("2", "2").req().at(4.0, 0.0),
    ];
    v.push(PartDef {
        keywords: kw(&["r", "res", "ohm", "pullup", "pull-up"]),
        description: "Through-hole resistor, 1/4 W axial; the leads bend to any span on a breadboard.".into(),
        value_kind: ValueKind::Resistance,
        default_value: "10kΩ".into(),
        sku_hints: kw(&["R-{value}-THT", "R-{value}"]),
        source: "KiCad Device:R / Resistor_THT:R_Axial_DIN0207_L6.3mm_D2.5mm_P10.16mm_Horizontal".into(),
        bb: BbGraphic { stretch: stretch(4, 2, 10), ..gfx(BodyStyle::Resistor, [1.2, -0.3, 2.8, 0.3], "#d9c19a", "") },
        ..base("resistor", "Resistor (axial)", Category::Passive, "R", pins.clone(), gfx(BodyStyle::Resistor, [0.0; 4], "", ""), sym_two("Device:R", BodyStyle::Resistor, &pins), two_pin_fp("Resistor_THT:R_Axial_DIN0207_L6.3mm_D2.5mm_P10.16mm_Horizontal", 10.16, 1.6, 0.8, false, Some([1.93, -1.25, 8.23, 1.25])))
    });
    let pins = vec![
        pas("1", "1").req().at(0.0, 0.0),
        pas("2", "2").req().at(1.0, 0.0),
    ];
    v.push(PartDef {
        keywords: kw(&["c", "cap", "ceramic", "decoupling", "bypass", "100n"]),
        description: "Ceramic disc capacitor, 2.5 mm lead spacing.".into(),
        value_kind: ValueKind::Capacitance,
        default_value: "100nF".into(),
        sku_hints: kw(&["C-{value}-THT", "C-{value}"]),
        source: "KiCad Device:C / Capacitor_THT:C_Disc_D5.0mm_W2.5mm_P2.50mm".into(),
        bb: BbGraphic {
            stretch: stretch(1, 1, 4),
            ..gfx(
                BodyStyle::CapCeramic,
                [-0.2, -0.9, 1.2, -0.1],
                "#e0a33a",
                "",
            )
        },
        ..base(
            "capacitor-ceramic",
            "Ceramic capacitor",
            Category::Passive,
            "C",
            pins.clone(),
            gfx(BodyStyle::CapCeramic, [0.0; 4], "", ""),
            sym_two("Device:C", BodyStyle::CapCeramic, &pins),
            two_pin_fp(
                "Capacitor_THT:C_Disc_D5.0mm_W2.5mm_P2.50mm",
                2.5,
                1.6,
                0.8,
                false,
                Some([-1.25, -1.25, 3.75, 1.25]),
            ),
        )
    });
    let pins = vec![
        pas("1", "+").req().at(0.0, 0.0),
        pas("2", "-").req().at(1.0, 0.0),
    ];
    v.push(PartDef {
        keywords: kw(&["c", "cap", "electrolytic", "polarized", "bulk"]),
        description: "Electrolytic capacitor, 5 mm can, 2 mm lead spacing. Mind the polarity."
            .into(),
        value_kind: ValueKind::Capacitance,
        default_value: "10µF".into(),
        sku_hints: kw(&["CE-{value}", "C-{value}-ELEC"]),
        source: "KiCad Device:C_Polarized / Capacitor_THT:CP_Radial_D5.0mm_P2.00mm".into(),
        bb: BbGraphic {
            stretch: stretch(1, 1, 3),
            ..gfx(
                BodyStyle::CapElectrolytic,
                [-0.5, -1.5, 1.5, 0.5],
                "#2b4c9b",
                "",
            )
        },
        ..base(
            "capacitor-electrolytic",
            "Electrolytic capacitor",
            Category::Passive,
            "C",
            pins.clone(),
            gfx(BodyStyle::CapElectrolytic, [0.0; 4], "", ""),
            sym_two("Device:C_Polarized", BodyStyle::CapElectrolytic, &pins),
            two_pin_fp(
                "Capacitor_THT:CP_Radial_D5.0mm_P2.00mm",
                2.0,
                1.6,
                0.8,
                true,
                Some([-1.5, -2.5, 3.5, 2.5]),
            ),
        )
    });
    for (id, d, kicad, body) in [
        (
            "led-3mm",
            "3 mm",
            "LED_THT:LED_D3.0mm",
            [-0.9, -0.6, 1.9, 0.6],
        ),
        (
            "led-5mm",
            "5 mm",
            "LED_THT:LED_D5.0mm",
            [-1.0, -1.0, 2.0, 1.0],
        ),
    ] {
        let pins = vec![
            pas("1", "K").req().alias(&["cathode", "-"]).at(0.0, 0.0),
            pas("2", "A").req().alias(&["anode", "+"]).at(1.0, 0.0),
        ];
        v.push(PartDef {
            keywords: kw(&["led", "light", "indicator", "diode"]),
            description: format!("{d} LED. Value is the colour (red, green, yellow, blue, white); always use a series resistor."),
            default_value: "red".into(),
            est_ma: 20.0,
            sku_hints: kw(&[&format!("LED-{}-{{value}}", d.replace(' ', "").to_uppercase())]),
            source: format!("KiCad Device:LED (pin 1 K, pin 2 A) / {kicad}"),
            ..base(id, &format!("LED {d}"), Category::Indicator, "D", pins, gfx(BodyStyle::Led, body, "#e53935", ""), sym_diode("Device:LED", true), two_pin_fp(kicad, 2.54, 1.8, 0.9, true, Some([-1.27 - if d == "5 mm" { 1.3 } else { 0.5 }, -2.5, 3.8, 2.5])))
        });
    }
    let pins = vec![
        pas("1", "K").req().alias(&["cathode"]).at(0.0, 0.0),
        pas("2", "A").req().alias(&["anode"]).at(4.0, 0.0),
    ];
    v.push(PartDef {
        keywords: kw(&["diode", "1n4148", "signal", "flyback"]),
        description: "Small-signal diode (1N4148, DO-35). Band = cathode.".into(),
        default_value: "1N4148".into(),
        sku_hints: kw(&["1N4148", "D-{value}"]),
        source: "KiCad Device:D / Diode_THT:D_DO-35_SOD27_P7.62mm_Horizontal".into(),
        bb: BbGraphic {
            stretch: stretch(4, 3, 8),
            ..gfx(BodyStyle::Diode, [1.3, -0.25, 2.7, 0.25], "#d5532e", "")
        },
        ..base(
            "diode",
            "Diode 1N4148",
            Category::Discrete,
            "D",
            pins,
            gfx(BodyStyle::Diode, [0.0; 4], "", ""),
            sym_diode("Device:D", false),
            two_pin_fp(
                "Diode_THT:D_DO-35_SOD27_P7.62mm_Horizontal",
                7.62,
                1.6,
                0.8,
                true,
                Some([1.92, -1.0, 5.7, 1.0]),
            ),
        )
    });

    // ------------------------------------------------------------ transistors
    for (id, name, sym, desc, kinds) in [
        (
            "npn-to92",
            "NPN transistor 2N3904",
            "Transistor_BJT:2N3904",
            "NPN, 40 V 200 mA, TO-92 (E B C with the flat side facing you).",
            ["E", "B", "C"],
        ),
        (
            "pnp-to92",
            "PNP transistor 2N3906",
            "Transistor_BJT:2N3906",
            "PNP, 40 V 200 mA, TO-92 (E B C with the flat side facing you).",
            ["E", "B", "C"],
        ),
    ] {
        let pins = row(vec![
            pas("1", kinds[0]).req().alias(&["emitter"]),
            pas("2", kinds[1]).req().alias(&["base"]),
            pas("3", kinds[2]).req().alias(&["collector"]),
        ]);
        v.push(PartDef {
            keywords: kw(&[
                "transistor",
                "bjt",
                if id.starts_with('n') { "npn" } else { "pnp" },
                "switch",
            ]),
            description: desc.into(),
            default_value: name.rsplit(' ').next().unwrap().into(),
            sku_hints: kw(&[name.rsplit(' ').next().unwrap()]),
            source: format!("KiCad {sym} (1 E, 2 B, 3 C) / Package_TO_SOT_THT:TO-92_Inline_Wide"),
            ..base(
                id,
                name,
                Category::Discrete,
                "Q",
                pins.clone(),
                gfx(BodyStyle::Transistor, [-0.4, -0.8, 2.4, 0.4], "#222222", ""),
                sym_transistor(sym, &pins, false),
                footprint(
                    "Package_TO_SOT_THT:TO-92_Inline_Wide",
                    (0..3)
                        .map(|i| {
                            pad(
                                &(i + 1).to_string(),
                                i as f64 * 2.54,
                                0.0,
                                if i == 0 {
                                    PadShape::Rect
                                } else {
                                    PadShape::Circle
                                },
                                1.5,
                                0.8,
                            )
                        })
                        .collect(),
                    Some([-0.76, -2.48, 5.84, 1.76]),
                ),
            )
        });
    }
    let pins = row(vec![
        pas("1", "G").req().alias(&["gate"]).vmax(16.0),
        pas("2", "D").req().alias(&["drain"]),
        pas("3", "S").req().alias(&["source"]),
    ]);
    v.push(PartDef {
        keywords: kw(&["mosfet", "fet", "n-channel", "irlz44n", "logic level", "switch"]),
        description: "Logic-level N-MOSFET IRLZ44N, 55 V 47 A, TO-220 (G D S). Fully on from 5 V; marginal at 3.3 V.".into(),
        default_value: "IRLZ44N".into(),
        sku_hints: kw(&["IRLZ44N"]),
        source: "KiCad Transistor_FET:IRLZ44N (1 G, 2 D, 3 S) / Package_TO_SOT_THT:TO-220-3_Vertical".into(),
        ..base("mosfet-n-to220", "N-MOSFET IRLZ44N (TO-220)", Category::Discrete, "Q", pins.clone(), gfx(BodyStyle::Transistor, [-0.9, -1.4, 2.9, 0.4], "#333333", "IRLZ44N"), sym_transistor("Transistor_FET:IRLZ44N", &pins, true), footprint("Package_TO_SOT_THT:TO-220-3_Vertical", (0..3).map(|i| PadDef { num: (i + 1).to_string(), at: [i as f64 * 2.54, 0.0], shape: if i == 0 { PadShape::Rect } else { PadShape::Oval }, size: [1.905, 2.0], drill: Some(1.1), rot: 0.0 }).collect(), Some([-2.46, -3.15, 7.54, 1.25])))
    });

    // ------------------------------------------------------------ switches
    let pins = vec![
        pas("1a", "1").pad("1").req().at(0.0, 0.0),
        pas("1b", "1").pad("1").at(0.0, 3.0),
        pas("2a", "2").pad("2").req().at(2.0, 0.0),
        pas("2b", "2").pad("2").at(2.0, 3.0),
    ];
    v.push(PartDef {
        keywords: kw(&["button", "tactile", "push", "switch", "momentary"]),
        description: "6 mm tactile push button. Straddle the channel: legs across the channel are always connected; pressing joins the two columns.".into(),
        sku_hints: kw(&["SW-TACT-6MM"]),
        source: "KiCad Switch:SW_Push / Button_Switch_THT:SW_PUSH_6mm (pads 1,1,2,2)".into(),
        ..base("button-6mm", "Push button 6 mm", Category::Switch, "SW", pins, gfx(BodyStyle::Box, [-0.3, 0.2, 2.3, 2.8], "#3a3a3a", ""), sym_button("Switch:SW_Push"), footprint("Button_Switch_THT:SW_PUSH_6mm", vec![pad("1", 0.0, 0.0, PadShape::Circle, 2.0, 1.1), pad("1", 6.5, 0.0, PadShape::Circle, 2.0, 1.1), pad("2", 0.0, 4.5, PadShape::Circle, 2.0, 1.1), pad("2", 6.5, 4.5, PadShape::Circle, 2.0, 1.1)], Some([-0.25, -0.25, 6.75, 4.75])))
    });
    let pins = row(vec![
        pas("1", "A").req(),
        pas("2", "COM").req(),
        pas("3", "B"),
    ]);
    let mut fp = footprint(
        "Button_Switch_THT:SW_Slide_SPDT_Straight_CK_OS102011MS2Q",
        vec![
            PadDef {
                num: "1".into(),
                at: [0.0, 0.0],
                shape: PadShape::Rect,
                size: [1.5, 2.5],
                drill: Some(0.8),
                rot: 0.0,
            },
            PadDef {
                num: "2".into(),
                at: [2.0, 0.0],
                shape: PadShape::Oval,
                size: [1.5, 2.5],
                drill: Some(0.8),
                rot: 0.0,
            },
            PadDef {
                num: "3".into(),
                at: [4.0, 0.0],
                shape: PadShape::Oval,
                size: [1.5, 2.5],
                drill: Some(0.8),
                rot: 0.0,
            },
        ],
        Some([-2.35, -2.2, 6.35, 2.2]),
    );
    fp.pads.push(PadDef {
        num: String::new(),
        at: [-2.1, 0.0],
        shape: PadShape::Oval,
        size: [2.2, 3.5],
        drill: Some(1.5),
        rot: 0.0,
    });
    fp.pads.push(PadDef {
        num: String::new(),
        at: [6.1, 0.0],
        shape: PadShape::Oval,
        size: [2.2, 3.5],
        drill: Some(1.5),
        rot: 0.0,
    });
    v.push(PartDef {
        keywords: kw(&["switch", "slide", "spdt", "toggle", "power switch"]),
        description: "SPDT slide switch (C&K OS102011MS2Q style, 2 mm pitch; the breadboard view rounds to 0.1 in).".into(),
        sku_hints: kw(&["SW-SLIDE-SPDT"]),
        source: "KiCad Switch:SW_SPDT (2 = common) / Button_Switch_THT:SW_Slide_SPDT_Straight_CK_OS102011MS2Q".into(),
        ..base("slide-switch", "Slide switch SPDT", Category::Switch, "SW", pins, gfx(BodyStyle::Box, [-0.8, -0.8, 2.8, 0.8], "#5a5a5a", ""), sym_spdt("Switch:SW_SPDT"), fp)
    });
    let pins = vec![
        pas("1", "1").req().at(0.0, 0.0),
        pas("2", "W").req().alias(&["wiper"]).at(1.0, -1.0),
        pas("3", "3").req().at(2.0, 0.0),
    ];
    v.push(PartDef {
        keywords: kw(&[
            "pot",
            "potentiometer",
            "trimmer",
            "variable resistor",
            "knob",
        ]),
        description: "Trimmer potentiometer (Bourns 3386P style). Wiper is the middle leg.".into(),
        value_kind: ValueKind::Resistance,
        default_value: "10kΩ".into(),
        sku_hints: kw(&["POT-{value}", "3386P-{value}"]),
        source:
            "KiCad Device:R_Potentiometer / Potentiometer_THT:Potentiometer_Bourns_3386P_Vertical"
                .into(),
        ..base(
            "potentiometer",
            "Potentiometer",
            Category::Switch,
            "RV",
            pins,
            gfx(BodyStyle::Box, [-0.8, -1.8, 2.8, 0.8], "#2f5fb3", ""),
            sym_pot("Device:R_Potentiometer"),
            footprint(
                "Potentiometer_THT:Potentiometer_Bourns_3386P_Vertical",
                vec![
                    pad("1", 0.0, 0.0, PadShape::Circle, 1.44, 0.8),
                    pad("2", 2.54, -2.54, PadShape::Circle, 1.44, 0.8),
                    pad("3", 0.0, -5.08, PadShape::Circle, 1.44, 0.8),
                ],
                Some([-4.78, -7.31, 4.75, 2.23]),
            ),
        )
    });
    let pins = vec![
        pas("1", "+").req().at(0.0, 0.0),
        pas("2", "-").req().at(3.0, 0.0),
    ];
    v.push(PartDef {
        keywords: kw(&["buzzer", "beeper", "piezo", "sound"]),
        description: "12 mm active buzzer, 7.6 mm pin spacing (3–5 V, ~30 mA).".into(),
        est_ma: 30.0,
        sku_hints: kw(&["BUZZER-12MM"]),
        source: "KiCad Device:Buzzer / Buzzer_Beeper:Buzzer_12x9.5RM7.6".into(),
        ..base(
            "buzzer",
            "Buzzer 12 mm",
            Category::Indicator,
            "BZ",
            pins.clone(),
            gfx(BodyStyle::Round, [-0.9, -2.4, 3.9, 2.4], "#1e1e1e", "+"),
            sym_two("Device:Buzzer", BodyStyle::Round, &pins),
            two_pin_fp(
                "Buzzer_Beeper:Buzzer_12x9.5RM7.6",
                7.6,
                2.0,
                1.0,
                true,
                Some([-2.2, -6.0, 9.8, 6.0]),
            ),
        )
    });

    // ------------------------------------------------------------ connectors
    for n in 1..=40usize {
        let pins: Vec<PinDef> = (1..=n)
            .map(|k| pas(&k.to_string(), &format!("Pin_{k}")).at((k - 1) as f64, 0.0))
            .collect();
        let pads: Vec<PadDef> = (1..=n)
            .map(|k| {
                pad(
                    &k.to_string(),
                    0.0,
                    (k - 1) as f64 * 2.54,
                    if k == 1 {
                        PadShape::Rect
                    } else {
                        PadShape::Circle
                    },
                    1.7,
                    1.0,
                )
            })
            .collect();
        let kicad = format!("Connector_PinHeader_2.54mm:PinHeader_1x{n:02}_P2.54mm_Vertical");
        v.push(PartDef {
            keywords: kw(&["header", "pin header", "connector", "pins"]),
            description: format!("1×{n} male pin header, 2.54 mm."),
            hidden: !(2..=10).contains(&n),
            sku_hints: vec![format!("HDR-1X{n}")],
            source: format!("KiCad Connector_Generic:Conn_01x{n:02} / {kicad}"),
            ..base(
                &format!("header-1x{n}"),
                &format!("Pin header 1×{n}"),
                Category::Connector,
                "J",
                pins.clone(),
                gfx(
                    BodyStyle::Header,
                    [-0.5, -0.5, n as f64 - 0.5, 0.5],
                    "#202020",
                    "",
                ),
                sym_conn(&format!("Connector_Generic:Conn_01x{n:02}"), &pins),
                footprint(&kicad, pads, None),
            )
        });
    }
    for n in 1..=40usize {
        let mut pins = Vec::new();
        let mut pads = Vec::new();
        for k in 1..=2 * n {
            let (col, side) = ((k - 1) / 2, (k - 1) % 2);
            pins.push(pas(&k.to_string(), &format!("Pin_{k}")).at(col as f64, side as f64));
            pads.push(pad(
                &k.to_string(),
                side as f64 * 2.54,
                col as f64 * 2.54,
                if k == 1 {
                    PadShape::Rect
                } else {
                    PadShape::Circle
                },
                1.7,
                1.0,
            ));
        }
        let kicad = format!("Connector_PinHeader_2.54mm:PinHeader_2x{n:02}_P2.54mm_Vertical");
        v.push(PartDef {
            keywords: kw(&["header", "pin header", "connector", "dual row", "idc"]),
            description: format!(
                "2×{n} male pin header, 2.54 mm (odd pins one row, even the other)."
            ),
            hidden: !matches!(n, 3 | 4 | 5 | 8 | 10 | 20),
            breadboard_friendly: false,
            sku_hints: vec![format!("HDR-2X{n}")],
            source: format!("KiCad Connector_Generic:Conn_02x{n:02}_Odd_Even / {kicad}"),
            ..base(
                &format!("header-2x{n}"),
                &format!("Pin header 2×{n}"),
                Category::Connector,
                "J",
                pins.clone(),
                gfx(
                    BodyStyle::Header,
                    [-0.5, -0.5, n as f64 - 0.5, 1.5],
                    "#202020",
                    "",
                ),
                sym_conn(&format!("Connector_Generic:Conn_02x{n:02}_Odd_Even"), &pins),
                footprint(&kicad, pads, None),
            )
        });
    }
    let pins = row(vec![pas("1", "Pin_1").req(), pas("2", "Pin_2").req()]);
    v.push(PartDef {
        keywords: kw(&["jst", "jst-ph", "ph", "battery connector", "lipo connector", "connector"]),
        description: "JST-PH 2-pin vertical header (2.0 mm pitch, the LiPo connector). Adafruit batteries: pin 1 = −, pin 2 = +.".into(),
        sku_hints: kw(&["JST-PH-2", "B2B-PH-K"]),
        source: "KiCad Connector_JST:JST_PH_B2B-PH-K_1x02_P2.00mm_Vertical; Adafruit Feather schematic X1 (1 GND, 2 VBAT)".into(),
        ..base("jst-ph-2", "JST-PH 2-pin connector", Category::Connector, "J", pins.clone(), gfx(BodyStyle::Header, [-0.7, -1.0, 1.7, 0.8], "#f2f0e6", "PH"), sym_conn("Connector_Generic:Conn_01x02", &pins), footprint("Connector_JST:JST_PH_B2B-PH-K_1x02_P2.00mm_Vertical", vec![PadDef { num: "1".into(), at: [0.0, 0.0], shape: PadShape::RoundRect, size: [1.2, 1.75], drill: Some(0.75), rot: 0.0 }, PadDef { num: "2".into(), at: [2.0, 0.0], shape: PadShape::Oval, size: [1.2, 1.75], drill: Some(0.75), rot: 0.0 }], Some([-1.95, -1.7, 3.95, 2.8])))
    });

    // ------------------------------------------------------------ ICs
    for n in [8usize, 14, 16] {
        let half = n / 2;
        let pins: Vec<PinDef> = (1..=n)
            .map(|k| {
                let (x, y) = if k <= half {
                    (0.0, (k - 1) as f64)
                } else {
                    (3.0, (n - k) as f64)
                };
                pas(&k.to_string(), &k.to_string()).at(x, y)
            })
            .collect();
        let left: Vec<String> = (1..=half).map(|k| k.to_string()).collect();
        let right: Vec<String> = (half + 1..=n).rev().map(|k| k.to_string()).collect();
        let l: Vec<Option<&str>> = left.iter().map(|s| Some(s.as_str())).collect();
        let r: Vec<Option<&str>> = right.iter().map(|s| Some(s.as_str())).collect();
        v.push(PartDef {
            keywords: kw(&["dip", "ic", "chip", "generic"]),
            description: format!("Generic DIP-{n} IC (0.3 in). Straddle the centre channel. Set the value to the part number."),
            default_value: format!("DIP-{n}"),
            sku_hints: vec![format!("DIP-{n}")],
            source: format!("KiCad Package_DIP:DIP-{n}_W7.62mm"),
            ..base(&format!("dip-{n}"), &format!("DIP-{n} IC"), Category::Ic, "U", pins.clone(), gfx(BodyStyle::Chip, [0.6, -0.5, 2.4, half as f64 - 0.5], "#1b1b1b", ""), sym_box(&format!("mn:DIP-{n}"), &pins, &l, &r, &[], &[]), dip_fp(n))
        });
    }
    let pins = vec![
        gnd_in("1").at(0.0, 0.0),
        inp("2", "TRIG", 16.0).req().at(0.0, 1.0),
        pin("3", "OUT", PinType::Output).at(0.0, 2.0),
        inp("4", "RESET", 16.0).req().alias(&["R"]).at(0.0, 3.0),
        pas("5", "CTRL").alias(&["CV"]).at(3.0, 3.0),
        inp("6", "THR", 16.0).req().alias(&["THRES"]).at(3.0, 2.0),
        pas("7", "DIS").at(3.0, 1.0),
        pwr_in("8", "VCC", 16.0).req().at(3.0, 0.0),
    ];
    v.push(PartDef {
        keywords: kw(&["555", "timer", "ne555", "oscillator", "astable"]),
        description: "NE555 timer, 4.5–16 V, output up to 200 mA.".into(),
        default_value: "NE555P".into(),
        needs_decoupling: true,
        est_ma: 10.0,
        sku_hints: kw(&["NE555P", "NE555"]),
        source: "TI NE555 datasheet (SLFS022) pin table; KiCad Timer:NE555P".into(),
        ..base(
            "ne555",
            "555 timer (NE555P)",
            Category::Ic,
            "U",
            pins.clone(),
            gfx(BodyStyle::Chip, [0.6, -0.5, 2.4, 3.5], "#1b1b1b", "NE555"),
            sym_box(
                "Timer:NE555P",
                &pins,
                &[Some("2"), Some("6"), Some("5"), Some("4")],
                &[Some("3"), Some("7")],
                &["8"],
                &["1"],
            ),
            dip_fp(8),
        )
    });
    let pins = row(vec![
        pwr_in("1", "IN", 35.0).req().alias(&["VIN", "VI"]),
        gnd_in("2"),
        pwr_out("3", "OUT", "5V", 5.0, 1000.0).alias(&["VOUT", "VO"]),
    ]);
    v.push(PartDef {
        keywords: kw(&["regulator", "7805", "lm7805", "5v", "linear", "ldo"]),
        description: "LM7805 5 V linear regulator, 7–35 V in, 1 A (heatsink above ~1 W). Needs 0.33 µF in and 0.1 µF out.".into(),
        default_value: "L7805".into(),
        needs_decoupling: true,
        est_ma: 5.0,
        sku_hints: kw(&["LM7805", "L7805"]),
        source: "ST L78 datasheet (1 IN, 2 GND, 3 OUT); KiCad Regulator_Linear:L7805".into(),
        ..base("lm7805", "LM7805 5 V regulator", Category::Power, "U", pins.clone(), gfx(BodyStyle::Transistor, [-0.9, -1.4, 2.9, 0.4], "#2a2a2a", "7805"), sym_box("Regulator_Linear:L7805", &pins, &[Some("1")], &[Some("3")], &[], &["2"]), footprint("Package_TO_SOT_THT:TO-220-3_Vertical", (0..3).map(|i| PadDef { num: (i + 1).to_string(), at: [i as f64 * 2.54, 0.0], shape: if i == 0 { PadShape::Rect } else { PadShape::Oval }, size: [1.905, 2.0], drill: Some(1.1), rot: 0.0 }).collect(), Some([-2.46, -3.15, 7.54, 1.25])))
    });
    let pins = row(vec![
        gnd_in("1").alias(&["ADJ"]),
        pwr_out("2", "VO", "3V3", 3.3, 800.0).alias(&["OUT", "VOUT"]),
        pwr_in("3", "VI", 15.0).req().alias(&["IN", "VIN"]),
    ]);
    let sz = |w: f64, h: f64| [w, h];
    v.push(PartDef {
        keywords: kw(&["regulator", "ams1117", "3.3v", "3v3", "ldo", "linear"]),
        description: "AMS1117-3.3 LDO, SOT-223, up to 15 V in, 800 mA. Needs ≥10 µF on the output for stability. (Breadboard view: on a 3-pin breakout.)".into(),
        default_value: "AMS1117-3.3".into(),
        needs_decoupling: true,
        est_ma: 5.0,
        sku_hints: kw(&["AMS1117-3.3", "AMS1117"]),
        source: "AMS1117 datasheet (1 GND/ADJ, 2 VOUT + tab, 3 VIN); KiCad Regulator_Linear:AMS1117-3.3 / Package_TO_SOT_SMD:SOT-223-3_TabPin2".into(),
        ..base("ams1117-3v3", "AMS1117-3.3 regulator", Category::Power, "U", pins.clone(), gfx(BodyStyle::Box, [-0.6, -1.6, 2.6, 0.5], "#1f6f3f", "AMS1117"), sym_box("Regulator_Linear:AMS1117-3.3", &pins, &[Some("3")], &[Some("2")], &[], &["1"]), footprint("Package_TO_SOT_SMD:SOT-223-3_TabPin2", vec![
            PadDef { num: "1".into(), at: [-3.15, -2.3], shape: PadShape::RoundRect, size: sz(2.0, 1.5), drill: None, rot: 0.0 },
            PadDef { num: "2".into(), at: [-3.15, 0.0], shape: PadShape::RoundRect, size: sz(2.0, 1.5), drill: None, rot: 0.0 },
            PadDef { num: "2".into(), at: [3.15, 0.0], shape: PadShape::RoundRect, size: sz(2.0, 3.8), drill: None, rot: 0.0 },
            PadDef { num: "3".into(), at: [-3.15, 2.3], shape: PadShape::RoundRect, size: sz(2.0, 1.5), drill: None, rot: 0.0 },
        ], Some([-4.15, -3.35, 4.15, 3.35])))
    });
    v
}

fn dip_fp(n: usize) -> FootprintDef {
    let half = n / 2;
    let pads = (1..=n)
        .map(|k| {
            let (x, y) = if k <= half {
                (0.0, (k - 1) as f64 * 2.54)
            } else {
                (7.62, (n - k) as f64 * 2.54)
            };
            pad(
                &k.to_string(),
                x,
                y,
                if k == 1 {
                    PadShape::RoundRect
                } else {
                    PadShape::Circle
                },
                1.6,
                0.8,
            )
        })
        .collect();
    footprint(
        &format!("Package_DIP:DIP-{n}_W7.62mm"),
        pads,
        Some([0.6, -1.27, 7.0, (half - 1) as f64 * 2.54 + 1.27]),
    )
}
