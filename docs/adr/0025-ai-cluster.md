# ADR 0025: AI cluster: borrow GPUs over SSH

- **Status:** Accepted (2026-11-18).
- **Goal:** the user points Maker's Notebook at another machine with SSH credentials, for example a laptop with a GPU, a desktop or a rented server. The app then:
  - installs its model agent there;
  - connects to it over an encrypted tunnel, or over a WireGuard VPN when the user allows root;
  - copies or pulls models only when the user says so;
  - adds that machine's compute to local AI.

  Nodes are temporary by default. When the lease ends they stop, and uninstall leaves nothing behind.
- **Builds on:** the built-in engine (ADR 0024, `mn-engine`) and the Remote Lab SSH stack (`mn-remote`: `russh`, known hosts, key vault, SFTP, port forwarding).

## Decisions

### 1. A node is a Remote Lab host plus a role
- **Where nodes are stored:** `<app data>/cluster/nodes.json`, one entry per node:
  - `id` and `name`;
  - `host_profile_id`, pointing at the existing Remote Lab host profile;
  - `transport`: `"ssh"` or `"wireguard"`;
  - `agent_port`, `install_dir`;
  - `lease`: `{ until_ms | null, on_app_exit: bool }`;
  - `probe` (the last probe result);
  - `models_wanted`: model ids the user chose to have on the node;
  - `rpc`: whether the node serves pooled VRAM (section 6).
- **Credentials:** the existing machinery.
  - **Keys:** an SSH key from the Remote Lab key vault, or an agent key.
  - **Passwords:** a password is used once only, to install a key the vault generates (`copy_id`). It is never stored.
  - **Host keys:** checked against the app's known-hosts file. A new host shows its fingerprint and must be accepted; a changed key is refused.

### 2. Probe before anything is installed
One SSH session runs read-only commands, and the parsed result is shown to the user:

| Command | What it reports |
|---|---|
| `uname -sm` | OS and architecture |
| `ldd --version` | glibc version |
| `nproc` | CPU threads |
| `/proc/meminfo` | RAM |
| `df -Pk $HOME` | free disk |
| `nvidia-smi --query-gpu=name,memory.total,memory.free,driver_version --format=csv,noheader,nounits` | NVIDIA GPUs |
| `/sys/class/drm/card*/device/mem_info_vram_total` | AMD GPUs |
| `ls /usr/lib*/libvulkan.so.1 /usr/lib/x86_64-linux-gnu/libvulkan.so.1` | Vulkan |
| `sudo -n true` | passwordless sudo |
| `systemctl --user show-environment` | systemd user session |
| `command -v wg wg-quick` | WireGuard tools |

**Supported nodes:** Linux x86_64 or aarch64, with glibc ≥ 2.39 (the agent binary's floor). Anything else is refused with the exact reason. A static musl build that lifts the glibc floor is follow-up work.

### 3. The agent is `mn-engine` itself
- **The install command shows the plan first:** every remote command and every file to upload, in the approval prompt. Nothing runs before the user approves it.
- **Steps:**
  1. **Upload the binary:** this machine's `mn-engine` binary goes over SFTP to `<install_dir>/bin/mn-engine` (default `~/.local/share/makers-notebook-node`), written atomically and set to mode 0755. The architecture must match; cross-arch is refused.
  2. **Install the runtime:** `mn-engine --engine-dir <install_dir>/engine runtime download`, with the backend chosen on the node:
     - **CUDA:** for NVIDIA GPUs with a driver present. Assets `llama-<tag>-bin-ubuntu-cuda-12.8-x64.tar.gz` plus `cudart-llama-<tag>-bin-ubuntu-cuda-12.8-x64.tar.gz`, both verified against the GitHub release digests. This replaces ADR 0024's "CUDA prebuilt is not offered" for nodes; servers usually have the driver but no Vulkan loader.
     - **Vulkan:** otherwise, when the Vulkan loader is present.
     - **CPU:** otherwise.
     - **No root, GPU driver missing:** when the node has an AMD or Intel GPU, no Vulkan loader and no sudo, the plan fetches the driver into `<install_dir>/vk` without root.
       - **Rocky, Fedora:** `dnf download --disablerepo='*' --enablerepo=baseos --enablerepo=appstream vulkan-loader mesa-vulkan-drivers llvm-libs libdisplay-info`, then `rpm2cpio | cpio -idm`.
       - **Debian, Ubuntu:** `apt-get download` and `dpkg-deb -x`.

       It then checks `ldd` for missing libraries, writes an ICD JSON with an absolute library path, and starts the agent with `LD_LIBRARY_PATH` and `VK_ICD_FILENAMES` set. Tested on Rocky Linux 10.2 with an RX 580: 8 GB visible to llama.cpp, Qwen3.5-9B at 25 tok/s. The same step fetches `libgomp1` when the CPU build lacks its OpenMP runtime, as a minimal Ubuntu 24.04 image does.
  3. **Write the agent token:** 32 random bytes, hex, written to `<install_dir>/agent-token` with mode 0600. A local copy goes to `<app data>/cluster/<node id>.token` with mode 0600.
  4. **Start the agent:** `mn-engine --engine-dir <install_dir>/engine agent --listen 127.0.0.1:<agent_port> --token-file <install_dir>/agent-token`.
     - With a systemd user session, it runs as a transient unit: `systemd-run --user --unit mn-node-agent --property=Restart=on-failure …`.
     - Otherwise it runs under `setsid nohup … &`, with its pid written to `<install_dir>/agent.pid`.
     - No linger and no boot persistence: a temporary node stays temporary.
- **The agent API:** HTTP on loopback (or the WireGuard address), every request with `Authorization: Bearer <token>`.

  | Method | Path | What it does |
  |---|---|---|
  | `GET` | `/node` | hardware, runtime, installed models, server status, `mn-engine` version |
  | `POST` | `/node/pull` | `{spec}`: pull from Hugging Face on the node; progress via `GET /node/progress` |
  | `POST` | `/node/import` | `{path}`: register a GGUF that was uploaded into the node's model store |
  | `POST` | `/node/start` | `{model, ctx?}`: start `llama-server` (ADR 0024 supervisor) |
  | `POST` | `/node/stop` | stop it |
  | `GET` | `/node/log` | last 200 lines |
  | `POST` | `/node/rpc/start` | `{port}`: start `ggml-rpc-server` for pooled VRAM (section 6) |
  | `POST` | `/node/rpc/stop` | stop it |
  | any | `/v1/*` | reverse proxy to the node's `llama-server`, adding its API key; streaming passes through |

- **Why one port:** a single forwarded port carries both control and inference.
- **No new dependencies:** the agent's HTTP server is a small blocking server on `std::net` with a thread per connection. The forward proxy uses `ureq`.

### 4. Encrypted transport

**SSH tunnel: the default, no root anywhere.**
- The app keeps one `russh` session per node and forwards `127.0.0.1:<local port>` to the node's `127.0.0.1:<agent_port>` (`Client::forward_local`). Nothing listens on the node's public interfaces.
- Keepalive runs every 15 s. Reconnects back off from 1 s to 60 s. While the tunnel is down, the node shows as offline and the AI pool skips it.

**WireGuard VPN: opt-in, needs sudo on the node and on this machine.**
- **Key pairs:** generated here with `x25519-dalek`, already in the lockfile.
- **Addresses:** `10.77.0.0/24`. This machine is `.1` and acts as the hub; nodes get `.2` and up.
- **Configs:** generated by pure functions: `[Interface]` with PrivateKey, Address and ListenPort 51877 on the hub; `[Peer]` with PublicKey, AllowedIPs `/32`, Endpoint and PersistentKeepalive 25.
- **On the node,** through the SSH session and shown first:
  1. install `wireguard-tools` with the node's package manager (`apt-get`, `dnf`, `pacman` or `zypper`) under `sudo`;
  2. write `/etc/wireguard/mnwg0.conf` (mode 0600);
  3. run `wg-quick up mnwg0`.
- **On this machine:** `pkexec wg-quick up <app data>/cluster/wg/mnwg0.conf`.
- **Over the VPN:** agents bind to their `10.77.0.x` address instead of loopback, so llama.cpp RPC traffic (section 6) takes the shorter path.
- **Teardown:** `wg-quick down` on both ends, removing the config and keys.
- **No route:** if the hub has no address the node can reach (both behind NAT), the VPN is refused and the SSH tunnel stays in use.

### 5. Models move only when the user says so
For each node, the user ticks models in `models_wanted`:
- **Pull on the node:** `POST /node/pull` with a catalog id or `owner/repo:file`. The node downloads from Hugging Face itself and verifies the SHA-256, which is usually faster for servers.
- **Copy from this machine:** the local GGUF is uploaded over the SSH session into `<install_dir>/engine/models/<owner>/<repo>/<file>.part`, then renamed. The Remote Lab transfer queue resumes partial uploads. After that, `POST /node/import` registers it.

Nothing is copied by default. Copying shows the size and an estimate first.

### 6. Two ways to use the extra power
- **Another provider (the default).**
  - **Registration:** each online node with a running model becomes an AI pool provider `node-<id>` (`openai_compat`, `base_url = http://127.0.0.1:<local port>/v1`, credential ref `cluster:<node id>`). `creds::Resolver` reads that token from the local token file.
  - **Routing:** priority and fallback use the pool's existing failover steps. The default puts nodes ahead of the local engine and the local engine last.
  - **Models:** the chat model list shows `node-<id>/<model>`.
- **Pooled VRAM (experimental): one model split across machines with llama.cpp RPC.**
  - **Setup:** nodes run `ggml-rpc-server -H <loopback or WireGuard address> -p <port> [-c]`. The binary ships in the same runtime archive (older builds call it `rpc-server`), and `-c` caches tensors on the node between runs. The local engine then starts `llama-server … --rpc <addr1>,<addr2>`, so layers go to remote GPUs as well as the local one.
  - **Addresses:** over SSH, each node's RPC port is forwarded to a local port, and `--rpc` lists `127.0.0.1:<forwarded port>`.
  - **Security:** RPC has no authentication or encryption. It is therefore only ever bound to loopback or the WireGuard address, and the UI says so.
  - **Performance:** over a WAN, RPC can be slower than one node running a smaller model. The UI shows the measured tokens per second.

### 7. Leases and teardown
- **Lease end:** each node has a lease, either "until I close the app" (the default) or a duration of 1, 4 or 12 hours. When it ends, the app stops the node's `llama-server` and `ggml-rpc-server`, then the agent. It closes the tunnel and VPN and removes the node's pool provider.
- **Uninstall:** also deletes `install_dir` on the node, and the token and WireGuard files here.
- **On app exit:** every lease set to end on exit is torn down.

### 8. Audit and approvals
- **Approval prompt:** every state-changing remote action goes through the existing approval prompt with the exact commands: install, start, stop, VPN setup, copy and uninstall.
- **Audit log:** actions are appended to `<app data>/cluster/audit.jsonl` with time, node, action, commands and outcome. Secrets never appear in it.

### 9. Code layout
- **`crates/mn-engine`:**
  - `agent.rs`: the agent server and its API;
  - `rpc.rs`: locate and spawn `ggml-rpc-server`;
  - CUDA prebuilt assets;
  - `--rpc` support in `ServerArgsSpec`;
  - CLI commands `agent` and `rpc`.
- **`crates/mn-cluster` (new):**
  - `node.rs`: node records and the store;
  - `probe.rs`: parsing probe output into a `NodeProbe`, plus support checks;
  - `plan.rs`: install, start, uninstall and VPN plans, as lists of remote commands and uploads, built by pure functions;
  - `wg.rs`: keys, address allocation and config text;
  - `lease.rs`: lease expiry;
  - `client.rs`: the typed agent API client over a base URL and token.

  All of it is unit-tested without a network. SSH execution lives in the app, using `mn-remote`.
- **`src-tauri/src/cluster.rs`:** Tauri state, the per-node session, tunnel and health loop, the commands (`cluster_nodes`, `cluster_add`, `cluster_probe`, `cluster_install`, `cluster_start_model`, `cluster_stop`, `cluster_sync_model`, `cluster_vpn_enable`, `cluster_lease_set`, `cluster_uninstall`, `cluster_remove`), provider registration, and the `cluster:<id>` key resolver.
- **UI:** a "Cluster" section in the Models column, with:
  - add-node form: host, port, user, key or one-time password;
  - probe card: GPU, VRAM, RAM, disk, glibc and sudo;
  - install button that shows the plan;
  - per-node status: online, latency, transport, lease countdown;
  - models on the node with Pull, Copy, Start and "Use in AI chat";
  - Pooled-VRAM panel;
  - Uninstall.

## Consequences
- **No root is needed in the default path.** The VPN is an explicit upgrade, with every privileged command shown.
- **The node runs the same `mn-engine` as this machine,** so a node behaves exactly like the local engine. It is also usable by hand: `mn-engine serve` on the node.
- **Limits:**
  - Linux nodes with glibc ≥ 2.39 only;
  - the same architecture as this machine;
  - pooled VRAM is experimental and only practical on LAN or VPN;
  - a WireGuard hub needs a reachable address.
