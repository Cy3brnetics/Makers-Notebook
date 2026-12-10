//! Builds the ESP32 MP3 player board and prints placement, routing and DRC
//! (used to measure the router; `cargo run --release -p mn-circuit --example mp3_probe`).
use mn_circuit::{Circuit, Origin};
use serde_json::json;

fn main() {
    let me = Origin::manual("you");
    let mut c = Circuit::new("mp3-player");
    for (part, r) in [
        ("feather-esp32s3-reverse-tft", "U1"),
        ("uda1334a", "U2"),
        ("microsd-breakout", "U3"),
        ("jst-ph-2", "J1"),
    ] {
        c.apply_json(json!({"op": "place_part", "part": part, "ref": r}), &me)
            .unwrap();
    }
    for (a, b) in [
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
    ] {
        c.apply_json(json!({"op": "connect", "a": a, "b": b}), &me)
            .unwrap();
    }
    c.apply_json(json!({"op": "auto_breadboard"}), &me).unwrap();
    for p in &c.parts {
        println!("bb {} {:?}", p.reference, p.bb);
    }
    c.apply_json(json!({"op": "convert_to_pcb", "w": 70, "h": 50}), &me)
        .unwrap();
    for p in &c.parts {
        println!(
            "pcb {} {:?}",
            p.reference,
            p.pcb.as_ref().map(|x| (x.x, x.y, x.rot))
        );
    }
    let t = std::time::Instant::now();
    let r = c
        .apply_json(json!({"op": "autoroute", "view": "pcb"}), &me)
        .unwrap();
    println!("route {} ms: {}", t.elapsed().as_millis(), r.message);
    for i in c.drc().iter().take(20) {
        println!("drc {} {:?} {}", i.code, i.severity, i.message);
    }
    if let Ok(p) = std::env::var("MP3_PNG") {
        std::fs::write(p, mn_circuit::export::png(&c, mn_circuit::View::Pcb, 10.0)).unwrap();
    }
    if let Ok(p) = std::env::var("MP3_SVG") {
        std::fs::write(p, mn_circuit::export::svg(&c, mn_circuit::View::Pcb)).unwrap();
    }
}
