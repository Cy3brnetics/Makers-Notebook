# Development

## Building

```sh
npm install
npm run tauri dev                     # desktop app with hot reload
npx tauri build --debug --no-bundle   # debug binary for the e2e suite
npx tauri build                       # release packages (.deb, .rpm, AppImage)
npm run build:web                     # browser version → dist-web/
cargo build -p mn-server              # the self-hosted server
```

The Rust workspace is `Cargo.toml` at the root (`crates/*` plus `src-tauri`). The frontend is Svelte 5 with runes, TypeScript and Vite.

## Checks

| Command | What it covers |
| :--- | :--- |
| `cargo test --workspace` | Unit and integration tests in every crate |
| `cargo clippy --workspace --all-targets -- -D warnings` | Lints (kept clean) |
| `npm test` | Frontend unit tests (vitest) |
| `npm run check` | svelte-check / TypeScript |
| `python3 -I tests/e2e/run.py` | The real desktop app driven through `tauri-driver` (WebKitWebDriver) |
| `node tests/web/run.mjs` | The browser version and server, in Playwright's Chromium |

**Subsets and opt-in tests:**
- `MN_E2E_ONLY=lab,vault,sync` and `MN_WEB_ONLY=server,local` run parts of the two end-to-end suites.
- Tests that need real system services are opt-in:
  - `MN_TEST_KVM=1 cargo test -p mn-enclave -- --ignored` (boots the key VM);
  - `MN_TEST_UDISKS=1 cargo test -p mn-workspace -- --ignored` (a real LUKS round trip);
  - `MN_HG=/path/to/hg cargo test -p mn-vcs hg` (real Mercurial).

## Stand-in devices

Few developers own every radio and instrument, so the e2e suite starts **stand-ins** that speak the real protocols:
- a fake SCPI power supply over TCP;
- an ELM327 OBD adapter on a pty;
- GRBL, `rtl_tcp`, Modbus TCP and the NanoVNA shell;
- `rigctld`;
- a Moonraker printer;
- an OIDC provider.

Command-line tools are replaced through environment variables: `MN_SIGROK_CLI`, `MN_PROBE_RS`, `MN_RTL433`, `MN_MESH_BRIDGE`, `MN_SVN`, `MN_P4`, `MN_WOKWI_CLI`, `MN_RENODE`, `MN_BLE_REPLAY` (replays packets recorded from a real AN9002 meter).

Passing against a stand-in proves the app follows the documented protocol. It doesn't prove a particular device behaves the same, so status notes say which was used.

## Screenshots

`python3 -I tests/screenshots/capture.py` builds a demo project, opens the app (fullscreen under niri when available) and saves the images in `docs/images/`. `node tests/screenshots/browser.mjs` captures the browser version.

## Conventions

- **Roadmap status:** each roadmap item gets a status note saying what was built, how it was tested, and what was cut and why.
- **Decision records:** cuts and design choices go in an ADR (`docs/adr/NNNN-*.md`), and user-visible changes in the [CHANGELOG](../../CHANGELOG.md).
- **Security claims** state their scope: what they protect and what they don't.
- **Untrusted downloads** go into their own empty directories; Python that reads them runs with `-I`.
- **No GPL code** is copied into the project.
