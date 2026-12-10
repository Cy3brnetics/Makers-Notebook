//! Engine settings stored in `<engine dir>/settings.json` (ADR 0024 §8).

use crate::runplan::RunOverrides;
use crate::EngineDir;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

/// Default loopback port for `llama-server`.
pub const DEFAULT_PORT: u16 = 39281;

fn default_port() -> u16 {
    DEFAULT_PORT
}

/// Preferred runtime backend (`"auto" | "vulkan" | "cpu" | "cuda"`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuntimePreference {
    #[default]
    Auto,
    Vulkan,
    Cpu,
    Cuda,
}

impl RuntimePreference {
    /// Lowercase string identifier.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Vulkan => "vulkan",
            Self::Cpu => "cpu",
            Self::Cuda => "cuda",
        }
    }
}

/// Per-model partial sampling override saved by the user.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SamplingOverride {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temp: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub top_p: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub top_k: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_p: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub presence_penalty: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repeat_penalty: Option<f32>,
}

/// Persisted engine configuration (`<engine dir>/settings.json`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EngineSettings {
    #[serde(default = "default_port")]
    pub port: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_path: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ctx: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub threads: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_start_model: Option<String>,
    #[serde(default)]
    pub sampling_overrides: BTreeMap<String, SamplingOverride>,
    #[serde(default)]
    pub runtime: RuntimePreference,
    /// Let thinking models reason before answering. Off by default: on modest
    /// GPUs a long hidden reasoning pass costs minutes, and the catalog's
    /// sampling values are Unsloth's non-thinking (instruct) settings.
    #[serde(default)]
    pub thinking: bool,
    /// Remote `ggml-rpc-server` endpoints (`host:port`) for pooled VRAM (ADR 0025 §6).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rpc_servers: Vec<String>,
    /// Per-model run-time overrides (load mode, GPU layers, MoE expert offload).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub run_overrides: BTreeMap<String, RunOverrides>,
}

impl Default for EngineSettings {
    fn default() -> Self {
        Self {
            port: DEFAULT_PORT,
            server_path: None,
            ctx: None,
            threads: None,
            auto_start_model: None,
            sampling_overrides: BTreeMap::new(),
            runtime: RuntimePreference::Auto,
            thinking: false,
            rpc_servers: Vec::new(),
            run_overrides: BTreeMap::new(),
        }
    }
}

impl EngineSettings {
    /// Load `<engine dir>/settings.json`, returning [`EngineSettings::default`] when the file is absent.
    pub fn load(dir: &EngineDir) -> Result<Self, String> {
        let path = dir.settings_file();
        if !path.exists() {
            return Ok(Self::default());
        }
        let bytes = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        serde_json::from_slice(&bytes).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// Atomically write `<engine dir>/settings.json`.
    pub fn save(&self, dir: &EngineDir) -> Result<(), String> {
        let path = dir.settings_file();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        let json = serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?;
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, &json).map_err(|e| format!("{}: {e}", tmp.display()))?;
        std::fs::rename(&tmp, &path).map_err(|e| format!("{}: {e}", path.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_round_trip_and_defaults() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = EngineDir::new(tmp.path());

        let initial = EngineSettings::load(&dir).unwrap();
        assert_eq!(initial, EngineSettings::default());
        assert_eq!(initial.port, 39281);
        assert_eq!(initial.runtime, RuntimePreference::Auto);

        let mut custom = EngineSettings {
            port: 41000,
            server_path: Some(PathBuf::from("/opt/llama/bin/llama-server")),
            ctx: Some(16384),
            threads: Some(8),
            auto_start_model: Some("Qwen3.5-4B:UD-Q4_K_XL".into()),
            sampling_overrides: BTreeMap::new(),
            runtime: RuntimePreference::Vulkan,
            thinking: true,
            rpc_servers: vec!["127.0.0.1:50052".into(), "10.77.0.2:50052".into()],
            run_overrides: BTreeMap::new(),
        };
        custom.sampling_overrides.insert(
            "Qwen3.5-4B:UD-Q4_K_XL".into(),
            SamplingOverride {
                temp: Some(0.4),
                top_p: None,
                top_k: Some(40),
                min_p: Some(0.05),
                presence_penalty: Some(1.2),
                repeat_penalty: None,
            },
        );

        custom.run_overrides.insert(
            "Qwen3-Coder-30B-A3B:UD-Q4_K_XL".into(),
            crate::runplan::RunOverrides {
                load_mode: Some(crate::runplan::LoadMode::NoMmap),
                gpu_layers: Some("20".into()),
                n_cpu_moe: Some(12),
                cpu_moe: None,
            },
        );
        custom.save(&dir).unwrap();
        let loaded = EngineSettings::load(&dir).unwrap();
        assert_eq!(loaded, custom);
    }
}
