# ADR 0017: Sync model: whole files through your own server, the VCS owns tracked paths

- **Status:** Accepted (2026-11-14).
- **Scope:** `roadmap-detailed.md` §2.5 R16 and the Phase 11 "optimistic local-first sync daemon". It covers the desktop app, the PWA (OPFS storage) and later the Android app. Each of these is a *client*; the optional Docker server (§3.2.3) is the *hub*.

## Context

The spec names CRDTs, peer-to-peer and Git remotes as sync options without choosing one. Two facts constrain the choice:

- **Files on disk are the source of truth.** Every tool reads and writes plain project files: notes, CAD, KiCad, G-code, CSV logs. Anything that syncs must work on those files without each tool knowing about it.
- **Many projects are already under version control** (Git, jj, and in Phase 13 SVN/Perforce/Mercurial). If two mechanisms both moved the same file, they would fight.

## Decisions

1. **Unit of sync: the whole file, identified by its BLAKE3 hash.** No CRDT and no per-edit operations. The server keeps one linear revision counter per project; every accepted change gets the next revision number. Decisions never use clocks or modification times. Times are only a shortcut that avoids re-hashing a file that hasn't changed.

2. **Hub and spoke through the user's own server.** Clients sync with the optional self-hosted server, never with each other. One hub gives one revision order, so two clients can't each believe they're current. The LAN-drop sharing feature (§3.8.7) stays a manual transfer. There is no cloud service and no account with us (Axiom II).

3. **Optimistic and local-first.** Saves always go to the local disk first, and the app works the same with the server down. A client keeps a *base manifest* in `.maker/sync/state.json`: path → hash and the server revision it last agreed on. This file is device-local and never synced. The work to do is *recomputed* each pass by comparing three things: the local files, the base manifest and the server's changes since the client's revision. No queue is stored that could be lost or replayed twice, and an interrupted pass just runs again.

4. **Uploads are conditional.** A client sends `If-Match: <base hash>` (`*` for "must not exist"). The server accepts only if its current hash still equals that base, and otherwise answers 409 with its current version. Two clients can't overwrite each other unseen.

5. **The VCS owns version-controlled working trees.** If the project root is inside a Git, jj, Mercurial or SVN working tree, sync is **off for the whole tree by default**. Those files reach other devices through the VCS remote, as before. A project can opt in specific paths with `sync.include` globs, for example `scratch/**` or `captures/**`. In Git, every included path **must be ignored by Git**, and the client checks that with Git's own ignore rules before each pass. If an included file becomes tracked (`git add -f`), sync stops for it and says so. The result is that each path is owned by exactly one mechanism. `.git`, `.jj`, `.hg` and `.svn` are never synced. For jj-only, Mercurial and SVN trees, `sync.include` is refused, because the client can't check their ignore rules yet.

6. **Never synced** (device-local or secret), whatever the settings:
   - `.maker/config.local.json`, `.maker/workspace.json` and `.maker/ai_budget.json`.
   - `.maker/sync/`, `.maker/cache/` and `.maker/trash/`.
   - `.maker/secrets/` and `.maker/vault/`.
   - Symlinks (not followed).
   - Files over 256 MiB (configurable with `sync.max_file_mb`).

   API tokens stay in the OS keychain (`src-tauri/src/keychain.rs`), never in project files. `.maker/notes.keyring.json` *is* synced, because encrypted notes can't be opened on another device without it. It is wrapped by the passphrase and recovery key.

7. **Conflict policy.** The aim is that no edit is lost silently.
   - *Same content on both sides:* adopt it, nothing to do.
   - *Both sides changed a text file* (valid UTF-8, under 2 MiB): run a **three-way line merge** against the base version. The server keeps old versions by hash, so the base is available. A clean merge is uploaded like any edit.
   - *Overlapping edits or a binary file:* **keep both**. The version already on the server keeps the path, because other devices may already have it. The local version is renamed to `name (conflict <device> <YYYY-MM-DD HHMM>).ext` next to it and synced as a new file, so every device sees both. The app shows a notice naming the file.
   - *Edited on one side, deleted on the other:* **the edit wins**, and the file is restored or re-uploaded.
   - *Remote deletion of an unchanged file:* the local copy moves to `.maker/trash/` (the existing project trash), so it can be restored. It is not unlinked.
   - *Renames* are a delete plus an add. A rename detector matches equal hashes, so the content isn't uploaded twice.
   - *Paths that differ only in letter case:* the second path is skipped and reported, because Windows and macOS can't hold both.
   - *Empty folders* are not synced.

8. **What the server can see.** The server stores project files as plain files, so whoever runs it can read them, including file names, sizes and times. Notes encrypted with the secure-notes feature (`crates/mn-vault`) stay encrypted on the server, because they are synced as their encrypted bytes. Their file names and sizes are still visible. The server speaks plain HTTP: the deployer adds TLS with a reverse proxy, Tailscale or WireGuard, and the server's README says so.

## Not chosen

- **CRDT documents (Automerge, Yjs):** every editor and tool would have to emit CRDT operations, and the files on disk would stop being the source of truth. Revisit after 1.0 for live co-editing of single notes.
- **Peer-to-peer mesh:** no always-on peer to put changes in order, and harder to reason about when devices are offline for weeks.
- **Git remotes as the sync engine for everything:** this forces commits for every save and doesn't suit binaries or captures. Git remotes remain the sync for Git projects (decision 5).

## Consequences

- **Git projects don't sync between saves unless the user opts paths in.** This is deliberate, and the sync settings explain it.
- **Server storage:** the server keeps old versions for merges and recovery: the last 20 versions per file or 30 days, whichever keeps more.
- **The protocol is plain HTTP + JSON.** The PWA and Android clients use the same protocol as the desktop, and only their storage layer differs.
