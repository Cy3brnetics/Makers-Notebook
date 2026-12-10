//! How a freshly started instance learns why it was started, and what it
//! reports back.
//!
//! - **Self-test** (`MN_SELF_TEST=<result file>`): started by the running
//!   app as a child, with its own data folders. It boots, opens the project
//!   named in `MN_BOOT_PROJECT`, and when the interface reports it writes a
//!   [`BootResult`] to the result file and exits.
//! - **Handoff** (`MN_UPGRADE_HEALTH=<marker file>`): the new build, started
//!   detached by the old instance, which stays alive as a watchdog until the
//!   marker (a [`BootResult`] with this process id) appears.
//! - **Live** (`MN_LIVE=1`): the instance `tauri dev` starts in a live-reload session.
//!
//! The variables are read once at start and removed from the process
//! environment, so terminals and builds started later do not inherit them.

use serde::{Deserialize, Serialize};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const ENV_SELF_TEST: &str = "MN_SELF_TEST";
pub const ENV_HEALTH: &str = "MN_UPGRADE_HEALTH";
/// Process id of the instance that started this one for a handoff.
pub const ENV_FROM: &str = "MN_UPGRADE_FROM";
pub const ENV_LIVE: &str = "MN_LIVE";
/// Project to open instead of the last one.
pub const ENV_PROJECT: &str = "MN_BOOT_PROJECT";
/// Seconds after which a self-test instance gives up on its own.
pub const ENV_SELF_TEST_TIMEOUT: &str = "MN_SELF_TEST_TIMEOUT";
pub const BOOT_VARS: [&str; 6] = [ENV_SELF_TEST, ENV_HEALTH, ENV_FROM, ENV_LIVE, ENV_PROJECT, ENV_SELF_TEST_TIMEOUT];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BootMode {
    Normal,
    SelfTest,
    Handoff,
    Live,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Boot {
    pub mode: BootMode,
    /// Project to open at start, when the starter named one.
    pub project: Option<PathBuf>,
    /// Where the result (self-test) or the health marker (handoff) goes.
    pub report_file: Option<PathBuf>,
    /// Handoff: the old instance.
    pub from_pid: Option<u32>,
    /// Self-test: when to give up without a report from the interface.
    pub give_up: Duration,
}

impl Boot {
    /// A self-test or live instance: it must not change the project's saved
    /// layout, and it never offers self-upgrade.
    pub fn guest(&self) -> bool {
        matches!(self.mode, BootMode::SelfTest | BootMode::Live)
    }
}

/// Read the boot variables through `get` (the process environment, in the app).
pub fn parse(get: impl Fn(&str) -> Option<OsString>) -> Boot {
    let path = |k: &str| get(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    let (mode, report_file) = if let Some(f) = path(ENV_SELF_TEST) {
        (BootMode::SelfTest, Some(f))
    } else if let Some(f) = path(ENV_HEALTH) {
        (BootMode::Handoff, Some(f))
    } else if get(ENV_LIVE).is_some_and(|v| v == "1") {
        (BootMode::Live, None)
    } else {
        (BootMode::Normal, None)
    };
    let number = |k: &str| get(k).and_then(|v| v.to_str().and_then(|s| s.trim().parse::<u64>().ok()));
    Boot {
        mode,
        // A plain start ignores a stray project variable.
        project: if mode == BootMode::Normal { None } else { path(ENV_PROJECT) },
        report_file,
        from_pid: if mode == BootMode::Handoff { number(ENV_FROM).and_then(|n| u32::try_from(n).ok()) } else { None },
        give_up: Duration::from_secs(number(ENV_SELF_TEST_TIMEOUT).unwrap_or(120).clamp(5, 900)),
    }
}

/// `base` without the boot variables and without the names in `add`, then `add`.
pub fn child_env(base: &[(OsString, OsString)], add: &[(&str, OsString)]) -> Vec<(OsString, OsString)> {
    let dropped = |k: &OsStr| k.to_str().is_some_and(|k| BOOT_VARS.contains(&k) || add.iter().any(|(a, _)| *a == k));
    base.iter().filter(|(k, _)| !dropped(k)).cloned().chain(add.iter().map(|(k, v)| (OsString::from(k), v.clone()))).collect()
}

/// What the interface says once it is up.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(default)]
pub struct FrontendReport {
    /// The application shell is in the document.
    pub mounted: bool,
    /// Root of the project the interface shows.
    pub project: Option<String>,
    /// A backend command answered.
    pub round_trip: bool,
    /// Entries in the project's top folder, as the backend listed them.
    pub entries: usize,
    /// Uncaught errors seen since start. Reported, not fatal.
    pub errors: Vec<String>,
}

/// The self-test result, and the health marker.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BootResult {
    pub ok: bool,
    /// The reporting process.
    pub pid: u32,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub warnings: Vec<String>,
}

/// Decide whether a started instance is good. `expected`: the project it was
/// told to open; `backend_project`: what the backend has open.
pub fn judge(report: &FrontendReport, expected: Option<&Path>, backend_project: Option<&Path>, pid: u32) -> BootResult {
    let mut problems = Vec::new();
    if !report.mounted {
        problems.push("the interface did not mount".to_string());
    }
    if !report.round_trip {
        problems.push("a backend command did not answer".to_string());
    }
    if let Some(want) = expected {
        if backend_project != Some(want) {
            problems.push(format!("the project {} was not opened", want.display()));
        } else if report.project.as_deref().map(Path::new) != Some(want) {
            problems.push("the interface does not show the project".to_string());
        } else if report.entries == 0 {
            problems.push("the project folder was listed as empty".to_string());
        }
    }
    BootResult { ok: problems.is_empty(), pid, error: (!problems.is_empty()).then(|| problems.join("; ")), warnings: report.errors.iter().take(20).map(|e| e.chars().take(500).collect()).collect() }
}

/// Write a result so that a reader never sees half of it.
pub fn write_result(path: &Path, result: &BootResult) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut tmp = path.as_os_str().to_os_string();
    tmp.push(".tmp");
    std::fs::write(&tmp, serde_json::to_vec(result).map_err(std::io::Error::other)?)?;
    std::fs::rename(&tmp, path)
}

pub fn read_result(path: &Path) -> Option<BootResult> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(vars: &[(&str, &str)]) -> impl Fn(&str) -> Option<OsString> {
        let vars: Vec<(String, OsString)> = vars.iter().map(|(k, v)| (k.to_string(), OsString::from(v))).collect();
        move |k| vars.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone())
    }

    #[test]
    fn boot_modes() {
        let b = parse(env(&[]));
        assert_eq!((b.mode, b.project.clone(), b.report_file.clone(), b.from_pid, b.guest()), (BootMode::Normal, None, None, None, false));
        // A stray project variable does not redirect a normal start.
        assert_eq!(parse(env(&[(ENV_PROJECT, "/p")])).project, None);

        let b = parse(env(&[(ENV_SELF_TEST, "/tmp/r.json"), (ENV_PROJECT, "/p"), (ENV_SELF_TEST_TIMEOUT, "45"), (ENV_FROM, "7")]));
        assert_eq!((b.mode, b.project.as_deref(), b.report_file.as_deref(), b.from_pid), (BootMode::SelfTest, Some(Path::new("/p")), Some(Path::new("/tmp/r.json")), None));
        assert_eq!(b.give_up, Duration::from_secs(45));
        assert!(b.guest());

        let b = parse(env(&[(ENV_HEALTH, "/tmp/h.json"), (ENV_FROM, "4242"), (ENV_PROJECT, "/p")]));
        assert_eq!((b.mode, b.report_file.as_deref(), b.from_pid, b.guest()), (BootMode::Handoff, Some(Path::new("/tmp/h.json")), Some(4242), false));

        let b = parse(env(&[(ENV_LIVE, "1"), (ENV_PROJECT, "/p")]));
        assert_eq!((b.mode, b.project.as_deref(), b.guest()), (BootMode::Live, Some(Path::new("/p")), true));
        assert_eq!(parse(env(&[(ENV_LIVE, "0")])).mode, BootMode::Normal);
        // Self-test wins over the others; empty values count as absent; nonsense numbers fall back.
        assert_eq!(parse(env(&[(ENV_SELF_TEST, "/r"), (ENV_HEALTH, "/h"), (ENV_LIVE, "1")])).mode, BootMode::SelfTest);
        assert_eq!(parse(env(&[(ENV_SELF_TEST, ""), (ENV_HEALTH, "")])).mode, BootMode::Normal);
        assert_eq!(parse(env(&[(ENV_SELF_TEST, "/r"), (ENV_SELF_TEST_TIMEOUT, "soon")])).give_up, Duration::from_secs(120));
        assert_eq!(parse(env(&[(ENV_SELF_TEST, "/r"), (ENV_SELF_TEST_TIMEOUT, "1")])).give_up, Duration::from_secs(5));
        assert_eq!(parse(env(&[(ENV_HEALTH, "/h"), (ENV_FROM, "-3")])).from_pid, None);
    }

    #[test]
    fn child_env_never_passes_boot_variables_on() {
        let base: Vec<(OsString, OsString)> =
            [("PATH", "/usr/bin"), (ENV_HEALTH, "/old/marker"), (ENV_FROM, "1"), (ENV_LIVE, "1"), ("XDG_DATA_HOME", "/home/u/.local/share"), ("HOME", "/home/u")].iter().map(|(k, v)| (k.into(), v.into())).collect();
        let got = child_env(&base, &[("XDG_DATA_HOME", "/tmp/x".into()), (ENV_SELF_TEST, "/tmp/r".into())]);
        let as_str: Vec<(String, String)> = got.iter().map(|(k, v)| (k.to_string_lossy().into_owned(), v.to_string_lossy().into_owned())).collect();
        assert_eq!(as_str, [("PATH", "/usr/bin"), ("HOME", "/home/u"), ("XDG_DATA_HOME", "/tmp/x"), (ENV_SELF_TEST, "/tmp/r")].map(|(k, v)| (k.to_string(), v.to_string())));
        assert!(child_env(&base, &[]).iter().all(|(k, _)| !BOOT_VARS.contains(&k.to_str().unwrap())));
    }

    #[test]
    fn judging_a_report() {
        let p = Path::new("/home/u/mn");
        let good = FrontendReport { mounted: true, project: Some("/home/u/mn".into()), round_trip: true, entries: 12, errors: vec![] };
        assert_eq!(judge(&good, Some(p), Some(p), 9), BootResult { ok: true, pid: 9, error: None, warnings: vec![] });
        // No project expected (a handoff with nothing open): mounting and a round trip are enough.
        assert!(judge(&FrontendReport { project: None, entries: 0, ..good.clone() }, None, None, 9).ok);

        let bad = |r: FrontendReport, backend: Option<&Path>| judge(&r, Some(p), backend, 9).error.unwrap_or_default();
        assert!(bad(FrontendReport { mounted: false, ..good.clone() }, Some(p)).contains("did not mount"));
        assert!(bad(FrontendReport { round_trip: false, ..good.clone() }, Some(p)).contains("did not answer"));
        assert!(bad(good.clone(), None).contains("was not opened"));
        assert!(bad(good.clone(), Some(Path::new("/elsewhere"))).contains("was not opened"));
        assert!(bad(FrontendReport { project: None, ..good.clone() }, Some(p)).contains("does not show"));
        assert!(bad(FrontendReport { entries: 0, ..good.clone() }, Some(p)).contains("empty"));
        let all = bad(FrontendReport::default(), None);
        assert!(all.contains("mount") && all.contains("answer") && all.contains("opened"), "{all}");

        // Uncaught errors are passed on as warnings and do not fail the start.
        let noisy = judge(&FrontendReport { errors: vec!["x".repeat(900), "y".into()], ..good }, Some(p), Some(p), 9);
        assert!(noisy.ok);
        assert_eq!((noisy.warnings.len(), noisy.warnings[0].len()), (2, 500));
    }

    #[test]
    fn results_round_trip_through_a_file() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("deep/result.json");
        assert_eq!(read_result(&f), None);
        let r = BootResult { ok: false, pid: 77, error: Some("no".into()), warnings: vec!["w".into()] };
        write_result(&f, &r).unwrap();
        assert_eq!(read_result(&f), Some(r));
        assert!(!d.path().join("deep/result.json.tmp").exists());
        // Half a file is not a result, and missing optional fields are fine.
        std::fs::write(&f, b"{\"ok\":tr").unwrap();
        assert_eq!(read_result(&f), None);
        std::fs::write(&f, b"{\"ok\":true,\"pid\":5}").unwrap();
        assert_eq!(read_result(&f), Some(BootResult { ok: true, pid: 5, error: None, warnings: vec![] }));
    }
}
