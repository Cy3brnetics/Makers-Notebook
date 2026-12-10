# Agent provenance and the immutable core

BLADE's models and agents sign what they do. Every agent has its own key, and the
app records chat replies, tool actions, file edits, plan operations and run
summaries in a signed, hash-chained ledger, so each model can tell which model did
what. This is established by cryptography, never by anything written in the code.
Agent commits are SSH-signed and can be checked against git, hunk by hunk.
Separately, local model weights are read-only once verified, and the engine
refuses to load weights that have changed.

- **Provenance:** `crates/mn-provenance`.
- **Immutable weights:** `crates/mn-engine/src/integrity.rs`.

## 1. Identities

**One Ed25519 key per agent.** The id is stable and safe to use as an
allowed_signers principal:

| Agent | `AgentSpec` | id | display name |
|---|---|---|---|
| Built-in engine model | `local_model("Qwen3.5-2B:UD-Q4_K_XL")` | `local/Qwen3.5-2B:UD-Q4_K_XL` | `qwen3.5-2b` |
| Cluster node model | `cluster_model("bench-pc", m)` | `cluster/bench-pc/<m>` | `<m short>@bench-pc` |
| Cloud model | `cloud_model("anthropic", "claude-opus-5-5")` | `cloud/anthropic/claude-opus-5-5` | `claude-opus-5-5` |
| Claude Code / Antigravity / Codex | `claude_code(Some(model))`, `antigravity(..)`, `codex(..)` | `claude-code/<model>` (or `claude-code`) | `Claude Code (<model>)` |
| Assistant persona | `assistant("BLADE")` | `assistant/blade` | `BLADE` |
| Flow | `flow("nightly")` | `flow/nightly` | `flow nightly` |
| The user, through the app (editor saves, manual plan edits) | `human("Gabe")` | `human/Gabe` | `Gabe` |

**Characters.** Characters other than `A-Z a-z 0-9 . _ : / @ + -` become `_`, so
an id never contains whitespace, quotes, commas or `* ? !` patterns.

**Where keys live:**

- **Private keys:** `<app data>/provenance/agent-keys.vault.json`. This is an
  `mn-keyvault` file: AES-256-GCM under an Argon2id key.
  - The caller supplies the secret that opens it (the app: a random value kept in
    the OS keychain).
  - Keys never enter a project and never leave the process except as signatures.
  - Agents never hold their own key: the app signs on their behalf at the point
    where the action happens.
- **Public cards:** `<app data>/provenance/agents.json`. They are readable without
  the secret and are this machine's authoritative list.
  - A card is `{agent_id, display_name, kind, model, pubkey, fingerprint,
    created, weights_sha256?, retired[]}`.
- **Published cards:** `<project>/.maker/agents/allowed_signers`. A card is
  written there the first time that agent signs something in the project, in
  stock OpenSSH format:

```
# card {"agent_id":"local/Qwen3.5-2B:UD-Q4_K_XL","display_name":"qwen3.5-2b","kind":"local_model",...}
local/Qwen3.5-2B:UD-Q4_K_XL namespaces="mn-agent,git" ssh-ed25519 AAAA...
```

**Trust:**

- **Precedence:** the registry wins. A published line that gives a registry agent
  a different key, or reuses a key under another name, is reported as a
  `key_conflict` and ignored. Identities known only from a project file are
  accepted as agents, never as the human.
- **People:** the people in `.maker/allowed_signers` (ADR 0028) are trusted for
  `git` signatures.

**Key loss:**

- A card whose key is missing from the vault gets a new key, and the old one is
  kept in `retired`.
- If the whole provenance folder is lost, every agent gets a new identity. Back up
  `<app data>/provenance`.

## 2. The ledger

**Location:** `<project>/.maker/provenance/ledger.jsonl`, append-only, one record
per line:

```json
{"v":1,"seq":7,"prev":"<hash of record 6>","at":1795050301123,"agent":"local/Qwen3.5-2B:UD-Q4_K_XL",
 "key":"SHA256:...","run":"r12","kind":"edit","body":{...},"hash":"<sha256>","sig":"-----BEGIN SSH SIGNATURE-----..."}
```

**Signed bytes:** the record's canonical JSON without `hash` and `sig`.

- Canonical means: keys sorted, no whitespace, serde_json string escaping,
  integers only. That is byte-identical to Python's
  `json.dumps(v, sort_keys=True, separators=(",",":"), ensure_ascii=False)`.
- `hash` is their SHA-256.
- `sig` is an OpenSSH SSHSIG over them, in namespace `mn-agent`, made with the
  agent's key.

**Record bodies.** They hold hashes, ranges and ids, never the message text,
arguments or code:

| kind | body |
|---|---|
| `chat` | `thread`, `message` (id), `sha256` of the text, `chars` |
| `action` | `tool`, `args_sha256` (canonical arguments), `result_sha256`, `verdict` (`allowed`/`approved`/`refused`/...) |
| `edit` | `path`, `before`/`after` = `{git: blob SHA-1, sha256, size}` or `null` (created/deleted), `binary`, `hunks[{old_start, old_lines, new_start, new_lines, added_sha256, removed_sha256}]` (libgit2, zero context) |
| `plan` | `plan`, `op` (name), `op_sha256` |
| `run` | `ok`, `summary_sha256`, `files`, `tokens_in`, `tokens_out`, `cost_microusd` |

**Integrity:**

- **The chain:** `prev` links each record to the one before. An edit, insertion,
  removal or reordering breaks the chain or a hash.
- **The saved head:** after every append, the head (seq + hash) is saved in
  `<app data>/provenance/heads.json`.
  - On open, the ledger must still contain that head. That catches records
    removed from the end, and a deleted or replaced file.
  - Records after the saved head (a crash before the head was saved) are accepted,
    because they still need valid signatures to count.
- **A damaged ledger:** appends are refused until `quarantine()` moves the file
  aside as evidence and starts a new one.
- **Writers:** appends lock the file, so two writers cannot fork the chain.

**Blobs.** `sign_edit` also writes the before and after contents as loose blobs
into the project's git object store, like `git hash-object -w`.

- They never go into the working tree or any ref.
- They make tamper checks exact to the line until `git gc` prunes them (after
  `gc.pruneExpire`). Use `set_store_blobs(false)` to turn this off. In the app
  this is the switch in AI controls > Provenance, saved per project in app data
  (`<app data>/provenance/settings.json`), so an agent working in the project
  cannot turn it back on.

**Check a record with stock tools:**

```sh
# Exported bytes (export_signed; in the app: AI controls > Provenance >
# Export a record > Save to folder, which writes record-<seq>.json and .sig
# and shows this command) or rebuilt from the ledger line with Python:
python3 -I -c 'import json,sys
for l in open(".maker/provenance/ledger.jsonl"):
    e=json.loads(l)
    if e["seq"]==7:
        open("rec.sig","w").write(e.pop("sig")); e.pop("hash")
        sys.stdout.write(json.dumps(e,sort_keys=True,separators=(",",":"),ensure_ascii=False))' > rec.json
ssh-keygen -Y verify -f .maker/agents/allowed_signers -I local/Qwen3.5-2B:UD-Q4_K_XL -n mn-agent -s rec.sig < rec.json
```

**Git exclusion.** Keep the ledger out of git (`.git/info/exclude`): hash chains
from two branches cannot be merged. Commit `.maker/agents/allowed_signers`.
Verifying an agent commit needs the ledger of the machine that made it.

## 3. Attribution

**`who_changed(path, Some((from, to)))`** returns spans of lines with an
`Attribution`: agent, display name, model, run, signature state, commit,
uncommitted, ledger seq, and how it was established.

- **Uncommitted lines:** explained against HEAD's blob with the signed edit
  records. The answer is a signed agent edit, or "no signed record".
- **Committed lines:** libgit2 blame finds the commit that last changed them.
  That commit's change is then explained with the ledger. Without a matching
  record, the commit's `Agent-Id` trailer is used (checked against the commit
  signature), or else its author.
- **Projects without git:** history older than the records is "no record".

**`attribution_context(paths, budget_chars)`** gives compact lines for a model's
context. Uncommitted agent work comes first, then unsigned uncommitted changes,
then committed agent work, then commit authors:

```
src/motor.cpp L13: last changed by Claude Code (claude-opus-5-5) in run r13, uncommitted, signature valid
src/motor.cpp L12: uncommitted change with no signed record
src/motor.cpp L7–8: last changed by qwen3.5-2b in run r12 (commit e481bc7), signature valid
src/motor.cpp L1–6: last changed by Gabe (commit author) in commit 4cc8e41, unsigned
```

**How lines are explained** (`attr::explain`):

- **A chain:** look for signed edits leading from the base version to the target.
  Each line is traced back through every step's hunk ranges, which is exact for
  any number of steps.
- **A gap:** when no chain connects the base and the target, the closest versions
  the ledger reaches from both ends are diffed.
  - Lines in that gap are unexplained.
  - A gap hunk identical to a signed hunk (ranges and content hashes) still
    counts, for blobs pruned by `git gc`.
- **Checks against the contents:** a record whose hunks or hashes contradict the
  stored contents is ignored. So an agent cannot sign false ranges to claim or
  hide lines.

## 4. Agent commits and verification against git

**`commit_as(signer, message, run, paths)`** writes a commit like this:

- **Author and committer:** the agent (`<id>@agents.makers-notebook.invalid`).
- **Trailers:** `Agent-Id:`, `Model:` and `Run:`. They are commit metadata.
- **Signature:** an SSH signature made in-process with the agent's key (`gpgsig`,
  namespace `git`). This is the same object `git commit -S` writes with
  `gpg.format=ssh`, so stock git accepts it:

  ```sh
  git -c gpg.ssh.allowedSignersFile=.maker/agents/allowed_signers log --show-signature
  ```

**`verify_commit(rev)` / `verify_range("a..b")`** return per-file, per-hunk
results and these issues:

| Issue | When | Severity |
|---|---|---|
| `unsigned` | an `Agent-Id` commit without a signature | error |
| `unsigned` | an unsigned commit without an `Agent-Id` | warning |
| `bad_signature` | the signature does not verify, or is in the wrong namespace | error |
| `unknown_key` | valid, but the key is not trusted: error for an agent commit; warning otherwise (GPG/X.509 signatures land here, as not checked) | error / warning |
| `self_authorized_key` | the key is published only by the commit itself. Keys come from the registry and the *parent's* allowed_signers | error |
| `signer_mismatch` | `Agent-Id` names a different identity than the signing key | error |
| `missing_agent_trailer` | signed by an agent key without an `Agent-Id` | error |
| `unattributed_change` | in an agent commit, a hunk with lines not covered by valid signed edits | error |
| `other_agent_change` | in an agent commit, a hunk written by another agent (the claimed agent and the human are allowed) | error |
| `invalid_record` | a ledger record for a changed file failed its checks and was ignored | warning |
| `key_conflict` | a published key contradicts the registry | warning |

**Other rules:**

- In a human commit, hunks covered by agent records are shown as that agent's
  work. Hunks without records are the committer's, which is not an error.
- `.maker/provenance/**` and `.maker/agents/**` are exempt from hunk checks.
- Mode-only changes and submodules are skipped.
- In merges, blobs taken unchanged from another parent are skipped.

**`verify_ledger()`** checks the chain, hashes, signatures, that each key belongs
to its record's agent, and the saved head. **`verify_message(sig, data)`**
checks a message signed with `Signer::sign_message`.

## 5. Immutable core: read-only weights (`mn-engine::integrity`)

**Record and seal:**

- After a verified pull (`store::pull_model`, `library::pull_into_library`), an
  import (`store::import_candidate`) or a verified transfer copy
  (`library::transfer_model`), the engine records the file in
  `<engine dir>/integrity.json`: SHA-256, size, mtime and the partial hash (size
  plus the first and last MiB).
- Files the engine wrote into a writable library it owns are made read-only:
  `a-w`, so 0644 becomes 0444.
- Files indexed in place in someone else's folder (LM Studio, a read-only
  library) are **never chmodded**. They are recorded on their first load.

**Before every load** (`ServerSupervisor::start_request` → `gate_model`; this also
covers cluster node agents):

- Size and partial hash must match.
- If the mtime moved and a full SHA-256 is on record, the file is hashed in full.
- A mismatch marks the record `changed`. The load is refused with *"…changed since
  it was verified … re-approve it in Models to load it anyway"*.
- `verify_full` hashes on demand and also catches edits in the middle of a file
  that the fast check cannot see. A failure sticks.
- `reapprove` accepts the current content: a full hash, `verified`, and sealed
  again if the engine owns the file.

**Policy:** tools and agents never write engine or model folders.

- `integrity::check_agent_write(dir, path)` refuses any path inside the engine
  folder (weights, runtime binaries, settings) or a registered library, including
  a library inside a project. It resolves `..` and symbolic links and refuses
  paths it cannot resolve.
- `protected_roots(dir)` lists those folders for agent sandboxes.
- The engine itself still replaces and deletes its sealed files: it unseals first.

## 6. Integration (src-tauri; for the lead)

### State

- Add the dependency: `mn-provenance = { path = "../crates/mn-provenance" }`.
- `ProvenanceState { agents: Mutex<Option<Agents>>, projects: Mutex<HashMap<PathBuf, Provenance>> }`.
- **Agents:** open them with
  `Agents::open(&app_data.join("provenance"), &secret)`.
  - The secret is a random 32-byte base64 value in the OS keychain under the name
    `agent-keys`. Do not add that name to `keychain.rs::allowed()`: the webview
    must never read it.
- **Projects:** create a project's `Provenance` with
  `Provenance::open(root, &app_data.join("provenance"))` when the project opens.
  If `startup().ok` is false, show `startup().error` with a "Quarantine ledger"
  action.
- On first use per project, call `exclude(root, [".maker/provenance/"])` (mn-vcs).

### Commands

Never expose "sign arbitrary data as agent X" to the webview.

| Command | Body |
|---|---|
| `provenance_status` | `startup()`, `verify_ledger()` (spawn_blocking) |
| `provenance_quarantine` | `quarantine()` |
| `provenance_agents` | `load_registry(state)` (cards; no secret needed) |
| `provenance_who_changed {path, from?, to?}` | `who_changed` → `Vec<Span>`: the editor blame overlay (gutter colour per `agent_id`, tooltip with display name, model, run, commit, signature) |
| `provenance_context {paths, budget}` | `attribution_context`, also inserted into briefs by `mn_agents::brief::build_brief` (a "Who changed these lines" section next to the focus) |
| `provenance_verify_commit {rev}` / `provenance_verify_range {range}` | for the VCS column (a badge per commit; issues list) |
| `engine_integrity {model_id}` / `engine_integrity_verify {model_id}` / `engine_integrity_reapprove {model_id}` | `integrity::records`, `verify_full`, `reapprove` for each file of `resolve_model(..)`; the Models column shows the refusal text with a "Re-approve" button |

### Where to sign

Pick the signer with `agents.ensure(&AgentSpec::…)?` and then
`agents.signer(&card.agent_id)?`. Errors are logged and shown, never fatal to the
action. `ProvError::NoChange` is ignored.

**Chat:**
- **Where:** `ai/service.rs::chat`, when an assistant reply is finished.
- **Call:** `sign_chat(signer, run, thread_id, message_id, &text)`.
- **Signer:** the model that answered: `local_model` / `cluster_model` /
  `cloud_model` from the pool ref.

**Built-in tools:**
- **Where:** `aitools.rs` (`mn_mcp::Gateway::call_with`), after the gateway
  decides and runs.
- **Call:** `sign_action(signer, run, name, &args, result_bytes, decision)`.
- **Signer:** the session's agent.

**Built-in edits:**
- **Where:** `aitools.rs` `write_file` / `edit_file` / `append_to_file` /
  delete / move.
- **Call:** `sign_edit(signer, run, rel, before, after)`, with the bytes before
  and after the write. A move is a delete plus a create.

**External agents:**
- **Where:** external agent runs (`mn_agents::runner`, `claude.rs`), at run end
  for each `mn_claude::baseline` change.
- **Call:**
  `sign_edit(agent_signer, Some(run_id), path, before = read_object(root, before.hash), after = current bytes)`,
  then `sign_run(agent_signer, run_id, RunSummary{..})`.
- **Signer:** `claude_code(model)` / `antigravity(model)` / `codex(model)`.

**Plans:**
- **Where:** plan ops (`plans.rs` / `mn_workflow`).
- **Call:** `sign_plan(signer, run, plan_id, &op_json)`.
- **Signer:** the planner agent, or `human(..)` for manual edits.

**The editor:**
- **Where:** the editor save path (`fsops.rs`).
- **Call:** `sign_edit(human_signer, Some("editor"), rel, last_saved, new)`.
- **Signer:** `human(user name)`, so human tweaks inside agent commits verify.

**The assistant:**
- **Where:** `assistant.rs` actions.
- **Call:** `sign_action` with `assistant("BLADE")`.

**Flows:**
- **Where:** flows (`mn-workflow`).
- **Call:** `sign_run` and `sign_action` with `flow(id)`.

**Agent commits:**
- **Call:** `prov.commit_as(signer, message, Some(run), Some(&paths))`.
- Keep the user's own commits on the existing mn-vcs path (ADR 0028).

**Local model identities:**
- **Call:** `agents.set_weights(id, Some(sha))` from the engine's integrity record
  of the loaded file.

### Required changes elsewhere

- **`mn_claude::baseline::APP_LOGS`:** add `.maker/provenance/ledger.jsonl` and
  `.maker/agents/allowed_signers`, so ledger appends during a run are not shown
  as the agent's changes.
- **Agent sandboxes:**
  - Claude Code deny rules (`write_run_settings`) and the Codex/Antigravity
    sandboxes: deny writes to `.maker/provenance/**`, `.maker/agents/**`
    (`mn_provenance::PROTECTED_PATHS`) and every path in
    `mn_engine::integrity::protected_roots`.
  - In `aitools.rs::writable`, also call `integrity::check_agent_write` with the
    absolute path. App tools already refuse `.maker/**`.
- **The scrubbed agent environment:** never pass the keychain secret.

## 7. Limits

- **Signing authority:** the app signs for agents. That proves which identity the
  app attributed an action to. It does not prove a remote model's intent.
- **Same-user malware:** malware running as the same user while the keyring is
  unlocked can sign; the threat model is the same as `mn-keyvault`'s.
- **Machines:** verification needs the machine's ledger and registry. Identities
  from other machines are trusted only through a parent commit's published
  allowed_signers. There is no sharing of ledgers between machines yet; git
  notes are a candidate.
- **Merge resolutions:** an agent's merge resolution is checked against the first
  parent. Lines brought in unchanged from the other parent are skipped only when
  the whole blob matches that parent.
- **Renames:** shown as a delete plus an add.
- **SHA-256 git repositories:** not handled; blob ids are SHA-1.
- **Windows:** sealing uses the read-only attribute. Not tested there.
- **Weights:** a model only first seen in place has no full hash until
  `verify_full`. The fast check cannot see an edit in the middle of a file whose
  size and mtime are kept.
