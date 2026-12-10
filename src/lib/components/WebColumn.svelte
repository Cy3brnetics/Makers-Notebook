<script lang="ts">
  import { ai } from "../ai.svelte";
  import { listen } from "@tauri-apps/api/event";
  import { app, closeColumn, errorText, openFile, openSingleton, toast } from "../state.svelte";
  import {
    classifyInput,
    humanBytes,
    isTorrentUrl,
    isLive,
    pageMarkdown,
    splitRefs,
    web,
    webApi,
    type FetchOut,
    type Job,
    type LeakReport,
    type MagnetInfo,
    type Purpose,
    type ReadMode,
    type RouteChoice,
    type SearchOut,
    type WebSettings,
    type WebStatus,
  } from "../web.svelte";

  // Web (ADR 0027): SearXNG search, a text-only reader (with .onion/.i2p when
  // allowed), and downloads into the project through the route the user picks.
  // A route that is not up stops the request; nothing falls back to direct.
  let { index }: { index: number } = $props();

  type Tab = "search" | "reader" | "downloads" | "settings";
  let tab = $state<Tab>("search");
  let settings = $state<WebSettings | null>(null);
  let status = $state<WebStatus | null>(null);
  let busy = $state<string | null>(null);

  let q = $state("");
  let category = $state("general");
  let results = $state<SearchOut | null>(null);
  let pageNo = $state(1);
  let searching = $state(false);
  let searchErr = $state<string | null>(null);

  let address = $state("");
  let page = $state<FetchOut | null>(null);
  let back = $state<string[]>([]);
  let reading = $state(false);
  let readErr = $state<string | null>(null);
  let shown = $state(60000);
  // Reader modes (ADR 0027 "Reader modes"): the same views the AI's web_fetch has.
  let readMode = $state<ReadMode>("min");
  const MODES: { m: ReadMode; label: string; hint: string }[] = [
    { m: "min", label: "Reader", hint: "Main content only, as compact Markdown" },
    { m: "outline", label: "Outline", hint: "Headings with their size; click one to read just that part" },
    { m: "data", label: "Data", hint: "Facts only: specs, prices, dates, tables, structured data" },
    { m: "links", label: "Links", hint: "The numbered links of the main content" },
    { m: "full", label: "Full", hint: "Every visible element of the page as text" },
  ];

  let magnet = $state<MagnetInfo | null>(null);
  let magnetSeed = $state(false);
  let addLink = $state("");
  let leaks = $state<Partial<Record<Purpose, LeakReport>>>({});

  const CATEGORIES = ["general", "it", "science", "files", "news", "videos", "music", "images", "map"];
  const PURPOSES: { p: Purpose; label: string; hint: string }[] = [
    { p: "search", label: "Search", hint: "Queries to SearXNG (for the app's local instance: the searches it sends out)" },
    { p: "browse", label: "Reader", hint: "Pages opened in the reader" },
    { p: "download", label: "Downloads", hint: "Files downloaded into the project" },
    { p: "torrent", label: "Torrents", hint: "Magnet links (peers, trackers, DHT)" },
  ];
  const ROUTES: { v: RouteChoice; label: string }[] = [
    { v: "direct", label: "Direct" },
    { v: "tor", label: "Tor" },
    { v: "socks", label: "SOCKS proxy" },
    { v: "interface", label: "VPN interface" },
  ];

  const jobs = $derived([...web.jobs].reverse());
  const liveJobs = $derived(web.jobs.filter(isLive).length);
  const usesTor = $derived(!!settings && (Object.values(settings.routes).includes("tor") || settings.allow_onion));
  const torChip = $derived.by(() => {
    if (!status || !usesTor) return null;
    const t = status.tor;
    if (t.socks) return { text: `Tor · ${t.provider}`, tone: "ok" };
    if (t.running) return { text: `Tor ${t.bootstrap}%`, tone: "warn" };
    return { text: "Tor off", tone: "err" };
  });

  async function refreshStatus(): Promise<void> {
    try {
      status = await webApi.status();
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  async function save(patch: Partial<WebSettings>): Promise<void> {
    if (!settings) return;
    try {
      settings = await webApi.setSettings({ ...settings, ...patch });
      await refreshStatus();
    } catch (e) {
      toast(errorText(e), "error");
      settings = await webApi.settings();
    }
  }

  const setRoute = (p: Purpose, v: RouteChoice) => save({ routes: { ...settings!.routes, [p]: v } });

  async function op(name: string, fn: () => Promise<unknown>, ok?: string): Promise<void> {
    busy = name;
    try {
      await fn();
      if (ok) toast(ok, "ok");
    } catch (e) {
      toast(errorText(e), "error", 12000);
    } finally {
      busy = null;
      await refreshStatus();
    }
  }

  function go(): void {
    const kind = classifyInput(q);
    if (kind === "magnet") void openMagnet(q.trim());
    else if (kind === "url") void read(q.trim());
    else void search(1);
  }

  async function search(pg: number): Promise<void> {
    if (!q.trim()) return;
    searching = true;
    searchErr = null;
    try {
      const r = await webApi.search(q.trim(), category, pg);
      results = pg > 1 && results ? { ...r, results: [...results.results, ...r.results] } : r;
      pageNo = pg;
    } catch (e) {
      searchErr = errorText(e);
      if (pg === 1) results = null;
    } finally {
      searching = false;
    }
  }

  /** Open a page (fetched fresh), or show the current one in another mode (from the backend's cache). */
  async function read(url: string, push = true, opts: { mode?: ReadMode; sectionIndex?: number; refresh?: boolean } = {}): Promise<void> {
    tab = "reader";
    address = url;
    reading = true;
    readErr = null;
    const mode = opts.mode ?? (readMode === "section" ? "min" : readMode);
    try {
      const p = await webApi.fetch(url, { mode, sectionIndex: opts.sectionIndex, refresh: opts.refresh ?? true });
      if (push && page && page.url !== p.url) back = [...back, page.url];
      page = p;
      readMode = p.mode;
      address = p.url;
      shown = 60000;
    } catch (e) {
      readErr = errorText(e);
    } finally {
      reading = false;
    }
  }

  function setMode(m: ReadMode): void {
    if (!page || reading) return;
    void read(page.url, false, { mode: m, refresh: false });
  }

  function openSection(i: number): void {
    if (!page) return;
    void read(page.url, false, { mode: "section", sectionIndex: i, refresh: false });
  }

  const minLevel = $derived(Math.min(...(page?.sections.filter((x) => x.level > 0).map((x) => x.level) ?? [1]), 6));
  const sectionTitle = $derived(page?.mode === "section" && page.text.startsWith("#") ? page.text.split("\n", 1)[0].replace(/^#+\s*/, "") : "");

  function kb(n: number): string {
    return n < 1024 ? `${n} B` : n < 1024 * 1024 ? `${(n / 1024).toFixed(n < 10240 ? 1 : 0)} KB` : `${(n / 1048576).toFixed(1)} MB`;
  }

  async function copyMarkdown(): Promise<void> {
    if (!page) return;
    try {
      await navigator.clipboard.writeText(`# ${page.title || page.url}\n\nSource: <${page.url}>\n\n${pageMarkdown(page)}\n`);
      toast("Copied as Markdown", "ok");
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  function goBack(): void {
    const prev = back[back.length - 1];
    if (!prev) return;
    back = back.slice(0, -1);
    void read(prev, false);
  }

  function follow(url: string): void {
    if (/^magnet:\?/i.test(url) || isTorrentUrl(url)) void openMagnet(url);
    else void read(url);
  }

  const linkFor = (n: number) => page?.links.find((l) => l.n === n) ?? null;

  let magnetLoading = $state<string | null>(null);

  async function openMagnet(uri: string): Promise<void> {
    // A .torrent link is fetched through the torrent route first, which can take a while over a proxy.
    magnetLoading = /^magnet:/i.test(uri) ? null : uri;
    try {
      magnet = await webApi.magnetInfo(uri);
      magnetSeed = magnet.seed;
    } catch (e) {
      toast(errorText(e), "error", 10000);
    } finally {
      magnetLoading = null;
    }
  }

  async function startTorrent(): Promise<void> {
    if (!magnet) return;
    const m = magnet;
    try {
      await webApi.torrent(m.uri, magnetSeed);
      magnet = null;
      tab = "downloads";
    } catch (e) {
      toast(errorText(e), "error", 12000);
    }
  }

  async function downloadUrl(url: string): Promise<void> {
    try {
      await webApi.download(url);
      tab = "downloads";
    } catch (e) {
      toast(errorText(e), "error", 12000);
    }
  }

  function addFromBox(): void {
    const t = addLink.trim();
    if (!t) return;
    if (/^magnet:\?/i.test(t) || isTorrentUrl(t)) void openMagnet(t);
    else void downloadUrl(t);
    addLink = "";
  }

  async function openOutside(uri: string): Promise<void> {
    if (!uri.startsWith("magnet:") && !confirm("Open this in your system browser? It leaves outside the app's routes (a direct connection unless your browser has its own proxy).")) return;
    try {
      await webApi.openExternal(uri);
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  async function savePage(): Promise<void> {
    if (!page) return;
    try {
      const path = await webApi.savePage(page.title || page.url, page.url, pageMarkdown(page));
      toast(`Saved ${path}`, "ok");
      openFile(path);
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  function toAi(): void {
    if (!page) return;
    const links = page.links
      .slice(0, 60)
      .map((l) => `[${l.n}] ${l.url}`)
      .join("\n");
    const view = page.mode === "min" ? "" : ` (${page.mode} view)`;
    ai.draft = `Here is a web page${view} (${page.url}), read through ${page.route}:\n\n# ${page.title}\n\n${page.text.slice(0, 40000)}${links && page.mode !== "links" ? `\n\nLinks:\n${links}` : ""}\n\n`;
    openSingleton("chat");
  }

  async function leakCheck(p: Purpose): Promise<void> {
    busy = `leak-${p}`;
    try {
      leaks = { ...leaks, [p]: await webApi.leakCheck(p) };
    } catch (e) {
      toast(errorText(e), "error", 10000);
    } finally {
      busy = null;
    }
  }

  function pct(j: Job): number {
    return j.total ? Math.min(100, (j.done / j.total) * 100) : 0;
  }

  const routeText = (m: MagnetInfo) => ("Ok" in m.route ? m.route.Ok : null);
  const routeErr = (m: MagnetInfo) => ("Err" in m.route ? m.route.Err : null);
  const hasExt = (p: string) => /\.[a-z0-9]{1,6}$/i.test(p);

  $effect(() => {
    void webApi.settings().then((s) => (settings = s));
    void refreshStatus();
    let n = 0;
    const t = setInterval(() => {
      n++;
      const fast = tab === "settings" || !!busy || (status?.tor.running && status.tor.bootstrap < 100);
      if (fast || n % 8 === 0) void refreshStatus();
    }, 2000);
    // Tor, SearXNG and rqbit progress lines as they happen (`web:log`).
    const un = listen<string>("web:log", (e) => {
      if (status) status.log = [...status.log, e.payload].slice(-200);
    });
    return () => {
      clearInterval(t);
      void un.then((f) => f());
    };
  });

  // A magnet clicked elsewhere in the app, or a URL handed over.
  $effect(() => {
    const m = web.pendingMagnet;
    if (m) {
      web.pendingMagnet = null;
      void openMagnet(m);
    }
    const u = web.pendingUrl;
    if (u) {
      web.pendingUrl = null;
      void read(u);
    }
  });
</script>

<section class="col" onfocusin={() => (app.focused = index)}>
  <header>
    <span class="name">Web</span>
    {#if torChip}<span class="chip {torChip.tone}" title={status?.tor.last_line}>{torChip.text}</span>{/if}
    <span class="spacer"></span>
    <div class="tabs" role="tablist">
      <button role="tab" class:on={tab === "search"} onclick={() => (tab = "search")}>Search</button>
      <button role="tab" class:on={tab === "reader"} onclick={() => (tab = "reader")}>Reader</button>
      <button role="tab" class:on={tab === "downloads"} onclick={() => (tab = "downloads")}>Downloads{liveJobs ? ` (${liveJobs})` : ""}</button>
      <button role="tab" class:on={tab === "settings"} onclick={() => (tab = "settings")} title="Routes, Tor, VPN, hidden services, SearXNG">Settings</button>
    </div>
    <button class="ghost col-close" onclick={() => closeColumn(index)} aria-label="Close" title="Close (Ctrl+K W)">✕</button>
  </header>

  <div class="col-body body">
    {#if magnetLoading}
      <div class="magnet card"><span class="small">Fetching the .torrent through the torrent route…</span><span class="faint small mono">{magnetLoading}</span></div>
    {/if}
    {#if magnet}
      <div class="magnet card">
        <div class="mhead">
          <strong>{magnet.name ?? "Magnet link"}</strong>
          <span class="spacer"></span>
          <button class="ghost" onclick={() => (magnet = null)} aria-label="Close">✕</button>
        </div>
        <div class="faint small mono">{magnet.info_hash}</div>
        <div class="small">
          {magnet.size ? humanBytes(magnet.size) + " · " : ""}{magnet.trackers.length} tracker(s){magnet.web_seeds.length ? ` · ${magnet.web_seeds.length} web seed(s)` : ""}{magnet.has_file ? " · .torrent file available" : ""}
        </div>
        {#if routeErr(magnet)}
          <p class="small errline">Route: {routeErr(magnet)}</p>
        {:else}
          <p class="small">Goes through <strong>{routeText(magnet)}</strong>{status?.download_dir ? ` into ${status.download_dir}/` : ""}.</p>
          <ul class="notes small">
            {#each magnet.notes as n (n)}<li>{n}</li>{/each}
          </ul>
        {/if}
        {#if magnet.tor}
          <p class="small warnline">
            Tor is slow for torrents, and the Tor Project asks people not to torrent over it because it strains volunteer relays. A VPN interface (wg0, tun0) is much faster and just as leak-proof here.
          </p>
        {/if}
        {#if !magnet.rqbit}<p class="faint small">The first torrent downloads rqbit {status?.rqbit_version ?? ""} from GitHub (checksum-pinned).</p>{/if}
        <div class="actions">
          <button class="primary" disabled={!!routeErr(magnet) || !app.project} onclick={startTorrent}>Download into project</button>
          <label class="small inline" title="Off: leech only, stop when complete. On: keep uploading until you stop it.">
            <input type="checkbox" bind:checked={magnetSeed} /> Keep seeding
          </label>
          <span class="spacer"></span>
          <button onclick={() => openOutside(magnet!.uri)} title="Hand the magnet to your torrent client (for proper seeding)">Open in torrent app</button>
        </div>
      </div>
    {/if}

    {#if tab === "search"}
      <form
        class="bar"
        onsubmit={(e) => {
          e.preventDefault();
          go();
        }}
      >
        <input class="grow" bind:value={q} placeholder="Search, or paste a link or magnet" spellcheck="false" />
        <select bind:value={category} title="SearXNG category">
          {#each CATEGORIES as c (c)}<option value={c}>{c}</option>{/each}
        </select>
        <button class="primary" type="submit" disabled={searching || !q.trim()}>{classifyInput(q) === "query" ? "Search" : classifyInput(q) === "url" ? "Read" : "Open"}</button>
      </form>
      {#if searchErr}
        <p class="errline small">{searchErr}</p>
        {#if status && !status.searx_up && status.searx_local}
          <p class="small">
            No SearXNG is answering at {status.searx_url}.
            {#if status.docker}<button class="link" onclick={() => (tab = "settings")}>Start the local one in Settings</button>{:else}Install Docker to run a local one, or set a remote instance in Settings.{/if}
          </p>
        {/if}
      {/if}
      {#if results}
        <div class="faint small">
          {results.results.length} results · via {results.route}{results.unresponsive.length ? ` · no answer from ${results.unresponsive.join(", ")}` : ""}
        </div>
        {#each results.answers as a (a)}<p class="answer small">{a}</p>{/each}
        {#if results.suggestions.length}
          <div class="sugg small">
            {#each results.suggestions.slice(0, 6) as s (s)}
              <button class="link" onclick={() => ((q = s), void search(1))}>{s}</button>
            {/each}
          </div>
        {/if}
        <ol class="results">
          {#each results.results as r, k (r.url + k)}
            <li>
              <button class="rtitle link" onclick={() => (r.magnet && !r.url.startsWith("http") ? openMagnet(r.magnet) : read(r.url))}>{r.title || r.url}</button>
              <div class="faint small url">{r.url}</div>
              {#if r.snippet}<div class="small snippet">{r.snippet}</div>{/if}
              <div class="rmeta small faint">
                {r.engines.join(", ")}
                {#if r.size}· {r.size}{/if}
                {#if r.seeders != null}· {r.seeders} seeders, {r.leechers ?? 0} leechers{/if}
              </div>
              <div class="ractions">
                {#if r.magnet}
                  <button class="primary small" onclick={() => openMagnet(r.magnet!)}>Magnet…</button>
                {:else if isTorrentUrl(r.url)}
                  <button class="primary small" onclick={() => openMagnet(r.url)}>Torrent…</button>
                {/if}
                <button class="ghost small" onclick={() => read(r.url)}>Read</button>
                <button class="ghost small" onclick={() => downloadUrl(r.url)} title="Download this URL as a file into the project">Download</button>
                <button class="ghost small" onclick={() => navigator.clipboard.writeText(r.magnet ?? r.url)}>Copy</button>
              </div>
            </li>
          {/each}
        </ol>
        {#if results.results.length}
          <button disabled={searching} onclick={() => search(pageNo + 1)}>{searching ? "Searching…" : "More results"}</button>
        {/if}
      {:else if !searchErr}
        <p class="faint small pad">
          Search goes to {settings?.searx_url ?? "SearXNG"}{status?.routes.search ? ` (${status.routes.search.ok ? status.routes.search.label : "route not ready"})` : ""}. Paste a web address to read it, or a magnet link to download it. .onion and .i2p work once you allow them in Settings.
        </p>
      {/if}
    {:else if tab === "reader"}
      <form
        class="bar"
        onsubmit={(e) => {
          e.preventDefault();
          if (address.trim()) void read(address.trim());
        }}
      >
        <button type="button" class="ghost" disabled={!back.length} onclick={goBack} title="Back">←</button>
        <input class="grow mono" bind:value={address} placeholder="https://… or something.onion" spellcheck="false" />
        <button class="primary" type="submit" disabled={reading}>{reading ? "…" : "Go"}</button>
      </form>
      {#if readErr}<p class="errline small">{readErr}</p>{/if}
      {#if page}
        <div class="phead">
          <strong>{page.title || page.url}</strong>
          <span class="faint small">via {page.route}{page.adapter ? ` · ${page.adapter}` : ""}{page.kind !== "html" ? ` · ${page.kind}` : ""}</span>
        </div>
        <div class="modebar">
          <div class="tabs" role="tablist" aria-label="Reader view">
            {#each MODES as md (md.m)}
              <button role="tab" class:on={readMode === md.m || (md.m === "min" && readMode === "section")} disabled={reading} title={md.hint} onclick={() => setMode(md.m)}>{md.label}</button>
            {/each}
          </div>
          <span class="faint small reduction" title="Original page size → this view, and an estimate of the tokens a model would read">
            {kb(page.original_bytes)} → {kb(page.output_bytes)}, {page.reduction} smaller · ~{page.tokens_estimate.toLocaleString()} tokens
          </span>
        </div>
        {#if page.mode === "section"}
          <div class="sectionbar small">
            <span>Section{sectionTitle ? `: ${sectionTitle}` : ""}</span>
            <button class="link" onclick={() => setMode("outline")}>Outline</button>
            <button class="link" onclick={() => setMode("min")}>Whole page</button>
          </div>
        {/if}
        <div class="actions">
          <button class="small" onclick={copyMarkdown} title="Copy this view as Markdown, with its links">Copy as Markdown</button>
          <button class="small" onclick={savePage} title="Save this view into the project as a Markdown note">Save to project</button>
          <button class="small" onclick={toAi}>Send to AI chat</button>
          <button class="small" onclick={() => downloadUrl(page!.url)}>Download as file</button>
          <button class="ghost small" onclick={() => openOutside(page!.url)}>Open in browser</button>
        </div>
        {#if page.mode === "outline"}
          {#if page.sections.length}
            <ol class="outline">
              {#each page.sections as sec (sec.index)}
                <li style:padding-left="{Math.max(0, sec.level - minLevel) * 14}px">
                  <button class="link" onclick={() => openSection(sec.index)} title="Read only this section">{sec.title}</button>
                  <span class="faint small">~{(sec.tokens_with_subsections > sec.tokens ? sec.tokens_with_subsections : sec.tokens).toLocaleString()} tokens</span>
                </li>
              {/each}
            </ol>
          {:else}
            <p class="faint small pad">This page has no headings. Use Reader for the text.</p>
          {/if}
        {:else}
          <div class="ptext" class:mono={page.mode === "data" || page.kind === "json" || page.kind === "csv"}>
            {#each splitRefs(page.text.slice(0, shown)) as part, k (k)}{#if "t" in part}{part.t}{:else if linkFor(part.n)}<button class="ref" title={linkFor(part.n)?.url} onclick={() => {
                    const l = linkFor(part.n);
                    if (l) follow(l.url);
                  }}>[{part.n}]</button>{:else}[{part.n}]{/if}{/each}
          </div>
          {#if page.text.length > shown}<button onclick={() => (shown += 60000)}>Show more ({Math.round((page.text.length - shown) / 1000)}k characters left)</button>{/if}
          {#if page.links.length && page.mode !== "links"}
            <h4>Links</h4>
            <ol class="links small">
              {#each page.links as l (l.n)}
                <li value={l.n}>
                  <button class="link" onclick={() => follow(l.url)}>{l.text || l.url}</button>
                  <span class="faint url">{l.url}</span>
                </li>
              {/each}
            </ol>
          {/if}
        {/if}
      {:else if !reading && !readErr}
        <p class="faint small pad">The reader shows pages as text: no scripts, styles or images run. Links open here; magnet links open the download dialog.</p>
      {/if}
    {:else if tab === "downloads"}
      <form
        class="bar"
        onsubmit={(e) => {
          e.preventDefault();
          addFromBox();
        }}
      >
        <input class="grow" bind:value={addLink} placeholder="Paste a file URL, magnet or .torrent link" spellcheck="false" />
        <button class="primary" type="submit" disabled={!addLink.trim() || !app.project}>Download</button>
        <button type="button" class="ghost" onclick={() => webApi.clearJobs().then(() => webApi.jobs().then((j) => (web.jobs = j)))} title="Remove finished downloads from the list">Clear finished</button>
      </form>
      <p class="faint small">
        Into <code>{status?.download_dir ?? "downloads"}/</code> · files via {status?.routes.download.ok ? status.routes.download.label : "(route not ready)"} · torrents via {status?.routes.torrent.ok ? status.routes.torrent.label : "(route not ready)"}{settings?.seed ? " · seeding on" : " · leech only"}
      </p>
      {#if !jobs.length}<p class="faint small pad">Nothing downloaded yet.</p>{/if}
      {#each jobs as j (j.id)}
        <div class="job card">
          <div class="jhead">
            <span class="kind">{j.kind === "torrent" ? "🧲" : "⇣"}</span>
            <strong class="jtitle" title={j.source}>{j.title}</strong>
            <span class="badge {j.state === 'done' || j.state === 'seeding' ? 'ok' : j.state === 'failed' ? 'err' : j.state === 'cancelled' ? '' : 'warn'}">{j.state}</span>
          </div>
          {#if isLive(j) || j.state === "done"}
            <div class="bar-track"><div class="bar-fill" style:width="{j.state === 'done' ? 100 : pct(j)}%"></div></div>
          {/if}
          <div class="small faint">
            {humanBytes(j.done)}{j.total ? ` / ${humanBytes(j.total)}` : ""}
            {#if j.mib_per_s > 0.01}· {j.mib_per_s.toFixed(2)} MiB/s{/if}
            {#if j.peers != null}· {j.peers} peers{/if}
            · {j.route}
            {#if j.leak}<span class={j.leak.ok ? "okline" : "errline"} title={j.leak.message}>· {j.leak.ok ? "leak check passed" : "leak!"}</span>{/if}
          </div>
          {#if j.detail && isLive(j)}<div class="small faint">{j.detail}…</div>{/if}
          {#if j.error}<div class="small errline">{j.error}</div>{/if}
          {#if j.notes.length}
            <details class="small"><summary class="faint">How it's routed</summary><ul class="notes">{#each j.notes as n (n)}<li>{n}</li>{/each}</ul></details>
          {/if}
          <div class="actions">
            {#if j.path}<code class="small">{j.path}</code>{#if hasExt(j.path)}<button class="ghost small" onclick={() => openFile(j.path!)}>Open</button>{/if}{/if}
            <span class="spacer"></span>
            {#if isLive(j)}<button class="ghost small warn" onclick={() => webApi.cancel(j.id)}>{j.state === "seeding" ? "Stop seeding" : "Cancel"}</button>{/if}
            {#if j.kind === "torrent" && !isLive(j)}<button class="ghost small" onclick={() => openOutside(j.source)} title="Seed it properly in your torrent app">Open in torrent app</button>{/if}
          </div>
        </div>
      {/each}
    {:else if tab === "settings" && settings}
      <section class="group">
        <h4>Routes <span class="faint small">· a route that isn't up stops the request; nothing falls back to direct</span></h4>
        {#each PURPOSES as { p, label, hint } (p)}
          <div class="route">
            <span title={hint}>{label}</span>
            <select value={settings.routes[p]} onchange={(e) => setRoute(p, e.currentTarget.value as RouteChoice)}>
              {#each ROUTES as r (r.v)}<option value={r.v}>{r.label}</option>{/each}
            </select>
            <span class="small {status?.routes[p]?.ok ? 'okline' : 'errline'}">{status?.routes[p]?.label ?? ""}</span>
            {#if settings.routes[p] !== "direct"}
              <button class="ghost small" disabled={busy === `leak-${p}`} onclick={() => leakCheck(p)}>{busy === `leak-${p}` ? "Checking…" : "Leak check"}</button>
            {/if}
          </div>
          {#if leaks[p]}<p class="small {leaks[p]!.ok ? 'okline' : 'errline'} indent">{leaks[p]!.message}</p>{/if}
        {/each}
        <label class="small inline"><input type="checkbox" checked={settings.leak_check} onchange={(e) => save({ leak_check: e.currentTarget.checked })} /> Check for leaks before every download on a non-direct route</label>
      </section>

      <section class="group">
        <h4>Tor</h4>
        <div class="row2">
          <span>Use</span>
          <select value={settings.tor_provider} onchange={(e) => save({ tor_provider: e.currentTarget.value as WebSettings["tor_provider"] })}>
            <option value="auto">Automatic (app's Tor, else system, else Tor Browser)</option>
            <option value="managed">The app's own Tor</option>
            <option value="system">System tor (9050)</option>
            <option value="browser">Tor Browser (9150)</option>
            <option value="custom">Another address</option>
          </select>
          {#if settings.tor_provider === "custom"}
            <input class="mono" value={settings.tor_custom} placeholder="127.0.0.1:9050" onchange={(e) => save({ tor_custom: e.currentTarget.value })} />
          {/if}
        </div>
        {#if status}
          <p class="small">
            {#if status.tor.socks}<span class="okline">Ready: {status.tor.provider} on {status.tor.socks}</span>
            {:else if status.tor.running}<span class="warnline">Connecting… {status.tor.bootstrap}%</span> <span class="faint">{status.tor.last_line}</span>
            {:else}<span class="faint">Not running.</span>{/if}
          </p>
          <div class="actions">
            {#if !status.tor.installed}
              <button disabled={!!busy} onclick={() => op("tor-install", webApi.torInstall, "Tor installed")}>{busy === "tor-install" ? "Installing…" : `Install Tor ${status.tor_version}`}</button>
              <span class="faint small">The official Tor Expert Bundle from torproject.org, checksum-verified. No root needed.</span>
            {:else if status.tor.running}
              <button disabled={!!busy} onclick={() => op("tor", webApi.torStop)}>Stop the app's Tor</button>
            {:else}
              <button class="primary" disabled={!!busy} onclick={() => op("tor", webApi.torStart)}>Start the app's Tor</button>
            {/if}
            {#if status.tor.installed}
              <label class="small inline" title="Only when a route uses Tor or .onion is allowed"><input type="checkbox" checked={settings.tor_autostart} onchange={(e) => save({ tor_autostart: e.currentTarget.checked })} /> Start it when the app starts</label>
            {/if}
          </div>
        {/if}
      </section>

      <section class="group">
        <h4>VPN and proxies</h4>
        <div class="row2">
          <span title="Every socket is bound to this device; if the VPN drops, requests fail instead of leaking">VPN interface</span>
          <select value={settings.interface} onchange={(e) => save({ interface: e.currentTarget.value })}>
            <option value="">(choose)</option>
            {#each [...new Set([...(status?.vpn_devices ?? []), ...(settings.interface ? [settings.interface] : [])])] as d (d)}<option value={d}>{d}</option>{/each}
          </select>
          <input class="mono narrow" placeholder="or type: wg0" value="" onchange={(e) => e.currentTarget.value && save({ interface: e.currentTarget.value.trim() })} />
        </div>
        {#if status?.direct_device}<p class="faint small indent">Your direct traffic leaves through {status.direct_device}.</p>{/if}
        <div class="row2">
          <span title="A SOCKS5 proxy: a VPN provider's, or ssh -D">SOCKS proxy</span>
          <input class="mono grow" value={settings.socks_url} placeholder="10.64.0.1:1080 or socks5h://user:pass@host:port" onchange={(e) => save({ socks_url: e.currentTarget.value })} />
        </div>
      </section>

      <section class="group">
        <h4>Hidden services</h4>
        <label class="small inline"><input type="checkbox" checked={settings.allow_onion} onchange={(e) => save({ allow_onion: e.currentTarget.checked })} /> Allow .onion (always through Tor)</label>
        <label class="small inline"><input type="checkbox" checked={settings.allow_i2p} onchange={(e) => save({ allow_i2p: e.currentTarget.checked })} /> Allow .i2p (through your I2P router's HTTP proxy)</label>
        {#if settings.allow_i2p}
          <div class="row2 indent">
            <span>I2P proxy</span>
            <input class="mono" value={settings.i2p_proxy} onchange={(e) => save({ i2p_proxy: e.currentTarget.value })} />
            <span class="small {status?.i2p_up ? 'okline' : 'errline'}">{status?.i2p_up ? "answering" : "not answering: start i2pd or I2P"}</span>
          </div>
        {/if}
      </section>

      <section class="group">
        <h4>Search</h4>
        <div class="row2">
          <span>SearXNG</span>
          <input class="mono grow" value={settings.searx_url} onchange={(e) => save({ searx_url: e.currentTarget.value })} />
        </div>
        {#if status}
          <p class="small indent">
            {#if status.searx_container}<span class="okline">The app's SearXNG is running{status.searx_instance ? `, its searches go ${status.searx_instance.route}` : ""}.</span>
            {:else if status.searx_up}<span class="okline">Answering.</span>
            {:else if status.searx_local}<span class="faint">Nothing is answering there.</span>{/if}
          </p>
          <div class="actions">
            {#if status.docker}
              <button disabled={!!busy} onclick={() => op("searx", webApi.searxStart, "Local SearXNG is up")}>{busy === "searx" ? "Starting… (first time downloads the image)" : status.searx_container ? "Restart local SearXNG" : "Run local SearXNG"}</button>
              {#if status.searx_container}<button class="ghost" disabled={!!busy} onclick={() => op("searx-stop", webApi.searxStop)}>Stop</button>{/if}
              <span class="faint small">Docker container on 127.0.0.1 only; it sends searches the search route's way.</span>
            {:else}
              <span class="faint small">Install Docker to run a private local SearXNG. Most public instances turn the JSON API off.</span>
            {/if}
          </div>
        {/if}
      </section>

      <section class="group">
        <h4>Downloads</h4>
        <div class="row2">
          <span>Folder</span>
          <input class="mono" value={settings.download_dir} onchange={(e) => save({ download_dir: e.currentTarget.value })} />
          <span class="faint small">inside the project</span>
        </div>
        <label class="small inline" title="Off: leech only. Torrents stop when complete and never accept incoming connections.">
          <input type="checkbox" checked={settings.seed} onchange={(e) => save({ seed: e.currentTarget.checked })} /> Keep seeding torrents after they finish
        </label>
        <p class="faint small indent">For long-term seeding, "Open in torrent app" hands the magnet to your own client.</p>
        {#if status && !status.rqbit}
          <div class="actions">
            <button disabled={!!busy} onclick={() => op("rqbit", webApi.rqbitInstall, "rqbit installed")}>{busy === "rqbit" ? "Installing…" : `Install rqbit ${status.rqbit_version}`}</button>
            <span class="faint small">The torrent engine (installs itself on first use too).</span>
          </div>
        {/if}
      </section>

      <section class="group">
        <h4>Agents</h4>
        <label class="small inline"><input type="checkbox" checked={settings.agents_search} onchange={(e) => save({ agents_search: e.currentTarget.checked })} /> Let agents search and read the web (web_search, web_fetch tools; same routes)</label>
        {#if settings.agents_search}
          <label class="small inline indent"><input type="checkbox" checked={settings.agents_hidden} onchange={(e) => save({ agents_hidden: e.currentTarget.checked })} /> …including .onion and .i2p</label>
        {/if}
        <p class="faint small indent">Agents never start downloads.</p>
      </section>

      {#if status?.log.length}
        <h4>Log</h4>
        <pre class="log mono small">{status.log.slice(-30).join("\n")}</pre>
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
  .chip {
    font-size: 11px;
    padding: 0 6px;
    border-radius: 999px;
    border: 1px solid currentColor;
  }
  .chip.ok,
  .okline {
    color: var(--ok-fg, var(--accent));
  }
  .chip.warn,
  .warnline,
  .warn {
    color: var(--warn-fg, var(--accent-2));
  }
  .chip.err,
  .errline {
    color: var(--err-fg, var(--accent-2));
  }
  .errline,
  .warnline {
    margin: 0;
  }
  .bar {
    display: flex;
    gap: 6px;
    align-items: center;
  }
  .grow {
    flex: 1;
    min-width: 0;
  }
  .card {
    border: 1px solid var(--border);
    border-radius: var(--radius);
    padding: 8px;
    display: flex;
    flex-direction: column;
    gap: 4px;
    background: var(--panel);
  }
  .magnet {
    border-color: var(--accent);
  }
  .mhead,
  .jhead,
  .phead {
    display: flex;
    gap: 8px;
    align-items: baseline;
    flex-wrap: wrap;
  }
  .actions {
    display: flex;
    gap: 6px;
    align-items: center;
    flex-wrap: wrap;
  }
  .inline {
    display: inline-flex;
    gap: 6px;
    align-items: center;
  }
  .indent {
    margin-left: 14px;
  }
  .notes {
    margin: 0;
    padding-left: 18px;
  }
  .results {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 10px;
  }
  .results li {
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .link {
    background: none;
    border: none;
    padding: 0;
    color: var(--accent);
    text-align: left;
    cursor: pointer;
  }
  .link:hover {
    text-decoration: underline;
  }
  .rtitle {
    font-weight: 600;
  }
  .url {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .snippet {
    color: var(--fg-dim);
  }
  .ractions {
    display: flex;
    gap: 4px;
    flex-wrap: wrap;
  }
  .sugg {
    display: flex;
    gap: 10px;
    flex-wrap: wrap;
  }
  .answer {
    border-left: 2px solid var(--accent);
    padding-left: 8px;
    margin: 0;
  }
  .modebar {
    display: flex;
    gap: 8px;
    align-items: center;
    flex-wrap: wrap;
  }
  .reduction {
    font-variant-numeric: tabular-nums;
  }
  .sectionbar {
    display: flex;
    gap: 10px;
    align-items: baseline;
    flex-wrap: wrap;
    border-left: 2px solid var(--accent);
    padding-left: 8px;
    color: var(--fg-dim);
  }
  .outline {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 3px;
  }
  .outline li {
    display: flex;
    gap: 8px;
    align-items: baseline;
  }
  .ptext.mono {
    font-family: var(--mono, monospace);
    font-size: 12px;
  }
  .ptext {
    white-space: pre-wrap;
    word-break: break-word;
    line-height: 1.5;
    font-size: 13px;
  }
  .ref {
    background: none;
    border: none;
    padding: 0 1px;
    font-size: 11px;
    color: var(--accent);
    vertical-align: super;
    cursor: pointer;
  }
  .links {
    margin: 0;
    padding-left: 28px;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .links .url {
    margin-left: 6px;
  }
  .job .jtitle {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .badge {
    font-size: 11px;
    padding: 0 6px;
    border-radius: 999px;
    border: 1px solid var(--border-strong);
  }
  .badge.ok {
    color: var(--ok-fg, var(--accent));
    border-color: currentColor;
  }
  .badge.warn {
    color: var(--warn-fg, var(--accent-2));
    border-color: currentColor;
  }
  .badge.err {
    color: var(--err-fg, var(--accent-2));
    border-color: currentColor;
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
    transition: width 0.3s;
  }
  .group {
    display: flex;
    flex-direction: column;
    gap: 6px;
    border-top: 1px solid var(--border);
    padding-top: 6px;
  }
  .route,
  .row2 {
    display: flex;
    gap: 8px;
    align-items: center;
    flex-wrap: wrap;
  }
  .route > span:first-child,
  .row2 > span:first-child {
    min-width: 90px;
  }
  .narrow {
    width: 110px;
  }
  h4 {
    margin: 4px 0 2px;
    font-size: 12px;
    color: var(--fg-dim);
  }
  .log {
    margin: 0;
    padding: 6px 8px;
    max-height: 180px;
    overflow: auto;
    background: var(--panel);
    border: 1px solid var(--border);
    border-radius: var(--radius);
    white-space: pre-wrap;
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
