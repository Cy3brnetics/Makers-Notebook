//! Confirmation tokens for destructive actions. The UI asks for a token
//! (after the person typed the target's name where required), then passes
//! it with the action. Tokens are random, bound to (host, action, target),
//! single-use and expire after two minutes.

use crate::error::{Result, SquirrelError};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub const TTL: Duration = Duration::from_secs(120);

/// Actions whose confirmation requires typing the target's name.
pub fn needs_typing(action: &str) -> bool {
    matches!(action, "container.kill" | "container.remove" | "stack.down" | "volume.remove" | "network.remove" | "volume.restore_overwrite")
}

/// Every action that needs a token.
pub const ACTIONS: &[&str] = &[
    "container.kill",
    "container.remove",
    "container.exec",
    "stack.down",
    "image.remove",
    "volume.remove",
    "volume.restore_overwrite",
    "network.remove",
    "compose.write",
    "cleanup.execute",
];

pub fn summary(action: &str, target: &str) -> String {
    match action {
        "container.kill" => format!("Kill container {target} (no graceful shutdown)"),
        "container.remove" => format!("Remove container {target}"),
        "container.exec" => format!("Open a shell inside {target}"),
        "stack.down" => format!("Stop and remove the containers and networks of stack {target}"),
        "image.remove" => format!("Remove image {target}"),
        "volume.remove" => format!("Delete volume {target} and all its data"),
        "volume.restore_overwrite" => format!("Restore into the existing volume {target}, overwriting files in it"),
        "network.remove" => format!("Remove network {target}"),
        "compose.write" => format!("Overwrite {target}"),
        "cleanup.execute" => "Remove the selected items of this cleanup plan".to_string(),
        _ => format!("{action} {target}"),
    }
}

struct Pending {
    host: String,
    action: String,
    target: String,
    at: Instant,
}

#[derive(Default)]
pub struct Confirms {
    map: Mutex<HashMap<String, Pending>>,
}

impl Confirms {
    pub fn issue(&self, host: &str, action: &str, target: &str, typed: Option<&str>) -> Result<String> {
        if !ACTIONS.contains(&action) {
            return Err(SquirrelError::invalid(format!("{action} does not take a confirmation")));
        }
        if needs_typing(action) && typed != Some(target) {
            return Err(SquirrelError::refused(format!("type the name {target:?} exactly to confirm")));
        }
        let token = uuid::Uuid::new_v4().to_string();
        let mut m = self.map.lock().unwrap();
        m.retain(|_, p| p.at.elapsed() < TTL);
        m.insert(token.clone(), Pending { host: host.into(), action: action.into(), target: target.into(), at: Instant::now() });
        Ok(token)
    }

    /// Consume a token; it must match host, action and target.
    pub fn take(&self, token: Option<&str>, host: &str, action: &str, target: &str) -> Result<()> {
        let missing = || SquirrelError::refused(format!("{} needs a confirmation from the UI (confirm token missing, expired or for another target)", summary(action, target)));
        let t = token.ok_or_else(missing)?;
        let mut m = self.map.lock().unwrap();
        let ok = m.get(t).is_some_and(|p| p.host == host && p.action == action && p.target == target && p.at.elapsed() < TTL);
        if !ok {
            return Err(missing());
        }
        m.remove(t);
        Ok(())
    }
}
