//! The phone channels the daemon runs: Telegram, Matrix and Signal (each a
//! [`ChannelService`] with its own router, allowlist and pairing code) and
//! the email digest ([`EmailService`]).
//!
//! Secrets are never stored by the daemon. The Telegram bot token, the
//! Matrix access token and the SMTP password arrive either from the app
//! (which keeps them in the key vault) over the attach API, held in memory
//! only, or, if the user turned on "start without the app", from the key
//! vault unlocked with the passphrase the user saved in the OS keychain.
//! Signal needs no secret here: signal-cli keeps its own keys.

use crate::host::DaemonHost;
use crate::Inner;
use mn_assistant::constitution::{self, Confirmation, Context, Origin, Proposal, Verdict};
use mn_assistant::Now;
use mn_channels::allow::Allowlist;
use mn_channels::driver::{self, Stats};
use mn_channels::email::{Digest, EmailConfig, EmailDigest};
use mn_channels::matrix::Matrix;
use mn_channels::signal::Signal;
use mn_channels::telegram::Telegram;
use mn_channels::{Channel, Router, Transcriber};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

pub const VAULT_SECRET: &str = "channel:telegram";
pub const MATRIX_SECRET: &str = "channel:matrix";
pub const EMAIL_SECRET: &str = "channel:email";

struct Running {
    stop: Arc<AtomicBool>,
    join: std::thread::JoinHandle<()>,
    /// A second handle for broadcasts while the driver polls.
    sender: Box<dyn Channel>,
    stats: Arc<Stats>,
    /// Called when stopping (Signal: end the signal-cli process).
    on_stop: Option<Box<dyn FnOnce() + Send>>,
}

pub struct ChannelService {
    /// `telegram`, `matrix` or `signal`.
    pub kind: &'static str,
    pub router: Arc<Mutex<Router>>,
    run: Mutex<Option<Running>>,
    base: Option<String>,
    poll_secs: u64,
    has_stt: bool,
}

fn label(kind: &str) -> &'static str {
    match kind {
        "matrix" => "Matrix",
        "signal" => "Signal",
        _ => "Telegram",
    }
}

impl ChannelService {
    /// The Telegram service (kept for callers that predate the others).
    pub fn new(dir: &Path, base: Option<String>, poll_secs: u64, stt: Option<Arc<dyn Transcriber>>) -> Self {
        Self::for_kind("telegram", dir, base, poll_secs, stt)
    }

    pub fn for_kind(kind: &'static str, dir: &Path, base: Option<String>, poll_secs: u64, stt: Option<Arc<dyn Transcriber>>) -> Self {
        let mut r = Router::new(kind, Allowlist::load(&dir.join(format!("{kind}.json")), kind == "telegram"));
        let has_stt = stt.is_some();
        r.set_transcriber(stt);
        ChannelService { kind, router: Arc::new(Mutex::new(r)), run: Mutex::new(None), base, poll_secs, has_stt }
    }

    pub fn running(&self) -> bool {
        self.run.lock().unwrap().as_ref().is_some_and(|r| !r.join.is_finished())
    }

    /// Run the long-poll loop for `ch`; `sender` sends broadcasts meanwhile.
    pub fn start_channel(&self, mut ch: Box<dyn Channel>, sender: Box<dyn Channel>, on_stop: Option<Box<dyn FnOnce() + Send>>, host: Arc<dyn mn_channels::Host>) -> Result<(), String> {
        self.stop();
        let stop = Arc::new(AtomicBool::new(false));
        let stats = Arc::new(Stats::default());
        let (router, s2, st2) = (self.router.clone(), stop.clone(), stats.clone());
        let join = std::thread::Builder::new()
            .name(format!("blade-{}", self.kind))
            .spawn(move || driver::run(&mut *ch, &router, &*host, &s2, &driver::Config::default(), &st2))
            .map_err(|e| e.to_string())?;
        self.router.lock().unwrap().events.push(driver::now_ms(), self.kind, "system", None, &format!("{} started", label(self.kind)));
        *self.run.lock().unwrap() = Some(Running { stop, join, sender, stats, on_stop });
        Ok(())
    }

    /// Start (or restart) the Telegram long-poll loop.
    pub fn start(&self, token: &str, host: Arc<dyn mn_channels::Host>) -> Result<(), String> {
        let offset = self.router.lock().unwrap().allow.state.offset;
        let ch = Telegram::new(token, self.base.as_deref(), offset)?.with_poll_secs(self.poll_secs);
        let sender = Telegram::new(token, self.base.as_deref(), 0)?.with_poll_secs(0);
        self.start_channel(Box::new(ch), Box::new(sender), None, host)
    }

    /// Start Matrix: the token and room are checked first.
    pub fn start_matrix(&self, homeserver: &str, token: &str, room: &str, host: Arc<dyn mn_channels::Host>) -> Result<String, String> {
        let mut ch = Matrix::new(homeserver, token, room)?.with_poll_secs(self.poll_secs);
        let (me, members) = ch.check().map_err(|e| e.to_string())?;
        let sender = Matrix::new(homeserver, token, room)?;
        self.start_channel(Box::new(ch), Box::new(sender), None, host)?;
        Ok(if members > 2 {
            format!("Matrix started as {me}. The room has {members} members, so Blade will not answer there: use a direct room with just you and the bot.")
        } else {
            format!("Matrix started as {me}.")
        })
    }

    /// Start Signal through signal-cli (`exe` overrides the PATH lookup; tests).
    pub fn start_signal(&self, account: &str, exe: Option<&Path>, host: Arc<dyn mn_channels::Host>) -> Result<(), String> {
        let s = match exe {
            Some(p) => Signal::start_with(p, account)?,
            None => Signal::start(account)?,
        }
        .with_poll_secs(self.poll_secs);
        let (sender, stopper) = (s.clone(), s.clone());
        self.start_channel(Box::new(s), Box::new(sender), Some(Box::new(move || stopper.stop())), host)
    }

    pub fn stop(&self) {
        if let Some(r) = self.run.lock().unwrap().take() {
            r.stop.store(true, Ordering::SeqCst);
            if let Some(f) = r.on_stop {
                f();
            }
            let _ = r.join.join();
            self.router.lock().unwrap().events.push(driver::now_ms(), self.kind, "system", None, &format!("{} stopped", label(self.kind)));
        }
    }

    /// Send a text to every paired phone. Returns how many.
    pub fn broadcast(&self, text: &str) -> usize {
        let g = self.run.lock().unwrap();
        let Some(r) = g.as_ref() else { return 0 };
        self.router.lock().unwrap().broadcast(&*r.sender, text, driver::now_ms())
    }

    pub fn test_message(&self) -> Result<usize, String> {
        if !self.running() {
            return Err(format!("{} is not running. Set it up first.", label(self.kind)));
        }
        if self.router.lock().unwrap().allow.list().is_empty() {
            return Err("No phone is paired yet.".into());
        }
        Ok(self.broadcast("Test message from Blade. Send help to see the commands."))
    }

    pub fn pair_code(&self, now_ms: u64) -> (String, u64) {
        let mut r = self.router.lock().unwrap();
        let c = r.pairing.issue(now_ms);
        (c, now_ms + mn_channels::pairing::CODE_TTL_MS)
    }

    pub fn remove(&self, id: &str) -> Result<bool, String> {
        self.router.lock().unwrap().allow.remove(id)
    }

    pub fn view(&self, now_ms: u64) -> Value {
        let g = self.run.lock().unwrap();
        // The router is locked while a message is handled (a chat answer can
        // take a while): never block the status call on it.
        let Ok(r) = self.router.try_lock() else {
            return json!({ "running": g.as_ref().is_some_and(|x| !x.join.is_finished()), "busy": true, "voice_notes": self.has_stt });
        };
        let code = r.pairing.current(now_ms);
        json!({
            "running": g.as_ref().is_some_and(|x| !x.join.is_finished()),
            "paired": r.allow.list(),
            "code": code.as_ref().map(|c| c.0.clone()),
            "code_expires_ms": code.map(|c| c.1),
            "voice_notes": self.has_stt,
            "last_error": g.as_ref().and_then(|x| x.stats.last_error.lock().unwrap().clone()),
            "events": r.events.last(20),
        })
    }
}

// ------------------------------------------------------------------ email

/// The email digest: lines collected while it runs, mailed once per period.
pub struct EmailService {
    path: PathBuf,
    digest: Mutex<Digest>,
    mailer: Mutex<Option<EmailDigest>>,
    last_error: Mutex<Option<String>>,
    /// A digest waits for the user's approval (pending item number).
    waiting: Mutex<Option<u32>>,
}

/// The proposal a digest to someone else is reviewed as (built the same
/// way when the user approves it, so the confirmation matches).
pub fn digest_proposal(to: &str, text: &str) -> Proposal {
    Proposal::ThirdPartyMessage { recipient: to.to_string(), channel: "email".into(), summary: mn_channels::clip(text, 300) }
}

impl EmailService {
    pub fn new(dir: &Path) -> Self {
        let path = dir.join("email-digest.json");
        let digest = std::fs::read(&path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        EmailService { path, digest: Mutex::new(digest), mailer: Mutex::new(None), last_error: Mutex::new(None), waiting: Mutex::new(None) }
    }

    fn save(&self, d: &Digest) {
        let _ = mn_channels::write_private(&self.path, &serde_json::to_vec(d).unwrap_or_default());
    }

    pub fn running(&self) -> bool {
        self.mailer.lock().unwrap().is_some()
    }

    pub fn start(&self, cfg: EmailConfig, password: &str) -> Result<(), String> {
        *self.mailer.lock().unwrap() = Some(EmailDigest::new(cfg, password)?);
        Ok(())
    }

    pub fn stop(&self) {
        *self.mailer.lock().unwrap() = None;
    }

    pub fn push(&self, line: &str) {
        if !self.running() {
            return;
        }
        let mut d = self.digest.lock().unwrap();
        d.push(driver::now_ms(), line);
        self.save(&d);
    }

    /// Mail the digest now. To the user's own address it just goes; to
    /// anyone else the constitution asks first: the digest becomes a waiting
    /// item and goes out only after the user approves it (`approved`).
    pub fn flush(&self, inner: &Inner, force: bool, approved: Option<&Confirmation>) -> Result<String, String> {
        let g = self.mailer.lock().unwrap();
        let mailer = g.as_ref().ok_or("The email digest is not set up.")?;
        let cfg = mailer.cfg.clone();
        let offset = chrono::Local::now().offset().local_minus_utc();
        let mut d = self.digest.lock().unwrap();
        if d.lines.is_empty() {
            return Ok("Nothing to send.".into());
        }
        if !force && approved.is_none() && !d.due(driver::now_ms(), cfg.every_hours) {
            return Ok("Not due yet.".into());
        }
        let text = d.render(offset);
        if !cfg.to_self {
            let p = digest_proposal(&cfg.to, &text);
            let now = Now { unix: driver::now_ms() / 1000, utc_offset_secs: offset };
            let s = inner.settings();
            let mut cx = Context::new(&s, now, Origin::Proactive);
            cx.confirmation = approved;
            match constitution::review(&p, &cx) {
                Verdict::Allow => {}
                Verdict::Refuse { why, .. } => return Err(why),
                Verdict::AskUser { why } => {
                    let mut w = self.waiting.lock().unwrap();
                    if let Some(n) = *w {
                        return Ok(format!("Waiting for approval as item {n}."));
                    }
                    let n = inner.pending.lock().unwrap().add("", crate::pending::What::Message { channel: "email".into(), recipient: cfg.to.clone(), text: text.clone() }, &format!("email the digest to {} ({why})", cfg.to), "email digest", driver::now_ms());
                    *w = Some(n);
                    return Ok(format!("Waiting for approval as item {n}."));
                }
            }
        }
        match mailer.send_digest(&mut d, driver::now_ms(), offset) {
            Ok(n) => {
                *self.last_error.lock().unwrap() = None;
                *self.waiting.lock().unwrap() = None;
                self.save(&d);
                Ok(format!("Sent a digest of {n} update(s) to {}.", cfg.to))
            }
            Err(e) => {
                *self.last_error.lock().unwrap() = Some(e.to_string());
                Err(e.to_string())
            }
        }
    }

    /// The user denied the waiting digest: drop it.
    pub fn denied(&self) {
        *self.waiting.lock().unwrap() = None;
        let mut d = self.digest.lock().unwrap();
        d.clear(driver::now_ms());
        self.save(&d);
    }

    pub fn view(&self) -> Value {
        let d = self.digest.lock().unwrap();
        json!({
            "running": self.running(),
            "waiting_lines": d.lines.len(),
            "last_sent_ms": d.last_sent_ms,
            "awaiting_approval": *self.waiting.lock().unwrap(),
            "last_error": self.last_error.lock().unwrap().clone(),
            "sent": self.mailer.lock().unwrap().as_ref().map(|m| m.sent_count()).unwrap_or(0),
        })
    }
}

// --------------------------------------------------------------- start-up

/// Start the channels at daemon start when the user allowed it.
pub fn start_from_keychain(inner: &Arc<Inner>) {
    let f = inner.file.lock().unwrap().clone();
    if inner.cfg.embedded {
        return;
    }
    let host = || Arc::new(DaemonHost(inner.clone())) as Arc<dyn mn_channels::Host>;
    let log = |svc: &ChannelService, e: &str| svc.router.lock().unwrap().events.push(driver::now_ms(), svc.kind, "system", None, e);
    if f.telegram.enabled && f.telegram.start_without_app {
        match secret_from_vault(inner.data(), VAULT_SECRET) {
            Ok(tok) => {
                if let Err(e) = inner.channels.start(&tok, host()) {
                    log(&inner.channels, &e);
                }
            }
            Err(e) => log(&inner.channels, &e),
        }
    }
    if f.matrix.enabled && f.matrix.start_without_app {
        match secret_from_vault(inner.data(), MATRIX_SECRET).and_then(|t| inner.matrix.start_matrix(&f.matrix.homeserver, &t, &f.matrix.room, host())) {
            Ok(_) => {}
            Err(e) => log(&inner.matrix, &e),
        }
    }
    if f.signal.enabled && f.signal.start_without_app {
        if let Err(e) = inner.signal.start_signal(&f.signal.account, None, host()) {
            log(&inner.signal, &e);
        }
    }
    if f.email.enabled && f.email_start_without_app {
        let pw = if f.email.username.trim().is_empty() { Ok(String::new()) } else { secret_from_vault(inner.data(), EMAIL_SECRET) };
        if let Err(e) = pw.and_then(|p| inner.email.start(f.email.clone(), &p)) {
            *inner.email.last_error.lock().unwrap() = Some(e);
        }
    }
}

/// The Telegram bot token from the key vault (kept for older callers).
pub fn token_from_vault(data: &Path) -> Result<String, String> {
    secret_from_vault(data, VAULT_SECRET)
}

/// A named secret from the key vault (`<data>/vault.json`), unlocked with
/// the passphrase saved in the OS keychain.
pub fn secret_from_vault(data: &Path, name: &str) -> Result<String, String> {
    #[cfg(feature = "keychain")]
    {
        let pass = keyring::Entry::new("makers-notebook", "keyvault").and_then(|e| e.get_password()).map_err(|_| "The key vault passphrase is not in the OS keychain. Open the app to start this channel.".to_string())?;
        let v = mn_keyvault::Vault::unlock(&data.join("vault.json"), &pass).map_err(|e| format!("key vault: {e}"))?;
        let t = v.secret(name).map_err(|e| e.to_string())?.ok_or_else(|| format!("No {name} secret is saved in the key vault."))?;
        Ok(t.to_string())
    }
    #[cfg(not(feature = "keychain"))]
    {
        let _ = (data, name);
        Err("This build cannot read the OS keychain. Open the app to start this channel.".into())
    }
}
