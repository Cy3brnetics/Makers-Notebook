//! Text for AI use: article HTML goes through mn-web's page reader (with the
//! `web-reader` feature) and pages are shaped into min text, an outline or
//! one section within a token budget.

use serde::{Deserialize, Serialize};

use crate::page::{outline, section_of};
use crate::{Error, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// Readable text, trimmed to the budget.
    #[default]
    Min,
    /// Headings only.
    Outline,
    /// One section (by heading text or slug).
    Section,
    /// The whole text (still capped).
    Full,
}

/// Rough token estimate (the privacy crate's estimator).
pub fn tokens(s: &str) -> usize {
    mn_privacy::estimate_tokens(s) as usize
}

/// HTML → (title, Markdown-ish text).
pub fn read_html(html: &str, base_url: &str) -> (String, String) {
    #[cfg(feature = "web-reader")]
    {
        let base = url::Url::parse(base_url).or_else(|_| url::Url::parse("zim://archive/")).ok();
        if let Some(base) = base {
            // Full text from the reader; mn-wiki shapes it (min/outline/section) itself
            // so wiki pages and ZIM articles behave the same.
            let opts = mn_web::reader::ReadOptions { mode: mn_web::reader::ReadMode::Full, max_chars: Some(400_000), ..Default::default() };
            let p = mn_web::reader::read_page(html, "text/html", &base, &opts);
            return (p.title, p.text);
        }
    }
    let _ = base_url;
    crate::zim::html::to_text(html)
}

/// True when article text goes through mn-web's reader.
pub const USES_WEB_READER: bool = cfg!(feature = "web-reader");

fn strip_front_matter(t: &str) -> &str {
    if let Some(rest) = t.strip_prefix("---\n").or_else(|| t.strip_prefix("---\r\n")) {
        if let Some(e) = rest.find("\n---") {
            let after = &rest[e + 4..];
            return after.strip_prefix('\n').or_else(|| after.strip_prefix("\r\n")).unwrap_or(after);
        }
    }
    t
}

/// Cut text to about `max_tokens`, at a paragraph or line break when possible.
pub fn budget(text: &str, max_tokens: usize) -> String {
    if tokens(text) <= max_tokens {
        return text.to_string();
    }
    let max_bytes = max_tokens.saturating_mul(4).max(16);
    let cut = crate::util::clip(text, max_bytes);
    let at = cut.rfind("\n\n").filter(|&i| i > max_bytes / 2).or_else(|| cut.rfind('\n').filter(|&i| i > max_bytes / 2)).unwrap_or(cut.len());
    format!("{}\n… (truncated)", cut[..at].trim_end())
}

/// Shape page text for a mode.
pub fn shape(text: &str, mode: Mode, section: Option<&str>, max_tokens: usize) -> Result<String> {
    let body = strip_front_matter(text);
    match mode {
        Mode::Outline => {
            let o = outline(body);
            Ok(if o.is_empty() { "(no headings)".into() } else { budget(&o, max_tokens) })
        }
        Mode::Section => {
            let h = section.filter(|s| !s.trim().is_empty()).ok_or_else(|| Error::Invalid("section mode needs a heading".into()))?;
            match section_of(body, h) {
                Some(s) => Ok(budget(&s, max_tokens)),
                None => Err(Error::NotFound(format!("no section \"{h}\"; headings: {}", crate::page::headings(body).iter().map(|x| x.text.as_str()).collect::<Vec<_>>().join(", ")))),
            }
        }
        Mode::Min => {
            let mut out = String::new();
            let mut blank = 0;
            for l in body.lines() {
                if l.trim().is_empty() {
                    blank += 1;
                    if blank > 1 {
                        continue;
                    }
                } else {
                    blank = 0;
                }
                out.push_str(l.trim_end());
                out.push('\n');
            }
            Ok(budget(out.trim(), max_tokens))
        }
        Mode::Full => Ok(budget(body.trim(), max_tokens.max(8000))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modes() {
        let t = "---\ntitle: x\n---\n# A\n\n\n\nintro\n## B\nb text\n### B1\nb1\n## C\nc\n";
        assert_eq!(shape(t, Mode::Outline, None, 100).unwrap(), "- A\n  - B\n    - B1\n  - C");
        assert_eq!(shape(t, Mode::Section, Some("b"), 100).unwrap(), "## B\nb text\n### B1\nb1");
        assert!(shape(t, Mode::Section, Some("zzz"), 100).unwrap_err().to_string().contains("headings: A, B, B1, C"));
        assert_eq!(shape(t, Mode::Min, None, 100).unwrap(), "# A\n\nintro\n## B\nb text\n### B1\nb1\n## C\nc");
        let long = "word ".repeat(2000);
        let b = shape(&long, Mode::Min, None, 50).unwrap();
        assert!(b.len() < 400 && b.ends_with("(truncated)"));
    }

    #[test]
    fn html_reads() {
        let (t, x) = read_html("<html><head><title>Bowline</title></head><body><h1>Bowline</h1><p>A loop knot.</p><script>x</script></body></html>", "zim://knots/C/Bowline");
        assert!(t.contains("Bowline"));
        assert!(x.contains("A loop knot."));
        assert!(!x.contains("<script") && !x.lines().any(|l| l.trim() == "x"));
    }
}
