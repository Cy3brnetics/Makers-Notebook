//! Acceptance tests for the circuit flow (written before the implementation):
//! breadboard → netlist → ERC, the ESP32 MP3 player end to end (schematic
//! sync, PCB conversion, autoroute, DRC, KiCad/Gerber exports), voltage
//! domains, shorts, and origin tags.

use mn_circuit::{export, store, Circuit, Origin, Severity, View};
use serde_json::{json, Value};

fn op(c: &mut Circuit, v: Value, who: &Origin) -> mn_circuit::OpResult {
    let shown = v.to_string();
    c.apply_json(v, who)
        .unwrap_or_else(|e| panic!("{shown}: {e}"))
}

fn you() -> Origin {
    Origin::manual("you")
}

fn qwen() -> Origin {
    Origin::ai("blade", "qwen3.5-9b")
}

/// The pins of the net holding `pin` ("U1.34"), as "REF.NUM" strings.
fn net_pins(c: &Circuit, pin: &str) -> Vec<String> {
    let n = c.netlist();
    n.net_of(pin)
        .map(|net| net.pins.iter().map(|p| p.to_string()).collect())
        .unwrap_or_default()
}

/// ESP32-DevKitC on a half breadboard: pin 1 (3V3) in j1, rotated so J2
/// runs along row j and J3 along row b (GPIO2 = J3-15 = pin 34 lands in b15).
fn blink(c: &mut Circuit) {
    let me = you();
    op(c, json!({"op": "add_breadboard", "kind": "half"}), &me);
    op(
        c,
        json!({"op": "place_part", "part": "esp32-devkitc", "ref": "U1", "at": "bb1:j1", "rot": 90}),
        &me,
    );
    op(
        c,
        json!({"op": "place_part", "part": "resistor", "ref": "R1", "value": "220", "at": "bb1:c22", "span": 4}),
        &me,
    );
    op(
        c,
        json!({"op": "place_part", "part": "led-5mm", "ref": "D1", "value": "red", "at": "bb1:e27", "rot": 180}),
        &me,
    );
    op(
        c,
        json!({"op": "add_wire", "view": "breadboard", "from": "bb1:a15", "to": "bb1:a22", "color": "yellow"}),
        &me,
    );
    op(
        c,
        json!({"op": "add_wire", "view": "breadboard", "from": "bb1:a27", "to": "bb1:a7", "color": "black"}),
        &me,
    );
}

#[test]
fn led_resistor_and_esp32_gpio2_on_a_half_breadboard() {
    let mut c = Circuit::new("blink");
    blink(&mut c);

    // The DevKitC pins land where the vendor pinout says.
    let bb = c.breadboard_view();
    let hole_of = |pin: &str| {
        bb.parts
            .iter()
            .flat_map(|p| {
                p.pins
                    .iter()
                    .map(move |q| (format!("{}.{}", p.reference, q.num), q.hole.clone()))
            })
            .find(|(k, _)| k == pin)
            .and_then(|(_, h)| h)
    };
    assert_eq!(
        hole_of("U1.34").as_deref(),
        Some("bb1:b15"),
        "GPIO2 is J3-15"
    );
    assert_eq!(hole_of("U1.1").as_deref(), Some("bb1:j1"), "3V3 is J2-1");
    assert_eq!(
        hole_of("D1.2").as_deref(),
        Some("bb1:e26"),
        "LED anode next to R1.2"
    );

    // Exactly the three expected nets between the parts.
    let gpio = net_pins(&c, "U1.34");
    assert!(gpio.contains(&"R1.1".to_string()), "{gpio:?}");
    let mid = net_pins(&c, "R1.2");
    assert_eq!(mid, vec!["D1.2".to_string(), "R1.2".to_string()]);
    let gnd = net_pins(&c, "D1.1");
    for p in ["U1.14", "U1.20", "U1.26"] {
        assert!(gnd.contains(&p.to_string()), "{p} in {gnd:?}");
    }
    let n = c.netlist();
    assert_eq!(n.net_of("D1.1").unwrap().name, "GND");
    let between_parts = n.nets.iter().filter(|net| net.parts().len() > 1).count();
    assert_eq!(between_parts, 3, "{:#?}", n.nets);
    assert!(n.shorts.is_empty(), "{:?}", n.shorts);

    // ERC clean (nothing at warning level or above).
    let issues = c.erc();
    let loud: Vec<_> = issues
        .iter()
        .filter(|i| i.severity >= Severity::Warning)
        .collect();
    assert!(loud.is_empty(), "{loud:#?}");

    // Remove the resistor: the LED now has no series resistor.
    op(&mut c, json!({"op": "delete", "id": "R1"}), &you());
    let issues = c.erc();
    assert!(
        issues
            .iter()
            .any(|i| i.code == "led_no_resistor" && i.at.iter().any(|a| a == "D1")),
        "{issues:#?}"
    );
}

#[test]
fn five_volt_signal_into_an_esp32_pin_is_a_voltage_domain_error() {
    let me = you();
    let mut c = Circuit::new("levels");
    op(
        &mut c,
        json!({"op": "place_part", "part": "esp32-devkitc", "ref": "U1"}),
        &me,
    );
    op(
        &mut c,
        json!({"op": "place_part", "part": "arduino-nano", "ref": "U2"}),
        &me,
    );
    op(
        &mut c,
        json!({"op": "connect", "a": "U2.D2", "b": "U1.GPIO4"}),
        &me,
    );
    op(
        &mut c,
        json!({"op": "connect", "a": "U2.GND", "b": "U1.GND"}),
        &me,
    );
    let issues = c.erc();
    let v: Vec<_> = issues
        .iter()
        .filter(|i| i.code == "voltage_domain")
        .collect();
    assert_eq!(v.len(), 1, "{issues:#?}");
    assert_eq!(v[0].severity, Severity::Error);
    assert!(
        v[0].message.contains("GPIO4") && v[0].message.contains('5'),
        "{}",
        v[0].message
    );

    // A 3.3 V peripheral on the same ESP32 is fine.
    let mut ok = Circuit::new("ok");
    op(
        &mut ok,
        json!({"op": "place_part", "part": "esp32-devkitc", "ref": "U1"}),
        &me,
    );
    op(
        &mut ok,
        json!({"op": "place_part", "part": "microsd-breakout", "ref": "U2"}),
        &me,
    );
    for (a, b) in [
        ("U1.3V3", "U2.3V"),
        ("U1.GND", "U2.GND"),
        ("U1.GPIO18", "U2.CLK"),
        ("U1.GPIO23", "U2.SI"),
        ("U1.GPIO19", "U2.SO"),
        ("U1.GPIO5", "U2.CS"),
    ] {
        op(&mut ok, json!({"op": "connect", "a": a, "b": b}), &me);
    }
    assert!(
        !ok.erc().iter().any(|i| i.code == "voltage_domain"),
        "{:#?}",
        ok.erc()
    );
}

#[test]
fn two_power_nets_shorted_on_a_breadboard_column_are_detected() {
    let me = you();
    let mut c = Circuit::new("short");
    op(&mut c, json!({"op": "add_breadboard", "kind": "half"}), &me);
    op(
        &mut c,
        json!({"op": "place_part", "part": "esp32-devkitc", "ref": "U1", "at": "bb1:j1", "rot": 90}),
        &me,
    );
    // 3V3 (J2-1, column 1 bottom) and GND (J2-14, column 14 bottom) both wired into column 25.
    op(
        &mut c,
        json!({"op": "add_wire", "view": "breadboard", "from": "bb1:f1", "to": "bb1:f25", "color": "red"}),
        &me,
    );
    op(
        &mut c,
        json!({"op": "add_wire", "view": "breadboard", "from": "bb1:f14", "to": "bb1:g25", "color": "black"}),
        &me,
    );
    let n = c.netlist();
    let s = n
        .shorts
        .iter()
        .find(|s| s.nets.contains(&"3V3".to_string()) && s.nets.contains(&"GND".to_string()));
    assert!(s.is_some(), "{:#?}", n.shorts);
    let issues = c.erc();
    assert!(
        issues
            .iter()
            .any(|i| i.code == "short" && i.severity == Severity::Error),
        "{issues:#?}"
    );

    // A part with both leads in one strip is shorted too.
    op(
        &mut c,
        json!({"op": "place_part", "part": "resistor", "ref": "R2", "value": "10k", "at": "bb1:a28", "rot": 270}),
        &me,
    );
    let n = c.netlist();
    assert!(
        n.shorts.iter().any(|s| s.part.as_deref() == Some("R2")),
        "{:#?}",
        n.shorts
    );
}

/// The ESP32 MP3 player: Feather ESP32-S3 Reverse TFT (5691) + UDA1334A I2S
/// DAC (BCLK/WS/DIN) + microSD breakout (SPI) + LiPo on a JST-PH.
fn mp3_player(who: &Origin) -> Circuit {
    let mut c = Circuit::new("mp3-player");
    for (part, r) in [
        ("feather-esp32s3-reverse-tft", "U1"),
        ("uda1334a", "U2"),
        ("microsd-breakout", "U3"),
        ("jst-ph-2", "J1"),
    ] {
        op(
            &mut c,
            json!({"op": "place_part", "part": part, "ref": r}),
            who,
        );
    }
    let links = [
        ("U1.3V3", "U2.VIN"),
        ("U1.3V3", "U3.3V"),
        ("U1.GND", "U2.GND"),
        ("U1.GND", "U3.GND"),
        ("U1.D9", "U2.BCLK"),
        ("U1.D10", "U2.WSEL"),
        ("U1.D11", "U2.DIN"),
        ("U1.SCK", "U3.CLK"),
        ("U1.MO", "U3.SI"),
        ("U1.MI", "U3.SO"),
        ("U1.D5", "U3.CS"),
        ("J1.2", "U1.BAT"),
        ("J1.1", "U1.GND"),
    ];
    for (a, b) in links {
        op(&mut c, json!({"op": "connect", "a": a, "b": b}), who);
    }
    c
}

#[test]
fn esp32_mp3_player_end_to_end() {
    let me = you();
    let mut c = mp3_player(&me);

    // Netlist: power, I2S and SPI nets with the vendor pins.
    let n = c.netlist();
    let gnd = n.net_of("U1.GND").expect("GND net");
    assert_eq!(gnd.name, "GND");
    for p in ["U2.3", "U3.2", "J1.1"] {
        assert!(
            gnd.pins.iter().any(|x| x.to_string() == p),
            "{p} in {:?}",
            gnd.pins
        );
    }
    let v3 = n.net_of("U1.3V3").expect("3V3 net");
    assert_eq!(v3.name, "3V3");
    assert!(
        n.net_of("U2.BCLK")
            .unwrap()
            .pins
            .iter()
            .any(|p| p.to_string() == "U1.21"),
        "D9 is Feather pin 21"
    );
    assert!(
        n.net_of("U3.CS")
            .unwrap()
            .pins
            .iter()
            .any(|p| p.to_string() == "U1.19"),
        "D5 is Feather pin 19"
    );
    assert!(
        !c.erc().iter().any(|i| i.severity == Severity::Error),
        "{:#?}",
        c.erc()
    );

    // Auto breadboard: every connection is wired, nothing shorted.
    let r = op(&mut c, json!({"op": "auto_breadboard"}), &me);
    assert!(r.created.len() > 5, "{r:?}");
    let n = c.netlist();
    assert!(n.shorts.is_empty(), "{:#?}", n.shorts);
    assert!(
        n.unrouted(View::Breadboard).is_empty(),
        "{:#?}",
        n.unrouted(View::Breadboard)
    );

    // Schematic: generated, then in sync with the breadboard both ways.
    op(&mut c, json!({"op": "autoplace", "view": "schematic"}), &me);
    op(&mut c, json!({"op": "autoroute", "view": "schematic"}), &me);
    assert!(
        c.netlist().unrouted(View::Schematic).is_empty(),
        "{:#?}",
        c.netlist().unrouted(View::Schematic)
    );
    // A connection drawn on the schematic only shows as unrouted on the breadboard...
    op(
        &mut c,
        json!({"op": "add_wire", "view": "schematic", "from": "U1.A0", "to": "U2.MUTE"}),
        &me,
    );
    let n = c.netlist();
    assert_eq!(n.unrouted(View::Breadboard).len(), 1);
    assert!(n.unrouted(View::Schematic).is_empty());
    // ...and disappears from the shared netlist once removed from every view.
    op(
        &mut c,
        json!({"op": "disconnect", "a": "U1.A0", "b": "U2.MUTE"}),
        &me,
    );
    assert!(c.netlist().unrouted(View::Breadboard).is_empty());

    // PCB: 70 x 50 mm, placed from the breadboard, routed on 2 layers.
    op(
        &mut c,
        json!({"op": "convert_to_pcb", "w": 70, "h": 50}),
        &me,
    );
    let t = std::time::Instant::now();
    let r = op(&mut c, json!({"op": "autoroute", "view": "pcb"}), &me);
    let ms = t.elapsed().as_millis();
    let report = r.report.expect("route report");
    let failed: Vec<String> = serde_json::from_value(report["failed"].clone()).unwrap();
    eprintln!("mp3 player: routed in {ms} ms, report {report}");
    // Honest reporting: what DRC calls unrouted is exactly what the router said failed.
    let drc = c.drc();
    let mut unrouted: Vec<String> = drc
        .iter()
        .filter(|i| i.code == "unrouted")
        .flat_map(|i| i.nets.clone())
        .collect();
    unrouted.sort();
    unrouted.dedup();
    let mut f2 = failed.clone();
    f2.sort();
    assert_eq!(unrouted, f2);
    assert!(failed.is_empty(), "nets left unrouted: {failed:?}");
    let errors: Vec<_> = drc
        .iter()
        .filter(|i| i.severity == Severity::Error)
        .collect();
    assert!(errors.is_empty(), "{errors:#?}");
    assert!(c
        .pcb
        .traces
        .iter()
        .all(|t| t.origin == Origin::tool("router")));

    // KiCad exports re-read with mn-kicad.
    let pcb = export::kicad_pcb(&c);
    let doc = mn_kicad::parse_file("mp3.kicad_pcb", pcb.as_bytes()).expect("kicad_pcb re-reads");
    let fps: Vec<_> = doc
        .items
        .iter()
        .filter(|i| i.kind == mn_kicad::Kind::Footprint)
        .collect();
    assert_eq!(fps.len(), 4);
    assert!(fps
        .iter()
        .any(|f| f.key == "U1" && f.nets.contains(&"GND".to_string())));
    assert!(
        doc.items
            .iter()
            .filter(|i| i.kind == mn_kicad::Kind::Track)
            .count()
            >= c.pcb.traces.len()
    );
    let sch = export::kicad_sch(&c);
    let sdoc = mn_kicad::parse_file("mp3.kicad_sch", sch.as_bytes()).expect("kicad_sch re-reads");
    let syms: Vec<_> = sdoc
        .items
        .iter()
        .filter(|i| i.kind == mn_kicad::Kind::Symbol && !i.key.starts_with('#'))
        .collect();
    assert_eq!(
        syms.len(),
        4,
        "{:?}",
        syms.iter().map(|s| &s.key).collect::<Vec<_>>()
    );
    let net = export::kicad_netlist(&c);
    let root = mn_kicad::sexpr::parse(&net).expect(".net re-reads");
    assert_eq!(root.find("components").unwrap().find_all("comp").count(), 4);
    assert!(root
        .find("nets")
        .unwrap()
        .find_all("net")
        .any(|n| n.find("name").and_then(|x| x.str_at(1)) == Some("GND")));

    // Gerbers: the layers a fab expects, plus the drill file.
    let files = export::gerbers(&c);
    for suffix in [
        "-F_Cu.gtl",
        "-B_Cu.gbl",
        "-F_Mask.gts",
        "-B_Mask.gbs",
        "-F_Silkscreen.gto",
        "-Edge_Cuts.gm1",
        ".drl",
    ] {
        assert!(
            files.iter().any(|(name, _)| name.ends_with(suffix)),
            "missing {suffix}: {:?}",
            files.iter().map(|f| &f.0).collect::<Vec<_>>()
        );
    }
    let top = &files
        .iter()
        .find(|(n, _)| n.ends_with("-F_Cu.gtl"))
        .unwrap()
        .1;
    assert!(
        top.contains("%TF.FileFunction,Copper,L1,Top*%")
            && top.contains("%MOMM*%")
            && top.trim_end().ends_with("M02*")
    );
}

#[test]
fn origin_tags_survive_save_load_and_conversion() {
    let me = you();
    let ai = qwen();
    let mut c = Circuit::new("tags");
    op(&mut c, json!({"op": "add_breadboard", "kind": "full"}), &me);
    op(
        &mut c,
        json!({"op": "place_part", "part": "esp32-devkitc", "ref": "U1", "at": "bb1:j1", "rot": 90}),
        &me,
    );
    op(
        &mut c,
        json!({"op": "place_part", "part": "resistor", "ref": "R1", "value": "330", "at": "bb1:c25", "span": 4}),
        &ai,
    );
    op(
        &mut c,
        json!({"op": "place_part", "part": "led-3mm", "ref": "D1", "value": "green", "at": "bb1:e30", "rot": 180}),
        &ai,
    );
    op(
        &mut c,
        json!({"op": "add_wire", "view": "breadboard", "from": "bb1:a15", "to": "bb1:a25"}),
        &ai,
    );
    op(
        &mut c,
        json!({"op": "add_wire", "view": "breadboard", "from": "bb1:a30", "to": "bb1:a7", "color": "black"}),
        &me,
    );
    // An AI must not be able to claim it is the user.
    let forged = c.apply_json(
        json!({"op": "place_part", "part": "resistor", "origin": {"kind": "manual", "who": "you"}}),
        &ai,
    );
    assert!(forged.is_err(), "ops carry no origin field");

    let dir = tempfile::tempdir().unwrap();
    store::save(dir.path(), "circuits/tags.circuit.json", &c).unwrap();
    let back = store::load(dir.path(), "circuits/tags.circuit.json").unwrap();
    assert_eq!(
        back.to_json(),
        c.to_json(),
        "save/load is lossless and deterministic"
    );
    assert_eq!(back.part("R1").unwrap().origin, ai);
    assert_eq!(back.part("U1").unwrap().origin, me);
    assert_eq!(back.breadboard.wires[0].origin, ai);

    let mut c = back;
    op(&mut c, json!({"op": "convert_to_pcb"}), &me);
    assert_eq!(
        c.part("D1").unwrap().origin,
        ai,
        "conversion keeps who placed the part"
    );
    assert_eq!(
        c.part("D1").unwrap().pcb.as_ref().unwrap().origin,
        Origin::tool("pcb-convert")
    );
    op(&mut c, json!({"op": "autoroute", "view": "pcb"}), &me);
    assert!(!c.pcb.traces.is_empty());
    assert!(c
        .pcb
        .traces
        .iter()
        .all(|t| t.origin == Origin::tool("router")));
    // A hand-routed trace next to the board edge.
    op(
        &mut c,
        json!({"op": "add_trace", "layer": "bottom", "points": [[2.0, 2.0], [6.0, 2.0]]}),
        &me,
    );
    assert_eq!(c.pcb.traces.iter().filter(|t| t.origin == me).count(), 1);

    let s = c.origin_summary().text;
    assert!(s.contains("1 part placed by you, 2 by qwen3.5-9b"), "{s}");
    assert!(s.contains("traces autorouted (tool), 1 hand-routed"), "{s}");
    let text = c.summary();
    assert!(text.contains("R1") && text.contains("qwen3.5-9b"), "{text}");
}
