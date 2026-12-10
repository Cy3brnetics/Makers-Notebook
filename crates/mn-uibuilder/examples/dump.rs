//! Write every starter for its own target (and the device starters for every
//! device target), plus previews, into a folder:
//! `cargo run -p mn-uibuilder --example dump -- /tmp/uib`
use mn_uibuilder::{catalog, catalog_view, generate, preview_html, starters};

fn main() {
    let dir = std::path::PathBuf::from(std::env::args().nth(1).unwrap_or_else(|| "uib-dump".into()));
    for s in starters() {
        let targets: Vec<&str> = if s.domain == "device" { catalog::TARGETS.to_vec() } else { vec![s.design.target.as_str(), "html"] };
        for t in targets {
            let g = generate(&s.design, t, &format!("ui/{}.ui.json", s.design.slug())).unwrap_or_else(|e| panic!("{} {t}: {e}", s.id));
            for f in &g.files {
                let p = dir.join(&f.path);
                std::fs::create_dir_all(p.parent().unwrap()).unwrap();
                std::fs::write(&p, &f.text).unwrap();
            }
        }
        std::fs::write(dir.join(format!("{}-preview.html", s.id)), preview_html(&s.design, None).unwrap()).unwrap();
        std::fs::write(dir.join(format!("{}.ui.json", s.id)), s.design.to_json()).unwrap();
    }
    std::fs::write(dir.join("catalog.json"), serde_json::to_string(&catalog_view()).unwrap()).unwrap();
    std::fs::write(dir.join("starters.json"), serde_json::to_string(&starters()).unwrap()).unwrap();
    println!("{}", dir.display());
}
