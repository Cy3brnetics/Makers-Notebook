<script lang="ts">
  import { app, closeColumn, type Column } from "../state.svelte";
  import { LAB_TOOLS, type LabTool } from "../labtools";
  import CalcTool from "./lab/CalcTool.svelte";
  import PinoutTool from "./lab/PinoutTool.svelte";
  import InstrumentsTool from "./lab/InstrumentsTool.svelte";
  import LogicTool from "./lab/LogicTool.svelte";
  import ObdTool from "./lab/ObdTool.svelte";
  import BusTool from "./lab/BusTool.svelte";
  import RfTool from "./lab/RfTool.svelte";
  import HamTool from "./lab/HamTool.svelte";
  import SignalTool from "./lab/SignalTool.svelte";
  import CncTool from "./lab/CncTool.svelte";
  import TinyMlTool from "./lab/TinyMlTool.svelte";
  import ThermalTool from "./lab/ThermalTool.svelte";
  import MicroscopeTool from "./lab/MicroscopeTool.svelte";
  import ProbeTool from "./lab/ProbeTool.svelte";
  import SdrTool from "./lab/SdrTool.svelte";
  import MeshTool from "./lab/MeshTool.svelte";
  import RadioTool from "./lab/RadioTool.svelte";
  import SimTool from "./lab/SimTool.svelte";

  // Lab tools (Phase 10): calculators and bench instruments in one column, one
  // tool at a time. The chosen tool is saved with the workspace.
  let { column, index }: { column: Extract<Column, { kind: "lab" }>; index: number } = $props();
  const tool = $derived<LabTool>(LAB_TOOLS.find((t) => t.id === column.mode)?.id ?? "calc");
  const pick = (id: LabTool) => (column.mode = id);
</script>

<section class="col" class:focused={app.columns[app.focused]?.id === column.id} style="--col-w: 760px" onfocusin={() => (app.focused = index)}>
  <header>
    <span class="name">Lab tools</span>
    <select class="tool" value={tool} onchange={(e) => pick(e.currentTarget.value as LabTool)} aria-label="Tool">
      {#each LAB_TOOLS as t (t.id)}<option value={t.id}>{t.label}</option>{/each}
    </select>
    <span class="spacer"></span>
    <button class="ghost col-close" onclick={() => closeColumn(index)} aria-label="Close" title="Close (Ctrl+K W)">✕</button>
  </header>
  <div class="col-body lab" data-tool={tool}>
    {#if tool === "calc"}
      <CalcTool />
    {:else if tool === "pinout"}
      <PinoutTool />
    {:else if tool === "scpi"}
      <InstrumentsTool />
    {:else if tool === "logic"}
      <LogicTool />
    {:else if tool === "obd"}
      <ObdTool />
    {:else if tool === "bus"}
      <BusTool />
    {:else if tool === "rf"}
      <RfTool />
    {:else if tool === "ham"}
      <HamTool />
    {:else if tool === "signal"}
      <SignalTool />
    {:else if tool === "cnc"}
      <CncTool />
    {:else if tool === "tinyml"}
      <TinyMlTool />
    {:else if tool === "thermal"}
      <ThermalTool />
    {:else if tool === "microscope"}
      <MicroscopeTool />
    {:else if tool === "probe"}
      <ProbeTool />
    {:else if tool === "sdr"}
      <SdrTool />
    {:else if tool === "mesh"}
      <MeshTool />
    {:else if tool === "radio"}
      <RadioTool />
    {:else if tool === "sim"}
      <SimTool />
    {/if}
  </div>
</section>

<style>
  .spacer {
    flex: 1;
  }
  .lab {
    padding: 10px;
    overflow: auto;
  }
</style>
