//! The panic switch: `abort_all` stops a running embedded engine and a
//! running kernel at once. Its own test binary, because aborting is global.

use mn_notebook::{embed, kernel};
use std::time::{Duration, Instant};

#[test]
fn abort_stops_engines_and_kernels_mid_cell() {
    let e = embed::Engine::start(embed::Lang::Js);
    let js = std::thread::spawn(move || e.run("while (true) {}", Duration::from_secs(60)));
    let sh = if mn_notebook::sandbox::bwrap().is_some() {
        let d = tempfile::tempdir().unwrap();
        let mut k = kernel::Kernel::start(kernel::Lang::Bash, d.path(), &["shell".into()]).unwrap();
        Some(std::thread::spawn(move || {
            let _keep = d;
            k.run("sleep 60", Duration::from_secs(60))
        }))
    } else {
        None
    };
    std::thread::sleep(Duration::from_millis(500));
    let t = Instant::now();
    mn_notebook::abort_all();
    assert!(!js.join().unwrap().0, "JS was interrupted");
    if let Some(sh) = sh {
        assert!(sh.join().unwrap().is_err(), "the kernel was killed");
    }
    assert!(t.elapsed() < Duration::from_secs(5), "{:?}", t.elapsed());
}
