<script lang="ts">
  // Hard-coded security checks over the host's containers; CVE scans only
  // when trivy or grype is installed.
  import { sq } from "../../squirrel/api";
  import { squirrel } from "../../squirrel/store.svelte";
  import type { ChecksReport } from "../../squirrel/types";
  import { errorText, toast } from "../../state.svelte";

  let report = $state<ChecksReport | null>(null);
  let age = $state(180);
  let busy = $state(false);
  let sev = $state<"all" | "high" | "medium" | "low">("all");
  let scanImage = $state("");
  let scan = $state<{ image: string; counts: Record<string, number> } | null>(null);
  const host = $derived(squirrel.host);
  const view = $derived(report ? report.findings.filter((f) => sev === "all" || f.severity === sev) : []);

  async function run(): Promise<void> {
    busy = true;
    try {
      report = await sq.checks(host, age);
    } catch (e) {
      toast(errorText(e), "error");
    }
    busy = false;
  }

  $effect(() => {
    void host;
    report = null;
    void run();
  });

  async function cve(): Promise<void> {
    try {
      scan = await sq.cveScan(scanImage.trim());
    } catch (e) {
      toast(errorText(e), "error", 7000);
    }
  }
</script>

<div class="wrap">
  <div class="sq-toolbar">
    <label>Images older than <input type="number" min="1" bind:value={age} style="width:64px" /> days</label>
    <button onclick={run} disabled={busy}>{busy ? "Checking…" : "Run checks"}</button>
    <span class="spacer"></span>
    <select bind:value={sev} aria-label="Severity">
      <option value="all">All</option><option value="high">High</option><option value="medium">Medium</option><option value="low">Low</option>
    </select>
  </div>
  {#if report}
    <p class="small faint">{report.findings.length} findings · {report.scanner.hint}</p>
    {#if report.scanner.available.length}
      <form class="sq-toolbar" onsubmit={(e) => (e.preventDefault(), cve())}><input type="text" class="mono" placeholder="image to scan" bind:value={scanImage} style="flex:1" /><button disabled={!scanImage.trim()}>CVE scan</button></form>
      {#if scan}<p class="small">{scan.image}: {Object.entries(scan.counts).map(([k, v]) => `${v} ${k}`).join(", ") || "no vulnerabilities"}</p>{/if}
    {/if}
    <div class="scroll">
      <table class="sq-t">
        <thead><tr><th>Severity</th><th>Container</th><th>Check</th><th>Finding</th></tr></thead>
        <tbody>
          {#each view as f, i (i)}
            <tr title={f.fix}>
              <td><span class="sq-badge {f.severity === 'high' ? 'bad' : f.severity === 'medium' ? 'warn' : ''}">{f.severity}</span></td>
              <td class="mono small">{f.container}</td>
              <td class="mono small">{f.check}</td>
              <td class="small">{f.message}<div class="faint">Fix: {f.fix}</div></td>
            </tr>
          {:else}<tr><td colspan="4" class="ok small">No findings.</td></tr>{/each}
        </tbody>
      </table>
    </div>
  {/if}
</div>

<style>
  .wrap {
    display: flex;
    flex-direction: column;
    height: 100%;
    min-height: 0;
  }
  .scroll {
    flex: 1;
    overflow: auto;
  }
  .small {
    font-size: 11px;
  }
</style>
