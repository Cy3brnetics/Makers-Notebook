//! Runs the [`crate::machine`] with real processes and files.
//!
//! The engine never exits the calling process and never decides to start:
//! [`Engine::start`] and [`Engine::rollback`] are called by the app after the
//! user confirmed, and when a run ends with [`Outcome::Switched`] the app
//! exits itself.
//!
//! Files, all under `<project>/.maker/cache/upgrade/`:
//!
//! | path | what |
//! |---|---|
//! | `previous/` | the build to go back to (`makers-notebook`, `mn-mcp-server`, `meta.json`): during a run the build that is running, afterwards the build before the last successful switch |
//! | `previous.kept/` | during a run: the older saved build, put back as `previous/` when the run does not switch |
//! | `self-test/` | data folders and `result.json` of the self-test child; removed afterwards |
//! | `healthy.json` | written by the new instance once it is up |
//! | `new-instance.log` | standard output and error of the new instance |
//! | `upgrade.log` | everything the last run logged |
//! | `last.json` | how the last run ended |

use crate::boot::{self, BootResult};
use crate::detect::{APP_BIN, BRIDGE_BIN};
use crate::machine::{step, Effect, Event, Illegal, Mode, Outcome, Phase, State};
use crate::store::{self, Target, PREVIOUS, STORE_DIR};
use mn_checks::{Check, Runner, Status};
use std::collections::VecDeque;
use std::ffi::OsString;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const POLL: Duration = Duration::from_millis(50);
/// How long a process gets to end after a polite stop.
const STOP_GRACE: Duration = Duration::from_millis(2000);
/// How long a self-test child gets to exit by itself after it reported.
const EXIT_GRACE: Duration = Duration::from_millis(3000);
/// Log lines kept in memory.
const MAX_LOG: usize = 4000;
/// Lines of the new instance's output shown when it did not come up.
const NEW_LOG_TAIL: usize = 60;

/// Everything one run needs. The app fills it from the detected checkout and
/// the project's `upgrade` config; tests point it at a temporary folder.
#[derive(Debug, Clone)]
pub struct Setup {
    pub root: PathBuf,
    /// Where the app binary lives on disk (the build writes it, the switch starts it).
    pub exe: PathBuf,
    /// Where the bridge binary lives on disk (it may not exist).
    pub bridge: PathBuf,
    /// The file to save as "previous": the image this process runs
    /// (`/proc/self/exe` on Linux, which stays readable after a rebuild).
    pub running_image: PathBuf,
    /// Build command lines, run through the shell in `root`, in order.
    pub commands: Vec<String>,
    /// For each build command.
    pub build_timeout: Duration,
    pub self_test_timeout: Duration,
    pub health_timeout: Duration,
    /// Environment of the build, the self-test child and the new instance.
    pub env: Vec<(OsString, OsString)>,
    /// Arguments and working directory of the new instance.
    pub args: Vec<OsString>,
    pub cwd: PathBuf,
    /// Files copied into the self-test's data folder before it starts:
    /// `(source, path relative to that folder)`. For settings a start depends
    /// on (the rendering mode); a source that does not exist is skipped.
    pub seed: Vec<(PathBuf, PathBuf)>,
}

impl Setup {
    pub fn store(&self) -> PathBuf {
        self.root.join(STORE_DIR)
    }

    pub fn previous(&self) -> PathBuf {
        self.store().join(PREVIOUS)
    }

    pub fn targets(&self) -> Vec<Target> {
        vec![Target { name: APP_BIN.into(), path: self.exe.clone() }, Target { name: BRIDGE_BIN.into(), path: self.bridge.clone() }]
    }
}

/// What a run reports while it happens. Called on the thread that drives the run.
#[derive(Debug, Clone, Copy)]
pub enum Notice<'a> {
    State(&'a State),
    /// `source`: `upgrade` (the engine itself), `build`, `self-test` or `new`.
    Line { source: &'a str, line: &'a str },
}

pub type Sink<'a> = &'a (dyn Fn(Notice<'_>) + Sync);

/// One per app session.
#[derive(Default)]
pub struct Engine {
    state: Mutex<State>,
    setup: Mutex<Option<Setup>>,
    cancel: AtomicBool,
    runner: Runner,
    /// Id of the build command running now.
    building: Mutex<Option<String>>,
    new: Mutex<Option<Child>>,
    new_pid: AtomicU32,
    log: Mutex<VecDeque<String>>,
    log_file: Mutex<Option<std::fs::File>>,
}

/// Signal the process group led by `pid`.
fn signal_group(pid: u32, force: bool) {
    #[cfg(unix)]
    {
        // SAFETY: `kill` takes plain integers and has no memory effects here.
        unsafe {
            libc::kill(-(pid as libc::pid_t), if force { libc::SIGKILL } else { libc::SIGTERM });
        }
    }
    #[cfg(not(unix))]
    {
        let _ = (pid, force);
    }
}

fn wait_exit(child: &mut Child, limit: Duration) -> bool {
    let until = Instant::now() + limit;
    loop {
        match child.try_wait() {
            Ok(Some(_)) | Err(_) => return true,
            Ok(None) if Instant::now() >= until => return false,
            Ok(None) => std::thread::sleep(POLL),
        }
    }
}

/// Stop `child` and everything in its process group: politely, then by force.
fn stop_child(child: &mut Child) {
    let pid = child.id();
    if !matches!(child.try_wait(), Ok(Some(_))) {
        signal_group(pid, false);
        #[cfg(not(unix))]
        let _ = child.kill();
        if !wait_exit(child, STOP_GRACE) {
            let _ = child.kill();
        }
    }
    // Whatever it left behind in its group goes too.
    signal_group(pid, true);
    let _ = child.wait();
}

/// Lines of a child's standard output and error, as they come.
fn line_reader(child: &mut Child) -> Receiver<String> {
    let (tx, rx) = channel();
    let streams: [Option<Box<dyn Read + Send>>; 2] = [child.stdout.take().map(|s| Box::new(s) as _), child.stderr.take().map(|s| Box::new(s) as _)];
    for stream in streams.into_iter().flatten() {
        let tx = tx.clone();
        std::thread::spawn(move || {
            let mut r = BufReader::new(stream);
            loop {
                let mut buf = Vec::new();
                match r.read_until(b'\n', &mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        let line = String::from_utf8_lossy(&buf);
                        if tx.send(line.trim_end_matches(['\n', '\r']).chars().take(2000).collect()).is_err() {
                            break;
                        }
                    }
                }
            }
        });
    }
    rx
}

impl Engine {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn state(&self) -> State {
        self.state.lock().unwrap().clone()
    }

    /// The last `n` log lines of the current (or last) run.
    pub fn log_tail(&self, n: usize) -> Vec<String> {
        let log = self.log.lock().unwrap();
        log.iter().skip(log.len().saturating_sub(n)).cloned().collect()
    }

    /// Process id of the instance the last switch started.
    pub fn new_pid(&self) -> Option<u32> {
        Some(self.new_pid.load(Ordering::SeqCst)).filter(|p| *p != 0)
    }

    /// Rebuild and self-test. Blocks until the run is `Staged` (the new build
    /// passed; call [`Engine::switch`] after saving unsaved work) or
    /// `Finished`. Errors when a run is in progress already.
    pub fn start(&self, setup: Setup, sink: Sink<'_>) -> Result<State, Illegal> {
        let (state, effects) = self.begin(Event::Start, setup)?;
        Ok(self.drive(state, effects, sink))
    }

    /// Exchange the build on disk with the saved one and switch to it. Blocks
    /// until `Finished`. Save unsaved work first.
    pub fn rollback(&self, setup: Setup, sink: Sink<'_>) -> Result<State, Illegal> {
        let (state, effects) = self.begin(Event::Rollback, setup)?;
        Ok(self.drive(state, effects, sink))
    }

    /// Start the tested build and watch it. Blocks until `Finished`: with
    /// [`Outcome::Switched`] the caller exits its process; with anything else
    /// the saved build is back on disk and the caller keeps running.
    pub fn switch(&self, sink: Sink<'_>) -> Result<State, Illegal> {
        let (state, effects) = self.apply(Event::Switch)?;
        Ok(self.drive(state, effects, sink))
    }

    /// Stop the run. While a build, self-test or watch is going on this only
    /// asks (the run ends through its own thread; false when nothing is
    /// running); while `Staged` it restores the saved build before returning.
    pub fn cancel(&self, sink: Sink<'_>) -> bool {
        let staged = {
            let mut guard = self.state.lock().unwrap();
            if !guard.busy() {
                return false;
            }
            self.cancel.store(true, Ordering::SeqCst);
            if guard.phase == Phase::Staged {
                step(&guard, Event::Cancel).ok().inspect(|(s, _)| *guard = s.clone())
            } else {
                None
            }
        };
        match staged {
            Some((state, effects)) => {
                self.drive(state, effects, sink);
            }
            None => {
                if let Some(id) = self.building.lock().unwrap().as_deref() {
                    self.runner.cancel(id);
                }
            }
        }
        true
    }

    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }

    fn apply(&self, event: Event) -> Result<(State, Vec<Effect>), Illegal> {
        let mut guard = self.state.lock().unwrap();
        let (state, effects) = step(&guard, event)?;
        *guard = state.clone();
        Ok((state, effects))
    }

    fn begin(&self, event: Event, setup: Setup) -> Result<(State, Vec<Effect>), Illegal> {
        let mut guard = self.state.lock().unwrap();
        let (state, effects) = step(&guard, event)?;
        *guard = state.clone();
        self.cancel.store(false, Ordering::SeqCst);
        self.new_pid.store(0, Ordering::SeqCst);
        self.log.lock().unwrap().clear();
        let _ = std::fs::create_dir_all(setup.store());
        *self.log_file.lock().unwrap() = std::fs::File::create(setup.store().join("upgrade.log")).ok();
        *self.setup.lock().unwrap() = Some(setup);
        Ok((state, effects))
    }

    fn setup(&self) -> Setup {
        self.setup.lock().unwrap().clone().expect("a run has a setup")
    }

    fn line(&self, sink: Sink<'_>, source: &str, line: &str) {
        let text = if source == "upgrade" { format!("== {line}") } else { format!("[{source}] {line}") };
        {
            let mut log = self.log.lock().unwrap();
            log.push_back(text.clone());
            if log.len() > MAX_LOG {
                log.pop_front();
            }
        }
        if let Some(f) = self.log_file.lock().unwrap().as_mut() {
            let _ = writeln!(f, "{text}");
        }
        sink(Notice::Line { source, line });
    }

    /// Perform effects and feed their events back until the machine waits
    /// (`Staged`) or is done.
    fn drive(&self, mut state: State, mut effects: Vec<Effect>, sink: Sink<'_>) -> State {
        loop {
            sink(Notice::State(&state));
            if state.phase == Phase::Finished {
                self.finish(&state, sink);
            }
            let mut next = None;
            for effect in effects {
                if let Some(event) = self.perform(effect, sink) {
                    next = Some(event);
                }
            }
            // Cancel arrived while the self-test was passing: do not wait for a switch.
            if next.is_none() && state.phase == Phase::Staged && self.cancelled() {
                next = Some(Event::Cancel);
            }
            let Some(event) = next else { return state };
            match self.apply(event) {
                Ok((s, fx)) => {
                    state = s;
                    effects = fx;
                }
                // Someone else moved the machine on (a cancel while staged): they drive it.
                Err(_) => return self.state(),
            }
        }
    }

    fn finish(&self, state: &State, sink: Sink<'_>) {
        let setup = self.setup();
        let words = match state.outcome {
            Some(Outcome::Switched) => "the new instance is healthy; this one exits".to_string(),
            Some(Outcome::Unchanged) => "the build produced the binaries that are already running; nothing to switch to".to_string(),
            Some(o) => format!("stopped: {o:?}{}", state.detail.as_deref().map(|d| format!(" ({d})")).unwrap_or_default()),
            None => "stopped".to_string(),
        };
        self.line(sink, "upgrade", &words);
        match state.restored {
            Some(true) => self.line(sink, "upgrade", "the previous build is back on disk"),
            Some(false) => self.line(sink, "upgrade", "THE PREVIOUS BUILD COULD NOT BE PUT BACK; the files on disk are the new build"),
            None => {}
        }
        if state.mode == Mode::Upgrade {
            if state.outcome == Some(Outcome::Switched) {
                // `previous/` now holds the build that ran until a moment ago.
                store::drop_aside(&setup.previous());
            } else if state.restored != Some(false) {
                // Nothing was switched and the disk is as before: the build one
                // could roll back to before this attempt is the one to keep.
                match store::reinstate(&setup.previous()) {
                    Ok(true) => self.line(sink, "upgrade", "the older saved build is still the one to roll back to"),
                    Ok(false) => {}
                    Err(e) => self.line(sink, "upgrade", &format!("could not keep the older saved build: {e}")),
                }
            }
        }
        let record = serde_json::json!({ "state": state, "finished_ms": crate::now_ms() });
        let _ = std::fs::write(setup.store().join("last.json"), record.to_string());
        if let Some(f) = self.log_file.lock().unwrap().as_mut() {
            let _ = f.flush();
        }
    }

    fn perform(&self, effect: Effect, sink: Sink<'_>) -> Option<Event> {
        let setup = self.setup();
        match effect {
            Effect::SavePrevious => Some(self.save_previous(&setup, sink)),
            Effect::Build => Some(self.build(&setup, sink)),
            Effect::SelfTest => Some(self.self_test(&setup, sink)),
            Effect::Launch => Some(self.launch(&setup, sink)),
            Effect::Watch => Some(self.watch(&setup, sink)),
            Effect::KillNew => {
                self.kill_new(&setup, sink);
                None
            }
            Effect::Restore => {
                self.line(sink, "upgrade", "restoring the previous build");
                Some(match store::restore(&setup.previous(), &setup.targets()) {
                    Ok(names) => {
                        if names.is_empty() {
                            self.line(sink, "upgrade", "the binaries on disk were not changed");
                        }
                        for n in names {
                            self.line(sink, "upgrade", &format!("restored {n}"));
                        }
                        Event::Restored
                    }
                    Err(e) => Event::RestoreFailed(e.to_string()),
                })
            }
            Effect::Swap => {
                self.line(sink, "upgrade", "putting the previous build in place (the current one is kept as the new previous)");
                Some(match store::swap(&setup.previous(), &setup.targets()) {
                    Ok(_) => Event::Swapped,
                    Err(e) => Event::SwapFailed(e.to_string()),
                })
            }
            Effect::SwapBack => {
                self.line(sink, "upgrade", "putting the build that was on disk back");
                Some(match store::swap(&setup.previous(), &setup.targets()) {
                    Ok(_) => Event::Restored,
                    Err(e) => Event::RestoreFailed(e.to_string()),
                })
            }
            Effect::ExitOld => None,
        }
    }

    fn save_previous(&self, setup: &Setup, sink: Sink<'_>) -> Event {
        if self.cancelled() {
            return Event::Cancel;
        }
        self.line(sink, "upgrade", &format!("saving the running build to {}", setup.previous().display()));
        let sources = vec![(APP_BIN.to_string(), setup.running_image.clone()), (BRIDGE_BIN.to_string(), setup.bridge.clone())];
        // An older saved build stays available until this run really switches (see `finish`).
        if let Err(e) = store::set_aside(&setup.previous()) {
            return Event::SaveFailed(format!("cannot move the older saved build aside: {e}"));
        }
        match store::save(&setup.previous(), &sources) {
            Ok(saved) if saved.hash_of(APP_BIN).is_none() => Event::SaveFailed(format!("cannot read the running binary {}", setup.running_image.display())),
            Ok(_) if self.cancelled() => Event::Cancel,
            Ok(_) => Event::Saved,
            Err(e) => Event::SaveFailed(e.to_string()),
        }
    }

    fn build(&self, setup: &Setup, sink: Sink<'_>) -> Event {
        for (i, command) in setup.commands.iter().enumerate() {
            if self.cancelled() {
                return Event::Cancel;
            }
            self.line(sink, "upgrade", &format!("building ({} of {}): {command}", i + 1, setup.commands.len()));
            let id = format!("upgrade-build-{}", i + 1);
            let check = Check { id: id.clone(), label: command.clone(), command: command.clone(), timeout_secs: Some(setup.build_timeout.as_secs().max(1)), ..Check::default() };
            *self.building.lock().unwrap() = Some(id.clone());
            let result = self.runner.run(&setup.root, &check, &setup.env, &|e| match e {
                // A cancel that arrived just before the process existed.
                mn_checks::Event::Started { .. } if self.cancelled() => {
                    self.runner.cancel(&id);
                }
                mn_checks::Event::Line { line, .. } => self.line(sink, "build", line),
                _ => {}
            });
            *self.building.lock().unwrap() = None;
            match result {
                Err(e) => return Event::BuildFailed(e.to_string()),
                Ok(r) => match r.status {
                    Status::Passed => {}
                    Status::Cancelled => return Event::Cancel,
                    Status::TimedOut => return Event::BuildFailed(format!("`{command}` did not finish in {} s", setup.build_timeout.as_secs())),
                    Status::Failed => return Event::BuildFailed(format!("`{command}` failed{}", r.exit_code.map(|c| format!(" (exit code {c})")).unwrap_or_default())),
                    Status::Error => return Event::BuildFailed(r.error.unwrap_or_else(|| format!("`{command}` could not run"))),
                },
            }
        }
        if self.cancelled() {
            return Event::Cancel;
        }
        if !setup.exe.is_file() {
            return Event::BuildFailed(format!("the build did not produce {}", setup.exe.display()));
        }
        let Some(saved) = store::load(&setup.previous()) else {
            return Event::BuildFailed("the saved build disappeared during the build".into());
        };
        // A bridge that did not exist before counts as a change too.
        let new_file = setup.targets().iter().any(|t| t.path.is_file() && saved.hash_of(&t.name).is_none());
        Event::Built { changed: new_file || !store::matches_disk(&saved, &setup.targets()) }
    }

    fn self_test(&self, setup: &Setup, sink: Sink<'_>) -> Event {
        if self.cancelled() {
            return Event::Cancel;
        }
        let dir = setup.store().join("self-test");
        let _ = std::fs::remove_dir_all(&dir);
        let (data, config, result) = (dir.join("data"), dir.join("config"), dir.join("result.json"));
        if let Err(e) = std::fs::create_dir_all(&data).and_then(|_| std::fs::create_dir_all(&config)) {
            return Event::SelfTestFailed(format!("cannot create {}: {e}", dir.display()));
        }
        for (from, to) in &setup.seed {
            let inside = to.components().all(|c| matches!(c, std::path::Component::Normal(_)));
            let to = data.join(to);
            if from.is_file() && inside {
                let _ = to.parent().map(std::fs::create_dir_all);
                let _ = std::fs::copy(from, &to);
            }
        }
        // Its own data folders: the running instance's state is not touched.
        let env = boot::child_env(
            &setup.env,
            &[
                ("XDG_DATA_HOME", data.into_os_string()),
                ("XDG_CONFIG_HOME", config.into_os_string()),
                (boot::ENV_SELF_TEST, result.clone().into_os_string()),
                (boot::ENV_PROJECT, setup.root.clone().into_os_string()),
                (boot::ENV_SELF_TEST_TIMEOUT, setup.self_test_timeout.as_secs().to_string().into()),
            ],
        );
        self.line(sink, "upgrade", &format!("self-test: starting {} (at most {} s)", setup.exe.display(), setup.self_test_timeout.as_secs()));
        let mut cmd = Command::new(&setup.exe);
        cmd.current_dir(&setup.root).env_clear().envs(env).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => return Event::SelfTestFailed(format!("cannot start the new binary: {e}")),
        };
        let lines = line_reader(&mut child);
        let started = Instant::now();
        let verdict = |r: BootResult| {
            for w in &r.warnings {
                self.line(sink, "self-test", &format!("warning: {w}"));
            }
            if r.ok {
                Event::SelfTestPassed
            } else {
                Event::SelfTestFailed(r.error.unwrap_or_else(|| "the new build reported a failed self-test".into()))
            }
        };
        let event = loop {
            for l in lines.try_iter() {
                self.line(sink, "self-test", &l);
            }
            if self.cancelled() {
                break Event::Cancel;
            }
            if let Some(r) = boot::read_result(&result) {
                // It exits by itself after reporting; give it a moment.
                wait_exit(&mut child, EXIT_GRACE);
                break verdict(r);
            }
            match child.try_wait() {
                Ok(Some(status)) => {
                    break match boot::read_result(&result) {
                        Some(r) => verdict(r),
                        None => Event::SelfTestFailed(format!("the new build exited ({status}) before it reported")),
                    };
                }
                Ok(None) => {}
                Err(e) => break Event::SelfTestFailed(format!("lost track of the self-test process: {e}")),
            }
            if started.elapsed() >= setup.self_test_timeout {
                break Event::SelfTestTimedOut;
            }
            std::thread::sleep(POLL);
        };
        stop_child(&mut child);
        for l in lines.try_iter() {
            self.line(sink, "self-test", &l);
        }
        let _ = std::fs::remove_dir_all(&dir);
        match &event {
            Event::SelfTestPassed => self.line(sink, "upgrade", &format!("self-test passed in {:.1} s", started.elapsed().as_secs_f32())),
            Event::SelfTestTimedOut => self.line(sink, "upgrade", &format!("self-test did not finish in {} s", setup.self_test_timeout.as_secs())),
            Event::SelfTestFailed(why) => self.line(sink, "upgrade", &format!("self-test failed: {why}")),
            _ => {}
        }
        event
    }

    fn launch(&self, setup: &Setup, sink: Sink<'_>) -> Event {
        let store = setup.store();
        let marker = store.join("healthy.json");
        let _ = std::fs::remove_file(&marker);
        let out = match std::fs::File::create(store.join("new-instance.log")).and_then(|f| Ok((f.try_clone()?, f))) {
            Ok(pair) => pair,
            Err(e) => return Event::LaunchFailed(format!("cannot write {}: {e}", store.join("new-instance.log").display())),
        };
        let env = boot::child_env(
            &setup.env,
            &[
                (boot::ENV_HEALTH, marker.into_os_string()),
                (boot::ENV_FROM, std::process::id().to_string().into()),
                (boot::ENV_PROJECT, setup.root.clone().into_os_string()),
            ],
        );
        let mut cmd = Command::new(&setup.exe);
        cmd.args(&setup.args).current_dir(&setup.cwd).env_clear().envs(env).stdin(Stdio::null()).stdout(out.0).stderr(out.1);
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            // SAFETY: `setsid` is async-signal-safe and touches no memory of the parent.
            // Its own session: the new instance outlives this process and its terminal.
            unsafe {
                cmd.pre_exec(|| {
                    libc::setsid();
                    Ok(())
                });
            }
        }
        match cmd.spawn() {
            Ok(child) => {
                self.new_pid.store(child.id(), Ordering::SeqCst);
                self.line(sink, "upgrade", &format!("started the new instance (pid {}); waiting up to {} s for it to report healthy", child.id(), setup.health_timeout.as_secs()));
                *self.new.lock().unwrap() = Some(child);
                Event::Launched
            }
            Err(e) => Event::LaunchFailed(format!("cannot start {}: {e}", setup.exe.display())),
        }
    }

    fn watch(&self, setup: &Setup, _sink: Sink<'_>) -> Event {
        let marker = setup.store().join("healthy.json");
        let started = Instant::now();
        loop {
            if self.cancelled() {
                return Event::Cancel;
            }
            let mut guard = self.new.lock().unwrap();
            let Some(child) = guard.as_mut() else { return Event::Unhealthy("the new instance is gone".into()) };
            // Only a report from the process started here counts.
            if let Some(r) = boot::read_result(&marker).filter(|r| r.pid == child.id()) {
                if r.ok {
                    // It is on its own now: forget it without stopping it.
                    guard.take();
                    return Event::Healthy;
                }
                return Event::Unhealthy(r.error.unwrap_or_else(|| "the new instance reported that it is not healthy".into()));
            }
            if let Ok(Some(status)) = child.try_wait() {
                return Event::Unhealthy(format!("the new instance exited ({status}) before it reported healthy"));
            }
            drop(guard);
            if started.elapsed() >= setup.health_timeout {
                return Event::Unhealthy(format!("the new instance did not report healthy within {} s", setup.health_timeout.as_secs()));
            }
            std::thread::sleep(POLL);
        }
    }

    fn kill_new(&self, setup: &Setup, sink: Sink<'_>) {
        let Some(mut child) = self.new.lock().unwrap().take() else { return };
        self.line(sink, "upgrade", &format!("stopping the new instance (pid {})", child.id()));
        stop_child(&mut child);
        let text = std::fs::read(setup.store().join("new-instance.log")).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
        let all: Vec<&str> = text.lines().collect();
        for l in all.iter().skip(all.len().saturating_sub(NEW_LOG_TAIL)) {
            self.line(sink, "new", &l.chars().take(2000).collect::<String>());
        }
    }
}

/// How the last run in this project ended (`last.json`), if any.
pub fn read_last(root: &Path) -> Option<serde_json::Value> {
    serde_json::from_slice(&std::fs::read(root.join(STORE_DIR).join("last.json")).ok()?).ok()
}

/// The whole log of the last run in this project (`upgrade.log`), last `n` lines.
pub fn read_log(root: &Path, n: usize) -> Vec<String> {
    let text = std::fs::read(root.join(STORE_DIR).join("upgrade.log")).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
    let all: Vec<&str> = text.lines().collect();
    all.iter().skip(all.len().saturating_sub(n)).map(|s| s.to_string()).collect()
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::Arc;

    /// A stand-in for the app binary: a shell script that behaves like the
    /// app at start. `mode` picks how it (mis)behaves; `tag` makes its bytes unique.
    fn app_script(tag: &str, mode: &str) -> String {
        let body = match mode {
            // Passes the self-test, reports healthy, keeps running.
            "good" => {
                r#"if [ -n "$MN_SELF_TEST" ]; then
  [ -d "$XDG_DATA_HOME" ] && [ "$MN_BOOT_PROJECT" = "$PWD" ] || exit 9
  [ -f "$XDG_DATA_HOME/app/graphics.json" ] && echo "seeded: $(cat "$XDG_DATA_HOME/app/graphics.json")"
  echo "self-test of $TAG"
  printf '{"ok":true,"pid":%s}' $$ > "$MN_SELF_TEST.tmp" && mv "$MN_SELF_TEST.tmp" "$MN_SELF_TEST"
  exit 0
fi
if [ -n "$MN_UPGRADE_HEALTH" ]; then
  echo "$TAG running, started by $MN_UPGRADE_FROM"
  printf '{"ok":true,"pid":%s}' $$ > "$MN_UPGRADE_HEALTH.tmp" && mv "$MN_UPGRADE_HEALTH.tmp" "$MN_UPGRADE_HEALTH"
fi
exec sleep 60"#
            }
            // The self-test reports a failure.
            "selftest-fails" => {
                r#"if [ -n "$MN_SELF_TEST" ]; then
  printf '{"ok":false,"pid":%s,"error":"the interface did not mount"}' $$ > "$MN_SELF_TEST"
  exit 0
fi
exec sleep 60"#
            }
            // Crashes at start.
            "crashes" => "echo 'panicked at src/lib.rs' >&2\nexit 101",
            // Starts but never reports anything.
            "hangs" => "exec sleep 60",
            // Passes the self-test but never reports healthy.
            "never-healthy" => {
                r#"if [ -n "$MN_SELF_TEST" ]; then printf '{"ok":true,"pid":%s}' $$ > "$MN_SELF_TEST"; exit 0; fi
echo "booting but stuck"
exec sleep 60"#
            }
            // Passes the self-test but exits right after a real start.
            "dies-after-start" => {
                r#"if [ -n "$MN_SELF_TEST" ]; then printf '{"ok":true,"pid":%s}' $$ > "$MN_SELF_TEST"; exit 0; fi
echo "fatal: cannot open display" >&2
exit 3"#
            }
            // Passes the self-test but reports itself unhealthy after a real start.
            "reports-unhealthy" => {
                r#"if [ -n "$MN_SELF_TEST" ]; then printf '{"ok":true,"pid":%s}' $$ > "$MN_SELF_TEST"; exit 0; fi
printf '{"ok":false,"pid":%s,"error":"the project was not opened"}' $$ > "$MN_UPGRADE_HEALTH"
exec sleep 60"#
            }
            other => panic!("unknown mode {other}"),
        };
        format!("#!/bin/sh\nTAG={tag}\n{body}\n")
    }

    struct Lab {
        _dir: tempfile::TempDir,
        root: PathBuf,
        engine: Arc<Engine>,
        notices: Arc<Mutex<Vec<String>>>,
    }

    fn write_exec(path: &Path, text: &str) {
        std::fs::write(path, text).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    impl Lab {
        /// A checkout whose running build is `v1` (a good stand-in) with a bridge.
        fn new() -> Lab {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path().canonicalize().unwrap();
            std::fs::create_dir_all(root.join("target/debug")).unwrap();
            write_exec(&root.join("target/debug").join(APP_BIN), &app_script("v1", "good"));
            write_exec(&root.join("target/debug").join(BRIDGE_BIN), "#!/bin/sh\n# bridge v1\n");
            Lab { _dir: dir, root, engine: Arc::new(Engine::new()), notices: Arc::default() }
        }

        fn exe(&self) -> PathBuf {
            self.root.join("target/debug").join(APP_BIN)
        }

        fn bridge(&self) -> PathBuf {
            self.root.join("target/debug").join(BRIDGE_BIN)
        }

        /// Stage what the "build" will install, and return the build command lines.
        /// Like cargo, the build replaces the files (new inode), it does not write into them.
        fn build_installs(&self, tag: &str, mode: &str) -> Vec<String> {
            write_exec(&self.root.join("next-app"), &app_script(tag, mode));
            write_exec(&self.root.join("next-bridge"), &format!("#!/bin/sh\n# bridge {tag}\n"));
            vec![
                format!("echo compiling {tag} && cp next-app target/debug/{APP_BIN}.new && mv target/debug/{APP_BIN}.new target/debug/{APP_BIN}"),
                format!("cp next-bridge target/debug/{BRIDGE_BIN}.new && mv target/debug/{BRIDGE_BIN}.new target/debug/{BRIDGE_BIN}"),
            ]
        }

        fn setup(&self, commands: Vec<String>) -> Setup {
            Setup {
                root: self.root.clone(),
                exe: self.exe(),
                bridge: self.bridge(),
                running_image: self.exe(),
                commands,
                build_timeout: Duration::from_secs(20),
                self_test_timeout: Duration::from_secs(10),
                health_timeout: Duration::from_secs(10),
                env: std::env::vars_os().collect(),
                args: vec![],
                cwd: self.root.clone(),
                seed: vec![],
            }
        }

        fn sink(&self) -> impl Fn(Notice<'_>) + Sync + '_ {
            |n| {
                let text = match n {
                    Notice::State(s) => format!("state:{:?}", s.phase),
                    Notice::Line { source, line } => format!("{source}:{line}"),
                };
                self.notices.lock().unwrap().push(text);
            }
        }

        fn phases(&self) -> Vec<String> {
            self.notices.lock().unwrap().iter().filter_map(|n| n.strip_prefix("state:").map(str::to_string)).collect()
        }

        fn log(&self) -> String {
            self.engine.log_tail(1000).join("\n")
        }

        fn previous(&self, name: &str) -> Vec<u8> {
            std::fs::read(self.root.join(STORE_DIR).join(PREVIOUS).join(name)).unwrap()
        }

        /// Wait until the engine is in `phase` (it runs on another thread).
        fn wait_for(&self, phase: Phase) {
            let until = Instant::now() + Duration::from_secs(15);
            while self.engine.state().phase != phase {
                assert!(Instant::now() < until, "never reached {phase:?}; at {:?}\n{}", self.engine.state(), self.log());
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    }

    impl Drop for Lab {
        fn drop(&mut self) {
            // Stand-ins that were switched to keep running (`sleep 60`): stop them.
            if let Some(pid) = self.engine.new_pid() {
                signal_group(pid, true);
            }
        }
    }

    fn alive(pid: u32) -> bool {
        // A killed child stays a zombie until reaped, so look at its state.
        std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|s| !s.rsplit(')').next().unwrap_or("").trim_start().starts_with('Z'))
    }

    #[test]
    fn a_good_build_is_tested_staged_and_switched_to() {
        let lab = Lab::new();
        let (old_app, old_bridge) = (std::fs::read(lab.exe()).unwrap(), std::fs::read(lab.bridge()).unwrap());
        let sink = lab.sink();
        let mut setup = lab.setup(lab.build_installs("v2", "good"));
        std::fs::write(lab.root.join("graphics.json"), "{\"safe\":true}").unwrap();
        setup.seed = vec![(lab.root.join("graphics.json"), "app/graphics.json".into()), (lab.root.join("missing.json"), "app/missing.json".into()), (lab.root.join("graphics.json"), "../escape.json".into())];
        let s = lab.engine.start(setup, &sink).unwrap();
        assert_eq!((s.phase, s.outcome), (Phase::Staged, None), "{}", lab.log());
        assert!(lab.log().contains("[self-test] seeded: {\"safe\":true}"), "{}", lab.log());
        assert!(!lab.root.join(STORE_DIR).join("self-test").exists() && !lab.root.join(STORE_DIR).join("escape.json").exists());
        assert!(!lab.log().contains("escape"));
        assert_eq!(lab.phases(), ["Saving", "Building", "SelfTest", "Staged"]);
        // The running build is saved, the new one is on disk, nothing was started yet.
        assert_eq!(lab.previous(APP_BIN), old_app);
        assert_eq!(lab.previous(BRIDGE_BIN), old_bridge);
        assert_eq!(std::fs::read(lab.exe()).unwrap(), app_script("v2", "good").as_bytes());
        assert_eq!(lab.engine.new_pid(), None);
        assert!(lab.log().contains("[build] compiling v2"), "{}", lab.log());
        assert!(lab.log().contains("[self-test] self-test of v2"), "{}", lab.log());
        assert!(!lab.root.join(STORE_DIR).join("self-test").exists(), "the self-test's data folders are removed");

        let s = lab.engine.switch(&sink).unwrap();
        assert_eq!((s.phase, s.outcome, s.restored), (Phase::Finished, Some(Outcome::Switched), None), "{}", lab.log());
        let pid = lab.engine.new_pid().unwrap();
        assert!(alive(pid), "the new instance keeps running after the engine let go of it");
        // It runs in its own session, so it survives the old process and its terminal.
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap();
        let fields: Vec<&str> = stat.rsplit(')').next().unwrap().split_whitespace().collect();
        assert_eq!(fields[3], pid.to_string(), "session id is its own pid");
        let out = std::fs::read_to_string(lab.root.join(STORE_DIR).join("new-instance.log")).unwrap();
        assert_eq!(out.trim(), format!("v2 running, started by {}", std::process::id()));
        // The new build stays on disk, and the old one stays saved for a rollback.
        assert_eq!(std::fs::read(lab.exe()).unwrap(), app_script("v2", "good").as_bytes());
        assert_eq!(lab.previous(APP_BIN), old_app);
        let last = read_last(&lab.root).unwrap();
        assert_eq!(last["state"]["outcome"], "switched");
        assert!(read_log(&lab.root, 500).join("\n").contains("the new instance is healthy"));
    }

    /// Runs `commands` to the end and checks that the old build is back, byte for byte.
    fn expect_failure(lab: &Lab, setup: Setup, outcome: Outcome) -> State {
        let (old_app, old_bridge) = (std::fs::read(lab.exe()).unwrap(), std::fs::read(lab.bridge()).unwrap());
        let sink = lab.sink();
        let mut s = lab.engine.start(setup, &sink).unwrap();
        if s.phase == Phase::Staged {
            s = lab.engine.switch(&sink).unwrap();
        }
        assert_eq!((s.phase, s.outcome, s.restored), (Phase::Finished, Some(outcome), Some(true)), "{}", lab.log());
        assert_eq!(std::fs::read(lab.exe()).unwrap(), old_app, "app binary restored exactly");
        assert_eq!(std::fs::read(lab.bridge()).unwrap(), old_bridge, "bridge binary restored exactly");
        assert_eq!(std::fs::metadata(lab.exe()).unwrap().permissions().mode() & 0o111, 0o111, "still executable");
        assert!(lab.log().contains("the previous build is back on disk"), "{}", lab.log());
        s
    }

    #[test]
    fn a_failed_build_restores_and_starts_nothing() {
        let lab = Lab::new();
        // The first command replaces the app binary, the second fails.
        let mut commands = lab.build_installs("v2", "good");
        commands[1] = "echo 'error[E0308]: mismatched types' >&2; exit 101".into();
        let s = expect_failure(&lab, lab.setup(commands), Outcome::BuildFailed);
        assert!(s.detail.unwrap().contains("exit code 101"));
        assert_eq!(lab.phases(), ["Saving", "Building", "Restoring", "Finished"]);
        assert!(lab.log().contains("[build] error[E0308]: mismatched types"));
        assert!(lab.log().contains("restored makers-notebook"));
        assert_eq!(lab.engine.new_pid(), None);
        assert_eq!(read_last(&lab.root).unwrap()["state"]["outcome"], "build_failed");
    }

    #[test]
    fn a_build_that_times_out_or_produces_nothing_fails() {
        let lab = Lab::new();
        let mut setup = lab.setup(vec!["sleep 30".into()]);
        setup.build_timeout = Duration::from_secs(1);
        let s = expect_failure(&lab, setup, Outcome::BuildFailed);
        assert!(s.detail.unwrap().contains("did not finish in 1 s"));

        let lab = Lab::new();
        let sink = lab.sink();
        let s = lab.engine.start(lab.setup(vec![format!("rm target/debug/{APP_BIN}")]), &sink).unwrap();
        assert_eq!((s.outcome, s.restored), (Some(Outcome::BuildFailed), Some(true)));
        assert!(s.detail.unwrap().contains("did not produce"));
        assert_eq!(std::fs::read(lab.exe()).unwrap(), app_script("v1", "good").as_bytes());
    }

    #[test]
    fn a_failed_self_test_restores_and_never_switches() {
        for (mode, needle) in [("selftest-fails", "the interface did not mount"), ("crashes", "before it reported")] {
            let lab = Lab::new();
            let s = expect_failure(&lab, lab.setup(lab.build_installs("v2", mode)), Outcome::SelfTestFailed);
            assert!(s.detail.unwrap().contains(needle), "{mode}");
            assert_eq!(lab.phases(), ["Saving", "Building", "SelfTest", "Restoring", "Finished"], "{mode}");
            assert_eq!(lab.engine.new_pid(), None, "{mode}");
            // Switching is refused afterwards.
            let sink = lab.sink();
            assert!(lab.engine.switch(&sink).is_err());
        }
        // What a crashing build printed is in the log.
        let lab = Lab::new();
        expect_failure(&lab, lab.setup(lab.build_installs("v2", "crashes")), Outcome::SelfTestFailed);
        assert!(lab.log().contains("[self-test] panicked at src/lib.rs"), "{}", lab.log());
    }

    #[test]
    fn a_self_test_that_hangs_times_out_and_is_killed() {
        let lab = Lab::new();
        let mut setup = lab.setup(lab.build_installs("v2", "hangs"));
        setup.self_test_timeout = Duration::from_secs(1);
        let started = Instant::now();
        expect_failure(&lab, setup, Outcome::SelfTestTimedOut);
        assert!(started.elapsed() < Duration::from_secs(8), "took {:?}", started.elapsed());
        assert!(lab.log().contains("self-test did not finish in 1 s"));
        // The hung child is gone.
        let left = std::process::Command::new("pgrep").args(["-f", &lab.exe().to_string_lossy()]).output().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default();
        assert_eq!(left, "", "self-test child still running");
    }

    #[test]
    fn a_new_instance_that_never_reports_healthy_is_killed_and_rolled_back() {
        let lab = Lab::new();
        let mut setup = lab.setup(lab.build_installs("v2", "never-healthy"));
        setup.health_timeout = Duration::from_secs(1);
        let s = expect_failure(&lab, setup, Outcome::Unhealthy);
        assert!(s.detail.unwrap().contains("did not report healthy within 1 s"));
        assert_eq!(lab.phases(), ["Saving", "Building", "SelfTest", "Staged", "Switching", "Watching", "Restoring", "Finished"]);
        let pid = lab.engine.new_pid().unwrap();
        assert!(!alive(pid), "the new instance was stopped");
        assert!(lab.log().contains("[new] booting but stuck"), "its output is shown: {}", lab.log());
    }

    #[test]
    fn a_new_instance_that_exits_or_reports_unhealthy_is_rolled_back_at_once() {
        for (mode, needle, logged) in [("dies-after-start", "exited", "[new] fatal: cannot open display"), ("reports-unhealthy", "the project was not opened", "stopping the new instance")] {
            let lab = Lab::new();
            let started = Instant::now();
            let s = expect_failure(&lab, lab.setup(lab.build_installs("v2", mode)), Outcome::Unhealthy);
            assert!(s.detail.unwrap().contains(needle), "{mode}");
            assert!(started.elapsed() < Duration::from_secs(8), "{mode}: does not wait for the timeout");
            assert!(lab.log().contains(logged), "{mode}: {}", lab.log());
            assert!(!alive(lab.engine.new_pid().unwrap()), "{mode}");
        }
    }

    #[test]
    fn a_stale_health_marker_from_another_process_does_not_count() {
        let lab = Lab::new();
        let mut setup = lab.setup(lab.build_installs("v2", "never-healthy"));
        setup.health_timeout = Duration::from_secs(1);
        let sink = lab.sink();
        assert_eq!(lab.engine.start(setup, &sink).unwrap().phase, Phase::Staged);
        // Something writes a marker with a different pid while the watch runs.
        let marker = lab.root.join(STORE_DIR).join("healthy.json");
        let writer = std::thread::spawn(move || {
            for _ in 0..40 {
                let _ = boot::write_result(&marker, &BootResult { ok: true, pid: 1, error: None, warnings: vec![] });
                std::thread::sleep(Duration::from_millis(20));
            }
        });
        let s = lab.engine.switch(&sink).unwrap();
        writer.join().unwrap();
        assert_eq!((s.outcome, s.restored), (Some(Outcome::Unhealthy), Some(true)));
    }

    #[test]
    fn an_unchanged_build_ends_without_a_restart() {
        let lab = Lab::new();
        let sink = lab.sink();
        let s = lab.engine.start(lab.setup(vec!["echo 'Finished dev profile'".into()]), &sink).unwrap();
        assert_eq!((s.phase, s.outcome, s.restored), (Phase::Finished, Some(Outcome::Unchanged), None));
        assert_eq!(lab.phases(), ["Saving", "Building", "Finished"]);
        assert!(lab.engine.switch(&sink).is_err());
        assert_eq!(lab.engine.new_pid(), None);

        // The running image is older than what is on disk (someone built in a
        // terminal already): that is a change, even when the build does nothing.
        let lab = Lab::new();
        let mut setup = lab.setup(vec!["true".into()]);
        write_exec(&lab.root.join("running-image"), &app_script("v0", "good"));
        setup.running_image = lab.root.join("running-image");
        let sink = lab.sink();
        let s = lab.engine.start(setup, &sink).unwrap();
        assert_eq!(s.phase, Phase::Staged, "{}", lab.log());
        // Cancelling here restores the running image's bytes to disk.
        assert!(lab.engine.cancel(&sink));
        assert_eq!(std::fs::read(lab.exe()).unwrap(), app_script("v0", "good").as_bytes());
    }

    #[test]
    fn a_second_start_while_one_runs_is_refused() {
        let lab = Lab::new();
        let engine = lab.engine.clone();
        let setup = lab.setup(vec!["sleep 30".into()]);
        let run = std::thread::spawn(move || engine.start(setup, &|_| {}).unwrap());
        lab.wait_for(Phase::Building);
        let sink = lab.sink();
        for attempt in [lab.engine.start(lab.setup(vec!["true".into()]), &sink), lab.engine.rollback(lab.setup(vec![]), &sink)] {
            assert!(attempt.unwrap_err().to_string().contains("already in progress"));
        }
        assert!(lab.engine.switch(&sink).is_err(), "nothing is staged");
        assert!(lab.engine.cancel(&sink));
        let s = run.join().unwrap();
        assert_eq!((s.outcome, s.restored), (Some(Outcome::Cancelled), Some(true)));
        // Once it ended, the next one may start.
        assert_eq!(lab.engine.start(lab.setup(vec!["true".into()]), &sink).unwrap().outcome, Some(Outcome::Unchanged));
    }

    #[test]
    fn cancel_during_the_build_stops_it_and_restores() {
        let lab = Lab::new();
        let old = std::fs::read(lab.exe()).unwrap();
        // The build replaces the binary, then keeps going for a long time.
        let mut commands = lab.build_installs("v2", "good");
        commands[1] = "echo linking; sleep 30".into();
        let engine = lab.engine.clone();
        let setup = lab.setup(commands);
        let run = std::thread::spawn(move || engine.start(setup, &|_| {}).unwrap());
        let until = Instant::now() + Duration::from_secs(10);
        while !lab.log().contains("[build] linking") {
            assert!(Instant::now() < until, "{}", lab.log());
            std::thread::sleep(Duration::from_millis(10));
        }
        let started = Instant::now();
        assert!(lab.engine.cancel(&|_| {}));
        let s = run.join().unwrap();
        assert!(started.elapsed() < Duration::from_secs(8));
        assert_eq!((s.phase, s.outcome, s.restored), (Phase::Finished, Some(Outcome::Cancelled), Some(true)));
        assert_eq!(std::fs::read(lab.exe()).unwrap(), old);
        assert!(!lab.engine.cancel(&|_| {}), "nothing to cancel afterwards");
    }

    #[test]
    fn cancel_during_the_self_test_kills_the_child_and_restores() {
        let lab = Lab::new();
        let old = std::fs::read(lab.exe()).unwrap();
        let engine = lab.engine.clone();
        let setup = lab.setup(lab.build_installs("v2", "hangs"));
        let run = std::thread::spawn(move || engine.start(setup, &|_| {}).unwrap());
        lab.wait_for(Phase::SelfTest);
        std::thread::sleep(Duration::from_millis(150));
        assert!(lab.engine.cancel(&|_| {}));
        let s = run.join().unwrap();
        assert_eq!((s.outcome, s.restored), (Some(Outcome::Cancelled), Some(true)));
        assert_eq!(std::fs::read(lab.exe()).unwrap(), old);
    }

    #[test]
    fn cancel_while_staged_restores_before_it_returns() {
        let lab = Lab::new();
        let old = std::fs::read(lab.exe()).unwrap();
        let sink = lab.sink();
        assert_eq!(lab.engine.start(lab.setup(lab.build_installs("v2", "good")), &sink).unwrap().phase, Phase::Staged);
        assert!(lab.engine.cancel(&sink));
        let s = lab.engine.state();
        assert_eq!((s.phase, s.outcome, s.restored), (Phase::Finished, Some(Outcome::Cancelled), Some(true)));
        assert_eq!(std::fs::read(lab.exe()).unwrap(), old);
        assert!(lab.engine.switch(&sink).is_err(), "a cancelled build cannot be switched to");
        assert_eq!(lab.engine.new_pid(), None);
    }

    #[test]
    fn cancel_while_watching_kills_the_new_instance_and_restores() {
        let lab = Lab::new();
        let old = std::fs::read(lab.exe()).unwrap();
        let mut setup = lab.setup(lab.build_installs("v2", "never-healthy"));
        setup.health_timeout = Duration::from_secs(30);
        assert_eq!(lab.engine.start(setup, &|_| {}).unwrap().phase, Phase::Staged);
        let engine = lab.engine.clone();
        let run = std::thread::spawn(move || engine.switch(&|_| {}).unwrap());
        lab.wait_for(Phase::Watching);
        let pid = lab.engine.new_pid().unwrap();
        assert!(alive(pid));
        assert!(lab.engine.cancel(&|_| {}));
        let s = run.join().unwrap();
        assert_eq!((s.outcome, s.restored), (Some(Outcome::Cancelled), Some(true)));
        assert!(!alive(pid));
        assert_eq!(std::fs::read(lab.exe()).unwrap(), old);
    }

    #[test]
    fn cancel_before_anything_ran_and_when_idle() {
        let lab = Lab::new();
        let sink = lab.sink();
        assert!(!lab.engine.cancel(&sink), "idle: nothing to cancel");
        assert_eq!(lab.engine.state().phase, Phase::Idle);
    }

    #[test]
    fn the_saved_build_can_be_rolled_back_to_and_forward_again() {
        let lab = Lab::new();
        let v1 = std::fs::read(lab.exe()).unwrap();
        let v1_bridge = std::fs::read(lab.bridge()).unwrap();
        let sink = lab.sink();
        // Upgrade v1 → v2.
        assert_eq!(lab.engine.start(lab.setup(lab.build_installs("v2", "good")), &sink).unwrap().phase, Phase::Staged);
        assert_eq!(lab.engine.switch(&sink).unwrap().outcome, Some(Outcome::Switched));
        let v2 = std::fs::read(lab.exe()).unwrap();
        let v2_pid = lab.engine.new_pid().unwrap();

        // "v2" (a fresh engine, as in the new process) rolls back to v1.
        let engine = Engine::new();
        let s = engine.rollback(lab.setup(vec![]), &sink).unwrap();
        assert_eq!((s.phase, s.mode, s.outcome), (Phase::Finished, Mode::Rollback, Some(Outcome::Switched)), "{}", engine.log_tail(100).join("\n"));
        assert_eq!(std::fs::read(lab.exe()).unwrap(), v1, "the previous app binary is back, byte for byte");
        assert_eq!(std::fs::read(lab.bridge()).unwrap(), v1_bridge);
        assert_eq!(lab.previous(APP_BIN), v2, "and the build that was replaced is now the saved one");
        let v1_pid = engine.new_pid().unwrap();
        assert!(alive(v1_pid));

        // And forward again: the same button undoes the rollback.
        let engine2 = Engine::new();
        assert_eq!(engine2.rollback(lab.setup(vec![]), &sink).unwrap().outcome, Some(Outcome::Switched));
        assert_eq!(std::fs::read(lab.exe()).unwrap(), v2);
        assert_eq!(lab.previous(APP_BIN), v1);
        for pid in [v2_pid, v1_pid, engine2.new_pid().unwrap()] {
            signal_group(pid, true);
        }
    }

    #[test]
    fn an_attempt_that_does_not_switch_keeps_the_older_build_to_roll_back_to() {
        let lab = Lab::new();
        let v1 = std::fs::read(lab.exe()).unwrap();
        let sink = lab.sink();
        // v1 → v2: previous is v1.
        assert_eq!(lab.engine.start(lab.setup(lab.build_installs("v2", "good")), &sink).unwrap().phase, Phase::Staged);
        assert_eq!(lab.engine.switch(&sink).unwrap().outcome, Some(Outcome::Switched));
        let v2 = std::fs::read(lab.exe()).unwrap();
        signal_group(lab.engine.new_pid().unwrap(), true);
        assert_eq!(lab.previous(APP_BIN), v1);

        // Running v2 now. A failed build, a failed self-test, an unchanged
        // build and a cancel all leave v1 as the build to roll back to.
        let attempts: [(Vec<String>, Outcome); 3] = [
            (vec!["exit 1".into()], Outcome::BuildFailed),
            (lab.build_installs("v3", "selftest-fails"), Outcome::SelfTestFailed),
            (vec!["true".into()], Outcome::Unchanged),
        ];
        for (commands, outcome) in attempts {
            let engine = Engine::new();
            let s = engine.start(lab.setup(commands), &sink).unwrap();
            assert_eq!(s.outcome, Some(outcome));
            assert_eq!(std::fs::read(lab.exe()).unwrap(), v2, "{outcome:?}: disk is the running build");
            assert_eq!(lab.previous(APP_BIN), v1, "{outcome:?}: the older build is still saved");
            assert!(!lab.root.join(STORE_DIR).join("previous.kept").exists());
        }
        let engine = Engine::new();
        assert_eq!(engine.start(lab.setup(lab.build_installs("v3", "good")), &sink).unwrap().phase, Phase::Staged);
        assert_eq!(lab.previous(APP_BIN), v2, "while staged, previous is what restore needs");
        assert!(engine.cancel(&sink));
        assert_eq!((std::fs::read(lab.exe()).unwrap(), lab.previous(APP_BIN)), (v2.clone(), v1.clone()));

        // A switch to v3 makes v2 the previous build and forgets v1.
        let engine = Engine::new();
        assert_eq!(engine.start(lab.setup(lab.build_installs("v3", "good")), &sink).unwrap().phase, Phase::Staged);
        assert_eq!(engine.switch(&sink).unwrap().outcome, Some(Outcome::Switched));
        signal_group(engine.new_pid().unwrap(), true);
        assert_eq!(lab.previous(APP_BIN), v2);
        assert!(!lab.root.join(STORE_DIR).join("previous.kept").exists());
    }

    #[test]
    fn a_rollback_to_a_build_that_does_not_come_up_is_undone() {
        let lab = Lab::new();
        let sink = lab.sink();
        // The saved build is one that never reports healthy; a good one is on disk.
        write_exec(&lab.exe(), &app_script("v0", "never-healthy"));
        store::save(&lab.setup(vec![]).previous(), &[(APP_BIN.to_string(), lab.exe()), (BRIDGE_BIN.to_string(), lab.bridge())]).unwrap();
        write_exec(&lab.exe(), &app_script("v1", "good"));
        let (disk, saved) = (std::fs::read(lab.exe()).unwrap(), lab.previous(APP_BIN));

        let mut setup = lab.setup(vec![]);
        setup.health_timeout = Duration::from_secs(1);
        let s = lab.engine.rollback(setup, &sink).unwrap();
        assert_eq!((s.outcome, s.restored, s.mode), (Some(Outcome::Unhealthy), Some(true), Mode::Rollback), "{}", lab.log());
        assert_eq!(lab.phases(), ["Swapping", "Switching", "Watching", "Restoring", "Finished"]);
        assert_eq!(std::fs::read(lab.exe()).unwrap(), disk, "the build that was on disk is back");
        assert_eq!(lab.previous(APP_BIN), saved, "and the saved one is saved again");
        assert!(!alive(lab.engine.new_pid().unwrap()));
    }

    #[test]
    fn a_rollback_without_a_saved_build_changes_nothing() {
        let lab = Lab::new();
        let disk = std::fs::read(lab.exe()).unwrap();
        let sink = lab.sink();
        let s = lab.engine.rollback(lab.setup(vec![]), &sink).unwrap();
        assert_eq!((s.phase, s.outcome, s.restored), (Phase::Finished, Some(Outcome::RollbackFailed), None));
        assert!(s.detail.unwrap().contains("no previous build"));
        // Saved build identical to the one on disk: nothing to go back to either.
        store::save(&lab.setup(vec![]).previous(), &[(APP_BIN.to_string(), lab.exe()), (BRIDGE_BIN.to_string(), lab.bridge())]).unwrap();
        let s = lab.engine.rollback(lab.setup(vec![]), &sink).unwrap();
        assert_eq!(s.outcome, Some(Outcome::RollbackFailed));
        assert!(s.detail.unwrap().contains("already"));
        assert_eq!(std::fs::read(lab.exe()).unwrap(), disk);
        assert_eq!(lab.engine.new_pid(), None);
    }

    #[test]
    fn a_running_binary_that_cannot_be_saved_stops_before_the_build() {
        let lab = Lab::new();
        let mut setup = lab.setup(vec!["touch built-anyway".into()]);
        setup.running_image = lab.root.join("gone");
        let sink = lab.sink();
        let s = lab.engine.start(setup, &sink).unwrap();
        assert_eq!((s.phase, s.outcome, s.restored), (Phase::Finished, Some(Outcome::SaveFailed), None));
        assert!(!lab.root.join("built-anyway").exists(), "the build never ran");
    }

    #[test]
    fn children_get_the_given_environment_without_boot_variables() {
        let lab = Lab::new();
        let mut setup = lab.setup(vec!["env > build-env.txt".into()]);
        setup.env = vec![("PATH".into(), std::env::var_os("PATH").unwrap()), ("MN_UPGRADE_HEALTH".into(), "/stale".into()), ("KEEP_ME".into(), "1".into())];
        let sink = lab.sink();
        lab.engine.start(setup, &sink).unwrap();
        let env = std::fs::read_to_string(lab.root.join("build-env.txt")).unwrap();
        assert!(env.contains("KEEP_ME=1"));
        assert!(!env.lines().any(|l| l.starts_with("CLAUDE_TEST_MARKER")), "only what the caller passed");
    }
}
