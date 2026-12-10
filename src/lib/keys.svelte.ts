// Keys, signing, encryption and code-protected sharing (ADR 0028): typed
// commands, share events, and the "signed a commit" notice.

import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

export interface KeyView {
  id: string;
  name: string;
  algorithm: string;
  public: string;
  fingerprint: string;
  can_sign: boolean;
}

export interface Contact {
  id: string;
  name: string;
  key: string;
  fingerprint: string;
  verified: boolean;
  note: string;
  added: number;
}

export interface ProjectKeys {
  key_id: string | null;
  principal: string;
  sign_commits: boolean;
}

export interface AllowedSigner {
  name: string;
  fingerprint: string;
  namespaces: string[] | null;
}

export interface Overview {
  vault: { exists: boolean; unlocked: boolean };
  keys: KeyView[];
  signing_open_secs: number | null;
  project: null | {
    root: string;
    name: string | null;
    settings: ProjectKeys;
    git: boolean;
    git_signing: boolean;
    allowed_signers: AllowedSigner[];
    latest_snapshot: string | null;
  };
  contacts: Contact[];
}

export type Verdict =
  | { status: "trusted"; name: string; fingerprint: string }
  | { status: "unknown"; fingerprint: string }
  | { status: "invalid"; reason: string }
  | { status: "unsigned" };

export interface Diff {
  added: string[];
  removed: string[];
  changed: string[];
}

export interface VerifyResult {
  path: string;
  kind: "file" | "sums" | "snapshot";
  verdict: Verdict;
  files?: { path: string; state: "ok" | "changed" | "missing" }[];
  diff?: Diff;
  created?: string;
}

export interface CommitSig {
  id: string;
  status: string;
  signer: string;
  key: string;
  author: string;
  subject: string;
}

export interface StatusLine {
  area: "storage" | "keys" | "signing" | "secrets" | "share";
  level: "ok" | "warn" | "bad" | "info";
  title: string;
  detail: string;
}

export interface SecretFinding {
  path: string;
  line: number;
  kind: string;
  tracked: boolean;
}

export interface OfferFile {
  name: string;
  size: number;
  sha256: string;
}

export interface ShareEvent {
  id: number;
  kind: "status" | "progress" | "offer" | "done" | "error";
  status?: string;
  done?: number;
  total?: number | null;
  from?: string;
  files?: OfferFile[];
  via?: string;
  verdict?: Verdict;
  accepted?: boolean;
  saved?: string[];
  error?: string;
}

export const keysApi = {
  overview: () => invoke<Overview>("keys_overview"),
  projectSet: (keyId: string | null, principal: string, signCommits: boolean) => invoke<Overview>("keys_project_set", { keyId, principal, signCommits }),
  signingUnlock: (hours: number) => invoke<number>("keys_signing_unlock", { hours }),
  signingLock: () => invoke<void>("keys_signing_lock"),
  signRelease: (paths: string[]) => invoke<{ sigs: string[]; sums: string; sums_sig: string }>("keys_sign_release", { paths }),
  verify: (paths: string[]) => invoke<VerifyResult[]>("keys_verify", { paths }),
  snapshotSign: () => invoke<{ manifest: string; files: number }>("keys_snapshot_sign"),
  snapshotVerify: (path?: string) => invoke<{ manifest: string; created: string; files: number; verdict: Verdict; diff: Diff }>("keys_snapshot_verify", { path: path ?? null }),
  gitLog: (n = 20) => invoke<CommitSig[]>("keys_git_log", { n }),
  contactAdd: (name: string, key: string) => invoke<Contact>("contacts_add", { name, key }),
  contactRemove: (id: string) => invoke<void>("contacts_remove", { id }),
  contactVerify: (id: string, verified: boolean) => invoke<void>("contacts_verify", { id, verified }),
  trust: (name: string, key: string, trusted: boolean) => invoke<void>("keys_trust", { name, key, trusted }),
  encrypt: (paths: string[], contacts: string[], me: boolean, armor: boolean) => invoke<string[]>("keys_encrypt", { paths, contacts, me, armor }),
  decrypt: (paths: string[]) => invoke<string[]>("keys_decrypt", { paths }),
  status: () => invoke<{ lines: StatusLine[]; secrets: SecretFinding[] }>("keys_status"),
  shareSend: (paths: string[], lan: boolean, viaServer: boolean) => invoke<{ id: number; code: string }>("share_send", { paths, lan, viaServer }),
  shareReceive: (code: string, viaServer: boolean) => invoke<number>("share_receive", { code, viaServer }),
  shareAnswer: (id: number, accept: boolean) => invoke<void>("share_answer", { id, accept }),
  shareCancel: (id: number) => invoke<void>("share_cancel", { id }),
  audit: () => invoke<Record<string, unknown>[]>("keys_audit"),
  // the existing key vault (Remote lab)
  vaultOpen: (passphrase: string, create: boolean) => invoke<void>("vault_open", { passphrase, create }),
  vaultOpenKeychain: () => invoke<boolean>("vault_open_keychain"),
  vaultLock: () => invoke<void>("vault_lock"),
  vaultGenerate: (name: string) => invoke<KeyView>("vault_generate", { kind: { type: "ed25519" }, name }),
  vaultImport: (name: string, text: string, passphrase: string | null) => invoke<KeyView>("vault_import", { name, text, passphrase }),
  vaultRemove: (id: string) => invoke<void>("vault_remove", { id }),
};

/** A short, human label for a verdict. */
export function verdictText(v: Verdict): string {
  switch (v.status) {
    case "trusted":
      return `Signed by ${v.name}`;
    case "unknown":
      return `Signed by an unknown key (${v.fingerprint.slice(0, 19)}…)`;
    case "invalid":
      return `Not valid: ${v.reason}`;
    default:
      return "Not signed";
  }
}

export function verdictTone(v: Verdict): "ok" | "warn" | "err" | "" {
  return v.status === "trusted" ? "ok" : v.status === "unknown" ? "warn" : v.status === "invalid" ? "err" : "";
}

/** git's %G? letters. */
export function commitSigText(s: string): { text: string; tone: "ok" | "warn" | "err" | "" } {
  switch (s) {
    case "G":
      return { text: "signed", tone: "ok" };
    case "U":
      return { text: "signed, key not trusted", tone: "warn" };
    case "X":
    case "Y":
      return { text: "signature expired", tone: "warn" };
    case "R":
      return { text: "key revoked", tone: "err" };
    case "B":
      return { text: "BAD signature", tone: "err" };
    case "E":
      return { text: "can't check", tone: "warn" };
    default:
      return { text: "not signed", tone: "" };
  }
}

/** "7h 59m" */
export function durationText(secs: number): string {
  const h = Math.floor(secs / 3600);
  const m = Math.floor((secs % 3600) / 60);
  return h ? `${h}h ${m}m` : `${m}m`;
}

/** Make absolute paths from the file dialog project-relative (refusing ones outside). */
export function toProjectPaths(root: string, picked: string[]): string[] {
  const base = root.endsWith("/") ? root : `${root}/`;
  const out: string[] = [];
  for (const p of picked) {
    if (!p.startsWith(base)) throw new Error(`${p} is outside the project`);
    out.push(p.slice(base.length));
  }
  return out;
}

export const shares = $state<{ events: Record<number, ShareEvent[]> }>({ events: {} });

let started = false;

export function startKeys(notify: (text: string) => void): () => void {
  if (started) return () => undefined;
  started = true;
  const a = listen<ShareEvent>("share:event", (e) => {
    const list = shares.events[e.payload.id] ?? [];
    // Keep one progress entry, the latest.
    shares.events[e.payload.id] = e.payload.kind === "progress" ? [...list.filter((x) => x.kind !== "progress"), e.payload] : [...list, e.payload];
  });
  const b = listen<{ project: string | null; fingerprint: string }>("keys:signed", (e) => notify(`Signed a git object in ${e.payload.project ?? "a project"}`));
  return () => {
    started = false;
    void a.then((f) => f());
    void b.then((f) => f());
  };
}
