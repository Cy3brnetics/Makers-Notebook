//! Phase 8b: AI providers, model registry, account pool with failover, budget.
//!
//! Policy: API keys and local endpoints only. No consumer-subscription pooling
//! or OAuth token reuse. Model names live in the registry, never in code.

pub mod adapter;
pub mod anthropic;
pub mod budget;
pub mod clock;
pub mod openai;
pub mod pool;
pub mod provider;
pub mod ratelimit;
pub mod registry;
pub mod secrets;
pub mod sse;
pub mod types;

pub use adapter::PoolAiProvider;
pub use budget::{Budget, BudgetLimits, BudgetStatus, LedgerEntry};
pub use clock::{Clock, ManualClock, SystemClock};
pub use pool::{collect, Collected, CredentialConfig, CredentialStatus, FallbackStep, Pool, PoolConfig, ToolCall};
pub use provider::{
    build_provider, classify_url, ChatResponse, DiscoveredModel, Provider, ProviderConfig, ProviderKind,
};
pub use ratelimit::RateLimitInfo;
pub use registry::{AliasDef, Capability, ModelEntry, Registry, Tier};
pub use secrets::{EnvSecretResolver, MapSecretResolver, SecretResolver};
pub use types::*;
