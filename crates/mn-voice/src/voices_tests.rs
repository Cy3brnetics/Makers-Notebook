//! Tests for the Piper catalogue, the Kitten (sherpa-onnx) backend and the
//! cloud voice stub. Network and real-synth tests are opt-in by env var.

use std::path::Path;

use crate::catalog::*;
use crate::cloud::*;
use crate::download::*;
use crate::sherpa::*;
use crate::tts::*;
use crate::*;

const CATALOG: &str = r#"{
 "en_GB-alan-low": {"key":"en_GB-alan-low","name":"alan","language":{"code":"en_GB","family":"en","region":"GB","name_native":"English","name_english":"English","country_english":"Great Britain"},"quality":"low","num_speakers":1,"speaker_id_map":{},
   "files":{"en/en_GB/alan/low/en_GB-alan-low.onnx":{"size_bytes":63104526,"md5_digest":"x"},"en/en_GB/alan/low/en_GB-alan-low.onnx.json":{"size_bytes":4170,"md5_digest":"y"},"en/en_GB/alan/low/MODEL_CARD":{"size_bytes":10,"md5_digest":"z"}},"aliases":[]},
 "de_DE-eva_k-x_low": {"key":"de_DE-eva_k-x_low","name":"eva_k","language":{"code":"de_DE","family":"de","region":"DE","name_native":"Deutsch","name_english":"German","country_english":"Germany"},"quality":"x_low","num_speakers":1,"speaker_id_map":{},
   "files":{"de/de_DE/eva_k/x_low/de_DE-eva_k-x_low.onnx":{"size_bytes":20628813,"md5_digest":"x"},"de/de_DE/eva_k/x_low/de_DE-eva_k-x_low.onnx.json":{"size_bytes":4400,"md5_digest":"y"}},"aliases":[]},
 "--evil": {"key":"--evil","name":"x","language":{"code":"xx"},"quality":"low","files":{"a/--evil.onnx":{"size_bytes":1},"a/--evil.onnx.json":{"size_bytes":1}}},
 "en_US-escape-low": {"key":"en_US-escape-low","name":"x","language":{"code":"en_US"},"quality":"low","files":{"../../etc/en_US-escape-low.onnx":{"size_bytes":5},"../../etc/en_US-escape-low.onnx.json":{"size_bytes":5}}},
 "en_US-nojson-low": {"key":"en_US-nojson-low","name":"x","language":{"code":"en_US"},"quality":"low","files":{"en/en_US/nojson/low/en_US-nojson-low.onnx":{"size_bytes":5}}}
}"#;

const ALAN_TREE: &str = r#"[
 {"type":"file","oid":"c0b9a3d60eb5b2e852aedb2a806031f85d02d40b","size":10,"path":"en/en_GB/alan/low/MODEL_CARD"},
 {"type":"file","oid":"96c54a44122cdf5bc67d5d2cb24e2979dec53f93","size":63104526,"lfs":{"oid":"5efe09e69902187827af646e1a6e9d269dee769f9877d17b16b1b46eeaaf019f","size":63104526,"pointerSize":133},"path":"en/en_GB/alan/low/en_GB-alan-low.onnx"},
 {"type":"file","oid":"c67cea2c9a7a6501d89f7b2cdff411bc49e54a28","size":4170,"path":"en/en_GB/alan/low/en_GB-alan-low.onnx.json"}
]"#;

// ───────────── catalogue ─────────────

#[test]
fn catalogue_lists_voices_with_language_quality_and_size() {
    let v = parse_catalog(CATALOG).unwrap();
    let ids: Vec<&str> = v.iter().map(|x| x.id.as_str()).collect();
    assert_eq!(ids, ["de_DE-eva_k-x_low", "en_GB-alan-low"], "odd ids, escaping folders and voices without config are skipped");
    let alan = &v[1];
    assert_eq!((alan.language.as_str(), alan.language_name.as_str(), alan.country.as_str(), alan.quality.as_str()), ("en_GB", "English", "Great Britain", "low"));
    assert_eq!(alan.size, 63_104_526 + 4_170, "model + config, MODEL_CARD not counted");
    assert_eq!(alan.size_human, "63.1 MB");
    assert_eq!(alan.folder, "en/en_GB/alan/low");
    assert!(alan.sample_url.ends_with("/en/en_GB/alan/low/samples/speaker_0.mp3"));
    assert_eq!(languages(&v).len(), 2);
    assert!(parse_catalog("not json").is_err());
    assert!(parse_catalog(&" ".repeat(MAX_CATALOG_BYTES + 1)).is_err());
}

#[test]
fn catalogue_plan_is_hash_checked_and_size_cross_checked() {
    let app = tempfile::tempdir().unwrap();
    let v = parse_catalog(CATALOG).unwrap();
    let alan = find(&v, "en_GB-alan-low").unwrap();
    let plan = plan_voice(app.path(), alan, ALAN_TREE).unwrap();
    assert_eq!(plan.total_bytes, alan.size);
    assert!(matches!(plan.items[0].digest, Digest::Sha256(_)));
    assert!(matches!(plan.items[1].digest, Digest::GitBlobSha1(_)));
    assert_eq!(plan.items[0].install, Install::File { to: voices_dir(app.path()).join("en_GB-alan-low.onnx") });
    // A listing whose size disagrees with the catalogue is refused.
    let changed = ALAN_TREE.replace("63104526", "63104527");
    assert!(matches!(plan_voice(app.path(), alan, &changed), Err(VoiceError::Verify { .. })));
    // A listing for another voice is refused.
    let eva = find(&v, "de_DE-eva_k-x_low").unwrap();
    assert!(plan_voice(app.path(), eva, ALAN_TREE).is_err());
}

#[test]
fn catalogue_marks_installed_voices() {
    let app = tempfile::tempdir().unwrap();
    let mut v = parse_catalog(CATALOG).unwrap();
    let d = voices_dir(app.path());
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("en_GB-alan-low.onnx"), b"x").unwrap();
    std::fs::write(d.join("en_GB-alan-low.onnx.json"), b"{}").unwrap();
    std::fs::write(d.join("de_DE-eva_k-x_low.onnx"), b"x").unwrap();
    mark_installed(app.path(), &mut v);
    assert!(find(&v, "en_GB-alan-low").unwrap().installed);
    assert!(!find(&v, "de_DE-eva_k-x_low").unwrap().installed, "a model without its config is not installed");
}

/// MN_VOICE_NET=1: fetch the live catalogue, then download, verify and
/// install the two smallest voices into a temp dir (about 41 MB).
#[test]
fn live_catalogue_and_two_small_voices() {
    if std::env::var_os("MN_VOICE_NET").is_none() {
        eprintln!("MN_VOICE_NET not set; skipping");
        return;
    }
    let get = |url: &str| -> Vec<u8> {
        let out = std::process::Command::new("curl").args(["-sSfL", "--max-time", "300", url]).output().unwrap();
        assert!(out.status.success(), "{url}");
        out.stdout
    };
    let app = tempfile::tempdir().unwrap();
    let mut v = parse_catalog(&String::from_utf8(get(CATALOG_URL)).unwrap()).unwrap();
    eprintln!("catalogue: {} voices, {} languages", v.len(), languages(&v).len());
    assert!(v.len() >= 100);
    v.sort_by_key(|x| x.size);
    for voice in v.iter().take(2) {
        let tree = String::from_utf8(get(&format!("{CATALOG_TREE_API}/{}", voice.folder))).unwrap();
        let plan = plan_voice(app.path(), voice, &tree).unwrap();
        eprintln!("{}: {}", voice.id, plan.total_human);
        for a in &plan.items {
            let part = app.path().join(format!("{}.part", a.name));
            std::fs::write(&part, get(&a.url)).unwrap();
            install(a, &part).unwrap();
        }
    }
    mark_installed(app.path(), &mut v);
    assert_eq!(v.iter().filter(|x| x.installed).count(), 2);
    assert_eq!(list_piper_voices(&voices_dir(app.path())).len(), 2);
}

// ───────────── Kitten via sherpa-onnx ─────────────

#[test]
fn kitten_argv_is_fixed_and_text_can_not_be_an_option() {
    let k = Kitten { program: "/x/sherpa-onnx-offline-tts".into(), model_dir: "/m".into(), lexicon: "/m/lex.txt".into(), threads: 4 };
    let a = k.argv(3, 2.0, Path::new("/tmp/o.wav"), "--help\nrm -rf /");
    assert_eq!(
        a,
        [
            "--kitten-model=/m/model.int8.onnx",
            "--kitten-voices=/m/voices.bin",
            "--kitten-tokens=/m/tokens.txt",
            "--kitten-lexicon=/m/lex.txt",
            "--num-threads=4",
            "--sid=3",
            "--kitten-length-scale=0.50",
            "--output-filename=/tmp/o.wav",
            " --help rm -rf /",
        ]
    );
    // Out-of-range values are clamped.
    let b = Kitten { threads: 99, ..k }.argv(42, 0.1, Path::new("/o.wav"), "hi");
    assert!(b.contains(&"--sid=7".to_string()) && b.contains(&"--num-threads=16".to_string()) && b.contains(&"--kitten-length-scale=2.00".to_string()));
    assert!(text_arg("-x").starts_with(' '));
}

#[test]
fn kitten_voice_ids_are_validated() {
    assert_eq!(kitten_sid("kitten-0"), Some(0));
    assert_eq!(kitten_sid("kitten-7"), Some(7));
    for bad in ["kitten-8", "kitten--1", "kitten-07x", "kitten-", "--sid=3", "en-us", "kitten-00000001"] {
        assert_eq!(kitten_sid(bad), None, "{bad}");
    }
    assert_eq!(kitten_voices().len(), 8);
    assert!(kitten_voices().iter().all(|v| valid_voice_id(&v.id)));
    let k = Kitten { program: "/nonexistent".into(), model_dir: "/m".into(), lexicon: "/l".into(), threads: 1 };
    assert!(matches!(k.synth("hi", Some("en-us"), 1.0, 1.0), Err(VoiceError::UnknownVoice(_))));
    assert!(matches!(k.synth("  ", None, 1.0, 1.0), Err(VoiceError::Empty)));
    assert!(k.synth(&"a".repeat(MAX_SYNTH_CHARS + 1), None, 1.0, 1.0).is_err());
    assert!(matches!(k.synth("hi", None, 1.0, 1.0), Err(VoiceError::Spawn { .. })), "fixed program path, no shell");
}

#[test]
fn kitten_plan_shows_sizes_and_pinned_hashes() {
    let app = tempfile::tempdir().unwrap();
    assert!(kitten_plan(app.path(), "macos", "aarch64").is_none());
    let p = kitten_plan(app.path(), "linux", "x86_64").unwrap();
    assert_eq!(p.items.len(), 3);
    assert_eq!(p.total_bytes, SHERPA_LINUX_X86_64_SIZE + KITTEN_SIZE + LEXICON_SIZE);
    assert_eq!(p.total_human, "65.2 MB");
    assert!(p.items.iter().all(|a| matches!(&a.digest, Digest::Sha256(h) if h.len() == 64)));
    assert!(p.items.iter().all(|a| a.url.starts_with("https://")));
    assert!(matches!(p.items[0].install, Install::ExtractTarBz2 { .. }));
    // Not installed in an empty app-data dir; asking for it falls back.
    assert!(Kitten::detect(app.path()).is_none());
    assert!(!Kitten::info(app.path()).available);
    assert_ne!(make_backend(app.path(), Some(BackendKind::Kitten)).kind(), BackendKind::Kitten);
}

#[test]
fn bz2_install_refuses_bad_hashes_and_extracts_good_ones() {
    use std::io::Write;
    let d = tempfile::tempdir().unwrap();
    // Build a small .tar.bz2 in memory.
    let mut tar_bytes = Vec::new();
    {
        let mut b = tar::Builder::new(&mut tar_bytes);
        let data = b"hello";
        let mut h = tar::Header::new_gnu();
        h.set_size(data.len() as u64);
        h.set_mode(0o644);
        h.set_cksum();
        b.append_data(&mut h, "pkg/bin/tool", &data[..]).unwrap();
        b.finish().unwrap();
    }
    let mut enc = bzip2::write::BzEncoder::new(Vec::new(), bzip2::Compression::fast());
    enc.write_all(&tar_bytes).unwrap();
    let bz = enc.finish().unwrap();
    let into = d.path().join("out");
    let good = Artifact { name: "x.tar.bz2".into(), url: "https://x".into(), size: bz.len() as u64, digest: Digest::Sha256(download::digest_of(&bz, &Digest::Sha256(String::new()))), install: Install::ExtractTarBz2 { into: into.clone() } };
    let part = d.path().join("x.part");
    std::fs::write(&part, &bz).unwrap();
    install(&good, &part).unwrap();
    assert_eq!(std::fs::read(into.join("pkg/bin/tool")).unwrap(), b"hello");
    std::fs::write(&part, &bz).unwrap();
    let bad = Artifact { digest: Digest::Sha256("0".repeat(64)), ..good };
    assert!(install(&bad, &part).is_err());
    assert!(!part.exists(), "a file that fails its check is deleted");
}

/// MN_KITTEN_DL_DIR=<dir with the two .tar.bz2 files and lexicon-us-en.txt>:
/// verify + install the Kitten plan into a temp app dir and speak.
#[test]
fn kitten_plan_installs_and_speaks() {
    let Some(dl) = std::env::var_os("MN_KITTEN_DL_DIR") else {
        eprintln!("MN_KITTEN_DL_DIR not set; skipping");
        return;
    };
    let app = tempfile::tempdir().unwrap();
    let plan = kitten_plan(app.path(), "linux", "x86_64").unwrap();
    for a in &plan.items {
        let part = app.path().join(format!("{}.part", a.name));
        std::fs::copy(Path::new(&dl).join(&a.name), &part).unwrap();
        install(a, &part).unwrap();
    }
    let k = Kitten::detect(app.path()).expect("installed Kitten detected");
    let t = std::time::Instant::now();
    let u = speak("Claude Code finished. The build passed and the rail is at 3.3V.", &k, &SpeakOptions { voice: Some("kitten-2".into()), ..Default::default() }, None).unwrap();
    let ms = t.elapsed().as_millis() as f64;
    eprintln!("kitten: {} ms audio in {ms} ms (rtf {:.2})", u.duration_ms, ms / u.duration_ms as f64);
    assert_eq!(&u.wav[0..4], b"RIFF");
    assert!(u.duration_ms > 1000);
    assert_eq!(make_backend(app.path(), Some(BackendKind::Kitten)).kind(), BackendKind::Kitten);
}

// ───────────── cloud voice gate ─────────────

#[test]
fn cloud_voice_is_off_by_default_never_reads_code_and_shows_cost() {
    let ok = |_: &str| Ok(());
    let off = CloudVoiceConfig::default();
    assert!(!off.enabled);
    assert_eq!(gate(&off, "Build passed.", &ok), Err(Refusal::Off));
    let on = CloudVoiceConfig { enabled: true, provider: "test".into(), usd_per_million_chars: 15.0, max_chars: 100, ..CloudVoiceConfig::default() };
    let q = gate(&on, "Build passed.", &ok).unwrap();
    assert_eq!(q.chars, 13);
    assert_eq!(q.text, "$0.0002 for 13 characters");
    for code in ["```rust\nfn main() {}\n```", "let x = 5;", "Edit src/lib/foo.rs now", "use std::io;", "if (a) {"] {
        assert_eq!(gate(&on, code, &ok), Err(Refusal::Code), "{code}");
    }
    let fw = |t: &str| if t.contains("sk-") { Err("a secret".to_string()) } else { Ok(()) };
    assert_eq!(gate(&on, "my key is sk-abc", &fw), Err(Refusal::Firewall("a secret".into())));
    assert_eq!(gate(&on, &"a".repeat(101), &ok), Err(Refusal::TooLong));
}
