# Dependency audit

`cargo audit` (RustSec database, 1,509 advisories, 969 crates in `Cargo.lock`), run on 2026-11-15. Each finding has a disposition. A finding marked "not affected" names the vulnerable API and why we don't reach it; re-check that claim when the code changes.

| Crate | Advisory | Where from | Disposition |
| :--- | :--- | :--- | :--- |
| quick-xml 0.37 | RUSTSEC-2026-0194 (quadratic duplicate-attribute check), -0195 (`NsReader` namespace allocation) | mn-cad 3MF reader | **Fixed:** upgraded to 0.42. We never used `NsReader`; the quadratic case was reachable from a hostile 3MF. |
| zip 2.6 | RUSTSEC-2026-0367, -0368, -0369, -0429 (all in `ZipArchive::extract` / `ZipStreamReader::extract`: SUID bits, symlink targets, permissions through symlinks, a large symlink abort) | mn-cad (3MF), mn-file-tools (archive browser), mn-logic (`.sr`), mn-transfer | **Not affected:** we never call `extract`. We read named entries into memory with a size cap. `mn-transfer::extract` (OpenSCAD library bundles) writes zip entries itself: regular files only (a symlink entry becomes a plain file), modes masked to `0o777`, paths confined. **Upgrade to zip ≥ 9 is still planned** (API changes). |
| sevenz-rust 0.6 | RUSTSEC-2026-0245 (path traversal in `decompress*` writing to disk); also deprecated | mn-file-tools | **Not affected:** we only list entries and read one into memory (`SevenZReader::for_each_entries`), and never decompress to a path. **Plan:** move to `sevenz-rust2`. |
| rustls-webpki 0.102 | RUSTSEC-2026-0049, -0098, -0099, -0104, -0382 (CRL matching, name constraints, CRL parse panic, distrusted intermediates) | rumqttc 0.25 (latest) | **Not affected in practice:** rumqttc uses 0.102 only for an error type. MQTT-over-TLS certificate checks go through the `rustls::ClientConfig` we pass in, whose rustls 0.23 uses **rustls-webpki 0.103.16** (patched). Re-check when rumqttc updates. |
| rsa 0.9 / 0.10.0-rc | RUSTSEC-2023-0071 (Marvin: timing side channel on private-key operations) | mn-server (openidconnect, verifying ID tokens); mn-keyvault / mn-remote (ssh-key, if the user imports an RSA SSH key) | **No fixed version on our path.** ID-token checks are public-key *verification*, which Marvin doesn't affect. RSA SSH *signing* happens locally, once per connection; an attacker would need precise timing of many operations. The key vault offers Ed25519 first; RSA only if the user picks it or imports one. |
| glib 0.18 | RUSTSEC-2024-0429 (unsound `VariantStrIter`) | Tauri's GTK/WebKitGTK stack on Linux | **Not called by our code** (no `glib::` use); comes with Tauri 2's GTK3 bindings. Track the Tauri upgrade. |
| encoding, paste, proc-macro-error, rustls-pemfile, ttf-parser, zbus_names, zvariant(_derive), sevenz-rust | "unmaintained" warnings | various (mostly Tauri/zbus/rumqttc transitive) | No vulnerability. Track replacements as normal maintenance. |

## Found while reviewing these advisories

Checking the "not affected" claims meant reading our own archive code, which turned up two real problems (both fixed, with tests):
- **Tar hard links resolved against the working directory.** `mn-transfer::extract` used the tar crate's `Entry::unpack`, which passes a hard link's target to `fs::hard_link` unresolved, i.e. relative to the app's working directory (often `$HOME`). A hostile library bundle could link a file such as `.ssh/id_ed25519` into the extraction and write through it. Extraction now uses `unpack_in`, which resolves and checks link targets inside the destination. The test fails on the old code.
- **Zip bombs:** the sigrok `.sr` reader and the 3MF reader decompressed entries without a limit. Both are capped now.

## License policy

`cargo deny check licenses bans sources` passes with `deny.toml`:
- Only permissive licenses, plus MPL-2.0 (file-level copyleft, fine unmodified) and NCSA.
- No GPL, AGPL or LGPL crate is linked.
- GPL programs (sigrok-cli, Hamlib's rigctld, rtl_433, Meshtastic) are run as separate processes.

## Re-running

```sh
cargo audit
cargo deny check licenses bans sources
```

Both tools are user-installed (`cargo install --locked cargo-audit cargo-deny`).
