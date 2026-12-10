<script lang="ts">
  import { onMount } from "svelte";
  import { clusterApi, type ClusterNodeView } from "../clusterapi";
  import {
    fleetApi,
    healthText,
    hintAction,
    hintCmd,
    hostState,
    leaseLeft,
    mb,
    planLines,
    staleText,
    vramOf,
    type FleetView,
    type GatePlan,
    type Hint,
    type HostView,
    type Preset,
    type UserCmd,
    parseModelList,
    type SpawnPolicy,
  } from "../fleetapi";
  import { errorText, toast } from "../state.svelte";

  // Fleet: every AI host with its GPUs and workers, controls to steer them,
  // one-click setups, rebalance hints, and the spawn gate that lets the app
  // start workers on a node for a limited lease. Polls every 3 s while visible.
  let { nodes = [] }: { nodes?: ClusterNodeView[] } = $props();

  let view = $state.raw<FleetView | null>(null);
  let presets = $state.raw<Preset[]>([]);
  let error = $state("");
  let busy = $state<string | null>(null);
  let root: HTMLElement | undefined = $state();
  let visible = $state(false);
  let now = $state(Date.now());
  let gatePlans = $state<Record<string, GatePlan | null>>({});
  let spawnForm = $state<Record<string, { model: string; ctx: number; lease: number } | undefined>>({});
  let pinForm = $state<Record<string, { model: string; ctx: number } | undefined>>({});
  let moveForm = $state<Record<string, { model: string; to: string } | undefined>>({});
  let showPresets = $state(false);
  /** Spawn policy per node, loaded with the gate section. */
  let policies = $state<Record<string, SpawnPolicy | undefined>>({});
  let allowText = $state<Record<string, string>>({});
  let policyOpen = $state<Record<string, boolean>>({});

  async function loadPolicy(nodeId: string): Promise<void> {
    try {
      const p = await fleetApi.spawnPolicyGet(nodeId);
      policies = { ...policies, [nodeId]: p };
      allowText = { ...allowText, [nodeId]: p.allowed_models.join("\n") };
    } catch {
      /* older backend: no policy commands */
    }
  }

  async function savePolicy(nodeId: string): Promise<void> {
    const p = policies[nodeId];
    if (!p) return;
    const next: SpawnPolicy = { ...p, allowed_models: parseModelList(allowText[nodeId] ?? "") };
    busy = `policy:${nodeId}`;
    try {
      policies = { ...policies, [nodeId]: await fleetApi.spawnPolicySet(nodeId, next) };
      toast(next.allowed_models.length ? `Allowed ${next.allowed_models.length} model(s).` : "No model may be started on this node.", "ok", 3000);
    } catch (e) {
      toast(errorText(e), "error", 7000);
    } finally {
      busy = null;
    }
  }

  $effect(() => {
    for (const n of nodes) if (!(n.id in policies)) void loadPolicy(n.id);
  });
  /** The backend has no fleet commands (older build): stop polling and say so once. */
  let unsupported = $state(false);

  async function cancelJob(jobId: string): Promise<void> {
    busy = `cancel:${jobId}`;
    try {
      await fleetApi.cancel(jobId);
      view = await fleetApi.view();
    } catch (e) {
      toast(errorText(e), "error", 5000);
    } finally {
      busy = null;
    }
  }

  async function poll(): Promise<void> {
    try {
      view = await fleetApi.view();
      now = view.now_ms || Date.now();
      error = "";
    } catch (e) {
      error = errorText(e);
      if (/not found|unknown command|not allowed/i.test(error)) unsupported = true;
    }
  }

  async function loadPresets(): Promise<void> {
    try {
      presets = await fleetApi.presets();
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  onMount(() => {
    const io = new IntersectionObserver((es) => (visible = es.some((e) => e.isIntersecting)));
    if (root) io.observe(root);
    return () => io.disconnect();
  });

  // Poll every 3 s while the panel is on screen and the window is visible.
  $effect(() => {
    if (!visible || unsupported) return;
    void poll();
    const t = setInterval(() => {
      if (document.visibilityState === "visible") void poll();
      else now = Date.now();
    }, 3000);
    const tick = setInterval(() => (now += 1000), 1000);
    return () => {
      clearInterval(t);
      clearInterval(tick);
    };
  });

  async function run(label: string, f: () => Promise<unknown>, ok?: string): Promise<void> {
    busy = label;
    try {
      await f();
      if (ok) toast(ok, "ok", 2500);
    } catch (e) {
      toast(errorText(e), "error", 7000);
    } finally {
      busy = null;
      await poll();
    }
  }

  const cmd = (c: UserCmd, ok?: string) => run(`${c.cmd}:${"host" in c ? c.host : c.from}`, () => fleetApi.cmd(c), ok);

  function onHint(h: Hint): void {
    const c = hintCmd(h);
    if (c) void cmd(c, "Done.");
    else if (h.kind === "spawn") spawnForm = { ...spawnForm, [h.host]: { model: h.model, ctx: 8192, lease: 3600 } };
  }

  async function applyPreset(p: Preset): Promise<void> {
    if (!confirm(`Apply "${p.name}"?\n\n${p.what_you_get}`)) return;
    await run(`preset:${p.name}`, () => fleetApi.applyPreset(p.name), `Applied: ${p.name}`);
  }

  async function showGatePlan(nodeId: string): Promise<void> {
    try {
      gatePlans = { ...gatePlans, [nodeId]: await fleetApi.gatePlan(nodeId) };
    } catch (e) {
      toast(errorText(e), "error", 7000);
    }
  }

  async function installGate(nodeId: string): Promise<void> {
    await run(`gate:${nodeId}`, () => fleetApi.gateInstall(nodeId), "Spawn gate installed.");
    gatePlans = { ...gatePlans, [nodeId]: null };
  }

  async function removeGate(nodeId: string, name: string): Promise<void> {
    if (!confirm(`Remove the spawn gate from ${name}? Workers it started are stopped and its key is removed from authorized_keys.`)) return;
    await run(`gate:${nodeId}`, () => fleetApi.gateRemove(nodeId), "Spawn gate removed.");
  }

  async function spawn(nodeId: string): Promise<void> {
    const f = spawnForm[nodeId];
    if (!f || !f.model.trim()) return;
    busy = `spawn:${nodeId}`;
    try {
      const node = nodes.find((n) => n.id === nodeId);
      if (node && !node.gate_installed) {
        // No gate: the node's own agent starts it (one model at a time, no extra key).
        await clusterApi.startModel(nodeId, f.model.trim(), Math.max(512, Math.round(f.ctx)));
        toast(`Started ${f.model.trim()} on ${node.name}.`, "ok", 4000);
        spawnForm = { ...spawnForm, [nodeId]: undefined };
        return;
      }
      const r = await fleetApi.spawn(nodeId, f.model.trim(), Math.max(512, Math.round(f.ctx)), Math.max(60, Math.round(f.lease)));
      toast(`Worker ${r.worker} started on port ${r.port}.`, "ok", 4000);
      spawnForm = { ...spawnForm, [nodeId]: undefined };
    } catch (e) {
      toast(errorText(e), "error", 8000);
    } finally {
      busy = null;
      await poll();
    }
  }

  const hostFor = (nodeId: string): HostView | undefined => view?.hosts.find((h) => h.node_id === nodeId);
  const LEASES = [
    { s: 900, label: "15 min" },
    { s: 3600, label: "1 hour" },
    { s: 4 * 3600, label: "4 hours" },
    { s: 12 * 3600, label: "12 hours" },
  ];
</script>

<section class="fleet" bind:this={root} aria-label="Fleet">
  <div class="sec-head">
    <h5>Fleet</h5>
    <span class="faint small">Hosts, workers and load{visible ? " · live" : ""}</span>
    <span class="spacer"></span>
    <button class="ghost small" onclick={() => ((showPresets = !showPresets), showPresets && !presets.length && void loadPresets())} aria-expanded={showPresets}>One-click setups</button>
    <button class="ghost small" onclick={() => void poll()}>Refresh</button>
  </div>
  {#if unsupported}
    <p class="faint small">Fleet controls are not available in this build.</p>
  {:else if error}<div class="notice err small">{error}</div>{/if}

  {#if showPresets}
    <div class="presets">
      {#each presets as p (p.name)}
        <div class="preset">
          <div class="row">
            <strong>{p.name}</strong>
            <span class="spacer"></span>
            <button class="primary" onclick={() => void applyPreset(p)} disabled={!!busy}>Apply</button>
          </div>
          <p class="small">{p.what_you_get}</p>
          <ul class="small faint">
            {#each p.placement.assignments as a, i (i)}<li><span class="mono">{a.model}</span> on {view?.hosts.find((h) => h.node_id === a.host)?.name ?? a.host} · ctx {a.ctx} · {a.slots} slot{a.slots === 1 ? "" : "s"}{a.needs_file ? " · downloads the model first" : ""}</li>{/each}
          </ul>
          {#each p.placement.notes as n, i (i)}<p class="small faint">{n}</p>{/each}
        </div>
      {:else}
        <p class="faint small">No setup fits the online hosts and models right now.</p>
      {/each}
    </div>
  {/if}

  {#if view?.hints.length}
    <ul class="hints">
      {#each view.hints as h, i (i)}
        <li>
          <span class="small">{h.message}</span>
          <span class="spacer"></span>
          <button onclick={() => onHint(h)} disabled={!!busy}>{hintAction(h)}</button>
        </li>
      {/each}
    </ul>
  {/if}

  {#if view}
    {#if !view.hosts.length}<p class="faint small">No hosts in the fleet yet. Add a cluster node above.</p>{/if}
    <div class="hosts">
      {#each view.hosts as h (h.node_id)}
        {@const v = vramOf(h)}
        {@const st = hostState(h)}
        <article class="host" class:off={!h.online} aria-label="Host {h.name}">
          <div class="row">
            <strong>{h.name}</strong>
            <span class="badge st-{st}">{st}</span>
            {#if staleText(h, now)}<span class="faint small" title="Hosts that stop reporting for a minute take no new jobs until they report again">{staleText(h, now)}</span>{/if}
            {#if h.latency_ms != null && h.online}<span class="faint small">{h.latency_ms} ms</span>{/if}
            <span class="spacer"></span>
            <span class="small dim">{h.running_jobs} running · {h.free_slots} free slot{h.free_slots === 1 ? "" : "s"}</span>
          </div>
          {#if v.total}
            <div class="vram" title="{h.gpus.map((g) => g.name).join(', ')}">
              <div class="bar" role="meter" aria-label="GPU memory used" aria-valuenow={v.usedPct} aria-valuemin={0} aria-valuemax={100}><span class:hot={v.usedPct >= 90} style="width:{v.usedPct}%"></span></div>
              <span class="small mono">{mb(v.free)} free of {mb(v.total)}</span>
            </div>
          {:else}
            <p class="small faint">No GPU · {mb(h.ram_free_mb)} RAM free</p>
          {/if}

          {#if h.workers.length}
            <table>
              <thead><tr><th>Model</th><th>Slots</th><th>Queue</th><th>tok/s</th><th>Health</th><th>Lease</th><th></th></tr></thead>
              <tbody>
                {#each h.workers as w (w.id)}
                  <tr>
                    <td class="mono small" title="{w.id} · port {w.port} · ctx {w.ctx}">{w.model}</td>
                    <td class="small">{w.busy}/{w.slots}</td>
                    <td class="small">{w.queued}</td>
                    <td class="small">{w.tok_per_s != null ? w.tok_per_s.toFixed(1) : "–"}</td>
                    <td class="small h-{w.health.state}">{healthText(w.health)}</td>
                    <td class="small mono">{leaseLeft(w.lease_until_ms, now) || "–"}</td>
                    <td><button class="ghost small" onclick={() => void cmd({ cmd: "stop_worker", host: h.node_id, worker: w.id }, "Worker stopped.")} disabled={!!busy}>Stop</button></td>
                  </tr>
                {/each}
              </tbody>
            </table>
          {:else}
            <p class="small faint">No workers.</p>
          {/if}

          {#if h.pins.length}
            <div class="pins">
              {#each h.pins as p (p.model)}
                <span class="chip mono small">📌 {p.model} ({p.ctx})<button class="ghost x" onclick={() => void cmd({ cmd: "unpin", host: h.node_id, model: p.model })} aria-label="Unpin {p.model}">×</button></span>
              {/each}
            </div>
          {/if}

          <div class="controls">
            {#if h.paused}
              <button onclick={() => void cmd({ cmd: "resume", host: h.node_id })} disabled={!!busy}>Resume</button>
            {:else}
              <button onclick={() => void cmd({ cmd: "pause", host: h.node_id })} disabled={!!busy} title="Take no new work on this host">Pause</button>
            {/if}
            <button onclick={() => void cmd({ cmd: "drain", host: h.node_id }, "Draining: running work finishes, then workers stop.")} disabled={!!busy || h.draining} title="Finish running work, then stop workers">Drain</button>
            <label class="small">Priority <input type="number" value={h.priority} onchange={(e) => void cmd({ cmd: "set_priority", host: h.node_id, priority: Math.round(+e.currentTarget.value || 0) })} /></label>
            <label class="small">Max workers <input type="number" min="0" max="16" value={h.max_workers} onchange={(e) => void cmd({ cmd: "set_max_workers", host: h.node_id, max: Math.max(0, Math.round(+e.currentTarget.value || 0)) })} /></label>
            <button class="ghost" onclick={() => (pinForm = { ...pinForm, [h.node_id]: pinForm[h.node_id] ? undefined : { model: h.models_present[0]?.id ?? "", ctx: 8192 } })} aria-expanded={!!pinForm[h.node_id]}>Pin model…</button>
            {#if h.workers.length && view.hosts.length > 1}
              <button class="ghost" onclick={() => (moveForm = { ...moveForm, [h.node_id]: moveForm[h.node_id] ? undefined : { model: h.workers[0].model, to: view?.hosts.find((x) => x.node_id !== h.node_id)?.node_id ?? "" } })} aria-expanded={!!moveForm[h.node_id]}>Move model…</button>
            {/if}
          </div>
          {#if pinForm[h.node_id]}
            {@const f = pinForm[h.node_id]!}
            <form
              class="row form"
              onsubmit={(e) => {
                e.preventDefault();
                void cmd({ cmd: "pin_model", host: h.node_id, model: f.model, ctx: f.ctx }, "Pinned.").then(() => (pinForm = { ...pinForm, [h.node_id]: undefined }));
              }}
            >
              <span class="small">Keep loaded:</span>
              <select bind:value={f.model} aria-label="Model to pin">
                {#each h.models_present as m (m.id)}<option value={m.id}>{m.id} ({mb(m.size_mb)}{m.fits_gpu ? "" : m.fits_split ? ", split" : ", CPU"})</option>{/each}
              </select>
              <label class="small">ctx <input type="number" min="512" step="512" bind:value={f.ctx} /></label>
              <button type="submit" disabled={!f.model}>Pin</button>
            </form>
          {/if}
          {#if moveForm[h.node_id]}
            {@const f = moveForm[h.node_id]!}
            <form
              class="row form"
              onsubmit={(e) => {
                e.preventDefault();
                void cmd({ cmd: "move_model", from: h.node_id, to: f.to, model: f.model }, "Moving the model.").then(() => (moveForm = { ...moveForm, [h.node_id]: undefined }));
              }}
            >
              <span class="small">Move</span>
              <select bind:value={f.model} aria-label="Model">
                {#each [...new Set(h.workers.map((w) => w.model))] as m (m)}<option value={m}>{m}</option>{/each}
              </select>
              <span class="small">to</span>
              <select bind:value={f.to} aria-label="Target host">
                {#each view.hosts.filter((x) => x.node_id !== h.node_id) as x (x.node_id)}<option value={x.node_id}>{x.name}</option>{/each}
              </select>
              <button type="submit" disabled={!f.to}>Move</button>
            </form>
          {/if}
        </article>
      {/each}
    </div>

    {#if view.queue.length}
      <h6>Queue ({view.queue.length})</h6>
      <ul class="small queue">
        {#each view.queue.slice(0, 8) as q, i (q.job_id)}
          {@const starting = view.hosts.some((h) => h.workers.some((w) => w.model === q.model && w.health.state === "starting"))}
          <li class="row">
            <span class="faint">{i + 1}.</span>
            <span class="mono">{q.model}</span>
            <span class="dim">· waiting {Math.round(q.waiting_ms / 1000)} s{q.waiting_for ? ` for ${q.waiting_for}` : starting ? " for a worker that is starting" : " for a free slot"}</span>
            <span class="spacer"></span>
            <button class="ghost small" onclick={() => cancelJob(q.job_id)} disabled={busy === `cancel:${q.job_id}`} title="Stop waiting; the chat ends with an error">Cancel</button>
          </li>
        {/each}
        {#if view.queue.length > 8}<li class="faint">and {view.queue.length - 8} more</li>{/if}
      </ul>
    {/if}
  {:else if !error && !unsupported}
    <p class="faint small">Loading the fleet…</p>
  {/if}

  {#if nodes.length}
    <h6>Spawn gate</h6>
    <p class="small dim">The gate lets this app start a worker on a node for a limited time, through one restricted SSH key. Review the exact changes before installing it.</p>
    {#each nodes as n (n.id)}
      {@const host = hostFor(n.id)}
      {@const plan = gatePlans[n.id]}
      {@const sf = spawnForm[n.id]}
      {@const pol = policies[n.id]}
      <div class="gate">
        <div class="row">
          <strong>{n.name}</strong>
          <span class="small {n.gate_installed ? 'ok-t' : 'dim'}">{n.gate_installed ? "gate installed" : "no gate"}</span>
          <span class="spacer"></span>
          {#if n.gate_installed}
            <button class="ghost" onclick={() => void removeGate(n.id, n.name)} disabled={busy === `gate:${n.id}`}>Remove gate</button>
          {:else}
            <button class="ghost" onclick={() => void showGatePlan(n.id)} disabled={busy === `gate:${n.id}`}>Install gate…</button>
          {/if}
          <button onclick={() => (spawnForm = { ...spawnForm, [n.id]: sf ? undefined : { model: host?.models_present[0]?.id ?? "", ctx: 8192, lease: 3600 } })} aria-expanded={!!sf}>Start worker…</button>
        </div>
        {#if pol}
          <div class="policy" class:none={!pol.allowed_models.length}>
            {#if !pol.allowed_models.length}
              <p class="small warn-t">No model is allowed on this node yet, so nothing can be started here. Add the models this app may start under <b>Allow models</b>.</p>
            {:else}
              <p class="small dim">Allowed: <span class="mono">{pol.allowed_models.join(", ")}</span> · up to {pol.max_workers_per_host} worker(s), leases up to {Math.round(pol.max_lease_s / 60)} min{pol.require_user_approval ? " · asks before each start" : ""}</p>
            {/if}
            <button class="ghost small" aria-expanded={!!policyOpen[n.id]} onclick={() => (policyOpen = { ...policyOpen, [n.id]: !policyOpen[n.id] })}>Allow models…</button>
            {#if policyOpen[n.id]}
              <form
                class="policy-form"
                onsubmit={(e) => {
                  e.preventDefault();
                  void savePolicy(n.id);
                }}
              >
                <label class="small" for="allow-{n.id}">Models this app may start on {n.name} (one per line)</label>
                <textarea id="allow-{n.id}" rows="3" class="mono" bind:value={allowText[n.id]} placeholder={host?.models_present.map((m) => m.id).slice(0, 3).join("\n") || "model id"}></textarea>
                {#if host?.models_present.length}
                  <div class="row wrap small">
                    {#each host.models_present as m (m.id)}
                      <button type="button" class="ghost small" onclick={() => (allowText = { ...allowText, [n.id]: parseModelList(`${allowText[n.id] ?? ""}\n${m.id}`).join("\n") })}>+ {m.id}</button>
                    {/each}
                  </div>
                {/if}
                <div class="row wrap small">
                  <label>Workers per host <input type="number" min="1" max="16" bind:value={pol.max_workers_per_host} /></label>
                  <label>Total <input type="number" min="1" max="64" bind:value={pol.max_total} /></label>
                  <label>Max lease (s) <input type="number" min="60" step="60" bind:value={pol.max_lease_s} /></label>
                  <label><input type="checkbox" bind:checked={pol.require_user_approval} /> Ask before each start</label>
                </div>
                <div class="row end">
                  <button type="submit" class="primary" disabled={busy === `policy:${n.id}`}>Save</button>
                </div>
              </form>
            {/if}
          </div>
        {/if}
        {#if plan}
          <div class="plan">
            <p class="small">These commands run on <strong>{n.name}</strong> when you approve:</p>
            <pre class="mono">{planLines(plan).join("\n")}</pre>
            <div class="row end">
              <button class="ghost" onclick={() => (gatePlans = { ...gatePlans, [n.id]: null })}>Cancel</button>
              <button class="primary" onclick={() => void installGate(n.id)} disabled={busy === `gate:${n.id}`}>Approve and install</button>
            </div>
          </div>
        {/if}
        {#if sf}
          <form
            class="row form"
            onsubmit={(e) => {
              e.preventDefault();
              void spawn(n.id);
            }}
          >
            <label class="small">Model <input type="text" list="fleet-models-{n.id}" bind:value={sf.model} placeholder="model id" /></label>
            <datalist id="fleet-models-{n.id}">{#each host?.models_present ?? [] as m (m.id)}<option value={m.id}></option>{/each}</datalist>
            <label class="small">ctx <input type="number" min="512" step="512" bind:value={sf.ctx} /></label>
            <label class="small">Lease
              <select bind:value={sf.lease}>{#each LEASES as l (l.s)}<option value={l.s}>{l.label}</option>{/each}</select>
            </label>
            <button type="submit" class="primary" disabled={!sf.model.trim() || busy === `spawn:${n.id}`}>Start</button>
          </form>
          {#if !n.gate_installed}
            <p class="small dim">No spawn gate on {n.name}: Start runs the model through the node's agent, one model at a time, with no lease. Install the gate to run several workers with time limits.</p>
          {/if}
        {/if}
        {#if host?.workers.length}
          <ul class="small gate-workers">
            {#each host.workers as w (w.id)}
              <li>
                <span class="mono">{w.model}</span> · {healthText(w.health)}{#if w.lease_until_ms} · lease {leaseLeft(w.lease_until_ms, now)}{/if}
                <button class="ghost small" onclick={() => void run(`stop:${w.id}`, () => fleetApi.spawnStop(n.id, w.id), "Worker stopped.")} disabled={!!busy}>Stop</button>
              </li>
            {/each}
          </ul>
        {/if}
      </div>
    {/each}
  {/if}
</section>

<style>
  .policy {
    margin: 4px 0;
    padding: 4px 6px;
    border-left: 3px solid var(--border-strong);
  }
  .policy.none {
    border-left-color: var(--accent-2);
    background: var(--amber-dim);
  }
  .policy-form {
    display: flex;
    flex-direction: column;
    gap: 4px;
    margin-top: 4px;
  }
  .policy-form input[type="number"] {
    width: 70px;
  }
  .warn-t {
    color: var(--warn-fg);
  }
  .ok-t {
    color: var(--ok-fg, var(--ok));
  }
  .fleet {
    margin-top: 12px;
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .sec-head,
  .row {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
  }
  .row.end {
    justify-content: flex-end;
  }
  h5,
  h6 {
    margin: 0;
    font-size: 13px;
    font-weight: 600;
  }
  h6 {
    font-size: 12px;
    margin-top: 6px;
  }
  .spacer {
    flex: 1;
  }
  .small {
    font-size: 12px;
  }
  .presets {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(240px, 1fr));
    gap: 8px;
  }
  .preset,
  .host,
  .gate {
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--panel-2);
    padding: 8px 10px;
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .preset p,
  .preset ul {
    margin: 0;
  }
  .preset ul {
    padding-left: 16px;
  }
  .hints {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .hints li {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 4px 8px;
    border: 1px solid color-mix(in srgb, var(--accent-2) 45%, transparent);
    background: var(--amber-dim);
    color: var(--warn-fg);
    border-radius: var(--radius);
  }
  .hosts {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .host.off {
    opacity: 0.7;
  }
  .badge {
    font-size: 10px;
    font-weight: 600;
    padding: 0 6px;
    border-radius: 8px;
    border: 1px solid var(--border-strong);
    color: var(--fg-dim);
  }
  .st-online {
    color: var(--ok-fg, var(--green));
    border-color: color-mix(in srgb, var(--green) 50%, transparent);
  }
  .st-paused,
  .st-draining {
    color: var(--warn-fg);
    background: var(--amber-dim);
  }
  .st-offline {
    color: var(--fg-faint);
  }
  .vram {
    display: flex;
    align-items: center;
    gap: 8px;
  }
  .bar {
    flex: 1;
    height: 8px;
    border-radius: 4px;
    background: var(--bg);
    border: 1px solid var(--border);
    overflow: hidden;
  }
  .bar span {
    display: block;
    height: 100%;
    background: var(--accent);
  }
  .bar span.hot {
    background: var(--red);
  }
  table {
    width: 100%;
    border-collapse: collapse;
  }
  th {
    text-align: left;
    font-size: 11px;
    font-weight: 600;
    color: var(--fg-dim);
    border-bottom: 1px solid var(--border);
    padding: 2px 4px;
  }
  td {
    padding: 2px 4px;
    border-bottom: 1px solid var(--border);
  }
  .h-unhealthy {
    color: var(--err-fg, var(--red));
  }
  .h-ready {
    color: var(--ok-fg, var(--green));
  }
  .pins {
    display: flex;
    flex-wrap: wrap;
    gap: 4px;
  }
  .chip {
    display: inline-flex;
    align-items: center;
    gap: 2px;
    padding: 0 4px;
    border: 1px solid var(--border);
    border-radius: 8px;
    background: var(--bg);
  }
  .x {
    min-height: 0;
    padding: 0 3px;
  }
  .controls {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 6px;
  }
  .controls input,
  .form input[type="number"] {
    width: 70px;
  }
  .form {
    padding: 6px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--bg);
  }
  .plan {
    border: 1px solid var(--cyan);
    border-radius: var(--radius);
    padding: 6px 8px;
    background: var(--bg);
  }
  .plan p {
    margin: 0 0 4px;
  }
  .plan pre {
    margin: 0 0 6px;
    max-height: 200px;
    overflow: auto;
    font-size: 11px;
    white-space: pre-wrap;
    word-break: break-all;
  }
  .queue,
  .gate-workers {
    margin: 0;
    padding-left: 16px;
  }
  .queue {
    list-style: none;
    padding-left: 0;
  }
</style>
