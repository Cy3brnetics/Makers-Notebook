<script lang="ts">
  import { onMount } from "svelte";
  import { invoke } from "@tauri-apps/api/core";
  import {
    api,
    type FileDiff,
    type GraphRow,
    type RepoInfo,
    type RouteChanges,
    type VcsCommit,
    type VcsEngine,
    type VcsRoute,
    type VcsRoutes,
  } from "../api";
  import { app, errorText, hasKicadDiff, hasModelDiff, openFile, openKicadDiff, openModelDiff, refreshGit, toast , closeColumn } from "../state.svelte";

  import { ai, unifiedText } from "../ai.svelte";
  import { VIEW_LIMIT, fileVersionView, formatBytes, type FileVersionView } from "../fileversion";
  import { aiApi } from "../aiapi";
  import { assist } from "../assist.svelte";

  let { index }: { index: number } = $props();

  // ---- remotes, tags, merges (Phase 6)
  type RemoteView = { name: string; url: string; key: boolean };
  type Tag = { name: string; target: string; message: string };
  let remotes = $state<RemoteView[]>([]);
  let tags = $state<Tag[]>([]);
  let conflicts = $state<{ in_progress: boolean; files: string[] }>({ in_progress: false, files: [] });
  let newRemote = $state({ name: "origin", url: "" });
  let syncRemote = $state("");
  let tagName = $state("");
  let tagMsg = $state("");
  let tagPush = $state(true);
  let mergeFrom = $state("");
  let syncOut = $state<string | null>(null);
  let vaultKeys = $state<{ id: string; name: string }[]>([]);
  let keyFor = $state<Record<string, string>>({});

  async function loadRemote(): Promise<void> {
    if (!route?.exists) return;
    const r = current;
    [remotes, tags, conflicts] = await Promise.all([
      invoke<RemoteView[]>("vcs_remotes", { route: r }).catch(() => []),
      invoke<Tag[]>("vcs_tags", { route: r }).catch(() => []),
      invoke<{ in_progress: boolean; files: string[] }>("vcs_conflicts", { route: r }).catch(() => ({ in_progress: false, files: [] })),
    ]);
    if (!remotes.some((x) => x.name === syncRemote)) syncRemote = remotes[0]?.name ?? "";
    try {
      const v = await api.vaultKeys();
      vaultKeys = v.keys.map((k) => ({ id: k.id, name: k.name }));
      keyFor = Object.fromEntries(remotes.map((x) => [x.url, v.associations[`git:${x.url}`] ?? ""]));
    } catch {
      vaultKeys = [];
    }
  }

  const remoteOp = (f: () => Promise<unknown>, ok?: string) =>
    guard(async () => {
      await f();
      if (ok) toast(ok, "ok");
      await loadRemote();
    });

  const sync = (op: "fetch" | "pull" | "push") =>
    guard(async () => {
      syncOut = null;
      const out = await invoke<string>("vcs_sync", { route: current, op, remote: syncRemote || null, branch: null });
      syncOut = out.trim() || `${op} done`;
      toast(`${op[0].toUpperCase()}${op.slice(1)} done`, "ok");
      await loadAll();
      void refreshGit();
    });

  const resolve = (path: string | null, action: "ours" | "theirs" | "resolved" | "abort") =>
    guard(async () => {
      if (action === "abort" && !confirm("Abort the merge and go back to before it started?")) return;
      await invoke("vcs_resolve", { route: current, path: path ? (current ? `${current}/${path}` : path) : null, action });
      await loadAll();
    });

  const doMerge = () =>
    guard(async () => {
      if (!mergeFrom) throw "Pick a branch to merge.";
      const r = await invoke<{ merged: boolean; conflicts: string[]; output: string }>("vcs_merge", { route: current, branch: mergeFrom });
      toast(r.conflicts.length ? `${r.conflicts.length} conflict${r.conflicts.length === 1 ? "" : "s"}: resolve them below` : r.merged ? `Merged ${mergeFrom}` : "Merged into the working copy: commit to finish", r.conflicts.length ? "error" : "ok", 6000);
      await loadAll();
    });

  // ---- AI commit message: fills the box, never commits.
  let suggesting = $state(false);
  let suggestNote = $state<string | null>(null);
  const commitModel = $derived(assist.commitModel || ai.status?.privacy.default_model || ai.modelRef);

  async function suggestMessage(): Promise<void> {
    if (!commitModel) return toast("Pick a model in the AI chat or in Settings > AI first.", "info");
    suggesting = true;
    suggestNote = null;
    try {
      // Staged changes when there are any (Git), otherwise everything in this route.
      const useStaged = engine === "git" && staged.length > 0;
      const diffs = (await api.vcsDiff(current, null, useStaged)).filter((d) => !d.binary && d.hunks.length);
      if (!diffs.length) throw "There are no text changes to describe.";
      const prefix = current ? `${current}/` : "";
      // One item per file so the privacy policy applies to each path.
      const r = await aiApi.commitMessage(diffs.map((d) => ({ kind: "diff" as const, path: prefix + d.path, content: `diff ${d.path}\n${unifiedText(d)}` })), commitModel);
      message = r.message;
      const a = r.attribution;
      suggestNote = [
        `Suggested by ${a.class} ${a.provider}/${a.model} from the ${useStaged ? "staged" : "uncommitted"} changes. Edit it before you commit.`,
        r.omitted.length ? `${r.omitted.length} file${r.omitted.length === 1 ? " was" : "s were"} hidden from the model by the privacy policy.` : "",
        r.redactions ? `${r.redactions} secret${r.redactions === 1 ? "" : "s"} masked.` : "",
      ]
        .filter(Boolean)
        .join(" ");
    } catch (e) {
      toast(errorText(e), "error", 6000);
    } finally {
      suggesting = false;
    }
  }

  const ROW = 26;
  const LANE = 14;
  const COLORS = ["#06b6d4", "#f59e0b", "#10b981", "#a78bfa", "#f43f5e", "#84cc16"];

  let routes = $state<VcsRoutes | null>(null);
  let current = $state<string>("");
  let changes = $state<RouteChanges[]>([]);
  let info = $state<RepoInfo | null>(null);
  let history = $state<{ commits: VcsCommit[]; graph: GraphRow[] } | null>(null);
  /** Mercurial/Sapling: show the smartlog (your draft work) instead of the full log. */
  let smart = $state(true);
  let diff = $state<FileDiff[] | null>(null);
  let diffTitle = $state("");
  let message = $state("");
  let newBranch = $state("");
  let editing = $state(false);
  let draft = $state<VcsRoute[]>([]);
  let busy = $state(false);
  let error = $state<string | null>(null);

  const route = $derived(routes?.routes.find((r) => r.path === current) ?? null);
  const hgish = $derived(route?.engine === "mercurial" || route?.engine === "sapling");
  const mine = $derived(changes.find((c) => c.route.path === current) ?? null);
  const staged = $derived(mine?.changes.filter((c) => c.staged) ?? []);
  const engine = $derived<VcsEngine | null>(route?.engine ?? null);
  const totalChanges = $derived(changes.reduce((n, c) => n + c.changes.length, 0));

  /** Run one action at a time. Resolves true only when `f` ran and succeeded. */
  async function guard(f: () => Promise<void>): Promise<boolean> {
    if (busy) return false;
    busy = true;
    error = null;
    try {
      await f();
      return true;
    } catch (e) {
      error = errorText(e);
      return false;
    } finally {
      busy = false;
    }
  }

  async function loadAll(): Promise<void> {
    routes = await api.vcsRoutes();
    if (!routes.routes.find((r) => r.path === current)) current = routes.routes[routes.routes.length - 1]?.path ?? "";
    if (!routes.routes.length) return;
    changes = await api.vcsChanges();
    await loadRoute();
  }

  async function loadRoute(): Promise<void> {
    if (!route?.exists) {
      info = null;
      history = null;
      return;
    }
    [info, history] = await Promise.all([api.vcsBranches(current), smart && hgish ? api.vcsSmartlog(current, 200) : api.vcsLog(current, 200)]);
    await loadRemote();
  }

  const refresh = () => guard(async () => {
    await loadAll();
    void refreshGit();
  });

  const pick = (p: string) =>
    guard(async () => {
      current = p;
      diff = null;
      viewing = null;
      atRev = null;
      await loadRoute();
    });

  const showDiff = (path: string | null, isStaged: boolean) =>
    guard(async () => {
      diff = await api.vcsDiff(current, path, isStaged);
      viewing = null;
      diffTitle = path ? `${path}${isStaged ? " (staged)" : ""}` : `all changes in ${current || "root"}`;
    });

  // ---- view a file as it was at a commit (read-only)
  let atRev = $state<VcsCommit | null>(null);
  let atPath = $state("");
  let viewing = $state<{ path: string; rev: string; summary: string; view: FileVersionView } | null>(null);

  function chooseRev(c: VcsCommit): void {
    atRev = c;
    // Default to the file whose diff was open, else keep the last path.
    if (!atPath && diff?.length === 1) atPath = diff[0].path;
  }

  const viewAt = () =>
    guard(async () => {
      const c = atRev;
      const rel = atPath.trim().replace(/^\/+/, "");
      if (!c || !rel) throw "Enter the file's path in this route.";
      const at = await api.vcsFileAt(current ? `${current}/${rel}` : rel, c.id);
      viewing = { path: rel, rev: c.short.slice(0, 12), summary: c.summary, view: fileVersionView(at) };
      diff = null;
    });

  const toggleStage = (path: string, isStaged: boolean) =>
    guard(async () => {
      await api.vcsStage(current, [path], isStaged);
      changes = await api.vcsChanges();
    });

  const commit = (scope: "staged" | "all") =>
    guard(async () => {
      if (!message.trim()) throw "Write a commit message first.";
      const id = await api.vcsCommit(current, message, { type: scope });
      toast(`Committed ${id.slice(0, 12)}`, "ok");
      message = "";
      diff = null;
      await loadAll();
      void refreshGit();
    });

  const commitAll = () =>
    guard(async () => {
      if (!message.trim()) throw "Write a commit message first.";
      const res = await api.vcsCommitAll(message);
      const summary = res
        .map((r) => `${r.route.path || "/"} (${r.route.engine}): ${r.result.status === "committed" ? r.result.id.slice(0, 10) : r.result.status === "failed" ? `FAILED ${r.result.error}` : "no changes"}`)
        .join("\n");
      const failed = res.some((r) => r.result.status === "failed");
      toast(summary, failed ? "error" : "ok", 8000);
      if (!failed) message = "";
      await loadAll();
      void refreshGit();
    });

  const op = (o: Parameters<typeof api.vcsOp>[1], done: string) =>
    guard(async () => {
      await api.vcsOp(current, o);
      toast(done, "ok", 2000);
      await loadAll();
      window.dispatchEvent(new CustomEvent("mn:tree-refresh"));
      void refreshGit();
    });

  const init = (e: VcsEngine) =>
    guard(async () => {
      await api.vcsInit(e);
      toast(`Created a ${e} repository`, "ok");
      await loadAll();
      void refreshGit();
    });

  function editRoutes(): void {
    draft = (routes?.routes ?? []).map((r) => ({ path: r.path, engine: r.engine }));
    if (!draft.length) draft = [{ path: "", engine: "git" }];
    editing = true;
  }

  const saveRoutes = () =>
    guard(async () => {
      await api.vcsSetRoutes(draft.map((r) => ({ path: r.path.trim(), engine: r.engine })));
      editing = false;
      toast("Routes saved; repositories and ignore rules are in place.", "ok");
      await loadAll();
      window.dispatchEvent(new CustomEvent("mn:tree-refresh"));
    });

  const when = (t: number) => new Date(t * 1000).toLocaleString(undefined, { dateStyle: "short", timeStyle: "short" });
  const laneX = (l: number) => 8 + l * LANE;
  const graphWidth = $derived(Math.max(1, ...(history?.graph.map((g) => g.width) ?? [1])) * LANE + 8);

  onMount(refresh);
</script>

<section class="col" onfocusin={() => (app.focused = index)} style="--col-w: 820px">
  <header>
    <span class="name">Version control</span>
    {#if routes && routes.routes.length > 1}<span class="faint">{totalChanges} changes across {routes.routes.length} routes</span>{/if}
    <span class="spacer"></span>
    <button class="ghost" onclick={editRoutes} title="Assign engines to folders (.maker/vcs_routing.json)">Routes…</button>
    <button class="ghost" onclick={refresh} title="Refresh">⟳</button>
      <button class="ghost col-close" onclick={() => closeColumn(index)} aria-label="Close" title="Close (Ctrl+K W)">✕</button>
  </header>
  {#if error}<div class="notice err">{error}</div>{/if}

  <div class="col-body">
    {#if editing}
      <div class="routes">
        <p class="faint">Each folder gets its own repository. The most specific folder owns a file; parent engines ignore child folders through local settings, so no engine records another's files.</p>
        {#each draft as r, i (i)}
          <div class="rrow">
            <input class="mono" bind:value={r.path} placeholder="(project root)" aria-label="Folder" />
            <select bind:value={r.engine} aria-label="Engine">
              {#each ["git", "jj", "fossil", "mercurial", "sapling"] as const as e (e)}<option value={e} disabled={!routes?.tools[e]}>{e}{routes?.tools[e] ? "" : " (not installed)"}</option>{/each}
            </select>
            <button class="ghost" onclick={() => draft.splice(i, 1)} aria-label="Remove route">✕</button>
          </div>
        {/each}
        <div class="rrow">
          <button onclick={() => draft.push({ path: "", engine: "git" })}>+ Route</button>
          <span class="spacer"></span>
          <button class="ghost" onclick={() => (editing = false)}>Cancel</button>
          <button class="primary" onclick={saveRoutes} disabled={busy}>Apply</button>
        </div>
      </div>
    {:else if routes && !routes.routes.length}
      <p>This project has no repository.</p>
      <div class="rrow">
        {#each ["git", "jj", "fossil", "mercurial", "sapling"] as const as e (e)}
          <button onclick={() => init(e)} disabled={!routes.tools[e] || busy}>Create {e} repository</button>
        {/each}
      </div>
      <p class="faint">Or use Routes… to give folders different engines (e.g. jj for firmware, Fossil for CAD).</p>
    {:else if routes}
      <div class="tabs">
        {#each routes.routes as r (r.path)}
          {@const n = changes.find((c) => c.route.path === r.path)?.changes.length ?? 0}
          <button class="tab" class:on={r.path === current} onclick={() => pick(r.path)}>
            <span class="mono">{r.path || "/"}</span> <span class="eng {r.engine}">{r.engine}</span>{#if n}<span class="count">{n}</span>{/if}
          </button>
        {/each}
      </div>

      {#if route && !route.exists}
        <div class="notice warn">No {route.engine} repository at <code>{route.path || "/"}</code> yet. Open Routes… and Apply to create it.</div>
      {:else if mine}
        {#if mine.error}<div class="notice err">{mine.error}</div>{/if}
        <div class="split">
          <div class="left">
            <h4>
              Changes <span class="faint">({mine.changes.length})</span>
              <span class="spacer"></span>
              {#if mine.changes.length}<button class="ghost" onclick={() => showDiff(null, false)}>Diff all</button>{/if}
            </h4>
            {#if !mine.changes.length}<p class="faint">Working copy is clean.</p>{/if}
            {#each mine.changes as c (c.path + c.staged)}
              <div class="change">
                {#if engine === "git"}
                  <input type="checkbox" checked={c.staged} onchange={() => toggleStage(c.path, c.staged)} title={c.staged ? "Unstage" : "Stage"} />
                {:else if engine === "fossil" && c.kind === "untracked"}
                  <button class="ghost tiny" onclick={() => toggleStage(c.path, false)} title="Start tracking (fossil add)">+</button>
                {/if}
                <span class="kind {c.kind}">{c.kind[0].toUpperCase()}</span>
                <button class="link mono" onclick={() => showDiff(c.path, c.staged)} title="Show diff">{c.path}</button>
                {#if c.kind !== "deleted"}<button class="ghost tiny" onclick={() => openFile(c.path)} title="Open file">↗</button>{/if}
              </div>
            {/each}

            <textarea class="msg" bind:value={message} placeholder="Commit message" rows="3"></textarea>
            {#if suggestNote}<div class="faint small">{suggestNote}</div>{/if}
            <div class="rrow">
              <button
                class="ghost"
                onclick={suggestMessage}
                disabled={busy || suggesting || !ai.status?.configured || !mine.changes.length}
                title={ai.status?.configured
                  ? "Draft a commit message from the diff with the AI model. The diff passes the privacy firewall first; nothing is committed."
                  : "No AI provider configured (Settings > AI)."}>{suggesting ? "Suggesting…" : "Suggest message"}</button>
              {#if engine === "git"}
                <button onclick={() => commit("staged")} disabled={busy || !staged.length} title="Commit the staged files">Commit staged ({staged.length})</button>
              {/if}
              <button class="primary" onclick={() => commit("all")} disabled={busy || !mine.changes.length} title="Commit every change in this route (untracked files are added)">Commit all</button>
              {#if routes.routes.length > 1}
                <button onclick={commitAll} disabled={busy || !totalChanges} title="Commit every route that has changes, with this message">Commit all routes</button>
              {/if}
            </div>

            {#if info}
              <h4>Branches <span class="faint">({info.engine === "jj" ? "bookmarks" : "branches"})</span></h4>
              <div class="rrow">
                <select
                  value={info.branches.find((b) => b.current)?.name ?? ""}
                  onchange={(e) => op({ op: "switch_branch", name: (e.target as HTMLSelectElement).value }, "Switched")}
                  aria-label="Switch branch"
                >
                  {#if !info.branches.some((b) => b.current)}<option value="">(none checked out)</option>{/if}
                  {#each info.branches as b (b.name)}<option value={b.name}>{b.name}</option>{/each}
                </select>
                <input bind:value={newBranch} placeholder="new branch" aria-label="New branch name" />
                <button onclick={() => op({ op: "create_branch", name: newBranch.trim() }, `Created ${newBranch}`).then((ok) => { if (ok) newBranch = ""; })} disabled={busy || !newBranch.trim()}>Create</button>
              </div>
              <h4>Merge</h4>
              <div class="rrow">
                <select bind:value={mergeFrom} aria-label="Branch to merge">
                  <option value="">branch…</option>
                  {#each info.branches.filter((b) => !b.current) as b (b.name)}<option value={b.name}>{b.name}</option>{/each}
                </select>
                <button onclick={doMerge} disabled={busy || !mergeFrom || conflicts.in_progress} title="Merge into the current branch (a snapshot is taken first)">Merge into current</button>
              </div>
              {#if conflicts.files.length || conflicts.in_progress}
                <div class="conflicts">
                  <b class="bad">{conflicts.files.length ? `${conflicts.files.length} conflicted file${conflicts.files.length === 1 ? "" : "s"}` : "Merge in progress: all conflicts resolved"}</b>
                  {#each conflicts.files as f (f)}
                    <div class="rrow small">
                      <button class="link mono" onclick={() => openFile(current ? `${current}/${f}` : f)} title="Edit the conflict markers by hand">{f}</button>
                      <span class="spacer"></span>
                      {#if info.engine !== "fossil"}
                        <button class="ghost" onclick={() => resolve(f, "ours")} title="Keep the current branch's version">Ours</button>
                        <button class="ghost" onclick={() => resolve(f, "theirs")} title="Take the merged branch's version">Theirs</button>
                      {/if}
                      <button class="ghost" onclick={() => resolve(f, "resolved")} title="I fixed the markers by hand">Mark resolved</button>
                    </div>
                  {/each}
                  <div class="rrow">
                    <button class="ghost" onclick={() => resolve(null, "abort")}>Abort merge</button>
                    {#if !conflicts.files.length}<span class="faint small">Commit to finish the merge.</span>{/if}
                  </div>
                </div>
              {/if}

              <h4>Remotes</h4>
              {#each remotes as rm (rm.name)}
                <div class="rrow small">
                  <label><input type="radio" name="sync-remote" value={rm.name} bind:group={syncRemote} /> <b>{rm.name}</b></label>
                  <span class="mono faint url" title={rm.url}>{rm.url}</span>
                  <span class="spacer"></span>
                  {#if vaultKeys.length && info.engine !== "fossil"}
                    <select
                      value={keyFor[rm.url] ?? ""}
                      onchange={(e) => remoteOp(() => api.vaultAssociate(`git:${rm.url}`, e.currentTarget.value || null), "Key binding saved")}
                      title="SSH key from the vault for this remote (default: your SSH agent and ~/.ssh)"
                      aria-label="Key for {rm.name}">
                      <option value="">ssh agent</option>
                      {#each vaultKeys as k (k.id)}<option value={k.id}>{k.name}</option>{/each}
                    </select>
                  {/if}
                  <button class="ghost tiny" onclick={() => confirm(`Remove remote ${rm.name}?`) && remoteOp(() => invoke("vcs_remote_set", { route: current, name: rm.name, url: null }))}>✕</button>
                </div>
              {:else}<p class="faint small">No remotes.</p>{/each}
              <div class="rrow">
                <button onclick={() => sync("fetch")} disabled={busy || !remotes.length}>Fetch</button>
                <button onclick={() => sync("pull")} disabled={busy || !remotes.length} title={info.engine === "git" ? "Fast-forward only; diverged branches need a merge" : info.engine === "jj" ? "jj fetches; rebase or merge afterwards" : "fossil pull + update"}>Pull</button>
                <button onclick={() => sync("push")} disabled={busy || !remotes.length} title={info.engine === "jj" ? "Pushes tracked bookmarks" : "Pushes the current branch"}>Push</button>
              </div>
              {#if syncOut}<pre class="out small">{syncOut}</pre>{/if}
              <div class="rrow small">
                <input bind:value={newRemote.name} class="nm" aria-label="Remote name" />
                <input bind:value={newRemote.url} placeholder="git@github.com:you/repo.git" aria-label="Remote URL" />
                <button class="ghost" onclick={() => remoteOp(() => invoke("vcs_remote_set", { route: current, name: newRemote.name.trim(), url: newRemote.url.trim() }), "Remote added").then((ok) => { if (ok) newRemote.url = ""; })} disabled={busy || !newRemote.url.trim()}>Add remote</button>
              </div>

              {#if info.engine !== "jj"}
                <h4>Tags</h4>
                <div class="rrow small">
                  <input bind:value={tagName} placeholder="v1.0.0" aria-label="Tag name" class="nm" />
                  <input bind:value={tagMsg} placeholder="message" aria-label="Tag message" />
                  {#if remotes.length}<label><input type="checkbox" bind:checked={tagPush} /> push</label>{/if}
                  <button class="ghost" onclick={() => remoteOp(() => invoke("vcs_tag", { route: current, name: tagName.trim(), message: tagMsg, pushTo: tagPush && remotes.length ? syncRemote || remotes[0].name : null }), `Tagged ${tagName}`).then((ok) => { if (ok) { tagName = ""; tagMsg = ""; } })} disabled={busy || !tagName.trim()}>Tag</button>
                </div>
                {#each tags.slice(0, 12) as t (t.name)}<div class="small mono"><b>{t.name}</b> <span class="faint">{t.target} {t.message}</span></div>{/each}
              {/if}

              {#if info.engine === "git"}
                <h4>Stash</h4>
                <div class="rrow">
                  <button onclick={() => op({ op: "stash_push", message: message || "WIP" }, "Stashed")} disabled={!mine.changes.length}>Stash changes</button>
                </div>
                {#each info.stashes as s (s.index)}
                  <div class="rrow small"><span class="mono">{s.message}</span><span class="spacer"></span><button class="ghost" onclick={() => op({ op: "stash_pop", index: s.index }, "Restored")}>Pop</button></div>
                {/each}
              {:else}
                <h4>Undo</h4>
                <div class="rrow">
                  <button onclick={() => confirm(info?.engine === "jj" ? "Undo the last jj operation?" : "Undo the last fossil update/merge/revert?") && op({ op: "undo" }, "Undone")}>Undo last operation</button>
                  {#if info.engine === "jj"}
                    <button onclick={() => confirm("Redo the last undone jj operation?") && op({ op: "redo" }, "Redone")}>Redo operation</button>
                  {/if}
                </div>
                {#each info.operations.slice(0, 8) as o (o.id)}
                  <div class="small mono faint">{o.id} {o.description}</div>
                {/each}
              {/if}
            {/if}
          </div>

          <div class="right">
            {#if viewing}
              <h4>
                <span class="mono">{viewing.path}</span> <span class="faint">at {viewing.rev} (read-only)</span>
                <span class="spacer"></span>
                <button class="ghost" onclick={() => (viewing = null)} aria-label="Close file view">✕</button>
              </h4>
              <div class="faint small vsum">{viewing.summary}</div>
              {#if viewing.view.kind === "missing"}
                <p class="faint">This file did not exist at {viewing.rev}. Check the path: it is relative to <code>{current || "/"}</code>.</p>
              {:else if viewing.view.kind === "binary"}
                <p class="faint">Binary file, {formatBytes(viewing.view.size)}. It is not shown as text.</p>
              {:else}
                {#if viewing.view.truncated}<p class="faint small">Showing the first {formatBytes(VIEW_LIMIT)} of {formatBytes(viewing.view.size)}.</p>{/if}
                {#if viewing.view.size === 0}<p class="faint">Empty file.</p>{:else}<pre class="fileat mono">{viewing.view.text}</pre>{/if}
              {/if}
            {:else if diff}
              <h4>{diffTitle}<span class="spacer"></span><button class="ghost" onclick={() => (diff = null)}>✕</button></h4>
              {#if !diff.length}<p class="faint">No textual changes.</p>{/if}
              {#each diff as f (f.path)}
                <div class="dfile">
                  <div class="dhead mono">{f.old_path ? `${f.old_path} → ` : ""}{f.path} <span class="add">+{f.added}</span> <span class="rem">−{f.removed}</span>
                    {#if hasModelDiff(f.path)}<button class="ghost" onclick={() => openModelDiff(current ? `${current}/${f.path}` : f.path)} title="Open the 3D view with a visual diff against the last commit">3D diff</button>{/if}
                    {#if hasKicadDiff(f.path)}<button class="ghost" onclick={() => openKicadDiff(current ? `${current}/${f.path}` : f.path)} title="Open the KiCad file with a visual diff against the last commit">Visual diff</button>{/if}</div>
                  {#if f.binary}<p class="faint">Binary file.</p>{/if}
                  {#each f.hunks as h, hi (hi)}
                    <div class="hunk mono faint">{h.header}</div>
                    {#each h.lines as l, li (li)}
                      <div class="dl mono {l.kind}"><span class="no">{l.old ?? ""}</span><span class="no">{l.new ?? ""}</span><span class="tx">{l.kind === "add" ? "+" : l.kind === "remove" ? "−" : " "}{l.text}</span></div>
                    {/each}
                  {/each}
                </div>
              {/each}
            {:else if history}
              <h4>{smart && hgish ? "Smartlog" : "History"} <span class="faint">({history.commits.length})</span>{#if hgish}<button class="ghost tiny" data-smartlog onclick={() => { smart = !smart; void loadRoute(); }}>{smart ? "Full log" : "Smartlog"}</button>{/if}</h4>
              {#if atRev}
                <form class="rrow small" onsubmit={(e) => { e.preventDefault(); void viewAt(); }}>
                  <span class="faint">View at <span class="mono">{atRev.short.slice(0, 8)}</span>:</span>
                  <input class="mono" bind:value={atPath} placeholder="path in {current || '/'} (e.g. src/main.c)" aria-label="File path to view at this commit" list="vcs-at-paths" />
                  <datalist id="vcs-at-paths">{#each mine.changes as c (c.path + c.staged)}<option value={c.path}></option>{/each}</datalist>
                  <button type="submit" disabled={busy || !atPath.trim()}>View this version</button>
                  <button type="button" class="ghost tiny" onclick={() => (atRev = null)} aria-label="Cancel">✕</button>
                </form>
              {:else}
                <p class="faint small">Pick a commit's "view" to read a file as it was then.</p>
              {/if}
              <div class="hist" style:height="{history.commits.length * ROW}px">
                <svg class="graph" width={graphWidth} height={history.commits.length * ROW} aria-hidden="true">
                  {#each history.graph as g, i (i)}
                    {#each g.edges as e, k (k)}
                      {#if i + 1 < history.graph.length}
                        <path
                          d="M{laneX(e.from_lane)},{i * ROW + ROW / 2} C{laneX(e.from_lane)},{i * ROW + ROW} {laneX(e.to_lane)},{i * ROW + ROW} {laneX(e.to_lane)},{(i + 1) * ROW + ROW / 2}"
                          stroke={COLORS[e.to_lane % COLORS.length]}
                        />
                      {/if}
                    {/each}
                  {/each}
                  {#each history.graph as g, i (i)}
                    <circle cx={laneX(g.lane)} cy={i * ROW + ROW / 2} r={history.commits[i].head ? 5 : 3.5} fill={history.commits[i].head ? "var(--bg)" : COLORS[g.lane % COLORS.length]} stroke={COLORS[g.lane % COLORS.length]} stroke-width="2" />
                  {/each}
                </svg>
                <div class="rows" style:margin-left="{graphWidth}px">
                  {#each history.commits as c (c.id)}
                    <div class="crow" class:head={c.head} title="{c.id}\n{c.author} · {when(c.time)}">
                      {#each c.refs as r (r)}<span class="ref" class:change={r.startsWith("change:")}>{r.replace("change: ", "")}</span>{/each}
                      <span class="sum">{c.summary}</span>
                      <span class="meta mono faint">{c.short.slice(0, 8)} · {c.author} · {when(c.time)}</span>
                      <button class="ghost tiny" class:on={atRev?.id === c.id} onclick={() => chooseRev(c)} title="View a file as it was in this commit (read-only)">view</button>
                    </div>
                  {/each}
                </div>
              </div>
            {/if}
          </div>
        </div>
      {/if}
    {/if}
  </div>
</section>

<style>
  .fileat {
    margin: 4px 0;
    padding: 6px 8px;
    max-height: 70vh;
    overflow: auto;
    font-size: 12px;
    background: var(--panel-2);
    border: 1px solid var(--border);
    white-space: pre;
  }
  .vsum {
    margin-bottom: 4px;
  }
  .crow .tiny.on {
    color: var(--cyan);
  }
  .conflicts {
    border: 1px solid var(--red);
    padding: 4px 6px;
    margin: 4px 0;
  }
  .url {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    max-width: 180px;
  }
  .nm {
    width: 80px;
  }
  .out {
    max-height: 120px;
    overflow: auto;
    background: var(--panel-2);
    padding: 4px;
    white-space: pre-wrap;
  }
  .tiny {
    min-height: 0;
    padding: 0 4px;
    font-size: 11px;
  }
  h4 {
    display: flex;
    align-items: center;
    gap: 6px;
    margin: 12px 0 4px;
    font-size: 12px;
    color: var(--fg-dim);
  }
  .tabs {
    display: flex;
    gap: 4px;
    flex-wrap: wrap;
    margin-bottom: 6px;
  }
  .tab {
    gap: 6px;
    font-size: 12px;
  }
  .tab.on {
    border-color: var(--cyan);
  }
  .eng {
    font-size: 10px;
    padding: 0 5px;
    border-radius: 6px;
    background: var(--panel-2);
  }
  .eng.git {
    color: #f97316;
  }
  .eng.jj {
    color: #a78bfa;
  }
  .eng.fossil {
    color: #10b981;
  }
  .count {
    font-size: 10px;
    color: var(--amber);
  }
  .split {
    display: grid;
    grid-template-columns: minmax(260px, 40%) 1fr;
    gap: 12px;
  }
  .left,
  .right {
    min-width: 0;
  }
  .change {
    display: flex;
    align-items: center;
    gap: 6px;
    font-size: 12px;
    min-height: 22px;
  }
  .kind {
    width: 16px;
    text-align: center;
    font-size: 11px;
    font-weight: 600;
  }
  .kind.added,
  .kind.untracked {
    color: var(--green);
  }
  .kind.modified,
  .kind.renamed {
    color: var(--amber);
  }
  .kind.deleted,
  .kind.conflicted {
    color: var(--red);
  }
  .link {
    min-height: 0;
    padding: 0;
    border: none;
    background: transparent;
    text-align: left;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    justify-content: flex-start;
    flex: 1;
  }
  .tiny {
    min-height: 0;
    padding: 0 4px;
  }
  .msg {
    width: 100%;
    margin-top: 8px;
    background: var(--bg);
    color: var(--fg);
    border: 1px solid var(--border);
    border-radius: 4px;
    padding: 6px;
    resize: vertical;
  }
  .rrow {
    display: flex;
    gap: 6px;
    align-items: center;
    flex-wrap: wrap;
    margin: 4px 0;
  }
  .rrow input {
    flex: 1;
    min-width: 100px;
  }
  .small {
    font-size: 11px;
  }
  .routes {
    max-width: 560px;
  }
  .dfile {
    margin-bottom: 10px;
    border: 1px solid var(--border);
  }
  .dhead {
    padding: 4px 8px;
    background: var(--panel-2);
    font-size: 12px;
  }
  .add {
    color: var(--green);
  }
  .rem {
    color: var(--red);
  }
  .hunk {
    padding: 2px 8px;
    font-size: 11px;
    background: var(--panel);
  }
  .dl {
    display: flex;
    font-size: 12px;
    white-space: pre;
  }
  .dl.add {
    background: rgba(16, 185, 129, 0.12);
  }
  .dl.remove {
    background: rgba(239, 68, 68, 0.12);
  }
  .no {
    width: 40px;
    flex: none;
    text-align: right;
    padding-right: 6px;
    color: var(--fg-faint);
  }
  .tx {
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .hist {
    position: relative;
  }
  .graph {
    position: absolute;
    left: 0;
    top: 0;
  }
  .graph path {
    fill: none;
    stroke-width: 2;
  }
  .crow {
    height: 26px;
    display: flex;
    align-items: center;
    gap: 6px;
    font-size: 12px;
    white-space: nowrap;
    overflow: hidden;
  }
  .crow.head .sum {
    color: var(--cyan);
  }
  .sum {
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .meta {
    margin-left: auto;
    font-size: 10px;
    flex: none;
  }
  .ref {
    font-size: 10px;
    padding: 0 5px;
    border-radius: 6px;
    background: var(--cyan-dim);
    color: var(--cyan);
    flex: none;
  }
  .ref.change {
    background: var(--panel-2);
    color: #a78bfa;
  }
</style>
