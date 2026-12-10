use std::path::Path;
use std::time::Duration;

use crate::download::*;
use crate::sanitize::{sanitize, SanitizeOptions};
use crate::stt::*;
use crate::tts::*;
use crate::*;

const GTK_PIPER_HELP: &str = include_str!("../tests/fixtures/gtk_piper_help.txt");
const PIPER_TTS_HELP: &str = include_str!("../tests/fixtures/piper_tts_help.txt");

fn say(s: &str) -> String {
    sanitize(s, &SanitizeOptions::default()).text
}

// ───────────── detection ─────────────

#[test]
fn piper_detection_rejects_the_gtk_mouse_tool() {
    assert!(!is_piper_tts_help(GTK_PIPER_HELP));
    assert!(is_piper_tts_help(PIPER_TTS_HELP));
    assert!(!is_piper_tts_help(""));
    assert!(!is_piper_tts_help("usage: piper --model"), "needs a TTS-specific flag too");
}

#[test]
fn espeak_version_and_voice_parsing() {
    assert!(is_espeak_version("eSpeak NG text-to-speech: 1.52.0  Data at: /usr/share/espeak-ng-data"));
    assert!(!is_espeak_version("espeak 1.48"));
    let v = parse_espeak_voices(
        "Pty Language       Age/Gender VoiceName          File                 Other Languages\n 2  en-gb           --/M      English_(Great_Britain) gmw/en               (en 2)\n 2  en-us           --/M      English_(America)  gmw/en-US            (en 3)\n",
    );
    assert_eq!(v.len(), 2);
    assert_eq!(v[1].id, "en-us");
    assert_eq!(v[1].name, "English (America)");
}

#[test]
fn piper_voices_listed_only_with_their_config() {
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join("en_US-lessac-medium.onnx"), b"x").unwrap();
    std::fs::write(d.path().join("en_US-lessac-medium.onnx.json"), b"{}").unwrap();
    std::fs::write(d.path().join("orphan.onnx"), b"x").unwrap();
    let v = list_piper_voices(d.path());
    assert_eq!(v.len(), 1);
    assert_eq!(v[0].id, "en_US-lessac-medium");
    assert_eq!(v[0].language, "en_US");
}

// ───────────── argv ─────────────

#[test]
fn espeak_argv_is_fixed_and_clamped() {
    assert_eq!(EspeakNg::argv(None, 1.0, 1.0), ["--stdout", "--stdin", "-v", "en-us", "-s", "175", "-p", "50"]);
    assert_eq!(EspeakNg::argv(Some("en-gb"), 10.0, 0.0), ["--stdout", "--stdin", "-v", "en-gb", "-s", "450", "-p", "0"]);
    // An option-looking or odd voice id falls back to the default.
    assert_eq!(EspeakNg::argv(Some("--version"), 1.0, 1.0)[3], "en-us");
    assert_eq!(EspeakNg::argv(Some("en us; rm"), 1.0, 1.0)[3], "en-us");
}

#[test]
fn piper_argv() {
    let a = Piper::argv(Path::new("/v/x.onnx"), 2.0);
    assert_eq!(a, ["-q", "-m", "/v/x.onnx", "-f", "-", "--length_scale", "0.50"]);
    assert_eq!(Piper::argv(Path::new("/v/x.onnx"), 1.0)[6], "1.00");
}

#[test]
fn recorder_and_whisper_argv() {
    let out = Path::new("/tmp/x.wav");
    assert_eq!(
        Recorder::PwRecord.argv(out, Duration::from_secs(30)),
        ["--format", "s16", "--rate", "16000", "--channels", "1", "--media-role", "Communication", "/tmp/x.wav"]
    );
    let a = Recorder::Arecord.argv(out, Duration::from_secs(30));
    assert!(a.windows(2).any(|w| w == ["-d", "30"]));
    let w = WhisperCpp::argv(Path::new("/m.bin"), out, 64);
    assert_eq!(w, ["-m", "/m.bin", "-f", "/tmp/x.wav", "-l", "en", "-t", "8", "-nt", "-np"]);
}

// ───────────── sanitising ─────────────

#[test]
fn sanitising_table() {
    let cases: &[(&str, &str)] = &[
        ("Build passed", "Build passed"),
        ("Rail is at 3.3V and 5V", "Rail is at 3.3 volts and 5 volts"),
        ("Use a 10kΩ pull-up", "Use a 10 k ohm pull-up"),
        ("Use a 10k ohm pull-up", "Use a 10 k ohm pull-up"),
        ("I read 10k lines", "I read 10k lines"),
        ("1V drop", "1 volt drop"),
        ("Draws 20mA at 3V3", "Draws 20 milliamps at 3.3 volts"),
        ("Clock 16MHz, 100 nF cap, 25°C", "Clock 16 megahertz, 100 nanofarads cap, 25 degrees Celsius"),
        ("took 250 ms", "took 250 milliseconds"),
        ("5 A grade", "5 A grade"),
        ("a 5Vin pin", "a 5Vin pin"),
        ("Error at src/lib/foo.rs:42:7", "Error at foo.rs line 42"),
        ("See crates/mn-voice/src/lib.rs for more", "See lib.rs for more"),
        ("and/or", "and/or"),
        ("Fix:\n```rust\nfn main() {}\n```\nDone", "Fix: code block omitted. Done"),
        ("Run `cargo test` now", "Run cargo test now"),
        ("**Bold** and _em_ text", "Bold and em text"),
        ("# Heading\n- item one\n- item two", "Heading. item one. item two"),
        ("See [the docs](https://x.y/z) or https://example.com/page", "See the docs or a link"),
        ("bell\u{7}char\u{200B}s", "bellchars"),
        ("<b>hi</b> there", "hi there"),
        ("a -> b", "a to b"),
    ];
    for (input, want) in cases {
        assert_eq!(&say(input), want, "input: {input:?}");
    }
}

#[test]
fn long_inline_code_and_unclosed_fence() {
    assert_eq!(say("Set `let x = some_really_long_expression(with, many, args)` here"), "Set code omitted here");
    assert_eq!(say("Look:\n```\nunterminated"), "Look: code block omitted.");
    assert_eq!(say("```a```\n```b```"), "code block omitted.");
}

#[test]
fn truncates_at_a_sentence() {
    let long = "This is one sentence. ".repeat(100);
    let s = sanitize(&long, &SanitizeOptions { max_chars: 100 });
    assert!(s.truncated);
    assert!(s.text.ends_with("sentence. And more."), "{}", s.text);
    assert!(s.text.chars().count() <= 100 + " And more.".len());
    let huge = "x".repeat(100_000);
    assert!(sanitize(&huge, &SanitizeOptions::default()).text.len() < 700);
}

#[test]
fn plan_clamps_and_keys() {
    let a = speak_plan("Build passed", BackendKind::EspeakNg, &SpeakOptions::default()).unwrap();
    let b = speak_plan("Build passed", BackendKind::EspeakNg, &SpeakOptions { rate: 9.0, ..Default::default() }).unwrap();
    let c = speak_plan("Build  passed", BackendKind::EspeakNg, &SpeakOptions::default()).unwrap();
    assert_eq!(b.rate, 2.0);
    assert_ne!(a.cache_key, b.cache_key);
    assert_eq!(a.cache_key, c.cache_key, "same spoken text, same key");
    assert_eq!(a.cache_key.len(), 64);
    assert!(speak_plan("```x```", BackendKind::Noop, &SpeakOptions::default()).is_ok());
    assert!(matches!(speak_plan("  \n ", BackendKind::Noop, &SpeakOptions::default()), Err(VoiceError::Empty)));
    let nan = speak_plan("x", BackendKind::Noop, &SpeakOptions { pitch: f32::NAN, ..Default::default() }).unwrap();
    assert_eq!(nan.pitch, 1.0);
}

// ───────────── WAV + envelope ─────────────

fn tone(rate: u32, ms: u32, amp: f32) -> Vec<i16> {
    (0..rate * ms / 1000).map(|i| ((i as f32 * 440.0 * std::f32::consts::TAU / rate as f32).sin() * amp * 32767.0) as i16).collect()
}

#[test]
fn envelope_on_generated_wav() {
    let mut s = tone(16_000, 100, 0.5);
    s.extend(vec![0i16; 1_600]); // 100 ms silence
    let w = Wav::from_pcm16_mono(16_000, &s);
    let bytes = w.to_bytes();
    let back = Wav::parse(&bytes).unwrap();
    assert_eq!(back, w);
    assert_eq!(back.duration_ms(), 200);
    let env = envelope(&back, 20);
    assert_eq!(env.len(), 10);
    // Sine RMS = amp / sqrt(2).
    for e in &env[..5] {
        assert!((e - 0.354).abs() < 0.01, "{e}");
    }
    assert!(env[5..].iter().all(|&e| e == 0.0));
}

#[test]
fn parses_streaming_headers_and_rejects_junk() {
    let w = Wav::from_pcm16_mono(22_050, &tone(22_050, 50, 0.2));
    let mut bytes = w.to_bytes();
    // espeak-ng --stdout writes 0x7ffff000 sizes.
    bytes[4..8].copy_from_slice(&0x7fff_f024u32.to_le_bytes());
    bytes[40..44].copy_from_slice(&0x7fff_f000u32.to_le_bytes());
    bytes.push(0x11); // odd trailing byte
    let p = Wav::parse(&bytes).unwrap();
    assert_eq!(p.data.len(), w.data.len());
    let fixed = p.to_bytes();
    assert_eq!(u32::from_le_bytes(fixed[40..44].try_into().unwrap()) as usize, w.data.len());
    assert!(Wav::parse(b"not a wav at all").is_err());
    assert!(Wav::parse(&bytes[..30]).is_err());
}

#[test]
fn base64_matches_rfc4648() {
    assert_eq!(base64(b""), "");
    assert_eq!(base64(b"f"), "Zg==");
    assert_eq!(base64(b"fo"), "Zm8=");
    assert_eq!(base64(b"foobar"), "Zm9vYmFy");
}

// ───────────── phrase cache ─────────────

#[test]
fn phrase_cache_hits_and_evicts_lru() {
    let d = tempfile::tempdir().unwrap();
    let c = PhraseCache::new(d.path(), 2_500).unwrap();
    let k = |n: u8| format!("{:064x}", n);
    c.put(&k(1), &[1; 1000]).unwrap();
    std::thread::sleep(Duration::from_millis(20));
    c.put(&k(2), &[2; 1000]).unwrap();
    std::thread::sleep(Duration::from_millis(20));
    assert_eq!(c.get(&k(1)).unwrap()[0], 1); // touch 1: now 2 is oldest
    std::thread::sleep(Duration::from_millis(20));
    c.put(&k(3), &[3; 1000]).unwrap();
    assert!(c.get(&k(2)).is_none(), "least recently used evicted");
    assert!(c.get(&k(1)).is_some() && c.get(&k(3)).is_some());
    assert!(c.total_bytes() <= 2_500);
    // Bad keys are ignored, oversized entries skipped.
    assert!(c.get("../../etc/passwd").is_none());
    c.put("../evil", &[0; 10]).unwrap();
    c.put(&k(4), &[0; 5000]).unwrap();
    assert!(c.get(&k(4)).is_none());
    c.clear().unwrap();
    assert_eq!(c.total_bytes(), 0);
}

#[test]
fn synth_goes_through_the_cache() {
    let d = tempfile::tempdir().unwrap();
    let c = PhraseCache::new(d.path(), 1 << 20).unwrap();
    let first = speak("Build passed", &Noop, &SpeakOptions::default(), Some(&c)).unwrap();
    assert!(!first.cached);
    let second = speak("Build passed", &Noop, &SpeakOptions::default(), Some(&c)).unwrap();
    assert!(second.cached);
    assert_eq!(first.wav, second.wav);
    assert_eq!(second.duration_ms, 100);
    assert_eq!(second.envelope.len(), 5);
    let json = serde_json::to_value(&second).unwrap();
    assert!(json.get("wav").is_none(), "WAV bytes travel separately");
    assert!(second.wav_base64().starts_with("UklGR")); // "RIFF"
}

// ───────────── download plans ─────────────

#[test]
fn piper_plan_shows_sizes_and_paths() {
    let app = Path::new("/data/mn");
    assert!(piper_plan(app, "macos", "aarch64").is_none());
    let p = piper_plan(app, "linux", "x86_64").unwrap();
    assert_eq!(p.items.len(), 3);
    assert_eq!(p.total_bytes, PIPER_LINUX_X86_64_SIZE + LESSAC_MEDIUM.onnx_size + LESSAC_MEDIUM.json_size);
    assert_eq!(p.total_human, "89.7 MB");
    assert_eq!(p.items[0].install, Install::ExtractTarGz { into: "/data/mn/voice".into() });
    assert_eq!(p.items[1].install, Install::File { to: "/data/mn/voice/voices/en_US-lessac-medium.onnx".into() });
    assert!(p.items.iter().all(|a| a.url.starts_with("https://")));
    assert_eq!(piper_bin(app), Path::new("/data/mn/voice/piper/piper"));
}

const HF_TREE: &str = r#"[{"type":"directory","oid":"0f60","size":0,"path":"en/en_US/lessac/medium/samples"},{"type":"file","oid":"96c54a44122cdf5bc67d5d2cb24e2979dec53f93","size":63201294,"lfs":{"oid":"5efe09e69902187827af646e1a6e9d269dee769f9877d17b16b1b46eeaaf019f","size":63201294,"pointerSize":133},"path":"en/en_US/lessac/medium/en_US-lessac-medium.onnx"},{"type":"file","oid":"c67cea2c9a7a6501d89f7b2cdff411bc49e54a28","size":4885,"path":"en/en_US/lessac/medium/en_US-lessac-medium.onnx.json"}]"#;

#[test]
fn hf_metadata_plan_and_cross_check() {
    let app = Path::new("/a");
    let p = piper_voice_plan_from_hf(app, "en/en_US/lessac/medium", HF_TREE).unwrap();
    assert_eq!(p.items[0].digest, Digest::Sha256(LESSAC_MEDIUM.onnx_sha256.into()));
    assert_eq!(p.items[1].digest, Digest::GitBlobSha1("c67cea2c9a7a6501d89f7b2cdff411bc49e54a28".into()));
    let pinned = piper_plan(app, "linux", "x86_64").unwrap();
    cross_check_hf(&pinned, HF_TREE).unwrap();
    let tampered = HF_TREE.replace("5efe09e6", "deadbeef");
    assert!(matches!(cross_check_hf(&pinned, &tampered), Err(VoiceError::Verify { .. })));
    assert!(piper_voice_plan_from_hf(app, "x", "not json").is_err());
}

#[test]
fn verification_checks_size_and_digest() {
    let data = b"hello voice";
    let good = Artifact {
        name: "f".into(),
        url: "https://x/f".into(),
        size: data.len() as u64,
        digest: Digest::Sha256(digest_of(data, &Digest::Sha256(String::new()))),
        install: Install::File { to: "/nonexistent/f".into() },
    };
    verify_bytes(&good, data).unwrap();
    assert!(verify_bytes(&good, b"hello voicE").is_err());
    assert!(verify_bytes(&good, b"short").is_err());
    // Git blob id of the empty blob is well known.
    assert_eq!(digest_of(b"", &Digest::GitBlobSha1(String::new())), "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391");

    let d = tempfile::tempdir().unwrap();
    let f = d.path().join("dl");
    std::fs::write(&f, data).unwrap();
    verify_file(&good, &f).unwrap();
    let blob = Artifact { digest: Digest::GitBlobSha1(digest_of(data, &Digest::GitBlobSha1(String::new()))), ..good.clone() };
    verify_file(&blob, &f).unwrap();
    // A failed install removes the download and does not install.
    let to = d.path().join("out/f");
    let bad = Artifact { digest: Digest::Sha256("0".repeat(64)), install: Install::File { to: to.clone() }, ..good.clone() };
    assert!(install(&bad, &f).is_err());
    assert!(!f.exists() && !to.exists());
    std::fs::write(&f, data).unwrap();
    install(&Artifact { install: Install::File { to: to.clone() }, ..good }, &f).unwrap();
    assert_eq!(std::fs::read(&to).unwrap(), data);
}

#[test]
fn whisper_plan_and_build_steps() {
    let app = Path::new("/a");
    let p = whisper_plan(app, WhisperModel::TinyEnQ5);
    assert_eq!(p.total_human, "32.2 MB");
    assert_eq!(p.items[0].install, Install::File { to: "/a/voice/whisper/ggml-tiny.en-q5_1.bin".into() });
    let steps = whisper_build_steps(app, Path::new("/w"));
    assert_eq!(steps[0][0], "git");
    assert_eq!(steps.last().unwrap().last().unwrap(), "/a/voice/whisper/whisper-cli");
    assert_eq!(clean_transcript("[BLANK_AUDIO]\n hello there \n(wind)\nworld\n"), "hello there world");
}

// ───────────── push-to-talk ─────────────

#[test]
fn capture_requires_a_fresh_press_token() {
    // Stale token: refused before any program is started. `false` stands in
    // for the recorder so even a bug here could not open the mic.
    let d = tempfile::tempdir().unwrap();
    let mut t = PushToTalk::pressed(7);
    t.backdate(Duration::from_secs(5));
    let r = Capture::start_with(t, Recorder::PwRecord, Path::new("/bin/false"), &d.path().join("x.wav"), Duration::from_secs(1));
    assert!(matches!(r, Err(VoiceError::PushToTalkRequired)));
}

#[test]
fn capture_stops_and_fixes_the_header() {
    // A fake recorder (writes a streaming-header WAV and waits) proves
    // start/level/stop without touching a microphone.
    let d = tempfile::tempdir().unwrap();
    let out = d.path().join("ptt.wav");
    let w = Wav::from_pcm16_mono(16_000, &tone(16_000, 200, 0.5));
    let mut bytes = w.to_bytes();
    bytes[40..44].copy_from_slice(&0xffff_ffffu32.to_le_bytes());
    std::fs::write(&out, &bytes).unwrap();
    let script = d.path().join("fake-rec");
    std::fs::write(&script, "#!/bin/sh\ntrap 'exit 0' INT\nwhile :; do sleep 0.05; done\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let cap = Capture::start_with(PushToTalk::pressed(1), Recorder::PwRecord, &script, &out, Duration::from_secs(5)).unwrap();
    assert!(cap.is_recording());
    assert!((cap.level() - 0.354).abs() < 0.02, "{}", cap.level());
    let wav = cap.stop().unwrap();
    let p = Wav::parse(&wav).unwrap();
    assert_eq!(p.duration_ms(), 200);
    assert_eq!(u32::from_le_bytes(wav[40..44].try_into().unwrap()) as usize, p.data.len());
}

#[test]
fn capture_watchdog_enforces_max_duration() {
    let d = tempfile::tempdir().unwrap();
    let script = d.path().join("fake-rec");
    std::fs::write(&script, "#!/bin/sh\ntrap 'exit 0' INT\nwhile :; do sleep 0.05; done\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let cap = Capture::start_with(PushToTalk::pressed(2), Recorder::PwRecord, &script, &d.path().join("x.wav"), Duration::from_millis(150)).unwrap();
    std::thread::sleep(Duration::from_millis(600));
    assert!(!cap.is_recording(), "stopped at max duration");
}

// ───────────── espeak-ng integration (skips when absent) ─────────────

#[test]
fn espeak_synthesises_build_passed() {
    let Some(e) = EspeakNg::detect() else {
        eprintln!("espeak-ng not installed; skipping");
        return;
    };
    let u = speak("Build passed", &e, &SpeakOptions::default(), None).unwrap();
    assert_eq!(&u.wav[0..4], b"RIFF");
    assert_eq!(&u.wav[8..12], b"WAVE");
    assert!(u.duration_ms > 200, "{} ms", u.duration_ms);
    assert!(u.envelope.iter().any(|&x| x > 0.02));
    assert_eq!(u.envelope.len() as u64, u.duration_ms.div_ceil(20).max(1));
    assert!(!e.voices().is_empty());
}

#[test]
fn backend_detection_runs() {
    let d = tempfile::tempdir().unwrap();
    let b = detect_backends(d.path());
    assert_eq!(b.len(), 3);
    assert_eq!(b[2].kind, BackendKind::Noop);
    // Whatever `piper` is on this machine, an empty app-data dir has no voices.
    assert!(!b[0].available);
    let s = stt_status(d.path());
    assert!(!s.whisper.available || s.ready == s.recorder.is_some());
}

// ───────────── Piper end to end (opt-in) ─────────────

/// Set MN_VOICE_DL_DIR to a folder holding the three files of the Piper
/// plan (as downloaded) to check verify + install + synth for real.
#[test]
fn piper_plan_installs_and_speaks() {
    let Some(dl) = std::env::var_os("MN_VOICE_DL_DIR") else {
        eprintln!("MN_VOICE_DL_DIR not set; skipping");
        return;
    };
    let app = tempfile::tempdir().unwrap();
    let plan = piper_plan(app.path(), "linux", "x86_64").unwrap();
    for a in &plan.items {
        let tmp = app.path().join(format!("{}.part", a.name));
        std::fs::copy(Path::new(&dl).join(&a.name), &tmp).unwrap();
        install(a, &tmp).unwrap();
    }
    let p = Piper::detect(app.path()).expect("installed piper detected");
    assert_eq!(p.voices()[0].id, "en_US-lessac-medium");
    let u = speak("Build passed. Rail at 3.3V.", &p, &SpeakOptions::default(), None).unwrap();
    assert_eq!(&u.wav[0..4], b"RIFF");
    assert!(u.duration_ms > 500);
    assert!(detect_backends(app.path())[0].available);
}

// ───────────── spoken replies in a conversation (M1) ─────────────

#[test]
fn code_paths_and_operators_read_as_words() {
    let cases: &[(&str, &str)] = &[
        ("Rename `ledPin` to `LED_PIN`", "Rename led Pin to LED PIN"),
        ("It is called from `setup()`", "It is called from setup"),
        ("Call `Serial.begin(9600)` first", "Call Serial dot begin(9600) first"),
        ("Use `std::thread::sleep`", "Use std thread sleep"),
        ("Edit `main.cpp` now", "Edit main.cpp now"),
        ("The bug is on L42", "The bug is on line 42"),
        ("See lines 40-45", "See lines 40 to 45"),
        ("if count == 0 && ready", "if count equals 0 and ready"),
        ("x != y || z >= 3", "x is not y or z at least 3"),
        ("Error at src/main.cpp:12:3: `digitalWrite` not declared", "Error at main.cpp line 12: digital Write not declared"),
        ("Set the pin to 3.3V via `analogWrite()`", "Set the pin to 3.3 volts via analog Write"),
    ];
    for (input, want) in cases {
        assert_eq!(&say(input), want, "input: {input:?}");
    }
}

#[test]
fn spoken_reply_is_short_and_points_to_the_chat() {
    use crate::sanitize::{spoken_reply, CODE_IN_CHAT, SEE_CHAT, SPOKEN_REPLY_MAX};
    let short = spoken_reply("It blinks the LED on pin 13 every 500 ms.", SPOKEN_REPLY_MAX);
    assert_eq!(short.spoken, "It blinks the LED on pin 13 every 500 milliseconds.");
    assert!(!short.cut);
    let long = "The loop reads the button. ".repeat(3) + "Then it debounces for 50 ms. " + &"More detail follows here. ".repeat(20);
    let r = spoken_reply(&long, SPOKEN_REPLY_MAX);
    assert!(r.cut && r.spoken.ends_with(SEE_CHAT), "{}", r.spoken);
    assert!(r.spoken.chars().count() <= SPOKEN_REPLY_MAX + SEE_CHAT.len() + 2);
    assert!(r.spoken.starts_with("The loop reads the button."));
    let code = spoken_reply("Here:\n```cpp\nint ledPin = 13;\n```", SPOKEN_REPLY_MAX);
    assert_eq!(code.spoken, format!("Here. {SEE_CHAT}"));
    assert_eq!(spoken_reply("```cpp\nint x;\n```", 240).spoken, CODE_IN_CHAT);
    // One very long sentence is still cut, never read for minutes.
    let one = format!("{} end.", "word ".repeat(200));
    assert!(spoken_reply(&one, 120).spoken.chars().count() < 200);
}

// ───────────── whisper models and the offline STT round trip ─────────────

#[test]
fn whisper_models_selection_and_bench_store() {
    let d = tempfile::tempdir().unwrap();
    let app = d.path();
    let m = crate::whisper::models(app);
    assert_eq!(m.len(), 4);
    assert!(m.iter().all(|x| !x.installed && x.bench.is_none() && !x.selected));
    assert!(crate::whisper::select(app, "ggml-tiny.en.bin").is_err(), "not installed yet");
    assert!(crate::whisper::select(app, "../x.bin").is_err());
    let dir = whisper_dir(app);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("ggml-tiny.en.bin"), b"x").unwrap();
    std::fs::write(dir.join("ggml-base.en.bin"), b"xx").unwrap();
    assert_eq!(WhisperCpp::detect(app).model.unwrap().file_name().unwrap(), "ggml-tiny.en.bin", "smallest by default");
    crate::whisper::select(app, "ggml-base.en.bin").unwrap();
    assert_eq!(WhisperCpp::detect(app).model.unwrap().file_name().unwrap(), "ggml-base.en.bin", "the selection wins");
    let b = crate::whisper::Bench { audio_ms: 3000, wall_ms: 500, speed_x: 6.0, at_unix: 1, threads: 8 };
    crate::whisper::save_bench(app, "ggml-base.en.bin", &b).unwrap();
    let m = crate::whisper::models(app);
    let base = m.iter().find(|x| x.file == "ggml-base.en.bin").unwrap();
    assert!(base.installed && base.selected && base.bench.as_ref() == Some(&b));
    assert_eq!(crate::whisper::model_of_kind("whisper_base_en"), Some(WhisperModel::BaseEn));
    assert!(!crate::whisper::works(&dir.join("ggml-base.en.bin")), "a non-binary is not whisper-cli");
}

#[test]
fn an_empty_build_output_is_never_installed() {
    let d = tempfile::tempdir().unwrap();
    let work = d.path().join("work");
    std::fs::create_dir_all(work.join("whisper.cpp/.git")).unwrap();
    std::fs::create_dir_all(work.join("whisper.cpp/build/bin")).unwrap();
    std::fs::write(work.join("whisper.cpp/build/bin/whisper-cli"), b"").unwrap();
    // `cmake` steps would run here; skip the test where cmake is absent.
    if crate::proc::which("cmake").is_none() {
        eprintln!("cmake not installed; skipping");
        return;
    }
    let r = crate::whisper::run_build(d.path(), &work, &mut |_| {});
    assert!(r.is_err());
    assert!(!whisper_dir(d.path()).join("whisper-cli").exists());
}

/// Where the round-trip tests look for whisper: `MN_APP_DATA`, else the
/// app's data folder on Linux, else `whisper-cli` on PATH.
fn whisper_for_tests() -> Option<WhisperCpp> {
    let app = std::env::var_os("MN_APP_DATA").map(std::path::PathBuf::from).or_else(|| std::env::var_os("HOME").map(|h| Path::new(&h).join(".local/share/dev.makersnotebook.app")))?;
    let w = WhisperCpp::detect(&app);
    (w.program.is_some() && w.model.is_some()).then_some(w)
}

fn espeak_16k(text: &str) -> Option<Vec<f32>> {
    let e = EspeakNg::detect()?;
    // en-gb: whisper hears espeak's en-us "forty" as "4D".
    let wav = Wav::parse(&e.synth(text, Some("en-gb"), 1.0, 1.0).ok()?).ok()?;
    Some(crate::vad::resample(&wav.mono(), wav.sample_rate, stt::CAPTURE_RATE))
}

fn write_16k(path: &Path, s: &[f32]) {
    std::fs::write(path, Wav::from_pcm16_mono(stt::CAPTURE_RATE, &crate::vad::to_pcm16(s)).to_bytes()).unwrap();
}

#[test]
fn stt_round_trip_espeak_to_whisper() {
    let Some(w) = whisper_for_tests() else {
        eprintln!("SKIP stt_round_trip: whisper-cli or a ggml model is not installed (set MN_APP_DATA or install from the voice panel)");
        return;
    };
    let d = tempfile::tempdir().unwrap();
    // espeak says "build" and "error" badly (heard as "wheel", "arrow"), so
    // the fixed sentences use words its robotic voice gets across.
    for sentence in ["Open the main file and go to line forty.", "Open the circuit and check the resistor values."] {
        let Some(s) = espeak_16k(sentence) else {
            eprintln!("SKIP stt_round_trip: espeak-ng is not installed");
            return;
        };
        let p = d.path().join("s.wav");
        write_16k(&p, &s);
        let heard = w.transcribe(&p).unwrap();
        let wer = crate::intents::word_error_rate(sentence, &heard);
        eprintln!("said {sentence:?}, heard {heard:?}, WER {wer:.2}");
        assert!(wer <= 0.25, "said {sentence:?}, heard {heard:?} (WER {wer})");
    }
}

#[test]
fn conversation_turns_from_espeak_are_split_and_transcribed() {
    let Some(w) = whisper_for_tests() else {
        eprintln!("SKIP conversation round trip: whisper is not installed");
        return;
    };
    let (Some(a), Some(b)) = (espeak_16k("Go to line forty."), espeak_16k("Open the circuit.")) else {
        eprintln!("SKIP conversation round trip: espeak-ng is not installed");
        return;
    };
    let quiet = |ms: usize| vec![0.0005f32; 16 * ms];
    let audio = [quiet(800), a, quiet(1500), b, quiet(1500)].concat();
    let d = tempfile::tempdir().unwrap();
    let got = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let g2 = got.clone();
    let src = crate::conversation::MemorySource::new(audio, stt::CAPTURE_RATE, 320);
    let sess = crate::conversation::Session::run(9, Box::new(src), std::sync::Arc::new(w), d.path(), Default::default(), Duration::from_millis(1), std::sync::Arc::new(move |e| {
        if let crate::conversation::SessionEvent::Transcript { text, .. } = e {
            g2.lock().unwrap().push(text);
        }
    }));
    sess.join();
    let texts = got.lock().unwrap().clone();
    eprintln!("turns heard: {texts:?}");
    assert_eq!(texts.len(), 2, "{texts:?}");
    assert_eq!(crate::intents::match_intent(&texts[0]), Some(crate::intents::VoiceIntent::GoToLine { line: 40 }));
    assert_eq!(crate::intents::match_intent(&texts[1]), Some(crate::intents::VoiceIntent::Open { open: crate::intents::OpenTarget::Circuit }));
}
