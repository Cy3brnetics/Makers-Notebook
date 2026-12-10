use super::*;
use std::cell::{Cell, RefCell};
use std::time::{Duration, SystemTime};

// ---------------------------------------------------------------- helpers

/// Deterministic bag-of-words embedder with a small synonym table.
struct FakeEmbedder {
    id: String,
    dims: usize,
    calls: Cell<usize>,
    texts: RefCell<Vec<String>>,
    fail: Cell<bool>,
}

impl FakeEmbedder {
    fn new(id: &str, dims: usize) -> Self {
        FakeEmbedder { id: id.into(), dims, calls: Cell::new(0), texts: RefCell::new(Vec::new()), fail: Cell::new(false) }
    }
    fn vec(&self, text: &str) -> Vec<f32> {
        let mut v = vec![0.0; self.dims];
        for w in text.split(|c: char| !c.is_alphanumeric()).filter(|w| w.len() > 2) {
            let w = w.to_lowercase();
            let w = w.trim_end_matches('s');
            let canon = match w {
                "engine" | "motor" | "stepper" => "motor",
                "hot" | "warm" | "heat" | "temperature" | "overheat" | "overheating" | "thermal" => "heat",
                "light" | "lamp" | "led" => "led",
                other => other,
            };
            let h = blake3::hash(canon.as_bytes());
            let ix = u32::from_le_bytes(h.as_bytes()[..4].try_into().unwrap()) as usize % self.dims;
            v[ix] += 1.0;
        }
        v
    }
    fn reset(&self) {
        self.calls.set(0);
        self.texts.borrow_mut().clear();
    }
}

impl Embedder for FakeEmbedder {
    fn model_id(&self) -> String {
        self.id.clone()
    }
    fn dims(&self) -> usize {
        self.dims
    }
    fn embed(&self, texts: &[String]) -> std::result::Result<Vec<Vec<f32>>, String> {
        if self.fail.get() {
            return Err("server down".into());
        }
        self.calls.set(self.calls.get() + 1);
        self.texts.borrow_mut().extend(texts.iter().cloned());
        Ok(texts.iter().map(|t| self.vec(t)).collect())
    }
}

fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, text).unwrap();
}

fn setup(files: &[(&str, &str)]) -> (tempfile::TempDir, Index) {
    let d = tempfile::tempdir().unwrap();
    for (rel, text) in files {
        write(d.path(), rel, text);
    }
    let idx = Index::open(&default_index_path(d.path())).unwrap();
    idx.update(d.path(), &Policy::default(), None, UpdateBudget::unlimited()).unwrap();
    (d, idx)
}

fn find<'a>(syms: &'a [Symbol], name: &str) -> &'a Symbol {
    syms.iter().find(|s| s.name == name).unwrap_or_else(|| panic!("no symbol {name} in {:#?}", syms.iter().map(|s| &s.name).collect::<Vec<_>>()))
}

fn has(syms: &[Symbol], name: &str) -> bool {
    syms.iter().any(|s| s.name == name)
}

const CONFIG_H: &str = r#"#ifndef CONFIG_H
#define CONFIG_H
#define LED_PIN 2          // onboard LED
#define BAUD 115200
#define MAX(a, b) ((a) > (b) ? (a) : (b))
#define WIFI_SSID "home"
const int SERVO_PIN = 9;
constexpr uint8_t BUZZER_PIN = 4;
static const char *greeting = "void foo(int x) {";
int ledPin = 13;
enum Pins { MOTOR_A = 5, MOTOR_B = 6 };
enum class Mode { Idle, Run };
/// Move the servo.
void setServo(int angle);
static inline int clampAngle(int a) { return a < 0 ? 0 : a; }
#endif
"#;

const SERVO_CPP: &str = r#"#include "config.h"
#include <Servo.h>

Servo myServo(SERVO_PIN);

// Move the servo to an angle in degrees.
void setServo(int angle) {
  myServo.write(clampAngle(angle));
}

class Motor {
public:
  Motor(int pin);
  void setSpeed(int s);
  static const int MAX_SPEED = 255;
private:
  int pin_;
};

Motor::Motor(int pin) : pin_(pin) {}

void Motor::setSpeed(int s) {
  analogWrite(pin_, s); // setServo(s) in a comment
  const char *msg = "setServo(";
}

namespace util {
int add(int a, int b) { return a + b; }
}

typedef struct {
  int x;
} Point;

ISR(TIMER1_COMPA_vect) {
  setServo(90);
}
"#;

const MAIN_INO: &str = r#"#include "config.h"
void setup() {
  pinMode(LED_PIN, OUTPUT);
  setServo(0);
}

void loop() {
  setServo(90);
  delay(1000);
  int setServoCount = 0;
}
"#;

fn firmware() -> (tempfile::TempDir, Index) {
    setup(&[("src/config.h", CONFIG_H), ("src/servo.cpp", SERVO_CPP), ("src/main.ino", MAIN_INO)])
}

// ---------------------------------------------------------------- lexer

#[test]
fn strip_keeps_offsets_and_blanks_comments_and_strings() {
    let src = "int a; // c\nchar *s = \"x // y\"; /* multi\nline */ int b;\n";
    let out = lex::strip(src, lex::Family::CLike);
    assert_eq!(out.len(), src.len());
    assert_eq!(out.matches('\n').count(), src.matches('\n').count());
    assert!(!out.contains("// c") && !out.contains("multi") && out.contains("int b;"));
    assert!(out.contains("\"      \""), "string interior blanked, quotes kept: {out:?}");
    let py = lex::strip("x = '#no' # yes\ns = \"\"\"doc\n# inside\"\"\"\n", lex::Family::Hash);
    assert!(!py.contains("yes") && !py.contains("inside") && py.starts_with("x = '"));
    let rs = lex::strip("fn f<'a>(x: &'a str) { let c = '}'; let s = r#\"}\"#; }", lex::Family::Rust);
    assert_eq!(rs.matches('}').count(), 1, "{rs}");
    assert_eq!(lex::split_ident("setServo"), ["set", "servo"]);
    assert_eq!(lex::split_ident("LED_PIN"), ["led", "pin"]);
    assert_eq!(lex::split_ident("HTTPServer2"), ["http", "server2"]);
    assert_eq!(lex::edit_distance("setsrvo", "setservo", 2), 1);
}

// ---------------------------------------------------------------- extraction

#[test]
fn c_header_macros_pins_prototypes() {
    let (_d, idx) = firmware();
    let o = idx.outline("src/config.h").unwrap();
    let led = find(&o, "LED_PIN");
    assert_eq!((led.kind, led.value.as_deref(), led.line), (SymKind::Pin, Some("2"), 3));
    assert_eq!(led.signature, "#define LED_PIN 2");
    assert_eq!(find(&o, "BAUD").kind, SymKind::Const);
    let max = find(&o, "MAX");
    assert_eq!(max.kind, SymKind::Macro);
    assert!(max.signature.contains("MAX(a, b)"));
    assert_eq!(find(&o, "WIFI_SSID").value.as_deref(), Some("\"home\""));
    assert_eq!(find(&o, "SERVO_PIN").kind, SymKind::Pin);
    assert_eq!(find(&o, "SERVO_PIN").value.as_deref(), Some("9"));
    assert_eq!(find(&o, "BUZZER_PIN").kind, SymKind::Pin);
    assert_eq!(find(&o, "ledPin").kind, SymKind::Pin, "non-const Arduino pin variable");
    assert_eq!(find(&o, "MOTOR_A").kind, SymKind::Pin, "member of enum Pins");
    let idle = find(&o, "Idle");
    assert_eq!((idle.kind, idle.container.as_deref()), (SymKind::Const, Some("Mode")));
    assert_eq!(find(&o, "Mode").kind, SymKind::Enum);
    let proto = find(&o, "setServo");
    assert!(proto.decl_only && proto.kind == SymKind::Function);
    assert_eq!(proto.doc, "Move the servo.");
    let clamp = find(&o, "clampAngle");
    assert!(!clamp.decl_only && clamp.signature.starts_with("static inline int clampAngle(int a)"));
    assert!(!has(&o, "CONFIG_H"), "include guard skipped");
    assert!(!has(&o, "foo"), "string containing `void foo(` is not a function");
    assert_eq!(find(&o, "greeting").kind, SymKind::Const);
}

#[test]
fn cpp_classes_methods_namespaces() {
    let (_d, idx) = firmware();
    let o = idx.outline("src/servo.cpp").unwrap();
    assert_eq!(find(&o, "myServo").kind, SymKind::Var, "object constructed with arguments");
    let def = find(&o, "setServo");
    assert_eq!((def.kind, def.decl_only, def.line, def.end_line), (SymKind::Function, false, 7, 9));
    assert_eq!(def.doc, "Move the servo to an angle in degrees.");
    let motor = o.iter().find(|s| s.name == "Motor" && s.kind == SymKind::Class).unwrap();
    assert_eq!((motor.line, motor.end_line), (11, 18));
    let speeds: Vec<&Symbol> = o.iter().filter(|s| s.name == "setSpeed").collect();
    assert_eq!(speeds.len(), 2);
    assert!(speeds.iter().all(|s| s.kind == SymKind::Method && s.container.as_deref() == Some("Motor")));
    assert!(speeds[0].decl_only && !speeds[1].decl_only);
    assert!(o.iter().any(|s| s.name == "Motor" && s.kind == SymKind::Method && !s.decl_only), "out-of-line constructor");
    let ms = find(&o, "MAX_SPEED");
    assert_eq!((ms.kind, ms.container.as_deref()), (SymKind::Const, Some("Motor")));
    assert!(!has(&o, "pin_"), "plain fields are not indexed");
    assert_eq!(find(&o, "util").kind, SymKind::Module);
    assert_eq!(find(&o, "add").container.as_deref(), Some("util"));
    assert_eq!(find(&o, "Point").kind, SymKind::Struct, "typedef struct {{}} Point");
    assert_eq!(find(&o, "ISR").kind, SymKind::Function);
    assert!(!has(&o, "msg") && !has(&o, "analogWrite"), "function bodies are skipped");
}

#[test]
fn python_extraction() {
    let src = r#"from machine import Pin
import time

LED = Pin(2, Pin.OUT)
BUTTON_PIN = 14
DELAY_MS = 250
name = "def fake("

# Blink helper
def blink(times, delay=DELAY_MS):
    """Blink the LED."""
    for _ in range(times):
        LED.toggle()

class Sensor:
    """A sensor."""
    def __init__(self, pin):
        self.pin = Pin(pin, Pin.IN)

    def read(self):
        return self.pin.value()
"#;
    let (_d, idx) = setup(&[("main.py", src)]);
    let o = idx.outline("main.py").unwrap();
    let led = find(&o, "LED");
    assert_eq!(led.kind, SymKind::Pin);
    assert!(led.value.as_deref().unwrap().starts_with("Pin(2"));
    assert_eq!(find(&o, "BUTTON_PIN").kind, SymKind::Pin);
    assert_eq!(find(&o, "DELAY_MS").kind, SymKind::Const);
    assert_eq!(find(&o, "name").kind, SymKind::Var);
    assert!(!has(&o, "fake"));
    let blink = find(&o, "blink");
    assert_eq!((blink.kind, blink.doc.as_str(), blink.line, blink.end_line), (SymKind::Function, "Blink helper", 10, 13));
    assert_eq!(find(&o, "Sensor").doc, "A sensor.");
    let init = find(&o, "__init__");
    assert_eq!((init.kind, init.container.as_deref()), (SymKind::Method, Some("Sensor")));
    assert_eq!(find(&o, "read").kind, SymKind::Method);
    assert_eq!(find(&o, "pin").container.as_deref(), Some("Sensor.__init__"));
}

#[test]
fn openscad_rust_js_extraction() {
    let scad = "// Box width in mm\nwidth = 40; // [10:100]\nheight = 20; // [5:50]\nmodule box(w = width, h = height) {\n  cube([w, w, h]);\n  inner = 3;\n}\nfunction area(w) = w * w;\n";
    let rs = r#"/// Pin for the LED.
pub const LED_PIN: u8 = 2;
pub struct Robot { speed: u32 }
impl Robot {
    pub fn new() -> Self { Robot { speed: 0 } }
    fn drive(&mut self, s: u32) { let f = "fn fake("; }
}
pub trait Drive {
    fn go(&self);
}
mod net {
    pub fn connect() {}
}
macro_rules! log { () => {} }
fn helper<'a>(x: &'a str) -> &'a str { x }
"#;
    let ts = "export const API_URL = \"http://x\";\nexport function connect(url: string): void {\n  const inner = 1;\n}\nexport class Client {\n  constructor(url) { this.url = url; }\n  async send(msg) {\n    return 1;\n  }\n}\nconst add = (a, b) => a + b;\ninterface Opts { a: number }\nlet s = `function fake() {`;\n";
    let (_d, idx) = setup(&[("cad/box.scad", scad), ("src/lib.rs", rs), ("web/app.ts", ts)]);
    let o = idx.outline("cad/box.scad").unwrap();
    let w = find(&o, "width");
    assert_eq!((w.kind, w.doc.as_str(), w.value.as_deref()), (SymKind::Param, "Box width in mm", Some("40")));
    assert_eq!(find(&o, "height").doc, "[5:50]", "customizer trailing comment");
    let bx = find(&o, "box");
    assert_eq!((bx.kind, bx.end_line), (SymKind::Module, 7));
    assert!(!find(&o, "area").decl_only);
    assert!(!has(&o, "inner"));

    let o = idx.outline("src/lib.rs").unwrap();
    let pin = find(&o, "LED_PIN");
    assert_eq!((pin.kind, pin.doc.as_str()), (SymKind::Pin, "Pin for the LED."));
    assert_eq!(find(&o, "Robot").kind, SymKind::Struct);
    assert_eq!(find(&o, "new").container.as_deref(), Some("Robot"));
    assert_eq!(find(&o, "drive").kind, SymKind::Method);
    let go = find(&o, "go");
    assert!(go.decl_only && go.container.as_deref() == Some("Drive"));
    assert_eq!(find(&o, "connect").container.as_deref(), Some("net"));
    assert_eq!(find(&o, "log").kind, SymKind::Macro);
    assert_eq!(find(&o, "helper").kind, SymKind::Function, "lifetimes are not char literals");
    assert!(!has(&o, "fake"));

    let o = idx.outline("web/app.ts").unwrap();
    assert_eq!(find(&o, "API_URL").kind, SymKind::Const);
    assert_eq!(find(&o, "connect").kind, SymKind::Function);
    assert!(!has(&o, "inner") && !has(&o, "fake"));
    assert_eq!(find(&o, "Client").kind, SymKind::Class);
    let send = find(&o, "send");
    assert_eq!((send.kind, send.container.as_deref()), (SymKind::Method, Some("Client")));
    assert_eq!(find(&o, "add").kind, SymKind::Function);
    assert_eq!(find(&o, "Opts").kind, SymKind::Struct);
}

#[test]
fn markdown_ini_json_kicad_extraction() {
    let md = "---\ntitle: Rover build\ntags: [robot, esp32]\n---\n# Rover\nIntro text.\n## Wiring\nThe motor driver uses #l298n.\n### Power\n- [ ] Order battery\n- [x] Solder headers\n## Software\n```sh\n# not a heading\n```\n";
    let ini = "; PlatformIO\n[platformio]\ndefault_envs = esp32dev\n\n[env:esp32dev]\nboard = esp32dev\nframework = arduino\n";
    let json = "{\n  \"name\": \"rover\",\n  \"deps\": {\"a\": 1}\n}\n";
    let sch = r##"(kicad_sch (lib_symbols (symbol "Device:R" (property "Reference" "R")))
  (symbol (lib_id "Device:R") (at 1 2 0)
    (property "Reference" "R1" (at 0 0 0))
    (property "Value" "22k" (at 0 0 0)))
  (symbol (lib_id "power:GND") (property "Reference" "#PWR01") (property "Value" "GND")))
"##;
    let (_d, idx) = setup(&[("notes/rover.md", md), ("platformio.ini", ini), ("package.json", json), ("hw/main.kicad_sch", sch)]);
    let o = idx.outline("notes/rover.md").unwrap();
    assert_eq!(find(&o, "Rover").container, None);
    assert_eq!(find(&o, "Wiring").container.as_deref(), Some("Rover"));
    let power = find(&o, "Power");
    assert_eq!((power.container.as_deref(), power.line, power.end_line), (Some("Rover > Wiring"), 9, 11));
    let task = find(&o, "Order battery");
    assert_eq!((task.kind, task.value.as_deref(), task.container.as_deref()), (SymKind::Task, Some("open"), Some("Rover > Wiring > Power")));
    assert_eq!(find(&o, "Solder headers").value.as_deref(), Some("done"));
    for t in ["robot", "esp32", "l298n"] {
        assert_eq!(find(&o, t).kind, SymKind::Tag, "{t}");
    }
    assert_eq!(find(&o, "title").value.as_deref(), Some("Rover build"));
    assert!(!has(&o, "not a heading"), "fenced code is not a heading");

    let o = idx.outline("platformio.ini").unwrap();
    assert_eq!(find(&o, "env:esp32dev").kind, SymKind::Module);
    assert_eq!(find(&o, "board").container.as_deref(), Some("env:esp32dev"));
    let envs = idx.symbols("esp32dev", Some(SymKind::Module), 5).unwrap();
    assert_eq!(envs[0].name, "env:esp32dev", "section found by its part");

    let o = idx.outline("package.json").unwrap();
    assert!(has(&o, "name") && has(&o, "deps") && !has(&o, "a"));
    let o = idx.outline("hw/main.kicad_sch").unwrap();
    assert_eq!(o.len(), 1, "{o:?}");
    assert_eq!((o[0].name.as_str(), o[0].kind, o[0].value.as_deref()), ("R1", SymKind::Part, Some("22k")));
}

// ---------------------------------------------------------------- queries

#[test]
fn definitions_references_and_ranking() {
    let (_d, idx) = firmware();
    let defs = idx.definition("setServo").unwrap();
    assert_eq!(defs.len(), 1, "definition wins over the prototype");
    assert_eq!((defs[0].file.as_str(), defs[0].line), ("src/servo.cpp", 7));
    let m = idx.definition("Motor::setSpeed").unwrap();
    assert_eq!((m.len(), m[0].line), (1, 22));
    assert!(idx.definition("nothingLikeThis").unwrap().is_empty());

    let refs = idx.references("setServo", 50).unwrap();
    let locs: Vec<(String, u32)> = refs.iter().map(|r| (r.file.clone(), r.line)).collect();
    assert!(locs.contains(&("src/main.ino".into(), 4)) && locs.contains(&("src/main.ino".into(), 8)));
    assert!(locs.contains(&("src/servo.cpp".into(), 36)), "{locs:?}");
    assert_eq!(refs.len(), 3, "comment, string, setServoCount and definitions excluded: {locs:?}");
    let ctx: Vec<_> = refs.iter().map(|r| r.container.clone().unwrap_or_default()).collect();
    assert_eq!(ctx, ["setup", "loop", "ISR"]);
    assert_eq!(refs[0].text, "setServo(0);");

    let s = idx.symbols("setservo", None, 5).unwrap();
    assert_eq!(s[0].name, "setServo");
    assert!(!s[0].decl_only, "definition ranks above the prototype");
    assert_eq!(idx.symbols("set_servo", None, 1).unwrap()[0].name, "setServo");
    assert_eq!(idx.symbols("setSrvo", None, 1).unwrap()[0].name, "setServo", "fuzzy");
    let pins = idx.symbols("servo", Some(SymKind::Pin), 5).unwrap();
    assert_eq!(pins.len(), 1);
    assert_eq!(pins[0].name, "SERVO_PIN");
    let speed = idx.symbols("speed", None, 10).unwrap();
    assert_eq!(speed[0].name, "setSpeed", "part match");
}

#[test]
fn answers_for_small_models() {
    let (_d, idx) = firmware();
    let a = idx.answer_symbol_query("Where is setServo defined?").unwrap();
    assert!(a.contains("src/servo.cpp:7") && a.contains("void setServo(int angle)"), "{a}");
    let a = idx.answer_symbol_query("which pin is the LED on?").unwrap();
    assert!(a.starts_with("LED_PIN = 2 (src/config.h:3"), "{a}");
    let a = idx.answer_symbol_query("what pin is the buzzer").unwrap();
    assert!(a.contains("BUZZER_PIN = 4"), "{a}");
    let a = idx.answer_symbol_query("what calls setServo?").unwrap();
    assert!(a.contains("setup (src/main.ino:4)") && a.contains("loop (src/main.ino:8)") && a.contains("ISR"), "{a}");
    let a = idx.answer_symbol_query("what does clampAngle take?").unwrap();
    assert!(a.contains("int clampAngle(int a)") && a.contains("src/config.h:15"), "{a}");
    let a = idx.answer_symbol_query("where is `setSrvo` defined").unwrap();
    assert!(a.contains("Closest: `setServo`"), "{a}");
    assert!(idx.answer_symbol_query("tell me a joke").is_none());
    assert!(a.len() < 200);
}

// ---------------------------------------------------------------- incremental

#[test]
fn incremental_update_edit_touch_delete_rename() {
    let d = tempfile::tempdir().unwrap();
    let r = d.path();
    write(r, "a.c", "void alpha(void) {}\n");
    write(r, "b.c", "void beta(void) {}\n");
    write(r, "notes/n.md", "# Heading One\nSome text about motors.\n\n# Heading Two\nMore text.\n");
    let idx = Index::open(&default_index_path(r)).unwrap();
    let e = FakeEmbedder::new("fake-a", 64);
    let p = Policy::default();
    let s = idx.update(r, &p, Some(&e), UpdateBudget::unlimited()).unwrap();
    assert_eq!((s.indexed, s.unchanged, s.removed), (3, 0, 0));
    assert!(s.complete && s.pending_embed == 0 && s.embedded > 0);
    let total_embedded = e.texts.borrow().len();
    assert_eq!(idx.stats().unwrap().embedded_chunks, idx.stats().unwrap().chunks);

    e.reset();
    let s = idx.update(r, &p, Some(&e), UpdateBudget::unlimited()).unwrap();
    assert_eq!((s.indexed, s.unchanged, s.rehashed), (0, 3, 0));
    assert_eq!(e.calls.get(), 0, "nothing changed, embedder not called");

    // edit: only the changed chunk is embedded
    write(r, "a.c", "void alpha(void) {}\nvoid alpha2(int x) { }\n");
    let s = idx.update(r, &p, Some(&e), UpdateBudget::unlimited()).unwrap();
    assert_eq!((s.indexed, s.unchanged), (1, 2));
    assert!(e.texts.borrow().iter().all(|t| t.contains("alpha2")), "{:?}", e.texts.borrow());
    assert!(e.texts.borrow().len() < total_embedded);
    assert!(!idx.definition("alpha2").unwrap().is_empty());

    // touch: same content, new mtime → read and hashed, not re-parsed
    e.reset();
    let f = fs::File::options().write(true).open(r.join("b.c")).unwrap();
    f.set_modified(SystemTime::now() + Duration::from_secs(5)).unwrap();
    drop(f);
    let s = idx.update(r, &p, Some(&e), UpdateBudget::unlimited()).unwrap();
    assert_eq!((s.indexed, s.rehashed), (0, 1));
    assert_eq!(e.calls.get(), 0);
    let s = idx.update(r, &p, None, UpdateBudget::unlimited()).unwrap();
    assert_eq!(s.unchanged, 3, "new mtime remembered");

    // delete
    fs::remove_file(r.join("b.c")).unwrap();
    let s = idx.update(r, &p, Some(&e), UpdateBudget::unlimited()).unwrap();
    assert_eq!(s.removed, 1);
    assert!(idx.definition("beta").unwrap().is_empty());
    assert!(idx.outline("b.c").unwrap().is_empty());

    // rename: identical chunks keep their vectors
    e.reset();
    fs::rename(r.join("notes/n.md"), r.join("notes/renamed.md")).unwrap();
    let s = idx.update(r, &p, Some(&e), UpdateBudget::unlimited()).unwrap();
    assert_eq!((s.indexed, s.removed), (1, 1));
    assert_eq!(e.calls.get(), 0, "chunk hashes unchanged, no re-embedding");
    assert_eq!(idx.outline("notes/renamed.md").unwrap().len(), 2);
    let st = idx.stats().unwrap();
    assert_eq!(st.embedded_chunks, st.chunks);
    assert_eq!(st.files, 2);
}

#[test]
fn budgeted_updates_finish_incrementally() {
    let d = tempfile::tempdir().unwrap();
    for i in 0..7 {
        write(d.path(), &format!("f{i}.c"), &format!("int fn{i}(int a) {{ return a; }}\n"));
    }
    let idx = Index::open(&default_index_path(d.path())).unwrap();
    let e = FakeEmbedder::new("fake", 32);
    let budget = UpdateBudget { max_files: 3, max_ms: u64::MAX, max_embed: 2, embed_batch: 1 };
    let s = idx.update(d.path(), &Policy::default(), Some(&e), budget).unwrap();
    assert_eq!((s.indexed, s.pending_files, s.embedded), (3, 4, 2));
    assert!(!s.complete);
    assert_eq!(e.calls.get(), 2, "batch size 1");
    let mut rounds = 1;
    loop {
        let s = idx.update(d.path(), &Policy::default(), Some(&e), budget).unwrap();
        rounds += 1;
        if s.complete {
            break;
        }
        assert!(rounds < 20);
    }
    assert_eq!(idx.stats().unwrap().files, 7);
    assert_eq!(idx.stats().unwrap().embedded_chunks, 7);
}

#[test]
fn embedder_failure_keeps_keyword_index() {
    let (d, idx) = firmware();
    let e = FakeEmbedder::new("fake", 32);
    e.fail.set(true);
    let s = idx.update(d.path(), &Policy::default(), Some(&e), UpdateBudget::unlimited()).unwrap();
    assert_eq!(s.embed_error.as_deref(), Some("server down"));
    assert!(!s.complete && s.pending_embed > 0);
    assert!(!idx.hybrid("servo angle", None, 5, Filter::default()).unwrap().is_empty());
}

// ---------------------------------------------------------------- privacy

#[test]
fn policy_denied_paths_never_indexed_and_purged() {
    let d = tempfile::tempdir().unwrap();
    let r = d.path();
    write(r, "notes/public.md", "# Public\nThe stepper wiring.\n");
    write(r, "private/diary.md", "# Diary\nsecretword stepper\n");
    write(r, "notes/lab.md", "# Lab\nstepper current limit\n");
    write(r, "notes/vault.md", "# Wifi\nsecretword2\n#encrypted\n");
    write(r, "node_modules/x/index.js", "function nodeThing() {}\n");
    write(r, ".maker/cache/other.md", "# Cache\n");
    write(r, "build/out.c", "void built(void) {}\n");
    let idx = Index::open(&default_index_path(r)).unwrap();
    // first with the default policy: private is indexed
    idx.update(r, &Policy::default(), None, UpdateBudget::unlimited()).unwrap();
    assert!(!idx.outline("private/diary.md").unwrap().is_empty());
    assert!(idx.outline("notes/vault.md").unwrap().is_empty(), "#encrypted never indexed");
    assert!(idx.keyword("secretword2", 5, Filter::default()).unwrap().is_empty());
    assert!(idx.symbols("nodeThing", None, 5).unwrap().is_empty() && idx.symbols("built", None, 5).unwrap().is_empty());
    assert!(idx.outline(".maker/cache/other.md").unwrap().is_empty());

    let policy = Policy::from_boundary(&mn_privacy::Boundary { allow: vec!["**".into()], deny: vec!["private/**".into()] })
        .unwrap()
        .with_local_only(&["notes/lab.md".into()])
        .unwrap();
    let s = idx.update(r, &policy, None, UpdateBudget::unlimited()).unwrap();
    assert_eq!((s.denied, s.removed), (1, 1));
    assert!(idx.outline("private/diary.md").unwrap().is_empty());
    assert!(idx.keyword("secretword", 5, Filter::default()).unwrap().is_empty());
    assert!(idx.references("secretword", 5).unwrap().is_empty());

    // local-only flag flips without a content change
    let hits = idx.keyword("stepper", 10, Filter::default()).unwrap();
    assert_eq!(hits.len(), 2);
    assert!(hits.iter().any(|h| h.file == "notes/lab.md" && h.local_only));
    assert!(hits.iter().any(|h| h.file == "notes/public.md" && !h.local_only));
    let cloud = Filter { exclude_local_only: true, ..Filter::default() };
    let hits = idx.hybrid("stepper", None, 10, cloud).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].file, "notes/public.md");
    assert!(idx.outline("notes/lab.md").unwrap()[0].local_only);

    // update_file honours the policy too
    write(r, "private/new.md", "# New\n");
    idx.update_file(r, "private/new.md", &policy, None).unwrap();
    assert!(idx.outline("private/new.md").unwrap().is_empty());
    write(r, "notes/fresh.md", "# Fresh idea\n");
    idx.update_file(r, "notes/fresh.md", &policy, None).unwrap();
    assert_eq!(idx.outline("notes/fresh.md").unwrap().len(), 1);
    fs::remove_file(r.join("notes/fresh.md")).unwrap();
    idx.update_file(r, "notes/fresh.md", &policy, None).unwrap();
    assert!(idx.outline("notes/fresh.md").unwrap().is_empty());
    assert!(idx.update_file(r, "../escape.md", &policy, None).is_ok());
}

// ---------------------------------------------------------------- search

#[test]
fn hybrid_beats_keyword_only_on_synonyms() {
    let files = [
        ("notes/printer.md", "# Printer bed\nBed temperature is 60C for PLA. Clean the glass.\n"),
        ("notes/stepper.md", "# Drive notes\nThe stepper runs very warm under load; lower the driver current.\n"),
        ("notes/garden.md", "# Garden\nWater the tomatoes every morning.\n"),
        ("notes/radio.md", "# Radio\nThe antenna needs a balun.\n"),
    ];
    let (d, idx) = setup(&files);
    let e = FakeEmbedder::new("fake", 128);
    idx.update(d.path(), &Policy::default(), Some(&e), UpdateBudget::unlimited()).unwrap();

    // no literal overlap at all
    let q = "engine overheating";
    assert!(idx.keyword(q, 5, Filter::default()).unwrap().is_empty());
    let qv = e.vec(q);
    let h = idx.hybrid(q, Some(&qv), 5, Filter::default()).unwrap();
    assert_eq!(h[0].file, "notes/stepper.md");
    assert_eq!(h[0].title, "Drive notes");

    // keyword-only finds the wrong note; hybrid surfaces the right one
    let q = "motor temperature";
    let kw = idx.hybrid(q, None, 5, Filter::default()).unwrap();
    assert_eq!(kw[0].file, "notes/printer.md");
    assert!(!kw.iter().any(|x| x.file == "notes/stepper.md"));
    let h = idx.hybrid(q, Some(&e.vec(q)), 2, Filter::default()).unwrap();
    assert!(h.iter().any(|x| x.file == "notes/stepper.md"), "{h:?}");
    let sem = idx.semantic(&e.vec(q), 1, Filter::default()).unwrap();
    assert_eq!(sem[0].file, "notes/stepper.md");
    assert!(sem[0].score > 0.2 && sem[0].score <= 1.0001, "{}", sem[0].score);

    // filters
    let f = Filter { path_prefix: Some("notes/garden".into()), ..Filter::default() };
    let h = idx.hybrid(q, Some(&e.vec(q)), 5, f).unwrap();
    assert!(h.iter().all(|x| x.file == "notes/garden.md"));
    let f = Filter { langs: vec!["c".into()], ..Filter::default() };
    assert!(idx.hybrid(q, Some(&e.vec(q)), 5, f).unwrap().is_empty());
}

#[test]
fn code_identifier_parts_are_searchable() {
    let (_d, idx) = firmware();
    let h = idx.keyword("servo", 5, Filter::default()).unwrap();
    assert!(h.iter().any(|x| x.title == "setServo"), "{h:?}");
    let h = idx.keyword("speed", 5, Filter::default()).unwrap();
    assert!(h.iter().any(|x| x.title.contains("Motor")), "{h:?}");
}

#[test]
fn long_markdown_sections_are_split_with_overlap() {
    let para = "Lorem ipsum dolor sit amet consectetur. ".repeat(6); // ~240 chars
    let mut md = String::from("# Intro\nshort\n## Long section\n");
    for i in 0..12 {
        md.push_str(&format!("{para} para{i}\n\n"));
    }
    let syms = extract::extract(Lang::Markdown, &md);
    let chunks = chunk::chunk(Lang::Markdown, "n.md", &md, &syms);
    let long: Vec<_> = chunks.iter().filter(|c| c.title == "Intro > Long section").collect();
    assert!(long.len() >= 3, "{}", long.len());
    assert!(long.iter().all(|c| c.text.len() <= chunk::MAX_CHARS + 300));
    assert!(long[0].end_line >= long[1].start_line, "small overlap between pieces");
    assert!(long.last().unwrap().text.contains("para11"));
    assert_eq!(chunks[0].title, "Intro");
}

#[test]
fn model_change_guard() {
    let (d, idx) = firmware();
    let a = FakeEmbedder::new("model-a", 64);
    idx.update(d.path(), &Policy::default(), Some(&a), UpdateBudget::unlimited()).unwrap();
    let st = idx.stats().unwrap();
    assert_eq!((st.model_id.as_deref(), st.dims), (Some("model-a"), Some(64)));
    assert!(st.db_bytes > 0 && st.symbols > 10);
    let b = FakeEmbedder::new("model-b", 32);
    assert!(matches!(idx.update(d.path(), &Policy::default(), Some(&b), UpdateBudget::unlimited()), Err(Error::ModelMismatch { .. })));
    assert!(matches!(idx.update_file(d.path(), "src/main.ino", &Policy::default(), Some(&b)), Err(Error::ModelMismatch { .. })));
    assert!(matches!(idx.semantic(&[0.0; 32], 3, Filter::default()), Err(Error::Dims { expected: 64, got: 32 })));
    idx.clear_vectors().unwrap();
    let st = idx.stats().unwrap();
    assert_eq!((st.embedded_chunks, st.model_id), (0, None));
    assert!(idx.semantic(&[0.0; 32], 3, Filter::default()).unwrap().is_empty());
    let s = idx.update(d.path(), &Policy::default(), Some(&b), UpdateBudget::unlimited()).unwrap();
    assert!(s.complete);
    assert_eq!(idx.stats().unwrap().dims, Some(32));
}

#[test]
fn reopen_persists() {
    let (d, idx) = firmware();
    drop(idx);
    let idx = Index::open(&default_index_path(d.path())).unwrap();
    assert_eq!(idx.definition("setServo").unwrap().len(), 1);
    let s = idx.update(d.path(), &Policy::default(), None, UpdateBudget::unlimited()).unwrap();
    assert_eq!(s.unchanged, 3);
}

// ---------------------------------------------------------------- performance

#[test]
fn perf_index_500_files_and_semantic_5k() {
    let d = tempfile::tempdir().unwrap();
    for i in 0..500 {
        let mut s = format!("#include \"common.h\"\n#define PIN_{i} {}\n", i % 40);
        for j in 0..8 {
            s.push_str(&format!("// helper {j}\nint func_{i}_{j}(int a, int b) {{\n  int c = a + b;\n  return c * {j};\n}}\n\n"));
        }
        write(d.path(), &format!("src/m{}/file{i}.cpp", i % 10), &s);
    }
    let idx = Index::open(&default_index_path(d.path())).unwrap();
    let t = Instant::now();
    let s = idx.update(d.path(), &Policy::default(), None, UpdateBudget::unlimited()).unwrap();
    let index_ms = t.elapsed().as_millis();
    assert_eq!(s.indexed, 500);
    assert!(index_ms < 60_000, "indexing 500 files took {index_ms} ms");
    let t = Instant::now();
    let s = idx.update(d.path(), &Policy::default(), None, UpdateBudget::unlimited()).unwrap();
    let noop_ms = t.elapsed().as_millis();
    assert_eq!(s.unchanged, 500);
    let t = Instant::now();
    assert_eq!(idx.definition("func_250_3").unwrap().len(), 1);
    assert!(!idx.symbols("func_250", None, 10).unwrap().is_empty());
    let lookup_ms = t.elapsed().as_millis();

    // 5k vectors of 384 dims, inserted directly
    let dims = 384;
    let mut seed = 0x1234_5678u64;
    let mut rnd = || {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((seed >> 33) as f32 / (1u64 << 31) as f32) - 0.5
    };
    {
        let tx = idx.conn.unchecked_transaction().unwrap();
        idx.conn.execute_batch("INSERT OR REPLACE INTO meta VALUES ('model_id','perf'),('dims','384');").unwrap();
        let fid: i64 = idx.conn.query_row("SELECT id FROM files LIMIT 1", [], |r| r.get(0)).unwrap();
        for i in 0..5000 {
            let h = format!("perf{i}");
            idx.conn.execute("INSERT INTO chunks(file_id,start_line,end_line,title,text,hash) VALUES (?1,1,1,'t','x',?2)", params![fid, h]).unwrap();
            let mut v: Vec<f32> = (0..dims).map(|_| rnd()).collect();
            normalise(&mut v);
            idx.conn.execute("INSERT INTO vectors(hash, vec) VALUES (?1, ?2)", params![h, vec_to_blob(&v)]).unwrap();
        }
        idx.bump_gen().unwrap();
        tx.commit().unwrap();
    }
    let q: Vec<f32> = (0..dims).map(|_| rnd()).collect();
    let t = Instant::now();
    let first = idx.semantic(&q, 10, Filter::default()).unwrap();
    let cold_ms = t.elapsed().as_secs_f64() * 1000.0;
    let t = Instant::now();
    let hits = idx.semantic(&q, 10, Filter::default()).unwrap();
    let warm_ms = t.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(hits.len(), 10);
    assert_eq!(first, hits);
    assert!(hits.windows(2).all(|w| w[0].score >= w[1].score));
    let bound = if cfg!(debug_assertions) { 2000.0 } else { 50.0 };
    assert!(warm_ms < bound, "semantic over 5k x 384 took {warm_ms:.1} ms");
    eprintln!(
        "perf: index 500 files {index_ms} ms, no-op update {noop_ms} ms, lookups {lookup_ms} ms, semantic 5k x 384 cold {cold_ms:.1} ms warm {warm_ms:.2} ms ({})",
        if cfg!(debug_assertions) { "debug" } else { "release" }
    );
}

/// `MN_INDEX_SMOKE=/path/to/tree cargo test -p mn-index --release smoke -- --ignored --nocapture`
#[test]
#[ignore]
fn smoke_index_real_tree() {
    let Ok(root) = std::env::var("MN_INDEX_SMOKE") else { return };
    let db = tempfile::tempdir().unwrap();
    let idx = Index::open(&db.path().join("index.db")).unwrap();
    let s = idx.update(Path::new(&root), &Policy::default(), None, UpdateBudget::unlimited()).unwrap();
    eprintln!("{s:?}\n{:?}", idx.stats().unwrap());
    for q in ["main", "setup", "Index", "parse"] {
        let t = Instant::now();
        let d = idx.symbols(q, None, 5).unwrap();
        eprintln!("{q}: {:?} in {:?}", d.iter().map(|s| format!("{} {}:{}", s.name, s.file, s.line)).collect::<Vec<_>>(), t.elapsed());
    }
}
