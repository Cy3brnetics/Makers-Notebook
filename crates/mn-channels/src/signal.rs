//! Signal through signal-cli's JSON-RPC mode (`signal-cli -a <number>
//! jsonRpc`): one child process per account, requests on stdin, responses
//! and `receive` notifications on stdout, one JSON object per line. Fixed
//! argv, never a shell.
//!
//! signal-cli must be installed and this computer linked to (or registered
//! as) the account first (`signal-cli link -n Blade`, then scan the QR code
//! on the phone). Without it, [`Signal::start`] says so plainly.
//!
//! Buttons are text replies ([`crate::later::TextButtons`]). A [`Signal`]
//! is a cheap handle: clones share the one process (the service keeps one
//! for broadcasts while the driver polls with another).

use crate::later::TextButtons;
use crate::{Channel, ChannelError, FileRef, Incoming, Kind, Outgoing};
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

pub const INSTALL_HINT: &str = "signal-cli is not installed. Install it (https://github.com/AsamK/signal-cli), then link this computer to your Signal account with `signal-cli link -n Blade` and scan the code on your phone.";
const MAX_TEXT: usize = 4000;
const RPC_WAIT: Duration = Duration::from_secs(30);

/// A phone number in E.164 form: `+` and 7 to 15 digits.
pub fn valid_number(n: &str) -> bool {
    let n = n.trim();
    n.len() >= 8 && n.len() <= 16 && n.starts_with('+') && n[1..].bytes().all(|b| b.is_ascii_digit()) && !n[1..].starts_with('0')
}

#[derive(Default)]
struct Queues {
    notes: VecDeque<Value>,
    replies: HashMap<u64, Value>,
    closed: bool,
}

struct Inner {
    account: String,
    child: Mutex<Child>,
    stdin: Mutex<ChildStdin>,
    q: Mutex<Queues>,
    cv: Condvar,
    next: AtomicU64,
    poll_secs: AtomicU64,
    stopped: AtomicBool,
    buttons: TextButtons,
}

#[derive(Clone)]
pub struct Signal {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for Signal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Signal").field("account", &self.inner.account).finish()
    }
}

/// Find signal-cli on PATH.
pub fn find() -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).map(|d| d.join("signal-cli")).find(|p| p.is_file())
}

impl Signal {
    /// Start `signal-cli -a <account> jsonRpc` (found on PATH).
    pub fn start(account: &str) -> Result<Self, String> {
        let exe = find().ok_or(INSTALL_HINT)?;
        Self::start_with(&exe, account)
    }

    /// Start with an explicit program (tests use a fake).
    pub fn start_with(exe: &Path, account: &str) -> Result<Self, String> {
        let account = account.trim();
        if !valid_number(account) {
            return Err("the Signal account is a phone number like +15551234567".into());
        }
        let mut child = Command::new(exe)
            .args(["-a", account, "jsonRpc"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("could not start signal-cli: {e}"))?;
        let stdin = child.stdin.take().ok_or("signal-cli: no stdin")?;
        let stdout = child.stdout.take().ok_or("signal-cli: no stdout")?;
        let inner = Arc::new(Inner {
            account: account.to_string(),
            child: Mutex::new(child),
            stdin: Mutex::new(stdin),
            q: Mutex::new(Queues::default()),
            cv: Condvar::new(),
            next: AtomicU64::new(1),
            poll_secs: AtomicU64::new(25),
            stopped: AtomicBool::new(false),
            buttons: TextButtons::default(),
        });
        let i2 = inner.clone();
        std::thread::Builder::new()
            .name("blade-signal-read".into())
            .spawn(move || {
                for line in BufReader::new(stdout).lines() {
                    let Ok(line) = line else { break };
                    let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
                    let mut q = i2.q.lock().unwrap();
                    match v["id"].as_u64() {
                        Some(id) if v.get("method").is_none() => {
                            q.replies.insert(id, v);
                        }
                        _ if v["method"] == "receive" => {
                            q.notes.push_back(v["params"].clone());
                            if q.notes.len() > 500 {
                                q.notes.pop_front();
                            }
                        }
                        _ => {}
                    }
                    i2.cv.notify_all();
                }
                i2.q.lock().unwrap().closed = true;
                i2.cv.notify_all();
            })
            .map_err(|e| e.to_string())?;
        Ok(Signal { inner })
    }

    pub fn with_poll_secs(self, s: u64) -> Self {
        self.inner.poll_secs.store(s.min(50), Ordering::SeqCst);
        self
    }

    pub fn account(&self) -> &str {
        &self.inner.account
    }

    /// Stop the signal-cli process.
    pub fn stop(&self) {
        if !self.inner.stopped.swap(true, Ordering::SeqCst) {
            let mut c = self.inner.child.lock().unwrap();
            let _ = c.kill();
            let _ = c.wait();
        }
    }

    fn rpc(&self, method: &str, params: Value) -> Result<Value, ChannelError> {
        let id = self.inner.next.fetch_add(1, Ordering::SeqCst);
        let line = json!({ "jsonrpc": "2.0", "method": method, "params": params, "id": id }).to_string() + "\n";
        {
            let mut w = self.inner.stdin.lock().unwrap();
            w.write_all(line.as_bytes()).and_then(|_| w.flush()).map_err(|e| ChannelError::Transport(format!("signal-cli: {e}")))?;
        }
        let deadline = Instant::now() + RPC_WAIT;
        let mut q = self.inner.q.lock().unwrap();
        loop {
            if let Some(v) = q.replies.remove(&id) {
                if let Some(e) = v.get("error") {
                    return Err(ChannelError::Api(format!("signal-cli: {}", e["message"].as_str().unwrap_or("error"))));
                }
                return Ok(v["result"].clone());
            }
            if q.closed {
                return Err(ChannelError::Transport("signal-cli stopped".into()));
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(ChannelError::Transport(format!("signal-cli did not answer {method}")));
            }
            q = self.inner.cv.wait_timeout(q, left).unwrap().0;
        }
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        if let Ok(mut c) = self.child.lock() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

/// Reduce one `receive` notification to an [`Incoming`].
pub fn parse_envelope(params: &Value) -> Option<Incoming> {
    let env = &params["envelope"];
    let sender = env["sourceNumber"].as_str().or_else(|| env["source"].as_str())?.to_string();
    let dm = &env["dataMessage"];
    if dm.is_null() {
        return None; // receipts, typing, sync messages
    }
    let private = dm.get("groupInfo").is_none_or(Value::is_null);
    let voice = dm["attachments"].as_array().and_then(|a| a.iter().find(|x| x["contentType"].as_str().is_some_and(|t| t.starts_with("audio/"))));
    let kind = if let Some(t) = dm["message"].as_str().filter(|t| !t.trim().is_empty()) {
        Kind::Text { text: t.to_string() }
    } else if let Some(a) = voice {
        Kind::Voice { file: FileRef { id: a["id"].as_str()?.to_string(), mime: a["contentType"].as_str().unwrap_or("audio/aac").to_string(), size: a["size"].as_u64(), duration_secs: None } }
    } else {
        Kind::Other
    };
    Some(Incoming { channel: "signal".into(), sender: sender.clone(), sender_name: env["sourceName"].as_str().unwrap_or(&sender).to_string(), chat: sender, private, kind })
}

impl Channel for Signal {
    fn id(&self) -> &str {
        "signal"
    }

    fn poll(&mut self) -> Result<Vec<Incoming>, ChannelError> {
        let wait = Duration::from_secs(self.inner.poll_secs.load(Ordering::SeqCst));
        let deadline = Instant::now() + wait;
        let mut q = self.inner.q.lock().unwrap();
        while q.notes.is_empty() && !q.closed {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            q = self.inner.cv.wait_timeout(q, left).unwrap().0;
        }
        if q.notes.is_empty() && q.closed {
            return Err(ChannelError::Transport("signal-cli stopped (is this computer linked to the account?)".into()));
        }
        let notes: Vec<Value> = q.notes.drain(..).collect();
        drop(q);
        Ok(notes.iter().filter_map(parse_envelope).map(|i| self.inner.buttons.resolve(i)).collect())
    }

    fn send(&self, msg: &Outgoing) -> Result<Option<i64>, ChannelError> {
        if !valid_number(&msg.chat) {
            return Err(ChannelError::Refused("Signal messages go to a phone number".into()));
        }
        let (text, id) = self.inner.buttons.render(msg);
        let text: String = text.chars().take(MAX_TEXT).collect();
        self.rpc("send", json!({ "recipient": [msg.chat], "message": text }))?;
        Ok(id)
    }

    fn ack_button(&self, _callback_id: &str, _text: &str) -> Result<(), ChannelError> {
        // A text reply has no spinner to stop; the router answers in the chat.
        Ok(())
    }

    fn clear_buttons(&self, _chat: &str, message_id: i64) -> Result<(), ChannelError> {
        self.inner.buttons.clear(message_id);
        Ok(())
    }

    fn download(&self, file: &FileRef, max_bytes: u64) -> Result<Vec<u8>, ChannelError> {
        if file.size.unwrap_or(0) > max_bytes {
            return Err(ChannelError::Refused("the file is too large".into()));
        }
        let r = self.rpc("getAttachment", json!({ "id": file.id }))?;
        let b64 = r["data"].as_str().or_else(|| r.as_str()).ok_or_else(|| ChannelError::Api("signal-cli: no attachment data".into()))?;
        use base64::Engine as _;
        let bytes = base64::engine::general_purpose::STANDARD.decode(b64.trim()).map_err(|e| ChannelError::Api(format!("attachment: {e}")))?;
        if bytes.len() as u64 > max_bytes {
            return Err(ChannelError::Refused("the file is too large".into()));
        }
        Ok(bytes)
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn numbers_and_envelopes() {
        assert!(valid_number("+15551234567") && !valid_number("5551234567") && !valid_number("+0123456") && !valid_number("+1 555"));
        let p = json!({ "envelope": { "sourceNumber": "+15550001111", "sourceName": "Gabe", "dataMessage": { "message": "status" } } });
        let i = parse_envelope(&p).unwrap();
        assert_eq!((i.sender.as_str(), i.chat.as_str(), i.private), ("+15550001111", "+15550001111", true));
        let g = json!({ "envelope": { "sourceNumber": "+15550001111", "dataMessage": { "message": "hi", "groupInfo": { "groupId": "x" } } } });
        assert!(!parse_envelope(&g).unwrap().private);
        assert!(parse_envelope(&json!({ "envelope": { "sourceNumber": "+15550001111", "receiptMessage": {} } })).is_none());
    }

    #[test]
    fn talks_json_rpc_to_signal_cli() {
        let d = tempfile::tempdir().unwrap();
        let log = d.path().join("in.log");
        let exe = d.path().join("signal-cli");
        std::fs::write(
            &exe,
            format!(
                "#!/bin/sh\n[ \"$1 $2 $3\" = \"-a +15559990000 jsonRpc\" ] || exit 3\necho '{{\"jsonrpc\":\"2.0\",\"method\":\"receive\",\"params\":{{\"envelope\":{{\"sourceNumber\":\"+15550001111\",\"sourceName\":\"Gabe\",\"dataMessage\":{{\"message\":\"status\"}}}}}}}}'\nwhile IFS= read -r line; do\n  printf '%s\\n' \"$line\" >> '{}'\n  id=$(printf '%s' \"$line\" | sed -n 's/.*\"id\":\\([0-9]*\\).*/\\1/p')\n  echo \"{{\\\"jsonrpc\\\":\\\"2.0\\\",\\\"id\\\":$id,\\\"result\\\":{{\\\"timestamp\\\":1}}}}\"\ndone\n",
                log.display()
            ),
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(Signal::start_with(&exe, "not-a-number").is_err());
        let mut s = Signal::start_with(&exe, "+15559990000").unwrap().with_poll_secs(5);
        let got = s.poll().unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].kind, Kind::Text { text: "status".into() });
        let h = s.clone();
        let id = h.send(&Outgoing { chat: "+15550001111".into(), text: "Approve item 2?".into(), buttons: vec![crate::Button { label: "Confirm".into(), data: "ok:ab12".into() }] }).unwrap();
        assert!(id.is_some());
        let sent: Value = serde_json::from_str(std::fs::read_to_string(&log).unwrap().lines().next().unwrap()).unwrap();
        assert_eq!(sent["method"], "send");
        assert_eq!(sent["params"]["recipient"][0], "+15550001111");
        assert!(sent["params"]["message"].as_str().unwrap().contains("Reply \"ok ab12\" to confirm"));
        assert!(h.send(&Outgoing::text("@someone:m.org", "x")).is_err());
        s.stop();
        assert!(s.poll().is_err(), "a stopped process is an error the driver backs off on");
    }
}
