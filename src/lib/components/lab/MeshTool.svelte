<script lang="ts">
  import { onMount } from "svelte";
  import { invoke } from "@tauri-apps/api/core";
  import { listen } from "@tauri-apps/api/event";
  import { errorText, toast } from "../../state.svelte";

  // LoRa mesh: Meshtastic nodes (topology by hops, positions, telemetry),
  // channel chat with delivery acks, traceroute; Reticulum status.
  interface Node { id: string; long_name: string; short_name: string; hw: string; snr: number | null; hops: number | null; last_heard: number | null; battery: number | null; voltage: number | null; lat: number | null; lon: number | null; alt: number | null }
  interface Msg { from: string; to: string; channel: number; text: string; snr?: number | null; hops?: number; mine?: boolean; id?: number | null; acked?: boolean | null; t: number }

  let port = $state("");
  let host = $state("");
  let connected = $state(false);
  let myId = $state<string | null>(null);
  let channels = $state<string[]>(["Primary"]);
  let channel = $state(0);
  let nodes = $state<Record<string, Node>>({});
  let msgs = $state<Msg[]>([]);
  let text = $state("");
  let to = $state("^all");
  let routes = $state<Record<string, string[]>>({});
  let rns = $state<string | null>(null);
  let topo: HTMLCanvasElement | undefined = $state();

  async function guard(f: () => Promise<unknown>): Promise<void> {
    try {
      await f();
    } catch (e) {
      toast(errorText(e), "error", 7000);
    }
  }

  onMount(() => {
    const us = [
      listen<Record<string, unknown>>("mesh://event", (e) => {
        const v = e.payload;
        switch (v.type) {
          case "ready":
            myId = (v.my_id as string) ?? null;
            if (Array.isArray(v.channels) && v.channels.length) channels = v.channels as string[];
            toast(`Connected to ${myId}`, "ok");
            break;
          case "node":
            nodes[String(v.id)] = v as unknown as Node;
            break;
          case "text":
            msgs.push({ from: String(v.from), to: String(v.to), channel: Number(v.channel ?? 0), text: String(v.text), snr: v.snr as number, hops: v.hops as number, t: Date.now() });
            break;
          case "position": {
            const n = nodes[String(v.from)];
            if (n) Object.assign(n, { lat: v.lat, lon: v.lon, alt: v.alt });
            break;
          }
          case "telemetry": {
            const n = nodes[String(v.from)];
            const d = v.device as { batteryLevel?: number; voltage?: number } | null;
            if (n && d) Object.assign(n, { battery: d.batteryLevel ?? n.battery, voltage: d.voltage ?? n.voltage });
            break;
          }
          case "sent":
            msgs.push({ from: myId ?? "me", to: String(v.to), channel: Number(v.channel ?? 0), text: String(v.text), mine: true, id: v.id as number, acked: null, t: Date.now() });
            break;
          case "ack": {
            const m = msgs.find((x) => x.mine && x.id === v.id);
            if (m) m.acked = !!v.ok;
            break;
          }
          case "traceroute":
            routes[String(v.to)] = v.route as string[];
            break;
          case "error":
            toast(String(v.message), "error", 8000);
            break;
        }
        drawTopo();
      }),
      listen<{ line: string }>("mesh://stderr", (e) => toast(`Meshtastic bridge: ${e.payload.line}`, "error", 8000)),
      listen("mesh://closed", () => (connected = false)),
    ];
    return () => {
      us.forEach((u) => u.then((f) => f()));
      void invoke("mesh_disconnect");
    };
  });

  const connect = () => guard(async () => ((await invoke("mesh_connect", { port: port.trim() || null, host: host.trim() || null })), (connected = true)));
  const send = (e: SubmitEvent) => {
    e.preventDefault();
    if (!text.trim()) return;
    void guard(async () => ((await invoke("mesh_send", { text, channel, to })), (text = "")));
  };
  const trace = (id: string) => guard(() => invoke("mesh_traceroute", { to: id }));
  const status = () => guard(async () => (rns = await invoke<string>("rns_status")));

  const list = $derived(Object.values(nodes).sort((a, b) => (a.hops ?? 9) - (b.hops ?? 9) || a.long_name.localeCompare(b.long_name)));
  const name = (id: string) => nodes[id]?.short_name || nodes[id]?.long_name || id;
  const ago = (t: number | null) => (t ? `${Math.max(0, Math.round((Date.now() / 1000 - t) / 60))} min` : "–");

  function drawTopo(): void {
    if (!topo) return;
    const w = topo.clientWidth, h = 240;
    topo.width = w;
    topo.height = h;
    const ctx = topo.getContext("2d")!;
    ctx.fillStyle = "#0a0a0c";
    ctx.fillRect(0, 0, w, h);
    const cx = w / 2, cy = h / 2;
    const others = list.filter((n) => n.id !== myId);
    const ring = (hops: number) => 40 + Math.min(hops, 4) * 25;
    ctx.strokeStyle = "#27272a";
    for (let k = 0; k <= 4; k++) {
      ctx.beginPath();
      ctx.arc(cx, cy, ring(k), 0, 2 * Math.PI);
      ctx.stroke();
    }
    const pos = new Map<string, [number, number]>();
    others.forEach((n, i) => {
      const a = (i / Math.max(1, others.length)) * 2 * Math.PI;
      const r = ring(n.hops ?? 4);
      pos.set(n.id, [cx + r * Math.cos(a), cy + r * Math.sin(a)]);
    });
    ctx.font = "10px Inter, sans-serif";
    for (const n of others) {
      const [x, y] = pos.get(n.id)!;
      if ((n.hops ?? 9) === 0) {
        ctx.strokeStyle = (n.snr ?? -20) > 0 ? "#22c55e" : (n.snr ?? -20) > -10 ? "#facc15" : "#ef4444";
        ctx.beginPath();
        ctx.moveTo(cx, cy);
        ctx.lineTo(x, y);
        ctx.stroke();
      }
      ctx.fillStyle = "#22d3ee";
      ctx.beginPath();
      ctx.arc(x, y, 5, 0, 2 * Math.PI);
      ctx.fill();
      ctx.fillStyle = "#e4e4e7";
      ctx.fillText(`${n.short_name || n.id}${n.hops != null ? ` (${n.hops})` : ""}`, x + 7, y + 3);
    }
    ctx.fillStyle = "#f59e0b";
    ctx.beginPath();
    ctx.arc(cx, cy, 7, 0, 2 * Math.PI);
    ctx.fill();
    ctx.fillStyle = "#e4e4e7";
    ctx.fillText(myId ? name(myId) : "this node", cx + 9, cy + 3);
    // Positions inset (equirectangular), bottom-right.
    const placed = list.filter((n) => n.lat != null && n.lon != null);
    if (placed.length >= 2) {
      const lats = placed.map((n) => n.lat!), lons = placed.map((n) => n.lon!);
      const [a0, a1, o0, o1] = [Math.min(...lats), Math.max(...lats), Math.min(...lons), Math.max(...lons)];
      const bw = 150, bh = 100, bx = w - bw - 6, by = h - bh - 6;
      ctx.strokeStyle = "#3f3f46";
      ctx.strokeRect(bx, by, bw, bh);
      for (const n of placed) {
        const x = bx + 8 + ((n.lon! - o0) / (o1 - o0 || 1)) * (bw - 16), y = by + bh - 8 - ((n.lat! - a0) / (a1 - a0 || 1)) * (bh - 16);
        ctx.fillStyle = n.id === myId ? "#f59e0b" : "#22d3ee";
        ctx.fillRect(x - 2, y - 2, 4, 4);
      }
      ctx.fillStyle = "#71717a";
      ctx.fillText("positions", bx + 4, by + 11);
    }
  }
</script>

<div class="mesh">
  {#if !connected}
    <div class="row">
      <input class="mid mono" placeholder="/dev/ttyUSB0 (USB)" bind:value={port} aria-label="Node port" />
      <span class="small faint">or</span>
      <input class="mid mono" placeholder="192.168.1.60 (Wi-Fi node)" bind:value={host} aria-label="Node host" />
      <button class="primary" onclick={connect} disabled={!port.trim() && !host.trim()}>Connect</button>
    </div>
    <p class="small faint">Needs Python 3 with <span class="mono">pip install meshtastic</span>; the app talks to the node through a small bridge script that uses that package as a separate program.</p>
  {:else}
    <div class="row small">
      <span class="dot"></span><b class="mono">{myId ?? "…"}</b>
      <span class="faint">{list.length} nodes</span>
      <button class="ghost" onclick={() => invoke("mesh_nodes")}>Refresh nodes</button>
      <button class="ghost" onclick={() => invoke("mesh_disconnect").then(() => (connected = false))}>Disconnect</button>
    </div>
    <canvas bind:this={topo} class="topo"></canvas>
    <table class="small nodes">
      <thead><tr><th>node</th><th>hw</th><th>hops</th><th>SNR</th><th>battery</th><th>position</th><th>heard</th><th></th></tr></thead>
      <tbody>
        {#each list as n (n.id)}
          <tr data-node={n.id}>
            <td><b>{n.short_name}</b> {n.long_name} <span class="faint mono">{n.id}</span></td>
            <td class="faint">{n.hw}</td>
            <td>{n.hops ?? "–"}</td>
            <td>{n.snr != null ? `${n.snr} dB` : "–"}</td>
            <td>{n.battery != null ? `${n.battery} %` : ""}{n.voltage != null ? ` ${n.voltage.toFixed(2)} V` : ""}</td>
            <td class="mono">{n.lat != null ? `${n.lat.toFixed(4)}, ${n.lon?.toFixed(4)}` : ""}</td>
            <td>{ago(n.last_heard)}</td>
            <td>{#if n.id !== myId}<button class="ghost tiny" onclick={() => trace(n.id)}>trace</button><button class="ghost tiny" onclick={() => (to = n.id)}>DM</button>{/if}</td>
          </tr>
          {#if routes[n.id]}<tr><td colspan="8" class="route small mono">{[myId ?? "me", ...routes[n.id], n.id].map((x) => name(x)).join(" → ")}</td></tr>{/if}
        {/each}
      </tbody>
    </table>

    <section class="card">
      <div class="row">
        {#each channels as c, i (i)}<button class="ghost" class:on={channel === i} onclick={() => (channel = i)}>#{c}</button>{/each}
        {#if to !== "^all"}<span class="small">DM to {name(to)} <button class="ghost tiny" onclick={() => (to = "^all")}>✕</button></span>{/if}
      </div>
      <div class="log small">
        {#each msgs.filter((m) => m.channel === channel || (to !== "^all" && (m.from === to || m.to === to))) as m, i (i)}
          <div class="msg" class:mine={m.mine} data-text={m.text}><span class="faint">{new Date(m.t).toLocaleTimeString()}</span> <b>{m.mine ? "me" : name(m.from)}</b>{m.to !== "^all" && m.to !== "4294967295" ? ` → ${name(m.to)}` : ""}: {m.text} {#if m.mine}<span class="ack">{m.acked == null ? "…" : m.acked ? "✓" : "✗"}</span>{:else if m.snr != null}<span class="faint">SNR {m.snr}{m.hops ? ` · ${m.hops} hop` : ""}</span>{/if}</div>
        {/each}
      </div>
      <form class="row" onsubmit={send}>
        <input class="grow" maxlength="228" placeholder="Message" bind:value={text} aria-label="Message" />
        <button type="submit" disabled={!text.trim()}>Send</button>
      </form>
    </section>
  {/if}

  <section class="card">
    <div class="row"><h4>Reticulum</h4><button class="ghost" onclick={status}>rnstatus</button></div>
    {#if rns}<pre class="mono small rns">{rns}</pre>{/if}
  </section>
</div>

<style>
  .row {
    display: flex;
    gap: 6px;
    align-items: center;
    flex-wrap: wrap;
    margin: 4px 0;
  }
  .mid {
    width: 190px;
  }
  .grow {
    flex: 1;
    min-width: 160px;
  }
  .small {
    font-size: 11px;
  }
  .dot {
    width: 8px;
    height: 8px;
    border-radius: 50%;
    background: var(--green);
  }
  .on {
    color: var(--amber);
  }
  .topo {
    width: 100%;
    height: 240px;
    border: 1px solid var(--border);
    display: block;
  }
  table {
    border-collapse: collapse;
    width: 100%;
    margin: 6px 0;
  }
  td,
  th {
    text-align: left;
    padding: 2px 6px;
    border-bottom: 1px solid var(--border);
  }
  .route {
    color: var(--cyan);
  }
  .card {
    border: 1px solid var(--border);
    border-radius: 6px;
    padding: 6px 10px;
    margin: 8px 0;
    background: var(--panel-2);
  }
  h4 {
    margin: 0;
    font-size: 12px;
  }
  .log {
    max-height: 220px;
    overflow: auto;
  }
  .msg.mine {
    color: var(--cyan);
  }
  .ack {
    color: var(--green);
  }
  .rns {
    max-height: 160px;
    overflow: auto;
    margin: 0;
  }
  button.tiny {
    min-height: 0;
    padding: 0 4px;
  }
</style>
