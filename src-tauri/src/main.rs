// Prevents an extra console window on Windows in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

// Global allocator: mimalloc (speed-optimizations-roadmap.md, Phase 1).
// Faster small allocations and less fragmentation in the long-running
// process (serial streams, search indexing, many short-lived strings).
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

fn main() {
    // git runs this binary as its SSH signing program (gpg.ssh.program) with ssh-keygen's arguments (ADR 0028 §3).
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("-Y") {
        std::process::exit(makers_notebook_lib::ssh_keygen_shim(&args));
    }
    makers_notebook_lib::run()
}
