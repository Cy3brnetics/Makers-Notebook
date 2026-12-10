//! Small text and path helpers shared by the wiki and ZIM code.

use std::path::{Component, Path, PathBuf};

/// Lookup key for page names: case-insensitive, and spaces, `_` and `-` are
/// the same character (GitHub wikis store `[[Page Name]]` as `Page-Name.md`).
pub fn name_key(s: &str) -> String {
    s.trim()
        .chars()
        .map(|c| match c {
            ' ' | '_' | '-' => '-',
            c => c.to_lowercase().next().unwrap_or(c),
        })
        .collect()
}

/// GitHub-style heading anchor: lowercase, punctuation dropped, spaces to `-`.
pub fn slug(s: &str) -> String {
    let mut out = String::new();
    for c in s.trim().chars() {
        if c.is_alphanumeric() {
            out.extend(c.to_lowercase());
        } else if c == ' ' || c == '-' {
            out.push('-');
        } else if c == '_' {
            out.push('_');
        }
    }
    out
}

/// `Getting-Started` → `Getting Started`.
pub fn humanize(stem: &str) -> String {
    stem.replace(['-', '_'], " ").trim().to_string()
}

/// File stem of a `/`-separated path, without a `.md` extension.
pub fn stem(rel: &str) -> &str {
    let name = rel.rsplit('/').next().unwrap_or(rel);
    strip_md(name)
}

pub fn strip_md(s: &str) -> &str {
    // Compare bytes, then cut only on a char boundary (a non-ASCII name must never panic).
    let ends = |ext: &str| s.len() >= ext.len() && s.as_bytes()[s.len() - ext.len()..].eq_ignore_ascii_case(ext.as_bytes()) && s.is_char_boundary(s.len() - ext.len());
    if ends(".md") {
        &s[..s.len() - 3]
    } else if ends(".markdown") {
        &s[..s.len() - 9]
    } else {
        s
    }
}

pub fn is_md(s: &str) -> bool {
    strip_md(s).len() != s.len()
}

/// Directory part of a `/`-separated path (`""` at the root).
pub fn dir_of(rel: &str) -> &str {
    rel.rfind('/').map(|i| &rel[..i]).unwrap_or("")
}

/// Join and normalise `/`-separated segments. `None` when `..` climbs above the root.
pub fn join_norm(dir: &str, target: &str) -> Option<String> {
    let mut parts: Vec<&str> = if target.starts_with('/') { Vec::new() } else { dir.split('/').filter(|s| !s.is_empty()).collect() };
    for seg in target.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            s => parts.push(s),
        }
    }
    Some(parts.join("/"))
}

/// Relative path from directory `from_dir` to file `to` (both root-relative).
pub fn relative(from_dir: &str, to: &str) -> String {
    let a: Vec<&str> = from_dir.split('/').filter(|s| !s.is_empty()).collect();
    let b: Vec<&str> = to.split('/').filter(|s| !s.is_empty()).collect();
    let common = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let mut out: Vec<&str> = std::iter::repeat_n("..", a.len() - common).collect();
    out.extend(&b[common..]);
    out.join("/")
}

pub fn percent_decode(s: &str) -> String {
    if !s.contains('%') {
        return s.to_string();
    }
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            let h = (b[i + 1] as char).to_digit(16);
            let l = (b[i + 2] as char).to_digit(16);
            if let (Some(h), Some(l)) = (h, l) {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Encode the characters that break a Markdown link destination.
pub fn link_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            ' ' => out.push_str("%20"),
            '(' => out.push_str("%28"),
            ')' => out.push_str("%29"),
            '<' => out.push_str("%3C"),
            '>' => out.push_str("%3E"),
            '"' => out.push_str("%22"),
            c => out.push(c),
        }
    }
    out
}

/// Percent-encode a path for an HTML `href` (keeps `/`).
pub fn href_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"/-_.~!$&'()*+,;=:@".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

pub fn html_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn base64(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let n = (chunk[0] as u32) << 16 | (*chunk.get(1).unwrap_or(&0) as u32) << 8 | *chunk.get(2).unwrap_or(&0) as u32;
        out.push(B64[(n >> 18) as usize & 63] as char);
        out.push(B64[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { B64[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { B64[n as usize & 63] as char } else { '=' });
    }
    out
}

/// CRC-32 (IEEE), used by the XZ container.
pub fn crc32(data: &[u8]) -> u32 {
    static TABLE: std::sync::OnceLock<[u32; 256]> = std::sync::OnceLock::new();
    let t = TABLE.get_or_init(|| {
        let mut t = [0u32; 256];
        for (i, e) in t.iter_mut().enumerate() {
            let mut c = i as u32;
            for _ in 0..8 {
                c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
            }
            *e = c;
        }
        t
    });
    let mut c = !0u32;
    for &b in data {
        c = t[((c ^ b as u32) & 0xFF) as usize] ^ (c >> 8);
    }
    !c
}

/// FNV-1a, to detect that a file changed between a dry run and its apply.
pub fn hash(s: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100_0000_01b3);
    }
    h
}

/// Write via a temp file in the same directory, then rename.
pub fn atomic_write(path: &Path, data: &[u8]) -> std::io::Result<()> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let tmp = path.with_file_name(format!(".{name}.mn-wiki-tmp"));
    std::fs::write(&tmp, data)?;
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// A `/`-separated relative path with no `..`, root or drive components.
pub fn safe_rel(rel: &str) -> Option<String> {
    let norm = rel.replace('\\', "/");
    if norm.is_empty() || norm.contains('\0') || norm.starts_with('/') {
        return None;
    }
    let p = Path::new(&norm);
    let mut parts = Vec::new();
    for c in p.components() {
        match c {
            Component::Normal(s) => parts.push(s.to_string_lossy().into_owned()),
            Component::CurDir => {}
            _ => return None,
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

pub fn rel_of(root: &Path, p: &Path) -> String {
    p.strip_prefix(root).unwrap_or(p).to_string_lossy().replace('\\', "/")
}

pub fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

pub fn mtime_secs(p: &Path) -> u64 {
    std::fs::metadata(p).and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs()).unwrap_or(0)
}

/// Lowercase alphanumeric words of at least two characters.
pub fn words(s: &str) -> Vec<String> {
    s.split(|c: char| !c.is_alphanumeric()).filter(|w| w.chars().count() >= 2).map(|w| w.to_lowercase()).collect()
}

pub const STOP: &[&str] = &["the", "and", "for", "with", "that", "this", "from", "are", "was", "how", "what", "why", "can", "you", "use", "not", "but", "its", "into", "of", "to", "in", "on", "is", "it", "an", "or", "be", "by", "as", "at", "if", "do"];

/// Query terms: words minus stop words (all words if only stop words).
pub fn terms(q: &str) -> Vec<String> {
    let all = words(q);
    let t: Vec<String> = all.iter().filter(|w| !STOP.contains(&w.as_str())).cloned().collect();
    let mut t = if t.is_empty() { all } else { t };
    t.dedup();
    t
}

/// Truncate to at most `max` bytes on a char boundary.
pub fn clip(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut i = max;
    while !s.is_char_boundary(i) {
        i -= 1;
    }
    &s[..i]
}

pub fn canon(p: &Path) -> PathBuf {
    p.canonicalize().unwrap_or_else(|_| p.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_md_never_cuts_inside_a_character() {
        // "Dvořák" style names: the 9-byte ".markdown" window starts mid-character.
        assert_eq!(strip_md("Dvořák.txt"), "Dvořák.txt");
        assert_eq!(strip_md("příliš žluťoučký"), "příliš žluťoučký");
        assert_eq!(strip_md("ř.md"), "ř");
        assert_eq!(strip_md("Ř.MARKDOWN"), "Ř");
        assert!(!is_md("žř"));
    }

    #[test]
    fn keys_and_paths() {
        assert_eq!(name_key("Getting Started"), name_key("getting-started"));
        assert_eq!(slug("Wiring & power: 5V!"), "wiring--power-5v");
        assert_eq!(join_norm("a/b", "../c/d.md").unwrap(), "a/c/d.md");
        assert!(join_norm("a", "../../x").is_none());
        assert_eq!(relative("a/b", "a/c/d.md"), "../c/d.md");
        assert_eq!(relative("", "x.md"), "x.md");
        assert_eq!(percent_decode("My%20Page.md"), "My Page.md");
        assert_eq!(percent_decode("100%"), "100%");
        assert_eq!(base64(b"hello"), "aGVsbG8=");
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert!(safe_rel("../x").is_none());
        assert_eq!(safe_rel("./a//b.md").unwrap(), "a/b.md");
    }
}
