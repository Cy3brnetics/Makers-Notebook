//! Run a check: one process group per run, output streamed line by line, a
//! timeout, cancellation, and the last result of every check kept in memory.
//!
//! The caller supplies the environment (the app passes its scrubbed
//! environment), so this crate decides nothing about what a child inherits.

use crate::parse;
use mn_build::diag::strip_ansi;
use mn_build::Diagnostic;
use mn_config::Check;
use serde::Serialize;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::ffi::OsString;
use std::io::{BufRead, BufReader, Read};
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::RecvTimeoutError;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Output kept for parsing. Later output is dropped (the tail is kept separately).
const MAX_OUTPUT: usize = 2 * 1024 * 1024;
/// Lines and bytes of output kept in a result.
pub const TAIL_LINES: usize = 200;
pub const TAIL_BYTES: usize = 16 * 1024;
/// Longest line passed on as an event or kept in the tail.
const MAX_LINE: usize = 2000;
/// Between a polite stop (SIGTERM) and a forced one (SIGKILL).
const KILL_GRACE: Duration = Duration::from_millis(1500);
/// How long to keep reading after the process exited while something else
/// (a background child it left behind) still holds the pipe.
const DRAIN: Duration = Duration::from_millis(2000);
const POLL: Duration = Duration::from_millis(40);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// Exit code 0.
    Passed,
    /// Any other exit code, or killed by a signal that was not ours.
    Failed,
    /// Stopped because it ran longer than its timeout.
    TimedOut,
    /// Stopped on request.
    Cancelled,
    /// Never ran: bad working directory, bad `error_regex`, no shell.
    Error,
}

/// The outcome of one run of one check.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CheckResult {
    pub id: String,
    pub label: String,
    pub command: String,
    /// Working directory, relative to the project (`.` for the root).
    pub cwd: String,
    pub status: Status,
    pub exit_code: Option<i32>,
    pub duration_ms: u64,
    /// Unix time in milliseconds.
    pub started_ms: u64,
    pub finished_ms: u64,
    pub errors: usize,
    pub warnings: usize,
    pub diagnostics: Vec<Diagnostic>,
    /// The last lines of output (at most [`TAIL_LINES`] lines, [`TAIL_BYTES`] bytes).
    pub output_tail: String,
    /// True when `output_tail` is not the whole output.
    pub output_truncated: bool,
    /// Why it timed out or could not run.
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RunningInfo {
    pub id: String,
    pub started_ms: u64,
}

/// What a run reports while it happens.
#[derive(Debug, Clone, Copy)]
pub enum Event<'a> {
    Started { id: &'a str, command: &'a str, started_ms: u64 },
    /// One line of output (stdout and stderr interleaved), colour codes removed.
    Line { id: &'a str, line: &'a str },
    Finished(&'a CheckResult),
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum RunError {
    #[error("check \"{0}\" is already running")]
    Busy(String),
}

struct Running {
    cancel: Arc<AtomicBool>,
    started_ms: u64,
}

#[derive(Default)]
struct Inner {
    running: HashMap<String, Running>,
    last: BTreeMap<String, CheckResult>,
    /// Bumped by [`Runner::reset`]; a run from an older generation does not store its result.
    generation: u64,
}

/// Runs checks and remembers the last result of each. One per app session.
#[derive(Default)]
pub struct Runner {
    inner: Mutex<Inner>,
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

fn clip(line: &str) -> &str {
    if line.len() <= MAX_LINE {
        return line;
    }
    let mut cut = MAX_LINE;
    while !line.is_char_boundary(cut) {
        cut -= 1;
    }
    &line[..cut]
}

/// What a terminal would show for a raw line: no trailing CR, and only the
/// text after the last carriage return (progress bars redraw in place).
fn visible(raw: &[u8]) -> String {
    let s = String::from_utf8_lossy(raw);
    let s = s.trim_end_matches(['\n', '\r']);
    let s = s.rsplit('\r').next().unwrap_or(s);
    strip_ansi(s).into_owned()
}

fn spawn(root: &Path, check: &Check, env: &[(OsString, OsString)]) -> std::io::Result<Child> {
    let mut cmd = if cfg!(windows) {
        let mut c = Command::new("cmd");
        c.arg("/C");
        c
    } else {
        let mut c = Command::new("sh");
        c.arg("-c");
        c
    };
    cmd.arg(&check.command).current_dir(root.join(check.dir())).env_clear().envs(env.iter().map(|(k, v)| (k, v))).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // Its own process group, so a stop reaches `npm` → `node` → workers too.
        cmd.process_group(0);
    }
    cmd.spawn()
}

/// Signal the whole process group of `child` (`force`: SIGKILL instead of SIGTERM).
fn stop(child: &mut Child, force: bool) {
    #[cfg(unix)]
    {
        let pgid = child.id() as libc::pid_t;
        // SAFETY: `kill` takes plain integers and has no memory effects here.
        unsafe {
            libc::kill(-pgid, if force { libc::SIGKILL } else { libc::SIGTERM });
        }
    }
    #[cfg(not(unix))]
    {
        let _ = force;
        let _ = child.kill();
    }
}

struct Collected {
    output: String,
    tail: VecDeque<String>,
    lines: usize,
}

impl Collected {
    fn push(&mut self, line: String) {
        if self.output.len() < MAX_OUTPUT {
            self.output.push_str(&line);
            self.output.push('\n');
        }
        self.lines += 1;
        self.tail.push_back(clip(&line).to_string());
        if self.tail.len() > TAIL_LINES {
            self.tail.pop_front();
        }
    }

    /// The kept lines, trimmed from the front to fit [`TAIL_BYTES`].
    fn tail(&self) -> (String, bool) {
        let mut start = 0;
        let mut bytes: usize = self.tail.iter().map(|l| l.len() + 1).sum();
        while bytes > TAIL_BYTES && start + 1 < self.tail.len() {
            bytes -= self.tail[start].len() + 1;
            start += 1;
        }
        let text = self.tail.iter().skip(start).map(String::as_str).collect::<Vec<_>>().join("\n");
        (text, start > 0 || self.lines > self.tail.len())
    }
}

/// Removes the check from the running set however the run ends.
struct Slot<'a> {
    runner: &'a Runner,
    id: &'a str,
}

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        self.runner.inner.lock().unwrap().running.remove(self.id);
    }
}

impl Runner {
    pub fn new() -> Self {
        Self::default()
    }

    /// Run `check` in `root` with exactly `env`, and block until it ends.
    /// Events arrive on the calling thread. Returns [`RunError::Busy`] if this
    /// check is running already; every other failure is a result with
    /// [`Status::Error`].
    pub fn run(&self, root: &Path, check: &Check, env: &[(OsString, OsString)], on: &dyn Fn(Event<'_>)) -> Result<CheckResult, RunError> {
        let cancel = Arc::new(AtomicBool::new(false));
        let started_ms = now_ms();
        let generation = {
            let mut g = self.inner.lock().unwrap();
            if g.running.contains_key(&check.id) {
                return Err(RunError::Busy(check.id.clone()));
            }
            g.running.insert(check.id.clone(), Running { cancel: cancel.clone(), started_ms });
            g.generation
        };
        let slot = Slot { runner: self, id: &check.id };
        on(Event::Started { id: &check.id, command: &check.command, started_ms });

        let started = Instant::now();
        let mut got = Collected { output: String::new(), tail: VecDeque::new(), lines: 0 };
        let (status, exit_code, error) = match self.execute(root, check, env, &cancel, started, &mut got, on) {
            Ok(x) => x,
            Err(e) => (Status::Error, None, Some(e)),
        };
        let diagnostics = if status == Status::Error { Vec::new() } else { parse::parse(&got.output, check, root) };
        let (errors, warnings) = parse::count(&diagnostics);
        let (output_tail, output_truncated) = got.tail();
        let result = CheckResult {
            id: check.id.clone(),
            label: check.title().to_string(),
            command: check.command.clone(),
            cwd: check.dir().to_string(),
            status,
            exit_code,
            duration_ms: started.elapsed().as_millis() as u64,
            started_ms,
            finished_ms: now_ms(),
            errors,
            warnings,
            diagnostics,
            output_tail,
            output_truncated,
            error,
        };
        {
            let mut g = self.inner.lock().unwrap();
            if g.generation == generation {
                g.last.insert(check.id.clone(), result.clone());
            }
        }
        // Free the slot before `Finished`, so a listener may start the next run.
        drop(slot);
        on(Event::Finished(&result));
        Ok(result)
    }

    #[allow(clippy::too_many_arguments)]
    fn execute(&self, root: &Path, check: &Check, env: &[(OsString, OsString)], cancel: &AtomicBool, started: Instant, got: &mut Collected, on: &dyn Fn(Event<'_>)) -> Result<(Status, Option<i32>, Option<String>), String> {
        if let Some(re) = &check.error_regex {
            regex::Regex::new(re).map_err(|e| format!("error_regex: {e}"))?;
        }
        let dir = root.join(check.dir());
        if !dir.is_dir() {
            return Err(format!("working directory \"{}\" does not exist in the project", check.dir()));
        }
        let mut child = spawn(root, check, env).map_err(|e| format!("cannot start the shell: {e}"))?;

        let (tx, rx) = std::sync::mpsc::channel::<Vec<u8>>();
        let streams: [Option<Box<dyn Read + Send>>; 2] = [child.stdout.take().map(|s| Box::new(s) as _), child.stderr.take().map(|s| Box::new(s) as _)];
        for stream in streams.into_iter().flatten() {
            let tx = tx.clone();
            std::thread::spawn(move || {
                let mut r = BufReader::new(stream);
                loop {
                    let mut buf = Vec::new();
                    match r.read_until(b'\n', &mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(_) if tx.send(buf).is_err() => break,
                        Ok(_) => {}
                    }
                }
            });
        }
        drop(tx);

        let timeout = check.timeout();
        let take = |raw: Vec<u8>, got: &mut Collected| {
            let line = visible(&raw);
            on(Event::Line { id: &check.id, line: clip(&line) });
            got.push(line);
        };
        let mut stopped: Option<(Status, Instant)> = None;
        let mut forced = false;
        let mut exit: Option<(ExitStatus, Instant)> = None;
        let mut open = true;
        loop {
            if open {
                match rx.recv_timeout(POLL) {
                    Ok(raw) => {
                        take(raw, got);
                        // Take what is already waiting, but look up again regularly.
                        for raw in rx.try_iter().take(256) {
                            take(raw, got);
                        }
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => open = false,
                }
            } else if exit.is_none() {
                std::thread::sleep(POLL / 2);
            }
            if exit.is_none() {
                match child.try_wait() {
                    Ok(Some(st)) => exit = Some((st, Instant::now())),
                    Ok(None) => {}
                    Err(e) => {
                        stop(&mut child, true);
                        return Err(format!("lost track of the process: {e}"));
                    }
                }
            }
            if exit.is_none() {
                match stopped {
                    None if cancel.load(Ordering::SeqCst) => {
                        stop(&mut child, false);
                        stopped = Some((Status::Cancelled, Instant::now()));
                    }
                    None if started.elapsed() >= timeout => {
                        stop(&mut child, false);
                        stopped = Some((Status::TimedOut, Instant::now()));
                    }
                    Some((_, at)) if !forced && at.elapsed() >= KILL_GRACE => {
                        stop(&mut child, true);
                        forced = true;
                    }
                    _ => {}
                }
            }
            if let Some((_, at)) = exit {
                // After a stop nothing more is worth waiting for.
                let wait = if stopped.is_some() { POLL * 3 } else { DRAIN };
                if !open || at.elapsed() >= wait {
                    break;
                }
            }
        }
        if stopped.is_some() {
            // Whatever the shell left running in its group goes with it.
            stop(&mut child, true);
        }
        let (st, _) = exit.expect("loop ends after exit");
        Ok(match stopped {
            Some((Status::TimedOut, _)) => (Status::TimedOut, st.code(), Some(format!("stopped after {} s (the check's timeout)", timeout.as_secs()))),
            Some((s, _)) => (s, st.code(), None),
            None if st.success() => (Status::Passed, st.code(), None),
            None => (Status::Failed, st.code(), None),
        })
    }

    /// Ask a running check to stop. False when it is not running.
    pub fn cancel(&self, id: &str) -> bool {
        match self.inner.lock().unwrap().running.get(id) {
            Some(r) => {
                r.cancel.store(true, Ordering::SeqCst);
                true
            }
            None => false,
        }
    }

    pub fn is_running(&self, id: &str) -> bool {
        self.inner.lock().unwrap().running.contains_key(id)
    }

    /// Checks running now, oldest first.
    pub fn running(&self) -> Vec<RunningInfo> {
        let g = self.inner.lock().unwrap();
        let mut v: Vec<RunningInfo> = g.running.iter().map(|(id, r)| RunningInfo { id: id.clone(), started_ms: r.started_ms }).collect();
        v.sort_by(|a, b| (a.started_ms, &a.id).cmp(&(b.started_ms, &b.id)));
        v
    }

    /// The last result of one check.
    pub fn result(&self, id: &str) -> Option<CheckResult> {
        self.inner.lock().unwrap().last.get(id).cloned()
    }

    /// The last result of every check that ran this session, by id.
    pub fn results(&self) -> Vec<CheckResult> {
        self.inner.lock().unwrap().last.values().cloned().collect()
    }

    /// Forget results of checks that are no longer configured.
    pub fn retain(&self, ids: &[&str]) {
        self.inner.lock().unwrap().last.retain(|id, _| ids.contains(&id.as_str()));
    }

    /// Another project: stop everything and forget every result.
    pub fn reset(&self) {
        let mut g = self.inner.lock().unwrap();
        for r in g.running.values() {
            r.cancel.store(true, Ordering::SeqCst);
        }
        g.last.clear();
        g.generation += 1;
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    fn env() -> Vec<(OsString, OsString)> {
        vec![("PATH".into(), std::env::var_os("PATH").unwrap_or_default()), ("MN_MARK".into(), "from-caller".into())]
    }

    fn check(id: &str, command: &str) -> Check {
        Check::new(id, command)
    }

    fn quiet(_: Event<'_>) {}

    #[test]
    fn pass_fail_and_exit_codes() {
        let d = tempfile::tempdir().unwrap();
        let r = Runner::new();
        let ok = r.run(d.path(), &check("ok", "echo hello; echo world >&2"), &env(), &quiet).unwrap();
        assert_eq!((ok.status, ok.exit_code, ok.errors, ok.error.as_deref()), (Status::Passed, Some(0), 0, None));
        assert!(ok.output_tail.contains("hello") && ok.output_tail.contains("world"), "stdout and stderr: {:?}", ok.output_tail);
        assert!(!ok.output_truncated && ok.finished_ms >= ok.started_ms);
        assert_eq!((ok.label.as_str(), ok.cwd.as_str()), ("echo hello; echo world >&2", "."));

        let bad = r.run(d.path(), &check("bad", "echo 'src/a.c:3:7: error: nope'; exit 3"), &env(), &quiet).unwrap();
        assert_eq!((bad.status, bad.exit_code, bad.errors, bad.warnings), (Status::Failed, Some(3), 1, 0));
        assert_eq!((bad.diagnostics[0].file.as_deref(), bad.diagnostics[0].line, bad.diagnostics[0].column), (Some("src/a.c"), Some(3), Some(7)));

        // A passing check may still carry warnings.
        let warn = r.run(d.path(), &check("warn", "echo 'a.c:1:1: warning: hmm'"), &env(), &quiet).unwrap();
        assert_eq!((warn.status, warn.errors, warn.warnings), (Status::Passed, 0, 1));

        // Killed by its own signal: failed, with no exit code.
        let sig = r.run(d.path(), &check("sig", "kill -9 $$"), &env(), &quiet).unwrap();
        assert_eq!((sig.status, sig.exit_code), (Status::Failed, None));

        // Results are kept per check, the newest replacing the older.
        assert_eq!(r.results().iter().map(|x| x.id.as_str()).collect::<Vec<_>>(), ["bad", "ok", "sig", "warn"]);
        let again = r.run(d.path(), &check("bad", "true"), &env(), &quiet).unwrap();
        assert_eq!(r.result("bad").unwrap(), again);
        assert_eq!(again.status, Status::Passed);
        r.retain(&["ok"]);
        assert_eq!(r.results().len(), 1);
        assert!(r.running().is_empty());
    }

    #[test]
    fn uses_exactly_the_given_environment_and_directory() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("sub/dir")).unwrap();
        std::env::set_var("MN_CHECKS_LEAK", "parent");
        let c = Check { cwd: Some("sub/dir".into()), ..check("env", "echo \"mark=$MN_MARK leak=${MN_CHECKS_LEAK:-none}\"; basename \"$PWD\"; echo 'x.c:2:1: error: here'") };
        let r = Runner::new().run(d.path(), &c, &env(), &quiet).unwrap();
        assert!(r.output_tail.contains("mark=from-caller leak=none"), "{}", r.output_tail);
        assert!(r.output_tail.lines().any(|l| l == "dir"));
        assert_eq!(r.cwd, "sub/dir");
        assert_eq!(r.diagnostics[0].file.as_deref(), Some("sub/dir/x.c"), "paths are project-relative");
    }

    #[test]
    fn streams_events_in_order() {
        let d = tempfile::tempdir().unwrap();
        let seen = Mutex::new(Vec::new());
        let r = Runner::new();
        let res = r
            .run(d.path(), &check("s", "printf 'one\\ntwo\\n'; printf '\\033[31mred\\033[0m\\n'; printf 'a\\rb\\rdone\\n'"), &env(), &|e| {
                seen.lock().unwrap().push(match e {
                    Event::Started { id, command, .. } => format!("start {id} {}", command.len()),
                    Event::Line { line, .. } => format!("line {line}"),
                    Event::Finished(res) => format!("finish {:?}", res.status),
                })
            })
            .unwrap();
        let seen = seen.into_inner().unwrap();
        assert_eq!(seen.first().unwrap(), &format!("start s {}", res.command.len()));
        assert_eq!(seen.last().unwrap(), "finish Passed");
        assert_eq!(&seen[1..seen.len() - 1], ["line one", "line two", "line red", "line done"], "colour codes and redrawn text are removed");
        assert_eq!(res.output_tail, "one\ntwo\nred\ndone");
    }

    #[test]
    fn timeout_stops_the_whole_process_group() {
        let d = tempfile::tempdir().unwrap();
        let marker = d.path().join("survived");
        // The shell starts a child that would write a file after the timeout.
        let c = Check { timeout_secs: Some(1), ..check("slow", &format!("echo started; (sleep 3; touch '{}') & sleep 30", marker.display())) };
        let t = Instant::now();
        let r = Runner::new().run(d.path(), &c, &env(), &quiet).unwrap();
        assert_eq!(r.status, Status::TimedOut);
        assert_eq!(r.exit_code, None, "ended by a signal");
        assert!(r.error.as_deref().unwrap().contains("1 s"));
        assert!(r.output_tail.contains("started"));
        assert!(t.elapsed() < Duration::from_secs(8), "took {:?}", t.elapsed());
        assert!((900..8000).contains(&r.duration_ms));
        std::thread::sleep(Duration::from_millis(2600));
        assert!(!marker.exists(), "the background child was stopped too");
    }

    #[test]
    fn a_process_that_ignores_sigterm_is_killed() {
        let d = tempfile::tempdir().unwrap();
        let c = Check { timeout_secs: Some(1), ..check("stubborn", "trap '' TERM; echo armed; while :; do sleep 0.2; done") };
        let t = Instant::now();
        let r = Runner::new().run(d.path(), &c, &env(), &quiet).unwrap();
        assert_eq!(r.status, Status::TimedOut);
        assert!(t.elapsed() < Duration::from_secs(8), "took {:?}", t.elapsed());
    }

    #[test]
    fn cancel_and_one_run_per_check() {
        let d = tempfile::tempdir().unwrap();
        let r = Arc::new(Runner::new());
        assert!(!r.cancel("long"), "nothing to cancel yet");
        let (r2, root) = (r.clone(), d.path().to_path_buf());
        let lines = Arc::new(AtomicUsize::new(0));
        let l2 = lines.clone();
        let worker = std::thread::spawn(move || {
            r2.run(&root, &check("long", "echo go; sleep 30"), &env(), &|e| {
                if matches!(e, Event::Line { .. }) {
                    l2.fetch_add(1, Ordering::SeqCst);
                }
            })
        });
        let t = Instant::now();
        while lines.load(Ordering::SeqCst) == 0 {
            assert!(t.elapsed() < Duration::from_secs(10), "the check never started");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(r.is_running("long"));
        assert_eq!(r.running().iter().map(|x| x.id.as_str()).collect::<Vec<_>>(), ["long"]);
        // The same check cannot start twice; another check can run beside it.
        assert_eq!(r.run(d.path(), &check("long", "true"), &env(), &quiet), Err(RunError::Busy("long".into())));
        assert_eq!(r.run(d.path(), &check("other", "true"), &env(), &quiet).unwrap().status, Status::Passed);
        assert!(r.is_running("long"), "a refused start does not free the slot");

        assert!(r.cancel("long"));
        let res = worker.join().unwrap().unwrap();
        assert_eq!(res.status, Status::Cancelled);
        assert!(t.elapsed() < Duration::from_secs(8), "took {:?}", t.elapsed());
        assert!(!r.is_running("long"));
        assert_eq!(r.result("long").unwrap().status, Status::Cancelled);
        // And it can run again afterwards.
        assert_eq!(r.run(d.path(), &check("long", "true"), &env(), &quiet).unwrap().status, Status::Passed);
    }

    #[test]
    fn a_new_run_can_start_from_the_finished_event() {
        let d = tempfile::tempdir().unwrap();
        let r = Runner::new();
        let nested = Mutex::new(None);
        r.run(d.path(), &check("a", "true"), &env(), &|e| {
            if matches!(e, Event::Finished(_)) {
                *nested.lock().unwrap() = Some(r.run(d.path(), &check("a", "exit 4"), &env(), &quiet));
            }
        })
        .unwrap();
        assert_eq!(nested.into_inner().unwrap().unwrap().unwrap().exit_code, Some(4));
    }

    #[test]
    fn errors_before_running() {
        let d = tempfile::tempdir().unwrap();
        let r = Runner::new();
        let bad_re = Check { error_regex: Some("(".into()), ..check("re", "touch ran") };
        let res = r.run(d.path(), &bad_re, &env(), &quiet).unwrap();
        assert_eq!(res.status, Status::Error);
        assert!(res.error.as_deref().unwrap().starts_with("error_regex:"));
        assert!(!d.path().join("ran").exists(), "the command did not run");

        let no_dir = Check { cwd: Some("missing".into()), ..check("dir", "true") };
        let res = r.run(d.path(), &no_dir, &env(), &quiet).unwrap();
        assert_eq!(res.status, Status::Error);
        assert!(res.error.as_deref().unwrap().contains("missing"));
        assert_eq!(r.result("dir").unwrap().status, Status::Error, "kept like any other result");
        assert!(!r.is_running("dir"));

        // A command the shell cannot find is an ordinary failure (exit 127).
        let res = r.run(d.path(), &check("nf", "definitely-not-a-tool-xyz --version"), &env(), &quiet).unwrap();
        assert_eq!((res.status, res.exit_code), (Status::Failed, Some(127)));
    }

    #[test]
    fn output_tail_is_capped_and_a_held_pipe_does_not_hang() {
        let d = tempfile::tempdir().unwrap();
        let r = Runner::new();
        let res = r.run(d.path(), &check("many", "i=0; while [ $i -lt 450 ]; do echo line-$i; i=$((i+1)); done"), &env(), &quiet).unwrap();
        assert!(res.output_truncated);
        assert_eq!(res.output_tail.lines().count(), TAIL_LINES);
        assert!(res.output_tail.ends_with("line-449") && res.output_tail.starts_with("line-250"));

        let long = "x".repeat(300);
        let res = r.run(d.path(), &check("wide", &format!("i=0; while [ $i -lt 150 ]; do echo {long}; i=$((i+1)); done")), &env(), &quiet).unwrap();
        assert!(res.output_tail.len() <= TAIL_BYTES && res.output_truncated);

        // A daemon left behind keeps stdout open; the run still ends with the shell.
        let t = Instant::now();
        let res = r.run(d.path(), &check("daemon", "(setsid sleep 6 &) ; echo left"), &env(), &quiet).unwrap();
        assert_eq!(res.status, Status::Passed);
        assert!(t.elapsed() < Duration::from_secs(5), "took {:?}", t.elapsed());
    }

    /// Not run by default: runs a real project's suggested checks with the
    /// real tools. `MN_CHECKS_REAL_ROOT=/path/to/project cargo test -p mn-checks -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn real_tools_on_a_real_project() {
        let Some(root) = std::env::var_os("MN_CHECKS_REAL_ROOT") else { return };
        let root = std::path::PathBuf::from(root);
        let only = std::env::var("MN_CHECKS_REAL_ONLY").ok();
        let env: Vec<(OsString, OsString)> = std::env::vars_os().collect();
        let r = Runner::new();
        for c in crate::suggest(&root).into_iter().filter(|c| only.as_deref().is_none_or(|o| o.split(',').any(|x| x == c.id))) {
            let res = r.run(&root, &c, &env, &quiet).unwrap();
            println!("== {} ({}): {:?} exit {:?} in {} ms, {} errors, {} warnings", res.id, res.command, res.status, res.exit_code, res.duration_ms, res.errors, res.warnings);
            for d in res.diagnostics.iter().take(12) {
                println!("   {:?} {}:{}:{} {}", d.severity, d.file.as_deref().unwrap_or("-"), d.line.unwrap_or(0), d.column.unwrap_or(0), d.message);
            }
        }
    }

    #[test]
    fn reset_cancels_and_forgets() {
        let d = tempfile::tempdir().unwrap();
        let r = Arc::new(Runner::new());
        r.run(d.path(), &check("old", "true"), &env(), &quiet).unwrap();
        let (r2, root) = (r.clone(), d.path().to_path_buf());
        let worker = std::thread::spawn(move || r2.run(&root, &check("long", "sleep 30"), &env(), &quiet));
        let t = Instant::now();
        while !r.is_running("long") {
            assert!(t.elapsed() < Duration::from_secs(10));
            std::thread::sleep(Duration::from_millis(10));
        }
        r.reset();
        assert_eq!(worker.join().unwrap().unwrap().status, Status::Cancelled);
        assert!(r.results().is_empty(), "a run from before the reset leaves no result");
    }
}
