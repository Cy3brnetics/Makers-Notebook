<script lang="ts">
  import type { Column } from "../state.svelte";
  import EditorColumn from "./EditorColumn.svelte";
  import BuildColumn from "./BuildColumn.svelte";
  import SettingsColumn from "./SettingsColumn.svelte";
  import ProjectVaultColumn from "./ProjectVaultColumn.svelte";
  import KanbanColumn from "./KanbanColumn.svelte";
  import TasksColumn from "./TasksColumn.svelte";
  import MindmapColumn from "./MindmapColumn.svelte";
  import InspectorColumn from "./InspectorColumn.svelte";
  import CalendarColumn from "./CalendarColumn.svelte";
  import WorkbenchColumn from "./WorkbenchColumn.svelte";
  import TemplatesColumn from "./TemplatesColumn.svelte";
  import VcsColumn from "./VcsColumn.svelte";
  import RemoteColumn from "./RemoteColumn.svelte";
  import CadColumn from "./CadColumn.svelte";
  import BackupsColumn from "./BackupsColumn.svelte";
  import MeshColumn from "./MeshColumn.svelte";
  import GcodeColumn from "./GcodeColumn.svelte";
  import KicadColumn from "./KicadColumn.svelte";
  import ChatColumn from "./ChatColumn.svelte";
  import InventoryColumn from "./InventoryColumn.svelte";
  import TransfersColumn from "./TransfersColumn.svelte";
  import BleColumn from "./BleColumn.svelte";
  import LabColumn from "./LabColumn.svelte";
  import PdfColumn from "./PdfColumn.svelte";
  import BoardsColumn from "./BoardsColumn.svelte";
  import BinaryColumn from "./BinaryColumn.svelte";
  import BoxStudioColumn from "./BoxStudioColumn.svelte";

  // Renders one column by kind. Used by the strip and by the dock.
  // `index` is the strip position, or -1 for a docked column.
  let { col, index }: { col: Column; index: number } = $props();
  const i = $derived(index);
</script>

  {#if col.kind === "editor"}
    <EditorColumn column={col} index={i} />
  {:else if col.kind === "kanban"}
    <KanbanColumn column={col} index={i} />
  {:else if col.kind === "mindmap"}
    <MindmapColumn column={col} index={i} />
  {:else if col.kind === "inspect"}
    <InspectorColumn column={col} index={i} />
  {:else if col.kind === "calendar"}
    <CalendarColumn index={i} />
  {:else if col.kind === "workbench"}
    <WorkbenchColumn column={col} index={i} />
  {:else if col.kind === "templates"}
    <TemplatesColumn index={i} />
  {:else if col.kind === "vcs"}
    <VcsColumn index={i} />
  {:else if col.kind === "remote"}
    <RemoteColumn index={i} />
  {:else if col.kind === "backups"}
  <BackupsColumn index={i} />
{:else if col.kind === "cad"}
  <CadColumn column={col} index={i} />
{:else if col.kind === "mesh"}
  <MeshColumn column={col} index={i} />
{:else if col.kind === "kicad"}
  <KicadColumn column={col} index={i} />
{:else if col.kind === "gcode"}
  <GcodeColumn column={col} index={i} />
{:else if col.kind === "chat"}
  <ChatColumn index={i} />
{:else if col.kind === "inventory"}
  <InventoryColumn index={i} />
{:else if col.kind === "transfers"}
  <TransfersColumn index={i} />
{:else if col.kind === "ble"}
  <BleColumn index={i} />
{:else if col.kind === "pdf"}
  <PdfColumn column={col} index={i} />
{:else if col.kind === "lab"}
  <LabColumn column={col} index={i} />
{:else if col.kind === "projvault"}
  <ProjectVaultColumn index={i} />
{:else if col.kind === "boards"}
  <BoardsColumn index={i} />
{:else if col.kind === "binary"}
  <BinaryColumn column={col} index={i} />
{:else if col.kind === "boxstudio"}
  <BoxStudioColumn column={col} index={i} />
{:else if col.kind === "tasks"}
    <TasksColumn index={i} />
  {:else if col.kind === "build"}
    <BuildColumn index={i} />
  {:else}
    <SettingsColumn index={i} />
  {/if}
