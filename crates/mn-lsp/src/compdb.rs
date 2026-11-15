//! `compile_commands.json` for Arduino sketches (clangd needs one).
//!
//! `arduino-cli compile --only-compilation-database` writes entries for the
//! copies it makes in its build folder. This rewrites them to point at the
//! sketch's own files, and adds an entry for each `.ino` file compiled as C++
//! with `Arduino.h` included. Function prototypes that the Arduino builder
//! generates are not available to clangd, so a call to a function defined
//! later in an `.ino` file can show a false "undeclared" error.

use serde_json::{json, Value};
use std::path::Path;

fn args_of(e: &Value) -> Vec<String> {
    if let Some(a) = e["arguments"].as_array() {
        return a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect();
    }
    e["command"].as_str().map(|c| c.split_whitespace().map(str::to_string).collect()).unwrap_or_default()
}

/// Drop `-o <file>`, `-c` and the source file itself; keep the flags.
fn flags(args: &[String], file: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut skip = false;
    for a in args.iter().skip(1) {
        if skip {
            skip = false;
            continue;
        }
        if a == "-o" || a == "-MF" || a == "-MT" {
            skip = true;
            continue;
        }
        if a == "-c" || a == file || a.ends_with(&format!("/{}", Path::new(file).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default())) || a == "-MMD" {
            continue;
        }
        out.push(a.clone());
    }
    out
}

/// Rewrite `db` (the arduino-cli database) for `sketch_dir`. `build_dir` is where arduino-cli built.
pub fn rewrite_arduino(db: &Value, sketch_dir: &Path, build_dir: &Path) -> Value {
    let copies = build_dir.join("sketch");
    let mut out = Vec::new();
    let mut ino_flags: Option<(String, String, Vec<String>)> = None;
    for e in db.as_array().into_iter().flatten() {
        let file = e["file"].as_str().unwrap_or("");
        let dir = e["directory"].as_str().unwrap_or("").to_string();
        let args = args_of(e);
        let p = Path::new(file);
        if let Ok(rel) = p.strip_prefix(&copies) {
            let name = rel.to_string_lossy();
            if name.ends_with(".ino.cpp") {
                ino_flags = Some((args.first().cloned().unwrap_or_else(|| "g++".into()), dir.clone(), flags(&args, file)));
                continue;
            }
            let orig = sketch_dir.join(rel);
            let mut a = vec![args.first().cloned().unwrap_or_default()];
            a.extend(flags(&args, file));
            a.extend(["-c".into(), orig.to_string_lossy().into_owned()]);
            out.push(json!({"directory": dir, "file": orig.to_string_lossy(), "arguments": a}));
        } else {
            out.push(e.clone());
        }
    }
    if let Some((cxx, dir, f)) = ino_flags {
        for ino in std::fs::read_dir(sketch_dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "ino")) {
            let mut a = vec![cxx.clone(), "-x".into(), "c++".into(), "-include".into(), "Arduino.h".into()];
            a.extend(f.iter().cloned());
            a.extend(["-c".into(), ino.to_string_lossy().into_owned()]);
            out.push(json!({"directory": dir, "file": ino.to_string_lossy(), "arguments": a}));
        }
    }
    Value::Array(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rewrites_copies_and_adds_ino() {
        let d = tempfile::tempdir().unwrap();
        let sk = d.path().join("blink");
        std::fs::create_dir_all(&sk).unwrap();
        std::fs::write(sk.join("blink.ino"), "void setup(){}\n").unwrap();
        let b = d.path().join("build");
        let db = json!([
            {"directory": b, "file": b.join("sketch/blink.ino.cpp"), "arguments": ["avr-g++", "-c", "-g", "-Os", "-mmcu=atmega328p", "-I/core", b.join("sketch/blink.ino.cpp"), "-o", b.join("sketch/blink.ino.cpp.o")]},
            {"directory": b, "file": b.join("sketch/util.cpp"), "arguments": ["avr-g++", "-c", "-Os", b.join("sketch/util.cpp"), "-o", "x.o"]},
            {"directory": b, "file": "/core/wiring.c", "arguments": ["avr-gcc", "-c", "/core/wiring.c"]}
        ]);
        let out = rewrite_arduino(&db, &sk, &b);
        let arr = out.as_array().unwrap();
        assert_eq!(arr.len(), 3);
        let util = arr.iter().find(|e| e["file"].as_str().unwrap().ends_with("blink/util.cpp")).unwrap();
        assert!(!util["arguments"].to_string().contains("x.o"));
        let ino = arr.iter().find(|e| e["file"].as_str().unwrap().ends_with("blink.ino")).unwrap();
        let a: Vec<&str> = ino["arguments"].as_array().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
        assert_eq!(&a[..5], &["avr-g++", "-x", "c++", "-include", "Arduino.h"]);
        assert!(a.contains(&"-mmcu=atmega328p") && a.contains(&"-I/core") && !a.iter().any(|x| x.ends_with(".o")));
        assert!(arr.iter().any(|e| e["file"] == "/core/wiring.c"));
    }
}
