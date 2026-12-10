//! `llama-server` runtime locator, prebuilt downloader, safe archive unpacker,
//! and from-source builder (ADR 0024 §§ 1–2).

use crate::hw::HardwareInfo;
use crate::settings::{EngineSettings, RuntimePreference};
use crate::{sha256_file, EngineDir};
use flate2::read::GzDecoder;
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

/// Pinned `llama.cpp` release tag.
/// b13044 (2026-12-07): first pins with Qwen 4, MiniCPM5 MoE and Inkling 2 support.
pub const LLAMA_CPP_TAG: &str = "b13044";

///Executable name of the llama.cpp server.
pub const SERVER_BIN_NAME: &str = if cfg!(windows) {
    "llama-server.exe"
} else {
    "llama-server"
};

/// Known SHA-256 digests for the pinned `b13044` Linux x64 release archives.
pub const KNOWN_ASSET_SHA256: &[(&str, &str)] = &[
    (
        "llama-b13044-bin-ubuntu-vulkan-x64.tar.gz",
        "94a37014998cd50fac62d5a95a01957ebc063982237ef642aa881eac7928567a",
    ),
    (
        "llama-b13044-bin-ubuntu-x64.tar.gz",
        "b4f4c9a1b3150917a5d2c4b2242bd6ae89f2f64723cf43eb738623b0fa685562",
    ),
];

/// How the active `llama-server` binary was located.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeSource {
    Explicit,
    Sidecar,
    Installed,
}

impl RuntimeSource {
    /// Human-readable source label.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Explicit => "explicit",
            Self::Sidecar => "sidecar",
            Self::Installed => "installed",
        }
    }
}

/// Resolved `llama-server` binary and optional shared-library directory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocatedRuntime {
    pub binary: PathBuf,
    pub lib_dir: Option<PathBuf>,
    pub source: RuntimeSource,
    pub tag: Option<String>,
    pub backend: Option<String>,
}

/// Locate `llama-server` following ADR 0024 §1 (first match wins):
/// 1. Explicit path (`settings.server_path` or `MN_ENGINE_SERVER` env var).
/// 2. Sidecar (`llama-server` next to the running executable).
/// 3. Installed copy (`<engine dir>/runtime/<tag>-<backend>/llama-server`).
pub fn locate_runtime(dir: &EngineDir, settings: &EngineSettings) -> Option<LocatedRuntime> {
    let env_server = std::env::var_os("MN_ENGINE_SERVER")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    let sidecar_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf));
    locate_runtime_with(
        dir,
        settings,
        env_server.as_deref(),
        sidecar_dir.as_deref(),
        LLAMA_CPP_TAG,
    )
}

/// Testable inner implementation of [`locate_runtime`].
pub fn locate_runtime_with(
    dir: &EngineDir,
    settings: &EngineSettings,
    env_server: Option<&Path>,
    sidecar_dir: Option<&Path>,
    tag: &str,
) -> Option<LocatedRuntime> {
    // 1. Explicit path: settings.server_path or MN_ENGINE_SERVER.
    for explicit in [settings.server_path.as_deref(), env_server]
        .into_iter()
        .flatten()
    {
        if explicit.is_file() {
            return Some(LocatedRuntime {
                binary: explicit.to_path_buf(),
                lib_dir: explicit.parent().map(Path::to_path_buf),
                source: RuntimeSource::Explicit,
                tag: None,
                backend: None,
            });
        }
    }

    // 2. Sidecar in the same folder as the running executable.
    if let Some(sdir) = sidecar_dir {
        let sidecar = sdir.join(SERVER_BIN_NAME);
        if sidecar.is_file() {
            return Some(LocatedRuntime {
                binary: sidecar,
                lib_dir: Some(sdir.to_path_buf()),
                source: RuntimeSource::Sidecar,
                tag: None,
                backend: None,
            });
        }
    }

    // 3. Installed copy: `<engine dir>/runtime/<tag>-<backend>/llama-server`.
    let preferred_order: &[&str] = match settings.runtime {
        RuntimePreference::Cuda => &["cuda", "vulkan", "metal", "cpu"],
        RuntimePreference::Vulkan => &["vulkan", "cuda", "metal", "cpu"],
        RuntimePreference::Cpu => &["cpu", "vulkan", "cuda", "metal"],
        RuntimePreference::Auto => &["cuda", "vulkan", "metal", "cpu"],
    };
    for &backend in preferred_order {
        let bin = dir.runtime_bin(tag, backend);
        if bin.is_file() {
            return Some(LocatedRuntime {
                lib_dir: Some(dir.runtime_dir(tag, backend)),
                binary: bin,
                source: RuntimeSource::Installed,
                tag: Some(tag.to_string()),
                backend: Some(backend.to_string()),
            });
        }
    }

    None
}

/// Select the backend for prebuilt downloads (ADR 0024 §2, ADR 0025 §3):
/// - `RuntimePreference::Cuda`: `"cuda"`;
/// - `RuntimePreference::Vulkan`: `"vulkan"`;
/// - `RuntimePreference::Cpu`: `"cpu"`;
/// - `RuntimePreference::Auto`: `"vulkan"` when a Vulkan loader is present and a GPU was
///   detected; `"cuda"` when an NVIDIA GPU was detected without a Vulkan loader; otherwise `"cpu"`
///   (or `"metal"` on Apple Silicon).
pub fn select_download_backend(hw: &HardwareInfo, pref: RuntimePreference) -> &'static str {
    if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        return "metal";
    }
    let has_nvidia = hw
        .gpus
        .iter()
        .any(|g| g.vendor == crate::hw::GpuVendor::Nvidia);
    match pref {
        RuntimePreference::Cpu => "cpu",
        RuntimePreference::Vulkan => "vulkan",
        RuntimePreference::Cuda => "cuda",
        RuntimePreference::Auto => {
            if hw.vulkan_loader && (hw.has_usable_gpu() || has_nvidia) {
                "vulkan"
            } else if has_nvidia {
                "cuda"
            } else {
                "cpu"
            }
        }
    }
}

/// Companion CUDA runtime archive (`cudart-llama-<tag>-bin-ubuntu-cuda-12.8-x64.tar.gz`)
/// unpacked into the same runtime folder as the Linux x64 CUDA build (ADR 0025 §3).
pub fn cudart_asset_for(tag: &str) -> String {
    format!("cudart-llama-{tag}-bin-ubuntu-cuda-12.8-x64.tar.gz")
}

/// Return `(backend, asset_name)` for a prebuilt release download on `(os, arch)`.
pub fn release_asset_for(
    os: &str,
    arch: &str,
    hw: &HardwareInfo,
    pref: RuntimePreference,
    tag: &str,
) -> Result<(&'static str, String), String> {
    match (os, arch) {
        ("linux", "x86_64") => {
            let backend = select_download_backend(hw, pref);
            let asset = match backend {
                "cuda" => format!("llama-{tag}-bin-ubuntu-cuda-12.8-x64.tar.gz"),
                "vulkan" => format!("llama-{tag}-bin-ubuntu-vulkan-x64.tar.gz"),
                _ => format!("llama-{tag}-bin-ubuntu-x64.tar.gz"),
            };
            Ok((backend, asset))
        }
        ("linux", "aarch64") => Ok(("cpu", format!("llama-{tag}-bin-ubuntu-arm64.tar.gz"))),
        ("macos", "aarch64") => Ok(("metal", format!("llama-{tag}-bin-macos-arm64.tar.gz"))),
        ("windows", "x86_64") => {
            let backend = match pref {
                RuntimePreference::Cpu => "cpu",
                RuntimePreference::Vulkan => "vulkan",
                RuntimePreference::Auto | RuntimePreference::Cuda => {
                    if hw.has_usable_gpu() {
                        "vulkan"
                    } else {
                        "cpu"
                    }
                }
            };
            let asset = if backend == "vulkan" {
                format!("llama-{tag}-bin-win-vulkan-x64.zip")
            } else {
                format!("llama-{tag}-bin-win-cpu-x64.zip")
            };
            Ok((backend, asset))
        }
        _ => Err(format!("no prebuilt llama.cpp archive for {os}/{arch}")),
    }
}

/// Return `(backend, archive_list)` for a prebuilt release download on `(os, arch)`.
/// For Linux x64 `"cuda"`, includes both the primary `llama-<tag>-bin-ubuntu-cuda-12.8-x64.tar.gz`
/// archive and `cudart-llama-<tag>-bin-ubuntu-cuda-12.8-x64.tar.gz`.
pub fn release_assets_for(
    os: &str,
    arch: &str,
    hw: &HardwareInfo,
    pref: RuntimePreference,
    tag: &str,
) -> Result<(&'static str, Vec<String>), String> {
    let (backend, primary) = release_asset_for(os, arch, hw, pref, tag)?;
    let mut assets = vec![primary];
    if os == "linux" && arch == "x86_64" && backend == "cuda" {
        assets.push(cudart_asset_for(tag));
    }
    Ok((backend, assets))
}

/// Look up the known SHA-256 digest for `asset`, if it is in [`KNOWN_ASSET_SHA256`].
pub fn known_asset_sha256(asset: &str) -> Option<&'static str> {
    KNOWN_ASSET_SHA256
        .iter()
        .find(|(name, _)| *name == asset)
        .map(|(_, sha)| *sha)
}

#[derive(Debug, Deserialize)]
struct GhRelease {
    #[serde(default)]
    assets: Vec<GhAsset>,
}

#[derive(Debug, Deserialize)]
struct GhAsset {
    name: String,
    #[serde(default)]
    digest: Option<String>,
}

/// Query the GitHub release API for an asset's `digest` (`sha256:<hex>`).
pub fn fetch_github_asset_sha256(
    api_base: &str,
    tag: &str,
    asset_name: &str,
) -> Result<Option<String>, String> {
    let url = format!(
        "{}/repos/ggml-org/llama.cpp/releases/tags/{tag}",
        api_base.trim_end_matches('/')
    );
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(30)))
        .http_status_as_error(false)
        .proxy(None)
        .user_agent("makers-notebook-engine")
        .build()
        .into();
    let mut resp = agent.get(&url).call().map_err(|e| format!("{url}: {e}"))?;
    let status = resp.status().as_u16();
    if !(200..300).contains(&status) {
        return Err(format!("{url}: HTTP {status}"));
    }
    let body = resp
        .body_mut()
        .with_config()
        .limit(10 * 1024 * 1024)
        .read_to_vec()
        .map_err(|e| format!("{url}: {e}"))?;
    let rel: GhRelease =
        serde_json::from_slice(&body).map_err(|e| format!("{url}: invalid JSON: {e}"))?;
    for a in rel.assets {
        if a.name == asset_name {
            if let Some(d) = a.digest {
                let hex = d.strip_prefix("sha256:").unwrap_or(&d).to_ascii_lowercase();
                if !hex.is_empty() {
                    return Ok(Some(hex));
                }
            }
        }
    }
    Ok(None)
}

/// Download and install a prebuilt `llama-server` release into
/// `<engine dir>/runtime/<tag>-<backend>/`.
pub fn download_runtime(
    dir: &EngineDir,
    hw: &HardwareInfo,
    pref: RuntimePreference,
    on_line: &dyn Fn(&str),
) -> Result<LocatedRuntime, String> {
    download_runtime_from(
        dir,
        hw,
        pref,
        LLAMA_CPP_TAG,
        "https://github.com/ggml-org/llama.cpp/releases/download",
        "https://api.github.com",
        on_line,
    )
}

/// Download and unpack a prebuilt release from configurable base URLs (used in tests).
pub fn download_runtime_from(
    dir: &EngineDir,
    hw: &HardwareInfo,
    pref: RuntimePreference,
    tag: &str,
    download_base: &str,
    api_base: &str,
    on_line: &dyn Fn(&str),
) -> Result<LocatedRuntime, String> {
    let (backend, assets) =
        release_assets_for(std::env::consts::OS, std::env::consts::ARCH, hw, pref, tag)?;

    let runtime_root = dir.runtime_root();
    fs::create_dir_all(&runtime_root).map_err(|e| format!("{}: {e}", runtime_root.display()))?;
    let dest_dir = dir.runtime_dir(tag, backend);

    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .proxy(None)
        .user_agent("makers-notebook-engine")
        .build()
        .into();

    for asset in &assets {
        let expected_sha = match known_asset_sha256(asset) {
            Some(s) => s.to_string(),
            None => fetch_github_asset_sha256(api_base, tag, asset)?
                .ok_or_else(|| format!("no SHA-256 digest found for {asset}"))?,
        };

        let archive_path = runtime_root.join(asset);
        let url = format!("{}/{tag}/{asset}", download_base.trim_end_matches('/'));
        on_line(&format!("downloading {url}"));

        let mut resp = agent.get(&url).call().map_err(|e| format!("{url}: {e}"))?;
        let status = resp.status().as_u16();
        if !(200..300).contains(&status) {
            return Err(format!("{url}: HTTP {status}"));
        }
        {
            let mut out = File::create(&archive_path)
                .map_err(|e| format!("{}: {e}", archive_path.display()))?;
            let mut reader = resp.body_mut().as_reader();
            io::copy(&mut reader, &mut out).map_err(|e| format!("{url}: {e}"))?;
        }

        let (_, actual_sha) = sha256_file(&archive_path)?;
        if !actual_sha.eq_ignore_ascii_case(&expected_sha) {
            let _ = fs::remove_file(&archive_path);
            return Err(format!(
                "SHA-256 mismatch for {asset}: expected {expected_sha}, got {actual_sha}"
            ));
        }
        on_line(&format!("verified SHA-256 ({actual_sha})"));

        let unpack_res = if asset.ends_with(".zip") {
            unpack_zip(&archive_path, &dest_dir)
        } else {
            unpack_tar_gz(&archive_path, &dest_dir)
        };
        let _ = fs::remove_file(&archive_path);
        unpack_res?;
    }

    let bin = dir.runtime_bin(tag, backend);
    if !bin.is_file() {
        return Err(format!(
            "archive {} did not contain {}",
            assets.first().map(String::as_str).unwrap_or(backend),
            SERVER_BIN_NAME
        ));
    }
    on_line(&format!("installed {}", bin.display()));

    Ok(LocatedRuntime {
        binary: bin,
        lib_dir: Some(dest_dir),
        source: RuntimeSource::Installed,
        tag: Some(tag.to_string()),
        backend: Some(backend.to_string()),
    })
}

/// Validate a relative path from an archive entry, rejecting absolute paths,
/// backslashes, NUL bytes, Windows prefixes, and `..` components.
pub fn validate_archive_entry_path(raw: &[u8]) -> Result<PathBuf, String> {
    let s = std::str::from_utf8(raw).map_err(|_| "non-UTF-8 archive entry path".to_string())?;
    if s.is_empty()
        || s.starts_with('/')
        || s.starts_with('\\')
        || s.contains('\\')
        || s.contains('\0')
        || (s.len() > 1 && s.as_bytes()[1] == b':')
    {
        return Err(format!("unsafe archive entry path: {s:?}"));
    }
    let path = Path::new(s);
    for comp in path.components() {
        match comp {
            Component::Normal(_) | Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(format!("unsafe archive entry path: {s:?}"));
            }
        }
    }
    Ok(path.to_path_buf())
}

/// Safely unpack a `.tar.gz` archive, flattening regular files (and safe symlinks)
/// into `dest_dir` and rejecting any entry with an absolute path or `..`.
pub fn unpack_tar_gz(archive_path: &Path, dest_dir: &Path) -> Result<(), String> {
    let file = File::open(archive_path).map_err(|e| format!("{}: {e}", archive_path.display()))?;
    let gz = GzDecoder::new(BufReader::new(file));
    let mut archive = tar::Archive::new(gz);
    fs::create_dir_all(dest_dir).map_err(|e| format!("{}: {e}", dest_dir.display()))?;

    let entries = archive
        .entries()
        .map_err(|e| format!("{}: {e}", archive_path.display()))?;

    for entry_res in entries {
        let mut entry = entry_res.map_err(|e| format!("{}: {e}", archive_path.display()))?;
        let raw_bytes = entry.header().path_bytes().into_owned();
        let rel_path = match validate_archive_entry_path(&raw_bytes) {
            Ok(p) => p,
            Err(e) => {
                let _ = fs::remove_dir_all(dest_dir);
                return Err(e);
            }
        };
        // Also check the tar crate's own path view (e.g. GNU long pathname extensions).
        if let Ok(cow) = entry.path() {
            if let Some(as_str) = cow.to_str() {
                if let Err(e) = validate_archive_entry_path(as_str.as_bytes()) {
                    let _ = fs::remove_dir_all(dest_dir);
                    return Err(e);
                }
            }
        }

        let entry_type = entry.header().entry_type();
        if entry_type.is_dir() {
            continue;
        }
        let Some(file_name) = rel_path.file_name() else {
            continue;
        };
        let out_path = dest_dir.join(file_name);

        if entry_type.is_symlink() {
            if let Ok(Some(link_target)) = entry.link_name() {
                let target_bytes = link_target.as_os_str().as_encoded_bytes();
                let target_path = match validate_archive_entry_path(target_bytes) {
                    Ok(p) => p,
                    Err(e) => {
                        let _ = fs::remove_dir_all(dest_dir);
                        return Err(e);
                    }
                };
                if let Some(target_base) = target_path.file_name() {
                    let _ = fs::remove_file(&out_path);
                    #[cfg(unix)]
                    {
                        std::os::unix::fs::symlink(target_base, &out_path)
                            .map_err(|e| format!("{}: {e}", out_path.display()))?;
                    }
                }
            }
            continue;
        }

        if entry_type.is_file() {
            let mut out =
                File::create(&out_path).map_err(|e| format!("{}: {e}", out_path.display()))?;
            io::copy(&mut entry, &mut out).map_err(|e| format!("{}: {e}", out_path.display()))?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mode = entry.header().mode().unwrap_or(0o644);
                let fname = file_name.to_string_lossy();
                let exec = (mode & 0o111 != 0)
                    || fname == SERVER_BIN_NAME
                    || fname == "ggml-rpc-server"
                    || fname == "rpc-server"
                    || fname.starts_with("lib")
                    || fname.contains(".so");
                let final_mode = if exec { 0o755 } else { 0o644 };
                let _ = fs::set_permissions(&out_path, fs::Permissions::from_mode(final_mode));
            }
        }
    }
    Ok(())
}

/// Safely unpack a `.zip` archive, flattening files into `dest_dir` and rejecting
/// any entry with an absolute path or `..`.
pub fn unpack_zip(archive_path: &Path, dest_dir: &Path) -> Result<(), String> {
    let file = File::open(archive_path).map_err(|e| format!("{}: {e}", archive_path.display()))?;
    let mut zip =
        zip::ZipArchive::new(BufReader::new(file)).map_err(|e| format!("{}: {e}", archive_path.display()))?;
    fs::create_dir_all(dest_dir).map_err(|e| format!("{}: {e}", dest_dir.display()))?;

    for i in 0..zip.len() {
        let mut entry = zip
            .by_index(i)
            .map_err(|e| format!("{}: {e}", archive_path.display()))?;
        let name = entry.name().replace('\\', "/");
        let rel_path = match validate_archive_entry_path(name.as_bytes()) {
            Ok(p) => p,
            Err(e) => {
                let _ = fs::remove_dir_all(dest_dir);
                return Err(e);
            }
        };
        if entry.is_dir() {
            continue;
        }
        let Some(file_name) = rel_path.file_name() else {
            continue;
        };
        let out_path = dest_dir.join(file_name);
        let mut out =
            File::create(&out_path).map_err(|e| format!("{}: {e}", out_path.display()))?;
        io::copy(&mut entry, &mut out).map_err(|e| format!("{}: {e}", out_path.display()))?;
    }
    Ok(())
}

/// Detect the backend and CMake flag for a from-source build (ADR 0024 §2), first match:
/// - `-DGGML_CUDA=ON` (`"cuda"`) if `nvcc` is on `PATH` (or `/opt/cuda/bin/nvcc`, `/usr/local/cuda/bin/nvcc`);
/// - `-DGGML_VULKAN=ON` (`"vulkan"`) if `glslc` is on `PATH` and `/usr/include/vulkan/vulkan.h` exists;
/// - `-DGGML_METAL=ON` (`"metal"`) on macOS;
/// - otherwise CPU (`"cpu"`, `None`).
pub fn detect_build_backend() -> (&'static str, Option<&'static str>) {
    let has_nvcc = find_in_path("nvcc").is_some()
        || Path::new("/opt/cuda/bin/nvcc").is_file()
        || Path::new("/usr/local/cuda/bin/nvcc").is_file();
    let has_glslc = find_in_path("glslc").is_some();
    let has_vulkan_h = Path::new("/usr/include/vulkan/vulkan.h").is_file();
    select_build_backend(has_nvcc, has_glslc, has_vulkan_h, cfg!(target_os = "macos"))
}

/// Pure decision helper for [`detect_build_backend`].
pub fn select_build_backend(
    has_nvcc: bool,
    has_glslc: bool,
    has_vulkan_header: bool,
    is_macos: bool,
) -> (&'static str, Option<&'static str>) {
    if has_nvcc {
        ("cuda", Some("-DGGML_CUDA=ON"))
    } else if has_glslc && has_vulkan_header {
        ("vulkan", Some("-DGGML_VULKAN=ON"))
    } else if is_macos {
        ("metal", Some("-DGGML_METAL=ON"))
    } else {
        ("cpu", None)
    }
}

/// Check that `git`, `cmake` and a C++ compiler (`c++`, `g++`, or `clang++`) are on `PATH`.
/// Fails with a message naming the missing tool.
pub fn check_build_tools() -> Result<(), String> {
    if find_in_path("git").is_none() {
        return Err("missing required build tool: git".into());
    }
    if find_in_path("cmake").is_none() {
        return Err("missing required build tool: cmake".into());
    }
    if find_in_path("c++").is_none()
        && find_in_path("g++").is_none()
        && find_in_path("clang++").is_none()
    {
        return Err("missing required build tool: C++ compiler (c++, g++, or clang++)".into());
    }
    Ok(())
}

fn find_in_path(bin: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(bin);
        if candidate.is_file() {
            return Some(candidate);
        }
        #[cfg(windows)]
        {
            let exe = dir.join(format!("{bin}.exe"));
            if exe.is_file() {
                return Some(exe);
            }
        }
    }
    None
}

/// Build `llama-server` from source following Unsloth's recipe (ADR 0024 §2):
/// 1. Clone (or reuse) `https://github.com/ggml-org/llama.cpp` at `LLAMA_CPP_TAG` into `<engine dir>/src/<tag>`.
/// 2. Configure with `-DBUILD_SHARED_LIBS=OFF -DLLAMA_CURL=OFF -DGGML_NATIVE=ON [<backend flag>]`.
/// 3. Build `--config Release -j <threads> --target llama-server`.
/// 4. Copy `build/bin/llama-server` into `<engine dir>/runtime/<tag>-<backend>/llama-server`.
pub fn build_runtime_from_source(
    dir: &EngineDir,
    hw: &HardwareInfo,
    on_line: &dyn Fn(&str),
) -> Result<LocatedRuntime, String> {
    check_build_tools()?;
    let tag = LLAMA_CPP_TAG;
    let (backend, backend_flag) = detect_build_backend();
    let src_dir = dir.src_dir(tag);

    if !src_dir.join("CMakeLists.txt").is_file() {
        if let Some(parent) = src_dir.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        let repo_url = "https://github.com/ggml-org/llama.cpp";
        on_line(&format!("cloning {repo_url} ({tag}) into {}", src_dir.display()));
        run_streaming(
            "git",
            &[
                "clone",
                "--depth",
                "1",
                "--branch",
                tag,
                repo_url,
                &src_dir.to_string_lossy(),
            ],
            on_line,
        )?;
    } else {
        on_line(&format!("reusing source checkout at {}", src_dir.display()));
    }

    let build_dir = src_dir.join("build");
    let mut cfg_args = vec![
        "-S".to_string(),
        src_dir.to_string_lossy().into_owned(),
        "-B".to_string(),
        build_dir.to_string_lossy().into_owned(),
        "-DBUILD_SHARED_LIBS=OFF".to_string(),
        "-DLLAMA_CURL=OFF".to_string(),
        "-DGGML_NATIVE=ON".to_string(),
    ];
    if let Some(flag) = backend_flag {
        cfg_args.push(flag.to_string());
    }
    let cfg_refs: Vec<&str> = cfg_args.iter().map(String::as_str).collect();
    on_line(&format!("configuring cmake ({backend})"));
    run_streaming("cmake", &cfg_refs, on_line)?;

    let threads = hw.cpu_logical_cores.max(1).to_string();
    let build_str = build_dir.to_string_lossy().into_owned();
    let build_args = [
        "--build",
        &build_str,
        "--config",
        "Release",
        "-j",
        &threads,
        "--target",
        "llama-server",
    ];
    on_line(&format!("building llama-server with {threads} threads"));
    run_streaming("cmake", &build_args, on_line)?;

    let built_bin = build_dir.join("bin").join(SERVER_BIN_NAME);
    if !built_bin.is_file() {
        return Err(format!(
            "build finished but {} was not found",
            built_bin.display()
        ));
    }

    let dest_dir = dir.runtime_dir(tag, backend);
    fs::create_dir_all(&dest_dir).map_err(|e| format!("{}: {e}", dest_dir.display()))?;
    let dest_bin = dir.runtime_bin(tag, backend);
    fs::copy(&built_bin, &dest_bin)
        .map_err(|e| format!("copy {} -> {}: {e}", built_bin.display(), dest_bin.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&dest_bin, fs::Permissions::from_mode(0o755));
    }
    on_line(&format!("installed {}", dest_bin.display()));

    Ok(LocatedRuntime {
        binary: dest_bin,
        lib_dir: Some(dest_dir),
        source: RuntimeSource::Installed,
        tag: Some(tag.to_string()),
        backend: Some(backend.to_string()),
    })
}

fn run_streaming(program: &str, args: &[&str], on_line: &dyn Fn(&str)) -> Result<(), String> {
    let mut cmd = Command::new(program);
    cmd.args(args)
        .env_clear()
        .envs(mn_pty::env::scrubbed_env())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("cannot start {program}: {e}"))?;

    let (tx, rx) = std::sync::mpsc::channel::<String>();
    for stream in [
        child.stdout.take().map(|s| Box::new(s) as Box<dyn Read + Send>),
        child.stderr.take().map(|s| Box::new(s) as Box<dyn Read + Send>),
    ]
    .into_iter()
    .flatten()
    {
        let tx = tx.clone();
        std::thread::spawn(move || {
            let mut r = BufReader::new(stream);
            loop {
                let mut buf = Vec::new();
                match r.read_until(b'\n', &mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        let line = String::from_utf8_lossy(&buf)
                            .trim_end_matches(['\r', '\n'])
                            .to_string();
                        if tx.send(line).is_err() {
                            break;
                        }
                    }
                }
            }
        });
    }
    drop(tx);

    for line in rx {
        on_line(&line);
    }

    let status = child
        .wait()
        .map_err(|e| format!("waiting for {program}: {e}"))?;
    if !status.success() {
        return Err(format!("{program} exited with {status}"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::write::GzEncoder;
    use flate2::Compression;
    use std::io::Write;

    /// Build a `.tar.gz` archive in memory from `(raw_path, content)` entries.
    /// Writes raw path bytes into the tar header so `../evil` can be embedded for testing.
    fn make_tar_gz(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut gz = GzEncoder::new(Vec::new(), Compression::default());
        {
            let mut tar_out = Vec::new();
            for &(path, data) in entries {
                let mut header = [0u8; 512];
                let path_bytes = path.as_bytes();
                header[..path_bytes.len()].copy_from_slice(path_bytes);
                // mode: 0000755\0
                header[100..108].copy_from_slice(b"0000755\0");
                // uid / gid: 0000000\0
                header[108..116].copy_from_slice(b"0000000\0");
                header[116..124].copy_from_slice(b"0000000\0");
                // size in octal (11 digits + NUL)
                let size_str = format!("{:011o}\0", data.len());
                header[124..136].copy_from_slice(size_str.as_bytes());
                // mtime
                header[136..148].copy_from_slice(b"00000000000\0");
                // checksum placeholder: 8 spaces
                header[148..156].copy_from_slice(b"        ");
                // typeflag: '0' (regular file)
                header[156] = b'0';
                // magic: "ustar\0" + version "00"
                header[257..263].copy_from_slice(b"ustar\0");
                header[263..265].copy_from_slice(b"00");

                let cksum: u32 = header.iter().map(|&b| b as u32).sum();
                let cksum_str = format!("{:06o}\0 ", cksum);
                header[148..156].copy_from_slice(cksum_str.as_bytes());

                tar_out.extend_from_slice(&header);
                tar_out.extend_from_slice(data);
                let pad = (512 - (data.len() % 512)) % 512;
                tar_out.extend(std::iter::repeat_n(0u8, pad));
            }
            // End-of-archive: two 512-byte zero blocks.
            tar_out.extend(std::iter::repeat_n(0u8, 1024));
            gz.write_all(&tar_out).unwrap();
        }
        gz.finish().unwrap()
    }

    #[test]
    fn unpack_flattens_nested_files_and_rejects_dotdot_evil() {
        let tmp = tempfile::tempdir().unwrap();
        let good_tgz = tmp.path().join("good.tar.gz");
        let bytes = make_tar_gz(&[
            ("build/bin/llama-server", b"#!/bin/sh\necho ok\n"),
            ("build/bin/libllama.so", b"shared-lib-llama"),
            ("build/lib/libggml.so", b"shared-lib-ggml"),
        ]);
        fs::write(&good_tgz, bytes).unwrap();

        let runtime_dir = tmp.path().join("runtime/b13044-vulkan");
        unpack_tar_gz(&good_tgz, &runtime_dir).unwrap();
        assert_eq!(
            fs::read(runtime_dir.join("llama-server")).unwrap(),
            b"#!/bin/sh\necho ok\n"
        );
        assert_eq!(
            fs::read(runtime_dir.join("libllama.so")).unwrap(),
            b"shared-lib-llama"
        );
        assert_eq!(
            fs::read(runtime_dir.join("libggml.so")).unwrap(),
            b"shared-lib-ggml"
        );

        // Now test an archive containing `../evil`: must fail and must not write outside dest.
        let evil_tgz = tmp.path().join("evil.tar.gz");
        let evil_bytes = make_tar_gz(&[
            ("build/bin/llama-server", b"binary"),
            ("../evil", b"pwned"),
        ]);
        fs::write(&evil_tgz, evil_bytes).unwrap();

        let evil_dest = tmp.path().join(" sub/dest");
        let res = unpack_tar_gz(&evil_tgz, &evil_dest);
        assert!(res.is_err(), "archive with ../evil must be rejected");
        assert!(!tmp.path().join("sub/evil").exists());
        assert!(!tmp.path().join("evil").exists());
    }

    #[test]
    fn locate_order_explicit_then_sidecar_then_installed() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = EngineDir::new(tmp.path().join("engine"));

        let installed = dir.runtime_bin(LLAMA_CPP_TAG, "vulkan");
        fs::create_dir_all(installed.parent().unwrap()).unwrap();
        fs::write(&installed, b"installed").unwrap();

        let sidecar_dir = tmp.path().join("sidecar");
        fs::create_dir_all(&sidecar_dir).unwrap();
        let sidecar_bin = sidecar_dir.join(SERVER_BIN_NAME);
        fs::write(&sidecar_bin, b"sidecar").unwrap();

        let explicit_bin = tmp.path().join("custom-llama-server");
        fs::write(&explicit_bin, b"explicit").unwrap();

        let mut settings = EngineSettings {
            server_path: Some(explicit_bin.clone()),
            ..Default::default()
        };

        // 1. Explicit wins over sidecar and installed.
        let loc1 = locate_runtime_with(&dir, &settings, None, Some(&sidecar_dir), LLAMA_CPP_TAG).unwrap();
        assert_eq!(loc1.source, RuntimeSource::Explicit);
        assert_eq!(loc1.binary, explicit_bin);

        // 2. Sidecar wins over installed when explicit is unset.
        settings.server_path = None;
        let loc2 = locate_runtime_with(&dir, &settings, None, Some(&sidecar_dir), LLAMA_CPP_TAG).unwrap();
        assert_eq!(loc2.source, RuntimeSource::Sidecar);
        assert_eq!(loc2.binary, sidecar_bin);

        // 3. Installed is used when neither explicit nor sidecar exists.
        let loc3 = locate_runtime_with(&dir, &settings, None, None, LLAMA_CPP_TAG).unwrap();
        assert_eq!(loc3.source, RuntimeSource::Installed);
        assert_eq!(loc3.binary, installed);
        assert_eq!(loc3.backend.as_deref(), Some("vulkan"));
    }

    #[test]
    fn backend_selection_for_download_and_build() {
        assert_eq!(
            select_build_backend(true, true, true, false),
            ("cuda", Some("-DGGML_CUDA=ON"))
        );
        assert_eq!(
            select_build_backend(false, true, true, false),
            ("vulkan", Some("-DGGML_VULKAN=ON"))
        );
        assert_eq!(
            select_build_backend(false, false, false, true),
            ("metal", Some("-DGGML_METAL=ON"))
        );
        assert_eq!(select_build_backend(false, true, false, false), ("cpu", None));
    }

    #[test]
    fn cuda_asset_names_and_download_backend_selection() {
        use crate::hw::{GpuInfo, GpuVendor};

        let nvidia_no_vulkan = HardwareInfo {
            gpus: vec![GpuInfo {
                name: "NVIDIA RTX 4090".into(),
                vendor: GpuVendor::Nvidia,
                vram_total_bytes: 24 * 1024 * 1024 * 1024,
                vram_free_bytes: 23 * 1024 * 1024 * 1024,
            }],
            ram_total_bytes: 64 * 1024 * 1024 * 1024,
            ram_available_bytes: 58 * 1024 * 1024 * 1024,
            cpu_logical_cores: 16,
            cpu_physical_cores: 8,
            vulkan_loader: false,
        };
        let nvidia_with_vulkan = HardwareInfo {
            vulkan_loader: true,
            ..nvidia_no_vulkan.clone()
        };
        let cpu_only = HardwareInfo {
            gpus: Vec::new(),
            vulkan_loader: false,
            ..nvidia_no_vulkan.clone()
        };

        // Auto chooses CUDA when NVIDIA GPU is detected and no Vulkan loader exists.
        assert_eq!(
            select_download_backend(&nvidia_no_vulkan, RuntimePreference::Auto),
            "cuda"
        );
        // Auto keeps Vulkan when the Vulkan loader exists.
        assert_eq!(
            select_download_backend(&nvidia_with_vulkan, RuntimePreference::Auto),
            "vulkan"
        );
        // Explicit RuntimePreference::Cuda always chooses CUDA.
        assert_eq!(
            select_download_backend(&nvidia_with_vulkan, RuntimePreference::Cuda),
            "cuda"
        );
        assert_eq!(
            select_download_backend(&cpu_only, RuntimePreference::Cuda),
            "cuda"
        );
        assert_eq!(
            select_download_backend(&cpu_only, RuntimePreference::Auto),
            "cpu"
        );

        let (backend, primary) = release_asset_for(
            "linux",
            "x86_64",
            &nvidia_no_vulkan,
            RuntimePreference::Auto,
            LLAMA_CPP_TAG,
        )
        .unwrap();
        assert_eq!(backend, "cuda");
        assert_eq!(
            primary,
            "llama-b13044-bin-ubuntu-cuda-12.8-x64.tar.gz"
        );
        assert_eq!(
            cudart_asset_for(LLAMA_CPP_TAG),
            "cudart-llama-b13044-bin-ubuntu-cuda-12.8-x64.tar.gz"
        );

        let (backend2, assets) = release_assets_for(
            "linux",
            "x86_64",
            &nvidia_no_vulkan,
            RuntimePreference::Auto,
            LLAMA_CPP_TAG,
        )
        .unwrap();
        assert_eq!(backend2, "cuda");
        assert_eq!(
            assets,
            vec![
                "llama-b13044-bin-ubuntu-cuda-12.8-x64.tar.gz".to_string(),
                "cudart-llama-b13044-bin-ubuntu-cuda-12.8-x64.tar.gz".to_string(),
            ]
        );
    }

    #[test]
    fn cuda_download_verifies_and_unpacks_both_archives_into_same_runtime_dir() {
        use crate::store::sha256_bytes;
        use std::io::{BufRead, BufReader};
        use std::net::TcpListener;

        let main_tgz = make_tar_gz(&[
            ("build/bin/llama-server", b"#!/bin/sh\necho cuda-server\n"),
            ("build/bin/ggml-rpc-server", b"#!/bin/sh\necho rpc-server\n"),
            ("build/bin/libggml-cuda.so", b"ggml-cuda-lib"),
        ]);
        let cudart_tgz = make_tar_gz(&[
            ("lib/libcudart.so.12", b"cudart-12-bytes"),
            ("lib/libcublas.so.12", b"cublas-12-bytes"),
        ]);
        let main_sha = sha256_bytes(&main_tgz);
        let cudart_sha = sha256_bytes(&cudart_tgz);

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut req_line = String::new();
                if reader.read_line(&mut req_line).is_err() || req_line.is_empty() {
                    continue;
                }
                loop {
                    let mut h = String::new();
                    if reader.read_line(&mut h).is_err() || h.trim().is_empty() {
                        break;
                    }
                }
                let path = req_line.split_whitespace().nth(1).unwrap_or("/");
                let mut s = stream;
                if path == "/repos/ggml-org/llama.cpp/releases/tags/b13044" {
                    let body = serde_json::json!({
                        "assets": [
                            {
                                "name": "llama-b13044-bin-ubuntu-cuda-12.8-x64.tar.gz",
                                "digest": format!("sha256:{main_sha}")
                            },
                            {
                                "name": "cudart-llama-b13044-bin-ubuntu-cuda-12.8-x64.tar.gz",
                                "digest": format!("sha256:{cudart_sha}")
                            }
                        ]
                    })
                    .to_string();
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = s.write_all(resp.as_bytes());
                } else if path == "/b13044/llama-b13044-bin-ubuntu-cuda-12.8-x64.tar.gz" {
                    let hdr = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        main_tgz.len()
                    );
                    let _ = s.write_all(hdr.as_bytes());
                    let _ = s.write_all(&main_tgz);
                } else if path == "/b13044/cudart-llama-b13044-bin-ubuntu-cuda-12.8-x64.tar.gz" {
                    let hdr = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        cudart_tgz.len()
                    );
                    let _ = s.write_all(hdr.as_bytes());
                    let _ = s.write_all(&cudart_tgz);
                } else {
                    let _ = s.write_all(
                        b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    );
                }
            }
        });

        let tmp = tempfile::tempdir().unwrap();
        let dir = EngineDir::new(tmp.path());
        let hw = HardwareInfo {
            gpus: Vec::new(),
            ram_total_bytes: 0,
            ram_available_bytes: 0,
            cpu_logical_cores: 4,
            cpu_physical_cores: 4,
            vulkan_loader: false,
        };
        let base = format!("http://{addr}");
        let located = download_runtime_from(
            &dir,
            &hw,
            RuntimePreference::Cuda,
            LLAMA_CPP_TAG,
            &base,
            &base,
            &|_| {},
        )
        .unwrap();

        assert_eq!(located.backend.as_deref(), Some("cuda"));
        let cuda_dir = dir.runtime_dir(LLAMA_CPP_TAG, "cuda");
        assert!(cuda_dir.join("llama-server").is_file());
        assert!(cuda_dir.join("ggml-rpc-server").is_file());
        assert!(cuda_dir.join("libggml-cuda.so").is_file());
        assert!(cuda_dir.join("libcudart.so.12").is_file());
        assert!(cuda_dir.join("libcublas.so.12").is_file());
    }
}
