//! Container stats: CPU % the way the docker CLI computes it, memory
//! without the page cache, summed network and block I/O, and short ring
//! buffers for sparklines.

use serde::Serialize;
use serde_json::Value;
use std::collections::VecDeque;

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct StatsSample {
    pub id: String,
    pub name: String,
    pub ts_ms: i64,
    pub cpu_percent: f64,
    pub mem_used: u64,
    pub mem_limit: u64,
    pub mem_percent: f64,
    pub net_rx: u64,
    pub net_tx: u64,
    pub blk_read: u64,
    pub blk_write: u64,
    pub pids: u64,
}

fn u(v: &Value, p: &str) -> u64 {
    v.pointer(p).and_then(Value::as_u64).unwrap_or(0)
}

/// CPU %: (Δcontainer / Δsystem) × online CPUs × 100 (docker CLI formula).
pub fn cpu_percent(v: &Value) -> f64 {
    let cpu = u(v, "/cpu_stats/cpu_usage/total_usage") as f64;
    let pre = u(v, "/precpu_stats/cpu_usage/total_usage") as f64;
    let sys = u(v, "/cpu_stats/system_cpu_usage") as f64;
    let presys = u(v, "/precpu_stats/system_cpu_usage") as f64;
    let mut online = u(v, "/cpu_stats/online_cpus") as f64;
    if online == 0.0 {
        online = v.pointer("/cpu_stats/cpu_usage/percpu_usage").and_then(Value::as_array).map(|a| a.len() as f64).unwrap_or(1.0);
    }
    let (dc, ds) = (cpu - pre, sys - presys);
    if dc > 0.0 && ds > 0.0 {
        dc / ds * online * 100.0
    } else {
        0.0
    }
}

pub fn sample(id: &str, name: &str, v: &Value) -> StatsSample {
    let usage = u(v, "/memory_stats/usage");
    // cgroup v2: inactive_file; v1: total_inactive_file (the CLI's choice).
    let cache = v.pointer("/memory_stats/stats/inactive_file").or_else(|| v.pointer("/memory_stats/stats/total_inactive_file")).and_then(Value::as_u64).unwrap_or(0);
    let used = usage.saturating_sub(cache);
    let limit = u(v, "/memory_stats/limit");
    let (mut rx, mut tx) = (0, 0);
    if let Some(n) = v.get("networks").and_then(Value::as_object) {
        for i in n.values() {
            rx += u(i, "/rx_bytes");
            tx += u(i, "/tx_bytes");
        }
    }
    let (mut br, mut bw) = (0, 0);
    if let Some(a) = v.pointer("/blkio_stats/io_service_bytes_recursive").and_then(Value::as_array) {
        for e in a {
            let val = u(e, "/value");
            match e.get("op").and_then(Value::as_str).unwrap_or("").to_ascii_lowercase().as_str() {
                "read" => br += val,
                "write" => bw += val,
                _ => {}
            }
        }
    }
    StatsSample {
        id: id.to_string(),
        name: name.to_string(),
        ts_ms: crate::time::now_ms(),
        cpu_percent: cpu_percent(v),
        mem_used: used,
        mem_limit: limit,
        mem_percent: if limit > 0 { used as f64 / limit as f64 * 100.0 } else { 0.0 },
        net_rx: rx,
        net_tx: tx,
        blk_read: br,
        blk_write: bw,
        pids: u(v, "/pids_stats/current"),
    }
}

/// The last `cap` samples of one container.
#[derive(Debug, Default)]
pub struct Ring {
    pub items: VecDeque<StatsSample>,
}

pub const HISTORY: usize = 120;

impl Ring {
    pub fn push(&mut self, s: StatsSample) {
        if self.items.len() == HISTORY {
            self.items.pop_front();
        }
        self.items.push_back(s);
    }
}
