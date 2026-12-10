//! Benchmark harness skeleton (`roadmap-detailed.md` §7.1).
//!
//! Runs each L1 hot path many times and prints one JSON document with
//! min / median / p95 / max in microseconds. The figures are *measurements
//! from this machine and build*; no figure from a run may be quoted in docs
//! without citing the run (`prompt.md` §6).
//!
//! With `--check budgets.json` the run also compares each benchmark's p95
//! against the ceiling in that file and exits non-zero when one is exceeded
//! or a budgeted benchmark is missing (CI uses this). Without it nothing is
//! asserted.
//!
//! Usage: `cargo run --release -p mn-bench [-- --iters N] [--check budgets.json] > bench.json`

use serde_json::{json, Value};
use std::hint::black_box;
use std::time::Instant;

fn measure(name: &str, iters: usize, mut f: impl FnMut()) -> Value {
    // Warm up so first-touch costs do not dominate the minimum.
    for _ in 0..(iters / 10).max(3) {
        f();
    }
    let mut us: Vec<f64> = (0..iters)
        .map(|_| {
            let t = Instant::now();
            f();
            t.elapsed().as_secs_f64() * 1e6
        })
        .collect();
    us.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let at = |q: f64| us[((us.len() - 1) as f64 * q).round() as usize];
    json!({ "name": name, "iters": iters, "min_us": us[0], "median_us": at(0.5), "p95_us": at(0.95), "max_us": us[us.len() - 1] })
}

fn main() {
    let iters = std::env::args()
        .skip_while(|a| a != "--iters")
        .nth(1)
        .and_then(|v| v.parse().ok())
        .unwrap_or(200usize);
    let mut results = Vec::new();

    // File engine: profile a 256 KiB C source with mixed content.
    let src: String = (0..4096)
        .map(|i| format!("int value_{i} = analogRead(A0); // sample {i}\n"))
        .collect();
    let bytes = src.into_bytes();
    results.push(measure("file_engine.profile_256k", iters, || {
        black_box(mn_file_engine::profile(black_box(&bytes)));
    }));
    results.push(measure("file_engine.sniff_8k", iters, || {
        black_box(mn_file_engine::sniff(black_box(&bytes[..8192])));
    }));

    // Config: cascade load from a temp project.
    let root = std::env::temp_dir().join(format!("mn-bench-{}", std::process::id()));
    std::fs::create_dir_all(root.join(".maker")).unwrap();
    std::fs::write(
        root.join(".maker/config.json"),
        r#"{"schema_version":1,"project_name":"bench","serial":{"baud":115200}}"#,
    )
    .unwrap();
    results.push(measure("config.load", iters, || {
        black_box(mn_config::load(black_box(&root)).unwrap());
    }));

    // Search: 2,000 small documents, substring query.
    let mut idx = mn_search::SearchIndex::open_in_memory().unwrap();
    for i in 0..2000 {
        idx.put(&format!("n{i}.md"), &format!("note {i} stepper TMC{i} tuning log"), 1, 1).unwrap();
    }
    results.push(measure("search.query_trigram_2k_docs", iters, || {
        black_box(idx.search(black_box("TMC1999"), 20).unwrap());
    }));

    // Event bus: publish with one subscriber.
    let bus = mn_events::EventBus::new(1024);
    let mut rx = bus.subscribe();
    results.push(measure("events.publish_1_subscriber", iters, || {
        bus.publish(mn_events::Topic::FileSave, "bench", json!({"file": "a.md"})).unwrap();
        while rx.try_recv().is_ok() {}
    }));

    // Serial: frame and plot-parse one 4 KiB chunk of plotter lines.
    let chunk: Vec<u8> = (0..400).flat_map(|i| format!("a:{i} b:{}\n", i * 2).into_bytes()).collect();
    results.push(measure("serial.frame_and_parse_4k", iters, || {
        let mut f = mn_serial::LineFramer::new(4096);
        for line in f.push(black_box(&chunk)) {
            black_box(mn_serial::parse_plot_line(&line));
        }
    }));

    let _ = std::fs::remove_dir_all(&root);
    let doc = json!({
        "schema": 1,
        "note": "Measurements from this run only. Not budgets. Cite the run when quoting.",
        "profile": if cfg!(debug_assertions) { "debug" } else { "release" },
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "results": results,
    });
    println!("{}", serde_json::to_string_pretty(&doc).unwrap());

    // `--check budgets.json`: fail when a p95 exceeds its ceiling or a budgeted bench is missing.
    if let Some(path) = std::env::args().skip_while(|a| a != "--check").nth(1) {
        let budgets: Value = serde_json::from_str(&std::fs::read_to_string(&path).expect("budget file")).expect("budget JSON");
        let failures = check(&doc, &budgets);
        for f in &failures {
            eprintln!("BUDGET {f}");
        }
        if !failures.is_empty() {
            std::process::exit(1);
        }
        eprintln!("all {} budgets met", budgets.as_object().map_or(0, |o| o.keys().filter(|k| !k.starts_with('_')).count()));
    }
}

/// Budget violations, as readable lines.
fn check(doc: &Value, budgets: &Value) -> Vec<String> {
    let results = doc["results"].as_array().cloned().unwrap_or_default();
    let mut out = Vec::new();
    for (name, limit) in budgets.as_object().into_iter().flatten().filter(|(k, _)| !k.starts_with('_')) {
        let Some(limit) = limit.as_f64() else { continue };
        match results.iter().find(|r| r["name"] == name.as_str()) {
            None => out.push(format!("{name}: no measurement")),
            Some(r) => {
                let p95 = r["p95_us"].as_f64().unwrap_or(f64::INFINITY);
                if p95 > limit {
                    out.push(format!("{name}: p95 {p95:.1} us > {limit} us"));
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn budget_check() {
        let doc = json!({"results": [{"name": "a", "p95_us": 10.0}, {"name": "b", "p95_us": 99.0}]});
        assert!(check(&doc, &json!({"_note": "x", "a": 20})).is_empty());
        let f = check(&doc, &json!({"a": 5, "b": 100, "c": 1}));
        assert_eq!(f.len(), 2);
        assert!(f[0].contains("a: p95 10.0 us > 5"));
        assert!(f[1].contains("c: no measurement"));
    }
}
