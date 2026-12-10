//! Every identifier that reaches the engine API, a CLI argv or an SSH exec
//! line goes through one of these first. They are allow-lists: a value is
//! accepted only when it matches the engine's own grammar, and nothing that
//! could start a CLI option (`-…`), break out of a path (`..`) or carry a
//! control character gets through.

use crate::error::{Result, SquirrelError};
use std::path::Path;

fn bad(what: &str, v: &str) -> SquirrelError {
    let shown: String = v.chars().take(60).map(|c| if c.is_control() { '?' } else { c }).collect();
    SquirrelError::Invalid(format!("not a valid {what}: {shown:?}"))
}

fn is_hex(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

/// A name the engine would accept: `[a-zA-Z0-9][a-zA-Z0-9_.-]*`.
fn engine_name(s: &str, max: usize) -> bool {
    let b = s.as_bytes();
    !b.is_empty() && b.len() <= max && b[0].is_ascii_alphanumeric() && b.iter().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.' | b'-'))
}

/// Container id (or unique prefix) or name.
pub fn container_ref(s: &str) -> Result<&str> {
    if engine_name(s, 255) {
        Ok(s)
    } else {
        Err(bad("container id or name", s))
    }
}

/// A new container name (rename): the engine's name grammar, at least 2 chars.
pub fn container_name(s: &str) -> Result<&str> {
    let s2 = s.strip_prefix('/').unwrap_or(s);
    if s2.len() >= 2 && engine_name(s2, 128) {
        Ok(s2)
    } else {
        Err(bad("container name (letters, digits, _ . -; 2 to 128 characters)", s))
    }
}

pub fn volume_name(s: &str) -> Result<&str> {
    if engine_name(s, 255) {
        Ok(s)
    } else {
        Err(bad("volume name", s))
    }
}

pub fn network_ref(s: &str) -> Result<&str> {
    if engine_name(s, 255) {
        Ok(s)
    } else {
        Err(bad("network id or name", s))
    }
}

/// Exec instance ids are 64 hex characters.
pub fn exec_id(s: &str) -> Result<&str> {
    if is_hex(s) && s.len() == 64 {
        Ok(s)
    } else {
        Err(bad("exec id", s))
    }
}

/// Compose project names: `^[a-z0-9][a-z0-9_-]*$` (compose's own rule).
pub fn project_name(s: &str) -> Result<&str> {
    let b = s.as_bytes();
    let ok = !b.is_empty() && b.len() <= 100 && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit()) && b.iter().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'_' | b'-'));
    if ok {
        Ok(s)
    } else {
        Err(bad("compose project name (a-z, 0-9, _ and -)", s))
    }
}

fn path_chars_ok(s: &str) -> bool {
    !s.is_empty() && s.len() <= 4096 && !s.chars().any(|c| c.is_control())
}

fn no_dot_dot(s: &str) -> bool {
    !s.split(['/', '\\']).any(|c| c == "..")
}

/// An absolute compose file path (`.yml`/`.yaml`), no `..`, no control characters.
pub fn compose_path(s: &str) -> Result<&str> {
    let lower = s.to_ascii_lowercase();
    let ok = path_chars_ok(s) && Path::new(s).is_absolute() && no_dot_dot(s) && (lower.ends_with(".yml") || lower.ends_with(".yaml")) && !s.starts_with('-');
    if ok {
        Ok(s)
    } else {
        Err(bad("compose file path (absolute, ending in .yml or .yaml)", s))
    }
}

/// An absolute local path chosen by the user (save dialogs, build contexts).
pub fn local_path(s: &str) -> Result<&str> {
    if path_chars_ok(s) && Path::new(s).is_absolute() && no_dot_dot(s) && !s.starts_with('-') {
        Ok(s)
    } else {
        Err(bad("absolute local path", s))
    }
}

/// An absolute path inside a container (copy-out, path stat).
pub fn container_path(s: &str) -> Result<&str> {
    if path_chars_ok(s) && s.starts_with('/') && no_dot_dot(s) {
        Ok(s)
    } else {
        Err(bad("absolute path inside the container", s))
    }
}

/// A shell binary path for exec: absolute, plain characters, no arguments.
pub fn shell(s: &str) -> Result<&str> {
    let ok = s.starts_with('/') && s.len() <= 64 && no_dot_dot(s) && s.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'/' | b'_' | b'.' | b'-'));
    if ok {
        Ok(s)
    } else {
        Err(bad("shell path", s))
    }
}

const SIGNALS: &[&str] = &[
    "HUP", "INT", "QUIT", "ILL", "TRAP", "ABRT", "BUS", "FPE", "KILL", "USR1", "SEGV", "USR2", "PIPE", "ALRM", "TERM", "STKFLT", "CHLD", "CONT", "STOP", "TSTP", "TTIN", "TTOU", "URG", "XCPU", "XFSZ", "VTALRM", "PROF", "WINCH", "IO", "PWR", "SYS",
];

/// A signal name (`SIGKILL`, `KILL`) or number 1–64.
pub fn signal(s: &str) -> Result<&str> {
    if let Ok(n) = s.parse::<u32>() {
        if (1..=64).contains(&n) && !s.starts_with('0') {
            return Ok(s);
        }
        return Err(bad("signal", s));
    }
    let name = s.strip_prefix("SIG").unwrap_or(s);
    if SIGNALS.contains(&name) {
        Ok(s)
    } else {
        Err(bad("signal", s))
    }
}

fn is_rfc3339(s: &str) -> bool {
    crate::time::parse_rfc3339_ms(s).is_some()
}

/// `since`/`until` for logs and events: unix seconds, a duration like `10m`
/// or `1h30m`, or an RFC 3339 time.
pub fn since(s: &str) -> Result<&str> {
    let unix = !s.is_empty() && s.len() <= 24 && s.split_once('.').map_or(s.bytes().all(|c| c.is_ascii_digit()), |(a, b)| !a.is_empty() && a.bytes().all(|c| c.is_ascii_digit()) && b.bytes().all(|c| c.is_ascii_digit()));
    if unix || is_duration(s) || is_rfc3339(s) {
        Ok(s)
    } else {
        Err(bad("time (unix seconds, 10m, or 2024-05-01T10:00:00Z)", s))
    }
}

/// Go-style durations made of `<digits><unit>` pairs (h, m, s).
pub fn is_duration(s: &str) -> bool {
    if s.is_empty() || s.len() > 20 {
        return false;
    }
    let mut digits = 0;
    let mut pairs = 0;
    for c in s.chars() {
        if c.is_ascii_digit() {
            digits += 1;
        } else if matches!(c, 'h' | 'm' | 's') && digits > 0 {
            digits = 0;
            pairs += 1;
        } else {
            return false;
        }
    }
    digits == 0 && pairs > 0
}

/// Log tail count: `all`, or N capped at 100 000 lines.
pub fn tail(n: Option<u64>) -> String {
    match n {
        None => "all".into(),
        Some(n) => n.min(100_000).to_string(),
    }
}

/// An image reference (`[registry[:port]/]repo[:tag][@sha256:…]`), an image
/// id (`sha256:<64 hex>`) or an id prefix (12+ hex).
pub fn image_ref(s: &str) -> Result<&str> {
    let e = || bad("image reference", s);
    if s.is_empty() || s.len() > 512 || s.starts_with('-') || !s.is_ascii() || s.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(e());
    }
    if let Some(hex) = s.strip_prefix("sha256:") {
        return if is_hex(hex) && hex.len() == 64 { Ok(s) } else { Err(e()) };
    }
    if is_hex(s) && (12..=64).contains(&s.len()) {
        return Ok(s);
    }
    let (rest, digest) = match s.split_once('@') {
        Some((r, d)) => (r, Some(d)),
        None => (s, None),
    };
    if let Some(d) = digest {
        match d.strip_prefix("sha256:") {
            Some(hex) if is_hex(hex) && hex.len() == 64 => {}
            _ => return Err(e()),
        }
    }
    let (name, tag) = match rest.rfind(':') {
        Some(i) if !rest[i + 1..].contains('/') => (&rest[..i], Some(&rest[i + 1..])),
        _ => (rest, None),
    };
    if let Some(t) = tag {
        let tb = t.as_bytes();
        let ok = !tb.is_empty() && tb.len() <= 128 && (tb[0].is_ascii_alphanumeric() || tb[0] == b'_') && tb.iter().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.' | b'-'));
        if !ok {
            return Err(e());
        }
    }
    let comps: Vec<&str> = name.split('/').collect();
    let mut start = 0;
    if comps.len() > 1 && (comps[0].contains('.') || comps[0].contains(':') || comps[0] == "localhost") {
        if !domain_ok(comps[0]) {
            return Err(e());
        }
        start = 1;
    }
    if comps[start..].is_empty() || !comps[start..].iter().all(|c| path_component_ok(c)) {
        return Err(e());
    }
    Ok(s)
}

fn domain_ok(d: &str) -> bool {
    let (host, port) = match d.rsplit_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (d, None),
    };
    if let Some(p) = port {
        if p.is_empty() || p.len() > 5 || !p.bytes().all(|c| c.is_ascii_digit()) {
            return false;
        }
    }
    !host.is_empty()
        && host.split('.').all(|label| {
            let b = label.as_bytes();
            !b.is_empty() && b[0].is_ascii_alphanumeric() && b[b.len() - 1].is_ascii_alphanumeric() && b.iter().all(|c| c.is_ascii_alphanumeric() || *c == b'-')
        })
}

/// `[a-z0-9]+(?:(?:[._]|__|[-]*)[a-z0-9]+)*`
fn path_component_ok(c: &str) -> bool {
    let b = c.as_bytes();
    if b.is_empty() || !(b[0].is_ascii_lowercase() || b[0].is_ascii_digit()) || !(b[b.len() - 1].is_ascii_lowercase() || b[b.len() - 1].is_ascii_digit()) {
        return false;
    }
    let mut i = 0;
    while i < b.len() {
        let ch = b[i];
        if ch.is_ascii_lowercase() || ch.is_ascii_digit() {
            i += 1;
            continue;
        }
        // A separator run: ".", "_", "__" or "-"+.
        let start = i;
        while i < b.len() && matches!(b[i], b'.' | b'_' | b'-') {
            i += 1;
        }
        if i == start {
            return false;
        }
        let sep = &c[start..i];
        let ok = sep == "." || sep == "_" || sep == "__" || sep.bytes().all(|x| x == b'-');
        if !ok {
            return false;
        }
    }
    true
}

/// Label keys: reverse-DNS style, printable, no `=`.
pub fn label_key(s: &str) -> Result<&str> {
    let ok = !s.is_empty() && s.len() <= 256 && s.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b'_' | b'/')) && s.as_bytes()[0].is_ascii_alphanumeric();
    if ok {
        Ok(s)
    } else {
        Err(bad("label key", s))
    }
}

pub fn label_value(s: &str) -> Result<&str> {
    if s.len() <= 1024 && !s.chars().any(|c| c.is_control()) {
        Ok(s)
    } else {
        Err(bad("label value", s))
    }
}

/// Network/volume driver names.
pub fn driver(s: &str) -> Result<&str> {
    if engine_name(s, 64) {
        Ok(s)
    } else {
        Err(bad("driver name", s))
    }
}

/// POSIX single-quote one argument for a remote `sh -c` line (SSH exec
/// always goes through the remote login shell). Values are validated
/// first; this is defence in depth, not the only guard.
pub fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// Quote and join an argv for SSH exec. Newlines, carriage returns and NUL
/// are refused outright rather than quoted.
pub fn sh_join(argv: &[String]) -> Result<String> {
    if argv.is_empty() {
        return Err(SquirrelError::invalid("empty command"));
    }
    let mut out = Vec::with_capacity(argv.len());
    for a in argv {
        if a.contains(['\n', '\r', '\0']) {
            return Err(bad("command argument", a));
        }
        out.push(sh_quote(a));
    }
    Ok(out.join(" "))
}
