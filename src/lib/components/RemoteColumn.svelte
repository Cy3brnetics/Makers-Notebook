<script lang="ts">
  import { onDestroy, onMount, tick } from "svelte";
  import type { EditorView } from "@codemirror/view";
  import { Terminal } from "@xterm/xterm";
  import { FitAddon } from "@xterm/addon-fit";
  import "@xterm/xterm/css/xterm.css";
  import { api, onShell, onTransfer, type HostProfile, type KeyInfo, type RemoteEntry, type TransferEvent } from "../api";
  import { createEditor, languageFor } from "../editor";
  import { invoke } from "@tauri-apps/api/core";
  let triedKeychain = false;
  import { app, errorText, toast , closeColumn } from "../state.svelte";

  let { index }: { index: number } = $props();

  let vault = $state<{ exists: boolean; unlocked: boolean } | null>(null);
  let pass = $state("");
  let pass2 = $state("");
  let keys = $state<KeyInfo[]>([]);
  let assoc = $state<Record<string, string>>({});
  let hosts = $state<HostProfile[]>([]);
  let form = $state<(HostProfile & { key: string }) | null>(null);
  let selected = $state<string | null>(null);
  let session = $state<number | null>(null);
  let connectedTo = $state<HostProfile | null>(null);
  let password = $state("");
  let tab = $state<"terminal" | "run" | "files" | "forwards" | "keys">("keys");
  let error = $state<string | null>(null);
  let busy = $state(false);

  // terminal
  let termEl: HTMLDivElement | undefined = $state();
  let term: Terminal | null = null;
  let fit: FitAddon | null = null;
  let shellId: number | null = null;
  let ro: ResizeObserver | null = null;
  // files
  let cwd = $state("");
  let entries = $state<RemoteEntry[]>([]);
  let editing = $state<{ path: string; dirty: boolean } | null>(null);
  let editorEl: HTMLDivElement | undefined = $state();
  let view: EditorView | null = null;
  let uploadPath = $state("");
  let conflict = $state<"overwrite" | "skip" | "resume" | "rename">("resume");
  let transfers = $state<{ label: string; done: number; total: number; state: string }[]>([]);
  let queue: number | null = null;
  // A short queue can finish before transfer_run returns its id, so events
  // for not-yet-known queues are held here and replayed.
  type QueueMsg = { queue: number; event?: TransferEvent; finished?: boolean };
  const early = new Map<number, QueueMsg[]>();
  // forwards
  let fwd = $state({ local: 0, host: "127.0.0.1", port: 7125 });
  let forwards = $state<{ id: number; local_port: number; target: string }[]>([]);
  // keys
  let keyName = $state("");
  let importText = $state("");
  let importPass = $state("");
  // private key export
  let exportFor = $state<KeyInfo | null>(null);
  let exportPass = $state("");
  let exportPass2 = $state("");
  let exportAck = $state(false);
  let exported = $state<{ text: string; saved: string | null } | null>(null);
  // run command
  let runCmd = $state("");
  let running = $state(false);
  let ran = $state<{ command: string; stdout: string; stderr: string; code: number | null } | null>(null);

  const unsubs: Promise<() => void>[] = [];

  async function guard(f: () => Promise<void>): Promise<void> {
    if (busy) return;
    busy = true;
    error = null;
    try {
      await f();
    } catch (e) {
      error = errorText(e);
    } finally {
      busy = false;
    }
  }

  async function loadVault(): Promise<void> {
    vault = await api.vaultStatus();
    inKeychain = await invoke<boolean>("keychain_has", { name: "keyvault" }).catch(() => false);
    if (vault.exists && !vault.unlocked && inKeychain && !triedKeychain) {
      triedKeychain = true;
      try {
        if (await invoke<boolean>("vault_open_keychain")) vault = await api.vaultStatus();
      } catch (e) {
        toast(errorText(e), "error", 8000);
        inKeychain = false;
      }
    }
    hosts = await api.hostsList();
    if (vault.unlocked) {
      const k = await api.vaultKeys();
      keys = k.keys;
      assoc = k.associations;
    }
  }

  let remember = $state(false);
  let inKeychain = $state(false);
  const openVault = (create: boolean) =>
    guard(async () => {
      if (create && pass !== pass2) throw "The passphrases do not match.";
      await api.vaultOpen(pass, create);
      if (remember) await invoke("keychain_set", { name: "keyvault", secret: pass });
      pass = pass2 = "";
      await loadVault();
    });
  const forgetKeychain = () =>
    guard(async () => {
      await invoke("keychain_set", { name: "keyvault", secret: null });
      inKeychain = false;
      toast("Passphrase removed from the OS keychain", "info");
    });

  const lockVault = () =>
    guard(async () => {
      await disconnect();
      await api.vaultLock();
      keys = [];
      openExport(null);
      await loadVault();
    });

  function newHost(): void {
    form = { id: "", name: "", host: "", port: 22, user: "", key: keys[0]?.id ?? "" };
  }

  function editHost(h: HostProfile): void {
    form = { ...h, key: assoc[`host:${h.id}`] ?? "" };
  }

  const saveHost = () =>
    guard(async () => {
      if (!form) return;
      const { key, ...profile } = form;
      const saved = await api.hostsSave({ ...profile, port: Number(profile.port) || 22 });
      await api.vaultAssociate(`host:${saved.id}`, key || null);
      form = null;
      selected = saved.id;
      await loadVault();
    });

  const removeHost = (h: HostProfile) =>
    guard(async () => {
      if (!confirm(`Remove ${h.name}?`)) return;
      await api.hostsRemove(h.id);
      await api.vaultAssociate(`host:${h.id}`, null);
      await loadVault();
    });

  const connect = (h: HostProfile, accept: string | null = null) =>
    guard(async () => {
      await disconnect();
      const r = await api.remoteConnect(h.id, password || null, accept);
      if (r.status === "unknown_host") {
        busy = false;
        if (confirm(`First connection to ${h.host}:${h.port}.\n\nHost key fingerprint:\n${r.fingerprint}\n\nCompare it with the server (ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub). Trust it?`)) {
          await connect(h, r.fingerprint);
        }
        return;
      }
      session = r.session;
      connectedTo = h;
      password = "";
      tab = "terminal";
      toast(`Connected to ${h.name}`, "ok", 2000);
      await tick();
      await startTerminal();
    });

  async function disconnect(): Promise<void> {
    stopTerminal();
    for (const f of forwards) await api.forwardStop(f.id).catch(() => undefined);
    forwards = [];
    if (session !== null) await api.remoteDisconnect(session).catch(() => undefined);
    session = null;
    connectedTo = null;
    ran = null;
    editing = null;
    view?.destroy();
    view = null;
    entries = [];
    cwd = "";
  }

  async function startTerminal(): Promise<void> {
    if (session === null || !termEl || term) return;
    term = new Terminal({
      // Nerd Font variants first so prompt icons (starship, p10k) render.
      fontFamily:
        '"JetBrainsMono Nerd Font", "JetBrainsMono NF", "FiraCode Nerd Font", "Symbols Nerd Font Mono", "JetBrains Mono", "Fira Code", monospace',
      fontSize: 13,
      theme: { background: "#0a0a0c", foreground: "#e4e4e7", cursor: "#06b6d4" },
      cursorBlink: true,
    });
    fit = new FitAddon();
    term.loadAddon(fit);
    term.open(termEl);
    fit.fit();
    shellId = await api.shellOpen(session, term.cols, term.rows);
    term.onData((d) => shellId !== null && void api.shellWrite(shellId, d));
    term.onResize(({ cols, rows }) => shellId !== null && void api.shellResize(shellId, cols, rows));
    ro = new ResizeObserver(() => fit?.fit());
    ro.observe(termEl);
    term.focus();
  }

  function stopTerminal(): void {
    if (shellId !== null) void api.shellClose(shellId);
    shellId = null;
    ro?.disconnect();
    ro = null;
    term?.dispose();
    term = null;
  }

  function decode(b64: string): Uint8Array {
    const s = atob(b64);
    const out = new Uint8Array(s.length);
    for (let i = 0; i < s.length; i++) out[i] = s.charCodeAt(i);
    return out;
  }

  const ls = (path: string | null) =>
    guard(async () => {
      if (session === null) return;
      const r = await api.sftpList(session, path);
      cwd = r.path;
      entries = r.entries;
    });

  const openRemote = (e: RemoteEntry) =>
    guard(async () => {
      if (session === null) return;
      if (e.is_dir) {
        busy = false;
        return ls(e.path);
      }
      const text = await api.sftpRead(session, e.path);
      editing = { path: e.path, dirty: false };
      await tick();
      view?.destroy();
      if (editorEl) {
        view = createEditor({
          doc: text,
          language: languageFor(e.path),
          parent: editorEl,
          onChange: () => editing && (editing.dirty = true),
        }).view;
      }
    });

  const saveRemote = () =>
    guard(async () => {
      if (session === null || !editing || !view) return;
      await api.sftpWrite(session, editing.path, view.state.doc.toString());
      editing.dirty = false;
      toast(`Saved ${editing.path} on ${connectedTo?.name}`, "ok", 2000);
    });

  const fsOp = (o: Parameters<typeof api.sftpOp>[1]) =>
    guard(async () => {
      if (session === null) return;
      await api.sftpOp(session, o);
      busy = false;
      await ls(cwd);
    });

  const parent = () => ls(cwd.replace(/\/[^/]+\/?$/, "") || "/");
  const join = (a: string, b: string) => (a.endsWith("/") ? a + b : `${a}/${b}`);

  async function runQueue(jobs: Parameters<typeof api.transferRun>[1], labels: string[]): Promise<void> {
    if (session === null) return;
    transfers = labels.map((label) => ({ label, done: 0, total: 0, state: "queued" }));
    queue = await api.transferRun(session, jobs, conflict);
    for (const m of early.get(queue) ?? []) handleQueueMsg(m);
    early.clear();
  }

  function handleQueueMsg(e: QueueMsg): void {
    if (e.event) onTransferEvent(e.event);
    // Refresh directly: the busy guard would skip this if the Upload click
    // is still finishing when the queue completes.
    if (e.finished && cwd && session !== null)
      void api.sftpList(session, cwd).then((r) => {
        if (r.path === cwd) entries = r.entries;
      });
  }

  function onTransferEvent(e: TransferEvent): void {
    const t = transfers[e.index];
    if (!t) return;
    if (e.state === "progress") {
      t.done = e.done;
      t.total = e.total;
      t.state = "running";
    } else if (e.state === "done") {
      t.done = t.total = e.bytes;
      t.state = e.resumed_from ? `done (resumed at ${e.resumed_from} B)` : "done";
    } else if (e.state === "skipped") t.state = `skipped: ${e.reason}`;
    else t.state = `failed: ${e.error}`;
  }

  const download = (e: RemoteEntry) =>
    guard(async () => {
      const host = (connectedTo?.name ?? "remote").replace(/[^\w.-]+/g, "_");
      await runQueue([{ dir: "download", remote: e.path, local: `remote/${host}/${e.name}` }], [e.name]);
    });

  const upload = () =>
    guard(async () => {
      const files = uploadPath.split(",").map((s) => s.trim()).filter(Boolean);
      if (!files.length) throw "Enter a project file path to upload.";
      await runQueue(
        files.map((f) => ({ dir: "upload" as const, local: f, remote: join(cwd, f.split("/").pop()!) })),
        files,
      );
    });

  const addForward = () =>
    guard(async () => {
      if (session === null) return;
      const r = await api.forwardStart(session, Number(fwd.local) || 0, fwd.host, Number(fwd.port));
      forwards.push({ id: r.id, local_port: r.local_port, target: `${fwd.host}:${fwd.port}` });
    });

  const generate = (kind: { type: "ed25519" } | { type: "rsa"; bits: number }) =>
    guard(async () => {
      const k = await api.vaultGenerate(kind, keyName.trim() || `maker-${new Date().toISOString().slice(0, 10)}`);
      keyName = "";
      toast(`Generated ${k.fingerprint}`, "ok");
      await loadVault();
    });

  const importKey = () =>
    guard(async () => {
      const k = await api.vaultImport(keyName.trim() || "imported", importText, importPass || null);
      importText = importPass = keyName = "";
      toast(`Imported ${k.fingerprint}`, "ok");
      await loadVault();
    });

  const removeKey = (k: KeyInfo) =>
    guard(async () => {
      if (!confirm(`Delete key ${k.name} (${k.fingerprint})? This cannot be undone.`)) return;
      await api.vaultRemove(k.id);
      await loadVault();
    });

  function openExport(k: KeyInfo | null): void {
    exportFor = k;
    exportPass = exportPass2 = "";
    exportAck = false;
    exported = null;
  }

  const exportKey = (save: boolean) =>
    guard(async () => {
      if (!exportFor) return;
      if (exportPass.trim().length < 8) throw "Use an export passphrase of at least 8 characters.";
      if (exportPass !== exportPass2) throw "The passphrases do not match.";
      if (!exportAck) throw "Tick the box to confirm you understand this exports the private key.";
      const r = await api.vaultExportPrivate(exportFor.id, exportPass, save);
      exportPass = exportPass2 = "";
      exported = r;
      if (save) toast(r.saved ? `Saved encrypted key to ${r.saved}` : "Save cancelled", r.saved ? "ok" : "info", 4000);
    });

  async function runCommand(): Promise<void> {
    if (session === null || running || !runCmd.trim()) return;
    running = true;
    error = null;
    const command = runCmd.trim();
    try {
      const r = await api.remoteExec(session, command);
      ran = { command, ...r };
    } catch (e) {
      error = errorText(e);
    } finally {
      running = false;
    }
  }

  const copyId = (k: KeyInfo) =>
    guard(async () => {
      if (session === null) throw "Connect to a host first.";
      const added = await api.remoteCopyId(session, k.id);
      toast(added ? `Installed ${k.name} in ~/.ssh/authorized_keys on ${connectedTo?.name}` : "Key was already installed", "ok");
    });

  async function copy(text: string): Promise<void> {
    await navigator.clipboard.writeText(text);
    toast("Copied", "ok", 1200);
  }

  $effect(() => {
    if (tab === "files" && session !== null && !cwd) void ls(null);
    if (tab === "terminal" && session !== null) void tick().then(() => (term ? fit?.fit() : startTerminal()));
  });

  onMount(() => {
    void loadVault().catch((e) => (error = errorText(e)));
    unsubs.push(
      onShell((e) => {
        if (e.shell !== shellId || !term) return;
        if (e.data) term.write(decode(e.data));
        if (e.closed) {
          term.write("\r\n[shell closed]\r\n");
          shellId = null;
        }
      }),
      onTransfer((e) => {
        if (e.queue !== queue) {
          if (early.size < 16) early.set(e.queue, [...(early.get(e.queue) ?? []), e].slice(-500));
          return;
        }
        handleQueueMsg(e);
      }),
    );
  });

  onDestroy(() => {
    void disconnect();
    for (const u of unsubs) void u.then((f) => f());
  });

  const size = (n: number) => (n < 1024 ? `${n} B` : n < 1 << 20 ? `${(n / 1024).toFixed(1)} KiB` : `${(n / (1 << 20)).toFixed(1)} MiB`);
</script>

<section class="col" onfocusin={() => (app.focused = index)} style="--col-w: 900px">
  <header>
    <span class="name">Remote lab</span>
    {#if connectedTo}<span class="ok mono">● {connectedTo.user}@{connectedTo.host}:{connectedTo.port}</span>{/if}
    <span class="spacer"></span>
    {#if session !== null}<button class="ghost" onclick={() => guard(disconnect)}>Disconnect</button>{/if}
    {#if vault?.unlocked}<button class="ghost" onclick={lockVault} title="Wipe decrypted keys from memory">Lock vault</button>{/if}
    {#if inKeychain}<button class="ghost" onclick={forgetKeychain} title="The vault passphrase is stored in the OS keychain and unlocks the vault when this column opens">Forget keychain</button>{/if}
      <button class="ghost col-close" onclick={() => closeColumn(index)} aria-label="Close" title="Close (Ctrl+K W)">✕</button>
  </header>
  {#if error}<div class="notice err">{error}</div>{/if}

  <div class="col-body">
    {#if !vault}
      <p class="faint">Loading…</p>
    {:else if !vault.unlocked}
      <div class="gate">
        <h3>{vault.exists ? "Unlock the key vault" : "Create a key vault"}</h3>
        <p class="faint">
          SSH keys are stored encrypted (AES-256-GCM, key derived from your passphrase with Argon2id). There is no recovery if you forget the passphrase.
        </p>
        <form onsubmit={(e) => { e.preventDefault(); void openVault(!vault?.exists); }}>
          <input type="password" bind:value={pass} placeholder="Passphrase (8+ characters)" aria-label="Vault passphrase" autocomplete="current-password" />
          {#if !vault.exists}<input type="password" bind:value={pass2} placeholder="Repeat passphrase" aria-label="Repeat passphrase" autocomplete="new-password" />{/if}
          <label class="small"><input type="checkbox" bind:checked={remember} /> Remember in the OS keychain (unlocks automatically)</label>
          <button class="primary" type="submit" disabled={busy || pass.length < 8}>{busy ? "Deriving key…" : vault.exists ? "Unlock" : "Create vault"}</button>
        </form>
      </div>
    {:else}
      <div class="layout">
        <aside class="hosts">
          <h4>Hosts <span class="spacer"></span><button class="ghost tiny" onclick={newHost}>+ Add</button></h4>
          {#each hosts as h (h.id)}
            <div class="host" class:sel={selected === h.id}>
              <button class="hname" onclick={() => (selected = h.id)}>
                <span>{h.name}</span><span class="mono faint">{h.user}@{h.host}{h.port !== 22 ? `:${h.port}` : ""}</span>
              </button>
              <div class="hact">
                <button class="primary tiny" onclick={() => connect(h)} disabled={busy}>Connect</button>
                <button class="ghost tiny" onclick={() => editHost(h)}>Edit</button>
                <button class="ghost tiny" onclick={() => removeHost(h)} aria-label="Remove host">✕</button>
              </div>
              {#if !assoc[`host:${h.id}`]}<div class="faint small">No key: connect uses the password below.</div>{/if}
            </div>
          {:else}
            <p class="faint small">No hosts yet. Add your printer's Pi, a bench server or a lab machine.</p>
          {/each}
          <input type="password" bind:value={password} placeholder="Password (only if no key)" aria-label="Password" class="pw" />

          {#if form}
            <form class="hform" onsubmit={(e) => { e.preventDefault(); void saveHost(); }}>
              <h4>{form.id ? "Edit host" : "New host"}</h4>
              <input bind:value={form.name} placeholder="Name (e.g. voron-pi)" aria-label="Name" />
              <input bind:value={form.host} placeholder="Host or IP" aria-label="Host" />
              <div class="row2">
                <input bind:value={form.user} placeholder="User" aria-label="User" />
                <input type="number" bind:value={form.port} aria-label="Port" min="1" max="65535" />
              </div>
              <select bind:value={form.key} aria-label="Key">
                <option value="">(no key: password)</option>
                {#each keys as k (k.id)}<option value={k.id}>{k.name} · {k.algorithm}</option>{/each}
              </select>
              <div class="row2">
                <button type="button" class="ghost" onclick={() => (form = null)}>Cancel</button>
                <button class="primary" type="submit">Save</button>
              </div>
            </form>
          {/if}
        </aside>

        <div class="main">
          <div class="tabs">
            {#each ["terminal", "run", "files", "forwards", "keys"] as const as t (t)}
              <button class="ghost" class:on={tab === t} onclick={() => (tab = t)} disabled={t !== "keys" && session === null}>{t}</button>
            {/each}
          </div>

          <div class="pane" class:hidden={tab !== "terminal"}>
            <div class="term" bind:this={termEl}></div>
          </div>

          {#if tab === "files" && session !== null}
            <div class="bar">
              <button class="ghost" onclick={parent} title="Up">↑</button>
              <input class="mono grow" value={cwd} onchange={(e) => ls((e.target as HTMLInputElement).value)} aria-label="Remote path" />
              <button class="ghost" onclick={() => ls(cwd)}>⟳</button>
              <button class="ghost" onclick={() => { const n = prompt("New folder name:"); if (n) void fsOp({ op: "mkdir", path: join(cwd, n) }); }}>+ Folder</button>
            </div>
            <div class="files">
              <div class="flist">
                {#each entries as e (e.path)}
                  <div class="frow">
                    <button class="fname mono" onclick={() => openRemote(e)}>{e.is_dir ? "▸ " : ""}{e.name}</button>
                    <span class="faint small">{e.is_dir ? "" : size(e.size)}</span>
                    {#if !e.is_dir}<button class="ghost tiny" onclick={() => download(e)} title="Download into the project (remote/<host>/)">↓</button>{/if}
                    <button class="ghost tiny" onclick={() => { const n = prompt("Rename to:", e.name); if (n && n !== e.name) void fsOp({ op: "rename", from: e.path, to: join(cwd, n) }); }} title="Rename">✎</button>
                    <button class="ghost tiny" onclick={() => confirm(`Delete ${e.path}?`) && fsOp({ op: "remove", path: e.path })} title="Delete">✕</button>
                  </div>
                {:else}
                  <p class="faint small">Empty folder.</p>
                {/each}
              </div>
              <div class="fedit">
                {#if editing}
                  <div class="bar">
                    <span class="mono small grow">{editing.path}{editing.dirty ? " •" : ""}</span>
                    <button class="primary" onclick={saveRemote} disabled={!editing.dirty || busy}>Save to host</button>
                  </div>
                  <div class="editor" bind:this={editorEl}></div>
                {:else}
                  <p class="faint small">Click a file to edit it in place. Saves are atomic (temp file, then rename) and keep the file's permissions.</p>
                {/if}
              </div>
            </div>
            <h4>Transfers</h4>
            <div class="bar">
              <input class="mono grow" bind:value={uploadPath} placeholder="project files to upload here, comma-separated (e.g. build/fw.bin)" aria-label="Upload paths" />
              <select bind:value={conflict} aria-label="If the file exists">
                <option value="resume">resume partial</option>
                <option value="overwrite">overwrite</option>
                <option value="skip">skip</option>
                <option value="rename">keep both</option>
              </select>
              <button onclick={upload}>Upload</button>
            </div>
            {#each transfers as t, i (i)}
              <div class="xfer small">
                <span class="mono">{t.label}</span>
                <progress max={t.total || 1} value={t.done}></progress>
                <span class="faint">{t.state}</span>
              </div>
            {/each}
          {/if}

          {#if tab === "run" && session !== null}
            <p class="faint small">Run one command on {connectedTo?.name} (non-interactive, no terminal). Use the terminal tab for anything that prompts.</p>
            <form class="bar" onsubmit={(e) => { e.preventDefault(); void runCommand(); }}>
              <input class="mono grow" bind:value={runCmd} placeholder="e.g. uname -a" aria-label="Command to run" autocomplete="off" spellcheck="false" />
              <button class="primary" type="submit" disabled={running || !runCmd.trim()}>{running ? "Running…" : "Run"}</button>
            </form>
            {#if ran}
              <div class="bar small">
                <span class="mono grow">$ {ran.command}</span>
                <span class={ran.code === 0 ? "ok" : "bad"}>{ran.code === null ? "no exit status (killed by a signal or connection closed)" : `exit ${ran.code}`}</span>
              </div>
              <h4>stdout</h4>
              {#if ran.stdout}<pre class="out mono">{ran.stdout}</pre>{:else}<p class="faint small">(empty)</p>{/if}
              <h4>stderr</h4>
              {#if ran.stderr}<pre class="out mono err">{ran.stderr}</pre>{:else}<p class="faint small">(empty)</p>{/if}
            {/if}
          {/if}

          {#if tab === "forwards" && session !== null}
            <p class="faint small">Reach a service on the remote side (Moonraker, OctoPrint, a web UI) through the SSH connection at 127.0.0.1 on this machine.</p>
            <div class="bar">
              <label class="small">local port <input type="number" bind:value={fwd.local} min="0" max="65535" title="0 picks a free port" /></label>
              <label class="small">→ remote host <input class="mono" bind:value={fwd.host} /></label>
              <label class="small">port <input type="number" bind:value={fwd.port} min="1" max="65535" /></label>
              <button onclick={addForward}>Start</button>
            </div>
            {#each forwards as f (f.id)}
              <div class="bar small">
                <span class="mono">127.0.0.1:{f.local_port} → {f.target}</span>
                <span class="spacer"></span>
                <button class="ghost" onclick={() => copy(`http://127.0.0.1:${f.local_port}`)}>Copy URL</button>
                <button class="ghost" onclick={() => { void api.forwardStop(f.id); forwards = forwards.filter((x) => x.id !== f.id); }}>Stop</button>
              </div>
            {/each}
          {/if}

          {#if tab === "keys"}
            <div class="bar">
              <input bind:value={keyName} placeholder="key name (comment)" aria-label="Key name" class="grow" />
              <button onclick={() => generate({ type: "ed25519" })} disabled={busy}>Generate Ed25519</button>
              <button onclick={() => generate({ type: "rsa", bits: 4096 })} disabled={busy} title="Slower; for old servers">Generate RSA 4096</button>
            </div>
            {#each keys as k (k.id)}
              <div class="key">
                <div class="khead">
                  <strong>{k.name}</strong> <span class="faint small">{k.algorithm}</span>
                  <span class="spacer"></span>
                  <button class="ghost tiny" onclick={() => copy(k.public)}>Copy public key</button>
                  <button class="ghost tiny" onclick={() => copyId(k)} disabled={session === null} title="Append to ~/.ssh/authorized_keys on the connected host (ssh-copy-id)">Install on host</button>
                  <button class="ghost tiny" onclick={() => openExport(exportFor?.id === k.id ? null : k)} title="Export the private key, encrypted with a passphrase you choose">Export private…</button>
                  <button class="ghost tiny" onclick={() => removeKey(k)}>Delete</button>
                </div>
                {#if exportFor?.id === k.id}
                  <div class="export">
                    <div class="notice warn">
                      This exports the <b>private key</b>. Anyone with the exported text and its passphrase can log in wherever this key is installed.
                      It is encrypted with the passphrase below (OpenSSH format); keep the file private and do not paste it anywhere you don't trust.
                    </div>
                    {#if !exported}
                      <form class="bar" onsubmit={(e) => { e.preventDefault(); void exportKey(false); }}>
                        <input type="password" bind:value={exportPass} placeholder="export passphrase (8+ characters)" aria-label="Export passphrase" autocomplete="new-password" class="grow" />
                        <input type="password" bind:value={exportPass2} placeholder="repeat passphrase" aria-label="Repeat export passphrase" autocomplete="new-password" class="grow" />
                      </form>
                      <label class="small"><input type="checkbox" bind:checked={exportAck} /> I understand this exports the private key for {k.name}</label>
                      <div class="bar">
                        <span class="spacer"></span>
                        <button class="ghost" onclick={() => openExport(null)}>Cancel</button>
                        <button onclick={() => exportKey(false)} disabled={busy || !exportAck || exportPass.trim().length < 8 || exportPass !== exportPass2}>Show to copy</button>
                        <button class="primary" onclick={() => exportKey(true)} disabled={busy || !exportAck || exportPass.trim().length < 8 || exportPass !== exportPass2}>Save to file…</button>
                      </div>
                      {#if exportPass2 && exportPass !== exportPass2}<div class="small bad">The passphrases do not match.</div>{/if}
                    {:else}
                      {#if exported.saved}<div class="small ok">Saved to <span class="mono">{exported.saved}</span> (owner-only permissions).</div>{/if}
                      <textarea class="mono imp" readonly rows="6" value={exported.text} aria-label="Encrypted private key"></textarea>
                      <div class="bar">
                        <span class="faint small grow">Import it with this passphrase (ssh-keygen, or Import here).</span>
                        <button class="ghost" onclick={() => copy(exported?.text ?? "")}>Copy</button>
                        <button class="primary" onclick={() => openExport(null)}>Done</button>
                      </div>
                    {/if}
                  </div>
                {/if}
                <div class="mono small faint">{k.fingerprint}</div>
                <div class="small faint">
                  Used by: {Object.entries(assoc).filter(([, id]) => id === k.id).map(([t]) => hosts.find((h) => `host:${h.id}` === t)?.name ?? t).join(", ") || "nothing yet"}
                </div>
              </div>
            {:else}
              <p class="faint small">No keys yet. Generate one, or import an existing OpenSSH private key below.</p>
            {/each}
            <h4>Import</h4>
            <textarea class="mono imp" bind:value={importText} placeholder="-----BEGIN OPENSSH PRIVATE KEY-----" rows="4" aria-label="Private key"></textarea>
            <div class="bar">
              <input type="password" bind:value={importPass} placeholder="key passphrase (if any)" aria-label="Key passphrase" class="grow" />
              <button onclick={importKey} disabled={!importText.trim() || busy}>Import</button>
            </div>
          {/if}
        </div>
      </div>
    {/if}
  </div>
</section>

<style>
  .gate {
    max-width: 420px;
    margin: 40px auto;
  }
  .gate form {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .layout {
    display: grid;
    grid-template-columns: 240px 1fr;
    gap: 12px;
    height: 100%;
    min-height: 0;
  }
  .hosts {
    display: flex;
    flex-direction: column;
    gap: 4px;
    min-width: 0;
  }
  h4 {
    display: flex;
    align-items: center;
    gap: 6px;
    margin: 10px 0 4px;
    font-size: 12px;
    color: var(--fg-dim);
  }
  .host {
    border: 1px solid var(--border);
    border-radius: 4px;
    padding: 4px;
  }
  .host.sel {
    border-color: var(--cyan);
  }
  .hname {
    width: 100%;
    flex-direction: column;
    align-items: flex-start;
    border: none;
    background: transparent;
    min-height: 0;
    padding: 2px 4px;
    font-size: 12px;
  }
  .hact {
    display: flex;
    gap: 4px;
    padding: 2px 4px;
  }
  .tiny {
    min-height: 0;
    padding: 1px 6px;
    font-size: 11px;
  }
  .small {
    font-size: 11px;
  }
  .pw {
    margin-top: 6px;
  }
  .hform {
    display: flex;
    flex-direction: column;
    gap: 6px;
    margin-top: 8px;
  }
  .row2 {
    display: flex;
    gap: 6px;
  }
  .row2 > * {
    flex: 1;
    min-width: 0;
  }
  .main {
    display: flex;
    flex-direction: column;
    min-width: 0;
    min-height: 0;
  }
  .tabs {
    display: flex;
    gap: 4px;
    border-bottom: 1px solid var(--border);
    margin-bottom: 6px;
  }
  .on {
    color: var(--cyan);
  }
  .ok {
    color: var(--green);
    font-size: 12px;
  }
  .pane {
    flex: 1;
    min-height: 320px;
  }
  .pane.hidden {
    display: none;
  }
  .term {
    height: 100%;
    min-height: 320px;
    background: #0a0a0c;
  }
  .bar {
    display: flex;
    gap: 6px;
    align-items: center;
    margin: 4px 0;
    flex-wrap: wrap;
  }
  .grow {
    flex: 1;
    min-width: 120px;
  }
  .files {
    display: grid;
    grid-template-columns: minmax(200px, 40%) 1fr;
    gap: 8px;
    min-height: 260px;
  }
  .flist {
    max-height: 50vh;
    overflow: auto;
  }
  .frow {
    display: flex;
    align-items: center;
    gap: 4px;
  }
  .fname {
    flex: 1;
    min-height: 22px;
    border: none;
    background: transparent;
    justify-content: flex-start;
    font-size: 12px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .fedit {
    display: flex;
    flex-direction: column;
    min-width: 0;
  }
  .editor {
    flex: 1;
    min-height: 240px;
    border: 1px solid var(--border);
  }
  .editor :global(.cm-editor) {
    height: 100%;
  }
  .xfer {
    display: grid;
    grid-template-columns: 1fr 120px 1fr;
    gap: 8px;
    align-items: center;
  }
  .key {
    border: 1px solid var(--border);
    border-radius: 4px;
    padding: 6px 8px;
    margin-bottom: 6px;
  }
  .khead {
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .export {
    margin-top: 6px;
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .out {
    max-height: 40vh;
    overflow: auto;
    margin: 0 0 4px;
    padding: 6px;
    font-size: 12px;
    white-space: pre-wrap;
    word-break: break-all;
    background: var(--panel-2);
    border: 1px solid var(--border);
    border-radius: 4px;
  }
  .out.err {
    color: var(--red);
  }
  .bad {
    color: var(--red);
    font-size: 12px;
  }
  .imp {
    width: 100%;
    background: var(--bg);
    color: var(--fg);
    border: 1px solid var(--border);
    border-radius: 4px;
    padding: 6px;
    font-size: 11px;
  }
</style>
