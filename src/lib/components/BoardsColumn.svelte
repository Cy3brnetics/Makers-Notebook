<script lang="ts">
  import { onMount } from "svelte";
  import { api } from "../api";
  import { codeApi, type Board, type BoardOption, type Library, type Platform } from "../codeapi";
  import { app, errorText, toast , closeColumn } from "../state.svelte";

  // Board Manager, Library Manager and board picker (arduino-cli).
  let { index }: { index: number } = $props();
  type Tab = "boards" | "cores" | "libraries";
  let tab = $state<Tab>("boards");
  let busy = $state<string | null>(null);

  let boards = $state<Board[]>([]);
  let boardQuery = $state("");
  let options = $state<BoardOption[]>([]);
  let optFor = $state("");

  let cores = $state<Platform[]>([]);
  let coreQuery = $state("");
  let libs = $state<Library[]>([]);
  let libQuery = $state("");
  let installedLibs = $state<Library[]>([]);

  const current = $derived(app.project?.loaded.config.build.fqbn ?? null);
  const shownBoards = $derived(boards.filter((b) => !boardQuery || `${b.name} ${b.fqbn}`.toLowerCase().includes(boardQuery.toLowerCase())).slice(0, 200));

  async function guard(label: string, f: () => Promise<unknown>, ok?: string): Promise<void> {
    if (busy) return;
    busy = label;
    try {
      await f();
      if (ok) toast(ok, "ok", 2500);
    } catch (e) {
      toast(errorText(e), "error", 8000);
    } finally {
      busy = null;
    }
  }

  const loadBoards = () => guard("Loading boards…", async () => (boards = await codeApi.boardsAll()));
  const loadCores = () => guard("Searching…", async () => (cores = coreQuery.trim() ? await codeApi.coreSearch(coreQuery) : await codeApi.coreList()));
  const loadLibs = () =>
    guard("Searching…", async () => {
      installedLibs = await codeApi.libList();
      libs = libQuery.trim() ? await codeApi.libSearch(libQuery) : installedLibs;
    });

  const useBoard = (fqbn: string) =>
    guard("Saving…", async () => {
      if (!app.project) throw "Open a project first.";
      const cfg = $state.snapshot(app.project.loaded.config);
      cfg.build.fqbn = fqbn;
      if (cfg.build.toolchain === "none") {
        cfg.build.toolchain = "arduino-cli";
        cfg.build.enabled = true;
      }
      app.project = await api.saveConfig(cfg);
    }, `Board set to ${fqbn}`);

  const showOptions = (fqbn: string) =>
    guard("Reading board…", async () => {
      options = await codeApi.boardOptions(fqbn);
      optFor = fqbn;
    });

  /** `vendor:arch:board:opt=value,...` from the chosen menu values. */
  function withOptions(): string {
    const picks = options.map((o) => `${o.option}=${(document.getElementById(`opt-${o.option}`) as HTMLSelectElement | null)?.value ?? o.values.find((v) => v[2])?.[0] ?? o.values[0][0]}`);
    return picks.length ? `${optFor}:${picks.join(",")}` : optFor;
  }

  const coreAct = (p: Platform, remove: boolean) =>
    guard(remove ? `Removing ${p.id}…` : `Installing ${p.id}… (this can take minutes)`, async () => {
      if (remove && !confirm(`Remove the ${p.id} core?`)) return;
      await codeApi.coreInstall(remove ? p.id : `${p.id}${p.latest ? `@${p.latest}` : ""}`, remove);
      await loadCores();
      boards = [];
    }, remove ? "Core removed" : "Core installed");

  const libAct = (l: Library, remove: boolean) =>
    guard(remove ? `Removing ${l.name}…` : `Installing ${l.name}…`, async () => {
      await codeApi.libInstall(remove ? l.name : `${l.name}${l.latest ? `@${l.latest}` : ""}`, remove);
      await loadLibs();
    }, remove ? "Library removed" : "Library installed");

  onMount(() => {
    void loadBoards();
  });
</script>

<section class="col" style="--col-w: 620px" onfocusin={() => (app.focused = index)}>
  <header>
    <span class="name">Boards & libraries</span>
    {#each [["boards", "Boards"], ["cores", "Board Manager"], ["libraries", "Library Manager"]] as [id, label] (id)}
      <button class="ghost" class:on={tab === id} onclick={() => { tab = id as Tab; if (id === "cores" && !cores.length) void loadCores(); if (id === "libraries" && !libs.length) void loadLibs(); }}>{label}</button>
    {/each}
    <span class="spacer"></span>
    <button class="ghost" onclick={() => guard("Updating indexes…", () => codeApi.updateIndex(), "Indexes updated")} title="arduino-cli core/lib update-index">Update indexes</button>
      <button class="ghost col-close" onclick={() => closeColumn(index)} aria-label="Close" title="Close (Ctrl+K W)">✕</button>
  </header>
  <div class="col-body">
    {#if busy}<div class="notice small">{busy}</div>{/if}
    {#if tab === "boards"}
      <div class="row">
        <input type="search" bind:value={boardQuery} placeholder="Search installed boards (name or FQBN)" aria-label="Search boards" />
        <span class="faint small">project: <span class="mono">{current ?? "none"}</span></span>
      </div>
      {#each shownBoards as b (b.fqbn)}
        <div class="item" class:cur={current?.startsWith(b.fqbn)}>
          <span>{b.name}</span> <span class="mono faint small">{b.fqbn}</span>
          <span class="spacer"></span>
          <button class="ghost tiny" onclick={() => showOptions(b.fqbn)}>options</button>
          <button class="ghost tiny" onclick={() => useBoard(b.fqbn)}>use</button>
        </div>
        {#if optFor === b.fqbn && options.length}
          <div class="opts">
            {#each options as o (o.option)}
              <label class="field small"><span>{o.label}</span>
                <select id="opt-{o.option}">{#each o.values as [v, label, sel] (v)}<option value={v} selected={sel}>{label}</option>{/each}</select>
              </label>
            {/each}
            <button onclick={() => useBoard(withOptions())}>Use with these options</button>
          </div>
        {/if}
      {:else}<p class="faint small">{boards.length ? "No match." : "No boards: install a core in the Board Manager."}</p>{/each}
    {:else if tab === "cores"}
      <div class="row">
        <input type="search" bind:value={coreQuery} placeholder="esp32, rp2040, stm32, teensy… (empty = installed)" onkeydown={(e) => e.key === "Enter" && loadCores()} aria-label="Search cores" />
        <button onclick={loadCores} disabled={!!busy}>Search</button>
      </div>
      <p class="hint">Third-party cores (ESP32, RP2040) need their index URL in arduino-cli's config (<span class="mono">board_manager.additional_urls</span>).</p>
      {#each cores as p (p.id)}
        <div class="item">
          <div class="grow">
            <b>{p.name || p.id}</b> <span class="mono faint small">{p.id}</span>
            <div class="faint small">{p.maintainer}{p.boards.length ? ` · ${p.boards.slice(0, 6).join(", ")}${p.boards.length > 6 ? "…" : ""}` : ""}</div>
          </div>
          {#if p.installed}
            <span class="small ok">{p.installed}</span>
            {#if p.latest && p.latest !== p.installed}<button class="ghost tiny" onclick={() => coreAct(p, false)}>update to {p.latest}</button>{/if}
            <button class="ghost tiny" onclick={() => coreAct(p, true)}>remove</button>
          {:else}
            <button class="ghost tiny" onclick={() => coreAct(p, false)} disabled={!!busy}>install {p.latest ?? ""}</button>
          {/if}
        </div>
      {:else}<p class="faint small">Nothing found.</p>{/each}
    {:else}
      <div class="row">
        <input type="search" bind:value={libQuery} placeholder="Search the library index (empty = installed)" onkeydown={(e) => e.key === "Enter" && loadLibs()} aria-label="Search libraries" />
        <button onclick={loadLibs} disabled={!!busy}>Search</button>
      </div>
      {#each libs as l (l.name)}
        <div class="item">
          <div class="grow">
            <b>{l.name}</b> <span class="faint small">{l.author}</span>
            <div class="small">{l.sentence}</div>
            <div class="faint small">{l.category}</div>
          </div>
          {#if l.installed}
            <span class="small ok">{l.installed}</span>
            {#if l.latest && l.latest !== l.installed}<button class="ghost tiny" onclick={() => libAct(l, false)}>update</button>{/if}
            <button class="ghost tiny" onclick={() => libAct(l, true)}>remove</button>
          {:else}
            <button class="ghost tiny" onclick={() => libAct(l, false)} disabled={!!busy}>install {l.latest ?? ""}</button>
          {/if}
        </div>
      {:else}<p class="faint small">Nothing found.</p>{/each}
    {/if}
  </div>
</section>

<style>
  .row {
    display: flex;
    gap: 6px;
    align-items: center;
    margin: 4px 0;
  }
  .row input {
    flex: 1;
  }
  .item {
    display: flex;
    gap: 6px;
    align-items: center;
    padding: 3px 0;
    border-bottom: 1px solid var(--border);
    font-size: 12px;
  }
  .item.cur {
    background: color-mix(in srgb, var(--accent) 8%, transparent);
  }
  .grow {
    flex: 1;
    min-width: 0;
  }
  .spacer {
    flex: 1;
  }
  .opts {
    padding: 4px 12px;
    border-bottom: 1px solid var(--border);
  }
  .tiny {
    min-height: 0;
    padding: 0 4px;
    font-size: 11px;
  }
  .small {
    font-size: 11px;
  }
  button.on {
    color: var(--amber);
  }
</style>
