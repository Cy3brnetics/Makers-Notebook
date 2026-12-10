//! Health and alerts, non-AI: watch rules turn engine events into alerts
//! (exit, unhealthy, restart loop, OOM kill). Nothing is restarted unless
//! the person set the rule "restart once if unhealthy" — and then only
//! once until the container reports healthy again.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, VecDeque};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WatchRule {
    #[serde(default)]
    pub id: String,
    pub host: String,
    /// A container name, or `stack:<compose project>`.
    pub target: String,
    /// Which alerts; empty means all of exit, unhealthy, restart_loop, oom.
    #[serde(default)]
    pub kinds: Vec<String>,
    #[serde(default)]
    pub restart_once_if_unhealthy: bool,
}

impl WatchRule {
    pub fn matches(&self, host: &str, name: &str, project: Option<&str>) -> bool {
        self.host == host && (self.target == name || self.target.strip_prefix("stack:").is_some_and(|p| Some(p) == project))
    }
    pub fn wants(&self, kind: &str) -> bool {
        self.kinds.is_empty() || self.kinds.iter().any(|k| k == kind)
    }
}

/// Hosts to connect at app start so watch rules alert without the Squirrel
/// column being opened: every host that has at least one rule, once, in the
/// order `known` lists them. Rules for hosts that no longer exist (a deleted
/// SSH profile) are skipped.
pub fn autoconnect_hosts(rules: &[WatchRule], known: &[String]) -> Vec<String> {
    known.iter().filter(|h| rules.iter().any(|r| &r.host == *h)).cloned().collect()
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Alert {
    pub host: String,
    pub container: String,
    pub container_id: String,
    /// `exit`, `unhealthy`, `restart_loop`, `oom`
    pub kind: String,
    /// `info`, `warning`, `critical`
    pub severity: String,
    pub message: String,
    pub ts: i64,
}

pub const LOOP_COUNT: usize = 3;
pub const LOOP_WINDOW_S: i64 = 300;

#[derive(Default)]
struct PerContainer {
    starts: VecDeque<i64>,
    restarted_for_unhealthy: bool,
}

/// What to do for one event.
#[derive(Debug, Default)]
pub struct Decision {
    pub alerts: Vec<Alert>,
    /// Container id to restart under a "restart once if unhealthy" rule.
    pub restart: Option<String>,
}

#[derive(Default)]
pub struct Classifier {
    state: HashMap<String, PerContainer>,
}

impl Classifier {
    pub fn on_event(&mut self, host: &str, ev: &Value, rules: &[WatchRule]) -> Decision {
        let mut d = Decision::default();
        if ev.get("Type").and_then(Value::as_str) != Some("container") {
            return d;
        }
        let action = ev.get("Action").or_else(|| ev.get("status")).and_then(Value::as_str).unwrap_or("");
        let id = ev.pointer("/Actor/ID").and_then(Value::as_str).unwrap_or("").to_string();
        let attrs = ev.pointer("/Actor/Attributes").cloned().unwrap_or(Value::Null);
        let name = attrs.get("name").and_then(Value::as_str).unwrap_or("").to_string();
        let project = attrs.get("com.docker.compose.project").and_then(Value::as_str);
        let ts = ev.get("time").and_then(Value::as_i64).unwrap_or_else(crate::time::now_s);
        let matching: Vec<&WatchRule> = rules.iter().filter(|r| r.matches(host, &name, project)).collect();
        if matching.is_empty() {
            return d;
        }
        let st = self.state.entry(id.clone()).or_default();
        let mut push = |kind: &str, severity: &str, message: String| {
            if matching.iter().any(|r| r.wants(kind)) {
                d.alerts.push(Alert { host: host.into(), container: name.clone(), container_id: id.clone(), kind: kind.into(), severity: severity.into(), message, ts });
            }
        };
        match action {
            "die" => {
                let code = attrs.get("exitCode").and_then(Value::as_str).unwrap_or("?");
                push("exit", if code == "0" { "info" } else { "warning" }, format!("{name} exited with code {code}"));
            }
            "oom" => push("oom", "critical", format!("{name} was killed: out of memory")),
            "health_status: unhealthy" => {
                push("unhealthy", "warning", format!("{name} is unhealthy"));
                if matching.iter().any(|r| r.restart_once_if_unhealthy) && !st.restarted_for_unhealthy {
                    st.restarted_for_unhealthy = true;
                    d.restart = Some(id.clone());
                }
            }
            "health_status: healthy" => st.restarted_for_unhealthy = false,
            "start" | "restart" => {
                st.starts.push_back(ts);
                while st.starts.front().is_some_and(|t| ts - t > LOOP_WINDOW_S) {
                    st.starts.pop_front();
                }
                if st.starts.len() >= LOOP_COUNT {
                    st.starts.clear();
                    push("restart_loop", "critical", format!("{name} restarted {LOOP_COUNT} times within {} minutes", LOOP_WINDOW_S / 60));
                }
            }
            _ => {}
        }
        d
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(host: &str, target: &str) -> WatchRule {
        WatchRule { id: String::new(), host: host.into(), target: target.into(), kinds: vec![], restart_once_if_unhealthy: false }
    }

    #[test]
    fn autoconnect_picks_each_known_host_with_a_rule_once_in_order() {
        let rules = [rule("ssh:b", "web"), rule("local", "db"), rule("ssh:b", "stack:app"), rule("local", "web")];
        let known = ["local".to_string(), "ssh:a".to_string(), "ssh:b".to_string()];
        assert_eq!(autoconnect_hosts(&rules, &known), vec!["local".to_string(), "ssh:b".to_string()]);
    }

    #[test]
    fn autoconnect_skips_hosts_without_rules_and_rules_for_unknown_hosts() {
        let known = ["local".to_string(), "ssh:a".to_string()];
        assert!(autoconnect_hosts(&[], &known).is_empty(), "no rules, nothing to connect");
        let rules = [rule("ssh:deleted", "web")];
        assert!(autoconnect_hosts(&rules, &known).is_empty(), "a rule for a host profile that no longer exists is ignored");
    }
}
