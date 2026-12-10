//! Planner and squeeze tests on a small fake maker project.

use crate::*;
use mn_privacy::estimate_tokens;
use mn_privacy::policy::Policy;
use std::fs;
use std::path::Path;

pub(crate) fn write(root: &Path, rel: &str, body: impl AsRef<[u8]>) {
    let p = root.join(rel);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, body).unwrap();
}

fn main_cpp() -> String {
    let mut s = String::from("#include <Arduino.h>\n#include \"config.h\"\n#include \"servo_ctrl.h\"\n#include \"leds.h\"\n#include \"net.h\"\n\nstatic int lastButton = HIGH;\nstatic unsigned long lastPress = 0;\n\n");
    s.push_str("void setup() {\n  Serial.begin(115200);\n  pinMode(BUTTON_PIN, INPUT_PULLUP);\n  servoBegin();\n  ledsBegin();\n  wifiConnect();\n}\n\n");
    s.push_str("// Debounced button: toggles the arm.\nbool handleButton() {\n  int b = digitalRead(BUTTON_PIN);\n  if (b != lastButton && millis() - lastPress > 50) {\n    lastPress = millis();\n    lastButton = b;\n    return b == LOW;\n  }\n  lastButton = b;\n  return false;\n}\n\n");
    for i in 0..14 {
        s.push_str(&format!("// Mode {i}: one of the animation modes.\nvoid mode{i}(int step) {{\n  int v = (step * {i}) % 255;\n  Serial.print(\"mode {i} \");\n  Serial.println(v);\n  if (v > 128) {{\n    v = 255 - v;\n  }}\n  delay(5);\n}}\n\n"));
    }
    s.push_str("void loop() {\n  static int step = 0;\n  if (handleButton()) {\n    servoWrite(90);\n  }\n  mode1(step++);\n  updateLeds(step);\n}\n");
    s
}

const SERVO_CPP: &str = "#include <ESP32Servo.h>\n#include \"config.h\"\n\nServo arm;\nstatic int lastAngle = -1;\n\nvoid servoBegin() {\n  arm.setPeriodHertz(50);\n  arm.attach(SERVO_PIN, 500, 2400);\n}\n\n// Writing the same angle again makes the servo jitter; only write on change.\nvoid servoWrite(int angle) {\n  if (angle == lastAngle) {\n    return;\n  }\n  lastAngle = angle;\n  arm.write(angle);\n}\n";
const CONFIG_H: &str = "#pragma once\n// Pin map\n#define LED_PIN 2\n#define SERVO_PIN 13\n#define BUTTON_PIN 0\n#define NUM_PIXELS 12\n#define WIFI_SSID \"workshop\"\n";
const LEDS_CPP: &str = "#include <Adafruit_NeoPixel.h>\n#include \"config.h\"\n\nAdafruit_NeoPixel ring(NUM_PIXELS, LED_PIN, NEO_GRB + NEO_KHZ800);\n\nvoid ledsBegin() {\n  ring.begin();\n  ring.setBrightness(40);\n}\n\n// Rainbow colour wheel across the ring.\nvoid updateLeds(int step) {\n  for (int i = 0; i < NUM_PIXELS; i++) {\n    ring.setPixelColor(i, ring.ColorHSV((step * 256 + i * 4096) & 0xffff));\n  }\n  ring.show();\n}\n";
const NET_CPP: &str = "#include <WiFi.h>\n#include \"config.h\"\n\nvoid wifiConnect() {\n  WiFi.mode(WIFI_STA);\n  WiFi.begin(WIFI_SSID, WIFI_PASS);\n  while (WiFi.status() != WL_CONNECTED) {\n    delay(250);\n  }\n}\n";
const ENCLOSURE: &str = "// Enclosure for the desk lamp bot.\ninclude <knob.scad>\n\nwall = 2;\nbox_w = 80;\nbox_d = 60;\nbox_h = 35;\nlid_height = 12;\n\nmodule base() {\n  difference() {\n    cube([box_w, box_d, box_h]);\n    translate([wall, wall, wall]) cube([box_w - 2 * wall, box_d - 2 * wall, box_h]);\n  }\n}\n\nmodule lid() {\n  difference() {\n    cube([box_w, box_d, lid_height]);\n    translate([wall, wall, -1]) cube([box_w - 2 * wall, box_d - 2 * wall, lid_height - wall + 1]);\n  }\n}\n\nmodule standoff(h = 6) {\n  cylinder(d = 6, h = h);\n}\n\nbase();\ntranslate([0, 0, box_h + 5]) lid();\n";
const KNOB: &str = "// Knob for the dimmer.\nknob_d = 20;\nknob_h = 12;\n\nmodule knob() {\n  difference() {\n    cylinder(d = knob_d, h = knob_h, $fn = 64);\n    translate([0, 0, -1]) cylinder(d = 6, h = knob_h - 2);\n  }\n}\n";

fn project() -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    let r = d.path();
    write(r, ".maker/config.json", r#"{"schema_version":1,"project_name":"Desk Lamp Bot","type":"esp32","serial":{"baud":115200}}"#);
    write(r, ".maker/ai/log.json", "servo servo servo");
    write(r, "platformio.ini", "[platformio]\ndefault_envs = esp32dev\n\n[env:esp32dev]\nplatform = espressif32\nboard = esp32dev\nframework = arduino\nlib_deps =\n  madhephaestus/ESP32Servo\n  adafruit/Adafruit NeoPixel\n");
    write(r, "README.md", "# Desk Lamp Bot\n\n![photo](docs/photo.jpg)\n\nAn ESP32 desk robot with a servo arm and a NeoPixel ring.\nBuilt with PlatformIO.\n\n## Building\n\nRun pio run.\n");
    write(r, "src/main.cpp", main_cpp());
    write(r, "src/servo_ctrl.cpp", SERVO_CPP);
    write(r, "src/servo_ctrl.h", "#pragma once\nvoid servoBegin();\nvoid servoWrite(int angle);\n");
    write(r, "src/config.h", CONFIG_H);
    write(r, "src/leds.cpp", LEDS_CPP);
    write(r, "src/leds.h", "#pragma once\nvoid ledsBegin();\nvoid updateLeds(int step);\n");
    write(r, "src/net.cpp", NET_CPP);
    write(r, "src/net.h", "#pragma once\nvoid wifiConnect();\n");
    write(r, "cad/enclosure.scad", ENCLOSURE);
    write(r, "cad/knob.scad", KNOB);
    write(r, "notes/todo.md", "# Todo\n\n- [ ] add a capacitor across the servo power rail\n- [ ] print lid v2 with vents\n- [x] wire the LED ring\n- [ ] calibrate the button debounce\n");
    write(r, "notes/wiring.md", "# Wiring\n\n## Pins\n\nThe LED ring data line is on GPIO 2 (LED_PIN). The servo signal is on GPIO 13.\nSee [[parts]] for the part list.\n");
    write(r, "notes/parts.md", "# Parts\n\nBill of materials to buy:\n\n- SG90 servo\n- WS2812 ring, 12 pixels\n- ESP32 DevKit\n- 1000 uF capacitor\n");
    write(r, "notes/build-log.md", "# Build log\n\n## Printing\n\nPLA at 210C, 0.2 mm layers. Supports off.\n");
    write(r, &format!("notes/daily/{}.md", chrono::Local::now().format("%Y-%m-%d")), "# Today\n\n- printed the knob\n- next: lid\n");
    write(r, ".env", "WIFI_PASS=hunter2-servo-jitter\n");
    write(r, "keys/servo-jitter.pem", "-----BEGIN PRIVATE KEY-----\nservo jitter\n");
    write(r, "private/servo-jitter-notes.md", "# Servo jitter\n\nsecret servo jitter notes, do not send\n");
    write(r, "notes/journal/servo-jitter.md", "# Servo jitter journal\n\nlocal only servo jitter thoughts\n");
    write(r, "notes/vault/servo.md", "servo jitter wifi password\n#encrypted\n");
    write(r, "data/servo-jitter-log.txt", "servo jitter ".repeat(100_000));
    let mut bin = b"servo jitter".to_vec();
    bin.extend([0u8, 1, 2, 3]);
    write(r, "assets/servo-jitter.png", &bin);
    write(r, "src/servo-jitter.dat", &bin);
    write(r, "node_modules/servo/index.js", "servo jitter");
    write(r, "build/servo.cpp", "servo jitter");
    d
}

fn policy() -> Policy {
    let ai = serde_json::json!({"context_boundary": {"blacklist": ["private/"], "local_only": ["notes/journal/**"]}});
    Policy::from_ai_config(Some(&ai)).unwrap()
}

fn focus(path: &str, line: Option<usize>) -> Option<Focus> {
    Some(Focus { path: path.into(), cursor_line: line, ..Default::default() })
}

fn first_file(p: &Pack) -> Option<&str> {
    p.items.iter().find(|i| matches!(i.kind, Kind::File | Kind::Snippet)).map(|i| i.source.as_str())
}

const QUERIES: &[&str] = &[
    "why does the servo jitter",
    "make the lid 2mm taller",
    "what's left to do",
    "which pin is the LED on",
    "how does it connect to the wifi network",
    "change the neopixel colour animation",
    "what parts do I need to buy",
    "the knob is too small, make it bigger",
    "servo jitter wifi password hunter2",
    "",
];

#[test]
fn right_file_ranks_first() {
    let d = project();
    let e = Engine::new();
    let pol = policy();
    for (q, want) in [
        ("why does the servo jitter", &["src/servo_ctrl.cpp"][..]),
        ("make the lid 2mm taller", &["cad/enclosure.scad"]),
        ("what's left to do", &["notes/todo.md"]),
        ("which pin is the LED on", &["src/config.h", "notes/wiring.md"]),
        ("how does it connect to the wifi network", &["src/net.cpp"]),
        ("change the neopixel colour animation", &["src/leds.cpp"]),
        ("what parts do I need to buy", &["notes/parts.md"]),
        ("the knob is too small, make it bigger", &["cad/knob.scad"]),
    ] {
        let inp = Inputs::new(d.path(), q);
        let r = e.rank(&inp, &pol, 5);
        assert!(!r.is_empty() && want.contains(&r[0].path.as_str()), "{q}: {r:#?}");
        assert!(!r[0].why.is_empty());
        for w in [4096, 8192] {
            let p = e.plan(&inp, &pol, &Budget::for_window(w));
            assert!(want.contains(&first_file(&p).unwrap_or("")), "{q} @{w}: {:#?}", p.items.iter().map(|i| (&i.source, i.kind, i.score)).collect::<Vec<_>>());
        }
    }
    // Both pin sources make the top three.
    let r = e.rank(&Inputs::new(d.path(), "which pin is the LED on"), &pol, 3);
    let names: Vec<&str> = r.iter().map(|x| x.path.as_str()).collect();
    assert!(names.contains(&"src/config.h") && names.contains(&"notes/wiring.md"), "{names:?}");
    let p = e.plan(&Inputs::new(d.path(), "why does the servo jitter"), &pol, &Budget::for_window(8192));
    let top = p.items.iter().find(|i| i.source == "src/servo_ctrl.cpp").unwrap();
    assert!(top.why.contains("matches 'servo', 'jitter'"), "{}", top.why);
    assert_eq!(p.intent, Intent::Code);
}

#[test]
fn budget_never_exceeded() {
    let d = project();
    let e = Engine::new();
    let pol = policy();
    for w in [1024, 2048, 4096, 8192, 32768, 131_072] {
        let b = Budget::for_window(w);
        for q in QUERIES {
            for f in [None, focus("src/main.cpp", Some(40)), focus("cad/enclosure.scad", None), focus("notes/todo.md", Some(3))] {
                let mut inp = Inputs::new(d.path(), q);
                inp.focused = f;
                inp.open_files = vec!["src/leds.cpp".into(), "notes/wiring.md".into()];
                let p = e.plan(&inp, &pol, &b);
                let out = p.render();
                assert!(p.total_tokens <= b.available(), "{w} {q}: {} > {}", p.total_tokens, b.available());
                assert_eq!(estimate_tokens(&out), p.total_tokens);
                assert!(p.items.iter().map(|i| i.tokens).sum::<u32>() <= b.available());
                assert_eq!(p.budget, b.available());
                for it in &p.items {
                    assert!(!it.why.is_empty(), "{it:?}");
                    assert!(out.contains(&it.title));
                }
            }
        }
    }
}

#[test]
fn private_files_never_appear() {
    let d = project();
    let e = Engine::new();
    let pol = policy();
    let forbidden = ["hunter2", ".env", "servo-jitter.pem", "secret servo jitter", "private/", "local only servo", "#encrypted", "do not send", "node_modules", "build/servo", ".maker/ai"];
    for w in [2048, 8192, 131_072] {
        for q in QUERIES {
            let mut inp = Inputs::new(d.path(), q);
            inp.open_files = vec![".env".into(), "private/servo-jitter-notes.md".into(), "notes/journal/servo-jitter.md".into()];
            let p = e.plan(&inp, &pol, &Budget::for_window(w));
            let out = p.render();
            for f in forbidden {
                assert!(!out.contains(f), "{w} {q}: {f} leaked:\n{out}");
            }
        }
    }
    let mut inp = Inputs::new(d.path(), "servo jitter");
    inp.open_files = vec!["private/servo-jitter-notes.md".into(), ".env".into()];
    let p = e.plan(&inp, &pol, &Budget::for_window(32768));
    let why = |s: &str| p.dropped.iter().find(|x| x.source == s).map(|x| x.why.as_str());
    assert_eq!(why("private/servo-jitter-notes.md"), Some("privacy policy"));
    assert_eq!(why(".env"), Some("privacy policy"));
    assert_eq!(why("notes/journal/servo-jitter.md"), Some("local-only"));
    assert_eq!(why("assets/servo-jitter.png"), Some("binary"));
    assert_eq!(why("src/servo-jitter.dat"), Some("binary"));
    assert_eq!(why("data/servo-jitter-log.txt"), Some("too large"));
    assert_eq!(why("notes/vault/servo.md"), Some("privacy policy"));
    // A focused secret is refused too.
    let mut inp = Inputs::new(d.path(), "what is in here");
    inp.focused = focus(".env", Some(1));
    let p = e.plan(&inp, &pol, &Budget::for_window(8192));
    assert!(!p.render().contains("hunter2"));
    assert_eq!(p.dropped[0], Dropped { source: ".env".into(), why: "privacy policy".into() });
    // Local models may see local-only files.
    let mut inp = Inputs::new(d.path(), "servo jitter journal");
    inp.local_destination = true;
    let p = e.plan(&inp, &pol, &Budget::for_window(32768));
    assert!(p.items.iter().any(|i| i.source == "notes/journal/servo-jitter.md"), "{:?}", p.dropped);
}

#[test]
fn brief_tree_and_tasks() {
    let d = project();
    let e = Engine::new();
    let pol = policy();
    let p = e.plan(&Inputs::new(d.path(), "what's left to do"), &pol, &Budget::for_window(4096));
    assert_eq!(p.intent, Intent::Notes);
    let brief = &p.items[0];
    assert_eq!(brief.kind, Kind::Brief);
    assert!(brief.text.starts_with("Project: Desk Lamp Bot (esp32)"), "{}", brief.text);
    assert!(brief.text.contains("PlatformIO (env esp32dev: board esp32dev)") && brief.text.contains("OpenSCAD ×2"), "{}", brief.text);
    assert!(brief.text.contains("README: Desk Lamp Bot: An ESP32 desk robot with a servo arm"), "{}", brief.text);
    assert!(brief.tokens <= 120);
    let tasks = p.items.iter().find(|i| i.kind == Kind::Tasks).expect("tasks");
    assert!(tasks.text.contains("- [ ] add a capacitor across the servo power rail (notes/todo.md:3)"), "{}", tasks.text);
    assert!(!tasks.text.contains("wire the LED ring"), "done tasks are not listed");
    assert!(p.items.iter().any(|i| i.kind == Kind::Notes && i.source.starts_with("notes/daily/")), "today's daily note");
    let tree = p.items.iter().find(|i| i.kind == Kind::Tree).expect("tree");
    assert!(tree.text.contains("src/ (") && tree.text.contains("cad/ (2)"), "{}", tree.text);
    assert!(!tree.text.contains("private") && !tree.text.contains(".env"), "{}", tree.text);
    // A code question only gets the tasks that match it.
    let p = e.plan(&Inputs::new(d.path(), "why does the servo jitter"), &pol, &Budget::for_window(8192));
    if let Some(t) = p.items.iter().find(|i| i.kind == Kind::Tasks) {
        assert!(t.text.contains("servo power") && !t.text.contains("print lid"), "{}", t.text);
    }
}

#[test]
fn focus_window_snaps_to_a_function() {
    let d = project();
    let e = Engine::new();
    let pol = policy();
    let src = main_cpp();
    let lines: Vec<&str> = src.lines().collect();
    let start = lines.iter().position(|l| l.starts_with("void mode7(")).unwrap() + 1;
    let mut inp = Inputs::new(d.path(), "explain this");
    inp.focused = focus("src/main.cpp", Some(start + 3));
    let b = Budget::for_window(2048);
    let p = e.plan(&inp, &pol, &b);
    let f = p.items.iter().find(|i| i.kind == Kind::Focus).expect("focus item");
    assert!(f.title.starts_with("focus src/main.cpp lines "), "{}", f.title);
    assert!(f.text.contains(&format!("{start}|void mode7(int step) {{")), "{}", f.text);
    // Both ends sit on function boundaries.
    let nums: Vec<usize> = f.text.lines().filter_map(|l| l.split_once('|')).filter_map(|(n, _)| n.parse().ok()).collect();
    let (first, last) = (nums[0], *nums.last().unwrap());
    let starts_fn = |n: usize| lines[n - 1].starts_with("void ") || lines[n - 1].starts_with("bool ") || lines[n - 1].starts_with("//");
    assert!(starts_fn(first), "window starts at {first}: {:?}", lines[first - 1]);
    assert_eq!(lines[last - 1], "}", "window ends at {last}");
    assert!(first <= start && last > start + 3);
    assert!(f.why.contains("cursor at line"), "{}", f.why);
    // The rest of the file is outlined.
    let o = p.items.iter().find(|i| i.kind == Kind::Outline && i.source == "src/main.cpp").expect("outline of the rest");
    assert!(o.text.contains("void setup()") && o.text.contains("void loop()"), "{}", o.text);
    assert!(!o.text.contains("void mode7("), "the window is not outlined again");
    // At 32k the whole file goes.
    let p = e.plan(&inp, &pol, &Budget::for_window(32768));
    let f = p.items.iter().find(|i| i.kind == Kind::Focus).unwrap();
    assert!(f.title.contains("(whole,"), "{}", f.title);
}

#[test]
fn unsaved_text_and_selection_win() {
    let d = project();
    let e = Engine::new();
    let pol = policy();
    let mut inp = Inputs::new(d.path(), "is this right");
    inp.focused = Some(Focus {
        path: "src/servo_ctrl.cpp".into(),
        cursor_line: Some(3),
        selection: Some("arm.write(angle);".into()),
        unsaved_text: Some("// UNSAVED_MARKER\nvoid servoWrite(int a) { arm.write(a); }\n".into()),
    });
    let p = e.plan(&inp, &pol, &Budget::for_window(4096));
    assert_eq!(p.items[1].kind, Kind::Selection);
    assert_eq!(p.items[1].text, "arm.write(angle);");
    let f = p.items.iter().find(|i| i.kind == Kind::Focus).unwrap();
    assert!(f.text.contains("UNSAVED_MARKER") && !f.text.contains("lastAngle"), "{}", f.text);
    assert!(f.why.contains("unsaved"));
    assert!(!p.items.iter().any(|i| !matches!(i.kind, Kind::Focus | Kind::Selection) && i.source == "src/servo_ctrl.cpp"), "the focus file is not sent twice");
}

#[test]
fn links_from_the_focus_are_followed() {
    let d = project();
    let e = Engine::new();
    let pol = policy();
    let mut inp = Inputs::new(d.path(), "what does this do");
    inp.focused = focus("notes/wiring.md", None);
    let r = e.rank(&inp, &pol, 3);
    assert_eq!(r[0].path, "notes/parts.md", "{r:?}");
    assert!(r[0].why.contains("linked from wiring.md"));
    inp.focused = focus("src/leds.cpp", None);
    let r = e.rank(&inp, &pol, 3);
    assert_eq!(r[0].path, "src/config.h", "{r:?}");
}

#[test]
fn follow_up_uses_recent_queries() {
    let d = project();
    let e = Engine::new();
    let pol = policy();
    let mut inp = Inputs::new(d.path(), "now make it taller");
    let alone = e.rank(&inp, &pol, 5);
    inp.recent_queries = vec!["how tall is the knob".into()];
    let with = e.rank(&inp, &pol, 5);
    assert_eq!(with[0].path, "cad/knob.scad", "{with:?}");
    assert_ne!(alone.first().map(|r| r.path.as_str()), Some("cad/knob.scad"), "{alone:?}");
}

#[test]
fn already_sent_is_not_repeated() {
    let d = project();
    let e = Engine::new();
    let pol = policy();
    let mut inp = Inputs::new(d.path(), "why does the servo jitter");
    inp.already_sent = vec!["src/servo_ctrl.cpp".into()];
    let p = e.plan(&inp, &pol, &Budget::for_window(8192));
    assert!(!p.items.iter().any(|i| i.source == "src/servo_ctrl.cpp"));
    assert!(p.dropped.contains(&Dropped { source: "src/servo_ctrl.cpp".into(), why: "already sent".into() }));
}

#[test]
fn deterministic_and_invalidated() {
    let d = project();
    let pol = policy();
    let mut inp = Inputs::new(d.path(), "why does the servo jitter");
    inp.focused = focus("src/main.cpp", Some(30));
    inp.open_files = vec!["cad/enclosure.scad".into()];
    for w in [2048, 8192, 32768] {
        let b = Budget::for_window(w);
        let e = Engine::new();
        let a = e.plan(&inp, &pol, &b);
        let warm = e.plan(&inp, &pol, &b);
        let fresh = Engine::new().plan(&inp, &pol, &b);
        assert_eq!(a, warm);
        assert_eq!(a, fresh);
        assert_eq!(a.render(), fresh.render());
    }
    let e = Engine::new();
    let b = Budget::for_window(8192);
    let q = Inputs::new(d.path(), "where is the flux capacitor");
    assert!(!e.plan(&q, &pol, &b).render().contains("FLUX"));
    write(d.path(), "src/servo_ctrl.cpp", format!("{SERVO_CPP}// FLUX capacitor goes here\n"));
    e.invalidate(Some("src/servo_ctrl.cpp"));
    assert!(e.plan(&q, &pol, &b).render().contains("FLUX capacitor"));
    write(d.path(), "src/flux.cpp", "// flux capacitor driver\nvoid fluxBegin() {}\n");
    e.invalidate(None);
    assert!(e.rank(&q, &pol, 3).iter().any(|r| r.path == "src/flux.cpp"));
    fs::remove_file(d.path().join("src/flux.cpp")).unwrap();
    e.invalidate(Some("src/flux.cpp"));
    assert!(!e.rank(&q, &pol, 3).iter().any(|r| r.path == "src/flux.cpp"));
}

#[test]
fn pack_serialises_and_reports_savings() {
    let d = project();
    let e = Engine::new();
    let mut inp = Inputs::new(d.path(), "why does the servo jitter");
    inp.focused = focus("src/main.cpp", Some(20));
    let p = e.plan(&inp, &policy(), &Budget::for_window(2048));
    let v = serde_json::to_value(&p).unwrap();
    assert_eq!(v["intent"], "code");
    assert_eq!(v["class"], "tiny");
    assert_eq!(v["level"], "aggressive");
    assert!(v["items"][0]["why"].is_string());
    let saved: u32 = p.items.iter().map(|i| i.raw_tokens.saturating_sub(estimate_tokens(&i.text))).sum();
    assert_eq!(p.saved_tokens, saved);
    // A pretty-printed JSON file goes minified.
    let cfg = serde_json::to_string_pretty(&serde_json::json!({"servo": {"pin": 13, "min_us": 500, "max_us": 2400, "jitter_filter": [1, 2, 3, 4, 5, 6, 7, 8]}})).unwrap();
    write(d.path(), "cfg/servo-jitter.json", &cfg);
    e.invalidate(Some("cfg/servo-jitter.json"));
    let p = e.plan(&Inputs::new(d.path(), "servo jitter json filter"), &policy(), &Budget::for_window(8192));
    let j = p.items.iter().find(|i| i.source == "cfg/servo-jitter.json").expect("json item");
    assert!(j.raw_tokens > estimate_tokens(&j.text) && p.saved_tokens > 0, "{j:?}");
    assert!(serde_json::from_str::<serde_json::Value>(&j.text).is_ok());
    assert!(p.render().starts_with("Project context"));
    assert!(Pack { items: vec![], ..p }.render().is_empty());
}

/// A generated 2,000-file project: warm plans must be fast.
#[test]
fn plan_is_fast_on_a_big_project() {
    let d = tempfile::tempdir().unwrap();
    gen_big(d.path(), 2000);
    let e = Engine::new();
    let pol = Policy::default();
    let mut inp = Inputs::new(d.path(), "why does the stepper driver overheat in module 7");
    inp.focused = focus("src/m12/file_12.cpp", Some(20));
    let b = Budget::for_window(8192);
    let t = std::time::Instant::now();
    let cold = e.plan(&inp, &pol, &b);
    let cold_ms = t.elapsed().as_millis();
    let t = std::time::Instant::now();
    let warm = e.plan(&inp, &pol, &b);
    let warm_ms = t.elapsed().as_millis();
    e.invalidate(None);
    let t = std::time::Instant::now();
    e.plan(&inp, &pol, &b);
    let restat_ms = t.elapsed().as_millis();
    eprintln!("2000 files: cold {cold_ms} ms, warm {warm_ms} ms, warm + re-stat {restat_ms} ms");
    assert_eq!(cold, warm);
    assert!(warm.total_tokens <= b.available());
    // Debug builds are slow; the release example measures the real number.
    let limit = if cfg!(debug_assertions) { 2000 } else { 150 };
    assert!(warm_ms < limit && restat_ms < limit, "warm {warm_ms} ms, re-stat {restat_ms} ms");
}

pub(crate) fn gen_big(root: &Path, n: usize) {
    let words = ["servo", "stepper", "driver", "sensor", "display", "wifi", "button", "motor", "battery", "led", "uart", "timer"];
    for i in 0..n {
        let w = words[i % words.len()];
        let w2 = words[(i / 7) % words.len()];
        let rel = if i % 5 == 4 { format!("notes/n{}/note_{i}.md", i % 20) } else { format!("src/m{}/file_{i}.cpp", i % 40) };
        let body = if rel.ends_with(".md") {
            format!("# Note {i} about the {w}\n\n- [ ] check the {w2} wiring\n\nSome text about module {} and the {w} {w2}.\n", i % 13)
        } else {
            let mut s = format!("#include \"config.h\"\n// {w} handling for module {}\n", i % 13);
            for f in 0..8 {
                s.push_str(&format!("\nvoid {w}Step{f}(int v) {{\n  int x = v * {f};\n  if (x > 10) {{\n    {w2}Update(x);\n  }}\n}}\n"));
            }
            s
        };
        write(root, &rel, body);
    }
}

// ---------------------------------------------------------------- squeeze

mod squeeze_tests {
    use crate::squeeze::*;
    use crate::SizeClass;
    use mn_privacy::estimate_tokens;

    pub(crate) const PIO_LOG: &str = include_str!("../examples/samples/pio_error.log");
    pub(crate) const PAGE_HTML: &str = include_str!("../examples/samples/page.html");

    fn levels() -> [Level; 3] {
        [Level::Light, Level::Balanced, Level::Aggressive]
    }

    #[test]
    fn whitespace_rules_round_trip() {
        let t = "Hello   \n\n\n\nworld\t\n“quoted” and ‘single’\u{00A0}space\n";
        for l in levels() {
            let s = squeeze(t, ContentKind::Prose, l, None);
            assert_eq!(s.text, "Hello\n\nworld\n\"quoted\" and 'single' space\n");
            assert!(s.lossless && s.elided.is_empty());
            assert_eq!(unsqueeze(&s.text), normalise(t, ContentKind::Prose));
        }
        assert_eq!(squeeze(t, ContentKind::Prose, Level::Off, None).text, t);
    }

    #[test]
    fn run_length_markers_expand_exactly() {
        let t = format!("start\n{}end\n", "WARN: retrying connection to broker\n".repeat(37));
        let s = squeeze(&t, ContentKind::Log, Level::Light, None);
        assert!(s.text.contains("WARN: retrying connection to broker ⟨×37⟩"), "{}", s.text);
        assert!(s.after_tokens * 5 < s.before_tokens);
        assert_eq!(unsqueeze(&s.text), t);
    }

    #[test]
    fn code_semantics_untouched() {
        let c = "int main() {   \n  const char *url = \"http://x.org//path\";   // keep\n\n\n\n  return 0; /* done */\n}\n";
        for l in levels() {
            let s = squeeze(c, ContentKind::Code { lang: "cpp".into() }, l, None);
            assert_eq!(s.text, "int main() {\n  const char *url = \"http://x.org//path\";   // keep\n\n  return 0; /* done */\n}\n");
            assert!(s.legend.is_empty(), "code never gets aliases");
        }
        let py = "def f():\n    s = \"\"\"\n\n\n    keep   \n    \"\"\"\n        \n    return s\n";
        let s = squeeze(py, ContentKind::Code { lang: "python".into() }, Level::Balanced, None);
        assert_eq!(s.text, "def f():\n    s = \"\"\"\n\n\n    keep   \n    \"\"\"\n\n    return s\n", "string literals and indentation are kept");
        let md = "# T\n\n```\nline   \n\n\n\nmore\n```\n\n\n\ntext “q”\n";
        let s = squeeze(md, ContentKind::Markdown, Level::Balanced, None);
        assert_eq!(s.text, "# T\n\n```\nline   \n\n\n\nmore\n```\n\ntext \"q\"\n", "fenced code is left alone");
        let yaml = "a:\n  b: 1\n\n\n  c: 2\n";
        assert_eq!(squeeze(yaml, ContentKind::Code { lang: "yaml".into() }, Level::Light, None).text, yaml);
    }

    #[test]
    fn json_minified_and_valid() {
        let j = "{\n  \"name\": \"lamp bot\",\n  \"pins\": [ 2, 13, 0 ],\n  \"note\": \"a  b\",\n  \"empty\": null\n}";
        let s = squeeze(j, ContentKind::Json, Level::Light, None);
        assert_eq!(s.text, r#"{"name":"lamp bot","pins":[2,13,0],"note":"a  b","empty":null}"#);
        let a: serde_json::Value = serde_json::from_str(j).unwrap();
        let b: serde_json::Value = serde_json::from_str(&s.text).unwrap();
        assert_eq!(a, b, "same value, nulls kept");
        assert!(s.lossless);
        let big = serde_json::json!({"items": (0..500).map(|i| serde_json::json!({"id": i, "name": format!("part {i}")})).collect::<Vec<_>>(), "ok": true}).to_string();
        let s = squeeze(&big, ContentKind::Json, Level::Aggressive, Some(200));
        assert!(s.after_tokens <= 200, "{}", s.after_tokens);
        let v: serde_json::Value = serde_json::from_str(&s.text).expect("still valid JSON");
        assert_eq!(v["ok"], true);
        assert!(s.text.contains("more items"), "{}", s.text);
        assert!(!s.lossless && !s.elided.is_empty());
        assert!(matches!(squeeze("{not json", ContentKind::Json, Level::Light, None).text.as_str(), "{not json"));
    }

    #[test]
    fn log_errors_survive_elision() {
        for cap in [150, 300, 600] {
            let s = squeeze(PIO_LOG, ContentKind::Log, Level::Aggressive, Some(cap));
            assert!(s.after_tokens <= cap, "{cap}: {}", s.after_tokens);
            assert!(!s.text.contains('\x1b'), "ANSI stripped");
            assert!(s.text.contains("src/main.cpp:42:5: error: 'servoWrit' was not declared in this scope"), "{cap}:\n{}", s.text);
            if cap >= 300 {
                assert!(s.text.contains("undefined reference to `ledsBegin()'"), "{cap}:\n{}", s.text);
            }
            assert!(s.text.contains("lines ") && s.text.contains("elided"), "{}", s.text);
            assert!(!s.lossless);
        }
        let s = squeeze(PIO_LOG, ContentKind::Auto, Level::Light, None);
        assert!(s.steps.iter().any(|x| x == "strip ANSI codes"), "{:?}", s.steps);
    }

    #[test]
    fn html_becomes_text() {
        let s = squeeze(PAGE_HTML, ContentKind::Auto, Level::Light, None);
        assert!(!s.text.contains("<div") && !s.text.contains("<script") && !s.text.contains("gtag("), "{}", s.text);
        assert!(s.text.contains("# ESP32Servo library"), "{}", s.text);
        assert!(s.text.contains("[attach()](https://example.org/docs/attach)"), "links keep their URL: {}", s.text);
        assert!(s.text.contains("![wiring diagram](img/wiring.png)"), "{}", s.text);
        assert!(s.after_tokens * 2 < s.before_tokens);
    }

    #[test]
    fn dictionary_aliases_round_trip() {
        let s0 = squeeze(PIO_LOG, ContentKind::Log, Level::Light, None);
        let s = squeeze(PIO_LOG, ContentKind::Log, Level::Balanced, None);
        assert!(!s.legend.is_empty(), "{}", s.text);
        assert!(s.text.starts_with("⟦legend⟧\n§1="));
        assert!(s.after_tokens < s0.after_tokens);
        assert_eq!(unsqueeze(&s.text), normalise(PIO_LOG, ContentKind::Log));
        assert_eq!(unsqueeze(&s0.text), normalise(PIO_LOG, ContentKind::Log));
        // The model may reuse aliases; the user sees them expanded.
        let (a, full) = &s.legend[0];
        assert_eq!(expand_reply(&format!("look at {a}x and {a}9z"), &s.legend), format!("look at {full}x and {a}9z"));
    }

    #[test]
    fn idempotent() {
        let samples = [
            (PIO_LOG, ContentKind::Log),
            (PAGE_HTML, ContentKind::Html),
            ("# T\n\n\n\ntext  \n", ContentKind::Markdown),
            ("{ \"a\" : [1, 2] }", ContentKind::Json),
            ("int x;   \n\n\n\nint y;\n", ContentKind::Code { lang: "c".into() }),
        ];
        for (t, k) in samples {
            for l in levels() {
                let once = squeeze(t, k.clone(), l, None);
                let twice = squeeze(&once.text, k.clone(), l, None);
                assert_eq!(once.text, twice.text, "{k:?} {l:?}");
            }
        }
    }

    #[test]
    fn max_tokens_is_a_hard_cap() {
        let cjk = "伺服电机抖动的原因是电源不稳定。".repeat(400);
        let emoji = "🔧🔩⚙️ servo 🛠️ jitter\n".repeat(300);
        let one_line = "x".repeat(50_000);
        for t in [cjk.as_str(), emoji.as_str(), one_line.as_str(), PIO_LOG] {
            for cap in [1, 5, 20, 64, 300] {
                for l in [Level::Off, Level::Light, Level::Aggressive] {
                    let s = squeeze(t, ContentKind::Auto, l, Some(cap));
                    assert!(estimate_tokens(&s.text) <= cap, "{cap} {l:?}: {}", estimate_tokens(&s.text));
                    assert_eq!(s.after_tokens, estimate_tokens(&s.text));
                }
            }
        }
    }

    #[test]
    fn elision_points_at_the_source_or_the_stash() {
        let code: String = (1..=300).map(|i| format!("int v{i} = {i};\n")).collect();
        let o = Opts { kind: ContentKind::Code { lang: "c".into() }, level: Level::Aggressive, max_tokens: Some(200), source: Some("src/big.c"), keep_terms: &["v150".to_string()], ..Default::default() };
        let s = squeeze_opts(&code, &o);
        assert!(s.text.contains("of src/big.c elided · read_file_lines⟧"), "{}", s.text);
        assert!(s.text.contains("int v150 = 150;"), "keep_terms survive");
        assert!(s.elided.iter().all(|e| e.source.as_deref() == Some("src/big.c") && e.start_line <= e.end_line));
        let kept = s.text.lines().filter(|l| l.starts_with("int ")).count();
        let gone: usize = s.elided.iter().map(|e| e.end_line - e.start_line + 1).sum();
        assert_eq!(kept + gone, 300, "every line is either kept or addressed");
        struct Mem(std::cell::RefCell<Vec<String>>);
        impl SpanStore for Mem {
            fn put(&self, t: &str) -> String {
                self.0.borrow_mut().push(t.to_string());
                "p1".into()
            }
        }
        let m = Mem(Default::default());
        let s = squeeze_opts(PAGE_HTML, &Opts { kind: ContentKind::Html, level: Level::Light, max_tokens: Some(80), store: Some(&m), ..Default::default() });
        assert!(s.text.contains("⟦stash:p1 lines "), "{}", s.text);
        assert!(m.0.borrow()[0].contains("ESP32Servo library"));
    }

    #[test]
    fn looping_detection() {
        let yes = [
            "Sure.\n".to_string() + &"I will now update the servo code to fix the jitter.\n".repeat(5),
            "Answer:\n".to_string() + &"Step one: check power.\nStep two: check the ground wire is shared.\nStep three: add a capacitor.\n".repeat(4),
            "ok ".to_string() + &"the servo jitters because ".repeat(30),
        ];
        for y in &yes {
            assert!(is_looping(y), "{y}");
            let t = trim_loop(y);
            assert!(!is_looping(&t) && t.len() < y.len(), "{t}");
        }
        let no = [
            "The servo jitters because the PWM timer is shared.\nMove the LED to timer 2.\nThen re-flash.\n",
            "| a | b |\n|---|---|\n| 1 | 2 |\n| 1 | 2 |\n",
            "}\n}\n}\n}\n",
            "",
        ];
        for n in no {
            assert!(!is_looping(n), "{n}");
        }
    }

    #[test]
    fn tool_schemas_keep_what_matters() {
        let schema = serde_json::json!({
            "$schema": "http://json-schema.org/draft-07/schema#",
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "path": {"type": "string", "title": "Path", "description": "Project-relative path.\n  Must exist.", "examples": ["src/main.cpp"]},
                "mode": {"type": "string", "enum": ["read", "write"], "default": "read", "description": "What to do. Defaults to read. More words here."},
                "title": {"type": "string"}
            },
            "required": ["path"]
        });
        let (l, d) = squeeze_tool_schema(&schema, "Read a file.\n  Returns its text.", Level::Light);
        assert_eq!(d, "Read a file. Returns its text.");
        assert_eq!(l["properties"]["path"]["description"], "Project-relative path. Must exist.");
        assert!(l.get("$schema").is_some());
        let (b, _) = squeeze_tool_schema(&schema, "x", Level::Balanced);
        assert!(b.get("$schema").is_none() && b.get("additionalProperties").is_none());
        assert!(b["properties"]["path"].get("title").is_none() && b["properties"]["path"].get("examples").is_some());
        let (a, d) = squeeze_tool_schema(&schema, "Read a file from the project. Returns its text.", Level::Aggressive);
        assert_eq!(d, "Read a file from the project.");
        assert_eq!(a["required"], serde_json::json!(["path"]));
        assert_eq!(a["properties"]["mode"]["enum"], serde_json::json!(["read", "write"]));
        assert_eq!(a["properties"]["mode"]["description"], "What to do.");
        assert!(a["properties"]["mode"].get("default").is_none());
        assert_eq!(a["properties"]["title"]["type"], "string", "a parameter called title is kept");
        assert!(estimate_tokens(&a.to_string()) < estimate_tokens(&schema.to_string()));
    }

    #[test]
    fn reply_side() {
        assert_eq!(reply_rules(Level::Off, SizeClass::Tiny), "");
        for l in levels() {
            for c in [SizeClass::Tiny, SizeClass::Small, SizeClass::Medium, SizeClass::Large] {
                let r = reply_rules(l, c);
                assert!(r.contains("⟦") && r.len() < 600, "{l:?} {c:?}");
            }
        }
        assert!(reply_rules(Level::Balanced, SizeClass::Small).contains("path:line"));
        assert!(reply_rules(Level::Aggressive, SizeClass::Tiny).contains("§n"));
        assert!(reply_token_cap(SizeClass::Tiny) < reply_token_cap(SizeClass::Large));
        assert_eq!(expand_reply("a ⟨×3⟩\nb", &[]), "a\na\na\nb");
        assert_eq!(Level::for_class(SizeClass::Tiny), Level::Aggressive);
        assert_eq!(Level::for_class(SizeClass::Large), Level::Off);
        let s = squeeze_system("# Rules\n\n\n\nBe   \nnice.\n", Level::Light);
        assert_eq!(s.text, "# Rules\n\nBe\nnice.\n");
    }
}

/// `cargo test -p mn-context show_packs -- --ignored --nocapture` prints sample packs.
#[test]
#[ignore]
fn show_packs() {
    let d = project();
    let e = Engine::new();
    for (q, f, w) in [("why does the servo jitter", None, 4096), ("make the lid 2mm taller", focus("cad/enclosure.scad", Some(20)), 2048), ("what's left to do", None, 4096), ("explain this", focus("src/main.cpp", Some(60)), 2048)] {
        let mut inp = Inputs::new(d.path(), q);
        inp.focused = f;
        let p = e.plan(&inp, &policy(), &Budget::for_window(w));
        println!("===== {q} @{w}: {} / {} tokens, intent {:?}\n{}", p.total_tokens, p.budget, p.intent, p.render());
        for x in &p.dropped {
            println!("  dropped {} ({})", x.source, x.why);
        }
    }
}
