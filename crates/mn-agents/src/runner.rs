//! Running an agent CLI: spawn without a shell, scrubbed environment, prompt
//! on stdin (or as the backend's argument), stream parsed into
//! [`AgentEvent`]s, time limit, Stop that reaches the whole process group,
//! and a per-run baseline (`mn_claude::baseline`) so every agent's changes
//! are reviewable and rejectable per hunk with the same review commands as
//! Claude Code runs (`mn_claude::review`, keyed by the run id).
//!
//! The Tauri layer owns the run list and forwards `emit` to the UI.

use crate::backend::{AgentBackend, AgentKind, Invocation, Launch, RunRequest};
use crate::event::{AgentEvent, LineSplitter, StreamParser};
use crate::result::RunSummary;
use mn_claude::baseline::{self, Limits};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

pub type Emit = Arc<dyn Fn(&AgentEvent) + Send + Sync>;

const STDERR_TAIL: usize = 4_000;
const KILL_AFTER: Duration = Duration::from_secs(3);

/// Take a baseline before the run and record what differs after it.
#[derive(Clone)]
pub struct ReviewCfg {
    /// `mn_history::backup::DEFAULT_EXCLUDES` in the app.
    pub excludes: Vec<String>,
    /// The lock the app holds around its baseline store (one capture, review
    /// or reject at a time per project); shared with the Claude Code runner.
    pub lock: Option<&'static Mutex<()>>,
}

pub struct RunSpec {
    /// Becomes the baseline id: `[A-Za-z0-9_-]{1,80}`.
    pub id: String,
    pub kind: AgentKind,
    pub invocation: Invocation,
    pub exe: PathBuf,
    pub timeout: Option<Duration>,
    pub review: Option<ReviewCfg>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RunOutcome {
    pub id: String,
    pub summary: RunSummary,
    /// Files that differ from the baseline; `None` without a baseline.
    pub changed: Option<Vec<String>>,
    pub exit_ok: bool,
    pub cancelled: bool,
    pub timed_out: bool,
    pub stderr_tail: String,
}

/// Resolve the backend's launch for `req` into a process to start.
/// `Ok(None)` means it is a built-in model: run it through the chat service.
pub fn prepare(backend: &dyn AgentBackend, req: &RunRequest) -> Result<Option<(Invocation, PathBuf)>, String> {
    match backend.launch(req)? {
        Launch::InProcess { .. } => Ok(None),
        Launch::Process(inv) => {
            let exe = crate::detect::find_program(&inv.program).ok_or_else(|| format!("{} is not installed (no `{}` on PATH)", backend.info().label, inv.program))?;
            Ok(Some((inv, exe)))
        }
    }
}

struct Shared {
    child: Mutex<Child>,
    pid: u32,
    cancelled: AtomicBool,
    timed_out: AtomicBool,
    finished: AtomicBool,
}

pub struct RunHandle {
    pub id: String,
    pub pid: u32,
    shared: Arc<Shared>,
    thread: Option<JoinHandle<RunOutcome>>,
}

impl RunHandle {
    /// Ask the run to stop; it is killed if it has not after a moment.
    pub fn cancel(&self) {
        self.shared.cancelled.store(true, Ordering::SeqCst);
        stop(&self.shared);
    }

    pub fn is_finished(&self) -> bool {
        self.shared.finished.load(Ordering::SeqCst)
    }

    /// Wait for the end of the run.
    pub fn wait(mut self) -> RunOutcome {
        self.thread.take().expect("joined once").join().unwrap_or_else(|_| RunOutcome { id: self.id.clone(), summary: RunSummary::default(), changed: None, exit_ok: false, cancelled: false, timed_out: false, stderr_tail: "runner thread panicked".into() })
    }
}

fn terminate(s: &Shared, force: bool) {
    let mut child = s.child.lock().unwrap();
    if !matches!(child.try_wait(), Ok(None)) {
        return;
    }
    #[cfg(unix)]
    {
        extern "C" {
            fn kill(pid: i32, sig: i32) -> i32;
        }
        let sig = if force { 9 } else { 15 };
        // SAFETY: plain libc call on the process group created for this run
        // (`process_group(0)` at spawn); the child is not reaped (checked
        // above under the lock the supervisor reaps with).
        if unsafe { kill(-(s.pid as i32), sig) } == 0 && !force {
            return;
        }
    }
    let _ = force;
    let _ = child.kill();
}

fn stop(s: &Arc<Shared>) {
    terminate(s, false);
    let s = s.clone();
    std::thread::spawn(move || {
        std::thread::sleep(KILL_AFTER);
        terminate(&s, true);
    });
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

fn each_chunk(mut r: impl Read, mut f: impl FnMut(String)) {
    let mut sp = LineSplitter::default();
    let mut buf = [0u8; 8192];
    loop {
        match r.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => sp.push(&buf[..n]).into_iter().for_each(&mut f),
        }
    }
    if let Some(l) = sp.finish() {
        f(l);
    }
}

/// Start the run. `parser` comes from `backend.parser(root)`.
pub fn start(spec: RunSpec, parser: Box<dyn StreamParser>, emit: Emit) -> Result<RunHandle, String> {
    baseline::valid_id(&spec.id)?;
    let inv = &spec.invocation;
    if inv.unrestricted {
        emit(&AgentEvent::Notice { text: "Unrestricted run: permission checks and sandbox are off for this run.".into() });
    }
    for w in &inv.warnings {
        emit(&AgentEvent::Notice { text: w.clone() });
    }
    let root = inv.cwd.clone();
    let base = match &spec.review {
        Some(cfg) => {
            let ex: Vec<&str> = cfg.excludes.iter().map(String::as_str).collect();
            let _g = cfg.lock.map(|l| l.lock().unwrap());
            match baseline::begin(&root, &spec.id, &ex, &Limits::default()) {
                Ok(b) => Some(b),
                Err(e) => {
                    emit(&AgentEvent::Notice { text: format!("This run cannot be reviewed on its own: {e}") });
                    None
                }
            }
        }
        None => None,
    };

    let mut cmd = Command::new(&spec.exe);
    cmd.args(&inv.args).current_dir(&root).env_clear().envs(crate::env::env_for(spec.kind)).stdout(Stdio::piped()).stderr(Stdio::piped());
    for (k, v) in &inv.env {
        // Explicit provider overrides for Claude (`CLAUDE_CONFIG_DIR`, `ANTHROPIC_*`) are
        // permitted via `inv.env`; parent env vars stay scrubbed by `env_for` above.
        let claude_override = spec.kind == AgentKind::ClaudeCode
            && (k.eq_ignore_ascii_case("CLAUDE_CONFIG_DIR") || k.to_ascii_uppercase().starts_with("ANTHROPIC_"));
        // A custom CLI gets exactly the variables the user set for it.
        let custom = spec.kind == AgentKind::Custom && !mn_pty::env::is_agent_var(k);
        if crate::env::keep(k, Some(spec.kind)) || claude_override || custom {
            cmd.env(k, v);
        }
    }
    cmd.stdin(if inv.stdin.is_some() { Stdio::piped() } else { Stdio::null() });
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            baseline::discard(&root, &spec.id);
            return Err(format!("cannot start {}: {e}", spec.exe.display()));
        }
    };
    if let (Some(text), Some(mut stdin)) = (inv.stdin.clone(), child.stdin.take()) {
        std::thread::spawn(move || {
            let _ = stdin.write_all(text.as_bytes());
        });
    }
    let (stdout, stderr) = (child.stdout.take(), child.stderr.take());
    let shared = Arc::new(Shared { pid: child.id(), child: Mutex::new(child), cancelled: AtomicBool::new(false), timed_out: AtomicBool::new(false), finished: AtomicBool::new(false) });

    if let Some(limit) = spec.timeout {
        let s = shared.clone();
        std::thread::spawn(move || {
            let t0 = Instant::now();
            while !s.finished.load(Ordering::SeqCst) {
                if t0.elapsed() >= limit {
                    s.timed_out.store(true, Ordering::SeqCst);
                    stop(&s);
                    return;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        });
    }

    let parser = Arc::new(Mutex::new(parser));
    let summary = Arc::new(Mutex::new(RunSummary::default()));
    let out_emit = {
        let (emit, summary) = (emit.clone(), summary.clone());
        Arc::new(move |e: &AgentEvent| {
            summary.lock().unwrap().apply(e);
            emit(e);
        })
    };
    let tail = Arc::new(Mutex::new(String::new()));
    let err_thread = stderr.map(|r| {
        let (parser, out_emit, tail) = (parser.clone(), out_emit.clone(), tail.clone());
        std::thread::spawn(move || {
            each_chunk(r, |line| {
                if line.trim().is_empty() {
                    return;
                }
                {
                    let mut t = tail.lock().unwrap();
                    t.push_str(&line);
                    t.push('\n');
                    if t.len() > STDERR_TAIL {
                        let cut = (t.len() - STDERR_TAIL..t.len()).find(|i| t.is_char_boundary(*i)).unwrap_or(0);
                        t.drain(..cut);
                    }
                }
                let evs = parser.lock().unwrap().stderr(&line);
                evs.iter().for_each(|e| out_emit(e));
            })
        })
    });

    let (id, review, sh) = (spec.id.clone(), spec.review.clone(), shared.clone());
    let thread = std::thread::Builder::new()
        .name(format!("agent-{}", spec.kind.key()))
        .spawn(move || {
            if let Some(r) = stdout {
                each_chunk(r, |line| {
                    let evs = parser.lock().unwrap().line(&line);
                    evs.iter().for_each(|e| out_emit(e));
                });
            }
            let exit_ok = loop {
                match sh.child.lock().unwrap().try_wait() {
                    Ok(Some(s)) => break s.success(),
                    Ok(None) => {}
                    Err(_) => break false,
                }
                std::thread::sleep(Duration::from_millis(50));
            };
            sh.finished.store(true, Ordering::SeqCst);
            if let Some(t) = err_thread {
                let _ = t.join();
            }
            let (cancelled, timed_out) = (sh.cancelled.load(Ordering::SeqCst), sh.timed_out.load(Ordering::SeqCst));
            let tail = tail.lock().unwrap().clone();
            let mut end = parser.lock().unwrap().finish(exit_ok && !cancelled && !timed_out, &tail);
            if cancelled || timed_out {
                // Our reason, not a guess from the stderr tail.
                end.retain(|e| !matches!(e, AgentEvent::Error { .. }));
                if timed_out {
                    out_emit(&AgentEvent::Error { error: crate::event::ErrorKind::Timeout, message: "The run reached its time limit and was stopped.".into(), retry_after_ms: None });
                }
                for e in end.iter_mut() {
                    if let AgentEvent::Done { summary, ok, .. } = e {
                        *ok = false;
                        if cancelled {
                            *summary = "Stopped.".into();
                        }
                    }
                }
            }
            end.iter().for_each(|e| out_emit(e));
            let changed = base.and_then(|b| {
                let cfg = review.expect("baseline implies review");
                let ex: Vec<&str> = cfg.excludes.iter().map(String::as_str).collect();
                let _g = cfg.lock.map(|l| l.lock().unwrap());
                baseline::finish(&root, &b, &ex, &Limits::default(), now_ms()).ok().map(|c| c.changes.into_iter().map(|c| c.path).collect())
            });
            let summary = summary.lock().unwrap().clone();
            RunOutcome { id, summary, changed, exit_ok, cancelled, timed_out, stderr_tail: tail }
        })
        .map_err(|e| e.to_string())?;
    Ok(RunHandle { id: spec.id, pid: shared.pid, shared, thread: Some(thread) })
}

/// Convenience: launch + start for an external backend.
pub fn run(backend: &dyn AgentBackend, req: &RunRequest, id: &str, timeout: Option<Duration>, review: Option<ReviewCfg>, emit: Emit) -> Result<Option<RunHandle>, String> {
    let Some((invocation, exe)) = prepare(backend, req)? else { return Ok(None) };
    let parser = backend.parser(&req.cwd);
    start(RunSpec { id: id.to_string(), kind: backend.kind(), invocation, exe, timeout, review }, parser, emit).map(Some)
}

/// A path for a run's baseline-friendly id: `agy-1732050000000-3`.
pub fn run_id(kind: AgentKind, now_ms: u64, n: u32) -> String {
    let p = match kind {
        AgentKind::Builtin => "chat",
        AgentKind::ClaudeCode => "run",
        AgentKind::Antigravity => "agy",
        AgentKind::Codex => "codex",
        AgentKind::Custom => "cli",
    };
    format!("{p}-{now_ms}-{n}")
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::antigravity::AgyParser;
    use std::path::Path;
    use crate::event::ErrorKind;

    fn collect() -> (Emit, Arc<Mutex<Vec<AgentEvent>>>) {
        let v = Arc::new(Mutex::new(Vec::new()));
        let v2 = v.clone();
        (Arc::new(move |e: &AgentEvent| v2.lock().unwrap().push(e.clone())), v)
    }

    fn spec(root: &Path, id: &str, script: &str, review: bool) -> RunSpec {
        RunSpec {
            id: id.into(),
            kind: AgentKind::Antigravity,
            invocation: Invocation { program: "sh".into(), args: vec!["-c".into(), script.into()], stdin: None, cwd: root.to_path_buf(), env: vec![("OPENAI_API_KEY".into(), "leak".into()), ("MN_TEST".into(), "1".into())], warnings: vec!["w".into()], unrestricted: false },
            exe: PathBuf::from("/bin/sh"),
            timeout: Some(Duration::from_secs(20)),
            review: review.then(|| ReviewCfg { excludes: vec!["target".into(), ".maker/cache".into()], lock: None }),
        }
    }

    #[test]
    fn streams_fixture_and_records_changes_for_review() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("a.txt"), "one\ntwo\n").unwrap();
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/agy_ok.jsonl");
        let script = format!("printf 'one\\nTWO\\n' > a.txt; echo \"$OPENAI_API_KEY|$MN_TEST\" > env.txt; cat '{}'", fixture.display());
        let (emit, seen) = collect();
        let h = start(spec(root, "agy-1-1", &script, true), Box::new(AgyParser::new(root.to_path_buf())), emit).unwrap();
        let out = h.wait();
        assert!(out.exit_ok && !out.cancelled && !out.timed_out);
        assert_eq!(out.summary.ok, Some(true));
        assert_eq!(out.summary.text, "OK\n");
        let mut changed = out.changed.clone().unwrap();
        changed.sort();
        assert_eq!(changed, ["a.txt", "env.txt"]);
        assert_eq!(std::fs::read_to_string(root.join("env.txt")).unwrap(), "|1\n", "other vendors' keys never reach the agent");
        let ev = seen.lock().unwrap();
        assert!(matches!(&ev[0], AgentEvent::Notice { text } if text == "w"));
        // The same review machinery as Claude Code runs: diff and reject a hunk.
        let diff = mn_claude::review::run_diff(root, "agy-1-1").unwrap();
        assert_eq!(diff.files.len(), 2);
        mn_claude::review::reject(root, "agy-1-1", "a.txt", None).unwrap();
        assert_eq!(std::fs::read_to_string(root.join("a.txt")).unwrap(), "one\ntwo\n");
    }

    #[test]
    fn crash_without_result_is_an_error_event() {
        let dir = tempfile::tempdir().unwrap();
        let (emit, _) = collect();
        let out = start(spec(dir.path(), "agy-2", "echo 'RESOURCE_EXHAUSTED (code 429): Individual quota reached. Resets in 1h' >&2; exit 3", false), Box::new(AgyParser::new(PathBuf::new())), emit).unwrap().wait();
        assert!(!out.exit_ok);
        assert_eq!(out.summary.error.as_ref().unwrap().0, ErrorKind::Quota);
        assert_eq!(out.summary.retry_after_ms, Some(3_600_000));
        assert_eq!(out.summary.ok, Some(false));
        assert!(out.changed.is_none());
    }

    #[test]
    fn cancel_and_timeout_stop_the_process_group() {
        let dir = tempfile::tempdir().unwrap();
        let (emit, _) = collect();
        let h = start(spec(dir.path(), "agy-3", "sleep 30 & sleep 30; wait", false), Box::new(AgyParser::new(PathBuf::new())), emit).unwrap();
        std::thread::sleep(Duration::from_millis(200));
        let t0 = Instant::now();
        h.cancel();
        let out = h.wait();
        assert!(t0.elapsed() < Duration::from_secs(10));
        assert!(out.cancelled);
        assert_eq!(out.summary.ok, Some(false));
        assert_eq!(out.summary.text, "", "no answer text is made up for a stopped run");

        let (emit, _) = collect();
        let mut s = spec(dir.path(), "agy-4", "sleep 30", false);
        s.timeout = Some(Duration::from_millis(300));
        let out = start(s, Box::new(AgyParser::new(PathBuf::new())), emit).unwrap().wait();
        assert!(out.timed_out);
        assert_eq!(out.summary.error.as_ref().unwrap().0, ErrorKind::Timeout);
    }

    #[test]
    fn bad_ids_and_missing_programs() {
        let dir = tempfile::tempdir().unwrap();
        let (emit, _) = collect();
        assert!(start(spec(dir.path(), "../x", "true", true), Box::new(AgyParser::new(PathBuf::new())), emit.clone()).is_err());
        let mut s = spec(dir.path(), "agy-5", "true", true);
        s.exe = PathBuf::from("/nonexistent/agy");
        assert!(start(s, Box::new(AgyParser::new(PathBuf::new())), emit).is_err());
        assert!(mn_claude::baseline::unfinished(dir.path(), "agy-5").is_none(), "baseline discarded when the start fails");
        assert_eq!(run_id(AgentKind::Antigravity, 5, 2), "agy-5-2");
        assert!(mn_claude::baseline::valid_id(&run_id(AgentKind::Codex, u64::MAX, u32::MAX)).is_ok());
    }
}
