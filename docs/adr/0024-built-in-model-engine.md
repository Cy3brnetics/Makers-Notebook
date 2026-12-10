# ADR 0024: Built-in model engine (`mn-engine`)

- **Status:** Accepted (2026-11-18).
- **Goal:** local models run without LM Studio, Ollama or any other install. The app owns:
  - its engine (llama.cpp's `llama-server`);
  - its own copy of the models;
  - the launch settings, which follow Unsloth's llama.cpp setup.
- **The result is one standalone unit:** the `mn-engine` crate is used by the app, and the same crate also ships as a CLI that works headless.

## Decisions

### 1. The runtime is llama.cpp's `llama-server`, run out of process
- **Why out of process:**
  - A GPU out-of-memory or a ggml abort kills the server, not the app.
  - Unsloth Studio and LM Studio work the same way.
  - The OpenAI-compatible API it serves is what `mn-ai` already speaks (`ProviderKind::OpenaiCompat`).
- **Pinned build:** `LLAMA_CPP_TAG = "b12503"` (a `const` in `runtime.rs`). Updating it is a one-line change plus a test run.
- **Where the binary comes from**, first match wins:
  1. **An explicit path:** the `server_path` setting, or the `MN_ENGINE_SERVER` environment variable.
  2. **A sidecar:** `llama-server` (`llama-server.exe` on Windows) in the same folder as the running executable. This is for packaged builds.
  3. **The installed copy:** `<engine dir>/runtime/<tag>-<backend>/llama-server`.

### 2. Two ways to install the runtime
Both write into `<engine dir>/runtime/<tag>-<backend>/` and stream log lines to a callback.

- **Download a prebuilt release (the default).**
  - **Source:** `https://github.com/ggml-org/llama.cpp/releases/download/<tag>/<asset>`.
  - **Assets for `b12503`:**

    | Platform and backend | Asset |
    |---|---|
    | Linux x64, Vulkan | `llama-b12503-bin-ubuntu-vulkan-x64.tar.gz` |
    | Linux x64, CPU | `llama-b12503-bin-ubuntu-x64.tar.gz` |
    | Linux arm64 | `llama-b12503-bin-ubuntu-arm64.tar.gz` |
    | macOS arm64 | `llama-b12503-bin-macos-arm64.tar.gz` |
    | Windows x64, Vulkan | `llama-b12503-bin-win-vulkan-x64.zip` |
    | Windows x64, CPU | `llama-b12503-bin-win-cpu-x64.zip` |

  - **Checksum:** verify the SHA-256 against the `digest` field (`sha256:<hex>`) for that asset in `https://api.github.com/repos/ggml-org/llama.cpp/releases/tags/<tag>`. Known values for the two Linux x64 assets go in a table in code:
    - Vulkan: `f39d2bc07eee32e438f08ee3fe2ef3d282e61674196e0dc2871160e2fadc5434`
    - CPU: `0d585f8a78ffdfdc4f6303a089aaa1379c15323b33483b6548c85c774a376a9d`

    A mismatch deletes the download and fails.
  - **Unpacking:** the archives contain `llama-server` plus shared libraries (`libllama*.so`, `libggml*.so`, possibly in a sub-folder).
    - Flatten everything into the runtime folder.
    - Set `LD_LIBRARY_PATH` (Linux) or `DYLD_LIBRARY_PATH` (macOS) to that folder when spawning.
    - Reject archive entries with absolute paths or `..`.
- **Build from source (Unsloth's recipe).**
  - **Get the source:** `git clone --depth 1 --branch <tag> https://github.com/ggml-org/llama.cpp <engine dir>/src/<tag>`, or reuse an existing checkout.
  - **Configure:** `cmake -S <src> -B <src>/build -DBUILD_SHARED_LIBS=OFF -DLLAMA_CURL=OFF -DGGML_NATIVE=ON <backend flag>`
  - **Build:** `cmake --build <src>/build --config Release -j <threads> --target llama-server`
  - **Install:** copy `build/bin/llama-server` into the runtime folder.
  - **Backend flag,** first match:
    - `-DGGML_CUDA=ON` if `nvcc` is on `PATH` (or `/opt/cuda/bin/nvcc`, `/usr/local/cuda/bin/nvcc`);
    - otherwise `-DGGML_VULKAN=ON` if `glslc` is on `PATH` and a Vulkan header (`/usr/include/vulkan/vulkan.h`) exists;
    - `-DGGML_METAL=ON` on macOS;
    - otherwise CPU (no flag).
  - **Missing tools:** if `git`, `cmake` or a C++ compiler is missing, fail with a message naming the missing tool.
- **Backend for downloads:** pick Vulkan when a Vulkan loader is present (`libvulkan.so.1` in `/usr/lib`, `/usr/lib64`, `/usr/lib/x86_64-linux-gnu`) and a GPU was detected. Otherwise pick CPU.
- **CUDA prebuilt is not offered.** Its runtime is a separate 600 MB download, and Vulkan is close in speed on consumer NVIDIA cards.

### 3. The app's own model store
- **Layout:** files live in `<engine dir>/models/<owner>/<repo>/<file>.gguf`. `<engine dir>/models/index.json` lists one entry per model:
  - `id`: `<repo-short>:<quant>`, for example `Qwen3.5-4B:UD-Q4_K_XL`;
  - `path` (relative to `models/`);
  - `bytes`;
  - `sha256` (if known);
  - `source`: `"hf"` or `"import"`;
  - `repo`, `file`;
  - `mmproj` (optional relative path);
  - `added_ms`.
- **Downloads from Hugging Face:**
  - **URL:** `https://huggingface.co/<owner>/<repo>/resolve/main/<file>`.
  - **Resume:** write to `<file>.part` and resume with an HTTP `Range` header. Report progress (bytes done and total) to a callback, and support cancellation with an `Arc<AtomicBool>`.
  - **Verify:** compare against the LFS SHA-256 from `https://huggingface.co/api/models/<owner>/<repo>/tree/main` (field `lfs.oid` for the file). Then rename into place and add it to the index.
- **Import instead of re-download.** Scan for `*.gguf` files, skipping `mmproj-*` and files under 50 MB. Places to scan:
  - LM Studio: `~/.lmstudio/models` (layout `<publisher>/<repo>/<file>`);
  - the Hugging Face hub cache: `$HF_HUB_CACHE`, else `$HF_HOME/hub`, else `~/.cache/huggingface/hub`. Files are under `models--<owner>--<repo>/snapshots/*/`;
  - the llama.cpp cache: `$LLAMA_CACHE`, else `~/.cache/llama.cpp`.
- **Importing copies the file with `std::fs::copy`.** On Linux that uses `copy_file_range`, which reflinks on btrfs and XFS, so the copy costs no space there. The app's copy is independent: deleting the LM Studio original does not affect it.
  - **Vision projector:** if an `mmproj-*.gguf` sits next to the model, it is copied too and recorded in `mmproj`.
- **Delete** removes the file(s) and the index entry.

### 4. Catalog: Unsloth GGUFs with Unsloth's settings
- **Where it lives:** `crates/mn-engine/src/catalog.json`, embedded with `include_str!`. It is a short list of models that run on ordinary hardware.
- **Fields per entry:**
  - `id`, `name`, `repo`, `file`, `bytes`, `sha256` (full hex if known, else empty);
  - `mmproj`: an optional file in the same repo;
  - `params_b`: billions of parameters;
  - `moe`: bool;
  - `ctx`: the default context to request;
  - `tags`: chosen from `small`, `coder`, `tools`, `vision`, `thinking`;
  - `sampling`: `temp`, `top_p`, `top_k`, `min_p`, `presence_penalty`, `repeat_penalty`;
  - `notes`.
- **Entries** (sizes are bytes from the Hugging Face API, 2026-11-18):

| id | repo | file | bytes | sampling (temp, top_p, top_k, min_p, presence) |
|---|---|---|---|---|
| `Qwen3.5-2B:UD-Q4_K_XL` | `unsloth/Qwen3.5-2B-GGUF` | `Qwen3.5-2B-UD-Q4_K_XL.gguf` | 1339752704 | 0.7, 0.8, 20, 0.0, 1.5 |
| `Qwen3.5-4B:UD-Q4_K_XL` | `unsloth/Qwen3.5-4B-GGUF` | `Qwen3.5-4B-UD-Q4_K_XL.gguf` | 2912109728 | 0.7, 0.8, 20, 0.0, 1.5 |
| `Qwen3-4B-Instruct-2507:UD-Q4_K_XL` | `unsloth/Qwen3-4B-Instruct-2507-GGUF` | `Qwen3-4B-Instruct-2507-UD-Q4_K_XL.gguf` | 2546340960 | 0.7, 0.8, 20, 0.0, 0.0 |
| `gemma-4-E4B-it:UD-Q4_K_XL` | `unsloth/gemma-4-E4B-it-GGUF` | `gemma-4-E4B-it-UD-Q4_K_XL.gguf` | 5126306944 | 1.0, 0.95, 64, 0.0, 0.0 |
| `Qwen3.5-9B:UD-Q4_K_XL` | `unsloth/Qwen3.5-9B-GGUF` | `Qwen3.5-9B-UD-Q4_K_XL.gguf` | 5966095584 | 0.7, 0.8, 20, 0.0, 1.5 |
| `gpt-oss-20b:UD-Q4_K_XL` | `unsloth/gpt-oss-20b-GGUF` | `gpt-oss-20b-UD-Q4_K_XL.gguf` | 11872347328 | 1.0, 1.0, 0, 0.0, 0.0 |
| `Qwen3-Coder-30B-A3B:UD-Q4_K_XL` | `unsloth/Qwen3-Coder-30B-A3B-Instruct-GGUF` | `Qwen3-Coder-30B-A3B-Instruct-UD-Q4_K_XL.gguf` | 17665334432 | 0.7, 0.8, 20, 0.0, 0.0 (repeat 1.05) |
| `Qwen3.6-27B:UD-Q4_K_XL` | `unsloth/Qwen3.6-27B-GGUF` | `Qwen3.6-27B-UD-Q4_K_XL.gguf` | 17612564704 | 1.0, 0.95, 20, 0.0, 1.5 |
| `Qwen3.6-35B-A3B:UD-Q4_K_XL` | `unsloth/Qwen3.6-35B-A3B-GGUF` | `Qwen3.6-35B-A3B-UD-Q4_K_XL.gguf` | 22360456160 | 1.0, 0.95, 20, 0.0, 1.5 |

- **Flags:**
  - MoE: `gpt-oss-20b`, `Qwen3-Coder-30B-A3B`, `Qwen3.6-35B-A3B`.
  - Vision, with `mmproj-F16.gguf` in the same repo: the Qwen3.5, Qwen3.6 and gemma-4 repos.
- **Defaults when a model is not in the catalog** (for example an import): 0.7, 0.8, 20, 0.0.
- **Where sampling settings come from**, in increasing priority:
  1. the defaults above;
  2. the catalog entry;
  3. the model's own GGUF metadata keys `general.sampling.temp`, `general.sampling.top_p`, `general.sampling.top_k` and `general.sampling.min_p`, if present;
  4. user overrides saved in the engine settings.

### 5. Hardware fit
- **The GGUF metadata reader** (`gguf.rs`) parses only the header and key-value section. It never reads tensor data. Formats: GGUF v2 and v3, little-endian.
- **What it extracts:**
  - `general.architecture`, `general.name`;
  - `<arch>.block_count`, `<arch>.context_length`, `<arch>.embedding_length`;
  - `<arch>.attention.head_count`, `<arch>.attention.head_count_kv`;
  - `<arch>.expert_count` (0 or missing means dense);
  - `tokenizer.chat_template` (present or not);
  - any `general.sampling.*` keys.
- **The hardware probe** (`hw.rs`):
  - **GPUs:**
    - NVIDIA through `nvidia-smi --query-gpu=name,memory.total,memory.free --format=csv,noheader,nounits` (MiB);
    - AMD through `/sys/class/drm/card*/device/mem_info_vram_total` and `mem_info_vram_used`;
    - Apple Silicon: unified memory, so VRAM equals RAM.
  - **RAM:** `MemTotal` and `MemAvailable` from `/proc/meminfo`.
  - **CPU:** logical threads, plus physical cores from `/proc/cpuinfo` (distinct `physical id` and `core id` pairs).
  - **Vulkan loader:** present or not.
- **Fit verdict per model** (`fit.rs`):
  - **Need** = file bytes + KV estimate + 0.5 GiB overhead.
  - **KV estimate** = `2 * block_count * ctx * (embedding_length / head_count * head_count_kv) * 2 bytes`, using `ctx = min(catalog ctx, 16384)`. If metadata is missing, use 10 % of the file size.
  - **Verdicts:**
    - **`gpu`**: need ≤ free VRAM minus 512 MiB.
    - **`split`**: need ≤ free VRAM + available RAM. Layers are shared, or for MoE models the experts stay on the CPU.
    - **`cpu`**: no usable GPU, and need ≤ available RAM.
    - **`too_big`**: none of the above.
- **llama.cpp sizes the actual offload itself.** `--fit on` is the default in `b12503`: it chooses `-ngl` and the context to fit device memory.
  - **MoE models with verdict `split`:** the engine adds `--n-cpu-moe <block_count>`. This is Unsloth's "experts on CPU" setup (the older form is `-ot ".ffn_.*_exps.=CPU"`).

### 6. Running the server
`server.rs` builds the argument list (a pure function, unit-tested) and supervises the child.

- **The command line:**
  ```
  llama-server -m <model> [--mmproj <mmproj>] --host 127.0.0.1 --port <port>
    --alias <model id> --jinja --flash-attn auto --ctx-size <ctx>
    --temp <t> --top-p <p> --top-k <k> --min-p <m> [--presence-penalty <x>] [--repeat-penalty <r>]
    --threads <physical cores> [--n-cpu-moe <n>] --api-key-file <engine dir>/run/api-key --no-webui
  ```
- **Context:** `<ctx>` is the user's setting, else `min(catalog ctx, 16384)`, else 8192.
- **Port:** `<port>` is the saved port (default `39281`). If that port is taken, use the next free one and save it.
- **API key:** random per start (32 bytes, hex), written with mode 0600 to `<engine dir>/run/api-key`. The server only listens on loopback and still needs the key.
- **Environment:** start from `mn_pty::env::scrubbed_env()` if that function is available to the crate. Otherwise clear the variables matching `CLAUDE*`, `ANTHROPIC*` and `AI_AGENT*`. Add the library-path variable from §2.
- **Logs:** stdout and stderr go to `<engine dir>/run/server.log`, truncated at each start. The last 200 lines are kept in memory for the UI.
- **Health:**
  - Poll `GET /health` every 500 ms. 503 means loading; 200 means ready.
  - Startup times out after 180 s. On timeout, kill the child and fail with the last 30 log lines.
  - If the process dies early, fail with the same lines.
- **Stop:** SIGTERM, wait up to 5 s, then kill. The app stops the engine when it exits. Only one model runs at a time; starting another stops the current one.
- **Status:** `Stopped | Starting{model} | Running{model, port, base_url} | Failed{message}`. `base_url = http://127.0.0.1:<port>/v1`.

### 7. The engine is an AI provider like any other
- **The provider:** when the engine is running, the app ensures an `openai_compat` provider with id `engine` exists in the AI pool, with `base_url` = the engine's `base_url`.
- **Its credential** is `engine-session`, with `api_key_ref = "engine:session"`.
  - `creds::Resolver` resolves `engine:session` by reading `<engine dir>/run/api-key`. That is a file in the app data dir, so the key never enters the vault, and the vault does not have to be unlocked for local models.
- **Models:** the running model's alias is registered, so the built-in chat can select `engine/<model id>`, and `ai_models_refresh` picks it up.
- **Stopping the engine** leaves the provider in place. Requests then fail with "connection refused", like any stopped local server.

### 8. Settings
`<engine dir>/settings.json` holds:
- `port`, `server_path`, `ctx`, `threads`;
- `auto_start_model`: start this model when the app opens; off by default;
- `sampling_overrides`: `{model id → partial sampling}`;
- `runtime`: `"auto" | "vulkan" | "cpu" | "cuda"`.

### 9. Standalone CLI
- **The binary** is `mn-engine` (`crates/mn-engine/src/main.rs`). It uses the same engine directory as the app: `<data dir>/dev.makersnotebook.app/engine`, where the data dir is `dirs::data_dir()` (it honours `XDG_DATA_HOME`). `--engine-dir` overrides it.
- **Commands:**

  | Command | What it does |
  |---|---|
  | `mn-engine hw` | Hardware probe as text; `--json` for JSON. |
  | `mn-engine catalog` | The catalog with a fit verdict for each model. |
  | `mn-engine list` | Installed models. |
  | `mn-engine pull <catalog id \| owner/repo:file>` | Download with a progress line. |
  | `mn-engine import [--dry-run]` | Copy models found in LM Studio and the Hugging Face and llama.cpp caches. |
  | `mn-engine rm <model id>` | Delete a model. |
  | `mn-engine runtime status \| download \| build` | Inspect or install the runtime. |
  | `mn-engine serve <model id> [--port N] [--ctx N]` | Run in the foreground; print the base URL and the key file path; Ctrl+C stops. |
  | `mn-engine args <model id>` | Print the `llama-server` command line that `serve` would use, without running it. |

### 10. App integration
- **Backend:** `src-tauri/src/engine.rs` holds an `EngineManager` in Tauri state.
- **Commands:** `engine_status`, `engine_hardware`, `engine_catalog` (with fit verdicts and an installed flag), `engine_models`, `engine_pull`, `engine_pull_cancel`, `engine_import_scan`, `engine_import`, `engine_delete`, `engine_runtime_status`, `engine_runtime_install` (method `"download" | "build"`), `engine_start`, `engine_stop`, `engine_log`, `engine_settings_get`, `engine_settings_set`.
- **Events:** long operations emit `engine:progress` (`{op, id, done, total, line}`) and `engine:status`.
- **Column:** "Models" (`EngineColumn.svelte`), opened by the action `engine.open` with shortcut `Ctrl+K ;`. It also appears in the Launcher (group AI, label "Models", short "Models") and in the right-click menu next to AI chat. Sections, top to bottom:
  1. **Hardware:** one line, for example "GTX 1660 · 6 GB VRAM (3.8 free) · 31 GB RAM · 12 cores · Vulkan".
  2. **Runtime:** state, tag and backend, with Download and Build buttons and the live log while installing.
  3. **Running:** the model, its base URL, Stop, the last log lines, and "Use in AI chat" (opens AI chat with `engine/<id>` selected).
  4. **Installed models:** Start, Delete, size, source and fit badge.
  5. **Import:** what the scan found, with an Import button per file.
  6. **Catalog:** fit badges and Download with progress and Cancel.
- **Styling:** design tokens only (see `src/app.css` and `src/designs.css`). No literal colours.
- **On exit:** the app stops the engine.

## Consequences
- **No GPU toolkit needed.** The default path downloads a 37 MB Vulkan build. "Build" reproduces Unsloth's from-source setup for users who want CUDA or native CPU flags.
- **Models live in app data, not in the project.** They are large and shared between projects. The project itself records nothing about local models.
- **The engine adds no new Rust dependencies.** It uses `ureq`, `sha2`, `tar`, `flate2`, `zip`, `serde`, `serde_json`, `dirs` and `libc`, all already in the lockfile.

## Not in this slice
- **Fine-tuning** (Unsloth's training side).
- **Speculative decoding.**
- **Running several models at once.**
- **Shipping `llama-server` inside Tauri bundles.** That needs `bundle.externalBin`, the same open item as the MCP bridge.

## Addendum: Model libraries on other drives

Models can live in any folder on any drive (internal NVMe, a USB or Thunderbolt SSD, a NAS mount) and run from there, without copying them into app data. Code: `crates/mn-engine/src/{library,drive,bench,runplan}.rs`.

- **Libraries.** `<engine dir>/libraries.json` (versioned; an unversioned array is migrated, a newer version is refused rather than overwritten) lists the libraries: id, name, path, kind (`internal` / `external` / `network`), read-only, added/last-seen times, the filesystem UUID and label, the library's path inside that filesystem, drive type, removable flag, "default for new downloads" and the last benchmark. The built-in store (`<engine dir>/models` with `models/index.json`) is always the `default` library, so the agent, the gate and the cluster copy keep working on it unchanged.
- **Drive detection.** `/proc/self/mountinfo` (mount point, btrfs subvolume root, filesystem type, `ro`) plus `lsblk -J -b -o NAME,PATH,UUID,LABEL,MOUNTPOINTS,ROTA,TRAN,RM,HOTPLUG,MODEL,FSTYPE,TYPE` (older columns as a fallback). Transport and rotational flags are inherited from the parent disk, so LUKS and LVM volumes are classified by their disk. Classes: NVMe, SSD, HDD, USB, network (NFS, SMB, sshfs, ...: always "slow"), RAM. Free space comes from `statvfs`.
- **Offline drives.** A library whose filesystem UUID is not mounted is *offline*. Its models stay listed as "on drive X — not connected" and are never dropped from the index. When the same UUID is mounted again, under any mount path, the library is found by its in-filesystem path and its stored path is updated. If a folder still exists at the old path but holds a different filesystem (for example an empty mount point), the library still counts as offline, so nothing is ever written to the wrong disk.
- **In-place index.** Scanning reads LM Studio, Hugging Face and plain `publisher/model/*.gguf` layouts, split GGUFs (the first shard is indexed and the rest are kept as extra files), sibling `mmproj-*` projectors, and Ollama `manifests/` → `blobs/sha256-*`. It writes `<engine dir>/library-index.json`, keyed by library id and relative path, with size, mtime, a partial hash (SHA-256 of the size plus the first and last 1 MiB) and the GGUF facts (architecture, layers, experts). Unchanged files are not hashed again. Scans never write into the library.
- **Copy and move** (`transfer_model`). Before starting, it checks that both libraries are connected, refuses read-only destinations (and moves out of read-only sources), refuses to move the model that is running, and checks free space with a 64 MiB margin. Each file (model, shards, projector) goes through `<dest>.mnpart`. An interrupted copy resumes: the source prefix is hashed and the copy continues. The written file is then read back and its SHA-256 compared with the source's (and with the recorded hash, if there is one) before the atomic rename. A move inside one filesystem is a plain `rename`. A projector shared with another model is copied, not moved. "Pin to fast drive" copies the model to the fastest writable library, ranked by benchmark or, without one, by drive class. "Archive" moves it to the slowest external or network library.
- **Serving from any library.** `StartRequest { model_id, library, port, ctx, overrides, timeout }`. If no library is given, the built-in store copy wins, then the fastest connected copy. `start_with_timeout`/`start` delegate to it, so the agent and the gate get library-aware resolution for free.
- **Run plan** (`runplan::choose_plan`, pure). Residency is decided from model + KV + overhead against free VRAM (minus 512 MiB) and free RAM (minus 1 GiB):
  - fits in VRAM → `mmap` (the runtime default, so no flag), or `no-mmap` on HDD and network drives (one sequential read beats page faults);
  - fits in VRAM + RAM → as above, plus `mmap+mlock` when the RAM part is at most half of free RAM *and* `RLIMIT_MEMLOCK` allows it;
  - larger than both → *stream from the drive* with mmap, with a warning on HDD and network drives.

  GPU layers are left to the runtime's `--fit` when the build has it (b12503 does), and computed otherwise. For MoE models, the experts of the first N layers stay off the GPU, sized from the VRAM overflow (`--n-cpu-moe N`; all experts → `--cpu-moe`; older builds → an `-ot blk\.(0|…)\.ffn_(up|down|gate)_exps\.=CPU` pattern). User overrides (`settings.json` → `run_overrides[model]`, or passed per start) win, with a warning when they cannot work. Estimates: load time = bytes read ÷ sequential MB/s. When streaming, tok/s = random-read MB/s ÷ (active bytes per token × the share of the file not resident), where the active share for MoE is 0.1 + 0.9 × used ÷ total experts. Benchmark numbers are used when present, typical numbers for the drive class otherwise.
- **Only flags the runtime has.** `llama-server --help` is run once per binary (keyed by path, size and mtime, cached in `run/server-help.json`, 5 s timeout) and parsed into a flag set plus the `--load-mode` values. Every plan flag has ordered spellings, and a choice this runtime cannot express is reported as skipped instead of being passed. The b12503 build has no `--mmap`, `--no-mmap` or `--mlock`; it has `--load-mode {auto,none,mmap,mlock,mmap+mlock,dio}`, `-ngl/--n-gpu-layers`, `--fit`, `--n-cpu-moe`, `--cpu-moe` and `-ot`. The captured help is the test fixture `crates/mn-engine/fixtures/llama-server-help-b12503.txt`.
- **Drive benchmark** (`bench.rs`). It reads the library's largest model file with `O_DIRECT` (or buffered after `posix_fadvise(DONTNEED)`): sequential 4 MiB blocks (≤ 1 GiB / 6 s), random 256 KiB blocks (≤ 256 MiB / 3 s) and random 4 KiB reads (1 s). It never writes. The optional write test writes, fsyncs and reads back one incompressible temp file of at most 256 MiB in the library folder, then always deletes it. It is refused for read-only libraries.
- **Unplugged while running.** If `llama-server` dies with SIGBUS (the mapped file vanished), logs an I/O error, or the model file can no longer be read at both ends, the status becomes "model drive disconnected: <path> … Reconnect the drive and start the model again." The Models column polls the status every 3 s while a model runs.
- **UI.** Section 4 of the Models column becomes "Libraries & models". It covers: adding a folder with the dialog plugin's picker (optionally read-only); drive badges, free space, connected/offline state, read-only, benchmark (with an optional write test), "Use for downloads" and Forget (files are untouched); per-model library and drive badges, "Copy or move to…", "Pin to fast drive" with progress and Cancel; and a "Run options" panel with the explanation, the chosen flags (checked against `--help`), overrides, "Save for this model" and "Start with these". Catalog downloads have a "Save to" library picker, which defaults to the library marked for downloads.
- **Measured** on the development box (GTX 1660 Vulkan, 31 GB RAM, Kingston A1000 NVMe; runtime b12503-vulkan):
  - Benchmark, `/home` (LUKS on NVMe), reading Qwen3.5-2B: 1104 MB/s sequential, 387 MB/s random 256 KiB, 7.3 k IOPS at 4 KiB.
  - Benchmark, `/mnt/ssd/cache` (plain NVMe, btrfs, write test with read-back): 1364 MB/s sequential read, 659 MB/s random, 9.8 k IOPS, 782 MB/s write.
  - Qwen3.5-2B UD-Q4_K_XL (1.34 GB, fits in VRAM), served from a read-only external library with a cold page cache: `--load-mode mmap` ready in 2.56 s (twice), first token 0.10–0.13 s, 68–80 tok/s; `--load-mode none` ready in 2.56 s and 4.15 s, first token 0.12–0.15 s, 69–78 tok/s.
  - For a model that fits in VRAM, the drive only affects load time, and mmap is at least as fast.
- **Not in this slice:** the cluster "copy to node" still reads only the built-in store; deleting files in non-default libraries is left to the user; there is no Windows or macOS drive classification (paths are "Drive" with typical speeds); Thunderbolt NVMe enclosures show as NVMe and are only flagged removable when the kernel sets `RM`.
