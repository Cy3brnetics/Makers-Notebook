//! A tiny hand-written template syntax (no engine dependency):
//!
//! - `{{key}}` the value, escaped for the target language
//! - `{{{key}}}` the value as is (already escaped or generated code)
//! - `{{#key}}…{{/key}}` the inside when the value is truthy (not "", "false" or "0")
//! - `{{^key}}…{{/key}}` the inside when it is not
//!
//! Loops are done in Rust: render each item, then join into a raw variable.

use std::collections::BTreeMap;

pub type Vars = BTreeMap<String, String>;

pub fn truthy(v: &str) -> bool {
    !(v.is_empty() || v == "false" || v == "0")
}

/// Render `tpl` with `vars`; unknown keys are errors (templates are ours, so
/// this catches typos in tests).
pub fn render(tpl: &str, vars: &Vars, esc: fn(&str) -> String) -> Result<String, String> {
    let mut out = String::with_capacity(tpl.len() + 64);
    let mut rest = tpl;
    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let after = &rest[start..];
        if let Some(inner) = after.strip_prefix("{{{") {
            let end = inner.find("}}}").ok_or("unclosed {{{")?;
            let key = inner[..end].trim();
            out.push_str(vars.get(key).ok_or_else(|| format!("unknown template key {key}"))?);
            rest = &inner[end + 3..];
            continue;
        }
        let inner = &after[2..];
        let end = inner.find("}}").ok_or("unclosed {{")?;
        let tag = inner[..end].trim();
        rest = &inner[end + 2..];
        if let Some(key) = tag.strip_prefix('#').or_else(|| tag.strip_prefix('^')) {
            let neg = tag.starts_with('^');
            let (body, after_close) = section(rest, key)?;
            let val = vars.get(key).ok_or_else(|| format!("unknown template key {key}"))?;
            if truthy(val) != neg {
                out.push_str(&render(body, vars, esc)?);
            }
            rest = after_close;
        } else if tag.starts_with('/') {
            return Err(format!("unexpected {{{{{tag}}}}}"));
        } else {
            out.push_str(&esc(vars.get(tag).ok_or_else(|| format!("unknown template key {tag}"))?));
        }
    }
    out.push_str(rest);
    Ok(out)
}

/// The body up to the matching `{{/key}}` (nesting of the same key allowed), and what follows.
fn section<'a>(s: &'a str, key: &str) -> Result<(&'a str, &'a str), String> {
    let open_a = format!("{{{{#{key}}}}}");
    let open_b = format!("{{{{^{key}}}}}");
    let close = format!("{{{{/{key}}}}}");
    let mut depth = 0usize;
    let mut i = 0;
    while i < s.len() {
        let r = &s[i..];
        if r.starts_with(&open_a) || r.starts_with(&open_b) {
            depth += 1;
            i += open_a.len();
        } else if r.starts_with(&close) {
            if depth == 0 {
                return Ok((&s[..i], &s[i + close.len()..]));
            }
            depth -= 1;
            i += close.len();
        } else {
            i += r.chars().next().map(char::len_utf8).unwrap_or(1);
        }
    }
    Err(format!("missing {close}"))
}

pub fn esc_html(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&#39;"),
            c => o.push(c),
        }
    }
    o
}

/// HTML escaping plus `{` `}` (Svelte reads them as expressions).
pub fn esc_svelte(s: &str) -> String {
    esc_html(s).replace('{', "&#123;").replace('}', "&#125;")
}

/// Inside a C/C++ string literal (and safe from trigraphs).
pub fn esc_c(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => o.push_str("\\\\"),
            '"' => o.push_str("\\\""),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            '?' => o.push_str("\\?"),
            c if (c as u32) < 0x20 => o.push_str(&format!("\\x{:02x}", c as u32)),
            c => o.push(c),
        }
    }
    o
}

/// Inside a Python or JS double-quoted string literal.
pub fn esc_str(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => o.push_str("\\\\"),
            '"' => o.push_str("\\\""),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            '<' => o.push_str("\\x3c"), // never `</script>` inside inline JS
            '\u{2028}' => o.push_str("\\u2028"),
            '\u{2029}' => o.push_str("\\u2029"),
            c if (c as u32) < 0x20 => o.push_str(&format!("\\x{:02x}", c as u32)),
            c => o.push(c),
        }
    }
    o
}

/// Text in a comment line: no newlines, no comment terminators.
pub fn esc_comment(s: &str) -> String {
    s.replace(['\n', '\r'], " ").replace("*/", "* /").replace("-->", "-- >")
}

pub fn raw(s: &str) -> String {
    s.to_string()
}

/// JSON safe to put inside `<script>`: `<` escaped.
pub fn script_json(v: &serde_json::Value) -> String {
    serde_json::to_string(v).unwrap_or_default().replace('<', "\\u003c").replace('\u{2028}', "\\u2028").replace('\u{2029}', "\\u2029")
}

/// Build vars from pairs.
pub fn vars<const N: usize>(pairs: [(&str, String); N]) -> Vars {
    pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_values_sections_and_escapes() {
        let v = vars([("a", "<b>".into()), ("on", "true".into()), ("off", "".into()), ("code", "<i>".into())]);
        assert_eq!(render("x{{a}}y{{{code}}}", &v, esc_html).unwrap(), "x&lt;b&gt;y<i>");
        assert_eq!(render("{{#on}}1{{#off}}2{{/off}}{{^off}}3{{/off}}{{/on}}", &v, esc_html).unwrap(), "13");
        assert_eq!(render("{{#on}}a{{#on}}b{{/on}}c{{/on}}", &v, esc_html).unwrap(), "abc");
        assert!(render("{{nope}}", &v, esc_html).is_err());
        assert!(render("{{#on}}x", &v, esc_html).is_err());
        assert_eq!(esc_c("a\"b?\n"), "a\\\"b\\?\\n");
        assert_eq!(esc_str("</script>"), "\\x3c/script>");
        assert_eq!(esc_svelte("{x}"), "&#123;x&#125;");
    }
}
