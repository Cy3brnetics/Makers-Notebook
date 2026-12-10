//! A live-reload session: one long-running command (`npx tauri dev`) that
//! starts the Vite dev server and a development build of the app pointed at
//! it, so frontend edits appear through hot reload.
//!
//! Two things make it safe to run next to the main window:
//!
//! - `tauri dev` writes its development binary to the same path the running
//!   app was started from (`target/debug/makers-notebook`). That binary loads
//!   its interface from the dev server and shows a blank window without it.
//!   So the binaries on disk are saved to `.maker/cache/upgrade/live-saved/`
//!   before the session and put back when it ends.
//! - The development window gets its own data folder
//!   (`.maker/cache/upgrade/live-profile/`, through `XDG_DATA_HOME`) and is
//!   told to open this project (`MN_LIVE=1`, `MN_BOOT_PROJECT`); it never
//!   rewrites the project's saved layout and never offers self-upgrade.

use crate::boot;
use crate::store::{self, Target, STORE_DIR};
use mn_checks::{Check, Runner, Status};
use std::ffi::OsString;
use std::path::Path;

/// Id of the session in its [`Runner`]: `runner.cancel(LIVE_ID)` stops it.
pub const LIVE_ID: &str = "live-session";
/// Where the binaries on disk are kept during a session.
pub const LIVE_SAVED: &str = "live-saved";
/// Data folder of the development window.
pub const LIVE_PROFILE: &str = "live-profile";
/// A session is stopped by the user, not by a timeout.
const NO_TIMEOUT_SECS: u64 = 30 * 24 * 60 * 60;

/// Environment of the session: `base` plus the development window's data
/// folder and the boot variables that make it a live instance of `root`.
pub fn session_env(base: &[(OsString, OsString)], root: &Path) -> Vec<(OsString, OsString)> {
    let profile = root.join(STORE_DIR).join(LIVE_PROFILE);
    boot::child_env(base, &[("XDG_DATA_HOME", profile.into_os_string()), (boot::ENV_LIVE, "1".into()), (boot::ENV_PROJECT, root.as_os_str().to_os_string())])
}

/// True when a session ended without putting the binaries back (the app was
/// closed or crashed while one ran). Only meaningful while none is running.
pub fn unrestored(root: &Path) -> bool {
    root.join(STORE_DIR).join(LIVE_SAVED).exists()
}

/// Put back the binaries a session replaced. `Ok(false)`: nothing was saved.
pub fn restore(root: &Path, targets: &[Target]) -> Result<bool, String> {
    let saved = root.join(STORE_DIR).join(LIVE_SAVED);
    if !saved.exists() {
        return Ok(false);
    }
    if store::load(&saved).is_some() {
        store::restore(&saved, targets).map_err(|e| format!("cannot put the binaries back from {}: {e}", saved.display()))?;
    }
    let _ = std::fs::remove_dir_all(&saved);
    Ok(true)
}

/// Run a session and block until it ends: because `runner.cancel(LIVE_ID)`
/// stopped it, or because the command ended by itself (the development window
/// was closed, or the build failed). Lines of output and progress go to
/// `on_line`. Returns how it ended, in words. The binaries are back on disk
/// when this returns.
pub fn run(runner: &Runner, root: &Path, targets: &[Target], command: &str, base_env: &[(OsString, OsString)], on_line: &dyn Fn(&str)) -> String {
    let store_dir = root.join(STORE_DIR);
    let session = || -> Result<String, String> {
        on_line("== keeping the binaries on disk, to put them back when the session ends");
        let sources: Vec<_> = targets.iter().map(|t| (t.name.clone(), t.path.clone())).collect();
        store::save(&store_dir.join(LIVE_SAVED), &sources).map_err(|e| format!("cannot save the binaries on disk: {e}"))?;
        std::fs::create_dir_all(store_dir.join(LIVE_PROFILE)).map_err(|e| format!("cannot create the session's data folder: {e}"))?;
        on_line(&format!("== {command}"));
        let check = Check { id: LIVE_ID.into(), label: command.into(), command: command.into(), timeout_secs: Some(NO_TIMEOUT_SECS), ..Check::default() };
        let result = runner
            .run(root, &check, &session_env(base_env, root), &|e| {
                if let mn_checks::Event::Line { line, .. } = e {
                    on_line(line);
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(match (result.status, result.exit_code, result.error) {
            (Status::Cancelled, _, _) => "stopped".to_string(),
            (Status::Passed, _, _) => "ended by itself (the development window was closed)".to_string(),
            (_, _, Some(e)) => format!("could not run: {e}"),
            (_, Some(code), _) => format!("ended with exit code {code}"),
            _ => "ended".to_string(),
        })
    };
    let mut exit = session().unwrap_or_else(|e| e);
    match restore(root, targets) {
        Ok(true) => on_line("== the binaries on disk are back as they were"),
        Ok(false) => {}
        Err(e) => {
            on_line(&format!("== {e}"));
            exit = format!("{exit}; {e}");
        }
    }
    exit
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    fn lab() -> (tempfile::TempDir, PathBuf, Vec<Target>) {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().canonicalize().unwrap();
        std::fs::create_dir_all(root.join("target/debug")).unwrap();
        std::fs::write(root.join("target/debug/app"), b"standalone build").unwrap();
        std::fs::write(root.join("target/debug/bridge"), b"bridge").unwrap();
        let targets = vec![Target { name: "app".into(), path: root.join("target/debug/app") }, Target { name: "bridge".into(), path: root.join("target/debug/bridge") }];
        (d, root, targets)
    }

    /// What `tauri dev` does to the binary, as a shell command.
    const DEV_BUILD: &str = "printf 'dev build' > target/debug/app.new && mv target/debug/app.new target/debug/app";

    #[test]
    fn stopping_a_session_puts_the_binaries_back() {
        let (_d, root, targets) = lab();
        let runner = Arc::new(Runner::new());
        let lines: Arc<Mutex<Vec<String>>> = Arc::default();
        let (r2, root2, t2, l2) = (runner.clone(), root.clone(), targets.clone(), lines.clone());
        let command = format!("{DEV_BUILD}; echo \"live=$MN_LIVE project=$MN_BOOT_PROJECT data=$XDG_DATA_HOME stale=$MN_UPGRADE_HEALTH\"; echo ready; sleep 60");
        let base: Vec<(OsString, OsString)> = vec![("PATH".into(), std::env::var_os("PATH").unwrap()), ("MN_UPGRADE_HEALTH".into(), "/stale".into()), ("XDG_DATA_HOME".into(), "/home/u/.local/share".into())];
        let session = std::thread::spawn(move || run(&r2, &root2, &t2, &command, &base, &|l| l2.lock().unwrap().push(l.to_string())));
        let until = Instant::now() + Duration::from_secs(10);
        while !lines.lock().unwrap().iter().any(|l| l == "ready") {
            assert!(Instant::now() < until, "{:?}", lines.lock().unwrap());
            std::thread::sleep(Duration::from_millis(10));
        }
        // While it runs, the development build is on disk and the standalone one is saved.
        assert_eq!(std::fs::read(root.join("target/debug/app")).unwrap(), b"dev build");
        assert_eq!(std::fs::read(root.join(STORE_DIR).join(LIVE_SAVED).join("app")).unwrap(), b"standalone build");
        assert!(runner.is_running(LIVE_ID));
        let env_line = lines.lock().unwrap().iter().find(|l| l.starts_with("live=")).cloned().unwrap();
        assert_eq!(env_line, format!("live=1 project={} data={} stale=", root.display(), root.join(STORE_DIR).join(LIVE_PROFILE).display()));

        assert!(runner.cancel(LIVE_ID));
        assert_eq!(session.join().unwrap(), "stopped");
        assert_eq!(std::fs::read(root.join("target/debug/app")).unwrap(), b"standalone build");
        assert_eq!(std::fs::read(root.join("target/debug/bridge")).unwrap(), b"bridge");
        assert!(!unrestored(&root));
        assert!(root.join(STORE_DIR).join(LIVE_PROFILE).is_dir(), "the development window's settings are kept for the next session");
        assert!(lines.lock().unwrap().last().unwrap().contains("back as they were"));
        assert!(!runner.cancel(LIVE_ID), "nothing to stop afterwards");
    }

    #[test]
    fn a_session_that_ends_by_itself_puts_the_binaries_back_too() {
        let (_d, root, targets) = lab();
        let runner = Runner::new();
        assert_eq!(run(&runner, &root, &targets, &format!("{DEV_BUILD}; exit 0"), &[], &|_| {}), "ended by itself (the development window was closed)");
        assert_eq!(std::fs::read(root.join("target/debug/app")).unwrap(), b"standalone build");
        assert_eq!(run(&runner, &root, &targets, &format!("{DEV_BUILD}; echo 'Port 1420 is already in use' >&2; exit 1"), &[], &|_| {}), "ended with exit code 1");
        assert_eq!(std::fs::read(root.join("target/debug/app")).unwrap(), b"standalone build");
        assert!(!unrestored(&root));
    }

    #[test]
    fn a_session_cut_short_can_be_restored_later() {
        let (_d, root, targets) = lab();
        assert!(!unrestored(&root));
        assert_eq!(restore(&root, &targets), Ok(false));
        // The app died during a session: the saved copy is there, the dev build on disk.
        let sources: Vec<_> = targets.iter().map(|t| (t.name.clone(), t.path.clone())).collect();
        store::save(&root.join(STORE_DIR).join(LIVE_SAVED), &sources).unwrap();
        std::fs::write(root.join("target/debug/app"), b"dev build").unwrap();
        assert!(unrestored(&root));
        assert_eq!(restore(&root, &targets), Ok(true));
        assert_eq!(std::fs::read(root.join("target/debug/app")).unwrap(), b"standalone build");
        assert!(!unrestored(&root));
        // Half a save (the app died while copying) is cleared without touching the binaries.
        std::fs::create_dir_all(root.join(STORE_DIR).join(LIVE_SAVED)).unwrap();
        std::fs::write(root.join("target/debug/app"), b"whatever is there").unwrap();
        assert_eq!(restore(&root, &targets), Ok(true));
        assert_eq!(std::fs::read(root.join("target/debug/app")).unwrap(), b"whatever is there");
        assert!(!unrestored(&root));
    }
}
