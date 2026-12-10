# Changelog

All notable changes to the **Maker's Notebook** project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

---

## [Unreleased]

### Changed (speed roadmap, Phase 1)
- **mimalloc** is the global allocator in the desktop app and `mn-server`.
- **SQLite tuning in one place** (`mn-sqlite::tune`). Every file-backed store (search, code index, inventory, plans, assistant memory) now opens with:
  - WAL;
  - `synchronous=NORMAL`;
  - a 256 MiB memory map;
  - `temp_store=MEMORY`;
  - a 5 s busy timeout.

  Before, the stores used different subsets of these, and assistant memory had none.

### Security
- **Private keys could be copied into `.maker/` and pushed.**
  - **Cause:** the Claude Code run baseline (`.maker/cache/claude-baselines/objects/`) stored a copy of every small project file. This included `.env`, `*.pem`, `id_ed25519` and any file containing a pasted private key.
    - Each copy was named by its hash, so the project's own `.gitignore` rules no longer matched it.
    - Nothing ignored `.maker/cache` either, despite the module docs. A `git add -A` followed by a push would publish the copies.
    - In a workspace, snapshots and file history (`<workspace>/.maker/snapshots`, `.maker/history`) had the same gap.
  - **Fix:**
    - The baseline never stores a credential file (same globs as the firewall's `HARD_DENY`) or any content holding a private key. These files are tracked by hash only: changes are listed but cannot be shown or undone.
    - Stores from older versions are scrubbed of such copies once, on the next run.
    - Opening a project, starting a run, or creating a project writes `.maker/.gitignore`. It covers `cache/`, `snapshots/`, `history/`, `sync/`, `trash/`, `secrets/`, `vault/`, `config.local.json`, `workspace.json` and `ai_budget.json`, and keeps any user lines.
    - Sync never sends `.maker/snapshots` or `.maker/history`.
    - New project templates also ignore `.env*`, `*.pem`, `*.key` and `id_*` at the root.
  - **Not affected:** `.maker/notes.keyring.json` (wrapped keys only), agent signing keys, the SSH key vault, WireGuard keys and the Response Vault. All of these live in the app data folder or the OS keychain.

### Audit fixes (2026-12-09)
A codebase audit for half-finished work, then fixes for every finding. Many of these are not yet tried against real services or hardware; those are marked.
- **Flows:** serial line and regex triggers, a loopback webhook trigger (127.0.0.1, bearer token), idle, BLE and cron triggers; a Delegate node that runs a step on a pool model (`auto`/`local`/`cluster`/`cloud`); every documented topic now has a publisher, and the checker warns about topics with none; `check_finished` carries pass/fail counts and duration.
- **MCP:** remote servers over Streamable HTTP and SSE (token kept in the keychain); `roots/list` and `ping`; a `flash_firmware_file` tool (probe-rs flags not tried on hardware).
- **Agents:** several instances of one CLI (`claude-code@work`), a custom CLI runner, offline cache, cost estimates and enforced caps; reviewer findings parsed; plan steps hand off to agents and fold results back; Sub-agents panel in the chat column; `role:autocomplete`, `role:quick` and `role:embeddings` are used; local models get their tool list trimmed to the model's tool-count hint.
- **Assistant, voice and channels:** the cloud-send check and microphone policy are enforced (policy has UI); persona lines are used; end-of-day consent batching; cloud TTS against an OpenAI-compatible `/v1/audio/speech` server; Matrix, Signal and email channels; the daemon runs checks and headless CLIs and has a Settings section.
- **Planner and radio:** ICS repeat rules and time zones (with warnings for what is not supported); plans mirror commands; separate TX/RX DCS codes with polarity, and power levels.
- **Lab tools:** netlist import, off-board and isolated-copper DRC warnings; spool tags and NFC UIDs; rsync check and G-code summary in Transfers; vault stats and passphrase/purge; SCPI device list; `library_missing_includes` scans `.scad` files; view a file at a commit; remote exec; private-key export from the key vault.
- **Settings now take effect:** serial baud rate, `auto_handoff` on upload, `virtual_desktop`; unknown toolchain names are kept instead of dropped.
- **UI:** backend events refresh open columns and raise toasts (inventory imports, calendar, webhooks); approval and Ham PTT retry; "Open in hex view" for files over 16 MiB; the status bar shows the active file; removing a transfer endpoint or printer asks first; Launcher flyouts are skinned per design; closing a project stops its language servers and symbol index.
- **Engine and cluster:** host removal and staleness, fleet queue, provenance and integrity views, privacy commands, model archive and app info reachable from the UI.
- **Plugins:** file associations (`mn.file()` / `mn.onFile`).
- **Packaging and CI:** the PKGBUILD builds and installs `blade-daemon` and `mn-engine` plus a systemd user unit; CI adds cargo-deny, web and loop-contract jobs; Android id `dev.makersnotebook.mobile`; unused dependencies removed; ADRs 0030–0035, README and roadmaps updated.
- **Removed:** the unused `applyOps` flow wrapper and other dead code.
- **No flicker on reload**: the start screen no longer flashes before the last project reopens, the saved column layout appears together with the project instead of after an empty strip, and the saved design is applied before the first paint (`public/preboot.js`).
- **Cluster reconnect:** offline nodes get a Reconnect button. It opens a fresh SSH session, restarts the node agent if it is not answering (an "until app exit" lease stops it when the app quits), and skips the retry backoff. When the node's key is in a locked key vault, the card asks for the vault passphrase inline (or uses the one saved in the OS keychain) and reconnects every waiting node. Fleet now shows this machine's real GPUs and free RAM instead of "No GPU · 0 MB".
- **Cluster models:** the "put a model on this node" pickers were always empty (the panel was never given the catalog or the local models). Both now list models with a fit mark for the node (fits GPU / GPU + RAM / too big, too-big ones disabled) and preselect the largest that fits the GPU. Installed nodes get "Update agent…", which stops the agent, sends this machine's mn-engine and fetches its llama.cpp build on the node.
- **Fleet "Start worker" without a spawn gate:** it used to go through the gate even when the gate was never installed, so the node refused its key ("authentication failed"). Nodes now record whether the gate is installed; without it, Start runs the model through the node's agent, and the Fleet panel shows "gate installed" / "no gate" with Install or Remove accordingly.
- **Models (December 2026 releases):** the built-in catalog adds MiniCPM5 1B, 2B and 15B-A2.5B, Inkling 2 Mini (vision) and Qwen 4 35B-A3B (IQ4_XS for about 40 GB RAM+VRAM, IQ2_M for 32 GB machines). The bundled llama.cpp moves from b12503 to b13044, the first pin that runs these architectures (no flags removed; checked against its `--help`). Qwen 4 uses the Qwen 3.5 tuning profile.

### Added (BLADE manager, assistant and automation; ADRs 0030–0035)
- **Background service (`blade-daemon`, `crates/mn-daemon`):** a headless binary that runs scheduled flows, a rule-based heartbeat, the morning briefing, the manager tick and the phone bot while the window is closed; the app attaches over loopback with a per-start bearer token; closed-window autonomy is capped at Ask; systemd user unit in `packaging/systemd/` (ADR 0030).
- **Phone channels (`crates/mn-channels`):** a Telegram bot with one-time pairing codes, a numeric-id allowlist, expiring Confirm buttons, the guard and injection scan on every message, rate limits and transcribed voice notes. Matrix (unencrypted rooms), Signal (via `signal-cli`) and email (outgoing SMTP) were added in the audit fixes below. Not tried with a real bot (ADR 0030).
- **Voice (`crates/mn-voice`):** hands-free conversation (`Ctrl+Alt+K`) with an energy VAD and barge-in, whisper.cpp built by the app, a no-model intent table, voice edits that always need approval, one voice bus with per-agent voices, the Piper catalogue and Kitten TTS (ADR 0031).
- **Assistant (`crates/mn-assistant`):** the compiled-in constitution and autonomy dial, opt-in ambient sources, proactive suggestions, consented memory, briefings, a quick-command grammar and a hash-chained audit log; the orb avatar (`docs/assistant-voice-avatar.md`).
- **Manager (`crates/mn-manager`):** goal → plan proposals with a strict schema, rule-table routing over skill cards, review probes, escalation, work orders, fan-out and a daily standup (ADR 0032).
- **Flows (`crates/mn-flow`):** visual automations on a node canvas or as Scratch-style blocks, stored as `flows/<name>.flow.json`; a pure deterministic executor with capability grants, unattended rules, triggers, a debugger and replay (`docs/flows.md`, ADR 0034).
- **Blade eval (`crates/mn-eval`):** 31 golden tasks graded by deterministic checks on every model tier, an Eval tab, a spend cap and skill cards; first matrix in `eval/2026-11-20/` (the 6B tier has no model yet).

### Added (containers, imaging, design tools)
- **Squirrel (`crates/mn-squirrel`):** a container manager with no AI in it: hosts (local and SSH), containers, compose stacks, images, volumes, networks, safe cleanup, alerts and hard-coded security checks (`docs/squirrel.md`, ADR 0033).
- **Containers sandbox (`crates/mn-containers`):** AI-written checks and scripts run in a disposable, locked-down Wolfi container against a copy of the project and come back as a diff; hardened Wolfi templates, a Dockerfile linter and opt-in digest pinning (`docs/containers.md`, ADR 0033).
- **Imaging (`crates/mn-imaging`):** deterministic image and SVG tools (measure, describe, tile, compare, edit, sanitize) exposed as gateway tools in group `image`; external programs optional and sandboxed (ADR 0035).
- **Provenance (`crates/mn-provenance`):** per-agent Ed25519 keys, a signed hash-chained ledger of chat, actions, edits, plans and runs, agent-signed commits checked against git, and read-only verified model weights (`docs/provenance.md`).
- **Circuits (`crates/mn-circuit`):** breadboard, schematic and 2-layer PCB views of `circuits/<name>.circuit.json`, with checks, exports and typed ops for Blade (`docs/circuits.md`).
- **UI builder (`crates/mn-uibuilder`):** drag components onto a canvas and generate byte-identical projects from hand-written templates (web, desktop/mobile-style, ESP32 dashboards); the AI edits designs only through typed ops (`docs/ui-builder.md`).
- **Wiki manager (`crates/mn-wiki`):** Markdown wikis across projects plus offline Kiwix ZIM archives, also as a privacy-filtered context source for the AI (`docs/wiki-manager.md`).

### Added (distribution)
- **Android scaffold (`android/`):** a Tauri 2 mobile project (`dev.makersnotebook.mobile`) wrapping the browser build with USB-OTG serial and barcode-scanner plugins, and a mock-IPC smoke test (`npm run android:smoke`). `tauri android init` has not been run and no APK has been built (ADR 0018).
- **Private plugin registry:** the `plugin-registry` CLI (`mn-plugins`) publishes signed plugin bundles with an attestation and imports them against a pinned key; static HTTPS hosting with Caddy (`packaging/plugin-registry/`).

### Added (built-in model engine, ADR 0024)
- **Models column** (`Ctrl+K ;`, "Models" in the tool rail): runs local models with no LM Studio or Ollama.
  - **What it manages:** its own copy of llama.cpp's `llama-server` (pinned build `b12503`), its own model store, and Unsloth's GGUF catalog with Unsloth's sampling settings.
  - **Runtime:** download the prebuilt build (Vulkan or CPU, SHA-256 checked against the release), or build it from source the way Unsloth does (CUDA, Vulkan, Metal or CPU, detected).
  - **Models:**
    - download from Hugging Face, resumable and checked against the LFS SHA-256;
    - or import from LM Studio, the Hugging Face cache or the llama.cpp cache (a free reflink copy on btrfs and XFS).
    - The vision projector is fetched only on request.
  - **Fit per model:** each model shows a hardware fit (GPU, split, CPU, too big) from a GGUF header reader and a hardware probe. MoE models keep their experts on the CPU when VRAM is short.
  - **Server:** loopback only, with a random API key per start. One slot, thinking off unless enabled.
  - **AI chat:** a running model becomes provider `engine`, and the chat can pick it ("Use in AI chat"). Its key is read from the engine folder, so the vault need not be unlocked.
  - **Status bar:** a chip shows the running model. It was written by the local model itself; see `self-hosting-roadmap.md` §1b.
- **`mn-engine` CLI:** the same engine without the app, sharing its folder: `hw`, `catalog`, `list`, `pull`, `import`, `rm`, `runtime status|download|build`, `serve`, `args`.

### Added (AI cluster, ADR 0025)
- **Cluster section in the Models column:** borrow other machines' GPUs over SSH.
  - **Adding a node:** give a host and user, with your SSH key file, a vault key or a one-time password used only to install a key. Host keys are checked on first use.
  - **Probe:** it reports OS, glibc, GPU and VRAM, RAM, disk, sudo, systemd, the Vulkan loader and libgomp.
  - **Install plan:** shows every remote command before anything runs. It uploads the app's own `mn-engine` as the node agent and runs it on loopback, with a token, as a systemd user unit or under `setsid`.
  - **No root needed:** a missing Vulkan driver or OpenMP runtime is fetched into the agent's folder (Rocky and Fedora via `dnf download` and `rpm2cpio`; Debian and Ubuntu via `apt-get download`). Tested on Rocky Linux 10 with an RX 580: Qwen3.5-9B at 27 tok/s through the app, against 6.7 tok/s on the local GTX 1660.
  - **Transport:** an SSH tunnel kept by the app, with a WireGuard option that shows its privileged commands first.
  - **Using a node:** a running node model becomes AI provider `node-<id>`.
  - **Models:** pull them on the node, or copy them from this machine. Nothing moves unless you choose.
  - **Pooled VRAM:** experimental llama.cpp RPC that splits one model across machines.
  - **Leases:** until the app exits (the default), or 1, 4 or 12 hours. The audit log is `cluster/audit.jsonl`. Uninstall removes everything from the node.
- **`mn-engine agent` and `mn-engine rpc`:** the node side, also usable by hand. CUDA prebuilt runtimes are offered for nodes.

### Added (plugins and the agent skill, ADR 0026)
- **Plugins:** extend the app without touching its source. A plugin is a folder with `plugin.json`, `main.js` (QuickJS: 32 MB, 2 s per call, no Node APIs) and an optional `ui/` page. Project plugins live in `.maker/plugins/<id>`; user plugins live in the app data folder.
  - **What a plugin can add:** columns (sandboxed iframes with an opaque origin, styled by the active design), tool-rail commands, status-bar items, file viewers, and MCP tools named `plugin_<id>_<name>`.
  - **Capabilities:** every capability is declared and checked on each call. Serial writes, instruments, power and motion control cannot be granted.
- **Plugins column (`Ctrl+K '`):**
  - **Quarantine:** new or changed plugins wait for review.
  - **Review screen:** capabilities in plain words, every file, validation errors, Approve, Approve without some capabilities, and Reject.
  - **Pinned approvals:** an approval is tied to a hash of the files and kept outside the project.
  - **Dev mode:** hot reload with the same capabilities.
  - **Ask AI to review:** opens the chat with the plugin's files and an audit prompt.
  - **Logs** for each plugin, and a **kill switch** (`Ctrl+Alt+Shift+K`).
- **The `maker-plugin` skill** for every agent:
  - **Claude Code runs** get it in `.claude/skills/` (setting `teach_plugins`, on by default; the files show in the run's review).
  - **Terminal agents:** "Add plugin skill" writes it to `.agents/skills/` and `.gemini/skills/`.
  - **The built-in chat** lists skills in its system prompt and loads them with `read_skill`.
  - **Agent tools (MCP):** `plugin_list`, `plugin_scaffold`, `plugin_validate`, `plugin_reload`, `plugin_logs`, `plugin_call`. None of them can approve.
  - **Validation for weaker models:** it reports unknown manifest fields, Node-isms (`require`, timers, `process`), and functions the manifest names that `main.js` does not define.

### Added (editor: languages and formatting)
- **Language detection:** from the file name, then the shebang, a vim or emacs modeline, or the content (`<?php`, `<?xml`, JSON, doctype, `#include`, …).
  - A chip in the editor header shows the language, with "· auto" when it came from the content. Click it to pick another; the choice is kept per file.
  - **New highlighting** for PHP, Go, SQL, XML/SVG, Java, Kotlin, C#, Scala, Dart, Swift, Lua, Perl, Ruby, R, Julia, Haskell, Erlang, Clojure, Groovy, SCSS/Less/Sass, Dockerfile, nginx, PowerShell, Protobuf, CMake, diff, INI, Verilog, VHDL, assembly, MATLAB, Fortran, Pascal, Tcl, Scheme, OCaml, F# and VB.
- **Format menu** (beautify with `Shift+Alt+F`):
  - **Beautify:** re-indents normal code in the file's own indent style, and expands minified code back into readable lines.
  - **Minify to `name.min.ext` for shipping:** the source stays as it is, and the toast shows the size before and after, plus the gzipped size. **Minify in place** is also offered. Every change is one undoable edit.
  - **Built-in formatters** need no tools and also work in the browser version:
    - **PHP:** strings, heredocs, `#` comments and inline HTML are kept intact.
    - **JS/TS:** regex literals, template strings and newlines that automatic semicolon insertion depends on are kept; licence comments (`/*!`) stay.
    - **CSS/SCSS/Less:** descendant combinators and spaces inside `calc()` are kept.
    - **JSON:** exact; key order and number spelling are kept.
    - **XML/HTML:** `pre`, `textarea`, `script` and `style` contents are kept; minify also squeezes inline CSS and JS.
    - **C-family languages:** beautify only; preprocessor lines stay whole.
  - **Installed tools are used first**, from a fixed allow-list: rustfmt, clang-format, shfmt, xmllint, prettier, biome, esbuild, terser, `php -w`, ruff, black, gofmt, taplo, stylua, sqlformat.

### Added (web search, hidden services and private downloads, ADR 0027)
- **Web column** (`Ctrl+K [`, "Web" in the tool rail): search, read pages and download into the project without leaving the app.
- **Routes, one per purpose** (search, reader, downloads, torrents): direct, Tor, a SOCKS proxy (VPN provider, `ssh -D`), or a VPN interface whose sockets are all bound to the device.
  - **Fail closed:** a route that isn't up stops the request; nothing falls back to the direct connection.
  - Every redirect is routed again.
  - Tested: a download bound to a Tailscale interface with no exit node timed out instead of leaving through the LAN.
- **Leak check** before downloads on a non-direct route:
  - **Tor:** `check.torproject.org` must say Tor.
  - **Other routes:** the exit address must differ from the direct one. A full-tunnel VPN is recognised, using the kernel's route for an ordinary connection.
  - It refused a SOCKS tunnel through another machine on the same LAN, which exits from the same public address.
- **Tor with no root:** the app downloads the official Tor Expert Bundle 16.0.1 (SHA-256 pinned), runs it as a client-only child on 127.0.0.1:19050 and stops it on exit. System tor, Tor Browser or another address can be used instead.
- **Hidden services:** `.onion` (always through Tor) and `.i2p` (through your I2P router's HTTP proxy) only after you turn them on. Bare onion addresses get `http://`.
- **Search through SearXNG:**
  - **"Run local SearXNG":** a Docker container listening on 127.0.0.1 only. Its own searches leave through the search route, using the host network when the proxy is on loopback.
  - **Fail closed:** a search whose route differs from the one the running instance was started with is refused.
  - **Results:** magnet links show seeders and size, and searches send your interface language.
- **Reader:** pages as text with numbered links; nothing executes. Pages can be saved to the project as Markdown or sent to the AI chat.
- **Downloads:** HTTP downloads resume. Torrents use rqbit 9.1.0 (SHA-256 pinned, installed on first use).
  - **Leech-only by default;** "Keep seeding" is an option, and "Open in torrent app" hands a magnet to your own client.
  - **Over Tor and SOCKS:** no DHT, no LAN discovery, no listening, and UDP trackers are removed (from magnets and from `.torrent` files) so nothing leaves outside the proxy.
  - **Over a VPN interface,** every socket is bound to it.
  - **`.torrent` links** (and a magnet's `xs=` source) are fetched through the route, so no metadata has to come from peers first.
  - **Speed:** a 123 MB torrent finished at up to 32 MiB/s on the direct route.
- **Agents:** `web_search` and `web_fetch` tools only when "Let agents search the web" is on, with hidden services behind a second switch. Agents can't start downloads.
- **`magnet:` links** clicked anywhere in the app open the Web column's download dialog.

### Added (keys, signing, encryption for people, code-protected sharing, ADR 0028)
- **Keys column** (`Ctrl+K ]`, "Keys" in the tool rail): one place for the keys a project uses. Private keys stay in the encrypted key vault (the same vault Remote lab uses), and it can now be created, unlocked and filled from here.
- **Signing uses OpenSSH SSHSIG,** the format of `ssh-keygen -Y` and git. Signatures can be checked without the app: `ssh-keygen -Y verify` accepts ours, and we accept its.
  - **Trust:** `.maker/allowed_signers` (shared with the project) and your contacts.
  - **Git commits and tags:** a per-project switch sets repo-local git config so git asks the running app to sign, from the app or any terminal. No ssh-agent is needed, and the key never leaves the vault.
    - **When it signs:** only while signing is unlocked (1, 8 or 24 hours), only for folders inside projects that turned it on, and only with that project's key.
    - Every signature goes to `keys/audit.jsonl`.
    - The app's own commits (libgit2) are signed the same way.
    - Tested: `git log` shows "Good" for terminal commits, tags and app commits; locked signing and other repos are refused with a message.
  - **Release files:** a `.sig` beside each file plus a signed `SHA256SUMS`. Files are hashed while streaming, so large images sign fine.
  - **Project snapshots:** a signed manifest of every file. "Check against latest" lists exactly what changed, was added or removed.
  - **Verify** gives one answer: signed by a trusted name, by an unknown key, invalid (changed after signing), or not signed.
- **Encryption for people** in the age format, to their SSH keys (and yours), so the `age` and `rage` tools can open the files. A contacts list holds people's public keys and fingerprints, with "checked in person" and "may sign this project".
- **Code-protected sharing:** the sender gets a code like `417-amber-falcon` and the receiver types it.
  - **Pairing:** SPAKE2 over the code, then ChaCha20-Poly1305. Without the code nobody can read or change anything, and one wrong guess ends the share.
  - **Transport:** works on the LAN (mDNS) or through your own server's new blind relay (`/api/relay/<n>`; opening a share needs an account, joining doesn't).
  - **What the receiver sees:** the offer and who signed it, before accepting. Files land in `shared/` and are kept only when their SHA-256 matches.
- **Protection status per project:** encrypted workspace or plain folder, local history location, sync over HTTPS or not, vault state, passphrase-less keys in `~/.ssh`, signing state, and plain-text secrets in project files (private keys, tokens, passwords in code, `.env`), flagged when git tracks them. Values are never shown.

### Added (Library column: CAD parts, code and notes, ADR 0029)
- **Library column** (`Ctrl+K =`, "Library" in the tool rail): pull ready-made pieces into a project. **Insert** puts a piece at the cursor of the most recent matching editor as one undoable edit, adding any `include`/`use` lines it needs at the top.
- **CAD parts:**
  - **Index:** every public module and function in the installed OpenSCAD libraries is searchable (over 4,000 in BOSL2, NopSCADlib, MCAD, Gridfinity, YAPP and others; indexed in about 0.1 s and cached).
    - NopSCADlib's part constants are parts too: "arduino uno" finds `pcb(ArduinoUno3)`, "608" finds `ball_bearing(BB608)`.
    - BOSL2 calls come from its `Usage:` lines.
  - **Featured parts:** 24 hand-picked ones (screws, nuts, bearings, Arduino/ESP32/Pico/Pi boards, LCD, NEMA 17, rounded boxes, threads, gears, laser-cut boxes). Each renders with the real libraries (checked with OpenSCAD) and gets a preview on click.
  - **More libraries:** threads-scad, smooth-prim and lasercut joined the catalog.
- **Code:**
  - **Snippets:** 20 for ESP32/Arduino, MicroPython, Python and OpenSCAD, covering Wi-Fi, deep sleep, LEDC PWM, Preferences, HTTP+JSON, MQTT, OTA, FreeRTOS, I2C scan, NeoPixel, I2S audio, debounced buttons and more. Every C++ snippet compiles for ESP32 (core 3.3), every OpenSCAD one renders and every Python one parses.
  - **Packages:** PlatformIO registry search with "Add to platformio.ini", which edits `lib_deps` for the chosen environment and leaves the rest of the file alone.
- **New-project starters:** PlatformIO ESP32, ESP-IDF, MicroPython and Raspberry Pi Pico SDK, next to the existing four.
- **Obsidian-style notes:**
  - **Templates:** 13 note templates (daily, build log, experiment, part, troubleshooting, decision, meeting, idea, project hub, test plan, 3D print log, order, weekly review). They use Obsidian's placeholders: `{{title}}`, `{{date}}`, `{{time}}`, `{{date:dddd D MMMM YYYY}}`, `{{yesterday}}`/`{{tomorrow}}`.
    - Project templates in `.maker/note-templates/` or `templates/` are listed too, and replace built-ins of the same name.
  - **Today's note** (`Ctrl+K -`) in `notes/daily/`.
  - **Note systems:** lab notebook, PARA and Zettelkasten set up folders, hub notes and editable templates, never overwriting anything.
  - **The preview now renders:**
    - callouts (`> [!warning] Title`, foldable with `-`/`+`);
    - `#tags` (click to see every note with that tag);
    - `==highlights==`;
    - `![[image.png]]` and project-relative images;
    - `![[note]]` embed links.
- **Web column:** an option to start the app's Tor when the app starts, and a message while a `.torrent` link is being fetched.

### Changed
- **AI chat:** the plugin skill is offered only for extending the app, so small local models no longer answer "change this CAD file" by writing a plugin. Plugin reviews now come with the facts about the sandbox.

### Fixed
- **Files changed outside the app** (another editor, `git checkout`, an agent) now reach open editors that have no unsaved edits, within about a second, and new or deleted files show up in the tree. Before, typing in the stale editor could autosave over the outside change.
- **AI chat:** a reply that ends with no text, for example a thinking model that used its token limit on reasoning, now shows an error instead of disappearing.
- **Cluster:** leases that end on app exit now also stop the node agent, not only its model.

### Added (self-hosting, see `self-hosting-roadmap.md`)
- **Claude Code column** (`Ctrl+K ,`): run Claude Code on the open project with your existing Claude Code login. Live transcript, Stop, follow-ups in the same session, cost and turns per run.
  - Anything beyond file edits, reads and your allow-listed commands asks in the app's approval prompt.
  - **Review per run:** each run's changes are tracked separately from other uncommitted work. Accept or reject per hunk or file, or reject all.
  - **Privacy rules apply to runs:** secrets, keys, the app's own files and anything the project's privacy settings hide are denied to the agent's file tools. A shell command you approve can still read anything.
  - Per-run and per-day limits (dollars and turns), an audit log of runs, and a "verified" status when every project check passed after the run's last change.
- **Checks column** (`Ctrl+K /`): named project checks (type check, tests, lints) saved in `.maker/config.json`, with diagnostics that jump to the file. Agents can run them through the MCP tools `list_checks`, `run_check` and `read_diagnostics`.
- **Self-upgrade** (source checkouts only): "Rebuild and restart" builds the app, self-tests the new build, switches to it and restores the previous build if it does not come up. "Roll back to previous build" and a live-reload session are in the same panel. Only a click starts it; no agent tool or shortcut can.
- **Syntax highlighting** for Rust, TypeScript/JavaScript, Svelte, CSS, HTML, JSON, TOML, YAML, Python and shell, loaded on demand.
- **Language servers** for Rust (rust-analyzer), TypeScript/JavaScript and Svelte besides clangd, when installed. Settings shows each server's state.
- Debug builds expose MCP tools for the app's own window (`ui_snapshot`, `ui_send_key`, `ui_open`); set `MN_UI_TOOLS=1` to enable them elsewhere.

### Changed
- The top bar collapses in narrow windows instead of wrapping or pushing controls off-screen.
- Dock terminals and agent runs no longer inherit `CLAUDE*`, `ANTHROPIC*` or `AI_AGENT` variables from the process that started the app.
- Project snapshots skip `.maker/cache`.
- A project with `ai.cloud_allowed: false` refuses Claude Code runs.
- Every interface design now has the labelled tool rail on the left edge, styled to fit:
  - Classic: flush icons with a cyan bar;
  - Bench: keycaps with LEDs;
  - Paper: index tabs in the serif;
  - Studio: a floating card of soft keys;
  - Blueprint: ruled drafting cells;
  - TTY: the key letter in place of an icon.

  This replaces the sidebar list, bottom dock, menu row and key bar that Paper, Studio, Blueprint and TTY used before. Classic had no launcher at all.

### Added (interface designs)
- **Six switchable interface designs:** Classic (unchanged, the default), Bench, Paper, Studio, Blueprint and TTY. Each has its own colours, type and chrome, and its own place for the new tool launcher (key rail, sidebar list, floating dock, menu row or key bar).
  - Switch from the design button in the top bar, `Ctrl+K .` (next design), Settings, or the right-click menu. The choice is stored per device.
  - Editor syntax colours and the terminal follow the design. 3D and plot canvases keep their dark background in the two light designs.

### Added (Phase 12, ADR 0023)
- **Executable notes:** a fenced block marked `{run}` gets a ▶ Run button. Supported: `python`, `bash`, `js`, `lua` and `http`.
  - Results are written into the note right under the cell, with a ✓/✗ and time badge.
  - Variables persist between cells of a note.
  - Run all, Clear outputs, Restart kernels; `Shift+Enter` runs the cell under the cursor.
- **Capabilities:** a note declares what its cells may do (`caps: [fs.read, net]` in its front matter), and you approve that once per device.
  - Python and shell cells run inside a bubblewrap sandbox that sees only what you granted. JavaScript and Lua never get file or network access.
  - Cells can't be granted hardware capabilities.
  - The panic switch stops every running cell.
- Front matter now shows as a small metadata block in the rendered view, instead of a rule and a heading.

### Added (testing tiers, ADR 0022)
- **Integration tier against real software** (`tests/integration/run.sh`, Docker):
  - Mosquitto, SeaweedFS S3, rclone WebDAV, FTP, Radicale, Spoolman, Hamlib `rigctld`, `svnserve`, Keycloak and `sigrok-cli`.
  - Our logic-analyzer importers and UART/I2C decoders are checked against libsigrok/libsigrokdecode.
  - Single sign-on is checked against a real Keycloak in the browser suite.
- **Fuzzing on stable Rust** (`crates/mn-fuzz`, 25 parser targets inside `cargo test`; `tests/fuzz/run.sh` for long runs). Failing inputs are shrunk and kept as regression seeds. It is coverage-blind, not libFuzzer (stated scope).
- **Property tests:**
  - multi-device sync convergence with no lost edits;
  - Project Vault archive → browse → extract round trips across every layout, compression and cipher.
- **Dependency checks:** `cargo audit` with a written disposition for each finding (`docs/security-audit.md`), and `cargo deny` for licenses (no GPL/AGPL/LGPL linked) and sources.
- **Baofeng UV-17Pro-family radios over the cable (read-only):**
  - Reads and decodes the channel memory: frequencies, offsets, CTCSS/DCS, power, wide/narrow, scan, names.
  - Verified on a real UV-21Pro: three identical reads, 623 channels.
  - Writing is not built. Bluetooth programming is not built either; the radio's BLE serial service didn't answer the cable protocol.

### Fixed (found by the testing tiers)
- **Sync:** two conflicts on one file within a minute produced the same conflict-copy name, so the second overwrote the first edit.
- **Project Vault (plain layout):**
  - Names differing only in case (`Readme.md` / `README.md`) overwrote each other in FAT; such a project is now refused, with the packed layout suggested.
  - Names with emoji were rejected.
- **Archive extraction:** tar hard links were resolved against the app's working directory, so a hostile OpenSCAD library bundle could link a file from your home folder into the target.
- **Zip bombs:** 3MF and sigrok `.sr` files are now read with size limits.
- **Subversion locks:** a lock broken or stolen by someone else was still shown as yours. The server is now authoritative, and the app warns you.
- **Rig control:** status failed outright on rigs that can't report PTT.
- **Crashes on malformed files:**
  - The whole app crashed on a KiCad file nested 100k deep (stack overflow), and on an SVD file declaring a 4-billion-element array (100 GB allocation).
  - Panics or overflows in the ELF, Intel HEX, SLCAN, TLE (including a guard for the sgp4 crate), OBD, VCD, unified-diff, hex-view and SVD readers, and on truncated UV-K5 images.
- quick-xml upgraded to 0.42 (two DoS advisories).

### Added
- **Project Vault** (`Ctrl+Alt+V`, also on the welcome screen):
  - Finished projects packed into one VHDX file: deduplicated, compressed, and optionally encrypted.
  - Search and preview without mounting anything.
  - Revive a project back to disk, verify the vault, and mirror it to a second drive (only changed blocks are copied).
  - Archiving can delete the original folder, but only after every file is read back and compared byte for byte.
  - A plain layout opens natively as ordinary folders on any OS (ADR 0019).
- **Encrypted workspaces:**
  - Keep a confidential project in a LUKS2 image that is unlocked only while you work on it. The app never runs as root; udisks2/polkit do the mounting.
  - The project's local history stays inside the image.
- **Mercurial and Sapling projects:**
  - Commits, bookmarks, shelve, pull/push, tags and merges.
  - A smartlog view of your draft work.
- **Subversion and Perforce locks:** lock chips in the file tree and editor, and Lock / Release from the file menu.
- **Simulator** (Lab tools): run firmware in Wokwi or Renode. The simulated serial output appears in the serial monitor and plotter, and a Wokwi run can pass or fail on expected output.
- **Key VM:** encrypted vaults can keep their key in a small QEMU/KVM virtual machine that boots in under half a second. The app never holds the key; locking or the panic switch powers the VM off.

### Added (Phase 11)
- **Sync between devices (ADR 0017):**
  - Projects sync with your own server: whole files, linear revisions, conditional uploads.
  - Edits to different parts of a text file merge automatically. Overlapping edits keep both versions as a conflict copy.
  - An edit beats a delete, and remote deletes go to the project trash.
  - Projects under Git, jj, Mercurial or SVN sync through their version control instead. Only paths Git ignores, and listed in `sync.include`, sync here.
  - Turn it on in **Settings → Sync**. The token is kept in the OS keychain, and a status-bar chip shows the sync state.
  - Files with unsaved edits in an editor are never overwritten; they merge after you save.
- **Browser version (PWA)** (`npm run build:web`):
  - The same app in a browser, installable and working offline.
  - It runs against your server, or on its own with projects in browser storage (OPFS) and SQLite search.
  - Serial ports through Web Serial, a WebUSB CDC-ACM driver, a WebHID CP2110 driver, or the server's serial proxy, with an explanation when none is available (`docs/browser-support.md`).
- **Self-hosted server** (`crates/mn-server`, `docker/`):
  - One small multi-arch image that serves the browser version, acts as the sync hub and streams serial ports.
  - Users with Admin, Maker and Guest roles.
  - Sign-in with a password, a passkey or OIDC single sign-on; device tokens for desktop sync.
  - First-run setup code. Plain HTTP: put TLS in front of it.

### Not built
- **Android APK:** no Android SDK/NDK on the build machine (ADR 0018). A Tauri mobile scaffold was added later (see Unreleased); no APK has been built.
- **WebBluetooth meters.**
- **An offline copy of server projects in the browser.**
- **Image size:** the server image is 48 MB against a 35 MB target, because of the bundled CAD WebAssembly.

### Added (earlier)
- **Visual Parametric Box, Bin & Enclosure Studio ("Hinged Box & Bin Maker", Feature 109a–109b, §3.12.5–§3.12.6):**
  - **Direct On-Mesh 3D Manipulation:** Interactive floating dimension badges and draggable arrow handles (`Width 100 mm`, `Depth 80 mm`, `Closed height 32 mm`, `Wall thickness 2.4 mm`) directly on the 3D model surface with real-time Manifold WASM parametric evaluation.
  - **Recursive Compartment Subdivision:** Visual floorplan editor with on-mesh `+` splitters (`+ Column`, `+ Cross-divider`), draggable divider positions, section removal, and synchronized "Dividers in the lid" mirroring or flush closure.
  - **Base Enclosure Geometries & Custom Outlines:** 1-click presets for Rounded rectangle, Sharp rectangle, Cylinder/Circle, Oval, Hexagon, Heart, and custom uploaded SVG/DXF vector contour ingestion with automatic wall shell offset.
  - **Three Inspection & Manufacturing View Modes:** "Open box" (interior compartments and clearances), "Closed box" (exterior envelope and latch engagement), and "Print layout" (flat plating of both halves for zero-support print-in-place fabrication).
  - **Composable Stackable Box & Enclosure OpenSCAD Library (`mn_box.scad`):** Modular preset functions for outer shells (`box_shell`), print-in-place multi-knuckle hinges (`box_hinge_pip`), snap latches (`box_clasp_snap`), magnetic lid pockets (`box_lid_magnetic`), scoop-bottom dividers (`box_dividers`), Gridfinity baseplate/lip adapters (`box_gridfinity`), perimeter O-ring/TPU gasket channels (`box_gasket_channel`), brass heat-set insert / PCB standoff bosses (`box_hardware_mounts`), and slide-in label slots (`box_label_slot`).
  - **Bidirectional OpenSCAD Code Synchronization:** Visual adjustments immediately update clean, modular `.scad` code in CodeMirror 6; code changes update 3D handles and dimension badges instantly.
- **Roadmap Specification Expansion (Features 219–230, §3.24–§3.29):**
  - **Embedded Hardware In-Circuit Debugger & Probe Studio (§3.24, Features 219–220):** Native Rust `probe-rs` core (CMSIS-DAP, J-Link, ST-Link, ESP-Prog) with breakpoints, watchpoints, disassembly, live non-intrusive memory inspector, automated CMSIS-SVD peripheral register bitfield visualizer, and multi-channel Segger RTT high-speed logging console.
  - **Automotive, Industrial & Robotics Bus Studio (§3.25, Features 221–222):** Linux SocketCAN, Candlelight/CANable, PCAN, 5 Mbps CAN FD, Vector DBC database signal decoding with live gauges/plots, cyclic transmit scheduler, SAE J1979 OBD-II diagnostic scanner, DTC trouble code reader/clearer, and industrial Modbus RTU/TCP master.
  - **Radiometric Thermal Imaging & Optical Inspection Bench (§3.26, Features 223–224):** USB/UVC radiometric video streaming (FLIR Lepton, InfiRay, MLX90640), false-color palettes, real-time hottest/coldest spot auto-tracking crosshairs, ROI thermal gradient probes, automated `on_thermal_alarm` safety watchdog, 60fps UVC microscope streaming with calibrated pad pitch metrology, focus stacking synthesis, Golden Sample PCB comparator, and macro SMD laser marking OCR.
  - **Battery Cycler, Cell Characterization & Automated Lab Power Bench (§3.27, Features 225–226):** SCPI DC electronic load discharge cycler (CC/CP/CR), Coulomb counter (mAh/Wh), $R_{dc}$ pulse internal resistance measurement, multi-cycle degradation curves, IoT nanoamp sleep-current profiler (PPK2/Otii), and hardware USB-PD (2.0/3.0/3.1 EPR) / Quick Charge voltage trigger.
  - **Subtractive Fabrication Workbench: CNC Milling, PCB Isolation & Laser Toolpath Studio (§3.28, Features 227–228):** GRBL 1.1 / FluidNC motion bridge, Gerber-to-Gcode PCB isolation routing with surface auto-leveling heightmap matrix, 2D vector laser toolpath engine (SVG/DXF), and 3D backplotter.
  - **TinyML & Edge AI Studio: Sensor Data Harvesting & Microcontroller Model Export (§3.29, Features 229–230):** High-rate sensor dataset harvester (`.maker-dataset`), interactive labeling canvas, DSP feature extractor (FFT/MFCC), INT8 quantizer, and embedded C array export (TFLite Micro/MicroTVM).
- **Roadmap Specification Expansion (Features 210–218, §3.22–§3.23):**
  - **Universal Radio Programmer, Codeplug Studio & Open Firmware Flasher (§3.14.8 / §3.22, Feature 210–211):** Declarative codeplug schema (`.maker-radio-codeplug.json`) unifying analog FM and digital (DMR, P25, NXDN, C4FM) channels; USB programming cable drivers (FTDI, CH340, CP2102, PL2303); CHIRP-compatible memory image drivers (`.img`, `.dat`, `.csv`) and binary serializers for 30+ transceivers (Baofeng, Quansheng, AnyTone DMR, Yaesu, Icom, Kenwood, TYT, Retevis); cross-vendor codeplug migration with band-limit clamping; live RepeaterBook/RadioReference GPS directory sync; and hackable radio bootloader flasher (Quansheng UV-K5/K6 custom firmwares Egzumer/IJV, 18–1300MHz wideband reception unlock, 128x64 boot-screen canvas, battery ADC calibrator).
  - **Software Defined Radio (SDR) Lab & Multi-Protocol Decoders (§3.14.9 / §3.22, Feature 212):** Zero-overhead Rust SDR transports (RTL-SDR v3/v4, HackRF One, Airspy, PlutoSDR, LimeSDR, `rtl_tcp`); 60/120fps WebGPU waterfall and spectrum analyzer with SIMD-accelerated FFT (2048–16384 pts); analog demodulators (AM/NFM/WFM/USB/LSB/CW); and digital protocol decoders for DMR Tier I/II with open vocoder pipeline, P25 Phase 1 C4FM/NAC, ADS-B 1090 MHz aircraft radar with offline OpenStreetMap overlay, AIS maritime vessel tracking, ACARS/VDL2, NOAA APT false-color weather satellite image synchronizer, Meteor-M2 LRPT QPSK, ISS SSTV image decoder, APRS 1200/9600 AX.25 packet decoder/gateway, FT8/FT4 weak-signal engine, and 200+ ISM device decoders via integrated `rtl_433`.
  - **Audio & Baseband RF Signal Inspector, Offline Decoder & I/Q Forensics (§3.14.13 / §3.22, Feature 218):** Universal audio import (`.wav`, `.flac`, `.ogg`, `.mp3`) and baseband I/Q recording inspector (WAV I/Q, SigMF `.sigmf-data`/`.sigmf-meta`, raw `.cfile`); time-domain waveform scrubber with synchronized audio-rate spectrogram; sub-audio CTCSS tone and DCS digital squelch auto-detector; offline protocol demodulator/decoder (SSTV Robot36/Martin/Scottie image extraction, APRS AX.25 AFSK 1200 baud packet parser, NOAA APT satellite image processor, FT8 audio decoder); and baseband I/Q playback buffer with loop scrubbing, center frequency / bandwidth retuning, and SDR software re-injection.
  - **Off-Grid LoRa Mesh Radio Workbench (§3.14.10 / §3.22, Feature 213):** Hardware bridge for Meshtastic nodes (USB Serial, BLE, Wi-Fi/TCP across Heltec, T-Beam, T-Echo, RAK4631); live force-directed mesh topology visualizer; offline vector map GIS overlay; tabbed encrypted messaging console with delivery ACK and traceroute; and Reticulum Network Stack (RNS) nomadic encrypted peer-to-peer transport node.
  - **RF Test Bench & Vector Network Analyzer Bridge (§3.14.11 / §3.22, Feature 214):** NanoVNA USB Serial bridge (NanoVNA-H/H4, V2, LiteVNA); real-time S11/S21 sweeps; interactive Smith Chart ($R + jX$); VSWR curves; automated antenna resonance tracker; automated $L/C$ impedance matching network synthesizer; TDR cable fault locator; Touchstone `.s1p`/`.s2p` import/export; and TinySA spectrum analyzer bridge with harmonic distortion and spur checks.
  - **Ham Radio Transceiver Rig Control (Hamlib CAT), Satellite Pass Tracker & Space Weather Logbook (§3.14.12 / §3.22, Feature 215):** Hamlib `rigctl` client (USB/TCP) for 400+ transceivers with interactive VFO dial and watchdog-safe PTT; SGP4/SDP4 satellite orbit pass predictor with polar radar horizon plot and real-time Doppler shift VFO tuning; automated antenna rotator steering (Yaesu GS-232, Easycomm); ADIF 3.x station logbook with Maidenhead grid distance/bearing calculation and QRZ/HamQTH lookup; and live NOAA SWPC space weather widget (SFI, SSN, A/K index, MUF predictions).
  - **Universal Multi-Protocol Internet Transfer Engine (§3.8.6 / §3.23, Feature 216):** Asynchronous non-blocking transfer worker pool in Rust supporting HTTP/1.1, HTTP/2, HTTP/3 (QUIC), FTP/FTPS (explicit TLS), SFTP/SCP, WebDAV remote mounts, Rsync differential delta-transfers, AWS S3 / MinIO compatible object storage, TFTP client/server for PXE and network recovery, MQTT v3.1.1/v5.0, CoAP, embedded BitTorrent engine, and IPFS gateway client.
  - **Zero-Config Local P2P Discovery & Lan-Drop Sharing Engine (§3.8.7 / §3.23, Feature 217):** Multi-tier zero-cloud peer discovery via mDNS/DNS-SD (`_makers-notebook._tcp`), BLE proximity beaconing, and SSDP; Ed25519 node identities; LocalSend/AirDrop-style end-to-end encrypted direct peer transfers (TLS 1.3/Noise Protocol + ChaCha20-Poly1305); visual SAS PIN / QR-code pairing verification; 1-click ribbon file/project drop; and BitTorrent Local Peer Discovery (LPD) LAN swarming.
- **v0.1 "Bench Alpha" first slice (not yet launched or tagged):**
  - Cargo workspace with `mn-config` (`.maker/config.json` loader, `config.local.json` overlay, `schema_version` migrations, validation), `mn-events` (broadcast bus, canonical topic registry gated by milestone), `mn-file-engine` (magic-byte sniffing, BOM and encoding detection, line endings, Trojan Source and homoglyph scanner, entropy), `mn-search` (FTS5 trigram index that skips `#encrypted` notes), `mn-vcs` (read-only git status), `mn-serial` (line framing, plotter parser, CSV logger, upload handoff), `mn-arduino` (`arduino-cli --json` compile and upload with structured diagnostics).
  - Tauri 2 shell (`src-tauri`) with Svelte 5 UI: column strip, CodeMirror 6 editor (Markdown and C/C++), file tree with git markers, build column, project settings, serial monitor with a live plotter, search palette, and a Ctrl+K leader keymap.
  - Decision records `docs/adr/0001`–`0003` and `docs/keymap.md`.
- **CI and benchmark harness skeleton:** `crates/mn-bench` prints min/median/p95/max per L1 hot path as JSON, and `.github/workflows/ci.yml` runs clippy (`-D warnings`), Rust and frontend tests, the build, and uploads the bench JSON as an artifact. It asserts no thresholds; budgets need a baseline from CI hardware first. The workflow has not run on GitHub yet.
- **Tests:** 33 Rust unit tests (plus one opt-in live `arduino-cli` test, run with `cargo test -p mn-arduino -- --ignored`) and 10 frontend unit tests. The serial session test uses a pty pair.

- **Phase 2 started (ADR 0004):** `mn-markdown` (Kanban, outline/mindmap tree, task extraction with `#tag`, `@date`, `!priority` chips), `mn-planner` (agenda, overdue, month grid, shop maintenance schedules, `.ics` import/export), Kanban and All-tasks columns in the UI.
- **Phase 2 completed in part:** mindmap canvas (`Map` on any Markdown note: zoom, pan, drag to restructure, fold, rename/add/delete, SVG/PNG export); calendar column (`Ctrl+K C`: Month, Week, Agenda, Timeline, overdue banner, shop maintenance with "Done" saved to `.maker/maintenance.json`); `mn-file-tools` and the inspector column (in-place zip/tar/tar.gz/tar.zst/7z listing and preview, paged hex view, LE/BE type inspector, entropy graph, binary diff, CSV/TSV/JSON grid); `mn-workbench` and the Cleanup Workbench (`Ctrl+K B`: whitespace and ANSI sanitizers, line tools, nine case styles, Base64/hex/URL, byte swap, radix, MD5/SHA-256/CRC32/BLAKE3, regex find/replace/extract, external formatters). Archives and binaries open in the inspector from the file tree.
- **Phase 3:** `mn-template` (sandboxed MiniJinja with fuel limit and no loader; `input.x | prompt(...)` forms; `file.read`, `file.exists`, `files.match` within deny-wins boundary globs; `AiProvider` trait with a "no AI provider configured" default; dry runs; token estimates; `csv_rows`, `lines`, `num`, `code`, `today` helpers) and four built-in templates (firmware API docs, hardware test report, changelog entry, BOM). Template playground on `Ctrl+K R`.
- **End-to-end UI test** `tests/e2e/run.py`: drives the real app through tauri-driver/WebKitWebDriver against a generated fixture project, checks 10 flows (project open, tasks, Kanban, mindmap edit written to disk, calendar and maintenance persistence, workbench, template render and save, CSV grid, archive preview, hex/inspector/diff) and saves screenshots.
- **Hardware-in-the-loop tests** on an Uno-compatible board: `cargo test -p mn-arduino --test hardware -- --ignored` (detection, compile diagnostics, upload, 20 Hz plot stream with no dropped lines, PING/PONG, upload handoff timing, 10 reopen cycles with no partial lines) and `MN_TEST_PORT=/dev/ttyACM0 python3 -I tests/e2e/run.py` (the same through the UI).

- **Phase 6, version control:** `mn-vcs` adapter trait with Git (git2), Jujutsu (CLI, tested with jj 0.47.1) and Fossil (CLI, tested with 2.28); unified diff parser; commit-graph lanes; path routing in `.maker/vcs_routing.json` with local ignore rules so no engine records another's files; coordinated commits across routes. Version control column (`Ctrl+K G`): route editor, changes and staging, diff viewer, commit staged/all/all routes, branches, stash (Git), undo (jj, Fossil), history graph.
- **Phase 6, remote lab:** `mn-remote` (russh): known-hosts verification with trust on first use, key and password auth, exec, PTY shell with resize, SFTP with atomic writes, transfer queue (overwrite/skip/resume/rename), local port forwarding, `ssh-copy-id` over SFTP. `mn-keyvault`: AES-256-GCM vault under an Argon2id key, Ed25519/RSA generation, encrypted import/export, host and Git-remote associations. Remote lab column (`Ctrl+K L`) with an xterm.js terminal, file browser and editor, transfers, forwards and keys.
- Build milestone raised to v0.2 so v0.2 event topics (`on_vcs_commit`, `on_vcs_branch_switch`) publish.
- End-to-end test covers Phase 6 (9 more flows) against a private sshd, with the app's data dir redirected to a temp dir.

- **Phase 7, OpenSCAD studio (ADR 0005):** `.scad` files open in the editor with a live 3D preview beside them; every save (autosave) re-renders. Engine: OpenSCAD 2025 WASM with Manifold in a worker (about 150 ms on the test model vs 1.4 s for the native 2021 CGAL build), with the native `openscad` as a second engine. Customizer from annotation comments, error list linked to source lines, size/volume/triangle stats, bed check, two-click measuring, X/Y/Z section plane, STL and 3MF export (3MF carries title, source and customizer values). Library Manager: 1-click install of BOSL2, NopSCADlib, Round-Anything, Gridfinity Rebuilt, YAPP_Box, Catch'n'Hole, MCAD; offers to install a missing library; also uses `~/.local/share/OpenSCAD/libraries`. Mesh viewer for STL/OBJ/3MF and a G-code layer inspector with slicer metadata and an off-bed warning. `crates/mn-cad` holds the tested parsers and writers.
- **Phase 7 completed:**
  - **STEP viewer:** `.step`/`.stp` open in the mesh column. They are tessellated by `occt-import-js` 0.0.23 (OpenCASCADE, LGPL-2.1, wasm loaded at runtime as a separate file) in a Web Worker that loads only when a STEP file is opened (7.6 MB wasm, not in the main bundle), with a 64 MiB size gate. Stats and bed check are the same as STL.
  - **OpenSCAD autocomplete and hover:** `mn-cad::symbols` indexes modules, functions and variables with their doc comments, follows `include`/`use` through the library dirs (depth 16, 600 files, cycle-safe), and caches library files by mtime. `include <BOSL2/std.scad>` gives 1,425 symbols in 14 ms cold, 0.4 ms warm (release). The editor completes project, library and ~90 built-in symbols and shows signature, doc and `file:line` on hover.
  - **File at revision API:** `Vcs::file_at` and `Vcs::file_history` for Git (HEAD), jj (`@-`) and Fossil (`current`), selected through path routing; commands `vcs_file_at`, `vcs_file_history`.
  - **Visual 3D diff:** "Diff vs…" in the mesh and OpenSCAD columns (and "3D diff" in the version control diff view): old translucent red, new translucent green, changed triangles solid, old/overlay/new toggle, and a size/volume/triangle delta summary (`mn-cad::meshdiff`). Old `.scad` sources are rendered with the built-in engine; project-local includes resolve at the selected revision.
  - **KiCad visual diff (`crates/mn-kicad`):** S-expression parser and renderer for `.kicad_pcb` and `.kicad_sch` (KiCad 6–9) with no `kicad-cli` needed. KiCad files open in a pan/zoom column with a PCB layer filter. The diff matches parts by reference (UUID fallback) and reports added, removed, moved, rotated, value, layer and footprint changes; tracks, wires and vias match by geometry. Overlay colours: grey unchanged, red removed, green added, amber modified. Not drawn: text, dimensions, zone fills, drill holes; no multi-sheet traversal.
- **Autosave, on by default:** editors save after a pause (1 s; 0.5/2/5 s selectable), and immediately when focus leaves the editor, the column closes or moves, a build starts, the project changes or the window closes. Edits typed during a save trigger another save. Toggle and delay in Settings (`Ctrl+K S`, per user). Remote (SSH) files stay manual.
- **Bottom dock replaces the fixed serial monitor:** tabs for Serial, host Terminal (`mn-pty`, `Ctrl+K J`, several allowed) and a per-project Notepad (`.maker/scratchpad.md`, autosaved, `Ctrl+K Q`). Any strip column can be moved into the dock and back (`Ctrl+K D`, or the + menu and ↑ button). The dock can be open (drag the top edge to resize), minimized to its tab bar, or hidden (`Ctrl+K M`, or "▴ dock" in the status bar); hidden tabs keep their sessions. Layout and built-in tabs persist.
- Tests no longer write jj/fossil per-repo state into the user's `~/.config` (crate tests and the end-to-end run use a temporary config dir).

- **Phase 8, AI (ADR 0006, ADR 0007). Optional: with no provider configured the app behaves as before.**
  - **Privacy firewall (`mn-privacy`):** every request is assembled here first. Deny-wins path policy (`.env*`, keys, credentials always blocked), `#encrypted` notes refused, symlink and path-escape refusal, local-only globs, context radius, secret masking, and a Payload Inspector that shows the exact text before it is sent.
  - **Providers and account pool (`mn-ai`):** any OpenAI-compatible endpoint (Ollama, LM Studio, llama.cpp server, vLLM) and the Anthropic Messages API, with streaming. Model registry with `registry:<alias>` and T1–T3 references, credential priorities, cooldowns from rate-limit headers, a fallback matrix, and failover that never moves a local-only request to a cloud provider. API keys and local endpoints only; subscription and OAuth tokens are rejected. LAN endpoints count as local unless marked `force_cloud`.
  - **Budget:** hard daily and monthly token and dollar caps (`.maker/ai_budget.json`), a usage ledger, gauges in the chat column and a warning at 90%.
  - **Chat column (`Ctrl+K A`):** `@file`, `@selection`, `@git-diff` and `@serial-log` context chips, attribution pill (local or cloud, model, tokens, first-token time), threads, cancel, and an inline diff reviewer that applies AI file proposals hunk by hunk. `{{ ai.prompt(...) }}` in templates now calls the configured model.
  - **Response Vault and encrypted notes (`mn-vault`):** ChaCha20-Poly1305 with an Argon2id passphrase key and a recovery key; idle auto-lock; panic lock (`Ctrl+Alt+Shift+Z`); retention purge. API keys and chat threads are stored only in the vault. "Encrypt…" in the editor replaces a note on disk with ciphertext; it is decrypted in memory only and kept out of search, history and AI context. Scope: protects data at rest and after lock, not against malware running as the same user while unlocked.
  - **Tool gateway (`mn-mcp`):** typed tools with JSON Schema validation, per-device safety profiles, per-session approval prompts for state-changing tools, an audit log, an MCP stdio server (`mn-mcp-server`) and a client for user-configured MCP servers (started only on an explicit click). Built-in tools: project file read and search, serial capture, VCS diff, toolchain verify, firmware flash (approval required, refused unattended).
  - **Ghost text:** inline suggestions in the editor from a model the user picks (off by default). Tab accepts, Esc dismisses, Ctrl+Right accepts one word; typing through a suggestion keeps it. A second model can be set for multi-line suggestions after a longer pause. Status bar pill and `Ctrl+Shift+M` switch the model; the tooltip shows the last latency. Never runs in encrypted notes or files the firewall blocks.
  - **Co-Creation switch (`Ctrl+K I`, status bar, Settings):** standby stops all background AI: no timers, in-flight requests cancelled, and the backend refuses completions. Chat and the other explicit buttons still work.
  - **Hard-logic gate (`crates/mn-calc`):** a chat message that is plainly a calculator question (base conversion, mm/inch/mil, °C/°F/K, Ohm's law, voltage divider, LED resistor, nearest E-series value, resistor colour code) is answered locally with a "Hard logic • 0 tokens" pill and an "Ask the model anyway" button. Nothing is sent.
  - **AI sandbox:** with Sandbox on, an AI file proposal can be staged outside the project instead of applied. "Staged (n)" in the chat opens a merge inspector that diffs each staged file against the working file and merges accepted hunks. Works the same with Git, Jujutsu, Fossil or no VCS (overlay directory, not a worktree; see ADR 0007).
  - **Suggest message** in the version control column drafts a Conventional Commits message from the staged (or all) changes. Files hidden by the privacy policy are left out and counted. It fills the box and never commits.
  - **Summary** in the editor header stores an AI summary and tags in `.maker/ai/meta/<path>.json` without touching the file. `"ai": {"ai_metadata": false}` (also in Settings) turns the sidecars off.
  - **Verified:** `tests/e2e/run.py` drives chat, the hard-logic gate, sandbox stage and merge, ghost text with standby, summary and commit-message suggestion in the real app against a local mock model server (6 flows; 45 in total pass). Not exercised against a real Ollama or cloud provider; Anthropic and failover are covered by mock-server tests only.
  - **Not built (ADR 0006, 0007):** embedded `llama.cpp` runtime, speculative decoding, VRAM offload control, the ONNX difficulty router and automatic escalation, FIDO2/YubiKey unlock, autonomous "Token Dump" sprints, SCPI and power tools (Phase 10), building or running sandboxed changes.
- **Local file history and snapshots (`mn-history`):** every save is a version (History in the editor header: diff and restore); project snapshots on `Ctrl+K H`. Markdown preview with wiki-links and backlinks; project desktops on `Ctrl+K 1`–`9`. (Built earlier; recorded here because the changelog had missed them.)

- **Phase 9, inventory (ADR 0008):** new `mn-inventory` crate and an Inventory column (`Ctrl+K Y`).
  - **Stockroom:** parts with parametric fields (value with units such as `4k7`, `100nF`, `2R2`; package, tolerance, voltage, power, dielectric; fastener thread and length; lifecycle; MSL), parametric search (`10uF 0805 X7R >=25V 10%`, `M3x8`) over SQLite with an FTS5 trigram index, lots with location, cost, lot and date codes, and an append-only ledger. One stockroom per user by default; a project can use its own (`"inventory": {"database": "project"}`).
  - **Storage tree and Gridfinity:** hierarchical locations created on demand, baseplates with a size, bins placed on them with overlap and fit checks, a clickable baseplate map, LED index per bin.
  - **BOMs and builds:** `@part-sku(SKU) x4` in Markdown notes or CSV BOMs, `@bom(...)` sub-assemblies, `[variant:...]` lines. Buildability shows how many units the stock allows, the bottleneck parts, shortages, unit cost and volume cost from price breaks. Builds go planned → prototype (reserve) → built (consume, all or nothing). Hover a `@part-sku(...)` in the editor to see stock and location.
  - **Alternatives:** in-stock drop-in suggestions with reasons and warnings (passives by value, package and ratings; fasteners by thread and length; ICs only within a pin group you declare).
  - **Receiving:** DigiKey, Mouser and LCSC packing-slip CSVs and bag barcodes (DigiKey/Mouser DataMatrix, LCSC QR) typed by a USB scanner; unknown parts can be created on the fly. Scan lookup.
  - **MSL and expiry:** JEDEC J-STD-033 floor-life timers per lot (open, reseal, bake), expiry alerts for consumables.
  - **Blind cycle counts:** count sheets without expected quantities; finishing reconciles counted lots and reports variances and their value.
  - **Scrap and yield:** scrap with a cause, failure rate per part against what builds used.
  - **Spools:** filament spools with colour, weight, tare, NFC UID lookup, multi-material slot assignment, deduction and a depleted alert below 50 g.
  - **Tools and labels:** cut-tape length to count, count by weight with an uncertainty, SVG tape labels (6–36 mm) and Gridfinity bin label strips.
  - **Events and webhooks:** stock, low-stock, reservation, scan, spool and cycle-count events on the event bus (build milestone raised to v0.3) and as HMAC-SHA256 signed webhooks with retry backoff. JSON snapshot export for version control.
  - **Verified:** 31 crate tests; `tests/e2e/run.py` creates a part, receives by form and by scanned DataMatrix, checks BOM buildability and completes a build in the real app (48 flows pass in total).
  - **Not built:** sourcing feeds, inbound webhook listener and REST/WebSocket API, Pick-to-Light, counting-scale and NFC hardware drivers, Spoolman and InvenTree sync, PartKeepr import, camera scanning, `gflabel` 3D labels.

- **Phase 4, transfer hub (ADR 0009):** new `mn-transfer` crate and a Transfers column (`Ctrl+K X`).
  - **Downloads:** HTTP(S) and `ipfs://` (via a gateway) into the project or the app's tools folder, resumable, verified against a SHA-256 before the file is kept, optional zip/tar/tar.gz/tar.zst extraction that refuses path escapes and outward symlinks. Queue with progress, cancel and retry (a retried download resumes); `on_transfer_complete`/`on_transfer_fail` events.
  - **arduino-cli install:** when none is on PATH, one click downloads the latest release for this OS, verifies it against the release's checksums file and uses it.
  - **Wireless OTA:** ESP32/ESP8266 ArduinoOTA (native espota protocol, with password challenge), ElegantOTA v3 and HTTP update pages (multipart POST; also for Pico W / STM32 bootloaders that accept one). Boards found by mDNS (`_arduino._tcp`, `_http._tcp`). Defaults to the firmware from the last successful Verify.
  - **Printers:** Klipper (Moonraker) and OctoPrint status every 3 s, with progress, layer and temperatures. `on_print_start/layer/pause/finish/error` and `on_bed_temp_reached` events. When a print finishes or stops, a webcam snapshot and a summary go into `docs/build_log.md`, and on finish the filament used is deducted from the spool in the printer's slot (Inventory). Re-run a pre-sliced G-code file on a printer after a confirmation prompt. Printers and API keys are stored per user, not in the project.
  - **Slicer handoff (`Ctrl+Shift+S`):** opens the focused STL/3MF/OBJ/STEP in OrcaSlicer, PrusaSlicer, Bambu Studio, SuperSlicer or Cura, then lists new G-code in the project with print time, filament, layers and temperatures read from the slicer header.
  - **Verified:** 17 crate tests (including a fake ArduinoOTA board, mock Moonraker/OctoPrint servers and an mDNS round trip run with `--ignored`); `tests/e2e/run.py` downloads with checksum checks, flashes a fake ESP32 over ArduinoOTA, follows a fake Moonraker print to the build log and the spool, and finds sliced G-code (52 flows pass in total). Not tried against real boards or printers.
  - **Not built at the time:** FTP/WebDAV/S3/rsync/TFTP/MQTT transports, Lan-Drop and Bambu Lab printers (all added later, ADR 0012); BitTorrent and segmented downloads (cut).

- **Phase 5, embedded code studio (ADR 0010):** `mn-arduino::manage`, `mn-build`, `mn-binary`, `mn-lsp` crates, Boards & libraries column (`Ctrl+K K`) and Firmware binary inspector (`BinaryColumn.svelte`).
  - **Boards & libraries (`Ctrl+K K`):** connected board auto-detection (`arduino-cli board list`), searchable installed board picker with board menu options (`board details -b <fqbn>`), Board Manager (`core search`/`list`/`install`/`uninstall`), Library Manager (`lib search`/`list`/`install`/`uninstall`) and index update.
  - **Build backends (`crates/mn-build`):** `platformio` (`pio run` / `-t upload`, with `platformio.ini` environment detection), `cmake` (exports `compile_commands.json` automatically), `make`, `cargo` (`--message-format=json-diagnostic-rendered-ansi` plus an optional flash runner) and `custom_script` (`custom_build_command` / `custom_flash_command` with `{port}` substitution and user `error_regex`). Output streams line-by-line to the Build column (`build://line`), and GCC/Clang, Cargo JSON and custom-regex diagnostics jump to the source line on click.
  - **Clangd C/C++ LSP (`crates/mn-lsp`):** one `clangd` process per project over stdio; full-document sync on edit, live error/warning underlines, hover docs, completion and go-to-definition (`F12` or `Ctrl+click`). For Arduino sketches, `arduino-cli compile --only-compilation-database` is rewritten by `mn_lsp::compdb::rewrite_arduino` so `.ino` and sketch files resolve against `Arduino.h`.
  - **Compiled binary inspector (`crates/mn-binary`):** in-house read-only ELF32/ELF64 and Intel HEX parser showing Flash/RAM usage bars, section breakdown, largest symbols and per-symbol or full-file disassembly via the matching architecture `objdump` (discovered on `PATH` or under `~/.arduino15/packages`).
  - **Verified:** unit and integration tests across `mn-arduino`, `mn-build`, `mn-binary` and `mn-lsp` (including live `clangd`, C compiler ELF/objdump and `arduino-cli` tests); `tests/e2e/run.py` exercises the board picker and library search, a failing-then-succeeding CMake build with diagnostic jump, live `clangd` underlines and hover in the editor, and ELF symbol/disassembly inspection (56 flows in total).
  - **Not built:** `arduino-cli` gRPC daemon mode (evaluated and declined in ADR 0010 in favour of `--json`), docking a terminal as a vertical split beside a strip column.

- **Phase 6 completed (version control):** remotes per route (add/remove), Fetch/Pull/Push (Git: pull is fast-forward only; jj: `jj git fetch/push`; Fossil: pull+update/push), annotated tags with optional push (Git, Fossil), and merges with a conflict panel: take ours or theirs (Git, jj), edit and mark resolved, or abort; a project snapshot is taken before every merge. A key from the vault can be bound to a remote URL and is used for that remote's network operations; otherwise the SSH agent and credential helpers apply. `on_vcs_push`, `on_vcs_tag` and `on_vcs_conflict` events publish.
- **Tab bar:** open columns appear as tabs above the strip, with close buttons, middle-click close and Close all; every column header has a close button too.

- **Phase 7, box studio (ADR 0011):** the bundled `mn_box.scad` library (shells, lids, recursive dividers with finger scoops, print-in-place and pinned hinges, snap latches, magnet pockets, sliding lid, Gridfinity feet, gasket channel, insert bosses, label slots) and Box studio (`Ctrl+K Z`): dimensions, shape and lid presets, a compartment floorplan where you split cells and drag dividers, and Open box / Closed box / Print layout views. It writes a normal `.scad` file; edits to its parameter block in the code editor come back into the studio, and code outside the block is kept. The 3D column offers "Box studio" for such files.

- **Markdown opens rendered.** Double-click any text to edit right there (the clicked word is selected). `Esc` or `Ctrl+E` goes back; Read / Edit / Split buttons sit in the header. Clicking a task box ticks it in the file. "Open Markdown as: Source" in the rendered view's right-click menu changes the default. Search hits still open at the line in source.
- **Context menus everywhere,** each built for what was clicked and what you're doing:
  - **File tree:** open / open as, compare with the last commit for changed files, new file/folder here, rename/move (`F2`), duplicate, delete to `.maker/trash` with Undo (`Del`), copy path/name/link, show in file manager, ask AI.
  - **Tabs:** close others/to the right, maximize, stack, move to the dock, plus the file actions.
  - **Editor:** open link, tick a task, undo/cut/copy/paste; with a selection: search the project, ask AI, Workbench. Markdown gets Format and Insert submenus; code gets toggle comment and go to definition.
  - **Rendered Markdown:** edit here, links, tasks, modes.
  - **Text fields:** cut/copy/paste.
  - **Anywhere else:** the main app actions.
- **Phase 10: lab tools (ADR 0016).** A new "Lab tools" column (`Ctrl+Shift+L`) holds the bench tools.
  - **Calculators:** Ohm's law, divider and E-series pair, LED resistor, battery life, steps/mm, IPC-2221 trace width, antenna length, RC filter.
  - **MCU pinouts:** Nano, Pico, ESP32-S3, Black Pill, Teensy 4.1 and project boards; filter by function, click to copy.
  - **SCPI instruments:** TCP, USB serial and USBTMC transports with `*.maker-scpi.json` profiles. Live readings, supply settings behind a confirmation, and attended sweeps with a ceiling, CSV log and output off at the end. Adds the MCP `scpi_measure` and `set_power_supply` tools.
  - **Serial monitor:** line timestamps, DTR/RTS toggles and Auto baud.
  - **PDFs** open in a datasheet viewer with find and highlight notes saved as `<file>.pdf.notes.json`.
  - **KiCad** schematics and boards cross-probe (a part and its nets), and schematics produce a grouped BOM (CSV).
  - **Top bar:** shows each printer's progress, time left and temperatures.
  - **Logic analyzer:** UART/I2C/SPI/CAN decoders, VCD/sigrok `.sr`/CSV import, and capture through `sigrok-cli` run as a separate program.
  - **Battery tests and scopes** (SCPI): CC/CP/CR discharge with mAh/Wh and a capacity history, Rdc pulse test, lithium CC/CV charge, and oscilloscope waveform capture.
  - **OBD-II:** ELM327/STN adapters, live PIDs, VIN, trouble codes, a guarded clear, profile PIDs, and three MCP tools.
  - **CAN & Modbus:** slcan/SocketCAN with DBC decoding, confirmed transmit, and a Modbus RTU/TCP master.
  - **RF:** NanoVNA/TinySA sweeps, Smith chart, VSWR/RL/TDR, L-network matching, Touchstone in and out.
  - **Ham station:** rigctld/rotctld, a hold-to-talk PTT watchdog, SGP4 satellite passes and tracking, an ADIF logbook, NOAA space weather.
  - **CNC & laser:** GRBL control with always-available hold/reset, streamed jobs that pause on errors, SVG → laser G-code by colour layer, Excellon drilling, and height-map auto-levelling.
  - **TinyML studio:** record labelled samples from the serial plotter, train a small classifier, export an INT8 C header with matching feature code.
  - **Thermal camera:** serial MLX90640-class sensors, palettes, hot/cold spots, ROI boxes, line profile, snapshots, and an alarm watchdog (`on_thermal_alarm`) that can stop running instrument tests.
  - **Microscope:** USB microscope or images, calibrated measurement (mm/µm/mil), focus stacking, golden-sample comparison with alignment.
  - **Debug probe:** CMSIS-SVD register explorer with live reads, memory viewer, RTT console, flash and reset through `probe-rs`.
  - **SDR lab:** rtl_tcp receiver with waterfall, click-to-tune, NFM/WFM/AM/USB/LSB audio and SigMF recording; ADS-B aircraft from dump1090/readsb; rtl_433 device events.
  - **LoRa mesh:** Meshtastic nodes, topology, channel chat with delivery acks and traceroute (through the official Python package as a separate program); Reticulum status.
  - **Radio programmer:** codeplug grid editor, CHIRP CSV in/out, checks and adaptation for a target radio, Quansheng UV-K5 cable read (read only).
  - **Bluetooth explorer:** framing detection, static/dynamic byte map, a checksum/CRC cracker, capture CSV export; MCP tool `read_ble_multimeter`.
  - **Audio & I/Q inspector:** spectrogram and playback; DTMF, CTCSS, CW and APRS decoders; I/Q spectrum, OBW and constellation.
- **Phase 10 started: Bluetooth bench devices (ADR 0015).** New `mn-ble` crate and a "Bench devices" column (`Ctrl+Shift+E`). Scan for Bluetooth LE devices and connect. Meters with a driver show a big live readout (value, unit, AC/DC, HOLD/REL/MIN/MAX/AUTO), a plot, min/max/mean, and log to CSV in `logs/`. A GATT explorer reads and subscribes to any characteristic, raw or through a driver, for working out new devices. Drivers are `.maker-ble-driver.json` files (segment-LCD meters and plain binary fields), loaded from the project, the user folder, or built in. The first built-in driver is the **ANENG AN9002** (and the ZOYI ZT-300AB family), checked against packets from a real meter in every mode. Readings publish `on_ble_value` for triggers. Devices are only read, never written to. `MN_BLE_REPLAY` plays recorded packets as a fake device.
- **Phase 9 completed (ADR 0014):** new `mn-inventory-io` crate and an Inventory → Connections tab.
  - **Barcode photos and the webcam:** Receive → "Read image" or "Camera" decodes DigiKey/Mouser DataMatrix, LCSC QR and 1D codes on this computer into the scan box.
  - **Prices:** "Prices" on a part shows stock, MOQ, lead time, lifecycle and price breaks from Mouser and Octopart (Nexar) using your own API keys; "use" copies them into the part.
  - **Spoolman** import with usage reported back on deduction; **InvenTree** pull and push (stocktake); **PartKeepr** CSV import.
  - **Pick-to-light:** "Light" lights a part's bins on a WLED controller.
  - **Bench devices:** read a counting scale over serial; read NFC tag UIDs through any PC/SC reader (loaded at run time).
  - **3D labels:** two-colour OpenSCAD bin labels per part in `labels/`.
  - **Local API** (off by default, token required, read-only): parts and stock over REST, a WebSocket event stream, and signed inbound webhooks published as the new `on_webhook_receive` topic.
  - Inventory database schema v2 (spool links), migrated in place.
  - **Verified:** crate tests per integration and an e2e flow for all of them against mock servers, a pseudo-terminal scale and generated barcode images. Not tried against the real services or devices.
- **Phase 8 finished:** TTFT and tokens/s sparklines for recent chat replies and ghost-text suggestions in the chat header (numbers only, kept per user). The remaining Phase 8 items are closed by decision in ADR 0006 (embedded `llama.cpp`, speculative decoding, FIDO2, the difficulty router, autonomous sprints); the roadmaps now mark such items `[-]`.
- **Phase 7 completed (ADR 0013):**
  - **Box studio on the 3D model:** a Box studio file's 3D view shows Width, Depth, Height and Wall badges; drag one to change the dimension (snaps to 0.5 mm, wall 0.1 mm). The file, the render and the studio update on release.
  - **Custom box outlines:** "Load outline" takes the first closed shape of an SVG (curves followed) or a DXF polyline (arcs included) from the project. Depth is set to match the outline's proportions. Dividers are now clipped to the inside of any outline, which also fixes them poking through round and heart-shaped walls.
  - **Offline OpenSCAD libraries:** "Add to project" copies an installed library into `.maker/libraries/` so the project renders offline and on other machines. "Export bundle" and "Import bundle" move all installed libraries as one `.tar.zst`.
  - **Measured, not built:** threaded OpenSCAD WASM and WebGPU (WebKitGTK 2.54 has no `SharedArrayBuffer` and no `navigator.gpu`), and offscreen rendering, which isn't needed: a million drawn triangles orbit at p95 7 ms against the 16.7 ms budget. The e2e suite now checks that frame budget.
- **Phase 4 completed (ADR 0012):**
  - **Remote endpoints** (Transfers → Remote): FTP and FTPS (explicit TLS), WebDAV, S3 and S3-compatible storage (MinIO, R2; Signature V4), TFTP and rsync. Save an endpoint, browse it, download into the project or upload a project file, all through the transfer queue with progress and cancel. Passwords and secret keys are stored per user in an owner-only file, never in the project.
  - **TFTP server** for network boot and bootloader recovery: serves one project folder, localhost-only unless "whole network" is ticked, read-only unless uploads are allowed, never overwrites.
  - **MQTT** (Transfers → MQTT): subscribe to topics and watch messages, publish with QoS 0/1 and retain. Publishing happens only on the button; flows, schedules and the AI cannot publish.
  - **Lan-Drop** (Transfers → Lan-Drop): send project files to another Maker's Notebook on the network. Found by mDNS while the receiver has "Receive files" on; end-to-end encrypted (signed X25519 handshake, ChaCha20-Poly1305); both screens show the same 6-digit code; the receiver accepts each offer; files land in `lan-drop/`, never overwrite, and are kept only when their checksum matches. Scope: an attacker on the network is detected only if you compare the codes.
  - **Bambu Lab printers:** status, progress, layers and temperatures over MQTT in LAN mode (serial number and access code), with `on_print_*` events and build-log entries like the other printers. The printer's self-signed certificate is pinned on first connection. Read-only: no print start from the app.
  - Downloads can use HTTP/2.
  - **Verified:** crate tests for every protocol (scripted FTP server, mock WebDAV/S3, the AWS SigV4 example, TFTP and Lan-Drop round trips, an in-process MQTT broker for MQTT and Bambu); `tests/e2e/run.py` drives rsync, the TFTP server, MQTT and a Lan-Drop receive with matching codes in the real app. Not tried against real FTP/WebDAV/S3 services, a Bambu printer, or two machines.
  - **Cut:** HTTP/3, BitTorrent, CoAP, a native IPFS node, BLE/SSDP discovery and QR pairing for Lan-Drop.
- **Earlier phases finished (Phases 1, 2 and 6):**
  - **Ribbon:** maximize a column (`Ctrl+K F` or double-click its tab), stack two columns vertically with a draggable gutter (`Ctrl+K ↓`, unstack `Ctrl+K ↑` or double-click the gutter), drag tabs to reorder, wheel over the tab bar to scroll it, and momentum panning (middle-drag anywhere or drag the empty strip; `src/lib/kinetic.ts`). Columns more than two screens away skip layout and paint.
  - **Graphics self-test and safe rendering (§2.5 R2/R4):** on first run the app checks WebGL2 (with a pixel readback), WebGPU, cross-origin isolation and SharedArrayBuffer and stores the result. Settings → Graphics re-runs it and sets safe rendering to Auto/On/Off (sets `WEBKIT_DISABLE_DMABUF_RENDERER` and `WEBKIT_DISABLE_COMPOSITING_MODE` at the next start; Auto turns it on for NVIDIA under Wayland). Finding: WebKitGTK reports `crossOriginIsolated` true but has no `SharedArrayBuffer`, so threaded WASM is not possible there.
  - **Latency budgets:** `crates/mn-bench/budgets.json` holds p95 ceilings; `mn-bench --check` fails when one is exceeded, and CI runs it. The ceilings are generous first values from a developer machine, not CI hardware.
  - **File engine:** reopen a file with a chosen encoding (UTF-8, UTF-16 LE/BE, Latin-1, Windows-1252, Shift-JIS and more; invalid UTF-8 is refused instead of replaced). The welcome screen lists recent files.
  - **Inspector:** `.tar.xz` archives; binary diff lists inserts and deletes for files up to 2 MiB (a 1-byte insert is one edit, not a long run of differences); read-only RAR listing and preview through `bsdtar` or `7z` (whichever is installed; no RAR code is bundled) and a paged Parquet grid (Snappy, Zstd, Gzip, LZ4).
  - **Mindmap:** PDF export besides SVG and PNG (single-page image PDF written by `src/lib/pdfwriter.ts`).
  - **Calendar:** Day view, `start:`/`🛫` dates so tasks span days in the Timeline, drag a task to another day (writes the date back into the Markdown line), CalDAV two-way sync of dated tasks (VTODO; local edits win unless both sides changed, which shows as a conflict; new remote items go to `calendar-inbox.md`; password in the OS keychain), and triggers: time or event rules that run a template, open a note or post a notification, with a run log. Triggers cannot flash, run tools or touch power, heater, motor or relay outputs.
  - **OS keychain:** the key vault, the response vault and CalDAV passwords can be remembered in the OS keychain (Secret Service, macOS Keychain, Windows Credential Manager); opt-in per vault, with "Forget keychain". Scope: anyone who can use your unlocked login session can read these entries.
  - **Verified:** `tests/e2e/run.py` now covers the ribbon, graphics self-test, encoding override, RAR and Parquet, calendar Day view, spans, drag, CalDAV against a fake server, and triggers (68 flows pass). The keychain round trip ran against a real Secret Service (`--include-ignored`).

### Fixed (continued)
- **Version control: a click during a running action was lost and its input cleared.** Tag, Create branch and Add remote quietly did nothing while a push or another action was still running, and still emptied the field. They are now disabled while busy, and the field clears only after the action succeeds.
- **Transfers: switching "Receive files" off could be ignored** while another Transfers action was busy; the toggle no longer waits on other actions.
- **The app failed to start** once the trigger scheduler was added: it read app state before that state was registered. The scheduler now starts after.
- **Mindmap PDF export loaded a script as `application/pdf`:** a lazily loaded chunk named `pdf-*.js` was served with the PDF MIME type; the writer is now part of the main bundle.
- **Calendar Day view showed the wrong day** east or west of UTC (it used the UTC date).
- **Committing a merge from the app made an ordinary commit.** The Git adapter ignored `MERGE_HEAD`, so the merged branch was not recorded as a parent and Git stayed in the merging state. Commits now include merge parents and finish the merge; a commit is refused while conflicts remain.
- **3D previews cancelled each other.** Saving any `.scad` re-rendered every open 3D column on the one shared worker, and each new render cancelled the running one even for a different file, so a preview could stay stale. Renders now queue, and only a newer render of the same column cancels an older one.
- **The app stuck on the welcome screen** when the restored workspace held a column without a path (the new tab bar read `path` of a settings or workbench column).

### Fixed
- **Quick transfers looked stuck at "queued"** in the remote lab: events for a queue that finished before `transfer_run` returned were dropped. They are now buffered and replayed.
- **Upload flashed a stale build.** `arduino-cli upload` uploads the last compiled binary; Upload now runs `compile --upload` so the current source is built and flashed.
- **Serial monitor showed partial and stale lines after connecting** (bytes the USB bridge buffered before the open, and a blank line from a split CRLF). These also created a bogus `value1` plot series. The monitor now discards input for 100 ms after opening and skips a leading partial line.
- **File tree and serial dock scrolled sideways with the columns.** Only the column strip scrolls now (`overflow: clip` on the shell; the strip scrolls itself instead of `scrollIntoView`).
- **Serial dock header wrapped in narrow windows** and pushed the log over the send box.

### Added (continued)
- Task priorities accept `!1`–`!3` as aliases for `!high`/`!medium`/`!low`.
- **Event registry** now matches the canonical list in `roadmap-detailed.md` §3.18.2; build events are `on_compile_*` and `on_flash_*`, serial events are `on_serial_connect|disconnect`, window and column focus are published.

### Not yet verified or built (v0.1)
- The UI has now been driven and screenshotted by `tests/e2e/run.py`; the serial monitor and build column are not covered by it yet.
- The CI workflow has not run on GitHub.
- Super+F and Super+1..9 are unbound pending the keymap decision in AUDIT.md (`Ctrl+K F` maximizes instead).
- Latency budgets (§7.1) cover Rust hot paths only; frontend frame times are not measured.

## [Spec baseline] - 2026-11-05 (not tagged; no code exists)

### Added
- **Core Product Vision & Architectural Roadmap:**
  - Complete engineering roadmap spanning 13 execution phases and 209 numbered features (after fixing a duplicate number) across [`README.md`](README.md), [`roadmap.md`](roadmap.md), and [`roadmap-detailed.md`](roadmap-detailed.md).
  - Defined the **Three-Layer Architecture**: Layer 1 (Deterministic Hard Logic First in native Rust/WASM), Layer 2 (Model Context Protocol tool surface with physical safety interlocks), and Layer 3 (Cybernetic Co-Creation with master hotkey `Super+Shift+A` and dynamic smallest-viable-model classifier).
  - **Encrypted Embedded SQL Cache & Instant Preview Engine (§3.4.5, §4.2.13):** SQLite with SQLCipher / SQLite-MC (AES-256-CBC / ChaCha20-Poly1305 page encryption), WAL mode, and memory-mapped I/O. Caches FTS5 trigram content index, Tree-Sitter AST symbols (`ast_symbols`), and rendered preview/thumbnail blobs (`preview_blobs` for CAD meshes and markdown). Includes Argon2id key derivation, OS keychain binding, `mlock` volatile memory protection, and emergency zeroize panic switch.
- **Tactile UI/UX Design System & Concept Gallery:**
  - Comprehensive UI/UX experience roadmap ([`ui-ux-roadmap.md`](ui-ux-roadmap.md)) specifying the tactile synthesizer-inspired console, infinite horizontal ribbon canvas (Niri/MangoWC physics), and workbench ergonomics.
  - Curated gallery of 10 visual concept renderings in [`ui-concepts/`](ui-concepts/) with complete design breakdown catalog.
- **Hardware Lab Bench & Instrument Reverse-Engineering Specs:**
  - High-speed USB serial monitor with millisecond timestamps and multi-channel WebGL plotter.
  - `libsigrokdecode` sidecar architecture with 130+ protocol decoders and native Rust bus parsers.
  - **Universal Bluetooth (BLE) Multimeter Dissector (§3.14.6):** Cross-platform `btleplug` BLE engine, interactive GATT Explorer sniffer (`Ctrl+Shift+B`), automated CRC/checksum cracker, visual 7-segment LCD bitmask mapper, QuickJS/Wasmtime decoder scripting, and `.maker-ble-driver.json` driver schema.
  - **Universal OBD-II & Automotive Telemetry Interface (§3.14.7):** Multi-transport adapter bridge (USB, Bluetooth SPP/BLE, Wi-Fi port 35000), ELM327 & STN11xx auto-probing, SAE J1979 Mode 01–09 diagnostic pipeline, 50,000+ offline DTC library, digital cluster HUD (`Ctrl+Shift+O`), and `.maker-obd-profile.json` vehicle schema.
- **Engineering Calendar, Task Triggering & AI Token Budgeting:**
  - Markdown-native calendar and Kanban synchronization with two-way CalDAV and offline `.ics` support (`Ctrl+Shift+C`).
  - Active task trigger engine executing automated compilation, overnight lab bench SCPI sweeps, and multi-VCS snapshot commits.
  - **AI Token Dump Studio (§3.7.5):** Scheduled overnight and idle-time autonomous AI project sprints with hard token & dollar caps (`.maker/ai_budget.json`), intelligent ROI task prioritization, and live burn-down velocity meters.
- **Multi-Engine VCS Hub Architecture:**
  - Path-based multi-engine routing (`.maker/vcs_routing.json`) simultaneously coordinating Git, Jujutsu (`jj`), and Fossil SCM in a single project with visual 3D CAD and PCB diffs.
- **Material Stockroom & Gridfinity Engine:**
  - Embedded SQLite `inventory.db` engine, 42mm Gridfinity 3D visualizer, 2D DataMatrix (ECC200) barcode receiving scanner, visual Pick-to-Light LED bridge (WLED/WS2812B), and signed HMAC-SHA256 webhooks.
- **Security Sandbox & Model-of-Choice AI Plugin Forge:**
  - Dual-tier Wasmtime WASI and QuickJS security sandbox with capability permissions (`cap:*`).
  - Pre-install source code inspector, `.wat` disassembly viewer, dynamic action manifest table, and model-of-choice AI security audit.
- **Agent Developer Instructions (`prompt.md`):**
  - Comprehensive instructions for AI development agents detailing technical stack, UI concept synthesis guidelines, performance latency budgets, Conventional Commits, Semantic Versioning, and changelog maintenance protocols.
