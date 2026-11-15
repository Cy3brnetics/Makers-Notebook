# ADR 0012: Phase 4 completed: remote endpoints, TFTP, MQTT, Lan-Drop, Bambu telemetry

- **Status:** Accepted (2026-11-13). Extends ADR 0009.
- **Scope:** `roadmap-detailed.md` Phase 4, §3.8.6, §3.8.7, §3.8.1 (Bambu).

## Decisions

1. **Remote endpoints share one model.** FTP/FTPS, WebDAV, S3-compatible storage, TFTP and rsync are variants of one `Endpoint` with `list`, `get` and `put` (`mn-transfer::endpoint`). Transfers run in the existing queue (progress, cancel, retry, `on_transfer_*` events). Downloads go through `<file>.part` and are renamed when complete.
2. **Libraries vs in-house code.** FTP uses `suppaftp` (rustls, explicit `AUTH TLS` only; implicit FTPS on port 990 is deprecated in that crate and left out). MQTT uses `rumqttc` with no default crypto provider so the app keeps one rustls provider (ring). WebDAV and S3 run over the existing `reqwest`. S3 Signature V4 is written here (about 40 lines) and checked against the AWS documentation example. WebDAV and S3 listings use a small namespace-agnostic XML scanner, not a general XML parser. rsync runs the installed `rsync` binary with `RSYNC_RSH="ssh -o BatchMode=yes"`, so it uses SSH keys or the agent and never waits on a password prompt.
3. **Secrets per user.** Endpoints, passwords and S3 secret keys live in `<app data>/endpoints.json`, created mode 0600, as printers do (ADR 0009). The UI only ever receives redacted values. The MQTT broker password is not stored.
4. **TFTP server is opt-in and narrow.** It serves one project folder, binds to localhost unless "whole network" is ticked, is read-only unless uploads are allowed, refuses `..` and absolute paths, never overwrites, and caps uploads at 512 MiB. Default port 6969 (port 69 needs privileges).
5. **MQTT publish is a user action.** Publishing can switch smart plugs and relays, so only the Publish button publishes. Flows, schedules, triggers and the AI have no path to it (no-unattended-actuation invariant).
6. **Lan-Drop protocol.** No TLS or PKI: each user has an Ed25519 identity (`<app data>/landrop/identity`, 0600). Each side sends a fresh X25519 key signed by its identity; HKDF-SHA256 over the shared secret, salted with the hash of both hellos, gives one ChaCha20-Poly1305 key per direction and a 6-digit code. Frames carry a per-direction counter nonce. The receiver must accept each offer after seeing the sender's name, fingerprint, code and files. Files go to `lan-drop/` in the open project, never overwrite, and are kept only when their SHA-256 matches the offer. Receiving is off by default, is advertised over mDNS (`_makers-notebook._tcp`) only while on, and stops when the Transfers column closes. **Scope:** protects against passive eavesdroppers; an active attacker is detected only when the users compare the code (or fingerprints). No peer pinning.
7. **Bambu Lab printers are read-only.** Status comes from MQTT over TLS on port 8883 (user `bblp`, LAN access code), subscribing to `device/<serial>/report` after a `pushall` request; partial reports are merged. The printer's certificate is self-signed, so it is accepted on first connection and its SHA-256 pinned in `printers.json`; a different certificate later is refused with a clear message. The TLS signature is still verified against the presented certificate. Starting prints on a Bambu printer is not offered. No webcam snapshot unless a snapshot URL is set (X1 uses RTSP, P1/A1 a private stream). Filament use is not reported, so no spool deduction for Bambu.
8. **HTTP/2** is enabled in `reqwest` for downloads.

## Cut (not planned)

- **HTTP/3 (QUIC):** `reqwest`'s HTTP/3 support is still unstable-gated; no maker server needs it.
- **BitTorrent and LPD LAN swarming, CoAP, native IPFS node:** large surfaces with no current use case; `ipfs://` stays gateway-based (ADR 0009).
- **BLE proximity beacons and SSDP for Lan-Drop:** mDNS covers the same network; BLE would need per-OS radio permissions.
- **SFTP/SCP as endpoints:** the Remote lab (Phase 6) already has an SFTP browser and queue.
- **Segmented parallel downloads, Moonraker websockets:** unchanged from ADR 0009.

## Verification

Crate tests: FTP against a scripted server, WebDAV and S3 against mock HTTP servers (including MKCOL on 409 and signed headers), the SigV4 reference vector, TFTP client and server round trips (block-boundary files, refused escapes and overwrites), rsync local round trip, MQTT publish/subscribe and Bambu reports through an in-process broker, Lan-Drop send/accept/decline with matching codes. `tests/e2e/run.py` drives the Remote tab (rsync browse, get, upload; endpoints file is 0600), the TFTP server with a raw UDP client, MQTT against a Python broker, and Lan-Drop receive from the `landrop_send` example binary, checking that both sides show the same code. Not tried against real FTP/WebDAV/S3 servers, a real Bambu printer, or two machines on a real LAN.
