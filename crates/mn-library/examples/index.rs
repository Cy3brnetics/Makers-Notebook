//! Index every library in a folder and report counts and timing:
//!   cargo run -p mn-library --release --example index -- ~/.local/share/dev.makersnotebook.app/openscad-libraries [query]
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let dir = std::path::PathBuf::from(&args[0]);
    let mut all = Vec::new();
    for e in std::fs::read_dir(&dir).unwrap().flatten().filter(|e| e.path().is_dir()) {
        let t = std::time::Instant::now();
        let parts = mn_library::scad::index_library(&e.path());
        println!("{:28} {:5} parts {:6.0} ms", e.file_name().to_string_lossy(), parts.len(), t.elapsed().as_secs_f64() * 1000.0);
        all.extend(parts);
    }
    if let Some(q) = args.get(1) {
        for p in mn_library::scad::search(&all, q, None, 8) {
            println!("  {}/{}: {}  ({})", p.lib, p.file, p.call, p.doc.chars().take(70).collect::<String>());
        }
    }
}
