# ADR 0030: Background daemon and phone channels

- **Status:** Accepted (2026-12-09). Records decisions already made in `crates/mn-daemon`, `crates/mn-channels` and `src-tauri/src/{daemon,channels}.rs`.
- **Goal:** keep BLADE's scheduled work going while the window is closed (roadmap M4) and reach the person away from the desk (M5), without opening a new way around the guard, the constitution or approvals.
- **Details:** [docs/integration.md](../integration.md) §33.

## Decisions

### 1. A separate headless binary, not the server
- `blade-daemon` (bin of `mn-daemon`) runs scheduled flows, the heartbeat, the morning briefing, the manager tick and the Telegram bot. It does not depend on `mn-server`: the server is the multi-user browser host (ADR 0018), the daemon is a single-user agent host.
- It uses the desktop app's data folder (`dev.makersnotebook.app`, or `BLADE_DATA`) and one daemon per folder (`daemon.lock`).
- It runs as a **systemd user unit** (`packaging/systemd/blade-daemon.service`), never as root. Nothing enables it automatically; the Arch package only installs the unit.

### 2. The app attaches over loopback with a fresh token
- The daemon listens on `127.0.0.1:<random port>` and writes `daemon.json` and a 32-byte `token` (0600, new at each start). Requests need the bearer token and a loopback peer.
- The app polls for it, attaches with the open project, pings every 30 s, and forwards check results and observations. Without a daemon the app runs the bot in-process.

### 3. Autonomy while closed is capped
- The assistant's dial applies, capped at `closed_autonomy` (default Assist, shown as "Ask"). Every project edit from a flow or the manager is a proposal reviewed by the constitution; below Delegate it becomes a waiting item and no file changes.

### 4. The heartbeat needs no model
- Failed checks, offline cluster nodes, missing devices (looked up, never opened), stuck plan steps and waiting items are found by rules. A model may only word the message.

### 5. One writer for plans
- `flock` on `<project>/.maker/plans.db.lock`, held by the daemon for every plan or file write and by the app for all plan access. Writers wait 5 s, then get "the plans are busy".

### 6. Telegram first, behind the same guard
- Telegram first because it has a bot API with buttons and needs no extra daemon; Matrix, Signal and email are stubs on the same `Channel` trait.
- The bot token lives in the key vault (`channel:telegram`), never in config or logs.
- Pairing by a one-time 8-character code (10 minutes, single use, burnt after five wrong guesses); only allow-listed numeric ids in private chats are answered, strangers get no reply and are not logged.
- Every message passes the guard and the injection scan. State changes (approve, deny, start step, any tool a reply asks for) are reviewed by the constitution and then need a Confirm button bound to the sender, single use, expiring after 120 s.
- Phone chat is text only: tools become confirm cards queued for the app. Rate limits per sender and for strangers.

## Consequences

- Closing the app no longer stops flows or briefings, but nothing edits a project unattended unless the person chose Delegate.
- Two processes can touch plans, so every plan path must take the lock.

## Not done

- A real Telegram bot, whisper on a real voice note and the systemd unit on the build machine were not tried (needs the person's token and setup).
- Matrix, Signal and email digests.
