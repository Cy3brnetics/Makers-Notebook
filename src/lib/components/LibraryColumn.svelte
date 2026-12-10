<script lang="ts">
  import { api } from "../api";
  import { app, closeColumn, errorText, openFile, openSingleton, toast } from "../state.svelte";
  import ContainersTab from "./containers/ContainersTab.svelte";
  import { PART_MIME } from "../design/doc";
  import { PreviewQueue, previewCall } from "../previewqueue";
  import { onDestroy } from "svelte";
  import { insertInto, library, libraryApi, splitIncludes, targetEditor, type Featured, type Framework, type MissingInclude, type NoteTemplate, type Part, type PioLib, type Snippet, type TagEntry } from "../library.svelte";

  // Library (ADR 0029): pull ready-made pieces into the project: parts from
  // the OpenSCAD libraries, code snippets and packages, and note templates.
  let { index }: { index: number } = $props();

  let busy = $state<string | null>(null);

  // ---- CAD parts
  let q = $state("");
  let libFilter = $state("");
  /** Catalog filter (Fasteners, Motors, …); empty = all. */
  let catFilter = $state("");
  let cats = $state<{ name: string; count: number }[]>([]);
  let featured = $state<Featured[]>([]);
  let parts = $state<Part[]>([]);
  let libs = $state<{ dir: string; count: number }[]>([]);
  let total = $state(0);
  let previews = $state<Record<string, string | { error: string } | "loading">>({});
  let partsTimer: ReturnType<typeof setTimeout> | undefined;
  /** Includes in the project's .scad files that no installed library provides. */
  let missing = $state<MissingInclude[]>([]);
  let missingError = $state<string | null>(null);

  // ---- code
  let codeQ = $state("");
  let lang = $state<"" | "cpp" | "python" | "openscad">("");
  let snippets = $state<Snippet[]>([]);
  let open = $state<string | null>(null);
  let pkgQ = $state("");
  let pkgs = $state<PioLib[]>([]);
  let pio = $state<{ file: string | null; envs: string[] }>({ file: null, envs: [] });
  let pioEnv = $state("");

  // ---- notes
  let templates = $state<NoteTemplate[]>([]);
  let tplId = $state("daily");
  let tplTitle = $state("");
  let tplFolder = $state("");
  let tplPreview = $state("");
  let frameworks = $state<Framework[]>([]);
  let tags = $state<TagEntry[]>([]);
  let tagQ = $state("");
  let openTag = $state<string | null>(null);

  const scadTarget = $derived(targetEditor("openscad"));

  async function act<T>(name: string, fn: () => Promise<T>, ok?: string | ((r: T) => string)): Promise<T | undefined> {
    busy = name;
    try {
      const r = await fn();
      if (ok) toast(typeof ok === "string" ? ok : ok(r), "ok");
      return r;
    } catch (e) {
      toast(errorText(e), "error", 10000);
      return undefined;
    } finally {
      busy = null;
    }
  }

  function searchParts(): void {
    clearTimeout(partsTimer);
    partsTimer = setTimeout(async () => {
      try {
        // Featured cards are hand-picked starters; hide them while a catalog is picked.
        featured = catFilter ? [] : await libraryApi.featured(q);
        void autoPreview();
        const r = await libraryApi.parts(q, libFilter || null, catFilter || null);
        parts = q.trim() || libFilter || catFilter ? r.parts : [];
        libs = r.libs;
        cats = r.categories ?? [];
        total = r.total;
      } catch (e) {
        toast(errorText(e), "error");
      }
    }, 180);
  }

  async function preview(key: string, includes: string[], code: string): Promise<void> {
    if (previews[key] && previews[key] !== "loading" && typeof previews[key] === "string") return;
    previews[key] = "loading";
    try {
      previews[key] = await libraryApi.preview(includes, code);
    } catch (e) {
      previews[key] = { error: errorText(e) };
    }
  }

  // Parts in view render their previews automatically, two at a time (cached on disk after the first time).
  let autoPrev = $state(((): boolean => {
    try {
      return localStorage.getItem("mn.lib.autoPreview") !== "0";
    } catch {
      return true;
    }
  })());
  let noOpenscad = $state(false);
  const queue = new PreviewQueue(2);
  onDestroy(() => queue.stop());
  function setAutoPrev(v: boolean): void {
    autoPrev = v;
    try {
      localStorage.setItem("mn.lib.autoPreview", v ? "1" : "0");
    } catch {
      // not remembered
    }
  }
  async function partPreview(key: string, p: Part): Promise<void> {
    await preview(key, p.includes, previewCall(p.call));
    const r = previews[key];
    if (r && typeof r === "object" && /OpenSCAD installed/.test(r.error)) noOpenscad = true;
  }
  /** Svelte action: render a part's preview when it scrolls near the view. */
  function autoload(node: HTMLElement, p: Part) {
    const key = `${p.lib}/${p.file}/${p.name}`;
    const io = new IntersectionObserver(
      (entries) => {
        for (const e of entries) {
          if (!e.isIntersecting) queue.drop(key);
          else if (autoPrev && !noOpenscad && p.kind !== "function" && !previews[key]) queue.add(key, () => partPreview(key, p));
        }
      },
      { rootMargin: "300px 0px" },
    );
    io.observe(node);
    return {
      destroy() {
        io.disconnect();
        queue.drop(key);
      },
    };
  }

  // Render the featured parts' previews in the background, one at a time (cached on disk after the first time).
  let autoRunning = false;
  async function autoPreview(): Promise<void> {
    if (autoRunning) return;
    autoRunning = true;
    try {
      for (const f of featured) {
        if (library.tab !== "cad") break;
        if (!f.installed || previews[f.id]) continue;
        await preview(f.id, f.includes, f.code);
        const r = previews[f.id];
        if (r && typeof r === "object" && /OpenSCAD installed/.test(r.error)) break; // no native OpenSCAD: stop trying
      }
    } finally {
      autoRunning = false;
    }
  }

  async function insertPart(includes: string[], code: string, name: string): Promise<void> {
    const target = scadTarget;
    if (!target) return newModel(name, includes, code);
    if (await insertInto(target, code, includes)) toast(`Inserted into ${target}`, "ok", 2500);
    else toast("The editor did not answer; try again", "error");
  }

  async function newModel(name: string, includes: string[], code: string): Promise<void> {
    const p = await act("new", () => libraryApi.newScad(name, includes, code));
    if (p) {
      window.dispatchEvent(new CustomEvent("mn:tree-refresh"));
      openFile(p);
    }
  }

  async function installLib(id: string, name: string): Promise<void> {
    await act("install", () => api.cadLibraryInstall(id), `${name} installed`);
    searchParts();
    void loadMissing();
  }

  async function loadMissing(): Promise<void> {
    if (import.meta.env.MN_WEB) return; // needs the desktop app's library folders
    try {
      missing = await libraryApi.missingIncludes();
      missingError = null;
    } catch (e) {
      missing = [];
      missingError = errorText(e);
    }
  }

  // ---- code
  async function searchSnippets(): Promise<void> {
    snippets = await libraryApi.snippets(codeQ, lang || null).catch(() => []);
  }

  async function insertSnippet(s: Snippet): Promise<void> {
    const target = targetEditor(s.lang);
    if (!target) {
      await navigator.clipboard.writeText(s.code);
      return void toast(`Copied. Open a ${s.lang === "cpp" ? ".ino/.cpp" : s.lang === "python" ? ".py" : ".scad"} file to insert straight into it.`, "info", 5000);
    }
    // Its #include/import lines join the file's own header; the rest goes at the cursor.
    const { includes, body } = s.lang === "openscad" ? { includes: [], body: s.code } : splitIncludes(s.code);
    if (await insertInto(target, body, includes)) toast(`Inserted into ${target}${s.needs ? `. Needs ${s.needs}` : ""}`, "ok", 4000);
  }

  async function searchPkgs(): Promise<void> {
    if (!pkgQ.trim()) return;
    pkgs = (await act("pio", () => libraryApi.pioSearch(pkgQ))) ?? [];
  }

  async function addPkg(p: PioLib): Promise<void> {
    const ed = app.columns.find((c) => c.kind === "editor" && c.path === "platformio.ini");
    if (ed && app.dirty[ed.id]) return void toast("platformio.ini has unsaved edits: save it first, then add the package", "error", 6000);
    const r = await act("pioadd", () => libraryApi.pioAdd(p.spec, pioEnv || null), (m) => m);
    // An open, clean editor of platformio.ini reloads.
    if (r) window.dispatchEvent(new CustomEvent("mn:file-changed", { detail: { path: "platformio.ini", from: "library" } }));
  }

  // ---- notes
  async function loadNotes(): Promise<void> {
    try {
      templates = await libraryApi.noteTemplates();
      frameworks = await libraryApi.frameworks();
      tags = await libraryApi.tags();
      await previewTemplate();
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  async function previewTemplate(): Promise<void> {
    const t = templates.find((x) => x.id === tplId);
    if (!t) return;
    tplFolder = t.folder;
    tplPreview = await libraryApi.notePreview(tplId, tplTitle).catch((e) => errorText(e));
  }

  async function createNote(): Promise<void> {
    const r = await act("note", () => libraryApi.noteCreate(tplId, tplTitle, tplFolder || null));
    if (r) {
      window.dispatchEvent(new CustomEvent("mn:tree-refresh"));
      openFile(r.path);
      if (r.existed) toast(`${r.path} already exists; opened it`, "info");
      tplTitle = "";
    }
  }

  async function daily(): Promise<void> {
    const r = await act("daily", libraryApi.daily);
    if (r) {
      window.dispatchEvent(new CustomEvent("mn:tree-refresh"));
      openFile(r.path);
    }
  }

  async function applyFramework(f: Framework): Promise<void> {
    if (!confirm(`Set up "${f.title}"? It creates (and never overwrites):\n\n${f.creates.join("\n")}`)) return;
    const created = await act("fw", () => libraryApi.frameworkApply(f.id), (c) => (c.length ? `Created ${c.length} files` : "Everything was already there"));
    if (created?.length) {
      window.dispatchEvent(new CustomEvent("mn:tree-refresh"));
      const idx = created.find((p) => p.endsWith("index.md"));
      if (idx) openFile(idx);
      templates = await libraryApi.noteTemplates();
    }
  }

  const shownTags = $derived(tags.filter((t) => !tagQ.trim() || t.tag.includes(tagQ.trim().toLowerCase().replace(/^#/, ""))));
  const tpl = $derived(templates.find((x) => x.id === tplId));
  const needsTitle = $derived(!!tpl && tpl.name.includes("{{title}}"));

  $effect(() => {
    if (library.tab === "cad") {
      searchParts();
      void loadMissing();
    }
    if (library.tab === "code") {
      void searchSnippets();
      void libraryApi.pioEnvs().then((r) => {
        pio = r;
        if (!pioEnv && r.envs.length) pioEnv = r.envs[0];
      }).catch(() => undefined);
    }
    if (library.tab === "notes") void loadNotes();
  });

  // A #tag clicked in a note.
  $effect(() => {
    if (library.tag) {
      const t = library.tag.toLowerCase();
      tagQ = t;
      openTag = t;
      library.tag = null;
      // Notes change all the time: list the tag's notes as they are now.
      void libraryApi.tags().then((list) => (tags = list)).catch(() => undefined);
    }
  });
</script>

<section class="col" onfocusin={() => (app.focused = index)}>
  <header>
    <span class="name">Library</span>
    <span class="spacer"></span>
    <div class="tabs" role="tablist">
      <button role="tab" class:on={library.tab === "cad"} onclick={() => (library.tab = "cad")}>CAD parts</button>
      <button role="tab" class:on={library.tab === "code"} onclick={() => (library.tab = "code")}>Code</button>
      <button role="tab" class:on={library.tab === "notes"} onclick={() => (library.tab = "notes")}>Notes</button>
      {#if !import.meta.env.MN_WEB}<button role="tab" class:on={library.tab === "containers"} onclick={() => (library.tab = "containers")}>Containers</button>{/if}
    </div>
    <button class="ghost col-close" onclick={() => closeColumn(index)} aria-label="Close" title="Close (Ctrl+K W)">✕</button>
  </header>

  <div class="col-body body">
    {#if !app.project}
      <p class="faint small pad">Open a project to use the library.</p>
    {:else if library.tab === "cad"}
      <div class="bar">
        <input class="grow" bind:value={q} oninput={searchParts} placeholder="Search parts: m3 screw, esp32, bearing, gear, rounded box…" spellcheck="false" />
        <select bind:value={libFilter} onchange={searchParts} title="Only this library">
          <option value="">All libraries</option>
          {#each libs as l (l.dir)}<option value={l.dir}>{l.dir} ({l.count})</option>{/each}
        </select>
      </div>
      {#if cats.length}
        <div class="cats" role="group" aria-label="Catalogs">
          <button class="chip" class:on={!catFilter} onclick={() => { catFilter = ""; searchParts(); }}>All</button>
          {#each cats.filter((c) => c.count > 0) as c (c.name)}
            <button class="chip" class:on={catFilter === c.name} onclick={() => { catFilter = catFilter === c.name ? "" : c.name; searchParts(); }}>{c.name} <span class="faint">{c.count}</span></button>
          {/each}
        </div>
      {/if}
      <p class="faint small">
        {#if scadTarget}Insert goes into <code>{scadTarget}</code> at the cursor, with its includes.{:else}No .scad file is open: Insert makes a new model in <code>cad/</code>.{/if}
        {total ? `${total} parts indexed in ${libs.length} libraries.` : ""}
      </p>

      {#if missing.length}
        <section class="group missing" aria-label="Unresolved includes">
          <h4>Not installed <span class="faint small">includes in this project that no installed library provides</span>
            <button class="ghost small" disabled={!!busy} onclick={() => void loadMissing()} title="Check again">Recheck</button>
          </h4>
          {#each missing as m (m.include)}
            <div class="row small">
              <code class="mono">&lt;{m.include}&gt;</code>
              <span class="faint">in {#each m.files.slice(0, 3) as f, i (f)}{i ? ", " : ""}<button class="link" onclick={() => openFile(f)}>{f}</button>{/each}{m.files.length > 3 ? ` and ${m.files.length - 3} more` : ""}</span>
              <span class="spacer"></span>
              {#if m.lib && m.lib_name}<button class="small" disabled={!!busy} onclick={() => installLib(m.lib!, m.lib_name!)}>Install {m.lib_name}</button>
              {:else}<span class="faint" title="Not in the app's library catalog: install it into ~/.local/share/OpenSCAD/libraries or the project's .maker/libraries yourself">not in the catalog</span>{/if}
            </div>
          {/each}
        </section>
      {:else if missingError}
        <p class="faint small">Could not check the project's includes: {missingError}</p>
      {/if}

      {#if featured.length}
        <h4>Featured</h4>
        <div class="cards">
          {#each featured as f (f.id)}
            {@const pv = previews[f.id]}
            <div
              class="card"
              role="listitem"
              draggable={f.installed}
              ondragstart={(e) => e.dataTransfer?.setData(PART_MIME, JSON.stringify({ kind: "library", lib: f.lib, name: f.title, includes: f.includes, call: f.code }))}
            >
              <button class="thumb" onclick={() => preview(f.id, f.includes, f.code)} title="Render a preview with OpenSCAD">
                {#if typeof pv === "string" && pv !== "loading"}<img src={pv} alt={f.title} />
                {:else if pv === "loading"}<span class="faint small">rendering…</span>
                {:else if pv && typeof pv === "object"}<span class="errline small">{pv.error}</span>
                {:else}<span class="faint small">preview</span>{/if}
              </button>
              <div class="ctitle">{f.title}</div>
              <div class="small faint">{f.lib_name}{f.needs ? ` · ${f.needs}` : ""}</div>
              <div class="small about">{f.about}</div>
              <pre class="code mono small">{f.code.trim()}</pre>
              <div class="actions">
                {#if f.installed}
                  <button class="primary small" disabled={!!busy} onclick={() => insertPart(f.includes, f.code, f.title)}>Insert</button>
                  <button class="ghost small" disabled={!!busy} onclick={() => newModel(f.title, f.includes, f.code)} title="A new .scad file in cad/ with just this part">New file</button>
                {:else}
                  <button class="small" disabled={!!busy} onclick={() => installLib(f.lib, f.lib_name)}>Install {f.lib_name}</button>
                {/if}
              </div>
            </div>
          {/each}
        </div>
      {/if}

      {#if parts.length}
        <h4>All parts <span class="faint small">{parts.length >= 150 ? "first 150 matches" : `${parts.length} matches`}</span>
          <label class="small faint autoprev" title="Render previews of the parts on screen with OpenSCAD, two at a time; they are cached after the first time"><input type="checkbox" checked={autoPrev} onchange={(e) => setAutoPrev(e.currentTarget.checked)} /> auto previews</label>
          {#if noOpenscad}<span class="small amber">Previews need OpenSCAD installed.</span>{/if}
        </h4>
        <div class="list">
          {#each parts as p (p.lib + p.file + p.name + p.line)}
            {@const key = `${p.lib}/${p.file}/${p.name}`}
            {@const pv = previews[key]}
            <div
              class="item with-thumb"
              role="listitem"
              use:autoload={p}
              draggable={p.kind !== "function"}
              title={p.kind !== "function" ? "Drag into a Design viewport (Ctrl+Alt+D) to place it" : undefined}
              ondragstart={(e) => e.dataTransfer?.setData(PART_MIME, JSON.stringify({ kind: "library", lib: p.lib, name: p.name, includes: p.includes, call: p.call, category: p.category }))}
            >
              <button class="thumb" disabled={p.kind === "function"} onclick={() => partPreview(key, p)} title={pv && typeof pv === "object" ? `No preview: ${pv.error}` : "Render a preview with OpenSCAD (library defaults for unset arguments)"}>
                {#if typeof pv === "string" && pv !== "loading"}<img src={pv} alt={p.name} loading="lazy" />
                {:else if pv === "loading"}<span class="faint small">rendering…</span>
                {:else if pv && typeof pv === "object"}<span class="faint small">no preview</span>
                {:else if p.kind === "function"}<span class="faint small">function</span>
                {:else}<span class="faint small">{autoPrev && !noOpenscad ? "…" : "preview"}</span>{/if}
              </button>
              <div class="ibody">
              <div class="ihead">
                <span class="mono"><strong>{p.name}</strong></span>
                <span class="badge">{p.kind}</span>
                {#if p.category && p.category !== "Other"}<button class="badge cat" title="Show only {p.category}" onclick={() => { catFilter = p.category ?? ""; searchParts(); }}>{p.category}</button>{/if}
                <span class="faint small">{p.lib}/{p.file}</span>
              </div>
              {#if p.doc}<div class="small about">{p.doc}</div>{/if}
              <code class="small call">{p.call}</code>
              <div class="actions">
                <button class="small" disabled={!!busy} onclick={() => insertPart(p.includes, p.call, p.name)}>Insert</button>
                <button class="ghost small" onclick={() => navigator.clipboard.writeText(`${p.includes.join("\n")}\n\n${p.call}`).then(() => toast("Copied with its includes", "ok", 1500))}>Copy</button>
              </div>
              </div>
            </div>
          {/each}
        </div>
      {:else if q.trim() && !featured.length}
        <p class="faint small pad">Nothing matches. Install more libraries from the CAD column's Libraries list.</p>
      {/if}
    {:else if library.tab === "code"}
      <section class="group">
        <h4>Snippets</h4>
        <div class="bar">
          <input class="grow" bind:value={codeQ} oninput={searchSnippets} placeholder="wifi, deep sleep, mqtt, i2s, debounce…" spellcheck="false" />
          <div class="chips">
            {#each [["", "All"], ["cpp", "C++"], ["python", "Python"], ["openscad", "OpenSCAD"]] as [v, label] (v)}
              <button class="chip" class:on={lang === v} onclick={() => ((lang = v as typeof lang), void searchSnippets())}>{label}</button>
            {/each}
          </div>
        </div>
        {#each snippets as s (s.id)}
          <div class="item">
            <button class="ihead link" onclick={() => (open = open === s.id ? null : s.id)}>
              <strong>{s.title}</strong> <span class="badge">{s.lang === "cpp" ? "C++" : s.lang}</span>
            </button>
            <div class="small about">{s.about}{#if s.needs}<span class="warnline"> Needs {s.needs}.</span>{/if}</div>
            {#if open === s.id}<pre class="code mono small">{s.code}</pre>{/if}
            <div class="actions">
              <button class="small" onclick={() => insertSnippet(s)} title={targetEditor(s.lang) ? `Insert into ${targetEditor(s.lang)}` : "Copy (no matching file is open)"}>{targetEditor(s.lang) ? "Insert" : "Copy"}</button>
              {#if open !== s.id}<button class="ghost small" onclick={() => (open = s.id)}>Show</button>{/if}
            </div>
          </div>
        {/each}
      </section>

      <section class="group">
        <h4>Packages</h4>
        <form
          class="bar"
          onsubmit={(e) => {
            e.preventDefault();
            void searchPkgs();
          }}
        >
          <input class="grow" bind:value={pkgQ} placeholder="Search the PlatformIO registry: ArduinoJson, NeoPixel, ESP32-audioI2S…" spellcheck="false" />
          <button type="submit" disabled={!pkgQ.trim() || !!busy}>{busy === "pio" ? "Searching…" : "Search"}</button>
        </form>
        <p class="faint small">
          {#if pio.file}Adds to <code>platformio.ini</code>
            {#if pio.envs.length > 1}
              <select bind:value={pioEnv}>{#each pio.envs as e (e)}<option value={e}>[env:{e}]</option>{/each}</select>
            {:else if pio.envs.length}[env:{pio.envs[0]}]{/if}; PlatformIO downloads them on the next build.
          {:else}This project has no platformio.ini: start one with the PlatformIO ESP32 starter, or for Arduino sketches use the
            <button class="link small" onclick={() => openSingleton("boards")}>Arduino Library Manager</button>.{/if}
        </p>
        {#each pkgs as p (p.spec)}
          <div class="item">
            <div class="ihead"><strong>{p.owner}/{p.name}</strong> <span class="faint small">{p.version}{p.license ? ` · ${p.license}` : ""}{p.stars ? ` · ★ ${p.stars}` : ""}</span></div>
            <div class="small about">{p.description}</div>
            <div class="actions">
              <button class="small" disabled={!pio.file || !!busy} onclick={() => addPkg(p)}>Add to platformio.ini</button>
              <button class="ghost small" onclick={() => navigator.clipboard.writeText(p.spec).then(() => toast(`Copied ${p.spec}`, "ok", 1500))}>Copy spec</button>
            </div>
          </div>
        {/each}
      </section>
    {:else if library.tab === "notes"}
      <section class="group">
        <div class="bar">
          <button class="primary" onclick={daily} disabled={!!busy} title="Ctrl+K -">Today's note</button>
          <span class="faint small grow">notes/daily/, linked to yesterday and tomorrow.</span>
        </div>
      </section>

      <section class="group">
        <h4>New note from a template</h4>
        <div class="tgrid">
          <div class="tlist">
            {#each templates as t (t.id)}
              <button class="trow" class:on={t.id === tplId} onclick={() => ((tplId = t.id), void previewTemplate())} title={t.description}>
                {t.title}{#if !t.builtin}<span class="faint small"> · project</span>{/if}
              </button>
            {/each}
          </div>
          <div class="tform">
            <div class="small faint">{tpl?.description}</div>
            {#if needsTitle}<input bind:value={tplTitle} oninput={() => void previewTemplate()} placeholder="Title" />{/if}
            <div class="bar">
              <span class="small faint">Folder</span>
              <input class="grow mono small" bind:value={tplFolder} />
              <button class="primary" disabled={!!busy || (needsTitle && !tplTitle.trim())} onclick={createNote}>Create</button>
            </div>
            <pre class="tpreview small">{tplPreview}</pre>
          </div>
        </div>
        <p class="faint small">Your own templates: Markdown files in <code>.maker/note-templates/</code> or <code>templates/</code>, with <code>{"{{title}}"}</code>, <code>{"{{date}}"}</code>, <code>{"{{time}}"}</code>, <code>{"{{date:dddd D MMMM}}"}</code>, <code>{"{{project}}"}</code>.</p>
      </section>

      <section class="group">
        <h4>Note systems</h4>
        {#each frameworks as f (f.id)}
          <div class="item">
            <div class="ihead"><strong>{f.title}</strong></div>
            <div class="small about">{f.description}</div>
            <div class="actions"><button class="small" disabled={!!busy} onclick={() => applyFramework(f)}>Set up</button><span class="faint small">{f.creates.length} files, nothing overwritten</span></div>
          </div>
        {/each}
      </section>

      <section class="group">
        <h4>Tags <button class="ghost small" onclick={async () => (tags = await libraryApi.tags())}>refresh</button></h4>
        <input bind:value={tagQ} placeholder="Filter tags" spellcheck="false" />
        {#if !tags.length}<p class="faint small">No tags yet. Write #tags in notes, or tags: [a, b] in their frontmatter.</p>{/if}
        <div class="tags">
          {#each shownTags as t (t.tag)}
            <button class="tag" class:on={openTag === t.tag} onclick={() => (openTag = openTag === t.tag ? null : t.tag)}>#{t.tag} <span class="faint">{t.count}</span></button>
          {/each}
        </div>
        {#if openTag}
          {@const entry = tags.find((t) => t.tag === openTag)}
          {#if entry}
            <div class="list">
              {#each entry.notes as n (n.file)}<button class="link small mono" onclick={() => openFile(n.file, { line: n.line, column: 1 })}>{n.file}</button>{/each}
            </div>
          {/if}
        {/if}
      </section>
    {:else if library.tab === "containers"}
      <ContainersTab />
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
  .tabs button,
  .chip {
    padding: 1px 8px;
    font-size: 12px;
    background: transparent;
    border: 1px solid transparent;
    border-radius: var(--radius);
  }
  .tabs button.on,
  .chip.on {
    border-color: var(--accent);
    color: var(--accent);
  }
  .chips {
    display: inline-flex;
    gap: 2px;
  }
  .bar,
  .actions,
  .ihead {
    display: flex;
    gap: 6px;
    align-items: center;
    flex-wrap: wrap;
  }
  .grow {
    flex: 1;
    min-width: 0;
  }
  .group {
    display: flex;
    flex-direction: column;
    gap: 6px;
    border-top: 1px solid var(--border);
    padding-top: 6px;
  }
  .cards {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(190px, 1fr));
    gap: 8px;
  }
  .card {
    border: 1px solid var(--border);
    border-radius: var(--radius);
    padding: 6px;
    display: flex;
    flex-direction: column;
    gap: 4px;
    background: var(--panel);
  }
  .thumb {
    height: 110px;
    display: flex;
    align-items: center;
    justify-content: center;
    background: var(--bg);
    border: 1px dashed var(--border);
    border-radius: var(--radius);
    padding: 0;
    overflow: hidden;
    cursor: pointer;
  }
  .thumb img {
    max-width: 100%;
    max-height: 100%;
  }
  .ctitle {
    font-weight: 600;
  }
  .about {
    color: var(--fg-dim);
  }
  .code {
    margin: 0;
    padding: 4px 6px;
    background: var(--bg);
    border: 1px solid var(--border);
    border-radius: var(--radius);
    white-space: pre-wrap;
    word-break: break-word;
    max-height: 240px;
    overflow: auto;
  }
  .list {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .item {
    display: flex;
    flex-direction: column;
    gap: 3px;
    padding: 4px 0;
    border-bottom: 1px dashed var(--border);
  }
  .call {
    color: var(--accent);
    word-break: break-all;
  }
  .item.with-thumb {
    display: grid;
    grid-template-columns: 128px minmax(0, 1fr);
    gap: 10px;
    align-items: start;
  }
  .thumb {
    width: 128px;
    height: 96px;
    padding: 0;
    display: flex;
    align-items: center;
    justify-content: center;
    overflow: hidden;
    background: var(--bg);
    border: 1px solid var(--border);
    border-radius: var(--radius);
  }
  .thumb img {
    width: 100%;
    height: 100%;
    object-fit: contain;
  }
  .ibody {
    min-width: 0;
  }
  .autoprev {
    margin-left: 10px;
    font-weight: normal;
    text-transform: none;
    letter-spacing: normal;
  }
  .badge {
    font-size: 10px;
    padding: 0 5px;
    border-radius: 999px;
    border: 1px solid var(--border-strong);
    color: var(--fg-dim);
  }
  .missing .row {
    display: flex;
    gap: 6px;
    align-items: center;
    flex-wrap: wrap;
    min-width: 0;
  }
  .missing code {
    overflow-wrap: anywhere;
  }
  .link {
    background: none;
    border: none;
    padding: 0;
    color: var(--accent);
    text-align: left;
    cursor: pointer;
  }
  .tgrid {
    display: grid;
    grid-template-columns: minmax(130px, 32%) 1fr;
    gap: 8px;
  }
  .tlist {
    display: flex;
    flex-direction: column;
    gap: 1px;
  }
  .trow {
    text-align: left;
    padding: 2px 6px;
    background: transparent;
    border: none;
    border-radius: var(--radius);
  }
  .trow.on {
    background: var(--hover);
    color: var(--accent);
  }
  .tform {
    display: flex;
    flex-direction: column;
    gap: 6px;
    min-width: 0;
  }
  .tpreview {
    margin: 0;
    padding: 6px 8px;
    background: var(--panel);
    border: 1px solid var(--border);
    border-radius: var(--radius);
    white-space: pre-wrap;
    max-height: 300px;
    overflow: auto;
  }
  .cats {
    display: flex;
    flex-wrap: wrap;
    gap: 4px;
    margin: 6px 0 2px;
  }
  .cats .chip {
    font-size: 11px;
    padding: 2px 8px;
    border-radius: 999px;
    border: 1px solid var(--border);
    background: transparent;
    color: var(--fg-dim, inherit);
  }
  .cats .chip.on {
    border-color: var(--accent);
    color: var(--accent);
  }
  .badge.cat {
    cursor: pointer;
    border: none;
  }
  .tags {
    display: flex;
    gap: 4px;
    flex-wrap: wrap;
  }
  .tag {
    font-size: 12px;
    padding: 0 8px;
    border-radius: 999px;
    border: 1px solid var(--border-strong);
    background: transparent;
  }
  .tag.on {
    border-color: var(--accent);
    color: var(--accent);
  }
  .warnline {
    color: var(--warn-fg, var(--accent-2));
  }
  .errline {
    color: var(--err-fg, var(--accent-2));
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
</style>
