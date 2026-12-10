<script lang="ts">
  // System: engine info, disk usage, safe cleanup (preview, pick, remove
  // only those items), watch rules (alerts) and the host's audit log.
  import { sq } from "../../squirrel/api";
  import { squirrel } from "../../squirrel/store.svelte";
  import { bytes } from "../../squirrel/format";
  import type { AuditEntry, CleanupPlan, DiskUsage, SystemInfo, WatchRule } from "../../squirrel/types";
  import { errorText, toast } from "../../state.svelte";

  let { names }: { names: string[] } = $props();

  let info = $state<SystemInfo | null>(null);
  let df = $state<DiskUsage | null>(null);
  let days = $state(7);
  let plan = $state<CleanupPlan | null>(null);
  let picked = $state<Record<string, boolean>>({});
  let rules = $state<WatchRule[]>([]);
  let audit = $state<AuditEntry[]>([]);
  let wTarget = $state("");
  let wRestart = $state(false);
  const host = $derived(squirrel.host);

  async function load(): Promise<void> {
    try {
      [info, rules, audit] = await Promise.all([sq.systemInfo(host), sq.watchList(), sq.audit(host, 200)]);
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  $effect(() => {
    void host;
    plan = null;
    df = null;
    void load();
  });

  async function loadDf(): Promise<void> {
    try {
      df = await sq.systemDf(host);
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  async function preview(): Promise<void> {
    try {
      plan = await sq.cleanupPlan(host, days);
      picked = Object.fromEntries(plan.items.map((i) => [i.id, i.kind !== "build_cache"]));
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  const chosen = $derived(plan ? plan.items.filter((i) => picked[i.id]) : []);

  async function execute(): Promise<void> {
    if (!plan || !chosen.length) return;
    const c = await squirrel.confirm({ host, action: "cleanup.execute", target: plan.plan_id, title: `Remove ${chosen.length} item(s)?`, detail: `Only these listed items are removed, one by one, after re-checking that each still qualifies: ${chosen.map((i) => i.name).slice(0, 8).join(", ")}${chosen.length > 8 ? "…" : ""}` });
    if (!c) return;
    try {
      const r = await sq.cleanupExecute(host, plan.plan_id, chosen.map((i) => i.id), c.token);
      toast(`Removed ${r.removed.length}; skipped ${r.skipped.length}; failed ${r.failed.length}`, r.failed.length ? "error" : "ok", 7000);
      plan = null;
      await load();
    } catch (e) {
      toast(errorText(e), "error", 7000);
    }
  }

  async function addRule(): Promise<void> {
    if (!wTarget.trim()) return;
    try {
      rules = await sq.watchSet({ host, target: wTarget.trim(), restart_once_if_unhealthy: wRestart });
      wTarget = "";
      wRestart = false;
    } catch (e) {
      toast(errorText(e), "error");
    }
  }

  async function delRule(id: string): Promise<void> {
    rules = await sq.watchRemove(id);
  }

  const KIND_LABEL: Record<string, string> = { image: "Dangling images", container: `Stopped containers`, network: "Unused networks", build_cache: "Build cache (idle)" };
</script>

<div class="sys">
  {#if info}
    <section>
      <h4>Engine</h4>
      <div class="grid small">
        <span class="faint">Name</span><span>{info.name}</span>
        <span class="faint">Engine</span><span>{info.engine} {info.server_version} · API {info.api_version}</span>
        <span class="faint">Transport</span><span class="mono">{info.endpoint}</span>
        <span class="faint">OS</span><span>{info.os} · {info.kernel} · {info.arch}</span>
        <span class="faint">CPU / RAM</span><span>{info.cpus} · {bytes(info.mem_total)}</span>
        <span class="faint">Containers</span><span>{info.containers} ({info.containers_running} running, {info.containers_stopped} stopped)</span>
        <span class="faint">Storage</span><span>{info.storage_driver} · cgroup v{info.cgroup_version} · {info.root_dir}</span>
      </div>
      {#each info.warnings ?? [] as w (w)}<p class="small amber">{w}</p>{/each}
    </section>
  {/if}
  <section>
    <h4>Disk usage <button class="ghost" onclick={loadDf}>{df ? "Refresh" : "Compute"}</button></h4>
    {#if df}
      <div class="grid small">
        <span class="faint">Images</span><span>{bytes(df.images_bytes)} ({df.images})</span>
        <span class="faint">Containers</span><span>{bytes(df.containers_bytes)} ({df.containers})</span>
        <span class="faint">Volumes</span><span>{bytes(df.volumes_bytes)} ({df.volumes})</span>
        <span class="faint">Build cache</span><span>{bytes(df.build_cache_bytes)} ({df.build_cache})</span>
      </div>
    {/if}
  </section>
  <section>
    <h4>Safe cleanup</h4>
    <div class="sq-toolbar">
      <label>Older than <input type="number" min="0" max="3650" bind:value={days} style="width:64px" /> days</label>
      <button onclick={preview}>Preview</button>
      {#if plan}<span class="spacer"></span><button class="warn" disabled={squirrel.readOnly || !chosen.length} onclick={execute}>Remove {chosen.length} selected…</button>{/if}
    </div>
    <p class="faint small">Nothing is pruned in bulk: the preview lists each item; only the ones you tick are removed, by id, after a re-check.</p>
    {#if plan}
      {#each Object.keys(KIND_LABEL) as kind (kind)}
        {@const items = plan.items.filter((i) => i.kind === kind)}
        {#if items.length}
          <details open={items.length < 15}>
            <summary class="small">{KIND_LABEL[kind]} — {items.length}{kind === "image" || kind === "build_cache" ? `, ${bytes(items.reduce((a, i) => a + (i.size ?? 0), 0))}` : ""}</summary>
            {#each items as i (i.id)}
              <label class="item small"><input type="checkbox" bind:checked={picked[i.id]} /> <span class="mono">{i.name}</span> <span class="faint">{i.reason}{i.size ? ` · ${bytes(i.size)}` : ""}</span></label>
            {/each}
          </details>
        {/if}
      {/each}
      {#if !plan.items.length}<p class="ok small">Nothing to clean up.</p>{/if}
    {/if}
  </section>
  <section>
    <h4>Alerts (watch rules)</h4>
    <form class="sq-toolbar" onsubmit={(e) => (e.preventDefault(), addRule())}>
      <input type="text" list="sq-names" placeholder="container name or stack:project" bind:value={wTarget} style="flex:1" aria-label="Watch target" />
      <datalist id="sq-names">{#each names as n (n)}<option value={n}></option>{/each}</datalist>
      <label class="small" title="Off by default. Restarts once; again only after it was healthy."><input type="checkbox" bind:checked={wRestart} /> restart once if unhealthy</label>
      <button disabled={!wTarget.trim()}>Watch</button>
    </form>
    <p class="faint small">Notifies on exit, unhealthy, restart loops and OOM kills. Nothing restarts unless you tick the rule.</p>
    {#each rules.filter((r) => r.host === host) as r (r.id)}
      <div class="item small"><span class="mono">{r.target}</span>{#if r.restart_once_if_unhealthy}<span class="sq-badge warn">restart once if unhealthy</span>{/if}<span class="spacer"></span><button class="ghost" onclick={() => delRule(r.id)} aria-label="Stop watching {r.target}">✕</button></div>
    {/each}
  </section>
  <section>
    <h4>Audit log <button class="ghost" onclick={load}>Refresh</button></h4>
    <div class="audit">
      {#each audit as a, i (i)}
        <div class="small"><span class="faint">{new Date(a.ts * 1000).toLocaleString()}</span> <span class="mono">{a.action}</span> {a.target} <span class:ok={a.result === "ok"} class:bad={a.result === "failed"} class:amber={a.result === "refused"}>{a.result}</span>{#if a.detail} <span class="faint">{a.detail}</span>{/if}</div>
      {:else}<p class="faint small">No actions yet.</p>{/each}
    </div>
  </section>
</div>

<style>
  .sys {
    display: flex;
    flex-direction: column;
    gap: 12px;
    overflow: auto;
    height: 100%;
  }
  h4 {
    margin: 0 0 4px;
    font-size: 12px;
    font-family: var(--head-font);
    display: flex;
    align-items: center;
    gap: 8px;
  }
  .grid {
    display: grid;
    grid-template-columns: 110px 1fr;
    gap: 2px 8px;
  }
  .item {
    display: flex;
    gap: 6px;
    align-items: center;
    padding: 1px 0;
  }
  .audit {
    max-height: 240px;
    overflow: auto;
  }
  .small {
    font-size: 11px;
  }
  .spacer {
    flex: 1;
  }
</style>
