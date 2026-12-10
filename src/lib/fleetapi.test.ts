import { beforeEach, describe, expect, it, vi } from "vitest";

const calls: { cmd: string; args: unknown }[] = [];
vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(async (cmd: string, args?: unknown) => {
    calls.push({ cmd, args });
    if (cmd === "cluster_spawn") return { worker: "w1", port: 18080, expires_ms: 1 };
    return null;
  }),
}));

import { fleetApi, healthText, hintAction, hintCmd, hostState, leaseLeft, mb, planLines, staleText, vramOf, type HostView } from "./fleetapi";

const host = (o: Partial<HostView> = {}): HostView => ({
  node_id: "n1",
  name: "rx580",
  online: true,
  gpus: [
    { name: "a", vram_total_mb: 8192, vram_free_mb: 2048 },
    { name: "b", vram_total_mb: 8192, vram_free_mb: 6144 },
  ],
  ram_free_mb: 4000,
  workers: [],
  models_present: [],
  latency_ms: 3,
  paused: false,
  max_workers: 2,
  priority: 0,
  tags: [],
  draining: false,
  running_jobs: 0,
  free_slots: 1,
  pins: [],
  retry_at_ms: {},
  ...o,
});

describe("fleet api wrapper", () => {
  beforeEach(() => (calls.length = 0));

  it("names the commands and passes the documented arguments", async () => {
    await fleetApi.view();
    await fleetApi.cmd({ cmd: "pause", host: "n1" });
    await fleetApi.presets();
    await fleetApi.applyPreset("Two workers, one per host");
    await fleetApi.gatePlan("n1");
    await fleetApi.gateInstall("n1");
    await fleetApi.gateRemove("n1");
    expect((await fleetApi.spawn("n1", "qwen3-4b", 8192, 3600)).worker).toBe("w1");
    await fleetApi.spawnStop("n1", "w1");
    expect(calls.map((c) => c.cmd)).toEqual(["fleet_view", "fleet_cmd", "fleet_presets", "fleet_apply_preset", "cluster_gate_plan", "cluster_gate_install", "cluster_gate_remove", "cluster_spawn", "cluster_spawn_stop"]);
    const a = calls.map((c) => c.args);
    expect(a[0]).toBeUndefined();
    expect(a[1]).toEqual({ cmd: { cmd: "pause", host: "n1" } });
    expect(a[3]).toEqual({ name: "Two workers, one per host" });
    expect(a[4]).toEqual({ node_id: "n1", nodeId: "n1" });
    expect(a[7]).toEqual({ node_id: "n1", nodeId: "n1", model: "qwen3-4b", ctx: 8192, lease_s: 3600, leaseS: 3600 });
    expect(a[8]).toEqual({ node_id: "n1", nodeId: "n1", worker: "w1" });
  });
});

describe("fleet helpers", () => {
  it("sums VRAM over GPUs", () => {
    expect(vramOf(host())).toEqual({ free: 8192, total: 16384, usedPct: 50 });
    expect(vramOf(host({ gpus: [] }))).toEqual({ free: 0, total: 0, usedPct: 0 });
    expect(mb(512)).toBe("512 MB");
    expect(mb(8192)).toBe("8.0 GB");
  });

  it("counts a lease down", () => {
    expect(leaseLeft(null, 0)).toBe("");
    expect(leaseLeft(1000, 2000)).toBe("expired");
    expect(leaseLeft(125_000, 0)).toBe("2m 05s");
    expect(leaseLeft(3_900_000, 0)).toBe("1h 05m");
  });

  it("maps hints to actions", () => {
    expect(hintCmd({ kind: "resume", host: "n1", message: "" })).toEqual({ cmd: "resume", host: "n1" });
    expect(hintCmd({ kind: "restart", host: "n1", worker: "w", message: "" })).toEqual({ cmd: "stop_worker", host: "n1", worker: "w" });
    expect(hintCmd({ kind: "spawn", host: "n1", model: "m", message: "" })).toBeNull();
    expect(hintAction({ kind: "spawn", host: "n1", model: "m", message: "" })).toBe("Start worker…");
  });

  it("describes hosts and workers", () => {
    expect(hostState(host())).toBe("online");
    expect(hostState(host({ paused: true }))).toBe("paused");
    expect(hostState(host({ draining: true, paused: true }))).toBe("draining");
    expect(hostState(host({ online: false }))).toBe("offline");
    expect(healthText({ state: "unhealthy", reason: "OOM" })).toBe("unhealthy: OOM");
  });

  it("lists gate plan lines in execution order", () => {
    expect(
      planLines({
        uploads: [{ source: "mn-gate", dest: "~/.mn/gate", mode: 0o755 }],
        commands: ["systemctl --user daemon-reload"],
        edits: [
          { phase: "before_commands", path: "~/.ssh/authorized_keys", mode: 0o600 },
          { phase: "after_commands", path: "~/.mn/gate.json", mode: 0o600 },
        ],
      }),
    ).toEqual(["# upload mn-gate -> ~/.mn/gate (mode 0755)", "# edit ~/.ssh/authorized_keys", "systemctl --user daemon-reload", "# edit ~/.mn/gate.json"]);
    expect(planLines(null)).toEqual([]);
  });
});

import { parseModelList } from "./fleetapi";

describe("spawn policy", () => {
  it("parses the allow list one per line or comma separated, without duplicates", () => {
    expect(parseModelList("qwen3.5-9b\n qwen3.5-27b , qwen3.5-9b\n\n")).toEqual(["qwen3.5-9b", "qwen3.5-27b"]);
    expect(parseModelList("")).toEqual([]);
  });
});

describe("fleet queue and staleness", () => {
  beforeEach(() => (calls.length = 0));

  it("cancels a queued job by id", async () => {
    await fleetApi.cancel("chat-1-2");
    expect(calls).toEqual([{ cmd: "fleet_cancel", args: { job_id: "chat-1-2", jobId: "chat-1-2" } }]);
  });

  it("says how long ago an offline host last reported", () => {
    expect(staleText(host(), 100_000)).toBe("");
    expect(staleText(host({ online: false, last_seen_ms: 0 }), 100_000)).toBe("");
    expect(staleText(host({ online: false, last_seen_ms: 10_000 }), 100_000)).toBe("no status for 1 min");
    expect(staleText(host({ online: false, last_seen_ms: 70_000 }), 100_000)).toBe("no status for 30 s");
  });
});
