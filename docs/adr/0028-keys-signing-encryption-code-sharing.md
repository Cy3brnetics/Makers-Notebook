# ADR 0028: Keys, signing, encryption for people, and code-protected sharing

- **Status:** Accepted (2026-11-18).
- **Goal:** one fast place to manage the keys a maker uses. It should:
  - sign a project's commits, tags, releases and snapshots, and verify them;
  - show how well a project is protected;
  - encrypt files for other people;
  - share files peer to peer, protected by a short code.

## Decisions

### 1. One key store, two kinds of trust
- **Private keys** stay in the existing SSH key vault (`mn-keyvault`, ADR context: roadmap §3.11.3): one file sealed with AES-256-GCM under an Argon2id key, unlocked with a passphrase that can be remembered in the OS keychain. Ed25519 keys sign and decrypt; RSA keys work for SSH only.
- **Contacts** are other people's public keys (`<app data>/keys/contacts.json`): a name, the OpenSSH public key, its SHA-256 fingerprint and whether it was checked in person.
- **Project trust** is `.maker/allowed_signers`, in OpenSSH's own format, committed with the project. It lists who may sign this project, for which namespaces (`git`, `file`).

### 2. Signatures are OpenSSH SSHSIG
- Signatures use OpenSSH's SSHSIG format with SHA-512, in two namespaces:
  - `git`: commits and tags;
  - `file`: release files and manifests.
- **Checkable without the app:** `ssh-keygen -Y verify -f .maker/allowed_signers -I <name> -n file -s x.sig < x` and `git log --show-signature` both work. No GPG keyring is involved.

### 3. Git signing goes through the app
- **The per-project switch** writes repo-local git config:
  - `gpg.format=ssh`;
  - `user.signingkey=key::<public key>`;
  - `commit.gpgsign` and `tag.gpgsign`;
  - `gpg.ssh.allowedSignersFile=.maker/allowed_signers`;
  - `gpg.ssh.program=<the app's binary>`.
- **How a signature is made:** git runs the app binary with `ssh-keygen` arguments.
  - `-Y sign` asks the running app over a Unix socket that only the user can open: `$XDG_RUNTIME_DIR/makers-notebook/sign.sock`, in a 0700 directory.
  - Every other verb runs the real `ssh-keygen`.
- **The app signs only when all of these hold:**
  - the vault is unlocked;
  - the signing window chosen at unlock (default 8 hours) is still open;
  - the requesting process's working directory (`SO_PEERCRED`, then `/proc/<pid>/cwd`) is inside a project with signing on;
  - the requested key is that project's key.
- Every signature is logged in `<app data>/keys/audit.jsonl`.
- **The app's own commits** (libgit2) follow the same repo config. When `commit.gpgsign` is on, the commit buffer goes through the configured program, the same path the git CLI takes, and is written with `commit_signed`.
- **Why not ssh-agent:** no agent runs on many desktops, and loading the key into one would put it outside the vault. The socket keeps the key in the app's memory and adds the per-project check.

### 4. Release files and snapshots
- **Releases:** signing chosen files writes `<file>.sig` beside each one, plus `SHA256SUMS` and `SHA256SUMS.sig`.
- **Snapshots:**
  - "Sign snapshot" writes `.maker/signatures/<UTC time>.manifest`, listing every project file with its SHA-256 and size, plus a `.sig` for it.
  - It skips what `.gitignore` and the usual build-output folders exclude, and the `.maker/signatures` folder itself.
  - Verifying lists added, removed and changed files against the newest manifest.
- **Verify** checks a signature against the project's allowed signers, then the contacts. The answer is one of four:
  - valid and trusted, with the name shown;
  - valid but from an unknown key, with the fingerprint shown;
  - invalid;
  - no signature.

### 5. Encryption for people
- **Format:** files are encrypted in the age v1 format (the `age` crate), so the `age` and `rage` command-line tools can read them. Recipients are contacts' SSH keys (ed25519 or RSA).
- **Output:** `<file>.age`, or ASCII armour on request.
- **Decrypting** tries the unlocked vault's keys and never writes a decrypted key to disk.

### 6. Protection status
A per-project report with a reason and a fix for each line:
- **Storage:**
  - inside an encrypted workspace?
  - where local history and snapshots live;
  - archived copies in an encrypted project vault?
- **Keys:**
  - the vault exists and is locked or unlocked;
  - its passphrase is remembered in the OS keychain or not;
  - unencrypted private keys in `~/.ssh` (only the file header is read).
- **Signing:**
  - commit signing on?
  - `.maker/allowed_signers` present?
  - the latest snapshot signed, and still matching?
- **Secrets in plain project files:** private-key blocks, cloud and API tokens, and `.env` files, reported as path, line and kind (never the value), and whether git tracks the file.

### 7. Code-protected sharing
- **The code:** the sender gets a code such as `7-amber-falcon` (a number, then two words from a 256-word list). The receiver types it.
- **Pairing:**
  - Both sides run SPAKE2 (Ed25519 group) with the whole code as the password, then HKDF-SHA256 over the result and the transcript.
  - That gives one ChaCha20-Poly1305 key per direction, plus key-confirmation MACs.
  - A wrong code fails the confirmation and ends the share. An attacker gets one guess, at 1 in 65,536, before the sender has to start again.
  - Unlike Lan-Drop's compare-the-digits check, a man in the middle fails without the code.
- **The offer:** the receiver sees it before accepting: file names, sizes and SHA-256. The sender's vault key may sign it, and the receiver is then told "signed by <contact> (trusted)" or shown the unknown key's fingerprint.
- **Receiving:** files land in `<project>/shared/`, never overwrite, and are kept only when their SHA-256 matches.
- **Transport:**
  - **On the LAN:** the sender advertises `_mn-share._tcp` over mDNS with the code's number only, and the receiver connects directly.
  - **Off the LAN:** both sides connect to `/api/relay/{number}` on the user's own `mn-server`. It is a blind WebSocket pipe: the server sees ciphertext only, holds at most 8 pairs, and ends a pair after 30 minutes or 4 GiB.
  - **No third-party relay.**

### 8. Code layout
- **`crates/mn-keys`:** these modules:
  - `sign.rs`: SSHSIG, allowed_signers and SHA256SUMS;
  - `manifest.rs`: snapshots;
  - `crypt.rs`: age;
  - `contacts.rs`;
  - `scan.rs`: secrets;
  - `words.rs`.
- **`crates/mn-transfer/src/share.rs`:** the SPAKE2 session over Lan-Drop-style frames, with LAN and relay transports.
- **`crates/mn-server`:** the relay route.
- **`src-tauri/src/keys.rs`:** commands, the signing socket and the status report.
- **`src-tauri/src/main.rs`:** the `ssh-keygen` shim.
- **Frontend:** the Keys column (`Ctrl+K ]`, "Keys" in the tool rail), with tabs for Keys, Sign, Encrypt, Share and Status.

## Not done
- FIDO2/hardware-backed keys, and signing on a hardware enclave (the key VM in ADR 0019 stays separate).
- Signing firmware for secure boot (ESP32 Secure Boot V2 uses its own RSA-PSS/ECDSA keys and `espsecure`).
- NAT hole punching for direct internet transfers; the relay covers that case.
