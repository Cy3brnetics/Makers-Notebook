//! Small shared helpers: secret detection, hashing, quoting, ANSI stripping.

use regex::Regex;
use sha2::{Digest, Sha256};
use std::sync::LazyLock;

/// Kinds from `mn_privacy::scan_text` that are guesses rather than known key formats.
const SOFT_KINDS: [&str; 3] = ["credential-assignment", "high-entropy", "url-credentials"];

/// Name segments that mark a variable as holding a secret.
const SECRET_WORDS: &[&str] = &["PASSWORD", "PASSWD", "PASSPHRASE", "SECRET", "SECRETS", "TOKEN", "TOKENS", "APIKEY", "CREDENTIAL", "CREDENTIALS", "PRIVATEKEY", "ACCESSKEY", "AUTHTOKEN", "PAT"];
/// Two-word secrets.
const SECRET_PAIRS: &[(&str, &str)] = &[("API", "KEY"), ("ACCESS", "KEY"), ("PRIVATE", "KEY"), ("SIGNING", "KEY"), ("ENCRYPTION", "KEY"), ("AUTH", "KEY")];
/// A last segment that makes the variable a pointer to a secret, not the secret.
const POINTER_WORDS: &[&str] = &["FILE", "PATH", "DIR", "URL", "URI", "ENDPOINT", "NAME", "ID", "LENGTH", "TTL", "EXPIRY", "HEADER", "TYPE", "ENABLED", "REQUIRED"];

/// Does an environment/build-arg name look like it holds a secret?
pub fn secret_name(name: &str) -> bool {
    let up = name.to_ascii_uppercase();
    let segs: Vec<&str> = up.split(['_', '-', '.']).filter(|s| !s.is_empty()).collect();
    if segs.is_empty() || segs.last().is_some_and(|l| POINTER_WORDS.contains(l)) {
        return false;
    }
    segs.iter().any(|s| SECRET_WORDS.contains(s)) || segs.windows(2).any(|w| SECRET_PAIRS.contains(&(w[0], w[1])))
}

/// Kinds of recognised secret formats in `text` (never the values).
///
/// The scanner's entropy and URL rules can swallow a known key glued to a
/// prefix (`https://ghp_…@`, `t=ghp_…`) and report only the softer kind, so
/// the pieces between delimiters are scanned too.
pub fn secret_kinds(text: &str) -> Vec<String> {
    let strong = |t: &str| mn_privacy::scan::scan_text(t).findings.into_iter().map(|f| f.kind).filter(|k| !SOFT_KINDS.contains(&k.as_str())).collect::<Vec<_>>();
    let mut kinds = strong(text);
    for piece in text.split(|c: char| c.is_whitespace() || "/@:='\",;()[]{}<>|&".contains(c)).filter(|p| p.len() >= 16) {
        kinds.extend(strong(piece));
    }
    kinds.sort();
    kinds.dedup();
    kinds
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let d = Sha256::digest(bytes);
    let mut s = String::with_capacity(64);
    for b in d {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

/// A JSON string array with `", "` separators, as people write exec form.
pub fn json_array(items: &[String]) -> String {
    let parts: Vec<String> = items.iter().map(|s| serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into())).collect();
    format!("[{}]", parts.join(", "))
}

static ANSI: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\x1b\[[0-9;?]*[ -/]*[@-~]|\x1b\][^\x07\x1b]*(\x07|\x1b\\)|\x1b[@-Z\\-_]").expect("regex"));

pub fn strip_ansi(s: &str) -> String {
    ANSI.replace_all(s, "").into_owned()
}

/// A relative path with safe characters and no `..`, `.` or empty segments
/// (`.` alone is allowed when `allow_dot`).
pub fn safe_rel_path(p: &str, allow_dot: bool) -> bool {
    if allow_dot && p == "." {
        return true;
    }
    !p.is_empty()
        && p.len() <= 200
        && !p.starts_with('/')
        && p.chars().all(|c| c.is_ascii_alphanumeric() || "._-/@+".contains(c))
        && p.split('/').all(|seg| !seg.is_empty() && seg != "." && seg != "..")
}

/// An absolute path with safe characters, not `/` itself.
pub fn safe_abs_path(p: &str) -> bool {
    p.len() > 1 && p.starts_with('/') && safe_rel_path(&p[1..], false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secret_names() {
        for yes in ["API_KEY", "NPM_TOKEN", "AWS_SECRET_ACCESS_KEY", "DB_PASSWORD", "JWT_SECRET", "GITHUB_PAT", "client-secret", "SIGNING_KEY"] {
            assert!(secret_name(yes), "{yes}");
        }
        for no in ["TOKENIZERS_PARALLELISM", "POSTGRES_PASSWORD_FILE", "PORT", "KEYBOARD", "TOKEN_URL", "AWS_ACCESS_KEY_ID", "SECRET_NAME", "MONKEY", "PATH"] {
            assert!(!secret_name(no), "{no}");
        }
    }

    #[test]
    fn paths() {
        assert!(safe_rel_path("src/main.js", false));
        assert!(!safe_rel_path("../x", false));
        assert!(!safe_rel_path("a//b", false));
        assert!(!safe_rel_path("a b", false));
        assert!(safe_rel_path(".", true) && !safe_rel_path(".", false));
        assert!(safe_abs_path("/data") && !safe_abs_path("/") && !safe_abs_path("data") && !safe_abs_path("/a/../b"));
    }

    #[test]
    fn ansi() {
        assert_eq!(strip_ansi("\x1b[31mred\x1b[0m \x1b]0;title\x07ok"), "red ok");
    }
}
