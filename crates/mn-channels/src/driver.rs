//! The long-poll loop: poll, hand each message to the router, back off on
//! errors, stop when asked.

use crate::limit::Backoff;
use crate::{Channel, ChannelError, Host, Router};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct Config {
    pub backoff_base_ms: u64,
    pub backoff_max_ms: u64,
}

impl Default for Config {
    fn default() -> Self {
        Config { backoff_base_ms: 1_000, backoff_max_ms: 5 * 60_000 }
    }
}

/// Counters the host can show.
#[derive(Debug, Default)]
pub struct Stats {
    pub polls: AtomicU64,
    pub errors: AtomicU64,
    pub handled: AtomicU64,
    /// The last error, plain text (token already scrubbed).
    pub last_error: Mutex<Option<String>>,
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// Sleep in small slices so a stop request is seen quickly.
pub fn nap(ms: u64, stop: &AtomicBool) {
    let mut left = ms;
    while left > 0 && !stop.load(Ordering::SeqCst) {
        let s = left.min(50);
        std::thread::sleep(Duration::from_millis(s));
        left -= s;
    }
}

/// Run until `stop` is set. The router is shared with the host's API
/// (pairing code, allowlist, events), so it is locked per message only.
pub fn run(ch: &mut dyn Channel, router: &Arc<Mutex<Router>>, host: &dyn Host, stop: &AtomicBool, cfg: &Config, stats: &Stats) {
    let mut backoff = Backoff::new(cfg.backoff_base_ms, cfg.backoff_max_ms);
    while !stop.load(Ordering::SeqCst) {
        stats.polls.fetch_add(1, Ordering::Relaxed);
        match ch.poll() {
            Ok(items) => {
                backoff.reset();
                let mut r = router.lock().unwrap();
                if let Some(c) = ch.cursor() {
                    r.allow.set_offset(c);
                }
                for inc in items {
                    if stop.load(Ordering::SeqCst) {
                        break;
                    }
                    r.handle(&*ch, host, inc, now_ms());
                    stats.handled.fetch_add(1, Ordering::Relaxed);
                }
                r.sweep(&*ch, now_ms());
            }
            Err(e) => {
                stats.errors.fetch_add(1, Ordering::Relaxed);
                let wait = match e {
                    ChannelError::Unauthorized => cfg.backoff_max_ms,
                    _ => backoff.fail(),
                };
                let text = e.to_string();
                *stats.last_error.lock().unwrap() = Some(text.clone());
                router.lock().unwrap().events.push(now_ms(), ch.id(), "system", None, &format!("{text}; trying again in {} s", wait.div_ceil(1000)));
                nap(wait, stop);
            }
        }
    }
}
