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
| `node tests/web/run.mjs` (`npm run test:web`) | The browser version and server, in Playwright's Chromium |
| `npm run test:web:panels` | Stand-alone Chromium checks: the SVG outline importer and the ERP-connector and purchase-draft panels |
| `npm run test:e2e:extra` | Extra desktop scripts beside `run.py`: plugin review, KiCad revisions over jj/Fossil, InvenTree refresh (need `tauri-driver`, a display and a debug build) |
| `npm run android:build:web && npm run android:smoke` | The Android bundle against mocked plugin IPC, in Chromium |
| `cargo test -p mn-flow --features mn-loop-contract` | Every loop job a flow sends deserializes as an `mn_loop::Job` |
| `tests/integration/run.sh` | Real third-party software in Docker instead of stand-ins (below) |
| `tests/fuzz/run.sh` | Long fuzzing runs (random seed, 50,000+ inputs per parser) |
| `cargo audit` / `cargo deny check licenses bans sources` | Known-vulnerable crates; license policy (no GPL/AGPL/LGPL linked) |

**Subsets and opt-in tests:**
- `MN_E2E_ONLY=lab,vault,sync` and `MN_WEB_ONLY=server,local` run parts of the two end-to-end suites.
- Tests that need real system services are opt-in:
  - `MN_TEST_KVM=1 cargo test -p mn-enclave -- --ignored` (boots the key VM);
  - `MN_TEST_UDISKS=1 cargo test -p mn-workspace -- --ignored` (a real LUKS round trip);
  - `MN_HG=/path/to/hg cargo test -p mn-vcs hg` (real Mercurial).

## Integration tier: the real software

`tests/integration/run.sh` starts the services in `tests/integration/compose.yaml` (compose project `mn-it`, ports 13690–18333) and runs the integration tests:
- **Services:** Mosquitto, SeaweedFS S3, rclone WebDAV, FTP, Radicale, Spoolman, Hamlib `rigctld` (dummy rig), `svnserve` with two users, and Keycloak.
- **Tests:** every `it_*` test (`#[ignore]`, and only with `MN_IT=1`), then the Keycloak sign-in in Chromium.
- **CLIs:** `sigrok-cli` and `svn` run from the tools image through `tests/integration/bin/`.
- **Cleanup:** `--down` removes the containers afterwards.

One test at a time:

```sh
MN_IT=1 cargo test -p mn-vcs --test it_svn_locks -- --ignored
MN_IT=1 MN_WEB_ONLY=keycloak node tests/web/run.mjs
```

## Fuzzing and property tests

- **Fuzzing:** every parser crate has `tests/fuzz.rs`, built on the small mutation fuzzer in `crates/mn-fuzz`.
  - **In `cargo test`:** each target runs 2,000 inputs with a fixed seed.
  - **Long runs:** `tests/fuzz/run.sh` uses more inputs and a random seed. `MN_FUZZ_ITERS` and `MN_FUZZ_SEED` control both.
  - **Failures:** a failing input is shrunk and saved to `target/fuzz-crashes/`. Copy it to `<crate>/tests/fuzz-regressions/` after the fix, and it runs as a seed from then on.
  - **Scope:** this is coverage-blind fuzzing on stable Rust, not libFuzzer.
- **Property tests:** `mn-sync/tests/prop_converge.rs` and `mn-projvault/tests/prop_roundtrip.rs`. `PROPTEST_CASES=500` runs more cases.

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

## Blade eval (`mn-eval`)

The model-independence matrix (roadmap M0, [blade-manager-roadmap.md](../../blade-manager-roadmap.md)): 31 golden tasks in `tests/fixtures/eval/tasks/`, each graded by deterministic checks, run against every model slot (`crates/mn-eval/src/models.rs`: Haiku via the `claude` CLI, Gemini Flash via `agy`, and local GGUF models through the built-in engine). Details: [docs/integration.md](../integration.md) §29.

- **From the app:** AI controls → **Eval**. Pick models, families and a dollar cap, then Run. It calls the `eval_info`, `eval_run` and `eval_cancel` commands (`src-tauri/src/eval.rs`).
- **Unattended** (an ignored test; it loads real GPU models and may spend money on Haiku up to the cap):

  ```sh
  MN_EVAL_MODELS=engine/Qwen3-4B:Q4_K_M,claude/haiku \
  MN_EVAL_FAMILIES=voice MN_EVAL_CAP=1.50 \
  cargo test -p makers-notebook --lib eval::tests::live_matrix -- --ignored --nocapture
  ```

  Optional: `MN_EVAL_TASKS` (task ids), `MN_EVAL_PROJECT` (where `skills.json` goes; default the repo root), `MN_EVAL_NOTES`.
- **Outputs:** `eval/<date>/<model>.jsonl`, `eval/<date>/matrix.md` (rebuilt from that day's records), the spend ledger `eval/spend.json`, and skill cards in `<project>/.maker/ai/skills.json` (machine-local, ignored by git).
- **Offline tests:** `cargo test -p mn-eval` and `cargo test -p makers-notebook --lib eval::` (checks, recording, the cost cap and the engine driver against a mock server) need no models.
- A slot without a model (the 6B slot today) is recorded as skipped, not as a pass or a fail.

## Screenshots

`python3 -I tests/screenshots/capture.py` builds a demo project, opens the app (fullscreen under niri when available) and saves the images in `docs/images/`. `node tests/screenshots/browser.mjs` captures the browser version.

## Conventions

- **Roadmap status:** each roadmap item gets a status note saying what was built, how it was tested, and what was cut and why.
- **Decision records:** cuts and design choices go in an ADR (`docs/adr/NNNN-*.md`), and user-visible changes in the [CHANGELOG](../../CHANGELOG.md).
- **Security claims** state their scope: what they protect and what they don't.
- **Untrusted downloads** go into their own empty directories; Python that reads them runs with `-I`.
- **No GPL code** is copied into the project.
