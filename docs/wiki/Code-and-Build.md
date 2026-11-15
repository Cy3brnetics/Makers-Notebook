# Code and build

![Arduino sketch](../images/code.png)

## Editor

CodeMirror 6 with syntax highlighting, search and replace, folding and multiple cursors. It saves in the file's original encoding and line endings. C and C++ get **clangd**: diagnostics, completion, hover and go-to-definition. clangd runs one process per project and needs a `compile_commands.json`, which Settings can generate for Arduino sketches.

## Building and uploading

Choose a toolchain per project in **Settings → Build**:

| Toolchain | Verify | Upload |
| :--- | :--- | :--- |
| `arduino-cli` | `compile` with the project's FQBN | `upload` to the selected port |
| `platformio` | `pio run` | `pio run -t upload` |
| `cmake` | configure + build | custom command |
| `cargo` | `cargo build` | custom command |
| custom script | your command | your command |
| `none` | (no build buttons, for notes or CAD-only projects) | |

- **Verify** (`Ctrl+K V`) and **Upload** (`Ctrl+K U`) are in the top bar. Errors appear in the Build column with clickable file:line locations.
- **Serial hand-off:** the serial monitor releases the port for the upload and reconnects afterwards.
- **Boards and libraries** (`Ctrl+K K`) manage `arduino-cli` cores and libraries.
- **Binary inspector:** after a build, it shows the ELF/HEX sections, Flash and RAM use, the largest symbols and a disassembly (when `objdump` is installed).

*Tested on a real Uno-compatible board:* compile, upload, the serial monitor and the hand-off.

## Serial monitor and plotter

The **Serial** tab in the dock:
- connects to any port at standard baud rates, with **auto-baud** detection;
- has DTR/RTS control and a board reset;
- can timestamp lines and log a **CSV**.

Lines like `error:12.5,turn:7.4` (Arduino Serial Plotter format) are **plotted live**. The plotter also feeds the [TinyML studio](Lab-Tools.md#tinyml-studio).

## Terminal

`Ctrl+K J` opens a shell in the dock (a real PTY). Remote shells are in [Files, transfers and remote](Files-Transfers-Remote.md).
