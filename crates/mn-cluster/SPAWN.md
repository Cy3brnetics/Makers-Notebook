# Spawn-only SSH mode

Extends ADR 0025. The AI workflow can start extra model workers on the user's SSH hosts through a dedicated SSH key. That key can do one thing only: ask the node's gate to start, stop or list workers. Inference then goes over each worker's token-protected HTTP API. Tools keep running on the user's own machine.

The limit is enforced by fixed Rust code at both ends and by sshd. It does not depend on a model behaving, or on a string being escaped correctly.

## The pieces

| Piece | Where | What it does |
|---|---|---|
| Wire grammar | `crates/mn-cluster/gate-proto` (`mn-gate-proto`) | The one place where the request text is written (`GateRequest::wire`) and parsed (`parse_wire`). Uses std only. |
| Gate | `crates/mn-engine/src/gate.rs`, `mn-engine gate` | The SSH forced command. It reads `SSH_ORIGINAL_COMMAND`, parses it, applies the node's limits, and starts or stops workers. |
| Worker | `mn-engine gate-worker <id>` (hidden) | A restricted agent. It loads one model, serves `GET /node`, `GET /node/log` and `/v1/*`, and exits when its lease ends. |
| Admin | `mn-engine gate-admin check\|stop-all` | Run over the user's normal key. It cannot be reached through the forced command. |
| App side | `crates/mn-cluster/src/spawn.rs` | Typed requests, the `authorized_keys` line, install and remove plans, strict reply parsers, and `SpawnPolicy`. |
| Scheduler | `crates/mn-cluster/src/fleet.rs` | Decides where jobs run and when to spawn. Returns typed `Action`s. |

## Wire grammar (`mn1`)

```
mn1 spawn <worker-id> <model-id> ctx=<n> port=<n> lease=<seconds>
mn1 stop <worker-id>
mn1 status [<worker-id>]
mn1 ping
```

- **Request:** at most 256 bytes. Allowed bytes are `A-Z a-z 0-9 . _ : = -` and the single space. Tokens are separated by exactly one space, with none leading or trailing. Each verb takes an exact number of tokens, in the order shown.
- **`worker-id`:** `[a-z0-9][a-z0-9-]{0,31}`.
- **`model-id`:** `[A-Za-z0-9][A-Za-z0-9._:-]{0,95}` with no `..`. There is no `/` in the alphabet, so a model id can never be a path. The gate also requires the id to equal an id in the node's own `engine/models/index.json`, and it compares ids only; it never uses one as a path.
- **Numbers:** decimal, with no sign and no leading zero.
  - `ctx`: 512 to 131072.
  - `port`: at least 1024 in the grammar, and inside the range in `gate.json` on the node.
  - `lease`: 1 s to 7 days in the grammar, and at most `max_lease_s` from `gate.json` on the node.
- **Canonical form:** every accepted line is canonical, so `parse_wire(s)?.wire() == s`.

**Exit codes:**

| Code | Meaning | Stderr |
|---|---|---|
| 0 | done | nothing; one JSON line on stdout |
| 1 | internal or config error | one line |
| 2 | refused: the grammar rejected the request, there was no request (an interactive session), the gate got extra argv, or it ran as root | one line |
| 3 | denied by the node's limits: port, lease, model not installed, worker limit, id or port in use | one line |

**Replies:** one JSON line each.

- `spawn`: `{"v":1,"worker":…,"port":…,"token":<64 hex>,"expires":<ms>}`. The token is printed only once, here.
- `stop`: `{"v":1,"worker":…,"stopped":bool}`.
- `status`: `{"v":1,"workers":[{worker,model,ctx,port,started,expires}],"max_workers","port_min","port_max","max_lease_s","now"}`.
- `ping`: `{"v":1,"pong":true,"engine":<version>}`.

## The `authorized_keys` line

Produced by `spawn::authorized_keys_line`. It is one line; the example below is wrapped for reading:

```
restrict,port-forwarding,permitlisten="127.0.0.1:1",
permitopen="127.0.0.1:18100",…,permitopen="127.0.0.1:18163",
[from="<client ip or cidr>",]
command="<abs install_dir>/bin/mn-engine gate" ssh-ed25519 AAAA… [comment]
```

What each option does:

- **`restrict`:** turns off pty, agent forwarding, X11 forwarding, port forwarding and `~/.ssh/rc`.
- **`port-forwarding`:** turns forwarding back on. This re-enables both `-L` and `-R`.
- **`permitopen`:** one entry per gate port. Local (`-L`) forwarding may reach only those loopback ports.
- **`permitlisten="127.0.0.1:1"`:** limits remote (`-R`) forwarding to loopback port 1, which a non-root user cannot bind. sshd rejects the whole key for `permitlisten="none"`, so this is the closest equivalent. Without this option, `-R` to any port works; that was checked against OpenSSH 10.
- **`command`:** sshd runs the gate whatever the client asks for, including a shell, `sftp` and `scp`. Over the forced command these arrive as `internal-sftp` and are refused.
- **WireGuard nodes:** the line is just `restrict,command="…"` and allows no forwarding at all, because workers bind to the node's `10.77.0.x` address.

**Checks on every value placed in the line:**

- **Public key:** exactly `<alg> <base64> [comment]`. The algorithm must be a known one, and the base64 must decode to a blob that names the same algorithm. The comment may use only `A-Z a-z 0-9 @ . _ -`. Options, quotes, control characters and extra lines are refused.
- **Install directory:** an absolute path of at most 200 characters, using only `A-Z a-z 0-9 / . _ -`, with no empty, `.` or `..` parts and no trailing `/`.
- **`from`:** a single IP address or CIDR block.
- **Ports:** 1 to 128 ports, all at or above 1024.

**Adding and removing the line:**

- `add_authorized_key` adds the line. Running it twice changes nothing, and an older gate line for the same key is replaced.
- It refuses when the key is already authorized in any other way. sshd uses the first line that matches a key, so a spawn key must never also be a normal login key.
- `remove_line` removes every line for that key and leaves all other lines as they were.

## Trust model

**The spawn key can:**

- run the four verbs above, within `gate.json` limits that only the user's normal key can change;
- forward local connections to `127.0.0.1:<port>` for exactly the gate's port range.

**The spawn key cannot:**

- get a shell, or run any other command or argument (no shell is ever involved);
- use sftp or scp;
- forward to any other address or port, or listen remotely (in effect);
- get a pty, or use agent or X11 forwarding;
- run `~/.ssh/rc`;
- set environment variables. sshd ignores them unless `PermitUserEnvironment` is on, and the gate clears its environment anyway;
- name any file or path;
- choose a model the node does not already have;
- exceed the node's limits on workers, lease or ports;
- signal any process other than a worker the gate started.

**What a worker token can do:**

- read `GET /node` and `GET /node/log`, and use `/v1/*` (inference on that worker's own llama-server);
- nothing else. Pull, import, start, stop and RPC return 403, so the token cannot write files or start programs on the node.

**What the gate does before it looks at the request:**

- clears the environment except `HOME`, `USER` and `LOGNAME`, and sets a fixed `PATH`;
- sets umask 077 and `PR_SET_NO_NEW_PRIVS`, which every worker inherits;
- closes every inherited file descriptor above 2;
- works out the install directory from its own executable path (`<dir>/bin/mn-engine`), and requires both directories to be owned by this user and not writable by group or others;
- changes into that directory;
- loads `gate.json`, which must be a regular file owned by this user and not writable by group or others. Unknown fields are rejected, every value is range-checked, and worker environment keys are limited to `LD_LIBRARY_PATH` and `VK_ICD_FILENAMES` with absolute paths;
- refuses to run as uid 0 unless `allow_root` is set;
- takes an exclusive `flock` on `gate.lock` for the whole request, so concurrent requests cannot pass the limit checks together.

**How workers are started and stopped:**

- **Start:** a worker is started with `Command::new(<own exe>)`, the fixed arguments `gate-worker <id>`, a cleared environment, stdin `/dev/null`, stdout and stderr to `workers/<id>.log`, and `setsid`.
- **Files:** state lives in `workers/<id>.json`, the token in `workers/<id>.token`, both 0600. Each worker gets its own engine directory, `workers/<id>.d`, with `models` and `runtime` linked to the node's, so two workers never share `run/api-key` or `run/server.log`.
- **Lease:** the worker enforces its own lease and exits when it ends. Every gate run also kills any worker still alive 30 s after its lease.
- **Stop:** the gate signals a worker only when three checks agree: the pid is not a zombie, its start time in `/proc/<pid>/stat` matches the recorded one, and `/proc/<pid>/exe` is the gate's own binary (same inode, or same path with ` (deleted)` after an upgrade). That avoids pid-reuse accidents. It sends SIGTERM, waits up to 10 s, then sends SIGKILL to everything still in the worker's session, which includes its llama-server.
- **Audit:** every request is appended to `gate-audit.jsonl` (0600) with time, the `SSH_CONNECTION` client address, the request (cut to 256 bytes, with control characters escaped by JSON), the verdict and the detail. Tokens are never logged.

**What remains trusted:**

- **sshd itself:** that it enforces `restrict`, `command`, `permitopen` and `permitlisten`.
- **The install step:** it uses the user's normal key and is approved in the plan prompt. It writes `gate.json` and the key line.
- **The node account:** the `mn-engine` binary, `gate.json` and the model index on the node. Anyone who can write as the node user can change all of these anyway.
- **The app on this machine:** it holds the spawn key's private half and the worker tokens.

**Residual risks:**

- **A compromised app, or a stolen spawn key:** it can start up to `max_workers` workers per node with models already on the node, for up to `max_lease_s` each, and use their GPU time and loopback ports in the gate range. It can stop or list those workers. Nothing more: no files, no shell, no other ports.
- **A worker token that leaks:** it allows inference on that worker until its lease ends.
- **Root:** if the key is installed for root with `allow_root`, root can bind loopback port 1 for `-R`. Install for an ordinary user.
- **Workers on loopback:** other local users on the node can connect to worker ports, but they still need the token.
- **Shared GPU:** llama-server and the GPU driver are shared with the node's other users.

## App-side flow

1. **Install:** generate a dedicated key in the key vault (comment `mn-spawn`). Build `plan_install_gate(node, probe, pubkey, &GateInstallOptions)`, show it, and run it over the normal session. The plan runs in this order: uploads, `edits` with `before_commands`, `commands`, then `edits` with `after_commands`. Apply each edit over SFTP as read, `FileOp::apply`, `write_atomic`, then `chmod <mode>`. `gate.json` is written before `gate-admin check`; the key line is added last.
2. **Spawn:**
   1. Check `SpawnPolicy::check`. Ask the user when `require_user_approval` is set.
   2. Connect with the spawn key and `exec(req.wire())`.
   3. Pass the result to `parse_gate_output`, which runs `check_against` on the reply.
   4. Forward a local port to `127.0.0.1:<port>` over the same spawn-key session (`forward_local`).
   5. Use `http://127.0.0.1:<local>/v1` with the worker token.
   6. Log the call with `audit_entry` and `outcome_text`; tokens are never logged.
3. **Remove:** `plan_remove_gate` removes the key line first, then stops every worker and deletes the gate files. `plan_uninstall` also stops gate workers.
