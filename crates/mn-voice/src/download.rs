//! Download plans for the optional voice components, as data plus pure
//! verification. The shell shows the plan (names, sizes) to the user, does
//! the HTTP transfer itself on confirmation, then calls [`verify_file`] and
//! [`install`]. Nothing here touches the network.
//!
//! App-data layout:
//! ```text
//! <app_data>/voice/piper/piper            Piper TTS binary (+ libs, espeak-ng-data)
//! <app_data>/voice/voices/<id>.onnx[.json] Piper voices
//! <app_data>/voice/whisper/ggml-*.bin     whisper.cpp models
//! <app_data>/voice/whisper/whisper-cli    whisper.cpp CLI (built or copied)
//! <app_data>/voice/cache/<sha256>.wav     phrase cache
//! ```

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha1::Sha1;
use sha2::{Digest as _, Sha256};

use crate::{hex, Result, VoiceError};

pub fn voice_root(app_data: &Path) -> PathBuf {
    app_data.join("voice")
}
pub fn piper_dir(app_data: &Path) -> PathBuf {
    voice_root(app_data).join("piper")
}
pub fn piper_bin(app_data: &Path) -> PathBuf {
    piper_dir(app_data).join("piper")
}
pub fn voices_dir(app_data: &Path) -> PathBuf {
    voice_root(app_data).join("voices")
}
pub fn whisper_dir(app_data: &Path) -> PathBuf {
    voice_root(app_data).join("whisper")
}
pub fn cache_dir(app_data: &Path) -> PathBuf {
    voice_root(app_data).join("cache")
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", content = "hex", rename_all = "snake_case")]
pub enum Digest {
    Sha256(String),
    /// Git blob id, as Hugging Face reports for small non-LFS files.
    GitBlobSha1(String),
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Install {
    /// Extract a .tar.gz into this directory (the archive's top folder is kept).
    ExtractTarGz { into: PathBuf },
    /// Extract a .tar.bz2 into this directory (sherpa-onnx releases).
    ExtractTarBz2 { into: PathBuf },
    /// Move the verified file here.
    File { to: PathBuf },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Artifact {
    pub name: String,
    pub url: String,
    pub size: u64,
    pub digest: Digest,
    pub install: Install,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DownloadPlan {
    pub id: String,
    pub title: String,
    pub items: Vec<Artifact>,
    pub total_bytes: u64,
    /// e.g. "86.0 MB", for the confirmation prompt.
    pub total_human: String,
    pub note: String,
}

impl DownloadPlan {
    pub(crate) fn new(id: &str, title: &str, items: Vec<Artifact>, note: &str) -> Self {
        let total_bytes = items.iter().map(|a| a.size).sum();
        Self { id: id.into(), title: title.into(), items, total_bytes, total_human: human_size(total_bytes), note: note.into() }
    }
}

pub fn human_size(n: u64) -> String {
    const MB: f64 = 1_000_000.0;
    if n >= 1_000_000 {
        format!("{:.1} MB", n as f64 / MB)
    } else if n >= 1_000 {
        format!("{:.1} kB", n as f64 / 1_000.0)
    } else {
        format!("{n} B")
    }
}

// ───────────────────────── Piper ─────────────────────────

pub const PIPER_RELEASE: &str = "2023.11.14-2";
pub const PIPER_LINUX_X86_64_URL: &str = "https://github.com/rhasspy/piper/releases/download/2023.11.14-2/piper_linux_x86_64.tar.gz";
pub const PIPER_LINUX_X86_64_SIZE: u64 = 26_460_462;
/// The GitHub release publishes no digest; pinned from a verified download.
pub const PIPER_LINUX_X86_64_SHA256: &str = "a50cb45f355b7af1f6d758c1b360717877ba0a398cc8cbe6d2a7a3a26e225992";

pub const HF_VOICES: &str = "https://huggingface.co/rhasspy/piper-voices/resolve/main";
pub const HF_VOICES_API: &str = "https://huggingface.co/api/models/rhasspy/piper-voices/tree/main";

/// A Piper voice on Hugging Face with pinned digests.
#[derive(Debug, Clone, Copy)]
pub struct PinnedVoice {
    pub id: &'static str,
    /// Folder under the repo root, e.g. `en/en_US/lessac/medium`.
    pub folder: &'static str,
    pub onnx_size: u64,
    pub onnx_sha256: &'static str,
    pub json_size: u64,
    pub json_sha256: &'static str,
}

/// Natural US English, medium quality (~63 MB). Digests match the
/// Hugging Face LFS metadata (onnx) and a verified download (json).
pub const LESSAC_MEDIUM: PinnedVoice = PinnedVoice {
    id: "en_US-lessac-medium",
    folder: "en/en_US/lessac/medium",
    onnx_size: 63_201_294,
    onnx_sha256: "5efe09e69902187827af646e1a6e9d269dee769f9877d17b16b1b46eeaaf019f",
    json_size: 4_885,
    json_sha256: "efe19c417bed055f2d69908248c6ba650fa135bc868b0e6abb3da181dab690a0",
};

fn voice_artifacts(app_data: &Path, v: &PinnedVoice) -> Vec<Artifact> {
    let dir = voices_dir(app_data);
    vec![
        Artifact {
            name: format!("{}.onnx", v.id),
            url: format!("{HF_VOICES}/{}/{}.onnx", v.folder, v.id),
            size: v.onnx_size,
            digest: Digest::Sha256(v.onnx_sha256.into()),
            install: Install::File { to: dir.join(format!("{}.onnx", v.id)) },
        },
        Artifact {
            name: format!("{}.onnx.json", v.id),
            url: format!("{HF_VOICES}/{}/{}.onnx.json", v.folder, v.id),
            size: v.json_size,
            digest: Digest::Sha256(v.json_sha256.into()),
            install: Install::File { to: dir.join(format!("{}.onnx.json", v.id)) },
        },
    ]
}

/// Piper binary (linux x86_64) + one natural English voice.
/// `None` on platforms without a pinned release.
pub fn piper_plan(app_data: &Path, os: &str, arch: &str) -> Option<DownloadPlan> {
    if os != "linux" || arch != "x86_64" {
        return None;
    }
    let mut items = vec![Artifact {
        name: "piper_linux_x86_64.tar.gz".into(),
        url: PIPER_LINUX_X86_64_URL.into(),
        size: PIPER_LINUX_X86_64_SIZE,
        digest: Digest::Sha256(PIPER_LINUX_X86_64_SHA256.into()),
        install: Install::ExtractTarGz { into: voice_root(app_data) },
    }];
    items.extend(voice_artifacts(app_data, &LESSAC_MEDIUM));
    Some(DownloadPlan::new(
        "piper",
        "Piper TTS + natural English voice (Lessac)",
        items,
        &format!("Piper {PIPER_RELEASE} from github.com/rhasspy/piper; voice from huggingface.co/rhasspy/piper-voices (MIT / CC-BY). Every file is checked by SHA-256 before it is used."),
    ))
}

#[derive(Debug, Deserialize)]
struct HfEntry {
    #[serde(rename = "type")]
    kind: String,
    path: String,
    size: u64,
    oid: String,
    lfs: Option<HfLfs>,
}
#[derive(Debug, Deserialize)]
struct HfLfs {
    oid: String,
    size: u64,
}

/// Plan any Piper voice from the Hugging Face tree listing of its folder
/// (`GET {HF_VOICES_API}/<folder>`): the .onnx is checked by its LFS SHA-256,
/// the small .onnx.json by its git blob id.
pub fn piper_voice_plan_from_hf(app_data: &Path, folder: &str, tree_json: &str) -> Result<DownloadPlan> {
    let entries: Vec<HfEntry> = serde_json::from_str(tree_json).map_err(|e| VoiceError::Metadata(e.to_string()))?;
    let onnx = entries
        .iter()
        .find(|e| e.kind == "file" && e.path.starts_with(folder) && e.path.ends_with(".onnx"))
        .ok_or_else(|| VoiceError::Metadata("no .onnx in folder".into()))?;
    let lfs = onnx.lfs.as_ref().ok_or_else(|| VoiceError::Metadata("model is not an LFS file".into()))?;
    let json_path = format!("{}.json", onnx.path);
    let json = entries.iter().find(|e| e.path == json_path).ok_or_else(|| VoiceError::Metadata("no .onnx.json".into()))?;
    let file = onnx.path.rsplit('/').next().unwrap_or_default();
    let id = file.trim_end_matches(".onnx");
    if !crate::tts::valid_voice_id(id) || !is_hex(&lfs.oid, 64) || !is_hex(&json.oid, 40) {
        return Err(VoiceError::Metadata("unexpected voice id or digest".into()));
    }
    let dir = voices_dir(app_data);
    let items = vec![
        Artifact {
            name: format!("{id}.onnx"),
            url: format!("{HF_VOICES}/{}", onnx.path),
            size: lfs.size,
            digest: Digest::Sha256(lfs.oid.clone()),
            install: Install::File { to: dir.join(format!("{id}.onnx")) },
        },
        Artifact {
            name: format!("{id}.onnx.json"),
            url: format!("{HF_VOICES}/{json_path}"),
            size: json.size,
            digest: Digest::GitBlobSha1(json.oid.clone()),
            install: Install::File { to: dir.join(format!("{id}.onnx.json")) },
        },
    ];
    Ok(DownloadPlan::new(&format!("voice:{id}"), &format!("Piper voice {id}"), items, "From huggingface.co/rhasspy/piper-voices."))
}

/// Check a pinned plan against live Hugging Face metadata: any `Sha256`
/// item whose URL is in the listing must agree in size and LFS digest.
pub fn cross_check_hf(plan: &DownloadPlan, tree_json: &str) -> Result<()> {
    let entries: Vec<HfEntry> = serde_json::from_str(tree_json).map_err(|e| VoiceError::Metadata(e.to_string()))?;
    for a in &plan.items {
        let Some(e) = entries.iter().find(|e| a.url.ends_with(&format!("/{}", e.path))) else { continue };
        if let (Some(lfs), Digest::Sha256(want)) = (&e.lfs, &a.digest) {
            if &lfs.oid != want || lfs.size != a.size {
                return Err(VoiceError::Verify { name: a.name.clone(), expected: format!("{want} ({} B)", a.size), actual: format!("{} ({} B)", lfs.oid, lfs.size) });
            }
        } else if e.size != a.size {
            return Err(VoiceError::Verify { name: a.name.clone(), expected: format!("{} B", a.size), actual: format!("{} B", e.size) });
        }
    }
    Ok(())
}

// ───────────────────────── whisper.cpp ─────────────────────────

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum WhisperModel {
    TinyEnQ5,
    TinyEn,
    BaseEnQ5,
    BaseEn,
}

impl WhisperModel {
    /// (file, size, sha256) from huggingface.co/ggerganov/whisper.cpp LFS metadata.
    pub fn pinned(self) -> (&'static str, u64, &'static str) {
        match self {
            Self::TinyEnQ5 => ("ggml-tiny.en-q5_1.bin", 32_166_155, "c77c5766f1cef09b6b7d47f21b546cbddd4157886b3b5d6d4f709e91e66c7c2b"),
            Self::TinyEn => ("ggml-tiny.en.bin", 77_704_715, "921e4cf8686fdd993dcd081a5da5b6c365bfde1162e72b08d75ac75289920b1f"),
            Self::BaseEnQ5 => ("ggml-base.en-q5_1.bin", 59_721_011, "4baf70dd0d7c4247ba2b81fafd9c01005ac77c2f9ef064e00dcf195d0e2fdd2f"),
            Self::BaseEn => ("ggml-base.en.bin", 147_964_211, "a03779c86df3323075f5e796cb2ce5029f00ec8869eee3fdfb897afe36c6d002"),
        }
    }
}

pub const WHISPER_MODELS_URL: &str = "https://huggingface.co/ggerganov/whisper.cpp/resolve/main";
pub const WHISPER_REPO: &str = "https://github.com/ggml-org/whisper.cpp";
pub const WHISPER_TAG: &str = "v1.7.6";

/// Model download only: whisper.cpp ships no Linux CLI binary, so the CLI
/// comes from the distro package or [`whisper_build_steps`].
pub fn whisper_plan(app_data: &Path, model: WhisperModel) -> DownloadPlan {
    let (file, size, sha) = model.pinned();
    DownloadPlan::new(
        &format!("whisper:{file}"),
        &format!("Speech recognition model {file}"),
        vec![Artifact {
            name: file.into(),
            url: format!("{WHISPER_MODELS_URL}/{file}"),
            size,
            digest: Digest::Sha256(sha.into()),
            install: Install::File { to: whisper_dir(app_data).join(file) },
        }],
        "whisper.cpp needs `whisper-cli`: install your distro's whisper.cpp package, or let the engine build it (git + cmake, a few minutes).",
    )
}

/// Argv steps (no shell) for the engine to build `whisper-cli` into
/// `<app_data>/voice/whisper/`. Run in order with `cwd` = the `work` dir.
pub fn whisper_build_steps(app_data: &Path, work: &Path) -> Vec<Vec<String>> {
    let src = work.join("whisper.cpp");
    let build = src.join("build");
    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    vec![
        s(&["git", "clone", "--depth", "1", "--branch", WHISPER_TAG, WHISPER_REPO, &src.display().to_string()]),
        s(&["cmake", "-S", &src.display().to_string(), "-B", &build.display().to_string(), "-DCMAKE_BUILD_TYPE=Release", "-DBUILD_SHARED_LIBS=OFF"]),
        s(&["cmake", "--build", &build.display().to_string(), "--config", "Release", "-j", "--target", "whisper-cli"]),
        s(&["install", "-Dm755", &build.join("bin/whisper-cli").display().to_string(), &whisper_dir(app_data).join("whisper-cli").display().to_string()]),
    ]
}

// ───────────────────────── verification + install ─────────────────────────

fn is_hex(s: &str, len: usize) -> bool {
    s.len() == len && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Hex digest of `data` in the algorithm `d` uses.
pub fn digest_of(data: &[u8], d: &Digest) -> String {
    match d {
        Digest::Sha256(_) => hex(&Sha256::digest(data)),
        Digest::GitBlobSha1(_) => {
            let mut h = Sha1::new();
            h.update(format!("blob {}\0", data.len()));
            h.update(data);
            hex(&h.finalize())
        }
    }
}

fn expected(d: &Digest) -> &str {
    match d {
        Digest::Sha256(h) | Digest::GitBlobSha1(h) => h,
    }
}

pub fn verify_bytes(a: &Artifact, data: &[u8]) -> Result<()> {
    if data.len() as u64 != a.size {
        return Err(VoiceError::Verify { name: a.name.clone(), expected: format!("{} bytes", a.size), actual: format!("{} bytes", data.len()) });
    }
    let got = digest_of(data, &a.digest);
    if !got.eq_ignore_ascii_case(expected(&a.digest)) {
        return Err(VoiceError::Verify { name: a.name.clone(), expected: expected(&a.digest).into(), actual: got });
    }
    Ok(())
}

/// Streaming check of a downloaded file (size first, then digest).
pub fn verify_file(a: &Artifact, path: &Path) -> Result<()> {
    let len = fs::metadata(path)?.len();
    if len != a.size {
        return Err(VoiceError::Verify { name: a.name.clone(), expected: format!("{} bytes", a.size), actual: format!("{len} bytes") });
    }
    let mut f = fs::File::open(path)?;
    let mut buf = vec![0u8; 1 << 16];
    let got = match &a.digest {
        Digest::Sha256(_) => {
            let mut h = Sha256::new();
            loop {
                let n = f.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                h.update(&buf[..n]);
            }
            hex(&h.finalize())
        }
        Digest::GitBlobSha1(_) => {
            let mut h = Sha1::new();
            h.update(format!("blob {len}\0"));
            loop {
                let n = f.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                h.update(&buf[..n]);
            }
            hex(&h.finalize())
        }
    };
    if !got.eq_ignore_ascii_case(expected(&a.digest)) {
        return Err(VoiceError::Verify { name: a.name.clone(), expected: expected(&a.digest).into(), actual: got });
    }
    Ok(())
}

/// Verify then install a downloaded file. The download is removed after a
/// successful install; on a failed check it is removed too.
pub fn install(a: &Artifact, downloaded: &Path) -> Result<()> {
    if let Err(e) = verify_file(a, downloaded) {
        let _ = fs::remove_file(downloaded);
        return Err(e);
    }
    match &a.install {
        Install::File { to } => {
            if let Some(parent) = to.parent() {
                fs::create_dir_all(parent)?;
            }
            if fs::rename(downloaded, to).is_err() {
                fs::copy(downloaded, to)?;
                fs::remove_file(downloaded)?;
            }
        }
        Install::ExtractTarGz { into } => {
            unpack_tar(flate2::read::GzDecoder::new(fs::File::open(downloaded)?), into)?;
            fs::remove_file(downloaded)?;
        }
        Install::ExtractTarBz2 { into } => {
            unpack_tar(bzip2::read::BzDecoder::new(fs::File::open(downloaded)?), into)?;
            fs::remove_file(downloaded)?;
        }
    }
    Ok(())
}

/// Extract a tar stream into `into`: files, dirs and symlinks only;
/// `unpack_in` refuses `..` and absolute paths.
fn unpack_tar(r: impl Read, into: &Path) -> Result<()> {
    fs::create_dir_all(into)?;
    let mut ar = tar::Archive::new(r);
    ar.set_preserve_permissions(true);
    ar.set_overwrite(true);
    for entry in ar.entries()? {
        let mut entry = entry?;
        let kind = entry.header().entry_type();
        if !(kind.is_file() || kind.is_dir() || kind.is_symlink()) {
            continue;
        }
        entry.unpack_in(into)?;
    }
    Ok(())
}
