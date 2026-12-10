# ADR 0022: Testing tiers — real services, fuzzing, property tests, audits

- **Status:** Accepted (2026-11-15).
- **Scope:** testing beyond the unit tests and the two end-to-end suites. Tier 1 replaces stand-ins with the real software. Tier 2 adds fuzzing, property tests, coverage and dependency audits. Real *hardware* (radios, instruments) stays a separate, manual tier.

## Decisions

1. **Tier 1: real third-party software in Docker** (`tests/integration/`, compose project `mn-it`, run with `tests/integration/run.sh`).
   - **Services:**

     | Software | Version | Tests |
     | :--- | :--- | :--- |
     | Mosquitto | 2 | MQTT publish/subscribe and retained messages |
     | SeaweedFS (S3 API) | latest | S3 put/list/get/delete, and a bad signature is refused |
     | rclone `serve webdav` | latest | WebDAV with basic auth |
     | vsftpd-style FTP (`delfer/alpine-ftp-server`) | latest | passive FTP |
     | Radicale | latest | CalDAV |
     | Spoolman | latest | filament spools |
     | Hamlib `rigctld` | 4.5.4, dummy rig | rig control |
     | `svnserve` | 1.14.2 | locks with two users |
     | Keycloak | 26.0, realm `makers` | real OIDC sign-in in the browser suite |
     | `sigrok-cli` | 0.7.2 (libsigrok 0.5.2, libsigrokdecode 0.5.3) | captures and decoders |

   - **Opt-in:** the tests are `#[ignore]` and also need `MN_IT=1`, so `cargo test` stays offline and quick.
   - **How the CLIs run:** sigrok-cli and the svn client come from the same image through `tests/integration/bin/mn-it-tool`, a docker wrapper with the same uid and paths. It is pointed to by `MN_SIGROK_CLI` / `MN_SVN`, exactly as a user would install them.
   - **Credentials** are throwaway test values in the compose files, never real ones.
2. **MinIO was replaced by SeaweedFS:** the MinIO images are no longer pullable from Docker Hub or quay.io.
3. **Tier 2: fuzzing on stable Rust** (`crates/mn-fuzz`).
   - **No nightly, no rustup, no LLVM tools here,** so cargo-fuzz / libFuzzer aren't available. Instead, a small mutation fuzzer runs inside `cargo test`:
     - **Mutations:** bit flips, interesting integers in both byte orders, dictionary tokens, splices, duplication, truncation.
     - **Failures:** a panic, or an input slower than 2 s, fails the test. The failing input is shrunk and saved.
     - **Regression seeds:** saved inputs live in `<crate>/tests/fuzz-regressions/` and run as seeds from then on.
   - **This is coverage-blind:** it can't steer towards new branches, so deep state-dependent bugs need a guided fuzzer later. That is a scope cut, not an equivalent.
   - **Default runs:** 2,000 inputs per target with a fixed seed, so `cargo test` is deterministic.
   - **Deeper runs:** `tests/fuzz/run.sh` uses 50,000+ inputs, a random seed and an 8 GiB address-space cap, in a debug build so overflow checks stay on.
   - **Targets (25):**
     - KiCad schematic/board, DBC and SLCAN, Touchstone, ADIF, TLE and space weather, CMSIS-SVD (and field decode).
     - ELF, Intel HEX, VCD, sigrok `.sr`, logic CSV and the four decoders.
     - G-code, STL/OBJ, 3MF (XML and zip), OpenSCAD symbols and box parameters, Excellon, SVG, GRBL replies.
     - bf17pro/UV-K5 images and frames, CHIRP CSV, ICS, trigger templates.
     - Markdown views and edits, text encodings, hex inspector, JSON grid, archive listings, unified diffs.
     - Three-way merge, sync rules, key-VM frames, armored vault notes.
     - OBD formulas, BOM/values/barcodes, SigMF/IQ, SCPI preamble and profiles, serial line framing, thermal frames.
4. **Property tests** (proptest, `PROPTEST_CASES` to raise the count):
   - **Sync** (`mn-sync/tests/prop_converge.rs`): random edits, deletes and syncs on three devices against a real hub store. Every device must end with identical files, nothing nobody wrote may appear, and no edit may be lost unless someone replaced or deleted it after seeing it. Contents are binary, so concurrent edits must survive as conflict copies.
   - **Project Vault** (`mn-projvault/tests/prop_roundtrip.rs`): random trees, over all layouts, compressions and both AEADs, must round-trip byte for byte through `read_file` and `extract`. Names include FAT-illegal characters, emoji, long names and case-only twins.
5. **Dependency policy:**
   - `cargo audit` runs against the RustSec database. Each finding gets a written disposition in `docs/security-audit.md`, rather than being silenced.
   - `cargo deny check licenses bans sources` (`deny.toml`) enforces the license rule this project already had. The app is UNLICENSED and statically linked, so no GPL, AGPL or LGPL crate may enter the graph; GPL tools stay separate programs. Sources are crates.io only.
6. **Coverage** is measured with cargo-tarpaulin's LLVM engine (`-C instrument-coverage`, which the distribution's rustc supports):

   ```sh
   cargo tarpaulin --workspace --exclude makers-notebook --exclude mn-fuzz --engine llvm --target-dir target/tarpaulin-llvm --exclude-files 'target/*' --exclude-files 'src-tauri/*' --exclude-files '*/tests/*' --exclude-files '*/examples/*' --out Html --output-dir target/coverage
   ```

   - **Why not ptrace:** the default ptrace engine lost track of forked test processes and crashed before writing a report.
   - **For speed:** run with `MN_FUZZ_ITERS=300 MN_FUZZ_SLOW_MS=60000`, since instrumentation makes fuzz inputs slow.
   - **No gate yet.

## Bugs these tiers found (all fixed, each with a regression test)

**Real services:**
- **Hamlib:** rig status failed outright when the rig can't report PTT. The dummy rig, like many real rigs, returns `-11`, "not available". Optional readings are now optional.
- **Subversion (real `svnserve`):**
  - A lock broken by another user was still shown as *mine*, and a stolen lock as mine too. We trusted the working-copy token.
  - Now the server's token is authoritative: broken and stolen locks are listed, and the UI warns once.
  - Our stand-in's XML had been wrong: real svn repeats a held lock in `repos-status`.
- **The test's own assumption:** Hamlib 4.5 silently accepts an unknown *mode* name, so our test now checks a malformed frequency instead.

**Fuzzing:**
- **Char-boundary panics** from slicing text by byte offset: Intel HEX, SLCAN, TLE, OBD hex.
- **Integer overflow:** ELF section and symbol offsets; diff hunk numbers; the hex-row offset; VCD's last timestamp; SVD bit ranges (msb < lsb).
- **Process-killing crashes:**
  - KiCad files nested 100k deep overflowed the stack when the tree was dropped. The parser now caps nesting at 256.
  - An SVD `<dim>4294967295</dim>` tried to allocate ~100 GB. `dim` is now capped at 4096, with 100k registers per peripheral.
- **Truncated input:** a short UV-K5 image panicked.
- **Unchecked shift:** SVD field decode shifted by an `lsb` ≥ 64.
- **sgp4 2.4 (third party):** `checksum - b'0'` underflows on a non-digit. We now check the TLE shape before calling it.

**Property tests:**
- **Sync: data loss.** Two conflicts on one file within the same minute got the same conflict-copy name, and the second copy overwrote the first edit. Names are now made unique against the disk and the hub.
- **Vault, plain layout: data loss.** `Readme.md` and `README.md` are one FAT entry, so the second write overwrote the first. The plain layout now refuses such a project with a clear message; the packed layout keeps both.
- **Vault, plain layout:** names with emoji (outside the BMP) were rejected by the FAT driver. They are now `%XX`-escaped like other unstorable characters.

**Reviewing the audit's "not affected" claims:**
- **Tar extraction resolved hard-link targets against the process's working directory.** It used `Entry::unpack`, not `unpack_in`, so a hostile OpenSCAD library bundle could link e.g. `~/.ssh/id_ed25519` into the target. It is fixed, and the regression test fails on the old code.
- **Zip bombs:** the 3MF reader had no limit on a model's uncompressed size, and the sigrok `.sr` reader none on its entries. 3MF models are now capped at 512 MiB, and `.sr` reads are capped by the sample limit.

**Also:**
- quick-xml was upgraded 0.37 → 0.42 for two DoS advisories.

## Not built

- **Guided fuzzing** (cargo-fuzz / libFuzzer / AFL): needs nightly or LLVM instrumentation.
- **arm64 runs of the integration tier** under qemu-user, and a **Firefox run of the browser suite.**
- **More real services:** InvenTree, Moonraker (needs a printer or simulator), a real SCPI instrument.
- **A coverage gate** in CI. CI (`.github/workflows/ci.yml`) runs clippy, the Rust and vitest tests, `cargo deny`, the browser tier and the bench budgets, but not coverage, and not the desktop e2e tier (it needs host tools the runner image lacks).

## Verification

- `tests/integration/run.sh`: all 11 Rust integration tests and the 3 Keycloak browser checks pass.
  - transfer ×4, Spoolman, Radicale, rigctld, sigrok ×3 (our `.sr` and VCD readers agree on one libsigrok capture; our UART and I2C decoders match libsigrokdecode), svn locks;
  - Keycloak: a wrong password stays on Keycloak; a real code+PKCE sign-in creates a Guest; a second sign-in reuses the account.
- `cargo test` on the 25 fuzz targets: pass at 2,000 inputs each. One `tests/fuzz/run.sh` run at 50,000 inputs each (seed 6258318994159979004) found the last two bugs above. Both are fixed and now regression seeds.
- Property tests: sync passes 200 cases, the vault 150.
- `cargo deny check licenses bans sources`: ok. `cargo audit`: see `docs/security-audit.md`.
- `cargo test --workspace`: 598 passed, 25 ignored (the opt-in real-service, KVM, udisks and hardware tests). `cargo clippy --workspace --all-targets -- -D warnings`: clean.
- **Coverage** (tarpaulin LLVM engine): 82.5% of library lines (17,560 / 21,288), from unit, property and fuzz tests only.
  - **Not counted:** the opt-in tests, the integration tier, and the e2e suites; `src-tauri` is excluded.
  - **Most crates:** 85–96%.
  - **The low ones:**
    - mn-enclave 10% and mn-workspace 13%: their real tests need KVM / udisks (opt-in).
    - mn-bench 17%: drives instruments.
    - mn-server 44%: mostly exercised by the browser suite.
    - mn-serial 52%: real ports.
    - mn-vcs 70%: Mercurial / real-CLI tests are opt-in.
