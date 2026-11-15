# ADR 0020: Mercurial and Sapling as engines; Subversion and Perforce as lock providers

- **Status:** Accepted (2026-11-14).
- **Scope:** two Phase 13 items in `roadmap-detailed.md`:
  - "Subversion and Perforce exclusive-lock integration with UI lock chips";
  - "Sapling (`sl`) and Mercurial (`hg`) integration with smartlog".

## Decisions

1. **One adapter for Mercurial and Sapling** (`crates/mn-vcs/src/hg.rs`). Sapling kept Mercurial's command language, so only the tool name (`hg` / `sl`, overridable with `MN_HG` / `MN_SAPLING`) and repository marker (`.hg` / `.sl`) differ.
   - **Output:** read as JSON (`-Tjson`) with `HGPLAIN`, so user aliases and translations can't change it.
   - **Branches** are bookmarks. "Stage" means `add` / `remove --after`, "unstage" means `forget`, and stash means shelve.
   - **Remotes, pull/push, tags, merge and conflict resolution** were added in `remote.rs`. Neither tool has a command to add a remote, so remote paths are written into `.hg/hgrc` or `.sl/config`.
   - **Routing isolation:** `.hgignore` for Mercurial and `.gitignore` for Sapling, in a managed block that keeps the user's own patterns.
2. **Smartlog.**
   - Sapling has a built-in `smartlog()` revset, which we use.
   - On Mercurial the equivalent query is the checkout, draft commits, bookmarks, the public parents of draft work, and public heads.
   - The version control column shows the smartlog by default for these engines, with a toggle to the full log.
3. **`sl` is checked before it runs.** On many Linux systems `sl` is the steam-locomotive toy, as it is on this machine. The adapter runs repository commands only if `sl --version` says Sapling.
4. **Subversion and Perforce are lock providers, not full engines** (`locks.rs`). The roadmap item asks for exclusive-lock integration. These systems are used alongside the notebook mainly for binary and CAD assets that must not be edited concurrently.
   - **Subversion:** `svn status --xml --show-updates --verbose` shows your locks and other people's. `svn propget svn:needs-lock` lists the files that must be locked first. Locking and unlocking use `svn lock` / `svn unlock`, and breaking someone's lock (`--force`) asks first.
   - **Perforce:** `p4 -ztag fstat` reports `ourLock` / `otherLock*` and the `+l` file type. Locking is `p4 edit` + `p4 lock`; unlocking releases without reverting.
   - **Detection:** a `.svn` directory above the project, or a `P4CONFIG` file (default `.p4config`).
5. **UI:**
   - lock chips in the file tree: ⊘ "needs a lock", 🔒 green "yours", 🔒 red with the holder's name;
   - Lock / Release / Break-lock in the file menu;
   - a chip in the editor header ("lock to edit", "locked by alice", "yours").

   Committing to Subversion or Perforce, history and diffs **are not built**.

## Verification

- **Mercurial: tested against real Mercurial 7.2.4**, installed in an isolated venv:
  - status, staging, commits, bookmarks, diff, file at revision and history;
  - smartlog and shelve round trip;
  - option-injection refusal;
  - push/pull between clones, a real merge conflict resolved by taking one side, and tags.
- **Sapling: not available here.** It shares the tested adapter code, and the locomotive check has a test.
- **Subversion and Perforce: not installed.** The lock providers are tested against stand-in CLIs that print the documented formats (`svn --xml` element shapes from Subversion 1.14, and `p4 -ztag fstat` fields). **Real servers were not tested.**
- **Desktop e2e (`MN_E2E_ONLY=vcs13`):**
  - a Mercurial project's smartlog and full log in the version control column (real `hg`);
  - Subversion lock chips, taking a lock from the file menu, and the editor's "locked by" chip (stand-in `svn`).
