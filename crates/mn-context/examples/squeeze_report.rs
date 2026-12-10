//! Measure squeeze savings on the samples (and on any files given as arguments).
//!
//! `cargo run -p mn-context --example squeeze_report [FILE...]`

use mn_context::squeeze::{normalise, squeeze_opts, unsqueeze, ContentKind, Level, Opts};

fn kind_for(name: &str) -> ContentKind {
    match name.rsplit('.').next().unwrap_or("") {
        "log" => ContentKind::Log,
        "html" | "htm" => ContentKind::Html,
        "md" => ContentKind::Markdown,
        "json" => ContentKind::Json,
        "cpp" | "c" | "h" | "ino" => ContentKind::Code { lang: "cpp".into() },
        "rs" => ContentKind::Code { lang: "rust".into() },
        "py" => ContentKind::Code { lang: "python".into() },
        _ => ContentKind::Auto,
    }
}

fn main() {
    let mut samples: Vec<(String, String)> = vec![
        ("pio_error.log".into(), include_str!("samples/pio_error.log").into()),
        ("page.html".into(), include_str!("samples/page.html").into()),
        ("firmware.cpp".into(), include_str!("samples/firmware.cpp").into()),
    ];
    for a in std::env::args().skip(1) {
        match std::fs::read_to_string(&a) {
            Ok(t) => samples.push((a, t)),
            Err(e) => eprintln!("{a}: {e}"),
        }
    }
    println!("{:<28} {:>7} {:>7} {:>7} {:>7}   {:>18}", "sample", "raw", "light", "balanc", "lossls%", "elided@25% (kept)");
    for (name, text) in &samples {
        let kind = kind_for(name);
        let run = |level, max| squeeze_opts(text, &Opts { kind: kind.clone(), level, max_tokens: max, source: Some(name), ..Default::default() });
        let raw = mn_privacy::estimate_tokens(text);
        let light = run(Level::Light, None);
        let bal = run(Level::Balanced, None);
        assert!(light.lossless && bal.lossless);
        let norm = normalise(text, kind.clone());
        assert!(unsqueeze(&light.text) == norm && unsqueeze(&bal.text) == norm, "{name}: round trip failed");
        let best = light.after_tokens.min(bal.after_tokens);
        let cap = (raw / 4).max(32);
        let el = run(Level::Aggressive, Some(cap));
        println!(
            "{:<28} {:>7} {:>7} {:>7} {:>6.1}%   {:>6} ({} spans)",
            name.rsplit('/').next().unwrap_or(name),
            raw,
            light.after_tokens,
            bal.after_tokens,
            100.0 * (raw - best) as f64 / raw.max(1) as f64,
            el.after_tokens,
            el.elided.len()
        );
        if std::env::var_os("SHOW").is_some() {
            println!("--- {name} balanced steps {:?}\n{}\n--- elided\n{}\n", bal.steps, bal.text, el.text);
        }
    }
}
