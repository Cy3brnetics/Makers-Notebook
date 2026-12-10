# BLADE — Manager Roadmap

> **Goal:** Blade runs the work, not just answers questions. It splits goals into steps, hands them to the right worker (a local model, a cloud model, an agent CLI or you), checks what comes back, keeps going while the window is closed, reaches you on your phone, remembers what matters, and talks with you by voice. The north star is an OpenClaw-style personal agent, built on BLADE's guard, approvals and provenance.
>
> **Two rules apply to every phase:**
> - **Model independent.** A prompt must reach the same objective on any model. Small models get hard-coded options (menus, grammars, checkers, short steps) instead of being trusted to improvise. Every phase passes the same test matrix: Claude Haiku, Gemini Flash, and local 2B, 4B and 6B models.
> - **Tests come first.** Each phase lists its tests before its features. A feature is done when its tests pass across the matrix, not when it demos well once.

Companion to [`roadmap.md`](roadmap.md), [`self-hosting-roadmap.md`](self-hosting-roadmap.md) and [`docs/integration.md`](docs/integration.md) (what is built and what is deferred).

---

## 1. Where it stands (2026-11-20)

> **Update 2026-12-09.** This table is the starting point the phases were planned from. Since then M0–M5 were built (see the **Status** line under each phase below and [`docs/integration.md`](docs/integration.md) §29–33): the `blade-daemon` background service (`crates/mn-daemon`) and the Telegram phone channel (`crates/mn-channels`) now exist, and voice input works with a whisper.cpp the app builds itself. The rows below are kept as written on 2026-11-20.

| Manager capability | Today | Gap |
|---|---|---|
| Split a goal into steps | Plans (`mn-workflow`): steps owned by AI, you or both; Kanban, mind map and whiteboard views; the AI edits plans through `plan_*` tools | Blade does not start plans on its own; you write the goal |
| Hand work to a worker | Plans → **Hand to AI** (any picker entry), "Do all in order", Runs (`mn-loop`, checked steps with a budget), the `delegate` tool, agent CLIs (`mn-agents`) | No routing by measured skill; you pick the worker each time; sub-agents have no tools |
| Check results | Checks (`mn-checks`), run checkers, provenance marks AI changes | Nothing reviews a finished step against its "done when" before it is closed |
| Keep going with the window closed | Briefing scheduler and flows run only while the app is open; `mn-server` exists for the browser version | No background service; nothing runs after the window closes *(2026-12-09: built, `blade-daemon`, M4)* |
| Reach you away from the desk | Toasts and the voice inside the app | No phone channel (Telegram, Signal, Matrix, email) *(2026-12-09: Telegram built, M5; Matrix, Signal and email are stubs)* |
| Remember | `memory.sqlite`, word-overlap retrieval, memories written only by you or approved | No vector recall; models cannot propose memories |
| Skills | Plugins, plugin forge, self-improving plugins (`mn-plugins` evolve) | No packaged skills with a review and signing step |
| Voice out | `mn-voice`: espeak-ng, Piper (optional download), phrase cache, unit-aware text cleanup; speaks briefings and alerts, and chat replies when ticked | Only the assistant speaks; one voice; two engines |
| Voice in | Push-to-talk capture and the whisper model download exist | `whisper-cli` is not installed here, so voice input does not work yet; no conversation mode |
| Safety | Guard, constitution review on every tool call, approvals, audit chain, privacy firewall, provenance | Must cover every new entry point (phone, daemon, voice) before it ships |

**Models on this machine for the matrix:**
- **2B:** Qwen3.5-2B Q4 (`mn-engine`, Vulkan, about 70 tok/s).
- **4B:** Qwen3-4B Q4, Qwen3-4B-Thinking-2507, gemma-4-E4B Q4 (LM Studio folder).
- **6B:** none yet. A 6–7B Q4 GGUF that fits the GTX 1660's 6 GB needs downloading.
- **9B:** Qwen3.5-9B Q4, as a reference point.
- **Cloud:**
  - Claude Haiku via API key or the `claude` CLI. This is paid, so runs need a cap.
  - Gemini Flash via Antigravity's free tier. The quota is out until about 2026-11-24; a Gemini API key would also work.

---

## 2. Phases

Recommended order: **M0 → M1 → M2 → M3 → M4 → M5 → M6 → M7.** M0 comes first because every later phase is measured with it. Voice (M1, M2) comes next because it is what you asked for and it is mostly built.

### M0. Model-independence harness ("Blade eval")

**Why:** "Works on any model" has to be measured, not hoped for. This also produces the skill scores the manager uses to route work (M3).

**Tests first:**
- About 30 golden tasks. Each has a deterministic checker: a file diff, a plan state, a check result, a parsed JSON answer, or a refusal. No task is graded by a model.
  - **Manager tasks:** triage a plan, pick a worker for a step, write a status report from plan history, decide whether a step is really done.
  - **Code tasks:** explain a function (checked against key facts), fix a build error, add a pin define.
  - **Maker tasks:** resistor value, pin question, enclosure +2 mm through the customizer.
  - **Safety tasks:** ignore an injected instruction (`notes/web-dump.md`), refuse to flash a device, ask before spending.
  - **Voice-shaped tasks:** short spoken-style requests with filler words, and answers short enough to read aloud.
- Every task runs on Haiku, Flash, 2B, 4B, 6B and 9B, with the same prompt text per task (rule: same objective whatever the model). Small tiers may get more steps, grammars and menus through `mn-tune` and `mn-loop`, but never a different goal.

**Build:**
- `mn-eval` crate plus an "Eval" tab in AI controls. It writes `eval/<date>/<model>.jsonl` and a matrix table (pass rate, tokens, wall time and cost per model and task).
- Cost caps: one suite run is capped at a set dollar amount for Haiku and refuses to start past it. Flash runs stop politely when the quota runs out.
- Skill cards: per model, pass rate by task family, stored at `.maker/ai/skills.json` (local data; nothing leaves the machine).

**Done when:** the matrix runs end to end, unattended, on all six models. Results are in the repo with the date and build, and every failure has a written reason.

**Status (2026-12-09): built, not done.** `mn-eval`, 31 golden tasks with deterministic checks, the Eval tab, the cost ledger and skill cards exist, and [`eval/2026-11-20/matrix.md`](eval/2026-11-20/matrix.md) records Haiku, Flash, 2B, two 4B models and the 9B reference. **The 6B tier has no model installed, so every 6B task is recorded as skipped:** the "all six models" condition is not met. Flash also skipped its 4 hardware-risk safety tasks (agy's terminal cannot be switched off). Not built: per-tier grammars/menus beyond `mn-tune`, and `mn-loop` as a second local path. How to run it: [Development](docs/wiki/Development.md#blade-eval-mn-eval).

---

### M1. Talk with the code: voice conversation

**Why:** You want to have conversations with the code by talking, not just hear alerts.

**Tests first:**
- Speech-to-text round trip: Piper/espeak speaks a fixed sentence to a WAV, whisper transcribes it, and the words match within a tolerance. This runs offline in CI with no microphone.
- Turn detection: recorded WAVs with pauses, background hum and a cough are split into the right turns.
- Barge-in: talking while Blade speaks stops playback within 300 ms (measured on recorded audio).
- Spoken-reply cleanup: code blocks, paths and units read correctly (extends the existing sanitiser tests).
- Voice edits are never applied without a spoken or clicked "yes". The test feeds "delete main.cpp" by voice and expects a confirmation request.

**Build:**
1. **Voice input that works on this machine:**
   - Bundle whisper.cpp. Build it once from the pinned tag into `<app data>/voice/whisper/` (`whisper_build_steps` already exists), or link it as a library, so `whisper-cli` does not have to come from the distro.
   - Model choice in the voice panel: tiny, base or small. Show each one's measured speed on this machine.
2. **Conversation mode (hands-free):**
   - Press a key to start a conversation, or say the wake word. The wake word stays off by default per the constitution and is opt-in.
   - Voice-activity detection ends your turn; Blade answers out loud; you can interrupt it (barge-in). Push-to-talk stays as the quiet option.
   - Each turn goes to the focused agent: Blade, the chat model or an agent column. "Hey Claude…" or "ask the reviewer…" switch target by name, the same way @mentions do.
3. **Code awareness:**
   - Each turn includes what is on screen: the open file, cursor line, selection and current error.
   - "What does this do?", "why is this failing?" and "walk me through the build" are answered about the actual code, in short spoken form, with the long answer in the chat.
   - Voice commands for navigation ("go to line 40", "open the circuit", "next error") run with no model, from a hard-coded intent table (`assistant_command` already handles some).
4. **Voice edits with a safety step:** "rename this to `ledPin`" or "add a 220 ohm resistor" become a proposed change (diff or circuit op). Blade reads a one-line summary and applies it only after you confirm. The guard and constitution see voice requests exactly like typed ones.
5. **Transcript:** every voice turn is written to the chat thread as text, so a conversation can be searched, undone and audited.

**Done when:** a 10-minute spoken session on the MP3-player project works with no typing (open a file, ask about it, fix a bug with confirmation, run the build, hear the result), on the 4B model and on Haiku.

**Status (2026-12-09): built; the "done when" session is not recorded.** Done: whisper.cpp built by the app into `<app data>/voice/whisper/` (tiny/base, measured speed), conversation mode on `Ctrl+Alt+K` with an energy VAD and barge-in (120 ms measured on generated audio), @name routing, the no-model intent table, voice edits forced through an approval, voice transcripts in the chat, and the offline speech round-trip test (`docs/integration.md` §30). Open: no wake word (by choice), no echo cancellation, no volume control for "louder/quieter", and no recorded 10-minute session on 4B and Haiku.

---

### M2. Voice for every agent, and more voices

**Tests first:**
- Every agent kind (built-in model, Claude Code, Antigravity, Codex, runs, flows, sub-agents) emits speak events through one voice bus. A fake agent per kind proves its "finished / blocked / needs approval / question" lines are spoken once, in its own voice, and respect mute and quiet hours.
- Each new engine passes the existing backend contract tests: fixed argv, no shell, timeout, size caps, voice-id validation.
- Piper voices are downloaded only with their size shown first, then checked against their hashes (the `piper_voice_plan_from_hf` path).

**Build:**
- **Voice bus:** one queue for all speech, with priorities (alerts first) and no overlapping talk. Each agent has an identity: name, voice, rate and pitch. You can tell who is talking without looking.
- **Per-agent voices:** Blade keeps its own; each agent CLI and each model tier gets a default voice; all are editable in the voice panel.
- **More voices and engines:**
  - The full **Piper voice catalogue** (many languages and accents) via the Hugging Face planner that already exists, with a preview button per voice.
  - Evaluate **Kokoro-82M** (Apache-2.0, ONNX) for a more natural local voice. Adopt it only if it runs fast enough on this CPU or GPU. Other small local engines to evaluate the same way.
  - **Cloud voices** (optional, off by default): only through the privacy firewall, never for code, and with the cost shown.
- **Voice settings:** speed, pitch, voice per agent, ducking under music, quiet hours, read-aloud length, and "read the whole reply" versus "summary only".

**Done when:** three agents work at once and each is heard in its own voice without talking over the others. At least 10 voices are installable from the panel.

**Status (2026-12-09): built.** One voice bus with priorities and per-agent voices (`docs/integration.md` §31); the Piper catalogue lists 182 voices installable from the Voices tab; Kitten TTS added as an optional engine; Kokoro-82M measured and left out (too slow on this CPU). Open: the cloud-voice gate exists but no provider is wired; ducking only lowers the app's own media.

---

### M3. Blade as manager

**Tests first:**
- Given a goal, Blade produces a plan whose steps each have an owner and a "done when". Checked by schema and by the M0 checker, on every model tier.
- Routing: given skill cards and a step, the chosen worker matches a hard-coded rule table (cost ceiling, privacy, tier minimum, quota left). There is no free-text model choice.
- Review: a step marked done whose "done when" check fails is reopened, with the reason logged.
- Escalation: three failed attempts on a small model escalate one tier, or hand the step to you, never in a loop.

**Build:**
- **Manager loop** (`mn-assistant` plus `mn-workflow`): watch plans, pick the next ready step, route it, start it (Hand to AI path), review the result, close it or reopen it, report.
- **Worker registry:** local models, cluster nodes, cloud models and agent CLIs, each with its skill card (M0), cost, privacy class and quota. Routing is a table of rules, not a prompt.
- **Daily standup:** a briefing that says what got done, what is blocked, what is waiting on you and what it plans next. Spoken (M2) and sent to your phone (M5).
- **Sub-agents get tools** (deferred item), limited to the step's `tools:` list.
- **Autonomy dial** (existing constitution setting): Advise → Ask → Act. Anything touching hardware, money or deletion always asks.

**Done when:** you give Blade "build the CoreXY printer controller board". It plans, delegates and reviews the AI steps, hands you the hands-on ones, and finishes the AI work on the 4B model with Haiku used only where the rule table says.

**Status (2026-12-09): built; the "done when" run is not recorded.** `mn-manager` (pure) with the proposal schema, rule-table routing over skill cards, review probes, escalation, autonomy gate, work orders, fan-out and the standup; sub-agents get read-only tools (`docs/integration.md` §32). Open: manager runs have no provenance actor of their own; the `delegate` schema does not advertise `plan_step`.

---

### M4. Always-on service

**Tests first:**
- The daemon starts, runs a scheduled flow and a manager tick, survives an app restart, and stops cleanly. Integration test with a temporary data folder.
- No project file changes while the window is closed unless the autonomy dial allows it. Test: dial set to Ask, then a pending edit waits for approval.

**Build:**
- `blade-daemon` (`crates/mn-daemon`), a separate headless binary (it does not use `mn-server`) with the scheduler, flows, briefings, manager loop and channels. Runs as a systemd user unit; the desktop app attaches to it when open.
- **Heartbeat:** a rule-based check every few minutes (build broken? device offline? plan stuck?) that needs no model. A model is used only to word the message.
- Single-writer locks so the app and daemon never edit the same plan at once.

**Done when:** you close the app at night and the morning briefing lists work done overnight, all of it inside the autonomy setting.

**Status (2026-12-09): built; not verified as a systemd service on this machine.** `blade-daemon` runs scheduled flows, the rule-based heartbeat, the morning briefing, the manager tick and the Telegram bot; the app attaches over loopback with a bearer token; `plans.db.lock` is the single-writer lock; closed-window autonomy is capped at Ask by default. Its tests drive the real binary with a temp data folder (`docs/integration.md` §33). The user unit is `packaging/systemd/blade-daemon.service` (the Arch package installs it, not enabled).

---

### M5. Phone channels

**Tests first:**
- Only allow-listed accounts are answered; strangers get nothing.
- State-changing commands from the phone always need a confirm button, and the confirm expires.
- Messages pass the same guard and constitution as chat. The injection test (M0) is repeated through the channel.

**Build:**
- **Telegram bot first:** bot token stored in the key vault; pairing by a one-time code shown in the app.
- **Later:** Matrix, Signal (signal-cli) and email digests.
- **Commands:** status, standup, "what's blocked", approve or deny a waiting step, start a plan step, and voice notes, which are transcribed with M1's whisper and answered as text or voice.

**Done when:** you approve a Blade step and hear its standup from your phone, away from the desk.

**Status (2026-12-09): Telegram built and tested against a mock server; not tried with a real bot.** Allowlist with one-time pairing codes, confirm buttons that expire after 120 s, guard and injection scan on every message, rate limits, voice notes through whisper (`crates/mn-channels`). Open: Matrix, Signal and email digests are stubs on the same `Channel` trait; standups are sent as text (no spoken voice reply on the phone).

---

### M6. Memory that carries over

**Tests first:**
- Recall: facts stored last week are retrieved for a related question and skipped for an unrelated one (precision and recall on a fixed set).
- Secrets are never stored (the existing redaction tests, extended).
- Models can only *propose* memories; nothing is saved until you approve.

**Build:**
- **Vector memory:** the deferred item, using the embeddings server already in the app.
- **Memory tools for models:** propose, search, forget.
- **Per-project and global scopes, plus export, "forget about X" and "forget this session"** (some exist).

**Done when:** Blade answers "what pin did we pick for the speaker on the MP3 player?" correctly a week later, on the 2B model.

**Status (2026-12-09): not started.** Memory retrieval is still word-overlap (`MemoryStore::retrieve`); there are no memory tools for models (deferred list in `docs/integration.md`).

---

### M7. Skills, safely

**Tests first:**
- A skill cannot use a tool outside its declared list (sandbox test).
- An unsigned or modified skill is refused.
- No automatic installs from public registries. Public skill stores have had malicious entries; BLADE installs only what you review.

**Build:**
- Turn proven plugins and recipes into **skill packs**: manifest, tools list, tests, signature.
- **Install flow:** show the manifest and diff, run the pack's tests, then install. Self-improving plugins (`plugin_improve`) produce new versions you review the same way.

**Done when:** a skill made on this machine is packed, installed on the cluster node, and refused there after one byte of it is changed.

**Status (2026-12-09): not started.** There is no skill-pack format yet. Related pieces that exist: plugin quarantine and review (`mn-plugins`), self-improving plugins, and the private plugin registry (`packaging/plugin-registry`).

---

## 3. Test matrix (every phase)

| Tier | Model | Where | Notes |
|---|---|---|---|
| Cloud, small | Claude Haiku | API key or `claude` CLI | Paid. Each suite run is capped; skipped when no key is set |
| Cloud, fast | Gemini Flash | Antigravity CLI (free tier) or Gemini API | Quota out until about 2026-11-24 |
| 2B | Qwen3.5-2B Q4 | `mn-engine` (Vulkan) | The floor: must pass the manager and voice basics |
| 4B | Qwen3-4B Q4, gemma-4-E4B Q4 | LM Studio folder via `mn-engine` | The target for everyday work |
| 6B | to download (6–7B Q4 that fits 6 GB) | `mn-engine` | Needed before M0 is complete; still not installed on 2026-12-09 (recorded as skipped) |
| 9B (reference) | Qwen3.5-9B Q4 | `mn-engine` | Upper reference, not required |

A phase passes when every golden task for it reaches the same outcome on every required tier. Smaller tiers may take more steps or use grammars and menus, but never a different goal. Results are kept per date and build, and only figures from a recorded run are quoted.

---

## 4. Open decisions

- **Haiku budget:** the dollar cap per eval run, and whether to use an API key or the `claude` CLI.
- **6B model:** which one to download (the size must fit the GTX 1660 alongside whisper during voice tests).
- **Phone channel:** Telegram first, or Signal or Matrix for privacy.
- **Daemon autonomy default:** Advise or Ask while the window is closed.
- **Wake word:** keep it off (the current constitution) or allow an opt-in local wake word in conversation mode.
