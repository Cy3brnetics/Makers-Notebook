use super::*;
use crate::tts::BackendInfo;
use crate::vad::testsig::*;

/// Feed audio in `chunk_ms` pieces, as the session's poll loop does, and
/// note the time (end of the chunk) at which each event came out.
fn run_chunks(eng: &mut Engine, s: &[f32], chunk_ms: u32, mut speaking_until_ms: impl FnMut(u64) -> bool) -> Vec<(u64, EngineEvent)> {
    let n = (RATE * chunk_ms / 1000) as usize;
    let mut out = Vec::new();
    let mut barged = false;
    for (k, c) in s.chunks(n).enumerate() {
        let t_start = (k * n) as u64 * 1000 / RATE as u64;
        // The shell mirrors the bus; after a barge-in playback is stopped.
        eng.set_speaking(speaking_until_ms(t_start) && !barged);
        let t_end = ((k * n + c.len()) as u64) * 1000 / RATE as u64;
        for e in eng.push(c) {
            barged |= matches!(e, EngineEvent::BargeIn { .. });
            out.push((t_end, e));
        }
    }
    out
}

#[test]
fn barge_in_stops_playback_within_300_ms_of_speech_onset() {
    // 1 s room noise, then Blade speaking (its voice leaks into the mic at a
    // low level) and the user starts talking over it at 2.0 s.
    let mut s = cat(&[noise(1000, 0.002, 1), speech(1000, 0.012, 2), speech(1500, 0.3, 3), noise(1500, 0.002, 4)]);
    let leak = speech(2500, 0.012, 5);
    mix(&mut s[16_000..16_000 + leak.len()], &leak);
    let onset_ms = 2000;
    for chunk_ms in [20, 50] {
        let mut eng = Engine::new(ConversationConfig::default(), RATE);
        let evs = run_chunks(&mut eng, &s, chunk_ms, |t| t >= 1000);
        let barges: Vec<_> = evs.iter().filter(|(_, e)| matches!(e, EngineEvent::BargeIn { .. })).collect();
        assert_eq!(barges.len(), 1, "exactly one barge-in: {barges:?}");
        let (seen_at, e) = barges[0];
        let EngineEvent::BargeIn { onset_ms: detected_onset, .. } = e else { unreachable!() };
        assert!(*seen_at >= onset_ms, "no barge-in on Blade's own voice (at {seen_at} ms)");
        let latency = seen_at - onset_ms;
        assert!(latency <= 300, "barge-in after {latency} ms with {chunk_ms} ms polling");
        assert!(detected_onset.abs_diff(onset_ms) <= 40, "onset {detected_onset}");
        // The interrupting words become the next turn, from their onset.
        let turn = evs.iter().find_map(|(_, e)| match e {
            EngineEvent::Turn { start_ms, end_ms, samples } => Some((*start_ms, *end_ms, samples.len())),
            _ => None,
        });
        let (start, end, n) = turn.expect("the interruption is a turn");
        assert!(start.abs_diff(onset_ms - 200) <= 60 && end >= 3400, "{start}..{end} (200 ms pre-roll)");
        assert!(n > 20_000);
        eprintln!("barge-in latency with {chunk_ms} ms polling: {latency} ms");
    }
}

#[test]
fn barge_in_logic_is_pure_and_only_fires_while_blade_speaks() {
    let mut b = BargeIn::new(BargeInConfig::default(), 20);
    // Quiet then loud frames, Blade silent: never fires.
    assert!((0..100).all(|i| b.push(if i > 50 { 0.2 } else { 0.001 }, 0.01, false).is_none()));
    // Blade speaking, a single loud frame (a click): no.
    let mut b = BargeIn::new(BargeInConfig::default(), 20);
    assert!(b.push(0.5, 0.01, true).is_none());
    assert!(b.push(0.001, 0.01, true).is_none());
    // Sustained speech from frame 10: fires after 120 ms, reporting frame 10.
    let mut fired = None;
    for i in 0..40u64 {
        if let Some(on) = b.push(if i >= 10 { 0.1 } else { 0.001 }, 0.01, true) {
            fired = Some((i, on));
            break;
        }
    }
    let (frame, onset) = fired.unwrap();
    assert_eq!(onset, (10 + 2) * 20, "onset of the run");
    assert!((frame + 1) * 20 - onset <= 300);
}

#[test]
fn no_turns_are_taken_from_blades_own_voice() {
    let s = cat(&[noise(1000, 0.002, 1), speech(2000, 0.012, 2), noise(1500, 0.002, 3)]);
    let mut eng = Engine::new(ConversationConfig::default(), RATE);
    let evs = run_chunks(&mut eng, &s, 20, |t| (1000..3000).contains(&t));
    assert!(!evs.iter().any(|(_, e)| matches!(e, EngineEvent::Turn { .. } | EngineEvent::BargeIn { .. })), "{evs:?}");
}

#[test]
fn engine_ends_after_the_idle_timeout() {
    let cfg = ConversationConfig { idle_ms: 1500, ..Default::default() };
    let mut eng = Engine::new(cfg, RATE);
    let evs = eng.push(&noise(3000, 0.002, 1));
    assert!(evs.contains(&EngineEvent::IdleTimeout));
    assert!(eng.push(&speech(500, 0.3, 2)).is_empty(), "nothing after the end");
}

struct FakeStt(std::sync::Mutex<Vec<u64>>);
impl Stt for FakeStt {
    fn info(&self) -> BackendInfo {
        BackendInfo { kind: crate::tts::BackendKind::WhisperCpp, available: true, program: None, detail: "fake".into() }
    }
    fn transcribe(&self, wav: &Path) -> Result<String> {
        let w = Wav::parse(&std::fs::read(wav)?)?;
        assert_eq!(w.sample_rate, crate::stt::CAPTURE_RATE);
        let mut g = self.0.lock().unwrap();
        g.push(w.duration_ms());
        Ok(format!("turn {}", g.len()))
    }
}

#[test]
fn session_transcribes_each_turn_and_reports_the_end() {
    let d = tempfile::tempdir().unwrap();
    let s = cat(&[noise(600, 0.002, 1), speech(1000, 0.3, 2), noise(1200, 0.002, 3), speech(700, 0.3, 4), noise(1000, 0.002, 5)]);
    let stt = Arc::new(FakeStt(Default::default()));
    let events = Arc::new(Mutex::new(Vec::new()));
    let ev2 = events.clone();
    let sess = Session::run(1, Box::new(MemorySource::new(s, RATE, 800)), stt.clone(), d.path(), ConversationConfig::default(), Duration::from_millis(1), Arc::new(move |e| ev2.lock().unwrap().push(e)));
    sess.join();
    let evs = events.lock().unwrap().clone();
    let texts: Vec<_> = evs.iter().filter_map(|e| if let SessionEvent::Transcript { text, .. } = e { Some(text.clone()) } else { None }).collect();
    assert_eq!(texts, ["turn 1", "turn 2"]);
    assert!(matches!(evs.last(), Some(SessionEvent::Ended { .. })));
    assert!(evs.iter().any(|e| matches!(e, SessionEvent::Level { .. })));
    // Turn files are deleted after transcription.
    assert_eq!(std::fs::read_dir(d.path()).unwrap().count(), 0);
}

#[test]
fn conversation_mic_needs_a_fresh_start_token() {
    let d = tempfile::tempdir().unwrap();
    let mut t = ConversationToken::started(3);
    t.backdate(Duration::from_secs(5));
    let r = ConvRecorder::start_with(t, Recorder::PwRecord, Path::new("/bin/false"), &d.path().join("c.wav"));
    assert!(matches!(r, Err(VoiceError::PushToTalkRequired)));
}

#[test]
fn file_tail_follows_a_growing_streaming_wav() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("live.wav");
    // Streaming header: unknown sizes, as pw-record writes.
    let mut w = Wav::from_pcm16_mono(16_000, &[]).to_bytes();
    w[4..8].copy_from_slice(&0xffff_ffffu32.to_le_bytes());
    w[40..44].copy_from_slice(&0xffff_ffffu32.to_le_bytes());
    std::fs::write(&p, &w).unwrap();
    let alive = Arc::new(AtomicBool::new(true));
    let mut t = FileTail::new(&p, 16_000, alive.clone());
    let mut out = Vec::new();
    assert!(t.read(&mut out).unwrap());
    assert!(out.is_empty());
    let pcm: Vec<u8> = [1000i16, -1000, 2000].iter().flat_map(|s| s.to_le_bytes()).collect();
    use std::io::Write;
    std::fs::OpenOptions::new().append(true).open(&p).unwrap().write_all(&pcm).unwrap();
    t.read(&mut out).unwrap();
    assert_eq!(out.len(), 3);
    assert!((out[2] - 2000.0 / 32768.0).abs() < 1e-6);
    alive.store(false, Ordering::SeqCst);
    assert!(!t.read(&mut Vec::new()).unwrap());
    assert_eq!(wav_data_offset(b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0................LIST\x04\0\0\0abcddata\0\0\0\0"), Some(56));
}

#[test]
fn the_mic_closes_when_a_session_ends_by_itself() {
    // Idle timeout ends the loop; the end hook (which stops the recorder)
    // must run without anyone calling stop().
    let d = tempfile::tempdir().unwrap();
    let closed = Arc::new(AtomicBool::new(false));
    let c2 = closed.clone();
    let cfg = ConversationConfig { idle_ms: 500, ..Default::default() };
    let src = MemorySource::new(noise(5000, 0.002, 1), RATE, 1600);
    let reasons = Arc::new(Mutex::new(Vec::new()));
    let r2 = reasons.clone();
    let s = Session::spawn(2, Box::new(src), Arc::new(FakeStt(Default::default())), d.path(), cfg, Duration::from_millis(1), Arc::new(move |e| {
        if let SessionEvent::Ended { reason } = e {
            r2.lock().unwrap().push(reason);
        }
    }), Some(Box::new(move || c2.store(true, Ordering::SeqCst))));
    s.join();
    assert!(closed.load(Ordering::SeqCst));
    assert_eq!(*reasons.lock().unwrap(), ["idle"]);
}
