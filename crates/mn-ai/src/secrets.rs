//! Secret resolution. Pool config only stores references; the app backs this
//! trait with `mn-keyvault` or the OS keychain.

use std::collections::HashMap;

pub trait SecretResolver: Send + Sync {
    /// Resolve a non-secret handle to the API key. Never log the result.
    fn resolve(&self, secret_ref: &str) -> Result<String, String>;
}

/// `env:NAME` handles read from the environment (dev / CI use).
pub struct EnvSecretResolver;

impl SecretResolver for EnvSecretResolver {
    fn resolve(&self, secret_ref: &str) -> Result<String, String> {
        let name = secret_ref.strip_prefix("env:").ok_or("unsupported secret reference")?;
        std::env::var(name).map_err(|_| format!("environment variable {name} not set"))
    }
}

/// In-memory resolver (tests).
#[derive(Default)]
pub struct MapSecretResolver(pub HashMap<String, String>);

impl SecretResolver for MapSecretResolver {
    fn resolve(&self, secret_ref: &str) -> Result<String, String> {
        self.0.get(secret_ref).cloned().ok_or_else(|| format!("unknown secret {secret_ref}"))
    }
}
