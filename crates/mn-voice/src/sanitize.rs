//! Turn assistant text into speakable text.
//!
//! * control characters dropped, markdown markers stripped
//! * fenced code blocks read as "code block omitted"; long inline code too
//! * links read by their text, bare URLs as "a link"
//! * `src/foo/bar.rs:42:7` read as "bar.rs line 42"; other paths by file name
//! * unit-tagged numbers expanded: "3.3V" -> "3.3 volts", "10kΩ" / "10k ohm"
//!   -> "10 k ohm", "3V3" -> "3.3 volts"; a bare "10k" stays as it is
//! * capped at a sentence boundary
//! * short inline code is read as words: `ledPin` -> "led pin",
//!   `LED_PIN` -> "LED PIN", `setup()` -> "setup"; `==`, `!=`, `&&`, `||`,
//!   `<=`, `>=` are read out; "L42" -> "line 42", "lines 40-45" -> "lines 40 to 45"
//! * [`spoken_reply`] makes the short spoken form of a long chat answer

use std::sync::OnceLock;

use regex::{Captures, Regex};

/// Input beyond this is ignored before any processing.
pub const MAX_INPUT: usize = 20_000;
/// Default cap on spoken characters (about 40 s at normal rate).
pub const DEFAULT_MAX_SPOKEN: usize = 600;
pub const CODE_OMITTED: &str = "code block omitted.";
const INLINE_CODE_MAX: usize = 40;

#[derive(Debug, Clone, Copy)]
pub struct SanitizeOptions {
    pub max_chars: usize,
}

impl Default for SanitizeOptions {
    fn default() -> Self {
        Self { max_chars: DEFAULT_MAX_SPOKEN }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Sanitized {
    pub text: String,
    pub truncated: bool,
}

struct Res {
    fence: Regex,
    image: Regex,
    link: Regex,
    html: Regex,
    inline_code: Regex,
    url: Regex,
    path_line: Regex,
    path: Regex,
    heading: Regex,
    bullet: Regex,
    quote: Regex,
    rule: Regex,
    strong: Regex,
    em: Regex,
    v_notation: Regex,
    unit: Regex,
    spaces: Regex,
    repeat_omit: Regex,
    camel: Regex,
    call: Regex,
    line_ref: Regex,
    line_range: Regex,
}

fn res() -> &'static Res {
    static R: OnceLock<Res> = OnceLock::new();
    R.get_or_init(|| Res {
        fence: Regex::new(r"(?s)(```|~~~).*?(```|~~~|\z)").unwrap(),
        image: Regex::new(r"!\[([^\]]*)\]\([^)]*\)").unwrap(),
        link: Regex::new(r"\[([^\]]+)\]\([^)]*\)").unwrap(),
        html: Regex::new(r"</?[A-Za-z][^>\n]*>").unwrap(),
        inline_code: Regex::new(r"`([^`\n]+)`").unwrap(),
        url: Regex::new(r"\b(?:https?|ftp)://\S+").unwrap(),
        path_line: Regex::new(r"(?:[\w.~\-]*/)*([\w\-]+(?:\.[\w\-]+)*\.[A-Za-z][A-Za-z0-9]{0,7}):(\d+)(?::\d+)?\b").unwrap(),
        path: Regex::new(r"(?:~|\.{1,2})?/?(?:[\w.\-]+/)+([\w\-]+\.[A-Za-z][A-Za-z0-9]{0,7})\b").unwrap(),
        heading: Regex::new(r"^\s{0,3}#{1,6}\s+").unwrap(),
        bullet: Regex::new(r"^\s*(?:[-*+]|\d+[.)])\s+").unwrap(),
        quote: Regex::new(r"^\s*>\s?").unwrap(),
        rule: Regex::new(r"^\s*(?:[-*_]\s*){3,}$").unwrap(),
        strong: Regex::new(r"\*\*|__|~~").unwrap(),
        em: Regex::new(r"(^|[^\w*])[*_]([^*_\n]+)[*_]([^\w*]|$)").unwrap(),
        v_notation: Regex::new(r"\b(\d+)V(\d+)\b").unwrap(),
        unit: Regex::new(concat!(
            r"\b(?P<num>\d+(?:\.\d+)?)(?P<gap>\s?)(?P<unit>",
            r"k ?[Oo]hms?|M ?[Oo]hms?|[Oo]hms?|kΩ|KΩ|MΩ|Ω|",
            r"dBm|dB|mAh|Ah|kHz|MHz|GHz|Hz|mV|µV|uV|kV|V|mA|µA|uA|A|mW|kW|W|",
            r"pF|nF|µF|uF|mF|nH|µH|uH|mH|ms|µs|us|ns|°C|°F|%)"
        ))
        .unwrap(),
        spaces: Regex::new(r"[ \t]+").unwrap(),
        repeat_omit: Regex::new(r"(code block omitted\.\s*){2,}").unwrap(),
        camel: Regex::new(r"([a-z0-9])([A-Z])").unwrap(),
        call: Regex::new(r"^([A-Za-z_][\w.:]*)\(\s*\)$").unwrap(),
        line_ref: Regex::new(r"\bL(\d{1,6})\b").unwrap(),
        line_range: Regex::new(r"\b(lines?) (\d+) ?[-–] ?(\d+)\b").unwrap(),
    })
}

/// (unit, singular, plural)
const UNITS: &[(&str, &str, &str)] = &[
    ("kΩ", "k ohm", "k ohm"),
    ("KΩ", "k ohm", "k ohm"),
    ("MΩ", "meg ohm", "meg ohm"),
    ("Ω", "ohm", "ohms"),
    ("dBm", "d B m", "d B m"),
    ("dB", "decibel", "decibels"),
    ("mAh", "milliamp hour", "milliamp hours"),
    ("Ah", "amp hour", "amp hours"),
    ("kHz", "kilohertz", "kilohertz"),
    ("MHz", "megahertz", "megahertz"),
    ("GHz", "gigahertz", "gigahertz"),
    ("Hz", "hertz", "hertz"),
    ("mV", "millivolt", "millivolts"),
    ("µV", "microvolt", "microvolts"),
    ("uV", "microvolt", "microvolts"),
    ("kV", "kilovolt", "kilovolts"),
    ("V", "volt", "volts"),
    ("mA", "milliamp", "milliamps"),
    ("µA", "microamp", "microamps"),
    ("uA", "microamp", "microamps"),
    ("A", "amp", "amps"),
    ("mW", "milliwatt", "milliwatts"),
    ("kW", "kilowatt", "kilowatts"),
    ("W", "watt", "watts"),
    ("pF", "picofarad", "picofarads"),
    ("nF", "nanofarad", "nanofarads"),
    ("µF", "microfarad", "microfarads"),
    ("uF", "microfarad", "microfarads"),
    ("mF", "millifarad", "millifarads"),
    ("nH", "nanohenry", "nanohenries"),
    ("µH", "microhenry", "microhenries"),
    ("uH", "microhenry", "microhenries"),
    ("mH", "millihenry", "millihenries"),
    ("ms", "millisecond", "milliseconds"),
    ("µs", "microsecond", "microseconds"),
    ("us", "microsecond", "microseconds"),
    ("ns", "nanosecond", "nanoseconds"),
    ("°C", "degree Celsius", "degrees Celsius"),
    ("°F", "degree Fahrenheit", "degrees Fahrenheit"),
    ("%", "percent", "percent"),
];

fn unit_words(unit: &str, one: bool) -> Option<&'static str> {
    let u = unit.replace(' ', "");
    let lower = u.to_ascii_lowercase();
    let key = match lower.as_str() {
        "kohm" | "kohms" => "kΩ",
        "mohm" | "mohms" if u.starts_with('M') => "MΩ",
        "ohm" | "ohms" => "Ω",
        _ => u.as_str(),
    };
    UNITS.iter().find(|(k, _, _)| *k == key).map(|(_, s, p)| if one { *s } else { *p })
}

fn expand_units(s: &str) -> String {
    let r = res();
    let s = r.v_notation.replace_all(s, "$1.$2 volts");
    let hay: &str = &s;
    r.unit
        .replace_all(hay, |c: &Captures| {
            let whole = c.get(0).unwrap();
            let unit = &c["unit"];
            let original = whole.as_str().to_string();
            // Next char must not continue a word ("5Vin", "10 Amazing").
            if hay[whole.end()..].chars().next().is_some_and(|ch| ch.is_alphanumeric() || ch == '_') {
                return original;
            }
            // Single-letter units only when attached: "5 A" is too ambiguous.
            if !c["gap"].is_empty() && matches!(unit, "V" | "A" | "W") {
                return original;
            }
            match unit_words(unit, &c["num"] == "1") {
                Some(w) => format!("{} {w}", &c["num"]),
                None => original,
            }
        })
        .into_owned()
}

fn strip_control(s: &str) -> String {
    s.chars()
        .filter_map(|c| match c {
            '\r' => None,
            '\n' | '\t' => Some(c),
            c if c.is_control() => None,
            // Zero-width and bidi controls.
            '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{FEFF}' => None,
            c => Some(c),
        })
        .collect()
}

pub fn sanitize(input: &str, opts: &SanitizeOptions) -> Sanitized {
    let r = res();
    let capped: String = input.chars().take(MAX_INPUT).collect();
    let mut s = strip_control(&capped);
    s = r.fence.replace_all(&s, "\n\u{1}OMIT\u{1}\n").into_owned();
    s = r.image.replace_all(&s, "$1").into_owned();
    s = r.link.replace_all(&s, "$1").into_owned();
    s = r.html.replace_all(&s, "").into_owned();
    s = r
        .inline_code
        .replace_all(&s, |c: &Captures| {
            let inner = c[1].trim();
            if inner.chars().count() > INLINE_CODE_MAX {
                "code omitted".to_string()
            } else {
                code_words(inner)
            }
        })
        .into_owned();
    s = r.url.replace_all(&s, "a link").into_owned();
    s = r.path_line.replace_all(&s, "$1 line $2").into_owned();
    s = r.path.replace_all(&s, "$1").into_owned();

    // Logical operators before table handling, which splits on `|`.
    s = s.replace(" || ", " or ").replace(" && ", " and ");
    // Line structure: headings, bullets, quotes, rules, tables.
    let mut parts: Vec<String> = Vec::new();
    for line in s.lines() {
        if r.rule.is_match(line) {
            continue;
        }
        let mut l = r.heading.replace(line, "").into_owned();
        l = r.quote.replace(&l, "").into_owned();
        l = r.bullet.replace(&l, "").into_owned();
        if l.contains('|') {
            let cells: Vec<&str> = l.split('|').map(str::trim).filter(|c| !c.is_empty() && !c.chars().all(|ch| matches!(ch, '-' | ':' | ' '))).collect();
            l = cells.join(", ");
        }
        let l = l.trim().to_string();
        if l.is_empty() {
            continue;
        }
        if l == "\u{1}OMIT\u{1}" {
            parts.push(CODE_OMITTED.to_string());
            continue;
        }
        parts.push(l);
    }
    // Join lines; a line without closing punctuation still gets a pause.
    let mut joined = String::new();
    let n = parts.len();
    for (i, p) in parts.into_iter().enumerate() {
        joined.push_str(&p);
        if i + 1 < n {
            if !p.ends_with(['.', '!', '?', ':', ';', ',']) {
                joined.push('.');
            }
            joined.push(' ');
        }
    }
    let mut s = r.strong.replace_all(&joined, "").into_owned();
    // Run twice: adjacent emphasis spans share a boundary char.
    for _ in 0..2 {
        s = r.em.replace_all(&s, "$1$2$3").into_owned();
    }
    s = expand_units(&s);
    s = r.line_ref.replace_all(&s, "line $1").into_owned();
    s = r.line_range.replace_all(&s, "$1 $2 to $3").into_owned();
    for (from, to) in [(" == ", " equals "), (" != ", " is not "), (" && ", " and "), (" || ", " or "), (" <= ", " at most "), (" >= ", " at least "), (" -> ", " to "), ("->", " to "), (" => ", " to "), ("≈", " about "), ("±", " plus or minus "), (" & ", " and ")] {
        s = s.replace(from, to);
    }
    s = s.replace(['*', '#', '`', '\t'], " ");
    s = r.spaces.replace_all(&s, " ").into_owned();
    s = r.repeat_omit.replace_all(&s, CODE_OMITTED.to_string() + " ").into_owned();
    let text = s.trim().to_string();
    truncate(text, opts.max_chars)
}

fn truncate(text: String, max: usize) -> Sanitized {
    if text.chars().count() <= max {
        return Sanitized { text, truncated: false };
    }
    let head: String = text.chars().take(max).collect();
    let cut = head
        .rfind(['.', '!', '?'])
        .filter(|&i| i > max / 3)
        .map(|i| i + 1)
        .or_else(|| head.rfind(' '))
        .unwrap_or(head.len());
    let mut out = head[..cut].trim_end().to_string();
    if !out.ends_with(['.', '!', '?']) {
        out.push('.');
    }
    out.push_str(" And more.");
    Sanitized { text: out, truncated: true }
}

/// Short inline code as words: `setup()` -> "setup", `ledPin` -> "led Pin",
/// `LED_PIN` -> "LED PIN", `a::b` -> "a b". Paths and file names stay.
fn code_words(inner: &str) -> String {
    let r = res();
    let mut t = inner.to_string();
    if let Some(c) = r.call.captures(&t) {
        t = c[1].to_string();
    }
    if t.contains('/') || t.contains(char::is_whitespace) {
        return t;
    }
    // A file name keeps its dot ("main.cpp").
    if t.rsplit_once('.').is_some_and(|(_, ext)| (1..=7).contains(&ext.len()) && ext.chars().all(|c| c.is_ascii_alphanumeric()) && ext.chars().any(|c| c.is_ascii_lowercase())) && !t.contains("::") {
        return t;
    }
    t = t.replace("::", " ").replace('_', " ").replace('.', " dot ");
    t = r.camel.replace_all(&t, "$1 $2").into_owned();
    t.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The spoken form of a chat answer in a conversation: the first sentences
/// up to `max_chars`, and a pointer to the chat when the rest was cut.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SpokenReply {
    pub spoken: String,
    /// True when the full answer is longer than what is read out.
    pub cut: bool,
}

pub const SPOKEN_REPLY_MAX: usize = 240;
pub const SEE_CHAT: &str = "The full answer is in the chat.";
pub const CODE_IN_CHAT: &str = "I put the code in the chat.";

pub fn spoken_reply(text: &str, max_chars: usize) -> SpokenReply {
    let full = sanitize(text, &SanitizeOptions { max_chars: MAX_INPUT });
    let t = full.text.replace(CODE_OMITTED, "").split_whitespace().collect::<Vec<_>>().join(" ");
    let had_code = full.text.contains(CODE_OMITTED);
    if t.is_empty() {
        return SpokenReply { spoken: if had_code { CODE_IN_CHAT.into() } else { String::new() }, cut: had_code };
    }
    // Sentences, kept whole, until the budget runs out (at least one).
    let mut out = String::new();
    let mut rest_left = false;
    let mut start = 0;
    let bytes: Vec<(usize, char)> = t.char_indices().collect();
    for (k, &(i, c)) in bytes.iter().enumerate() {
        let end_here = matches!(c, '.' | '!' | '?') && bytes.get(k + 1).is_none_or(|(_, n)| n.is_whitespace());
        if end_here || k + 1 == bytes.len() {
            let sentence = t[start..i + c.len_utf8()].trim();
            if !out.is_empty() && out.chars().count() + sentence.chars().count() + 1 > max_chars {
                rest_left = true;
                break;
            }
            if !out.is_empty() {
                out.push(' ');
            }
            out.push_str(sentence);
            start = i + c.len_utf8();
        }
    }
    let mut cut = rest_left || had_code;
    if out.chars().count() > max_chars {
        out = truncate(out, max_chars).text.trim_end_matches(" And more.").to_string();
        cut = true;
    }
    if cut {
        out = out.trim_end_matches([':', ';', ',', ' ']).to_string();
        if !out.ends_with(['.', '!', '?']) {
            out.push('.');
        }
        out.push(' ');
        out.push_str(SEE_CHAT);
    }
    SpokenReply { spoken: out, cut }
}
