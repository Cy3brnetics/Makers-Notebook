//! CW (Morse) decoding from audio: find the tone, envelope it, time the marks.

use crate::tones::goertzel;
use serde::Serialize;

const MORSE: &[(&str, char)] = &[
    (".-", 'A'), ("-...", 'B'), ("-.-.", 'C'), ("-..", 'D'), (".", 'E'), ("..-.", 'F'), ("--.", 'G'), ("....", 'H'), ("..", 'I'), (".---", 'J'), ("-.-", 'K'), (".-..", 'L'), ("--", 'M'),
    ("-.", 'N'), ("---", 'O'), (".--.", 'P'), ("--.-", 'Q'), (".-.", 'R'), ("...", 'S'), ("-", 'T'), ("..-", 'U'), ("...-", 'V'), (".--", 'W'), ("-..-", 'X'), ("-.--", 'Y'), ("--..", 'Z'),
    ("-----", '0'), (".----", '1'), ("..---", '2'), ("...--", '3'), ("....-", '4'), (".....", '5'), ("-....", '6'), ("--...", '7'), ("---..", '8'), ("----.", '9'),
    (".-.-.-", '.'), ("--..--", ','), ("..--..", '?'), ("-..-.", '/'), ("-...-", '='), (".-.-.", '+'), ("-....-", '-'),
];

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Cw {
    pub text: String,
    pub tone_hz: f64,
    pub wpm: f64,
}

/// Synthesise keyed CW (for tests and the demo): PARIS timing, `wpm` words per minute.
pub fn encode(text: &str, rate: f64, tone: f64, wpm: f64) -> Vec<f32> {
    let unit = (1.2 / wpm * rate) as usize;
    let mut out = vec![0.0; unit * 3];
    let mut n = 0usize;
    let mut key = |on: bool, units: usize, out: &mut Vec<f32>| {
        for _ in 0..units * unit {
            out.push(if on { (2.0 * std::f64::consts::PI * tone * n as f64 / rate).sin() as f32 * 0.5 } else { 0.0 });
            n += 1;
        }
    };
    for (wi, word) in text.split_whitespace().enumerate() {
        if wi > 0 {
            key(false, 4, &mut out); // 3 already from the last char gap → 7
        }
        for (ci, ch) in word.chars().enumerate() {
            if ci > 0 {
                key(false, 2, &mut out); // + 1 element gap → 3
            }
            let code = MORSE.iter().find(|(_, c)| *c == ch.to_ascii_uppercase()).map(|(m, _)| *m).unwrap_or("");
            for el in code.chars() {
                key(true, if el == '.' { 1 } else { 3 }, &mut out);
                key(false, 1, &mut out);
            }
        }
    }
    out.extend(vec![0.0; unit * 3]);
    out
}

pub fn decode(x: &[f32], rate: f64) -> Option<Cw> {
    // Strongest tone between 300 and 1500 Hz.
    let probe = &x[..x.len().min(rate as usize * 4)];
    let tone = (300..=1500).step_by(10).map(|f| (f as f64, goertzel(probe, rate, f as f64))).max_by(|a, b| a.1.total_cmp(&b.1))?.0;
    let blk = ((rate * 0.004) as usize).max(8);
    // A block is "key down" only when the CW tone carries most of its energy,
    // so DTMF, data bursts or voice at other frequencies don't count.
    let env: Vec<f64> = x
        .chunks(blk)
        .map(|c| {
            let g = goertzel(c, rate, tone);
            let ms = c.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / c.len() as f64;
            if ms > 0.0 && 2.0 * g / ms > 0.6 { g.sqrt() } else { 0.0 }
        })
        .collect();
    let mut sorted = env.clone();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let (lo, hi) = (sorted[sorted.len() / 10], sorted[sorted.len() * 95 / 100]);
    if hi <= lo * 3.0 {
        return None;
    }
    let th = (lo + hi) / 2.0;
    // Run lengths of on/off in blocks.
    let mut runs: Vec<(bool, usize)> = Vec::new();
    for v in env {
        let on = v > th;
        match runs.last_mut() {
            Some((s, n)) if *s == on => *n += 1,
            _ => runs.push((on, 1)),
        }
    }
    // Drop blips (single blocks, or much shorter than the typical mark).
    let mut all_on: Vec<usize> = runs.iter().filter(|r| r.0).map(|r| r.1).collect();
    all_on.sort();
    let typical = *all_on.get(all_on.len() / 2)?;
    let floor = 2.max(typical / 4);
    runs.retain(|r| !r.0 || r.1 >= floor);
    let mut merged: Vec<(bool, usize)> = Vec::new();
    for r in runs {
        match merged.last_mut() {
            Some((s, n)) if *s == r.0 => *n += r.1,
            _ => merged.push(r),
        }
    }
    let runs = merged;
    let ons: Vec<usize> = runs.iter().filter(|r| r.0).map(|r| r.1).collect();
    let min_on = *ons.iter().min()?;
    let dots: Vec<usize> = ons.iter().copied().filter(|&n| n < min_on * 2).collect();
    let unit = dots.iter().sum::<usize>() as f64 / dots.len().max(1) as f64;
    let mut text = String::new();
    let mut sym = String::new();
    let flush = |sym: &mut String, text: &mut String| {
        if !sym.is_empty() {
            text.push(MORSE.iter().find(|(m, _)| *m == sym.as_str()).map(|(_, c)| *c).unwrap_or('?'));
            sym.clear();
        }
    };
    for (on, n) in runs.iter().skip_while(|r| !r.0) {
        let u = *n as f64 / unit;
        if *on {
            sym.push(if u < 2.0 { '.' } else { '-' });
        } else if u >= 5.0 {
            flush(&mut sym, &mut text);
            text.push(' ');
        } else if u >= 2.0 {
            flush(&mut sym, &mut text);
        }
    }
    flush(&mut sym, &mut text);
    let unit_s = unit * blk as f64 / rate;
    Some(Cw { text: text.trim().to_string(), tone_hz: tone, wpm: (1.2 / unit_s * 10.0).round() / 10.0 })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_synthetic_cw() {
        let rate = 8000.0;
        let x = encode("CQ CQ DE W1AW K", rate, 700.0, 20.0);
        let d = decode(&x, rate).unwrap();
        assert_eq!(d.text, "CQ CQ DE W1AW K");
        assert!((d.tone_hz - 700.0).abs() <= 10.0);
        assert!((d.wpm - 20.0).abs() < 2.0, "{}", d.wpm);
        let fast = decode(&encode("TEST 73", rate, 600.0, 30.0), rate).unwrap();
        assert_eq!(fast.text, "TEST 73");
        // With a DTMF burst and an AFSK burst in the same recording.
        let mut mixed = crate::tones::tests::tone(&[697.0, 1209.0], rate, 0.3, 0.25);
        mixed.extend(encode("CQ DE MN", rate, 700.0, 20.0));
        mixed.extend(crate::afsk::modulate(&[crate::afsk::ax25("N0CALL", "APRS", &[], "hi")], rate));
        assert_eq!(decode(&mixed, rate).unwrap().text, "CQ DE MN");
    }
}
