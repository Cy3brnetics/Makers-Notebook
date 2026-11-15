# ADR 0009: Phase 4 transfer hub: HTTP-first, polling printer telemetry, what is cut

- **Status:** Accepted (2026-11-12).
- **Scope:** `roadmap-detailed.md` Phase 4, §3.8, §3.23.

## Decisions

1. **One transport family first: HTTP(S).** Downloads (resume with `Range`, SHA-256 verified before the file is moved into place), toolchain installs, ElegantOTA and HTTP update pages, Moonraker and OctoPrint all use `reqwest`. `ipfs://` URLs go through a public HTTP gateway. Downloads are single-stream; segmented parallel downloads are not built.
2. **ArduinoOTA is implemented natively** (UDP invitation, MD5 challenge, board connects back over TCP), so no Python `espota.py` is needed. The board must be able to reach this computer on an ephemeral TCP port: firewalls that block inbound connections break it, and the error says so.
3. **Toolchain installs verify against the publisher's checksum file.** `arduino-cli` comes from its latest GitHub release and is refused when the release has no checksums file. It lands in `<app data>/tools/arduino-cli/`, and the app uses it when none is on PATH.
4. **Printer telemetry polls over HTTP every 3 s** instead of keeping Moonraker websockets open. That is enough to detect start, layer, pause, finish and error, and works the same for OctoPrint. A network blip keeps the last known state, so it does not look like a new print. A print already running when the app starts does not count as started.
5. **Printers and their API keys are per user** (`<app data>/printers.json`, mode 0600), never in the project, so keys do not reach version control. The poller only contacts printers the user added.
6. **Starting a print is user-only.** `printer_start_job` needs an explicit confirmation flag, the UI asks first, and it is refused while the printer is busy. Flows, schedules and the AI cannot call it (no-unattended-actuation invariant).
7. **Build log and spool:** on finish or stop, a webcam snapshot goes to `docs/build_log/` and an entry is appended to `docs/build_log.md` in the open project. On finish, the filament length is converted to grams (1.75 mm PLA density) and deducted from the spool in the printer's configured slot.
8. **Slicer handoff:** detect OrcaSlicer, PrusaSlicer, Bambu Studio, SuperSlicer and Cura on PATH (and in `/Applications` on macOS), open the model detached, and watch the project for new G-code while the handoff is open; headers are summarised without the Phase 7 viewer. `Ctrl+Shift+S` is bound: it is not in the AUDIT.md conflict list.

## Not built

The rest of §3.8.6 (HTTP/3, FTP/FTPS, WebDAV, rsync deltas, S3/MinIO, TFTP, MQTT/CoAP, BitTorrent, a native IPFS client, raw socket debugger), the whole Lan-Drop P2P engine of §3.8.7 (mDNS advertising, Ed25519 identities, encrypted peer transfers, SAS/QR pairing), Bambu Lab MQTT telemetry, Moonraker websockets, and segmented downloads. Each needs its own design; none blocks a later phase.
