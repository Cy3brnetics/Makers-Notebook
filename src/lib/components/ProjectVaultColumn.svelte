<script lang="ts">
  import { onMount } from "svelte";
  import { listen } from "@tauri-apps/api/event";
  import { app, closeColumn, errorText, openProject, toast } from "../state.svelte";
  import { bytes, markSnippet, vaultApi, type EnclaveStatus, type VaultEntry, type VaultHit, type VaultInfo, type VaultProject, type VaultStats } from "../vaultapi";

  // Project Vault (§3.4.6): finished projects packed into one VHDX, browsed
  // and searched without mounting; revive puts a project back on disk.
  let { index, onclose }: { index: number; onclose?: () => void } = $props();

  const RECENT = "mn.vaults.v1";
  const saved: string[] = JSON.parse(localStorage.getItem(RECENT) ?? "[]");
  let recent = $state<string[]>(saved);
  let path = $state(saved[0] ?? "");
  let v = $state<VaultInfo | null>(null);
  let projects = $state<VaultProject[]>([]);
  /** Fresh numbers from the open vault (pvault_stats); `v.stats` is a snapshot from when it was opened. */
  let stats = $state<VaultStats | null>(null);
  let statsError = $state<string | null>(null);
  let sel = $state<string | null>(null);
  let dir = $state("");
  let entries = $state<VaultEntry[]>([]);
  let preview = $state<{ path: string; size: number; text: string | null } | null>(null);
  let query = $state("");
  let hits = $state<VaultHit[]>([]);
  let pass = $state("");
  let busy = $state(false);
  let job = $state<{ job: string; files?: number; total_files?: number; bytes?: number; total_bytes?: number; current?: string } | null>(null);
  let enclave = $state<EnclaveStatus | null>(null);
  let mode = $state<"browse" | "create" | "archive">("browse");

  // Create form
  let cr = $state({ path: "", size_gb: 512, layout: "packed" as "packed" | "plain", compression: "zstd" as "none" | "lz4" | "zstd", level: 3, dedup: true, encryption: "none" as "none" | "chacha20poly1305" | "aes256gcm", key: "passphrase" as "passphrase" | "enclave", pass: "", pass2: "" });
  // Archive form
  let ar = $state({ src: "", name: "", drop: true, note: "", remove: false });
  // Revive / mirror
  let reviveDest = $state("");
  let reviveRemove = $state(false);
  let mirrorDest = $state("");

  function remember(p: string): void {
    recent = [p, ...recent.filter((r) => r !== p)].slice(0, 8);
    localStorage.setItem(RECENT, JSON.stringify(recent));
  }

  async function g(f: () => Promise<void>): Promise<void> {
    if (busy) return;
    busy = true;
    try {
      await f();
    } catch (e) {
      toast(errorText(e), "error", 9000);
    } finally {
      busy = false;
    }
  }

  async function refresh(): Promise<void> {
    v = await vaultApi.info();
    if (v && !v.locked) projects = await vaultApi.projects();
    else projects = [];
    if (v && !v.locked) {
      try {
        stats = await vaultApi.stats();
        statsError = null;
      } catch (e) {
        stats = null;
        statsError = errorText(e);
      }
    } else stats = null;
    if (sel && !projects.some((p) => p.name === sel)) sel = null;
    if (sel) await browse(sel, dir);
    enclave = await vaultApi.enclaveStatus().catch(() => null);
  }

  async function browse(p: string, d: string): Promise<void> {
    sel = p;
    dir = d;
    preview = null;
    entries = await vaultApi.list(p, d);
  }

  const open = () => g(async () => {
    v = await vaultApi.open(path.trim());
    remember(path.trim());
    await refresh();
    if (v?.unclean) toast("This vault was not closed cleanly last time. Run Verify to check it.", "error", 10000);
  });

  const create = () => g(async () => {
    if (cr.encryption !== "none" && cr.pass !== cr.pass2) throw "The passphrases don't match.";
    v = await vaultApi.create(cr.path.trim(), { size_gb: cr.size_gb, layout: cr.layout, compression: cr.layout === "plain" ? "none" : cr.compression, level: cr.level, dedup: cr.layout === "packed" && cr.dedup, encryption: cr.layout === "plain" ? "none" : cr.encryption, key: cr.key }, cr.encryption === "none" ? null : cr.pass);
    path = cr.path.trim();
    remember(path);
    cr.pass = cr.pass2 = "";
    mode = "browse";
    await refresh();
    toast("Vault created.", "ok");
  });

  const unlock = () => g(async () => {
    v = await vaultApi.unlock(pass);
    pass = "";
    await refresh();
  });

  const lock = () => g(async () => {
    v = await vaultApi.lock();
    sel = null;
    preview = null;
    await refresh();
  });

  const close = () => g(async () => {
    await vaultApi.close();
    v = null;
    projects = [];
    sel = null;
  });

  const startArchive = () => g(async () => {
    if (ar.remove && !confirm(`After archiving, every file is read back from the vault and compared with the original. If all match, the folder\n\n${ar.src}\n\nis DELETED from this disk. Continue?`)) return;
    job = { job: "archive" };
    await vaultApi.archive(ar.src.trim(), ar.name.trim(), ar.drop, ar.note, ar.remove);
  });

  const revive = () => g(async () => {
    if (!sel) return;
    job = { job: "extract" };
    await vaultApi.extract(sel, reviveDest.trim(), reviveRemove);
  });

  const remove = () => g(async () => {
    if (!sel || !confirm(`Remove ${sel} from the vault? Its files are deleted from the vault (revive it first if you need it).`)) return;
    await vaultApi.remove(sel);
    sel = null;
    await refresh();
  });

  const search = () => g(async () => {
    hits = query.trim().length >= 3 ? await vaultApi.search(query) : [];
  });

  async function show(p: string, e: VaultEntry): Promise<void> {
    if (e.kind === "dir") return browse(p, e.path);
    await g(async () => {
      const r = await vaultApi.read(p, e.path);
      preview = { path: e.path, ...r };
    });
  }

  onMount(() => {
    void refresh();
    if (app.project) {
      ar.src = app.project.root;
      ar.name = app.project.name;
    }
    const un1 = listen<{ job: string; progress: Record<string, unknown> }>("vault://progress", (e) => (job = { job: e.payload.job, ...(e.payload.progress as object) }));
    const un2 = listen<{ job: string; ok: Record<string, unknown> | null; error: string | null }>("vault://done", async (e) => {
      job = null;
      const { job: kind, ok, error } = e.payload;
      if (error) toast(`${kind}: ${error}`, "error", 10000);
      else if (kind === "archive") {
        const rep = (ok as { report: { files: number; bytes: number; stored: number; reused_chunks: number; skipped: unknown[] }; removed: boolean }).report;
        toast(`Archived ${rep.files} files (${bytes(rep.bytes)}), ${bytes(rep.stored)} added to the vault${(ok as { removed: boolean }).removed ? "; the original folder was verified and removed" : ""}.`, "ok", 9000);
        mode = "browse";
      } else if (kind === "extract") {
        const dest = (ok as { dest: string }).dest;
        toast(`Revived ${(ok as { files: number }).files} files to ${dest}.`, "ok", 8000);
        if (confirm(`Open the revived project at ${dest}?`)) void openProject(dest);
      } else if (kind === "verify") {
        const r = ok as { chunks: number; files: number; bad: string[] };
        toast(r.bad.length ? `Verify found ${r.bad.length} problem(s): ${r.bad.slice(0, 3).join("; ")}` : `Verified ${r.files} files (${r.chunks} chunks): all intact.`, r.bad.length ? "error" : "ok", 10000);
      } else if (kind === "mirror") {
        const r = ok as { changed: number; blocks: number; bytes_written: number };
        toast(`Mirror updated: ${r.changed} of ${r.blocks} blocks changed (${bytes(r.bytes_written)} written).`, "ok", 8000);
      }
      await refresh();
    });
    return () => {
      void un1.then((f) => f());
      void un2.then((f) => f());
    };
  });

  const pct = $derived(job && job.total_bytes ? Math.round(((job.bytes ?? 0) / job.total_bytes) * 100) : null);
</script>

<section class="col" onfocusin={() => index >= 0 && (app.focused = index)}>
  <header>
    <span class="name">Project vault</span>
    {#if v}
      <span class="chip mono" title={v.path}>{v.path.split("/").pop()}</span>
      {#if v.header.crypto}<span class="chip" class:amber={v.locked} data-vault-crypto>{v.header.crypto.key === "enclave" ? "key in micro VM" : "encrypted"} · {v.locked ? "locked" : "unlocked"}</span>{/if}
      {#if v.unclean}<span class="chip bad" title="Not closed cleanly: run Verify">check needed</span>{/if}
    {/if}
    <span class="spacer"></span>
    {#if v}
      {#if v.header.crypto && !v.locked}<button class="ghost" onclick={lock}>Lock</button>{/if}
      <button class="ghost" onclick={close}>Close vault</button>
    {/if}
    <button class="ghost col-close" onclick={() => (onclose ? onclose() : closeColumn(index))} aria-label="Close">✕</button>
  </header>

  <div class="col-body">
    {#if job}
      <div class="progress" data-vault-job={job.job}>
        <strong>{job.job === "archive" ? "Archiving" : job.job === "extract" ? "Reviving" : job.job === "mirror" ? "Mirroring" : "Verifying"}…</strong>
        {#if pct != null}<progress max="100" value={pct}></progress> {pct} %{/if}
        {#if job.current}<span class="faint mono small">{job.current}</span>{/if}
      </div>
    {/if}

    {#if !v}
      <div class="row">
        <input class="grow mono" placeholder="/mnt/hdd/makers_project_vault.vhdx" bind:value={path} aria-label="Vault file" list="mn-vault-recent" />
        <datalist id="mn-vault-recent">{#each recent as r (r)}<option value={r}></option>{/each}</datalist>
        <button class="primary" onclick={open} disabled={busy || !path.trim()}>Open vault</button>
        <button onclick={() => { mode = "create"; cr.path = path.trim() || cr.path; }}>New vault…</button>
      </div>
      <p class="hint">A vault is one VHDX file (usually on a big, slow drive) holding finished projects: thousands of small files become one file that copies and backs up at full speed. You can browse and search it here without mounting anything.</p>
    {/if}

    {#if mode === "create"}
      <section class="card" data-vault-create>
        <h4>New vault</h4>
        <label class="field"><span>File</span><input class="mono" bind:value={cr.path} placeholder="/mnt/hdd/makers_project_vault.vhdx" aria-label="New vault file" /></label>
        <label class="field"><span>Maximum size</span><select bind:value={cr.size_gb} aria-label="Vault size">{#each [64, 256, 512, 1024, 2048] as s (s)}<option value={s}>{s >= 1024 ? `${s / 1024} TiB` : `${s} GiB`} (grows as needed)</option>{/each}</select></label>
        <label class="field"><span>Layout</span><select bind:value={cr.layout} aria-label="Vault layout"><option value="packed">Packed: deduplicated, compressed, can be encrypted</option><option value="plain">Plain: ordinary folders, opens in any OS</option></select></label>
        {#if cr.layout === "packed"}
          <label class="field"><span>Compression</span><select bind:value={cr.compression} aria-label="Compression"><option value="zstd">zstd</option><option value="lz4">LZ4 (fastest)</option><option value="none">none</option></select>
            {#if cr.compression === "zstd"}<input type="number" min="1" max="19" bind:value={cr.level} aria-label="zstd level" class="lvl" title="zstd level 1–19" />{/if}</label>
          <label class="field"><span>Deduplicate</span><input type="checkbox" bind:checked={cr.dedup} /></label>
          <label class="field"><span>Encryption</span><select bind:value={cr.encryption} aria-label="Encryption"><option value="none">none</option><option value="chacha20poly1305">ChaCha20-Poly1305</option><option value="aes256gcm">AES-256-GCM</option></select></label>
          {#if cr.encryption !== "none"}
            <label class="field"><span>Key</span><select bind:value={cr.key} aria-label="Key location"><option value="passphrase">Passphrase (Argon2id)</option><option value="enclave">Passphrase, key held in a micro VM</option></select></label>
            <label class="field"><span>Passphrase</span><input type="password" bind:value={cr.pass} autocomplete="new-password" aria-label="Vault passphrase" /></label>
            <label class="field"><span>Again</span><input type="password" bind:value={cr.pass2} autocomplete="new-password" aria-label="Vault passphrase again" /></label>
            <p class="hint">There is no recovery: lose the passphrase and the vault can't be opened. {#if cr.key === "enclave"}The key is generated inside a small virtual machine and never enters this app's memory; the VM starts when you unlock and stops when you lock.{/if}</p>
          {/if}
        {/if}
        <div class="row"><button class="primary" onclick={create} disabled={busy || !cr.path.trim()}>{busy ? "Creating…" : "Create vault"}</button><button class="ghost" onclick={() => (mode = "browse")}>Cancel</button></div>
      </section>
    {/if}

    {#if v && v.locked}
      <section class="card">
        <h4>Locked</h4>
        <p class="hint">{v.header.crypto?.key === "enclave" ? "The key is unwrapped inside a micro VM; this app never sees it." : "Enter the passphrase to read the catalog and files."}</p>
        <div class="row"><input type="password" bind:value={pass} aria-label="Unlock passphrase" onkeydown={(e) => e.key === "Enter" && unlock()} /><button class="primary" onclick={unlock} disabled={busy || !pass}>{busy ? "Unlocking…" : "Unlock"}</button></div>
      </section>
    {/if}

    {#if v && !v.locked}
      {@const st = stats ?? v.stats}
      {#if st}
        <p class="small faint" data-vault-stats>{st.projects} projects · {st.files} files · {bytes(st.logical_bytes)} of files in {bytes(st.vhdx_bytes)} on disk{#if v.header.layout === "packed"} · {v.header.compression.algo}{v.header.compression.level ? ` ${v.header.compression.level}` : ""}{v.header.dedup ? ", deduplicated" : ""}{:else} · plain folders{/if}</p>
        <details class="small" data-vault-stats-detail>
          <summary>Storage details</summary>
          <table class="kv">
            <tbody>
              <tr><th>Files (as archived)</th><td>{bytes(st.logical_bytes)}</td></tr>
              <tr><th>Stored after {v.header.layout === "packed" ? "compression and dedup" : "copying"}</th><td>{bytes(st.stored_bytes)}{#if st.logical_bytes > 0 && st.stored_bytes < st.logical_bytes} ({Math.round((1 - st.stored_bytes / st.logical_bytes) * 100)}% saved){/if}</td></tr>
              {#if v.header.layout === "packed"}<tr><th>Chunks</th><td>{st.chunks.toLocaleString()}</td></tr>{/if}
              <tr><th>Disk image</th><td>{bytes(st.vhdx_bytes)} used of {bytes(st.virtual_size)}</td></tr>
            </tbody>
          </table>
          {#if st.unclean}<p class="amber">The vault was not closed cleanly last time. Run Verify to check it.</p>{/if}
          <button class="ghost small" onclick={() => g(refresh)} disabled={busy}>Refresh</button>
        </details>
      {/if}
      {#if statsError}<p class="small amber">Could not read the vault's statistics: {statsError}</p>{/if}
      <div class="row">
        <button onclick={() => (mode = mode === "archive" ? "browse" : "archive")} class:primary={mode === "archive"}>Archive a project…</button>
        <button onclick={() => g(async () => { job = { job: "verify" }; await vaultApi.verify(); })} disabled={busy || !!job}>Verify</button>
        <input class="mid mono" placeholder="/mnt/backup/vault-mirror.vhdx" bind:value={mirrorDest} aria-label="Mirror destination" />
        <button onclick={() => g(async () => { job = { job: "mirror" }; await vaultApi.mirror(mirrorDest.trim()); })} disabled={busy || !!job || !mirrorDest.trim()}>Mirror</button>
      </div>

      {#if mode === "archive"}
        <section class="card" data-vault-archive>
          <h4>Archive a project</h4>
          <label class="field"><span>Folder</span><input class="mono" bind:value={ar.src} aria-label="Folder to archive" /></label>
          <label class="field"><span>Name in vault</span><input bind:value={ar.name} aria-label="Archive name" /></label>
          <label class="field"><span>Note</span><input bind:value={ar.note} placeholder="v1 shipped, final build files" aria-label="Archive note" /></label>
          <label class="field"><span>Skip build output</span><input type="checkbox" bind:checked={ar.drop} aria-label="Skip build output" /></label>
          <p class="hint">Skips node_modules, target, .pio, build, __pycache__, .venv and object files: they can be rebuilt.</p>
          <label class="field danger"><span>Then delete the folder</span><input type="checkbox" bind:checked={ar.remove} aria-label="Delete after archiving" /></label>
          <p class="hint">Only after every archived file is read back from the vault and matches the original.</p>
          <div class="row"><button class="primary" onclick={startArchive} disabled={busy || !!job || !ar.src.trim() || !ar.name.trim()}>Archive</button></div>
        </section>
      {/if}

      <div class="row"><input class="grow" placeholder="Search every archived project (notes, code symbols, BOM parts)…" bind:value={query} onkeydown={(e) => e.key === "Enter" && search()} aria-label="Search vault" /><button onclick={search}>Search</button></div>
      {#if hits.length}
        <ul class="hits" data-vault-hits>
          {#each hits as h (h.project + h.path)}
            <li><button class="link" onclick={async () => { await browse(h.project, h.path.includes("/") ? h.path.slice(0, h.path.lastIndexOf("/")) : ""); await show(h.project, { name: h.path, path: h.path, kind: "file", size: 0, mtime: 0 }); }}><strong>{h.project}</strong> <span class="mono">{h.path}</span></button><div class="snip small">{@html markSnippet(h.snippet)}</div></li>
          {/each}
        </ul>
      {/if}

      <div class="split">
        <ul class="projects" data-vault-projects>
          {#each projects as p (p.name)}
            <li class:on={sel === p.name}><button class="link" onclick={() => browse(p.name, "")}><strong>{p.name}</strong><span class="faint small">{new Date(p.archived_at * 1000).toLocaleDateString()} · {p.files} files · {bytes(p.bytes)}</span>{#if p.note}<span class="small">{p.note}</span>{/if}</button></li>
          {:else}
            <li class="faint">No projects yet.</li>
          {/each}
        </ul>
        {#if sel}
          <div class="browser">
            <div class="crumbs mono small"><button class="link" onclick={() => browse(sel!, "")}>{sel}</button>{#each dir ? dir.split("/") : [] as part, k (k)} / <button class="link" onclick={() => browse(sel!, dir.split("/").slice(0, k + 1).join("/"))}>{part}</button>{/each}</div>
            <ul class="entries" data-vault-entries>
              {#each entries as en (en.path)}
                <li><button class="link" onclick={() => show(sel!, en)}>{en.kind === "dir" ? "▸ " : en.kind === "symlink" ? "↪ " : ""}{en.name}</button><span class="faint small">{en.kind === "file" ? bytes(en.size) : ""}</span></li>
              {/each}
            </ul>
            {#if preview}
              <div class="preview" data-vault-preview><div class="small faint mono">{preview.path} · {bytes(preview.size)}</div>{#if preview.text !== null}<pre>{preview.text}</pre>{:else}<p class="faint">Binary file.</p>{/if}</div>
            {/if}
            <div class="row">
              <input class="grow mono" placeholder="/home/me/projects/{sel}" bind:value={reviveDest} aria-label="Revive into" />
              <label class="small"><input type="checkbox" bind:checked={reviveRemove} /> remove from vault</label>
              <button class="primary" onclick={revive} disabled={busy || !!job || !reviveDest.trim()}>Revive</button>
              <button class="ghost" onclick={remove} disabled={busy || !!job}>Remove</button>
            </div>
          </div>
        {/if}
      </div>
    {/if}

    {#if enclave && (enclave.running || v?.header.crypto?.key === "enclave")}
      <section class="card" data-enclave>
        <h4>Key VM</h4>
        {#if enclave.running}
          <p class="small">Running ({enclave.machine}, booted in {enclave.boot_ms} ms) · key {enclave.unlocked ? "unlocked" : "locked"} · {enclave.requests} requests · {enclave.sandboxed ? "QEMU sandboxed" : "no QEMU sandbox"} · {enclave.memory_locked ? "guest memory locked in RAM" : "guest memory may be swapped (raise the memory-lock limit to prevent it)"}</p>
          <button class="ghost" onclick={() => g(async () => { await vaultApi.enclaveStop(); await refresh(); })}>Stop VM</button>
        {:else}
          <p class="small faint">{enclave.available === false ? `Unavailable: ${enclave.reason}` : "Starts when you unlock."}</p>
        {/if}
      </section>
    {/if}
  </div>
</section>

<style>
  .row {
    display: flex;
    gap: 6px;
    align-items: center;
    flex-wrap: wrap;
    margin: 6px 0;
  }
  .grow {
    flex: 1;
    min-width: 200px;
  }
  .mid {
    width: 220px;
  }
  .lvl {
    width: 56px;
    margin-left: 6px;
  }
  .small {
    font-size: 11px;
  }
  .card {
    border: 1px solid var(--border);
    border-radius: 6px;
    padding: 8px 12px;
    margin: 8px 0;
    background: var(--panel-2);
  }
  h4 {
    margin: 0 0 6px;
    font-size: 12px;
  }
  .danger span {
    color: var(--red);
  }
  .split {
    display: grid;
    grid-template-columns: minmax(180px, 1fr) 2fr;
    gap: 10px;
    margin-top: 8px;
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  .projects li button {
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    width: 100%;
    padding: 4px 6px;
    text-align: left;
  }
  .projects li.on {
    background: var(--panel-2);
    border-radius: 4px;
  }
  .entries li {
    display: flex;
    justify-content: space-between;
    padding: 1px 0;
  }
  .preview pre {
    max-height: 320px;
    overflow: auto;
    background: var(--panel-2);
    padding: 6px;
    font-size: 11px;
    white-space: pre-wrap;
  }
  .hits li {
    padding: 3px 0;
    border-bottom: 1px solid var(--border);
  }
  .snip :global(mark) {
    background: color-mix(in srgb, var(--amber) 35%, transparent);
    color: inherit;
  }
  .progress {
    display: flex;
    gap: 8px;
    align-items: center;
    margin-bottom: 6px;
  }
  .chip.bad {
    color: var(--red);
  }
  .kv {
    border-collapse: collapse;
    margin: 4px 0;
  }
  .kv th {
    text-align: left;
    font-weight: normal;
    color: var(--fg-dim);
    padding: 1px 12px 1px 0;
  }
</style>
