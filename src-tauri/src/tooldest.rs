//! Which kind of model a tool call is for, as seen by tool handlers.
//!
//! The chat loop knows whether the model is local or cloud; tool handlers
//! (wiki, symbol index) need it to drop local-only content for cloud models.
//! The gateway runs a handler synchronously on the thread that called it, so
//! the chat router sets a thread-local around `Gateway::call_with`. Calls
//! that did not come from the chat loop (external MCP clients such as Claude
//! Code) see `cloud = true`: the safe default.

use std::cell::Cell;

thread_local! {
    static CLOUD: Cell<Option<bool>> = const { Cell::new(None) };
}

/// Run `f` with the destination set for tool handlers on this thread.
pub fn with_cloud<R>(cloud: bool, f: impl FnOnce() -> R) -> R {
    let prev = CLOUD.with(|c| c.replace(Some(cloud)));
    let out = f();
    CLOUD.with(|c| c.set(prev));
    out
}

/// True unless the current call is known to be for a local model.
pub fn is_cloud() -> bool {
    CLOUD.with(|c| c.get()).unwrap_or(true)
}

#[cfg(test)]
mod tests {
    #[test]
    fn defaults_to_cloud_and_restores() {
        assert!(super::is_cloud());
        let inner = super::with_cloud(false, || (super::is_cloud(), super::with_cloud(true, super::is_cloud)));
        assert_eq!(inner, (false, true));
        assert!(super::is_cloud());
    }
}
