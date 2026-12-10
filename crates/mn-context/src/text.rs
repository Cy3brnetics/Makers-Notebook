//! Tokenising for matching: identifier splitting, stop-words, light stemming
//! and a synonym table for maker terms.

use std::collections::HashMap;
use std::sync::OnceLock;

const STOP: &[&str] = &[
    "the", "a", "an", "is", "are", "was", "were", "be", "been", "do", "does", "did", "to", "of", "in", "on", "at",
    "for", "with", "and", "or", "but", "not", "it", "its", "this", "that", "these", "those", "me", "my", "we",
    "our", "you", "your", "can", "could", "should", "would", "will", "how", "what", "why", "when", "where", "which",
    "who", "there", "here", "have", "has", "had", "from", "by", "as", "if", "so", "then", "than", "too", "very",
    "just", "now", "please", "make", "made", "get", "got", "give", "tell", "show", "want", "need", "like", "also",
    "some", "any", "all", "more", "most", "much", "about", "into", "up", "down", "out", "off", "over", "am", "don",
    "im", "ive", "let", "lets", "them", "they", "he", "she", "his", "her", "us", "no", "yes", "ok", "okay", "hi",
    "hello", "thanks", "thank", "again", "still", "one", "bit",
];

/// Groups of maker terms that usually mean the same place in a project.
const SYNONYMS: &[&[&str]] = &[
    &["servo", "pwm", "sg90", "actuator"],
    &["i2c", "wire", "sda", "scl", "twi"],
    &["spi", "mosi", "miso", "sck"],
    &["led", "neopixel", "ws2812", "ws2812b", "pixel", "fastled", "light"],
    &["enclosure", "box", "case", "lid", "housing", "shell"],
    &["pin", "gpio", "pinout"],
    &["wifi", "wlan", "ssid", "network"],
    &["battery", "lipo", "power", "voltage", "charger", "vbat"],
    &["motor", "stepper", "driver", "a4988", "tmc2209", "drv8825"],
    &["sensor", "bme280", "bmp280", "dht22", "dht11", "temperature", "humidity", "pressure"],
    &["display", "oled", "lcd", "ssd1306", "screen", "tft"],
    &["serial", "uart", "baud", "tx", "rx"],
    &["button", "switch", "debounce"],
    &["tall", "taller", "height", "high", "higher"],
    &["wide", "wider", "width"],
    &["long", "longer", "length"],
    &["thick", "thicker", "thickness", "wall"],
    &["big", "bigger", "size", "scale", "small", "smaller"],
    &["hole", "drill", "diameter", "radius", "screw"],
    &["jitter", "twitch", "noise", "glitch", "shake"],
    &["todo", "task", "remaining"],
    &["bug", "crash", "error", "fail", "broken"],
    &["upload", "flash", "burn"],
    &["build", "compile"],
    &["bom", "part", "component"],
    &["bluetooth", "ble"],
    &["mqtt", "broker"],
    &["delay", "millis", "timer", "timeout"],
    &["interrupt", "isr"],
    &["adc", "analog"],
    &["eeprom", "nvs", "preferences"],
    &["speaker", "buzzer", "tone", "audio"],
    &["relay", "mosfet", "transistor"],
];

fn stop_set() -> &'static std::collections::HashSet<&'static str> {
    static S: OnceLock<std::collections::HashSet<&'static str>> = OnceLock::new();
    S.get_or_init(|| STOP.iter().copied().collect())
}

pub(crate) fn is_stop(w: &str) -> bool {
    stop_set().contains(w)
}

fn syn_map() -> &'static HashMap<String, Vec<String>> {
    static S: OnceLock<HashMap<String, Vec<String>>> = OnceLock::new();
    S.get_or_init(|| {
        let mut m: HashMap<String, Vec<String>> = HashMap::new();
        for group in SYNONYMS {
            let stems: Vec<String> = group.iter().map(|w| stemmed(w)).collect();
            for s in &stems {
                let e = m.entry(s.clone()).or_default();
                for o in &stems {
                    if o != s && !e.contains(o) {
                        e.push(o.clone());
                    }
                }
            }
        }
        m
    })
}

/// Stemmed synonyms of a stemmed term.
pub(crate) fn synonyms(term: &str) -> &'static [String] {
    syn_map().get(term).map(Vec::as_slice).unwrap_or(&[])
}

fn has_vowel(s: &str) -> bool {
    s.bytes().any(|b| matches!(b, b'a' | b'e' | b'i' | b'o' | b'u' | b'y'))
}

fn undouble(w: &mut String) {
    let b = w.as_bytes();
    let n = b.len();
    if n >= 3 && b[n - 1] == b[n - 2] && !matches!(b[n - 1], b'l' | b's' | b'z' | b'a' | b'e' | b'i' | b'o' | b'u') {
        w.pop();
    }
}

/// Light stemming in place: plurals, -ing, -ed, and a trailing `e`.
pub(crate) fn stem(w: &mut String) {
    let n = w.len();
    if !w.is_ascii() || n < 4 {
        return;
    }
    if w.ends_with("ies") && n > 4 {
        w.truncate(n - 3);
        w.push('y');
    } else if w.ends_with("sses") || w.ends_with("xes") || w.ends_with("ches") || w.ends_with("shes") {
        w.truncate(n - 2);
    } else if w.ends_with("ing") && n > 5 && has_vowel(&w[..n - 3]) {
        w.truncate(n - 3);
        undouble(w);
    } else if w.ends_with("ed") && !w.ends_with("eed") && n > 4 && has_vowel(&w[..n - 2]) {
        w.truncate(n - 2);
        undouble(w);
    } else if w.ends_with('s') && !w.ends_with("ss") && !w.ends_with("us") && !w.ends_with("is") {
        w.truncate(n - 1);
    }
    if w.len() >= 4 && w.ends_with('e') {
        w.pop();
    }
}

pub(crate) fn stemmed(w: &str) -> String {
    let mut s = w.to_lowercase();
    stem(&mut s);
    s
}

/// Call `f(raw, stemmed)` for every content word of `text`. Identifiers are
/// split on `snake_case` and `camelCase`; stop-words and single characters
/// are skipped. `raw` is the lower-cased piece before stemming.
pub(crate) fn for_terms(text: &str, mut f: impl FnMut(&str, &str)) {
    let mut piece = String::new();
    let mut st = String::new();
    let mut flush = |piece: &mut String, f: &mut dyn FnMut(&str, &str)| {
        if piece.chars().count() >= 2 && !is_stop(piece) {
            st.clear();
            st.push_str(piece);
            stem(&mut st);
            f(piece, &st);
        }
        piece.clear();
    };
    let mut prev_lower = false;
    let mut prev_upper = false;
    let mut it = text.chars().peekable();
    while let Some(c) = it.next() {
        if !c.is_alphanumeric() {
            flush(&mut piece, &mut f);
            prev_lower = false;
            prev_upper = false;
            continue;
        }
        let up = c.is_uppercase();
        let next_lower = it.peek().is_some_and(|n| n.is_lowercase());
        // fooBar -> foo, Bar; HTTPServer -> HTTP, Server.
        if up && (prev_lower || (prev_upper && next_lower)) {
            flush(&mut piece, &mut f);
        }
        for l in c.to_lowercase() {
            piece.push(l);
        }
        prev_lower = c.is_lowercase();
        prev_upper = up;
    }
    flush(&mut piece, &mut f);
}

/// Stemmed content terms of `text`, in order, with repeats.
pub(crate) fn terms(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for_terms(text, |_, s| out.push(s.to_string()));
    out
}

/// One weighted query term.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct QTerm {
    pub term: String,
    pub weight: f32,
    /// What to show in a `why`: the word as typed, or the synonym itself.
    pub shown: String,
}

/// Terms of the query, its synonyms, and (at lower weight) the last few
/// earlier queries. `recent` is in thread order, newest last.
pub(crate) fn query_terms(query: &str, recent: &[String]) -> Vec<QTerm> {
    let mut out: Vec<QTerm> = Vec::new();
    let mut add = |term: &str, weight: f32, shown: &str| {
        if let Some(q) = out.iter_mut().find(|q| q.term == term) {
            if weight > q.weight {
                q.weight = weight;
                q.shown = shown.to_string();
            }
        } else {
            out.push(QTerm { term: term.to_string(), weight, shown: shown.to_string() });
        }
    };
    let mut direct = 0;
    for_terms(query, |raw, st| {
        direct += 1;
        add(st, 1.0, raw);
    });
    let own: Vec<String> = terms(query);
    for t in &own {
        for s in synonyms(t) {
            add(s, 0.45, s);
        }
    }
    // A short follow-up ("now make it taller") leans harder on what came before.
    let base = if direct <= 1 { 0.7 } else { 0.4 };
    for (age, q) in recent.iter().rev().take(3).enumerate() {
        let w = base * 0.7f32.powi(age as i32);
        let mut prev: Vec<(String, String)> = Vec::new();
        for_terms(q, |raw, st| prev.push((raw.to_string(), st.to_string())));
        for (raw, st) in &prev {
            add(st, w, raw);
            for s in synonyms(st) {
                add(s, w * 0.45, s);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_identifiers() {
        assert_eq!(terms("setServoAngle LED_PIN HTTPServer i2c_begin ws2812"), ["set", "servo", "angl", "led", "pin", "http", "server", "i2c", "begin", "ws2812"]);
        assert_eq!(terms("Why does the servo jitter?"), ["servo", "jitter"]);
    }

    #[test]
    fn stems_agree() {
        for (a, b) in [
            ("wires", "wire"), ("wiring", "wire"), ("wired", "wire"), ("boxes", "box"), ("cases", "case"), ("batteries", "battery"),
            ("jittering", "jitter"), ("jittered", "jitter"), ("stepped", "step"), ("modules", "module"), ("timing", "time"), ("pins", "pin"),
        ] {
            assert_eq!(stemmed(a), stemmed(b), "{a} / {b}");
        }
        for same in ["string", "speed", "led", "bus", "class", "i2c"] {
            assert_eq!(stemmed(same), same);
        }
    }

    #[test]
    fn query_expansion() {
        let q = query_terms("why does the servo jitter", &[]);
        let w = |t: &str| q.iter().find(|x| x.term == t).map(|x| x.weight);
        assert_eq!(w("servo"), Some(1.0));
        assert_eq!(w("pwm"), Some(0.45));
        assert_eq!(w("the"), None);
        let f = query_terms("now make it taller", &["how thick is the lid".into()]);
        let w = |t: &str| f.iter().find(|x| x.term == t).map(|x| x.weight);
        assert_eq!(w("taller"), Some(1.0));
        assert!(w("height").is_some());
        assert!(w("lid").unwrap() > 0.5, "follow-ups lean on the previous query");
        assert!(w("enclosur").is_some());
    }
}
