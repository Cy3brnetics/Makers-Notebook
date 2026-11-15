//! File Engine core (Phase 1): magic-byte sniffing, encoding and BOM
//! detection, line-ending detection and normalization, the Trojan Source /
//! invisible Unicode scanner, and Shannon entropy.
//!
//! Spec: `roadmap-detailed.md` §3.19.1–§3.19.2. Archive mounting, the hex
//! grid UI and the cleanup workbench are later phases.

use std::fmt;

/// File type identified from content, not from the extension.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileKind {
    Elf,
    MachO,
    Pe,
    Zip,
    Gzip,
    Bzip2,
    Xz,
    Zstd,
    SevenZip,
    Rar,
    Tar,
    Sqlite,
    Png,
    Jpeg,
    Gif,
    Pdf,
    /// Intel HEX firmware image (text, but routed to the firmware viewer).
    IntelHex,
    Text,
    Binary,
    Empty,
}

impl FileKind {
    pub fn mime(self) -> &'static str {
        use FileKind::*;
        match self {
            Elf => "application/x-elf",
            MachO => "application/x-mach-binary",
            Pe => "application/vnd.microsoft.portable-executable",
            Zip => "application/zip",
            Gzip => "application/gzip",
            Bzip2 => "application/x-bzip2",
            Xz => "application/x-xz",
            Zstd => "application/zstd",
            SevenZip => "application/x-7z-compressed",
            Rar => "application/vnd.rar",
            Tar => "application/x-tar",
            Sqlite => "application/vnd.sqlite3",
            Png => "image/png",
            Jpeg => "image/jpeg",
            Gif => "image/gif",
            Pdf => "application/pdf",
            IntelHex => "text/x-ihex",
            Text => "text/plain",
            Binary => "application/octet-stream",
            Empty => "application/x-empty",
        }
    }

    pub fn is_text(self) -> bool {
        matches!(self, FileKind::Text | FileKind::IntelHex | FileKind::Empty)
    }
}

const SIGNATURES: &[(usize, &[u8], FileKind)] = &[
    (0, b"\x7fELF", FileKind::Elf),
    (0, b"\xfe\xed\xfa\xce", FileKind::MachO),
    (0, b"\xfe\xed\xfa\xcf", FileKind::MachO),
    (0, b"\xce\xfa\xed\xfe", FileKind::MachO),
    (0, b"\xcf\xfa\xed\xfe", FileKind::MachO),
    (0, b"PK\x03\x04", FileKind::Zip),
    (0, b"PK\x05\x06", FileKind::Zip),
    (0, b"\x1f\x8b", FileKind::Gzip),
    (0, b"BZh", FileKind::Bzip2),
    (0, b"\xfd7zXZ\x00", FileKind::Xz),
    (0, b"\x28\xb5\x2f\xfd", FileKind::Zstd),
    (0, b"7z\xbc\xaf\x27\x1c", FileKind::SevenZip),
    (0, b"Rar!\x1a\x07", FileKind::Rar),
    (0, b"SQLite format 3\x00", FileKind::Sqlite),
    (0, b"\x89PNG\r\n\x1a\n", FileKind::Png),
    (0, b"\xff\xd8\xff", FileKind::Jpeg),
    (0, b"GIF87a", FileKind::Gif),
    (0, b"GIF89a", FileKind::Gif),
    (0, b"%PDF-", FileKind::Pdf),
    (257, b"ustar", FileKind::Tar),
];

/// How many leading bytes [`sniff`] needs to classify any supported format.
pub const SNIFF_LEN: usize = 8192;

/// Identify a file from its first bytes (pass at least [`SNIFF_LEN`] if available).
pub fn sniff(head: &[u8]) -> FileKind {
    if head.is_empty() {
        return FileKind::Empty;
    }
    for (off, magic, kind) in SIGNATURES {
        if head.len() >= off + magic.len() && &head[*off..off + magic.len()] == *magic {
            return *kind;
        }
    }
    // PE: "MZ" plus a plausible e_lfanew pointing at "PE\0\0".
    if head.starts_with(b"MZ") && head.len() >= 0x40 {
        let lfanew = u32::from_le_bytes(head[0x3c..0x40].try_into().unwrap()) as usize;
        if head.len() >= lfanew + 4 && &head[lfanew..lfanew + 4] == b"PE\0\0" {
            return FileKind::Pe;
        }
    }
    let enc = detect_encoding(head);
    if enc == Encoding::Binary {
        return FileKind::Binary;
    }
    if looks_like_intel_hex(head) {
        return FileKind::IntelHex;
    }
    FileKind::Text
}

fn looks_like_intel_hex(head: &[u8]) -> bool {
    let text = String::from_utf8_lossy(head);
    let mut lines = text.lines().filter(|l| !l.trim().is_empty()).peekable();
    lines.peek().is_some()
        && lines.take(16).all(|l| {
            let l = l.trim_end();
            l.len() >= 11
                && l.starts_with(':')
                && l[1..].bytes().all(|b| b.is_ascii_hexdigit())
                && (l.len() - 1) % 2 == 0
        })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Encoding {
    Utf8,
    Utf8Bom,
    Utf16Le,
    Utf16Be,
    Utf32Le,
    Utf32Be,
    /// Text that is not valid UTF-8. The user picks a legacy codepage
    /// (Windows-1252, Shift-JIS, ...) through the override.
    Legacy,
    Binary,
}

impl Encoding {
    pub fn bom(self) -> &'static [u8] {
        match self {
            Encoding::Utf8Bom => b"\xef\xbb\xbf",
            Encoding::Utf16Le => b"\xff\xfe",
            Encoding::Utf16Be => b"\xfe\xff",
            Encoding::Utf32Le => b"\xff\xfe\x00\x00",
            Encoding::Utf32Be => b"\x00\x00\xfe\xff",
            _ => b"",
        }
    }
}

impl fmt::Display for Encoding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Encoding::Utf8 => "UTF-8",
            Encoding::Utf8Bom => "UTF-8 with BOM",
            Encoding::Utf16Le => "UTF-16 LE",
            Encoding::Utf16Be => "UTF-16 BE",
            Encoding::Utf32Le => "UTF-32 LE",
            Encoding::Utf32Be => "UTF-32 BE",
            Encoding::Legacy => "Legacy (choose codepage)",
            Encoding::Binary => "Binary",
        })
    }
}

/// Detect encoding from a BOM, then by validating UTF-8 and checking for
/// control bytes that never appear in text.
pub fn detect_encoding(bytes: &[u8]) -> Encoding {
    // UTF-32 LE must be tested before UTF-16 LE (shared prefix).
    for enc in [
        Encoding::Utf32Le,
        Encoding::Utf32Be,
        Encoding::Utf8Bom,
        Encoding::Utf16Le,
        Encoding::Utf16Be,
    ] {
        if bytes.starts_with(enc.bom()) {
            return enc;
        }
    }
    let sample = &bytes[..bytes.len().min(SNIFF_LEN)];
    let control = sample
        .iter()
        .filter(|&&b| b == 0 || (b < 0x20 && !matches!(b, b'\t' | b'\n' | b'\r' | 0x0c | 0x1b)))
        .count();
    if sample.contains(&0) || control * 100 > sample.len().max(1) * 2 {
        return Encoding::Binary;
    }
    match std::str::from_utf8(sample) {
        Ok(_) => Encoding::Utf8,
        // A multi-byte sequence cut off at the sample boundary is still UTF-8.
        Err(e) if e.error_len().is_none() && sample.len() == SNIFF_LEN => Encoding::Utf8,
        Err(_) => Encoding::Legacy,
    }
}

#[derive(Debug)]
pub struct DecodeError(pub Encoding);

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "cannot decode as {}", self.0)
    }
}
impl std::error::Error for DecodeError {}

/// Decode bytes to a `String`, stripping the BOM. `Legacy` decodes as
/// Windows-1252's ISO-8859-1 subset (lossless byte mapping) until codepage
/// tables arrive.
pub fn decode(bytes: &[u8], enc: Encoding) -> Result<String, DecodeError> {
    let body = &bytes[enc.bom().len()..];
    match enc {
        Encoding::Utf8 | Encoding::Utf8Bom => {
            String::from_utf8(body.to_vec()).map_err(|_| DecodeError(enc))
        }
        Encoding::Utf16Le | Encoding::Utf16Be => {
            if !body.len().is_multiple_of(2) {
                return Err(DecodeError(enc));
            }
            let units = body.as_chunks::<2>().0.iter().map(|c| {
                if enc == Encoding::Utf16Le {
                    u16::from_le_bytes([c[0], c[1]])
                } else {
                    u16::from_be_bytes([c[0], c[1]])
                }
            });
            char::decode_utf16(units)
                .collect::<Result<String, _>>()
                .map_err(|_| DecodeError(enc))
        }
        Encoding::Utf32Le | Encoding::Utf32Be => {
            if !body.len().is_multiple_of(4) {
                return Err(DecodeError(enc));
            }
            body.as_chunks::<4>().0.iter()
                .map(|c| {
                    let a = [c[0], c[1], c[2], c[3]];
                    let v = if enc == Encoding::Utf32Le {
                        u32::from_le_bytes(a)
                    } else {
                        u32::from_be_bytes(a)
                    };
                    char::from_u32(v).ok_or(DecodeError(enc))
                })
                .collect()
        }
        Encoding::Legacy => Ok(body.iter().map(|&b| b as char).collect()),
        Encoding::Binary => Err(DecodeError(enc)),
    }
}

/// Encode text back with the original encoding (and BOM).
pub fn encode(text: &str, enc: Encoding) -> Result<Vec<u8>, DecodeError> {
    let mut out = enc.bom().to_vec();
    match enc {
        Encoding::Utf8 | Encoding::Utf8Bom => out.extend_from_slice(text.as_bytes()),
        Encoding::Utf16Le => text
            .encode_utf16()
            .for_each(|u| out.extend_from_slice(&u.to_le_bytes())),
        Encoding::Utf16Be => text
            .encode_utf16()
            .for_each(|u| out.extend_from_slice(&u.to_be_bytes())),
        Encoding::Utf32Le => text
            .chars()
            .for_each(|c| out.extend_from_slice(&(c as u32).to_le_bytes())),
        Encoding::Utf32Be => text
            .chars()
            .for_each(|c| out.extend_from_slice(&(c as u32).to_be_bytes())),
        Encoding::Legacy => {
            for c in text.chars() {
                out.push(u8::try_from(c as u32).map_err(|_| DecodeError(enc))?);
            }
        }
        Encoding::Binary => return Err(DecodeError(enc)),
    }
    Ok(out)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineEndingStyle {
    Lf,
    Crlf,
    Cr,
    Mixed,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LineEndingStats {
    pub lf: usize,
    pub crlf: usize,
    pub cr: usize,
}

impl LineEndingStats {
    pub fn style(&self) -> LineEndingStyle {
        match (self.lf > 0, self.crlf > 0, self.cr > 0) {
            (false, false, false) => LineEndingStyle::None,
            (true, false, false) => LineEndingStyle::Lf,
            (false, true, false) => LineEndingStyle::Crlf,
            (false, false, true) => LineEndingStyle::Cr,
            _ => LineEndingStyle::Mixed,
        }
    }
}

pub fn line_endings(text: &str) -> LineEndingStats {
    let b = text.as_bytes();
    let mut s = LineEndingStats::default();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'\r' if b.get(i + 1) == Some(&b'\n') => {
                s.crlf += 1;
                i += 1;
            }
            b'\r' => s.cr += 1,
            b'\n' => s.lf += 1,
            _ => {}
        }
        i += 1;
    }
    s
}

/// Convert every line ending to `target` (`Lf`, `Crlf` or `Cr`).
pub fn normalize_line_endings(text: &str, target: LineEndingStyle) -> String {
    let eol = match target {
        LineEndingStyle::Crlf => "\r\n",
        LineEndingStyle::Cr => "\r",
        _ => "\n",
    };
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                out.push_str(eol);
            }
            '\n' => out.push_str(eol),
            c => out.push(c),
        }
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnicodeThreat {
    /// Bidi embedding/override/isolate controls (CVE-2021-42574, "Trojan Source").
    BidiControl,
    /// Zero-width characters that hide identifiers or split tokens.
    ZeroWidth,
    /// A byte order mark that is not at the start of the file.
    StrayBom,
    /// Other invisible formatting characters (soft hyphen, tag chars, ...).
    Invisible,
    /// A Cyrillic or Greek letter that looks like a Latin letter, inside an
    /// identifier that otherwise uses Latin letters.
    Homoglyph,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnicodeFinding {
    pub threat: UnicodeThreat,
    pub ch: char,
    /// Byte offset into the scanned text.
    pub offset: usize,
    /// 1-based line and column (column counts chars).
    pub line: usize,
    pub column: usize,
}

impl UnicodeFinding {
    pub fn codepoint(&self) -> String {
        format!("U+{:04X}", self.ch as u32)
    }
}

fn classify(c: char, at_start: bool) -> Option<UnicodeThreat> {
    match c as u32 {
        0x202A..=0x202E | 0x2066..=0x2069 | 0x200E | 0x200F | 0x061C => {
            Some(UnicodeThreat::BidiControl)
        }
        0x200B..=0x200D | 0x2060 | 0x180E => Some(UnicodeThreat::ZeroWidth),
        0xFEFF if !at_start => Some(UnicodeThreat::StrayBom),
        0x00AD | 0x034F | 0x115F | 0x1160 | 0x2061..=0x2064 | 0x3164 | 0xFFA0
        | 0xE0000..=0xE007F => Some(UnicodeThreat::Invisible),
        _ => None,
    }
}

/// Latin look-alikes from Cyrillic and Greek (lowercase and uppercase).
fn is_confusable(c: char) -> bool {
    matches!(
        c,
        'а' | 'е' | 'о' | 'р' | 'с' | 'у' | 'х' | 'і' | 'ј' | 'ѕ' | 'ԁ' | 'ӏ'
            | 'А' | 'В' | 'Е' | 'К' | 'М' | 'Н' | 'О' | 'Р' | 'С' | 'Т' | 'Х' | 'І' | 'Ј' | 'Ѕ'
            | 'ο' | 'α' | 'ν' | 'Α' | 'Β' | 'Ε' | 'Ζ' | 'Η' | 'Ι' | 'Κ' | 'Μ' | 'Ν' | 'Ο'
            | 'Ρ' | 'Τ' | 'Χ' | 'Υ'
    )
}

/// Scan text for invisible and deceptive Unicode.
pub fn scan_unicode(text: &str) -> Vec<UnicodeFinding> {
    let mut out = Vec::new();
    let (mut line, mut col) = (1, 0);
    // Track the current identifier run to flag mixed-script homoglyphs.
    let mut word: Vec<(usize, char, usize, usize)> = Vec::new();

    let flush = |word: &mut Vec<(usize, char, usize, usize)>, out: &mut Vec<UnicodeFinding>| {
        let has_ascii = word.iter().any(|(_, c, ..)| c.is_ascii_alphabetic());
        if has_ascii {
            for &(offset, ch, line, column) in word.iter().filter(|(_, c, ..)| is_confusable(*c)) {
                out.push(UnicodeFinding {
                    threat: UnicodeThreat::Homoglyph,
                    ch,
                    offset,
                    line,
                    column,
                });
            }
        }
        word.clear();
    };

    for (offset, c) in text.char_indices() {
        col += 1;
        if let Some(threat) = classify(c, offset == 0) {
            out.push(UnicodeFinding {
                threat,
                ch: c,
                offset,
                line,
                column: col,
            });
        }
        if c.is_alphanumeric() || c == '_' {
            word.push((offset, c, line, col));
        } else {
            flush(&mut word, &mut out);
        }
        if c == '\n' {
            line += 1;
            col = 0;
        }
    }
    flush(&mut word, &mut out);
    out.sort_by_key(|f| f.offset);
    out
}

/// Shannon entropy in bits per byte (0.0–8.0).
pub fn shannon_entropy(bytes: &[u8]) -> f64 {
    if bytes.is_empty() {
        return 0.0;
    }
    let mut counts = [0usize; 256];
    for &b in bytes {
        counts[b as usize] += 1;
    }
    let n = bytes.len() as f64;
    counts
        .iter()
        .filter(|&&c| c > 0)
        .map(|&c| {
            let p = c as f64 / n;
            -p * p.log2()
        })
        .sum()
}

/// Everything the editor needs to open a file faithfully and save it back
/// byte-for-byte compatible.
#[derive(Debug, Clone, PartialEq)]
pub struct TextProfile {
    pub kind: FileKind,
    pub encoding: Encoding,
    pub line_endings: LineEndingStats,
    pub findings: Vec<UnicodeFinding>,
}

/// Profile a file for opening. Returns the decoded text when it is text.
pub fn profile(bytes: &[u8]) -> (TextProfile, Option<String>) {
    let kind = sniff(&bytes[..bytes.len().min(SNIFF_LEN)]);
    let encoding = if kind.is_text() {
        detect_encoding(bytes)
    } else {
        Encoding::Binary
    };
    let text = decode(bytes, encoding).ok();
    let (line_endings, findings) = match &text {
        Some(t) => (line_endings(t), scan_unicode(t)),
        None => (LineEndingStats::default(), Vec::new()),
    };
    (
        TextProfile {
            kind,
            encoding,
            line_endings,
            findings,
        },
        text,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sniffs_common_signatures() {
        assert_eq!(sniff(b"\x7fELF\x02\x01"), FileKind::Elf);
        assert_eq!(sniff(b"PK\x03\x04rest"), FileKind::Zip);
        assert_eq!(sniff(b"\x28\xb5\x2f\xfd...."), FileKind::Zstd);
        assert_eq!(sniff(b"SQLite format 3\x00...."), FileKind::Sqlite);
        assert_eq!(sniff(b"%PDF-1.7"), FileKind::Pdf);
        assert_eq!(sniff(b""), FileKind::Empty);
        let mut tar = vec![b'a'; 512];
        tar[257..262].copy_from_slice(b"ustar");
        assert_eq!(sniff(&tar), FileKind::Tar);
        let mut pe = vec![0u8; 0x100];
        pe[..2].copy_from_slice(b"MZ");
        pe[0x3c] = 0x80;
        pe[0x80..0x84].copy_from_slice(b"PE\0\0");
        assert_eq!(sniff(&pe), FileKind::Pe);
    }

    #[test]
    fn sniffs_text_hex_and_binary() {
        assert_eq!(sniff(b"void setup() {}\n"), FileKind::Text);
        assert_eq!(
            sniff(b":10010000214601360121470136007EFE09D2190140\n:00000001FF\n"),
            FileKind::IntelHex
        );
        assert_eq!(sniff(&[0u8, 1, 2, 3, 0, 0xff]), FileKind::Binary);
    }

    #[test]
    fn detects_and_round_trips_encodings() {
        for enc in [
            Encoding::Utf8Bom,
            Encoding::Utf16Le,
            Encoding::Utf16Be,
            Encoding::Utf32Le,
            Encoding::Utf32Be,
        ] {
            let bytes = encode("héllo ⚡", enc).unwrap();
            assert_eq!(detect_encoding(&bytes), enc, "{enc}");
            assert_eq!(decode(&bytes, enc).unwrap(), "héllo ⚡");
        }
        assert_eq!(detect_encoding("plain ⚡".as_bytes()), Encoding::Utf8);
        let latin1 = b"caf\xe9\n";
        assert_eq!(detect_encoding(latin1), Encoding::Legacy);
        let s = decode(latin1, Encoding::Legacy).unwrap();
        assert_eq!(s, "café\n");
        assert_eq!(encode(&s, Encoding::Legacy).unwrap(), latin1);
    }

    #[test]
    fn line_endings_detect_and_normalize() {
        let t = "a\r\nb\nc\rd";
        let s = line_endings(t);
        assert_eq!((s.lf, s.crlf, s.cr), (1, 1, 1));
        assert_eq!(s.style(), LineEndingStyle::Mixed);
        assert_eq!(normalize_line_endings(t, LineEndingStyle::Lf), "a\nb\nc\nd");
        assert_eq!(
            normalize_line_endings(t, LineEndingStyle::Crlf),
            "a\r\nb\r\nc\r\nd"
        );
        assert_eq!(line_endings("x").style(), LineEndingStyle::None);
    }

    #[test]
    fn finds_trojan_source() {
        // Classic CVE-2021-42574 early-return pattern.
        let src = "if (access_level != \"user\u{202E} \u{2066}// Check if admin\u{2069} \u{2066}\") {\n  int a\u{200B}b = 0;\n}";
        let f = scan_unicode(src);
        let bidi = f
            .iter()
            .filter(|x| x.threat == UnicodeThreat::BidiControl)
            .count();
        assert_eq!(bidi, 4);
        let zw = f
            .iter()
            .find(|x| x.threat == UnicodeThreat::ZeroWidth)
            .unwrap();
        assert_eq!((zw.line, zw.codepoint().as_str()), (2, "U+200B"));
    }

    #[test]
    fn finds_homoglyphs_only_in_mixed_identifiers() {
        // "pаssword" with Cyrillic 'а'.
        let f = scan_unicode("int p\u{0430}ssword = 1;");
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].threat, UnicodeThreat::Homoglyph);
        assert_eq!(f[0].column, 6);
        // Pure Cyrillic words are fine.
        assert!(scan_unicode("// привет").is_empty());
    }

    #[test]
    fn bom_at_start_is_not_flagged() {
        assert!(scan_unicode("\u{FEFF}hello").is_empty());
        assert_eq!(
            scan_unicode("he\u{FEFF}llo")[0].threat,
            UnicodeThreat::StrayBom
        );
    }

    #[test]
    fn entropy_bounds() {
        assert_eq!(shannon_entropy(&[0; 64]), 0.0);
        let all: Vec<u8> = (0..=255).collect();
        assert!((shannon_entropy(&all) - 8.0).abs() < 1e-9);
    }

    #[test]
    fn profile_combines_everything() {
        let (p, text) = profile(b"\xef\xbb\xbfline1\r\nline2\r\n");
        assert_eq!(p.kind, FileKind::Text);
        assert_eq!(p.encoding, Encoding::Utf8Bom);
        assert_eq!(p.line_endings.style(), LineEndingStyle::Crlf);
        assert_eq!(text.unwrap(), "line1\r\nline2\r\n");
        let (p, text) = profile(b"\x7fELF\x00\x00");
        assert_eq!((p.kind, p.encoding, text), (FileKind::Elf, Encoding::Binary, None));
    }
}
