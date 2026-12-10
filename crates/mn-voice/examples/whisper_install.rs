//! Install whisper.cpp for the app through mn-voice's own install code:
//! build `whisper-cli` from the pinned tag (`whisper::run_build`), install
//! already-downloaded models (`download::install`, which checks the pinned
//! size and SHA-256), then time each model on a spoken sample.
//!
//! cargo run -p mn-voice --example whisper_install -- <app_data> <work_dir> [<model .part files>...]

use std::path::{Path, PathBuf};

use mn_voice::download::{self, WhisperModel};
use mn_voice::{tts::Tts, whisper};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() < 2 {
        eprintln!("usage: whisper_install <app_data> <work_dir> [model.part ...]");
        std::process::exit(2);
    }
    let app = PathBuf::from(&args[0]);
    let work = PathBuf::from(&args[1]);
    let bin = whisper::run_build(&app, &work, &mut |l| println!("{l}")).unwrap_or_else(|e| fail(&format!("build: {e}")));
    println!("installed {}", bin.display());
    for part in &args[2..] {
        let p = Path::new(part);
        let name = p.file_name().unwrap().to_string_lossy().trim_end_matches(".part").to_string();
        let m = whisper::ALL_MODELS.iter().copied().find(|m| m.pinned().0 == name).unwrap_or_else(|| fail(&format!("{name} is not a pinned model")));
        let plan = download::whisper_plan(&app, m);
        // install() deletes its input, so hand it a copy.
        let tmp = download::voice_root(&app).join(".dl").join(format!("{name}.part"));
        std::fs::create_dir_all(tmp.parent().unwrap()).unwrap();
        std::fs::copy(p, &tmp).unwrap();
        download::install(&plan.items[0], &tmp).unwrap_or_else(|e| fail(&format!("{name}: {e}")));
        println!("installed {name} ({}), SHA-256 checked", plan.total_human);
    }
    // Speed on this machine: a 16 kHz espeak sample, one warm-up run.
    let e = mn_voice::tts::EspeakNg::detect().unwrap_or_else(|| fail("espeak-ng is needed for the speed test"));
    let w = mn_voice::Wav::parse(&e.synth("Open the main file, go to line forty, and run the build. Then read me the first error and explain why it fails.", Some("en-gb"), 1.0, 1.0).unwrap()).unwrap();
    let s = mn_voice::vad::resample(&w.mono(), w.sample_rate, 16_000);
    let wav = download::voice_root(&app).join(".dl/bench.wav");
    std::fs::write(&wav, mn_voice::Wav::from_pcm16_mono(16_000, &mn_voice::vad::to_pcm16(&s)).to_bytes()).unwrap();
    let mut best: Option<(String, f32)> = None;
    for m in [WhisperModel::TinyEn, WhisperModel::BaseEn, WhisperModel::TinyEnQ5, WhisperModel::BaseEnQ5] {
        let file = m.pinned().0;
        let model = download::whisper_dir(&app).join(file);
        if !model.is_file() {
            continue;
        }
        let _ = whisper::bench(&bin, &model, &wav);
        let (b, text) = whisper::bench(&bin, &model, &wav).unwrap_or_else(|e| fail(&format!("{file}: {e}")));
        println!("{file}: {:.1}x real time ({} ms for {} ms of audio, {} threads): {text}", b.speed_x, b.wall_ms, b.audio_ms, b.threads);
        whisper::save_bench(&app, file, &b).unwrap();
        // Prefer the bigger model while it stays at least 4x real time.
        if b.speed_x >= 4.0 || best.is_none() {
            best = Some((file.to_string(), b.speed_x));
        }
    }
    let _ = std::fs::remove_file(&wav);
    if let Some((f, _)) = best {
        whisper::select(&app, &f).unwrap();
        println!("selected {f}");
    }
}

fn fail(msg: &str) -> ! {
    eprintln!("{msg}");
    std::process::exit(1)
}
