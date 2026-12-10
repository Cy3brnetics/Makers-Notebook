<script lang="ts">
  // The Design column's parts browser: primitives, every indexed OpenSCAD
  // library part (search, library and catalog filters), the featured parts,
  // and the project's own .scad / mesh files. Drag into the view, or click to
  // add at the origin.
  import { api } from "../../api";
  import { libraryApi, type Featured, type Part } from "../../library.svelte";
  import { errorText, openSingleton } from "../../state.svelte";
  import { PART_MIME, PRIMITIVES } from "../../design/doc";
  import { isOwnOutput, isPlaceableFile, type PartPick } from "../../design/files";

  let { designPath, onadd }: { designPath: string; onadd: (p: PartPick) => void } = $props();

  type Tab = "shapes" | "library" | "featured" | "files";
  let tab = $state<Tab>("library");
  let query = $state("");
  let lib = $state<string>("");
  let cat = $state<string>("");
  let parts = $state.raw<Part[]>([]);
  let libs = $state.raw<{ dir: string; count: number }[]>([]);
  let cats = $state.raw<{ name: string; count: number }[]>([]);
  let total = $state(0);
  let featured = $state.raw<Featured[]>([]);
  let files = $state.raw<string[]>([]);
  let filesLoaded = false;
  let busy = $state(false);
  let error = $state("");
  let timer: ReturnType<typeof setTimeout> | undefined;

  async function search(): Promise<void> {
    busy = true;
    error = "";
    try {
      if (tab === "library") {
        const r = await libraryApi.parts(query.trim(), lib || null, cat || null);
        parts = r.parts.filter((p) => p.kind !== "function");
        libs = r.libs;
        cats = (r.categories ?? []).filter((c) => c.count > 0);
        total = r.total;
      } else if (tab === "featured") {
        featured = await libraryApi.featured(query.trim());
      } else if (tab === "files" && !filesLoaded) {
        files = await walk();
        filesLoaded = true;
      }
    } catch (e) {
      error = errorText(e);
    } finally {
      busy = false;
    }
  }

  const SKIP = new Set([".git", ".maker", "node_modules", "target", "build", "dist", ".pio", ".venv"]);
  async function walk(): Promise<string[]> {
    const out: string[] = [];
    const queue: [string, number][] = [["", 0]];
    while (queue.length && out.length < 400) {
      const [dir, depth] = queue.shift()!;
      const entries = await api.listDir(dir).catch(() => []);
      for (const e of entries) {
        if (e.is_dir) {
          if (depth < 5 && !SKIP.has(e.name) && !e.name.startsWith(".")) queue.push([e.path, depth + 1]);
        } else if (isPlaceableFile(e.path) && !isOwnOutput(e.path, designPath)) out.push(e.path);
      }
    }
    return out.sort();
  }

  function soon(): void {
    clearTimeout(timer);
    timer = setTimeout(search, 220);
  }

  $effect(() => {
    void tab;
    void search();
  });

  const shownFiles = $derived(query.trim() ? files.filter((f) => f.toLowerCase().includes(query.trim().toLowerCase())) : files);
  const drag = (e: DragEvent, p: PartPick) => e.dataTransfer?.setData(PART_MIME, JSON.stringify(p));
  const libPick = (p: Part): PartPick => ({ kind: "library", lib: p.lib, name: p.name, includes: p.includes, call: p.call });
  const featPick = (f: Featured): PartPick => ({ kind: "library", lib: f.lib, name: f.title, includes: f.includes, call: f.code });
</script>

<div class="parts">
  <div class="tabs" role="tablist" aria-label="Part sources">
    {#each [["shapes", "Shapes"], ["library", "Library"], ["featured", "Featured"], ["files", "Files"]] as const as [k, l] (k)}
      <button role="tab" aria-selected={tab === k} class:on={tab === k} onclick={() => (tab = k)}>{l}</button>
    {/each}
  </div>

  {#if tab === "shapes"}
    <div class="palette">
      {#each PRIMITIVES as s (s)}
        <button class="chip" draggable="true" title="Drag into the view (or click to add at the origin)" ondragstart={(e) => drag(e, { kind: "primitive", shape: s })} onclick={() => onadd({ kind: "primitive", shape: s })}>{s}</button>
      {/each}
    </div>
  {:else}
    <input class="q" type="search" bind:value={query} oninput={soon} placeholder={tab === "files" ? "Filter project files" : "Search parts (M3 screw, 608, nema17…)"} aria-label="Search parts" />
    {#if tab === "library"}
      <div class="row">
        <select bind:value={lib} onchange={search} aria-label="Library">
          <option value="">All libraries{total ? ` (${total})` : ""}</option>
          {#each libs as l (l.dir)}<option value={l.dir}>{l.dir} ({l.count})</option>{/each}
        </select>
      </div>
      {#if cats.length}
        <div class="cats" role="group" aria-label="Catalogs">
          <button class="chip" class:on={!cat} onclick={() => { cat = ""; void search(); }}>All</button>
          {#each cats as c (c.name)}
            <button class="chip" class:on={cat === c.name} onclick={() => { cat = cat === c.name ? "" : c.name; void search(); }}>{c.name} <span class="faint">{c.count}</span></button>
          {/each}
        </div>
      {/if}
    {/if}
    {#if error}<p class="err small">{error}</p>{/if}
    <div class="list" aria-busy={busy}>
      {#if tab === "library"}
        {#each parts.slice(0, 150) as p (p.lib + p.file + p.name + p.line)}
          <button class="item" draggable="true" ondragstart={(e) => drag(e, libPick(p))} onclick={() => onadd(libPick(p))} title="{p.doc ? p.doc + '\n\n' : ''}{p.call}\n\nDrag into the view, or click to add at the origin">
            <span class="nm mono">{p.name}</span>
            <span class="meta faint">{p.category && p.category !== "Other" ? `${p.category} · ` : ""}{p.lib}</span>
          </button>
        {:else}
          {#if !busy}
            <p class="faint small">{total ? "No parts match." : "No OpenSCAD libraries installed yet."} <button class="link" onclick={() => openSingleton("library")}>Open Library</button> to install BOSL2, NopSCADlib and others.</p>
          {/if}
        {/each}
        {#if parts.length > 150}<p class="faint small">First 150 of {parts.length}; search to narrow.</p>{/if}
      {:else if tab === "featured"}
        {#each featured as f (f.id)}
          <button class="item" draggable={f.installed} disabled={!f.installed} ondragstart={(e) => drag(e, featPick(f))} onclick={() => onadd(featPick(f))} title="{f.about}{f.installed ? '' : `\n\nInstall ${f.lib_name} from the Library first`}">
            <span class="nm">{f.title}</span>
            <span class="meta faint">{f.lib_name}{f.installed ? "" : " · not installed"}</span>
          </button>
        {:else}
          {#if !busy}<p class="faint small">No featured parts match.</p>{/if}
        {/each}
      {:else}
        {#each shownFiles as f (f)}
          <button class="item" draggable="true" ondragstart={(e) => drag(e, { kind: "file", path: f })} onclick={() => onadd({ kind: "file", path: f })} title="{f}\n\nDrag into the view, or click to add at the origin">
            <span class="nm mono">{f.split("/").pop()}</span>
            <span class="meta faint">{f.includes("/") ? f.slice(0, f.lastIndexOf("/")) : "(project root)"}</span>
          </button>
        {:else}
          {#if !busy}<p class="faint small">No .scad, .stl, .3mf or .obj files in this project yet.</p>{/if}
        {/each}
      {/if}
    </div>
  {/if}
</div>

<style>
  .parts {
    display: flex;
    flex-direction: column;
    gap: 6px;
    min-height: 0;
  }
  .tabs {
    display: flex;
    gap: 2px;
  }
  .tabs button {
    flex: 1;
    padding: 3px 0;
    font-size: 11px;
  }
  .tabs button.on {
    color: var(--accent);
    border-color: var(--accent);
  }
  .q,
  .row select {
    width: 100%;
  }
  .palette,
  .cats {
    display: flex;
    flex-wrap: wrap;
    gap: 4px;
  }
  .chip {
    min-height: 0;
    padding: 2px 8px;
    font-size: 11px;
    cursor: grab;
  }
  .link {
    background: none;
    border: none;
    padding: 0;
    min-height: 0;
    color: var(--cyan, var(--accent));
    cursor: pointer;
    font-size: inherit;
  }
  .cats .chip {
    font-size: 10px;
    padding: 1px 6px;
  }
  .chip.on {
    color: var(--accent);
    border-color: var(--accent);
  }
  .list {
    display: flex;
    flex-direction: column;
    gap: 1px;
    max-height: 340px;
    overflow-y: auto;
  }
  .item {
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    flex: none;
    gap: 2px;
    height: auto;
    min-height: 0;
    line-height: 1.25;
    padding: 4px 6px;
    text-align: left;
    background: transparent;
    border: 1px solid transparent;
    border-radius: var(--radius);
    cursor: grab;
  }
  .item:hover {
    border-color: var(--border-strong);
  }
  .item:disabled {
    opacity: 0.55;
    cursor: default;
  }
  .nm {
    max-width: 100%;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-size: 12px;
  }
  .meta {
    font-size: 10px;
    max-width: 100%;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
</style>
