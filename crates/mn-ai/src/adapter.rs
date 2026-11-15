//! Adapter exposing the pool to `mn-template`'s `{{ ai.prompt(...) }}` hook.

use std::sync::Arc;

use mn_template::{AiProvider, AiRequest, AiResponse};
use tokio::runtime::Handle;
use tokio_util::sync::CancellationToken;

use crate::pool::{collect, Pool};
use crate::types::{ChatRequest, DestinationClass, Message};

/// Blocking [`AiProvider`] over the async [`Pool`].
///
/// `complete` uses `Handle::block_on`, so it must be called from a thread that
/// is not driving the runtime (e.g. inside `tokio::task::spawn_blocking`).
pub struct PoolAiProvider {
    pool: Arc<Pool>,
    handle: Handle,
    /// Registry reference used when the template does not name a model.
    default_model: String,
    /// Template prompts may embed project files, so default to local-only.
    destination_class: DestinationClass,
}

impl PoolAiProvider {
    pub fn new(pool: Arc<Pool>, handle: Handle, default_model: impl Into<String>) -> Self {
        Self { pool, handle, default_model: default_model.into(), destination_class: DestinationClass::Local }
    }

    pub fn with_destination_class(mut self, c: DestinationClass) -> Self {
        self.destination_class = c;
        self
    }
}

impl AiProvider for PoolAiProvider {
    fn name(&self) -> &str {
        "mn-ai"
    }

    fn complete(&self, req: &AiRequest) -> Result<AiResponse, String> {
        let mut chat = ChatRequest::new(
            req.model.clone().unwrap_or_else(|| self.default_model.clone()),
            self.destination_class,
        );
        chat.max_tokens = req.max_tokens;
        chat.messages.push(Message::user(req.prompt.clone()));
        let pool = self.pool.clone();
        self.handle.block_on(async move {
            let stream = pool.chat(chat, CancellationToken::new()).await.map_err(|e| e.to_string())?;
            let c = collect(stream).await.map_err(|e| e.message)?;
            Ok(AiResponse {
                text: c.text,
                provider: c.credential.or(c.provider).unwrap_or_else(|| "mn-ai".into()),
            })
        })
    }
}
