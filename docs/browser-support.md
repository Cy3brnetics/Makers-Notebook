# Browser version: what works where

The browser version is the same interface as the desktop app, built with `npm run build:web`. It runs in one of two modes:

- **Server mode:** opened from your own Maker's Notebook server (`docker/`). Projects live on the server. Sign-in uses a password, a passkey or OIDC single sign-on. Roles are Admin, Maker and Guest.
- **Browser storage:** opened from any static host, or offline. Projects live in the browser's private file system (OPFS) and are searched with SQLite WASM. Nothing leaves the device. Clearing site data deletes these projects.

It installs as an app (web app manifest), and a service worker caches the whole client so it starts offline. The service worker also adds the COOP/COEP headers, so the page is cross-origin isolated (`SharedArrayBuffer` available) even on hosts that don't send them.

## Hardware access

| Feature | Chrome / Edge (desktop) | Chrome (Android) | Firefox | Safari (macOS, iOS, iPadOS) |
| :--- | :--- | :--- | :--- | :--- |
| Web Serial (any USB-serial chip) | yes | Chrome 138+ (unverified here) | no (Nightly behind a flag) | no |
| WebUSB CDC-ACM driver (boards with native USB) | yes | yes | no | no |
| WebHID CP2110 bridge | yes | no | no | no |
| Ports on the server (serial proxy) | yes | yes | yes | yes |

- **Browser support** follows the roadmap's research (§2.5 R6) and vendor documentation. The suite tests the drivers in Chromium against mock devices (`tests/web/run.mjs`). **No real USB device was attached in testing.**
- **Without these APIs** the "+ device" button explains the alternatives: ports on the server, or the desktop app.
- **The WebUSB driver speaks USB CDC-ACM only.** This covers RP2040, ESP32-S2/S3/C3 native USB, SAMD, Arduino Leonardo and R4, and STM32 virtual COM ports. It does not cover CH340, CP210x or FTDI chips, which need Web Serial or the server.
- **Serial proxy roles:** Makers can monitor a server port. Sending, DTR/RTS and board reset need the Admin role.

## Not in the browser version

These need the desktop app, because they run native tools or keep secrets on the device:

- Build and upload
- Terminal and SSH
- AI chat and ghost text
- Encrypted notes and vaults
- Local file history
- Version control
- CAD export
- Lab instruments other than serial
- Bluetooth meters (WebBluetooth is not built)
- The cleanup workbench

The kanban board, mind map and task list need the server. With browser storage only, the editor, Markdown preview, file tree, search and serial monitor work. The editor saves UTF-8 only. Files in other encodings must be saved from the desktop app.

The browser version does not keep an offline copy of server projects. Offline, it works only on projects in browser storage.
