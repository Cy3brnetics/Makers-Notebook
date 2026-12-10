//! Energy-based voice activity detection with hangover.
//!
//! Pure and deterministic: feed it mono samples (or frame RMS values) and it
//! reports where turns start and end. It is deliberately simple:
//!
//! * the noise floor adapts (falls fast, rises slowly) while nobody speaks;
//! * a frame is "voiced" above `max(min_level, floor * ratio)`;
//! * speech starts after `onset_ms` of consecutive voiced frames, so a click
//!   (one loud frame) never starts a turn;
//! * a turn ends after `hangover_ms` without voiced frames;
//! * turns with less than `min_voiced_ms` of voiced frames (a cough) or with
//!   a flat level (hum that started mid-stream) are dropped.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct VadConfig {
    pub frame_ms: u32,
    /// Absolute floor for the voiced threshold (RMS, 0..1).
    pub min_level: f32,
    /// Voiced = RMS above the noise floor times this.
    pub ratio: f32,
    /// Once speaking, a frame still counts as voiced above `threshold * keep`.
    pub keep: f32,
    pub onset_ms: u32,
    pub hangover_ms: u32,
    pub min_voiced_ms: u32,
    pub max_turn_ms: u32,
    /// Audio kept before the detected onset.
    pub pre_roll_ms: u32,
    /// Audio kept after the last voiced frame.
    pub tail_ms: u32,
    /// Turns whose voiced-frame level varies less than this (coefficient of
    /// variation) are steady noise, not speech.
    pub min_variation: f32,
}

impl Default for VadConfig {
    fn default() -> Self {
        Self {
            frame_ms: 20,
            min_level: 0.008,
            ratio: 3.0,
            keep: 0.6,
            onset_ms: 100,
            hangover_ms: 700,
            min_voiced_ms: 250,
            max_turn_ms: 30_000,
            pre_roll_ms: 200,
            tail_ms: 150,
            min_variation: 0.12,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct Turn {
    pub start_ms: u64,
    pub end_ms: u64,
    pub voiced_ms: u64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum VadEvent {
    /// Onset confirmed; `at_ms` is where the voiced run began.
    SpeechStart { at_ms: u64 },
    TurnEnd(Turn),
    /// Something loud that was not a turn (cough, steady hum).
    Dropped { start_ms: u64, end_ms: u64, why: DropReason },
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DropReason {
    TooShort,
    Steady,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum St {
    Silence,
    Onset { start: u64, frames: u32 },
    Speech { start: u64, last_voiced: u64, voiced: u32, sum: f64, sum_sq: f64, m: u32 },
}

#[derive(Debug, Clone)]
pub struct Vad {
    cfg: VadConfig,
    floor: Option<f32>,
    frame: u64,
    st: St,
    partial: Vec<f32>,
    frame_len: usize,
}

/// RMS of a slice of samples in -1..1.
pub fn frame_rms(s: &[f32]) -> f32 {
    if s.is_empty() {
        return 0.0;
    }
    (s.iter().map(|x| x * x).sum::<f32>() / s.len() as f32).sqrt()
}

impl Vad {
    pub fn new(cfg: VadConfig, sample_rate: u32) -> Vad {
        let frame_len = (sample_rate as usize * cfg.frame_ms.max(1) as usize / 1000).max(1);
        Vad { cfg, floor: None, frame: 0, st: St::Silence, partial: Vec::new(), frame_len }
    }

    pub fn config(&self) -> &VadConfig {
        &self.cfg
    }

    fn ms(&self, frames: u64) -> u64 {
        frames * self.cfg.frame_ms as u64
    }

    fn frames_of(&self, ms: u32) -> u32 {
        ms.div_ceil(self.cfg.frame_ms.max(1)).max(1)
    }

    /// The current voiced threshold.
    pub fn threshold(&self) -> f32 {
        (self.floor.unwrap_or(0.0) * self.cfg.ratio).max(self.cfg.min_level)
    }

    pub fn noise_floor(&self) -> f32 {
        self.floor.unwrap_or(0.0)
    }

    pub fn in_speech(&self) -> bool {
        matches!(self.st, St::Speech { .. })
    }

    /// Time position in ms (frames consumed so far).
    pub fn now_ms(&self) -> u64 {
        self.ms(self.frame)
    }

    /// Treat speech as already started at `start_ms` (barge-in hands over
    /// the interrupting utterance so it becomes the next turn).
    pub fn force_speech(&mut self, start_ms: u64) {
        let start = start_ms / self.cfg.frame_ms.max(1) as u64;
        let last = self.frame.saturating_sub(1).max(start);
        self.st = St::Speech { start, last_voiced: last, voiced: (last - start + 1) as u32, sum: 0.0, sum_sq: 0.0, m: 0 };
    }

    /// Advance the clock one frame without looking at it (Blade is talking).
    pub fn skip_frame(&mut self) {
        self.frame += 1;
        if !self.in_speech() {
            self.st = St::Silence;
        }
    }

    /// Back to silence without reporting anything (e.g. while Blade talks).
    pub fn reset(&mut self) {
        self.st = St::Silence;
    }

    fn update_floor(&mut self, rms: f32) {
        self.floor = Some(match self.floor {
            None => rms,
            Some(f) if rms < f => f * 0.8 + rms * 0.2,
            Some(f) => f * 0.995 + rms * 0.005,
        });
    }

    /// One frame's RMS. Returns at most one event.
    pub fn push_rms(&mut self, rms: f32) -> Option<VadEvent> {
        let i = self.frame;
        self.frame += 1;
        let thr = self.threshold();
        let cfg = self.cfg;
        match self.st {
            St::Silence | St::Onset { .. } => {
                if self.floor.is_none() {
                    self.update_floor(rms);
                    return None;
                }
                if rms > thr {
                    let (start, frames) = match self.st {
                        St::Onset { start, frames } => (start, frames + 1),
                        _ => (i, 1),
                    };
                    if frames >= self.frames_of(cfg.onset_ms) {
                        self.st = St::Speech { start, last_voiced: i, voiced: frames, sum: 0.0, sum_sq: 0.0, m: 0 };
                        return Some(VadEvent::SpeechStart { at_ms: self.ms(start) });
                    }
                    self.st = St::Onset { start, frames };
                } else {
                    self.st = St::Silence;
                    self.update_floor(rms);
                }
                None
            }
            St::Speech { start, mut last_voiced, mut voiced, mut sum, mut sum_sq, mut m } => {
                if rms > thr * cfg.keep {
                    last_voiced = i;
                    voiced += 1;
                    m += 1;
                    sum += rms as f64;
                    sum_sq += (rms as f64) * (rms as f64);
                }
                let silent_for = i - last_voiced;
                let too_long = self.ms(i - start) >= cfg.max_turn_ms as u64;
                // Steady noise that slipped past onset: give up early and
                // let the floor learn it.
                let steady = m >= self.frames_of(2000) && variation(sum, sum_sq, m) < cfg.min_variation;
                if steady {
                    self.st = St::Silence;
                    self.floor = Some(rms);
                    return Some(VadEvent::Dropped { start_ms: self.ms(start), end_ms: self.ms(i + 1), why: DropReason::Steady });
                }
                if silent_for >= self.frames_of(cfg.hangover_ms) as u64 || too_long {
                    self.st = St::Silence;
                    return Some(self.finish(start, last_voiced, voiced, sum, sum_sq, m));
                }
                self.st = St::Speech { start, last_voiced, voiced, sum, sum_sq, m };
                None
            }
        }
    }

    fn finish(&self, start: u64, last_voiced: u64, voiced: u32, sum: f64, sum_sq: f64, m: u32) -> VadEvent {
        let cfg = &self.cfg;
        let start_ms = self.ms(start).saturating_sub(cfg.pre_roll_ms as u64);
        let end_ms = (self.ms(last_voiced + 1) + cfg.tail_ms as u64).min(self.ms(self.frame));
        let voiced_ms = self.ms(voiced as u64);
        if voiced_ms < cfg.min_voiced_ms as u64 {
            return VadEvent::Dropped { start_ms, end_ms, why: DropReason::TooShort };
        }
        // Only judge flatness on frames we measured (force_speech has none).
        if m >= 10 && variation(sum, sum_sq, m) < cfg.min_variation {
            return VadEvent::Dropped { start_ms, end_ms, why: DropReason::Steady };
        }
        VadEvent::TurnEnd(Turn { start_ms, end_ms, voiced_ms })
    }

    /// Feed samples of any length; frames are cut internally.
    pub fn push_samples(&mut self, s: &[f32]) -> Vec<VadEvent> {
        let mut out = Vec::new();
        self.partial.extend_from_slice(s);
        let n = self.frame_len;
        let mut pos = 0;
        while self.partial.len() - pos >= n {
            let rms = frame_rms(&self.partial[pos..pos + n]);
            pos += n;
            if let Some(e) = self.push_rms(rms) {
                out.push(e);
            }
        }
        self.partial.drain(..pos);
        out
    }

    /// End of input: close an open turn as if the hangover had passed.
    pub fn flush(&mut self) -> Option<VadEvent> {
        if let St::Speech { start, last_voiced, voiced, sum, sum_sq, m } = self.st {
            self.st = St::Silence;
            return Some(self.finish(start, last_voiced, voiced, sum, sum_sq, m));
        }
        self.st = St::Silence;
        None
    }
}

fn variation(sum: f64, sum_sq: f64, n: u32) -> f32 {
    if n == 0 || sum <= 0.0 {
        return 1.0;
    }
    let mean = sum / n as f64;
    let var = (sum_sq / n as f64 - mean * mean).max(0.0);
    (var.sqrt() / mean) as f32
}

/// Split a whole recording into turns.
pub fn split_turns(samples: &[f32], sample_rate: u32, cfg: &VadConfig) -> Vec<Turn> {
    let mut v = Vad::new(*cfg, sample_rate);
    let mut evs = v.push_samples(samples);
    evs.extend(v.flush());
    evs.into_iter()
        .filter_map(|e| match e {
            VadEvent::TurnEnd(t) => Some(t),
            _ => None,
        })
        .collect()
}

/// Band-limited resampling (Hann-windowed sinc, 16 taps a side). Plain
/// linear interpolation aliases when going 22.05 kHz -> 16 kHz, and whisper
/// then mishears words ("forty" as "4D").
pub fn resample(samples: &[f32], from: u32, to: u32) -> Vec<f32> {
    if from == to || samples.is_empty() || from == 0 || to == 0 {
        return samples.to_vec();
    }
    const HALF: i64 = 16;
    let n = (samples.len() as u64 * to as u64 / from as u64) as usize;
    let step = from as f64 / to as f64;
    // Cut-off relative to the input rate, a little under the lower Nyquist.
    let fc = 0.5 * (to.min(from) as f64 / from as f64) * 0.92;
    let span = (HALF as f64 * step.max(1.0)).ceil() as i64;
    (0..n)
        .map(|i| {
            let x = i as f64 * step;
            let c = x.floor() as i64;
            let (mut acc, mut wsum) = (0.0f64, 0.0f64);
            for j in (c - span + 1)..=(c + span) {
                if j < 0 || j as usize >= samples.len() {
                    continue;
                }
                let d = x - j as f64;
                let sinc = if d.abs() < 1e-9 { 2.0 * fc } else { (std::f64::consts::TAU * fc * d).sin() / (std::f64::consts::PI * d) };
                let w = 0.5 + 0.5 * (std::f64::consts::PI * d / span as f64).cos();
                if d.abs() >= span as f64 {
                    continue;
                }
                let k = sinc * w;
                acc += samples[j as usize] as f64 * k;
                wsum += k;
            }
            if wsum.abs() > 1e-12 { (acc / wsum) as f32 } else { 0.0 }
        })
        .collect()
}

/// Samples in -1..1 to 16-bit PCM.
pub fn to_pcm16(samples: &[f32]) -> Vec<i16> {
    samples.iter().map(|s| (s.clamp(-1.0, 1.0) * 32767.0) as i16).collect()
}

/// Deterministic test signals (no microphone): speech-like bursts, room
/// noise, mains hum, a click and a cough.
#[cfg(test)]
pub(crate) mod testsig {
    pub const RATE: u32 = 16_000;

    pub struct Lcg(pub u64);
    impl Lcg {
        pub fn next(&mut self) -> f32 {
            self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            ((self.0 >> 33) as f32 / (1u64 << 31) as f32) * 2.0 - 1.0
        }
    }

    fn n(ms: u32) -> usize {
        (RATE as usize * ms as usize) / 1000
    }

    /// Room noise.
    pub fn noise(ms: u32, amp: f32, seed: u64) -> Vec<f32> {
        let mut r = Lcg(seed);
        (0..n(ms)).map(|_| r.next() * amp).collect()
    }

    /// Voiced harmonics at a wandering pitch with syllable-rate (≈4.5 Hz)
    /// loudness changes, like speech.
    pub fn speech(ms: u32, amp: f32, seed: u64) -> Vec<f32> {
        let mut r = Lcg(seed);
        let mut phase = 0.0f32;
        let mut syl_amp = 1.0;
        let syl_len = n(220);
        (0..n(ms))
            .map(|i| {
                if i % syl_len == 0 {
                    syl_amp = 0.6 + 0.4 * r.next().abs();
                }
                let t = i as f32 / RATE as f32;
                let f0 = 140.0 + 25.0 * (t * 2.1).sin();
                phase += std::f32::consts::TAU * f0 / RATE as f32;
                let voice = phase.sin() + 0.5 * (2.0 * phase).sin() + 0.3 * (3.0 * phase).sin();
                let syl = (std::f32::consts::PI * (i % syl_len) as f32 / syl_len as f32).sin();
                amp * syl_amp * (0.25 + 0.75 * syl) * voice / 1.8 + r.next() * amp * 0.03
            })
            .collect()
    }

    /// Mains hum (50 Hz + 100 Hz), steady.
    pub fn hum(ms: u32, amp: f32) -> Vec<f32> {
        (0..n(ms))
            .map(|i| {
                let t = i as f32 / RATE as f32;
                amp * ((std::f32::consts::TAU * 50.0 * t).sin() + 0.4 * (std::f32::consts::TAU * 100.0 * t).sin())
            })
            .collect()
    }

    /// A 3 ms click in otherwise quiet audio of `ms`.
    pub fn click(ms: u32, at_ms: u32) -> Vec<f32> {
        let mut v = noise(ms, 0.002, 99);
        let a = n(at_ms);
        for (k, s) in v.iter_mut().skip(a).take(n(3)).enumerate() {
            *s = if k % 2 == 0 { 0.9 } else { -0.9 };
        }
        v
    }

    /// A cough: 180 ms of decaying broadband noise.
    pub fn cough(seed: u64) -> Vec<f32> {
        let mut r = Lcg(seed);
        let len = n(180);
        (0..len).map(|i| r.next() * 0.35 * (1.0 - i as f32 / len as f32)).collect()
    }

    pub fn mix(a: &mut [f32], b: &[f32]) {
        for (x, y) in a.iter_mut().zip(b) {
            *x += y;
        }
    }

    pub fn cat(parts: &[Vec<f32>]) -> Vec<f32> {
        parts.concat()
    }
}

#[cfg(test)]
mod tests {
    use super::testsig::*;
    use super::*;

    fn turns(s: &[f32]) -> Vec<Turn> {
        split_turns(s, RATE, &VadConfig::default())
    }

    fn near(a: u64, b: u64, tol: u64) -> bool {
        a.abs_diff(b) <= tol
    }

    #[test]
    fn splits_three_utterances_at_the_pauses() {
        let s = cat(&[noise(800, 0.002, 1), speech(1200, 0.3, 2), noise(1200, 0.002, 3), speech(800, 0.25, 4), noise(1200, 0.002, 5), speech(1500, 0.3, 6), noise(1000, 0.002, 7)]);
        let t = turns(&s);
        assert_eq!(t.len(), 3, "{t:?}");
        // Starts include the 200 ms pre-roll; ends the 150 ms tail.
        for (turn, (start, end)) in t.iter().zip([(800, 2000), (3200, 4000), (5200, 6700)]) {
            assert!(near(turn.start_ms, start - 200, 60), "start {turn:?} vs {start}");
            assert!(near(turn.end_ms, end + 150, 80), "end {turn:?} vs {end}");
        }
    }

    #[test]
    fn a_short_pause_inside_a_sentence_does_not_split_it() {
        let s = cat(&[noise(500, 0.002, 1), speech(900, 0.3, 2), noise(350, 0.002, 3), speech(900, 0.3, 4), noise(1200, 0.002, 5)]);
        assert_eq!(turns(&s).len(), 1);
    }

    #[test]
    fn steady_hum_is_not_speech_but_speech_over_hum_is() {
        let mut s = cat(&[noise(1000, 0.002, 1), speech(1200, 0.3, 2), noise(1500, 0.002, 3), speech(1000, 0.3, 4), noise(1500, 0.002, 5)]);
        let h = hum(s.len() as u32 * 1000 / RATE, 0.03);
        mix(&mut s, &h);
        assert_eq!(turns(&s).len(), 2, "{:?}", turns(&s));
    }

    #[test]
    fn hum_that_starts_mid_stream_is_dropped() {
        let mut tail = hum(6000, 0.05);
        mix(&mut tail, &noise(6000, 0.002, 2));
        let s = cat(&[noise(1500, 0.002, 1), tail]);
        assert!(turns(&s).is_empty(), "{:?}", turns(&s));
        // ...and the floor learned it, so speech over it still works.
        let mut v = Vad::new(VadConfig::default(), RATE);
        v.push_samples(&s);
        let mut more = speech(1200, 0.4, 3);
        mix(&mut more, &hum(1200, 0.05));
        let mut after = cat(&[more, hum(1500, 0.05)]);
        mix(&mut after, &noise(2700, 0.002, 4));
        let evs = v.push_samples(&after);
        assert!(evs.iter().any(|e| matches!(e, VadEvent::TurnEnd(_))), "{evs:?}");
    }

    #[test]
    fn a_click_never_starts_a_turn() {
        assert!(turns(&click(2000, 1000)).is_empty());
        let s = cat(&[noise(500, 0.002, 1), speech(1000, 0.3, 2), click(1500, 700), speech(1000, 0.3, 3), noise(1200, 0.002, 4)]);
        assert_eq!(turns(&s).len(), 2);
    }

    #[test]
    fn a_cough_is_dropped_as_too_short() {
        let s = cat(&[noise(800, 0.002, 1), cough(5), noise(1500, 0.002, 2)]);
        let mut v = Vad::new(VadConfig::default(), RATE);
        let mut evs = v.push_samples(&s);
        evs.extend(v.flush());
        assert!(evs.iter().any(|e| matches!(e, VadEvent::Dropped { why: DropReason::TooShort, .. })), "{evs:?}");
        assert!(!evs.iter().any(|e| matches!(e, VadEvent::TurnEnd(_))));
    }

    #[test]
    fn resample_keeps_duration() {
        let s = speech(1000, 0.3, 1);
        assert_eq!(resample(&s, 16_000, 22_050).len(), 22_050);
        assert_eq!(resample(&s, 16_000, 16_000).len(), 16_000);
    }
}
