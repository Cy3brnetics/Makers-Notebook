//! Node lease policy and expiry evaluation (ADR 0025 §§ 1, 7).

use crate::node::Node;
use serde::{Deserialize, Serialize};

/// Milliseconds in one hour.
pub const HOUR_MS: u64 = 3_600_000;

/// Supported duration presets in hours (1, 4, or 12 hours).
pub const LEASE_PRESET_HOURS: &[u64] = &[1, 4, 12];

fn default_on_app_exit() -> bool {
    true
}

/// Lease governing when a cluster node is automatically torn down (ADR 0025 §7).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lease {
    /// Epoch timestamp in milliseconds when the lease expires, or `None` for
    /// "until I close the app".
    #[serde(default)]
    pub until_ms: Option<u64>,
    /// Whether the node must be torn down when Maker's Notebook exits.
    #[serde(default = "default_on_app_exit")]
    pub on_app_exit: bool,
}

impl Default for Lease {
    fn default() -> Self {
        Self::until_app_exit()
    }
}

impl Lease {
    /// Default lease: active until the user closes the application.
    pub fn until_app_exit() -> Self {
        Self {
            until_ms: None,
            on_app_exit: true,
        }
    }

    /// Create a time-bounded lease expiring `duration_ms` after `now_ms`.
    pub fn for_duration_ms(now_ms: u64, duration_ms: u64, on_app_exit: bool) -> Self {
        Self {
            until_ms: Some(now_ms.saturating_add(duration_ms)),
            on_app_exit,
        }
    }

    /// Create a time-bounded lease expiring `hours` after `now_ms`.
    pub fn for_hours(now_ms: u64, hours: u64, on_app_exit: bool) -> Self {
        Self::for_duration_ms(now_ms, hours.saturating_mul(HOUR_MS), on_app_exit)
    }

    /// True if the lease has a deadline and `now_ms` has reached or passed it.
    pub fn is_expired(&self, now_ms: u64) -> bool {
        self.until_ms.is_some_and(|until| now_ms >= until)
    }

    /// Remaining milliseconds before expiry, or `None` if the lease has no deadline.
    pub fn remaining_ms(&self, now_ms: u64) -> Option<u64> {
        self.until_ms.map(|until| until.saturating_sub(now_ms))
    }

    /// True when the node should be torn down on application exit.
    pub fn should_teardown_on_exit(&self) -> bool {
        self.on_app_exit
    }
}

/// Return the ids of all nodes whose lease has expired at `now_ms`.
pub fn expired_node_ids(nodes: &[Node], now_ms: u64) -> Vec<String> {
    nodes
        .iter()
        .filter(|n| n.lease.is_expired(now_ms))
        .map(|n| n.id.clone())
        .collect()
}

/// Return the ids of all nodes that should be torn down when the app exits.
pub fn exit_teardown_node_ids(nodes: &[Node], now_ms: u64) -> Vec<String> {
    nodes
        .iter()
        .filter(|n| n.lease.should_teardown_on_exit() || n.lease.is_expired(now_ms))
        .map(|n| n.id.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::node::{Node, Transport};

    fn sample_node(id: &str, lease: Lease) -> Node {
        Node {
            id: id.into(),
            name: id.into(),
            host_profile_id: format!("h-{id}"),
            transport: Transport::Ssh,
            agent_port: 39290,
            install_dir: "~/.local/share/makers-notebook-node".into(),
            lease,
            probe: None,
            models_wanted: Vec::new(),
            rpc: false,
            key_path: None,
            wg_ip: None,
            wg_public_key: None,
            installed: true,
            gate_installed: false,
        }
    }

    #[test]
    fn default_lease_is_until_app_exit_and_never_time_expires() {
        let l = Lease::default();
        assert_eq!(l.until_ms, None);
        assert!(l.on_app_exit);
        assert!(!l.is_expired(0));
        assert!(!l.is_expired(u64::MAX));
        assert_eq!(l.remaining_ms(1_000), None);
        assert!(l.should_teardown_on_exit());
    }

    #[test]
    fn timed_lease_checks_expiry_and_remaining_ms() {
        let start = 1_700_000_000_000u64;
        let l = Lease::for_hours(start, 4, true);
        assert_eq!(l.until_ms, Some(start + 4 * HOUR_MS));
        assert!(!l.is_expired(start));
        assert!(!l.is_expired(start + 4 * HOUR_MS - 1));
        assert_eq!(l.remaining_ms(start + HOUR_MS), Some(3 * HOUR_MS));
        assert!(l.is_expired(start + 4 * HOUR_MS));
        assert!(l.is_expired(start + 5 * HOUR_MS));
        assert_eq!(l.remaining_ms(start + 5 * HOUR_MS), Some(0));
    }

    #[test]
    fn filters_expired_and_exit_teardown_nodes() {
        let now = 10_000_000u64;
        let nodes = vec![
            sample_node("n1", Lease::until_app_exit()),
            sample_node("n2", Lease::for_duration_ms(now, 60_000, false)),
            sample_node("n3", Lease { until_ms: Some(now - 1), on_app_exit: false }),
            sample_node("n4", Lease { until_ms: Some(now), on_app_exit: true }),
        ];
        assert_eq!(expired_node_ids(&nodes, now), vec!["n3", "n4"]);
        assert_eq!(exit_teardown_node_ids(&nodes, now), vec!["n1", "n3", "n4"]);
    }
}
