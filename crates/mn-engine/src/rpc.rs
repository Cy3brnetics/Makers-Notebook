//! `ggml-rpc-server` (`rpc-server`) locator, argument builder, and child process
//! supervisor for pooled VRAM across cluster nodes (ADR 0025 §§ 3, 6).

use crate::runtime::{self, LocatedRuntime};
use crate::server::{self, FAILURE_TAIL_LINES, LOG_RING_CAPACITY, STOP_GRACE_TIMEOUT};
use crate::settings::EngineSettings;
use crate::EngineDir;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Default host address for `ggml-rpc-server` (loopback only unless over WireGuard).
pub const DEFAULT_RPC_HOST: &str = "127.0.0.1";

/// Default TCP port for `ggml-rpc-server`.
pub const DEFAULT_RPC_PORT: u16 = 50052;

/// Candidate executable names for the llama.cpp RPC server (`ggml-rpc-server` in current
/// releases, `rpc-server` in older builds).
pub const RPC_BIN_NAMES: &[&str] = if cfg!(windows) {
    &["ggml-rpc-server.exe", "rpc-server.exe"]
} else {
    &["ggml-rpc-server", "rpc-server"]
};

/// Lifecycle state of the supervised `ggml-rpc-server` child process.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum RpcStatus {
    Stopped,
    Running {
        host: String,
        port: u16,
        cache: bool,
    },
    Failed {
        message: String,
    },
}

/// Locate `ggml-rpc-server` (or `rpc-server`) in the same folder as `server_binary`.
pub fn locate_rpc_next_to(server_binary: &Path) -> Option<PathBuf> {
    let parent = server_binary.parent()?;
    for &name in RPC_BIN_NAMES {
        let candidate = parent.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// Locate `ggml-rpc-server` (or `rpc-server`) next to a located `llama-server` runtime.
pub fn locate_rpc_in_runtime(runtime: &LocatedRuntime) -> Option<PathBuf> {
    if let Some(bin) = locate_rpc_next_to(&runtime.binary) {
        return Some(bin);
    }
    if let Some(lib_dir) = &runtime.lib_dir {
        for &name in RPC_BIN_NAMES {
            let candidate = lib_dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// Locate the active `llama-server` runtime and the sibling `ggml-rpc-server` (or `rpc-server`) binary.
pub fn locate_rpc_server(
    dir: &EngineDir,
    settings: &EngineSettings,
) -> Option<(PathBuf, LocatedRuntime)> {
    let located = runtime::locate_runtime(dir, settings)?;
    let rpc_bin = locate_rpc_in_runtime(&located)?;
    Some((rpc_bin, located))
}

/// Pure function that builds the `ggml-rpc-server` argument list: `-H <host> -p <port> [-c]`.
pub fn build_rpc_args(host: &str, port: u16, cache: bool) -> Vec<String> {
    let mut args = vec![
        "-H".to_string(),
        host.to_string(),
        "-p".to_string(),
        port.to_string(),
    ];
    if cache {
        args.push("-c".to_string());
    }
    args
}

/// Supervises a single `ggml-rpc-server` child process.
pub struct RpcSupervisor {
    status: Mutex<RpcStatus>,
    child: Mutex<Option<Child>>,
    log_lines: Arc<Mutex<VecDeque<String>>>,
}

impl Default for RpcSupervisor {
    fn default() -> Self {
        Self::new()
    }
}

impl RpcSupervisor {
    /// Create a new stopped RPC supervisor.
    pub fn new() -> Self {
        Self {
            status: Mutex::new(RpcStatus::Stopped),
            child: Mutex::new(None),
            log_lines: Arc::new(Mutex::new(VecDeque::with_capacity(LOG_RING_CAPACITY))),
        }
    }

    /// Current status of `ggml-rpc-server`, detecting unexpected child exits.
    pub fn status(&self) -> RpcStatus {
        let current = self.status.lock().unwrap().clone();
        if matches!(current, RpcStatus::Running { .. }) {
            let exited = {
                let mut guard = self.child.lock().unwrap();
                let code = guard.as_mut().and_then(|c| c.try_wait().ok().flatten());
                if code.is_some() {
                    guard.take();
                }
                code
            };
            if let Some(code) = exited {
                let tail = self.log_tail(FAILURE_TAIL_LINES).join("\n");
                let msg = if tail.is_empty() {
                    format!("ggml-rpc-server exited ({code})")
                } else {
                    format!("ggml-rpc-server exited ({code}):\n{tail}")
                };
                let failed = RpcStatus::Failed { message: msg };
                *self.status.lock().unwrap() = failed.clone();
                return failed;
            }
        }
        current
    }

    /// Return up to the last `n` lines of RPC server output.
    pub fn log_tail(&self, n: usize) -> Vec<String> {
        let log = self.log_lines.lock().unwrap();
        log.iter()
            .skip(log.len().saturating_sub(n))
            .cloned()
            .collect()
    }

    /// Start `ggml-rpc-server` on `host:port` (with `-c` when `cache` is true), stopping any
    /// previous instance first.
    pub fn start(
        &self,
        dir: &EngineDir,
        host: &str,
        port: u16,
        cache: bool,
    ) -> Result<RpcStatus, String> {
        self.stop();

        let settings = EngineSettings::load(dir)?;
        let Some((rpc_bin, located)) = locate_rpc_server(dir, &settings) else {
            let msg = "ggml-rpc-server (or rpc-server) was not found next to llama-server".to_string();
            *self.status.lock().unwrap() = RpcStatus::Failed {
                message: msg.clone(),
            };
            return Err(msg);
        };

        let args = build_rpc_args(host, port, cache);
        let env = server::build_server_env(&located);
        self.log_lines.lock().unwrap().clear();

        let mut cmd = Command::new(&rpc_bin);
        cmd.args(&args)
            .env_clear()
            .envs(env)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }

        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                let msg = format!("cannot start {}: {e}", rpc_bin.display());
                *self.status.lock().unwrap() = RpcStatus::Failed {
                    message: msg.clone(),
                };
                return Err(msg);
            }
        };

        for stream in [
            child
                .stdout
                .take()
                .map(|s| Box::new(s) as Box<dyn Read + Send>),
            child
                .stderr
                .take()
                .map(|s| Box::new(s) as Box<dyn Read + Send>),
        ]
        .into_iter()
        .flatten()
        {
            let ring_ref = self.log_lines.clone();
            std::thread::spawn(move || {
                let mut r = BufReader::new(stream);
                loop {
                    let mut buf = Vec::new();
                    match r.read_until(b'\n', &mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {
                            let line = String::from_utf8_lossy(&buf)
                                .trim_end_matches(['\r', '\n'])
                                .to_string();
                            let mut ring = ring_ref.lock().unwrap();
                            ring.push_back(line);
                            while ring.len() > LOG_RING_CAPACITY {
                                ring.pop_front();
                            }
                        }
                    }
                }
            });
        }

        *self.child.lock().unwrap() = Some(child);

        // Give the process a brief moment to fail if arguments or libraries are invalid.
        std::thread::sleep(Duration::from_millis(50));
        let exited = {
            let mut guard = self.child.lock().unwrap();
            match guard.as_mut() {
                Some(c) => c.try_wait().ok().flatten(),
                None => None,
            }
        };
        if let Some(exit_status) = exited {
            let _ = self.child.lock().unwrap().take();
            std::thread::sleep(Duration::from_millis(20));
            let tail = self.log_tail(FAILURE_TAIL_LINES).join("\n");
            let msg = if tail.is_empty() {
                format!("ggml-rpc-server exited early ({exit_status})")
            } else {
                format!("ggml-rpc-server exited early ({exit_status}):\n{tail}")
            };
            *self.status.lock().unwrap() = RpcStatus::Failed {
                message: msg.clone(),
            };
            return Err(msg);
        }

        let running = RpcStatus::Running {
            host: host.to_string(),
            port,
            cache,
        };
        *self.status.lock().unwrap() = running.clone();
        Ok(running)
    }

    /// True if the child process is still running.
    pub fn is_alive(&self) -> bool {
        let mut guard = self.child.lock().unwrap();
        let Some(child) = guard.as_mut() else {
            return false;
        };
        matches!(child.try_wait(), Ok(None))
    }

    /// Stop `ggml-rpc-server`: signal its process group with SIGTERM, wait up to 5 s, then SIGKILL.
    pub fn stop(&self) {
        let Some(mut child) = self.child.lock().unwrap().take() else {
            *self.status.lock().unwrap() = RpcStatus::Stopped;
            return;
        };
        server::terminate_child(&mut child, STOP_GRACE_TIMEOUT);
        *self.status.lock().unwrap() = RpcStatus::Stopped;
    }
}

impl Drop for RpcSupervisor {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::LLAMA_CPP_TAG;
    use std::fs;

    #[test]
    fn builds_rpc_args_with_and_without_cache() {
        assert_eq!(
            build_rpc_args("127.0.0.1", 50052, false),
            vec!["-H", "127.0.0.1", "-p", "50052"]
        );
        assert_eq!(
            build_rpc_args("10.77.0.2", 50055, true),
            vec!["-H", "10.77.0.2", "-p", "50055", "-c"]
        );
    }

    #[test]
    fn locates_ggml_rpc_server_or_fallback_rpc_server_and_spawns() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = EngineDir::new(tmp.path());
        let rt_dir = dir.runtime_dir(LLAMA_CPP_TAG, "cuda");
        fs::create_dir_all(&rt_dir).unwrap();

        let llama_bin = rt_dir.join(runtime::SERVER_BIN_NAME);
        fs::write(&llama_bin, b"#!/bin/sh\n").unwrap();

        // 1. Older `rpc-server` name is found when `ggml-rpc-server` is absent.
        let legacy_bin = rt_dir.join(if cfg!(windows) {
            "rpc-server.exe"
        } else {
            "rpc-server"
        });
        fs::write(&legacy_bin, b"#!/bin/sh\nexec sleep 30\n").unwrap();
        let settings = EngineSettings::default();
        let (found1, _) = locate_rpc_server(&dir, &settings).unwrap();
        assert_eq!(found1, legacy_bin);

        // 2. `ggml-rpc-server` takes precedence when present.
        let primary_bin = rt_dir.join(if cfg!(windows) {
            "ggml-rpc-server.exe"
        } else {
            "ggml-rpc-server"
        });
        fs::write(&primary_bin, b"#!/bin/sh\nexec sleep 30\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&primary_bin, fs::Permissions::from_mode(0o755)).unwrap();
        }
        let (found2, _) = locate_rpc_server(&dir, &settings).unwrap();
        assert_eq!(found2, primary_bin);

        #[cfg(unix)]
        {
            let sup = RpcSupervisor::new();
            let status = sup.start(&dir, "127.0.0.1", 50052, true).unwrap();
            assert_eq!(
                status,
                RpcStatus::Running {
                    host: "127.0.0.1".into(),
                    port: 50052,
                    cache: true,
                }
            );
            assert!(sup.is_alive());
            sup.stop();
            assert!(!sup.is_alive());
            assert_eq!(sup.status(), RpcStatus::Stopped);
        }
    }
}
