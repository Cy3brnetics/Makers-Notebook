//! Secret scanning on top of `mn_privacy::scan`. The scanner only reports
//! placeholders, so the spans are recovered here to hash the values (for
//! exfiltration checks) and to redact selectively. Values are never kept.

use crate::keyed_hash;
use crate::turn::SecretHash;

/// Kinds that are guesses rather than recognised key formats.
pub(crate) const SOFT_KINDS: [&str; 3] = ["credential-assignment", "high-entropy", "url-credentials"];

pub(crate) struct Hit {
    pub start: usize,
    pub end: usize,
    pub kind: String,
    pub placeholder: String,
}

pub(crate) struct Scan {
    /// Text with every finding masked.
    pub masked: String,
    pub kinds: Vec<String>,
    /// Byte spans in the scanned text; `None` if they could not be recovered.
    pub hits: Option<Vec<Hit>>,
}

impl Scan {
    pub fn strong(&self) -> bool {
        self.kinds.iter().any(|k| !SOFT_KINDS.contains(&k.as_str()))
    }

    /// Distinct kinds, comma separated, for finding details.
    pub fn kind_list(&self) -> String {
        let mut k: Vec<&str> = self.kinds.iter().map(String::as_str).collect();
        k.sort_unstable();
        k.dedup();
        k.join(", ")
    }
}

pub(crate) fn scan(text: &str) -> Scan {
    let r = mn_privacy::scan_text(text);
    let mut kinds: Vec<String> = r.findings.iter().map(|f| f.kind.clone()).collect();
    let mut hits = align(text, &r);
    // The entropy rule can swallow a known key glued to a prefix (`t=ghp_…`)
    // and report it as a guess; look inside such hits for the real kind.
    if let Some(hits) = hits.as_mut() {
        for (i, h) in hits.iter_mut().enumerate() {
            if h.kind != "high-entropy" {
                continue;
            }
            let v = &text[h.start..h.end];
            for (at, _) in v.match_indices(['=', '/', '+']) {
                let inner = mn_privacy::scan_text(&v[at + 1..]);
                if let Some(k) = inner.findings.iter().find(|f| !SOFT_KINDS.contains(&f.kind.as_str())) {
                    h.kind = k.kind.clone();
                    kinds[i] = k.kind.clone();
                    break;
                }
            }
        }
    }
    Scan { masked: r.masked, kinds, hits }
}

/// Map the scanner's line/column findings back to byte spans of `text`.
fn align(text: &str, r: &mn_privacy::ScanResult) -> Option<Vec<Hit>> {
    let n = r.findings.len();
    if n == 0 {
        return Some(Vec::new());
    }
    let mut starts = Vec::with_capacity(n);
    let (mut line, mut col) = (1usize, 1usize);
    let mut chars = text.char_indices().peekable();
    for f in &r.findings {
        while !(line == f.line && col == f.column) {
            let (_, c) = chars.next()?;
            if c == '\n' {
                line += 1;
                col = 1;
            } else {
                col += 1;
            }
        }
        starts.push(chars.peek().map_or(text.len(), |(i, _)| *i));
    }
    let m = &r.masked;
    let mut mpos = starts[0];
    if m.get(..mpos)? != text.get(..mpos)? {
        return None;
    }
    let mut hits = Vec::with_capacity(n);
    for i in 0..n {
        let ph = &r.findings[i].placeholder;
        if !m.get(mpos..)?.starts_with(ph.as_str()) {
            return None;
        }
        let mend = mpos + ph.len();
        let end;
        if i + 1 == n {
            end = text.len().checked_sub(m.len() - mend)?;
            if text.get(end..)? != m.get(mend..)? {
                return None;
            }
        } else {
            let next_ph = r.findings[i + 1].placeholder.as_str();
            let next_start = starts[i + 1];
            let mut from = mend;
            let mut found = None;
            while let Some(off) = m.get(from..)?.find(next_ph) {
                let cand = from + off;
                if let Some(e) = next_start.checked_sub(cand - mend) {
                    if e > starts[i] && text.get(e..next_start).is_some_and(|t| Some(t) == m.get(mend..cand)) {
                        found = Some((e, cand));
                        break;
                    }
                }
                from = cand + 1;
            }
            let (e, cand) = found?;
            end = e;
            mpos = cand;
        }
        if end <= starts[i] || !text.is_char_boundary(end) {
            return None;
        }
        hits.push(Hit { start: starts[i], end, kind: r.findings[i].kind.clone(), placeholder: ph.clone() });
    }
    Some(hits)
}

/// Mask only the hits `pick` accepts. Returns the text and how many were masked.
pub(crate) fn mask_where(text: &str, hits: &[Hit], mut pick: impl FnMut(&Hit, &str) -> bool) -> (String, usize) {
    let mut out = String::with_capacity(text.len());
    let (mut pos, mut n) = (0, 0);
    for h in hits {
        if pick(h, &text[h.start..h.end]) {
            out.push_str(&text[pos..h.start]);
            out.push_str(&h.placeholder);
            pos = h.end;
            n += 1;
        }
    }
    out.push_str(&text[pos..]);
    (out, n)
}

/// Longest slice of a secret that gets hashed; longer values use their middle.
const MARK_MAX: usize = 64;
const MARK_MIN: usize = 8;

fn mark(form: &str, out: &mut Vec<SecretHash>) {
    let b = form.as_bytes();
    if b.len() < MARK_MIN {
        return;
    }
    let b = if b.len() > MARK_MAX { &b[b.len() / 2 - MARK_MAX / 2..b.len() / 2 + MARK_MAX / 2] } else { b };
    let m = SecretHash { len: b.len(), hash: keyed_hash(&[b]) };
    if !out.contains(&m) {
        out.push(m);
    }
}

/// Hashes of each secret value and of its common encodings.
pub(crate) fn marks(text: &str, hits: &[Hit]) -> Vec<SecretHash> {
    let mut out = Vec::new();
    for h in hits {
        let v = &text[h.start..h.end];
        if v.len() < MARK_MIN {
            continue;
        }
        mark(v, &mut out);
        mark(&base64(v.as_bytes(), false), &mut out);
        mark(&base64(v.as_bytes(), true), &mut out);
        mark(&v.bytes().map(|b| format!("{b:02x}")).collect::<String>(), &mut out);
        mark(&percent_encode(v), &mut out);
    }
    out
}

/// Unpadded base64, standard or URL-safe alphabet.
pub(crate) fn base64(data: &[u8], url_safe: bool) -> String {
    const STD: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    const URL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let abc = if url_safe { URL } else { STD };
    let mut out = String::with_capacity(data.len() * 4 / 3 + 3);
    for chunk in data.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..=chunk.len() {
            out.push(abc[((n >> (18 - 6 * i)) & 63) as usize] as char);
        }
    }
    out
}

fn percent_encode(v: &str) -> String {
    let mut out = String::with_capacity(v.len());
    for b in v.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "AKIAIOSFODNN7EXAMPLE";
    const GH: &str = "ghp_0123456789abcdefghijABCDEFGHIJ012345";

    #[test]
    fn spans_point_at_the_secret_values() {
        let text = format!("first {KEY} then\nsecond line é {GH} end");
        let s = scan(&text);
        let hits = s.hits.as_ref().expect("aligned");
        assert_eq!(hits.len(), 2);
        assert_eq!(&text[hits[0].start..hits[0].end], KEY);
        assert_eq!(&text[hits[1].start..hits[1].end], GH);
        assert!(s.strong());
        assert!(!s.masked.contains(KEY));
    }

    #[test]
    fn selective_masking_keeps_the_rest() {
        let text = format!("a {KEY} b {GH} c");
        let s = scan(&text);
        let (out, n) = mask_where(&text, s.hits.as_ref().unwrap(), |h, _| h.kind == "aws-key");
        assert_eq!(n, 1);
        assert!(!out.contains(KEY) && out.contains(GH));
    }

    #[test]
    fn keys_glued_to_a_prefix_keep_their_kind() {
        let s = scan(&format!("t={GH}"));
        assert_eq!(s.kinds, ["github-token"]);
        assert!(s.strong());
    }

    #[test]
    fn base64_matches_known_vectors() {
        assert_eq!(base64(b"foobar", false), "Zm9vYmFy");
        assert_eq!(base64(b"fooba", false), "Zm9vYmE");
        assert_eq!(base64(b"f", false), "Zg");
        assert_eq!(base64(&[0xfb, 0xff], true), "-_8");
    }

    #[test]
    fn marks_cover_encodings() {
        let text = format!("k {KEY}");
        let s = scan(&text);
        let m = marks(&text, s.hits.as_ref().unwrap());
        assert!(m.len() >= 3);
        assert!(m.iter().any(|x| x.len == KEY.len()));
    }
}
