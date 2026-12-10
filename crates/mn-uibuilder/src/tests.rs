use crate::catalog::{self, catalog, TARGETS};
use crate::design::{Design, Node};
use crate::gen::{self, generate};
use crate::ops::{apply, apply_all, design_summary, nearest, ops_schema, parse_ops, validate_for, Op};
use crate::{generate_plan, generate_write, preview_html, starters};
use serde_json::json;
use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;

fn op(v: serde_json::Value) -> Op {
    serde_json::from_value(v).unwrap()
}

/// A design with one of every component (default props), and a handler on every event.
fn kitchen_sink() -> Design {
    let mut d = Design::new("Kitchen sink");
    let mut ops = vec![
        json!({"op": "add_state", "name": "flag", "type": "bool", "default": true}),
        json!({"op": "add_state", "name": "level", "type": "number", "default": 42}),
        json!({"op": "add_state", "name": "word", "type": "string", "default": "hi"}),
        json!({"op": "add_handler", "id": "toggle_flag", "kind": "set_state", "params": {"var": "flag", "op": "toggle"}}),
        json!({"op": "add_handler", "id": "pwm", "kind": "gpio_write", "params": {"pin": 5, "mode": "pwm", "var": "level"}}),
        json!({"op": "add_handler", "id": "read_in", "kind": "gpio_read", "params": {"pin": 4, "mode": "digital", "var": "flag", "pull": "up"}}),
        json!({"op": "add_handler", "id": "tick", "kind": "timer", "params": {"interval_ms": 500, "run": "read_in"}}),
        json!({"op": "add_handler", "id": "mine", "kind": "custom_code", "params": {"code": {"esp32-arduino": "Serial.println(v);\n", "micropython": "print(v)\n"}}}),
        json!({"op": "add_page", "id": "second", "title": "Second"}),
        json!({"op": "add_handler", "id": "go", "kind": "navigate", "params": {"page": "second"}}),
        json!({"op": "add_collection", "name": "items", "fields": [{"name": "name", "type": "text", "required": true, "max": 40}, {"name": "qty", "type": "int", "min": 0}, {"name": "status", "type": "enum", "options": ["todo", "done"]}]}),
        json!({"op": "set_seed", "collection": "items", "records": [{"name": "First", "qty": 2, "status": "todo"}, {"name": "<b>Second</b>", "qty": 5, "status": "done"}]}),
        json!({"op": "set_shell", "slot": "header", "enabled": true}),
        json!({"op": "add_node", "parent": "shell_header", "type": "text", "id": "in_header", "props": {"text": "Header"}}),
    ];
    for c in catalog() {
        if c.id == "page" || c.id == "slot" {
            continue;
        }
        let parent = if c.id == "modal" { "second_root_1" } else { "page_1" };
        let mut props = serde_json::Map::new();
        if c.prop("collection").is_some() {
            props.insert("collection".into(), json!("items"));
        }
        if c.id == "kanban_column" {
            props.insert("field".into(), json!("status"));
        }
        ops.push(json!({"op": "add_node", "parent": parent, "type": c.id, "id": format!("x_{}", c.id), "props": props}));
        if c.container && c.id != "tabs" && c.id != "accordion" {
            ops.push(json!({"op": "add_node", "parent": format!("x_{}", c.id), "type": "text", "id": format!("in_{}", c.id)}));
        }
        for e in &c.events {
            ops.push(json!({"op": "connect", "id": format!("x_{}", c.id), "event": e, "handler": if c.id == "button" { "go" } else { "toggle_flag" }}));
        }
    }
    ops.push(json!({"op": "add_node", "parent": "x_accordion", "type": "text", "id": "acc_a"}));
    ops.push(json!({"op": "add_node", "parent": "x_accordion", "type": "text", "id": "acc_b"}));
    ops.push(json!({"op": "add_node", "parent": "x_tabs", "type": "text", "id": "tab_a"}));
    ops.push(json!({"op": "add_node", "parent": "x_tabs", "type": "button", "id": "tab_b"}));
    ops.push(json!({"op": "connect", "id": "tab_b", "event": "click", "handler": "mine"}));
    ops.push(json!({"op": "bind", "id": "x_gauge", "prop": "value", "var": "level"}));
    ops.push(json!({"op": "bind", "id": "x_slider", "prop": "value", "var": "level"}));
    ops.push(json!({"op": "bind", "id": "x_toggle", "prop": "value", "var": "flag"}));
    ops.push(json!({"op": "bind", "id": "x_log", "prop": "value", "var": "word"}));
    ops.push(json!({"op": "bind", "id": "x_joystick", "prop": "x", "var": "level"}));
    ops.push(json!({"op": "set_style", "id": "x_card", "key": "width", "value": "240px"}));
    ops.push(json!({"op": "set_style", "id": "x_stack", "key": "gap", "value": "lg"}));
    let r = apply_all(d.clone(), parse_ops(json!(ops)).unwrap());
    assert!(r.errors.is_empty(), "{:?}", r.errors);
    d = r.design;
    d
}

/// Element nesting check: every non-void tag is closed in order.
fn balanced(html: &str) -> Result<(), String> {
    const VOID: &[&str] = &["area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "source", "track", "wbr", "path", "circle", "rect", "polyline"];
    let mut stack: Vec<String> = Vec::new();
    let mut rest = html;
    while let Some(i) = rest.find('<') {
        rest = &rest[i..];
        if let Some(r) = rest.strip_prefix("<!--") {
            rest = &r[r.find("-->").ok_or("unclosed comment")? + 3..];
            continue;
        }
        if rest.starts_with("<!") {
            rest = &rest[rest.find('>').ok_or("bad doctype")? + 1..];
            continue;
        }
        let end = rest.find('>').ok_or("unclosed tag")?;
        let tag = &rest[1..end];
        rest = &rest[end + 1..];
        if let Some(name) = tag.strip_prefix('/') {
            let name = name.trim().to_lowercase();
            match stack.pop() {
                Some(open) if open == name => {}
                other => return Err(format!("</{name}> closes {other:?}")),
            }
            continue;
        }
        let name: String = tag.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '.').collect::<String>().to_lowercase();
        if name.is_empty() {
            return Err(format!("odd tag <{tag}>"));
        }
        if tag.ends_with('/') || VOID.contains(&name.as_str()) {
            continue;
        }
        if name == "script" || name == "style" {
            let close = format!("</{name}>");
            rest = &rest[rest.find(&close).ok_or(format!("unclosed {name}"))? + close.len()..];
            continue;
        }
        stack.push(name);
    }
    if stack.is_empty() {
        Ok(())
    } else {
        Err(format!("unclosed: {stack:?}"))
    }
}

/// Attribute names of every tag (outside scripts and comments).
fn attr_names(html: &str) -> Vec<String> {
    let mut names = Vec::new();
    let b = html.as_bytes();
    let mut i = 0;
    while i < b.len() {
        let find = |pat: &[u8], from: usize| b[from..].windows(pat.len()).position(|w| w == pat);
        if b[i..].starts_with(b"<!--") {
            i += find(b"-->", i).map(|e| e + 3).unwrap_or(b.len() - i);
            continue;
        }
        if b[i..].starts_with(b"<script") {
            i += find(b"</script>", i).map(|e| e + 9).unwrap_or(b.len() - i);
            continue;
        }
        if b[i] != b'<' {
            i += 1;
            continue;
        }
        i += 1;
        while i < b.len() && !b[i].is_ascii_whitespace() && b[i] != b'>' {
            i += 1; // tag name
        }
        loop {
            while i < b.len() && (b[i].is_ascii_whitespace() || b[i] == b'/') {
                i += 1;
            }
            if i >= b.len() || b[i] == b'>' {
                i += 1;
                break;
            }
            let start = i;
            while i < b.len() && !b[i].is_ascii_whitespace() && !matches!(b[i], b'=' | b'>' | b'/') {
                i += 1;
            }
            names.push(String::from_utf8_lossy(&b[start..i]).to_lowercase());
            if i < b.len() && b[i] == b'=' {
                i += 1;
                if i < b.len() && (b[i] == b'"' || b[i] == b'\'') {
                    let q = b[i];
                    i += 1;
                    while i < b.len() && b[i] != q {
                        i += 1;
                    }
                    i += 1;
                } else {
                    while i < b.len() && !b[i].is_ascii_whitespace() && b[i] != b'>' {
                        i += 1;
                    }
                }
            }
        }
    }
    names
}

fn no_inline_handlers(html: &str) -> bool {
    let names = attr_names(html);
    assert!(names.contains(&"class".to_string()));
    !names.iter().any(|n| n.starts_with("on"))
}

fn file<'a>(g: &'a gen::GeneratedProject, suffix: &str) -> &'a str {
    &g.files.iter().find(|f| f.path.ends_with(suffix)).unwrap_or_else(|| panic!("no {suffix} in {:?}", g.files.iter().map(|f| &f.path).collect::<Vec<_>>())).text
}

#[test]
fn starters_are_valid_for_their_targets() {
    let all = starters();
    assert_eq!(all.len(), 15);
    for dom in ["website", "webapp", "app", "device"] {
        assert!(all.iter().filter(|s| s.domain == dom).count() >= 2, "{dom}");
    }
    for s in &all {
        let targets: Vec<&str> = if s.domain == "device" { TARGETS.to_vec() } else { vec![s.design.target.as_str()] };
        for t in targets {
            let errs: Vec<_> = validate_for(&s.design, t).into_iter().filter(|p| p.severity == "error").collect();
            assert!(errs.is_empty(), "{} on {t}: {errs:?}", s.id);
        }
        let warns: Vec<_> = validate_for(&s.design, &s.design.target).into_iter().filter(|p| p.severity == "warning").collect();
        assert!(warns.is_empty(), "{}: {warns:?}", s.id);
        assert!(s.design.all_nodes().len() >= 4, "{}", s.id);
        generate(&s.design, &s.design.target, "ui/s.ui.json").unwrap_or_else(|e| panic!("{}: {e}", s.id));
    }
    let robot = all.iter().find(|s| s.id == "robot").unwrap();
    assert!(robot.design.handler("drive").is_some() && robot.design.find("stick").unwrap().events.len() == 2);
}

#[test]
fn every_component_renders_for_every_target_it_claims() {
    let d = kitchen_sink();
    for t in TARGETS {
        let g = generate(&d, t, "ui/sink.ui.json").unwrap_or_else(|e| panic!("{t}: {e}"));
        let again = generate(&d, t, "ui/sink.ui.json").unwrap();
        assert_eq!(g, again, "{t}: output is not deterministic");
        let all: String = g.files.iter().map(|f| f.text.as_str()).collect();
        for f in g.files.iter().filter(|f| !f.path.ends_with(".json") && !f.path.ends_with(".xml") && !f.text.starts_with(gen::BINARY)) {
            assert!(f.text.lines().next().unwrap().contains("generated by Maker's Notebook UI builder from ui/sink.ui.json"), "{t}: {} has no header", f.path);
        }
        for c in catalog().iter().filter(|c| c.id != "page" && c.id != "slot") {
            let id = format!("x_{}", c.id);
            if c.supports(t) {
                assert!(all.contains(&id), "{t}: {} missing", c.id);
            } else {
                assert!(validate_for(&d, t).iter().any(|p| p.at == id && p.message.contains("not available")), "{t}: {} not flagged", c.id);
            }
        }
    }
}

#[test]
fn html_output_is_well_formed_and_escaped() {
    let mut d = kitchen_sink();
    let evil = "<script>alert(1)</script>\" onclick=\"x()";
    for (id, prop) in [("x_button", "label"), ("x_text", "text"), ("x_heading", "text"), ("x_select", "options"), ("x_table", "value"), ("x_image", "alt"), ("x_card", "title")] {
        apply(&mut d, op(json!({"op": "set_prop", "id": id, "prop": prop, "value": evil}))).unwrap();
    }
    apply(&mut d, op(json!({"op": "set_prop", "id": "x_image", "prop": "src", "value": "javascript:alert(1)"}))).unwrap();
    apply(&mut d, op(json!({"op": "add_page", "title": evil}))).unwrap();
    d.name = evil.into();
    for t in ["html", "esp32-arduino", "micropython", "python-fastapi"] {
        let g = generate(&d, t, "ui/evil.ui.json").unwrap();
        let html = g.files.iter().find(|f| f.path.ends_with(".html")).map(|f| f.text.clone()).unwrap_or_else(|| {
            let h = file(&g, "ui_html.h");
            h[h.find("R\"MNUI(").unwrap() + 7..h.rfind(")MNUI\"").unwrap()].to_string()
        });
        balanced(&html).unwrap_or_else(|e| panic!("{t}: {e}"));
        assert!(!html.contains("<script>alert"), "{t}: unescaped script");
        assert!(!html.contains("javascript:alert"), "{t}: javascript: URL kept");
        assert!(no_inline_handlers(&html), "{t}: inline event handler");
        assert!(html.contains("&lt;script&gt;alert(1)&lt;/script&gt;"), "{t}: label not shown escaped");
        // The JSON config cannot end its <script> early.
        let cfg = &html[html.find("id=\"mn-config\">").unwrap()..];
        let cfg = &cfg[..cfg.find("</script>").unwrap()];
        assert!(!cfg.contains("<"), "{t}: '<' in config");
    }
    let p = preview_html(&d, None).unwrap();
    balanced(&p).unwrap();
    assert!(p.contains("id=\"mn-simlog\""));
    // C strings: the name lands in a comment and an escaped literal only.
    let ino = generate(&d, "esp32-arduino", "ui/evil.ui.json").unwrap();
    assert!(!file(&ino, ".ino").contains("\" onclick=\"x()\n"));
}

#[test]
fn ops_reject_mistakes_with_suggestions() {
    let mut d = Design::new("t");
    let e = apply(&mut d, op(json!({"op": "add_node", "parent": "page_1", "type": "buton"}))).unwrap_err();
    assert!(e.contains("did you mean button"), "{e}");
    apply(&mut d, op(json!({"op": "add_node", "parent": "page_1", "type": "button", "id": "b"}))).unwrap();
    let e = apply(&mut d, op(json!({"op": "set_prop", "id": "b", "prop": "lable", "value": "Go"}))).unwrap_err();
    assert!(e.contains("did you mean label"), "{e}");
    let e = apply(&mut d, op(json!({"op": "set_prop", "id": "b", "prop": "variant", "value": "dangerous"}))).unwrap_err();
    assert!(e.contains("danger"), "{e}");
    let e = apply(&mut d, op(json!({"op": "set_style", "id": "b", "key": "gap", "value": "medium"}))).unwrap_err();
    assert!(e.contains("md"), "{e}");
    assert!(apply(&mut d, op(json!({"op": "set_style", "id": "b", "key": "width", "value": "120px"}))).is_ok());
    assert!(apply(&mut d, op(json!({"op": "set_style", "id": "b", "key": "width", "value": "calc(100% - 3px)"}))).is_err());
    assert!(apply(&mut d, op(json!({"op": "add_node", "parent": "b", "type": "text"}))).unwrap_err().contains("cannot hold children"));
    let e = apply(&mut d, op(json!({"op": "connect", "id": "b", "event": "clik", "handler": "x"}))).unwrap_err();
    assert!(e.contains("click"), "{e}");
    let e = parse_ops(json!([{"op": "add_nod", "parent": "page_1", "type": "text"}])).unwrap_err();
    assert!(e.contains("add_node"), "{e}");
    // State and bindings.
    apply(&mut d, op(json!({"op": "add_state", "name": "on", "type": "bool"}))).unwrap();
    assert!(apply(&mut d, op(json!({"op": "add_state", "name": "Bad Name", "type": "bool"}))).is_err());
    apply(&mut d, op(json!({"op": "add_node", "parent": "page_1", "type": "slider", "id": "s"}))).unwrap();
    assert!(apply(&mut d, op(json!({"op": "bind", "id": "s", "prop": "value", "var": "on"}))).unwrap_err().contains("is bool"));
    apply(&mut d, op(json!({"op": "bind", "id": "b", "prop": "disabled", "var": "on"}))).unwrap();
    apply(&mut d, op(json!({"op": "remove_state", "name": "on"}))).unwrap();
    assert!(d.find("b").unwrap().bindings.is_empty());
    // Handlers.
    d.target = "esp32-arduino".into();
    let e = apply(&mut d, op(json!({"op": "add_handler", "kind": "gpio_write", "params": {"pin": 35}}))).unwrap_err();
    assert!(e.contains("input-only"), "{e}");
    d.target = "html".into();
    let e = apply(&mut d, op(json!({"op": "add_handler", "kind": "gpio_rite", "params": {}}))).unwrap_err();
    assert!(e.contains("gpio_write"), "{e}");
    let e = apply(&mut d, op(json!({"op": "add_handler", "kind": "custom_code", "params": {"code": {"esp32-arduino": "system(\"rm -rf /\");"}}}))).unwrap_err();
    assert!(e.contains("system("), "{e}");
    let big = "x".repeat(9000);
    assert!(apply(&mut d, op(json!({"op": "add_handler", "kind": "custom_code", "params": {"code": {"html": big}}}))).is_err());
    // Target support is flagged.
    apply(&mut d, op(json!({"op": "add_node", "parent": "page_1", "type": "file_upload", "id": "up"}))).unwrap();
    assert!(validate_for(&d, "esp32-arduino").iter().any(|p| p.at == "up" && p.severity == "warning"));
    assert!(!validate_for(&d, "html").iter().any(|p| p.at == "up"));
    assert_eq!(nearest("tempreature", ["temperature", "light"]), vec!["temperature"]);
}

#[test]
fn move_duplicate_and_remove() {
    let mut d = Design::new("t");
    for (t, id) in [("stack", "a"), ("text", "t1"), ("text", "t2")] {
        apply(&mut d, op(json!({"op": "add_node", "parent": "page_1", "type": t, "id": id}))).unwrap();
    }
    apply(&mut d, op(json!({"op": "add_node", "parent": "a", "type": "button", "id": "inner"}))).unwrap();
    // Moving down within the same parent uses the index before removal.
    apply(&mut d, op(json!({"op": "move_node", "id": "t1", "parent": "page_1", "index": 3}))).unwrap();
    let ids: Vec<&str> = d.pages[0].root.children.iter().map(|n| n.id.as_str()).collect();
    assert_eq!(ids, ["a", "t2", "t1"]);
    assert!(apply(&mut d, op(json!({"op": "move_node", "id": "a", "parent": "inner"}))).is_err());
    assert!(apply(&mut d, op(json!({"op": "move_node", "id": "a", "parent": "a"}))).unwrap_err().contains("itself"));
    apply(&mut d, op(json!({"op": "duplicate_node", "id": "a"}))).unwrap();
    let copy = &d.pages[0].root.children[1];
    assert_eq!(copy.id, "stack_1");
    assert_eq!(copy.children[0].id, "button_1");
    apply(&mut d, op(json!({"op": "remove_node", "id": "a"}))).unwrap();
    assert!(d.find("inner").is_none());
    assert!(apply(&mut d, op(json!({"op": "remove_node", "id": "page_1"}))).is_err());
    // A failed op leaves the design untouched.
    let before = d.clone();
    assert!(apply(&mut d, op(json!({"op": "add_node", "parent": "page_1", "type": "button", "props": {"label": 5, "variant": "nope"}}))).is_err());
    assert_eq!(d, before);
}

#[test]
fn schema_and_summary_are_compact() {
    let s = ops_schema();
    assert_eq!(s["components"].as_object().unwrap().len(), catalog().len() - 1);
    assert!(s["components"]["slider"]["props"]["max"].as_str().unwrap().contains("100"));
    assert!(s["ops"]["add_node"].is_string());
    for (dom, max) in [("", 24000), ("device", 12000), ("website", 15000), ("webapp", 22000), ("app", 22000)] {
        let len = serde_json::to_string(&crate::ops_schema_for(dom)).unwrap().len();
        eprintln!("ops_schema_for({dom:?}) = {len} bytes");
        assert!(len < max, "schema for {dom:?} is {len} bytes");
    }
    // The example in the schema applies cleanly.
    let r = apply_all(Design::new("x"), parse_ops(s["example"].clone()).unwrap());
    assert!(r.errors.is_empty(), "{:?}", r.errors);
    let sum = design_summary(&starters().into_iter().find(|s| s.id == "esp32-led").unwrap().design);
    assert!(sum.contains("led_switch toggle") && sum.contains("value<-led") && sum.contains("on change->led_out"), "{sum}");
    assert!(sum.lines().count() < 40);
}

#[test]
fn json_round_trip_and_newer_schema_refused() {
    let d = kitchen_sink();
    let back = Design::from_json(&d.to_json()).unwrap();
    assert_eq!(back, d);
    assert!(Design::from_json(r#"{"schema_version": 99, "pages": []}"#).unwrap_err().contains("newer"));
    let n: Node = serde_json::from_str(r#"{"id":"a","type":"text"}"#).unwrap();
    assert_eq!(n.prop("text"), json!("Some text"));
}

#[test]
fn user_code_survives_regeneration() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut d = starters().into_iter().find(|s| s.id == "esp32-led").unwrap().design;
    apply(&mut d, op(json!({"op": "add_handler", "id": "extra", "kind": "custom_code", "params": {}}))).unwrap();
    let written = generate_write(root, "ui/led.ui.json", &d, "esp32-arduino").unwrap();
    assert_eq!(written.len(), 3);
    let ino_path = written.iter().find(|p| p.ends_with(".ino")).unwrap().clone();
    let ino = std::fs::read_to_string(root.join(&ino_path)).unwrap();
    let edited = ino
        .replace("  // <user-code id=setup>\n  // </user-code>", "  // <user-code id=setup>\n  Serial.println(\"mine\");\n  // </user-code>")
        .replace("  // <user-code id=extra>\n  // your code here\n", "  // <user-code id=extra>\n  digitalWrite(13, HIGH);\n");
    assert_ne!(edited, ino);
    std::fs::write(root.join(&ino_path), &edited).unwrap();
    std::fs::write(root.join(ino_path.replace(".ino", "").rsplit_once('/').unwrap().0).join("secrets.h"), "#define WIFI_SSID \"home\"\n#define WIFI_PASS \"x\"\n").unwrap();
    // Change the design and generate again.
    apply(&mut d, op(json!({"op": "set_prop", "id": "led_switch", "prop": "label", "value": "Lamp"}))).unwrap();
    let plan = generate_plan(root, "ui/led.ui.json", &d, "esp32-arduino").unwrap();
    let st: BTreeMap<&str, &str> = plan.files.iter().map(|f| (f.path.rsplit('/').next().unwrap(), f.status.as_str())).collect();
    assert_eq!(st.get("secrets.h"), Some(&"kept"));
    assert_eq!(st.get("ui_html.h"), Some(&"changed"));
    let ino_plan = plan.files.iter().find(|f| f.path.ends_with(".ino")).unwrap();
    assert!(ino_plan.kept_regions.contains(&"setup".to_string()) && ino_plan.kept_regions.contains(&"extra".to_string()));
    crate::write(root, &plan).unwrap();
    let ino2 = std::fs::read_to_string(root.join(&ino_path)).unwrap();
    assert!(ino2.contains("Serial.println(\"mine\");") && ino2.contains("digitalWrite(13, HIGH);"));
    assert!(std::fs::read_to_string(root.join(ino_path.rsplit_once('/').unwrap().0).join("secrets.h")).unwrap().contains("home"));
    assert!(std::fs::read_to_string(root.join(ino_path.rsplit_once('/').unwrap().0).join("ui_html.h")).unwrap().contains("Lamp"));
    // Nothing changes when generated again.
    let again = generate_plan(root, "ui/led.ui.json", &d, "esp32-arduino").unwrap();
    assert!(again.files.iter().all(|f| f.status == "unchanged" || f.status == "kept"), "{:?}", again.files.iter().map(|f| (&f.path, &f.status)).collect::<Vec<_>>());
    // Paths cannot escape the project.
    d.settings.out.insert("html".into(), "../outside".into());
    assert!(generate_plan(root, "ui/led.ui.json", &d, "html").is_err());
}

fn have(cmd: &str, arg: &str) -> bool {
    Command::new(cmd).arg(arg).output().is_ok_and(|o| o.status.success())
}

fn write_project(root: &Path, g: &gen::GeneratedProject) {
    use base64::Engine;
    for f in &g.files {
        let p = root.join(&f.path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        match f.text.strip_prefix(gen::BINARY) {
            Some(b) => std::fs::write(p, base64::engine::general_purpose::STANDARD.decode(b).unwrap()).unwrap(),
            None => std::fs::write(p, &f.text).unwrap(),
        }
    }
}

#[test]
fn python_targets_compile() {
    if !have("python3", "--version") {
        eprintln!("python3 missing: skipped");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let mut designs: Vec<Design> = starters().into_iter().filter(|s| s.domain == "device").map(|s| s.design).collect();
    designs.push(kitchen_sink());
    for (i, d) in designs.iter().enumerate() {
        for t in ["micropython", "python-fastapi"] {
            let mut d = d.clone();
            d.name = format!("d{i}");
            let g = generate(&d, t, "ui/x.ui.json").unwrap();
            write_project(dir.path(), &g);
            for f in g.files.iter().filter(|f| f.path.ends_with(".py")) {
                let out = Command::new("python3").args(["-m", "py_compile"]).arg(dir.path().join(&f.path)).output().unwrap();
                assert!(out.status.success(), "{t} {}: {}", f.path, String::from_utf8_lossy(&out.stderr));
            }
        }
    }
}

/// Compiles the starters with arduino-cli (slow: set MN_UIB_COMPILE=1).
#[test]
fn esp32_starters_compile() {
    if std::env::var("MN_UIB_COMPILE").as_deref() != Ok("1") {
        eprintln!("set MN_UIB_COMPILE=1 to compile the ESP32 output with arduino-cli");
        return;
    }
    let cfg = std::env::var("HOME").map(|h| format!("{h}/.cache/mn-esp32-arduino/arduino-cli.yaml")).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let only = std::env::var("MN_UIB_COMPILE_ONLY").unwrap_or_default();
    let mut designs: Vec<Design> = starters().into_iter().filter(|s| s.domain == "device").map(|s| s.design).collect();
    designs.push(kitchen_sink());
    for d in designs.iter().filter(|d| only.is_empty() || d.slug().contains(&only)) {
        let g = generate(d, "esp32-arduino", "ui/x.ui.json").unwrap();
        write_project(dir.path(), &g);
        let out = Command::new("arduino-cli")
            .args(["--config-file", &cfg, "compile", "--fqbn", "esp32:esp32:esp32"])
            .arg(dir.path().join(&g.out_dir))
            .output()
            .unwrap();
        assert!(out.status.success(), "{}: {}{}", d.name, String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        eprintln!("{}: compiled", d.name);
    }
}

#[test]
fn preview_uses_the_runtime_and_simulates() {
    let d = starters().into_iter().find(|s| s.id == "sensor").unwrap().design;
    let p = preview_html(&d, None).unwrap();
    assert!(p.contains("Maker's Notebook UI runtime"));
    // Exactly one executable inline script, matching the CSP hash.
    let scripts: Vec<&str> = p.split("<script>").skip(1).map(|s| &s[..s.find("</script>").unwrap()]).collect();
    assert_eq!(scripts.len(), 1);
    {
        use base64::Engine;
        use sha2::Digest;
        let h = format!("'sha256-{}'", base64::engine::general_purpose::STANDARD.encode(sha2::Sha256::digest(scripts[0].as_bytes())));
        assert_eq!(h, crate::preview_csp_hash());
    }
    let conf = std::fs::read_to_string(repo_root().join("src-tauri/tauri.conf.json")).unwrap_or_default();
    if !conf.contains(&crate::preview_csp_hash()) {
        eprintln!("note: add {} to script-src in src-tauri/tauri.conf.json for the live preview", crate::preview_csp_hash());
    }
    assert!(p.contains("\"backend\":\"sim\""));
    assert!(p.contains("\"side\":\"device\""));
    let g = generate(&d, "html", "ui/s.ui.json").unwrap();
    assert!(file(&g, "index.html").contains("<script src=\"mn-runtime.js\" defer></script>"));
    let mut remote = d.clone();
    remote.settings.api_base = "http://192.168.4.1/".into();
    let g = generate(&remote, "html", "ui/s.ui.json").unwrap();
    assert!(file(&g, "index.html").contains("\"api_base\":\"http://192.168.4.1\""));
    assert!(catalog::targets().iter().all(|t| catalog::ALL_TARGETS.contains(&t.id)));
}

fn repo_root() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Every generated .svelte / .svelte.js / .js file compiles with the repo's svelte/compiler.
#[test]
fn svelte_output_compiles() {
    let root = repo_root();
    if !root.join("node_modules/svelte/package.json").exists() || !have("node", "--version") {
        eprintln!("node or node_modules/svelte missing: skipped");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let mut designs: Vec<Design> = starters().into_iter().map(|s| s.design).collect();
    designs.push(kitchen_sink());
    let mut remote = designs.iter().find(|d| d.name == "ESP32 LED dashboard").unwrap().clone();
    remote.settings.api_base = "http://192.168.4.1".into();
    remote.name = "remote".into();
    designs.push(remote);
    let mut paths = Vec::new();
    for (i, d) in designs.iter().enumerate() {
        let mut d = d.clone();
        d.name = format!("s{i}");
        for t in ["svelte", "sveltekit"] {
            let g = generate(&d, t, "ui/x.ui.json").unwrap();
            write_project(dir.path(), &g);
            paths.extend(g.files.iter().filter(|f| (f.path.ends_with(".svelte") || f.path.ends_with(".js")) && !f.path.ends_with("config.js") && !f.path.ends_with("mn-elements.js")).map(|f| dir.path().join(&f.path)));
        }
    }
    let out = Command::new("node").current_dir(&root).arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/svelte-check.mjs")).args(&paths).output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{text}");
    assert!(!text.contains("warning"), "{text}");
}

/// LVGL output is valid C against a stand-in header (syntax and declarations only).
#[test]
fn lvgl_output_is_valid_c() {
    let cc = ["cc", "gcc", "clang"].into_iter().find(|c| have(c, "--version"));
    let Some(cc) = cc else {
        eprintln!("no C compiler: skipped");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let mut designs: Vec<Design> = starters().into_iter().filter(|s| s.domain == "device").map(|s| s.design).collect();
    designs.push(kitchen_sink());
    for d in &designs {
        let g = generate(d, "lvgl", "ui/x.ui.json").unwrap();
        write_project(dir.path(), &g);
        let c = dir.path().join(&g.out_dir).join("ui.c");
        let out = Command::new(cc)
            .args(["-fsyntax-only", "-std=c11", "-Wall", "-Wextra", "-Werror", "-Wno-unused-function", "-I"])
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata"))
            .arg(&c)
            .output()
            .unwrap();
        assert!(out.status.success(), "{}: {}", d.name, String::from_utf8_lossy(&out.stderr));
    }
}

fn app_starter(id: &str) -> Design {
    starters().into_iter().find(|s| s.id == id).unwrap().design
}

#[test]
fn routes_collections_and_breakpoints_are_validated() {
    let mut d = app_starter("admin");
    // Routes.
    assert!(apply(&mut d, op(json!({"op": "set_page", "id": "new_product", "path": "products/new"}))).unwrap_err().contains("must look like"));
    assert!(apply(&mut d, op(json!({"op": "set_page", "id": "new_product", "path": "/products/:id"}))).unwrap_err().contains("already uses"));
    assert!(apply(&mut d, op(json!({"op": "set_page", "id": "new_product", "path": "/<script>"}))).is_err());
    // Navigation params must exist on the page and point at variables.
    apply(&mut d, op(json!({"op": "add_state", "name": "pid", "type": "int"}))).unwrap();
    apply(&mut d, op(json!({"op": "add_handler", "id": "open_one", "kind": "navigate", "params": {"page": "edit_product", "params": {"id": "pid"}}}))).unwrap();
    let e = apply(&mut d, op(json!({"op": "add_handler", "kind": "navigate", "params": {"page": "edit_product", "params": {"slug": "pid"}}}))).unwrap_err();
    assert!(e.contains("no :slug"), "{e}");
    let mut probe = d.clone();
    probe.handlers.push(crate::design::Handler { id: "no_param".into(), kind: "navigate".into(), params: [("page".to_string(), json!("edit_product"))].into_iter().collect() });
    assert!(validate_for(&probe, "react").iter().any(|p| p.at == "no_param" && p.message.contains("needs :id")));
    // Collections and fields.
    let e = apply(&mut d, op(json!({"op": "add_field", "collection": "products", "field": {"name": "kind", "type": "enum"}}))).unwrap_err();
    assert!(e.contains("needs options"), "{e}");
    assert!(apply(&mut d, op(json!({"op": "add_field", "collection": "products", "field": {"name": "maker", "type": "ref", "ref": "makers"}}))).unwrap_err().contains("makers"));
    assert!(apply(&mut d, op(json!({"op": "add_field", "collection": "products", "field": {"name": "id", "type": "int"}}))).is_err());
    assert!(apply(&mut d, op(json!({"op": "add_field", "collection": "products", "field": {"name": "weight", "type": "nmber"}}))).unwrap_err().contains("number"));
    let e = apply(&mut d, op(json!({"op": "set_seed", "collection": "products", "records": [{"name": "x", "price": -1}]}))).unwrap_err();
    assert!(e.contains("name") && e.contains("at least 2 characters"), "{e}");
    assert!(apply(&mut d, op(json!({"op": "set_seed", "collection": "products", "records": [{"name": "Glue", "price": 3, "colour": "red"}]}))).unwrap_err().contains("not a field"));
    // Data props must name things that exist.
    apply(&mut d, op(json!({"op": "set_prop", "id": "product_table", "prop": "columns", "value": ["name", "prise"]}))).unwrap();
    assert!(validate_for(&d, "react").iter().any(|p| p.at == "product_table" && p.message.contains("did you mean price")));
    apply(&mut d, op(json!({"op": "set_prop", "id": "product_table", "prop": "columns", "value": ["name"]}))).unwrap();
    apply(&mut d, op(json!({"op": "set_prop", "id": "product_table", "prop": "link_to", "value": "main"}))).unwrap();
    assert!(validate_for(&d, "react").iter().any(|p| p.at == "product_table" && p.message.contains("no :id")));
    // Breakpoints and themes.
    assert!(apply(&mut d, op(json!({"op": "set_responsive", "id": "bar", "bp": "xl", "key": "direction", "value": "row"}))).unwrap_err().contains("breakpoint"));
    assert!(apply(&mut d, op(json!({"op": "set_responsive", "id": "bar", "bp": "sm", "key": "direction", "value": "diagonal"}))).is_err());
    apply(&mut d, op(json!({"op": "set_responsive", "id": "bar", "bp": "sm", "key": "direction", "value": "column"}))).unwrap();
    assert!(apply(&mut d, op(json!({"op": "set_theme", "mode": "dim"}))).is_err());
    assert!(apply(&mut d, op(json!({"op": "set_theme", "hue": 400}))).is_err());
    // App-only things on a microcontroller.
    assert!(validate_for(&d, "esp32-arduino").iter().any(|p| p.severity == "warning" && p.message.contains("collections are not available")));
    assert!(validate_for(&app_starter("auth"), "esp32-arduino").iter().any(|p| p.severity == "error" && p.message.contains("auth_login handlers are not available")));
    // Rust's record rules.
    let c = d.collection("products").unwrap();
    let errs = crate::validate_record(c, &[("name".to_string(), json!("A")), ("price".to_string(), json!("cheap")), ("stock".to_string(), json!(1.5)), ("category".to_string(), json!("Food"))].into_iter().collect());
    let msgs: std::collections::BTreeMap<_, _> = errs.into_iter().collect();
    assert_eq!(msgs["name"], "must be at least 2 characters");
    assert_eq!(msgs["price"], "must be a number");
    assert_eq!(msgs["stock"], "must be a whole number");
    assert_eq!(msgs["category"], "must be one of: Kits, Parts, Tools");
}

#[test]
fn backends_serve_every_collection() {
    let mut d = app_starter("admin");
    apply(&mut d, op(json!({"op": "add_collection", "name": "suppliers", "fields": [{"name": "name", "type": "text", "required": true}, {"name": "email", "type": "email"}]}))).unwrap();
    for b in crate::catalog::BACKENDS {
        let g = crate::generate_pair(&d, "react", Some(b), "ui/a.ui.json").unwrap();
        assert!(g.out_dir.ends_with(&format!("_react_{}", b.replace('-', "_"))));
        let server: String = g.files.iter().filter(|f| f.path.contains("/server/")).map(|f| f.text.as_str()).collect();
        for c in &d.collections {
            let (list, one) = match *b {
                "node-express" => (format!("app.get(\"/api/{}\"", c.name), format!("app.put(\"/api/{}/:id\"", c.name)),
                "python-fastapi" => (format!("@app.get(\"/api/{}\"", c.name), format!("@app.put(\"/api/{}/{{rid}}\")", c.name)),
                _ => (format!("\"/api/{}\"", c.name), format!("\"/api/{}/{{id}}\"", c.name)),
            };
            assert!(server.contains(&list) && server.contains(&one), "{b}: endpoints for {}", c.name);
            for f in &c.fields {
                assert!(server.contains(&format!("\"{}\"", f.name)), "{b}: field {} missing from the schema", f.name);
            }
        }
        assert!(server.contains("must be at least") && server.contains("must be one of: "), "{b}: validation messages");
        assert!(g.files.iter().any(|f| f.path.ends_with("server/seed.json") && f.text.contains("Soldering kit")));
        let web = g.files.iter().find(|f| f.path.ends_with("web/src/ui/api.ts")).unwrap();
        assert!(web.text.contains("export const DATA_MODE = \"rest\" as"));
        assert!(web.text.contains("export interface Supplier") && web.text.contains("export const productsApi"));
        let vite = g.files.iter().find(|f| f.path.ends_with("web/vite.config.ts")).unwrap();
        assert!(vite.text.contains("\"/api\": \"http://127.0.0.1:"));
        assert!(g.files.iter().any(|f| f.path == format!("{}/README.md", g.out_dir)) && g.files.iter().any(|f| f.path == format!("{}/.gitignore", g.out_dir)));
    }
    assert!(crate::generate_pair(&d, "website-static", Some("node-express"), "ui/a.ui.json").unwrap_err().contains("does not pair"));
}

#[test]
fn website_is_multi_page_accessible_and_escaped() {
    let mut d = app_starter("landing");
    let evil = "<script>alert(1)</script>";
    apply(&mut d, op(json!({"op": "set_prop", "id": "hero", "prop": "title", "value": evil}))).unwrap();
    apply(&mut d, op(json!({"op": "set_prop", "id": "nav", "prop": "brand", "value": evil}))).unwrap();
    apply(&mut d, op(json!({"op": "set_prop", "id": "about_text", "prop": "text", "value": format!("## {evil}\n[x](javascript:alert(1))")}))).unwrap();
    apply(&mut d, op(json!({"op": "set_page", "id": "about", "description": evil}))).unwrap();
    d.settings.site_url = "https://example.com".into();
    let g = generate(&d, "website-static", "ui/l.ui.json").unwrap();
    let home = file(&g, "landing_page_website_static/index.html");
    let about = file(&g, "about/index.html");
    for (name, html) in [("home", home), ("about", about)] {
        balanced(html).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(no_inline_handlers(html), "{name}");
        assert!(!html.contains("<script>alert") && !html.contains("href=\"javascript"), "{name}");
        assert!(html.contains("<main id=\"mn-main\"") && html.contains("class=\"mn-skip\"") && html.contains("<header class=\"mn-shell-header\">") && html.contains("<footer class=\"mn-shell-footer\">"), "{name} landmarks");
    }
    assert!(about.contains("href=\"../style.css\"") && about.contains("href=\"../index.html\""));
    assert!(about.contains("<meta name=\"description\" content=\"&lt;script&gt;"));
    assert!(about.contains("<link rel=\"canonical\" href=\"https://example.com/about/\">"));
    assert!(home.contains("aria-current=\"page\""));
    assert!(file(&g, "sitemap.xml").contains("<loc>https://example.com/about/</loc>"));
    // Pages without interactivity load no script.
    let docs = generate(&app_starter("docs"), "website-static", "ui/d.ui.json").unwrap();
    assert!(!file(&docs, "install/index.html").contains("<script src="));
    // Seed rows are rendered into the page for search engines and no-JS readers.
    let pf = generate(&app_starter("portfolio"), "website-static", "ui/p.ui.json").unwrap();
    assert!(file(&pf, "portfolio_website_static/index.html").contains("<h3 class=\"mn-card-title\">CNC pen plotter</h3>"));
}

#[test]
fn new_targets_keep_user_code() {
    let dir = tempfile::tempdir().unwrap();
    let mut d = app_starter("admin");
    apply(&mut d, op(json!({"op": "add_handler", "id": "mine", "kind": "custom_code"}))).unwrap();
    for (target, file_end, marker) in [("react", "src/ui/handlers.ts", "// <user-code id=mine>\n"), ("vue", "src/ui/handlers.ts", "// <user-code id=mine>\n"), ("sveltekit", "src/lib/mnui/ui-handlers.js", "// <user-code id=mine>\n"), ("html", "app.js", "// <user-code id=mine>\n")] {
        generate_write(dir.path(), "ui/a.ui.json", &d, target).unwrap();
        let path = generate(&d, target, "ui/a.ui.json").unwrap().files.into_iter().map(|f| f.path).find(|p| p.ends_with(file_end)).unwrap_or_else(|| panic!("{target}: no {file_end}"));
        let text = std::fs::read_to_string(dir.path().join(&path)).unwrap();
        let i = text.find(marker).unwrap_or_else(|| panic!("{target}: no region")) + marker.len();
        let edited = format!("{}    console.log(\"kept {target}\");\n{}", &text[..i], &text[i..]);
        std::fs::write(dir.path().join(&path), edited).unwrap();
        let mut d2 = d.clone();
        apply(&mut d2, op(json!({"op": "set_prop", "id": "new_button", "prop": "label", "value": "Add"}))).unwrap();
        generate_write(dir.path(), "ui/a.ui.json", &d2, target).unwrap();
        assert!(std::fs::read_to_string(dir.path().join(&path)).unwrap().contains(&format!("console.log(\"kept {target}\");")), "{target}");
    }
    // Backend regions.
    crate::generate_pair_write(dir.path(), "ui/a.ui.json", &d, "react", Some("node-express")).unwrap();
    let g = crate::generate_pair(&d, "react", Some("node-express"), "ui/a.ui.json").unwrap();
    let server = &g.files.iter().find(|f| f.path.ends_with("server/server.js")).unwrap().path;
    let t = std::fs::read_to_string(dir.path().join(server)).unwrap().replace("// <user-code id=routes>\n", "// <user-code id=routes>\napp.get(\"/api/health\", (req, res) => res.json({ ok: true }));\n");
    std::fs::write(dir.path().join(server), t).unwrap();
    crate::generate_pair_write(dir.path(), "ui/a.ui.json", &d, "react", Some("node-express")).unwrap();
    assert!(std::fs::read_to_string(dir.path().join(server)).unwrap().contains("/api/health"));
}

#[test]
fn framework_output_escapes_user_text() {
    let mut d = app_starter("saas");
    let evil = "</script><img src=x onerror=alert(1)>{x}\"'";
    apply(&mut d, op(json!({"op": "add_node", "parent": "page_1", "type": "badge", "id": "evil", "props": {"text": evil}}))).unwrap();
    for t in ["react", "vue", "svelte", "sveltekit"] {
        let g = generate(&d, t, "ui/s.ui.json").unwrap();
        let page: String = g.files.iter().filter(|f| f.path.ends_with(".tsx") || f.path.ends_with(".vue") || f.path.ends_with(".svelte")).map(|f| f.text.as_str()).collect();
        assert!(!page.contains("<img src=x"), "{t}: raw markup from a prop");
    }
}

fn node_ok() -> bool {
    have("node", "--version") && repo_root().join("node_modules/typescript/package.json").exists()
}

/// React (and the tauri-app frontend): tsc --strict against minimal stand-in types.
#[test]
fn react_output_type_checks() {
    if !node_ok() {
        eprintln!("node/typescript missing: skipped");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let mut designs: Vec<(Design, &str, Option<&str>)> = starters().into_iter().filter(|s| s.domain != "device").map(|s| (s.design, "react", None)).collect();
    designs.push((app_starter("admin"), "react", Some("python-fastapi")));
    designs.push((app_starter("inventory"), "tauri-app", None));
    designs.push((kitchen_sink(), "react", None));
    designs.push((app_starter("esp32-led"), "react", None));
    for (n, (d, t, b)) in designs.into_iter().enumerate() {
        let g = crate::generate_pair(&d, t, b, "ui/x.ui.json").unwrap();
        let sub = dir.path().join(format!("p{n}"));
        write_project(&sub, &g);
        let web = sub.join(&g.out_dir).join(if b.is_some() { "web" } else { "" });
        let out = Command::new("node").current_dir(repo_root()).arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/tsc-check.mjs")).arg("react").arg(&web).output().unwrap();
        assert!(out.status.success(), "{} ({t}): {}{}", d.name, String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    }
}

/// Vue: the <script setup> parts and the TS modules with tsc; templates are checked for balanced tags only.
#[test]
fn vue_output_type_checks() {
    if !node_ok() {
        eprintln!("node/typescript missing: skipped");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let mut designs: Vec<Design> = starters().into_iter().filter(|s| s.domain != "device").map(|s| s.design).collect();
    designs.push(kitchen_sink());
    for (n, d) in designs.iter().enumerate() {
        let g = generate(d, "vue", "ui/x.ui.json").unwrap();
        for f in g.files.iter().filter(|f| f.path.ends_with(".vue")) {
            let tpl = &f.text[f.text.find("<template>").unwrap()..];
            balanced(tpl).unwrap_or_else(|e| panic!("{}: {}: {e}", d.name, f.path));
        }
        let sub = dir.path().join(format!("v{n}"));
        write_project(&sub, &g);
        let proj = if sub.join(&g.out_dir).join("web").exists() { sub.join(&g.out_dir).join("web") } else { sub.join(&g.out_dir) };
        let out = Command::new("node").current_dir(repo_root()).arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/tsc-check.mjs")).arg("vue").arg(proj).output().unwrap();
        assert!(out.status.success(), "{}: {}{}", d.name, String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    }
}

/// Express: node --check; FastAPI: py_compile.
#[test]
fn backends_parse() {
    let dir = tempfile::tempdir().unwrap();
    let mut d = app_starter("admin");
    apply(&mut d, op(json!({"op": "add_collection", "name": "notes", "fields": [{"name": "body", "type": "longtext", "required": true}, {"name": "on", "type": "date"}, {"name": "pinned", "type": "bool"}]}))).unwrap();
    for b in ["node-express", "python-fastapi"] {
        let g = crate::generate_pair(&d, "react", Some(b), "ui/x.ui.json").unwrap();
        write_project(dir.path(), &g);
        for f in g.files.iter().filter(|f| f.path.contains("/server/")) {
            let p = dir.path().join(&f.path);
            let out = if f.path.ends_with(".js") && have("node", "--version") {
                Some(Command::new("node").arg("--check").arg(&p).output().unwrap())
            } else if f.path.ends_with(".py") && have("python3", "--version") {
                Some(Command::new("python3").args(["-m", "py_compile"]).arg(&p).output().unwrap())
            } else {
                None
            };
            if let Some(o) = out {
                assert!(o.status.success(), "{b} {}: {}", f.path, String::from_utf8_lossy(&o.stderr));
            }
        }
    }
    let g = generate(&app_starter("admin"), "python-fastapi", "ui/x.ui.json").unwrap();
    write_project(dir.path(), &g);
    let o = Command::new("python3").args(["-m", "py_compile"]).arg(dir.path().join(&g.out_dir).join("app.py")).output().unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
}

/// Axum backend: cargo check --offline against the local registry (slow: MN_UIB_AXUM=1).
#[test]
fn axum_backend_checks() {
    if std::env::var("MN_UIB_AXUM").as_deref() != Ok("1") {
        eprintln!("set MN_UIB_AXUM=1 to cargo check the Axum output");
        return;
    }
    let dir = std::env::var("MN_UIB_AXUM_DIR").map(std::path::PathBuf::from).unwrap_or_else(|_| std::env::temp_dir().join("mn-uib-axum-check"));
    let d = app_starter("admin");
    let g = generate(&d, "rust-axum", "ui/x.ui.json").unwrap();
    write_project(&dir, &g);
    let proj = dir.join(&g.out_dir);
    let out = Command::new("cargo").args(["check", "--offline", "--quiet"]).current_dir(&proj).env("CARGO_TARGET_DIR", dir.join("target")).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
}

/// Tauri app shell: cargo check --offline (very slow: MN_UIB_TAURI=1).
#[test]
fn tauri_shell_checks() {
    if std::env::var("MN_UIB_TAURI").as_deref() != Ok("1") {
        eprintln!("set MN_UIB_TAURI=1 to cargo check the Tauri output");
        return;
    }
    let dir = std::env::var("MN_UIB_AXUM_DIR").map(std::path::PathBuf::from).unwrap_or_else(|_| std::env::temp_dir().join("mn-uib-axum-check"));
    let g = generate(&app_starter("inventory"), "tauri-app", "ui/x.ui.json").unwrap();
    write_project(&dir, &g);
    std::fs::create_dir_all(dir.join(&g.out_dir).join("dist")).unwrap();
    std::fs::write(dir.join(&g.out_dir).join("dist/index.html"), "<!doctype html>").unwrap();
    let out = Command::new("cargo").args(["check", "--offline", "--quiet"]).current_dir(dir.join(&g.out_dir).join("src-tauri")).env("CARGO_TARGET_DIR", dir.join("target")).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
}

/// Inside a container the servers must listen on all interfaces (`HOST=0.0.0.0`
/// from the container files); local runs keep 127.0.0.1. FastAPI also takes
/// `DB_PATH` and `PORT` like the other two.
#[test]
fn servers_read_host_port_and_db_path_from_the_environment() {
    let d = app_starter("admin");
    let express = generate(&d, "node-express", "ui/x.ui.json").unwrap();
    let js = file(&express, "server.js");
    assert!(js.contains(r#"const host = process.env.HOST || "127.0.0.1";"#), "{js}");
    assert!(js.contains("app.listen(port, host, "));
    assert!(!js.contains(r#"app.listen(port, "127.0.0.1""#));
    let axum = generate(&d, "rust-axum", "ui/x.ui.json").unwrap();
    let rs = file(&axum, "main.rs");
    assert!(rs.contains(r#"let host = std::env::var("HOST").unwrap_or_else(|_| "127.0.0.1".into());"#), "{rs}");
    assert!(rs.contains(r#"let addr = format!("{host}:{}", std::env::var("PORT")"#));
    let fastapi = generate(&d, "python-fastapi", "ui/x.ui.json").unwrap();
    let py = file(&fastapi, "app.py");
    assert!(py.contains("\nimport os\n"));
    assert!(py.contains(r#"DB_PATH = Path(os.environ.get("DB_PATH") or HERE / "app.db")"#), "{py}");
    assert!(py.contains(r#"uvicorn.run(app, host=os.environ.get("HOST", "127.0.0.1"), port=int(os.environ.get("PORT", "8000")))"#));
    // Still deterministic.
    for t in ["node-express", "rust-axum", "python-fastapi"] {
        assert_eq!(generate(&d, t, "ui/x.ui.json").unwrap(), generate(&d, t, "ui/x.ui.json").unwrap(), "{t}");
    }
}

/// npm 12 and pnpm 11 run dependency install scripts only for listed
/// packages; better-sqlite3 builds its native binding at install time.
#[test]
fn native_modules_may_build_under_npm_12_and_pnpm_11() {
    let d = app_starter("admin");
    let g = generate(&d, "node-express", "ui/x.ui.json").unwrap();
    let pkg: serde_json::Value = serde_json::from_str(file(&g, "package.json")).unwrap();
    assert_eq!(pkg["allowScripts"]["better-sqlite3"], true, "npm 12: package.json allowScripts");
    assert!(pkg["dependencies"]["better-sqlite3"].is_string());
    let ws = g.files.iter().find(|f| f.path == format!("{}/pnpm-workspace.yaml", g.out_dir)).expect("pnpm-workspace.yaml");
    assert!(ws.text.contains("\nallowBuilds:\n  better-sqlite3: true\n"), "{}", ws.text);
    assert!(!ws.text.contains("packages:") && !ws.text.contains("onlyBuiltDependencies"), "pnpm 11 removed onlyBuiltDependencies");
    assert!(ws.write_once, "the user's own pnpm settings survive regeneration");
    let readme = file(&g, "README.md");
    assert!(readme.contains("allowScripts") && readme.contains("allowBuilds") && readme.contains("npm 12"), "{readme}");
    // A pair keeps them next to the server's package.json.
    let p = crate::generate_pair(&d, "react", Some("node-express"), "ui/x.ui.json").unwrap();
    assert!(p.files.iter().any(|f| f.path == format!("{}/server/pnpm-workspace.yaml", p.out_dir)));
    let spkg: serde_json::Value = serde_json::from_str(&p.files.iter().find(|f| f.path.ends_with("/server/package.json")).unwrap().text).unwrap();
    assert_eq!(spkg["allowScripts"]["better-sqlite3"], true);
}

/// Container files (Dockerfile, .dockerignore, compose.yaml, …) are added
/// as write-once files when asked, so the user's pins and edits survive.
#[test]
fn container_files_are_added_write_once_when_asked() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let d = app_starter("admin");
    let plain = crate::generate_pair_plan(root, "ui/a.ui.json", &d, "react", Some("node-express")).unwrap();
    assert!(!plain.files.iter().any(|f| f.path.ends_with("Dockerfile")), "off unless asked");
    let opts = crate::GenOptions { containers: true };
    let with = crate::generate_pair_plan_with(root, "ui/a.ui.json", &d, "react", Some("node-express"), &opts).unwrap();
    let df = with.files.iter().find(|f| f.path == format!("{}/Dockerfile", with.out_dir)).expect("one image for react + express");
    assert_eq!(df.status, "new");
    assert!(df.new.contains("USER 65532:65532") && df.new.contains("HOST=0.0.0.0"), "{}", df.new);
    assert!(with.files.iter().any(|f| f.path == format!("{}/compose.yaml", with.out_dir)));
    assert!(with.files.iter().any(|f| f.path == format!("{}/.dockerignore", with.out_dir)));
    assert!(with.notes.iter().any(|n| n.contains("docker")), "{:?}", with.notes);
    let mut paths: Vec<&str> = with.files.iter().map(|f| f.path.as_str()).collect();
    let sorted = { let mut s = paths.clone(); s.sort(); s };
    assert_eq!(paths, sorted, "files stay sorted");
    paths.dedup();
    assert_eq!(paths.len(), with.files.len(), "no duplicates");
    crate::generate_pair_write_with(root, "ui/a.ui.json", &d, "react", Some("node-express"), &opts).unwrap();
    // The user pins the base image; regenerating keeps it.
    std::fs::write(root.join(&df.path), "FROM cgr.dev/chainguard/static:latest@sha256:0000\n").unwrap();
    let again = crate::generate_pair_plan_with(root, "ui/a.ui.json", &d, "react", Some("node-express"), &opts).unwrap();
    assert_eq!(again.files.iter().find(|f| f.path == df.path).unwrap().status, "kept");
    assert_eq!(again.files.iter().filter(|f| f.status == "new" || f.status == "changed").count(), 0);
    // The same plan twice: deterministic.
    assert_eq!(crate::generate_pair_plan_with(root, "ui/a.ui.json", &d, "react", Some("node-express"), &opts).unwrap(), again);
    // Device firmware has no container.
    let esp = starters().into_iter().find(|s| s.domain == "device").unwrap().design;
    let fw = crate::generate_plan_with(root, "ui/e.ui.json", &esp, "esp32-arduino", &opts).unwrap();
    assert!(!fw.files.iter().any(|f| f.path.ends_with("Dockerfile")));
}
