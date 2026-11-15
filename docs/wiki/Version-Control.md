# Version control

**Version control** (`Ctrl+K G`) shows changes, a commit graph, branches, remotes, tags, stashes and conflicts.

![Version control](../images/version-control.png)

## Engines

| Engine | Support |
| :--- | :--- |
| **Git** | Built in (libgit2): stage per file, commit, branches, merge, remotes over SSH with keys from the vault, tags, stash, conflict resolution |
| **Jujutsu (jj)** | Through the `jj` CLI: changes, describe/commit, bookmarks, operation log and undo |
| **Fossil** | Through the `fossil` CLI: changes, commits, branches, sync |
| **Mercurial** | Through `hg`: commits, bookmarks, shelve, pull/push, merges and conflicts, plus a **smartlog** of your draft work. Tested against real Mercurial 7.2. |
| **Sapling** | Shares the Mercurial adapter (`sl`). The app checks that the `sl` binary really is Sapling first, because on many Linux systems `sl` is a steam-locomotive toy. Not tested against real Sapling. |

## Several engines in one project

A project can **route folders to different engines**, for example `firmware/` in Git, `cad/` in Fossil and `lab-notes/` in jj. Routes live in `.maker/vcs_routing.json`. The app writes each engine's ignore rules so they don't track each other's files, and **Commit all** commits every route with one message.

## Subversion and Perforce locks

In an SVN working copy (`.svn`) or a Perforce workspace (a `.p4config` file), binary assets are often **locked** before editing:

- **In the file tree:** ⊘ means the file needs a lock first; a green 🔒 means you hold it; a red 🔒 means someone else does (hover for who).
- **File menu:** Lock for editing, Release lock, and Break lock (asks first).
- **Editor header:** says "lock to edit", "locked by alice" or "yours".

Committing to SVN or Perforce is **not built**; use their own tools. The lock support was tested with stand-in programs, not real servers.

## Visual diffs

Besides text diffs:
- **3D models:** compared against any revision, with added and removed geometry highlighted.
- **KiCad:** schematics and boards rendered side by side.
