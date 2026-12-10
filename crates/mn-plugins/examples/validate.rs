//! `cargo run -p mn-plugins --example validate -- <plugin dir>`: print validation errors.
fn main() {
    let Some(dir) = std::env::args().nth(1) else {
        eprintln!("usage: validate <plugin dir>");
        std::process::exit(2);
    };
    let errs = mn_plugins::manifest::validate(std::path::Path::new(&dir));
    if errs.is_empty() {
        println!("valid");
    }
    for e in &errs {
        println!("{}: {}", if e.path.is_empty() { "plugin" } else { &e.path }, e.message);
    }
    std::process::exit(if errs.is_empty() { 0 } else { 1 });
}
