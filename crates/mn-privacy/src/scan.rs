//! Content scanner: find secrets in otherwise-allowed text and mask them.
//! Findings never contain the secret value.

use regex::Regex;
use serde::Serialize;
use std::collections::HashMap;
use std::sync::LazyLock;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Finding {
    pub kind: String,
    /// 1-based line of the match start.
    pub line: usize,
    /// 1-based column (in characters) of the match start.
    pub column: usize,
    /// The placeholder that replaced it, e.g. `[REDACTED:aws-key#1]`.
    pub placeholder: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ScanResult {
    pub masked: String,
    pub findings: Vec<Finding>,
}

struct Rule {
    kind: &'static str,
    re: Regex,
    /// Capture group holding the secret (0 = whole match).
    group: usize,
}

fn rule(kind: &'static str, pat: &str, group: usize) -> Rule {
    Rule { kind, re: Regex::new(pat).expect("valid scanner regex"), group }
}

static RULES: LazyLock<Vec<Rule>> = LazyLock::new(|| {
    vec![
        rule(
            "private-key",
            r"-----BEGIN [A-Z0-9 ]*PRIVATE KEY(?: BLOCK)?-----(?s:.*?)(?:-----END [A-Z0-9 ]*PRIVATE KEY(?: BLOCK)?-----|\z)",
            0,
        ),
        rule("aws-key", r"\b(?:AKIA|ASIA|AGPA|AIDA|AROA|ANPA)[0-9A-Z]{16}\b", 0),
        rule("github-token", r"\b(?:gh[pousr]_[A-Za-z0-9]{36,255}|github_pat_[A-Za-z0-9_]{22,255})\b", 0),
        rule("gitlab-token", r"\bglpat-[A-Za-z0-9_-]{20,}", 0),
        rule("slack-token", r"\bxox[abposr]-[A-Za-z0-9-]{10,}", 0),
        rule("anthropic-key", r"\bsk-ant-[A-Za-z0-9_-]{20,}", 0),
        rule("openai-key", r"\bsk-(?:proj-|svcacct-|admin-)?[A-Za-z0-9_-]{20,}", 0),
        rule("google-api-key", r"\bAIza[0-9A-Za-z_-]{35}\b", 0),
        rule("stripe-key", r"\b[sr]k_live_[0-9A-Za-z]{16,}", 0),
        rule("jwt", r"\beyJ[A-Za-z0-9_-]{5,}\.eyJ[A-Za-z0-9_-]{5,}\.[A-Za-z0-9_-]*", 0),
        rule("url-credentials", r"://[^\s/:@]+:([^\s/@]{3,})@", 1),
        rule(
            "credential-assignment",
            r#"(?i)\b[\w.-]*(?:password|passwd|pwd|secret|api[_-]?key|apikey|access[_-]?key|auth[_-]?token|access[_-]?token|token|private[_-]?key|passphrase)[\w.-]*["']?\s*(?:=|:|=>)\s*(?:"([^"\n]{3,})"|'([^'\n]{3,})'|([^\s"',;(){}\[\]<>]{4,}))"#,
            0,
        ),
    ]
});

static TOKEN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[A-Za-z0-9+/_=-]{24,}").unwrap());

/// Stateful masker: numbering is shared across every `scan` call so the same
/// secret gets the same placeholder across items, and different secrets of one
/// kind get distinct numbers.
#[derive(Debug, Default)]
pub struct Redactor {
    seen: HashMap<(&'static str, String), usize>,
    counts: HashMap<&'static str, usize>,
    pub entropy_threshold: f64,
}

struct Hit {
    start: usize,
    end: usize,
    kind: &'static str,
    prio: usize,
}

impl Redactor {
    pub fn new(entropy_threshold: f64) -> Self {
        Redactor { entropy_threshold, ..Default::default() }
    }

    fn placeholder(&mut self, kind: &'static str, value: &str) -> String {
        let n = match self.seen.get(&(kind, value.to_string())) {
            Some(n) => *n,
            None => {
                let c = self.counts.entry(kind).or_insert(0);
                *c += 1;
                self.seen.insert((kind, value.to_string()), *c);
                *c
            }
        };
        format!("[REDACTED:{kind}#{n}]")
    }

    pub fn scan(&mut self, text: &str) -> ScanResult {
        let mut hits: Vec<Hit> = Vec::new();
        for (prio, r) in RULES.iter().enumerate() {
            for caps in r.re.captures_iter(text) {
                let m = if r.kind == "credential-assignment" {
                    // Whichever value alternative matched.
                    (1..=3).find_map(|g| caps.get(g))
                } else {
                    caps.get(r.group)
                };
                if let Some(m) = m {
                    if r.kind == "credential-assignment"
                        && (is_placeholder(m.as_str()) || text[m.end()..].starts_with('('))
                    {
                        continue; // placeholder, template or function call
                    }
                    hits.push(Hit { start: m.start(), end: m.end(), kind: r.kind, prio });
                }
            }
        }
        if self.entropy_threshold > 0.0 {
            for m in TOKEN.find_iter(text) {
                if looks_random(m.as_str(), self.entropy_threshold) {
                    hits.push(Hit { start: m.start(), end: m.end(), kind: "high-entropy", prio: usize::MAX });
                }
            }
        }
        // Earliest first; on a tie the longer, then the more specific rule.
        hits.sort_by(|a, b| a.start.cmp(&b.start).then(b.end.cmp(&a.end)).then(a.prio.cmp(&b.prio)));
        let mut kept: Vec<Hit> = Vec::new();
        for h in hits {
            match kept.last_mut() {
                Some(last) if h.start < last.end => {
                    // Overlap: a later, wider hit absorbs nothing; drop it unless it
                    // fully contains the previous one (keep the wider range).
                    if h.start <= last.start && h.end > last.end {
                        *last = h;
                    }
                }
                _ => kept.push(h),
            }
        }
        let mut out = String::with_capacity(text.len());
        let mut findings = Vec::new();
        let mut pos = 0;
        for h in &kept {
            out.push_str(&text[pos..h.start]);
            let ph = self.placeholder(h.kind, &text[h.start..h.end]);
            out.push_str(&ph);
            let before = &text[..h.start];
            let line = before.matches('\n').count() + 1;
            let column = before[before.rfind('\n').map_or(0, |i| i + 1)..].chars().count() + 1;
            findings.push(Finding { kind: h.kind.to_string(), line, column, placeholder: ph });
            pos = h.end;
        }
        out.push_str(&text[pos..]);
        ScanResult { masked: out, findings }
    }
}

/// One-shot scan with the default entropy threshold.
pub fn scan_text(text: &str) -> ScanResult {
    Redactor::new(crate::policy::Policy::DEFAULT_ENTROPY).scan(text)
}

fn is_placeholder(v: &str) -> bool {
    v.starts_with("[REDACTED:") || v.starts_with("${") || v.starts_with("$(") || v.starts_with("<")
}

fn looks_random(tok: &str, threshold: f64) -> bool {
    if tok.starts_with("[REDACTED") {
        return false;
    }
    let (mut up, mut lo, mut dg) = (false, false, false);
    for c in tok.chars() {
        up |= c.is_ascii_uppercase();
        lo |= c.is_ascii_lowercase();
        dg |= c.is_ascii_digit();
    }
    // Needs a digit and a letter so identifiers and plain words are left alone.
    (dg && (up || lo)) && mn_file_engine::shannon_entropy(tok.as_bytes()) >= threshold
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(r: &ScanResult) -> Vec<&str> {
        r.findings.iter().map(|f| f.kind.as_str()).collect()
    }

    #[test]
    fn detects_known_formats() {
        let cases: &[(&str, &str)] = &[
            ("AKIAIOSFODNN7EXAMPLE", "aws-key"),
            ("ghp_abcdefghijklmnopqrstuvwxyz0123456789", "github-token"),
            ("github_pat_11ABCDEFG0abcdefghijkl_mnop", "github-token"),
            ("glpat-abcdefghij1234567890", "gitlab-token"),
            ("xoxb-123456789012-abcdefghij", "slack-token"),
            ("sk-ant-api03-abcdefghijklmnopqrstu", "anthropic-key"),
            ("sk-proj-abcdefghijklmnopqrstuvwx", "openai-key"),
            ("sk-abcdefghijklmnopqrstuvwx", "openai-key"),
            ("AIzaSyA1234567890abcdefghijklmnopqrstuv", "google-api-key"),
            ("eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0In0.abc123_-sig", "jwt"),
        ];
        for (s, k) in cases {
            let r = scan_text(&format!("x = {s} end"));
            assert_eq!(kinds(&r), vec![*k], "{s}");
            assert!(!r.masked.contains(s), "{s} leaked: {}", r.masked);
            assert!(r.masked.contains(&format!("[REDACTED:{k}#1]")));
        }
    }

    #[test]
    fn pem_block_multiline_and_truncated() {
        let pem = "pre\n-----BEGIN RSA PRIVATE KEY-----\nMIIEow\nabc\n-----END RSA PRIVATE KEY-----\npost";
        let r = scan_text(pem);
        assert_eq!(r.masked, "pre\n[REDACTED:private-key#1]\npost");
        assert_eq!((r.findings[0].line, r.findings[0].column), (2, 1));
        let trunc = scan_text("a\n-----BEGIN PRIVATE KEY-----\nMIIE\nxyz");
        assert_eq!(trunc.masked, "a\n[REDACTED:private-key#1]");
        assert!(!scan_text("-----BEGIN PUBLIC KEY-----\nabc\n-----END PUBLIC KEY-----").masked.contains("REDACTED"));
    }

    #[test]
    fn assignments_mask_value_only() {
        let r = scan_text("password = hunter22\nconst API_KEY = \"abc123xyz\";\nwifi_pass: ok\n{\"auth_token\": \"tok-12345\"}");
        assert_eq!(kinds(&r), vec!["credential-assignment"; 3]);
        assert!(r.masked.contains("password = [REDACTED:credential-assignment#1]"));
        assert!(r.masked.contains("API_KEY = \"[REDACTED:credential-assignment#2]\""));
        assert!(!r.masked.contains("hunter22") && !r.masked.contains("abc123xyz") && !r.masked.contains("tok-12345"));
        assert!(r.masked.contains("wifi_pass: ok"));
        // function calls and templates are not secrets
        assert!(scan_text("token = next_token();\npassword = ${PW}").findings.is_empty());
    }

    #[test]
    fn url_credentials() {
        let r = scan_text("mqtt://user:s3cretpw@broker:1883/x");
        assert_eq!(r.masked, "mqtt://user:[REDACTED:url-credentials#1]@broker:1883/x");
    }

    #[test]
    fn entropy_catches_unlabelled_tokens_but_not_prose_or_hashes() {
        let r = scan_text("blob: q8Zk2LmP9xVt4RbN7wYc3HsD6JfA1GeU");
        assert_eq!(kinds(&r), vec!["high-entropy"]);
        let calm = "the quick_brown_fox_jumps_over_the_lazy_dog and src/very/long/path/to/some/file_name.rs 0123456789abcdef0123456789abcdef01234567";
        assert!(scan_text(calm).findings.is_empty(), "{:?}", scan_text(calm));
        // threshold 0 disables
        assert!(Redactor::new(0.0).scan("q8Zk2LmP9xVt4RbN7wYc3HsD6JfA1GeU").findings.is_empty());
    }

    #[test]
    fn stable_placeholders_and_positions() {
        let mut red = Redactor::new(4.3);
        let a = red.scan("k1=AKIAIOSFODNN7EXAMPLE\n  k2=AKIAIOSFODNN7EXAMPL2\nk3=AKIAIOSFODNN7EXAMPLE");
        let phs: Vec<_> = a.findings.iter().map(|f| f.placeholder.as_str()).collect();
        assert_eq!(phs, ["[REDACTED:aws-key#1]", "[REDACTED:aws-key#2]", "[REDACTED:aws-key#1]"]);
        assert_eq!((a.findings[1].line, a.findings[1].column), (2, 6));
        // numbering persists across scans
        let b = red.scan("AKIAIOSFODNN7EXAMPL2 AKIAIOSFODNN7EXAMPL3");
        assert_eq!(b.masked, "[REDACTED:aws-key#2] [REDACTED:aws-key#3]");
        // findings serialize without values
        let j = serde_json::to_string(&a.findings).unwrap();
        assert!(!j.contains("IOSFODNN"));
    }

    #[test]
    fn clean_text_untouched_and_multibyte_ok() {
        let t = "héllo wörld\nint main() { return 0; }\n";
        let r = scan_text(t);
        assert_eq!(r.masked, t);
        let r = scan_text("ünï password=sekret99");
        assert_eq!(r.findings[0].column, 14);
        assert_eq!(r.masked, "ünï password=[REDACTED:credential-assignment#1]");
    }
}
