# Sync, server and browser

All of this is optional. The desktop app is complete without it.

## The self-hosted server

`mn-server` is a single small binary, shipped as a `scratch` Docker image for amd64 and arm64 (a Raspberry Pi works). It:

1. serves the **browser version** of the app;
2. is the **sync hub** for desktop apps;
3. streams **serial ports** on its machine (say, a printer's controller) to browsers.

```sh
docker buildx build -f docker/Dockerfile -t makers-notebook-server .
docker run -p 8080:8080 -v mn-data:/data -e MN_PUBLIC_URL=http://pi.local:8080 makers-notebook-server
```

On first start the log prints a **setup code**; enter it in the browser to create the admin account.

**Sign-in and roles:**

| Role | Can do |
| :--- | :--- |
| Admin | Everything, including users and writing to serial ports |
| Maker | Edit files, sync, monitor serial ports |
| Guest | Read only |

**Sign-in options:**
- **Passwords** (Argon2id, locked out after five failures).
- **Passkeys.**
- **Single sign-on (OIDC):** set `MN_OIDC_ISSUER`, `MN_OIDC_CLIENT_ID` and `MN_OIDC_CLIENT_SECRET`.
- **Device tokens:** desktop sync uses a per-device token, created in the account panel and shown once.

**The server speaks plain HTTP.** Beyond localhost, put HTTPS in front of it with a reverse proxy, Tailscale or WireGuard. Details: [docker/README.md](../../docker/README.md).

## Desktop sync

**Settings → Sync** connects a project to a project on your server.

- **Saves come first:** they're always local, and sync runs in the background (every 30 s and shortly after you save).
- **Edits on both sides:** edits to different parts of a text file are **merged**. Overlapping edits keep **both**: the server's version keeps the name, and yours is saved beside it as `name (conflict <device> <date>).md`.
- **Edits beat deletes,** and remote deletions go to the project trash.
- **Unsaved edits are safe:** a file open with unsaved edits is never overwritten; it merges after you save.
- **What never syncs:** device settings, secrets, caches and the trash.
- **Git projects** sync through Git. Only folders that Git ignores, and that you list in `sync.include`, sync this way. That way a file is never owned by two systems.

The status bar shows the sync state; conflicts are listed in Settings. Background: [ADR 0017](../adr/0017-sync-model.md).

## The browser version

![Browser version](../images/browser.png)

`npm run build:web` builds the same interface for browsers. It runs in one of two modes:

- **From your server:** projects live on the server. Desktop-only tools say so instead of failing.
- **Stand-alone** (any static host, or offline): projects live in the browser's private storage (OPFS) and are searched with SQLite.

It installs as an app and starts offline. USB serial works in Chrome and Edge (Web Serial, plus drivers for native-USB boards and the CP2110 bridge). Other browsers use the server's ports. See [browser support](../browser-support.md).

## Android

An Android app is planned but **not built**: the build machine had no Android SDK. Meanwhile the browser version installs on Android Chrome.
