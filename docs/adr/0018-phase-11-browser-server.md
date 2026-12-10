# ADR 0018: Phase 11: browser version, self-hosted server, desktop sync

- **Status:** Accepted (2026-11-14).
- **Scope:** `roadmap-detailed.md` Phase 11, other than the sync model itself (ADR 0017).

## Decisions

1. **One frontend, three backends.** The browser build (`npm run build:web`, Vite `--mode web`) swaps `@tauri-apps/api/{core,event,window}` and `@tauri-apps/plugin-dialog` for shims in `src/lib/web/`, so every component is unchanged. The shim's `invoke` sends a command to one of three places:
   - the server (`POST /api/invoke/<cmd>`) when the page comes from a Maker's Notebook server;
   - a browser-storage backend (OPFS) otherwise;
   - the serial drivers, for `serial_*` commands.

   Commands neither backend can run fail with a message that names the desktop app. The UI hides the obvious ones: Encrypt, History, Ask AI, and Clean, plus Board and Map when using browser storage only.

2. **Shared Rust code instead of copies.** File access (path resolution, the editor's file view, atomic writes, listings) moved from `src-tauri` into `crates/mn-project`. Kanban and outline operations moved into `mn-markdown::ops`. Project templates moved into `mn-project::template_files`. The desktop app and the server call the same functions. The browser-storage backend has small TypeScript copies (file view, templates) because there is no WebAssembly toolchain in this build. Each copy names its Rust original.

3. **Browser storage is OPFS, and search is SQLite WASM.** Search runs in a worker using `@sqlite.org/sqlite-wasm` (Apache-2.0) with the SAH-pool VFS. That VFS needs no `SharedArrayBuffer` and works in Safari. The schema and query match `mn-search` (FTS5 trigram). Safari's main thread can't write OPFS files, so the same worker writes through sync access handles.

4. **Service worker.**
   - It precaches the built files except source maps.
   - The page is fetched network-first with a cached fallback. Hashed assets are served cache-first, and other files stale-while-revalidate.
   - `/api` is never cached.
   - It adds COOP/COEP to its responses, so a static host without those headers still gets cross-origin isolation after one reload.

5. **Hardware in the browser follows §2.5 R6.**
   - Web Serial, plus two small drivers written from the specifications: USB CDC-ACM over WebUSB, and the Silicon Labs CP2110 HID-to-UART bridge over WebHID (AN434).
   - All are feature-detected. Without them the UI points to the server's serial proxy, which works in every browser.
   - The drivers were tested against mock devices in Chromium, not real hardware.
   - **WebBluetooth is not built.** The meter decoders live in Rust (`mn-ble`), and porting them without a meter to check against would misread values.

6. **The server is one axum binary (`crates/mn-server`).** It serves the PWA, is the sync hub (ADR 0017), proxies serial ports over WebSocket, and runs the browser command subset over the hub's project folders. Writes from the browser go through the hub store under its lock and become sync revisions, so browser edits and desktop sync can't silently overwrite each other.

7. **Roles follow §3.2.3 literally.** Admin can do everything. A Maker edits files, syncs and *monitors* serial ports. A Guest is read-only. Writing to a serial port, DTR/RTS and board reset are Admin only, because §3.2.3 gives "full terminal" to Admins and "monitor serial" to Makers. Nothing automated can write to a port; only a person typing in the monitor can. This keeps the hardware invariant.

8. **Authentication.**
   - **Passwords:** Argon2id. Five failures lock a name for 10 minutes.
   - **First run:** a setup code printed in the server log, or `mn-server user add`.
   - **Passkeys:** `webauthn-rs` (MPL-2.0, used unmodified as a library; pure-Rust crypto, no OpenSSL).
   - **OIDC:** the `openidconnect` crate, using the code flow with PKCE and a nonce.
   - **Sessions:** HttpOnly SameSite=Lax cookies, plus a required `X-MN-CSRF` header on state changes.
   - **WebSockets:** cookie-authenticated sockets check `Origin`.
   - **Sync tokens:** stored as SHA-256 hashes, shown once. On the desktop the token goes to the OS keychain.

   The server has **no TLS**. HTTPS is the deployer's reverse proxy, Tailscale or WireGuard, and the server warns at startup when its public URL is plain HTTP and not localhost.

9. **The container is `scratch` and multi-arch by cross-compiling.** The image is built with `cargo zigbuild` for the musl targets, so no emulation is needed. It runs as UID 65532, and the healthcheck is the binary itself (`mn-server healthcheck`).

10. **Desktop sync daemon.**
    - A background thread runs a pass every 30 s and 1.5 s after a save.
    - The server, project, device and on/off are kept in `config.local.json`. Include and exclude rules are shared settings.
    - Files open in an editor with unsaved edits are never written by sync. Their remote changes wait, and the next pass merges them three-way.
    - Downloads reload open editors that have no unsaved edits.
    - Conflict copies show in Settings → Sync and in the status-bar chip.

## Not done in Phase 11

- **Android APK: not built.** This machine has no Android SDK or NDK, and Rust comes from the system package without `rustup`, so the Android targets can't be installed.
  - *Update 2026-12-09:* a scaffold now exists in `android/`: a Tauri 2 mobile project (`android/src-tauri`, identifier `dev.makersnotebook.mobile`) that loads the browser build (`npm run android:build:web`, Vite config `android/vite.config.ts`), with `tauri-plugin-serialplugin` for USB-OTG serial and `tauri-plugin-barcode-scanner` for the camera, wired into the page by `android/devices.ts`. `android/devices.smoke.mjs` (`npm run android:smoke`) checks that bundle in Chromium against mocked plugin IPC.
  - Still missing: `tauri android init` has never been run (no generated Gradle project), so no APK has been built or run on a device; the plugins themselves are untested on hardware.

  The WebGL2 baseline and the browser version (installable on Android Chrome, with the WebUSB CDC driver) cover part of the mobile need. The APK stays open on the roadmap.
- **Image size target missed.** The image is 48 MB against the 35 MB target, because the bundled CAD WebAssembly modules come to about 30 MB. The binary is 10 MB and idle memory is about 13 MB (target about 20 MB).
- **arm64 not run.** The arm64 image is cross-compiled and checked as an aarch64 static binary, but not run on arm64 hardware.
- **No offline copy of server projects in the PWA.** The browser isn't a sync client. Offline, it works on projects in browser storage only.
- **Browser storage lacks some views.** Kanban, outline and tasks need the server, because those parsers are in Rust.

## Verification

- **Rust tests:**
  - `mn-sync`: 18 tests covering rules, VCS, the decision table, merges, conflicts, held files, renames and pruning.
  - `mn-server`: 6 tests covering setup, lockout, CSRF, roles, conditional sync, token revocation, static files, and two clients merging over HTTP.
  - `mn-project`: 4 tests.
- **Browser suite** (`tests/web/run.mjs`, Playwright Chromium, 17 checks):
  - the server-mode flows, with a passkey on a virtual authenticator, OIDC against a fake provider, and the serial proxy on a pty;
  - browser-storage mode with offline start and SQLite search;
  - the three USB drivers against mocks;
  - graceful degradation.
- **Desktop e2e** (`MN_E2E_ONLY=sync`): the real app syncing with a real server. It covers settings, upload, another device's edit reloading the open editor, the three-way merge, the conflict copy, and a Git project deferring to Git.
- **Container:** the amd64 image was run. Health, isolation headers, setup code and the non-root user were checked.
