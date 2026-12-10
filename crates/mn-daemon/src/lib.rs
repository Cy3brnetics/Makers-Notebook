//! # mn-daemon (`blade-daemon`)
//!
//! BLADE's always-on service. It keeps working while the window is closed:
//!
//! - scheduled flows ([`flows`], mn-flow's executor; unattended rules apply);
//! - the heartbeat ([`heartbeat`]): rule-based checks, no model;
//! - the morning briefing when the app is closed ([`briefing`]);
//! - the manager tick, which can run named checks and start agent CLIs the
//!   user allowed while the window is closed ([`manager`]);
//! - phone channels ([`channels`], mn-channels): Telegram, Matrix, Signal
//!   and an email digest.
//!
//! The desktop app attaches over loopback HTTP with a per-user token file
//! (`<data>/daemon/token`, mode 0600; port in `<data>/daemon/daemon.json`).
//! While attached, UI-facing work (briefings, phone pushes for
//! observations, chat) is left to the app; the daemon keeps running flows
//! and the heartbeat, and the app pulls the daemon's observations.
//!
//! Writes to a project (plans, files) hold the project's single-writer lock
//! ([`lock`]), shared with the app.

pub mod api;
pub mod briefing;
pub mod channels;
pub mod client;
pub mod edits;
pub mod flows;
pub mod heartbeat;
pub mod host;
pub mod lock;
pub mod manager;
pub mod outbox;
pub mod pending;
pub mod plans;
pub mod settings;
pub mod sources;
pub mod stt;

use mn_assistant::ambient::ObsKind;
use mn_assistant::constitution::{self, Context, Origin, Proposal, Settings, Verdict};
use mn_assistant::Now;
use pending::{Status, What};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeSet, HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub fn now_ms() -> u64 {
    mn_channels::driver::now_ms()
}

/// The last few lines of a process's error output, for one-line reports.
pub fn clip_tail(s: &str) -> String {
    let t: Vec<&str> = s.trim().lines().rev().take(3).collect();
    let line = t.into_iter().rev().collect::<Vec<_>>().join(" ");
    if line.is_empty() {
        "the run failed".into()
    } else {
        mn_channels::clip(&line, 200)
    }
}

/// Runtime options. Most users only set `data_dir`; the rest exist for tests.
#[derive(Debug, Clone)]
pub struct Config {
    pub data_dir: PathBuf,
    /// Main loop tick.
    pub tick_ms: u64,
    /// Heartbeat interval; `None` = `heartbeat_minutes` from config.json.
    pub heartbeat_ms: Option<u64>,
    /// How often schedules are checked.
    pub flow_ms: u64,
    /// On the first schedule check, also fire schedules due this far back.
    pub schedule_catchup_secs: u64,
    /// An attached app that has not pinged for this long counts as gone.
    pub attach_ttl_ms: u64,
    /// Telegram API base (tests point it at a mock).
    pub telegram_base: Option<String>,
    pub telegram_poll_secs: u64,
    /// Projects in addition to config.json's.
    pub extra_projects: Vec<PathBuf>,
    /// Channels only (the app runs this in-process when no daemon is
    /// running): no flows, heartbeat or briefings, no daemon.json.
    pub embedded: bool,
}

impl Config {
    pub fn new(data_dir: &Path) -> Self {
        Config {
            data_dir: data_dir.to_path_buf(),
            tick_ms: 1000,
            heartbeat_ms: None,
            flow_ms: 20_000,
            schedule_catchup_secs: 0,
            attach_ttl_ms: 90_000,
            telegram_base: None,
            telegram_poll_secs: 25,
            extra_projects: vec![],
            embedded: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Attach {
    pub client: String,
    pub project: Option<String>,
    pub since_ms: u64,
    pub last_ping_ms: u64,
}

/// What the attached app reported (check results, devices, nodes).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Reports {
    pub checks: Vec<heartbeat::CheckStatus>,
    pub devices: Vec<String>,
    pub nodes: Vec<heartbeat::NodeStatus>,
}

/// Free-text phone messages waiting for the attached app's chat.
#[derive(Default)]
pub struct ChatBridge {
    jobs: Mutex<VecDeque<(u64, mn_channels::ChatRequest)>>,
    replies: Mutex<HashMap<u64, String>>,
    cv: Condvar,
    next: AtomicU64,
}

impl ChatBridge {
    pub fn ask(&self, req: mn_channels::ChatRequest, wait: Duration) -> Option<String> {
        let id = self.next.fetch_add(1, Ordering::SeqCst) + 1;
        self.jobs.lock().unwrap().push_back((id, req));
        let mut g = self.replies.lock().unwrap();
        let deadline = std::time::Instant::now() + wait;
        loop {
            if let Some(r) = g.remove(&id) {
                return Some(r);
            }
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            if left.is_zero() {
                self.jobs.lock().unwrap().retain(|j| j.0 != id);
                return None;
            }
            g = self.cv.wait_timeout(g, left).unwrap().0;
        }
    }

    pub fn next_job(&self) -> Option<(u64, mn_channels::ChatRequest)> {
        self.jobs.lock().unwrap().pop_front()
    }

    pub fn reply(&self, id: u64, text: String) {
        self.replies.lock().unwrap().insert(id, text);
        self.cv.notify_all();
    }
}

pub struct Inner {
    pub cfg: Config,
    pub file: Mutex<settings::FileConfig>,
    pub started_ms: u64,
    pub token: String,
    pub port: AtomicU16,
    pub attached: Mutex<Option<Attach>>,
    pub pending: Mutex<pending::Pending>,
    pub outbox: Mutex<outbox::Outbox>,
    pub heartbeat: Mutex<heartbeat::Heartbeat>,
    pub reports: Mutex<Reports>,
    pub flow_runs: AtomicU64,
    pub flow_last_tick: Mutex<Option<chrono::NaiveDateTime>>,
    pub flows_running: Mutex<BTreeSet<String>>,
    pub channels: channels::ChannelService,
    pub matrix: channels::ChannelService,
    pub signal: channels::ChannelService,
    pub email: channels::EmailService,
    pub chat: ChatBridge,
    pub manager: Mutex<Option<Box<dyn manager::ManagerHook>>>,
    pub manager_ticks: AtomicU64,
    pub manager_seen: Mutex<BTreeSet<String>>,
    pub stop: Arc<AtomicBool>,
    pub briefing_day: Mutex<Option<String>>,
}

impl Inner {
    pub fn data(&self) -> &Path {
        &self.cfg.data_dir
    }

    pub fn dir(&self) -> PathBuf {
        settings::daemon_dir(&self.cfg.data_dir)
    }

    /// The app is open (an embedded daemon runs inside the app, so always).
    pub fn is_attached(&self) -> bool {
        self.cfg.embedded || self.attached.lock().unwrap().is_some()
    }

    pub fn projects(&self) -> Vec<PathBuf> {
        let mut v = self.file.lock().unwrap().projects.clone();
        for p in &self.cfg.extra_projects {
            if !v.contains(p) {
                v.push(p.clone());
            }
        }
        v
    }

    /// The constitution settings in force now (autonomy capped while closed).
    pub fn settings(&self) -> Settings {
        let cap = self.file.lock().unwrap().closed_autonomy;
        settings::effective(&settings::assistant_settings(self.data()), cap, self.is_attached())
    }

    /// Record an observation; push it to the phone when the app is closed
    /// and the constitution's notify rules (quiet hours) allow it.
    pub fn observe(&self, kind: ObsKind, subject: &str) {
        let urgency = kind.urgency();
        let o = self.outbox.lock().unwrap().push(kind.clone(), subject, now_ms());
        if urgency >= mn_assistant::Urgency::Normal {
            // The digest is not an interruption: it collects everything that mattered.
            self.email.push(&o.summary);
        }
        let services = [&self.channels, &self.matrix, &self.signal];
        if self.is_attached() || urgency < mn_assistant::Urgency::Normal || !services.iter().any(|c| c.running()) {
            return;
        }
        let s = self.settings();
        let now = Now { unix: now_ms() / 1000, utc_offset_secs: chrono::Local::now().offset().local_minus_utc() };
        let p = Proposal::Notify { kind: kind.key().to_string(), urgency };
        if constitution::review(&p, &Context::new(&s, now, Origin::Proactive)) == Verdict::Allow {
            self.broadcast(&o.summary);
        }
    }

    /// Send a text to every paired phone on every running channel.
    pub fn broadcast(&self, text: &str) -> usize {
        [&self.channels, &self.matrix, &self.signal].iter().filter(|c| c.running()).map(|c| c.broadcast(text)).sum()
    }

    /// The channel service for `telegram`, `matrix` or `signal`.
    pub fn service(&self, kind: &str) -> Option<&channels::ChannelService> {
        match kind {
            "telegram" | "" => Some(&self.channels),
            "matrix" => Some(&self.matrix),
            "signal" => Some(&self.signal),
            _ => None,
        }
    }

    /// A project file edit from a flow or the manager. Returns a plain sentence.
    pub fn propose_edit(&self, project: &Path, rel: &str, content: &str, append: bool, origin: &str) -> Result<String, String> {
        let s = self.settings();
        match edits::decide(project, rel, content, append, &s, now_ms(), "blade-daemon") {
            edits::Decision::Applied(m) => {
                // Done without asking (Delegate): say so (`persona::autonomous_note`).
                let note = mn_assistant::persona::autonomous_note(s.autonomy);
                self.observe(ObsKind::TaskDone { task: format!("{origin}: {m} {note}"), secs: 0, ok: true }, rel);
                Ok(m)
            }
            edits::Decision::Ask(why) => {
                let summary = format!("{} {rel}", if append { "append to" } else { "write" });
                let n = self.pending.lock().unwrap().add(&project.to_string_lossy(), What::Edit { path: rel.into(), content: content.into(), append }, &summary, origin, now_ms());
                self.observe(ObsKind::PlanStepWaiting { plan: "approvals".into(), step: format!("item {n}: {summary} ({why})") }, "approvals");
                Ok(format!("Waiting for approval as item {n}."))
            }
            edits::Decision::Refused(why) => Err(why),
        }
    }

    pub fn describe_item(&self, n: u32, approve: bool) -> Result<String, String> {
        let g = self.pending.lock().unwrap();
        let it = g.get(n).ok_or_else(|| format!("There is no waiting item {n}."))?;
        if it.status != Status::Waiting {
            return Err(format!("Item {n} was already handled."));
        }
        Ok(format!("{} item {n}: {} (from {}).", if approve { "Approve" } else { "Deny" }, it.summary, it.origin))
    }

    /// Approve item `n`: apply the edit, resume the flow, or mark a tool call
    /// approved for the app to run.
    pub fn approve(&self, n: u32) -> Result<String, String> {
        let it = {
            let g = self.pending.lock().unwrap();
            g.get(n).cloned().ok_or_else(|| format!("There is no waiting item {n}."))?
        };
        if it.status != Status::Waiting {
            return Err(format!("Item {n} was already handled."));
        }
        let project = PathBuf::from(&it.project);
        let r = match &it.what {
            What::Edit { path, content, append } => edits::apply(&project, path, content, *append, "blade-daemon"),
            What::FlowWait { flow_path, run_id, .. } => flows::answer(self, &project, flow_path, run_id, true),
            What::Tool { name, .. } => Ok(format!("Approved. The app runs {name} when it is open.")),
            What::Message { channel, recipient, text } => self.send_approved(channel, recipient, text),
        };
        let mut g = self.pending.lock().unwrap();
        match &r {
            Ok(m) => {
                let st = if matches!(it.what, What::Tool { .. }) { Status::Approved } else { Status::Applied };
                g.set(n, st, Some(m.clone()), now_ms())?;
            }
            Err(e) => g.set(n, Status::Failed, Some(e.clone()), now_ms())?,
        }
        r.map(|m| format!("Item {n}: {m}"))
    }

    pub fn deny(&self, n: u32) -> Result<String, String> {
        let it = self.pending.lock().unwrap().get(n).cloned().ok_or_else(|| format!("There is no waiting item {n}."))?;
        if it.status != Status::Waiting {
            return Err(format!("Item {n} was already handled."));
        }
        if let What::FlowWait { flow_path, run_id, .. } = &it.what {
            let _ = flows::answer(self, Path::new(&it.project), flow_path, run_id, false);
        }
        if let What::Message { channel, .. } = &it.what {
            if channel == "email" {
                self.email.denied();
            }
        }
        self.pending.lock().unwrap().set(n, Status::Denied, None, now_ms())?;
        Ok(format!("Item {n} denied. Nothing was changed."))
    }

    /// A message to someone else that the user just approved: send it with
    /// a live confirmation bound to that exact message.
    fn send_approved(&self, channel: &str, recipient: &str, text: &str) -> Result<String, String> {
        match channel {
            "email" => {
                let p = channels::digest_proposal(recipient, text);
                let now = Now { unix: now_ms() / 1000, utc_offset_secs: chrono::Local::now().offset().local_minus_utc() };
                let c = constitution::Confirmation::from_user(&p, now);
                self.email.flush(self, true, Some(&c))
            }
            other => Err(format!("no approved-message path for {other}")),
        }
    }

    pub fn status_json(&self) -> Value {
        let hb = self.heartbeat.lock().unwrap();
        json!({
            "version": VERSION,
            "pid": std::process::id(),
            "started_ms": self.started_ms,
            "embedded": self.cfg.embedded,
            "attached": *self.attached.lock().unwrap(),
            "heartbeat_beats": hb.beats,
            "findings": hb.last,
            "flow_runs": self.flow_runs.load(Ordering::Relaxed),
            "manager": { "plugged_in": self.manager.lock().unwrap().is_some(), "ticks": self.manager_ticks.load(Ordering::Relaxed) },
            "pending": self.pending.lock().unwrap().waiting(),
            "projects": self.projects(),
            "autonomy": self.settings().autonomy,
            "observations": self.outbox.lock().unwrap().last_seq(),
            "telegram": self.channels.view(now_ms()),
            "matrix": self.matrix.view(now_ms()),
            "signal": self.signal.view(now_ms()),
            "email": self.email.view(),
            "workers": manager::closed_workers_view(self),
        })
    }

    fn expire_attach(&self) {
        let mut g = self.attached.lock().unwrap();
        if g.as_ref().is_some_and(|a| now_ms().saturating_sub(a.last_ping_ms) > self.cfg.attach_ttl_ms) {
            *g = None;
        }
    }
}

/// A running daemon.
pub struct Daemon {
    pub inner: Arc<Inner>,
    threads: Vec<std::thread::JoinHandle<()>>,
    _instance: Option<std::fs::File>,
}

fn random_token() -> String {
    use rand::Rng;
    let mut b = [0u8; 32];
    rand::rngs::OsRng.fill(&mut b);
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// The discovery file the app reads.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonFile {
    pub port: u16,
    pub pid: u32,
    pub version: String,
    pub started_ms: u64,
}

pub fn daemon_file(data: &Path) -> PathBuf {
    settings::daemon_dir(data).join("daemon.json")
}

pub fn token_file(data: &Path) -> PathBuf {
    settings::daemon_dir(data).join("token")
}

impl Daemon {
    pub fn start(cfg: Config) -> Result<Daemon, String> {
        let dir = settings::daemon_dir(&cfg.data_dir);
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let instance = if cfg.embedded {
            None
        } else {
            match lock::try_lock_file(&dir.join("daemon.lock"), "blade-daemon").map_err(|e| e.to_string())? {
                Some(f) => Some(f),
                None => return Err("another blade-daemon is already running for this data folder".into()),
            }
        };
        let token = random_token();
        let stop = Arc::new(AtomicBool::new(false));
        let ch_dir = cfg.data_dir.join("channels");
        let inner = Arc::new(Inner {
            file: Mutex::new(settings::FileConfig::load(&cfg.data_dir)),
            started_ms: now_ms(),
            token: token.clone(),
            port: AtomicU16::new(0),
            attached: Mutex::new(None),
            pending: Mutex::new(pending::Pending::load(&dir.join("pending.json"))),
            outbox: Mutex::new(outbox::Outbox::load(&dir.join("observations.jsonl"))),
            heartbeat: Mutex::new(heartbeat::Heartbeat::default()),
            reports: Mutex::new(Reports::default()),
            flow_runs: AtomicU64::new(0),
            flow_last_tick: Mutex::new(None),
            flows_running: Mutex::new(BTreeSet::new()),
            channels: channels::ChannelService::new(&ch_dir, cfg.telegram_base.clone(), cfg.telegram_poll_secs, stt::detect(&cfg.data_dir)),
            matrix: channels::ChannelService::for_kind("matrix", &ch_dir, None, cfg.telegram_poll_secs, stt::detect(&cfg.data_dir)),
            signal: channels::ChannelService::for_kind("signal", &ch_dir, None, cfg.telegram_poll_secs, stt::detect(&cfg.data_dir)),
            email: channels::EmailService::new(&ch_dir),
            chat: ChatBridge::default(),
            manager: Mutex::new(manager::plugged_in()),
            manager_ticks: AtomicU64::new(0),
            manager_seen: Mutex::new(BTreeSet::new()),
            stop: stop.clone(),
            briefing_day: Mutex::new(None),
            cfg,
        });
        let handler = api::handler(inner.clone());
        let (port, http) = mn_channels::localhttp::spawn_loopback(handler, stop.clone()).map_err(|e| format!("could not listen on loopback: {e}"))?;
        inner.port.store(port, Ordering::SeqCst);
        if !inner.cfg.embedded {
            mn_channels::write_private(&token_file(&inner.cfg.data_dir), token.as_bytes()).map_err(|e| e.to_string())?;
            let f = DaemonFile { port, pid: std::process::id(), version: VERSION.into(), started_ms: inner.started_ms };
            mn_channels::write_private(&daemon_file(&inner.cfg.data_dir), &serde_json::to_vec_pretty(&f).unwrap_or_default()).map_err(|e| e.to_string())?;
        }
        channels::start_from_keychain(&inner);
        let i2 = inner.clone();
        let tick = std::thread::Builder::new().name("blade-tick".into()).spawn(move || main_loop(i2)).map_err(|e| e.to_string())?;
        Ok(Daemon { inner, threads: vec![http, tick], _instance: instance })
    }

    pub fn port(&self) -> u16 {
        self.inner.port.load(Ordering::SeqCst)
    }

    pub fn token(&self) -> &str {
        &self.inner.token
    }

    /// Stop everything and remove the discovery file.
    pub fn stop(mut self) {
        self.shutdown();
    }

    fn shutdown(&mut self) {
        self.inner.stop.store(true, Ordering::SeqCst);
        self.inner.channels.stop();
        self.inner.matrix.stop();
        self.inner.signal.stop();
        self.inner.email.stop();
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
        if !self.inner.cfg.embedded {
            let _ = std::fs::remove_file(daemon_file(&self.inner.cfg.data_dir));
            let _ = std::fs::remove_file(token_file(&self.inner.cfg.data_dir));
        }
    }

    /// Block until a stop is requested (SIGTERM in the binary, `/shutdown`).
    pub fn wait(&self, extra_stop: &AtomicBool) {
        while !self.inner.stop.load(Ordering::SeqCst) && !extra_stop.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        if !self.threads.is_empty() {
            self.shutdown();
        }
    }
}

fn main_loop(inner: Arc<Inner>) {
    let mut last_flow = 0u64;
    let mut last_beat = 0u64;
    let mut last_minute = 0u64;
    while !inner.stop.load(Ordering::SeqCst) {
        let now = now_ms();
        inner.expire_attach();
        if !inner.cfg.embedded {
            if now.saturating_sub(last_flow) >= inner.cfg.flow_ms {
                last_flow = now;
                flows::tick(&inner);
            }
            let beat_ms = inner.cfg.heartbeat_ms.unwrap_or_else(|| inner.file.lock().unwrap().heartbeat_minutes.max(1) * 60_000);
            if now.saturating_sub(last_beat) >= beat_ms {
                last_beat = now;
                sources::beat(&inner);
                manager::tick(&inner);
            }
            if now.saturating_sub(last_minute) >= 60_000 {
                last_minute = now;
                briefing::maybe_morning(&inner);
                if inner.email.running() {
                    let _ = inner.email.flush(&inner, false, None);
                }
            }
        }
        mn_channels::driver::nap(inner.cfg.tick_ms, &inner.stop);
    }
}
