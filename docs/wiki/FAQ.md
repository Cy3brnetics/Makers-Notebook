# FAQ

**Is it released?**
Not yet. It's an early alpha you build from source. See [Getting started](Getting-Started.md).

**Does it need an account or the internet?**
No. Everything works offline. The server, sync, cloud AI, distributor prices and Wokwi are optional, and each uses only credentials you provide.

**Will it change my files behind my back?**
No. Views write the file you're looking at when you edit it. AI edits go to a sandbox for review, and sync never overwrites a file with unsaved edits. Deleted files go to `.maker/trash/`.

**Can I keep using Git, VS Code, my slicer…?**
Yes. A project is just a folder of ordinary files. Git also works side by side with the app's own version control column.

**Which operating systems?**
Development and testing are on Linux (Wayland, niri). The code is cross-platform Tauri, and the `.deb`, `.rpm` and AppImage packages are built. Windows and macOS builds and the Android app haven't been produced yet. The browser version runs in any modern browser, with USB access in Chromium-based ones.

**Why does a lab tool say it was "tested against a stand-in"?**
Because no device of that kind was attached during development. The tool speaks the documented protocol and passes against a simulator, but your model may differ. Please report what you find.

**Can the AI turn on my power supply?**
Not unattended, ever. Even when you're there, it needs your approval and a safety profile with limits. See [Safety](Safety.md).

**Is the encryption audited?**
No. It uses standard, well-reviewed primitives (ChaCha20-Poly1305, AES-GCM, Argon2id, LUKS2) and states what each feature protects against. There has been no external review.

**Why is `sl` refused on my machine?**
On many Linux systems `sl` is the steam-locomotive joke, not Sapling. Install Sapling and point `MN_SAPLING` at it.

**Where do settings live?**
Shared project settings are in `.maker/config.json`. This computer's settings are in `.maker/config.local.json`. Per-user data (inventory, printers, endpoints, keys, history) is in the app data directory, and secrets are in the OS keychain.
