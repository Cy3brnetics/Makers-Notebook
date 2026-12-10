# ADR 0033: Squirrel container manager and the containers sandbox

- **Status:** Accepted (2026-12-09). Records decisions already made in `crates/mn-squirrel` and `crates/mn-containers`.
- **Goal:** two separate container jobs: a manager for the person's own containers, and a disposable place to run code that an AI wrote.
- **Details:** [docs/squirrel.md](../squirrel.md), [docs/containers.md](../containers.md), [docs/integration.md](../integration.md) §18 and §25.

## Decisions

### 1. Two crates, two audiences
- **Squirrel** is for the person, and has **no AI anywhere**: no model calls, and nothing registered as a gateway tool, so agents can neither see nor control containers through it.
- **The sandbox** (`mn-containers`) is for agents' code, and is what checks, tests and scripts written by BLADE or another agent run in.

### 2. Squirrel speaks the Engine API itself
- A hand-written HTTP/1.1 client over the local socket (Docker or Podman's compatible socket), an SSH stream-local channel, or `docker system dial-stdio` over SSH as a fallback. API version negotiated and capped; engines older than 1.40 refused. Compose actions use the docker CLI with a validated, fixed argv.
- SSH uses the app's known-hosts file: unknown hosts are refused until accepted, changed keys always.

### 3. Squirrel safety rules
- Every identifier is allow-list validated before it reaches the engine, an argv or SSH.
- Remote hosts are read-only by default; refusals are audited.
- Destructive actions need a single-use confirmation token bound to (host, action, target), valid 2 minutes; the worst ones also need the exact name typed.
- Cleanup never calls a blanket prune: the person ticks items, each is re-checked and removed by id. Secrets in env are masked. The update check is opt-in.

### 4. The sandbox never writes the project
- The command runs in a copy (`/work`); what changed comes back as a diff for the normal review flow. `.git`, `.maker`, `.env*` and key files are left out of the copy; the real project is not mounted unless asked (and then read-only).
- Fixed container flags: no network by default, read-only root, non-root user 65532, all capabilities dropped, no-new-privileges, pid/memory/CPU limits, no TTY, no docker socket, never privileged. Output is capped; timeouts kill by name; orphans are removed by a deadline label.
- Images are Wolfi-based, built locally from hard-coded templates and tagged by the Dockerfile's hash; nothing is pulled or built unless the person starts it.

### 5. Templates are deterministic and linted
- Hardened Wolfi Dockerfiles per stack render byte-for-byte from typed params, pass a built-in linter, and are pinned to digests only when the person asks. The UI builder uses them for the projects it generates.

## Consequences

- Agents get isolation without a container-management surface; people get a full manager without an AI attack path.
- Both need Docker or Podman; without one, the sandbox explains what is missing.

## Not done

- `run_check` does not yet offer "run in sandbox"; project Dockerfile lint findings are not in the problems view; `containers_build` returns its log only at the end.
