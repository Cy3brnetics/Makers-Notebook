# Assistant voice and avatar

The assistant gets a voice (speech out, push-to-talk in, and hands-free conversation) and a face: a glowing orb with an optional HUD frame. There is also a hidden second avatar for people who know where to look.

![Orb avatar: large panel size speaking, the six modes at chat-header size, and the 20px status chip](images/assistant-orb.png)

## Pieces

| Where | What |
|---|---|
| `crates/mn-voice` | Pure Rust, no Tauri dependency. TTS backends, text sanitising, WAV and envelope handling, phrase cache, download plans and verification, STT and push-to-talk capture. |
| `src/lib/assistant/avatar.ts` | Mode state machine, envelope-to-pulse mapping, motion policy, unlock detectors. Pure, unit tested. |
| `src/lib/assistant/voice.svelte.ts` | `assistantVoice`: the shared mode, last line, task and mic level, plus `say()`. |
| `src/lib/assistant/settings.svelte.ts` | `assistantSettings`: the preferences, stored in localStorage. |
| `src/lib/assistant/voiceapi.ts` | Typed `invoke` wrappers for the commands below. |
| `src/lib/components/assistant/AssistantAvatar.svelte` | The avatar. Draws the orb on a canvas, or shows the easter egg when that is selected. |
| `src/lib/components/assistant/SubwayAvatar.svelte` | The easter egg (SVG). |
| `src/lib/components/assistant/AssistantPanel.svelte` | The voice panel, self-contained. |

## Voice backends (`mn-voice`)

All backends implement `Tts { kind(), voices(), synth(text, voice, rate, pitch) -> WAV bytes }`.

- **espeak-ng** runs `espeak-ng --stdout --stdin -v <voice> -s <wpm> -p <pitch>` with the text on stdin, so text can never be parsed as an option. It ships with most distros and works on this machine.
- **Piper TTS** is the natural-sounding voice, an optional download. It runs `piper -q -m <voice.onnx> -f - --length_scale <1/rate>` with the text on stdin.
  - It is detected from its `--help` text, never from its name: the `piper` on many Linux desktops is the GTK gaming-mouse configurator. `is_piper_tts_help` requires `--model` plus a TTS flag and rejects GTK help.
  - Search order: `<app_data>/voice/piper/piper`, then `piper` and `piper-tts` on PATH.
- **No-op** returns 100 ms of silence, so the pipeline still runs with voice off.

All backends share the same limits: a fixed argv, no shell, a timeout that scales with text length (killed when it runs out), at most 4,000 characters, and a stdout cap. Voice ids must match `[A-Za-z0-9._+-]{1,64}` and must not start with `-`.

### Text sanitising

The sanitiser runs `sanitize()` on every utterance before it is spoken:

- **Characters:** control, zero-width and bidi characters are removed. Markdown markers are stripped (headings, bullets, quotes, emphasis, tables, rules).
- **Line breaks:** each line ending becomes a pause.
- **Code:** fenced code blocks are read as "code block omitted". Inline code over 40 characters is read as "code omitted".
- **Links:** a markdown link is read as its text, and a bare URL as "a link".
- **Paths:** `src/lib/foo.rs:42:7` is read as "foo.rs line 42", and other paths with a file extension by the file name only.
- **Units:** a number is expanded only when a unit is attached:

  | Written | Spoken |
  |---|---|
  | `3.3V` | 3.3 volts |
  | `1V` | 1 volt |
  | `3V3` | 3.3 volts |
  | `10kΩ`, `10k ohm` | 10 k ohm |
  | `20mA` | 20 milliamps |
  | `16MHz` | 16 megahertz |
  | `100 nF` | 100 nanofarads |
  | `25°C` | 25 degrees Celsius |
  | `250 ms` | 250 milliseconds |

  A bare `10k` stays as written. Single-letter units count only when attached to the number (`5 A grade` stays as written).
- **Length:** the result is capped at 600 characters, cut at a sentence boundary, with "And more." appended.
- **Code words:** short inline code is read as words: `ledPin` as "led Pin", `LED_PIN` as "LED PIN", `setup()` as "setup", `std::thread` as "std thread". File names keep their dot (`main.cpp`).
- **Operators and lines:** `==` "equals", `!=` "is not", `&&` "and", `||` "or", `<=` "at most", `>=` "at least"; `L42` "line 42"; `lines 40-45` "lines 40 to 45".
- **Spoken replies in a conversation:** `spoken_reply(text, 240)` keeps whole sentences up to 240 characters. When it cuts the answer, or the answer had code, it adds "The full answer is in the chat." A reply that is only code is read as "I put the code in the chat."

### Envelope and phrase cache

Every utterance carries its amplitude envelope: the RMS of each 20 ms frame, 0..1, rounded to three decimals. The avatar uses it to pulse in sync with playback. WAV headers from streaming writers are repaired before use: espeak-ng and pw-record write `0x7ffff000` or `0xffffffff` as the length.

The phrase cache stores `<app_data>/voice/cache/<sha256>.wav`. The key covers the backend, voice, rate, pitch and spoken text. It only stores lines of 200 characters or fewer (status lines). Eviction is least-recently-used by total size (32 MB by default), and file mtime records recency, so the cache survives restarts.

### Optional downloads (the plan is data; the shell runs it)

The crate never touches the network. `download::piper_plan(app_data, OS, ARCH)` returns:

| File | Size | Check |
|---|---|---|
| `piper_linux_x86_64.tar.gz` (rhasspy/piper 2023.11.14-2) | 26.5 MB | SHA-256 pinned (the release publishes none) |
| `en_US-lessac-medium.onnx` (HF rhasspy/piper-voices) | 63.2 MB | SHA-256 = HF LFS oid |
| `en_US-lessac-medium.onnx.json` | 4.9 kB | SHA-256 pinned |

The total is 89.7 MB, shown before the download starts.

- `piper_voice_plan_from_hf(app_data, folder, tree_json)` plans any other voice from the Hugging Face tree API. The model is checked against its LFS SHA-256 and the json against its git blob SHA-1.
- `cross_check_hf` compares the pinned plan with live metadata.
- `verify_file` checks size first, then streams the digest. `install` verifies, then moves the file or extracts the tarball (`unpack_in`, which refuses `..` and absolute paths). It deletes the download if the check fails.

For speech recognition, `whisper_plan(app_data, WhisperModel::TinyEnQ5 | TinyEn | BaseEnQ5 | BaseEn)` covers the ggml model, with SHA-256 values pinned from the HF LFS metadata. whisper.cpp ships no Linux CLI, so the app builds one: `whisper::run_build(app_data, work, log)` runs the `whisper_build_steps` argv (git clone at the pinned tag v1.7.6, cmake, install into `<app_data>/voice/whisper/`), skips the clone when it is already there, and refuses to install an empty or unrunnable binary. A distro `whisper-cli` on PATH also works.

### Push-to-talk (Finch principle)

The microphone only opens while the user presses and holds the talk button:

- `stt::Capture::start` takes a `PushToTalk` token by value. The token is not `Clone` and has no public constructor except `PushToTalk::pressed(press_id)`, which is called from the button's press handler. A token older than 2 s is refused.
- Recording runs `pw-record --format s16 --rate 16000 --channels 1 --media-role Communication <tmp.wav>`, falling back to `arecord ... -d <max>`.
- It stops on release (`stop()` sends SIGINT so the file is finalised, and the header is repaired), on drop, or when a watchdog hits the maximum duration (30 s by default, 60 s hard cap), whichever comes first.
- `level()` reads the RMS of the last 20 ms from the file tail for the listening ripples. It never touches the device.
- `WhisperCpp::transcribe` runs `whisper-cli -m <model> -f <wav> -l en -t <n> -nt -np` and drops `[BLANK_AUDIO]`-style markers.

## Tauri commands for the lead

> Wired in wave 2 (`src-tauri/src/voice.rs`); see docs/integration.md §10.

Add `mn-voice = { path = "../crates/mn-voice" }` to `src-tauri/Cargo.toml`. Keep one state value:

```rust
struct VoiceState {
    app_data: PathBuf,
    cache: mn_voice::PhraseCache,               // PhraseCache::new(download::cache_dir(&app_data), cache::DEFAULT_MAX_BYTES)
    ptt: Mutex<Option<mn_voice::stt::Capture>>,
}
```

Synthesis and capture block, so wrap each call in `spawn_blocking`.

| Command | Args (JS names) | Returns | Body |
|---|---|---|---|
| `voice_status` | none | `{ backends: BackendInfo[], stt: SttStatus, cache_bytes: number }` | `tts::detect_backends(&app_data)`, `stt::stt_status(&app_data)`, `cache.total_bytes()` |
| `voice_voices` | `backend: BackendKind \| null` | `VoiceInfo[]` | `tts::make_backend(&app_data, backend).voices()` |
| `voice_speak` | `text: string, backend: BackendKind \| null, voice: string \| null, rate: number, pitch: number` | `SpeakResult`, which is `serde_json::to_value(&u)` plus `"wav_b64": u.wav_base64()` | `let t = make_backend(&app_data, backend); let u = mn_voice::speak(&text, &*t, &SpeakOptions { voice, rate, pitch, ..Default::default() }, Some(&cache))?` |
| `voice_download_plan` | `kind: "piper" \| "whisper_tiny_en_q5" \| "whisper_base_en_q5"` | `DownloadPlan` | `download::piper_plan(&app_data, std::env::consts::OS, std::env::consts::ARCH)` or `download::whisper_plan(&app_data, WhisperModel::TinyEnQ5 / BaseEnQ5)` |
| `voice_download` | `kind` (as above) | `()` | For each `item`, stream `item.url` to `<app_data>/voice/.dl/<name>.part` (abort if it grows past `item.size`), emit `voice://download` `{ plan, name, done, total }`, then `download::install(&item, &part)?`. Optionally fetch `HF_VOICES_API/<folder>` first and call `cross_check_hf`. |
| `voice_cache_clear` | none | `()` | `cache.clear()` |
| `voice_ptt_start` | `pressId: number` | `()` | `*ptt = Some(Capture::start(PushToTalk::pressed(press_id), &tmp_wav, stt::DEFAULT_MAX_CAPTURE)?)` |
| `voice_ptt_level` | none | `number` | `ptt.as_ref().map_or(0.0, Capture::level)` |
| `voice_ptt_stop` | none | `{ transcript: string, duration_ms: number }` | `let wav = ptt.take()?.stop()?`; write it to a temp file; `WhisperCpp::detect(&app_data).transcribe(&path)`; delete the temp file. |
| `voice_ptt_cancel` | none | `()` | `ptt.take()` (dropping it stops the recorder); delete the temp file. |

Map `VoiceError` to its message with `.to_string()`. The CSP already allows `media-src 'self' blob:`, which playback needs.

## Voice input and conversation

Speech input is whisper.cpp (`whisper-cli` plus a ggml model) in `<app data>/voice/whisper/`.

- **Install from the voice panel:** open "Speech input". "Install speech recognition…" shows the tag, download size and any missing tools before it builds. Each model row shows its size first; Download checks the pinned SHA-256. After a download the model is timed once.
- **Model choice:** tiny, base and their compressed versions. The radio button writes `voice/whisper/selected` (otherwise the smallest installed model is used). "Time it" transcribes a fixed espeak-ng sentence and shows "N× real time".
- **Push-to-talk** works as before: hold the button or Space.
- **Conversation:** press `Ctrl+Alt+K` (or the Conversation button). The mic stays on until you press it again, say "goodbye", or stay quiet for 2 minutes (30 minutes at most). The ConversationBar at the bottom is the mic indicator; it shows Listening, Hearing you, Thinking or Speaking, the mic level, the last thing heard and who you are talking to. There is no wake word.
- **Turns:** an energy VAD ends your turn after 0.7 s of quiet. Clicks, coughs and steady hum are ignored.
- **Barge-in:** talk while Blade speaks and it stops (about 120–150 ms after you start, measured on generated audio). Without echo cancellation, Blade's voice from open speakers must stay below 2.5× the noise threshold; a headset is the safe choice.
- **Who you talk to:** Blade by default. "Hey Claude…", "ask the reviewer…", "tell Codex…" or "Blade…" switch by the @mention names; the target sticks until you name another. A name on its own just switches.
- **No-model commands:** "go to line 40", "open main.cpp", "open the circuit / plans / CAD", "next error", "previous error", "run the build", "run the checks", "stop", "read that again", "slower", "faster", "goodbye". These never need a model. "Louder" and "quieter" tell you to use the system volume.
- **Questions about the code** go to the chat with the open file, cursor line, selection and other open files (the normal smart context). Blade says the short form; the full answer is in the chat.
- **Voice edits:** "rename this to ledPin", "add a 220 ohm resistor" or "delete main.cpp" go through the normal chat, so the guard and constitution see them like typed turns. While a voice turn runs, every state-changing tool call asks first, even when its mode is Allow. Blade reads the one-line summary and applies it only after you say "yes" or click Approve. "No" or "stop" leaves it.
- **Transcript:** every turn is in the chat thread. Turns handled without a model are stored with a `(voice) ` prefix.

| Piece | What |
|---|---|
| `mn-voice/src/vad.rs` | Energy VAD with hangover, `split_turns`, band-limited `resample` |
| `mn-voice/src/conversation.rs` | `BargeIn`, the pure `Engine`, `ConversationToken`, `FileTail`, `ConvRecorder`, `Session` |
| `mn-voice/src/intents.rs` | Routing by name, the intent table, edit detection, number words, WER |
| `mn-voice/src/whisper.rs` | Models, selection, speed store, building `whisper-cli` |
| `src-tauri/src/voice_conv.rs` | Commands (docs/integration.md §30), `VoiceReviewer` |
| `src/lib/assistant/conversation.svelte.ts` | The turn controller (tested with fakes) |
| `src/lib/assistant/conversationdeps.svelte.ts` | Real wiring and the app's `conversation` |
| `src/lib/components/assistant/ConversationBar.svelte` | The bar |

## Mount points

- **Status bar chip (20px):** `<AssistantAvatar size="small" />`. It has no HUD and runs at 12 fps or less.
- **Chat header (64px):** `<AssistantAvatar size="medium" />`. It shows the brackets and a short mode caption.
- **Assistant panel or column:** `<AssistantPanel ontranscript={(t) => sendToAssistant(t)} />`. It includes the 240px avatar with HUD.

The panel needs no other props. The avatars follow `assistantVoice` unless `mode`, `task`, `level` or `kind` are passed.

Connecting the assistant core (`mn-assistant`):

```ts
import { assistantVoice } from "$lib/assistant/voice.svelte";
assistantVoice.dispatch({ type: "think" });                // a request is running
assistantVoice.task = "flash firmware";                    // shown in the large caption
await assistantVoice.say(reply, "replies");                // or "briefings" | "alerts"
assistantVoice.dispatch({ type: "done" });
assistantVoice.dispatch({ type: "stand_down" });           // Advise mode; "resume" to leave it
```

`say()` always records the line as `lastLine`. It speaks only if the line's kind is enabled and the voice is not muted. An alert always flares, even when muted. Without the engine (web build, or the commands not registered yet), it falls back to the browser's `speechSynthesis` with a synthetic envelope.

## Avatar modes

| Mode | Orb | Easter egg |
|---|---|---|
| idle | slow breathing glow (4.6 s period, 20 fps) | lights blink in a slow travelling pattern |
| listening | ripples that widen with mic level | quicker blink |
| thinking | counter-rotating segment arcs and orbiting particles | blinking much faster |
| speaking | core and rings pulse on the envelope (compressed with a square root, capped at +32%) | a wave of light along the stacks, brightness on the envelope |
| alert | a short amber flare with tick marks, about 1.4 s, then back to the previous mode | ceiling lights flicker, an amber wash |
| stood_down | dim, dashed lens ring, 8 fps | almost dark |

Modes cross-fade through eased per-mode weights.

- **Reduced motion:** under `prefers-reduced-motion`, or with the `reducedMotion` prop, the avatar draws one static frame and no CSS animations run.
- **Visibility:** drawing stops when the avatar is offscreen (IntersectionObserver) or the window is hidden. A single large idle orb measured about 1.5% main-thread time in headless Chromium with software raster.
- **Colours:** the glow is `--assistant-glow`, falling back to `--amber` (each design's `--accent-2`). The core is `--assistant-core` (warm white), the alert colour `--assistant-alert`, the backdrop `--assistant-bg`, and the HUD lines `--assistant-hud`. Colours are re-read when `data-design` changes. The backdrop stays dark in the light designs so the glow still reads.

## Settings (localStorage)

| Key | Values | Default |
|---|---|---|
| `mn.assistant.name` | display name, up to 64 characters | `Assistant` |
| `mn.assistant.muted` | `1` / `0` | `0` |
| `mn.assistant.backend` | `auto` / `piper` / `espeak_ng` / `noop` | `auto` (Piper if installed, else espeak-ng) |
| `mn.assistant.voice` | voice id, `""` for the default | `""` |
| `mn.assistant.rate` | 0.5–2 | `1` |
| `mn.assistant.pitch` | 0.5–1.5 (Piper ignores it) | `1` |
| `mn.assistant.speakOn` | JSON array of `briefings`, `alerts`, `replies` | `["briefings","alerts"]` |
| `mn.assistant.avatar` | `orb` / `subway` (`subway` only once unlocked) | `orb` |
| `mn.assistant.hud` | `1` / `0` | `1` |
| `mn.assistant.unlocked` | `1` once found | unset |
| `mn.assistant.greeted` | `1` after the one-time caption | unset |

Every read and write is wrapped in try/catch, and junk values fall back to their defaults.

## The easter egg

![Easter egg avatar: a dim subway car full of stacked consoles](images/assistant-easter-egg.png)

The egg is a dim subway car packed floor to ceiling with generic glossy black consoles (a plain curved-top box, no logos or names), with cables strung across the ceiling and along the floor, grab poles, and faint status lights blinking in a pattern. It is drawn in original SVG from a seeded generator, so it looks the same every time. The rendered markup is about 58 KB.

There are three ways to unlock it:

1. Type **`the machine`** or **`Relevant.`** as the assistant's name in the panel. Case and punctuation are ignored.
2. Focus the avatar (Tab) and type **↑ ↑ ↓ ↓ ← → ← → B A**.
3. Once unlocked, pick "The car" in the panel's avatar picker. Switching back to the orb works the same way.

On first display after unlocking, a small monospace caption, "Can you hear me?", fades in and out once.

## Status on the dev machine (2026-11-19)

- espeak-ng 1.52 works; the integration test synthesises "Build passed".
- The `piper` on PATH is the GTK mouse tool. It is correctly rejected.
- The Piper plan was downloaded once into a scratch directory. It verified, installed and spoke through `mn-voice`: run `MN_VOICE_DL_DIR=<dir with the three files> cargo test -p mn-voice piper_plan_installs` to repeat that check.
- `pw-record`, `arecord` and `parecord` are present.
- 2026-11-20: whisper.cpp v1.7.6 was built with the app's own build code and installed in `~/.local/share/dev.makersnotebook.app/voice/whisper/` with `ggml-tiny.en.bin` and `ggml-base.en.bin` (SHA-256 checked); base is selected. Measured on the CPU (8 threads) on a 6.8 s espeak-ng sentence: tiny 12.2× real time (0.56 s), base 6.9× (0.98 s).
- The offline round trip (`cargo test -p mn-voice stt_round_trip`) speaks with espeak-ng (en-gb) and transcribes with that whisper. It skips with a message when whisper is missing. espeak's robotic "build" and "error" are often misheard ("wheel", "arrow"), so the fixed sentences avoid them; en-us espeak's "forty" is heard as "4D".

## Voice bus, agent voices and more voices

### The bus

Everything that speaks goes through one queue (`src/lib/assistant/voicebus.svelte.ts`). The rules are pure and tested in `voicequeue.ts`:

- **Order:** alert, then normal, then low; first come, first served within each. Approvals and questions are alerts. An alert cuts off a normal or low line, and that line is spoken again right after the alert.
- **No overlap:** one line at a time.
- **No repeats:** the same agent saying the same thing while it is waiting or playing is collapsed into one line. Each event is also said only once (`agentspeech.ts`).
- **Silence:** the assistant's mute stops everything. Each agent can be switched off. Quiet hours (off by default, 22:00 to 07:00) silence everything, or everything except approvals and questions.
- **Length:** agent lines and replies are cut to the read-aloud length (300 characters by default) at a sentence. "First sentence only" applies to replies. Briefings may run to 600. Code blocks are dropped before speaking.
- **Barge-in:** `stopAll()` stops the current line and empties the queue.

Blade's lines play through `assistantVoice`, so the avatar still pulses and flares. Its alerts always flare and set the caption, even when muted, as before.

### Who sounds like what

| Key | Who | Default voice (espeak-ng) | Speed | Pitch |
|---|---|---|---|---|
| `blade` | Blade | the assistant's own voice settings | | |
| `builtin_tiny` | built-in model, 2.5B or less | `en-us+f4` | 1.15 | 1.3 |
| `builtin_small` | built-in model up to 9B, `@local`, `@small` | `en-us+f2` | 1.05 | 1.15 |
| `builtin_large` | larger local models, `@cluster` | `en-gb+m4` | 0.95 | 0.9 |
| `builtin_cloud` | cloud models | `en-gb+f3` | 1 | 1.05 |
| `claude_code` | Claude Code (column and agent runs) | `en-us+m3` | 1 | 0.8 |
| `antigravity` | Antigravity | `en-gb-x-rp+f5` | 1.05 | 1.2 |
| `codex` | Codex | `en-us+m7` | 1.1 | 0.95 |
| `run` | Runs (`mn-loop`) | `en-gb-scotland+m2` | 1 | 0.9 |
| `flow` | Flows | `en-029+f1` | 1 | 1.1 |
| `subagent` | sub-agents (`delegate`) | `en-us+m1` | 1.2 | 1.1 |

All of these can be changed in the assistant column, **Voices** tab: engine (same as Blade, espeak-ng, Piper, Kitten, best available, silent), voice, speed, pitch, on or off, with a Preview button per agent. Plan hand-offs are spoken in the voice of the agent doing the step ("Codex finished plan step 2.").

Lines are short: "Claude Code finished. All tests pass.", "Antigravity has a question.", "Flow Nightly needs approval.", "The run stopped. Sweep warnings.", "Codex is blocked by a usage limit."

### Settings (localStorage)

| Key | Holds |
|---|---|
| `mn.voice.agents` | JSON: per-agent edits only, e.g. `{"codex":{"voice":"en-gb","rate":1.4}}` |
| `mn.voice.bus` | JSON: `agentsSpeak`, `agentKinds` (finished, blocked, approval, question), `mutedAgents`, `quietHours {enabled, start, end, allowAlerts}`, `maxChars` (60–1200), `readMode` (`whole` / `summary`), `maxQueue` (1–32), `ducking` |

Junk values fall back to the defaults. Voice ids must pass the same check as the backends.

**Ducking:** while a line plays, the app's own playing `<audio>` and `<video>` drop to 25% and come back after. WebKitGTK cannot lower other apps (music players), so that is not done.

### Piper voice catalogue

`mn_voice::catalog` reads the repo's `voices.json` (about 250 kB, fetched at most once a day). On 2026-11-20 it listed **182 voices in 57 languages** (one entry was skipped by the id and folder checks). Each voice shows its language, country, quality and size (model plus config, 20.6 MB to 136.7 MB).

Preview on a voice that is not installed fetches only that voice folder's tree listing, plans it with `piper_voice_plan_from_hf` (model checked by its LFS SHA-256, config by its git blob id) and refuses the plan if its size differs from the catalogue. The size is shown first, and the download starts only on the click. After the install, the voice says a test line. Installed voices can be removed. Piper itself still comes from the existing "Get a natural voice" download.

### Other local engines (measured 2026-11-20)

The machine has a 24-thread CPU and no CUDA. The runtime was the sherpa-onnx v2.0.1 offline TTS program (prebuilt shared build: 28 MB including onnxruntime, Apache-2.0). It runs as a separate process with a fixed argv, like Piper, so the Rust workspace gets no ONNX dependency. The `ort` crate was ruled out: it downloads onnxruntime at build time and still needs a phonemiser.

Real-time factor (synthesis time ÷ audio length; under 1 is faster than speech) for a 9 s English line:

| Engine | Threads | RTF |
|---|---|---|
| Kokoro-82M int8 (multi-lang v1.0, 132 MB) | 1 | 1.22 |
| | 4 | 0.87 |
| | 8 | 0.89 |
| | 16 | 1.00 |
| Kokoro, a short line ("Build passed.") | 4 | 0.96 |
| Kitten nano int8 (v0.8, 31 MB) | 4 | 0.22 (0.46 including start-up, through `mn-voice`) |
| espeak-ng | 1 | about 0.01 |

- **Kokoro: not adopted.** It is barely faster than speech at its best, and slower with one thread or under load. The program does not stream, so a 9 s line waits about 8 s before the first sound. The download is 160 MB in all. Kokoro v0.19 does not run on sherpa-onnx 2.x (no lexicon).
- **Kitten TTS: adopted as an optional engine** (`mn_voice::sherpa`, `BackendKind::Kitten`). It has 8 English voices (`kitten-0` … `kitten-7`). The download plan is 65.2 MB: sherpa-onnx 28.0 MB, the Kitten nano model 31.2 MB and the US English lexicon 6.0 MB, each SHA-256 pinned. It installs into `<app data>/voice/sherpa/` and `<app data>/voice/kitten/`.
  - The text goes as the last argument (the program has no stdin mode) and always starts with a space, so it can never be read as an option.
  - Output goes to a temporary WAV file that is deleted afterwards. The usual time and size limits apply.
  - Kitten v0.8 needs `--kitten-lexicon` on sherpa-onnx 2.x. Without it, synthesis fails.

### Cloud voices

`mn_voice::cloud` is the slot for a cloud voice, and it is off. `gate()` refuses when it is off, refuses anything that looks like code (fences, source-like lines, file paths), passes each line through the privacy firewall (`mn_privacy::scan_text`; any finding refuses), and quotes the cost (`$0.0002 for 13 characters` at $15 per million characters). The backend stub never synthesises and nothing calls out.

### Checks

- `cargo test -p mn-voice voices_tests` runs the catalogue parsing and plan checks, the Kitten argv and voice-id contract, the bz2 install (bad hash refused and deleted), and the cloud gate.
- `MN_VOICE_NET=1 cargo test -p mn-voice live_catalogue` fetches the live catalogue, then downloads, verifies and installs the two smallest voices into a temp dir (about 41 MB).
- `MN_KITTEN_DL_DIR=<dir with the two .tar.bz2 files and lexicon-us-en.txt> cargo test -p mn-voice kitten_plan_installs` installs Kitten into a temp dir through the plan and speaks a line.
- `npx vitest run src/lib/assistant/voicebus.test.ts src/lib/assistant/agentspeech.test.ts src/lib/assistant/voicesapi.test.ts` covers ordering, alert preemption, no overlap, repeats, quiet hours, mute, ducking, a fake agent per kind, the voice identities and the panel API.
