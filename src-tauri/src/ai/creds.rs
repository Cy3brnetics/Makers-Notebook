//! Credentials for AI providers (Phase 8c).
//!
//! API keys are stored **only** inside the encrypted Response Vault, as one
//! record holding a `credential id -> key` map. `.maker/ai/pool.json` keeps
//! the non-secret reference `vault:<credential id>`. Consequences, stated
//! plainly:
//!
//! - cloud providers need the vault unlocked (the idle auto-lock applies, and
//!   AI use counts as activity); local endpoints without a key never do;
//! - the pointer to the credentials record lives in the app data dir
//!   (`ai/credentials.ref`, a random record id, not a secret) so the
//!   retention purge can skip that record;
//! - keys are plain `String`s in memory while in use (no zeroizing).
//!
//! Only API keys and local endpoints are supported. Consumer-subscription
//! (Pro/Max/Plus) OAuth tokens are never accepted.

use mn_ai::SecretResolver;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Minimal view of the Response Vault. The app implements it over `SecureState`;
/// tests use a real `mn_vault::Vault` in a temp dir.
pub trait SecretVault: Send + Sync {
    /// A vault exists on disk.
    fn configured(&self) -> bool;
    fn unlocked(&self) -> bool;
    fn put(&self, bytes: &[u8]) -> Result<String, String>;
    fn get(&self, id: &str) -> Result<Vec<u8>, String>;
    fn delete(&self, id: &str) -> Result<(), String>;
    /// Record ids, oldest first.
    fn list(&self) -> Result<Vec<String>, String>;
}

pub const LOCKED_MSG: &str = "the Response Vault is locked: unlock it (or set it up) to use stored API keys";

#[derive(Default, Serialize, Deserialize)]
struct KeyBlob {
    kind: String,
    #[serde(default)]
    keys: BTreeMap<String, String>,
}

/// Where the pointer to the credentials record lives.
pub fn ref_path(data_dir: &Path) -> PathBuf {
    data_dir.join("ai").join("credentials.ref")
}

/// Record ids the retention purge must not delete.
pub fn protected_record_ids(data_dir: &Path) -> Vec<String> {
    std::fs::read_to_string(ref_path(data_dir)).map(|s| vec![s.trim().to_string()]).unwrap_or_default()
}

pub struct CredStore {
    vault: Arc<dyn SecretVault>,
    ref_path: PathBuf,
    engine_key_path: PathBuf,
    cluster_dir: PathBuf,
}

impl CredStore {
    pub fn new(vault: Arc<dyn SecretVault>, data_dir: &Path) -> Self {
        Self {
            vault,
            ref_path: ref_path(data_dir),
            engine_key_path: data_dir.join("engine").join("run").join("api-key"),
            cluster_dir: data_dir.join("cluster"),
        }
    }

    fn record_id(&self) -> Option<String> {
        std::fs::read_to_string(&self.ref_path).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
    }

    fn load(&self) -> Result<BTreeMap<String, String>, String> {
        if !self.vault.unlocked() {
            return Err(LOCKED_MSG.into());
        }
        let Some(id) = self.record_id() else { return Ok(BTreeMap::new()) };
        let bytes = self.vault.get(&id)?;
        let blob: KeyBlob = serde_json::from_slice(&bytes).map_err(|e| format!("credential record: {e}"))?;
        Ok(blob.keys)
    }

    fn save(&self, keys: BTreeMap<String, String>) -> Result<(), String> {
        let blob = KeyBlob { kind: "ai_credentials".into(), keys };
        let bytes = serde_json::to_vec(&blob).map_err(|e| e.to_string())?;
        let old = self.record_id();
        let new = self.vault.put(&bytes)?;
        if let Some(dir) = self.ref_path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let tmp = self.ref_path.with_extension("tmp");
        std::fs::write(&tmp, &new).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, &self.ref_path).map_err(|e| e.to_string())?;
        if let Some(o) = old {
            let _ = self.vault.delete(&o);
        }
        Ok(())
    }

    pub fn set(&self, id: &str, key: &str) -> Result<(), String> {
        let mut m = self.load()?;
        m.insert(id.to_string(), key.to_string());
        self.save(m)
    }

    /// Remove a key; returns whether one existed. Errors when the vault is locked.
    pub fn remove(&self, id: &str) -> Result<bool, String> {
        let mut m = self.load()?;
        let had = m.remove(id).is_some();
        if had {
            self.save(m)?;
        }
        Ok(had)
    }

    pub fn get(&self, id: &str) -> Result<String, String> {
        self.load()?.remove(id).ok_or_else(|| format!("no stored key for credential '{id}'"))
    }
}

/// `vault:<id>` handles resolve through the vault, `engine:session` through
/// `<engine dir>/run/api-key`, `cluster:<node id>` through
/// `<app data>/cluster/<node id>.token`, `env:NAME` through the environment (dev/CI).
pub struct Resolver(pub Arc<CredStore>);

impl SecretResolver for Resolver {
    fn resolve(&self, secret_ref: &str) -> Result<String, String> {
        if secret_ref == "engine:session" {
            let key = std::fs::read_to_string(&self.0.engine_key_path)
                .map_err(|e| format!("{}: {e}", self.0.engine_key_path.display()))?;
            let trimmed = key.trim().to_string();
            if trimmed.is_empty() {
                return Err("engine session API key file is empty".into());
            }
            return Ok(trimmed);
        }
        if let Some(node_id) = secret_ref.strip_prefix("cluster:") {
            let id = node_id.trim();
            if id.is_empty() || id.contains('/') || id.contains('\\') || id.contains("..") {
                return Err(format!("invalid cluster token reference '{secret_ref}'"));
            }
            let path = self.0.cluster_dir.join(format!("{id}.token"));
            let key = std::fs::read_to_string(&path)
                .map_err(|e| format!("{}: {e}", path.display()))?;
            let trimmed = key.trim().to_string();
            if trimmed.is_empty() {
                return Err(format!("cluster token file {} is empty", path.display()));
            }
            return Ok(trimmed);
        }
        if let Some(id) = secret_ref.strip_prefix("mem:") {
            return mem_secret(id).ok_or_else(|| format!("the in-memory token '{id}' is gone (the worker was stopped or the app restarted)"));
        }
        if let Some(id) = secret_ref.strip_prefix("vault:") {
            return self.0.get(id);
        }
        mn_ai::EnvSecretResolver.resolve(secret_ref)
    }
}

/// Reject strings that look like consumer-subscription OAuth tokens.
pub fn validate_api_key(key: &str) -> Result<(), String> {
    let k = key.trim();
    if k.is_empty() {
        return Err("the API key is empty".into());
    }
    if k.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("API keys cannot contain whitespace".into());
    }
    if k.starts_with("sk-ant-oat") || k.to_ascii_lowercase().starts_with("bearer ") || k.starts_with("eyJ") {
        return Err("this looks like a subscription or OAuth token. Only API keys are supported: consumer subscriptions are never pooled or reused".into());
    }
    Ok(())
}

// ------------------------------------------------------------------ presets

#[derive(Debug, Clone, Serialize)]
pub struct Preset {
    pub id: &'static str,
    pub label: &'static str,
    pub kind: mn_ai::ProviderKind,
    pub base_url: Option<&'static str>,
    pub needs_key: bool,
    /// The user must supply the base URL.
    pub custom_url: bool,
}

pub const PRESETS: &[Preset] = &[
    Preset { id: "ollama", label: "Ollama (localhost)", kind: mn_ai::ProviderKind::OpenaiCompat, base_url: Some("http://localhost:11434/v1"), needs_key: false, custom_url: false },
    Preset { id: "lmstudio", label: "LM Studio (localhost)", kind: mn_ai::ProviderKind::OpenaiCompat, base_url: Some("http://localhost:1234/v1"), needs_key: false, custom_url: false },
    Preset { id: "llamacpp", label: "llama.cpp server (localhost)", kind: mn_ai::ProviderKind::OpenaiCompat, base_url: Some("http://localhost:8080/v1"), needs_key: false, custom_url: false },
    Preset { id: "engine", label: "Built-in engine (localhost)", kind: mn_ai::ProviderKind::OpenaiCompat, base_url: Some("http://127.0.0.1:39281/v1"), needs_key: true, custom_url: false },
    Preset { id: "custom", label: "OpenAI-compatible (custom URL)", kind: mn_ai::ProviderKind::OpenaiCompat, base_url: None, needs_key: false, custom_url: true },
    Preset { id: "openai", label: "OpenAI", kind: mn_ai::ProviderKind::OpenaiCompat, base_url: Some("https://api.openai.com/v1"), needs_key: true, custom_url: false },
    Preset { id: "anthropic", label: "Anthropic", kind: mn_ai::ProviderKind::Anthropic, base_url: Some("https://api.anthropic.com/v1"), needs_key: true, custom_url: false },
    Preset { id: "openrouter", label: "OpenRouter", kind: mn_ai::ProviderKind::OpenaiCompat, base_url: Some("https://openrouter.ai/api/v1"), needs_key: true, custom_url: false },
];

pub fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 48 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

// ------------------------------------------------- memory-only secrets

/// Tokens that must never touch the disk (spawned cluster workers). Lost on
/// exit, which is what we want: the worker's lease ends anyway.
static MEM_SECRETS: std::sync::Mutex<Option<std::collections::HashMap<String, zeroize::Zeroizing<String>>>> = std::sync::Mutex::new(None);

pub fn mem_secret_set(id: &str, value: &str) {
    MEM_SECRETS.lock().unwrap().get_or_insert_with(Default::default).insert(id.to_string(), zeroize::Zeroizing::new(value.to_string()));
}

pub fn mem_secret_remove(id: &str) {
    if let Some(m) = MEM_SECRETS.lock().unwrap().as_mut() {
        m.remove(id);
    }
}

fn mem_secret(id: &str) -> Option<String> {
    MEM_SECRETS.lock().unwrap().as_ref()?.get(id).map(|z| z.to_string())
}
