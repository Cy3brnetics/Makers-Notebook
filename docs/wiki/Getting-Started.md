# Getting started

## Install

There are no released builds yet. Build from source, or use the packages built locally with `npx tauri build`.

**From source (Linux):**

1. Install Rust, Node.js 22 and the [Tauri system packages](https://tauri.app/start/prerequisites/) (WebKitGTK 4.1 and friends).
2. Install and run:
   ```sh
   npm install
   npm run tauri dev
   ```

**Packages:** `npx tauri build` writes a `.deb`, an `.rpm` and an AppImage to `target/release/bundle/`. On Arch or CachyOS, run `makepkg` in `packaging/arch/` after the release build.

**Optional helpers.** The app works without any of these and tells you when a tool needs one:

| Tool | Used for |
| :--- | :--- |
| `arduino-cli`, PlatformIO, CMake, Cargo | building and uploading firmware |
| `clangd` | C/C++ diagnostics and completion |
| `git` (built in), `jj`, `fossil`, `hg` | version control engines |
| `sigrok-cli`, `probe-rs`, `rtl_433`, Hamlib (`rigctld`) | lab tools |
| QEMU with KVM | the key VM for encrypted vaults |
| udisks2 + cryptsetup | encrypted workspaces |

## Your first project

The welcome screen offers recent projects, new projects from a template (Notebook, Arduino sketch, OpenSCAD part, Arduino + enclosure), encrypted workspaces and the Project Vault.

![Welcome screen](../images/welcome.png)

- **Open folder…** opens any folder as a project. It doesn't need to be made for Maker's Notebook.
- **New project** creates the folder with a README, a `notes/plan.md` board, a `.maker/config.json` and, optionally, a Git repository.

## Finding your way around

- **Top bar:** the project name (click to switch), the nine **desktops** (one project each), the build target and serial port, **Verify/Upload**, and search.
- **File tree** (left): click to open, right-click for the file menu, `F2` renames, `Del` sends to the project trash.
- **Column strip** (middle): every view opens as a column. Scroll sideways, drag tabs to reorder, double-click a tab to maximize.
- **Dock** (bottom): the serial monitor, terminals and scratch notes. `Ctrl+K M` minimizes it.
- **Status bar:** branch and changes, sync, lock state, serial and AI status.

Most commands sit behind the **`Ctrl+K` leader**: press `Ctrl+K`, then a letter. For example, `Ctrl+K P` searches, `Ctrl+K T` lists all tasks, `Ctrl+K G` opens version control and `Ctrl+K S` opens settings. The full list is in [keyboard shortcuts](../keymap.md).

Next: [Projects and the workspace](Projects-and-Workspace.md).
