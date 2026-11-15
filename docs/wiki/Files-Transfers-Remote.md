# Files, transfers and remote

## Inspecting files

Files the editor can't show open in an **inspector**:

| Kind | View |
| :--- | :--- |
| Archives (`zip`, `tar.gz/xz/zst`, `7z`, `rar` read-only) | Browse and preview entries without extracting |
| Binary | Hex view, data-type inspector at the cursor, entropy graph, binary diff of two files |
| Tables (`csv`, `tsv`, `json`, `parquet`) | A virtualised grid that handles large files |
| Firmware (ELF, Intel HEX) | Sections, memory use, symbols |
| PDFs | The datasheet column, with notes |
| Meshes (`stl`, `3mf`, `step`) | The 3D viewer, with diffs against old revisions |

## Downloads and endpoints

**Transfers** (`Ctrl+K X`) is one queue for moving files:
- **HTTP(S) downloads** resume and are SHA-256-checked before use;
- **endpoints:** FTP/FTPS, WebDAV, S3-compatible storage, rsync and TFTP;
- **MQTT** publish and subscribe; publishing is manual only, because it can switch plugs and relays.

Passwords and keys are stored per user, never in the project.

## Lan-Drop

Encrypted file sharing between computers on the same network, with no server and no account. Devices find each other with mDNS. Each side checks a short code, and transfers are end-to-end encrypted (X25519 + ChaCha20-Poly1305, Ed25519 identities).

## Printers and OTA

- **Printer telemetry:** Klipper (Moonraker), OctoPrint and Bambu Lab printers show progress in the top bar. When a print finishes, a webcam snapshot goes into `docs/build_log/` and Spoolman is told how much filament was used. Starting a print always needs a click.
- **ESP32/ESP8266 OTA:** ArduinoOTA (built in, no Python needed), plus ElegantOTA and HTTP update pages.

## Remote lab

**Remote** (`Ctrl+K L`):
- **SSH** terminals.
- An **SFTP** browser with in-place editing (for `printer.cfg` and the like).
- **Port forwarding.**
- A **key vault**: Ed25519/RSA keys encrypted under a passphrase, optionally unlocked from the OS keychain, assigned per host or Git remote, with one-click `ssh-copy-id`.
