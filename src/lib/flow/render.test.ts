// Smoke test: every flow component renders (server-side, no DOM needed)
// with real data, and the inspector renders an editor for every node type.
import { describe, expect, it } from "vitest";
import { render } from "svelte/server";
import FlowCanvas from "../components/flow/FlowCanvas.svelte";
import FlowBlocks from "../components/flow/FlowBlocks.svelte";
import FlowInspector from "../components/flow/FlowInspector.svelte";
import FlowDebugger from "../components/flow/FlowDebugger.svelte";
import FlowCaps from "../components/flow/FlowCaps.svelte";
import FlowHistory from "../components/flow/FlowHistory.svelte";
import FlowList from "../components/flow/FlowList.svelte";
import FlowPalette from "../components/flow/FlowPalette.svelte";
import FlowColumn from "../components/flow/FlowColumn.svelte";
import { CATALOG, STARTERS } from "./catalog";
import { applyEvent, emptyRun } from "./debug";
import { addNode, newFlow } from "./graph";
import type { Flow, FlowView } from "./types";

const noop = () => undefined;
const nightly = (): Flow => STARTERS.find((s) => s.id === "nightly_sweep_cleanup")!.flow;

function liveRun() {
  let r = emptyRun();
  r = applyEvent(r, { kind: "started", run_id: "r1", flow_id: "f", trigger: "nightly", unattended: true });
  r = applyEvent(r, { kind: "node_started", node: "sweep", seq: 1 });
  r = applyEvent(r, { kind: "node_finished", node: "sweep", ms: 1400, outputs: ["out"], stats: { runs: 1, errors: 0, last_ms: 1400, total_ms: 1400, tokens: 2300, model_calls: 2, cost_usd: 0, last_error: null } });
  r = applyEvent(r, { kind: "edge", edge: "sweep.out->leftovers.in", sample: { at_ms: 1, value: { leftovers: ["a.c:1 x"] }, truncated: false } });
  r = applyEvent(r, { kind: "waiting", request: { id: "x", kind: "approval", flow_id: "f", flow_name: "F", run_id: "r1", node: "approve", title: "Pay for a cleanup of 1 leftover(s)?", detail: "a.c:1 x", choices: [], unattended: true, deadline_ms: null } });
  return r;
}

describe("flow components render", () => {
  it("canvas, blocks and palette", () => {
    const flow = nightly();
    const canvas = render(FlowCanvas, {
      props: { flow, run: liveRun(), selected: "sweep", selectedEdge: "sweep.out->leftovers.in", breakpoints: new Set(["cleanup"]), problems: [], onchange: noop, onselect: noop, onselectedge: noop, ondroptype: noop, ontogglebreakpoint: noop },
    });
    expect(canvas.body).toContain("Local sweep");
    expect(canvas.body).toContain("1.4 s · 2.3k tok");
    const blocks = render(FlowBlocks, { props: { flow, run: liveRun(), selected: null, onchange: noop, onselect: noop, onopennodes: noop } });
    expect(blocks.body).toContain("when");
    expect(blocks.body).toContain("Pay for cleanup?");
    for (const variant of ["nodes", "blocks"] as const) expect(render(FlowPalette, { props: { variant, onadd: noop } }).body).toContain("Sweep: find one, fix one");
  });

  it("a flow that does not fit in blocks says so", () => {
    let f = newFlow("join");
    f = addNode(f, "trigger.manual", { id: "go" }).flow;
    f = addNode(f, "data.compute", { id: "a", params: { expr: "1" } }).flow;
    f = addNode(f, "data.compute", { id: "b", params: { expr: "2" } }).flow;
    f = { ...f, edges: [{ from: "go.out", to: "a.in" }, { from: "go.out", to: "b.in" }] };
    expect(render(FlowBlocks, { props: { flow: f, run: emptyRun(), selected: null, onchange: noop, onselect: noop, onopennodes: noop } }).body).toContain("Open in node view");
  });

  it("the inspector has an editor for every node type", () => {
    for (const s of CATALOG.nodes.filter((x) => !x.hidden)) {
      let f = newFlow("all");
      const r = addNode(f, s.type, { id: "x" });
      f = r.flow;
      const html = render(FlowInspector, {
        props: { flow: f, nodeId: "x", tools: [{ name: "run_check", group: "code", safety: "state_changing" }], problems: [{ severity: "error", at: "x", message: "bad" }], breakpoints: new Set<string>(), canRun: true, onchange: noop, onselect: noop, ontogglebreakpoint: noop, onrunfrom: noop, onwebhooktoken: noop },
      }).body;
      expect(html, s.type).toContain(s.title);
      for (const p of s.params) expect(html, `${s.type}.${p.name}`).toContain(p.name.replace(/_/g, " "));
    }
    const none = render(FlowInspector, { props: { flow: nightly(), nodeId: null, tools: [], problems: [], breakpoints: new Set<string>(), onchange: noop, onselect: noop, ontogglebreakpoint: noop, onrunfrom: noop, onwebhooktoken: noop } }).body;
    expect(none).toContain("Keys");
  });

  it("debugger, history, access and the flow list", () => {
    const flow = nightly();
    const dbg = render(FlowDebugger, { props: { run: liveRun(), flow, selectedEdge: "sweep.out->leftovers.in", breakpoints: new Set(["cleanup"]), onanswer: noop, onselect: noop, onselectedge: noop, ontogglebreakpoint: noop } }).body;
    expect(dbg).toContain("Needs your approval");
    expect(dbg).toContain("Approve");
    const hist = render(FlowHistory, {
      props: { runs: [{ run_id: "r1", status: "done: 3 node runs", trigger: "nightly", unattended: true, started_at_ms: 0, finished_at_ms: 1500, usage: { model_calls: 2, tokens: 900, cost_usd: 0.12, tool_calls: 1 }, replay_of: null }], offline: false, viewing: "r1", onview: noop, onreplay: noop, onrerun: noop, onrefresh: noop },
    }).body;
    expect(hist).toContain("Replay");
    const view: FlowView = {
      path: "flows/n.flow.json",
      flow,
      effective: ["triggers", "ai.local"],
      requested: ["ai.paid"],
      changed_since_grant: true,
      report: { needs: [{ capability: "ai.paid", nodes: ["cleanup"], why: "paid cleanup" }], granted: ["triggers", "ai.local"], missing: [], extra: ["ai.local"], unattended_can: ["local models (ai.sweep)"], unattended_never: ["paid models (ai.cleanup): needs ai.paid"], summary: "This flow starts by itself on: schedule 0 2 * * * (local time)." },
      problems: [],
    };
    const caps = render(FlowCaps, { props: { view, flow, offline: false, ongrant: noop, onrevoke: noop, onlimits: noop } }).body;
    expect(caps).toContain("starts by itself");
    expect(caps).toContain("never granted on this machine");
    const list = render(FlowList, { props: { entries: [{ path: "flows/n.flow.json", id: "f", name: "Nightly", description: "", triggers: ["trigger.schedule"], nodes: 9, error: null }], current: "flows/n.flow.json", offline: false, oncreate: noop, onopen: noop, onimport: noop, onexport: noop, ondelete: noop } }).body;
    expect(list).toContain("Find one small thing and fix it");
  });
});

describe("the flow column", () => {
  it("renders before anything is loaded", () => {
    const html = render(FlowColumn, { props: { column: { id: 1, kind: "flow", path: "" }, index: 0 } }).body;
    expect(html).toContain("Flows");
    expect(html).toContain("Wire triggers, AI loops, tools and checkpoints together");
  });
});
