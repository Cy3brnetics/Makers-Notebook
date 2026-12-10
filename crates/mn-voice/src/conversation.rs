//! Hands-free conversation: VAD turn splitting, barge-in, and the capture
//! session that ties a recorder to speech-to-text.
//!
//! * [`BargeIn`] decides when the user is talking over Blade (pure).
//! * [`Engine`] is the pure state machine: samples in, events out (levels,
//!   turns with their audio, barge-in, idle timeout).
//! * [`Session`] runs an [`Engine`] on a [`PcmSource`] in a thread and
//!   transcribes each turn with an [`Stt`] on a worker thread.
//!
//! The microphone only opens from a [`ConversationToken`], which the shell
//! makes in the conversation key or button handler, exactly like the
//! push-to-talk token. The session ends on the key, on [`Session::stop`], on
//! drop, after `idle_ms` with no speech, or at `max_session_ms`.

use std::collections::VecDeque;
use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::stt::{Recorder, Stt};
use crate::vad::{frame_rms, Vad, VadConfig, VadEvent};
use crate::{Result, VoiceError, Wav};

// ───────────────────────── barge-in ─────────────────────────

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct BargeInConfig {
    /// Voiced run needed before playback stops.
    pub onset_ms: u32,
    /// While Blade speaks, the voiced threshold is raised by this factor so
    /// its own voice leaking into the mic does not count.
    pub boost: f32,
}

impl Default for BargeInConfig {
    fn default() -> Self {
        Self { onset_ms: 120, boost: 2.5 }
    }
}

/// Talking over Blade stops its playback. Pure: one frame RMS at a time.
#[derive(Debug, Clone)]
pub struct BargeIn {
    cfg: BargeInConfig,
    frame_ms: u32,
    run_frames: u32,
    run_start: u64,
    frame: u64,
}

impl BargeIn {
    pub fn new(cfg: BargeInConfig, frame_ms: u32) -> BargeIn {
        BargeIn { cfg, frame_ms: frame_ms.max(1), run_frames: 0, run_start: 0, frame: 0 }
    }

    /// `base_threshold` is the VAD's current voiced threshold. Returns the
    /// onset time in ms when the user should be heard over Blade.
    pub fn push(&mut self, rms: f32, base_threshold: f32, bus_speaking: bool) -> Option<u64> {
        let i = self.frame;
        self.frame += 1;
        if !bus_speaking {
            self.run_frames = 0;
            return None;
        }
        if rms > base_threshold * self.cfg.boost {
            if self.run_frames == 0 {
                self.run_start = i;
            }
            self.run_frames += 1;
            if self.run_frames * self.frame_ms >= self.cfg.onset_ms {
                self.run_frames = 0;
                return Some(self.run_start * self.frame_ms as u64);
            }
        } else {
            self.run_frames = 0;
        }
        None
    }
}

// ───────────────────────── engine ─────────────────────────

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ConversationConfig {
    pub vad: VadConfig,
    pub barge_in: BargeInConfig,
    /// End the conversation after this long with no speech.
    pub idle_ms: u64,
    /// Hard cap on one conversation.
    pub max_session_ms: u64,
}

impl Default for ConversationConfig {
    fn default() -> Self {
        Self { vad: VadConfig::default(), barge_in: BargeInConfig::default(), idle_ms: 120_000, max_session_ms: 30 * 60_000 }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum EngineEvent {
    /// Mic level of the latest frame and whether a turn is open.
    Level { rms: f32, speech: bool },
    SpeechStart { at_ms: u64 },
    /// The user talked over Blade: stop playback now.
    BargeIn { onset_ms: u64, at_ms: u64 },
    /// A finished turn with its audio (mono, engine sample rate).
    Turn { start_ms: u64, end_ms: u64, samples: Vec<f32> },
    Dropped { start_ms: u64, end_ms: u64 },
    IdleTimeout,
    MaxDuration,
}

/// Pure conversation state machine.
pub struct Engine {
    cfg: ConversationConfig,
    rate: u32,
    vad: Vad,
    barge: BargeIn,
    /// Recent audio, enough for the longest turn plus pre-roll.
    ring: VecDeque<f32>,
    ring_start: u64,
    total: u64,
    speaking: bool,
    last_speech_ms: u64,
    ended: bool,
    partial: Vec<f32>,
    frame_len: usize,
}

impl Engine {
    pub fn new(cfg: ConversationConfig, sample_rate: u32) -> Engine {
        let frame_len = (sample_rate as usize * cfg.vad.frame_ms as usize / 1000).max(1);
        Engine {
            vad: Vad::new(cfg.vad, sample_rate),
            barge: BargeIn::new(cfg.barge_in, cfg.vad.frame_ms),
            cfg,
            rate: sample_rate,
            ring: VecDeque::new(),
            ring_start: 0,
            total: 0,
            speaking: false,
            last_speech_ms: 0,
            ended: false,
            partial: Vec::new(),
            frame_len,
        }
    }

    /// Blade's voice is playing (the shell mirrors the voice bus here).
    pub fn set_speaking(&mut self, on: bool) {
        if on && !self.speaking && !self.vad.in_speech() {
            self.vad.reset();
        }
        self.speaking = on;
    }

    pub fn speaking(&self) -> bool {
        self.speaking
    }

    pub fn now_ms(&self) -> u64 {
        self.total * 1000 / self.rate.max(1) as u64
    }

    fn ms_to_sample(&self, ms: u64) -> u64 {
        ms * self.rate as u64 / 1000
    }

    fn slice(&self, start_ms: u64, end_ms: u64) -> Vec<f32> {
        let a = self.ms_to_sample(start_ms).max(self.ring_start);
        let b = self.ms_to_sample(end_ms).min(self.total);
        if b <= a {
            return Vec::new();
        }
        self.ring.range((a - self.ring_start) as usize..(b - self.ring_start) as usize).copied().collect()
    }

    pub fn push(&mut self, samples: &[f32]) -> Vec<EngineEvent> {
        let mut out = Vec::new();
        if self.ended {
            return out;
        }
        self.partial.extend_from_slice(samples);
        let n = self.frame_len;
        let keep = self.ms_to_sample(self.cfg.vad.max_turn_ms as u64 + self.cfg.vad.pre_roll_ms as u64 + 2000) as usize;
        let mut pos = 0;
        let mut last_rms = 0.0;
        while self.partial.len() - pos >= n {
            let frame: Vec<f32> = self.partial[pos..pos + n].to_vec();
            pos += n;
            self.ring.extend(frame.iter().copied());
            self.total += n as u64;
            while self.ring.len() > keep {
                self.ring.pop_front();
                self.ring_start += 1;
            }
            let rms = frame_rms(&frame);
            last_rms = rms;
            let now = self.now_ms();
            if self.speaking && !self.vad.in_speech() {
                // Blade is talking: only a barge-in is listened for.
                let thr = self.vad.threshold();
                self.vad.skip_frame(); // keep the clock; the floor stays put
                if let Some(onset) = self.barge.push(rms, thr, true) {
                    self.speaking = false;
                    self.vad.force_speech(onset);
                    self.last_speech_ms = now;
                    out.push(EngineEvent::BargeIn { onset_ms: onset, at_ms: now });
                }
                continue;
            }
            self.barge.push(rms, 0.0, false);
            match self.vad.push_rms(rms) {
                Some(VadEvent::SpeechStart { at_ms }) => {
                    self.last_speech_ms = now;
                    out.push(EngineEvent::SpeechStart { at_ms });
                }
                Some(VadEvent::TurnEnd(t)) => {
                    self.last_speech_ms = now;
                    out.push(EngineEvent::Turn { start_ms: t.start_ms, end_ms: t.end_ms, samples: self.slice(t.start_ms, t.end_ms) });
                }
                Some(VadEvent::Dropped { start_ms, end_ms, .. }) => out.push(EngineEvent::Dropped { start_ms, end_ms }),
                None => {}
            }
            if self.vad.in_speech() {
                self.last_speech_ms = now;
            }
            if now.saturating_sub(self.last_speech_ms) >= self.cfg.idle_ms && !self.speaking {
                self.ended = true;
                out.push(EngineEvent::IdleTimeout);
                break;
            }
            if now >= self.cfg.max_session_ms {
                self.ended = true;
                out.push(EngineEvent::MaxDuration);
                break;
            }
        }
        self.partial.drain(..pos.min(self.partial.len()));
        if pos > 0 {
            out.push(EngineEvent::Level { rms: last_rms, speech: self.vad.in_speech() });
        }
        out
    }

    /// End of audio: close an open turn.
    pub fn flush(&mut self) -> Vec<EngineEvent> {
        match self.vad.flush() {
            Some(VadEvent::TurnEnd(t)) => vec![EngineEvent::Turn { start_ms: t.start_ms, end_ms: t.end_ms, samples: self.slice(t.start_ms, t.end_ms) }],
            _ => Vec::new(),
        }
    }
}

// ───────────────────────── token + sources ─────────────────────────

/// Proof that the user started the conversation (key or button). Not
/// `Clone`, no public constructor but [`ConversationToken::started`].
#[derive(Debug)]
pub struct ConversationToken {
    id: u64,
    at: Instant,
}

impl ConversationToken {
    /// Call only from the conversation key or button handler.
    pub fn started(id: u64) -> ConversationToken {
        ConversationToken { id, at: Instant::now() }
    }
    pub fn id(&self) -> u64 {
        self.id
    }
    pub fn is_fresh(&self) -> bool {
        self.at.elapsed() < Duration::from_secs(2)
    }
    #[cfg(test)]
    pub(crate) fn backdate(&mut self, d: Duration) {
        self.at = self.at.checked_sub(d).unwrap_or(self.at);
    }
}

/// Where conversation audio comes from (16-bit mono PCM as f32).
pub trait PcmSource: Send {
    /// Append newly available samples. `Ok(false)` = the source has ended.
    fn read(&mut self, out: &mut Vec<f32>) -> std::io::Result<bool>;
    fn sample_rate(&self) -> u32;
}

/// In-memory source for tests: hands out `chunk` samples per read.
pub struct MemorySource {
    pub samples: Vec<f32>,
    pub rate: u32,
    pub chunk: usize,
    pos: usize,
}

impl MemorySource {
    pub fn new(samples: Vec<f32>, rate: u32, chunk: usize) -> Self {
        Self { samples, rate, chunk: chunk.max(1), pos: 0 }
    }
}

impl PcmSource for MemorySource {
    fn read(&mut self, out: &mut Vec<f32>) -> std::io::Result<bool> {
        let end = (self.pos + self.chunk).min(self.samples.len());
        out.extend_from_slice(&self.samples[self.pos..end]);
        self.pos = end;
        Ok(self.pos < self.samples.len())
    }
    fn sample_rate(&self) -> u32 {
        self.rate
    }
}

/// Reads a WAV file that a recorder is still writing (skips the header,
/// whatever its length, then follows the data).
pub struct FileTail {
    path: PathBuf,
    data_at: Option<u64>,
    pos: u64,
    rate: u32,
    alive: Arc<AtomicBool>,
}

impl FileTail {
    pub fn new(path: &Path, rate: u32, alive: Arc<AtomicBool>) -> Self {
        Self { path: path.to_path_buf(), data_at: None, pos: 0, rate, alive }
    }
}

/// Offset of the first PCM byte in a (possibly still streaming) WAV header.
pub fn wav_data_offset(head: &[u8]) -> Option<u64> {
    if head.len() < 12 || &head[0..4] != b"RIFF" {
        return None;
    }
    let mut pos = 12usize;
    while pos + 8 <= head.len() {
        let len = u32::from_le_bytes(head[pos + 4..pos + 8].try_into().ok()?) as usize;
        if &head[pos..pos + 4] == b"data" {
            return Some(pos as u64 + 8);
        }
        pos = pos.checked_add(8 + len + (len & 1))?;
    }
    None
}

impl PcmSource for FileTail {
    fn read(&mut self, out: &mut Vec<f32>) -> std::io::Result<bool> {
        let alive = self.alive.load(Ordering::SeqCst);
        let Ok(mut f) = fs::File::open(&self.path) else { return Ok(alive) };
        let len = f.metadata()?.len();
        if self.data_at.is_none() {
            let mut head = vec![0u8; len.min(4096) as usize];
            f.read_exact(&mut head)?;
            match wav_data_offset(&head) {
                Some(o) => {
                    self.data_at = Some(o);
                    self.pos = o;
                }
                None => return Ok(alive),
            }
        }
        let avail = (len.saturating_sub(self.pos)) & !1;
        if avail == 0 {
            return Ok(alive);
        }
        f.seek(SeekFrom::Start(self.pos))?;
        let mut buf = vec![0u8; avail.min(1 << 20) as usize];
        f.read_exact(&mut buf)?;
        self.pos += buf.len() as u64;
        out.extend(buf.as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes(*b) as f32 / 32768.0));
        Ok(true)
    }
    fn sample_rate(&self) -> u32 {
        self.rate
    }
}

/// The recorder process for a conversation (stopped on drop).
pub struct ConvRecorder {
    child: Arc<Mutex<Option<Child>>>,
    pub path: PathBuf,
    pub alive: Arc<AtomicBool>,
}

impl ConvRecorder {
    pub fn start(token: ConversationToken, out: &Path) -> Result<ConvRecorder> {
        if !token.is_fresh() {
            return Err(VoiceError::PushToTalkRequired);
        }
        let (rec, program) = Recorder::detect().ok_or_else(|| VoiceError::NotInstalled("pw-record or arecord".into()))?;
        Self::start_with(token, rec, &program, out)
    }

    pub fn start_with(token: ConversationToken, rec: Recorder, program: &Path, out: &Path) -> Result<ConvRecorder> {
        if !token.is_fresh() {
            return Err(VoiceError::PushToTalkRequired);
        }
        let max = Duration::from_millis(ConversationConfig::default().max_session_ms);
        let child = Command::new(program)
            .args(rec.argv(out, max))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| VoiceError::Spawn { program: program.display().to_string(), message: e.to_string() })?;
        Ok(ConvRecorder { child: Arc::new(Mutex::new(Some(child))), path: out.to_path_buf(), alive: Arc::new(AtomicBool::new(true)) })
    }

    pub fn stop(&self) {
        self.alive.store(false, Ordering::SeqCst);
        crate::stt::stop_child(&self.child);
    }
}

impl Drop for ConvRecorder {
    fn drop(&mut self) {
        self.stop();
        let _ = fs::remove_file(&self.path);
    }
}

// ───────────────────────── session ─────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SessionEvent {
    Level { level: f32, speech: bool },
    SpeechStart,
    BargeIn { onset_ms: u64, at_ms: u64 },
    /// A turn was cut and is being transcribed.
    Transcribing { start_ms: u64, end_ms: u64 },
    Transcript { text: String, start_ms: u64, end_ms: u64, stt_ms: u64 },
    Error { message: String },
    Ended { reason: String },
}

pub struct Session {
    stop: Arc<AtomicBool>,
    speaking: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
    recorder: Option<Arc<ConvRecorder>>,
    id: u64,
}

pub type Sink = Arc<dyn Fn(SessionEvent) + Send + Sync>;

impl Session {
    /// Run `source` through an engine; each turn is transcribed with `stt`
    /// (turn WAVs go to `tmp_dir` and are deleted after). `poll` is how often
    /// the source is read.
    pub fn run(id: u64, source: Box<dyn PcmSource>, stt: Arc<dyn Stt>, tmp_dir: &Path, cfg: ConversationConfig, poll: Duration, sink: Sink) -> Session {
        Self::spawn(id, source, stt, tmp_dir, cfg, poll, sink, None)
    }

    /// `on_end` runs when the loop ends for any reason (the mic closes).
    #[allow(clippy::too_many_arguments)]
    fn spawn(id: u64, mut source: Box<dyn PcmSource>, stt: Arc<dyn Stt>, tmp_dir: &Path, cfg: ConversationConfig, poll: Duration, sink: Sink, on_end: Option<Box<dyn FnOnce() + Send>>) -> Session {
        let stop = Arc::new(AtomicBool::new(false));
        let speaking = Arc::new(AtomicBool::new(false));
        let (stop2, speaking2, tmp) = (stop.clone(), speaking.clone(), tmp_dir.to_path_buf());
        let thread = std::thread::spawn(move || {
            let rate = source.sample_rate();
            let mut eng = Engine::new(cfg, rate);
            let (tx, rx) = mpsc::channel::<(u64, u64, Vec<f32>)>();
            let sink_w = sink.clone();
            let worker = std::thread::spawn(move || {
                for (n, (start_ms, end_ms, samples)) in rx.into_iter().enumerate() {
                    let path = tmp.join(format!("turn-{id}-{n}.wav"));
                    let t0 = Instant::now();
                    let res = (|| -> Result<String> {
                        fs::create_dir_all(&tmp)?;
                        let pcm = crate::vad::to_pcm16(&crate::vad::resample(&samples, rate, crate::stt::CAPTURE_RATE));
                        fs::write(&path, Wav::from_pcm16_mono(crate::stt::CAPTURE_RATE, &pcm).to_bytes())?;
                        stt.transcribe(&path)
                    })();
                    let _ = fs::remove_file(&path);
                    match res {
                        Ok(text) => sink_w(SessionEvent::Transcript { text, start_ms, end_ms, stt_ms: t0.elapsed().as_millis() as u64 }),
                        Err(e) => sink_w(SessionEvent::Error { message: e.to_string() }),
                    }
                }
            });
            let mut buf = Vec::new();
            let mut reason = "stopped".to_string();
            let mut last_level = Instant::now() - Duration::from_secs(1);
            loop {
                if stop2.load(Ordering::SeqCst) {
                    break;
                }
                eng.set_speaking(speaking2.load(Ordering::SeqCst));
                buf.clear();
                let alive = match source.read(&mut buf) {
                    Ok(a) => a,
                    Err(e) => {
                        sink(SessionEvent::Error { message: e.to_string() });
                        false
                    }
                };
                let mut evs = eng.push(&buf);
                if !alive {
                    evs.extend(eng.flush());
                }
                let mut done = false;
                for e in evs {
                    match e {
                        EngineEvent::Level { rms, speech } => {
                            if last_level.elapsed() >= Duration::from_millis(50) {
                                last_level = Instant::now();
                                sink(SessionEvent::Level { level: rms, speech });
                            }
                        }
                        EngineEvent::SpeechStart { .. } => sink(SessionEvent::SpeechStart),
                        EngineEvent::BargeIn { onset_ms, at_ms } => {
                            speaking2.store(false, Ordering::SeqCst);
                            sink(SessionEvent::BargeIn { onset_ms, at_ms });
                        }
                        EngineEvent::Turn { start_ms, end_ms, samples } => {
                            sink(SessionEvent::Transcribing { start_ms, end_ms });
                            let _ = tx.send((start_ms, end_ms, samples));
                        }
                        EngineEvent::Dropped { .. } => {}
                        EngineEvent::IdleTimeout => {
                            reason = "idle".into();
                            done = true;
                        }
                        EngineEvent::MaxDuration => {
                            reason = "max_duration".into();
                            done = true;
                        }
                    }
                }
                if done {
                    break;
                }
                if !alive {
                    reason = "source_ended".into();
                    break;
                }
                std::thread::sleep(poll);
            }
            // Close the mic first, then finish the last transcript.
            if let Some(f) = on_end {
                f();
            }
            drop(tx);
            let _ = worker.join();
            sink(SessionEvent::Ended { reason });
        });
        Session { stop, speaking, thread: Some(thread), recorder: None, id }
    }

    /// Open the mic (token required) and run a session on it.
    pub fn start_mic(token: ConversationToken, wav: &Path, stt: Arc<dyn Stt>, tmp_dir: &Path, cfg: ConversationConfig, sink: Sink) -> Result<Session> {
        let id = token.id();
        let rec = Arc::new(ConvRecorder::start(token, wav)?);
        let src = FileTail::new(&rec.path, crate::stt::CAPTURE_RATE, rec.alive.clone());
        let r2 = rec.clone();
        let mut s = Session::spawn(id, Box::new(src), stt, tmp_dir, cfg, Duration::from_millis(20), sink, Some(Box::new(move || r2.stop())));
        s.recorder = Some(rec);
        Ok(s)
    }

    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn set_speaking(&self, on: bool) {
        self.speaking.store(on, Ordering::SeqCst);
    }

    pub fn is_running(&self) -> bool {
        self.thread.as_ref().is_some_and(|t| !t.is_finished())
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(r) = &self.recorder {
            r.stop();
        }
    }

    /// Stop and wait for the last transcript.
    pub fn join(mut self) {
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
#[path = "conversation_tests.rs"]
mod tests;
