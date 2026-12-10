# Squirrel (container manager, no AI)

Squirrel is a Portainer/Dockge/Lazydocker-class container manager for the person using the app. **There is no AI anywhere in it.** Every action is deterministic code in `crates/mn-squirrel`. Nothing makes a model call, and nothing is registered as an AI gateway tool, so agents can neither see nor control containers through Squirrel.

- Backend: `crates/mn-squirrel` (one entry point, `Hub::call(cmd, args)`)
- Frontend: `src/lib/squirrel/` (API wrapper, types, helpers) and `src/lib/components/squirrel/` (`SquirrelColumn.svelte` and its tabs)

## What it does

| Area | Features |
|---|---|
| Hosts | This computer plus every Remote Lab SSH host profile. Each host has a connection status, a read-only mode (on by default for remote hosts), an "allow compose file edits" switch, and an audit log of every change made or refused (`<app data>/squirrel/audit.jsonl`). |
| Containers | List (state, health, image, ports, uptime, restart policy, compose project) and live stats (CPU %, memory without page cache, network and block I/O, sparklines). Logs: tail, since, follow, search, timestamps, download. Inspect, with secrets masked. Start, stop, restart, pause, unpause, kill and remove (anonymous volumes are a separate choice), rename. Exec in a terminal; the shell is picked from what the image has, and Squirrel says so when the image has none. Copy a file out. Top. |
| Stacks | Detected from `com.docker.compose.*` labels. Up, down, pull, restart and stop/start through `docker compose -p … --project-directory … -f …`. Merged stack logs. The compose file can be read and edited (old versions are kept in the app data folder, never next to the stack) and validated (`config --quiet`). New stacks come from mn-containers' Wolfi templates, with a hardened compose file and a linted Dockerfile. |
| Images | List (size, created, tags, dangling, used-by). Pull, with progress. Remove, refused while any container uses the image. History. Dockerfile lint (mn-containers rules). Local build with a log stream. An opt-in update check compares `RepoDigests` with the registry's manifest digest; it never updates anything. |
| Volumes and networks | Sizes (`system df`) and users. Create and remove, refused while in use; built-in networks are refused too. Volume backup to `.tar.zst` plus a `.json` manifest (sha256). Restore into a new volume; an existing volume is never overwritten without a typed confirmation. |
| System | Engine info and disk usage. A live event stream. Safe cleanup (below). |
| Alerts | Watch rules for a container or `stack:<project>` raise alerts on exit, unhealthy, restart loops (3 starts within 5 minutes) and OOM kills, sent as `squirrel://alert` for the app's toasts. The only automatic action is the opt-in rule "restart once if unhealthy", which restarts once and again only after the container was healthy. |
| Checks | Hard-coded checks: privileged, host network/pid/ipc, docker.sock mounts, root user, no healthcheck, `latest` without a digest, writable root fs, ports on 0.0.0.0, no restart policy, image older than N days, dangerous capabilities, unconfined seccomp/AppArmor, writable sensitive host mounts. CVE scans run only when `trivy` or `grype` is on PATH; otherwise Squirrel says "install trivy for CVE scans". |

## Transports

All engine traffic is the Docker Engine HTTP API, spoken by a hand-written HTTP/1.1 client (`http.rs`):

- Content-Length and chunked bodies in both directions, and `101` upgrades for exec.
- A 64 KiB header cap, per-call body caps and timeouts.
- The API version is negotiated from `/version`: Squirrel uses the engine's version capped at 1.47, never below the engine's minimum, and refuses engines older than 1.40.

| Host | Transport |
|---|---|
| Local | `DOCKER_HOST=unix://…`, then `/var/run/docker.sock`, `/run/docker.sock`, rootless `$XDG_RUNTIME_DIR/docker.sock`, Docker Desktop `~/.docker/run/docker.sock`, then Podman `$XDG_RUNTIME_DIR/podman/podman.sock` and `/run/podman/podman.sock` (Podman's compatible API). On Windows, a named pipe. A `tcp://` DOCKER_HOST is ignored, with a note: plain TCP to an engine is unauthenticated root. |
| Remote (preferred) | An SSH `direct-streamlocal@openssh.com` channel to `/var/run/docker.sock` (the path can be set per host), carrying the HTTP API. |
| Remote (fallback) | `docker system dial-stdio` (or `podman`) over an SSH exec channel, with a fixed argv. This is how the docker CLI's own `ssh://` hosts work. The full API then rides the channel, so every feature works the same over it. |

Compose actions and validation use the docker CLI: the local binary with a fixed argv and no shell, or the same argv over SSH exec, each element validated and POSIX-quoted.

SSH uses `russh` with the app's own known-hosts file (`mn_remote::KnownHosts`):

- An unknown host is refused until the person accepts its fingerprint.
- A changed key is always refused.
- Authentication uses the Remote Lab host's vault key.

### Tested against 10.42.0.3

Both remote transports were tested read-only against 10.42.0.3 (Docker 29.9.2):

- **Stream-local worked first time** (`ssh+streamlocal://rocks@10.42.0.3:22/var/run/docker.sock`).
- dial-stdio worked too, when forced.

## Safety rules

- **Validation first.** Every identifier is checked against an allow-list before it reaches the engine, a CLI argv or an SSH line (`validate.rs`): container, image, volume, network and project names, compose and local paths, paths inside containers, signals, shells, `since`, labels and drivers. Anything that could start an option (`-x`), climb a path (`..`) or carry a control character is refused. Nothing ever goes through a shell on this machine.
- **Read-only hosts** refuse every change: actions, exec, compose writes, pulls, builds, creates and removes. Each refusal is audited.
- **Confirmation tokens.** Destructive actions need a token from `confirm_request`. Tokens are random, bound to (host, action, target), single-use and valid for 2 minutes.
  - Kill, container remove, stack down, volume remove, network remove and overwriting a volume on restore also need the exact name typed. The UI checks it, and the hub checks it again.
  - Exec, image remove, compose file writes and cleanup need a token without typing.
- **Removals.** Images, volumes and networks still in use are refused.
- **Safe cleanup never calls a blanket prune.**
  - The plan lists items: dangling images that no container uses, stopped containers older than N days, unused user-defined networks older than N days, and idle unshared build cache.
  - Only the items the person ticks are removed, and each is re-checked first.
  - Removal is one call per item, by id. Build-cache entries use `/build/prune` with a single-`id` filter, on Docker API 1.42 or newer only.
  - Plans are single-use.
- **Volume backup** uses a helper container that is never started: no network, the volume mounted read-only, read through the archive API, and removed afterwards (also on failure).
  - Restore puts the archive into a new helper and runs `tar -xpf` there as root, with no network.
  - This is needed because the engine's archive upload does not keep file ownership. The live test confirmed that uid/gid survive.
  - The helper image is `cgr.dev/chainguard/wolfi-base:latest`, which must already be on the host. Squirrel never pulls it by itself.
- **Secrets in env** are masked in inspect and env views unless the person asks to reveal them. A key is secret when it contains KEY, TOKEN, SECRET, PASS, CREDENTIAL, AUTH or PRIVATE.
- **The update check** is opt-in. It only contacts registries over HTTPS, using anonymous bearer tokens.

## Integration (for the app shell)

### Rust: one state, one command

Add to `src-tauri/Cargo.toml`:

```toml
mn-squirrel = { path = "../crates/mn-squirrel" }
```

New file `src-tauri/src/squirrel.rs`:

```rust
//! Squirrel (non-AI container manager). One command; events go to the UI.
//! Not registered with the AI gateway on purpose.
use super::CmdResult;
use super::remote::RemoteState;
use mn_remote::{Auth, HostProfile};
use mn_squirrel::{Hub, HubConfig, SshProfiles, SshTarget};
use serde_json::Value;
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Manager, State};

pub struct SquirrelState(pub Arc<Hub>);

struct Profiles(AppHandle);

impl SshProfiles for Profiles {
    fn profiles(&self) -> Vec<HostProfile> {
        self.0.state::<RemoteState>().hosts()
    }
    fn resolve(&self, id: &str) -> Result<SshTarget, String> {
        let rs = self.0.state::<RemoteState>();
        let profile = rs.hosts().into_iter().find(|h| h.id == id).ok_or("unknown host profile")?;
        let key = rs.with_vault(|v| {
            let k = v.key_for(&format!("host:{}", profile.id))?.ok_or(mn_keyvault::VaultError::NoKey("(no key associated with this host)".into()))?;
            v.private_key(&k.id)
        })?;
        Ok(SshTarget { profile, auth: Auth::Key(Box::new(key)), known_hosts: rs.known() })
    }
}

impl SquirrelState {
    pub fn new(app: &AppHandle) -> Self {
        let data_dir = app.path().app_data_dir().unwrap_or_else(|_| std::env::temp_dir().join("makers-notebook"));
        let emitter = app.clone();
        let hub = Hub::new(
            HubConfig { data_dir, local_socket: None, docker_cli: None },
            Arc::new(move |event: &str, payload: Value| {
                let _ = emitter.emit(event, payload);
            }),
            Arc::new(Profiles(app.clone())),
        );
        SquirrelState(hub)
    }
}

#[tauri::command]
pub async fn squirrel_call(cmd: String, args: Value, st: State<'_, SquirrelState>) -> CmdResult<Value> {
    st.0.call(&cmd, args).await
}
```

Then:

- In `lib.rs`: `mod squirrel;`, `app.manage(squirrel::SquirrelState::new(&handle))` in setup, after `RemoteState`, and add `squirrel::squirrel_call` to `generate_handler!`.
- `CmdResult<T>` is `Result<T, String>`, which matches `Hub::call`. If your `CmdResult` differs, map the error.
- `RemoteState::hosts`, `with_vault` and `known` are already `pub(crate)`.

### Tauri command

| Command | Args | Returns |
|---|---|---|
| `squirrel_call` | `cmd: String`, `args: Value` | `Value` (or an error string) |

The sub-commands (`cmd`) and their arguments are typed in `src/lib/squirrel/api.ts`:

- **Hosts and safety:** `hosts_list`, `host_settings_set`, `host_connect`, `host_disconnect`, `audit_list`, `confirm_request`, `stream_stop`.
- **Containers:** `containers_list`, `container_inspect`, `container_env`, `container_top`, `container_action`, `container_remove`, `container_rename`, `container_logs`, `logs_follow`, `logs_download`, `stats_snapshot`, `stats_history`, `stats_watch`, `exec_shells`, `path_stat`, `exec_open`, `exec_write`, `exec_resize`, `exec_close`, `copy_out`.
- **Stacks:** `stacks_list`, `stack_action`, `stack_logs`, `compose_read`, `compose_write`, `compose_validate`, `templates_list`, `stack_create`.
- **Images:** `images_list`, `image_inspect`, `image_history`, `image_pull`, `image_remove`, `image_lint`, `image_build`, `image_updates`.
- **Volumes and networks:** `volumes_list`, `volume_create`, `volume_remove`, `volume_backup`, `volume_restore`, `networks_list`, `network_create`, `network_remove`.
- **System:** `system_info`, `system_df`, `events_watch`, `cleanup_plan`, `cleanup_execute`.
- **Alerts and checks:** `watch_list`, `watch_set`, `watch_remove`, `checks_run`, `cve_scan`.

### Events

| Event | Payload |
|---|---|
| `squirrel://logs` | `{stream, lines: LogLine[]}`, then `{stream, done: true, error?}` |
| `squirrel://stats` | `{stream, host, samples: StatsSample[]}` |
| `squirrel://events` | `{stream, host, event}`, then `{stream, done: true}` |
| `squirrel://progress` | `{stream, line, stderr}` (compose/build), `{stream, progress}` (pull) or `{stream, bytes}` (backup); then `{stream, done: true, ok, result?, message?}` |
| `squirrel://exec` | `{session, data: base64}`, then `{session, closed: true}` |
| `squirrel://alert` | `{host, container, container_id, kind: exit\|unhealthy\|restart_loop\|oom\|rule, severity: info\|warning\|critical, message, ts}` |
| `squirrel://host` | `{host, status}` |

To route alerts to toasts, call this once at startup, for example in `App.svelte`'s `onMount`:

```ts
import { routeSquirrelAlerts } from "./lib/squirrel/api";
void routeSquirrelAlerts(toast);
```

### Frontend column

- `state.svelte.ts`:
  - `Column` union: `| { id: number; kind: "squirrel"; tab?: string }`
  - `SingletonKind`: add `"squirrel"`
  - `columnLabel` names: `squirrel: "Squirrel"`
- `ColumnView.svelte`:
  - `import SquirrelColumn from "./squirrel/SquirrelColumn.svelte";`
  - `{:else if col.kind === "squirrel"} <SquirrelColumn index={i} tab={col.tab} />`
- `Launcher.svelte` `ITEMS` entry:

  ```ts
  { action: "squirrel.open", label: "Squirrel", short: "Sqrl", group: "Bench", kind: "squirrel", icon: "M3 9l9-5 9 5v10H3zM3 9l9 5 9-5M12 14v5M7 11.5v5M17 11.5v5" }
  ```

  Open it with `openSingleton("squirrel")`.

## Tests

- `cargo test -p mn-squirrel` runs without Docker:
  - `tests/protocol.rs` (22): HTTP framing, chunked both ways, caps, timeouts, upgrade, mux frames, log lines, validation, shell quoting, version negotiation, socket detection.
  - `tests/hub.rs` (20): every feature through `Hub::call` against a fake engine on a unix socket, plus a stand-in `docker` CLI that records its argv.
- `MN_SQUIRREL_DOCKER=1 cargo test -p mn-squirrel --test docker -- --nocapture` runs live against the local engine.
  - It uses only `mn-squirrel-test-*` objects labelled `dev.makersnotebook.squirrel.test=1` and removes them by exact name.
  - It covers list, inspect, stats, logs (one-shot and follow), exec, stop/start, remove, compose validate/up/down, volume backup and restore (ownership kept), network create/remove, checks and a cleanup preview.
- `MN_SQUIRREL_REMOTE=1 cargo test -p mn-squirrel --test remote -- --nocapture` is read-only.
  - It checks the server key against `~/.ssh/known_hosts`.
  - It lists containers, images and stacks, inspects one container and reads its logs and stats over stream-local and dial-stdio. It makes no mutating call.
- `npm test` includes `src/lib/squirrel/squirrel.test.ts`: the API wrapper, formatting, tables, masking, confirmations, the log buffer, sparklines and event routing.

## Known gaps

- **Private registries:** pulls send no registry credentials, so private images need `docker pull` on the host. The update check covers public images only.
- **Builds** run on the local engine only, through the CLI, because the build context is a local folder.
- **Build-cache removal by id** (`/build/prune` with an `id` filter) is implemented but was deliberately not exercised live, because the build cache on this machine is shared. Only the preview was run.
- **CVE scanning** has detection and JSON summaries for trivy and grype, but neither is installed here, so no scan was run.
- **Exec** uses the engine's exec API with a TTY (xterm in the drawer), not the host pty. That way it works the same over SSH.
- **Opening compose files in the app's editor:** a local compose file is edited in Squirrel's own editor, because the app editor is project-scoped. The lead could add "open in editor" for files inside the open project.
- **Watch rules** run while their host is connected. The app could call `host_connect` for hosts with rules at startup.
- **Sharing Remote Lab sessions:** `mn-remote::Client` cannot open a stream-local channel, so Squirrel opens its own russh connection (same known-hosts file and vault key). A tiny additive helper, `pub async fn open_streamlocal(&self, path: &str) -> Result<russh::ChannelStream<client::Msg>>` on `mn_remote::Client`, would let it share Remote Lab sessions instead. It is optional.
