//! Plan context for a real project and print it, with timings.
//!
//! `cargo run --release -p mn-context --example plan -- ROOT "QUERY" [WINDOW] [FOCUS_PATH[:LINE]]`
//! With no ROOT, generates a 2,000-file project in a temp dir and times it.

use mn_context::{Budget, Engine, Focus, Inputs};
use mn_privacy::policy::Policy;
use std::path::PathBuf;
use std::time::Instant;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let tmp = tempfile::tempdir().unwrap();
    let (root, query) = match args.first() {
        Some(r) => (PathBuf::from(r), args.get(1).cloned().unwrap_or_default()),
        None => {
            generate(tmp.path(), 2000);
            (tmp.path().to_path_buf(), "why does the stepper driver overheat in module 7".to_string())
        }
    };
    let window: u32 = args.get(2).and_then(|w| w.parse().ok()).unwrap_or(8192);
    let policy = std::fs::read(root.join(".maker/config.json"))
        .ok()
        .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
        .and_then(|v| Policy::from_ai_config(v.get("ai")).ok())
        .unwrap_or_default();
    let mut inputs = Inputs::new(&root, &query);
    if let Some(f) = args.get(3) {
        let (path, line) = match f.rsplit_once(':') {
            Some((p, l)) if l.parse::<usize>().is_ok() => (p.to_string(), l.parse().ok()),
            _ => (f.clone(), None),
        };
        inputs.focused = Some(Focus { path, cursor_line: line, ..Default::default() });
    } else if args.is_empty() {
        inputs.focused = Some(Focus { path: "src/m12/file_12.cpp".into(), cursor_line: Some(20), ..Default::default() });
    }
    let budget = Budget::for_window(window);
    let engine = Engine::new();
    let t = Instant::now();
    let pack = engine.plan(&inputs, &policy, &budget);
    let cold = t.elapsed();
    let mut warm = Vec::new();
    for _ in 0..5 {
        let t = Instant::now();
        let again = engine.plan(&inputs, &policy, &budget);
        warm.push(t.elapsed());
        assert_eq!(again, pack);
    }
    engine.invalidate(None);
    let t = Instant::now();
    engine.plan(&inputs, &policy, &budget);
    let restat = t.elapsed();
    println!("{}", pack.render());
    println!("---");
    for it in &pack.items {
        println!("{:>5} tok  {:<9} {:<40} {}", it.tokens, format!("{:?}", it.kind), it.source, it.why);
    }
    for d in pack.dropped.iter().take(12) {
        println!("dropped  {:<40} {}", d.source, d.why);
    }
    warm.sort();
    println!(
        "intent {:?}, class {:?}, {} / {} tokens, saved {}; cold {:?}, warm median {:?}, warm + re-stat {:?}",
        pack.intent, pack.class, pack.total_tokens, pack.budget, pack.saved_tokens, cold, warm[2], restat
    );
}

fn generate(root: &std::path::Path, n: usize) {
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
        let p = root.join(&rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, body).unwrap();
    }
}
