//! Document Cleanup Workbench (roadmap §3.19, Phase 2).
//!
//! Pure text transforms: whitespace and ANSI sanitizers, line tools, case
//! converters, encoders, radix and byte-order tools, hashes and regex
//! extraction. External formatters (clang-format, rustfmt, ruff, shfmt) run
//! as child processes over stdin and are optional.

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::process::{Command, Stdio};

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum WorkbenchError {
    #[error("invalid base64: {0}")]
    Base64(String),
    #[error("invalid hex: {0}")]
    Hex(String),
    #[error("decoded bytes are not UTF-8")]
    NotUtf8,
    #[error("invalid percent-encoding at byte {0}")]
    Url(usize),
    #[error("invalid regex: {0}")]
    Regex(String),
    #[error("cannot parse {0:?} as a base-{1} integer")]
    Radix(String, u32),
    #[error("byte swap width {0} does not divide the input length {1}")]
    SwapWidth(usize, usize),
    #[error("formatter {0} is not installed")]
    FormatterMissing(String),
    #[error("formatter failed: {0}")]
    FormatterFailed(String),
}

type Result<T> = std::result::Result<T, WorkbenchError>;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Case {
    Upper,
    Lower,
    Title,
    Sentence,
    Snake,
    Kebab,
    Camel,
    Pascal,
    Constant,
}

/// A text-to-text transform. Serialized with an `op` tag for the UI.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Transform {
    TrimTrailing,
    CollapseBlankLines,
    TabsToSpaces { width: usize },
    SpacesToTabs { width: usize },
    StripAnsi,
    StripInvisible,
    SortLines { reverse: bool, case_insensitive: bool, numeric: bool },
    UniqueLines,
    ReverseLines,
    RemoveEmptyLines,
    Case { case: Case },
    Base64Encode,
    Base64Decode,
    HexEncode,
    HexDecode,
    UrlEncode,
    UrlDecode,
    ByteSwap { width: usize },
}

pub fn apply(text: &str, t: &Transform) -> Result<String> {
    Ok(match t {
        Transform::TrimTrailing => map_lines(text, |l| l.trim_end().to_string()),
        Transform::CollapseBlankLines => collapse_blank_lines(text),
        Transform::TabsToSpaces { width } => tabs_to_spaces(text, (*width).max(1)),
        Transform::SpacesToTabs { width } => spaces_to_tabs(text, (*width).max(1)),
        Transform::StripAnsi => strip_ansi(text),
        Transform::StripInvisible => strip_invisible(text),
        Transform::SortLines { reverse, case_insensitive, numeric } => {
            sort_lines(text, *reverse, *case_insensitive, *numeric)
        }
        Transform::UniqueLines => unique_lines(text),
        Transform::ReverseLines => {
            let (lines, tail) = split_lines(text);
            join_lines(lines.into_iter().rev().collect(), tail)
        }
        Transform::RemoveEmptyLines => {
            let (lines, tail) = split_lines(text);
            join_lines(lines.into_iter().filter(|l| !l.trim().is_empty()).collect(), tail)
        }
        Transform::Case { case } => convert_case(text, *case),
        Transform::Base64Encode => base64::engine::general_purpose::STANDARD.encode(text.as_bytes()),
        Transform::Base64Decode => {
            let clean: String = text.chars().filter(|c| !c.is_whitespace()).collect();
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(clean.as_bytes())
                .or_else(|_| base64::engine::general_purpose::URL_SAFE.decode(clean.as_bytes()))
                .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(clean.as_bytes()))
                .map_err(|e| WorkbenchError::Base64(e.to_string()))?;
            String::from_utf8(bytes).map_err(|_| WorkbenchError::NotUtf8)?
        }
        Transform::HexEncode => hex_encode(text.as_bytes()),
        Transform::HexDecode => String::from_utf8(hex_decode(text)?).map_err(|_| WorkbenchError::NotUtf8)?,
        Transform::UrlEncode => url_encode(text),
        Transform::UrlDecode => url_decode(text)?,
        Transform::ByteSwap { width } => {
            let bytes = hex_decode(text)?;
            hex_encode(&byte_swap(&bytes, *width)?)
        }
    })
}

/// Split into lines, remembering whether the text ended with a newline and
/// which line ending it used.
fn split_lines(text: &str) -> (Vec<&str>, (bool, &'static str)) {
    let eol = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let trailing = text.ends_with('\n');
    let body = text.strip_suffix(eol).or_else(|| text.strip_suffix('\n')).unwrap_or(text);
    let lines = if text.is_empty() { vec![] } else { body.split(eol).collect() };
    (lines, (trailing, eol))
}

fn join_lines<S: AsRef<str>>(lines: Vec<S>, (trailing, eol): (bool, &str)) -> String {
    let mut out = lines.iter().map(|s| s.as_ref()).collect::<Vec<_>>().join(eol);
    if trailing && !lines.is_empty() {
        out.push_str(eol);
    }
    out
}

fn map_lines(text: &str, f: impl Fn(&str) -> String) -> String {
    let (lines, tail) = split_lines(text);
    join_lines(lines.into_iter().map(f).collect(), tail)
}

fn collapse_blank_lines(text: &str) -> String {
    let (lines, tail) = split_lines(text);
    let mut out: Vec<&str> = Vec::new();
    for l in lines {
        if l.trim().is_empty() && out.last().is_some_and(|p| p.trim().is_empty()) {
            continue;
        }
        out.push(l);
    }
    join_lines(out, tail)
}

fn tabs_to_spaces(text: &str, width: usize) -> String {
    map_lines(text, |l| {
        let mut out = String::new();
        let mut col = 0;
        for c in l.chars() {
            if c == '\t' {
                let n = width - col % width;
                out.extend(std::iter::repeat_n(' ', n));
                col += n;
            } else {
                out.push(c);
                col += 1;
            }
        }
        out
    })
}

/// Converts leading indentation only; spaces inside a line are content.
fn spaces_to_tabs(text: &str, width: usize) -> String {
    map_lines(text, |l| {
        let indent = l.len() - l.trim_start_matches(' ').len();
        format!("{}{}{}", "\t".repeat(indent / width), " ".repeat(indent % width), &l[indent..])
    })
}

/// Removes ANSI CSI and OSC escape sequences (colours, cursor moves, titles).
pub fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut it = text.chars().peekable();
    while let Some(c) = it.next() {
        if c != '\x1b' {
            out.push(c);
            continue;
        }
        match it.peek() {
            Some('[') => {
                it.next();
                // Parameters and intermediates, then one final byte 0x40–0x7E.
                for c in it.by_ref() {
                    if ('\x40'..='\x7e').contains(&c) {
                        break;
                    }
                }
            }
            Some(']') => {
                it.next();
                // Terminated by BEL or ESC \.
                while let Some(c) = it.next() {
                    if c == '\x07' {
                        break;
                    }
                    if c == '\x1b' && it.peek() == Some(&'\\') {
                        it.next();
                        break;
                    }
                }
            }
            Some(_) => {
                it.next();
            }
            None => {}
        }
    }
    out
}

/// Removes zero-width and bidi control characters (Trojan Source vectors).
pub fn strip_invisible(text: &str) -> String {
    text.chars()
        .filter(|c| {
            !matches!(*c as u32,
                0x200B..=0x200F | 0x202A..=0x202E | 0x2060..=0x2064 | 0x2066..=0x2069 | 0xFEFF | 0x00AD)
        })
        .collect()
}

fn sort_lines(text: &str, reverse: bool, ci: bool, numeric: bool) -> String {
    let (mut lines, tail) = split_lines(text);
    lines.sort_by(|a, b| {
        if numeric {
            let na = leading_number(a);
            let nb = leading_number(b);
            match (na, nb) {
                (Some(x), Some(y)) => return x.partial_cmp(&y).unwrap_or(std::cmp::Ordering::Equal),
                (Some(_), None) => return std::cmp::Ordering::Less,
                (None, Some(_)) => return std::cmp::Ordering::Greater,
                _ => {}
            }
        }
        if ci {
            a.to_lowercase().cmp(&b.to_lowercase())
        } else {
            a.cmp(b)
        }
    });
    if reverse {
        lines.reverse();
    }
    join_lines(lines, tail)
}

fn leading_number(s: &str) -> Option<f64> {
    let s = s.trim_start();
    let end = s
        .char_indices()
        .take_while(|(i, c)| c.is_ascii_digit() || *c == '.' || (*i == 0 && (*c == '-' || *c == '+')))
        .map(|(i, c)| i + c.len_utf8())
        .last()?;
    s[..end].parse().ok()
}

fn unique_lines(text: &str) -> String {
    let (lines, tail) = split_lines(text);
    let mut seen = std::collections::HashSet::new();
    join_lines(lines.into_iter().filter(|l| seen.insert(*l)).collect(), tail)
}

/// Split an identifier-ish string into lowercase words.
fn words(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let chars: Vec<char> = s.chars().collect();
    for (i, &c) in chars.iter().enumerate() {
        if !c.is_alphanumeric() {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
            continue;
        }
        let boundary = c.is_uppercase()
            && !cur.is_empty()
            && (chars[i - 1].is_lowercase()
                || chars[i - 1].is_ascii_digit()
                || chars.get(i + 1).is_some_and(|n| n.is_lowercase()) && chars[i - 1].is_uppercase());
        if boundary {
            out.push(std::mem::take(&mut cur));
        }
        cur.extend(c.to_lowercase());
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn capitalize(w: &str) -> String {
    let mut c = w.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

/// Case conversion is applied per line, so a list of identifiers converts
/// line by line.
pub fn convert_case(text: &str, case: Case) -> String {
    map_lines(text, |line| match case {
        Case::Upper => line.to_uppercase(),
        Case::Lower => line.to_lowercase(),
        Case::Title => line.split(' ').map(|w| capitalize(&w.to_lowercase())).collect::<Vec<_>>().join(" "),
        Case::Sentence => capitalize(&line.to_lowercase()),
        Case::Snake => words(line).join("_"),
        Case::Kebab => words(line).join("-"),
        Case::Constant => words(line).join("_").to_uppercase(),
        Case::Camel => {
            let w = words(line);
            w.iter().enumerate().map(|(i, s)| if i == 0 { s.clone() } else { capitalize(s) }).collect()
        }
        Case::Pascal => words(line).iter().map(|s| capitalize(s)).collect(),
    })
}

pub fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push(HEX[(b >> 4) as usize] as char);
        s.push(HEX[(b & 15) as usize] as char);
    }
    s
}

/// Accepts whitespace, `0x` prefixes, and `:`/`,` separators.
pub fn hex_decode(text: &str) -> Result<Vec<u8>> {
    let clean: String = text
        .replace("0x", "")
        .replace("0X", "")
        .chars()
        .filter(|c| !c.is_whitespace() && *c != ':' && *c != ',' && *c != '-')
        .collect();
    if !clean.len().is_multiple_of(2) {
        return Err(WorkbenchError::Hex("odd number of digits".into()));
    }
    (0..clean.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&clean[i..i + 2], 16).map_err(|_| WorkbenchError::Hex(clean[i..i + 2].into())))
        .collect()
}

pub fn url_encode(text: &str) -> String {
    let mut out = String::new();
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

pub fn url_decode(text: &str) -> Result<String> {
    let b = text.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'%' => {
                let h = b.get(i + 1..i + 3).ok_or(WorkbenchError::Url(i))?;
                let s = std::str::from_utf8(h).map_err(|_| WorkbenchError::Url(i))?;
                out.push(u8::from_str_radix(s, 16).map_err(|_| WorkbenchError::Url(i))?);
                i += 3;
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8(out).map_err(|_| WorkbenchError::NotUtf8)
}

/// Reverse the byte order of each `width`-byte word (endianness swap).
pub fn byte_swap(bytes: &[u8], width: usize) -> Result<Vec<u8>> {
    if width == 0 || !bytes.len().is_multiple_of(width) {
        return Err(WorkbenchError::SwapWidth(width, bytes.len()));
    }
    Ok(bytes.chunks(width).flat_map(|c| c.iter().rev().copied()).collect())
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Radix {
    pub decimal: String,
    pub hex: String,
    pub octal: String,
    pub binary: String,
    /// Two's-complement interpretation of the low 8/16/32 bits.
    pub signed8: i8,
    pub signed16: i16,
    pub signed32: i32,
}

/// Parse an integer in `base` (or auto-detect `0x`, `0b`, `0o` prefixes when
/// `base` is 0) and render it in every common base.
pub fn radix(input: &str, base: u32) -> Result<Radix> {
    let s = input.trim().replace(['_', ' '], "");
    let (neg, s) = match s.strip_prefix('-') {
        Some(r) => (true, r.to_string()),
        None => (false, s),
    };
    let (base, digits) = if base == 0 {
        let lower = s.to_lowercase();
        if let Some(r) = lower.strip_prefix("0x") {
            (16, r.to_string())
        } else if let Some(r) = lower.strip_prefix("0b") {
            (2, r.to_string())
        } else if let Some(r) = lower.strip_prefix("0o") {
            (8, r.to_string())
        } else {
            (10, lower)
        }
    } else {
        (base, s.clone())
    };
    let mag = u128::from_str_radix(&digits, base).map_err(|_| WorkbenchError::Radix(input.into(), base))?;
    let v: i128 = if neg { -(mag as i128) } else { mag as i128 };
    let bits = v as u128;
    let fmt_u = |radix: u32| -> String {
        let s = match radix {
            16 => format!("{mag:x}"),
            8 => format!("{mag:o}"),
            2 => format!("{mag:b}"),
            _ => mag.to_string(),
        };
        if neg { format!("-{s}") } else { s }
    };
    Ok(Radix {
        decimal: fmt_u(10),
        hex: fmt_u(16),
        octal: fmt_u(8),
        binary: fmt_u(2),
        signed8: bits as u8 as i8,
        signed16: bits as u16 as i16,
        signed32: bits as u32 as i32,
    })
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Hashes {
    pub md5: String,
    pub sha256: String,
    pub crc32: String,
    pub blake3: String,
}

pub fn hashes(bytes: &[u8]) -> Hashes {
    use md5::Digest as _;
    Hashes {
        md5: hex_encode(&md5::Md5::digest(bytes)),
        sha256: hex_encode(&sha2::Sha256::digest(bytes)),
        crc32: format!("{:08x}", crc32fast::hash(bytes)),
        blake3: blake3::hash(bytes).to_hex().to_string(),
    }
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct RegexMatch {
    pub line: usize,
    pub start: usize,
    pub end: usize,
    pub text: String,
    pub groups: Vec<Option<String>>,
}

/// All matches of `pattern`, with 1-based line numbers and capture groups.
/// Capped at `limit` matches so a pathological pattern cannot flood the UI.
pub fn regex_matches(text: &str, pattern: &str, limit: usize) -> Result<Vec<RegexMatch>> {
    let re = regex::RegexBuilder::new(pattern)
        .multi_line(true)
        .size_limit(1 << 22)
        .build()
        .map_err(|e| WorkbenchError::Regex(e.to_string()))?;
    let mut out = Vec::new();
    for caps in re.captures_iter(text).take(limit) {
        let m = caps.get(0).expect("group 0 always matches");
        out.push(RegexMatch {
            line: text[..m.start()].matches('\n').count() + 1,
            start: m.start(),
            end: m.end(),
            text: m.as_str().to_string(),
            groups: caps.iter().skip(1).map(|g| g.map(|g| g.as_str().to_string())).collect(),
        });
    }
    Ok(out)
}

/// Replace with `$1`-style group references.
pub fn regex_replace(text: &str, pattern: &str, replacement: &str) -> Result<String> {
    let re = regex::Regex::new(pattern).map_err(|e| WorkbenchError::Regex(e.to_string()))?;
    Ok(re.replace_all(text, replacement).into_owned())
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Formatter {
    ClangFormat,
    Rustfmt,
    Ruff,
    Shfmt,
}

impl Formatter {
    fn command(self, file_hint: &str) -> (&'static str, Vec<String>) {
        match self {
            Formatter::ClangFormat => ("clang-format", vec![format!("--assume-filename={file_hint}")]),
            Formatter::Rustfmt => ("rustfmt", vec!["--emit=stdout".into(), "--edition=2021".into()]),
            Formatter::Ruff => ("ruff", vec!["format".into(), "-".into()]),
            Formatter::Shfmt => ("shfmt", vec![]),
        }
    }

    pub fn available(self) -> bool {
        let (bin, _) = self.command("x");
        Command::new(bin).arg("--version").stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok()
    }
}

/// Run an external formatter over stdin. `file_hint` selects the language
/// for clang-format (for example `main.cpp`).
pub fn format_external(text: &str, f: Formatter, file_hint: &str) -> Result<String> {
    let (bin, args) = f.command(file_hint);
    let mut child = Command::new(bin)
        .args(&args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|_| WorkbenchError::FormatterMissing(bin.into()))?;
    let mut stdin = child.stdin.take().expect("piped");
    let input = text.to_string();
    let writer = std::thread::spawn(move || stdin.write_all(input.as_bytes()));
    let out = child.wait_with_output().map_err(|e| WorkbenchError::FormatterFailed(e.to_string()))?;
    let _ = writer.join();
    if !out.status.success() {
        return Err(WorkbenchError::FormatterFailed(String::from_utf8_lossy(&out.stderr).trim().to_string()));
    }
    String::from_utf8(out.stdout).map_err(|_| WorkbenchError::NotUtf8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whitespace_tools() {
        assert_eq!(apply("a  \nb\t\n", &Transform::TrimTrailing).unwrap(), "a\nb\n");
        assert_eq!(apply("a\n\n\n\nb\n", &Transform::CollapseBlankLines).unwrap(), "a\n\nb\n");
        assert_eq!(apply("\tx\ta", &Transform::TabsToSpaces { width: 4 }).unwrap(), "    x   a");
        assert_eq!(apply("      x  y", &Transform::SpacesToTabs { width: 4 }).unwrap(), "\t  x  y");
        assert_eq!(apply("a\r\n\r\nb\r\n", &Transform::RemoveEmptyLines).unwrap(), "a\r\nb\r\n");
    }

    #[test]
    fn strips_ansi_sequences() {
        let s = "\x1b[1;31mERROR\x1b[0m done \x1b]0;title\x07ok \x1b]8;;http://x\x1b\\link";
        assert_eq!(strip_ansi(s), "ERROR done ok link");
    }

    #[test]
    fn strips_invisible() {
        assert_eq!(strip_invisible("a\u{200B}b\u{202E}c\u{FEFF}"), "abc");
    }

    #[test]
    fn line_tools() {
        assert_eq!(
            apply("b\nA\na\n", &Transform::SortLines { reverse: false, case_insensitive: true, numeric: false }).unwrap(),
            "A\na\nb\n"
        );
        assert_eq!(
            apply("10 x\n9 y\nz\n", &Transform::SortLines { reverse: false, case_insensitive: false, numeric: true })
                .unwrap(),
            "9 y\n10 x\nz\n"
        );
        assert_eq!(apply("a\nb\na\n", &Transform::UniqueLines).unwrap(), "a\nb\n");
        assert_eq!(apply("1\n2\n3", &Transform::ReverseLines).unwrap(), "3\n2\n1");
        assert_eq!(apply("", &Transform::ReverseLines).unwrap(), "");
    }

    #[test]
    fn cases() {
        let c = |s, k| convert_case(s, k);
        assert_eq!(c("parseHTTPResponse", Case::Snake), "parse_http_response");
        assert_eq!(c("led_pin-count", Case::Camel), "ledPinCount");
        assert_eq!(c("led pin count", Case::Pascal), "LedPinCount");
        assert_eq!(c("ledPin2Count", Case::Constant), "LED_PIN2_COUNT");
        assert_eq!(c("Some_Value", Case::Kebab), "some-value");
        assert_eq!(c("hello WORLD", Case::Title), "Hello World");
        assert_eq!(c("a\nfooBar\n", Case::Snake), "a\nfoo_bar\n");
    }

    #[test]
    fn encoders_round_trip() {
        let s = "héllo /?&=";
        for (e, d) in [
            (Transform::Base64Encode, Transform::Base64Decode),
            (Transform::HexEncode, Transform::HexDecode),
            (Transform::UrlEncode, Transform::UrlDecode),
        ] {
            assert_eq!(apply(&apply(s, &e).unwrap(), &d).unwrap(), s);
        }
        assert_eq!(apply("aGk=", &Transform::Base64Decode).unwrap(), "hi");
        assert_eq!(hex_decode("0xDE 0xAD:be,ef").unwrap(), vec![0xde, 0xad, 0xbe, 0xef]);
        assert!(hex_decode("abc").is_err());
        assert_eq!(url_decode("a+b%20c").unwrap(), "a b c");
        assert!(url_decode("%zz").is_err());
    }

    #[test]
    fn byte_swaps() {
        assert_eq!(apply("01020304", &Transform::ByteSwap { width: 2 }).unwrap(), "02010403");
        assert_eq!(apply("01020304", &Transform::ByteSwap { width: 4 }).unwrap(), "04030201");
        assert!(apply("010203", &Transform::ByteSwap { width: 2 }).is_err());
    }

    #[test]
    fn radix_conversion() {
        let r = radix("0xFF", 0).unwrap();
        assert_eq!((r.decimal.as_str(), r.binary.as_str(), r.octal.as_str()), ("255", "11111111", "377"));
        assert_eq!(r.signed8, -1);
        assert_eq!(radix("1010", 2).unwrap().decimal, "10");
        assert_eq!(radix("-1", 10).unwrap().signed16, -1);
        assert_eq!(radix("1_000", 0).unwrap().hex, "3e8");
        assert!(radix("12z", 10).is_err());
    }

    #[test]
    fn known_hashes() {
        let h = hashes(b"abc");
        assert_eq!(h.md5, "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(h.sha256, "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert_eq!(h.crc32, "352441c2");
        assert_eq!(h.blake3, "6437b3ac38465133ffb63b75273a8db548c558465d79db03fd359c6cd5bd9d85");
    }

    #[test]
    fn regex_tools() {
        let m = regex_matches("v=1\nv=22\nx", r"v=(\d+)", 10).unwrap();
        assert_eq!(m.len(), 2);
        assert_eq!(m[1].line, 2);
        assert_eq!(m[1].groups, vec![Some("22".to_string())]);
        assert!(regex_matches("x", "(", 10).is_err());
        assert_eq!(regex_matches("aaaa", "a", 2).unwrap().len(), 2);
        assert_eq!(regex_replace("pin 3, pin 4", r"pin (\d)", "P$1").unwrap(), "P3, P4");
    }

    #[test]
    fn transform_json_shape() {
        let t: Transform = serde_json::from_str(r#"{"op":"case","case":"snake"}"#).unwrap();
        assert_eq!(t, Transform::Case { case: Case::Snake });
    }

    #[test]
    fn external_formatter_when_installed() {
        if !Formatter::Rustfmt.available() {
            eprintln!("rustfmt not installed; skipping");
            return;
        }
        assert_eq!(format_external("fn  main( ){}", Formatter::Rustfmt, "x.rs").unwrap(), "fn main() {}\n");
        assert!(format_external("fn (", Formatter::Rustfmt, "x.rs").is_err());
    }
}
