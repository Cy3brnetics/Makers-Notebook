//! whisper.cpp on this machine: which models are installed, which one is
//! selected, how fast each one transcribes here, and building `whisper-cli`
//! from the pinned tag (no shell, argv steps from
//! [`crate::download::whisper_build_steps`]).

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::download::{whisper_build_steps, whisper_dir, WhisperModel};
use crate::proc::{self, which};
use crate::{Result, VoiceError};

pub const ALL_MODELS: &[WhisperModel] = &[WhisperModel::TinyEn, WhisperModel::BaseEn, WhisperModel::TinyEnQ5, WhisperModel::BaseEnQ5];

/// The download kind string the shell uses for each model.
pub fn kind_of(m: WhisperModel) -> &'static str {
    match m {
        WhisperModel::TinyEn => "whisper_tiny_en",
        WhisperModel::BaseEn => "whisper_base_en",
        WhisperModel::TinyEnQ5 => "whisper_tiny_en_q5",
        WhisperModel::BaseEnQ5 => "whisper_base_en_q5",
    }
}

pub fn model_of_kind(kind: &str) -> Option<WhisperModel> {
    ALL_MODELS.iter().copied().find(|m| kind_of(*m) == kind)
}

pub fn label_of(m: WhisperModel) -> &'static str {
    match m {
        WhisperModel::TinyEn => "Tiny (English)",
        WhisperModel::BaseEn => "Base (English)",
        WhisperModel::TinyEnQ5 => "Tiny, compressed (English)",
        WhisperModel::BaseEnQ5 => "Base, compressed (English)",
    }
}

/// One timing run of a model on this machine.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Bench {
    pub audio_ms: u64,
    pub wall_ms: u64,
    /// Seconds of audio per second of work (higher is faster).
    pub speed_x: f32,
    pub at_unix: u64,
    pub threads: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ModelInfo {
    pub kind: String,
    pub file: String,
    pub label: String,
    pub size: u64,
    pub installed: bool,
    pub selected: bool,
    pub bench: Option<Bench>,
}

fn selected_path(app_data: &Path) -> PathBuf {
    whisper_dir(app_data).join("selected")
}

fn bench_path(app_data: &Path) -> PathBuf {
    whisper_dir(app_data).join("bench.json")
}

/// The model file the user picked, if it is still installed.
pub fn selected(app_data: &Path) -> Option<String> {
    let f = fs::read_to_string(selected_path(app_data)).ok()?.trim().to_string();
    (valid_file(&f) && whisper_dir(app_data).join(&f).is_file()).then_some(f)
}

fn valid_file(f: &str) -> bool {
    f.starts_with("ggml-") && f.ends_with(".bin") && !f.contains(['/', '\\']) && !f.contains("..")
}

pub fn select(app_data: &Path, file: &str) -> Result<()> {
    if !valid_file(file) || !whisper_dir(app_data).join(file).is_file() {
        return Err(VoiceError::NotInstalled(file.to_string()));
    }
    fs::create_dir_all(whisper_dir(app_data))?;
    fs::write(selected_path(app_data), file)?;
    Ok(())
}

pub fn benches(app_data: &Path) -> BTreeMap<String, Bench> {
    fs::read(bench_path(app_data)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

pub fn save_bench(app_data: &Path, file: &str, b: &Bench) -> Result<()> {
    let mut all = benches(app_data);
    all.insert(file.to_string(), b.clone());
    fs::create_dir_all(whisper_dir(app_data))?;
    fs::write(bench_path(app_data), serde_json::to_vec_pretty(&all).map_err(|e| VoiceError::Metadata(e.to_string()))?)?;
    Ok(())
}

pub fn models(app_data: &Path) -> Vec<ModelInfo> {
    let dir = whisper_dir(app_data);
    let sel = selected(app_data);
    let benches = benches(app_data);
    let mut out: Vec<ModelInfo> = ALL_MODELS
        .iter()
        .map(|&m| {
            let (file, size, _) = m.pinned();
            ModelInfo { kind: kind_of(m).into(), file: file.into(), label: label_of(m).into(), size, installed: dir.join(file).is_file(), selected: false, bench: benches.get(file).cloned() }
        })
        .collect();
    // The model the backend will really use.
    let used = sel.or_else(|| crate::stt::WhisperCpp::detect(app_data).model.and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned())));
    for m in &mut out {
        m.selected = used.as_deref() == Some(m.file.as_str());
    }
    out
}

/// Time one transcription of `wav` (16 kHz mono) with `model`.
pub fn bench(program: &Path, model: &Path, wav: &Path) -> Result<(Bench, String)> {
    let bytes = fs::read(wav)?;
    let audio_ms = crate::Wav::parse(&bytes)?.duration_ms();
    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).clamp(1, 8);
    let t0 = Instant::now();
    let out = proc::run(program, &crate::stt::WhisperCpp::argv(model, wav, threads), None, Duration::from_secs(300))?;
    let wall_ms = t0.elapsed().as_millis().max(1) as u64;
    let text = crate::stt::clean_transcript(&String::from_utf8_lossy(&out.stdout));
    let at_unix = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    Ok((Bench { audio_ms, wall_ms, speed_x: ((audio_ms as f32 / wall_ms as f32) * 10.0).round() / 10.0, at_unix, threads }, text))
}

// ───────────────────────── building whisper-cli ─────────────────────────

/// What the build needs, for the confirmation shown before it starts.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BuildInfo {
    pub tag: String,
    pub repo: String,
    /// Rough download size of the shallow clone.
    pub download_human: String,
    pub missing_tools: Vec<String>,
    pub installed: bool,
    pub target: PathBuf,
}

pub fn build_info(app_data: &Path) -> BuildInfo {
    let missing_tools = ["git", "cmake", "c++"].iter().filter(|t| which(t).is_none()).map(|t| t.to_string()).collect();
    let target = whisper_dir(app_data).join("whisper-cli");
    BuildInfo {
        tag: crate::download::WHISPER_TAG.into(),
        repo: crate::download::WHISPER_REPO.into(),
        download_human: "about 15 MB".into(),
        missing_tools,
        installed: works(&target),
        target,
    }
}

/// A `whisper-cli` that is a real, runnable binary (an interrupted link can
/// leave a 0-byte file that build tools treat as up to date).
pub fn works(bin: &Path) -> bool {
    bin.metadata().is_ok_and(|m| m.len() > 10_000) && proc::is_executable(bin) && proc::probe_text(bin, &["-h"]).is_some_and(|t| t.contains("usage"))
}

/// Run the pinned build steps in `work` and install into the app data
/// folder. The clone is skipped when `work/whisper.cpp` already holds a
/// checkout; the built binary is checked before it is installed.
pub fn run_build(app_data: &Path, work: &Path, log: &mut dyn FnMut(&str)) -> Result<PathBuf> {
    fs::create_dir_all(work)?;
    let steps = whisper_build_steps(app_data, work);
    let built = work.join("whisper.cpp/build/bin/whisper-cli");
    for (i, step) in steps.iter().enumerate() {
        let (prog, args) = step.split_first().ok_or_else(|| VoiceError::Metadata("empty build step".into()))?;
        if prog == "git" && work.join("whisper.cpp/.git").is_dir() {
            log("Source already downloaded.");
            continue;
        }
        if prog == "install" {
            if built.metadata().is_ok_and(|m| m.len() == 0) {
                return Err(VoiceError::Failed { program: "cmake".into(), status: "bad output".into(), stderr: "whisper-cli was built empty; delete the build folder and try again".into() });
            }
            if !works(&built) {
                return Err(VoiceError::Failed { program: "whisper-cli".into(), status: "not runnable".into(), stderr: built.display().to_string() });
            }
            fs::create_dir_all(whisper_dir(app_data))?;
        }
        log(&format!("Step {} of {}: {}", i + 1, steps.len(), step.join(" ")));
        let program = which(prog).ok_or_else(|| VoiceError::NotInstalled(prog.clone()))?;
        proc::run(&program, args, None, Duration::from_secs(30 * 60))?;
    }
    let target = whisper_dir(app_data).join("whisper-cli");
    if !works(&target) {
        return Err(VoiceError::Failed { program: "install".into(), status: "not runnable".into(), stderr: target.display().to_string() });
    }
    log("whisper-cli is installed.");
    Ok(target)
}
