<script lang="ts">
  import { errorText, openProject, toast } from "../state.svelte";
  import { workspaceApi, type Workspace } from "../vaultapi";

  // Encrypted workspaces (§3.4.3): a project inside a LUKS2 image, unlocked
  // and mounted when you open it, locked when you're done.
  let list = $state<Workspace[]>([]);
  let avail = $state<{ ok: boolean; reason?: string } | null>(null);
  let pick = $state<Workspace | null>(null);
  let pass = $state("");
  let creating = $state(false);
  let nw = $state({ image: "", size: 8, name: "", template: "blank", pass: "", pass2: "" });
  let busy = $state(false);

  async function load(): Promise<void> {
    avail = await workspaceApi.available().catch((e) => ({ ok: false, reason: errorText(e) }));
    list = avail.ok ? await workspaceApi.list() : [];
  }
  void load();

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

  const open = (w: Workspace) => g(async () => {
    const mount = w.mount ?? (await workspaceApi.open(w.image, pass));
    pass = "";
    pick = null;
    await openProject(mount);
  });

  const create = () => g(async () => {
    if (nw.pass !== nw.pass2) throw "The passphrases don't match.";
    const mount = await workspaceApi.create(nw.image.trim(), nw.size, nw.pass, nw.name.trim(), nw.template);
    nw.pass = nw.pass2 = "";
    creating = false;
    toast("Encrypted workspace created and unlocked.", "ok");
    await openProject(mount);
  });

  const lock = (w: Workspace) => g(async () => {
    await workspaceApi.close(w.image);
    toast(`${w.name} is locked.`, "ok");
    await load();
  });
</script>

<div class="card ws" data-workspaces>
  <h2>Encrypted workspaces</h2>
  {#if avail && !avail.ok}
    <p class="faint small">Not available here: {avail.reason}</p>
  {:else}
    <p class="faint small">For confidential builds: the project lives in an encrypted disk image (LUKS2) that is unlocked only while you work on it.</p>
    {#each list as w (w.image)}
      <div class="item">
        <button class="link" onclick={() => (w.mount ? open(w) : (pick = w))} disabled={!w.exists} title={w.image}><strong>{w.name}</strong> <span class="faint small mono">{w.image.split("/").pop()}</span></button>
        {#if w.mount}<span class="chip ok">unlocked</span><button class="ghost tiny" onclick={() => lock(w)}>Lock</button>{:else if !w.exists}<span class="faint small">missing</span><button class="ghost tiny" onclick={() => workspaceApi.forget(w.image).then(load)}>Forget</button>{/if}
      </div>
      {#if pick === w}
        <div class="row"><input type="password" bind:value={pass} placeholder="Passphrase" aria-label="Workspace passphrase" onkeydown={(e) => e.key === "Enter" && open(w)} /><button class="primary" onclick={() => open(w)} disabled={busy || !pass}>{busy ? "Unlocking…" : "Unlock"}</button></div>
      {/if}
    {/each}
    {#if creating}
      <div class="form" data-workspace-new>
        <input class="mono" bind:value={nw.image} placeholder="/home/me/secure/drone.luks" aria-label="Workspace image" />
        <input bind:value={nw.name} placeholder="Project name" aria-label="Workspace project name" />
        <div class="row"><label class="small">Size <select bind:value={nw.size} aria-label="Workspace size">{#each [1, 4, 8, 16, 32, 64] as s (s)}<option value={s}>{s} GiB</option>{/each}</select></label>
          <label class="small">Template <select bind:value={nw.template} aria-label="Workspace template"><option value="blank">Notebook</option><option value="arduino">Arduino sketch</option><option value="cad">OpenSCAD part</option></select></label></div>
        <input type="password" bind:value={nw.pass} placeholder="Passphrase (8+ characters)" autocomplete="new-password" aria-label="New workspace passphrase" />
        <input type="password" bind:value={nw.pass2} placeholder="Passphrase again" autocomplete="new-password" aria-label="New workspace passphrase again" />
        <p class="faint small">The image is sparse: it only takes the space its files use. There is no recovery without the passphrase.</p>
        <div class="row"><button class="primary" onclick={create} disabled={busy || !nw.image.trim() || !nw.name.trim()}>{busy ? "Creating…" : "Create"}</button><button class="ghost" onclick={() => (creating = false)}>Cancel</button></div>
      </div>
    {:else}
      <button onclick={() => (creating = true)}>New encrypted workspace…</button>
    {/if}
  {/if}
</div>

<style>
  .ws {
    grid-column: 1 / -1;
  }
  .item {
    display: flex;
    gap: 8px;
    align-items: center;
    padding: 2px 0;
  }
  .row {
    display: flex;
    gap: 6px;
    align-items: center;
    margin: 4px 0;
  }
  .form {
    display: flex;
    flex-direction: column;
    gap: 6px;
    max-width: 460px;
  }
  .small {
    font-size: 11px;
  }
  button.tiny {
    min-height: 0;
    padding: 0 6px;
  }
</style>
