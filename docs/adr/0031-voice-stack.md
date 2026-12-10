# ADR 0031: Voice stack

- **Status:** Accepted (2026-12-09). Records decisions already made in `crates/mn-voice`, `src-tauri/src/{voice_conv,voice_bus}.rs` and `src/lib/assistant/`.
- **Goal:** let people talk with BLADE and the code (roadmap M1) and hear every agent in its own voice (M2), locally and without new ways to change the project unseen.
- **Details:** [docs/assistant-voice-avatar.md](../assistant-voice-avatar.md), [docs/integration.md](../integration.md) §10, §30–31.

## Decisions

### 1. Local engines, each optional, behind one backend contract
- **Out:** espeak-ng is the default (no download). Piper (with its 182-voice catalogue) and Kitten TTS (sherpa-onnx, 8 voices) are optional downloads, each shown with its size first and SHA-256 checked.
- **Kokoro-82M was measured and left out:** real-time factor 0.87 at best on the build machine's CPU.
- Every backend runs from a fixed argv, no shell, with a timeout, size caps and voice-id validation.
- **Cloud voices** are behind a gate that is off by default, refuses code and anything the privacy scan flags, and quotes the cost. No provider is wired.

### 2. Speech input is whisper.cpp built by the app
- whisper.cpp has no Linux CLI release, so the app builds `whisper-cli` from a pinned tag into `<app data>/voice/whisper/` and refuses an empty or unrunnable binary. A distro `whisper-cli` also works. Models (tiny/base, plain or q5) are pinned by hash; their measured speed is shown.

### 3. Conversation without a wake word
- Conversation starts from a key (`Ctrl+Alt+K`), a button or a menu entry; the press creates a non-cloneable token that expires after 2 s, like push-to-talk. There is **no wake word**: the constitution keeps the microphone off unless the person acts.
- An energy VAD cuts turns; barge-in stops the bus when the person talks over BLADE (120 ms measured on generated audio).

### 4. No model where a table will do
- A hard-coded intent table handles navigation and control ("go to line", "next error", "run the build", "yes/no", "goodbye"); @names route a turn to an agent. Only the rest reaches a chat model.

### 5. Voice edits always ask
- During a voice turn every state-changing tool call is forced to an approval, even when a grant or an Allow mode would skip it. The approval is read aloud and answered by voice or click. Voice turns are written to the chat transcript.

### 6. One voice bus
- All speech goes through one queue with priorities (alert > normal > low), one line at a time, de-duplication, mute, per-agent mute and quiet hours. Each agent kind has its own default espeak voice, editable per agent.

## Consequences

- Everything works offline after the downloads; nothing in the voice path calls a cloud service.
- No echo cancellation: barge-in on open speakers relies on a raised threshold.

## Not done

- A wake word (by choice), volume control for "louder/quieter", ducking of other applications' audio, any cloud voice provider.
