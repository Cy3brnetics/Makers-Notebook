<script lang="ts">
  import { onMount } from "svelte";
  import { invoke } from "@tauri-apps/api/core";
  import { listen } from "@tauri-apps/api/event";
  import { app, errorText, toast } from "../../state.svelte";

  // Simulator: run the firmware in Wokwi (cloud, needs a token) or Renode
  // (local). The simulated UART appears here and in the serial monitor/plotter.
  interface Info { wokwi: { installed: boolean; token: boolean; boards: { id: string; name: string }[] }; renode: { installed: boolean; platforms: { id: string; name: string; uart: string }[] } }
  let info = $state<Info | null>(null);
  let engine = $state<"wokwi" | "renode">("wokwi");
  let board = $state("wokwi-arduino-uno");
  let firmware = $state("");
  let elf = $state("");
  let timeout = $state(30);
  let expect = $state("");
  let token = $state("");
  let running = $state(false);
  let lines = $state<string[]>([]);
  let log = $state<string[]>([]);
  let result = $state<{ code: number | null; seconds: number } | null>(null);

  onMount(() => {
    void invoke<Info>("sim_info").then((i) => (info = i));
    void invoke<boolean>("sim_running").then((r) => (running = r));
    // Prefill from the last build when its output is inside the project.
    const b = app.build?.result?.build_path, root = app.project?.root;
    if (b && root && b.startsWith(`${root}/`)) {
      const rel = b.slice(root.length + 1);
      firmware = `${rel}/firmware.hex`;
      elf = `${rel}/firmware.elf`;
    }
    const u1 = listen<{ text: string }>("sim://line", (e) => (lines = [...lines.slice(-1999), e.payload.text]));
    const u2 = listen<{ text: string }>("sim://log", (e) => (log = [...log.slice(-199), e.payload.text]));
    const u3 = listen<{ code: number | null; seconds: number }>("sim://exit", (e) => {
      running = false;
      result = e.payload;
    });
    return () => [u1, u2, u3].forEach((u) => void u.then((f) => f()));
  });

  $effect(() => {
    if (engine === "renode" && info && !info.renode.platforms.some((p) => p.id === board)) board = info.renode.platforms[0].id;
    if (engine === "wokwi" && info && !info.wokwi.boards.some((p) => p.id === board)) board = info.wokwi.boards[0].id;
  });

  async function start(): Promise<void> {
    try {
      if (engine === "wokwi" && token.trim()) {
        await invoke("sim_set_token", { token: token.trim() });
        token = "";
        info = await invoke<Info>("sim_info");
      }
      lines = [];
      log = [];
      result = null;
      await invoke("sim_start", { engine, board, firmware: firmware.trim(), elf: elf.trim() || null, timeoutS: timeout, expect: expect.trim() || null });
      running = true;
    } catch (e) {
      toast(errorText(e), "error", 9000);
    }
  }

  async function stop(): Promise<void> {
    await invoke("sim_stop");
    running = false;
  }
</script>

<div class="sim">
  <div class="row">
    <select bind:value={engine} aria-label="Simulator"><option value="wokwi">Wokwi (cloud){info && !info.wokwi.installed ? " — not installed" : ""}</option><option value="renode">Renode (local){info && !info.renode.installed ? " — not installed" : ""}</option></select>
    <select bind:value={board} aria-label="Simulated board">
      {#if engine === "wokwi"}{#each info?.wokwi.boards ?? [] as b (b.id)}<option value={b.id}>{b.name}</option>{/each}
      {:else}{#each info?.renode.platforms ?? [] as p (p.id)}<option value={p.id}>{p.name} ({p.uart})</option>{/each}{/if}
    </select>
  </div>
  <label class="field"><span>{engine === "wokwi" ? "Firmware (.hex/.bin/.uf2)" : "Firmware"}</span><input class="mono" bind:value={firmware} placeholder="build/firmware.hex" aria-label="Firmware file" /></label>
  <label class="field"><span>ELF (symbols)</span><input class="mono" bind:value={elf} placeholder="build/firmware.elf" aria-label="ELF file" /></label>
  {#if engine === "wokwi"}
    <label class="field"><span>Stop after</span><input type="number" min="1" max="3600" bind:value={timeout} aria-label="Timeout seconds" /> s</label>
    <label class="field"><span>Pass when output contains</span><input bind:value={expect} placeholder="ready" aria-label="Expected text" /></label>
    {#if info && !info.wokwi.token}<label class="field"><span>Wokwi API token</span><input type="password" bind:value={token} placeholder="kept in the OS keychain" aria-label="Wokwi token" /></label>{/if}
    <p class="hint">Wokwi runs in the cloud: the firmware is uploaded to wokwi.com. The project's <span class="mono">sim/wokwi/diagram.json</span> describes the circuit; edit it on wokwi.com to add parts.</p>
  {:else}
    <p class="hint">Renode runs on this computer. The board's UART is streamed to the serial monitor.</p>
  {/if}
  <div class="row">
    {#if running}<button onclick={stop}>Stop</button><span class="ok small">simulating…</span>
    {:else}<button class="primary" onclick={start} disabled={!firmware.trim()}>Run simulation</button>{/if}
    {#if result}<span class="small" data-sim-result={result.code}>{result.code === 0 ? (expect ? "✓ expected output seen" : "finished") : `exited with code ${result.code}${expect ? " (expected text not seen?)" : ""}`} after {result.seconds.toFixed(1)} s</span>{/if}
  </div>
  <pre class="out mono" data-sim-output>{lines.join("\n")}</pre>
  {#if log.length}<details><summary class="small">Simulator log ({log.length})</summary><pre class="log mono">{log.join("\n")}</pre></details>{/if}
</div>

<style>
  .row {
    display: flex;
    gap: 6px;
    align-items: center;
    flex-wrap: wrap;
    margin: 6px 0;
  }
  .small {
    font-size: 11px;
  }
  .out {
    min-height: 120px;
    max-height: 360px;
    overflow: auto;
    background: var(--panel-2);
    padding: 6px;
    font-size: 11px;
  }
  .log {
    max-height: 160px;
    overflow: auto;
    font-size: 10px;
  }
  .ok {
    color: var(--green);
  }
</style>
