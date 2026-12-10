import { beforeEach, describe, expect, it, vi } from "vitest";

const calls: { cmd: string; args: unknown }[] = [];
vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(async (cmd: string, args?: unknown) => {
    calls.push({ cmd, args });
    const a = args as { cmd: string };
    if (a?.cmd === "hosts_list") return [{ id: "local", name: "This computer", kind: "local", read_only: false, status: { state: "disconnected" } }];
    if (a?.cmd === "confirm_request") return { token: "t-1", expires_in_s: 120, summary: "Kill", requires_typing: true };
    return null;
  }),
}));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(async () => () => {}) }));

import { sq, SQ_EVENTS } from "./api";
import { bytes, duration, ago, pct } from "./format";
import { sortRows, filterRows, moveIndex } from "./table";
import { isSecretKey } from "./mask";
import { needsTyping, typedMatches } from "./confirm";
import { LogBuffer, highlight } from "./logs";
import { SeriesStore, sparkPoints } from "./series";
import { refreshFor, alertToast, stateTone, isVaultLocked } from "./events";

describe("squirrel api wrapper", () => {
  beforeEach(() => (calls.length = 0));
  it("sends every call through the single squirrel_call command", async () => {
    const hosts = await sq.hostsList();
    expect(hosts[0].id).toBe("local");
    await sq.containers("local", true);
    await sq.action("local", "web", "stop");
    const t = await sq.confirm("local", "container.kill", "web", "web");
    expect(t.token).toBe("t-1");
    await sq.remove("local", "web", { volumes: false, force: false, confirm: "t-1" });
    await sq.logs("local", "web", { tail: 100, timestamps: true });
    await sq.execOpen("local", "web", "/bin/sh", 80, 24, "t-2");
    await sq.execWrite(3, "ls\n");
    await sq.cleanupPlan("local", 7);
    expect(calls.every((c) => c.cmd === "squirrel_call")).toBe(true);
    expect(calls.map((c) => (c.args as { cmd: string }).cmd)).toEqual([
      "hosts_list",
      "containers_list",
      "container_action",
      "confirm_request",
      "container_remove",
      "container_logs",
      "exec_open",
      "exec_write",
      "cleanup_plan",
    ]);
    expect((calls[2].args as { args: unknown }).args).toEqual({ host: "local", id: "web", action: "stop" });
    expect((calls[4].args as { args: unknown }).args).toEqual({ host: "local", id: "web", volumes: false, force: false, confirm: "t-1" });
  });
  it("names the events", () => {
    expect(SQ_EVENTS.alert).toBe("squirrel://alert");
    expect(SQ_EVENTS.exec).toBe("squirrel://exec");
  });
});

describe("format", () => {
  it("bytes, durations, ages and percents", () => {
    expect(bytes(0)).toBe("0 B");
    expect(bytes(1536)).toBe("1.5 KB");
    expect(bytes(190_000_000)).toBe("181 MB");
    expect(bytes(null)).toBe("—");
    expect(duration(59)).toBe("59s");
    expect(duration(7260)).toBe("2h 1m");
    expect(duration(3 * 86400 + 3600)).toBe("3d 1h");
    expect(ago(1000, 1000 + 120)).toBe("2m ago");
    expect(pct(12.345)).toBe("12.3%");
  });
});

describe("table", () => {
  const rows = [
    { name: "web", state: "running", cpu: 5, image: "nginx:1.27" },
    { name: "db", state: "running", cpu: 50, image: "postgres:16" },
    { name: "old", state: "exited", cpu: 0, image: "busybox" },
  ];
  it("sorts by key in both directions, stable for ties", () => {
    expect(sortRows(rows, "cpu", "desc").map((r) => r.name)).toEqual(["db", "web", "old"]);
    expect(sortRows(rows, "name", "asc").map((r) => r.name)).toEqual(["db", "old", "web"]);
  });
  it("filters by free text and key:value tokens", () => {
    expect(filterRows(rows, "nginx", ["name", "image"]).map((r) => r.name)).toEqual(["web"]);
    expect(filterRows(rows, "state:running", ["name"]).map((r) => r.name)).toEqual(["web", "db"]);
    expect(filterRows(rows, "state:running d", ["name"]).map((r) => r.name)).toEqual(["db"]);
    expect(filterRows(rows, "", ["name"]).length).toBe(3);
  });
  it("moves a keyboard cursor within bounds", () => {
    expect(moveIndex(-1, 1, 3)).toBe(0);
    expect(moveIndex(2, 1, 3)).toBe(2);
    expect(moveIndex(0, -1, 3)).toBe(0);
    expect(moveIndex(0, 1, 0)).toBe(-1);
  });
});

describe("secrets and confirmations", () => {
  it("masks the same keys as the backend", () => {
    for (const k of ["API_KEY", "GITHUB_TOKEN", "DB_PASSWORD", "client_secret", "PASSPHRASE"]) expect(isSecretKey(k)).toBe(true);
    for (const k of ["PATH", "MODE", "PORT", "HOME"]) expect(isSecretKey(k)).toBe(false);
  });
  it("requires the exact name for remove, kill and down", () => {
    expect(needsTyping("container.remove")).toBe(true);
    expect(needsTyping("stack.down")).toBe(true);
    expect(needsTyping("container.exec")).toBe(false);
    expect(typedMatches("web", "web")).toBe(true);
    expect(typedMatches(" web", "web")).toBe(false);
    expect(typedMatches("WEB", "web")).toBe(false);
  });
});

describe("logs", () => {
  it("keeps a bounded buffer, searches and exports text", () => {
    const b = new LogBuffer(3);
    b.push([{ stream: "stdout", ts: "t1", text: "a" }, { stream: "stderr", ts: "t2", text: "error b" }]);
    b.push([{ stream: "stdout", ts: "t3", text: "c" }, { stream: "stdout", ts: "t4", text: "Error d" }]);
    expect(b.lines.map((l) => l.text)).toEqual(["error b", "c", "Error d"]);
    expect(b.search("error").map((l) => l.text)).toEqual(["error b", "Error d"]);
    expect(b.toText(true)).toBe("t2 error b\nt3 c\nt4 Error d\n");
    expect(b.toText(false)).toBe("error b\nc\nError d\n");
  });
  it("splits text into highlighted segments", () => {
    expect(highlight("GET /x 404 not found 404", "404")).toEqual([
      { text: "GET /x ", hit: false },
      { text: "404", hit: true },
      { text: " not found ", hit: false },
      { text: "404", hit: true },
    ]);
    expect(highlight("abc", "")).toEqual([{ text: "abc", hit: false }]);
  });
});

describe("series", () => {
  it("keeps per-container history and draws sparklines", () => {
    const s = new SeriesStore(3);
    for (let i = 0; i < 5; i++) s.push([{ id: "a", cpu_percent: i * 10, mem_used: i, mem_limit: 10 }]);
    expect(s.cpu("a")).toEqual([20, 30, 40]);
    expect(s.mem("a")).toEqual([2, 3, 4]);
    expect(s.cpu("missing")).toEqual([]);
    expect(sparkPoints([0, 50, 100], 40, 10)).toBe("0,10 20,5 40,0");
    expect(sparkPoints([], 40, 10)).toBe("");
    expect(sparkPoints([5], 40, 10)).toBe("0,5 40,5");
  });
});

describe("events and alerts", () => {
  it("decides which tabs to refresh for an engine event", () => {
    expect(refreshFor({ type: "container", action: "start" })).toEqual(["containers", "stacks"]);
    expect(refreshFor({ type: "image", action: "pull" })).toEqual(["images"]);
    expect(refreshFor({ type: "volume", action: "create" })).toEqual(["volumes"]);
    expect(refreshFor({ type: "network", action: "connect" })).toEqual(["networks"]);
    expect(refreshFor({ type: "container", action: "exec_start: sh" })).toEqual([]);
  });
  it("turns alerts into toasts and states into tones", () => {
    expect(alertToast({ host: "local", container: "web", kind: "oom", severity: "critical", message: "web was killed: out of memory" })).toEqual({ text: "Squirrel · local: web was killed: out of memory", kind: "error" });
    expect(alertToast({ host: "local", container: "web", kind: "exit", severity: "info", message: "web exited with code 0" }).kind).toBe("info");
    expect(stateTone("running", "unhealthy")).toBe("bad");
    expect(stateTone("running", "healthy")).toBe("ok");
    expect(stateTone("exited", null)).toBe("dim");
    expect(stateTone("paused", null)).toBe("warn");
    expect(stateTone("restarting", null)).toBe("warn");
  });
});

describe("isVaultLocked", () => {
  it("spots the locked-vault connect error and nothing else", () => {
    expect(isVaultLocked("cannot connect: the key vault is locked")).toBe(true);
    expect(isVaultLocked("cannot connect: connection refused")).toBe(false);
    expect(isVaultLocked(undefined)).toBe(false);
  });
});
