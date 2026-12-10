//! Built-in local model engine (`mn-engine`, ADR 0024): runs local GGUF models
//! out of process with `llama-server`, without requiring LM Studio or Ollama.
//!
//! - [`catalog`]: embedded Unsloth GGUF catalog (`catalog.json`) and sampling priority.
//! - [`gguf`]: GGUF v2/v3 header and key-value metadata reader.
//! - [`hw`]: host GPU (NVIDIA, AMD sysfs, Apple Silicon), RAM, CPU and Vulkan probe.
//! - [`fit`]: KV cache memory sizing and hardware fit verdicts (`gpu`, `split`, `cpu`, `too_big`).
//! - [`store`]: `<engine dir>/models/index.json`, resumable Hugging Face downloads,
//!   cache import scanner (LM Studio, Hugging Face hub, llama.cpp), and deletion.
//! - [`runtime`]: `llama-server` binary locator, prebuilt downloader + safe archive
//!   unpacker, and Unsloth from-source CMake builder.
//! - [`server`]: pure `llama-server` argument builder and child process supervisor.
//! - [`settings`]: `<engine dir>/settings.json` persistence.
//! - [`library`]: model libraries on any drive (`libraries.json`, in-place index,
//!   offline/online by volume UUID, verified copy/move between libraries).
//! - [`drive`]: mountinfo + `lsblk` drive classification (NVMe/SSD/HDD/USB/network).
//! - [`bench`]: quick uncached drive read benchmark (and opt-in write test).
//! - [`runplan`]: mmap / no-mmap / mlock / GPU layers / MoE expert offload
//!   choice per drive and hardware, verified against `llama-server --help`.
//! - [`agent`]: cluster node agent HTTP server and `/v1/*` reverse proxy (ADR 0025 §3).
//! - [`rpc`]: `ggml-rpc-server` locator and child process supervisor (ADR 0025 §6).
//! - `gate` (Linux): spawn-only SSH forced command, its worker and admin verbs
//!   (`crates/mn-cluster/SPAWN.md`).
//! - [`integrity`]: immutable core: verified weights are hashed and made
//!   read-only, checked before every load (refused when changed until the user
//!   re-approves), and engine/model folders are never writable by tools or agents.

pub mod agent;
pub mod bench;
pub mod catalog;
pub mod drive;
pub mod fit;
#[cfg(target_os = "linux")]
pub mod gate;
pub mod gguf;
pub mod hw;
pub mod integrity;
pub mod library;
pub mod rpc;
pub mod runplan;
pub mod runtime;
pub mod server;
pub mod settings;
pub mod store;

pub use catalog::{CatalogEntry, CatalogTag, Sampling};
pub use fit::{FitEstimate, FitVerdict};
pub use gguf::{GgufMetadata, GgufSampling};
pub use hw::{GpuInfo, GpuVendor, HardwareInfo};
pub use rpc::{RpcStatus, RpcSupervisor, DEFAULT_RPC_HOST, DEFAULT_RPC_PORT};
pub use runtime::{LocatedRuntime, RuntimeSource, LLAMA_CPP_TAG};
pub use server::{ServerArgsSpec, ServerStatus, ServerSupervisor};
pub use settings::{EngineSettings, RuntimePreference, SamplingOverride};
pub use store::{ImportCandidate, ModelEntry, ModelSource, ScanRoots};

use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Directory layout for the built-in model engine (`<data dir>/dev.makersnotebook.app/engine`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineDir {
    pub root: PathBuf,
}

impl EngineDir {
    /// Wrap an explicit engine root directory.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// Resolve the default engine directory: `<data dir>/dev.makersnotebook.app/engine`,
    /// where `<data dir>` is `dirs::data_dir()` (honours `XDG_DATA_HOME`).
    pub fn default_dir() -> Result<Self, String> {
        let base = dirs::data_dir()
            .ok_or_else(|| "cannot determine user data directory (dirs::data_dir)".to_string())?;
        Ok(Self::new(base.join("dev.makersnotebook.app").join("engine")))
    }

    /// Root `<engine dir>` path.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// `<engine dir>/models`.
    pub fn models_dir(&self) -> PathBuf {
        self.root.join("models")
    }

    /// `<engine dir>/models/index.json`.
    pub fn models_index(&self) -> PathBuf {
        self.models_dir().join("index.json")
    }

    /// `<engine dir>/models/<rel>`.
    pub fn model_path(&self, rel: impl AsRef<Path>) -> PathBuf {
        self.models_dir().join(rel)
    }

    /// `<engine dir>/runtime`.
    pub fn runtime_root(&self) -> PathBuf {
        self.root.join("runtime")
    }

    /// `<engine dir>/runtime/<tag>-<backend>`.
    pub fn runtime_dir(&self, tag: &str, backend: &str) -> PathBuf {
        self.runtime_root().join(format!("{tag}-{backend}"))
    }

    /// `<engine dir>/runtime/<tag>-<backend>/llama-server` (`.exe` on Windows).
    pub fn runtime_bin(&self, tag: &str, backend: &str) -> PathBuf {
        self.runtime_dir(tag, backend).join(runtime::SERVER_BIN_NAME)
    }

    /// `<engine dir>/src`.
    pub fn src_root(&self) -> PathBuf {
        self.root.join("src")
    }

    /// `<engine dir>/src/<tag>`.
    pub fn src_dir(&self, tag: &str) -> PathBuf {
        self.src_root().join(tag)
    }

    /// `<engine dir>/run`.
    pub fn run_dir(&self) -> PathBuf {
        self.root.join("run")
    }

    /// `<engine dir>/run/api-key`.
    pub fn api_key_file(&self) -> PathBuf {
        self.run_dir().join("api-key")
    }

    /// `<engine dir>/run/server.log`.
    pub fn server_log(&self) -> PathBuf {
        self.run_dir().join("server.log")
    }

    /// `<engine dir>/settings.json`.
    pub fn settings_file(&self) -> PathBuf {
        self.root.join("settings.json")
    }
}

/// Milliseconds since the Unix epoch.
pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Format a byte slice as lowercase hexadecimal.
pub fn hex_encode(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut s, "{b:02x}");
    }
    s
}

/// Compute `(file_size_bytes, sha256_lowercase_hex)` for `path` by streaming.
pub fn sha256_file(path: &Path) -> Result<(u64, String), String> {
    let mut file = File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        total += n as u64;
    }
    Ok((total, hex_encode(&hasher.finalize())))
}
