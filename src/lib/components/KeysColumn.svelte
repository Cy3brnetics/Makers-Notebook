<script lang="ts">
  import { open } from "@tauri-apps/plugin-dialog";
  import { app, closeColumn, errorText, openFile, toast } from "../state.svelte";
  import {
    commitSigText,
    durationText,
    keysApi,
    shares,
    toProjectPaths,
    verdictText,
    verdictTone,
    type CommitSig,
    type Overview,
    type SecretFinding,
    type ShareEvent,
    type StatusLine,
    type VerifyResult,
  } from "../keys.svelte";
  import { humanBytes } from "../web.svelte";

  // Keys (ADR 0028): one place for the keys that sign a project, the people
  // you trust or encrypt for, code-protected sharing, and how protected the
  // project is. Private keys stay in the encrypted key vault.
  let { index }: { index: number } = $props();

  type Tab = "keys" | "sign" | "encrypt" | "share" | "status";
  let tab = $state<Tab>("keys");
  let ov = $state<Overview | null>(null);
  let busy = $state<string | null>(null);

  // vault
  let pass = $state("");
  let pass2 = $state("");
  let newKeyName = $state("");
  let importName = $state("");
  let importText = $state("");
  let importPass = $state("");
  // contacts
  let cName = $state("");
  let cKey = $state("");
  // sign
  let principal = $state("");
  let verifyResults = $state<VerifyResult[]>([]);
  let snapshot = $state<{ manifest: string; created: string; files: number; verdict: VerifyResult["verdict"]; diff: { added: string[]; removed: string[]; changed: string[] } } | null>(null);
  let commits = $state<CommitSig[]>([]);
  // encrypt
  let encFor = $state<Record<string, boolean>>({});
  let encMe = $state(true);
  let armor = $state(false);
  let encOut = $state<string[]>([]);
  // share
  let shareLan = $state(true);
  let shareServer = $state(false);
  let sending = $state<{ id: number; code: string; files: string[] } | null>(null);
  let recvCode = $state("");
  let receiving = $state<number | null>(null);
  // status
  let report = $state<{ lines: StatusLine[]; secrets: SecretFinding[] } | null>(null);

  const project = $derived(ov?.project ?? null);
  const unlocked = $derived(!!ov?.vault.unlocked);
  const signKey = $derived(ov?.keys.find((k) => k.id === project?.settings.key_id) ?? null);

  async function refresh(): Promise<void> {
    try {
      ov = await keysApi.overview();
      if (project && !principal) principal = project.settings.principal;
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  async function act<T>(name: string, fn: () => Promise<T>, ok?: string | ((r: T) => string)): Promise<T | undefined> {
    busy = name;
    try {
      const r = await fn();
      if (ok) toast(typeof ok === "string" ? ok : ok(r), "ok");
      return r;
    } catch (e) {
      toast(errorText(e), "error", 12000);
      return undefined;
    } finally {
      busy = null;
      await refresh();
    }
  }

  async function unlock(create: boolean): Promise<void> {
    if (create && pass !== pass2) return void toast("The passphrases don't match", "error");
    if (create && pass.length < 10) return void toast("Use at least 10 characters (a few words is best)", "error");
    await act("vault", () => keysApi.vaultOpen(pass, create), create ? "Key vault created" : undefined);
    pass = pass2 = "";
  }

  async function pick(filters?: { name: string; extensions: string[] }[]): Promise<string[] | null> {
    if (!project) return null;
    const r = await open({ multiple: true, defaultPath: project.root, filters });
    if (!r) return null;
    const list = Array.isArray(r) ? r : [r];
    try {
      return toProjectPaths(project.root, list.map(String));
    } catch (e) {
      toast(errorText(e), "error");
      return null;
    }
  }

  async function setProject(keyId: string | null, signCommits: boolean): Promise<void> {
    const name = principal.trim() || ov?.keys.find((k) => k.id === keyId)?.name || "me";
    const r = await act("project", () => keysApi.projectSet(keyId, name, signCommits), signCommits ? "Commits and tags in this project are now signed" : undefined);
    if (r) ov = r;
  }

  async function signFiles(): Promise<void> {
    const p = await pick();
    if (p?.length) await act("sign", () => keysApi.signRelease(p), (r) => `Signed ${r.sigs.length} file(s); checksums in ${r.sums}`);
  }

  async function verifyFiles(): Promise<void> {
    const p = await pick();
    if (p?.length) verifyResults = (await act("verify", () => keysApi.verify(p))) ?? [];
  }

  async function loadCommits(): Promise<void> {
    commits = await keysApi.gitLog(15).catch(() => []);
  }

  async function encrypt(): Promise<void> {
    const p = await pick();
    if (!p?.length) return;
    const ids = Object.keys(encFor).filter((k) => encFor[k]);
    encOut = (await act("enc", () => keysApi.encrypt(p, ids, encMe, armor), (r) => `Encrypted ${r.length} file(s)`)) ?? [];
  }

  async function decrypt(): Promise<void> {
    const p = await pick([{ name: "age files", extensions: ["age"] }]);
    if (p?.length) encOut = (await act("dec", () => keysApi.decrypt(p), (r) => `Decrypted ${r.length} file(s)`)) ?? [];
  }

  async function startSend(): Promise<void> {
    const p = await pick();
    if (!p?.length) return;
    const r = await act("share", () => keysApi.shareSend(p, shareLan, shareServer));
    if (r) sending = { ...r, files: p };
  }

  async function startReceive(): Promise<void> {
    const id = await act("recv", () => keysApi.shareReceive(recvCode, shareServer));
    if (id != null) receiving = id;
  }

  const sendEvents = $derived(sending ? (shares.events[sending.id] ?? []) : []);
  const recvEvents = $derived(receiving != null ? (shares.events[receiving] ?? []) : []);
  const last = (ev: ShareEvent[], kind: ShareEvent["kind"]) => [...ev].reverse().find((e) => e.kind === kind);
  const finished = (ev: ShareEvent[]) => ev.some((e) => e.kind === "done" || e.kind === "error");
  const offer = $derived(last(recvEvents, "offer"));
  const sendProgress = $derived(last(sendEvents, "progress"));
  const sendDone = $derived(last(sendEvents, "done"));
  const sendError = $derived(last(sendEvents, "error"));
  const recvProgress = $derived(last(recvEvents, "progress"));
  const recvDone = $derived(last(recvEvents, "done"));
  const recvError = $derived(last(recvEvents, "error"));
  const answered = $state<Record<number, boolean>>({});

  function statusText(s?: string): string {
    switch (s) {
      case "waiting":
        return "Waiting for the other side to enter the code…";
      case "looking for the sender":
        return "Looking for the sender on this network…";
      case "trying your server":
        return "Not on this network; trying your server…";
      default:
        return s ? s[0].toUpperCase() + s.slice(1) + "…" : "";
    }
  }

  async function loadStatus(): Promise<void> {
    report = (await act("status", () => keysApi.status())) ?? null;
  }

  const areas: { id: StatusLine["area"]; label: string }[] = [
    { id: "storage", label: "Storage" },
    { id: "keys", label: "Keys" },
    { id: "signing", label: "Signing" },
    { id: "secrets", label: "Secrets" },
    { id: "share", label: "Sharing" },
  ];

  $effect(() => {
    void refresh();
    const t = setInterval(() => void refresh(), 15000);
    return () => clearInterval(t);
  });

  $effect(() => {
    if (tab === "sign") void loadCommits();
    if (tab === "status" && !report) void loadStatus();
  });
</script>

<section class="col" onfocusin={() => (app.focused = index)}>
  <header>
    <span class="name">Keys</span>
    {#if ov}
      <span class="chip {!ov.vault.exists ? '' : unlocked ? 'warn' : 'ok'}" title={!ov.vault.exists ? "Create one to sign, decrypt and share" : unlocked ? "Lock it when you're done" : "Private keys are sealed"}>{ov.vault.exists ? (unlocked ? "vault open" : "vault locked") : "no vault"}</span>
      {#if ov.signing_open_secs}<span class="chip warn" title="git can sign through the app until then">signing {durationText(ov.signing_open_secs)}</span>{/if}
    {/if}
    <span class="spacer"></span>
    <div class="tabs" role="tablist">
      {#each [["keys", "Keys"], ["sign", "Sign"], ["encrypt", "Encrypt"], ["share", "Share"], ["status", "Status"]] as [id, label] (id)}
        <button role="tab" class:on={tab === id} onclick={() => (tab = id as Tab)}>{label}</button>
      {/each}
    </div>
    <button class="ghost col-close" onclick={() => closeColumn(index)} aria-label="Close" title="Close (Ctrl+K W)">✕</button>
  </header>

  <div class="col-body body">
    {#if ov && !unlocked && tab !== "status"}
      <form
        class="card unlock"
        onsubmit={(e) => {
          e.preventDefault();
          void unlock(!ov!.vault.exists);
        }}
      >
        <strong>{ov.vault.exists ? "Unlock the key vault" : "Create a key vault"}</strong>
        <span class="faint small">{ov.vault.exists ? "Signing, decrypting and signed shares need your keys." : "Your private keys live here, sealed with AES-256-GCM under your passphrase (Argon2id). The same vault serves Remote lab."}</span>
        <div class="bar">
          <input class="grow" type="password" bind:value={pass} placeholder="Passphrase" autocomplete="current-password" />
          {#if !ov.vault.exists}<input class="grow" type="password" bind:value={pass2} placeholder="Again" autocomplete="new-password" />{/if}
          <button class="primary" type="submit" disabled={!!busy || !pass}>{ov.vault.exists ? "Unlock" : "Create"}</button>
          {#if ov.vault.exists}<button type="button" class="ghost" onclick={() => act("vault", keysApi.vaultOpenKeychain)} title="Use the passphrase remembered in the OS keychain">Keychain</button>{/if}
        </div>
      </form>
    {/if}

    {#if tab === "keys"}
      {#if unlocked}
        <section class="group">
          <h4>Your keys <button class="ghost small" onclick={() => act("vault", keysApi.vaultLock, "Key vault locked")}>Lock vault</button></h4>
          {#if !ov?.keys.length}<p class="faint small">No keys yet. Make one below: it signs, decrypts, and logs in to SSH hosts.</p>{/if}
          {#each ov?.keys ?? [] as k (k.id)}
            <div class="row">
              <div class="grow">
                <strong>{k.name}</strong> <span class="faint small">{k.algorithm}</span>
                {#if k.id === project?.settings.key_id}<span class="chip ok">signs this project</span>{/if}
                <div class="mono small faint">{k.fingerprint}</div>
              </div>
              <button class="ghost small" onclick={() => navigator.clipboard.writeText(k.public).then(() => toast("Public key copied: give it to people who check your signatures or encrypt for you", "ok"))}>Copy public key</button>
              {#if project && k.id !== project.settings.key_id && k.can_sign}<button class="ghost small" onclick={() => setProject(k.id, project!.settings.sign_commits)}>Use for this project</button>{/if}
            </div>
          {/each}
          <form
            class="bar"
            onsubmit={(e) => {
              e.preventDefault();
              void act("gen", () => keysApi.vaultGenerate(newKeyName.trim() || "me"), (k) => `Made ${k.name}`).then(() => (newKeyName = ""));
            }}
          >
            <input class="grow" bind:value={newKeyName} placeholder="Name for a new key, e.g. gabe@workbench" />
            <button type="submit" disabled={!!busy}>New Ed25519 key</button>
          </form>
          <details>
            <summary class="small faint">Import an existing private key</summary>
            <div class="stack">
              <input bind:value={importName} placeholder="Name" />
              <textarea class="mono small" rows="4" bind:value={importText} placeholder="-----BEGIN OPENSSH PRIVATE KEY-----"></textarea>
              <div class="bar">
                <input class="grow" type="password" bind:value={importPass} placeholder="Its passphrase, if it has one" />
                <button disabled={!importText.trim() || !!busy} onclick={() => act("imp", () => keysApi.vaultImport(importName.trim() || "imported", importText, importPass || null), "Imported").then(() => (importText = importPass = ""))}>Import</button>
              </div>
            </div>
          </details>
        </section>
      {/if}

      <section class="group">
        <h4>People</h4>
        <p class="faint small">Their public keys let you check what they signed and encrypt files only they can open.</p>
        {#each ov?.contacts ?? [] as c (c.id)}
          {@const trustedHere = !!project?.allowed_signers.some((s) => s.fingerprint === c.fingerprint)}
          <div class="row">
            <div class="grow">
              <strong>{c.name}</strong>
              {#if c.verified}<span class="chip ok" title="You checked this fingerprint with them">verified</span>{/if}
              <div class="mono small faint">{c.fingerprint}</div>
            </div>
            <label class="small inline" title="You compared this fingerprint with them in person or over a channel you trust"><input type="checkbox" checked={c.verified} onchange={(e) => act("c", () => keysApi.contactVerify(c.id, e.currentTarget.checked))} /> Checked</label>
            {#if project}<label class="small inline" title="May sign this project's commits and files (.maker/allowed_signers)"><input type="checkbox" checked={trustedHere} onchange={(e) => act("c", () => keysApi.trust(c.name, c.key, e.currentTarget.checked))} /> Signs this project</label>{/if}
            <button class="ghost small warn" onclick={() => confirm(`Remove ${c.name}?`) && act("c", () => keysApi.contactRemove(c.id))}>Remove</button>
          </div>
        {/each}
        <div class="stack">
          <input bind:value={cName} placeholder="Name" />
          <textarea class="mono small" rows="2" bind:value={cKey} placeholder="Their public key: ssh-ed25519 AAAA…"></textarea>
          <div class="bar">
            <span class="faint small grow">Compare the fingerprint with them before you rely on it.</span>
            <button disabled={!cName.trim() || !cKey.trim() || !!busy} onclick={() => act("c", () => keysApi.contactAdd(cName, cKey), (c) => `Added ${c.name}: ${c.fingerprint}`).then((r) => r && (cName = cKey = ""))}>Add person</button>
          </div>
        </div>
      </section>
    {:else if tab === "sign"}
      {#if !project}<p class="faint small pad">Open a project first.</p>{:else}
        <section class="group">
          <h4>This project</h4>
          <div class="row2">
            <span>Signing key</span>
            <select value={project.settings.key_id ?? ""} disabled={!unlocked} onchange={(e) => setProject(e.currentTarget.value || null, project!.settings.sign_commits && !!e.currentTarget.value)}>
              <option value="">{unlocked ? "(none)" : "unlock the vault to choose"}</option>
              {#each ov?.keys.filter((k) => k.can_sign) ?? [] as k (k.id)}<option value={k.id}>{k.name}</option>{/each}
            </select>
          </div>
          <div class="row2">
            <span title="How you appear in .maker/allowed_signers">Name</span>
            <input bind:value={principal} placeholder="gabe" onchange={() => project?.settings.key_id && setProject(project.settings.key_id, project.settings.sign_commits)} />
          </div>
          <label class="small inline" title={project.git ? "git asks Maker's Notebook to sign each commit and tag (also from the terminal)" : "not a git repository"}>
            <input type="checkbox" checked={project.settings.sign_commits} disabled={!project.git || !project.settings.key_id || !!busy} onchange={(e) => setProject(project!.settings.key_id, e.currentTarget.checked)} />
            Sign every commit and tag
          </label>
          {#if project.settings.sign_commits}
            <div class="bar">
              {#if ov?.signing_open_secs}
                <span class="okline small grow">Signing unlocked for {durationText(ov.signing_open_secs)}: commits from the app and the terminal are signed.</span>
                <button class="ghost small" onclick={() => act("sig", keysApi.signingLock)}>Lock signing</button>
              {:else}
                <span class="warnline small grow">Signing is locked: git commits will stop with a message until you unlock it.</span>
                {#each [1, 8, 24] as h (h)}<button class="small" disabled={!unlocked || !!busy} onclick={() => act("sig", () => keysApi.signingUnlock(h))}>{h} h</button>{/each}
              {/if}
            </div>
          {/if}
          {#if project.allowed_signers.length}
            <details>
              <summary class="small faint">{project.allowed_signers.length} allowed signer(s) in .maker/allowed_signers</summary>
              {#each project.allowed_signers as s (s.fingerprint)}<div class="small"><strong>{s.name}</strong> <span class="mono faint">{s.fingerprint}</span> <span class="faint">{s.namespaces?.join(", ") ?? "all"}</span></div>{/each}
            </details>
          {/if}
        </section>

        <section class="group">
          <h4>Files and releases</h4>
          <div class="bar">
            <button disabled={!signKey || !unlocked || !!busy} onclick={signFiles} title="Writes file.sig beside each file, plus SHA256SUMS and SHA256SUMS.sig">Sign files…</button>
            <button disabled={!!busy} onclick={verifyFiles} title="Pick files, their .sig, a SHA256SUMS or a snapshot manifest">Verify files…</button>
            <span class="faint small">Anyone can check with ssh-keygen -Y verify and .maker/allowed_signers.</span>
          </div>
          {#each verifyResults as r (r.path)}
            <div class="result {verdictTone(r.verdict)}">
              <div><span class="mono small">{r.path}</span> <span class="badge {verdictTone(r.verdict)}">{verdictText(r.verdict)}</span></div>
              {#if r.files}<div class="small">{#each r.files as f (f.path)}<span class="mono {f.state === 'ok' ? 'okline' : 'errline'}">{f.path}: {f.state}</span> {/each}</div>{/if}
              {#if r.diff}<div class="small">{r.diff.added.length + r.diff.removed.length + r.diff.changed.length === 0 ? "The project still matches." : `${r.diff.changed.length} changed, ${r.diff.added.length} added, ${r.diff.removed.length} removed since ${r.created}`}</div>{/if}
            </div>
          {/each}
        </section>

        <section class="group">
          <h4>Whole-project snapshot</h4>
          <div class="bar">
            <button disabled={!signKey || !unlocked || !!busy} onclick={() => act("snap", keysApi.snapshotSign, (r) => `Signed a snapshot of ${r.files} files: ${r.manifest}`)}>Sign snapshot</button>
            <button disabled={!project.latest_snapshot || !!busy} onclick={async () => (snapshot = (await act("snapv", () => keysApi.snapshotVerify())) ?? null)}>Check against latest</button>
            <span class="faint small">{project.latest_snapshot ?? "none yet"}</span>
          </div>
          {#if snapshot}
            <div class="result {verdictTone(snapshot.verdict)}">
              <div><span class="badge {verdictTone(snapshot.verdict)}">{verdictText(snapshot.verdict)}</span> <span class="small faint">{snapshot.files} files, {snapshot.created}</span></div>
              {#if !snapshot.diff.added.length && !snapshot.diff.removed.length && !snapshot.diff.changed.length}
                <div class="okline small">Every file still matches the snapshot.</div>
              {:else}
                {#each [["changed", snapshot.diff.changed], ["added", snapshot.diff.added], ["removed", snapshot.diff.removed]] as [label, list] (label)}
                  {#if (list as string[]).length}<div class="small"><strong>{label}:</strong> <span class="mono">{(list as string[]).slice(0, 20).join(", ")}{(list as string[]).length > 20 ? ` … ${(list as string[]).length - 20} more` : ""}</span></div>{/if}
                {/each}
              {/if}
            </div>
          {/if}
        </section>

        {#if project.git}
          <section class="group">
            <h4>Recent commits <button class="ghost small" onclick={loadCommits}>refresh</button></h4>
            {#each commits as c (c.id)}
              {@const s = commitSigText(c.status)}
              <div class="small commit"><span class="mono faint">{c.id}</span> <span class="badge {s.tone}">{s.text}</span> {c.subject} <span class="faint">{c.signer || c.author}</span></div>
            {/each}
            {#if !commits.length}<p class="faint small">No commits.</p>{/if}
          </section>
        {/if}
      {/if}
    {:else if tab === "encrypt"}
      {#if !project}<p class="faint small pad">Open a project first.</p>{:else}
        <section class="group">
          <h4>Encrypt files for people</h4>
          <p class="faint small">Only the people you pick can open them, with their own private key. The format is age, so the age and rage tools can open them too.</p>
          {#each ov?.contacts ?? [] as c (c.id)}
            <label class="small inline"><input type="checkbox" bind:checked={encFor[c.id]} /> {c.name} <span class="mono faint">{c.fingerprint.slice(0, 20)}…</span></label>
          {/each}
          <label class="small inline" title="So you can open it again yourself"><input type="checkbox" bind:checked={encMe} disabled={!signKey} /> Me ({signKey?.name ?? "choose a project key in Sign"})</label>
          <label class="small inline"><input type="checkbox" bind:checked={armor} /> Text output (paste-able in an email or chat)</label>
          <div class="bar">
            <button class="primary" disabled={!!busy || (!Object.values(encFor).some(Boolean) && !(encMe && signKey))} onclick={encrypt}>Encrypt files…</button>
            <button disabled={!unlocked || !!busy} onclick={decrypt}>Decrypt .age files…</button>
          </div>
          {#each encOut as p (p)}<button class="link mono small" onclick={() => openFile(p)}>{p}</button>{/each}
        </section>
      {/if}
    {:else if tab === "share"}
      {#if !project}<p class="faint small pad">Open a project first.</p>{:else}
        <section class="group">
          <h4>Send</h4>
          <p class="faint small">You get a code; the other person types it in their Maker's Notebook. The code is the key: anyone without it can't read or change anything, and a wrong guess ends the share.</p>
          <div class="bar">
            <label class="small inline"><input type="checkbox" bind:checked={shareLan} /> This network</label>
            <label class="small inline" title="Through your own Maker's Notebook server (the one set up for sync). It only ever sees encrypted data."><input type="checkbox" bind:checked={shareServer} /> Through my server</label>
            <span class="spacer"></span>
            <button class="primary" disabled={!!busy || (!!sending && !finished(sendEvents))} onclick={startSend}>Share files…</button>
          </div>
          {#if sending}
            <div class="card">
              <div class="code mono">{sending.code}</div>
              <div class="bar">
                <button class="ghost small" onclick={() => navigator.clipboard.writeText(sending!.code)}>Copy code</button>
                <span class="small faint grow">{sending.files.length} file(s){signKey && unlocked ? `, signed as ${signKey.name}` : ", unsigned (unlock the vault to sign)"}</span>
                {#if !finished(sendEvents)}<button class="ghost small warn" onclick={() => keysApi.shareCancel(sending!.id)}>Cancel</button>{/if}
              </div>
              {#if !finished(sendEvents)}<div class="small">{statusText(last(sendEvents, "status")?.status)}</div>{/if}
              {#if sendProgress?.total}<div class="bar-track"><div class="bar-fill" style:width="{((sendProgress.done ?? 0) / sendProgress.total) * 100}%"></div></div><div class="small faint">{humanBytes(sendProgress.done)} / {humanBytes(sendProgress.total)}</div>{/if}
              {#if sendDone}<div class={sendDone.accepted ? "okline small" : "warnline small"}>{sendDone.accepted ? `Delivered over ${sendDone.via === "relay" ? "your server" : "the local network"}: ${sendDone.saved?.join(", ")}` : "They declined."}</div>{/if}
              {#if sendError}<div class="errline small">{sendError.error}</div>{/if}
            </div>
          {/if}
        </section>

        <section class="group">
          <h4>Receive</h4>
          <form
            class="bar"
            onsubmit={(e) => {
              e.preventDefault();
              void startReceive();
            }}
          >
            <input class="grow mono" bind:value={recvCode} placeholder="417-amber-falcon" spellcheck="false" autocomplete="off" />
            <button class="primary" type="submit" disabled={!recvCode.trim() || !!busy || (receiving != null && !finished(recvEvents))}>Receive</button>
          </form>
          <p class="faint small">Files go to <code>shared/</code> in this project, and are kept only if their checksums match.</p>
          {#if receiving != null}
            <div class="card">
              {#if !offer && !finished(recvEvents)}<div class="small">{statusText(last(recvEvents, "status")?.status)}</div>{/if}
              {#if offer && !answered[receiving] && !finished(recvEvents)}
                <div><strong>{offer.from}</strong> wants to send {offer.files?.length} file(s), {humanBytes(offer.total)} ({offer.via === "relay" ? "through your server" : "on this network"})</div>
                {#if offer.verdict}<div><span class="badge {verdictTone(offer.verdict)}">{verdictText(offer.verdict)}</span></div>{/if}
                <ul class="small mono">{#each offer.files ?? [] as f (f.sha256)}<li>{f.name} <span class="faint">{humanBytes(f.size)}</span></li>{/each}</ul>
                <div class="bar">
                  <button class="primary" onclick={() => { answered[receiving!] = true; void keysApi.shareAnswer(receiving!, true); }}>Accept</button>
                  <button class="ghost" onclick={() => { answered[receiving!] = true; void keysApi.shareAnswer(receiving!, false); }}>Decline</button>
                </div>
              {/if}
              {#if recvProgress?.total && answered[receiving]}<div class="bar-track"><div class="bar-fill" style:width="{((recvProgress.done ?? 0) / recvProgress.total) * 100}%"></div></div>{/if}
              {#if recvDone}
                {#if recvDone.accepted}{#each recvDone.saved ?? [] as s (s)}<button class="link mono small" onclick={() => openFile(s)}>{s}</button>{/each}{:else}<div class="faint small">Declined; nothing was saved.</div>{/if}
              {/if}
              {#if recvError}<div class="errline small">{recvError.error}</div>{/if}
              {#if !finished(recvEvents)}<div class="bar"><button class="ghost small warn" onclick={() => keysApi.shareCancel(receiving!)}>Cancel</button></div>{/if}
            </div>
          {/if}
        </section>
      {/if}
    {:else if tab === "status"}
      {#if !project}<p class="faint small pad">Open a project first.</p>{:else}
        <div class="bar">
          <span class="faint small grow">How well {project.name} is protected, and what to do about it.</span>
          <button class="small" disabled={!!busy} onclick={loadStatus}>{busy === "status" ? "Checking…" : "Check again"}</button>
        </div>
        {#if report}
          {#each areas as a (a.id)}
            {@const lines = report.lines.filter((l) => l.area === a.id)}
            {#if lines.length}
              <section class="group">
                <h4>{a.label}</h4>
                {#each lines as l (l.title)}
                  <div class="sline"><span class="dot {l.level}"></span><div><div>{l.title}</div><div class="small faint">{l.detail}</div></div></div>
                {/each}
                {#if a.id === "secrets" && report.secrets.length}
                  <div class="secrets">
                    {#each report.secrets.slice(0, 100) as s (s.path + s.line + s.kind)}
                      <button class="link small mono" onclick={() => openFile(s.path, s.line ? { line: s.line, column: 1 } : undefined)}>{s.path}{s.line ? `:${s.line}` : ""}</button>
                      <span class="small">{s.kind}</span>
                      <span class="small {s.tracked ? 'errline' : 'faint'}">{s.tracked ? "in git" : ""}</span>
                    {/each}
                  </div>
                {/if}
              </section>
            {/if}
          {/each}
        {:else}<p class="faint small">Checking…</p>{/if}
      {/if}
    {/if}
  </div>
</section>

<style>
  .body {
    display: flex;
    flex-direction: column;
    gap: 8px;
    padding: 8px 10px;
    overflow: auto;
  }
  .tabs {
    display: inline-flex;
    gap: 2px;
  }
  .tabs button {
    padding: 1px 8px;
    font-size: 12px;
    background: transparent;
    border: 1px solid transparent;
    border-radius: var(--radius);
  }
  .tabs button.on {
    border-color: var(--accent);
    color: var(--accent);
  }
  .chip,
  .badge {
    font-size: 11px;
    padding: 0 6px;
    border-radius: 999px;
    border: 1px solid var(--border-strong);
  }
  .chip.ok,
  .badge.ok,
  .okline {
    color: var(--ok-fg, var(--accent));
    border-color: currentColor;
  }
  .chip.warn,
  .badge.warn,
  .warnline,
  .warn {
    color: var(--warn-fg, var(--accent-2));
    border-color: currentColor;
  }
  .badge.err,
  .errline {
    color: var(--err-fg, var(--accent-2));
    border-color: currentColor;
  }
  .group {
    display: flex;
    flex-direction: column;
    gap: 6px;
    border-top: 1px solid var(--border);
    padding-top: 6px;
  }
  .card {
    border: 1px solid var(--border);
    border-radius: var(--radius);
    padding: 8px;
    display: flex;
    flex-direction: column;
    gap: 6px;
    background: var(--panel);
  }
  .unlock {
    border-color: var(--accent);
  }
  .bar,
  .row,
  .row2 {
    display: flex;
    gap: 6px;
    align-items: center;
    flex-wrap: wrap;
  }
  .row {
    padding: 4px 0;
    border-bottom: 1px dashed var(--border);
  }
  .row2 > span:first-child {
    min-width: 90px;
  }
  .stack {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .grow {
    flex: 1;
    min-width: 0;
  }
  .inline {
    display: inline-flex;
    gap: 6px;
    align-items: center;
  }
  .code {
    font-size: 26px;
    letter-spacing: 0.04em;
    text-align: center;
    padding: 6px 0;
    color: var(--accent);
    user-select: all;
  }
  .result {
    border-left: 3px solid var(--border-strong);
    padding: 2px 8px;
  }
  .result.ok {
    border-color: var(--ok-fg, var(--accent));
  }
  .result.warn {
    border-color: var(--warn-fg, var(--accent-2));
  }
  .result.err {
    border-color: var(--err-fg, var(--accent-2));
  }
  .commit {
    display: flex;
    gap: 6px;
    align-items: baseline;
    flex-wrap: wrap;
  }
  .sline {
    display: grid;
    grid-template-columns: 14px 1fr;
    gap: 6px;
    align-items: start;
  }
  .dot {
    width: 9px;
    height: 9px;
    border-radius: 50%;
    margin-top: 5px;
    background: var(--border-strong);
  }
  .dot.ok {
    background: var(--ok-fg, var(--accent));
  }
  .dot.warn {
    background: var(--warn-fg, var(--accent-2));
  }
  .dot.bad {
    background: var(--err-fg, var(--accent-2));
  }
  .secrets {
    display: grid;
    grid-template-columns: auto auto 1fr;
    gap: 2px 10px;
    padding-left: 20px;
  }
  .link {
    background: none;
    border: none;
    padding: 0;
    color: var(--accent);
    text-align: left;
    cursor: pointer;
  }
  .bar-track {
    height: 4px;
    background: var(--border);
    border-radius: 2px;
    overflow: hidden;
  }
  .bar-fill {
    height: 100%;
    background: var(--accent);
  }
  h4 {
    margin: 4px 0 2px;
    font-size: 12px;
    color: var(--fg-dim);
    display: flex;
    gap: 8px;
    align-items: center;
  }
  .small {
    font-size: 12px;
  }
  .pad {
    margin: 0;
    padding: 4px 2px;
  }
  .spacer {
    flex: 1;
  }
  ul {
    margin: 0;
    padding-left: 18px;
  }
</style>
