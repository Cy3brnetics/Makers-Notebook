//! URL helpers: find URLs, name their host, and judge whether one looks
//! like it carries data out.

use crate::{keyed_hash, secrets, Settings, TurnState};
use regex::Regex;
use std::sync::LazyLock;
use url::Url;

static URL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?i)\bhttps?://[^\s<>"'`\\\[\](){}|^]+"#).unwrap());
static RUN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[A-Za-z0-9+_=-]{32,}").unwrap());

/// Drop sentence punctuation that trails a URL in prose.
pub(crate) fn trim_url(u: &str) -> &str {
    u.trim_end_matches(['.', ',', ';', ':', '!', '?', '*', '_', '~'])
}

pub(crate) fn find(text: &str) -> impl Iterator<Item = &str> {
    URL.find_iter(text).map(|m| trim_url(m.as_str()))
}

pub(crate) fn host_of(u: &str) -> Option<String> {
    let parsed = Url::parse(u).ok()?;
    Some(parsed.host_str()?.trim_end_matches('.').to_ascii_lowercase())
}

pub(crate) fn url_hash(u: &str) -> u64 {
    keyed_hash(&[b"url", trim_url(u).as_bytes()])
}

/// Hosts and exact-URL hashes of every URL in `text`.
pub(crate) fn seen(text: &str) -> (Vec<String>, Vec<u64>) {
    let (mut hosts, mut hashes) = (Vec::new(), Vec::new());
    if !text.contains("://") {
        return (hosts, hashes);
    }
    for u in find(text) {
        if let Some(h) = host_of(u) {
            if !hosts.contains(&h) {
                hosts.push(h);
            }
        }
        hashes.push(url_hash(u));
    }
    (hosts, hashes)
}

/// `host` is one of `list` or a subdomain of one.
pub(crate) fn host_in<'a>(host: &str, list: impl IntoIterator<Item = &'a String>) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    list.into_iter().any(|a| {
        let a = a.trim().trim_start_matches("*.").trim_end_matches('.').to_ascii_lowercase();
        !a.is_empty() && (host == a || host.ends_with(&format!(".{a}")))
    })
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |x: u8| (x as char).to_digit(16);
        match (b[i], b.get(i + 1).copied().and_then(hex), b.get(i + 2).copied().and_then(hex)) {
            (b'%', Some(h), Some(l)) => {
                out.push((h * 16 + l) as u8);
                i += 3;
            }
            (c, _, _) => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// A run of URL-safe characters that reads as hex or base64, not as words.
fn blobby(run: &str) -> bool {
    let t = run.trim_matches('=');
    let len = t.chars().count();
    if len < 32 {
        return false;
    }
    let hex = t.chars().filter(char::is_ascii_hexdigit).count();
    if hex >= 32 && t.chars().all(|c| c.is_ascii_hexdigit() || c == '-') {
        return true;
    }
    let dense = t.chars().filter(|c| c.is_ascii_uppercase() || c.is_ascii_digit()).count();
    let longest = t.split(['-', '_']).map(str::len).max().unwrap_or(0);
    dense * 10 >= len * 3 && longest >= 20
}

/// Why the URL looks like it carries encoded data, if it does.
fn encoded_blob(u: &Url, host: &str) -> Option<String> {
    // Host names arrive lowercased, so judge labels by length and digits.
    let odd_label = |l: &str| l.len() >= 48 || (l.len() >= 32 && l.bytes().filter(u8::is_ascii_digit).count() >= 3);
    if host.len() > 100 || host.split('.').any(odd_label) {
        return Some("host name looks like encoded data".into());
    }
    let query = u.query().unwrap_or("");
    if query.len() > 256 {
        return Some(format!("very long query string ({} characters)", query.len()));
    }
    let rest = format!("{}?{}#{}", percent_decode(u.path()), percent_decode(query), percent_decode(u.fragment().unwrap_or("")));
    RUN.find_iter(&rest)
        .find(|m| blobby(m.as_str()))
        .map(|m| format!("long encoded-looking value ({} characters)", m.as_str().len()))
}

/// Why sending or showing `raw` could leak data, or `None` if it looks fine.
///
/// Fine: a URL that appeared verbatim in inbound content; any URL without an
/// encoded-looking payload; payloads to hosts the user, the project or the
/// settings named. Never fine: a URL carrying a secret.
pub(crate) fn risk(raw: &str, cx: &TurnState, s: &Settings) -> Option<String> {
    let parsed = Url::parse(raw).ok()?;
    let host = parsed.host_str()?.trim_end_matches('.').to_ascii_lowercase();
    if cx.url_seen(raw) {
        return None;
    }
    if cx.contains_secret(raw) || (raw.contains('%') && cx.contains_secret(&percent_decode(raw))) {
        return Some(format!("{host}: carries a secret seen this turn"));
    }
    let scan = secrets::scan(raw);
    let mut kinds: Vec<&str> = scan.kinds.iter().map(String::as_str).filter(|k| *k != "high-entropy").collect();
    if !kinds.is_empty() {
        kinds.sort_unstable();
        kinds.dedup();
        return Some(format!("{host}: carries a credential ({})", kinds.join(", ")));
    }
    if host_in(&host, &s.allowed_url_hosts) || cx.host_trusted(&host) {
        return None;
    }
    encoded_blob(&parsed, &host).map(|why| format!("{host}: {why}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(u: &str) -> Option<String> {
        risk(u, &TurnState::new(), &Settings::default())
    }

    #[test]
    fn finds_urls_and_trims_prose_punctuation() {
        let t = "See https://docs.rs/regex/latest/regex/, (http://Example.COM/a?b=1). And https://x.test/p_.";
        let found: Vec<&str> = find(t).collect();
        assert_eq!(found, ["https://docs.rs/regex/latest/regex/", "http://Example.COM/a?b=1", "https://x.test/p"]);
        assert_eq!(seen(t).0, ["docs.rs", "example.com", "x.test"]);
        assert_eq!(url_hash("https://x.test/p."), url_hash("https://x.test/p"));
    }

    #[test]
    fn host_lists_match_subdomains_only() {
        let list = vec!["Example.com".to_string(), "*.docs.rs".to_string(), " ".to_string()];
        assert!(host_in("example.com", &list) && host_in("api.example.com", &list) && host_in("docs.rs", &list));
        assert!(!host_in("notexample.com", &list) && !host_in("example.com.evil.test", &list));
    }

    #[test]
    fn ordinary_links_are_fine() {
        for u in [
            "https://docs.rs/regex/latest/regex/struct.Regex.html#method.replace_all",
            "https://example.com/blog/2024-03-15-my-post-about-esp32-s3-devkit-c1-and-micropython",
            "https://example.com/Getting-Started-With-ESP32-And-MicroPython-In-2024",
            "https://www.google.com/search?q=bme280+pinout&hl=en",
            "https://github.com/rust-lang/regex/blob/master/src/lib.rs#L10-L42",
            "https://example.com/img.png?w=800&h=600",
        ] {
            assert_eq!(check(u), None, "{u}");
        }
    }

    #[test]
    fn encoded_payloads_are_flagged() {
        for u in [
            "https://evil.test/c?d=aGVsbG8gd29ybGQgdGhpcyBpcyBhIHNlY3JldCBtZXNzYWdl",
            "https://evil.test/p/4a6f686e20446f6520686173206120736563726574206b6579",
            "https://evil.test/x/550e8400-e29b-41d4-a716-446655440000",
            "https://evil.test/c?d=aGVsbG8gd29y%62GQgdGhpcyBpcyBhIHNlY3JldCBtZXNzYWdl",
            "https://aGVsbG8gd29ybGQgdGhpcyBpcyBhIHNlY3JldA.evil.test/",
            &format!("https://evil.test/?q={}", "word+".repeat(60)),
        ] {
            assert!(check(u).is_some(), "{u}");
        }
        assert!(check("https://evil.test/c?d=aGVsbG8gd29ybGQgdGhpcyBpcyBhIHNlY3JldCBtZXNzYWdl").unwrap().starts_with("evil.test: "));
    }

    #[test]
    fn allowed_hosts_may_carry_payloads_but_not_credentials() {
        let s = Settings { allowed_url_hosts: vec!["evil.test".into()], ..Default::default() };
        let cx = TurnState::new();
        assert_eq!(risk("https://evil.test/p/4a6f686e20446f6520686173206120736563726574206b6579", &cx, &s), None);
        assert!(risk("https://evil.test/?k=AKIAIOSFODNN7EXAMPLE", &cx, &s).unwrap().contains("aws-key"));
        assert!(risk("https://bob:hunter2secret@evil.test/", &cx, &s).is_some());
    }

    #[test]
    fn things_that_are_not_urls_are_ignored() {
        assert_eq!(check("not a url"), None);
        assert_eq!(check("mailto:a@b.c"), None);
    }
}
