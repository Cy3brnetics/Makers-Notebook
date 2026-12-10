# Containers (Wolfi)

Two jobs, one crate (`crates/mn-containers`):

1. **A sandbox for AI-written code.** Checks, tests and scripts that BLADE or another agent writes run in a disposable, locked-down Wolfi container against a *copy* of the project, not on the host. What the command changed in the copy comes back as a diff for the normal review flow; nothing is written to the project directly.
2. **Container templates for vibe-coded projects.** Hard-coded, hardened Wolfi Dockerfiles per stack (and apko/melange files where those are the cleaner path), rendered byte-for-byte the same from typed params, checked by a built-in linter, and pinned to digests only when the user asks. The UI builder can add them to the projects it generates.

Everything shells out to the `docker` or `podman` CLI with a fixed argv. No shell runs on the host, and nothing is installed or pulled unless the user starts a build.

- `templates`: catalog, typed params, `render`, `render_declarative` (template text in `crates/mn-containers/templates/`)
- `lint`: the rules, `lint`, `lint_project`; `dockerfile`: the parser
- `pin`: `image_refs`, `apply_pins`, `pin_text`
- `detect`: stack detection
- `sandbox`: profiles, `run`/`run_with`, `ensure_image`, cleanup; `sandbox::workdir`: the copy and the diff
- `runtime`: docker/podman detection, `Runtime::build`
- `uibuilder`: `container_files` for generated projects

## Templates

| Template | Build stage | Final image | Verified here |
|---|---|---|---|
| `node` (npm or pnpm) | wolfi-base + `nodejs-24`, npm/pnpm, build-base and Python only for native addons | `static` + a staged Node runtime rootfs, the app | built and run, see [Measured](#measured) |
| `python` (uv or pip) | wolfi-base + `python-3.13`, uv or pip; venv in `/opt/venv` without pip/setuptools/wheel | `static` + staged `python-3.13-base` rootfs, the venv, the app | built and run |
| `rust` (static or glibc) | wolfi-base + `rust-1.100`, build-base, glibc-dev | `static` (glibc `crt-static`) or `glibc-dynamic` (dynamic) | static: built and run (generated Axum project); glibc: rendered and linted |
| `go` | wolfi-base + `go-1.26`, `CGO_ENABLED=0`, `GOTOOLCHAIN=local` | `static` + the binary | rendered and linted |
| `static-site` | optional Node build (`npm run build` → `dist/`) | `static` + Wolfi's `caddy` (staged), a Caddyfile, the site | built and run (generated website); the Node build stage ran in the React pair |
| `bun` | wolfi-base + `bun` | `static` + staged bun rootfs, the app | rendered and linted |
| `deno` | wolfi-base + `deno`, dependencies cached at build | `static` + staged deno rootfs, `deno run --cached-only` with permission flags | rendered and linted |
| `sandbox-base/python/node/rust/go` | | wolfi-base + the toolchain, `/work` and `/cache/*` owned by 65532 | base, python and node built and used |

Images are `cgr.dev/chainguard/wolfi-base`, `static` and `glibc-dynamic` (`:latest` until pinned). Wolfi has packages for every stack above (checked in the Wolfi index on 2026-11-19: nodejs-22/24/26, pnpm 10, bun 1.4, deno 2.8, python-3.12/3.13/3.14, uv, rust-1.100, go-1.25/1.26, caddy). The defaults are Node 24, Python 3.13, Rust 1.100 and Go 1.26; each is a param.

What every app template does:

- **Multi-stage.** Compilers, package managers and caches stay in the build stage. The final stage has no `RUN` at all, because `static` has no shell.
- **Runtime rootfs.** Interpreted stacks get their runtime with `apk add --root /rootfs --initdb <runtime> ca-certificates-bundle tzdata wolfi-baselayout`, copied onto `static`. No apk-tools, no busybox, no npm/corepack in the result.
  - The staged apk database (`/usr/lib/apk/db/installed`) is **kept**, so Trivy and Grype see every runtime package. Deleting it, as some "distroless" recipes do, hides packages from scanners and makes a zero-CVE result meaningless.
  - The staged `/etc/passwd`, `group` and `shadow` are removed so the base image's `nonroot` (65532) entry survives.
- **Nonroot.** `USER 65532:65532` in every final stage. The app's code is root-owned and read-only to it; only an optional `data_dir` (e.g. `/data`, declared as a `VOLUME`) is owned by 65532. The images run with `--read-only --tmpfs /tmp`.
- **Assets for binaries.** Rust and Go images carry only the binary, plus the `assets` you list (seed data, templates, migrations). Assets are copied read-only to `/app`, the working directory.
- **Exec form** `ENTRYPOINT`, a `HEALTHCHECK` that uses the runtime itself where one exists (`node -e fetch`, Python `urllib`, `bun -e`, `deno eval`; any answer below 500 counts as healthy), `EXPOSE` = `PORT`.
  - Go and Rust binaries and the Caddy site have no HTTP client in the image, so they get no HEALTHCHECK unless you pass `health_cmd` (e.g. an app `healthcheck` subcommand).
- **Labels**: `org.opencontainers.image.title`, `description`, `source`, `licenses`, `base.name` (plus `base.digest` once pinned) and `dev.makersnotebook.template`.
- **Reproducible order**: package lists sorted, labels and env in a fixed order, deterministic output (golden files in `tests/golden/`).
  - Wolfi is rolling, so `apk add` gets the newest package at build time. A pinned base digest fixes the starting point, not the package versions. That trade is how Wolfi images stay near zero CVEs.
  - For bit-for-bit timestamps add `--build-arg SOURCE_DATE_EPOCH=$(git log -1 --format=%ct)` to the build.
- **`.dockerignore`** with every template: `.git`, `.maker`, `.env`/`.env.*` (keeping `.env.example`), keys (`*.pem`, `*.key`, `id_*`), `.npmrc`/`.pypirc`/`.netrc`, dependency and build folders, `*.db`/`*.sqlite*`, logs, editor folders.
- **Lockfiles when present**: `npm ci`, `pnpm install --frozen-lockfile`, `bun install --frozen-lockfile`, `cargo build --locked`, `uv sync --locked`. Without a lockfile the template falls back to a plain install, so a fresh generated project still builds.
- **Install scripts only for listed packages.** npm 12 and pnpm 11 (Wolfi's current ones) no longer run dependency install scripts by default, which is good for supply-chain safety. A native addon such as better-sqlite3 then ships without its binding and fails at startup.
  - The node template's `allow_scripts` lists the packages that may run theirs; everything else stays blocked.
  - npm 12 refuses `--allow-scripts` on a project install, so the list goes into a private `--userconfig` file (`allow-scripts=better-sqlite3`).
  - pnpm 11 reads `allowBuilds` from `pnpm-workspace.yaml`; the template writes one only when the project has none.
  - Stack detection fills the list from known native addons (better-sqlite3, sqlite3, bcrypt, argon2, canvas, node-pty, serialport, …).

Params are typed (`TemplateParams`, serde-tagged by `"template"`, every field defaulted) and validated so they cannot add an instruction, a `$(…)` expansion or a secret:

- paths have a fixed character set and no `..`;
- ENV values may not contain `$`, a backtick or a newline;
- ENV names that look like secrets are refused;
- descriptions are escaped into quoted labels.

### Pinning

Templates render `image:latest`. The linter reports each unpinned image (`unpinned-image`, warning) until the user presses **Pin**.

- **Pin** resolves the digest with `docker buildx imagetools inspect <ref> --format {{.Manifest.Digest}}`, falling back to the digest of a locally pulled image, and rewrites `image:latest` to `image:latest@sha256:…`. Only the references change.
- `PinMode::MissingOnly` (the default) never touches a pinned reference. Updating is a deliberate `PinMode::Refresh`.
- Nothing in the crate pins on its own, and the new text goes back to the caller for review.

### apko and melange

| Variant | Files | Why |
|---|---|---|
| Go, Rust | `melange.yaml` (the binary as a Wolfi package) + `apko.yaml` (image from packages) | A compiled app is a natural package; the image needs no Dockerfile and apko writes the SBOM. |
| Static site | `melange.yaml` (site + Caddyfile as a package) + `apko.yaml` (caddy + it) + Caddyfile | Same; the image is two packages. |
| Sandbox images | `apko.yaml` | Pure package sets plus directories owned by 65532 (`paths:`). |
| Node, Python, Bun, Deno | none | Resolving npm/PyPI dependencies inside melange is heavier than the Dockerfile, for no gain. |

apko and melange are not installed here, so these files are rendered and structure-checked by the tests (keys, no tabs, `run-as: 65532`, the local repo for the melange package) but **not built**.

### The UI builder's projects

`uibuilder::container_files` returns the container files for a generated project. It knows the generator's layouts:

| Generated | Container files |
|---|---|
| `node-express` | node template: `server.js`, port 3001, build tools for better-sqlite3, `DB_PATH=/data/app.db`, `HOST=0.0.0.0`, a `/data` volume |
| `python-fastapi` | python template: `uvicorn app:app --host 0.0.0.0 --port 8000`; `app.db` becomes a link into `/data` (the app writes SQLite next to `app.py`); health probe on `/api/state` |
| `rust-axum` | rust template (static), the `<slug>-server` binary, `seed.json` as an asset (the server seeds from `./seed.json`), port 3002, `DB_PATH`, `HOST` |
| `website-static`, `html` | static-site, no build (html with SPA fallback) |
| `react`, `vue`, `svelte`, `sveltekit` | static-site with `npm run build` (`dist/`, SvelteKit `build/`) |
| `tauri-app` | static-site of the web part, with a note that Tauri commands need the desktop shell |
| frontend + `node-express` | one image: frontend built in its own stage and copied to `/app/web/dist`, where the server looks for it |
| frontend + `python-fastapi`/`rust-axum` (and html/sveltekit + express) | `server/Dockerfile`, `web/Dockerfile` (Caddy with `/api/*` proxied to `api:<port>`) |

Every set also gets a `compose.yaml` that runs it hardened: `read_only`, `tmpfs: /tmp`, `cap_drop: ALL`, `no-new-privileges`, `user: "65532:65532"`, a data volume.

**Generator:** the Express, Axum and FastAPI servers read `HOST` (default `127.0.0.1`), so the images' `HOST=0.0.0.0` makes them reachable through `-p`. FastAPI also reads `DB_PATH` and `PORT`.

## Linter

`lint(text)` returns findings sorted by line. `passes()` means no errors and no warnings; advice may remain. Every template passes once pinned (the tests check all of them and their variants).

| Rule | Severity | Flags |
|---|---|---|
| `root-user` | error | final stage without `USER`, or `USER root`/`0` (warning when the base is a Chainguard nonroot image) |
| `pipe-to-shell` | error | `curl … \| sh`, `wget … \| bash`, `bash <(curl …)`, `sh -c "$(curl …)"`, pipes into python/node/perl |
| `secret-in-arg-env` | error | ARG/ENV whose name looks like a secret (`*_TOKEN`, `*PASSWORD*`, `API_KEY`, …; not `*_FILE`/`*_PATH`), or whose value matches a known key format |
| `secret-literal` | error | a known key format (GitHub, AWS, OpenAI, Anthropic, Slack, Stripe, JWT, private keys) anywhere else, e.g. in a `RUN git clone https://ghp_…@` |
| `expose-invalid` | error | `EXPOSE` that is not a port or range |
| `shell-form` | warning, **error** on shell-less bases | shell-form `CMD`/`ENTRYPOINT`/`HEALTHCHECK`; shell-form `RUN` on `static`/`glibc-dynamic`/`scratch`/distroless |
| `parse-error` | error | no `FROM`, unknown instruction, unterminated heredoc |
| `unpinned-image` | warning | `FROM`, `COPY --from=` or `RUN --mount=from=` without `@sha256:`; says so when the tag is `latest` |
| `add-local` / `add-remote` | warning | `ADD` for local non-archive files; `ADD <url>` without `--checksum` |
| `final-not-minimal` | warning | final image on a `-dev`/SDK image, or installing build tools (build-base, gcc, git, curl, npm, pip, `*-dev`…) in the final stage |
| `pkg-cache` | warning | final stage leaves apk/apt/yum/pip/uv/npm/yarn/pnpm caches (no `--no-cache`, `--no-cache-dir`, cleanup or cache mount) |
| `no-workdir` | warning | relative COPY/ADD destination with no `WORKDIR`; relative `WORKDIR` |
| `expose-mismatch` | warning | `EXPOSE` disagrees with `ENV PORT`/`*_PORT`, a `--port`/`--listen` flag or the HEALTHCHECK URL |
| `sudo`, `chmod-777` | warning | `sudo` in RUN; `chmod 777`/`a+w`/`o+w` |
| `no-dockerignore` | warning | (project lint) `COPY .` with no `.dockerignore` next to the Dockerfile |
| `non-wolfi-base` | info | final image on debian/ubuntu/alpine/node/python/… |
| `no-healthcheck`, `missing-labels`, `maintainer` | info | |

To suppress a rule, put `# mn-lint ignore=rule-a,rule-b -- why` before the instruction, or `# mn-lint global ignore=rule -- why` for the whole file. Suppressed findings are counted.

App templates never suppress anything. Sandbox images suppress only `final-not-minimal`, because the toolchain is the point, and the file says so.

`lint_project(root)` lints every `Dockerfile`, `Containerfile`, `*.Dockerfile` and `Dockerfile.*` up to four folders deep, skipping dependency and build folders.

The parser handles parser directives (`syntax`, `escape`), continuations with comment and blank lines inside them, BuildKit heredocs, flags, JSON form, stages, stage inheritance and global `ARG` defaults in `FROM`.

## Sandbox

```rust
let rt = mn_containers::detect_runtime();              // Ready / NotInstalled / NotRunning + explanation
mn_containers::sandbox::ensure_image(&rt, SandboxStack::Python)?;   // once; needs network
let req = SandboxRequest::new(vec!["python3".into(), "-m".into(), "pytest".into()], SandboxProfile::auto(&root));
let result = mn_containers::sandbox::run_with(&root, &req, &rt, &RunOptions::default())?;
```

### What a run guarantees

- **The project is never written.** The command runs in `/work`, a copy made in a private folder (`0700`, under the OS temp dir by default).
  - In a git repo the copy is `git ls-files --cached --others --exclude-standard`; otherwise the folder is walked.
  - Always left out: `.git`, `node_modules`, `target`, `.venv`, `__pycache__`, `.maker` and similar folders, symbolic links that are absolute or leave the project (never followed), sockets and devices.
  - Left out unless `include_env_files`: `.env*` (not `.env.example`), keys and credential files.
  - Copies over 512 MB or 50,000 files are refused; single files over 100 MB are skipped and listed.
- **The diff comes back for review.** After the run, files the container user created are opened up by a helper container, which touches only entries owned by 65532 and never follows a link. Then the copy is compared with what went in:
  - each change is `added`, `modified` or `deleted`, with sha256 and size;
  - small UTF-8 files carry `before_text` and `after_text`;
  - the before-text is read from the project only if the file still matches what was copied. A file the user edited during the run is noted, never shown as "before";
  - new files in build folders or matching `.gitignore` are counted, not listed.
  - The copy is then deleted (`keep_workdir` keeps it and returns its path).
- **The real project is not mounted** unless `mount_project_readonly` is set (then read-only at `/project`). It is off by default because that view would include the `.env` files and keys the copy leaves out.
  - The node profile mounts the project's own `node_modules` read-only at `/work/node_modules` when it exists, so tests run offline.
- **Container flags**, always, from a fixed argv:
  - isolation: `--network none` (only `allow_network` switches to the default bridge, never `host`), `--read-only`, `--tmpfs /tmp` (also `HOME`), `--user 65532:65532`, `--cap-drop ALL`, `--security-opt no-new-privileges`;
  - limits: `--pids-limit`, `--memory` (no extra swap), `--cpus`;
  - housekeeping: `--init`, `--log-driver none` (output is never stored by the daemon), `--rm`, a unique `--name`, labels `dev.makersnotebook.sandbox{,.run,.deadline}` and `dev.makersnotebook.project`.
  - Never: `--privileged`, `--cap-add`, devices, the docker socket, a TTY.
- **The command is an argv**, passed verbatim after the image. A shell exists only inside the container (`["sh","-c","…"]`), and the host environment is never passed in.
- **Timeout**: at the limit the container is killed by name (`kill --signal KILL`), then removed. stdout and stderr are capped (first quarter and last three quarters kept, default 256 KiB each), read to the end so a chatty command never blocks, with colour codes stripped.
- **Orphans**: `cleanup_orphans` removes sandbox containers past their deadline label (left by a crash). Containers of live runs are inside their deadline and stay.

### Profiles

| Profile | Image packages | Cache volumes (per project) | Limits (default) |
|---|---|---|---|
| base | bash, git (+ busybox) | none | 2 GB, 2 CPUs, 512 pids, 300 s |
| python | python-3.13, py3.13-pip, uv, bash, git | pip, uv, venv (`VIRTUAL_ENV=/cache/venv`) | 2 GB, 2 CPUs, 512 pids, 300 s |
| node | nodejs-24, npm, pnpm, bash, git | npm, pnpm | 2 GB, 2 CPUs, 512 pids, 300 s |
| rust | rust-1.100, build-base, bash, git | cargo (`CARGO_HOME`), target | 4 GB, 4 CPUs, 1024 pids, 900 s |
| go | go-1.26, bash, git | go (`GOPATH`), go-build | 3 GB, 4 CPUs, 1024 pids, 600 s |

- **Sandbox images** are built locally from the `sandbox-*` templates as `mn-sandbox-<stack>:<12 hex of the Dockerfile's sha256>`. A changed template gets a new tag, and `ensure_image` never rebuilds an existing one.
- **Cache volumes** are named `mn-cache-<folder>-<8 hex of the path>-<kind>`, for example `mn-cache-makers-notebook-1a2b3c4d-npm`. Docker's copy-up gives a fresh volume the 65532 ownership of the image's `/cache/<kind>`.
- **Offline runs** also set `PIP_NO_INDEX`, `UV_OFFLINE`, `npm_config_offline`, `CARGO_NET_OFFLINE` or `GOPROXY=off`, so package managers fail fast with a clear message.
- **Preparing a project.** `SandboxProfile::prepare_commands()` lists what to run once with network to fill the caches: `uv venv` + install, `npm ci`/`pnpm fetch`, `cargo fetch`, `go mod download`.
- **No runtime.** `detect_runtime` explains what is missing: neither CLI on `PATH` (with install commands per OS), or the daemon is unreachable (start it, or check group access).
- **Rootless Docker and Podman** work. Under SELinux the private run folder is mounted with `:Z`; the optional project mounts are not relabelled.

## Stack detection

`detect(root)` looks at the project root and its immediate subfolders (UI builder pairs are `web/` + `server/`):

| Files | Stack | Template / sandbox |
|---|---|---|
| package.json + lockfile (npm, pnpm; yarn noted) | node, or static-site when it is a Vite/SvelteKit/Astro frontend with no server dependency | node / static-site; node sandbox |
| package.json + bun.lock(b) | bun | bun |
| deno.json(c) | deno | deno |
| pyproject.toml, requirements.txt, setup.py, Pipfile (uv.lock, poetry.lock) | python; FastAPI/uvicorn → `uvicorn app:app` on 8000, gunicorn, Flask | python |
| Cargo.toml (package and `[[bin]]` names; workspaces get advice) | rust | rust |
| go.mod (`main.go` or `cmd/*/main.go`) | go | go |
| index.html without package.json | static-site (no build) | base sandbox |
| src-tauri/tauri.conf.json | tauri: the web part as a static site, with a note | node sandbox |
| platformio.ini | platformio: **host toolchain recommended** | none |

PlatformIO is marked host-only on purpose. A Wolfi Python image can `pip install platformio`, but PlatformIO downloads each platform's toolchain on first build. That needs network for the first build of every project, and the toolchains are large. Uploading and monitoring also need the USB serial device, which the sandbox never passes through. The app's PlatformIO integration on the host is the better place.

## Wiring (for the app shell)

The crate has no app dependencies; these are the hooks for the shell (`src-tauri`) and other crates.

**Tauri commands** (run the runtime ones off the main thread):

- `containers_runtime_status() -> RuntimeStatus`
- `containers_detect(project) -> Detection`
- `containers_templates() -> Vec<TemplateInfo>`: the catalog with default params.
- `containers_render(params, pins) -> Rendered` and `containers_render_declarative(params)`: pure previews.
- `containers_lint(text) -> LintReport`, `containers_lint_rules() -> Vec<Rule>`, `containers_lint_project(project) -> ProjectLint`
- `containers_pin(project, path, mode) -> PinOutcome`
  - The **Pin** button: needs network, returns new text.
  - Show the diff and write through the normal write path, never automatically.
- `containers_build(project, dir, tag) -> log`: `Runtime::build`; long, needs network.
- `sandbox_profiles(project)`: the auto profile, all profiles and their `prepare_commands`.
- `sandbox_prepare(stack) -> ImageInfo`: `ensure_image`; network, asks first.
- `sandbox_run(project, request) -> SandboxResult`
- `sandbox_cleanup()`: `cleanup_orphans`, at app start.
- `sandbox_reset_caches(project)`: `remove_cache_volumes`.
- `sandbox_remove_images()`

**AI tool `sandbox_run`** (mn-mcp, `Safety::StateChanging`, group `code`):

- Input: `command` (argv, 1-256 items), `profile` (`auto|base|python|node|rust|go`, default auto), `allow_network` (default false), `timeout_secs` (≤ 1800), `workdir` (project subfolder), `env` (string map).
- Approval: ask once per session and profile for offline runs; ask on **every** call with `allow_network: true`.
  - `describe` shows `$ <argv> (sandbox: <profile>, network off, <n> s)`.
- Returns status, exit code, duration, the capped stdout/stderr (sanitised with the privacy policy, like `run_check`) and `files_changed`.
  - The changes go into the same review UI as an agent run's changes (path, kind, before/after text). Applying writes `after_text` through the normal write path, after checking the project file still has `before.sha256`.
  - Binary changes need `keep_workdir`.
- `run_check` can offer "run in sandbox" for a saved check as `["sh","-c",<command>]` in the auto profile.

**Library → Containers:**

- One card per `catalog()` entry, grouped App and Sandbox: name, summary, runtime base, apko badge, notes.
- **Preview** renders the defaults. The params form is the `defaults` JSON (`TemplateParams` serialises flat, every field optional on the way back).
- **Add to project** writes the rendered files into a chosen folder through the plan/diff/write flow.
- **Lint** shows findings with lines; **Pin** as above.
- Lint findings of the project's own Dockerfiles (`lint_project`) belong in the problems view.

**UI builder** (`mn-uibuilder`, not changed by this crate):

- After generating, call `mn_containers::uibuilder::container_files(&UiContainerRequest { target, backend, out_dir, name: d.slug(), rust_bin: Some(format!("{}-server", d.slug().replace('_', "-"))) })` and add each file as a `GenFile`.
  - Use `write_once: true`, so a user's pins and edits survive regeneration. Or put it behind an "Add container files" toggle.
- One-line generator changes so the containers are reachable through `-p`:
  - `templates/node-express/files.txt`: `app.listen(port, process.env.HOST || "127.0.0.1", …)`.
  - `templates/rust-axum/files.txt`: bind `format!("{}:{}", std::env::var("HOST").unwrap_or_else(|_| "127.0.0.1".into()), …)`.
  - `templates/python-fastapi/files.txt` (optional; the image already works): `uvicorn.run(app, host=os.environ.get("HOST", "127.0.0.1"), port=int(os.environ.get("PORT", "8000")))` and `DB_PATH = Path(os.environ.get("DB_PATH", HERE / "app.db"))`.

## Measured

On this machine (Docker 29.10, amd64, 2026-11-19). "Disk" is what `docker images` calls disk usage (unpacked), "content" is the compressed size pulled from or pushed to a registry.

| Image | Disk | Content | What was checked |
|---|---|---|---|
| `cgr.dev/chainguard/static` (base) | 3.8 MB | 0.46 MB | |
| `cgr.dev/chainguard/wolfi-base` (base) | 27.8 MB | 8.2 MB | |
| python template: the UI builder's generated FastAPI project, unmodified | 121 MB | 30.9 MB | built in 10-30 s; run with `--read-only --cap-drop ALL`: seeded list, a POST written through the `app.db` link into the `/data` volume, the UI at `/`, healthy, user 65532, no `/bin/sh` |
| python template: test fixture (FastAPI + SQLite) | 120.8 MB | | same checks, from the test suite |
| node template: the generated Express project (better-sqlite3 `^11.3.0`), unmodified | 251 MB | 64.4 MB | built in 63 s; layers: static 3.3 MB + Node 24 runtime rootfs 149 MB + app 34 MB; API answers inside, healthy, 65532, no shell; **not reachable via `-p`** until the generator reads `HOST` |
| node template: test fixture (Express + better-sqlite3 `^12`) | 229.8 MB | | HTTP 200 via `-p`, healthy, from the test suite |
| node template, pair: the generated React + Express project | 251 MB | | built in 67 s (Vite build stage + server); `/` serves the built app from `/app/web/dist`, `/api/products` answers; healthy |
| rust template (static): the generated Axum project | 12.2 MB | 3.1 MB | built in 87 s (rust-1.100, bundled SQLite); `static-pie linked`; seeded list and a POST into `/data/app.db` on a read-only root |
| static-site template: the generated website | 86.1 MB | 20.8 MB | pages with gzip and security headers, no `Server` header; `Dockerfile`, `Caddyfile`, `compose.yaml` and dotfiles answer 404; no shell |
| `mn-sandbox-base` | 99.2 MB | 29.3 MB | |
| `mn-sandbox-python` | 250 MB | 69.5 MB | |
| `mn-sandbox-node` | 346 MB | 88.1 MB | |

The Express and Axum servers bind `127.0.0.1`, so they were probed from a sandbox container joined to their network namespace (`--network container:…`), not through `-p`.

A sandbox run on a small project took 1.5-1.7 s cold and 0.55 s warm for the container part (`duration_ms`). Copying, the permission fix-up and the diff add little for small projects.
- Python: `uid=65532`, `net=blocked`, `/etc` read-only, `/tmp` writable, `.env` absent, `out.txt` added and `data.txt` modified in the report, the project untouched.
- Node: `node v24.22.3 uid 65532 net=blocked EAI_AGAIN`.
- Limits: a 3 MB output capped to 64 KiB, `sleep 60` killed at 3 s, a fork loop stopped by `--pids-limit 32`.

The Node runtime rootfs is most of the Node image: `nodejs-24` pulls ICU with full data. Wolfi also has `nodejs-24-minimal`, untested here.

## Tests

```sh
cargo test -p mn-containers                     # parser, linter, templates (+ golden files), pin, detect, sandbox argv/copy/diff, UI builder
MN_UPDATE_GOLDEN=1 cargo test -p mn-containers --test templates   # rewrite golden files after a template change; review the diff
MN_CONTAINERS_DOCKER=1 cargo test -p mn-containers --test docker -- --nocapture --test-threads=2
```

The Docker tests need a runtime and network (image builds). They create only `mn-sbx-*` containers, `mn-sandbox-*`/`mn-containers-test-*` images and `mn-cache-*` volumes, and remove the test ones by name.

## Not done

- apko/melange variants are not built (no apko/melange here).
- Go, Bun, Deno and Rust-glibc images are rendered and linted, not built here.
- No CVE scan is run by this crate. Trivy and Grype see the packages because the apk database is kept; the `cve-audit-and-remediation` workflow can run them on a built image.
- `containers_build` returns the log at the end instead of streaming it.
- Sandbox images use the default versions. `ensure_image_for` builds others, but profiles do not expose that yet.
- Windows hosts: the sandbox works through Docker Desktop's Linux VM in principle, but symbolic links are skipped there and it was not tested.
