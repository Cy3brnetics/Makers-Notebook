<script lang="ts">
  import { onMount } from "svelte";
  import { bytes, duration, hubApi, onBuildLog, onCode, onMqtt, onMqttClosed, onOffer, onPrinterStatus, onReceived, onTftp, onTransfer, sliceable, xferApi, type Device, type Endpoint, type EndpointView, type IncomingOffer, type Job, type LandropPeer, type LandropStatus, type MqttMessage, type PrinterKind, type PrinterStatus, type PrinterView, type RemoteEntry, type SlicedFile, type Slicer, type TftpStatus } from "../xferapi";
  import { app, errorText, openFile, toast , closeColumn } from "../state.svelte";
  import { listen } from "@tauri-apps/api/event";
  import { progressText } from "../appevents";

  // Transfer hub (Phase 4): queue, downloads, wireless OTA, printers and the slicer handoff.
  let { index }: { index: number } = $props();
  type Tab = "queue" | "remote" | "mqtt" | "landrop" | "ota" | "printers" | "slicer";
  let tab = $state<Tab>((localStorage.getItem("mn.xfer.tab") as Tab) ?? "queue");
  $effect(() => localStorage.setItem("mn.xfer.tab", tab));

  let jobs = $state<Job[]>([]);
  let dl = $state({ url: "", dest: "", target: "project" as "project" | "tools", sha: "", extract: false });

  let devices = $state<Device[]>([]);
  let scanning = $state(false);
  let ota = $state({ method: "espota" as "espota" | "elegantota" | "multipart", host: "", port: null as number | null, url: "", image: "", password: "", user: "admin", filesystem: false });
  let lastBuild = $state<string | null>(null);

  let printers = $state<PrinterView[]>([]);
  let status = $state<Record<string, PrinterStatus>>({});
  let pf = $state({ name: "", kind: "moonraker" as PrinterKind, url: "", api_key: "", snapshot_url: "", spool_slot: "", serial: "" });
  let jobFile = $state("");

  let slicers = $state<Slicer[]>([]);
  let slicerId = $state<string>("");
  let model = $state("");
  let watchSince = $state<number | null>(null);
  let sliced = $state<SlicedFile[]>([]);
  let busy = $state(false);
  /** Whether the rsync program is on this machine (rsync endpoints run it); null until checked. */
  let rsyncOk = $state<boolean | null>(null);

  // ---- remote endpoints (FTP/FTPS, WebDAV, S3, TFTP, rsync)
  type EpKind = Endpoint["kind"];
  let endpoints = $state<EndpointView[]>([]);
  let ef = $state({ name: "", kind: "ftp" as EpKind, host: "", port: null as number | null, user: "", password: "", tls: "explicit" as "none" | "explicit", url: "", endpoint: "", region: "us-east-1", bucket: "", access_key: "", path_style: true, target: "" });
  let cur = $state<string | null>(null);
  let dir = $state("");
  let entries = $state<RemoteEntry[]>([]);
  let getTo = $state("");
  let putSrc = $state("");
  let tftp = $state<TftpStatus | null>(null);
  let tf = $state({ dir: "", port: 6969, allowWrite: false, bindAll: false });
  let tftpLog = $state<string[]>([]);

  function epValue(): Endpoint {
    const opt = (s: string) => s.trim() || null;
    switch (ef.kind) {
      case "ftp": return { kind: "ftp", host: ef.host.trim(), port: ef.port, user: opt(ef.user), password: opt(ef.password), tls: ef.tls };
      case "webdav": return { kind: "webdav", url: ef.url.trim(), user: opt(ef.user), password: opt(ef.password) };
      case "s3": return { kind: "s3", endpoint: ef.endpoint.trim(), region: ef.region.trim(), bucket: ef.bucket.trim(), access_key: ef.access_key.trim(), secret_key: opt(ef.password), path_style: ef.path_style };
      case "tftp": return { kind: "tftp", host: ef.host.trim(), port: ef.port };
      default: return { kind: "rsync", target: ef.target.trim() };
    }
  }

  function epLabel(e: Endpoint): string {
    switch (e.kind) {
      case "ftp": return `${e.tls === "explicit" ? "FTPS" : "FTP"} ${e.user ? e.user + "@" : ""}${e.host}${e.port ? ":" + e.port : ""}`;
      case "webdav": return `WebDAV ${e.url}`;
      case "s3": return `S3 ${e.bucket} @ ${e.endpoint}`;
      case "tftp": return `TFTP ${e.host}:${e.port ?? 69}`;
      default: return `rsync ${e.target}`;
    }
  }

  function editEp(v: EndpointView): void {
    const e = v.endpoint as Record<string, unknown>;
    ef = { ...ef, name: v.name, kind: v.endpoint.kind, password: "", host: (e.host as string) ?? "", port: (e.port as number) ?? null, user: (e.user as string) ?? "", tls: (e.tls as "none" | "explicit") ?? "explicit", url: (e.url as string) ?? "", endpoint: (e.endpoint as string) ?? "", region: (e.region as string) ?? "us-east-1", bucket: (e.bucket as string) ?? "", access_key: (e.access_key as string) ?? "", path_style: (e.path_style as boolean) ?? true, target: (e.target as string) ?? "" };
  }

  const saveEp = () =>
    guard(async () => {
      await hubApi.endpointSave(ef.name, epValue());
      ef.password = "";
      endpoints = await hubApi.endpoints();
    }, "Endpoint saved");

  async function browse(name: string, d: string): Promise<void> {
    cur = name;
    dir = d;
    entries = [];
    await guard(async () => void (entries = await hubApi.browse(name, d)));
  }

  const up = () => browse(cur!, dir.includes("/") ? dir.slice(0, dir.lastIndexOf("/")) : "");

  // ---- MQTT
  let mb = $state(JSON.parse(localStorage.getItem("mn.mqtt.broker") ?? "null") ?? { host: "", port: null as number | null, tls: false, user: "" });
  let mpass = $state("");
  let mpub = $state({ topic: "", payload: "", qos: 0, retain: false });
  let msubTopics = $state("#");
  let subId = $state<number | null>(null);
  let messages = $state<MqttMessage[]>([]);
  const broker = () => {
    localStorage.setItem("mn.mqtt.broker", JSON.stringify(mb));
    return { host: mb.host.trim(), port: mb.port || null, tls: mb.tls, user: mb.user.trim() || null, password: mpass || null };
  };

  // ---- Lan-Drop
  let ld = $state<LandropStatus | null>(null);
  let peers = $state<LandropPeer[]>([]);
  let sendTo = $state("");
  let sendFiles = $state("");
  let offers = $state<{ id: number; offer: IncomingOffer }[]>([]);
  // Bytes received so far for accepted offers, from `landrop://progress`.
  let receiving = $state<Record<number, { done: number; total: number | null }>>({});
  let codes = $state<Record<number, string>>({});
  // Not behind `guard`: a toggle must never be dropped because another action is busy.
  async function toggleReceive(): Promise<void> {
    try {
      ld = await hubApi.landropReceive(!ld?.receiving);
    } catch (e) {
      toast(errorText(e), "error", 8000);
      ld = await hubApi.landrop().catch(() => ld);
    }
  }

  async function guard(f: () => Promise<unknown>, ok?: string): Promise<void> {
    if (busy) return;
    busy = true;
    try {
      await f();
      if (ok) toast(ok, "ok", 2000);
    } catch (e) {
      toast(errorText(e), "error", 8000);
    } finally {
      busy = false;
    }
  }

  const pct = (j: Job) => (j.total ? Math.min(100, (j.done / j.total) * 100) : j.state === "done" ? 100 : 0);

  const download = () =>
    guard(async () => {
      await xferApi.download(dl.url, dl.dest, dl.target, dl.sha.trim() || null, dl.extract);
      dl.url = dl.sha = dl.dest = "";
      tab = "queue";
    });

  const scan = () =>
    guard(async () => {
      scanning = true;
      try {
        devices = await xferApi.discover(3000);
        if (!devices.length) toast("No boards answered on mDNS. You can still type an address.", "info");
      } finally {
        scanning = false;
      }
    });

  function pick(d: Device): void {
    ota.host = d.addresses[0] ?? d.host;
    ota.port = d.port;
    ota.method = d.kind === "arduino" ? "espota" : "elegantota";
  }

  const flash = () =>
    guard(async () => {
      await xferApi.ota(ota.method, ota.host, ota.port, ota.url || null, ota.image, ota.password || null, ota.user || null, ota.filesystem);
      tab = "queue";
    });

  async function loadPrinters(): Promise<void> {
    printers = await xferApi.printers();
    status = await xferApi.printerStatus();
  }

  const savePrinter = () =>
    guard(async () => {
      await xferApi.printerSave({ name: pf.name.trim(), kind: pf.kind, url: pf.url.trim(), api_key: pf.api_key || null, snapshot_url: pf.snapshot_url || null, spool_slot: pf.spool_slot || null, serial: pf.serial.trim() || null });
      pf.api_key = "";
      await loadPrinters();
    }, "Printer saved");

  function editPrinter(p: PrinterView): void {
    pf = { name: p.name, kind: p.kind, url: p.url, api_key: "", snapshot_url: p.snapshot_url ?? "", spool_slot: p.spool_slot ?? "", serial: p.serial ?? "" };
  }

  const startJob = (name: string) =>
    guard(async () => {
      if (!jobFile.trim()) throw "Pick a .gcode file from the project.";
      if (!confirm(`Start printing ${jobFile} on ${name}?\n\nThis heats the bed and nozzle and moves the printer. Make sure the bed is clear and someone is watching.`)) return;
      await xferApi.printerStart(name, jobFile.trim());
    }, "Job sent to the printer");

  const openSlicer = () =>
    guard(async () => {
      if (!model) throw "Pick a model file (STL, 3MF, OBJ, STEP).";
      watchSince = (await xferApi.slicerOpen(model, slicerId || null)) - 2000;
      sliced = [];
    });

  onMount(() => {
    void xferApi.list().then((j) => (jobs = j));
    void xferApi.lastBuild().then((b) => (lastBuild = b));
    void xferApi.slicers().then((s) => {
      slicers = s;
      slicerId ||= s[0]?.id ?? "";
    });
    void loadPrinters();
    void hubApi.endpoints().then((e) => (endpoints = e));
    void hubApi.tftpStatus().then((t) => (tftp = t));
    void hubApi.rsyncAvailable().then((r) => (rsyncOk = r)).catch(() => (rsyncOk = null));
    void hubApi.landrop().then((s) => (ld = s)).catch(() => {});
    const focused = app.columns.find((c) => "path" in c && sliceable((c as { path: string }).path)) as { path: string } | undefined;
    if (focused) model = focused.path;
    const pend = localStorage.getItem("mn.xfer.slice");
    if (pend) {
      localStorage.removeItem("mn.xfer.slice");
      model = pend;
      tab = "slicer";
      void openSlicer();
    }
    const offs = [
      onTransfer((j) => {
        const i = jobs.findIndex((x) => x.id === j.id);
        if (i >= 0) jobs[i] = j;
        else jobs = [...jobs, j];
        if (j.state === "done" && j.kind !== "download") toast(`${j.label}: done`, "ok");
        if (j.state === "failed") toast(`${j.label}: ${j.error}`, "error", 8000);
      }),
      onPrinterStatus((n, s) => (status[n] = s)),
      onMqtt((id, m) => {
        if (id === subId) messages = [m, ...messages].slice(0, 500);
      }),
      onMqttClosed((id, e) => {
        if (id !== subId) return;
        subId = null;
        if (e) toast(`MQTT: ${e}`, "error", 8000);
      }),
      onTftp((e) => (tftpLog = [`${e.ok ? "✓" : "✗"} ${e.direction} ${e.file} · ${e.peer}${e.ok ? ` · ${bytes(e.bytes)}` : ` · ${e.error}`}`, ...tftpLog].slice(0, 50))),
      onOffer((id, offer) => {
        offers = [...offers, { id, offer }];
        tab = "landrop";
        toast(`Lan-Drop: ${offer.from.name} wants to send ${offer.files.length} file(s)`, "info", 8000);
      }),
      listen<{ id: number; done: number; total: number | null }>("landrop://progress", (e) => (receiving[e.payload.id] = { done: e.payload.done, total: e.payload.total })),
      onReceived((r) => {
        offers = offers.filter((o) => o.id !== r.id);
        delete receiving[r.id];
        if (r.saved?.length) {
          toast(`Received ${r.saved.join(", ")}`, "ok", 6000);
          window.dispatchEvent(new CustomEvent("mn:tree-refresh"));
        } else if (r.error) toast(`Lan-Drop: ${r.error}`, "error", 8000);
      }),
      onCode((c) => (codes[c.job] = `${c.code} · ${c.peer.name} (${c.peer.fingerprint})`)),
      onBuildLog((path) => {
        window.dispatchEvent(new CustomEvent("mn:file-changed", { detail: { path, from: "printer" } }));
        window.dispatchEvent(new CustomEvent("mn:tree-refresh"));
        toast(`Print logged in ${path}`, "info");
      }),
    ];
    // Slicer output watcher: poll only while a handoff is open.
    const timer = setInterval(async () => {
      if (watchSince == null || !app.project) return;
      sliced = await xferApi.slicerRecent(watchSince).catch(() => sliced);
    }, 2500);
    return () => {
      clearInterval(timer);
      // Receiving and subscriptions belong to this column: stop them when it closes.
      if (ld?.receiving) void hubApi.landropReceive(false);
      if (subId != null) void hubApi.mqttUnsubscribe(subId);
      for (const o of offs) void o.then((f) => f());
    };
  });
</script>

<section class="col" style="--col-w: 640px" onfocusin={() => (app.focused = index)}>
  <header>
    <span class="name">Transfers</span>
    {#each [["queue", `Queue${jobs.some((j) => j.state === "running") ? " ●" : ""}`], ["remote", "Remote"], ["mqtt", "MQTT"], ["landrop", `Lan-Drop${offers.length ? " ●" : ""}`], ["ota", "OTA"], ["printers", "Printers"], ["slicer", "Slicer"]] as [id, label] (id)}
      <button class="ghost" class:on={tab === id} onclick={() => (tab = id as Tab)}>{label}</button>
    {/each}
    <span class="spacer"></span>
      <button class="ghost col-close" onclick={() => closeColumn(index)} aria-label="Close" title="Close (Ctrl+K W)">✕</button>
  </header>
  <div class="col-body">
    {#if tab === "queue"}
      <h5>Download</h5>
      <div class="row"><input class="mono grow" bind:value={dl.url} placeholder="https://… or ipfs://…" aria-label="Download URL" /></div>
      <div class="row small">
        <select bind:value={dl.target} aria-label="Save to"><option value="project">into the project</option><option value="tools">into the tools folder</option></select>
        <input class="mono grow" bind:value={dl.dest} placeholder="path (default: file name from the URL)" aria-label="Destination" />
      </div>
      <div class="row small">
        <input class="mono grow" bind:value={dl.sha} placeholder="SHA-256 to verify (recommended)" aria-label="SHA-256" />
        <label><input type="checkbox" bind:checked={dl.extract} /> extract archive</label>
        <button onclick={download} disabled={busy || !dl.url.trim()}>Download</button>
      </div>
      {#if !app.info?.arduino_cli}
        <div class="notice small">arduino-cli is not installed. <button class="ghost" onclick={() => guard(async () => { await xferApi.installArduinoCli(); }, "Installing arduino-cli")}>Download the latest release</button> (verified against its published checksums, kept in the app's tools folder).</div>
      {/if}
      <div class="row"><h5>Queue</h5><span class="spacer"></span><button class="ghost" onclick={() => guard(async () => { await xferApi.clear(); jobs = await xferApi.list(); })}>Clear finished</button></div>
      {#each [...jobs].reverse() as j (j.id)}
        <div class="job">
          <div class="row small">
            <span class="kind">{j.kind}</span><span class="grow label" title={j.label}>{j.label}</span>
            <span class="st {j.state}">{j.state}</span>
            {#if j.state === "running"}<button class="ghost tiny" onclick={() => xferApi.cancel(j.id)}>cancel</button>{/if}
            {#if j.state === "failed" || j.state === "cancelled"}<button class="ghost tiny" onclick={() => guard(() => xferApi.retry(j.id))} title="Downloads resume from where they stopped">retry</button>{/if}
          </div>
          <div class="bar"><span style:width="{pct(j)}%" class:ok={j.state === "done"} class:badbg={j.state === "failed"}></span></div>
          <div class="faint small">{bytes(j.done)}{j.total ? ` / ${bytes(j.total)}` : ""}{j.result ? ` · ${j.result}` : ""}{j.error ? ` · ${j.error}` : ""}</div>
          {#if j.kind === "landrop" && codes[j.id] && j.state === "running"}<div class="code small">Code {codes[j.id]}: check that the receiver shows the same code.</div>{/if}
        </div>
      {:else}<p class="faint small">Nothing queued.</p>{/each}
    {:else if tab === "remote"}
      {#each endpoints as e (e.name)}
        <div class="row small ep" class:on={cur === e.name}>
          <b>{e.name}</b><span class="faint grow label">{epLabel(e.endpoint)}</span>
          {#if e.endpoint.kind === "rsync" && rsyncOk === false}<span class="amber" title="rsync endpoints run the rsync program, which is not installed or not on PATH">rsync not installed</span>{/if}
          {#if e.endpoint.kind !== "tftp"}<button class="ghost tiny" onclick={() => browse(e.name, "")}>browse</button>{:else}<button class="ghost tiny" onclick={() => { cur = e.name; entries = []; dir = ""; }}>use</button>{/if}
          <button class="ghost tiny" onclick={() => editEp(e)}>edit</button>
          <button class="ghost tiny" onclick={() => guard(async () => { if (!confirm(`Remove endpoint ${e.name}? Its saved connection settings are deleted.`)) return; await hubApi.endpointRemove(e.name); endpoints = await hubApi.endpoints(); if (cur === e.name) cur = null; })}>remove</button>
        </div>
      {:else}<p class="faint small">No remote endpoints yet.</p>{/each}
      {#if cur}
        <h5>{cur}: /{dir}</h5>
        {#if endpoints.find((e) => e.name === cur)?.endpoint.kind !== "tftp"}
          <div class="row small">
            <button class="ghost tiny" onclick={up} disabled={!dir}>↑ up</button>
            <button class="ghost tiny" onclick={() => browse(cur!, dir)}>refresh</button>
            <input class="mono grow" bind:value={getTo} placeholder="download into (project folder, default: root)" aria-label="Download into" />
          </div>
          <div class="listing">
            {#each entries as r (r.path)}
              <div class="row small entry">
                {#if r.is_dir}<button class="link mono grow" onclick={() => browse(cur!, r.path)}>📁 {r.name}</button>
                {:else}<span class="mono grow">{r.name}</span><span class="faint">{r.size != null ? bytes(r.size) : ""}</span>
                  <button class="ghost tiny" onclick={() => guard(async () => { await hubApi.get(cur!, r.path, getTo); }, `Downloading ${r.name}`)}>get</button>{/if}
              </div>
            {:else}<p class="faint small">Empty (or not listed yet).</p>{/each}
          </div>
        {:else}
          <div class="row small"><input class="mono grow" bind:value={dir} placeholder="file name on the TFTP server" aria-label="TFTP file" /><input class="mono grow" bind:value={getTo} placeholder="into (project folder)" /><button onclick={() => guard(async () => { await hubApi.get(cur!, dir, getTo); }, "Downloading")} disabled={!dir.trim()}>Get</button></div>
        {/if}
        <div class="row small">
          <input class="mono grow" bind:value={putSrc} placeholder="project file to upload, e.g. build/fw.bin" aria-label="File to upload" />
          <button onclick={() => guard(async () => { await hubApi.put(cur!, putSrc, dir ? dir + "/" : ""); }, "Uploading")} disabled={busy || !putSrc.trim()}>Upload here</button>
        </div>
      {/if}
      <h5>{endpoints.some((e) => e.name === ef.name) ? `Edit ${ef.name}` : "Add an endpoint"}</h5>
      <div class="form">
        <label class="field"><span>Name</span><input bind:value={ef.name} placeholder="build server" /></label>
        <label class="field"><span>Type</span><select bind:value={ef.kind}><option value="ftp">FTP / FTPS</option><option value="webdav">WebDAV</option><option value="s3">S3 / MinIO</option><option value="tftp">TFTP</option><option value="rsync">rsync</option></select></label>
        {#if ef.kind === "ftp" || ef.kind === "tftp"}
          <label class="field"><span>Host</span><input class="mono" bind:value={ef.host} placeholder="192.168.1.10" /></label>
          <label class="field"><span>Port</span><input type="number" bind:value={ef.port} placeholder={ef.kind === "ftp" ? "21" : "69"} /></label>
        {/if}
        {#if ef.kind === "ftp"}<label class="field"><span>Encryption</span><select bind:value={ef.tls}><option value="explicit">FTPS (AUTH TLS)</option><option value="none">none (plain FTP)</option></select></label>{/if}
        {#if ef.kind === "webdav"}<label class="field"><span>URL</span><input class="mono" bind:value={ef.url} placeholder="https://cloud.example/remote.php/dav/files/me" /></label>{/if}
        {#if ef.kind === "s3"}
          <label class="field"><span>Endpoint</span><input class="mono" bind:value={ef.endpoint} placeholder="https://s3.eu-central-1.amazonaws.com" /></label>
          <label class="field"><span>Region</span><input class="mono" bind:value={ef.region} /></label>
          <label class="field"><span>Bucket</span><input class="mono" bind:value={ef.bucket} /></label>
          <label class="field"><span>Access key</span><input class="mono" bind:value={ef.access_key} /></label>
          <label class="field"><span>Path-style URLs</span><input type="checkbox" bind:checked={ef.path_style} /></label>
        {/if}
        {#if ef.kind === "ftp" || ef.kind === "webdav"}<label class="field"><span>User</span><input bind:value={ef.user} placeholder={ef.kind === "ftp" ? "anonymous" : ""} /></label>{/if}
        {#if ef.kind === "ftp" || ef.kind === "webdav" || ef.kind === "s3"}
          <label class="field"><span>{ef.kind === "s3" ? "Secret key" : "Password"}</span><input type="password" bind:value={ef.password} autocomplete="off" placeholder={endpoints.find((e) => e.name === ef.name)?.has_secret ? "(stored; leave empty to keep)" : ""} /></label>
        {/if}
        {#if ef.kind === "rsync"}<label class="field"><span>Target</span><input class="mono" bind:value={ef.target} placeholder="me@buildbox:/srv/firmware or rsync://host/module" /></label>{/if}
      </div>
      {#if ef.kind === "rsync" && rsyncOk !== null}
        <p class="small" class:ok={rsyncOk} class:amber={!rsyncOk}>{rsyncOk ? "rsync is installed on this machine." : "rsync is not installed on this machine (or not on PATH). Install it from your package manager to use rsync endpoints."}</p>
      {/if}
      <div class="row"><button onclick={saveEp} disabled={busy || !ef.name.trim()}>Save endpoint</button></div>
      <p class="hint">Endpoints and passwords are stored for this user on this machine (owner-only file), not in the project. Plain FTP and TFTP send everything unencrypted. rsync over SSH uses your SSH keys or agent and never prompts.</p>
      <h5>TFTP server</h5>
      {#if tftp}
        <div class="row small"><span class="ok">Serving <span class="mono">{tftp.dir}</span> on <span class="mono">{tftp.address}</span>{tftp.allow_write ? " (uploads allowed)" : " (read-only)"}</span><span class="spacer"></span><button onclick={() => guard(async () => { await hubApi.tftpStop(); tftp = null; })}>Stop</button></div>
        {#each tftpLog as l, i (i)}<div class="mono small faint">{l}</div>{/each}
      {:else}
        <div class="row small">
          <input class="mono grow" bind:value={tf.dir} placeholder="project folder to serve (default: root)" aria-label="TFTP folder" />
          <input type="number" bind:value={tf.port} style="width: 6em" aria-label="TFTP port" />
          <label><input type="checkbox" bind:checked={tf.allowWrite} /> allow uploads</label>
          <label title="Off: only this computer can connect"><input type="checkbox" bind:checked={tf.bindAll} /> whole network</label>
          <button onclick={() => guard(async () => void (tftp = await hubApi.tftpStart(tf.dir, tf.port, tf.allowWrite, tf.bindAll)))}>Start</button>
        </div>
        <p class="hint">For network boot and bootloader recovery. No passwords or encryption: start it only when needed. Uploads never overwrite.</p>
      {/if}
    {:else if tab === "mqtt"}
      <div class="form">
        <label class="field"><span>Broker</span><input class="mono" bind:value={mb.host} placeholder="mqtt.local" /></label>
        <label class="field"><span>Port</span><input type="number" bind:value={mb.port} placeholder={mb.tls ? "8883" : "1883"} /></label>
        <label class="field"><span>TLS</span><input type="checkbox" bind:checked={mb.tls} /></label>
        <label class="field"><span>User</span><input bind:value={mb.user} /></label>
        <label class="field"><span>Password</span><input type="password" bind:value={mpass} autocomplete="off" placeholder="not stored" /></label>
      </div>
      <h5>Subscribe</h5>
      <div class="row small">
        <input class="mono grow" bind:value={msubTopics} placeholder="sensors/#, bench/+/state" aria-label="Topics" />
        {#if subId == null}
          <button onclick={() => guard(async () => { messages = []; subId = await hubApi.mqttSubscribe(broker(), msubTopics.split(",")); })} disabled={busy || !mb.host.trim()}>Subscribe</button>
        {:else}<button onclick={() => { void hubApi.mqttUnsubscribe(subId!); subId = null; }}>Stop</button>{/if}
      </div>
      <div class="listing">
        {#each messages as m, i (i)}
          <div class="small msg"><span class="mono kind">{m.topic}</span>{m.retained ? " (retained)" : ""} <span class="mono">{m.payload.slice(0, 400)}</span></div>
        {:else}<p class="faint small">{subId != null ? "Waiting for messages…" : "Not subscribed."}</p>{/each}
      </div>
      <h5>Publish</h5>
      <div class="row small">
        <input class="mono grow" bind:value={mpub.topic} placeholder="topic" aria-label="Publish topic" />
        <select bind:value={mpub.qos} aria-label="QoS"><option value={0}>QoS 0</option><option value={1}>QoS 1</option></select>
        <label><input type="checkbox" bind:checked={mpub.retain} /> retain</label>
      </div>
      <div class="row small">
        <input class="mono grow" bind:value={mpub.payload} placeholder="payload" aria-label="Payload" />
        <button onclick={() => guard(async () => { await hubApi.mqttPublish(broker(), mpub.topic, mpub.payload, mpub.qos, mpub.retain); }, "Published")} disabled={busy || !mb.host.trim() || !mpub.topic.trim()}>Publish</button>
      </div>
      <p class="hint">Publishing can switch smart plugs and relays, so it only happens when you press Publish; flows, schedules and the AI cannot publish. The broker password is kept in memory only.</p>
    {:else if tab === "landrop"}
      {#each offers as o (o.id)}
        <div class="notice offer">
          <div><b>{o.offer.from.name}</b> <span class="faint small">({o.offer.from.fingerprint}, {o.offer.address})</span> wants to send {o.offer.files.length} file(s), {bytes(o.offer.total)}:</div>
          <div class="mono small">{o.offer.files.map((f) => `${f.name} (${bytes(f.size)})`).join(", ")}</div>
          <div class="code">Code {o.offer.code}</div>
          <div class="small">Accept only if the sender sees the same code.</div>
          {#if receiving[o.id]}
            {@const p = receiving[o.id]}
            <div class="small">Receiving… {progressText(p.done, p.total ?? o.offer.total)}</div>
            <div class="bar"><span style:width="{Math.min(100, (p.done / Math.max(1, p.total ?? o.offer.total)) * 100)}%"></span></div>
          {:else}
            <div class="row">
              <button class="primary" onclick={() => guard(async () => { await hubApi.landropAnswer(o.id, true); })}>Accept</button>
              <button onclick={() => guard(async () => { await hubApi.landropAnswer(o.id, false); offers = offers.filter((x) => x.id !== o.id); })}>Decline</button>
            </div>
          {/if}
        </div>
      {/each}
      {#if ld}
        <div class="row small">
          <span>This computer: <b>{ld.name}</b> <span class="mono faint">{ld.fingerprint}</span></span>
          <button class="ghost tiny" onclick={() => { const n = prompt("Name shown to other computers", ld!.name); if (n) void guard(async () => { await hubApi.landropName(n); ld = await hubApi.landrop(); }); }}>rename</button>
        </div>
        <div class="row small">
          <label><input type="checkbox" checked={ld.receiving} onchange={toggleReceive} /> Receive files</label>
          {#if ld.receiving}<span class="faint">on port {ld.port}, into <span class="mono">lan-drop/</span>{ld.mdns_error ? ` · not discoverable (${ld.mdns_error})` : ""}</span>{/if}
        </div>
      {/if}
      <h5>Send</h5>
      <div class="row small">
        <button onclick={() => guard(async () => { peers = await hubApi.landropPeers(3000); if (!peers.length) toast("No receivers found. The other computer must have 'Receive files' on.", "info"); })} disabled={busy}>Find computers</button>
        {#each peers as p (p.fingerprint)}<button class="ghost" class:on={sendTo === `${p.addresses[0]}:${p.port}`} onclick={() => (sendTo = `${p.addresses[0]}:${p.port}`)}>{p.name} <span class="faint mono">{p.fingerprint.slice(0, 9)}</span></button>{/each}
      </div>
      <div class="row small">
        <input class="mono" bind:value={sendTo} placeholder="address:port" aria-label="Receiver address" />
        <input class="mono grow" bind:value={sendFiles} placeholder="project files, comma-separated" aria-label="Files to send" />
        <button class="primary" onclick={() => guard(async () => { await hubApi.landropSend(sendTo, sendFiles.split(",").map((f) => f.trim()).filter(Boolean)); tab = "queue"; })} disabled={busy || !sendTo.trim() || !sendFiles.trim()}>Send</button>
      </div>
      <p class="hint">End-to-end encrypted (X25519, ChaCha20-Poly1305), no server or account. Both screens show a 6-digit code: if the codes match, nobody on the network is in between. Receiving stops when this column closes. Offers need your accept, files never overwrite, and each one is kept only if its checksum matches.</p>
    {:else if tab === "ota"}
      <div class="row">
        <button onclick={scan} disabled={busy || scanning}>{scanning ? "Listening…" : "Find boards (mDNS)"}</button>
        <span class="faint small">ArduinoOTA boards and HTTP update pages on this network</span>
      </div>
      {#each devices as d (d.kind + d.name)}
        <button class="dev" onclick={() => pick(d)}>
          <b>{d.name}</b> <span class="faint small">{d.kind === "arduino" ? "ArduinoOTA" : "HTTP"} · {d.addresses.join(", ") || d.host}:{d.port}{d.board ? ` · ${d.board}` : ""}{d.needs_password ? " · password" : ""}</span>
        </button>
      {/each}
      <h5>Upload</h5>
      <div class="form">
        <label class="field"><span>Method</span>
          <select bind:value={ota.method}><option value="espota">ArduinoOTA (ESP32 / ESP8266)</option><option value="elegantota">ElegantOTA</option><option value="multipart">HTTP update page (POST)</option></select>
        </label>
        <label class="field"><span>Board address</span><input class="mono" bind:value={ota.host} placeholder="192.168.1.40 or esp32.local" /></label>
        <label class="field"><span>Port</span><input type="number" bind:value={ota.port} placeholder={ota.method === "espota" ? "3232 (ESP8266: 8266)" : "80"} /></label>
        {#if ota.method === "multipart"}<label class="field"><span>Update URL</span><input class="mono" bind:value={ota.url} placeholder="http://board/update" /></label>{/if}
        <label class="field"><span>Firmware</span><input class="mono" bind:value={ota.image} placeholder={lastBuild ? "empty = last build" : "project path to a .bin"} /></label>
        <label class="field"><span>Password</span><input type="password" bind:value={ota.password} autocomplete="off" /></label>
        {#if ota.method !== "espota"}<label class="field"><span>User</span><input bind:value={ota.user} /></label>{/if}
        <label class="field"><span>File system image</span><input type="checkbox" bind:checked={ota.filesystem} /></label>
      </div>
      {#if lastBuild}<p class="hint">Last build: <span class="mono">{lastBuild}</span></p>{/if}
      <div class="row"><button class="primary" onclick={flash} disabled={busy || (!ota.host && !ota.url)}>Flash over Wi-Fi</button></div>
      <p class="hint">ArduinoOTA needs the board to connect back to this computer over TCP: allow incoming connections in your firewall. Pico W and STM32 HTTP bootloaders work through "HTTP update page" if they accept a multipart POST.</p>
    {:else if tab === "printers"}
      {#each printers as p (p.name)}
        {@const s = status[p.name]}
        <div class="printer">
          <div class="row">
            <b>{p.name}</b> <span class="faint small">{p.kind} · {p.url}{p.spool_slot ? ` · spool ${p.spool_slot}` : ""}</span>
            <span class="spacer"></span>
            <span class="st {s?.state ?? 'offline'}">{s?.state ?? "…"}</span>
            <button class="ghost tiny" onclick={() => editPrinter(p)}>edit</button>
            <button class="ghost tiny" onclick={() => guard(async () => { if (!confirm(`Remove printer ${p.name}?`)) return; await xferApi.printerRemove(p.name); await loadPrinters(); })}>remove</button>
          </div>
          {#if s && s.state !== "offline"}
            <div class="small">
              {s.file ?? ""}{s.progress != null && (s.state === "printing" || s.state === "paused") ? ` · ${(s.progress * 100).toFixed(1)}%` : ""}{s.layer ? ` · layer ${s.layer}${s.total_layers ? `/${s.total_layers}` : ""}` : ""}{s.print_duration_s ? ` · ${duration(s.print_duration_s)}` : ""}
              {#if s.extruder}· nozzle {s.extruder[0].toFixed(0)}/{s.extruder[1].toFixed(0)} °C{/if}
              {#if s.bed}· bed {s.bed[0].toFixed(0)}/{s.bed[1].toFixed(0)} °C{/if}
            </div>
            {#if s.state === "printing" || s.state === "paused"}<div class="bar"><span style:width="{(s.progress ?? 0) * 100}%"></span></div>{/if}
          {:else if s?.message}<div class="small faint">{s.message}</div>{/if}
          {#if p.kind !== "bambu"}
          <div class="row small">
            <input class="mono grow" bind:value={jobFile} placeholder="calibration/temp-tower.gcode" aria-label="G-code to print" />
            <button class="ghost" onclick={() => startJob(p.name)} disabled={busy || s?.state === "printing" || s?.state === "paused"} title="Re-run a pre-sliced, verified G-code file (asks for confirmation)">Print file…</button>
          </div>
          {/if}
        </div>
      {:else}<p class="faint small">No printers. The notebook only watches printers you add here; nothing is polled otherwise.</p>{/each}
      <h5>{printers.some((p) => p.name === pf.name) ? `Edit ${pf.name}` : "Add a printer"}</h5>
      <div class="form">
        <label class="field"><span>Name</span><input bind:value={pf.name} placeholder="Voron" /></label>
        <label class="field"><span>Type</span><select bind:value={pf.kind}><option value="moonraker">Klipper (Moonraker)</option><option value="octoprint">OctoPrint</option><option value="bambu">Bambu Lab (LAN)</option></select></label>
        <label class="field"><span>Address</span><input class="mono" bind:value={pf.url} placeholder={pf.kind === "moonraker" ? "http://voron.local:7125" : pf.kind === "bambu" ? "192.168.1.60" : "http://octopi.local"} /></label>
        {#if pf.kind === "bambu"}<label class="field"><span>Serial number</span><input class="mono" bind:value={pf.serial} placeholder="01S00C123456789" /></label>{/if}
        <label class="field"><span>{pf.kind === "bambu" ? "LAN access code" : "API key"}</span><input type="password" bind:value={pf.api_key} placeholder={printers.find((p) => p.name === pf.name)?.has_key ? "(stored; leave empty to keep)" : pf.kind === "moonraker" ? "optional for Moonraker" : ""} autocomplete="off" /></label>
        <label class="field"><span>Webcam snapshot</span><input class="mono" bind:value={pf.snapshot_url} placeholder="default: /webcam/?action=snapshot" /></label>
        <label class="field" title="After a finished print the filament used is deducted from the spool in this slot (Inventory > Spools)"><span>Spool slot</span><input bind:value={pf.spool_slot} placeholder="AMS1-1" /></label>
      </div>
      <div class="row"><button onclick={savePrinter} disabled={busy}>Save printer</button></div>
      <p class="hint">When a print finishes or stops, a webcam snapshot and a summary are added to <span class="mono">docs/build_log.md</span> in the open project. Printers and their keys are stored for this user on this machine, not in the project. Bambu Lab printers are watched read-only over MQTT (LAN mode); their self-signed certificate is pinned on first connection, and printing on them from here is not supported.</p>
    {:else}
      {#if !slicers.length}
        <div class="notice warn small">No slicer found on PATH (OrcaSlicer, PrusaSlicer, Bambu Studio, SuperSlicer, Cura).</div>
      {/if}
      <div class="row">
        <input class="mono grow" bind:value={model} placeholder="models/part.stl" aria-label="Model file" />
        <select bind:value={slicerId} aria-label="Slicer">{#each slicers as s (s.id)}<option value={s.id}>{s.label}</option>{/each}</select>
        <button class="primary" onclick={openSlicer} disabled={busy || !slicers.length}>Open in slicer</button>
      </div>
      <p class="hint">Ctrl+Shift+S opens the model in the focused column. Slice and send from your slicer as usual; export the G-code into this project and it shows up below.</p>
      {#if watchSince != null}
        <div class="row small"><span class="ok">Watching the project for new G-code…</span><span class="spacer"></span><button class="ghost tiny" onclick={() => (watchSince = null)}>stop</button></div>
        {#each sliced as f (f.path)}
          <div class="job">
            <button class="link mono" onclick={() => openFile(f.path)}>{f.path}</button> <span class="faint small">{bytes(f.bytes)}</span>
            {#if f.summary}
              <div class="small">{f.summary.slicer ?? ""} · {duration(f.summary.print_time_s)} · {f.summary.filament_mm != null ? `${(f.summary.filament_mm / 1000).toFixed(2)} m` : "–"}{f.summary.filament_g != null ? ` (${f.summary.filament_g} g)` : ""}{f.summary.layers ? ` · ${f.summary.layers} layers` : ""}{f.summary.nozzle_temp ? ` · ${f.summary.nozzle_temp}/${f.summary.bed_temp ?? "?"} °C` : ""}{f.summary.material ? ` · ${f.summary.material}` : ""}</div>
            {/if}
          </div>
        {:else}<p class="faint small">No new G-code yet.</p>{/each}
      {/if}
    {/if}
  </div>
</section>

<style>
  .row {
    display: flex;
    gap: 6px;
    align-items: center;
    flex-wrap: wrap;
    margin: 4px 0;
  }
  .grow {
    flex: 1;
    min-width: 0;
  }
  .label {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .spacer {
    flex: 1;
  }
  .form {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 2px 10px;
  }
  .job,
  .printer {
    border-bottom: 1px solid var(--border);
    padding: 4px 0;
  }
  .kind {
    font-family: var(--mono);
    color: var(--cyan);
  }
  .bar {
    height: 4px;
    background: var(--panel-2);
  }
  .bar span {
    display: block;
    height: 100%;
    background: var(--cyan);
  }
  .bar span.ok {
    background: var(--green);
  }
  .bar span.badbg {
    background: var(--red);
  }
  .st.done,
  .st.printing,
  .st.complete {
    color: var(--green);
  }
  .st.failed,
  .st.error {
    color: var(--red);
  }
  .st.running,
  .st.paused {
    color: var(--amber);
  }
  .st.offline,
  .st.cancelled {
    color: var(--fg-faint);
  }
  .dev {
    display: block;
    width: 100%;
    text-align: left;
    background: none;
    border: none;
    padding: 3px 0;
    min-height: 0;
    font: inherit;
  }
  .tiny {
    min-height: 0;
    padding: 0 4px;
    font-size: 11px;
  }
  .link {
    background: none;
    border: none;
    padding: 0;
    min-height: 0;
    color: var(--cyan);
    cursor: pointer;
  }
  .small {
    font-size: 11px;
  }
  button.on {
    color: var(--amber);
  }
  h5 {
    margin: 8px 0 2px;
  }
  .listing {
    max-height: 260px;
    overflow: auto;
    border: 1px solid var(--border);
    padding: 2px 4px;
  }
  .entry,
  .msg {
    margin: 0;
    border-bottom: 1px solid var(--panel-2);
  }
  .ep.on b {
    color: var(--amber);
  }
  .code {
    font-family: var(--mono);
    font-size: 16px;
    color: var(--amber);
    margin: 4px 0;
  }
  .offer {
    margin-bottom: 8px;
  }
</style>
