# Storage and security

Normal project files stay ordinary files: fast, greppable and friendly to Git. Protection is something you add where you need it, in layers.

## Snapshots

**Snapshots** (`Ctrl+K H`) are `.tar.zst` archives of the project, taken on demand and automatically before risky actions (changing version control routes, restoring). Restoring always goes into a new folder.

## Encrypted notes

Single notes can be encrypted in place (ChaCha20-Poly1305, Argon2id passphrase, printable recovery key). See [Notes and planning](Notes-and-Planning.md#encrypted-notes). They're decrypted in memory only, and lock after an idle timeout.

## Project Vault

![Project Vault](../images/project-vault.png)

**Project vault** (`Ctrl+Alt+V`, also on the welcome screen) packs finished projects into **one VHDX file**, typically on a big, slow drive. Thousands of small files become one file that copies at full speed.

- **Open format:** the vault is a standard dynamic **VHDX** with a **FAT32** volume inside. The plain layout opens natively in Windows or Linux as ordinary folders.
- **Packed layout:** files are split into chunks by content (FastCDC), **deduplicated**, compressed (LZ4 or zstd), and optionally **encrypted** (ChaCha20-Poly1305 or AES-256-GCM).
- **Search without unpacking:** notes, code symbols and BOM parts across every archived project.
- **Archive:** can skip build output. It can delete the original folder, but only after every file has been read back from the vault and compared byte for byte.
- **Revive:** puts a project back on disk with its permissions, timestamps and symlinks.
- **Verify** checks every chunk; **Mirror** copies the vault to another drive, writing only the 1 MiB blocks that changed and swapping the copy into place in one step.

Checked against independent tools: `qemu-img` reads our VHDX files (and we read its), and `fsck.vfat` finds the FAT volume clean.

## Encrypted workspaces

For confidential builds, a project can live in an **encrypted disk image** (LUKS2, Argon2id) that is mounted only while you work on it.

- **Create** them from the welcome screen; they're sparse, so they use only the space their files take.
- **Opening** mounts the image (at `/run/media/<you>/…`) and opens the project. **Locking** unmounts it, after the app lets go of its own files.
- The project's **local history and snapshots stay inside** the image.
- **No root, no custom helper:** the privileged steps go through the system's disk service (udisks2), with polkit deciding. On most desktops the logged-in user can do this without a password.

Linux only for now. macOS sparse bundles and Windows BitLocker VHDX are not built.

## Key VM

An encrypted vault can keep its master key **inside a small virtual machine** instead of in the app's memory:
- the VM runs under QEMU with KVM, on your own kernel, with no network and no disks;
- it boots in about half a second;
- the app asks it to encrypt and decrypt over an authenticated channel, and the key is created there and never leaves it unwrapped.

**Limits:**
- The passphrase is still typed into the app.
- Software running as you can still ask the unlocked VM to decrypt.
- If the system memory-lock limit is low, the VM's memory can be swapped; the app says when that's the case.
- TPM 2.0, Secure Enclave and StrongBox are not built.

## Panic lock

`Ctrl+Alt+Shift+Z` locks everything at once: it forgets note and vault keys, closes decrypted notes, powers off the key VM and locks open workspaces.

## What these protect against, honestly

They protect data **at rest**: a stolen laptop, a copied backup, a lost USB drive. They don't protect against malware running as you while things are unlocked. Each design record states its own scope: [ADR 0017](../adr/0017-sync-model.md), [ADR 0018](../adr/0018-phase-11-browser-server.md), [ADR 0019](../adr/0019-vault-workspaces-key-vm.md).
