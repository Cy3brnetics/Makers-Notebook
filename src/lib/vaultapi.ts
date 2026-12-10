// Project Vault (§3.4.6), encrypted workspaces (§3.4.3) and the micro-VM key daemon.
import { invoke } from "@tauri-apps/api/core";

export interface VaultStats { projects: number; files: number; logical_bytes: number; stored_bytes: number; chunks: number; vhdx_bytes: number; virtual_size: number; unclean: boolean }
export interface VaultInfo {
  path: string;
  locked: boolean;
  unclean: boolean;
  stats: VaultStats | null;
  header: { layout: "packed" | "plain"; compression: { algo: string; level?: number }; dedup: boolean; crypto: { aead: string; key: "passphrase" | "enclave" } | null; created: number };
}
export interface VaultProject { name: string; source: string; archived_at: number; files: number; bytes: number; note: string }
export interface VaultEntry { name: string; path: string; kind: "file" | "dir" | "symlink"; size: number; mtime: number }
export interface VaultHit { project: string; path: string; snippet: string }
export interface EnclaveStatus { running: boolean; unlocked?: boolean; requests?: number; uptime_ms?: number; boot_ms?: number; machine?: string; memory_locked?: boolean; sandboxed?: boolean; available?: boolean; reason?: string; error?: string }
export interface CreateOpts { size_gb: number; layout: "packed" | "plain"; compression: "none" | "lz4" | "zstd"; level?: number; dedup: boolean; encryption: "none" | "chacha20poly1305" | "aes256gcm"; key: "passphrase" | "enclave" }
export interface Workspace { image: string; name: string; exists: boolean; mount: string | null }

export const vaultApi = {
  create: (path: string, opts: CreateOpts, passphrase: string | null) => invoke<VaultInfo>("pvault_create", { path, opts, passphrase }),
  open: (path: string) => invoke<VaultInfo>("pvault_open", { path }),
  unlock: (passphrase: string) => invoke<VaultInfo>("pvault_unlock", { passphrase }),
  lock: () => invoke<VaultInfo>("pvault_lock"),
  close: () => invoke<void>("pvault_close"),
  info: () => invoke<VaultInfo | null>("pvault_info"),
  projects: () => invoke<VaultProject[]>("pvault_projects"),
  list: (project: string, dir: string) => invoke<VaultEntry[]>("pvault_list", { project, dir }),
  read: (project: string, path: string) => invoke<{ size: number; text: string | null }>("pvault_read", { project, path }),
  search: (query: string) => invoke<VaultHit[]>("pvault_search", { query }),
  stats: () => invoke<VaultStats>("pvault_stats"),
  archive: (src: string, name: string, dropRebuildable: boolean, note: string, removeSource: boolean) => invoke<void>("pvault_archive", { src, name, dropRebuildable, note, removeSource }),
  extract: (project: string, dest: string, removeFromVault: boolean) => invoke<void>("pvault_extract", { project, dest, removeFromVault }),
  remove: (project: string) => invoke<{ chunks_dropped: number }>("pvault_remove", { project }),
  verify: () => invoke<void>("pvault_verify"),
  mirror: (dest: string) => invoke<void>("pvault_mirror", { dest }),
  enclaveStatus: () => invoke<EnclaveStatus>("enclave_status"),
  enclaveStop: () => invoke<void>("enclave_stop"),
};

export const workspaceApi = {
  available: () => invoke<{ ok: boolean; reason?: string }>("workspace_available"),
  create: (image: string, sizeGb: number, passphrase: string, name: string, template: string) => invoke<string>("workspace_create", { image, sizeGb, passphrase, name, template }),
  open: (image: string, passphrase: string) => invoke<string>("workspace_open", { image, passphrase }),
  close: (image: string) => invoke<void>("workspace_close", { image }),
  list: () => invoke<Workspace[]>("workspace_list"),
  forget: (image: string) => invoke<void>("workspace_forget", { image }),
};

export function bytes(n: number): string {
  if (n < 1024) return `${n} B`;
  const u = ["KiB", "MiB", "GiB", "TiB"];
  let v = n / 1024, i = 0;
  while (v >= 1024 && i < u.length - 1) {
    v /= 1024;
    i++;
  }
  return `${v < 10 ? v.toFixed(1) : Math.round(v)} ${u[i]}`;
}

/** Snippet with \u0001…\u0002 match markers → safe HTML with <mark>. */
export function markSnippet(s: string): string {
  const esc = (t: string) => t.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");
  return esc(s).replace(/\u0001/g, "<mark>").replace(/\u0002/g, "</mark>");
}
