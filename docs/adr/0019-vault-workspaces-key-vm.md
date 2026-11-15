# ADR 0019: Project Vault in VHDX, encrypted workspaces through udisks2, key VM on QEMU/KVM

- **Status:** Accepted (2026-11-14).
- **Scope:** three Phase 13 items in `roadmap-detailed.md`:
  - encrypted VHD/LUKS workspaces with a minimal privileged helper (§2.5 R13, §3.4.3);
  - the Consolidated Project Vault (§3.4.6);
  - the micro-VM / hardware-enclave key daemon (§3.13.3 mode 3).

## Decisions

### Project Vault

1. **The container is a real VHDX.** `crates/mn-vhdx` is written from Microsoft's MS-VHDX v1.0 specification. It covers:
   - the file identifier, both headers, both region tables (CRC-32C), metadata, an empty log and the BAT;
   - dynamic allocation in 1 MiB blocks; zero writes stay sparse.

   It is checked against an independent implementation in both directions: `qemu-img check` and `qemu-io` read our files, and we read and write files made by `qemu-img` (32 MiB blocks). Differencing disks are refused. A VHDX whose log needs replaying is refused with a message.

   **Our writer doesn't journal its own metadata.** Data is written before the BAT entry that points at it, so a crash leaves unreferenced space, not dangling pointers. A torn in-place write inside a block is not protected.

   The header's write GUIDs are updated before the first write, not on open, so opening for writing and only reading leaves the file byte-identical.

2. **Inside the VHDX is a FAT32 volume** (`fatfs`, MIT). FAT32 opens natively on Windows, Linux and macOS, so a plain-layout vault attaches anywhere as ordinary folders. `fsck.vfat` and mtools validate the volume. The cluster size is chosen so the volume always has more than 65,525 clusters, and the minimum vault size is 512 MiB. The FAT dirty flag tells us when a vault wasn't closed cleanly; the UI then asks for Verify.

3. **Chunks go into pack files, not a file per chunk.** In the packed layout:
   - files are cut with FastCDC (16/64/256 KiB) and identified by BLAKE3 (keyed when encrypted, so equal content dedups without exposing plaintext hashes);
   - chunks are compressed (LZ4, or zstd 1–19; kept raw if that's smaller), optionally sealed with ChaCha20-Poly1305 or AES-256-GCM, and appended to 64 MiB packs.

   A file per chunk would put millions of entries into FAT directories, whose lookups are linear.

   The plain layout stores files as they are, with names escaped where FAT can't hold them. It has no compression or encryption and no files over 4 GiB.

4. **The catalog is SQLite** (projects, files, chunks, FTS5 trigram index over paths, text and a light symbol index). It is serialized into the volume, sealed when the vault is encrypted, and replaced atomically (`CATALOG.NEW`, then rename). That replacement is the commit point.

   Encrypted vaults show nothing but their settings: names, paths and contents were absent from the raw file in tests. Search runs on the in-memory catalog after unlock, so the vault is never mounted.

5. **Archive, revive, verify, mirror:**
   - **Archive** can skip rebuildable output (`node_modules`, `target`, `.pio`, `build`, …).
   - **Delete the original** happens only after every archived file has been read back and compared byte for byte. The UI asks first.
   - **Revive** writes to a temporary folder and renames it into place. It restores modes, modification times and symlinks.
   - **Mirroring** compares 1 MiB blocks, patches a copy of the old mirror, and replaces it with one rename.
   - **Compaction** (`compact_into`) exists in the crate but has no UI yet.

6. **The plain layout's FAT32 limits** (case-insensitive names, no permissions) are recorded in the catalog and restored on revive. They are not visible when the volume is browsed natively.

7. **Platform profiles:** the vault is pure userland Rust, so the same code runs on any desktop OS. These are **not built:**
   - Windows `virtdisk.dll` mounting;
   - Android SAF;
   - web/OPFS profiles;
   - the "auto-archive after 90 days" policy.

### Encrypted workspaces

8. **No custom privileged helper; udisks2 and polkit are the helper.**
   - Creating the LUKS2 header (`cryptsetup luksFormat`, Argon2id) on the image *file* needs no privilege.
   - The loop device, dm-crypt unlock, ext4 format (`take-ownership`) and mount go through udisks2. Its polkit rules let the active local user manage their own loop devices on common desktops, and ask for a password elsewhere.
   - The app never runs as root and ships no setuid binary.

9. **Local history and snapshots stay inside the workspace.** For projects in a workspace, they move to `<mount>/.maker/history` and `<mount>/.maker/snapshots`, so nothing about the project lands unencrypted on the host disk.

   Locking first releases the app's own handles on the project (the search index, the open project). It fails with a clear message if another program still has files open. The panic switch tries to lock every workspace.

10. **macOS and Windows:**
    - macOS encrypted APFS sparse bundles: the `hdiutil` command lines are built and unit-tested, but not run (no Mac).
    - Windows BitLocker VHDX needs an administrator and Pro/Enterprise editions: **not built**.

### Key VM

11. **QEMU/KVM with the host's own kernel**, so no guest kernel is shipped. The initramfs is generated: one static binary, `mn-enclaved`, as `/init`. The build script compiles it with static glibc and embeds it in the app.
    - The VM runs on QEMU's `microvm` machine with PCIe (falling back to `q35`): 160 MiB, one vCPU, no network, no disks.
    - It boots in about 0.4 s here.
    - QEMU's seccomp sandbox is on when available. Guest memory is locked out of swap when `RLIMIT_MEMLOCK` allows, and the status reports when it doesn't (here the limit is 8 MiB, so it isn't).

    Firecracker wasn't used: it isn't installed here, and QEMU's `microvm` gives the same minimal device model.
12. **The channel is a virtio-serial port exposed as a Unix socket** in a 0700 runtime directory. Frames carry HMAC-SHA256 under a per-boot session key bound by the host's first frame, with strictly increasing sequence numbers in both directions.
13. **Keys:**
    - The master key is generated inside the VM and leaves it only wrapped by the passphrase (Argon2id → AEAD).
    - The vault's seal, open and chunk-ID operations run in the VM, so the host never holds the key.
    - Locking or stopping the VM destroys the key. The panic switch powers it off.
    - **Limits:**
      - The passphrase is still typed into the app.
      - Software running as the same user can ask the unlocked daemon to decrypt, or read QEMU's memory.
      - The VM gives memory separation, not attestation.
14. **TPM 2.0, Apple Secure Enclave and Android StrongBox: not built.** This user can't access `/dev/tpmrm0` here, and there is no Mac or Android device to test against.

## Verification

- **Unit tests:**
  - `mn-vhdx`: 5 tests.
  - `mn-projvault`: 10 tests covering packed and plain layouts, encryption and leak checks, dedup across projects, remove/gc, mirror, compaction, unclean-close detection and revive equality.
  - `mn-workspace`: 3 tests, plus 1 real LUKS round trip through udisks2 (`MN_TEST_UDISKS=1`).
  - `mn-enclave`: 2 tests plus 2 real-VM tests (`MN_TEST_KVM=1`), including a vault whose key lives in the VM.
  - `mn-enclave-proto`: 1 test. `mn-enclaved`: 1 test.
- **External tools:** `qemu-img check` and `qemu-io` (both directions), `fsck.vfat` and mtools (FAT32 inside the VHDX), and the system `cpio` (initramfs format).
- **Desktop e2e (`MN_E2E_ONLY=vault,workspace`), all in the running app:**
  - creating an encrypted vault with the key generated in the VM;
  - archiving with verified deletion;
  - search, lock, wrong passphrase, unlock;
  - revive, verify, mirror, and `qemu-img check`;
  - creating a LUKS2 workspace with history inside it;
  - locking, refusing a wrong passphrase, and reopening.
