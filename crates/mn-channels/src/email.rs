//! Email digest over SMTP: Blade collects what it would have pushed to a
//! phone and sends one email per period. Outgoing only (no IMAP): buttons
//! are not offered by email; approvals happen in the app or by phone.
//!
//! The SMTP client is minimal and does one thing: implicit TLS (port 465)
//! or STARTTLS (587) with rustls and the Mozilla root store, `AUTH PLAIN`,
//! one message. Plain SMTP is only allowed to a loopback relay (and tests).
//! The password comes from the host (key vault) and is never logged.

use crate::{Channel, ChannelError, FileRef, Incoming, Outgoing};
use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Security {
    /// TLS from the first byte (port 465).
    #[default]
    Tls,
    /// Plain, then STARTTLS (port 587). Refused if the server does not offer it.
    StartTls,
    /// No encryption: loopback relays only.
    Plain,
}

/// Saved in the daemon's config (no password).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct EmailConfig {
    pub enabled: bool,
    pub host: String,
    pub port: u16,
    pub security: Security,
    pub username: String,
    pub from: String,
    pub to: String,
    /// The user says `to` is their own address. Otherwise every digest is a
    /// message to someone else and needs the user's approval each time.
    pub to_self: bool,
    /// Send at most one digest per this many hours.
    pub every_hours: u64,
}

impl Default for EmailConfig {
    fn default() -> Self {
        EmailConfig { enabled: false, host: String::new(), port: 465, security: Security::Tls, username: String::new(), from: String::new(), to: String::new(), to_self: true, every_hours: 24 }
    }
}

/// `name@host.tld`, no spaces, angle brackets or line breaks.
pub fn valid_address(a: &str) -> bool {
    let a = a.trim();
    let Some((l, d)) = a.split_once('@') else { return false };
    !l.is_empty() && d.contains('.') && !d.starts_with('.') && !d.ends_with('.') && a.len() <= 254 && !a.chars().any(|c| c.is_whitespace() || c.is_control() || "<>,;\"".contains(c)) && !d.contains('@')
}

fn loopback(host: &str) -> bool {
    host == "localhost" || host == "127.0.0.1" || host == "::1"
}

impl EmailConfig {
    pub fn validate(&self) -> Result<(), String> {
        let h = self.host.trim();
        if h.is_empty() || h.len() > 253 || h.chars().any(|c| c.is_whitespace() || c.is_control() || "/@:".contains(c)) {
            return Err("the SMTP server is a host name like smtp.example.org".into());
        }
        if self.port == 0 {
            return Err("the SMTP port is missing".into());
        }
        if self.security == Security::Plain && !loopback(h) {
            return Err("unencrypted SMTP is only allowed to a relay on this computer".into());
        }
        if !valid_address(&self.from) || !valid_address(&self.to) {
            return Err("from and to must be email addresses".into());
        }
        if self.username.chars().any(|c| c.is_control()) {
            return Err("the user name is not valid".into());
        }
        if self.every_hours == 0 || self.every_hours > 24 * 7 {
            return Err("send a digest every 1 to 168 hours".into());
        }
        Ok(())
    }
}

/// Lines waiting for the next digest.
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct Digest {
    pub lines: Vec<(u64, String)>,
    pub last_sent_ms: u64,
}

const MAX_LINES: usize = 200;

impl Digest {
    pub fn push(&mut self, at_ms: u64, line: &str) {
        let line = crate::clip(&line.replace(['\r', '\n'], " "), 300);
        if line.is_empty() {
            return;
        }
        self.lines.push((at_ms, line));
        let extra = self.lines.len().saturating_sub(MAX_LINES);
        self.lines.drain(..extra);
    }

    /// A digest is due when something waits and the period has passed.
    pub fn due(&self, now_ms: u64, every_hours: u64) -> bool {
        !self.lines.is_empty() && now_ms.saturating_sub(self.last_sent_ms) >= every_hours.max(1) * 3_600_000
    }

    /// The digest text (oldest first) with times as `HH:MM` UTC offsets applied.
    pub fn render(&self, utc_offset_secs: i32) -> String {
        let mut s = format!("Blade: {} update(s) since the last digest.\n\n", self.lines.len());
        for (at, l) in &self.lines {
            s.push_str(&format!("{}  {l}\n", mn_assistant::fmt_hhmm(at / 1000, utc_offset_secs)));
        }
        s.push_str("\nApprove or deny waiting items in the app, or by phone (approve <n>).\n");
        s
    }

    pub fn clear(&mut self, now_ms: u64) {
        self.lines.clear();
        self.last_sent_ms = now_ms;
    }
}

// ------------------------------------------------------------------ SMTP

trait Io: Read + Write + Send {}
impl<T: Read + Write + Send> Io for T {}

fn tls_config() -> Arc<rustls::ClientConfig> {
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    Arc::new(rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider())).with_safe_default_protocol_versions().expect("TLS versions").with_root_certificates(roots).with_no_client_auth())
}

fn wrap_tls(host: &str, tcp: TcpStream) -> Result<Box<dyn Io>, ChannelError> {
    let name = rustls::pki_types::ServerName::try_from(host.to_string()).map_err(|_| ChannelError::Refused("bad SMTP host name".into()))?;
    let conn = rustls::ClientConnection::new(tls_config(), name).map_err(|e| ChannelError::Transport(format!("TLS: {e}")))?;
    Ok(Box::new(rustls::StreamOwned::new(conn, tcp)))
}

struct Smtp {
    r: BufReader<Box<dyn Io>>,
}

impl Smtp {
    fn read_reply(&mut self) -> Result<(u16, String), ChannelError> {
        let mut text = String::new();
        loop {
            let mut line = String::new();
            let n = self.r.read_line(&mut line).map_err(|e| ChannelError::Transport(format!("SMTP: {e}")))?;
            if n == 0 {
                return Err(ChannelError::Transport("SMTP: the server closed the connection".into()));
            }
            if line.len() < 3 {
                return Err(ChannelError::Transport("SMTP: odd reply".into()));
            }
            let code: u16 = line[..3].parse().map_err(|_| ChannelError::Transport("SMTP: odd reply".into()))?;
            text.push_str(line.get(4..).unwrap_or("").trim_end());
            text.push('\n');
            if line.as_bytes().get(3) != Some(&b'-') {
                return Ok((code, text));
            }
        }
    }

    fn cmd(&mut self, line: &str, want: u16, what: &str) -> Result<String, ChannelError> {
        let w = self.r.get_mut();
        w.write_all(line.as_bytes()).and_then(|_| w.write_all(b"\r\n")).and_then(|_| w.flush()).map_err(|e| ChannelError::Transport(format!("SMTP: {e}")))?;
        let (code, text) = self.read_reply()?;
        if code / 100 != want / 100 {
            return Err(match code {
                535 | 534 | 530 => ChannelError::Unauthorized,
                c if c >= 500 => ChannelError::Api(format!("SMTP {what}: {code} {}", crate::clip(text.trim(), 200))),
                _ => ChannelError::Transport(format!("SMTP {what}: {code} {}", crate::clip(text.trim(), 200))),
            });
        }
        Ok(text)
    }
}

fn header_safe(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).collect()
}

/// The full message (headers + dot-stuffed body, CRLF line ends).
pub fn build_message(from: &str, to: &str, subject: &str, body: &str, date: &str, id: &str) -> String {
    let mut m = format!(
        "From: Blade <{}>\r\nTo: <{}>\r\nSubject: {}\r\nDate: {date}\r\nMessage-ID: <{id}@blade.local>\r\nMIME-Version: 1.0\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: 8bit\r\nAuto-Submitted: auto-generated\r\n\r\n",
        header_safe(from),
        header_safe(to),
        header_safe(subject)
    );
    for line in body.replace("\r\n", "\n").split('\n') {
        if line.starts_with('.') {
            m.push('.');
        }
        m.push_str(line);
        m.push_str("\r\n");
    }
    m
}

/// Send one message. `password` may be empty for a relay without AUTH.
pub fn send_mail(cfg: &EmailConfig, password: &str, subject: &str, body: &str) -> Result<(), ChannelError> {
    cfg.validate().map_err(ChannelError::Refused)?;
    let host = cfg.host.trim();
    let tcp = TcpStream::connect((host, cfg.port)).map_err(|e| ChannelError::Transport(format!("SMTP connect: {e}")))?;
    tcp.set_read_timeout(Some(Duration::from_secs(30))).ok();
    tcp.set_write_timeout(Some(Duration::from_secs(30))).ok();
    let first: Box<dyn Io> = match cfg.security {
        Security::Tls => wrap_tls(host, tcp.try_clone().map_err(|e| ChannelError::Transport(e.to_string()))?)?,
        _ => Box::new(tcp.try_clone().map_err(|e| ChannelError::Transport(e.to_string()))?),
    };
    let mut s = Smtp { r: BufReader::new(first) };
    let (code, _) = s.read_reply()?;
    if code != 220 {
        return Err(ChannelError::Transport(format!("SMTP greeting {code}")));
    }
    let mut ehlo = s.cmd("EHLO blade.local", 250, "EHLO")?;
    if cfg.security == Security::StartTls {
        if !ehlo.to_ascii_uppercase().contains("STARTTLS") {
            return Err(ChannelError::Refused("the SMTP server does not offer STARTTLS".into()));
        }
        s.cmd("STARTTLS", 220, "STARTTLS")?;
        s = Smtp { r: BufReader::new(wrap_tls(host, tcp)?) };
        ehlo = s.cmd("EHLO blade.local", 250, "EHLO")?;
    }
    if !cfg.username.trim().is_empty() {
        if !ehlo.to_ascii_uppercase().contains("AUTH") {
            return Err(ChannelError::Refused("the SMTP server does not offer AUTH".into()));
        }
        use base64::Engine as _;
        let token = base64::engine::general_purpose::STANDARD.encode(format!("\0{}\0{password}", cfg.username.trim()));
        s.cmd(&format!("AUTH PLAIN {token}"), 235, "AUTH")?;
    }
    s.cmd(&format!("MAIL FROM:<{}>", cfg.from.trim()), 250, "MAIL FROM")?;
    s.cmd(&format!("RCPT TO:<{}>", cfg.to.trim()), 250, "RCPT TO")?;
    s.cmd("DATA", 354, "DATA")?;
    let now = chrono_like_date();
    let id = format!("{:x}", crate::driver::now_ms());
    let msg = build_message(cfg.from.trim(), cfg.to.trim(), subject, body, &now, &id);
    s.cmd(&format!("{msg}."), 250, "message")?;
    let _ = s.cmd("QUIT", 221, "QUIT");
    Ok(())
}

/// An RFC 5322 date in UTC (no chrono dependency here).
fn chrono_like_date() -> String {
    let secs = crate::driver::now_ms() / 1000;
    let days = (secs / 86_400) as i64;
    let (h, m, s) = ((secs % 86_400) / 3600, (secs % 3600) / 60, secs % 60);
    // Civil from days (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let mo = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(mo <= 2);
    let wd = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"][days.rem_euclid(7) as usize];
    let mn = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"][(mo - 1) as usize];
    format!("{wd}, {d:02} {mn} {y} {h:02}:{m:02}:{s:02} +0000")
}

/// The email channel: `send` mails one message to the configured address
/// right away (buttons are left out: email has no way back in). `poll`
/// returns nothing after a short wait; digests are sent by the host.
pub struct EmailDigest {
    pub cfg: EmailConfig,
    password: String,
    sent: Mutex<u64>,
}

impl std::fmt::Debug for EmailDigest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EmailDigest").field("cfg", &self.cfg).field("password", &"<hidden>").finish()
    }
}

impl EmailDigest {
    pub fn new(cfg: EmailConfig, password: &str) -> Result<Self, String> {
        cfg.validate()?;
        Ok(EmailDigest { cfg, password: password.to_string(), sent: Mutex::new(0) })
    }

    /// Mail the digest. Clears it only when the mail went out.
    pub fn send_digest(&self, d: &mut Digest, now_ms: u64, utc_offset_secs: i32) -> Result<usize, ChannelError> {
        let n = d.lines.len();
        if n == 0 {
            return Ok(0);
        }
        send_mail(&self.cfg, &self.password, &format!("Blade digest: {n} update(s)"), &d.render(utc_offset_secs))?;
        d.clear(now_ms);
        *self.sent.lock().unwrap() += 1;
        Ok(n)
    }

    pub fn sent_count(&self) -> u64 {
        *self.sent.lock().unwrap()
    }
}

impl Channel for EmailDigest {
    fn id(&self) -> &str {
        "email"
    }
    /// Email is outgoing only: nothing comes in.
    fn poll(&mut self) -> Result<Vec<Incoming>, ChannelError> {
        std::thread::sleep(Duration::from_millis(500));
        Ok(vec![])
    }
    fn send(&self, msg: &Outgoing) -> Result<Option<i64>, ChannelError> {
        let mut body = msg.text.clone();
        if !msg.buttons.is_empty() {
            body.push_str("\n\nAnswer this in the app or by phone; email replies are not read.");
        }
        send_mail(&self.cfg, &self.password, "Blade", &body)?;
        *self.sent.lock().unwrap() += 1;
        Ok(None)
    }
    fn ack_button(&self, _: &str, _: &str) -> Result<(), ChannelError> {
        Ok(()) // never offered by email
    }
    fn clear_buttons(&self, _: &str, _: i64) -> Result<(), ChannelError> {
        Ok(()) // never offered by email
    }
    fn download(&self, _: &FileRef, _: u64) -> Result<Vec<u8>, ChannelError> {
        Err(ChannelError::Refused("email has no attachments to fetch".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    fn cfg(port: u16) -> EmailConfig {
        EmailConfig { enabled: true, host: "127.0.0.1".into(), port, security: Security::Plain, username: "me".into(), from: "blade@example.org".into(), to: "me@example.org".into(), to_self: true, every_hours: 24 }
    }

    /// A scripted SMTP server; returns what the client sent.
    fn fake_smtp(auth_ok: bool) -> (u16, std::thread::JoinHandle<String>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let t = std::thread::spawn(move || {
            let (s, _) = l.accept().unwrap();
            let mut w = s.try_clone().unwrap();
            let mut r = BufReader::new(s);
            let mut log = String::new();
            w.write_all(b"220 fake ESMTP\r\n").unwrap();
            let mut in_data = false;
            loop {
                let mut line = String::new();
                if r.read_line(&mut line).unwrap_or(0) == 0 {
                    break;
                }
                log.push_str(&line);
                if in_data {
                    if line == ".\r\n" {
                        in_data = false;
                        w.write_all(b"250 queued\r\n").unwrap();
                    }
                    continue;
                }
                let up = line.to_ascii_uppercase();
                let reply: &[u8] = if up.starts_with("EHLO") {
                    b"250-fake\r\n250 AUTH PLAIN\r\n"
                } else if up.starts_with("AUTH") {
                    if auth_ok { b"235 ok\r\n" } else { b"535 bad credentials\r\n" }
                } else if up.starts_with("DATA") {
                    in_data = true;
                    b"354 go\r\n"
                } else if up.starts_with("QUIT") {
                    w.write_all(b"221 bye\r\n").unwrap();
                    break;
                } else {
                    b"250 ok\r\n"
                };
                w.write_all(reply).unwrap();
            }
            log
        });
        (port, t)
    }

    #[test]
    fn config_rules() {
        assert!(valid_address("me@example.org") && !valid_address("me@localhost") && !valid_address("a b@x.org") && !valid_address("<a@x.org>"));
        let mut c = cfg(25);
        assert!(c.validate().is_ok());
        c.host = "smtp.example.org".into();
        assert!(c.validate().is_err(), "plain SMTP only to loopback");
        c.security = Security::StartTls;
        assert!(c.validate().is_ok());
        c.every_hours = 0;
        assert!(c.validate().is_err());
    }

    #[test]
    fn digest_batches_and_is_due_per_period() {
        let mut d = Digest::default();
        assert!(!d.due(10 * 3_600_000, 1), "nothing waits");
        d.push(1_000, "Build failed (2 errors)");
        d.push(2_000, "line\r\nbreak");
        assert!(d.due(3_600_000, 1));
        let text = d.render(0);
        assert!(text.contains("2 update(s)") && text.contains("Build failed") && text.contains("line  break"));
        d.clear(3_600_000);
        d.push(3_700_000, "x");
        assert!(!d.due(3_800_000, 1), "one per period");
        assert!(d.due(7_300_000, 1));
    }

    #[test]
    fn sends_a_digest_over_smtp_with_auth_and_dot_stuffing() {
        let (port, t) = fake_smtp(true);
        let e = EmailDigest::new(cfg(port), "pw-secret").unwrap();
        let mut d = Digest::default();
        d.push(0, "Print done: bracket");
        d.push(0, ".starts with a dot");
        assert_eq!(e.send_digest(&mut d, 99, 0).unwrap(), 2);
        assert!(d.lines.is_empty() && d.last_sent_ms == 99);
        let log = t.join().unwrap();
        assert!(log.contains("MAIL FROM:<blade@example.org>") && log.contains("RCPT TO:<me@example.org>"));
        assert!(log.contains("AUTH PLAIN AG1lAHB3LXNlY3JldA=="), "\\0me\\0pw-secret");
        assert!(log.contains("Subject: Blade digest: 2 update(s)") && log.contains("Print done: bracket"));
        assert!(log.contains("starts with a dot"));
        let m = build_message("a@x.org", "b@x.org", "S\r\nBcc: evil@x.org", "one\n.two\n", "d", "1");
        assert!(m.contains("\r\n..two\r\n"), "dot-stuffed");
        assert!(m.contains("Subject: SBcc: evil@x.org\r\n"), "no header injection");
        assert!(!format!("{e:?}").contains("pw-secret"));
    }

    #[test]
    fn a_refused_password_keeps_the_digest() {
        let (port, t) = fake_smtp(false);
        let e = EmailDigest::new(cfg(port), "wrong").unwrap();
        let mut d = Digest::default();
        d.push(0, "x");
        assert_eq!(e.send_digest(&mut d, 5, 0), Err(ChannelError::Unauthorized));
        assert_eq!(d.lines.len(), 1);
        drop(e);
        let _ = t.join();
    }
}
